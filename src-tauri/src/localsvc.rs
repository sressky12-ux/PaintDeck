//! 本機的 OpenAI 相容服務（Strata、LM Studio、Ollama…）跟 ComfyUI 搶顯存時的協調（2026-12-09 玩家反饋）。
//! API 頁的連線勾「本機模型」：改寫前叫 ComfyUI 讓出顯存；填了啟動指令的話，服務沒開就由繪匣開、等它好，
//! 按下生成前再把繪匣自己開的那個關掉（Strata 沒有卸載模型的 API，只能關程式）。使用者自己開的不碰。
use crate::comfy::Comfy;
use serde_json::json;
use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct LocalSvc {
    pub name: String,
    /// 啟動指令（整行交給 cmd /C）；空＝繪匣不管開關
    pub launch: String,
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

/// 改寫送出前：是「本機模型」的連線才做事。回傳錯誤＝服務開不起來
pub async fn prepare(base: &str, comfy: &Comfy, http: &reqwest::Client) -> Result<(), String> {
    let Some(svc) = lookup(base) else { return Ok(()) };
    // 1. ComfyUI 讓出顯存（上次讓完到現在還沒生過圖就不用再等）
    if !COMFY_CLEAR.swap(true, Ordering::SeqCst) {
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
            }
            Ok(Err(e)) => eprintln!("[本機模型] ComfyUI /free 失敗：{e}"),
            Err(_) => eprintln!("[本機模型] ComfyUI /free 逾時"),
        }
    }
    // 2. 有啟動指令、服務又沒開：繪匣開起來、等 /models 回應（大模型載入要一陣子）
    if svc.launch.trim().is_empty() || reachable(http, base).await {
        return Ok(());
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
            return Ok(());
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

/// 有沒有繪匣自己開的服務（生圖前要不要等改寫寫完再關）
pub fn has_children() -> bool {
    CHILDREN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|k| !k.is_empty())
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
        register(vec![("http://127.0.0.1:8080/v1/".into(), LocalSvc { name: "Strata".into(), launch: String::new() })]);
        assert!(lookup("HTTP://127.0.0.1:8080/v1").is_some());
        assert!(lookup("https://api.deepseek.com/v1").is_none());
        assert_eq!(models_url("http://127.0.0.1:8080/v1"), "http://127.0.0.1:8080/v1/models");
        assert_eq!(release(), 0, "沒開過的不關");
    }
}
