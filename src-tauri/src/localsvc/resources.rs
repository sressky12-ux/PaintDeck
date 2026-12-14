//! 本機助手與生圖交接。保留常駐只適用於可估算的本機靜態圖，明確選擇的 Strata 自動卸載仍優先。
use serde_json::{json, Value};
use std::sync::Mutex;
const G: u64 = 1024 * 1024 * 1024;
static LAST: Mutex<Option<Value>> = Mutex::new(None);

pub fn mode(s: Option<&str>) -> &'static str {
    match s {
        Some("fast") => "fast",
        Some("low") => "low",
        _ => "balanced",
    }
}
pub fn last() -> Value {
    LAST.lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or(Value::Null)
}
fn decide(
    stats: &Value,
    mode: &str,
    model: Option<u64>,
    batch: i64,
    pixels: i64,
) -> (bool, &'static str) {
    if mode == "low" {
        return (false, "low");
    }
    let Some(bytes) = model.filter(|n| *n > 0) else {
        return (false, "unknown_model");
    };
    if batch > 2 || !(1..=1600 * 1200).contains(&pixels) {
        return (false, "large_job");
    }
    let Some(dev) = stats["devices"]
        .as_array()
        .and_then(|ds| ds.iter().find(|d| d["type"] == "cuda"))
    else {
        return (false, "unknown_gpu");
    };
    let free = dev["vram_free"]
        .as_u64()
        .unwrap_or(0)
        .saturating_sub(dev["torch_vram_free"].as_u64().unwrap_or(0));
    let ram = stats["system"]["ram_free"].as_u64().unwrap_or(0);
    let (gpu_margin, ram_margin) = if mode == "fast" { (5, 5) } else { (8, 9) };
    if ram < bytes.saturating_add(ram_margin * G) {
        return (false, "ram");
    }
    if free < bytes.saturating_add((gpu_margin + batch.saturating_sub(1).max(0) as u64) * G) {
        return (false, "vram");
    }
    (true, "enough")
}
pub async fn plan(
    comfy: &crate::comfy::Comfy,
    mode: &str,
    model: Option<u64>,
    batch: i64,
    pixels: i64,
) -> bool {
    let (keep, reason) = if mode == "low" || model.is_none() {
        decide(&Value::Null, mode, model, batch, pixels)
    } else {
        let stats = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            comfy.get("/system_stats"),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(Value::Null);
        decide(&stats, mode, model, batch, pixels)
    };
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(json!({"mode":mode,"reason":reason,"keep":keep}));
    keep
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_blind_retention() {
        let mut stats = json!({"devices":[{"type":"cuda","vram_free":10*G,"torch_vram_free":0}],"system":{"ram_free":21*G}});
        let run = |s: &Value, m| decide(s, m, Some(3 * G), 1, 1024 * 1024);
        assert_eq!(run(&stats, "fast"), (true, "enough"));
        assert_eq!(run(&stats, "balanced"), (false, "vram"));
        assert_eq!(run(&stats, "low"), (false, "low"));
        assert_eq!(run(&Value::Null, "fast"), (false, "unknown_gpu"));
        stats["devices"][0]["vram_free"] = json!(20 * G);
        assert_eq!(run(&stats, "balanced"), (true, "enough"));
        assert!(!decide(&stats, "fast", None, 1, 1024 * 1024).0);
        assert!(!decide(&stats, "fast", Some(G), 1, 2048 * 2048).0);
        stats["system"]["ram_free"] = json!(2 * G);
        assert_eq!(run(&stats, "fast"), (false, "ram"));
    }
}
