//! Core 核心：模型探索、提示詞覆寫、請求組裝與快取。

use super::*;
use super::request::{general_kind, is_fable, is_official_pe, is_old_huihui};
use super::parse::{sha256_hex, sort_keys};
use super::proc::{file_name, is_aux_gguf, is_big_brain, mmproj_family, pair_mmproj, pick_big, pick_small, qwen_family, read_prompt, split_part};

// ================================================================ Core：檔案位置、llama-server、快取（pe_core.py）
pub struct Core {
    pub dir: PathBuf,
    pub prompts: PathBuf,
    pub models: PathBuf,
    /// 正式服務逐檔搜尋所有 LLM 來源；with_dirs 的隔離測試只搜尋指定位置。
    pub(super) model_dirs: Vec<PathBuf>,
    pub(super) search_external: bool,
    pub bin: PathBuf,
    pub(super) state: PathBuf,
    pub(super) lock: PathBuf,
    pub(super) log: PathBuf,
    pub(super) cache: PathBuf,
    pub(super) cache_lock: Mutex<()>,
    /// 使用者自訂的系統提示詞（data\pe_prompts\<編號>.txt）；有檔就用它，沒有就用節點 prompts 裡的預設
    pub overrides: Option<PathBuf>,
    /// 程式附帶的 prompts（resources\extras\anima_prompt_enhancer\prompts），節點裡缺檔時用
    pub bundled: Option<PathBuf>,
    /// 程式的 resources 資料夾：缺讀圖用的 mmproj 時，從安裝清單（models_full.json）查下載網址
    pub res: Option<PathBuf>,
    /// 通用模型（成人／體位用）選哪個：auto＝有 35B-A3B 就用它，35b，9b（設定頁的 pe_general）
    pub(super) general: Mutex<String>,
}

/// llama-server 的狀態檔內容（沒在跑就是空的）
pub type State = Map<String, Value>;

impl Core {
    /// node_dir：ComfyUI\custom_nodes\anima_prompt_enhancer。
    /// 模型放在 ComfyUI\models\LLM（本機是 junction 到 D:\AI\ComfyUI_models\LLM）；可用環境變數 ANIMA_PE_MODELS 改位置
    pub fn new(node_dir: &Path) -> Core {
        let models = std::env::var_os("ANIMA_PE_MODELS")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| node_dir.join("..").join("..").join("models").join("LLM"));
        let mut core = Core::with_dirs(node_dir, &node_dir.join("prompts"), &models);
        core.search_external = std::env::var_os("ANIMA_PE_MODELS").filter(|v| !v.is_empty()).is_none();
        core
    }

    pub fn with_dirs(node_dir: &Path, prompts: &Path, models: &Path) -> Core {
        Core {
            dir: node_dir.to_path_buf(),
            prompts: prompts.to_path_buf(),
            models: models.to_path_buf(),
            model_dirs: vec![],
            search_external: false,
            bin: node_dir.join("bin").join(crate::paths::exe("llama-server")),
            state: node_dir.join("server_state.json"),
            lock: node_dir.join("server.lock"),
            log: node_dir.join("llama-server.log"),
            cache: node_dir.join("cache.sqlite"),
            cache_lock: Mutex::new(()),
            overrides: None,
            bundled: None,
            res: None,
            general: Mutex::new("auto".into()),
        }
    }

    pub fn url(&self) -> String {
        format!("http://{HOST}:{PORT}")
    }

    // ---------------------------------------------------------------- 模型檔
    pub(super) fn model_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.models.clone()];
        roots.extend(self.model_dirs.iter().cloned());
        // 設定頁新加入的 LLM 路徑立即生效，不必重開程式。
        if self.search_external { roots.extend(crate::model_dirs::roots("LLM")); }
        roots.dedup();
        roots
    }

    /// 只列語言模型檔；不讀圖庫，不追子資料夾連結（避免循環）。
    pub(super) fn model_candidates(&self) -> Vec<PathBuf> {
        self.llm_files(&|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("gguf")))
    }

    /// LLM 資料夾＋外部模型資料夾（往下 4 層）裡 keep 說要的檔
    pub(super) fn llm_files(&self, keep: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
        fn collect(dir: &Path, depth: usize, keep: &dyn Fn(&Path) -> bool, out: &mut Vec<PathBuf>) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() && depth < 4 {
                    collect(&e.path(), depth + 1, keep, out);
                } else if e.path().is_file() && keep(&e.path()) {
                    out.push(e.path());
                }
            }
        }
        let mut out = vec![];
        for root in self.model_roots() { collect(&root, 0, keep, &mut out); }
        out
    }

    /// 外掛寫法挑段用的意思座標模型（檔名有 embedding 的 gguf，例如 Qwen3-Embedding-0.6B-Q8_0.gguf；embed.rs 用）
    pub fn embedding_model(&self) -> Option<PathBuf> {
        let mut v: Vec<PathBuf> = self.model_candidates().into_iter().filter(|p| is_embedding(&file_name(p))).collect();
        v.sort();
        v.into_iter().next()
    }

    /// (模型路徑, mmproj 路徑)；找不到就是錯誤
    /// _quant：以前挑官方 PE 的量化版本用，PE 拿掉之後沒作用了（留著免得動到每個呼叫端）
    pub fn model_files(
        &self,
        kind: &str,
        _quant: Option<&str>,
    ) -> Result<(PathBuf, Option<PathBuf>), PeError> {
        self.model_files_for(kind, None)
    }

    pub(super) fn model_files_for(&self, kind: &str, requested: Option<&str>) -> Result<(PathBuf, Option<PathBuf>), PeError> {
        let dir = self.models.display();
        // 助手：adult_vision@9b／adult_vision@35b 指定腦袋
        let (kind, brain) = match kind.split_once('@') {
            Some((k, b)) => (k, Some(b)),
            None => (kind, None),
        };
        if kind == "joy" {
            let files = self.model_candidates();
            let get = |name: &str| files.iter().find(|p| file_name(p).eq_ignore_ascii_case(name))
                .cloned().ok_or_else(|| PeError(format!("缺少 {name}，請到「安裝與修復」補裝 JoyCaption Beta One")));
            return Ok((get("Llama-Joycaption-Beta-One-Hf-Llava-Q4_K_M.gguf")?,
                Some(get("llama-joycaption-beta-one-llava-mmproj-model-f16.gguf")?)));
        }
        let kind = general_kind(kind);
        if kind == "adult" || kind == "adult_vision" {
            // 通用版去審查模型：Qwen3.6-35B-A3B heretic 或 Qwen3.5-9B abliterated。
            // adult 只寫文字、不載 mmproj；adult_vision（導演台看角色圖）同一個模型加上它的 mmproj
            let (mmprojs, files) = self.general_files();
            let pref = requested.map(str::to_owned)
                .unwrap_or_else(|| self.general.lock().map(|g| g.clone()).unwrap_or_default());
            // 2026-10-29 使用者：「讓別人自己決定要用什麼模型」：設定頁可以直接指定 LLM 資料夾裡的某個檔。
            // 那個檔不見了（搬走、刪掉）就照自動挑，不讓改寫整個壞掉
            let chosen = (!matches!(pref.as_str(), "" | "auto" | "9b" | "35b"))
                .then(|| files.iter().find(|p| file_name(p).eq_ignore_ascii_case(&pref)).cloned())
                .flatten();
            let big = |p: &PathBuf| is_big_brain(&file_name(p));
            let moe = chosen.clone().filter(big).or_else(|| pick_big(&files));
            let q9 = chosen.clone().filter(|p| !big(p)).or_else(|| pick_small(&files));
            let found = match (brain, &chosen) {
                // 共用入口（H3／拍攝單／預演等）維持依 9b／35b 類別挑選，避免設定頁純文字自製檔誤殺其他功能；
                // 生圖助手與認識 LoRA 的自訂 GGUF 優先覆蓋＋blind 降級統一走 Core::resolve_local_agent
                (Some(b), _) => if b == "9b" { q9.or(moe) } else { moe.or(q9) },
                (None, Some(c)) => Some(c.clone()),
                (None, None) => if pref == "9b" { q9.or(moe) } else { moe.or(q9) },
            };
            let model = found.ok_or_else(|| {
                PeError(format!(
                    "找不到 AI 改寫用的通用模型（Qwen4-35B-A3B／Qwen3.6-35B-A3B 這類 35B 的 .gguf，放在 {dir} 或設定頁加的外部 LLM 資料夾）。到「安裝與修復」勾「AI 改寫、生圖助手」會下載 Qwen4 35B（約 33GB，要 32GB 記憶體）；記憶體不夠可以在 API 頁接外部模型"
                ))
            })?;
            if kind == "adult" {
                return Ok((model, None));
            }
            return match pair_mmproj(&model, &mmprojs, &self.model_roots()) {
                Some(m) => Ok((model, Some(m))),
                None => err(self.mmproj_missing_msg(&model, &mmproj_family(&model))),
            };
        }
        err(format!("不認得的模型種類：{kind}"))
    }

    /// 初次升級只查目前模型目錄，不遞迴、不讀外部來源。
    pub(crate) fn legacy_models_here(&self) -> bool {
        std::fs::read_dir(&self.models).is_ok_and(|entries| {
            entries.flatten().any(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                (is_official_pe(&name) || is_old_huihui(&name))
                    && entry.file_type().is_ok_and(|kind| kind.is_file())
            })
        })
    }

    /// 手動盤點舊模型，包含所有指定目錄與下載暫存。只讀，不執行清理。
    pub fn retire_plan(&self) -> RetirePlan {
        let all = self.llm_files(&|p| is_official_pe(&file_name(p)) || is_old_huihui(&file_name(p)));
        let names = |f: fn(&str) -> bool| all.iter().filter(|p| f(&file_name(p))).cloned().collect::<Vec<_>>();
        let pe = names(is_official_pe);
        let had_llm = !pe.is_empty() || !self.general_files().1.is_empty();
        let has_fable = self.model_candidates().iter().any(|p| is_fable(&file_name(p)));
        RetirePlan { has_fable, old: names(is_old_huihui), pe, had_llm }
    }

    /// 缺讀圖用的 mmproj：講清楚去哪下載、放哪裡、檔名怎麼取。安裝清單裡有這個系列的（9B）就給網址，
    /// 網頁看到 MMPROJ_BUTTON 這幾個字會附上一鍵下載的按鈕（/api/pe/mmproj）
    pub(super) fn mmproj_missing_msg(&self, model: &Path, fam: &str) -> String {
        // 模型資料夾是 custom_nodes\anima_prompt_enhancer\..\..\models\LLM 這種寫法：把 .. 消掉，給人看的路徑才看得懂
        let mut tidy = PathBuf::new();
        for c in self.models.components() {
            match c {
                std::path::Component::ParentDir if tidy.file_name().is_some() => {
                    tidy.pop();
                }
                std::path::Component::CurDir => {}
                c => tidy.push(c),
            }
        }
        let dir = tidy.display().to_string().replace('/', "\\");
        let m = file_name(model);
        match self.res.as_deref().and_then(|r| crate::setup::mmproj_source(r, fam)) {
            Some((name, size, url, _)) => format!(
                "找不到 {m} 讀圖用的 mmproj 檔（生圖助手、導演台要看圖就得有它）。按下面的「{MMPROJ_BUTTON}」會自動下載（約 {} MB）。\
                 也可以自己下載：{url} （大陸連不上就把網址裡的 huggingface.co 換成 hf-mirror.com），下載好放進 {dir} ，檔名保持「{name}」",
                size / 1_000_000
            ),
            None => format!(
                "找不到 {m} 讀圖用的 mmproj 檔（生圖助手、導演台要看圖就得有它）。請到下載這個模型的 Hugging Face 頁面，\
                 在同一個 repo 裡找檔名有 mmproj 的檔（通常叫 xxx.mmproj-f16.gguf），放進 {dir} ；檔名要同時有「mmproj」和「{fam}」"
            ),
        }
    }

    /// 「下載讀圖檔」要抓什麼：Ok(None)＝已經有了；Ok(Some(（存到哪, 網址, 大小, sha256）))；Err＝清單裡沒有來源或根本沒有模型
    pub fn mmproj_download(&self, brain: Option<&str>) -> Result<Option<MmprojGet>, PeError> {
        let kind = match brain {
            Some(b) => format!("adult_vision@{b}"),
            None => "adult_vision".into(),
        };
        let model = match self.model_files(&kind, None) {
            Ok(_) => return Ok(None),
            Err(_) => self.model_files(&kind.replace("adult_vision", "adult"), None)?.0,
        };
        // 安裝清單只有 Qwen 的看圖檔（3.5、3.6、4）；使用者自己指定的別家模型沒有來源，照 mmproj_missing_msg 教他去哪找
        let fam = mmproj_family(&model);
        match self.res.as_deref().filter(|_| fam.starts_with("qwen")).and_then(|r| crate::setup::mmproj_source(r, &fam)) {
            Some((name, size, url, sha)) => Ok(Some((model.parent().unwrap_or(&self.models).join(name), url, size, sha))),
            None => err(self.mmproj_missing_msg(&model, &fam)),
        }
    }

    /// (看圖檔, 能對話的通用模型)：LLM 資料夾裡的 gguf，扣掉挑段用的 embedding 和官方 PE（pe_*，已經不支援），照路徑排序
    pub(super) fn general_files(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let (mmprojs, mut files): (Vec<PathBuf>, Vec<PathBuf>) = self
            .model_candidates()
            .into_iter()
            .filter(|p| !file_name(p).to_lowercase().contains("joycaption"))
            .partition(|p| file_name(p).to_lowercase().contains("mmproj"));
        files.retain(|p| {
            let n = file_name(p);
            !is_embedding(&n) && !n.to_lowercase().starts_with("pe_") && !is_aux_gguf(&n)
        });
        files.sort();
        (mmprojs, files)
    }

    /// 安裝精靈和執行端共用候選檔與視覺投影配對。分片要同目錄、同前綴，不能拼兩份殘包。
    pub(crate) fn installed_qwen(models: &Path, extra: Vec<PathBuf>, wanted: &[(&str, u64)]) -> Vec<(String, PathBuf)> {
        let mut core = Self::with_dirs(models, models, &models.join("LLM"));
        core.model_dirs = extra;
        let (projections, files) = core.general_files();
        let roots = core.model_roots();
        let mut found = Vec::new();
        let matches_size = |p: &Path, size| {
            use std::io::Read;
            let mut header = [0; 4];
            size >= 4 && std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == size)
                && std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut header)).is_ok()
                && &header == b"GGUF"
        };
        for model in files {
            let name = file_name(&model);
            let Some(family) = qwen_family(&name) else { continue };
            let mut group = Vec::new();
            let mut complete = true;
            for &(rel, size) in wanted {
                let want = rel.trim_start_matches("LLM/");
                if qwen_family(want).as_ref() != Some(&family) || want.to_lowercase().contains("mmproj") { continue; }
                let candidate = match split_part(want) {
                    Some(_) if split_part(&name).is_some() => model.with_file_name(want),
                    None if split_part(&name).is_none() => model.clone(),
                    _ => { complete = false; break; }
                };
                if !matches_size(&candidate, size) || (split_part(want).is_some_and(|(n,_)| n==1) && !name.eq_ignore_ascii_case(want)) {
                    complete = false;
                    break;
                }
                group.push((rel.to_owned(), candidate));
            }
            if !complete || group.is_empty() { continue; }
            found.extend(group);
            if let Some(mm) = pair_mmproj(&model, &projections, &roots) {
                for &(rel, size) in wanted {
                    if rel.to_lowercase().contains("mmproj") && qwen_family(rel).as_ref() == Some(&family) && matches_size(&mm, size) {
                        found.push((rel.to_owned(), mm.clone()));
                    }
                }
            }
        }
        found
    }

    /// 設定頁「通用模型」選單可以指定的檔：名字、大小、配不配得到看圖檔、是不是 Qwen 系列（別家不保證寫得出生圖站要的 JSON）
    pub fn general_choices(&self) -> Vec<Value> {
        let (mmprojs, files) = self.general_files();
        let roots = self.model_roots();
        files
            .iter()
            .map(|p| {
                let n = file_name(p);
                json!({"name": n, "size": std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                       "vision": pair_mmproj(p, &mmprojs, &roots).is_some(), "qwen": qwen_family(&n).is_some(), "big": is_big_brain(&n)})
            })
            .collect()
    }

    /// 設定頁「通用模型」：auto／35b／9b，或 LLM 資料夾裡某個 .gguf 檔名
    pub fn set_general(&self, pref: &str) {
        if let Ok(mut g) = self.general.lock() {
            *g = pref.to_string();
        }
    }

    /// 生圖助手／認識 LoRA 專用的原子本機模型解析（單次快照 pref，整輪鎖定 model 與 mmproj，無 TOCTOU 競態）。
    /// - 設定頁明確指定了實際存在的自製 .gguf：無條件優先使用該檔（不依 9B／35B 大小分類過濾）；若 want_vision=true 但缺對應 mmproj，自動降級為 blind（純文字＋反推驗收）。
    /// - 未指定自製檔（auto／9b／35b 或指定檔已刪除）：照 brain（9b／35b）挑選內建模型；want_vision=true 時缺 mmproj 照舊報錯，絕不靜默吞掉內建缺檔。
    pub fn resolve_local_agent(
        &self,
        pref: &str,
        brain: &str,
        want_vision: bool,
    ) -> Result<LocalAgentPlan, PeError> {
        let dir = self.models.display();
        let (mmprojs, files) = self.general_files();
        let chosen = (!matches!(pref, "" | "auto" | "9b" | "35b"))
            .then(|| files.iter().find(|p| file_name(p).eq_ignore_ascii_case(pref)).cloned())
            .flatten();
        if let Some(c) = chosen {
            let mm = if want_vision { pair_mmproj(&c, &mmprojs, &self.model_roots()) } else { None };
            let blind = want_vision && mm.is_none();
            let vision = mm.is_some();
            return Ok(LocalAgentPlan {
                kind: agent_kind_for(brain, vision),
                model: c,
                mmproj: mm,
                custom: true,
                blind,
            });
        }
        let moe = pick_big(&files);
        let q9 = pick_small(&files);
        let found = if brain == "9b" { q9.or(moe) } else { moe.or(q9) };
        let model = found.ok_or_else(|| {
            PeError(format!(
                "找不到 AI 改寫用的通用模型（Qwen4-35B-A3B／Qwen3.6-35B-A3B 這類 35B 的 .gguf，放在 {dir} 或設定頁加的外部 LLM 資料夾）。到「安裝與修復」勾「AI 改寫、生圖助手」會下載 Qwen4 35B（約 33GB，要 32GB 記憶體）；記憶體不夠可以在 API 頁接外部模型"
            ))
        })?;
        if !want_vision {
            return Ok(LocalAgentPlan {
                kind: agent_kind_for(brain, false),
                model,
                mmproj: None,
                custom: false,
                blind: false,
            });
        }
        match pair_mmproj(&model, &mmprojs, &self.model_roots()) {
            Some(mm) => Ok(LocalAgentPlan {
                kind: agent_kind_for(brain, true),
                model,
                mmproj: Some(mm),
                custom: false,
                blind: false,
            }),
            None => err(self.mmproj_missing_msg(&model, &mmproj_family(&model))),
        }
    }

    pub fn available(&self) -> Value {
        let name = |k: &str| {
            self.model_files(k, None)
                .map(|(p, _)| json!(file_name(&p)))
                .unwrap_or(Value::Null)
        };
        json!({"adult": name("adult"), "vision": name("adult_vision"), "server": self.bin.exists()})
    }

    pub fn system_prompt(&self, task: &str) -> Result<String, PeError> {
        if let Some(t) = self.override_text(task) {
            return Ok(t);
        }
        self.default_prompt(task)
    }

    /// 節點 prompts 資料夾裡的預設系統提示詞（ComfyUI 節點也用同一份，網頁上改的不會動到它）
    pub fn default_prompt(&self, task: &str) -> Result<String, PeError> {
        let (file, _) =
            task_info(task).ok_or_else(|| PeError(format!("未知的改寫類型：{task}")))?;
        // 程式附帶的那份優先，沒有才讀節點資料夾。2026-10-29 盤點：安裝程式不覆蓋已經有的節點，
        // 已安裝的人一直讀 10-11 的舊 anima.txt／t2i_official.txt，之後改的規則（體位、paizuri…）都沒生效。
        // 使用者自己改的走 override_text（data\pe_prompts），不靠改節點檔
        let p = self.bundled.as_ref().map(|d| d.join(file)).filter(|b| b.is_file()).unwrap_or_else(|| self.prompts.join(file));
        read_prompt(&p).map_err(|e| PeError(format!("讀不到系統提示詞 {}：{e}", p.display())))
    }

    /// 在用的預設提示詞跟 ComfyUI 節點資料夾那份不一樣時回傳它（快取鍵要帶它的雜湊，不能跟節點的舊結果共用）
    pub fn default_differs_from_node(&self, task: &str) -> Option<String> {
        let (file, _) = task_info(task)?;
        let used = self.default_prompt(task).ok()?;
        (read_prompt(&self.prompts.join(file)).ok().as_deref() != Some(used.as_str())).then_some(used)
    }

    /// 使用者自訂的版本（沒有就是 None）
    pub fn override_text(&self, id: &str) -> Option<String> {
        let p = self.overrides.as_ref()?.join(format!("{id}.txt"));
        std::fs::read_to_string(p)
            .ok()
            .map(|s| strip(&s).replace("\r\n", "\n"))
            .filter(|s| !s.is_empty())
    }

    // ---------------------------------------------------------------- 請求
    /// 組出 chat messages。images：PNG 位元組（只有讀圖的任務用）
    #[allow(clippy::too_many_arguments)]
    pub fn build_messages(
        &self,
        task: &str,
        idea: &str,
        images: &[Vec<u8>],
        prev: &str,
        instruction: &str,
        noct_anime: bool,
        ratio: &str,
    ) -> Result<Value, PeError> {
        let sys_p = self.system_prompt(task)?;
        let content = match task {
            "refine" => {
                let segs: Vec<String> = split_segments(prev)
                    .iter()
                    .enumerate()
                    .map(|(i, (s, _))| format!("[{}] {s}", i + 1))
                    .collect();
                let ratio = if ratio.is_empty() { "unknown" } else { ratio };
                json!(format!(
                    "SEGMENTS:\n{}\n\nCURRENT RATIO: {ratio}\n\nCHANGE REQUEST:\n{}",
                    segs.join("\n"),
                    strip(instruction)
                ))
            }
            "zh" => json!(strip(idea)),
            "caption" | "caption_qwen" => {
                let mut parts: Vec<Value> = images.iter().take(1).map(|b| image_part(b)).collect();
                let idea = strip(idea);
                let ask = match images.first().and_then(|b| image_ratio(b)) {
                    // 模型看到的是縮過的圖，方向常常說錯：直接告訴它
                    Some(r) if task == "caption_qwen" && idea.is_empty() => {
                        let o = match r.as_str() {
                            "1:1" => "square",
                            "2:3" | "3:4" | "9:16" | "1:2" => "vertical",
                            _ => "wide",
                        };
                        format!("Write the description for this image. It is a {o} image, aspect ratio {r}.")
                    }
                    _ if idea.is_empty() => CAPTION_ASK.to_string(),
                    _ => idea.to_string(),
                };
                // 反推視窗送來的 tag 提示（caption_hint）放在 instruction（寫說明用不到它）
                let ask = if instruction.is_empty() { ask } else { format!("{ask}\n\n{}", strip(instruction)) };
                parts.push(json!({"type": "text", "text": ask}));
                Value::Array(parts)
            }
            "i2i" => {
                let mut parts = vec![];
                if images.len() > 1 {
                    for (i, b) in images.iter().enumerate() {
                        parts.push(json!({"type": "text", "text": format!("<image{}>", i + 1)}));
                        parts.push(image_part(b));
                    }
                } else {
                    parts.extend(images.iter().map(|b| image_part(b)));
                }
                let mut text = strip(idea).to_string();
                if !prev.is_empty() && !instruction.is_empty() {
                    text = format!(
                        "{text}\n\nA previous rewrite of this instruction was:\n{}\nRewrite it again with only this adjustment, keeping everything else the same: {}",
                        strip(prev),
                        strip(instruction)
                    );
                }
                parts.push(json!({"type": "text", "text": text}));
                Value::Array(parts)
            }
            _ => {
                let mut text = strip(idea).to_string();
                if noct_anime {
                    text.push_str(&format!(
                        "\n\n(The image is an anime illustration. The description must begin with the exact words \"{NOCT_ANIME_HEAD}\".)"
                    ));
                }
                json!(text)
            }
        };
        Ok(json!([{"role": "system", "content": sys_p}, {"role": "user", "content": content}]))
    }

    // ---------------------------------------------------------------- 快取
    /// 輸入＋任務＋參數＋seed＋系統提示詞內容＋模型檔名 → 雜湊（跟 Python 算出一樣的值）。圖片用內容雜湊
    pub fn cache_key(&self, parts: &[(&str, Value)], images: Option<&[Vec<u8>]>) -> String {
        let mut norm = Map::new();
        for (k, v) in parts {
            norm.insert(k.to_string(), v.clone());
        }
        if let Some(imgs) = images {
            norm.insert(
                "images".into(),
                json!(imgs.iter().map(|b| sha256_hex(b)).collect::<Vec<_>>()),
            );
        }
        if let Some(task) = norm
            .get("task")
            .and_then(Value::as_str)
            .filter(|t| task_info(t).is_some())
        {
            // 讀不到系統提示詞時 Python 會出錯；這裡當成空字串，接下來組請求時還是會回報錯誤
            let sys_p = self.system_prompt(task).unwrap_or_default();
            norm.insert(
                "_sys".into(),
                json!(sha256_hex(sys_p.as_bytes())[..16].to_string()),
            );
        }
        sha256_hex(dumps(&sort_keys(&Value::Object(norm))).as_bytes())
    }

    pub(super) fn cache_con(&self) -> rusqlite::Result<rusqlite::Connection> {
        let con = rusqlite::Connection::open(&self.cache)?;
        con.busy_timeout(Duration::from_secs(10))?;
        con.execute(
            "CREATE TABLE IF NOT EXISTS cache (key TEXT PRIMARY KEY, value TEXT, created REAL)",
            [],
        )?;
        Ok(con)
    }

    pub fn clear_cache(&self) -> Result<u64, String> {
        let _guard = self.cache_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !self.cache.exists() { return Ok(0); }
        let size = || [self.cache.clone(), PathBuf::from(format!("{}-wal", self.cache.display())), PathBuf::from(format!("{}-shm", self.cache.display()))]
            .iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum::<u64>();
        let before = size();
        let con = self.cache_con().map_err(|e| format!("讀取改寫快取失敗：{e}"))?;
        con.execute("DELETE FROM cache", []).map_err(|e| format!("清理改寫快取失敗：{e}"))?;
        con.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);").map_err(|e| format!("壓縮改寫快取失敗：{e}"))?;
        drop(con);
        Ok(before.saturating_sub(size()))
    }

    pub fn cache_get(&self, key: &str) -> Option<Map<String, Value>> {
        let _g = self.cache_lock.lock().unwrap_or_else(|e| e.into_inner());
        let con = self.cache_con().ok()?;
        let text: String = con
            .query_row("SELECT value FROM cache WHERE key=?", [key], |r| r.get(0))
            .ok()?;
        serde_json::from_str::<Value>(&text)
            .ok()?
            .as_object()
            .cloned()
    }

    pub fn cache_put(&self, key: &str, value: &Value) {
        let _g = self.cache_lock.lock().unwrap_or_else(|e| e.into_inner());
        let r = self.cache_con().and_then(|con| {
            con.execute(
                "INSERT OR REPLACE INTO cache VALUES(?,?,?)",
                rusqlite::params![key, dumps(value), now()],
            )
        });
        if let Err(e) = r {
            eprintln!("AI 改寫快取寫入失敗：{e}");
        }
    }

}
