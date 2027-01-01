//! Build a native local Tela reference, not a ComfyUI LoRA or a hosted training job.
use super::{
    ACTIVE, ApiResult, Duration, ENGINE, IntoResponse, Json, Ordering, Reset, SWAP, Shared, bad,
    blocking, cmd, internal, jobs, json, models, picture, root, run,
};
use serde::Deserialize;
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    label: String,
    files: Vec<String>,
    #[serde(default)]
    device: u8,
}
impl Spec {
    fn validate(&self) -> Result<(), String> {
        if self.label.is_empty()
            || self.label.chars().count() > 32
            || !self
                .label
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
            || !self.label.starts_with(char::is_alphanumeric)
        {
            return Err("角色名稱請用 1 到 32 個中英文字或數字，可用 - 或 _ 分隔".into());
        }
        if self.device > 63
            || !(1..=9).contains(&self.files.len())
            || self.files.iter().any(|x| !picture(x))
            || self.files.iter().collect::<HashSet<_>>().len() != self.files.len()
        {
            return Err("請在人物與服裝選 1 到 9 張不同的本機參考圖，並確認 GPU 編號".into());
        }
        Ok(())
    }
}

fn plain(path: &Path, dir: bool) -> bool {
    let Ok(m) = path.symlink_metadata() else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    if dir { m.is_dir() } else { m.is_file() }
}
fn destination(base: &Path) -> Result<PathBuf, String> {
    let path = base.join("refmods");
    // The configured model root may itself be a mount. Never follow a redirected child.
    if !path.try_exists().map_err(|e| e.to_string())? {
        std::fs::create_dir(&path).map_err(|e| format!("無法建立 RefMod 資料夾：{e}"))?;
    }
    if !plain(&path, true) {
        return Err("RefMod 目錄不是一般資料夾".into());
    }
    Ok(path)
}
fn publish(src: &Path, dst: &Path) -> Result<(), String> {
    if !plain(src, false) {
        return Err("Tela 沒有產生角色檔".into());
    }
    let mut head = [0u8; 9];
    let mut f = std::fs::File::open(src).map_err(|e| e.to_string())?;
    f.read_exact(&mut head)
        .map_err(|_| "RefMod 檔案不完整".to_string())?;
    let len = u64::from_le_bytes(head[..8].try_into().unwrap());
    if head[8] != b'{'
        || !(2..=100_000_000).contains(&len)
        || f.metadata().map_err(|e| e.to_string())?.len() <= 8 + len
    {
        return Err("RefMod 檔案格式或長度有誤".into());
    }
    drop(f);
    // Both names are on the same volume. Expose only the completed bundle, never replace an existing file.
    tempfile::TempPath::try_from_path(src)
        .map_err(|e| e.to_string())?
        .persist_noclobber(dst)
        .map_err(|e| format!("無法存入本機角色庫：{e}"))
}
async fn encode(app: &Shared, spec: Spec) -> Result<String, String> {
    let home = root(app);
    let env = crate::tela::model_env(&home, &models(app));
    let output = destination(&env[0].1)?;
    let mut refs = Vec::new();
    for name in &spec.files {
        let p = app.paths.input.join(name);
        if !plain(&p, false) {
            return Err("找不到原始人物圖，請重新選取".into());
        }
        refs.push(format!("{}:1mp", p.to_string_lossy()));
    }
    let name = format!(
        "pd-{}-{:012x}.safetensors",
        spec.label,
        rand::random::<u64>() >> 16
    );
    let temp = tempfile::Builder::new()
        .prefix(".pd-ref-")
        .tempdir_in(&output)
        .map_err(|e| e.to_string())?;
    let wd = temp.path();
    let file = wd.join("character.safetensors");
    let mut c = cmd(&crate::tela::exe(&home), wd);
    c.envs(env)
        .env("TEMP", wd)
        .env("TMP", wd)
        .stderr(Stdio::null())
        .arg("refmod");
    for r in refs {
        c.arg("--ref").arg(r);
    }
    c.args([
        "--name",
        &spec.label,
        "--concept",
        "character",
        "--retention",
        "fully_preserved",
        "--device",
        &spec.device.to_string(),
        "--dtype",
        "f16",
        "-o",
    ])
    .arg(&file);
    jobs::cool().await;
    if app.comfy.live().online {
        tokio::time::timeout(
            Duration::from_secs(8),
            app.comfy
                .post("/free", &json!({"unload_models":true,"free_memory":true})),
        )
        .await
        .map_err(|_| "ComfyUI 沒有回應".to_string())?
        .map_err(|e| e.to_string())?;
    }
    tokio::time::timeout(Duration::from_secs(600), run(&mut c, "建立 RefMod"))
        .await
        .map_err(|_| "建立 RefMod 超過十分鐘，已停止".to_string())?
        .map_err(|_| {
            "建立角色失敗：請確認 Tela 支援 refmod、H3 編碼器完整、顯存夠用".to_string()
        })?;
    let dst = output.join(&name);
    blocking(move || {
        let _tmp = temp;
        publish(&file, &dst)
    })
    .await?;
    Ok(name)
}
pub(super) async fn build(app: Shared, body: serde_json::Value) -> ApiResult {
    let spec: Spec = serde_json::from_value(body).map_err(|_| bad("角色輸入格式不符"))?;
    spec.validate().map_err(bad)?;
    if !crate::tela::exe(&root(&app)).is_file() {
        return Err(bad("請先安裝本機 Tela"));
    }
    let permit = app
        .comfy
        .gpu_gate
        .clone()
        .try_write_owned()
        .map_err(|_| bad("顯卡正在使用中，請稍後再建角色"))?;
    if !jobs::confirmed_idle(&app).await.map_err(bad)? {
        return Err(bad("ComfyUI 有工作，請稍後再建角色"));
    }
    {
        let mut engine = ENGINE.lock().unwrap();
        let active = ACTIVE.lock().unwrap();
        if engine.is_some() || active.is_some() || jobs::has_jobs() || SWAP.load(Ordering::SeqCst) {
            return Err(bad("請等拍攝、排隊和引擎更新結束後再建角色"));
        }
        *engine = Some("正在編碼本機角色 RefMod".into());
        SWAP.store(true, Ordering::SeqCst);
    }
    // Closing a browser tab must not unlock the GPU while an encoder still runs.
    let file = tokio::spawn(async move {
        let _permit = permit;
        let _reset = Reset;
        encode(&app, spec).await
    })
    .await
    .map_err(|e| internal(e.to_string()))?
    .map_err(bad)?;
    Ok(Json(json!({"file":file})).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_character_inputs() {
        let mut p = Spec {
            label: "雨夜-A_1".into(),
            files: vec!["h3_abcdef.png".into()],
            device: 0,
        };
        assert!(p.validate().is_ok());
        for name in ["", "../x", "bad:1", "--flag", "a/b", "a b", "@c"] {
            p.label = name.into();
            assert!(p.validate().is_err());
        }
        p.label = "Mei".into();
        for key in ["../h3_ae.png", "h3_ae.png:1mp", "h3_ae.mp4", "C:/x.png"] {
            p.files = vec![key.into()];
            assert!(p.validate().is_err());
        }
        p.files = vec!["h3_ab.png".into(); 2];
        assert!(p.validate().is_err());
        p.files = (0..10).map(|i| format!("h3_{i}.webp")).collect();
        assert!(p.validate().is_err());
    }
    #[test]
    fn reject_corrupt_and_no_overwrite() {
        let tmp = tempfile::tempdir().unwrap();
        let out = destination(tmp.path()).unwrap();
        let src = tmp.path().join("stage");
        let dst = out.join("file.safetensors");
        std::fs::write(&src, b"short").unwrap();
        assert!(publish(&src, &dst).is_err());
        assert!(!dst.exists());
        std::fs::write(&src, b"\x02\0\0\0\0\0\0\0{}1234").unwrap();
        publish(&src, &dst).unwrap();
        std::fs::write(&src, b"\x02\0\0\0\0\0\0\0{}5678").unwrap();
        assert!(publish(&src, &dst).is_err());
        assert!(std::fs::read(dst).unwrap().ends_with(b"1234"));
    }
}
