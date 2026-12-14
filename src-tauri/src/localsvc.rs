//! 本機的 OpenAI 相容服務（Strata、LM Studio、Ollama…）跟 ComfyUI 搶顯存時的協調（2026-12-09 玩家反饋）。
//! API 頁的連線勾「本機模型」：改寫前叫 ComfyUI 讓出顯存；填了啟動指令的話，服務沒開就由繪匣開、等它好，
//! 按下生成前再把繪匣自己開的那個關掉。另可明確授權對已開的本機 Strata 只卸模型。
use crate::comfy::Comfy;
use serde_json::json;
use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct LocalSvc {
    pub name: String,
    /// 啟動指令（整行交給 cmd /C）；空＝繪匣不管開關
    pub launch: String,
    pub strata: Option<crate::pe::Remote>,
}

static SVCS: Mutex<Option<HashMap<String, LocalSvc>>> = Mutex::new(None);
static CHILDREN: Mutex<Option<HashMap<String, Child>>> = Mutex::new(None);
/// 上次讓 ComfyUI 讓出顯存之後還沒生過圖：連續改寫不用每次都等
static COMFY_CLEAR: AtomicBool = AtomicBool::new(false);

/// 網址當索引：去尾斜線、小寫
pub fn key(base: &str) -> String {
    base.trim().trim_end_matches('/').to_lowercase()
}

/// API 頁的連線有變動就整份換掉
pub fn register(list: Vec<(String, LocalSvc)>) {
    let map = list.into_iter().map(|(b, s)| (key(&b), s)).collect();
    *SVCS.lock().unwrap_or_else(|e| e.into_inner()) = Some(map);
}

pub fn lookup(base: &str) -> Option<LocalSvc> {
    SVCS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&key(base)).cloned()
}

fn models_url(base: &str) -> String {
    let chat = crate::pe::chat_url(base);
    chat.strip_suffix("/chat/completions").map(|b| format!("{b}/models")).unwrap_or(chat)
}

async fn reachable(http: &reqwest::Client, base: &str) -> bool {
    matches!(http.get(models_url(base)).timeout(Duration::from_secs(3)).send().await, Ok(r) if r.status().is_success())
}

fn spawn(launch: &str) -> std::io::Result<Child> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};
        Command::new("cmd")
            .arg("/C")
            .raw_arg(launch)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
            .spawn()
    }
    #[cfg(not(windows))]
    {
        Command::new("sh").args(["-c", launch]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
    }
}

// 含連線測試及整段串流，避免請求尚未送達就卸載。
static LOCAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
type Guard = tokio::sync::MutexGuard<'static, ()>;

pub fn strata_base(base: &str) -> bool {
    reqwest::Url::parse(base).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https") && matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
            && u.username().is_empty() && u.password().is_none() && u.query().is_none() && u.fragment().is_none()
            && matches!(u.path().trim_end_matches('/'), "" | "/v1" | "/v1/chat/completions")
    })
}

async fn strata_control(r: &crate::pe::Remote, load: bool) -> Result<(), String> {
    if !strata_base(&r.base) { return Err("Strata 自動卸載只支援本機網址".into()); }
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3)).build().map_err(|e| e.to_string())?;
    let root = models_url(&r.base).trim_end_matches("/models").to_owned();
    let auth = |b: reqwest::RequestBuilder| match &r.key {
        Some(k) => b.bearer_auth(k),
        None => b,
    };
    let status = match auth(client.get(format!("{root}/status"))).timeout(Duration::from_secs(5)).send().await {
        Ok(res) if res.status().is_success() => res.json::<serde_json::Value>().await.ok(),
        Err(e) if !load && e.is_connect() && !e.is_timeout() => return Ok(()),
        _ => None,
    };
    let hint = "無法確認 Strata 狀態，請檢查網址、金鑰和 /v1/status 支援，或在 API 頁取消自動卸載";
    let st = status.filter(|v| v["service"] == "strata").ok_or(hint)?;
    if st["model"] != r.model { return Err("Strata 目前模型與連線不同，請重新抓模型清單".into()); }
    if st["loaded"].as_bool().ok_or(hint)? == load || (load && st["auto_load"] == true) { return Ok(()); }
    if st["activity"]["in_flight"].as_u64().unwrap_or(0) > 0 {
        return Err("Strata 還有工作，請等完成再試".into());
    }
    let action = if load { "load" } else { "unload" };
    let error = format!("Strata /v1/{action} 失敗，請確認服務閒置且支援模型控制，或在 API 頁取消自動卸載");
    let res = auth(client.post(format!("{root}/{action}"))).json(&json!({"model":r.model}))
        .timeout(Duration::from_secs(if load { 120 } else { 20 })).send().await.map_err(|_| error.clone())?;
    if !res.status().is_success() { return Err(format!("{error}（{}）", res.status())); }
    let out = res.json::<serde_json::Value>().await.map_err(|_| error.clone())?;
    if out["loaded"] != load { return Err(error); }
    Ok(())
}

pub mod resources;

pub fn counts() -> (usize,usize,usize) {
    let active = CHILDREN.lock().unwrap_or_else(|e|e.into_inner()).as_mut().map(|k|
        k.values_mut().filter_map(|p|p.try_wait().ok()).filter(Option::is_none).count()).unwrap_or(0);
    let map=SVCS.lock().unwrap_or_else(|e|e.into_inner());
    let list=map.as_ref();
    (list.map_or(0,HashMap::len),list.map_or(0,|m|m.values().filter(|v|v.strata.is_some()).count()),active)
}


/// Only query already-running loopback services. Do not start the model, load it or send a prompt.
pub async fn probe()->usize {
    let list:Vec<_>=SVCS.lock().unwrap_or_else(|e|e.into_inner()).as_ref().into_iter()
        .flat_map(|m|m.keys()).filter(|url|strata_base(url)).take(16).cloned().collect();
    let Ok(http)=reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_millis(1500)).build() else{return 0};
    futures_util::future::join_all(list.iter().map(|url| async{
        http.get(models_url(url)).send().await.is_ok_and(|r|r.status().is_success()||r.status().as_u16()==401)
    })).await.into_iter().filter(|r|*r).count()
}

pub async fn before_generation() -> Result<(),String> { handoff(false).await }

/// 即使資源寬裕也遵守個別連線明確設定的自動卸載。
pub async fn handoff(keep:bool) -> Result<(), String> {
    let _guard = LOCAL.lock().await;
    let targets: Vec<_> = SVCS.lock().unwrap_or_else(|e| e.into_inner()).iter()
        .flat_map(|m| m.values()).filter_map(|s| s.strata.clone()).collect();
    for r in targets { strata_control(&r, false).await?; }
    if keep {COMFY_CLEAR.store(false, Ordering::SeqCst);} else {release();}
    Ok(())
}

/// 改寫送出前：是「本機模型」的連線才做事。回傳錯誤＝服務開不起來
pub async fn prepare(base: &str, comfy: &Comfy, http: &reqwest::Client) -> Result<Option<Guard>, String> {
    let Some(svc) = lookup(base) else { return Ok(None) };
    let guard = LOCAL.lock().await;
    if svc.strata.is_some() {
        if let Ok(Ok(q)) = tokio::time::timeout(Duration::from_secs(3), comfy.get("/queue")).await {
            if ["queue_running", "queue_pending"].iter().any(|k| q[*k].as_array().is_some_and(|v| !v.is_empty())) {
                return Err("ComfyUI 還有工作，請等完成再使用 Strata".into());
            }
        }
    }
    // 1. ComfyUI 讓出顯存（上次讓完到現在還沒生過圖就不用再等）
    if !COMFY_CLEAR.load(Ordering::SeqCst) {
        let body = json!({"unload_models": true, "free_memory": true});
        match tokio::time::timeout(Duration::from_secs(15), comfy.post("/free", &body)).await {
            Ok(Ok(_)) => {
                // /free 只是設旗標就回 200，等顯存一陣子不再增加（最多 20 秒）
                let mut w = crate::pe::VramWait::new(u64::MAX, Duration::from_secs(20), Duration::from_secs(2));
                let t0 = Instant::now();
                loop {
                    let stats = tokio::time::timeout(Duration::from_secs(3), comfy.get("/system_stats")).await;
                    let Some(free) = stats.ok().and_then(Result::ok).and_then(|s| s["devices"].get(0)?["vram_free"].as_u64()) else { break };
                    if w.push(t0.elapsed().as_secs_f64(), free).is_some() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
                COMFY_CLEAR.store(true, Ordering::SeqCst);
            }
            Ok(Err(e)) => eprintln!("[本機模型] ComfyUI /free 失敗：{e}"),
            Err(_) => eprintln!("[本機模型] ComfyUI /free 逾時"),
        }
    }
    if let Some(r) = &svc.strata { strata_control(r, true).await?; }
    // 2. 有啟動指令、服務又沒開：繪匣開起來、等 /models 回應（大模型載入要一陣子）
    if svc.launch.trim().is_empty() || reachable(http, base).await {
        return Ok(Some(guard));
    }
    {
        let mut kids = CHILDREN.lock().unwrap_or_else(|e| e.into_inner());
        let kids = kids.get_or_insert_with(HashMap::new);
        let alive = kids.get_mut(&key(base)).is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        if !alive {
            let child = spawn(&svc.launch).map_err(|e| format!("開不了「{}」：{e}（檢查 API 頁的啟動指令）", svc.name))?;
            eprintln!("[本機模型] 開啟「{}」（pid {}）", svc.name, child.id());
            kids.insert(key(base), child);
        }
    }
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(300) {
        if reachable(http, base).await {
            return Ok(Some(guard));
        }
        let exited = CHILDREN.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
            .and_then(|k| k.get_mut(&key(base)))
            .is_some_and(|c| matches!(c.try_wait(), Ok(Some(_))));
        if exited {
            return Err(format!("「{}」開了又自己關掉：在終端機跑一次啟動指令看錯誤訊息", svc.name));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Err(format!("「{}」開了 5 分鐘還沒回應 {}", svc.name, models_url(base)))
}

/// 按下生成前：關掉繪匣自己開的本機服務（整棵程序樹），回傳關了幾個
pub fn release() -> usize {
    COMFY_CLEAR.store(false, Ordering::SeqCst);
    let kids: Vec<(String, Child)> = CHILDREN.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|k| k.drain().collect()).unwrap_or_default();
    let mut n = 0;
    for (base, mut child) in kids {
        if !matches!(child.try_wait(), Ok(None)) {
            continue;
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()])
                .stdout(Stdio::null()).stderr(Stdio::null())
                .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW).status();
        }
        let _ = child.kill();
        let _ = child.wait();
        eprintln!("[本機模型] 生圖前關掉 {base}");
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_ignores_case_and_trailing_slash() {
        register(vec![("http://127.0.0.1:8080/v1/".into(), LocalSvc { name: "Strata".into(), launch: String::new(), strata: None })]);
        assert!(lookup("HTTP://127.0.0.1:8080/v1").is_some());
        assert!(lookup("https://api.deepseek.com/v1").is_none());
        assert_eq!(models_url("http://127.0.0.1:8080/v1"), "http://127.0.0.1:8080/v1/models");
        assert_eq!(release(), 0, "沒開過的不關");
    }

    #[tokio::test]
    async fn strata_switch_and_busy() {
        use axum::{Json, Router, routing::{get, post}};
        use std::sync::Arc;
        let state = Arc::new(Mutex::new(json!({"service":"strata","model":"qwen","loaded":true,
            "auto_load":false,"activity":{"in_flight":0}})));
        let status = state.clone();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut app = Router::new().route("/v1/status", get(async move || Json(status.lock().unwrap().clone())));
        for (path, loaded) in [("/v1/load", true), ("/v1/unload", false)] {
            let calls = calls.clone();
            let state = state.clone();
            app = app.route(path, post(async move |Json(body): Json<serde_json::Value>| {
                assert_eq!(body, json!({"model":"qwen"}));
                calls.lock().unwrap().push(path);
                state.lock().unwrap()["loaded"] = json!(loaded);
                Json(json!({"loaded":loaded}))
            }));
        }
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let r = crate::pe::Remote {base:format!("http://{}/v1/",socket.local_addr().unwrap()), key:None,
            model:"qwen".into(), api:true, provider:"strata".into()};
        let server = tokio::spawn(async move {axum::serve(socket, app).await.unwrap()});
        strata_control(&r, false).await.unwrap();
        strata_control(&r, false).await.unwrap();
        state.lock().unwrap()["auto_load"] = json!(true);
        strata_control(&r, true).await.unwrap();
        assert_eq!(calls.lock().unwrap().len(), 1);
        state.lock().unwrap()["auto_load"] = json!(false);
        strata_control(&r, true).await.unwrap();
        state.lock().unwrap()["activity"]["in_flight"] = json!(1);
        assert!(strata_control(&r, false).await.is_err());
        state.lock().unwrap()["model"] = json!("different");
        assert!(strata_control(&r, false).await.unwrap_err().contains("不同"));
        assert_eq!(*calls.lock().unwrap(), ["/v1/unload","/v1/load"]);
        assert!(!strata_base("http://localhost.example.org/v1"));
        server.abort();
    }
}
