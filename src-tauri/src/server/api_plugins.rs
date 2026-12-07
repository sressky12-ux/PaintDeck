//! ComfyUI 選用外掛狀態查詢與一鍵釘版安裝：
//! - ComfyUI-Steppe（一步 2x/4x 潛空間放大，支援 Wan 2.1 VAE 與 FLUX.2 VAE）
//! - Anima-Artist-Mixer（Anima 跨注意力多畫師融合）
use super::api_refmod::{clone_pinned, installed_commit};
use super::{bad, blocking, ok, ApiResult, Shared};
use axum::extract::{Path as UrlPath, State};
use serde_json::{json, Value};
use std::path::PathBuf;

pub struct PluginSpec {
    pub label: &'static str,
    pub repo: &'static str,
    pub commit: &'static str,
    pub dir: &'static str,
    pub probe_node: &'static str,
}

pub const STEPPE: PluginSpec = PluginSpec {
    label: "ComfyUI-Steppe（一步潛空間放大）",
    repo: "https://github.com/tensorforger/ComfyUI-Steppe",
    commit: "9026b4b80e79a84ee7fdc5830d1d89607c659a25",
    dir: "ComfyUI-Steppe",
    probe_node: "SteppeUpscaleLatent",
};

pub const ARTIST_MIXER: PluginSpec = PluginSpec {
    label: "Anima-Artist-Mixer（畫師混合器）",
    repo: "https://github.com/An1X3R/Anima-Artist-Mixer",
    commit: "6e83084b20f82ffbc001d4ff280c38e3a3675f29",
    dir: "Anima-Artist-Mixer",
    probe_node: "AnimaArtistCrossAttn",
};

pub fn lookup(kind: &str) -> Option<&'static PluginSpec> {
    match kind {
        "steppe" => Some(&STEPPE),
        "artist_mixer" => Some(&ARTIST_MIXER),
        _ => None,
    }
}

fn node_dir(app: &Shared, spec: &PluginSpec) -> PathBuf {
    app.paths.comfy_root.join("custom_nodes").join(spec.dir)
}

async fn node_loaded(app: &Shared, probe_node: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(&format!("{}/object_info/{probe_node}", app.comfy.url())) else {
        return false;
    };
    match app.comfy.forward(reqwest::Method::GET, url, None).await {
        Ok((200, _, bytes)) => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| v.get(probe_node).cloned())
            .is_some(),
        _ => false,
    }
}

async fn one_status(app: &Shared, spec: &'static PluginSpec, online: bool) -> Value {
    let dir = node_dir(app, spec);
    let (installed, head) = blocking(move || (dir.join("__init__.py").is_file(), installed_commit(&dir))).await;
    let loaded = online && node_loaded(app, spec.probe_node).await;
    json!({
        "installed": installed,
        "same": head.as_deref() == Some(spec.commit),
        "loaded": loaded,
        "repo": spec.repo,
        "commit": spec.commit,
        "dir": spec.dir,
    })
}

/// GET /api/plugins/status → {online, remote, steppe: {...}, artist_mixer: {...}}
pub async fn status(State(app): State<Shared>) -> ApiResult {
    let online = app.comfy.live().online;
    let (steppe, artist_mixer) = tokio::join!(
        one_status(&app, &STEPPE, online),
        one_status(&app, &ARTIST_MIXER, online),
    );
    ok(json!({
        "online": online,
        "remote": app.comfy.is_remote(),
        "steppe": steppe,
        "artist_mixer": artist_mixer,
    }))
}

/// POST /api/plugins/{kind}/install → {installed, fresh, restart}
pub async fn install(State(app): State<Shared>, UrlPath(kind): UrlPath<String>) -> ApiResult {
    static INSTALLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _g = INSTALLING.lock().await;
    let spec = lookup(&kind).ok_or_else(|| bad(format!("未知的外掛：{kind}")))?;
    if app.comfy.is_remote() {
        return Err(bad(format!("現在連的是雲端 ComfyUI：{} 只能裝在本機 ComfyUI", spec.label)));
    }
    let dest = node_dir(&app, spec);
    let fresh = blocking(move || clone_pinned(&dest, spec.repo, spec.commit, spec.dir))
        .await
        .map_err(bad)?;
    let loaded = app.comfy.live().online && node_loaded(&app, spec.probe_node).await;
    ok(json!({
        "installed": true,
        "fresh": fresh,
        "restart": fresh || !loaded,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_known_plugins() {
        assert_eq!(lookup("steppe").map(|p| p.dir), Some("ComfyUI-Steppe"));
        assert_eq!(lookup("artist_mixer").map(|p| p.dir), Some("Anima-Artist-Mixer"));
        assert!(lookup("unknown").is_none());
    }
}
