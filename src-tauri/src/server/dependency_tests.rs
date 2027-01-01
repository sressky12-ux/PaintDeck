use super::*;
use axum::{routing::get, Json, Router};
use std::fs;
#[test]
fn standalone_upscale() {
    let q = json!({"family":"qwen21","upscaler":"steppe:wan21"});
    assert_eq!(needs(&q).len(), 1);
    assert_eq!(needs(&q)[0].3, VAE);
    assert_eq!(feature_needs(&q).1.len(), 2);
    let q = json!({"family":"anima","artist_mixer":true});
    assert_eq!(feature_needs(&q).1.len(), 2);
}
#[test]
fn feature_coverage() {
    let (auto,nodes) = feature_needs(&json!({"family":"moss","reference":true}));
    assert!(auto.is_empty() && nodes.contains(&"SnapRefMoss"));
    let (v4,_) = feature_needs(&json!({"family":"moss","reference":true,"moss_v4":true}));
    assert_eq!(v4[0].3,"snapref_moss_v4_fp8.safetensors");
    let (custom, _) = feature_needs(&json!({"family":"moss","moss_control":true,"moss_adapter":"mine\\depth.safetensors"}));
    assert_eq!(custom, [("LoraLoaderModelOnly", "lora_name", "loras", "mine/depth.safetensors".to_owned())]);
    let res = Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources");
    for (q, count) in [
        (
            json!({"family":"anima","controls":[{"type":"pose","preprocess":"pose"},{"type":"depth","preprocess":"depth"}],"reference":true}),
            6,
        ),
        (
            json!({"family":"anima","controls":[{"type":"pose"},{"type":"depth"}]}),
            2,
        ),
        (
            json!({"family":"moss","reference":true,"moss_v4":true,"edit":true,"moss_control":true,"estimate_depth":true}),
            4,
        ),
        (json!({"family":"qwen21","pose":true}), 1),
        (json!({"family":"moss","moss_control":true}), 1),
        (json!({"family":"krea2"}), 0),
    ] {
        let (needs, _) = feature_needs(&q);
        assert_eq!(needs.len(), count, "{q}");
        for (_, _, folder, name) in needs {
            let rel = format!("{folder}/{name}");
            assert!(
                setup::listed_file(&res, &rel)
                    .is_some_and(|(_, url, sha)| url.starts_with("https://") && sha.is_some()),
                "{rel}"
            );
        }
    }
    for &(folder, id) in &[
        ("lite_moss4", "moss"),
        ("lite_moss9", "moss"),
        ("lite_anima", "anima"),
    ] {
        let needed =
            feature_needs(&json!({"family":id,"reference":true,"edit":true,"moss_control":true})).0;
        for (_, _, dir, name) in needed {
            assert!(setup::in_pack(&format!("{dir}/{name}"), folder));
        }
    }
}
#[test]
fn all_starters_include_their_loaders() {
    let res = Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources");
    for (family, pack, count) in [
        ("anima", "lite_anima", 2),
        ("moss", "lite_moss4", 3),
        ("moss", "lite_moss9", 2),
        ("qwen21", "lite_qwen", 2),
        ("krea2", "lite_krea", 2),
        ("mmimage", "lite_h3image", 2),
        ("h3", "lite_h3", 3),
    ] {
        let rows = needs(&json!({"family":family,"moss_te":if pack=="lite_moss4"{"4b"}else{"9b"}}));
        assert_eq!(rows.len(), count);
        let files = setup::startup_files(&res, pack);
        for (_, _, folder, name) in rows {
            let rel = format!("{folder}/{name}");
            assert!(files.contains(&rel), "{pack}: {rel}");
            assert!(setup::listed_file(&res, &rel).is_some());
        }
    }
    assert!(needs(&json!({"family":"sdxl"})).is_empty());
    assert!(needs(&json!({"family":"custom"})).is_empty());
    assert_eq!(
        needs(&json!({"family":"sdxl","clip_name":"L","clip_name2":"G","vae":"v"})).len(),
        3
    );
}
#[test]
fn compatible_names() {
    for (name, alt) in [
        (CLIP, "anima/Qwen3_06B_base.safetensors"),
        (CLIP, "Qwen-3-0.6B-Base.safetensors"),
        (QWEN21_TE, "Qwen_3_VL-8B_fp16.safetensors"),
        (KREA2_TE, "Qwen3-VL-4B.safetensors"),
        (MOSS_TE, "Qwen3_5-9B-fp8.safetensors"),
        (MMIMG_VAE, "dir/minimax-h3-image-vae.safetensors"),
    ] {
        assert_eq!(resolve(name, &[alt.into()]).as_deref(), Some(alt));
    }
    for bad in [
        "qwen3_06b/foo.safetensors",
        "qwen_3_06b_lora.safetensors",
        "Qwen3_06B.gguf",
        "qwen3_06b_instruct.safetensors",
        MOSS_TE,
        QWEN21_TE,
    ] {
        assert!(resolve(CLIP, &[bad.into()]).is_none())
    }
    assert!(resolve(VAE, &[QWEN21_VAE.into()]).is_none());
}
async fn inspect(app: &Shared) -> Value {
    let response = check(
        State(app.clone()),
        Body(json!({"family":"anima","pack":"lite_anima"})),
    )
    .await
    .ok()
    .unwrap();
    let b = axum::body::to_bytes(response.into_body(), 100000)
        .await
        .unwrap();
    serde_json::from_slice::<Value>(&b).unwrap()["issues"].clone()
}
#[tokio::test]
async fn clean_install_and_repair() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut paths = crate::paths::Paths::new(root, root, Some(root.join("comfy")));
    paths.res = root.join("resources");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let main = "anima-turbo-v1.1.safetensors";
    let entries = [
        ("diffusion_models", main),
        ("text_encoders", CLIP),
        ("vae", VAE),
    ];
    let files = entries
        .iter()
        .map(|(k, n)| json!({"path":format!("{k}/{n}"),"size":4,"url":format!("{url}/model/{n}")}))
        .collect::<Vec<_>>();
    fs::create_dir_all(paths.res.join("share")).unwrap();
    fs::write(
        paths.res.join("share/models_full.json"),
        json!(files).to_string(),
    )
    .unwrap();
    let models = paths.comfy_root.join("models");
    let visible = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ready = visible.clone();
    let dir = models.clone();
    let router = Router::new()
        .route("/model/{name}", get(|| async { "TEST" }))
        .route(
            "/object_info/{node}",
            get(
                move |axum::extract::Path(node): axum::extract::Path<String>| {
                    let seen = ready.load(std::sync::atomic::Ordering::Relaxed);
                    let base = dir.clone();
                    async move {
                        let (i, key) = match node.as_str() {
                            "CLIPLoader" => (1, "clip_name"),
                            "VAELoader" => (2, "vae_name"),
                            _ => (0, "unet_name"),
                        };
                        let (folder, n) = entries[i];
                        let list = if (seen || i != 1) && base.join(folder).join(n).is_file() {
                            vec![n]
                        } else {
                            vec![]
                        };
                        let spec = if i == 1 {
                            json!(["COMBO",{"options":list}])
                        } else {
                            json!([list])
                        };
                        Json(json!({(node):{"input":{"required":{(key):spec}}}}))
                    }
                },
            ),
        );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let app = super::super::start(paths, &url).await.unwrap();
    assert_eq!(inspect(&app).await.as_array().unwrap().len(), 3);
    for (folder, n) in [entries[0], entries[2], entries[1]] {
        let rel = format!("{folder}/{n}");
        let (size, source, sha) = setup::listed_file(&app.paths.res, &rel).unwrap();
        if n == CLIP {
            let issues = inspect(&app).await;
            assert_eq!(issues.as_array().unwrap().len(), 1);
            assert_eq!(issues[0]["status"], "missing");
        }
        super::super::api_models::download_wait(source, models.join(&rel), size, sha)
            .await
            .unwrap();
    }
    assert_eq!(inspect(&app).await[0]["status"], "unloaded");
    visible.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(inspect(&app).await, json!([]));
    fs::write(models.join("text_encoders").join(CLIP), "X").unwrap();
    assert_eq!(inspect(&app).await[0]["status"], "partial");
    server.abort();
}

#[test]
fn mini_recipe_does_not_request_unselected_defaults() {
    let r = needs(&json!({"family":"mmimage","pack":"mmr_bf16_int8_pe"}));
    assert_eq!(r.len(),4);
    assert!(r.iter().any(|n|n.3.ends_with("pruned_bf16.safetensors")));
    assert!(r.iter().any(|n|n.3==setup::capability::PE));
    assert!(!r.iter().any(|n|n.3.contains("nvfp4") || n.3.ends_with("pruned_w4a8.safetensors")));
}
