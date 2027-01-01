//! HTTP 路由的整合測試：真的開一個伺服器（資料放暫存資料夾、ComfyUI 指向沒人聽的 port），用 reqwest 打 API。
//! 不需要模型、ComfyUI、llama-server，任何一台電腦都能跑。
use serde_json::{json, Value};
use std::path::PathBuf;

/// 測試要繞過 API 直接改 DB 時開的連線。伺服器還開著同一顆 DB，
/// CI（Windows runner）上偶爾會撞到短暫的鎖；給等待時間，不要一撞就 panic。
fn open_db(root: &std::path::Path) -> rusqlite::Connection {
    let con = rusqlite::Connection::open(root.join("data/anima.db")).unwrap();
    con.busy_timeout(std::time::Duration::from_secs(10)).unwrap();
    con
}

/// 開一個測試站，回傳網址（http://127.0.0.1:<隨機 port>）。資料根目錄每個測試各一個，開始前先清掉上次留下的
async fn station(name: &str) -> String {
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join("anima_route_test").join(name));
    station_keep(name).await
}

/// 同 station，但不清資料根目錄（測試要先放好舊資料再開站時用）
async fn station_keep(name: &str) -> String {
    // port 9（discard）沒有 ComfyUI：伺服器會當成離線
    serve_station(station_app(name, "http://127.0.0.1:9").await).await
}

async fn station_app(name: &str, comfy_url: &str) -> anima_app::server::Shared {
    let root = std::env::temp_dir().join("anima_route_test").join(name);
    std::fs::create_dir_all(&root).unwrap();
    let web = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("ui");
    let paths = anima_app::paths::Paths::new(&root, &web, Some(root.join("comfy")));
    anima_app::server::start(paths, comfy_url)
        .await
        .unwrap()
}

async fn serve_station(app: anima_app::server::Shared) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(anima_app::server::serve_on(
        anima_app::server::router(app),
        listener,
    ));
    format!("http://{addr}")
}

#[tokio::test]
async fn agent_compute_settings_roundtrip() {
    let base = station("agent_compute_settings").await;
    let read = || async {
        let st: Value = reqwest::get(format!("{base}/api/state")).await.unwrap().json().await.unwrap();
        st["settings"]["agent_compute"].clone()
    };
    let defaults = json!({"cpu_moe":null,"threads":null,"batch_threads":null});
    assert_eq!(read().await, defaults);
    let key = "adult_vision@35b:demo.gguf";
    let custom = json!({"fit_mib":1536,"kv":8,"ctx":16384,"threads":null,"batch_threads":null,"cpu_moe":null});
    assert_eq!(post(&base,"/api/settings",json!({"agent_profile":key,"agent_compute":custom})).await.0,200);
    let st:Value = reqwest::get(format!("{base}/api/state")).await.unwrap().json().await.unwrap();
    assert_eq!(st["settings"]["agent_profiles"][key],custom);
    assert_eq!(read().await,defaults);
    assert_eq!(post(&base,"/api/pe/compute",json!({"action":"test","cfg":{"ctx":7}})).await.0,400);
    for cfg in [json!({"fit_mib":1280,"cpu_moe":null,"threads":null,"batch_threads":null}),
                json!({"cpu_moe":37,"threads":6,"batch_threads":8}),
                json!({"cpu_moe":0,"threads":null,"batch_threads":null}), defaults] {
        assert_eq!(post(&base, "/api/settings", json!({"agent_compute":cfg})).await.0, 200);
        assert_eq!(post(&base, "/api/settings", json!({"agent_compute":{"cpu_moe":100}})).await.0, 400);
        assert_eq!(post(&base, "/api/settings", json!({"pe_idle":120})).await.0, 200);
        assert_eq!(read().await, cfg);
    }
}

async fn post(base: &str, path: &str, body: Value) -> (u16, Value) {
    let r = reqwest::Client::new()
        .post(format!("{base}{path}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let code = r.status().as_u16();
    (code, r.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn model_and_cloud_recovery_reject_unknown_targets() {
    let base=station("model_recovery_guard").await;
    let (status,err)=post(&base,"/api/agent/cloud/ack-removed",json!({"pod":"not-mine","confirmed_removed":true})).await;
    assert_eq!(status,400);
    assert!(err["error"].as_str().is_some_and(|s|s.contains("RunPod")));
    let (status,_)=post(&base,"/api/train/unknown/ack-removed",json!({"pod":"not-mine","confirmed_removed":true})).await;
    assert!(matches!(status,400|404));
    for name in ["../../x.safetensors","C:/x.safetensors","missing-qa.safetensors"] {
        let (status,err)=post(&base,"/api/film/tela/requirements",json!({"checkpoint":name})).await;
        assert_eq!(status,400);
        assert!(err["error"].is_string());
    }
}

#[tokio::test]
async fn comic_api_keeps_the_selected_destination_across_requests() {
    use axum::{Json, Router, extract::Path, routing::post as route};
    use std::sync::{Arc, Mutex};
    let sent = Arc::new(Mutex::new(Vec::new()));
    let capture = sent.clone();
    let fake = Router::new().route("/{service}/v1/chat/completions", route(
        move |Path(service): Path<String>, Json(body): Json<Value>| async move {
            capture.lock().unwrap().push((service, body));
            let delta = json!({"choices":[{"delta":{"content":r#"{"reply":"ok"}"#}}]});
            format!("data: {delta}\n\ndata: [DONE]\n\n")
        }
    ));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = socket.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(socket, fake).await.unwrap() });

    let base = station("comic_api_target").await;
    let save = |id: &str, service: &str| json!({"id":id,"url":format!("http://{host}/{service}"),"model":"artist"});
    let (status, first) = post(&base, "/api/llm/profile", save("a","first")).await;
    assert_eq!(status, 200);
    assert_eq!(post(&base, "/api/llm/profile", save("b","second")).await.0, 200);
    let mut request = json!({"rid":"comic-chat-demo","ask":"plan","brain":"api","stage":"plan","api_target":first["target_id"]});
    let (status, result) = post(&base, "/api/comic/advice", request.clone()).await;
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["reply"], "ok");
    assert!(result["draw"].is_null());

    // Planning and review are separate requests. Changing the default must not redirect the artwork.
    request["stage"] = json!("review");
    assert_eq!(post(&base, "/api/llm/profile/delete", json!({"id":"a"})).await.0, 200);
    let status = post(&base, "/api/comic/advice", request.clone()).await.0;
    assert_eq!(sent.lock().unwrap().iter().map(|(s,_)|s.as_str()).collect::<Vec<_>>(), ["first"]);
    assert_eq!(status, 400);
    // Reusing an ID with a new endpoint also requires a fresh selection.
    let (_, changed) = post(&base, "/api/llm/profile", save("a","second")).await;
    assert_eq!(post(&base,"/api/llm/routes",json!({"comic":{"brain":"api:a"}})).await.0,200);
    assert_eq!(post(&base, "/api/comic/advice", request.clone()).await.0, 400);
    let (_, p) = post(&base, "/api/comic/project/new", json!({})).await;
    let story = json!({"id":p["id"],"revision":p["updated"],"story":"river","brain":"api:a","api_target":first["target_id"]});
    assert_eq!(post(&base, "/api/comic/script", story).await.0, 400);
    let trial = json!({"id":p["id"],"revision":p["updated"],"artist_story":"river","artist":"api","api_target":first["target_id"]});
    let (status, error) = post(&base, "/api/comic/run", trial).await;
    assert_eq!(status, 400);
    assert!(error.to_string().contains("連線已變更"), "{error}");
    assert_eq!(sent.lock().unwrap().len(), 1);

    let input = std::env::temp_dir().join("anima_route_test/comic_api_target/comfy/input");
    std::fs::create_dir_all(&input).unwrap();
    image::RgbImage::new(2,2).save(input.join("測試.png")).unwrap();
    request["api_target"] = changed["target_id"].clone();
    request["images"] = json!([{"kind":"input","id":"../測試.png","label":"test"}]);
    assert_eq!(post(&base, "/api/comic/advice", request.clone()).await.0, 400);
    request["images"][0]["id"] = json!("測試.png");
    assert_eq!(post(&base, "/api/comic/advice", request).await.0, 200);
    let calls = sent.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].0, "second");
    let content = &calls[1].1["messages"][1]["content"];
    assert_eq!(content[0]["type"], "image_url");
    assert_eq!(content[1]["type"], "text");
}

fn txt2img() -> Value {
    json!({"mode": "txt2img", "model": "x.safetensors", "prompt": "1girl", "negative": "",
           "width": 1024, "height": 1024, "steps": 8, "cfg": 1, "sampler": "euler", "scheduler": "simple", "seed": 1})
}

#[tokio::test]
async fn state_works_without_comfy() {
    let base = station("state").await;
    let r = reqwest::get(format!("{base}/api/state")).await.unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["online"], false);
}

#[tokio::test]
async fn state_lists_loras_after_individual_node_errors() {
    use axum::extract::{Path, WebSocketUpgrade};
    use axum::http::StatusCode;
    use axum::routing::get;
    use axum::{Json, Router};

    let comfy = Router::new()
        .route("/ws", get(|ws: WebSocketUpgrade| async {
            ws.on_upgrade(|mut socket| async move {
                while socket.recv().await.is_some() {}
            })
        }))
        .route("/object_info/{node}", get(|Path(node): Path<String>| async move {
            let body = match node.as_str() {
                "UNETLoader" => json!({}),
                "CheckpointLoaderSimple" => {
                    return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!("checkpoint error")));
                }
                "LoraLoaderModelOnly" => json!({node: {"input": {"required": {
                    "lora_name": [["external/lines.safetensors"]]
                }}}}),
                "KSampler" => json!({node: {"input": {"required": {
                    "sampler_name": [["euler"]], "scheduler": [["simple"]]
                }}}}),
                _ => json!({node: {}}),
            };
            (StatusCode::OK, Json(body))
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, comfy).await.unwrap() });

    let app = station_app("state_node_errors", &url).await;
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !app.comfy.live().online {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    let base = serve_station(app).await;
    let v = import_get(&base, "/api/state").await;
    assert_eq!(v["models"]["error"], "ComfyUI 沒有 UNETLoader 節點");
    assert_eq!(v["models"]["loras"][0]["name"], "external/lines.safetensors");
    assert_eq!(v["models"]["samplers"], json!(["euler"]));
}

#[tokio::test]
async fn model_center_batch_checks_content_and_confirmation() {
    let base = station("model_center_batch").await;
    let root = std::env::temp_dir().join("anima_route_test/model_center_batch/comfy/models/loras");
    std::fs::create_dir_all(&root).unwrap();
    for (name, bytes) in [("a.pt", b"aaa"), ("b.pt", b"aaa"), ("c.pt", b"bbb")] {
        std::fs::write(root.join(name), bytes).unwrap();
    }
    let route = "/api/models/center";
    let catalog = import_get(&base, route).await;
    let rows = catalog["files"].as_array().unwrap();
    let ids: Vec<_> = ["a.pt","b.pt","c.pt"].iter().map(|name| {
        rows.iter().find(|f| f["name"] == *name && f["kind"] == "loras").unwrap()["id"].clone()
    }).collect();
    let (status, hashes) = post(&base, route, json!({"action":"hash","ids":ids})).await;
    assert_eq!(status, 200, "{hashes}");
    let hash = |name: &str| hashes["done"].as_array().unwrap().iter().find(|f| f["name"] == name).unwrap()["sha256"].clone();
    assert_eq!(hash("a.pt"), hash("b.pt"));
    assert_ne!(hash("a.pt"), hash("c.pt"));
    assert_eq!(post(&base, route, json!({"action":"delete","ids":ids})).await.0, 400);
    std::fs::write(root.join("c.pt"), b"new file").unwrap();
    let (_, result) = post(&base, route, json!({"action":"trash","ids":ids})).await;
    assert_eq!(result["done"].as_array().unwrap().len(), 2, "{result}");
    assert_eq!(result["errors"][0]["id"], ids[2]);
    assert_eq!(std::fs::read(root.join("c.pt")).unwrap(), b"new file");
    let catalog = import_get(&base, route).await;
    let trash: Vec<_> = catalog["files"].as_array().unwrap().iter().filter(|f| f["removed"] == true).map(|f| &f["id"]).collect();
    let (_, result) = post(&base, route, json!({"action":"restore","ids":trash})).await;
    assert_eq!(result["done"].as_array().unwrap().len(), 2);
    assert_eq!(std::fs::read(root.join("a.pt")).unwrap(), b"aaa");
}

#[tokio::test]
async fn model_delete_removes_inventory_file() {
    let base = station("model_delete_inventory").await;
    let root = std::env::temp_dir().join("anima_route_test/model_delete_inventory/comfy/models/loras");
    let name = "角色/測試.safetensors";
    let file = root.join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"model fixture").unwrap();

    let inventory = import_get(&base, "/api/models/inventory").await;
    let group = inventory["groups"].as_array().unwrap().iter().find(|g| g["kind"] == "loras").unwrap();
    let row = group["files"].as_array().unwrap().iter().find(|f| f["name"] == name).unwrap();
    let body = json!({"root": row["root"], "name": row["name"]});
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        let _handle = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(&file).unwrap();
        let (status, response) = post(&base, "/api/models/delete", body.clone()).await;
        assert_eq!(status, 400, "{response}");
        assert!(response["error"].as_str().unwrap().contains("檔案正在被使用"), "{response}");
        assert!(file.is_file());
    }
    assert_eq!(post(&base, "/api/models/delete", body.clone()).await, (200, json!({"ok": true})));
    assert!(!file.exists());

    let inventory = import_get(&base, "/api/models/inventory").await;
    let group = inventory["groups"].as_array().unwrap().iter().find(|g| g["kind"] == "loras").unwrap();
    assert!(group["files"].as_array().unwrap().iter().all(|f| f["name"] != name));
    let (status, _) = post(&base, "/api/models/delete", body).await;
    assert!(matches!(status, 400 | 404), "不存在的檔案回了 {status}");
}

#[tokio::test]
async fn model_delete_rejects_paths_outside_inventory() {
    let base = station("model_delete_scope").await;
    let models = std::env::temp_dir().join("anima_route_test").join("model_delete_scope").join("comfy").join("models");
    let root = models.join("loras");
    let name = "outside.safetensors";
    let outside = models.join(name);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(&outside, b"outside fixture").unwrap();
    std::fs::write(root.join("notes.txt"), b"keep").unwrap();

    for body in [
        json!({"root": root, "name": format!("../{name}")}),
        json!({"root": root, "name": format!("..\\{name}")}),
        json!({"root": root, "name": outside}),
        json!({"root": models, "name": name}),
        json!({"root": root, "name": "notes.txt"}),
    ] {
        let (status, response) = post(&base, "/api/models/delete", body.clone()).await;
        assert_eq!(status, 400, "{body}: {response}");
    }
    assert!(root.join("notes.txt").is_file());

    // 連結指到另一個模型根目錄外的資料夾，原始檔仍要保留。
    let link = root.join("escape");
    let dest = models.join("outside-dir");
    std::fs::create_dir(&dest).unwrap();
    std::fs::copy(&outside, dest.join(name)).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new("cmd").args(["/c", "mklink", "/J"])
            .arg(&link).arg(&dest).creation_flags(0x08000000).output().unwrap();
        assert!(output.status.success(), "建立測試 junction 失敗：{:?}", output);
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&dest, &link).unwrap();
    let (status, response) = post(&base, "/api/models/delete", json!({"root": root, "name": format!("escape/{name}")})).await;
    #[cfg(windows)]
    std::fs::remove_dir(&link).unwrap();
    #[cfg(unix)]
    std::fs::remove_file(&link).unwrap();
    assert_eq!(status, 400, "{response}");
    assert!(response["error"].as_str().unwrap().contains("不能經過連結"), "{response}");
    assert!(outside.is_file());
    assert!(dest.join(name).is_file());
}

#[tokio::test]
async fn index_page_uses_versioned_static_paths() {
    let base = station("index").await;
    let html = reqwest::get(format!("{base}/"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(html.contains("<html"));
    assert!(!html.contains("\"/static/"), "頁面裡的 /static/ 要換成這次啟動的前綴");
    assert!(html.contains(anima_app::server::static_prefix()));
}

#[tokio::test]
async fn txt2img_missing_params_is_rejected() {
    let base = station("missing").await;
    let (code, v) = post(&base, "/api/generate", json!({"params": {"mode": "txt2img", "prompt": "1girl"}})).await;
    assert_eq!(code, 400);
    let msg = v["error"].as_str().unwrap();
    for k in ["width", "height", "steps", "cfg"] {
        assert!(msg.contains(k), "錯誤訊息要列出缺少的 {k}：{msg}");
    }
    // 沒寫 mode＝文生圖，一樣要擋
    let (code, _) = post(&base, "/api/generate", json!({"params": {"prompt": "1girl"}})).await;
    assert_eq!(code, 400);
}

#[tokio::test]
async fn count_out_of_range_is_rejected() {
    let base = station("count").await;
    for n in [0, 33, 99] {
        let (code, v) = post(&base, "/api/generate", json!({"params": txt2img(), "count": n})).await;
        assert_eq!(code, 400, "count {n}");
        assert!(v["error"].as_str().unwrap().contains("count"));
    }
}

#[tokio::test]
async fn complete_params_pass_validation() {
    // 參數齊全就過了檢查，卡在下一關「ComfyUI 沒有連線」
    let base = station("complete").await;
    let (code, v) = post(&base, "/api/generate", json!({"params": txt2img(), "count": 2})).await;
    assert_eq!(code, 400);
    assert!(v["error"].as_str().unwrap().contains("ComfyUI"), "{v}");
    // 其他模式不檢查尺寸、步數（例如去背只帶模型和輸入圖）
    let rembg = json!({"mode": "rembg", "model": "x.safetensors", "init_image": "a.png", "prompt": "", "negative": "", "seed": 0});
    let (_, v) = post(&base, "/api/generate", json!({"params": rembg})).await;
    assert!(v["error"].as_str().unwrap().contains("ComfyUI"), "{v}");
}

#[tokio::test]
async fn other_sites_are_refused() {
    let base = station("origin").await;
    let r = reqwest::Client::new()
        .post(format!("{base}/api/generate"))
        .header("Origin", "http://evil.invalid")
        .json(&json!({"params": txt2img()}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 403);
}

const IMPORT_SCAN: &str = "/api/gallery/import/scan";
const IMPORT: &str = "/api/gallery/import";
const IMPORT_UPLOAD: &str = "/api/gallery/import/upload";

async fn import_station(name: &str) -> (String, PathBuf) {
    let url = station(name).await;
    (url, std::env::temp_dir().join("anima_route_test").join(name))
}

fn import_png(red: u8, params: Option<Value>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
    encoder.set_color(png::ColorType::Rgb);
    if let Some(params) = params {
        encoder.add_text_chunk("anima_params".into(), params.to_string()).unwrap();
    }
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[red, 0, 0, red, 0, 0]).unwrap();
    writer.finish().unwrap();
    bytes
}

async fn import_get(base: &str, path: &str) -> Value {
    reqwest::get(format!("{base}{path}")).await.unwrap().error_for_status().unwrap().json().await.unwrap()
}

async fn import_multipart(base: &str, path: &str, files: &[(&str, &[u8])]) -> (u16, Value) {
    import_tagged_multipart(base, path, files, None).await
}

async fn import_tagged_multipart(base: &str, path: &str, files: &[(&str, &[u8])], tag: Option<&str>) -> (u16, Value) {
    let boundary = "anima-gallery-test";
    let mut body = Vec::new();
    if let Some(tag) = tag {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"tag\"\r\n\r\n{tag}\r\n").as_bytes());
    }
    for (name, data) in files {
        body.extend_from_slice(format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{name}\"\r\n\r\n"
        ).as_bytes());
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let r = reqwest::Client::new().post(format!("{base}{path}"))
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .body(body).send().await.unwrap();
    (r.status().as_u16(), r.json().await.unwrap())
}

#[tokio::test]
async fn gallery_import_registers_output_in_place_without_metadata() {
    let (base, root) = import_station("gallery_import_output").await;
    let dir = root.join("comfy/output/from-comfy/child");
    std::fs::create_dir_all(&dir).unwrap();
    // 用 JPEG 避開啟動時既有的 PNG 掃描，單獨驗證手動匯入。
    let image = dir.join("untagged.jpg");
    image::RgbImage::new(3, 2).save(&image).unwrap();
    std::fs::File::options().write(true).open(&image).unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000)).unwrap();
    let body = json!({"paths": [dir.parent().unwrap()]});
    let (code, r) = post(&base, IMPORT_SCAN, body).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["items"], json!([]));
    let body = json!({"paths": [dir.parent().unwrap()], "recursive": true, "preview": true});
    let (code, r) = post(&base, IMPORT_SCAN, body.clone()).await;
    assert_eq!(code, 200, "{r}");
    let item = &r["items"][0];
    let selected = item["path"].as_str().unwrap();
    assert_eq!(std::path::Path::new(selected), image);
    assert_eq!(item["in_output"], true);
    assert!(item["params"].is_null());
    assert!(item["thumbnail"].as_str().unwrap().starts_with("data:image/jpeg;base64,"));
    assert_eq!(import_get(&base, "/api/gallery").await["total"], 0);
    let before = anima_app::py::now();
    let import_body = json!({"paths": [selected]});
    let (code, r) = post(&base, IMPORT, import_body.clone()).await;
    assert_eq!(code, 200, "{r}");
    let id = r["imported"][0]["id"].as_i64().unwrap();
    let row = import_get(&base, "/api/gallery?mode=import").await["items"][0].clone();
    assert_eq!(row["subfolder"], "from-comfy/child");
    assert_eq!(row["filename"], "untagged.jpg");
    assert_eq!(row["idea"], "匯入");
    assert_eq!(row["prompt"], "");
    assert_eq!(row["width"], 3);
    assert_eq!(row["height"], 2);
    assert!(row["created"].as_f64().unwrap() >= before);
    assert!(image.exists());
    assert!(!root.join("comfy/output/AnimaWeb/import").exists());
    let (_, r) = post(&base, IMPORT, import_body).await;
    assert_eq!(r["dup"], json!([{"id": id, "path": selected}]));
    let (_, r) = post(&base, IMPORT_SCAN, body).await;
    assert_eq!(r["items"][0]["dup_of"], id);
}

#[tokio::test]
async fn gallery_import_copies_external_files_and_preserves_metadata() {
    let (base, root) = import_station("gallery_import_external").await;
    let params = json!({
        "prompt": "original", "prompt_resolved": "red bird", "negative": "blur", "seed": 42,
        "model": "paint.safetensors", "loras": [{"name":"lines.safetensors", "weight": 0.8}],
    });
    let bytes = import_png(64, Some(params.clone()));
    let files: Vec<_> = ["first", "second", "duplicate"].iter().map(|dir| {
        let dir = root.join(dir);
        std::fs::create_dir(&dir).unwrap();
        dir.join("same.png")
    }).collect();
    std::fs::write(&files[0], &bytes).unwrap();
    std::fs::write(&files[1], import_png(128, None)).unwrap();
    std::fs::write(&files[2], &bytes).unwrap();
    let (_, scan) = post(&base, IMPORT_SCAN, json!({"paths": [&files[0]]})).await;
    let item = &scan["items"][0];
    assert_eq!(item["in_output"], false);
    assert_eq!(item["source"], "anima");
    assert_eq!(item["params"], params);
    assert!(!root.join("comfy/output/AnimaWeb/import").exists());
    let date = chrono::Local::now().date_naive();
    let (code, r) = post(&base, IMPORT, json!({"paths": &files[..2], "tag": "reference"})).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["imported"].as_array().unwrap().len(), 2);
    let id = r["imported"][0]["id"].as_i64().unwrap();
    let row = import_get(&base, &format!("/api/image/{id}")).await;
    let subfolder = row["subfolder"].as_str().unwrap();
    let date_folder = subfolder.strip_prefix("AnimaWeb/import/").unwrap();
    let actual_date = chrono::NaiveDate::parse_from_str(date_folder, "%Y-%m-%d").unwrap();
    assert!([date, chrono::Local::now().date_naive()].contains(&actual_date));
    assert_eq!(row["prompt"], "red bird");
    assert_eq!(row["negative"], "blur");
    assert_eq!(row["seed"], 42);
    assert_eq!(row["params"]["model"], "paint.safetensors");
    assert_eq!(row["params"]["loras"], params["loras"]);
    assert_eq!(row["params"]["tag"], "reference");
    let dest = root.join("comfy/output").join(subfolder);
    assert_eq!(std::fs::read(dest.join("same.png")).unwrap(), bytes);
    assert_eq!(std::fs::read(dest.join("same_1.png")).unwrap(), std::fs::read(&files[1]).unwrap());
    assert_eq!(std::fs::read(&files[0]).unwrap(), bytes);
    let image = reqwest::get(format!("{base}/img/{id}")).await.unwrap().error_for_status().unwrap();
    assert_eq!(image.bytes().await.unwrap().as_ref(), bytes);
    let (_, r) = post(&base, IMPORT, json!({"paths": [&files[2]]})).await;
    assert_eq!(r["dup"][0]["id"], id);
    assert_eq!(std::fs::read_dir(dest).unwrap().count(), 2);
    let legacy_db = anima_app::db::Db::open(&root.join("legacy-scan.sqlite")).unwrap();
    assert_eq!(anima_app::imgmeta::import_existing(&legacy_db, &root.join("comfy/output")), 0);
}

#[tokio::test]
async fn gallery_import_upload_previews_and_deduplicates_selected_files() {
    let (base, root) = import_station("gallery_import_upload").await;
    let first = import_png(160, None);
    let second = import_png(164, None);
    let mut truncated = import_png(170, None);
    truncated.truncate(40);
    let files: [(&str, &[u8]); 5] = [
        ("bad.png", &truncated),
        ("same.png", &first),
        ("same.png", &second),
        ("../traversal.png", &second),
        ("unsupported.txt", &second),
    ];
    let (code, scan) = import_multipart(&base, IMPORT_SCAN, &files).await;
    assert_eq!(code, 200, "{scan}");
    assert_eq!(scan["skipped"].as_array().unwrap().len(), 3);
    assert_eq!(scan["items"][0]["index"], 1);
    assert_eq!(scan["items"][1]["index"], 2);
    assert!(!root.join("comfy/output/AnimaWeb/import").exists());
    let (code, r) = import_tagged_multipart(&base, IMPORT_UPLOAD, &files[2..], Some("  構圖參考  ")).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["imported"].as_array().unwrap().len(), 1);
    assert_eq!(r["failed"].as_array().unwrap().len(), 2);
    let id = &r["imported"][0]["id"];
    assert_eq!(import_get(&base, &format!("/api/image/{id}")).await["params"]["tag"], "構圖參考");
    let (_, scan) = import_multipart(&base, IMPORT_SCAN, &[("renamed.png", &second)]).await;
    assert_eq!(&scan["items"][0]["dup_of"], id);
    let (_, r) = import_multipart(&base, IMPORT_UPLOAD, &[("renamed.png", &second)]).await;
    assert_eq!(&r["dup"][0]["id"], id);
    assert_eq!(import_get(&base, "/api/gallery").await["total"], 1);
}

#[tokio::test]
async fn gallery_import_rejects_invalid_paths_and_excess_images_before_writing() {
    let (base, root) = import_station("gallery_import_limits").await;
    let valid = root.join("valid.png");
    std::fs::write(&valid, import_png(255, None)).unwrap();
    let bad = root.join("bad.png");
    std::fs::write(&bad, "not an image").unwrap();
    let other = root.join("other.txt");
    std::fs::write(&other, "not an image").unwrap();
    for (endpoint, items, errors) in [(IMPORT_SCAN, "items", "skipped"), (IMPORT, "imported", "failed")] {
        let (code, r) = post(&base, endpoint, json!({"paths": [&bad, &other]})).await;
        assert_eq!(code, 200, "{r}");
        assert_eq!(r[items], json!([]));
        assert_eq!(r[errors].as_array().unwrap().len(), 2);
        let (code, r) = post(&base, endpoint, json!({"paths": [&valid, &root.join("child/../valid.png")]})).await;
        assert_eq!(code, 400, "{r}");
        assert!(r["error"].as_str().unwrap().contains(".."));
        let (code, r) = post(&base, endpoint, json!({"paths": vec![&valid; 2001]})).await;
        assert_eq!(code, 400, "{r}");
        assert!(r["error"].as_str().unwrap().contains("2000"));
    }
    let parts = vec![("image.png", &[][..]); 2001];
    let (code, r) = import_multipart(&base, IMPORT_UPLOAD, &parts).await;
    assert_eq!(code, 400, "{r}");
    assert!(r["error"].as_str().unwrap().contains("2000"));
    assert_eq!(import_get(&base, "/api/gallery").await["total"], 0);
    assert!(!root.join("comfy/output/AnimaWeb/import").exists());
}

/// 影片模型：匯入自訂工作流 → 出現在清單 → 設成影片模型 → 刪掉後自動換回內建
#[tokio::test]
async fn video_workflow_import_select_delete() {
    let base = station("video_wf").await;
    let list = || async { reqwest::get(format!("{base}/api/video/workflows")).await.unwrap().json::<Value>().await.unwrap() };
    let v = list().await;
    // 2026-10-30 LTX 退場：內建影片是 H3
    assert_eq!(v["engine"], "h3");
    assert_eq!(v["workflows"], json!([]));

    // ComfyUI 一般存檔（有 nodes、links）要擋，並且講要用「匯出（API）」
    let (code, v) = post(&base, "/api/video/workflows", json!({"name": "壞的", "graph": {"nodes": [], "links": []}})).await;
    assert_eq!(code, 400);
    assert!(v["error"].as_str().unwrap().contains("匯出（API）"));

    let graph = json!({
        "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "{{prompt}}", "clip": ["38", 0]}},
        "38": {"class_type": "CLIPLoader", "inputs": {"clip_name": "umt5.safetensors", "type": "wan"}},
        "52": {"class_type": "LoadImage", "inputs": {"image": "example.png"}},
        "50": {"class_type": "WanImageToVideo", "inputs": {"positive": ["6", 0], "negative": ["6", 0], "start_image": ["52", 0],
               "width": 832, "height": 480, "length": 81, "batch_size": 1}},
        "3": {"class_type": "KSampler", "inputs": {"seed": 1, "positive": ["50", 0], "negative": ["50", 1], "latent_image": ["50", 2]}},
        "57": {"class_type": "CreateVideo", "inputs": {"images": ["3", 0], "fps": 16}},
        "58": {"class_type": "SaveVideo", "inputs": {"video": ["57", 0], "filename_prefix": "video/ComfyUI"}},
    });
    let (code, v) = post(&base, "/api/video/workflows", json!({"name": "Wan 2.2", "graph": graph})).await;
    assert_eq!(code, 200, "{v}");
    let id = v["workflow"]["id"].as_str().unwrap().to_string();
    assert_eq!(v["workflow"]["info"]["image"]["node"], "52");
    assert_eq!(v["workflow"]["info"]["seconds"], true);

    // 沒匯入過的不能選
    let (code, _) = post(&base, "/api/settings", json!({"video_engine": "沒有這個"})).await;
    assert_eq!(code, 400);
    let (code, _) = post(&base, "/api/settings", json!({"video_engine": id})).await;
    assert_eq!(code, 200);
    let v = list().await;
    assert_eq!(v["engine"], id.as_str());
    assert_eq!(v["workflows"][0]["name"], "Wan 2.2");
    let st: Value = reqwest::get(format!("{base}/api/state")).await.unwrap().json().await.unwrap();
    assert_eq!(st["settings"]["video_engine"], id.as_str());

    // 設定頁的兩個免確認開關要真的存得進去（26.1206.2 以前被白名單丟掉、回 200 卻沒存）
    let (code, _) = post(&base, "/api/settings", json!({"mcp_trust_local": true, "agent_auto_allow": ["local_ops"]})).await;
    assert_eq!(code, 200);
    let st: Value = reqwest::get(format!("{base}/api/state")).await.unwrap().json().await.unwrap();
    assert_eq!(st["settings"]["mcp_trust_local"], true);
    assert_eq!(st["settings"]["agent_auto_allow"], json!(["local_ops"]));
    let (code, _) = post(&base, "/api/settings", json!({"agent_auto_allow": "local_ops"})).await;
    assert_eq!(code, 400);

    let r = reqwest::Client::new()
        .delete(format!("{base}/api/video/workflows/{}", urlencode(&id)))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let v = list().await;
    assert_eq!(v["engine"], "h3", "正在用的被刪掉：換回內建");
    assert_eq!(v["workflows"], json!([]));
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[tokio::test]
async fn h3_routes_without_comfy_or_cloud() {
    use base64::Engine;
    let base = station("h3").await;
    // 玩法牆：範本、預設模型都在；本機 ComfyUI 離線
    let v: Value = reqwest::get(format!("{base}/api/h3/info")).await.unwrap().json().await.unwrap();
    assert!(v["templates"].as_array().is_some_and(|t| t.len() >= 35), "{v}");
    assert_eq!(v["local"]["online"], false);
    assert!(v["defaults"]["model"].as_str().unwrap_or("").contains("10Eros"), "{v}");
    // 素材：上傳一張圖 → input 裡的 h3_<雜湊>.png，量得到大小
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::new(64, 48).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
    let (code, m) = post(&base, "/api/h3/media", json!({"file_name": "a.png", "data_b64": b64})).await;
    assert_eq!(code, 200, "{m}");
    assert!(m["name"].as_str().unwrap_or("").starts_with("h3_") && m["w"] == 64 && m["h"] == 48, "{m}");
    // 送出：沒有 params、本機離線、雲端沒開、素材不見 → 都是 400 並說原因
    let (code, e) = post(&base, "/api/h3/generate", json!({})).await;
    assert_eq!(code, 400, "{e}");
    let p = json!({"h3_mode": "i2v", "prompt": "a cat walks", "seconds": 5, "first": m["name"]});
    let (code, e) = post(&base, "/api/h3/generate", json!({"params": p, "where": "local"})).await;
    assert!(code == 400 && e["error"].as_str().unwrap_or("").contains("沒有連線"), "{e}");
    let (code, e) = post(&base, "/api/h3/generate", json!({"params": p, "where": "cloud"})).await;
    assert!(code == 400 && e["error"].as_str().unwrap_or("").contains("雲端"), "{e}");
    let gone = json!({"h3_mode": "i2v", "prompt": "x", "first": "h3_000000000000.png"});
    let (code, e) = post(&base, "/api/h3/generate", json!({"params": gone, "where": "cloud"})).await;
    assert_eq!(code, 400, "{e}");
    // 素材名帶路徑：不收（不然雲端模式會把別的檔傳上去）
    let sneaky = json!({"h3_mode": "i2v", "prompt": "x", "first": "../../h3_x.png"});
    let (code, e) = post(&base, "/api/h3/generate", json!({"params": sneaky, "where": "cloud"})).await;
    assert!(code == 400 && e["error"].as_str().unwrap_or("").contains("素材名稱不對"), "{e}");
    // 停一個不存在的工作、空的想法
    let (code, _) = post(&base, "/api/h3/stop", json!({"task": "h3-0"})).await;
    assert_eq!(code, 400);
    let (code, _) = post(&base, "/api/h3/write", json!({"idea": " "})).await;
    assert_eq!(code, 400);
}

/// 片場預覽節點圖：尺寸、覆寫、略過照填的，列得出節點名稱；路徑逃逸擋在這裡
#[tokio::test]
async fn h3_preview_graph_with_overrides() {
    let base = station("h3preview").await;
    let go = |extra: Value| {
        let mut p = json!({"h3_mode": "board", "prompt": "paper boat", "items": [], "seconds": 20, "size": "544x960", "speedup": true});
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        let base = base.clone();
        async move { post(&base, "/api/h3/preview-graph", json!({"params": p})).await }
    };
    let (code, v) = go(json!({"overrides": [{"class": "BasicScheduler", "inputs": {"denoise": 0.9}}], "disable": ["BlockSparseAttention"]})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!((v["info"]["width"].as_i64(), v["info"]["frames"].as_i64(), v["info"]["warnings"].is_array()), (Some(544), Some(481), true));
    let nodes = v["stages"][0].as_object().unwrap();
    assert!(nodes.values().any(|n| n["class_type"] == "BasicScheduler" && n["inputs"]["denoise"] == 0.9));
    assert!(!nodes.values().any(|n| n["class_type"] == "BlockSparseAttention"));
    let rows = v["nodes"][0].as_object().unwrap();
    assert!(rows.len() == nodes.len() && rows.values().any(|r| r["class"] == "VAELoader" && r["title"] == "聲音 VAE"));
    for bad in [json!({"overrides": [{"class": "SaveVideo", "inputs": {"filename_prefix": "../../x"}}]}), json!({"overrides": [{"class": "LoadImage", "inputs": {"image": "secret.png"}}]}),
                json!({"disable": ["VAEDecode"]}), json!({"size": "100x100"}), json!({"items": [{"kind": "video", "name": "../h3_x.mp4", "use": "ref"}]})] {
        let (code, e) = go(bad.clone()).await;
        assert_eq!(code, 400, "{bad} {e}");
    }
}

/// 本機送出（假的 ComfyUI）：兩段式＋負面提示詞存兩份條件檔、只在第二段才有的節點也能覆寫；取樣器照那台的清單核對
#[tokio::test]
async fn h3_local_generate_uses_free_settings() {
    use axum::{extract::{Path, State}, routing::{get, post as on_post}, Json, Router};
    use std::sync::{Arc, Mutex};
    type Sent = Arc<Mutex<Vec<Value>>>;
    async fn node_info(Path(node): Path<String>) -> Json<Value> {
        let combo = |f: &str, v: &[&str]| json!({"input": {"required": {f: [v, {}]}}});
        Json(json!({&node: match node.as_str() {
            "UNETLoader" => combo("unet_name", &["my_h3.safetensors"]),
            "CLIPLoader" => combo("clip_name", &["my_te.safetensors"]),
            "VAELoader" => combo("vae_name", &["v.safetensors", "a.safetensors"]),
            "KSamplerSelect" => combo("sampler_name", &["euler", "brand_new"]),
            "BasicScheduler" => combo("scheduler", &["simple"]),
            "MiniMaxH3ReferenceToVideo" => combo("ref_image_size", &["match", "max"]),
            _ => json!({"input": {"required": {}}}),
        }}))
    }
    async fn prompt(State(s): State<Sent>, Json(b): Json<Value>) -> Json<Value> {
        let mut sent = s.lock().unwrap();
        sent.push(b["prompt"].clone());
        Json(json!({"prompt_id": format!("p{}", sent.len()), "node_errors": {}}))
    }
    async fn history(Path(id): Path<String>) -> Json<Value> {
        Json(json!({id: {"status": {"status_str": "success"}, "outputs": {}}}))
    }
    let sent: Sent = Default::default();
    // 繪匣靠 websocket 判斷 ComfyUI 在不在線：接起來掛著就好
    let ws = |up: axum::extract::ws::WebSocketUpgrade| async { up.on_upgrade(|mut s| async move { while s.recv().await.is_some() {} }) };
    let fake = Router::new().route("/ws", get(ws)).route("/object_info/{node}", get(node_info)).route("/prompt", on_post(prompt)).route("/history/{id}", get(history))
        .route("/view", get(|| async { "cond" })).route("/free", on_post(|| async { Json(json!({})) })).with_state(sent.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, fake).await });
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join("anima_route_test").join("h3free"));
    let app = station_app("h3free", &url).await;
    let base = serve_station(app.clone()).await;
    let mut p = json!({"h3_mode": "board", "prompt": "paper boat", "items": [], "seconds": 3.5, "size": "640x384", "model": "my_h3.safetensors", "te": "my_te.safetensors",
        "vae": "v.safetensors", "audio_vae": "a.safetensors", "sampler": "brand_new", "cfg": 3, "negative": "blurry", "split_encode": "on",
        "overrides": [{"class": "EmptyMiniMaxH3LatentAV", "inputs": {"length": 90}}]});
    for _ in 0..100 {
        if app.comfy.live().online {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let send = |p: Value| {
        let base = base.clone();
        async move { post(&base, "/api/h3/generate", json!({"where": "local", "params": p})).await }
    };
    let (code, v) = send(p.clone()).await;
    assert_eq!(code, 200, "{v}");
    for _ in 0..100 {
        if sent.lock().unwrap().len() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let got = sent.lock().unwrap().clone();
    assert_eq!(got.len(), 2, "編碼一張、生片一張");
    let find = |g: &Value, c: &str| g.as_object().unwrap().values().filter(|n| n["class_type"] == c).map(|n| n["inputs"].clone()).collect::<Vec<_>>();
    assert_eq!(find(&got[0], "SaveConditioning").len(), 2);
    let emb = std::env::temp_dir().join("anima_route_test").join("h3free").join("comfy").join("models").join("embeddings");
    let loads = find(&got[1], "ConditioningLoader");
    assert_eq!(loads.len(), 2);
    for l in loads {
        assert_eq!(std::fs::read(emb.join(l["conditioning_name"].as_str().unwrap())).unwrap(), b"cond");
    }
    assert_eq!(find(&got[1], "EmptyMiniMaxH3LatentAV")[0]["length"], 90);
    assert_eq!((find(&got[1], "CFGGuider")[0]["cfg"].as_f64(), find(&got[1], "KSamplerSelect")[0]["sampler_name"].as_str()), (Some(3.0), Some("brand_new")));
    // 清單上沒有的取樣器、VAE：送出前就講，不排進 ComfyUI
    p["sampler"] = json!("typo");
    let (code, e) = send(p.clone()).await;
    assert!(code == 400 && e["error"].as_str().unwrap().contains("brand_new"), "{e}");
    p["sampler"] = json!("euler");
    p["vae"] = json!("nope.safetensors");
    let (code, e) = send(p.clone()).await;
    assert!(code == 400 && e["error"].as_str().unwrap().contains("nope.safetensors"), "{e}");
    assert_eq!(sent.lock().unwrap().len(), 2);
}

/// H3 長片：存、讀、清單、雲端沒開不能拍（不會偷開機）、檔名擋路徑、刪除是搬到待刪除
#[tokio::test]
async fn h3_chain_routes() {
    let base = station("h3chain").await;
    let chain = json!({"title": "測試", "look": "a girl", "segments": [{"text": "she waves", "secs": 30}, {"text": ""}]});
    let (code, c) = post(&base, "/api/h3/chain/save", json!({"chain": chain})).await;
    assert_eq!(code, 200, "{c}");
    let id = c["id"].as_str().unwrap().to_string();
    assert_eq!(c["segments"][0]["secs"], 30.0);
    assert_eq!(c["est"], 40.0 * 25.0, "30 秒＋10 秒，每秒 25 秒");
    // 網頁送來的「拍好了」不算：結果以存檔為準
    let mut fake = c.clone();
    fake["segments"][0]["status"] = json!("done");
    let (code, c2) = post(&base, "/api/h3/chain/save", json!({"chain": fake})).await;
    assert!(code == 200 && c2["segments"][0]["status"] == "todo", "{c2}");
    let got: Value = reqwest::get(format!("{base}/api/h3/chain/{id}")).await.unwrap().json().await.unwrap();
    assert_eq!(got["title"], "測試");
    let l: Value = reqwest::get(format!("{base}/api/h3/chains")).await.unwrap().json().await.unwrap();
    assert_eq!(l["chains"][0]["id"], id.as_str());
    // 雲端沒開：不能拍
    let (code, e) = post(&base, "/api/h3/chain/run", json!({"id": id})).await;
    assert!(code == 400 && e["error"].as_str().unwrap_or("").contains("雲端"), "{e}");
    let (code, _) = post(&base, "/api/h3/chain/stop", json!({"id": id})).await;
    assert_eq!(code, 400);
    // 檔名擋路徑
    let r = reqwest::get(format!("{base}/api/h3/chain/{id}/file/chain.json")).await.unwrap();
    assert_eq!(r.status().as_u16(), 404);
    let (code, bad) = post(&base, "/api/h3/chain/save", json!({"chain": {"ref": "../x.png"}})).await;
    assert_eq!(code, 400, "{bad}");
    let (code, _) = post(&base, "/api/h3/chain/delete", json!({"id": id})).await;
    assert_eq!(code, 200);
    let r = reqwest::get(format!("{base}/api/h3/chain/{id}")).await.unwrap();
    assert_eq!(r.status().as_u16(), 404);
    let trash = std::env::temp_dir().join("anima_route_test").join("h3chain").join("待刪除").join("H3長片");
    assert_eq!(std::fs::read_dir(trash).unwrap().count(), 1, "刪除＝搬到待刪除");
}

#[tokio::test]
async fn h3_video_engine_setting() {
    let base = station("h3eng").await;
    // 設定 → 影片模型選「MiniMax H3」
    let (code, e) = post(&base, "/api/settings", json!({"video_engine": "h3"})).await;
    assert_eq!(code, 200, "{e}");
    let v: Value = reqwest::get(format!("{base}/api/video/workflows")).await.unwrap().json().await.unwrap();
    assert_eq!(v["engine"], "h3");
    // 2026-10-30 LTX 退場：設定選 H3（內建）時，生成頁的影片也走 H3（測試站沒有 ComfyUI → 講沒連線）
    let p = json!({"mode": "video", "prompt": "x", "init_image": "a.png", "model": "", "seed": 1});
    let (code, e) = post(&base, "/api/generate", json!({"count": 1, "params": p})).await;
    assert!(code == 400 && e["error"].as_str().unwrap_or("").contains("ComfyUI 沒有連線"), "{e}");
    // 舊網頁送來 ltx23：一樣當 H3
    let p = json!({"mode": "video", "prompt": "x", "init_image": "a.png", "model": "", "seed": 1, "video_engine": "ltx23"});
    let (code, e) = post(&base, "/api/generate", json!({"count": 1, "params": p})).await;
    assert!(code == 400 && e["error"].as_str().unwrap_or("").contains("ComfyUI 沒有連線"), "{e}");
    // 「動起來」明確選 H3 本機：走 H3（測試站沒有 ComfyUI → 講沒連線，不是叫他去 H3 影片台）
    let p = json!({"mode": "video", "prompt": "x", "init_image": "a.png", "model": "", "seed": 1, "video_engine": "h3", "h3_model": "a.gguf"});
    let (code, e) = post(&base, "/api/generate", json!({"count": 1, "params": p})).await;
    assert!(code == 400 && e["error"].as_str().unwrap_or("").contains("ComfyUI 沒有連線"), "{e}");
}

/// 測試站的資料根目錄（station() 用的那個）
fn route_root(name: &str) -> PathBuf {
    std::env::temp_dir().join("anima_route_test").join(name)
}

async fn new_asset(base: &str, kind: &str, name: &str) -> i64 {
    let (code, v) = post(base, "/api/lib", json!({"kind": kind, "name": name, "data": {}})).await;
    assert_eq!(code, 200, "{v}");
    v["id"].as_i64().unwrap()
}

#[tokio::test]
async fn asset_routes() {
    let base = station("assets").await;
    let root = route_root("assets");
    std::fs::create_dir_all(root.join("comfy").join("input")).unwrap();
    image::RgbImage::new(4, 3).save(root.join("comfy").join("input").join("a.png")).unwrap();
    let id = new_asset(&base, "char", "小克").await;

    let (code, v) = post(&base, &format!("/api/assets/{id}/file"), json!({"input": "a.png", "role": "src"})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["data"]["images"].as_array().unwrap().len(), 1);
    assert_eq!(v["data"]["images"][0]["role"], "src");
    assert_eq!(v["has_thumb"], 1, "第一張圖自動當縮圖");
    let first = v["data"]["images"][0]["file"].as_str().unwrap().to_string();
    assert_eq!(first, format!("{id}_1.png"));
    assert!(root.join("data").join("assets").join(&first).exists());

    // 路徑只取檔名
    let (code, v) = post(&base, &format!("/api/assets/{id}/file"), json!({"input": "..\\a.png", "role": "sheet"})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["data"]["images"][1], json!({"file": format!("{id}_2.png"), "role": "sheet"}));
    let (code, _) = post(&base, &format!("/api/assets/{id}/file"), json!({"input": "nope.png", "role": "src"})).await;
    assert_eq!(code, 404);
    // 不是圖片、不是聲音的副檔名不收
    std::fs::write(root.join("comfy").join("input").join("x.txt"), "hi").unwrap();
    let (code, _) = post(&base, &format!("/api/assets/{id}/file"), json!({"input": "x.txt", "role": "src"})).await;
    assert_eq!(code, 400);
    // 沒有這筆資產
    let (code, _) = post(&base, "/api/assets/999999/file", json!({"input": "a.png", "role": "src"})).await;
    assert_eq!(code, 404);

    let r = reqwest::get(format!("{base}/api/assets/file/{first}")).await.unwrap();
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.headers()["content-type"], "image/png");

    let (code, v) = post(&base, &format!("/api/assets/{id}/to_input"), json!({"file": first})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["width"], 4);
    assert_eq!(v["name"], format!("aw_asset_{first}"));
    assert!(root.join("comfy").join("input").join(format!("aw_asset_{first}")).exists());

    let (code, v) = post(&base, &format!("/api/assets/{id}/file/remove"), json!({"file": first})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["data"]["images"].as_array().unwrap().len(), 1);
    assert!(!root.join("data").join("assets").join(&first).exists());
    let trash = root.join("待刪除").join("資產庫");
    let moved = |name: &str| {
        std::fs::read_dir(&trash)
            .into_iter()
            .flatten()
            .flatten()
            .any(|d| d.path().join(name).exists())
    };
    assert!(moved(&first), "移除的檔案搬到 待刪除\\資產庫\\");

    let (code, v) = post(&base, &format!("/api/assets/{id}/apply"), json!({"family": "qwen21"})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["images"], json!([format!("{id}_2.png")]));
    let all: Value = reqwest::get(format!("{base}/api/lib")).await.unwrap().json().await.unwrap();
    let it = all.as_array().unwrap().iter().find(|x| x["id"] == id).unwrap().clone();
    assert_eq!(it["uses"], 1, "拿去用記一次");

    let r = reqwest::Client::new().delete(format!("{base}/api/lib/{id}")).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 200);
    assert!(moved("資產.json"));
    assert!(moved(&format!("{id}_2.png")));
    let all: Value = reqwest::get(format!("{base}/api/lib")).await.unwrap().json().await.unwrap();
    assert!(all.as_array().unwrap().iter().all(|x| x["id"] != id));
}

#[tokio::test]
async fn asset_file_copy_failure_leaves_data() {
    let base = station("assets_fail").await;
    let root = route_root("assets_fail");
    std::fs::create_dir_all(root.join("comfy").join("input")).unwrap();
    image::RgbImage::new(4, 3).save(root.join("comfy").join("input").join("a.png")).unwrap();
    let id = new_asset(&base, "scene", "教室").await;
    let (_, before) = post(&base, &format!("/api/assets/{id}/file"), json!({"input": "a.png", "role": "src"})).await;
    let (code, _) = post(&base, &format!("/api/assets/{id}/file"), json!({"input": "gone.png", "role": "src"})).await;
    assert_eq!(code, 404);
    let (code, _) = post(&base, &format!("/api/assets/{id}/file"), json!({"gallery_id": 424242, "role": "src"})).await;
    assert_eq!(code, 404);
    let all: Value = reqwest::get(format!("{base}/api/lib")).await.unwrap().json().await.unwrap();
    let it = all.as_array().unwrap().iter().find(|x| x["id"] == id).unwrap().clone();
    assert_eq!(it["data"], before["data"], "複製失敗：data 不能多出不存在的檔名");
    assert_eq!(std::fs::read_dir(root.join("data").join("assets")).unwrap().count(), 1);
}

#[tokio::test]
async fn asset_file_rejects_traversal() {
    let base = station("assets_trav").await;
    let root = route_root("assets_trav");
    std::fs::create_dir_all(root.join("data").join("assets")).unwrap();
    for p in ["..%5C..%5Cconfig.json", "..%5Csettings.json", "%2E%2E"] {
        let r = reqwest::get(format!("{base}/api/assets/file/{p}")).await.unwrap();
        assert_eq!(r.status().as_u16(), 404, "{p}");
    }
    let id = new_asset(&base, "prop", "椅子").await;
    let (code, _) = post(&base, &format!("/api/assets/{id}/to_input"), json!({"file": "..\\..\\data\\settings.json"})).await;
    assert_eq!(code, 404);
    let (code, _) = post(&base, &format!("/api/assets/{id}/file/remove"), json!({"file": "..\\settings.json"})).await;
    assert_eq!(code, 404);
}

async fn lib_all(base: &str) -> Vec<Value> {
    reqwest::get(format!("{base}/api/lib")).await.unwrap().json::<Value>().await.unwrap().as_array().unwrap().clone()
}

#[tokio::test]
async fn director_chars_migrate_once() {
    // 舊資料要在開站前就放好（搬家在第一次讀角色時做）
    let root = route_root("dir_chars_mig");
    let _ = std::fs::remove_dir_all(&root);
    let ddir = root.join("data").join("director");
    std::fs::create_dir_all(ddir.join("chars")).unwrap();
    let legacy = r#"[{"id":"c1","name":"小克","desc":"orange hair","desc_zh":"橘髮","src":"c1_src.png","updated":1}]"#;
    std::fs::write(ddir.join("characters.json"), legacy).unwrap();
    image::RgbImage::new(4, 3).save(ddir.join("chars").join("c1_src.png")).unwrap();
    let base = station_keep("dir_chars_mig").await;

    let v: Value = reqwest::get(format!("{base}/api/director/chars")).await.unwrap().json().await.unwrap();
    let c = &v["chars"][0];
    assert_eq!(c["id"], "c1", "舊專案記的角色 id 不能變");
    assert_eq!(c["name"], "小克");
    assert_eq!(c["desc"], "orange hair");
    assert_eq!(c["desc_zh"], "橘髮");
    assert!(c["src_url"].as_str().unwrap().starts_with("/api/assets/file/"), "{c}");
    assert!(c["src_in"].as_str().unwrap().starts_with("adir_"), "{c}");
    let _: Value = reqwest::get(format!("{base}/api/director/chars")).await.unwrap().json().await.unwrap();
    let chars: Vec<Value> = lib_all(&base).await.into_iter().filter(|x| x["kind"] == "char").collect();
    assert_eq!(chars.len(), 1, "讀兩次不能搬兩次");
    assert_eq!(chars[0]["data"]["images"][0]["role"], "src");
    assert_eq!(chars[0]["has_thumb"], 1);
    assert!(ddir.join("characters.migrated").exists());
    assert_eq!(std::fs::read_to_string(ddir.join("characters.json")).unwrap(), legacy, "舊檔只讀不改");
    assert!(ddir.join("chars").join("c1_src.png").exists(), "舊圖不動");
    // 舊網址也還能用
    let r = reqwest::get(format!("{base}/api/director/file/c1_src.png")).await.unwrap();
    assert_eq!(r.status().as_u16(), 200);
}

#[tokio::test]
async fn director_chars_migrate_skips_existing_cid() {
    // 第一次搬到一半當掉（資產已經建了、標記檔還沒寫）：再開不能重複建
    let root = route_root("dir_chars_half");
    let _ = std::fs::remove_dir_all(&root);
    let ddir = root.join("data").join("director");
    std::fs::create_dir_all(ddir.join("chars")).unwrap();
    // 開站時還沒有舊檔（開站的背景搬家什麼都不做），先建好 c1 的資產，再放舊檔：等於上次搬到 c1 就當掉
    let base = station_keep("dir_chars_half").await;
    let (code, _) = post(&base, "/api/lib", json!({"kind": "char", "name": "小克", "data": {"cid": "c1"}})).await;
    assert_eq!(code, 200);
    std::fs::write(ddir.join("characters.json"), r#"[{"id":"c1","name":"小克","desc":"a"},{"id":"c2","name":"阿藍","desc":"b"}]"#).unwrap();
    let v: Value = reqwest::get(format!("{base}/api/director/chars")).await.unwrap().json().await.unwrap();
    assert_eq!(v["chars"].as_array().unwrap().len(), 2);
    let chars: Vec<Value> = lib_all(&base).await.into_iter().filter(|x| x["kind"] == "char").collect();
    assert_eq!(chars.len(), 2);
}

#[tokio::test]
async fn director_chars_save_creates_asset() {
    let base = station("dir_chars_save").await;
    let root = route_root("dir_chars_save");
    let (code, v) = post(&base, "/api/director/chars", json!({"name": "阿綠", "desc": "green"})).await;
    assert_eq!(code, 200, "{v}");
    let cid = v["id"].as_str().unwrap().to_string();
    let all = lib_all(&base).await;
    let a = all.iter().find(|x| x["kind"] == "char" && x["name"] == "阿綠").expect("要有一筆資產");
    assert_eq!(a["data"]["look_en"], "green");
    assert_eq!(a["data"]["cid"], cid.as_str());
    // 名字不能重複
    let (code, _) = post(&base, "/api/director/chars", json!({"name": "阿綠", "desc": "x"})).await;
    assert_eq!(code, 400);
    // 換圖：src 只留一張，舊的搬去待刪除
    std::fs::create_dir_all(root.join("comfy").join("input")).unwrap();
    image::RgbImage::new(4, 3).save(root.join("comfy").join("input").join("a.png")).unwrap();
    image::RgbImage::new(6, 3).save(root.join("comfy").join("input").join("b.png")).unwrap();
    let (code, v) = post(&base, "/api/director/chars", json!({"id": cid, "name": "阿綠", "src": "a.png"})).await;
    assert_eq!(code, 200, "{v}");
    let (code, _) = post(&base, "/api/director/chars", json!({"id": cid, "name": "阿綠", "src": "b.png", "sheet": "a.png"})).await;
    assert_eq!(code, 200);
    let v: Value = reqwest::get(format!("{base}/api/director/chars")).await.unwrap().json().await.unwrap();
    let c = v["chars"].as_array().unwrap().iter().find(|c| c["id"] == cid.as_str()).unwrap().clone();
    assert_eq!(c["desc"], "green", "沒送 desc 就不動");
    assert!(c["sheet_url"].as_str().is_some());
    let a = lib_all(&base).await.into_iter().find(|x| x["name"] == "阿綠").unwrap();
    let srcs: Vec<&Value> = a["data"]["images"].as_array().unwrap().iter().filter(|im| im["role"] == "src").collect();
    assert_eq!(srcs.len(), 1, "{a}");
    assert_eq!(c["src"], srcs[0]["file"]);
    // 拿掉設定圖
    let (code, _) = post(&base, "/api/director/chars", json!({"id": cid, "name": "阿綠", "clear_sheet": true})).await;
    assert_eq!(code, 200);
    let v: Value = reqwest::get(format!("{base}/api/director/chars")).await.unwrap().json().await.unwrap();
    assert!(v["chars"][0]["sheet_url"].is_null() || v["chars"][0].get("sheet_url").is_none());
    // 刪除：整筆搬到待刪除\資產庫\
    let (code, _) = post(&base, "/api/director/chars/delete", json!({"id": cid})).await;
    assert_eq!(code, 200);
    assert!(lib_all(&base).await.iter().all(|x| x["name"] != "阿綠"));
    assert!(root.join("待刪除").join("資產庫").exists());
}

#[tokio::test]
async fn asset_save_keeps_server_file_list() {
    let base = station("assets_keep").await;
    let root = route_root("assets_keep");
    std::fs::create_dir_all(root.join("comfy").join("input")).unwrap();
    image::RgbImage::new(4, 3).save(root.join("comfy").join("input").join("a.png")).unwrap();
    let a = new_asset(&base, "char", "甲").await;
    let b = new_asset(&base, "prop", "乙").await;
    let (_, va) = post(&base, &format!("/api/assets/{a}/file"), json!({"input": "a.png", "role": "src"})).await;
    let (_, vb) = post(&base, &format!("/api/assets/{b}/file"), json!({"input": "a.png", "role": "src"})).await;
    let b_file = vb["data"]["images"][0]["file"].as_str().unwrap().to_string();
    // 另一個視窗又加了一張；這邊拿舊的 data 存檔（改了用途、還想偷塞乙的檔）
    post(&base, &format!("/api/assets/{a}/file"), json!({"input": "a.png", "role": "detail"})).await;
    let mut stale = va["data"].clone();
    stale["images"][0]["role"] = json!("sheet");
    stale["images"].as_array_mut().unwrap().push(json!({"file": b_file, "role": "other"}));
    stale["look_en"] = json!("x");
    let (code, v) = post(&base, "/api/lib", json!({"id": a, "data": stale})).await;
    assert_eq!(code, 200, "{v}");
    let imgs = v["data"]["images"].as_array().unwrap();
    assert_eq!(imgs.len(), 2, "伺服器上的兩張都在、乙的檔塞不進來：{v}");
    assert_eq!(imgs[0]["role"], "sheet", "用途可以改");
    assert_eq!(imgs[1]["role"], "detail");
    assert_eq!(v["data"]["look_en"], "x");
    // 新增時不能直接帶檔名
    let (_, v) = post(&base, "/api/lib", json!({"kind": "scene", "name": "丙", "data": {"images": [{"file": b_file, "role": "src"}]}})).await;
    assert!(v["data"].get("images").is_none(), "{v}");
    // 資產不能改成整套設定或片段（檔案會沒人管）
    let (code, _) = post(&base, "/api/lib", json!({"id": a, "kind": "snippet", "data": {"text": "x"}})).await;
    assert_eq!(code, 400);
}

#[tokio::test]
async fn asset_kind_conversion_cannot_claim_another_asset_file() {
    let base = station("asset_convert_safe").await;
    let root = route_root("asset_convert_safe");
    image::RgbImage::new(4, 3).save(root.join("comfy/input/a.png")).unwrap();
    let a = new_asset(&base, "prop", "owner").await;
    let (_, owner) = post(&base, &format!("/api/assets/{a}/file"), json!({"input":"a.png", "role":"src"})).await;
    let file = owner["data"]["images"][0]["file"].as_str().unwrap();
    for kind in ["prop", "shot", "char"] {
        let (_, set) = post(&base, "/api/lib", json!({"kind":"set", "name":kind,
            "data":{"images":[{"file":file,"role":"src"}], "audio":{"file":file}}})).await;
        let id = set["id"].as_i64().unwrap();
        let (code, converted) = post(&base, "/api/lib", json!({"id":id,"kind":kind})).await;
        assert_eq!(code, 200, "{converted}");
        assert!(converted["data"].get("images").is_none());
        assert!(converted["data"].get("audio").is_none());
        let res = reqwest::Client::new().delete(format!("{base}/api/lib/{id}")).send().await.unwrap();
        assert_eq!(res.status().as_u16(), 200);
        assert!(root.join("data/assets").join(file).is_file(), "刪轉換的資產不能搬走別筆的檔");
    }
}

#[tokio::test]
async fn asset_partial_updates_keep_character_identity() {
    let base = station("asset_cid_safe").await;
    let id = new_asset(&base, "char", "identity").await;
    let cid = lib_all(&base).await[0]["data"]["cid"].clone();
    for data in [json!({"look_en":"new look"}), json!({"cid":"forged","look_en":"again"})] {
        let (code, row) = post(&base, "/api/lib", json!({"id":id,"data":data})).await;
        assert_eq!(code, 200);
        assert_eq!(row["data"]["cid"], cid);
    }
    // 舊匯入資料沒 cid 時，導演台已經用 lib<id>，第一次更新也不能換號。
    let con = open_db(&route_root("asset_cid_safe"));
    con.execute("UPDATE prompt_lib SET data='{}' WHERE id=?", [id]).unwrap();
    let (_, row) = post(&base, "/api/lib", json!({"id":id,"fav":true})).await;
    assert_eq!(row["data"]["cid"], format!("lib{id}"));
}

#[tokio::test]
async fn asset_thumbnail_db_failure_rolls_back_data_and_copy() {
    let base = station("asset_thumb_fail").await;
    let root = route_root("asset_thumb_fail");
    image::RgbImage::new(4, 3).save(root.join("comfy/input/a.png")).unwrap();
    let id = new_asset(&base, "prop", "db failure").await;
    let con = open_db(&root);
    con.execute_batch("CREATE TRIGGER fail_thumb BEFORE UPDATE OF thumb ON prompt_lib BEGIN SELECT RAISE(ABORT, 'test thumbnail failure'); END;").unwrap();
    let (code, _) = post(&base, &format!("/api/assets/{id}/file"), json!({"input":"a.png","role":"src"})).await;
    assert_eq!(code, 500);
    assert!(lib_all(&base).await[0]["data"].get("images").is_none());
    assert!(!root.join(format!("data/assets/{id}_1.png")).exists());
}

#[tokio::test]
async fn asset_trash_and_db_failures_preserve_original_files() {
    let base = station("asset_trash_fail").await;
    let root = route_root("asset_trash_fail");
    image::RgbImage::new(4, 3).save(root.join("comfy/input/a.png")).unwrap();
    image::RgbImage::new(6, 3).save(root.join("comfy/input/b.png")).unwrap();
    std::fs::write(root.join("comfy/input/a.wav"), b"test audio").unwrap();
    let id = new_asset(&base, "char", "move failure").await;
    post(&base, &format!("/api/assets/{id}/file"), json!({"input":"a.png","role":"src"})).await;
    post(&base, &format!("/api/assets/{id}/file"), json!({"input":"a.wav","role":"audio"})).await;
    let before = lib_all(&base).await[0].clone();
    let file = before["data"]["images"][0]["file"].as_str().unwrap();
    // 待刪除的父路徑是檔案，模擬不可建立目的地。
    std::fs::write(root.join("待刪除"), "blocked").unwrap();
    for (url, body) in [
        (format!("/api/assets/{id}/file/remove"), json!({"file":file})),
        (format!("/api/assets/{id}/file"), json!({"input":"a.wav","role":"audio"})),
        ("/api/director/chars".into(), json!({"id":before["data"]["cid"],"name":"move failure","src":"b.png"})),
    ] {
        let (code, _) = post(&base, &url, body).await;
        assert_eq!(code, 500, "{url}");
        assert_eq!(lib_all(&base).await[0]["data"], before["data"]);
        assert_eq!(std::fs::read_dir(root.join("data/assets")).unwrap().count(), 2);
        assert!(root.join("data/assets").join(file).is_file());
    }
    std::fs::rename(root.join("待刪除"), root.join("trash.blocker")).unwrap();
    let con = open_db(&root);
    con.execute_batch("CREATE TRIGGER fail_data BEFORE UPDATE OF data ON prompt_lib BEGIN SELECT RAISE(ABORT, 'test data failure'); END;").unwrap();
    let (code, _) = post(&base, &format!("/api/assets/{id}/file/remove"), json!({"file":file})).await;
    assert_eq!(code, 500);
    assert!(root.join("data/assets").join(file).is_file(), "DB 失敗必須把已搬走的檔還原");
    assert_eq!(lib_all(&base).await[0]["data"], before["data"]);
    let (code, _) = post(&base, &format!("/api/assets/{id}/file"), json!({"input":"a.wav","role":"audio"})).await;
    assert_eq!(code, 500);
    assert_eq!(lib_all(&base).await[0]["data"], before["data"]);
    assert_eq!(std::fs::read_dir(root.join("data/assets")).unwrap().count(), 2);
}

#[tokio::test]
async fn director_chars_migration_retries_copy_and_parse_failures() {
    let base = station("asset_migrate_retry").await;
    let root = route_root("asset_migrate_retry");
    let dir = root.join("data/director");
    std::fs::create_dir_all(dir.join("chars")).unwrap();
    let legacy = r#"[{"id":"legacy1","name":"legacy","src":"old.png"}]"#;
    // 無效 JSON 不能被當作「空的舊角色清單」。
    std::fs::write(dir.join("characters.json"), "{").unwrap();
    let res = reqwest::get(format!("{base}/api/director/chars")).await.unwrap();
    assert_eq!(res.status().as_u16(), 500);
    assert!(!dir.join("characters.migrated").exists());
    std::fs::write(dir.join("characters.json"), legacy).unwrap();
    image::RgbImage::new(4, 3).save(dir.join("chars/old.png")).unwrap();
    std::fs::write(root.join("data/assets"), "blocked").unwrap();
    let res = reqwest::get(format!("{base}/api/director/chars")).await.unwrap();
    assert_eq!(res.status().as_u16(), 500);
    assert!(!dir.join("characters.migrated").exists());
    assert_eq!(lib_all(&base).await.len(), 1);
    std::fs::rename(root.join("data/assets"), root.join("data/assets.blocker")).unwrap();
    let res = reqwest::get(format!("{base}/api/director/chars")).await.unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let rows = lib_all(&base).await;
    assert_eq!(rows.len(), 1, "重試補圖不能重複建立角色");
    assert_eq!(rows[0]["data"]["cid"], "legacy1");
    assert_eq!(rows[0]["data"]["images"].as_array().unwrap().len(), 1);
    assert!(dir.join("characters.migrated").exists());
    assert_eq!(std::fs::read_to_string(dir.join("characters.json")).unwrap(), legacy);
    assert!(dir.join("chars/old.png").is_file());
}

#[tokio::test]
async fn director_chars_migration_skips_missing_legacy_image() {
    // 舊清單記著的圖早就被使用者刪掉了：永遠補不回來，不能卡住搬家（否則導演台角色永遠 500）
    let root = route_root("asset_migrate_missing");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("data").join("director");
    std::fs::create_dir_all(dir.join("chars")).unwrap();
    std::fs::write(dir.join("characters.json"), r#"[{"id":"m1","name":"沒圖的","desc":"x","src":"gone.png","sheet":"gone_sheet.png"}]"#).unwrap();
    let base = station_keep("asset_migrate_missing").await;
    let r = reqwest::get(format!("{base}/api/director/chars")).await.unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["chars"][0]["id"], "m1");
    assert!(v["chars"][0].get("src_url").is_none());
    assert!(dir.join("characters.migrated").exists());
    assert_eq!(lib_all(&base).await.len(), 1);
}

#[tokio::test]
async fn shotsheet_routes() {
    let base = station("shotsheet").await;
    let meta: Value = reqwest::get(format!("{base}/api/shotsheet/meta")).await.unwrap().json().await.unwrap();
    assert_eq!(meta["cheat"]["move"].as_array().unwrap().len(), 7, "{meta}");
    assert_eq!(meta["limits"]["tail"], 1.6);
    assert_eq!(meta["limits"]["max_segs"], 30);
    let sheet = json!({"first": {"file": "f.png"}, "segments": [
        {"beats": [{"from": 1, "to": 4, "action": "她右手揮一揮"}]}, {"beats": []}]});
    let (code, c) = post(&base, "/api/shotsheet/compose", json!({"sheet": sheet})).await;
    assert_eq!(code, 200, "{c}");
    let segs = c["segments"].as_array().unwrap();
    assert_eq!(segs.len(), 2);
    let p0 = segs[0]["prompt"].as_str().unwrap();
    assert!(p0.lines().next().unwrap().contains("<Picture 1>"), "{p0}");
    let m0 = segs[0]["mirror"].as_str().unwrap();
    assert!(m0.contains("integrated_multimodal_description: ") && m0.contains("From "), "{m0}");
    assert_eq!(c["sheet"]["lang"], "zh");
    assert_eq!(c["estimate"][0]["gpu"], "L40S");
    let (code, k) = post(&base, "/api/shotsheet/check", json!({"sheet": sheet, "prompts": ["a dreamy girl", ""]})).await;
    assert_eq!(code, 200, "{k}");
    assert!(k["issues"].as_array().unwrap().iter().any(|x| x["rule"] == 1), "{k}");
    let (code, d) = post(&base, "/api/shotsheet/danger", json!({"words": ["blood", " blood ", ""]})).await;
    assert_eq!(code, 200, "{d}");
    assert_eq!(d["words"], json!(["blood"]));
    let meta: Value = reqwest::get(format!("{base}/api/shotsheet/meta")).await.unwrap().json().await.unwrap();
    assert_eq!(meta["rules"]["danger_user"], json!(["blood"]));
    let (_, k) = post(&base, "/api/shotsheet/check", json!({"sheet": sheet, "prompts": ["blood", ""]})).await;
    assert!(k["issues"].as_array().unwrap().iter().any(|x| x["rule"] == 3), "{k}");
    let (code, t) = post(&base, "/api/shotsheet/template", json!({"name": "揮手範本", "sheet": sheet})).await;
    assert_eq!(code, 200, "{t}");
    let shot: Vec<Value> = lib_all(&base).await.into_iter().filter(|x| x["kind"] == "shot").collect();
    assert_eq!(shot.len(), 1);
    assert!(shot[0]["data"]["first"].get("file").is_none(), "{}", shot[0]);
    assert_eq!(shot[0]["data"]["segments"][0]["beats"][0]["action"], "她右手揮一揮");
    let (code, e) = post(&base, "/api/shotsheet/compose", json!({"sheet": {"first": {"file": "..\\x.png"}}})).await;
    assert_eq!(code, 400, "{e}");
    let (code, _) = post(&base, "/api/shotsheet/template", json!({"name": "", "sheet": sheet})).await;
    assert_eq!(code, 400);
}

#[tokio::test]
async fn shotsheet_danger_rejects_invalid_and_serializes_writes() {
    let base = station("shotdanger_review").await;
    post(&base,"/api/shotsheet/danger",json!({"words":["keep"]})).await;
    for body in [json!({}),json!({"words":"bad"}),json!({"words":[42]})] {
        let (code,_) = post(&base,"/api/shotsheet/danger",body).await;
        assert_eq!(code,400);
    }
    let meta: Value = reqwest::get(format!("{base}/api/shotsheet/meta")).await.unwrap().json().await.unwrap();
    assert_eq!(meta["rules"]["danger_user"],json!(["keep"]));
    let mut jobs=tokio::task::JoinSet::new();
    for i in 0..40 { let base=base.clone();jobs.spawn(async move {post(&base,"/api/shotsheet/danger",json!({"words":[format!("word{i}")]})).await.0}); }
    while let Some(result)=jobs.join_next().await {assert_eq!(result.unwrap(),200);}
}

#[tokio::test]
async fn charsheet_routes() {
    let base = station("charsheet").await;
    let root = route_root("charsheet");
    let (code, v) = post(&base, "/api/charsheet/prompt", json!({"kind": "turnaround", "desc": "orange hair", "family": "anima"})).await;
    assert_eq!(code, 200, "{v}");
    assert!(v["prompt"].as_str().unwrap().contains("orange hair"));
    assert_eq!((v["width"].as_u64(), v["height"].as_u64()), (Some(1664), Some(928)));
    let (code, v) = post(&base, "/api/charsheet/prompt", json!({"kind": "face", "family": "qwen21"})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["width"], 1344);
    let (code, v) = post(&base, "/api/charsheet/prompt", json!({"kind": "pose", "family": "anima"})).await;
    assert_eq!(code, 200, "{v}");
    assert!(v["prompt"].as_str().unwrap().contains("full body"));
    let (code, _) = post(&base, "/api/charsheet/prompt", json!({"kind": "nope"})).await;
    assert_eq!(code, 400);
    // 反推模型沒下載：400，不是 404
    let (code, _) = post(&base, "/api/charsheet/tags", json!({"name": "a.png"})).await;
    assert_eq!(code, 400);

    // 同用途換圖：replace＝true 時 sheet 只會有一張，舊的搬待刪除
    std::fs::create_dir_all(root.join("comfy").join("input")).unwrap();
    image::RgbImage::new(4, 3).save(root.join("comfy").join("input").join("a.png")).unwrap();
    image::RgbImage::new(5, 3).save(root.join("comfy").join("input").join("b.png")).unwrap();
    let id = new_asset(&base, "char", "工坊").await;
    post(&base, &format!("/api/assets/{id}/file"), json!({"input": "a.png", "role": "sheet"})).await;
    let (code, v) = post(&base, &format!("/api/assets/{id}/file"), json!({"input": "b.png", "role": "sheet", "replace": true})).await;
    assert_eq!(code, 200, "{v}");
    let imgs = v["data"]["images"].as_array().unwrap();
    assert_eq!(imgs.len(), 1, "{v}");
    assert_eq!(imgs[0]["file"], format!("{id}_2.png"));
    // 新用途 face 收得進去（不會被改成 other）
    let (_, v) = post(&base, &format!("/api/assets/{id}/file"), json!({"input": "a.png", "role": "face"})).await;
    assert_eq!(v["data"]["images"][1]["role"], "face", "{v}");
}


// ---------------------------------------------------------------- 混音台
async fn get_json(base: &str, path: &str) -> (u16, Value) {
    let r = reqwest::get(format!("{base}{path}")).await.unwrap();
    let code = r.status().as_u16();
    (code, r.json().await.unwrap_or(Value::Null))
}

/// 測試站的設定檔裡寫 mixdesk_dir（不碰環境變數：測試平行跑）
async fn mixdesk_station(name: &str, dir: &std::path::Path) -> String {
    let root = std::env::temp_dir().join("anima_route_test").join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::write(root.join("data").join("settings.json"), serde_json::to_string(&json!({"mixdesk_dir": dir})).unwrap()).unwrap();
    station_keep(name).await
}

#[tokio::test]
async fn mixdesk_missing_is_friendly() {
    let base = mixdesk_station("mixdesk_missing", &std::env::temp_dir().join("沒有這個mixdesk")).await;
    let (code, v) = get_json(&base, "/api/mixdesk/status").await;
    assert_eq!(code, 200);
    assert_eq!(v["ok"], false);
    assert!(v["error"].as_str().unwrap().contains("找不到 mixdesk"), "{v}");
    let (code, v) = get_json(&base, "/api/mixdesk/songs").await;
    assert_eq!(code, 400);
    assert!(v["error"].as_str().unwrap().contains("mixdesk_dir"), "{v}");
}

#[tokio::test]
async fn mixdesk_file_outside_is_403() {
    let base = mixdesk_station("mixdesk_403", &std::env::temp_dir().join("anima_route_test")).await;
    let r = reqwest::get(format!("{base}/api/mixdesk/file?path=C:%5CWindows%5Cwin.ini")).await.unwrap();
    assert_eq!(r.status().as_u16(), 403);
}

#[tokio::test]
async fn mixdesk_page_served() {
    let base = station("mixdesk_page").await;
    let r = reqwest::get(format!("{base}/mixdesk")).await.unwrap();
    assert_eq!(r.status().as_u16(), 200);
    assert!(r.headers()["content-type"].to_str().unwrap().starts_with("text/html"));
}

#[tokio::test]
async fn mixdesk_inspect_and_apply_roundtrip() {
    // 僅針對明確指定的混音台測試副本；不清除共用的 songs/_route_test。
    let Some(test_root) = std::env::var_os("PAINTDECK_TEST_MIXDESK") else { return };
    let dir = std::path::PathBuf::from(test_root);
    assert!(dir.is_absolute() && dir.join(".venv/Scripts/mixdesk.exe").is_file());
    let root = dir.join("songs");
    std::fs::create_dir_all(&root).unwrap();
    let tmp = tempfile::Builder::new().prefix("route_test_").tempdir_in(&root).unwrap();
    let song = tmp.path().join("小克 測試.yaml");
    std::fs::copy(dir.join("examples").join("tiny.yaml"), &song).unwrap();
    let base = mixdesk_station("mixdesk_roundtrip", &dir).await;
    let q = format!("/api/mixdesk/song?path={}", urlenc(song.to_str().unwrap()));
    let (code, v) = get_json(&base, &q).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["tracks"][0]["volume_db"], json!(-3.0));
    let edits = json!({"v": 1, "base_hash": v["hash"], "ops": [{"op": "track.set", "track": "piano", "volume_db": -7.5}]});
    let (code, r) = post(&base, "/api/mixdesk/apply", json!({"path": song, "edits": edits})).await;
    assert_eq!(code, 200, "{r}");
    let (_, v2) = get_json(&base, &q).await;
    assert_eq!(v2["tracks"][0]["volume_db"], json!(-7.5));
    let (code, r) = post(&base, "/api/mixdesk/apply", json!({"path": song, "edits": edits})).await;
    assert_eq!(code, 400);
    assert!(r["error"].as_str().unwrap().contains("被改過"), "{r}");
    let (_, list) = get_json(&base, "/api/mixdesk/songs").await;
    assert!(list["songs"].as_array().unwrap().iter().any(|s| s["name"] == "小克 測試"), "{list}");
}

fn urlenc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[tokio::test]
async fn gallery_img_and_thumb_avoid_stale_cache_after_reinstall() {
    let (base, root) = import_station("gallery_cache_epoch").await;
    // 首頁應注入資料庫世代碼，讓前端 URL 自動繞開舊安裝殘留的 WebView2 磁碟快取
    let html = reqwest::get(format!("{base}/")).await.unwrap().text().await.unwrap();
    assert!(html.contains("name=\"anima-db-epoch\""), "index.html 缺少 anima-db-epoch meta");

    // 模擬重裝後舊資料夾殘留的 thumbs/1.webp，新 DB 的 id=1 不該命中這份舊縮圖
    let legacy_thumb = root.join("data/thumbs/1.webp");
    std::fs::create_dir_all(legacy_thumb.parent().unwrap()).unwrap();
    std::fs::write(&legacy_thumb, b"stale-old-thumb").unwrap();

    let first = import_png(160, None);
    let (code, r) = import_multipart(&base, IMPORT_UPLOAD, &[("fresh.png", &first)]).await;
    assert_eq!(code, 200, "{r}");
    let id = r["imported"][0]["id"].as_i64().unwrap();
    assert_eq!(id, 1);

    let client = reqwest::Client::new();
    // /img/1 改為 no-cache + ETag，且 If-None-Match 命中回 304
    let img_res = client.get(format!("{base}/img/{id}")).send().await.unwrap();
    assert_eq!(img_res.status(), 200);
    assert_eq!(img_res.headers().get("cache-control").unwrap(), "no-cache");
    let img_etag = img_res.headers().get("etag").unwrap().to_str().unwrap().to_string();
    assert_eq!(img_res.bytes().await.unwrap().as_ref(), first.as_slice());

    let img_304 = client
        .get(format!("{base}/img/{id}"))
        .header("if-none-match", &img_etag)
        .send()
        .await
        .unwrap();
    assert_eq!(img_304.status(), 304);

    // /thumb/1 必須產出新世代縮圖，絕不回傳舊殘留的 stale-old-thumb
    let th_res = client.get(format!("{base}/thumb/{id}")).send().await.unwrap();
    assert_eq!(th_res.status(), 200);
    assert_eq!(th_res.headers().get("cache-control").unwrap(), "no-cache");
    let th_etag = th_res.headers().get("etag").unwrap().to_str().unwrap().to_string();
    let th_bytes = th_res.bytes().await.unwrap();
    assert_ne!(th_bytes.as_ref(), b"stale-old-thumb");
    assert!(th_bytes.starts_with(b"RIFF"), "縮圖應為有效 WebP");

    let th_304 = client
        .get(format!("{base}/thumb/{id}"))
        .header("if-none-match", &th_etag)
        .send()
        .await
        .unwrap();
    assert_eq!(th_304.status(), 304);

    // 若原圖內容與修改時間更新，縮圖應自動重建並回傳新 ETag（不會回 304）
    let row = import_get(&base, &format!("/api/image/{id}")).await;
    let file_path = root
        .join("comfy/output")
        .join(row["subfolder"].as_str().unwrap())
        .join(row["filename"].as_str().unwrap());
    std::thread::sleep(std::time::Duration::from_millis(50));
    let updated = import_png(220, None);
    std::fs::write(&file_path, &updated).unwrap();

    let th_fresh = client
        .get(format!("{base}/thumb/{id}"))
        .header("if-none-match", &th_etag)
        .send()
        .await
        .unwrap();
    assert_eq!(th_fresh.status(), 200);
    let th_etag2 = th_fresh.headers().get("etag").unwrap().to_str().unwrap().to_string();
    assert_ne!(th_etag2, th_etag);
}

#[tokio::test]
async fn remote_node_ssh_config_and_remote_models_listing() {
    // 起一台假遠端 ComfyUI，提供本機沒有的模型與 LoRA 清單（測試 P2 遠端模型查詢與檔名家族推斷）
    let fake_remote = axum::Router::new()
        .route(
            "/object_info/{node}",
            axum::routing::get(|axum::extract::Path(node): axum::extract::Path<String>| async move {
                let body = match node.as_str() {
                    "UNETLoader" => json!({"UNETLoader": {"input": {"required": {"unet_name": [["moss/moss_image_sft_int8_convrot.safetensors", "qwen_image_2.1_turbo_int8_convrot.safetensors"]]}}}}),
                    "UnetLoaderGGUF" => json!({node: {"input": {"required": {"unet_name": ["COMBO", {"options": [
                        "anima-turbo-Q4.gguf", "anima-turbo-Q4.gguf", "Animagine-XL.gguf", "qwen-image-2512.gguf"
                    ]}]}}}}),
                    "CheckpointLoaderSimple" => json!({"CheckpointLoaderSimple": {"input": {"required": {"ckpt_name": [["illustriousXL_v20.safetensors"]]}}}}),
                    "LoraLoaderModelOnly" => json!({"LoraLoaderModelOnly": {"input": {"required": {"lora_name": [["moss/remote_char.safetensors", "custom_remote.safetensors"]]}}}}),
                    "UpscaleModelLoader" => json!({"UpscaleModelLoader": {"input": {"required": {"model_name": [["4x-AnimeSharp.safetensors"]]}}}}),
                    "KSampler" => json!({"KSampler": {"input": {"required": {"sampler_name": [["euler"]], "scheduler": [["simple", "sgm_uniform"]]}}}}),
                    "CLIPLoader" => json!({"CLIPLoader": {"input": {"required": {"clip_name": [["qwen_3_4b.safetensors"]]}}}}),
                    _ => json!({}),
                };
                axum::Json(body)
            }),
        )
        .route("/system_stats", axum::routing::get(|| async {
            axum::Json(json!({"system": {"comfyui_version": "0.9.9", "ram_total": 68719476736u64}, "devices": [{"name": "RTX 4090", "vram_total": 25769803776u64}]}))
        }))
        .route("/queue", axum::routing::get(|| async { axum::Json(json!({"queue_running": [], "queue_pending": []})) }))
        .route("/ws", axum::routing::get(|ws: axum::extract::ws::WebSocketUpgrade| async move {
            ws.on_upgrade(|mut sock| async move {
                while sock.recv().await.is_some() {}
            })
        }));
    let rl = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote_url = format!("http://{}", rl.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(rl, fake_remote).await.unwrap() });

    let (base, _root) = import_station("remote_ssh_and_models").await;
    // 1. 儲存一台 SSH 遠端（未啟用，不真的 spawn ssh）與一台 URL 遠端（指向假遠端 ComfyUI）
    let (code, saved) = post(
        &base,
        "/api/nodes",
        json!({
            "nodes": [
                {"kind": "remote", "mode": "ssh", "name": "AutoDL 4090", "enabled": false,
                 "ssh": {"host": "i-2.gpushare.com", "port": 46623, "user": "root", "remote_port": 8188}},
                {"kind": "remote", "mode": "url", "name": "遠端機", "url": remote_url, "enabled": true}
            ]
        }),
    )
    .await;
    assert_eq!(code, 200, "{saved}");

    let (code, ov) = get_json(&base, "/api/nodes").await;
    assert_eq!(code, 200, "{ov}");
    let nodes = ov["nodes"].as_array().unwrap();
    let ssh_row = nodes.iter().find(|n| n["name"] == "AutoDL 4090").unwrap();
    assert_eq!(ssh_row["mode"], "ssh");
    assert_eq!(ssh_row["ssh"]["port"], 46623);
    let url_row = nodes.iter().find(|n| n["name"] == "遠端機").unwrap();
    let rid = url_row["id"].as_str().unwrap().to_string();

    // 2. 注入字元的 SSH 測試必須被 400 擋下
    let (code, err) = post(
        &base,
        "/api/nodes/test",
        json!({"mode": "ssh", "ssh": {"host": "-oProxyCommand=calc", "port": 22, "user": "root", "remote_port": 8188}}),
    )
    .await;
    assert_eq!(code, 400, "{err}");

    // 3. 測網址模式探針（假遠端 ComfyUI）
    let (code, probe) = post(&base, "/api/nodes/test", json!({"mode": "url", "url": remote_url})).await;
    assert_eq!(code, 200, "{probe}");
    assert_eq!(probe["gpu"], "RTX 4090");

    // 4. 等遠端節點 WS 連上線（最多 3 秒），硬驗 GET /api/nodes/{id}/models 回傳 200 與遠端家族推斷
    let mut got = None;
    for _ in 0..30 {
        let (code, resp) = get_json(&base, &format!("/api/nodes/{rid}/models")).await;
        if code == 200 {
            got = Some(resp);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let resp = got.expect("遠端節點應透過假 /ws 上線並回傳 200");
    assert_eq!(resp["remote"], true);
    assert_eq!(resp["models"]["unet_family"]["moss/moss_image_sft_int8_convrot.safetensors"], "moss");
    assert_eq!(resp["models"]["unet_family"]["qwen_image_2.1_turbo_int8_convrot.safetensors"], "qwen21");
    assert_eq!(resp["models"]["unet_family"]["illustriousXL_v20.safetensors"], "sdxl");
    let models = &resp["models"];
    assert_eq!(models["gguf_loader"], true);
    assert_eq!(models["unets"].as_array().unwrap().iter().filter(|v| **v == "anima-turbo-Q4.gguf").count(), 1);
    assert_eq!(models["unet_family"]["anima-turbo-Q4.gguf"], "anima");
    assert_eq!(models["unet_family"]["Animagine-XL.gguf"], "other");
    assert_eq!(models["unet_family"]["qwen-image-2512.gguf"], "other");
    let loras = resp["models"]["loras"].as_array().unwrap();
    assert_eq!(loras.iter().find(|l| l["name"] == "moss/remote_char.safetensors").unwrap()["family"], "moss");
    assert_eq!(loras.iter().find(|l| l["name"] == "custom_remote.safetensors").unwrap()["family"], "other");
}

#[tokio::test]
async fn lora_group_cloud_roundtrip() {
    let base = station("lora_group_cloud").await;
    let status: Value = reqwest::get(format!("{base}/api/app/update")).await.unwrap().json().await.unwrap();
    assert_eq!(status["platform"], std::env::consts::OS);
    assert_eq!(status["arch"], std::env::consts::ARCH);
    let data = json!({"loras":[{"name":"a","strength":0.65,"enabled":true},
        {"name":"b","strength":-0.55,"strength_clip":0,"enabled":false}]});
    let (code, item) = post(&base,"/api/lib",json!({"kind":"lora_group","name":"too_high","family":"anima","data":data})).await;
    assert_eq!(code,200,"{item}");
    assert_eq!(item["data"],data);
    let items = lib_all(&base).await;
    assert!(items.iter().any(|row| row["id"] == item["id"] && row["kind"] == "lora_group" && row["data"] == data));
}

#[tokio::test]
async fn pending_job_outside_recent_page_is_still_queryable() {
    let app = station_app("health_job_page", "http://127.0.0.1:9").await;
    for i in 0..301 {
        app.db.add_job(&format!("page-{i}"), &json!({}), &json!({})).unwrap();
    }
    let url = serve_station(app).await;
    let list: Value = reqwest::get(format!("{url}/api/jobs?limit=300")).await.unwrap().json().await.unwrap();
    let rows = list["jobs"].as_array().unwrap();
    assert_eq!(rows.len(), 300);
    let missing = (0..301).map(|i| format!("page-{i}")).find(|id| !rows.iter().any(|r| r["id"] == *id)).unwrap();
    let one: Value = reqwest::get(format!("{url}/api/jobs?id={missing}")).await.unwrap().json().await.unwrap();
    assert_eq!(one["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(one["jobs"][0]["id"], missing);
    assert_eq!(one["jobs"][0]["status"], "queued");
}
