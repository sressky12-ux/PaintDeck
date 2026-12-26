//! 片場預設組：整份存成 <資料>\film-presets.json。內容由前端決定，這裡只管名字、大小和不弄壞檔案。
use super::{bad, blocking, internal, ok, ApiResult, Body, Shared};
use axum::extract::State;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{io::ErrorKind, path::Path, sync::Mutex};

/// 送來的整份上限
pub const MAX_BYTES: usize = 512 * 1024;
static WRITE: Mutex<()> = Mutex::new(());

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Presets {
    items: Vec<Preset>,
    #[serde(default)]
    default: Option<String>,
}
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preset {
    name: String,
    setup: Map<String, Value>,
}

fn check(p: &Presets) -> Result<(), String> {
    if p.items.len() > 200 {
        return Err("預設組最多 200 組".into());
    }
    let mut names = std::collections::HashSet::new();
    for i in &p.items {
        if !(1..=60).contains(&i.name.chars().count()) || i.name.trim() != i.name || i.name.chars().any(char::is_control) {
            return Err("預設組的名字要 1～60 字，前後不留空白".into());
        }
        if !names.insert(i.name.as_str()) {
            return Err(format!("預設組的名字重複：{}", i.name));
        }
    }
    if p.default.as_deref().is_some_and(|d| !names.contains(d)) {
        return Err("預設的那一組不在清單裡".into());
    }
    Ok(())
}

/// 沒有檔案＝還沒存過；讀不到或壞掉一律報錯，當成空的會讓下一次儲存蓋掉使用者的資料
fn read(file: &Path) -> Result<Presets, String> {
    let bytes = match std::fs::read(file) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Presets::default()),
        Err(e) => return Err(format!("讀不到預設組 {}：{e}", file.display())),
    };
    let p: Presets = serde_json::from_slice(&bytes).map_err(|e| format!("預設組檔案壞了，請先修好或移走 {}：{e}", file.display()))?;
    check(&p).map_err(|e| format!("預設組檔案 {} 內容不對：{e}", file.display()))?;
    Ok(p)
}

fn write(file: &Path, p: &Presets) -> Result<(), String> {
    check(p)?;
    let bytes = serde_json::to_vec(p).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("預設組整份最多 512KB".into());
    }
    let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    read(file)?;
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| format!("預設組寫不進去：{e}"))?;
    crate::install_fs::rename(&tmp, file).map_err(|e| format!("預設組存檔失敗：{e}"))
}

pub async fn get(State(app): State<Shared>) -> ApiResult {
    let file = app.paths.data.join("film-presets.json");
    let p = blocking(move || read(&file)).await.map_err(internal)?;
    ok(json!(p))
}

pub async fn put(State(app): State<Shared>, Body(v): Body) -> ApiResult {
    let p: Presets = serde_json::from_value(v).map_err(|e| bad(format!("預設組格式不對：{e}")))?;
    let file = app.paths.data.join("film-presets.json");
    let p = blocking(move || write(&file, &p).map(|()| p)).await.map_err(bad)?;
    ok(json!(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn presets(v: Value) -> Presets {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn round_trip_and_rules() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("film-presets.json");
        assert_eq!(read(&f).unwrap(), Presets::default());
        let p = presets(json!({"items":[{"name":"長鏡","setup":{"z":1,"a":[2]}},{"name":"快拍","setup":{}}],"default":"長鏡"}));
        write(&f, &p).unwrap();
        assert_eq!(read(&f).unwrap(), p);
        assert!(!d.path().join("film-presets.json.tmp").exists());
        for bad in [
            json!({"items":[{"name":"","setup":{}}]}),
            json!({"items":[{"name":" 空白 ","setup":{}}]}),
            json!({"items":[{"name":"字".repeat(61),"setup":{}}]}),
            json!({"items":[{"name":"同","setup":{}},{"name":"同","setup":{}}]}),
            json!({"items":[],"default":"沒有"}),
            json!({"items":(0..201).map(|i| json!({"name":i.to_string(),"setup":{}})).collect::<Vec<_>>()}),
            json!({"items":[{"name":"大","setup":{"x":"a".repeat(MAX_BYTES)}}]}),
        ] {
            assert!(write(&f, &presets(bad)).is_err());
        }
        assert!(serde_json::from_value::<Presets>(json!({"items":[{"name":"a","setup":[1]}]})).is_err(), "setup 一定要是物件");
        assert_eq!(read(&f).unwrap(), p, "被拒絕的內容不能動到原檔");
    }

    #[test]
    fn broken_file_is_reported_and_never_overwritten() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("film-presets.json");
        for broken in ["{\"items\":[{\"name\":\"我的", "", "[]", r#"{"items":[],"default":"沒有"}"#] {
            std::fs::write(&f, broken).unwrap();
            assert!(read(&f).is_err(), "{broken}");
            assert!(write(&f, &Presets::default()).is_err());
            assert_eq!(std::fs::read_to_string(&f).unwrap(), broken);
        }
    }
}
