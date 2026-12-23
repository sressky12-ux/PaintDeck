use super::{api_models, bad, blocking, ok, ApiResult, Body, Shared};
use crate::setup::{
    self,
    versions::{self, Release},
};
use axum::extract::State;
use serde_json::{json, Value};

async fn latest(r: &Release) -> Result<Release, String> {
    let c = reqwest::Client::builder()
        .proxy(crate::net::proxy())
        .user_agent("PaintDeck")
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .map_err(|e| e.to_string())?;
    let response = c
        .get(versions::LATEST)
        .send()
        .await
        .and_then(|v| v.error_for_status())
        .map_err(|e| format!("GitHub 查詢失敗：{e}"))?;
    let j: Value = response.json().await.map_err(|e| e.to_string())?;
    r.latest(&j)
}
pub async fn manage(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let prefs = setup::PyOpt::prefs();
    if !cfg!(windows) || app.comfy.is_remote() || prefs.external || !prefs.python.is_empty() {
        return Err(bad(
            "版本切換僅適用繪匣管理的本機 Windows 免安裝版。外部環境請沿用原更新工具。",
        ));
    }
    let base = setup::comfy_layout_with(&app.paths.comfy_root, &prefs)
        .filter(|l| l.portable)
        .ok_or_else(|| bad("此環境不是官方免安裝版，請使用原更新工具。"))?;
    let action = b["action"].as_str().unwrap_or("");
    let id = b["version"].as_str().unwrap_or("");
    if action == "status" {
        return ok(versions::status(&base));
    }
    let _guard = BUSY.try_lock().map_err(|_| bad("其他版本作業進行中"))?;
    if action == "select" {
        versions::select(&base, id).map_err(bad)?;
        return ok(versions::status(&base));
    }
    let stable = Release::stable(&base).map_err(bad)?;
    if action == "check" {
        let r = latest(&stable).await.map_err(bad)?;
        return ok(json!({"version":r.version,"bytes":r.bytes}));
    }
    if action != "download" {
        return Err(bad("未知的版本操作"));
    }
    let r = if id == stable.version {
        stable
    } else {
        latest(&stable).await.map_err(bad)?
    };
    if r.version != id {
        return Err(bad("官方版本已更新，請重新查詢"));
    }
    let archive = r.archive(&base);
    if !archive.exists() {
        tokio::fs::create_dir_all(archive.parent().unwrap())
            .await
            .map_err(|e| bad(e.to_string()))?;
        api_models::download_wait(r.url.clone(), archive.clone(), r.bytes, Some(r.sha.clone()))
            .await
            .map_err(bad)?;
    }
    let l = base.clone();
    blocking(move || versions::install(&l, &r, &archive))
        .await
        .map_err(bad)?;
    ok(versions::status(&base))
}
