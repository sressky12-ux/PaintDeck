//! 一鍵檢查。只產生固定狀態、版本數字及計數，不回傳路徑、連線名稱或原始錯誤。
use super::{ok, ApiResult, Shared, VERSION};
use crate::localsvc::resources;
use axum::extract::State;
use serde_json::{json, Value};
use std::time::Duration;

fn numbers(v: &Value) -> Option<String> {
    let text = v.as_str()?;
    let prefix: String = text
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .take(24)
        .collect();
    (!prefix.is_empty()).then_some(prefix)
}
#[cfg(windows)]
fn install_match() -> Option<bool> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let mut buf = [0u16; 32768];
    let mut len = std::mem::size_of_val(&buf) as u32;
    let key: Vec<u16> = "Software\\anima\\繪匣 PaintDeck\0".encode_utf16().collect();
    // Read the NSIS installation directory only. No registry value leaves the process.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            std::ptr::null(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if code != 0 {
        return None;
    }
    let path = String::from_utf16(&buf[..buf.iter().position(|c| *c == 0)?]).ok()?;
    let p = std::env::current_exe().ok()?;
    if p.file_name()? != "anima-app.exe" {
        return None;
    }
    let dir = p.parent()?;
    let root = if dir.join("sq.version").is_file() {
        dir.parent()?
    } else {
        dir
    };
    Some(std::path::Path::new(&path).canonicalize().ok() == Some(root.canonicalize().ok()?))
}
#[cfg(not(windows))]
fn install_match() -> Option<bool> {
    None
}

pub async fn check(State(app): State<Shared>) -> ApiResult {
    let cfg = crate::settings::load(&app.paths.settings);
    let policy = resources::mode(cfg.get("memory_policy").and_then(Value::as_str));
    let (registered, strata, managed) = crate::localsvc::counts();
    let stats = tokio::time::timeout(Duration::from_secs(4), app.comfy.get("/system_stats"))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(Value::Null);
    let sys = &stats["system"];
    let dev = stats["devices"]
        .as_array()
        .and_then(|v| v.iter().find(|d| d["type"] == "cuda").or(v.first()))
        .unwrap_or(&Value::Null);
    let gib = |v: &Value| {
        v.as_u64()
            .map(|b| ((b as f64 / 1073741824.0) * 10.).round() / 10.)
    };
    let disk = crate::maint::disk_usage(&app.paths.output).map(|(free, _)| free / 1073741824);
    let last=app.db.q("SELECT CASE WHEN lower(error) LIKE '%out of memory%' OR lower(error) LIKE '%allocat%' THEN 'memory'
 WHEN lower(error) LIKE '%not found%' OR lower(error) LIKE '%missing%' THEN 'missing'
 WHEN lower(error) LIKE '%space left%' OR lower(error) LIKE '%disk full%' THEN 'disk'
 WHEN lower(error) LIKE '%timeout%' OR lower(error) LIKE '%connection%' THEN 'network'
 ELSE 'other' END AS category FROM jobs WHERE status='error' ORDER BY created DESC LIMIT 1",[]).ok().and_then(|rows|rows.into_iter().next()).and_then(|row|row.get("category").cloned());
    let pe = app.pe.status();
    let update = app.updates.view();
    let local = crate::localsvc::probe().await;
    ok(
        json!({"version":VERSION,"managed_update":update["engine"]=="Velopack","install_match":install_match(),
 "update_warning":update["update_warning"].is_string(),"online":app.comfy.live().online,"stats":sys.is_object(),
 "python":numbers(&sys["python_version"]),"pytorch":numbers(&sys["pytorch_version"]),"comfy":numbers(&sys["comfyui_version"]),
 "cuda":dev["type"]=="cuda","ram_gib":gib(&sys["ram_total"]),"ram_free_gib":gib(&sys["ram_free"]),
 "vram_gib":gib(&dev["vram_total"]),"vram_free_gib":gib(&dev["vram_free"]),"data_free_gib":disk,
 "memory_policy":policy,"last_plan":resources::last(),"last_failure":last,"local_profiles":registered,
 "strata_auto_unload":strata,"managed_local_running":managed,"local_ready":local,"builtin_running":pe["running"]==true,
 "builtin_busy":pe["busy"]==true}),
    )
}
