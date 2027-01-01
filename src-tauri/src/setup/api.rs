//! 安裝精靈 HTTP API 路由與網路代理／下載來源設定。

use super::*;
use super::detect::detect_guarded;
use super::download::InstallJob;

// ---------------------------------------------------------------- API
pub(super) type S = State<Arc<Setup>>;

pub(super) fn reply(v: Value) -> Response {
    Json(v).into_response()
}

pub(super) fn bad(msg: impl Into<String>) -> Response {
    (
        axum::http::StatusCode::BAD_REQUEST,
        Json(json!({"error": msg.into()})),
    )
        .into_response()
}

pub(super) fn plan_from(body: &Value) -> Result<Plan, String> {
    let get = |k: &str| -> Result<PathBuf, String> {
        let s = body[k].as_str().map(str::trim).unwrap_or("");
        let p = PathBuf::from(s);
        if s.is_empty() || !p.is_absolute() {
            let (what, eg) = match (k == "data_root", cfg!(windows)) {
                (true, true) => ("資料資料夾", "D:\\AnimaStudio\\anima_data"),
                (false, true) => ("ComfyUI 資料夾", "D:\\AnimaStudio\\ComfyUI_windows_portable"),
                (true, false) => ("資料資料夾", "/home/你的名字/AnimaStudio/anima_data"),
                (false, false) => ("ComfyUI 資料夾", "/home/你的名字/AnimaStudio/ComfyUI"),
            };
            if !cfg!(windows) {
                return Err(format!("「{what}」要填完整的路徑（從 / 開始，例如 {eg}）"));
            }
            return Err(format!("「{what}」要填完整的路徑（從磁碟代號開始，例如 {eg}）"));
        }
        Ok(p)
    };
    let mut opt = PyOpt::prefs();
    if let Some(py) = body["python"].as_str() {
        opt.python = py.trim().trim_matches('"').trim().to_string();
    }
    if let Some(b) = body["external"].as_bool() {
        opt.external = b;
    }
    Ok(Plan {
        data_root: reuse::normalize_data_root(&get("data_root")?, body["data_mode"].as_str()),
        comfy_dir: get("comfy_dir")?,
        opt,
    })
}

/// 同時只跑一次掃描：以前按「重試」會再開一次，前一次還在後台跑，兩三次一起搶同一批硬碟，越重試越慢
static SCAN_LOCK: Mutex<()> = Mutex::new(());

pub(super) async fn api_scan(State(s): S, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String,String>>) -> Response {
    let cur = s.config();
    reply(
        tokio::task::spawn_blocking(move || {
            let _one = SCAN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            detect::scan_scope(cur.as_ref(), q.get("scope").is_some_and(|v|v=="all"))
        })
            .await
            .unwrap_or(Value::Null),
    )
}

pub(super) async fn api_check(State(s): S, Json(body): Json<Value>) -> Response {
    let p = match plan_from(&body) {
        Ok(p) => p,
        Err(e) => return bad(e),
    };
    // 顯示卡選擇照第二頁還沒存的值；python 另外處理（填錯路徑不能讓整個檢查失敗，check 會在「這個資料夾不能用」說明）
    let prefs = match gpu::prefs().merged(&json!({"gpu": body["gpu"], "amd_gfx": body["amd_gfx"]})) {
        Ok(v) => v,
        Err(e) => return bad(e),
    };
    let res = s.res.clone();
    reply(
        tokio::task::spawn_blocking(move || {
            let (gpus, ok) = detect_guarded(false).unwrap_or_default();
            let mut result = check(&res, &p, &gpu::plan_for(&prefs.gpu, &prefs.amd_gfx, &gpus, ok));
            result["data"]["selection_problem"] = json!(reuse::validate_choice(&p.data_root, body["data_mode"].as_str()).err());
            result
        })
        .await
        .unwrap_or(Value::Null),
    )
}

/// 刪掉以前影片包留下的 LTX-2.3 檔，或 {which:"9b"} 舊的 Qwen3.5 9B（精靈裡使用者按了「刪掉」）：{data_root, comfy_dir…}，伺服器自己重新找一次，不收網頁送來的路徑
pub(super) async fn api_ltx_remove(State(s): S, Json(body): Json<Value>) -> Response {
    let p = match plan_from(&body) {
        Ok(p) => p,
        Err(e) => return bad(e),
    };
    if s.busy() {
        return bad("正在安裝，等裝完再刪");
    }
    match tokio::task::spawn_blocking(move || {
        let extra = crate::model_dirs::load(&p.data_root.join("data"));
        confirmed_cleanup(&body, &p.models(), &extra)
    }).await {
        Ok(Ok((freed, fails))) => reply(json!({"freed": freed, "fails": fails})),
        Ok(Err(e)) => bad(e),
        Err(_) => bad("清理舊檔時發生錯誤，請重新檢查。"),
    }
}

/// 掃描這台電腦已經有的模型（model_dirs.rs）：開始。{roots?: [資料夾…]}＝只掃這些（沒給＝每顆硬碟）
pub(super) async fn api_model_scan(State(s): S, body: axum::body::Bytes) -> Response {
    let confirmed = serde_json::from_slice::<Value>(&body).is_ok_and(|v|v["all"] == true);
    let only = match tokio::task::spawn_blocking(move || crate::model_dirs::scan_scope(&body)).await {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return bad(e),
        Err(e) => return bad(e.to_string()),
    };
    if only.is_empty() && !confirmed { return bad("請先指定資料夾，或明確選擇掃描整台電腦"); }
    let wants = manifest_wants(&s.res);
    if !crate::model_dirs::scan_start(wants, only) {
        return bad("已經在掃描了");
    }
    reply(json!({"ok": true}))
}

/// 掃描進度與結果 {data_root, comfy_dir}（拿來標出哪些已經在用）
pub(super) async fn api_model_scan_status(Json(body): Json<Value>) -> Response {
    let p = match plan_from(&body) {
        Ok(p) => p,
        Err(e) => return bad(e),
    };
    let dirs = crate::model_dirs::load(&p.data_root.join("data"));
    reply(crate::model_dirs::scan_view(&p.comfyui(), &dirs))
}

/// 跳出 Windows 的選資料夾視窗，選好回傳路徑、取消回傳 None（會卡住直到使用者選完，要在 spawn_blocking 裡叫）
#[cfg(windows)]
pub fn pick_folder(title: &str, start: Option<&Path>) -> Option<PathBuf> {
    let mut d = native_dialog(title);
    // 從輸入框現在的位置開始（還不存在的話，用最近一層存在的上層）
    if let Some(s) = start.and_then(|s| s.ancestors().find(|a| a.is_dir())) {
        d = d.set_directory(s);
    }
    d.pick_folder()
}
/// Linux：zenity／kdialog（pe::win::pick_folder）
#[cfg(not(windows))]
pub fn pick_folder(title: &str, start: Option<&Path>) -> Option<PathBuf> {
    crate::pe::win::pick_folder(title, start)
}

/// 跳出 Windows 的「另存新檔」視窗（存 JSON），選好回傳完整路徑、取消回傳 None（一樣會卡住，要在 spawn_blocking 裡叫）。
/// start：從這個資料夾開始（不存在就照 Windows 自己記的）。
/// 測試用：環境變數 ANIMA_FAKE_SAVE＝資料夾 → 不跳視窗，直接存到那裡；＝cancel → 當成按了取消
#[cfg(windows)]
pub fn save_json_dialog(title: &str, name: &str, start: Option<&Path>) -> Option<PathBuf> {
    if let Ok(f) = std::env::var("ANIMA_FAKE_SAVE") {
        return (f != "cancel").then(|| PathBuf::from(f).join(name));
    }
    let mut d = native_dialog(title).set_file_name(name).add_filter("JSON", &["json"]);
    if let Some(s) = start.filter(|s| s.is_dir()) {
        d = d.set_directory(s);
    }
    d.save_file()
}
#[cfg(not(windows))]
pub fn save_json_dialog(title: &str, name: &str, start: Option<&Path>) -> Option<PathBuf> {
    if let Ok(f) = std::env::var("ANIMA_FAKE_SAVE") {
        return (f != "cancel").then(|| PathBuf::from(f).join(name));
    }
    crate::pe::win::save_file(title, name, start)
}

/// Windows 原生的檔案對話框，掛在目前的前景視窗上（使用者剛在生圖站按了按鈕，前景就是生圖站），才不會跑到後面去
#[cfg(windows)]
pub(super) fn native_dialog(title: &str) -> rfd::FileDialog {
    use raw_window_handle::{
        DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
    };
    struct Owner(std::num::NonZeroIsize);
    impl HasWindowHandle for Owner {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            // SAFETY：前景視窗在對話框開著的期間都還在（它就是被擋住的那個視窗）
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(self.0))) })
        }
    }
    impl HasDisplayHandle for Owner {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Ok(DisplayHandle::windows())
        }
    }
    let mut d = rfd::FileDialog::new().set_title(title);
    let fg = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } as isize;
    if let Some(h) = std::num::NonZeroIsize::new(fg) {
        d = d.set_parent(&Owner(h));
    }
    d
}

/// 選資料夾 {title?, start?} → {path: 選的資料夾 | null（取消）}
pub(super) async fn api_pick_folder(Json(body): Json<Value>) -> Response {
    let title = body["title"].as_str().unwrap_or("選資料夾").to_string();
    let start = body["start"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from);
    let picked = tokio::task::spawn_blocking(move || pick_folder(&title, start.as_deref())).await.ok().flatten();
    reply(json!({"path": picked.map(|p| p.to_string_lossy().to_string())}))
}

pub(super) async fn api_model_scan_cancel() -> Response {
    crate::model_dirs::scan_cancel();
    reply(json!({"ok": true}))
}

// ---------------------------------------------------------------- 網路（代理、下載來源，net.rs）
/// 「測試連線」要試的網站：安裝會用到的每一種來源各挑一個（只抓第一個位元組）
pub(super) fn net_targets() -> Vec<(&'static str, &'static str, String)> {
    let hf = format!("{TAGGER}selected_tags.csv");
    let node_mirror = crate::net::candidates(NODEJS.0).pop().unwrap_or_default();
    vec![
        ("hf", "Hugging Face（大部分模型）", hf.clone()),
        ("hf_mirror", "hf-mirror.com（Hugging Face 的鏡像）", hf.replacen(crate::net::HF, crate::net::HF_MIRROR, 1)),
        ("github", "GitHub（ComfyUI、llama.cpp、ffmpeg）", LLAMA[0].0.to_string()),
        ("civitai", "Civitai（常用 LoRA）", "https://civitai.com/api/v1/models?limit=1".to_string()),
        ("node", "nodejs.org（剪輯台的 Node.js）", NODEJS.0.to_string()),
        ("node_mirror", "npmmirror（Node.js 的鏡像）", node_mirror),
    ]
}

/// GET：目前的代理設定和偵測結果
pub(super) async fn api_net() -> Response {
    reply(crate::net::status())
}

/// POST {proxy?: auto|off|manual, proxy_url?, hf?: auto|hf|mirror}：存到 config.json 旁邊的 net.json，立刻生效
pub(super) async fn api_net_set(Json(body): Json<Value>) -> Response {
    match crate::net::cfg().merged(&body).and_then(crate::net::save) {
        Ok(()) => reply(crate::net::status()),
        Err(e) => bad(e),
    }
}

/// POST：每個下載來源連不連得到（同時測，最多約 15 秒）。Hugging Face 不通、鏡像通 → 之後的下載先用鏡像
pub(super) async fn api_net_test(State(s): S) -> Response {
    let mut targets=net_targets();
    if let Some(url)=crate::net::mirrors().values().min(){
        targets.push(("ms","魔搭 ModelScope（部分模型）",url.clone()));
    }
    let tests = targets.into_iter().map(|(id, label, url)| {
        let h = s.http.clone();
        async move {
            let mut v = crate::net::probe(&h, &url).await;
            v["id"] = json!(id);
            v["label"] = json!(label);
            (url, v)
        }
    });
    let res = futures_util::future::join_all(tests).await;
    let ok = |id: &str| res.iter().any(|(_, v)| v["id"] == id && v["ok"] == true);
    if !ok("hf") && ok("hf_mirror") {
        if let Some((u, _)) = res.iter().find(|(_, v)| v["id"] == "hf_mirror") {
            crate::net::used(u);
        }
    }
    reply(json!({"status": crate::net::status(), "results": res.into_iter().map(|(_, v)| v).collect::<Vec<_>>()}))
}

/// 把勾選的資料夾加進外部模型清單 {data_root, comfy_dir, dirs: [{kind, path}]}（原本的保留）
pub(super) async fn api_model_dirs(Json(body): Json<Value>) -> Response {
    let p = match plan_from(&body) {
        Ok(p) => p,
        Err(e) => return bad(e),
    };
    let data = p.data_root.join("data");
    let mut dirs = crate::model_dirs::load(&data);
    for d in body["dirs"].as_array().into_iter().flatten() {
        let (Some(kind), Some(path)) = (d["kind"].as_str(), d["path"].as_str()) else {
            return bad("dirs 每一項要有 kind、path");
        };
        dirs.push(crate::model_dirs::Dir { kind: kind.into(), path: path.into(), source: "scan".into(), added: String::new() });
    }
    let comfyui = p.comfyui();
    match tokio::task::spawn_blocking(move || crate::model_dirs::save(&data, &comfyui, dirs)).await {
        Ok(Ok(v)) => reply(json!({"ok": true, "dirs": v})),
        Ok(Err(e)) => bad(e),
        Err(e) => bad(e.to_string()),
    }
}

pub(super) async fn api_run(State(s): S, Json(body): Json<Value>) -> Response {
    // {only: "tools"}：只補影音工作台的工具，位置用已經記住的設定
    if matches!(body["only"].as_str(), Some("tools" | "engine")) {
        let Some(c) = s.config().filter(|c| c.problem().is_none()) else {
            return bad("還沒完成安裝：先跑一次安裝精靈");
        };
        if !s.begin() {
            return bad("已經在安裝了");
        }
        let p = Plan {
            data_root: c.data_root,
            comfy_dir: c.comfy_dir,
            opt: PyOpt::prefs(),
        };
        tokio::spawn(s.clone().run(p, if body["only"] == "engine" { InstallJob::Engine } else { InstallJob::Studio }));
        return reply(json!({"ok": true}));
    }
    let p = match plan_from(&body) {
        Ok(p) => p,
        Err(e) => return bad(e),
    };
    if body["only"]=="restore" {
        if body["keep_original"]!=true{return bad("請先確認要保留原檔並修復這一項");}
        let rel=body["rel"].as_str().unwrap_or_default();
        let Some(file)=s.with(|r|r.restore.iter().find(|f|f.rel==rel).cloned()) else{return bad("找不到相符的檢查紀錄，請重新檢查");};
        if !file.valid(&p){return bad("檔案或安裝位置已變更，請重新檢查");}
        if !s.begin(){return bad("目前已有工作在進行");}
        s.with(|r|r.request=Some(json!({"only":"restore","rel":rel,"data_root":p.data_root,"comfy_dir":p.comfy_dir})));
        tokio::spawn(s.clone().run(p,InstallJob::Restore(Box::new(file))));
        return reply(json!({"ok":true}));
    }
    if body["only"] == "verify" {
        if !s.begin() { return bad("目前已有工作在進行"); }
        s.with(|r| {
            r.request=Some(json!({"only":"verify","data_root":p.data_root,"comfy_dir":p.comfy_dir}));
            r.phase="正在檢查已安裝檔案".into();
        });
        tokio::spawn(s.clone().run(p, InstallJob::Verify));
        return reply(json!({"ok":true}));
    }
    let packs = match packs_from(&body) {
        Ok(v) => v,
        Err(e) => return bad(e),
    };
    // 不可把清單遺失或該版未附的功能，解釋成所有檔案都備齊。
    let listed=manifest(&s.res,"full");
    for id in packs.iter().filter(|id|!matches!(id.as_str(),"studio"|"tagger"|"other")){
        let mut mine=listed.iter().filter(|m|in_pack(&m.rel,id)).peekable();
        if mine.peek().is_none() || mine.any(|m|m.sha256.is_none()||m.url.is_none()||m.size==0){
            return bad(format!("「{id}」的下載清單不完整，請更新或修復繪匣程式檔。"));
        }
    }
    let uses_civitai=listed.iter().any(|m|m.url.as_deref().is_some_and(|url|url.starts_with("https://civitai.com/")) &&
        packs.iter().any(|id|in_pack(&m.rel,id)));
    let use_tela=body["use_tela"].as_str().filter(|s|!s.is_empty()).map(String::from);
    if use_tela.is_some() && (!packs.iter().any(|id|id=="tela") || use_tela != choices::tela_default(&p)) {
        return bad("原本的 Tela 模型已變更，請重新確認，不會自動改下載標準模型");
    }
    let existing = comfy_layout_with(&p.comfy_dir, &p.opt).is_some();
    let consent=match managed::Consent::read(&body){Ok(c)=>c,Err(e)=>return bad(e)};
    let options = choices::Options{
        consent,
        maintain:body["maintain"]==true, triton:body["triton"]==true, use_tela,
    };
    let same_station=s.config().is_some_and(|c|crate::model_dirs::same(&c.comfy_dir,&p.comfy_dir)
        && crate::model_dirs::same(&c.data_root,&p.data_root));
    if same_station && existing && packs.is_empty() && !options.maintain && !options.triton && body["change_environment"]!=true {
        return bad("沒有要安裝的項目。若要確認現有檔案，請使用「檢查檔案」。");
    }
    let save_env=!same_station || !existing || body["change_environment"]==true;
    let validate_root = p.data_root.clone();
    let mode = body["data_mode"].as_str().map(str::to_string);
    if let Err(e) = tokio::task::spawn_blocking(move || reuse::validate_choice(&validate_root, mode.as_deref()))
        .await.unwrap_or_else(|_| Err("無法確認資料位置，請重新檢查".into())) { return bad(e); }
    if let Err(e) = install_key(&body) { return bad(e); }
    if !s.begin() { return bad("已經在安裝了"); }
    let lock = s.settings_lock.get().unwrap_or(&s.local_settings_lock).clone();
    let _settings = lock.lock().await;
    let (comfy_dir, data_root) = (p.comfy_dir.clone(), p.data_root.clone());
    let request = install_record(&body, &packs);
    let record = request.clone();
    let file = s.config_path.with_file_name("setup-pending.json");
    let chosen = tokio::task::spawn_blocking(move || {
        if save_env { save_gpu_choice(&body, &comfy_dir)?; }
        if uses_civitai { save_install_key(&data_root, &body)?; }
        save_record(&file, &record).map_err(|e|format!("無法保存安裝清單：{e}"))
    }).await.unwrap_or_else(|_| Err("準備安裝設定失敗".into()));
    if let Err(e) = chosen {
        s.with(|p| p.running = false);
        return bad(e);
    }
    s.with(|p| p.request = Some(request));
    tokio::spawn(s.clone().run(p, InstallJob::Packs(packs,options)));
    reply(json!({"ok": true}))
}

/// 第二頁的顯示卡選擇 {gpu?, amd_gfx?} 存到 comfy.json（重跑精靈、安裝與修復都照它）；
/// 裝的是 CPU 版（沒有能用的顯示卡）就記下「啟動時加 --cpu」。還沒有 ComfyUI、又不知道該下載哪一版的，先擋下來
pub(super) fn install_key(body: &Value) -> Result<Option<&str>, String> {
    let Some(value) = body.get("civitai_key") else { return Ok(None); };
    let key = value.as_str().ok_or("Civitai 金鑰必須是文字")?.trim();
    if key.len() > 4096 || key.chars().any(char::is_control) { return Err("Civitai 金鑰格式不正確".into()); }
    Ok((!key.is_empty()).then_some(key))
}

pub(super) fn save_install_key(root: &Path, body: &Value) -> Result<(), String> {
    let Some(key) = install_key(body)? else { return Ok(()); };
    let data = root.join("data");
    std::fs::create_dir_all(&data).map_err(|_| "無法建立資料資料夾，金鑰尚未儲存")?;
    let file = data.join("settings.json");
    let mut current = settings::load(&file);
    current.insert(settings::KEY.into(), json!(key));
    settings::save(&file, &current).map_err(|_| "金鑰儲存失敗，請確認資料位置可以寫入".into())
}

pub(super) fn save_gpu_choice(body: &Value, comfy_dir: &Path) -> Result<(), String> {
    let cur = gpu::prefs();
    // python、external：精靈第二頁「自己指定」才會送；沒送就維持原本的（沒送 python 代表這次不是自己指定的，網頁會送空字串清掉）
    let mut p = cur.merged(&json!({"gpu": body["gpu"], "amd_gfx": body["amd_gfx"], "python": body["python"], "external": body["external"]}))?;
    let (gpus, ok) = detect_guarded(false).unwrap_or_default();
    let g = gpu::plan_for(&p.gpu, &p.amd_gfx, &gpus, ok);
    let opt = PyOpt { python: p.python.clone(), external: p.external };
    let layout = comfy_layout_with(comfy_dir, &opt);
    if layout.is_none() {
        if g.own {
            return Err("選了「用我自己已經能跑的 ComfyUI」：請在上面選 ComfyUI 所在的資料夾".into());
        }
        if g.variant == "unknown" {
            return Err("偵測不到這台電腦的顯示卡：請在「ComfyUI 版本」選一個（NVIDIA、AMD、Intel 或用 CPU 跑），或選「用我自己已經能跑的 ComfyUI」".into());
        }
    }
    let backend = layout.as_ref().and_then(gpu::comfy_backend);
    p.cpu = cpu_after(cur.cpu, &g, backend, layout.is_none());
    if p != cur {
        gpu::save_prefs(&p)?;
    }
    Ok(())
}

/// 按「開始安裝」後，comfy.json 的「用 CPU 跑」（啟動時加 --cpu）該是什麼。cur＝現在的值（可能是設定頁自己勾的），
/// backend＝要沿用的 ComfyUI 是哪一種（gpu::comfy_backend；還沒有 ComfyUI＝None），installing＝這次要下載 ComfyUI。
/// - 第二頁自己選「用 CPU 跑」：一定加。
/// - 這次要下載：照要下載的版本（CPU 版才加）。
/// - 沿用現成的、自動判斷說沒有能用的顯示卡：CUDA／CPU 版就加；老手的 ZLUDA／DirectML 版（還有 AMD、Intel 版）能用
///   RX 580、Vega 這些卡，不加（以前留下來的也清掉）。
/// - 其他（有能用的顯示卡、偵測失敗）：照設定頁原本的，不偷改
pub(super) fn cpu_after(cur: bool, g: &gpu::GpuPlan, backend: Option<&str>, installing: bool) -> bool {
    let gpu_build = backend.is_some_and(|b| matches!(b, "zluda" | "directml" | "rocm" | "xpu"));
    if g.variant == "unknown" {
        cur
    } else if g.why == "manual" && g.variant == "cpu" {
        true
    } else if installing {
        g.variant == "cpu"
    } else if g.variant == "cpu" {
        !gpu_build
    } else {
        cur
    }
}

/// GET：ComfyUI 啟動方式（comfy.json）和現在這份 ComfyUI 認出來的種類（設定頁「ComfyUI 啟動方式」用）
pub(super) async fn api_comfy_opts(State(s): S) -> Response {
    let cfg = s.config();
    reply(tokio::task::spawn_blocking(move || comfy_opts_view(cfg.as_ref())).await.unwrap_or(Value::Null))
}

/// POST {extra_args?, external?, cpu?, gpu?, amd_gfx?}：存到 comfy.json，下次開 ComfyUI 生效
pub(super) async fn api_comfy_opts_set(State(s): S, Json(body): Json<Value>) -> Response {
    // 沒有改到東西就不寫檔（N 卡、沒動過設定的電腦不會多出 comfy.json）
    let cur = gpu::prefs();
    let r = cur.merged(&body).and_then(|p| if p == cur { Ok(()) } else { gpu::save_prefs(&p) });
    if let Err(e) = r {
        return bad(e);
    }
    let cfg = s.config();
    reply(tokio::task::spawn_blocking(move || comfy_opts_view(cfg.as_ref())).await.unwrap_or(Value::Null))
}

pub(super) fn comfy_opts_view(cfg: Option<&Config>) -> Value {
    let layout = cfg.and_then(|c| comfy_layout(&c.comfy_dir));
    let version = cfg.and_then(|c| comfy_version(&c.comfy_dir));
    json!({
        "prefs": gpu::prefs(),
        "version": version, "old": comfy_too_old(version.as_deref()), "min_version": COMFY_MIN_VERSION,
        "python": layout.as_ref().map(|l| l.python.to_string_lossy().to_string()).filter(|s| !s.is_empty()),
        "backend": layout.as_ref().and_then(gpu::comfy_backend),
        "torch": layout.as_ref().and_then(|l| gpu::torch_build(&l.python)),
        "zluda_exe": layout.as_ref().and_then(gpu::zluda_exe).map(|p| p.to_string_lossy().to_string()),
        "comfy_dir": cfg.map(|c| c.comfy_dir.to_string_lossy().to_string()),
    })
}

// 只記重試所需的欄位，不能把金鑰或其他請求內容落盤。
fn install_record(body:&Value, packs:&[String])->Value {
    let mut record = json!({"packs":packs});
    for k in ["data_root","data_mode","comfy_dir","gpu","amd_gfx","python","external","guided","triton","maintain","change_environment","use_tela"] {
        if body[k].is_string() || body[k].is_boolean() { record[k]=body[k].clone(); }
    }
    record
}
#[test]
fn retry_record_roundtrip(){
    let tmp=tempfile::tempdir().unwrap();
    let path=tmp.path().join("setup-pending.json");
    let record=install_record(&json!({"data_root":"D:/test","civitai_key":"do-not-persist","guided":true}),&["lite_qwen".into(),"lite_anima".into()]);
    save_record(&path,&record).unwrap();
    let back:Value=serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(back,json!({"packs":["lite_qwen","lite_anima"],"guided":true,"data_root":"D:/test"}));
    save_record(&path,&Value::Null).unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(),"null");
}

fn save_record(path:&Path, record:&Value)->std::io::Result<()> {
    let dir=path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp=tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(tmp.as_file(),record)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e|e.error)?;
    Ok(())
}

pub(super) async fn api_status(State(s): S) -> Response {
    let mut state=s.status();
    if state["running"]!=true && !state["request"]["packs"].is_array() {
        if let Some(v)=std::fs::read(s.config_path.with_file_name("setup-pending.json")).ok()
           .and_then(|b|serde_json::from_slice::<Value>(&b).ok()).filter(|v|v["packs"].is_array()){
            state["pending"]=v;
        }
    }
    reply(state)
}

pub(super) async fn api_source(State(s): S, Json(body): Json<Value>) -> Response {
    let (Some(key),Some(host))=(body["key"].as_str(),body["host"].as_str()) else {return bad("請選擇檔案與來源")};
    let mut accepted=false;
    s.item(key,|it|{
        if it["status"]=="run" && it.get("sources").and_then(Value::as_array).is_some_and(|a|a.iter().any(|x|x==host)) {
            it.insert("switch_to".into(),json!(host));
            accepted=true;
        }
    });
    if !accepted{return bad("此檔案目前無法切換到指定來源")}
    reply(json!({"ok":true}))
}

pub(super) async fn api_cancel(State(s): S) -> Response {
    s.cancel.store(true, Ordering::SeqCst);
    reply(json!({"ok": true}))
}

pub(super) async fn api_finish(State(s): S) -> Response {
    let Some(cfg) = s.config() else {
        return bad("還沒完成安裝（資料位置還沒記住）");
    };
    if let Some(p) = cfg.problem() {
        return bad(p);
    }
    let status=s.status();
    if status["running"]==true { return bad("安裝尚在進行中"); }
    if status["finished"]==true && status["request"]["packs"].is_array() && status["problems"].as_array().is_some_and(Vec::is_empty) {
        if let Err(e)=save_record(&s.config_path.with_file_name("setup-pending.json"),&Value::Null){
            return bad(format!("無法更新安裝紀錄：{e}"));
        }
        s.with(|p|p.request=None);
    }
    let action = s
        .on_finish
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|f| f(&cfg))
        .unwrap_or("reload");
    reply(json!({"ok": true, "action": action}))
}

/// 精靈的 API 和頁面（/setup）。桌面版第一次啟動時另外掛 "/"、"/static"（見 main.rs）
pub fn router(setup: Arc<Setup>, web: &Path) -> Router {
    let page = web.join("setup.html");
    Router::new()
        .route("/setup", get(move || setup_page(page.clone())))
        .route("/api/setup/scan", get(api_scan))
        .route("/api/setup/health", get(health::report))
        .route("/api/setup/check", post(api_check))
        .route("/api/setup/run", post(api_run))
        .route("/api/setup/status", get(api_status))
        .route("/api/setup/source", post(api_source))
        .route("/api/setup/cancel", post(api_cancel))
        .route("/api/setup/finish", post(api_finish))
        .route("/api/setup/model_scan", post(api_model_scan))
        .route("/api/setup/model_scan/status", post(api_model_scan_status))
        .route("/api/setup/model_scan/cancel", post(api_model_scan_cancel))
        .route("/api/setup/model_dirs", post(api_model_dirs))
        .route("/api/setup/ltx_remove", post(api_ltx_remove))
        .route("/api/setup/pick_folder", post(api_pick_folder))
        .route("/api/setup/net", get(api_net).post(api_net_set))
        .route("/api/setup/net/test", post(api_net_test))
        .route("/api/setup/comfy_opts", get(api_comfy_opts).post(api_comfy_opts_set))
        .route_layer(axum::middleware::from_fn_with_state(setup.clone(), only_own_page))
        .with_state(setup)
}

/// 精靈的 API 只給自己的網頁用：Host 要是本機（擋 DNS rebinding），POST 要帶 X-Anima-Setup（別的網站的表單送不出自訂標頭）
pub(super) async fn only_own_page(State(s): S, req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let local = crate::server::local_request(&req);
    let marked =
        req.method() != axum::http::Method::POST || req.headers().contains_key("x-anima-setup");
    if !local || !marked {
        return (
            axum::http::StatusCode::FORBIDDEN,
            Json(json!({"error": "只能從本機的安裝精靈頁面操作"})),
        )
            .into_response();
    }
    let control = s.activity.get();
    let _activity = if req.method() == axum::http::Method::POST {
        if let Some(c) = control {
            if c.cleaning.load(Ordering::SeqCst) { return bad("正在清理快取，請稍後再操作"); }
            let guard = c.gate.read().await;
            if c.cleaning.load(Ordering::SeqCst) { return bad("正在清理快取，請稍後再操作"); }
            Some(guard)
        } else { None }
    } else { None };
    next.run(req).await
}

pub async fn setup_page(page: PathBuf) -> Response {
    match tokio::fs::read_to_string(&page).await {
        Ok(s) => (
            [
                (axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (axum::http::header::CACHE_CONTROL, "no-store"),
            ],
            crate::server::versioned_html(&s),
        )
            .into_response(),
        Err(_) => (axum::http::StatusCode::NOT_FOUND, "找不到 setup.html").into_response(),
    }
}

