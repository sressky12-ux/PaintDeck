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

pub const GGUF: PluginSpec = PluginSpec {
    label: "ComfyUI-GGUF",
    repo: "https://github.com/city96/ComfyUI-GGUF",
    commit: "6ea2651e7df66d7585f6ffee804b20e92fb38b8a",
    dir: "ComfyUI-GGUF",
    probe_node: "UnetLoaderGGUF",
};
pub const SELFLIFT: PluginSpec = PluginSpec {
    label: "SelfLiftH3Sampler",
    repo: "https://github.com/estebencalcina/ComfyUI-H3-SelfLift-Unified-v4",
    commit: "4fef64edcb0d4766b4f6fc1b229e90a38492abb9",
    dir: "SelfLiftH3Sampler",
    probe_node: "SelfLiftH3Sampler",
};
pub const H3HQ: PluginSpec = PluginSpec {
    label: "Comfyui_Minimax_h3_latent_Upscaler",
    repo: "https://github.com/LBH-123-AI/Comfyui_Minimax_h3_latent_Upscaler",
    commit: "40316cf008b2fd8663263270669eb4da23f89d2c",
    dir: "Comfyui_Minimax_h3_latent_Upscaler",
    probe_node: "MinimaxH3LatentUpscaler3D",
};
pub fn lookup(kind: &str) -> Option<&'static PluginSpec> {
    match kind {
        "gguf" => Some(&GGUF),
        "selflift" => Some(&SELFLIFT),
        "h3hq" => Some(&H3HQ),
        "steppe" => Some(&STEPPE),
        "artist_mixer" => Some(&ARTIST_MIXER),
        _ => None,
    }
}

fn node_dir(app: &Shared, spec: &PluginSpec) -> PathBuf {
    app.paths.comfy_root.join("custom_nodes").join(spec.dir)
}

async fn node_loaded(app: &Shared, probe_node: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(&format!("{}/object_info/{probe_node}", app.comfy.url()))
    else {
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
    let (installed, head) =
        blocking(move || (dir.join("__init__.py").is_file(), installed_commit(&dir))).await;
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
pub async fn status(
    State(app): State<Shared>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> ApiResult {
    let audit = if q.get("audit").is_some_and(|v| v == "1") && !app.comfy.is_remote() {
        app.comfy
            .object_info_all()
            .await
            .ok()
            .map(|info| feature_status(&info))
    } else {
        None
    };
    let online = app.comfy.live().online;
    let matting=if online && audit.is_some(){
        app.comfy.get("/snapref_moss/status").await.ok().map(|v|{
            let m=&v["matting"];
            json!({"onnxruntime":m["onnxruntime"].as_bool(),"model":m["model"].as_bool()})
        })
    } else {None};
    let (steppe, artist_mixer) = tokio::join!(
        one_status(&app, &STEPPE, online),
        one_status(&app, &ARTIST_MIXER, online),
    );
    ok(json!({
        "online": online,
        "remote": app.comfy.is_remote(),
        "audit":audit,"matting":matting,
        "steppe": steppe,
        "artist_mixer": artist_mixer,
    }))
}

const UPSCALE_SIZE: u64 = 690592672;
const UPSCALE_SHA: &str = "043e5a48e161610ef6c3ea974645220354d06fa618abca15f76d084812eb55c2";
const UPSCALE_URL:&str="https://huggingface.co/LBH-123-AI/Minimax_h3_latent_Upscaler/resolve/ac1ced10fad08fc720546129b2470cbc1d9979dc/minimax_h3_latent_upscaler_3d_conv_v1/minimax_h3_latent_upscaler_3d_conv_v1_fp16.safetensors";

async fn ensure_upscaler(root: &std::path::Path) -> Result<bool, String> {
    let file = root
        .join("models/latent_upscale_models")
        .join(crate::h3::UPSCALER);
    if file.exists() {
        return blocking(move || {
            if file.metadata().is_ok_and(|m| m.len() == UPSCALE_SIZE)
                && crate::setup::sha256_file(&file)
                    .is_ok_and(|s| s.eq_ignore_ascii_case(UPSCALE_SHA))
            {
                Ok(false)
            } else {
                Err("同名 H3 放大權重與清單不符，未覆寫。請先移走舊檔再補裝".into())
            }
        })
        .await;
    }
    tokio::fs::create_dir_all(file.parent().unwrap())
        .await
        .map_err(|e| e.to_string())?;
    super::api_models::download_wait(
        UPSCALE_URL.into(),
        file,
        UPSCALE_SIZE,
        Some(UPSCALE_SHA.into()),
    )
    .await?;
    Ok(true)
}

async fn install_extra(
    root: PathBuf,
    spec: &'static PluginSpec,
    loaded: bool,
    python: Option<PathBuf>,
) -> Result<bool, String> {
    let video = spec.dir != GGUF.dir;
    let weight = if video {
        ensure_upscaler(&root).await?
    } else {
        false
    };
    if loaded {
        return Ok(weight);
    }
    let dest = root.join("custom_nodes").join(spec.dir);
    blocking(move || {
        if !video {
            let py = python.ok_or("找不到此 ComfyUI 的 Python，請到安裝設定指定正確的環境")?;
            crate::setup::ensure_gguf_packages(&py)?;
        }
        if dest.exists() {
            if installed_commit(&dest).as_deref() == Some(spec.commit) {
                return Ok(weight);
            }
            return Err(format!(
                "已有 {}，未覆寫。請先重開 ComfyUI 檢查現有版本",
                spec.dir
            ));
        }
        std::fs::create_dir_all(dest.parent().unwrap()).map_err(|e| e.to_string())?;
        super::plugin_archive::install(&dest, spec.repo, spec.commit)
    })
    .await
}

/// POST /api/plugins/{kind}/install → {installed, fresh, restart}
pub async fn install(State(app): State<Shared>, UrlPath(kind): UrlPath<String>) -> ApiResult {
    static INSTALLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _g = INSTALLING.lock().await;
    let spec = lookup(&kind).ok_or_else(|| bad(format!("未知的外掛：{kind}")))?;
    if app.comfy.is_remote() {
        return Err(bad(format!(
            "現在連的是雲端 ComfyUI：{} 只能裝在本機 ComfyUI",
            spec.label
        )));
    }
    if matches!(kind.as_str(), "gguf" | "selflift" | "h3hq") {
        let loaded = app.comfy.live().online && node_loaded(&app, spec.probe_node).await;
        let root = app.paths.comfy_root.clone();
        let python = if kind == "gguf" && !loaded {
            crate::setup::comfy_layout(&root)
                .map(|l| crate::setup::versions::selected(&l).unwrap_or(l).python)
        } else {
            None
        };
        let fresh = install_extra(root, spec, loaded, python)
            .await
            .map_err(bad)?;
        return ok(json!({"installed":true,"fresh":fresh,"restart":fresh||!loaded}));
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

// 僅輸出本機功能的布林值，不把節點傳來的路徑或設定寫入回報。
fn feature_status(info: &Value) -> Value {
    let all = |keys: &[&str]| keys.iter().all(|k| info[*k].is_object());
    json!({
        "core":all(&["UNETLoader","CLIPLoader","VAELoader","KSampler","SaveImage"]),
        "anima":all(&["AnimaLLLiteApply","ModelPatchLoader","SnapRefSimple"]),
        "moss":all(&["MOSSImageControl","TextEncodeMOSSImageEdit","SnapRefMoss"]),
        "moss_v4":crate::graphs::moss_v4_available(&info["SnapRefMoss"]),
        "moss4":all(&["AnimaMOSS4BCLIPLoader"]),
        "qwen":all(&["TextEncodeQwenImage21","ZImageFunControlnet"]),
        "pose":all(&["SDPoseKeypointExtractor","SDPoseDrawKeypoints","SAM3_Detect"]),
        "depth":all(&["LoadDA3Model","DA3Inference","DA3Render"]),
        "h3image":all(&["MiniMaxH3ImageConditioning"]),
        "comic":all(&["AnimaHeadCrop","AnimaHeadStitch"]),
        "prompt":all(&["AnimaPromptEnhance","AnimaPromptEdit"]),
        "h3refs":all(&["AnimaH3AddRefLatents"]),
        "h3chain":all(&["H3ContinuousStartV14","H3ContinuousContinueV14","H3ContinuousStitchOutputV14"]),
        "h3chunk":all(&["MiniMaxChunkFeedForward"]),
        "h3hq":all(&["MinimaxH3LatentUpscaler3D"]),
        "refmod":all(&["MiniMaxH3RefModExtract","MiniMaxH3RefModsLoader","MiniMaxH3RefModApply"]),
        "selflift":all(&["SelfLiftH3Sampler"]),
        "gguf":all(&["UnetLoaderGGUF"]),
        "h3weight":([("SelfLiftH3Sampler","upscaler_model"),("MinimaxH3LatentUpscaler3D","model_name")].iter().any(|&(node,key)|{
            let input=&info[node]["input"]["required"][key];
            input[0].as_array().or_else(||input[1]["options"].as_array()).is_some_and(|a|a.iter().any(|s|s.as_str()==Some(crate::h3::UPSCALER)))
        }))
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_node_set() {
        let r = feature_status(
            &json!({"SnapRefMoss":{},"MOSSImageControl":{},"MiniMaxH3ImageConditioning":{}}),
        );
        assert_eq!(r["moss"], false);
        assert_eq!(r["h3image"], true);
        assert_eq!(r.as_object().unwrap().len(), 19);
        assert_eq!(r["moss_v4"],false);
        assert_eq!(r["h3weight"], false);
        let r = feature_status(
            &json!({"MinimaxH3LatentUpscaler3D":{"input":{"required":{"model_name":["COMBO",{"options":[crate::h3::UPSCALER]}]}}}}),
        );
        assert_eq!(r["h3weight"], true);
    }
    #[test]
    #[ignore = "限新建驗收環境；會下載外掛和 H3 權重"]
    fn clean_extras() {
        let root = PathBuf::from(std::env::var_os("PD_CLEAN_ROOT").unwrap())
            .canonicalize()
            .unwrap();
        assert!(
            root.ends_with("PD-clean-1223/ComfyUI")
                || root.ends_with("PD-port46-1223/ComfyUI_windows_portable/ComfyUI")
        );
        assert!(root.join("main.py").is_file());
        let py = crate::setup::comfy_layout_with(&root, &crate::setup::PyOpt::default())
            .unwrap()
            .python;
        assert!(py.is_file());
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for spec in [&GGUF, &SELFLIFT, &H3HQ] {
                install_extra(root.clone(), spec, false, Some(py.clone()))
                    .await
                    .unwrap();
                let dest = root.join("custom_nodes").join(spec.dir);
                assert_eq!(installed_commit(&dest).as_deref(), Some(spec.commit));
                assert!(!install_extra(root.clone(), spec, true, None).await.unwrap());
            }
        });
        let dir = root.join("custom_nodes").join(crate::refmod::DIR);
        if !dir.exists() {
            super::super::plugin_archive::install(&dir, crate::refmod::REPO, crate::refmod::COMMIT)
                .unwrap();
        }
        assert_eq!(
            installed_commit(&dir).as_deref(),
            Some(crate::refmod::COMMIT)
        );
    }
    #[test]
    fn lookup_known_plugins() {
        assert_eq!(lookup("steppe").map(|p| p.dir), Some("ComfyUI-Steppe"));
        assert_eq!(
            lookup("artist_mixer").map(|p| p.dir),
            Some("Anima-Artist-Mixer")
        );
        assert!(lookup("unknown").is_none());
    }
}
