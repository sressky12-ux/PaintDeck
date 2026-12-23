//! Service 服務層：生命週期、自訂提示詞、狀態與圖片處理。

use super::*;
use super::proc::{file_name, is_big_brain};
use super::chat::run_blocking;

// ================================================================ Service：網站這一側（舊站 pe.py）
// 顯存協調：GPU 模式啟動前先等生圖任務跑完，再叫 ComfyUI /free；按下生成前先關掉 llama-server。
// 串流（SSE）給網頁、可中途取消、一次只跑一個改寫（其他排隊）；閒置 N 秒自動關閉。

pub const TASKS: [&str; 7] = [
    "t2i",
    "i2i",
    "anima",
    "refine",
    "caption",
    "caption_qwen",
    "adult",
];

pub fn modes() -> Value {
    json!({"gpu": "GPU（最快）", "partial": "部分放顯卡", "cpu": "CPU（不占顯存，很慢）"})
}

/// 改寫中斷的原因
#[derive(Debug)]
pub enum Fail {
    /// 網頁關掉或按了取消
    Cancelled,
    Error(String),
}

impl From<PeError> for Fail {
    fn from(e: PeError) -> Fail {
        Fail::Error(e.0)
    }
}

/// 送 SSE 事件給網頁；網頁斷線就算取消
pub(super) struct Emitter {
    pub(super) tx: mpsc::Sender<Bytes>,
    pub(super) cancel: CancellationToken,
}

impl Emitter {
    pub(super) async fn wait_to_resend(&self) -> Result<(), Fail> {
        tokio::select! {
            _ = self.cancel.cancelled() => Err(Fail::Cancelled),
            _ = self.tx.closed() => Err(Fail::Cancelled),
            _ = tokio::time::sleep(Duration::from_millis(2500)) => self.check(),
        }
    }

    pub(super) async fn emit(&self, ev: &str, data: Value) -> Result<(), Fail> {
        if matches!(ev, "status" | "error" | "cancelled" | "result") {
            crate::diagnostics::event("llm_sse", json!({"event":ev,"data":data}));
            if ev == "error" { crate::diagnostics::failure(&data.to_string()); }
            if ev == "cancelled" { if let Some(run)=crate::diagnostics::current() {run.cancel();} }
        }
        let msg = format!("event: {ev}\ndata: {}\n\n", dumps(&data));
        if self.tx.send(Bytes::from(msg)).await.is_err() {
            self.cancel.cancel(); // 網頁關掉或按了取消（fetch 被中斷）
            return Err(Fail::Cancelled);
        }
        Ok(())
    }

    pub(super) fn check(&self) -> Result<(), Fail> {
        if self.cancel.is_cancelled() {
            Err(Fail::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// 排隊人數（離開時自動減一）
pub(super) struct Waiting<'a>(pub(super) &'a AtomicI64);
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct Service {
    pub(super) core: Option<Arc<Core>>,
    pub(super) error: Option<String>,
    pub(super) input_dir: PathBuf,
    pub(super) comfy: Arc<Comfy>,
    pub(super) settings_path: PathBuf,
    pub(super) hub: Hub,
    /// 一次只跑一個改寫
    pub(super) lock: Arc<tokio::sync::Mutex<()>>,
    pub(super) working_compute: Mutex<HashMap<String, AgentCompute>>,
    pub(super) waiting: AtomicI64,
    /// 請求編號 → 取消用
    pub(super) cancels: Mutex<HashMap<String, CancellationToken>>,
    /// 上一次改寫的摘要（秒數等），狀態列用
    pub(super) last: Mutex<Value>,
    /// 升級換模型（拿掉官方 PE、換新 9B，server\api_pe.rs retire_old_models）做到哪：{phase, msg, pct}；沒在做＝null
    pub(super) retire: Mutex<Value>,
    pub(super) http: reqwest::Client,
    /// 外接 API 用（要走使用者設的代理；上面那個只連本機）
    pub(super) ext: reqwest::Client,
    /// 姿勢大彙整（成人改寫用）
    pub poses: Arc<crate::poses::Poses>,
    /// 外掛寫法挑段用的意思座標（CPU 的 Qwen3-Embedding，另一顆 llama-server）
    pub embed: Arc<crate::embed::Embedder>,
}

impl Service {
    pub fn new(
        node_dir: &Path,
        input_dir: &Path,
        comfy: Arc<Comfy>,
        settings_path: &Path,
        hub: Hub,
        res: &Path,
    ) -> Arc<Service> {
        let (core, error) = if node_dir.join("pe_core.py").exists() {
            let mut c = Core::new(node_dir);
            c.overrides = settings_path.parent().map(|d| d.join("pe_prompts"));
            c.bundled = Some(res.join("extras").join("anima_prompt_enhancer").join("prompts"));
            c.res = Some(res.to_path_buf());
            (Some(Arc::new(c)), None)
        } else {
            (
                None,
                Some(format!(
                    "找不到 {}\\pe_core.py（ComfyUI 自訂節點 anima_prompt_enhancer）",
                    node_dir.display()
                )),
            )
        };
        let http = reqwest::Client::builder()
            .no_proxy() // llama-server 在本機
            .read_timeout(Duration::from_secs(900))
            .build()
            .expect("建立 HTTP client");
        let ext = reqwest::Client::builder()
            .proxy(crate::net::proxy())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(300))
            .build()
            .expect("建立 HTTP client");
        Arc::new(Service {
            error,
            input_dir: input_dir.to_path_buf(),
            comfy,
            settings_path: settings_path.to_path_buf(),
            hub,
            lock: Arc::new(tokio::sync::Mutex::new(())),
            working_compute: Mutex::new(HashMap::new()),
            waiting: AtomicI64::new(0),
            cancels: Mutex::new(HashMap::new()),
            last: Mutex::new(Value::Null),
            retire: Mutex::new(Value::Null),
            http,
            ext,
            poses: Arc::new(crate::poses::Poses::load(res)),
            embed: crate::embed::Embedder::new(core.clone()),
            core,
        })
    }

    // ---------------------------------------------------------------- 自訂系統提示詞（設定頁）
    /// 網頁上列出來可以改的系統提示詞：(編號, 名稱, 說明, 一定要保留的佔位符)
    pub(super) const EDITABLE: [(&'static str, &'static str, &'static str, &'static [&'static str]); 25] = [
        ("t2i", "文生圖改寫（MOSS-Image）", "想法 → Qwen-Image 官方格式的英文長段落（MOSS 也吃這種寫法）。模型要回 JSON：{\"rewritten_prompt\": ..., \"wh_ratio\": ...}，改格式會讀不出來。", &[]),
        ("i2i", "改圖改寫（會讀參考圖）", "改圖、局部重繪、多圖參考用（Qwen 2.1）。一樣要回 JSON（rewritten_prompt、wh_ratio）。", &[]),
        ("anima", "Anima 改寫", "寫成 Danbooru tag＋英文句子。一樣要回 JSON（rewritten_prompt）。", &[]),
        ("zh", "中文對照", "把英文提示詞寫成繁體中文摘要。", &[]),
        ("caption", "看圖寫說明", "看一張圖寫英文說明（含畫風）。", &[]),
        ("caption_qwen", "看圖寫英文段落（MOSS 用）", "看一張圖寫 Qwen-Image 官方格式的英文長段落（反推用 MOSS 時）。要回 JSON：{\"rewritten_prompt\": ..., \"wh_ratio\": ...}。", &[]),
        ("adult_pose", "成人（體位）：對到姿勢時", "通用版模型只寫開頭句和人物／場景／光線，姿勢由程式插入。四個大括號佔位符會換成方向、畫風、性行為名稱、鏡頭，一定要留著；模型要回 JSON：{\"opening\": ..., \"details\": ...}。", &["{orientation}", "{style}", "{act}", "{camera}"]),
        ("adult", "成人（體位）：沒對到姿勢時", "整段交給通用版改寫，直接輸出提示詞文字。", &[]),
        ("adult_pose_anima", "成人（體位）Anima：對到姿勢時", "Anima 用。品質、評級、人數、姿勢 tag 和姿勢原文由程式加，模型只寫外觀／場景 tag 和幾句細節。{act} 會換成姿勢名稱，要留著；模型要回 JSON：{\"tags\": ..., \"details\": ...}。", &["{act}"]),
        ("adult_anima", "成人（體位）Anima：沒對到姿勢時", "Anima 用。整段交給通用版寫成 tag＋英文句子，直接輸出提示詞文字。", &[]),
        ("adult_pick", "成人（體位）：讓 AI 挑姿勢", "程式會在後面自動接上姿勢目錄（一行一筆 id｜中文｜英文）；模型要回 JSON：{\"id\": \"姿勢編號或 none\"}。", &[]),
        ("agent", "生圖助手：工作說明", "助手的角色、每輪要回的三種 JSON（generate／finish／reply）和規則。{model_guide} 換成下面那份寫法、{sizes} 換成尺寸、{loras} 換成 LoRA 清單，一定要留著；JSON 格式改了程式會讀不出來。改完下一輪就生效。", &["{model_guide}", "{sizes}", "{loras}"]),
        ("agent_prompt", "生圖助手：只寫詞模式的工作說明", "助手切到「只寫詞」時用：不畫圖，只回提示詞卡。{target} 換成寫法的用途、{guide} 換成那份寫法、{sizes} 換成尺寸，一定要留著；模型要回 JSON：{\"action\":\"prompt\", …} 或 {\"action\":\"reply\", …}。", &["{target}", "{guide}", "{sizes}"]),
        ("agent_qwen21", "生圖助手：Qwen 2.1 文生圖寫法", "生圖模型是 Qwen 2.1 時，填進工作說明的 {model_guide}；只寫詞模式寫 Qwen 文生圖也用它。", &[]),
        ("agent_qwen_edit", "生圖助手：Qwen 2.1 改圖寫法", "改一張圖（改圖工具、Qwen 附一張圖畫）用。助手第一次要寫改圖指令時會先讀它。", &[]),
        ("agent_qwen_multiref", "生圖助手：Qwen 2.1 多圖參考寫法", "兩張以上參考圖（<image1>、<image2>…）用。", &[]),
        ("agent_moss", "生圖助手：MOSS-Image 提示詞寫法", "生圖模型是 MOSS-Image 時，填進工作說明的 {model_guide}。", &[]),
        ("agent_anima", "生圖助手：Anima 提示詞寫法", "生圖模型是 Anima 時，填進工作說明的 {model_guide}。", &[]),
        ("agent_other", "生圖助手：其他模型提示詞寫法", "其他生圖模型（SDXL 系）用的 {model_guide}。", &[]),
        ("agent_h3_base", "H3 影片台：AI 幫我寫（文生、圖生、首尾幀）", "H3 影片台按「AI 幫我寫」時用（文生影片、圖生影片、首尾幀、接續）。照 MiniMax H3 官方寫法輸出一段英文提示詞，不要加說明。", &[]),
        ("agent_h3_ref", "H3 影片台：AI 幫我寫（多素材參考）", "H3 影片台按「AI 幫我寫」時用（多素材參考、關鍵幀、換角色、特效、換畫風、動作控制）。素材依序叫 <Picture N>、<Video N>、<Audio N>。", &[]),
        ("agent_h3_board", "H3 影片台：AI 幫我寫滿分鏡（素材板）", "H3 影片台素材板按「AI 幫我寫滿分鏡」時用。照素材板的用途寫，回 JSON 分鏡（每一鏡從第幾秒、鏡頭、畫面、台詞、聲音），網頁再組成官方格式。", &[]),
        ("agent_h3_sheet", "影片台：拍攝單 AI 潤飾", "影片台拍攝單按「AI 潤飾」時用。把程式組好的那段提示詞改得更好演：部位＋位置、補看得到的結果，時間戳、<d> 台詞、<Picture N> 一字不改；要回兩個 ```text 區塊（提示詞、另一種語言的對照）。", &[]),
        ("translate", "中英對照：AI 翻句子", "提示詞框「中英對照」裡對照表翻不了的句子交給 AI 翻成繁體中文。模型要一行一段、照編號回「1. 翻譯」，改格式會對不上。", &[]),
        ("director_describe", "導演台：看圖寫角色外觀", "導演台加角色時看參考圖寫外觀說明（只寫固定外觀，不寫姿勢、表情、背景）。", &[]),
    ];

    /// 自訂系統提示詞的字數上限（prompt_save 和設定檔匯入共用）
    pub const PROMPT_MAX_CHARS: usize = 60_000;

    /// 設定檔匯出入用：可以自訂的系統提示詞 (編號, 一定要保留的佔位符)
    pub fn prompt_rules() -> Vec<(&'static str, &'static [&'static str])> {
        Self::EDITABLE.iter().map(|(id, _, _, keep)| (*id, *keep)).collect()
    }

    pub(super) fn default_system(&self, core: &Core, id: &str) -> String {
        if let Some(t) = crate::agent::default_text(id) {
            return t.into();
        }
        match id {
            "adult_pose" => crate::poses::SYSTEM_POSE.into(),
            "adult" => crate::poses::SYSTEM_ADULT.into(),
            "adult_pose_anima" => crate::poses::SYSTEM_POSE_ANIMA.into(),
            "adult_anima" => crate::poses::SYSTEM_ADULT_ANIMA.into(),
            "adult_pick" => crate::poses::SYSTEM_PICK.trim_end().into(),
            _ => core.default_prompt(id).unwrap_or_default(),
        }
    }

    pub fn prompts_list(&self) -> Result<Value, String> {
        let core = self
            .core
            .as_ref()
            .ok_or_else(|| self.error.clone().unwrap_or_default())?;
        Ok(json!(Self::EDITABLE
            .iter()
            .map(|(id, name, desc, keep)| {
                let custom = core.override_text(id);
                let default = self.default_system(core, id);
                json!({"id": id, "name": name, "desc": desc, "keep": keep, "custom": custom.is_some(),
                       "text": custom.unwrap_or_else(|| default.clone()), "default": default})
            })
            .collect::<Vec<_>>()))
    }

    /// 生圖助手的說明（agent／agent_qwen21／agent_moss／agent_anima／agent_other）和 H3 影片台的寫法（agent_h3_base／agent_h3_ref）：設定頁改過就用改過的，沒有就用預設
    pub fn agent_text(&self, id: &str) -> String {
        self.core
            .as_ref()
            .and_then(|c| c.override_text(id))
            .unwrap_or_else(|| crate::agent::default_text(id).unwrap_or_default().to_string())
    }

    /// 生圖助手本機這顆腦袋實際會載入的模型檔名（找不到模型就是 None，之後載入時會報錯）
    pub fn agent_model(&self, brain: &str) -> Option<String> {
        let core = self.core.as_ref()?;
        core.set_general(self.opt("pe_general").as_str().unwrap_or("auto"));
        core.model_files(&agent_kind(brain), None).ok().map(|(m, _)| file_name(&m))
    }

    /// 生圖助手／認識 LoRA 專用的原子本機模型解析（一次快照 pe_general 並鎖定 model／mmproj／blind）
    pub fn resolve_local_agent(&self, brain: &str, want_vision: bool) -> Result<LocalAgentPlan, String> {
        let core = self
            .core
            .as_ref()
            .ok_or_else(|| self.error.clone().unwrap_or_else(|| "AI 改寫沒裝好".into()))?;
        let pref = self.opt("pe_general");
        let pref = pref.as_str().unwrap_or("auto");
        core.set_general(pref);
        core.resolve_local_agent(pref, brain, want_vision).map_err(|e| e.0)
    }

    /// 「下載讀圖檔」按鈕：見 Core::mmproj_download。brain＝9b／35b（不給就照設定頁的通用模型）
    pub fn clear_cache(&self) -> Result<u64, String> {
        self.core.as_ref().map(|c| c.clear_cache()).unwrap_or_else(|| Err("AI 改寫尚未就緒，暫時無法清理改寫快取".into()))
    }

    pub fn mmproj_download(&self, brain: Option<&str>) -> Result<Option<MmprojGet>, String> {
        let Some(core) = &self.core else {
            return Err(self.error.clone().unwrap_or_else(|| "AI 改寫沒裝好".into()));
        };
        core.set_general(self.opt("pe_general").as_str().unwrap_or("auto"));
        core.mmproj_download(brain).map_err(|e| e.0)
    }

    /// 儲存自訂版本；text 空白（或跟預設一樣）＝還原預設（刪掉自訂檔）
    pub fn prompt_save(&self, id: &str, text: &str) -> Result<Value, String> {
        let core = self
            .core
            .as_ref()
            .ok_or_else(|| self.error.clone().unwrap_or_default())?;
        let (_, name, _, keep) = Self::EDITABLE
            .iter()
            .find(|e| e.0 == id)
            .ok_or_else(|| format!("沒有這個提示詞：{id}"))?;
        let dir = core.overrides.as_ref().ok_or("沒有資料資料夾")?;
        let path = dir.join(format!("{id}.txt"));
        let text = strip(text);
        if text.is_empty() || text == strip(&self.default_system(core, id)) {
            if path.exists() {
                std::fs::remove_file(&path).map_err(|e| format!("還原預設失敗：{e}"))?;
            }
            return Ok(json!({"custom": false}));
        }
        if text.chars().count() > Self::PROMPT_MAX_CHARS {
            return Err("太長了（上限六萬字）".into());
        }
        let missing: Vec<&str> = keep.iter().copied().filter(|k| !text.contains(k)).collect();
        if !missing.is_empty() {
            return Err(format!("「{name}」一定要留著 {}，程式要靠它們填入內容", missing.join("、")));
        }
        std::fs::create_dir_all(dir).map_err(|e| format!("建立 {} 失敗：{e}", dir.display()))?;
        std::fs::write(&path, text).map_err(|e| format!("儲存失敗：{e}"))?;
        Ok(json!({"custom": true}))
    }

    /// 背景：閒置自動關閉
    pub fn start(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move { me.idle_loop().await });
        self.embed.start();
    }

    // ---------------------------------------------------------------- 設定與狀態
    pub(super) fn opt(&self, k: &str) -> Value {
        let d = settings::pe_defaults()
            .get(k)
            .cloned()
            .unwrap_or(Value::Null);
        match settings::load(&self.settings_path).get(k) {
            None | Some(Value::Null) => d,
            Some(v) => v.clone(),
        }
    }

    pub(super) fn ngl(&self) -> i64 {
        match self.opt("pe_mode").as_str() {
            Some("cpu") => 0,
            Some("partial") => py::int(&self.opt("pe_partial_layers")).unwrap_or(16),
            _ => 99,
        }
    }

    pub(super) fn locked(&self) -> bool {
        self.lock.try_lock().is_err()
    }

    /// 漫畫試畫沿用漫畫助手選單。鎖定本機檔案，明選的模型遺失時不可悄悄換另一顆。
    pub fn comic_artist(&self, name: &str) -> Result<LocalAgentPlan, String> {
        if name == "35b" {
            return self.resolve_local_agent(name, false);
        }
        let core = self.core.as_ref().ok_or_else(|| "請先安裝本機生圖助手".to_string())?;
        let brain = if is_big_brain(name) { "35b" } else { "9b" };
        let plan = core.resolve_local_agent(name, brain, false).map_err(|e| e.0)?;
        if !plan.custom || plan.model_name() != name {
            return Err("找不到指定的本機畫家，請重新選擇漫畫助手模型".into());
        }
        Ok(plan)
    }

    pub fn has_general_model(&self, name: &str) -> bool {
        self.core.as_ref().is_some_and(|core| {
            core.general_files().1.iter().any(|file| file_name(file) == name)
        })
    }

    pub fn status(&self) -> Value {
        let Some(core) = &self.core else {
            return json!({"ok": false, "error": self.error});
        };
        core.set_general(self.opt("pe_general").as_str().unwrap_or("auto"));
        let st = core.read_state();
        let idle = py::int(&self.opt("pe_idle")).unwrap_or(120);
        let busy = truthy(st.get("busy"));
        let left = if !st.is_empty() && !busy {
            let last = st.get("last_used").and_then(py::float).unwrap_or_else(now);
            json!(((idle as f64 - (now() - last)).trunc() as i64).max(0))
        } else {
            Value::Null
        };
        let g = |k: &str| st.get(k).cloned().unwrap_or(Value::Null);
        json!({"ok": true, "available": core.available(), "general_models": core.general_choices(), "running": !st.is_empty(), "kind": g("kind"), "ngl": g("ngl"),
               "load_seconds": g("load_seconds"), "busy": busy || self.locked(), "waiting": self.waiting.load(Ordering::SeqCst),
               "idle_left": left, "mode": self.opt("pe_mode"), "modes": modes(),
               "last": self.last.lock().unwrap_or_else(|e| e.into_inner()).clone(),
               "retire": self.retire.lock().unwrap_or_else(|e| e.into_inner()).clone()})
    }

    /// 檔案位置那一層（升級換模型要看 LLM 資料夾）；找不到 AI 改寫節點＝None
    pub fn core(&self) -> Option<Arc<Core>> {
        self.core.clone()
    }

    /// 升級換模型的進度（見 retire 欄位），順便推給網頁
    pub fn set_retire(&self, v: Value) {
        *self.retire.lock().unwrap_or_else(|e| e.into_inner()) = v;
        self.push_status();
    }

    pub(super) fn push_status(&self) {
        let mut m = Map::from_iter([("type".to_string(), json!("pe"))]);
        if let Value::Object(s) = self.status() {
            m.extend(s);
        }
        self.hub.send(Value::Object(m));
    }

    pub(super) async fn idle_loop(self: Arc<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if self.locked() {
                continue;
            }
            let c = core.clone();
            let st = run_blocking(move || c.read_state()).await;
            let idle = py::int(&self.opt("pe_idle")).unwrap_or(120) as f64;
            let last = st.get("last_used").and_then(py::float).unwrap_or(0.0);
            if !st.is_empty() && !truthy(st.get("busy")) && now() - last > idle {
                let c = core.clone();
                match run_blocking(move || c.stop("閒置逾時")).await {
                    Ok(_) => eprintln!("llama-server 閒置 {idle} 秒，已關閉"),
                    Err(e) => eprintln!("閒置檢查失敗：{e}"),
                }
                self.push_status();
            }
        }
    }

    pub async fn stop(&self, reason: &str) -> Result<bool, PeError> {
        let Some(core) = self.core.clone() else {
            return Ok(false);
        };
        let r = {
            let _g = self.lock.lock().await;
            let reason = reason.to_string();
            run_blocking(move || core.stop(&reason)).await
        };
        self.push_status();
        r
    }

    /// 按下生成前呼叫：GPU／部分模式的 llama-server 占著顯存，ComfyUI 會爆或變很慢，先關掉（正在改寫就等它寫完）
    pub async fn release_for_generation(&self) -> Result<(), String> {
        self.handoff_generation(false,false).await
    }

    pub async fn before_image(&self,model:Option<u64>,batch:i64,pixels:i64)->Result<(),String>{
        let mode=crate::localsvc::resources::mode(self.opt("memory_policy").as_str());
        let has_local=crate::localsvc::counts().2>0 || self.core.clone().is_some_and(|c| !c.read_state().is_empty());
        let keep=has_local && crate::localsvc::resources::plan(&self.comfy,mode,model,batch,pixels).await;
        self.handoff_generation(keep,mode=="low").await
    }

    pub(super) async fn handoff_generation(&self,keep:bool,low:bool)->Result<(),String>{
        crate::localsvc::handoff(keep).await?;
        if keep {return Ok(())}
        let Some(core) = self.core.clone() else {
            return Ok(());
        };
        let c = core.clone();
        let st = run_blocking(move || c.read_state()).await;
        if st.is_empty() || (!low && st.get("ngl").and_then(py::int).unwrap_or(0) == 0) {
            return Ok(()); // 沒在跑；CPU 模式不占顯存
        }
        {
            let _g = self.lock.lock().await;
            if let Err(e) = run_blocking(move || core.stop("生圖前讓出顯存")).await {
                eprintln!("生圖前關閉 llama-server 失敗：{e}");
            }
        }
        self.push_status();
        Ok(())
    }

    pub fn cancel_all(&self) {
        let map = self.cancels.lock().unwrap_or_else(|e| e.into_inner());
        for t in map.values() {
            t.cancel();
        }
    }

    pub fn cancel(&self, rid: &str) -> bool {
        match self
            .cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(rid)
        {
            Some(t) => {
                t.cancel();
                true
            }
            None => false,
        }
    }

    // ---------------------------------------------------------------- 圖片
    /// 參考圖縮到看得清楚就好（張數越多越小），轉成 PNG
    pub(super) fn load_images(input_dir: &Path, names: &[String]) -> Result<Vec<Vec<u8>>, PeError> {
        Self::load_paths(&Self::input_paths(input_dir, names))
    }

    pub(super) fn input_paths(dir: &Path, names: &[String]) -> Vec<PathBuf> {
        names.iter().map(|name| dir.join(file_name(Path::new(name)))).collect()
    }

    pub(super) fn load_paths(paths: &[PathBuf]) -> Result<Vec<Vec<u8>>, PeError> {
        let n = paths.len();
        let budget = if n <= 1 {
            1024.0 * 1024.0
        } else if n <= 3 {
            640.0 * 640.0
        } else {
            448.0 * 448.0
        };
        paths
            .iter()
            .map(|p| {
                let base = file_name(p);
                let im = image::open(p)
                    .map_err(|e| PeError(format!("讀不到參考圖 {base}：{e}")))?
                    .to_rgb8();
                let (w, h) = (im.width() as f64, im.height() as f64);
                let s = (budget / (w * h)).sqrt();
                let im = if s < 1.0 {
                    let (nw, nh) = (((w * s) as u32).max(28), ((h * s) as u32).max(28));
                    image::imageops::resize(&im, nw, nh, image::imageops::FilterType::Lanczos3)
                } else {
                    im
                };
                let mut out = std::io::Cursor::new(Vec::new());
                im.write_to(&mut out, image::ImageFormat::Png)
                    .map_err(|e| PeError(format!("參考圖轉 PNG 失敗：{e}")))?;
                Ok(out.into_inner())
            })
            .collect()
    }

}
