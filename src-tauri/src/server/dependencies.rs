//! 對照目前執行中節點的可選檔案，而不是只查安裝目錄。
use super::{api_models::models_root, blocking, ok, ApiResult, Body, Shared};
use crate::{comfy, graphs::*, h3, setup};
use axum::extract::State;
use serde_json::{json, Value};
use std::path::Path;

type Need = (&'static str, &'static str, &'static str, String);
fn needs(q: &Value) -> Vec<Need> {
    let f = q["family"].as_str().unwrap_or("");
    let custom = |k: &str, d: &str| {
        q[k].as_str()
            .filter(|n| !n.is_empty())
            .unwrap_or(d)
            .to_owned()
    };
    if let Some(route) = q["pack"].as_str().and_then(setup::capability::recipe) {
        return route.files.iter().filter_map(|path| {
            let (kind, file) = path.split_once('/')?;
            let (node, field, dir) = match kind {
                "diffusion_models" => ("UNETLoader", "unet_name", "diffusion_models"),
                "text_encoders" => ("CLIPLoader", "clip_name", "text_encoders"),
                "vae" => ("VAELoader", "vae_name", "vae"),
                _ => return None,
            };
            Some((node, field, dir, file.to_owned()))
        }).collect();
    }
    // 單獨補權重不要多要求底模的預設編碼器與 VAE。
    if matches!(q["pack"].as_str(),Some("moss_cut"|"h3_hq")) {return vec![];}
    let mut needs = Vec::new();
    if let Some(name) = q["upscaler"].as_str().filter(|s| !s.is_empty()) {
        if let Some(kind) = name.strip_prefix("steppe:") {
            let vae = if kind == "flux2" || kind == "auto" && f == "moss" {
                MOSS_VAE
            } else {
                VAE
            };
            needs.push(("VAELoader", "vae_name", "vae", vae.into()));
        } else {
            needs.push((
                "UpscaleModelLoader",
                "model_name",
                "upscale_models",
                name.into(),
            ));
        }
        if q["refine"] != true {
            return needs;
        }
    }
    let (te, vae) = match f {
        "anima" => (CLIP, VAE),
        "qwen21" => (QWEN21_TE, QWEN21_VAE),
        "krea2" => (KREA2_TE, VAE),
        "moss" if q["moss_te"] == "4b" => {
            needs.push((
                "AnimaMOSS4BCLIPLoader",
                "clip_name",
                "text_encoders",
                MOSS_TE_4B.to_owned(),
            ));
            needs.push((
                "AnimaMOSS4BCLIPLoader",
                "adapter_name",
                "moss_encoder_adapters",
                MOSS_4B_ADAPTER.to_owned(),
            ));
            ("", if q["pack"]=="moss_4b" {""} else {MOSS_VAE})
        }
        "moss" => (MOSS_TE, MOSS_VAE),
        "mmimage" => {
            if let Some(pe) = q["mm_pe"].as_str().filter(|p| !p.is_empty()) {
                needs.push(("CLIPLoader", "clip_name", "text_encoders", pe.to_owned()));
            }
            (h3::TE, MMIMG_VAE)
        },
        "h3" => {
            needs.push(("VAELoader", "vae_name", "vae", h3::AVAE.to_owned()));
            (h3::TE, h3::VAE)
        }
        "sdxl" => {
            for (field, key) in [("clip_name1", "clip_name"), ("clip_name2", "clip_name2")] {
                let n = custom(key, "");
                if !n.is_empty() {
                    needs.push(("DualCLIPLoader", field, "text_encoders", n))
                }
            }
            ("", "")
        }
        _ => return needs,
    };
    if !te.is_empty() {
        needs.push((
            "CLIPLoader",
            "clip_name",
            "text_encoders",
            custom(
                if matches!(f, "mmimage" | "h3") {
                    "mm_te"
                } else {
                    "clip_name"
                },
                te,
            ),
        ))
    }
    let v = custom("vae", vae);
    if !v.is_empty() {
        needs.push(("VAELoader", "vae_name", "vae", v))
    }
    needs
}
fn resolve(name: &str, list: &[String]) -> Option<String> {
    if list.iter().any(|n| n == name) {
        return Some(name.into());
    }
    comfy::match_listed(name, list).or_else(|| comfy::pick_alternative(name, list).ok().flatten())
}
fn disk_status(models: &Path, rel: &str, size: u64, visible: bool, external: bool) -> &'static str {
    if let Ok(md) = models.join(rel).metadata() {
        if md.len() != size {
            return "partial";
        }
        return if visible { "ready" } else { "unloaded" };
    }
    if visible {
        "ready"
    } else if external {
        "unloaded"
    } else {
        "missing"
    }
}
fn feature_file(rel: &str) -> Option<Need> {
    let (kind, file) = rel.split_once('/')?;
    let (node, field, folder) = match kind {
        "model_patches" => ("ModelPatchLoader", "name", "model_patches"),
        "geometry_estimation" if file == DEPTH_MODEL => {
            ("LoadDA3Model", "model_name", "geometry_estimation")
        }
        "checkpoints" => ("CheckpointLoaderSimple", "ckpt_name", "checkpoints"),
        "snapref_moss" => ("SnapRefMoss", "adapter", "snapref_moss"),
        "loras" if file == "snapref_v3_fp8.safetensors" => ("SnapRefSimple", "adapter", "loras"),
        "loras" => ("LoraLoaderModelOnly", "lora_name", "loras"),
        "background_removal" => (
            "LoadBackgroundRemovalModel",
            "bg_removal_name",
            "background_removal",
        ),
        "upscale_models" => ("UpscaleModelLoader", "model_name", "upscale_models"),
        _ => return None,
    };
    Some((node, field, folder, file.to_string()))
}
// 在使用該功能時檢查。若已提供深度與骨架，不必下載照片辨識模型。
fn feature_needs(q: &Value) -> (Vec<Need>, Vec<&'static str>) {
    let mut files = Vec::new();
    let mut nodes = Vec::new();
    let family = q["family"].as_str().unwrap_or("");
    let mut add = |rel: String| {
        if let Some(item) = feature_file(&rel) {
            if !files.contains(&item) {
                files.push(item)
            }
        }
    };
    if q["steppe"] == true
        || q["upscaler"]
            .as_str()
            .is_some_and(|n| n.starts_with("steppe:"))
    {
        nodes.extend(["SteppeLoadUpscaler", "SteppeUpscaleLatent"]);
    }
    if family == "anima" && q["artist_mixer"] == true {
        nodes.extend(["AnimaArtistPack", "AnimaArtistCrossAttn"]);
    }
    if q["reference"] == true {
        match family {
            "anima" => add("loras/snapref_v3_fp8.safetensors".into()),
            "moss" if q["moss_v4"]==true || q["pack"]=="moss_v4" => add(format!("snapref_moss/{SNAPREF_MOSS_ADAPTER}")),
            "moss" => nodes.push("SnapRefMoss"),
            _ => {}
        }
    }
    if family == "anima" {
        for ctrl in q["controls"].as_array().into_iter().flatten() {
            nodes.push("AnimaLLLiteApply");
            add(format!(
                "model_patches/{}",
                lllite(ctrl["type"].as_str().unwrap_or(""))
            ));
            match ctrl["preprocess"].as_str() {
                Some("depth") => {
                    add(format!("geometry_estimation/{DEPTH_MODEL}"));
                    nodes.extend(["DA3Inference", "DA3Render"])
                }
                Some("pose") => {
                    add(format!("checkpoints/{SDPOSE_CKPT}"));
                    add(format!("checkpoints/{SAM3_CKPT}"));
                    nodes.extend([
                        "SAM3_Detect",
                        "SDPoseKeypointExtractor",
                        "SDPoseDrawKeypoints",
                    ])
                }
                _ => {}
            }
        }
    }
    if family == "qwen21" && q["pose"] == true {
        add(format!("model_patches/{POSE_CONTROLNET}"));
        nodes.push("ZImageFunControlnet");
    }
    if family == "moss" && q["moss_control"] == true {
        nodes.push("MOSSImageControl");
        let adapter = q["moss_adapter"].as_str().filter(|s| !s.is_empty()).unwrap_or(MOSS_CONTROL_LORA);
        add(format!("loras/{}", adapter.replace('\\', "/")));
        if q["estimate_depth"] == true {
            add(format!("geometry_estimation/{DEPTH_MODEL}"));
            nodes.extend(["DA3Inference", "DA3Render"])
        }
    }
    if family == "moss" && q["edit"] == true {
        add("loras/moss/moss_edit_chinoll.safetensors".into())
    }
    nodes.sort_unstable();
    nodes.dedup();
    (files, nodes)
}
pub async fn check(State(app): State<Shared>, Body(q): Body) -> ApiResult {
    let mut req = needs(&q);
    let (features, required_nodes) = feature_needs(&q);
    req.extend(features);
    for name in q["loras"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let rel = format!("loras/{}", name.replace('\\', "/"));
        if setup::listed_file(&app.paths.res, &rel).is_some() {
            if let Some(item) = feature_file(&rel) {
                req.push(item)
            }
        }
    }
    let (res, models, data) = (
        app.paths.res.clone(),
        models_root(&app),
        app.paths.data.clone(),
    );
    if let Some(pack) = q["pack"].as_str().filter(|p| {
        matches!(
            *p,
            "lite_anima"
                | "lite_krea"
                | "lite_qwen"
                | "moss_v4" | "moss_cut" | "h3_hq"
                | "lite_moss4"
                | "lite_moss9"
                | "lite_h3"
                | "lite_h3image"
                | "anima"
                | "qwen"
                | "moss"
                | "krea2"
                | "mmimage"
                | "h3"
        )
    }) {
        for rel in setup::startup_files(&res, pack) {
            if let Some(item) = feature_file(&rel) {
                req.push(item);
            } else if let Some(file) = rel.strip_prefix("diffusion_models/") {
                req.push((
                    "UNETLoader",
                    "unet_name",
                    "diffusion_models",
                    file.to_owned(),
                ))
            }
        }
    }
    let mut rows = vec![];
    let mut node_issues = vec![];
    if q["moss_v4"]==true || q["pack"]=="moss_v4" {
        let node=app.comfy.object_info("SnapRefMoss").await;
        let status=match node {
            Ok(v) if crate::graphs::moss_v4_available(&v) => None,
            Ok(_)=>Some("version"),
            Err(_)=>Some("node"),
        };
        if let Some(status)=status {node_issues.push(json!({"rel":"nodes/SnapRefMoss","node":"SnapRefMoss","status":status}));}
    }
    if q["pack"]=="moss_cut" {
        let status=app.comfy.get("/snapref_moss/status").await.unwrap_or(Value::Null);
        for key in ["onnxruntime","model"] {
            if status["matting"][key]!=true {
                node_issues.push(json!({"rel":format!("matting/{key}"),"status":if status["matting"][key].is_boolean(){"matting"}else{"unknown"}}));
            }
        }
    }
    if q["pack"]=="h3_hq" && app.comfy.object_info("MinimaxH3LatentUpscaler3D").await.is_err() {
        node_issues.push(json!({"rel":"nodes/MinimaxH3LatentUpscaler3D","status":"h3hq"}));
    }
    for node in required_nodes {
        if app.comfy.object_info(node).await.is_err() {
            node_issues.push(json!({"rel":format!("nodes/{node}"),"status":"node","node":node}));
        }
    }
    req.sort();
    req.dedup();
    let mut cache = std::collections::HashMap::new();
    for (node, key, folder, name) in req {
        use std::collections::hash_map::Entry;
        let options = match cache.entry((node, key)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(app.comfy.options(node, key).await.map_err(|e| e.0)),
        };
        rows.push((node, folder, name, options.clone()));
    }
    let issues = blocking(move || {
        let mut problems = node_issues;
        for (node, folder, name, list) in rows {
            let rel = format!("{folder}/{name}");
            let Ok(values) = list else {
                let status = if list.is_err_and(|e| e.contains("沒有") || e.contains("404")) {
                    "node"
                } else {
                    "unknown"
                };
                problems.push(json!({"rel":rel,"status":status,"node":node}));
                continue;
            };
            let files = values
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect::<Vec<_>>();
            let found = resolve(&name, &files);
            if found.as_ref().is_some_and(|n| n != &name) {
                continue;
            }
            let Some((size, _, sha)) = setup::listed_file(&res, &rel) else {
                if found.is_none() {
                    problems.push(json!({"rel":rel,"status":"custom"}))
                }
                continue;
            };
            let external =
                found.is_none() && setup::dependency_elsewhere(&models, &data, &rel, size);
            let path=models.join(&rel);
            let status = if path.is_file() && !setup::integrity::candidate(&path,size,sha.as_deref()) {
                "partial"
            }else{ disk_status(&models, &rel, size, found.is_some(), external) };
            if status != "ready" {
                problems.push(json!({"rel":rel,"status":status,"size":size}))
            }
        }
        problems
    })
    .await;
    ok(json!({"issues":issues}))
}

#[cfg(test)]
#[path = "dependency_tests.rs"]
mod tests;
