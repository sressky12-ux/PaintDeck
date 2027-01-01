//! 狀態、設定、生成、任務面板、系統狀態（對照舊版 server.py 同名的函式）。
use super::{api_bundle, api_wf, bad, blocking, internal, not_found, ok, ApiResult, Body, Shared, VERSION};
use crate::families::{self, ANIMA, FAMILY_NAMES, MOSS};
use crate::graphs;
use crate::py::{self, now, truthy};
use crate::settings;
use crate::{image_wf, video_wf};
use axum::extract::{Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

// ---------------------------------------------------------------- 狀態
/// 查某一台 ComfyUI（主節點或遠端節點）的模型、LoRA、採樣器、調度器與家族對照表。
/// is_remote=true 時，本機找不到的模型／LoRA 檔改從檔名與子資料夾推測家族，讓本機零模型也能純靠遠端節點生圖。
pub(crate) async fn query_node_models(
    app: &Shared,
    c: &crate::comfy::Comfy,
    online: bool,
    is_remote: bool,
) -> Result<Map<String, Value>, super::ApiError> {
    let mut models = Map::new();
    if online {
        let wanted = [
            ("unets", "UNETLoader", "unet_name"),
            ("ckpts", "CheckpointLoaderSimple", "ckpt_name"),
            ("loras_all", "LoraLoaderModelOnly", "lora_name"),
            ("upscalers", "UpscaleModelLoader", "model_name"),
            ("samplers", "KSampler", "sampler_name"),
            ("schedulers", "KSampler", "scheduler"),
            ("text_encoders", "CLIPLoader", "clip_name"),
            // 生成頁「進階」的 VAE 選單
            ("vaes", "VAELoader", "vae_name"),
        ];
        for (k, node, field) in wanted {
            let choices = if k == "unets" {
                c.image_unets().await.map(|(names, available)| {
                    models.insert("gguf_loader".into(), json!(available));
                    names
                })
            } else {
                c.options_checked(node, field).await
            };
            match choices {
                Ok(v) => {
                    models.insert(k.into(), Value::Array(v));
                }
                Err(e) => {
                    let disconnected = matches!(e, crate::comfy::ComfyGetError::Transport(_));
                    models
                        .entry("error")
                        .or_insert_with(|| json!(crate::comfy::ComfyError::from(e).0));
                    if disconnected {
                        break;
                    }
                }
            }
        }
    }
    let names = |k: &str| -> Vec<String> {
        models
            .get(k)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect()
    };
    let (mut unets, loras_all) = (names("unets"), names("loras_all"));
    let meta = app.db.lora_meta()?;
    let p = &app.paths;
    let (unet_roots, lora_roots) = (p.unet_roots(), p.lora_roots());
    let ufam = |n: &str| -> &'static str {
        if is_remote {
            families::family_of_remote(&unet_roots, n)
        } else {
            families::family_of(&unet_roots, n)
        }
    };
    let lfam_of = |n: &str| -> &'static str {
        if is_remote {
            families::lora_family_remote(&lora_roots, n, meta.get(n))
        } else {
            families::lora_family(&lora_roots, n, meta.get(n))
        }
    };
    // SDXL 是整包 checkpoint（CheckpointLoaderSimple 的清單）：判得出 SDXL 的併進主模型清單，生成頁選單才列得到。
    // 其他 checkpoint（SAM3、SDPose、LTX 整包檔…）不列；外部資料夾同時算主模型資料夾的，同名只列一次
    for n in names("ckpts") {
        if !families::is_gguf(&n) && !unets.contains(&n) && ufam(&n) == families::SDXL {
            unets.push(n);
        }
    }
    models.remove("ckpts");
    if models.contains_key("unets") {
        models.insert("unets".into(), json!(unets));
    }
    let lfam: HashMap<&str, &str> = loras_all.iter().map(|n| (n.as_str(), lfam_of(n))).collect();
    let unet_family: Map<String, Value> = unets.iter().map(|n| {
        let family = ufam(n);
        // SDXL 的單獨 UNet 不能放進內建的整包 checkpoint 選單。
        let family = if family == families::SDXL && families::is_gguf(n) { families::OTHER } else { family };
        (n.clone(), json!(family))
    }).collect();
    let turbo = |n: &str| graphs::is_turbo_lora(n) && lfam[n] == ANIMA;
    let covers = crate::lora_cover::load(&p.res);
    let loras: Vec<Value> = loras_all
        .iter()
        .filter(|n| !turbo(n))
        .map(|n| {
            let mut m = Map::new();
            m.insert("name".into(), json!(n));
            if let Some(Value::Object(x)) = meta.get(n) {
                m.extend(x.clone());
            }
            if !m
                .get("preview")
                .and_then(Value::as_str)
                .is_some_and(|name| app.paths.previews.join(super::basename(name)).is_file())
            {
                m.remove("preview");
                if let Some(sidecar) = super::api_misc::local_lora_preview(&lora_roots, n) {
                    m.insert("local_preview".into(), json!(true));
                    if crate::lora_cover::media::is_clip(&sidecar.to_string_lossy(), "") {
                        m.insert("local_video".into(), json!(true));
                    }
                } else if let Some((file, nsfw)) = covers.bundled(&p.res, n).filter(|_| covers.matches_manifest(n, meta.get(n))) {
                    m.insert("cover_file".into(), json!(file));
                    m.insert("cover_nsfw".into(), json!(nsfw));
                } else if !crate::lora_cover::media::custom(&m) && !covers.sources(n, meta.get(n)).is_empty() {
                    m.insert("cover".into(), json!(true));
                    m.insert("cover_nsfw".into(), json!(covers.nsfw(n)));
                }
            }
            m.insert("family".into(), json!(lfam[n.as_str()]));
            // 放進來的時間：LoRA 庫「最新下載」排序用（遠端節點的 LoRA 本機沒有檔，不給）
            if let Some(t) = (!is_remote).then(|| super::api_misc::lora_added(&lora_roots, n)).flatten() {
                m.insert("added".into(), json!(t.round()));
            }
            Value::Object(m)
        })
        .collect();
    let turbo_loras: Vec<Value> = loras_all
        .iter()
        .filter(|n| turbo(n))
        .map(|n| {
            let m = meta.get(n);
            let g = |k: &str| m.and_then(|x| x.get(k)).cloned().unwrap_or(Value::Null);
            json!({"name": n, "title": g("title"), "version": g("version")})
        })
        .collect();
    let unet_sub: Map<String, Value> = unets
        .iter()
        .filter(|n| unet_family.get(n.as_str()).and_then(Value::as_str) == Some(families::SDXL))
        .filter_map(|n| families::sublabel_of(&unet_roots, n).map(|s| (n.clone(), json!(s))))
        .collect();
    models.insert("unet_sub".into(), Value::Object(unet_sub));
    models.insert("unet_family".into(), Value::Object(unet_family));
    models.insert(
        "family_names".into(),
        Value::Object(
            FAMILY_NAMES
                .iter()
                .map(|(k, v)| (k.to_string(), json!(v)))
                .collect(),
        ),
    );
    models.insert("loras".into(), json!(loras));
    models.insert("turbo_loras".into(), json!(turbo_loras));
    let paths = p.clone();
    let flows: Vec<Value> = blocking(move || api_wf::list_sets(&paths))
        .await
        .into_iter()
        .filter(|w| w.get("error").is_none())
        .map(|w| {
            json!({"id": format!("{}{}", image_wf::PREFIX, w["id"].as_str().unwrap_or("")), "name": w["name"],
                   "modes": w["modes"], "family": w["family"], "options": w["options"],
                   "ref_slots":w["summary"]["multiref"]["refs"].as_array().map(|rows|rows.iter().filter_map(|r|r["n"].as_u64()).collect::<Vec<_>>()),
                   "managed_refs":w["summary"]["multiref"]["refs"][0]["reference"].is_string()})
        })
        .collect();
    models.insert("image_workflows".into(), json!(flows));
    Ok(models)
}

pub async fn state(State(app): State<Shared>) -> ApiResult {
    let live = app.comfy.live();
    let mut models = query_node_models(&app, &app.comfy, live.online, false).await?;
    let p = &app.paths;
    // 加進來的外部模型資料夾，開著的 ComfyUI 還沒讀到（沒重開、或 ComfyUI 不是生圖站開的）：網頁在生成頁提醒
    let pending = crate::model_dirs::pending_restart();
    if !pending.is_empty() {
        let mut seen: Vec<&std::path::Path> = vec![];
        let mut list: Vec<Value> = vec![];
        for d in &pending {
            if seen.iter().any(|s| crate::model_dirs::same(s, &d.path)) {
                continue;
            }
            seen.push(&d.path);
            list.push(json!({"kind": d.kind, "label": crate::model_dirs::kind_label(&d.kind), "path": d.path.to_string_lossy()}));
        }
        models.insert("dirs_pending".into(), json!({"list": list, "can_restart": app.restart_comfy.get().is_some()}));
    }
    // 開站換了 ComfyUI 的元件（節點、流程檔）、ComfyUI 還沒重開：跟外部資料夾無關，要自己判斷
    let updated = crate::setup::updated();
    if !updated.is_empty() {
        models.insert("comfy_updated".into(), json!({"list": updated, "can_restart": app.restart_comfy.get().is_some()}));
    }
    let s = settings::load(&p.settings);
    let presets: Vec<Value> = app.db.presets()?.into_iter().map(Value::Object).collect();
    ok(json!({
        "online": live.online, "remaining": live.queue_remaining, "running": live.running, "progress": live.progress,
        "models": models, "presets": presets, "tagger": app.tagger.available(),
        "settings": settings::public_view(&s), "pe": app.pe.status(), "version": VERSION,
    }))
}

// ---------------------------------------------------------------- 設定
/// 匯出所有客製化：設定、提示詞庫（連縮圖）、舊的預設組、LoRA 備註，加上生圖工作流組、影片工作流、改過的 AI 改寫系統提示詞。
/// 不含 Civitai API key 和任何金鑰、路徑（格式和放什麼、不放什麼見 api_bundle.rs）
pub async fn settings_export(State(app): State<Shared>) -> ApiResult {
    let s = api_bundle::export_settings(&settings::load(&app.paths.settings));
    let presets: Vec<Value> = app
        .db
        .presets()?
        .into_iter()
        .map(|p| json!({"name": p["name"], "data": p["data"]}))
        .collect();
    let mut data = json!({"app": "anima_ui", "version": VERSION, "exported": now(), "settings": s, "presets": presets, "prompt_lib": app.db.lib_export()?, "lora_meta": app.db.lora_meta()?});
    let dir = app.paths.data.clone();
    if let Some(m) = data.as_object_mut() {
        m.extend(blocking(move || api_bundle::export_parts(&dir)).await);
    }
    let fname = format!(
        "attachment; filename=anima_settings_{}.json",
        chrono::Local::now().format("%Y%m%d")
    );
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "application/json; charset=utf-8".to_string(),
            ),
            (header::CONTENT_DISPOSITION, fname),
        ],
        settings::to_text(&data),
    )
        .into_response())
}

/// 匯入：設定只收認得的欄位、永遠不動 API key；預設組同名覆蓋；LoRA 備註合併；
/// 提示詞庫同類型、同資料夾、同名的覆蓋（舊版匯出的檔沒有提示詞庫：預設組也抄進提示詞庫）。
/// 生圖工作流組、影片工作流、自訂 AI 改寫提示詞：同代號內容不同，舊檔先搬進 待刪除\匯入前_<時間>\ 再寫新的，內容一樣略過
/// （細節在 api_bundle.rs）。回傳 {ok, presets, prompt_lib, lora_meta, image_workflows, video_workflows, pe_prompts,
/// unchanged: {…}, settings, feature_flows, backed_up, backup_dir, warnings: [...]}
pub async fn settings_import(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    if body.get("app").and_then(Value::as_str) != Some("anima_ui") {
        return Err(bad("這不是生圖站匯出的設定檔"));
    }
    let body = std::sync::Arc::new(body);
    let report = {
        // 設定檔、工作流檔「讀 → 改 → 寫」要排隊（刪工作流、改取代內建功能也走同一把鎖）
        let _g = app.settings_lock.lock().await;
        let (data, root, sp, b) = (app.paths.data.clone(), app.paths.root.clone(), app.paths.settings.clone(), body.clone());
        blocking(move || api_bundle::import_bundle(&data, &root, &sp, &b))
            .await
            .map_err(internal)?
    };
    let has_lib = body.get("prompt_lib").is_some_and(Value::is_array);
    let mut n_p = 0;
    for p in body
        .get("presets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let (Some(name), Some(data)) = (
            p.get("name").filter(|n| truthy(Some(n))),
            p.get("data").filter(|d| d.is_object()),
        ) {
            let name: String = name
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| name.to_string())
                .chars()
                .take(100)
                .collect();
            app.db.save_preset(&name, data)?;
            if !has_lib {
                super::api_lib::import_preset(&app.db, &name, data)?;
            }
            n_p += 1;
        }
    }
    let meta = app.db.lora_meta()?;
    let mut n_l = 0;
    for (name, m) in body
        .get("lora_meta")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        if let Value::Object(m) = m {
            let mut merged = meta
                .get(name)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            merged.extend(m.clone());
            app.db.set_lora_meta(name, &Value::Object(merged))?;
            n_l += 1;
        }
    }
    let (n_lib, lost) = {
        let _g = app.assets_lock.lock().await;
        super::api_lib::import(&app.db, body.get("prompt_lib"), &super::api_assets::assets_dir(&app.paths))?
    };
    // asset_files_missing＝幾筆資產的圖片／聲音檔沒跟來（設定檔不帶資產檔），只收了文字和縮圖
    let mut out = json!({"ok": true, "presets": n_p, "prompt_lib": n_lib, "lora_meta": n_l, "asset_files_missing": lost});
    if let (Some(o), Value::Object(r)) = (out.as_object_mut(), report.to_json()) {
        o.extend(r);
    }
    ok(out)
}

pub async fn set_settings(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let _g = app.settings_lock.lock().await;
    let mut s = settings::load(&app.paths.settings);
    if let Some(v)=body.get("memory_policy"){
        if !matches!(v.as_str(),Some("balanced"|"low"|"fast")){return Err(bad("未知的記憶體模式"))}
        s.insert("memory_policy".into(),v.clone());
    }
    for k in ["blur_nsfw", "negative"] {
        if let Some(v) = body.get(k) {
            s.insert(k.into(), v.clone());
        }
    }
    let fmt = || bad("設定值格式不對");
    if let Some(v) = body.get("agent_compute") {
        let cfg = settings::AgentCompute::parse(v)
            .ok_or_else(|| bad("請檢查分配模式、預留量、層數及執行緒，關閉 Flash Attention 要用 F16 快取"))?;
        if let Some(id) = body.get("agent_profile") {
            let key = id.as_str().filter(|s| s.len() <= 1024 && !s.contains(['/', '\\']) &&
                (s.starts_with("adult@35b:") || s.starts_with("adult_vision@35b:"))).ok_or_else(fmt)?;
            let map = s.entry("agent_profiles").or_insert_with(||json!({})).as_object_mut().ok_or_else(fmt)?;
            map.insert(key.into(),json!(cfg));
        } else {
            s.insert("agent_compute".into(), json!(cfg));
        }
    }
    if let Some(m) = body.get("pe_mode") {
        if !matches!(m.as_str(), Some("gpu" | "partial" | "cpu")) {
            return Err(bad("改寫執行方式只能是 gpu／partial／cpu"));
        }
        s.insert("pe_mode".into(), m.clone());
    }
    if let Some(m) = body.get("pe_general") {
        // auto／35b／9b，或直接指定 LLM 資料夾裡的某個 .gguf（只收檔名，不收路徑）
        let ok = match m.as_str() {
            Some("auto" | "35b" | "9b") => true,
            Some(f) => f.len() <= 255 && f.to_lowercase().ends_with(".gguf") && !f.contains(['/', '\\', ':']) && !f.contains(".."),
            None => false,
        };
        if !ok {
            return Err(bad("通用模型只能是 auto／35b／9b，或 LLM 資料夾裡某個 .gguf 的檔名"));
        }
        s.insert("pe_general".into(), m.clone());
    }
    // pe_engine（以前選官方 PE）2026-10-30 拿掉了：舊網頁送來就不理，存檔裡留著的舊值也清掉
    s.remove("pe_engine");
    if let Some(v) = body.get("pe_partial_layers") {
        s.insert(
            "pe_partial_layers".into(),
            json!(py::int(v).ok_or_else(fmt)?.clamp(1, 40)),
        );
    }
    if let Some(v) = body.get("pe_idle") {
        s.insert(
            "pe_idle".into(),
            json!(py::int(v).ok_or_else(fmt)?.clamp(10, 3600)),
        );
    }
    if let Some(v) = body.get("pe_temperature") {
        s.insert(
            "pe_temperature".into(),
            json!(py::float(v).ok_or_else(fmt)?.clamp(0.1, 1.5)),
        );
    }
    for k in ["pe_close_after", "pe_think", "pe_zh", "mcp_trust_local"] {
        if let Some(v) = body.get(k) {
            s.insert(k.into(), json!(truthy(Some(v))));
        }
    }
    // 生圖助手免逐次確認的類別（api_agent.rs 讀）：字串陣列，例如 ["local_ops"]
    if let Some(v) = body.get("agent_auto_allow") {
        let a = v.as_array().filter(|a| a.len() <= 32).ok_or_else(fmt)?;
        let items: Vec<&str> = a.iter().map(Value::as_str).collect::<Option<_>>().ok_or_else(fmt)?;
        if items.iter().any(|x| x.is_empty() || x.chars().count() > 64) {
            return Err(fmt());
        }
        s.insert("agent_auto_allow".into(), json!(items));
    }
    match body.get(settings::KEY) {
        None | Some(Value::Null) => {}
        Some(Value::String(k)) => {
            if k.trim().is_empty() {
                settings::clear_key(&mut s);
            } else {
                s.insert(settings::KEY.into(), json!(k.trim()));
            }
        }
        Some(_) => return Err(fmt()),
    }
    // 影片模型：內建，或已經匯入的工作流
    if let Some(v) = body.get("video_engine") {
        let id = v.as_str().ok_or_else(fmt)?;
        if !video_wf::is_builtin(id) {
            video_wf::load(&video_wf::dir(&app.paths.data), id).map_err(bad)?;
        }
        s.insert("video_engine".into(), json!(id));
    }
    settings::save(&app.paths.settings, &s).map_err(internal)?;
    ok(json!({"ok": true}))
}

// ---------------------------------------------------------------- 生成
/// 一次最多送幾張（網頁最多 16）
const MAX_COUNT: i64 = 32;

/// 外部直接打 API 最常漏的參數：沒給不會報錯，只會畫出 256 寬、0 步、CFG 0 的圖。網頁一定帶齊。
/// 文生圖要寬高＋步數＋CFG；圖生圖、局部重繪、擴圖、多圖參考、修臉修手的尺寸跟著輸入圖走，但一樣要取樣，
/// 少了步數／CFG 會組出 0 步、CFG 0 的取樣器（2026-11-13 以前只擋文生圖）。
/// 其他模式（去背、放大、設定圖、差分、脫衣）不用或自己帶固定參數；走匯入的工作流組時，沒給就用工作流裡的值
fn missing_params(p: &Map<String, Value>) -> Vec<&'static str> {
    let need: &[&str] = match p.get("mode").and_then(Value::as_str).unwrap_or("txt2img") {
        "txt2img" => &["width", "height", "steps", "cfg"],
        "img2img" | "inpaint" | "outpaint" | "multiref" | "detail" if p.get("image_workflow").is_none_or(Value::is_null) => &["steps", "cfg"],
        _ => &[],
    };
    need.iter().copied().filter(|k| p.get(*k).is_none_or(Value::is_null)).collect()
}

/// 只有 MiniMax 圖片有一套完整的官方預設。已指定的取樣選項照用。
fn mmimage_defaults(p: &mut Map<String, Value>) {
    for (key, value) in [("width", json!(2048)), ("height", json!(2048)), ("steps", json!(6)),
                         ("cfg", json!(1)), ("sampler", json!("euler")), ("scheduler", json!("simple"))] {
        if p.get(key).is_none_or(Value::is_null) { p.insert(key.into(), value); }
    }
}

async fn snapref_capabilities(comfy: &crate::comfy::Comfy, fam: &str) -> Result<Value, super::ApiError> {
    // Anima 用 SnapRefSimple；MOSS 用 SnapRefMoss（沒有模式，權重在 models\snapref_moss）
    let class = if fam == MOSS { "SnapRefMoss" } else { "SnapRefSimple" };
    let node = match comfy.object_info(class).await {
        Ok(node) => node,
        Err(e) if e.0.contains(&format!("沒有 {class} 節點")) => Value::Null,
        Err(e) => return Err(bad(format!("無法讀取 SnapRef 節點資訊：{e}"))),
    };
    let mut node = node;
    if fam == ANIMA && node["input"]["required"]["adapter"].is_array() {
        let spec = &mut node["input"]["required"]["adapter"];
        let list = if spec[0].is_array() { spec.get_mut(0) } else { spec.get_mut(1).and_then(|v|v.get_mut("options")) };
        if let Some(names) = list.and_then(Value::as_array_mut) {
            names.retain(|n| !n.as_str().unwrap_or("").to_lowercase().contains("moss"));
        }
    }
    let mut options = graphs::snapref_options(&node);
    if fam == MOSS {
        options["family"] = json!(MOSS);
        options["moss_v4"]=json!(graphs::moss_v4_available(&node));
        for key in ["adapters","style_adapters","duo_adapters"] {
            if let Some(arr)=options[key].as_array_mut() {
                arr.retain(|a|a.as_str().is_some_and(|n|n.to_ascii_lowercase().ends_with(".safetensors")));
            }
        }
        if let Some(arr)=options["adapters"].as_array_mut(){arr.sort_by_key(|a|!a.as_str().unwrap_or("").contains("snapref_moss_v4"));}
        if let Ok(status)=comfy.get("/snapref_moss/status").await {
            let m=&status["matting"];
            options["matting"]=json!({"ready":m["ready"],"model":m["model"],"onnxruntime":m["onnxruntime"]});
        }
        return Ok(options);
    }
    // 官方節點在權重資料夾為空時仍會列出這個檔名。
    if options["adapters"] == json!(["snapref_v1a.safetensors"]) {
        let loras = comfy.options("LoraLoader", "lora_name").await.map_err(|e| bad(e.0))?;
        if !loras.contains(&options["adapters"][0]) { options["adapters"] = json!([]); }
    }
    Ok(options)
}

/// GET /api/snapref[?family=moss]
pub async fn snapref(State(app): State<Shared>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    ok(snapref_capabilities(&app.comfy, q.get("family").map_or(ANIMA, String::as_str)).await?)
}

async fn prepare_snapref(app: &Shared, prep: &mut Prepared) -> Result<(), super::ApiError> {
    if prep.flow.is_none() && prep.fam == MOSS && prep.p.get("mode") == Some(&json!("multiref")) {
        let comfy = prep.p.get("node").and_then(Value::as_str).and_then(|id| app.pool.get(id))
            .unwrap_or_else(|| app.comfy.clone());
        graphs::resolve_moss_snapref(&mut prep.p, &snapref_capabilities(&comfy, MOSS).await?).map_err(build_error)?;
        for k in ["width", "height"] {
            if prep.p.get(k).is_none_or(Value::is_null) { return Err(bad(format!("SnapRef 缺少輸出尺寸：{k}"))); }
        }
    }
    if prep.flow.is_none() && prep.fam == ANIMA && prep.p.get("mode") == Some(&json!("multiref")) {
        let comfy = prep.p.get("node").and_then(Value::as_str).and_then(|id| app.pool.get(id))
            .unwrap_or_else(|| app.comfy.clone());
        graphs::resolve_snapref(&mut prep.p, &snapref_capabilities(&comfy, ANIMA).await?).map_err(build_error)?;
        let turbo = prep.p["model"].as_str().unwrap_or("").to_ascii_lowercase().contains("turbo");
        for (k, v) in [("steps", json!(if turbo { 10 } else { 20 })), ("cfg", json!(if turbo { 1.0 } else { 4.5 }))] {
            if prep.p.get(k).is_none_or(Value::is_null) { prep.p.insert(k.into(), v); }
        }
        for k in ["width", "height"] {
            if prep.p.get(k).is_none_or(Value::is_null) { return Err(bad(format!("SnapRef 缺少輸出尺寸：{k}"))); }
        }
    }
    Ok(())
}

fn validate_generation(app: &Shared, p: &mut Map<String, Value>) -> Result<(), super::ApiError> {
    let missing = missing_params(p);
    if missing.is_empty() { return Ok(()); }
    let model = p.get("model").and_then(Value::as_str).unwrap_or("");
    let family = families::family_of(&app.paths.unet_roots(), model);
    if family == ANIMA && p.get("mode") == Some(&json!("multiref")) { return Ok(()); }
    if family == families::MMIMG {
        mmimage_defaults(p);
        return Ok(());
    }
    Err(bad(format!("缺少參數：{}（沒給不會用預設值，會組出 0 步、CFG 0 的圖）", missing.join("、"))))
}

fn random_seed() -> i64 {
    rand::random_range(0..=(1i64 << 48))
}

/// 種子：沒給、空白、-1 都是隨機；其他要是整數
pub(super) fn resolve_seed(p: &mut Map<String, Value>) -> Result<(), super::ApiError> {
    let seed = p.get("seed").cloned().unwrap_or(Value::Null);
    let random = match &seed {
        Value::Null => true,
        Value::String(s) => s.is_empty() || s == "-1",
        Value::Number(n) => n.as_f64() == Some(-1.0),
        _ => false,
    };
    let seed = if random {
        random_seed()
    } else {
        py::int(&seed).ok_or_else(|| bad("種子要是整數"))?
    };
    p.insert("seed".into(), json!(seed));
    Ok(())
}

pub async fn generate(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let Some(Value::Object(mut p)) = body.get("params").cloned() else {
        return Err(bad("送來的資料格式不對：缺少 params"));
    };
    let count = match body.get("count") {
        None => 1,
        Some(v) => py::int(v).ok_or_else(|| bad("送來的資料格式不對：count"))?,
    };
    if !(1..=MAX_COUNT).contains(&count) {
        return Err(bad(format!("count 要在 1～{MAX_COUNT} 之間（送來的是 {count}）")));
    }
    validate_generation(&app, &mut p)?;
    resolve_seed(&mut p)?;
    super::api_gallery::resolve_album(&app, &mut p)?;
    submit(&app, p, count).await
}

/// 送出 count 張（每張種子 +1）。家族由伺服器看檔頭決定，不同家族的 LoRA 直接略過
pub async fn submit(app: &Shared, p: Map<String, Value>, count: i64) -> ApiResult {
    let jobs = submit_jobs(app, p, count).await?;
    ok(json!({"jobs": jobs}))
}

/// 這次要用的流程；沒有＝內建的 graphs::build
#[derive(Clone)]
enum Flow {
    /// 使用者匯入的影片工作流（video_wf.rs）
    Video(Value),
    /// 生圖工作流組（image_wf.rs）的某個模式：生成頁選了「⚙ 工作流」，或內建功能被它取代（settings 的 feature_flows）
    Image { set: Value, mode: String },
}

/// submit_jobs 送出前整理好的東西
struct Prepared {
    p: Map<String, Value>,
    video: bool,
    flow: Option<Flow>,
    /// 記進 last_family 的家族（工作流組＝custom）
    fam: String,
    /// 家族不合而略過的 LoRA 檔名
    skipped: Vec<String>,
    /// 給了卻不會生效的參數（白話，一條一句）
    notes: Vec<String>,
}

/// 明確開了、這個家族或模式卻不會用到的參數：以前都是靜默沒作用，現在每個 job 帶 notes 回去（網頁跳提示、MCP 原樣轉給 AI）。
/// 只挑「使用者動手開的」：網頁每次都會帶的預設值不算（不然每張圖都跳）。走匯入工作流的不看（那邊用什麼照工作流）
fn ignored_notes(p: &Map<String, Value>, fam: &str, mode: &str) -> Vec<String> {
    let on = |c: &Value| truthy(Some(c)) && truthy(c.get("enabled")) && truthy(c.get("image"));
    let ctl = |k: &str| match p.get(k) {
        Some(Value::Array(a)) => a.iter().any(on),
        Some(c) => on(c),
        None => false,
    };
    let sampled = matches!(mode, "txt2img" | "img2img");
    let name = families::label(fam);
    let mut out = vec![];
    if ctl("control") && !(fam == families::ANIMA && sampled) {
        out.push(format!("構圖控制只在 Anima 的文生圖、圖生圖有作用：這次（{name}・{mode}）沒有套用"));
    }
    if ctl("moss_control") && !(fam == families::MOSS && mode == "txt2img") {
        out.push(format!("色彩／深度控制只在 MOSS 的文生圖有作用：這次（{name}・{mode}）沒有套用"));
    }
    let pose = p.get("pose_control").is_some_and(|pc| ["depth", "pose"].iter().any(|k| pc.get(*k).and_then(Value::as_str).is_some_and(|x| !x.is_empty())));
    let pose_ok = match fam {
        families::ANIMA => sampled,
        families::MOSS => mode == "txt2img",
        families::QWEN21 => true,
        _ => false,
    };
    if pose && !pose_ok {
        out.push(format!("姿勢參考圖只在 Anima（文生圖、圖生圖）、MOSS（文生圖）、Qwen 2.1 有作用：這次（{name}・{mode}）沒有套用"));
    }
    if p.get("hires").is_some_and(|h| truthy(Some(h)) && truthy(h.get("enabled"))) && (!sampled || fam == families::MMIMG) {
        if fam == families::MMIMG {
            out.push(format!("高解析修復不支援 {name}：這次沒有套用"));
        } else {
            out.push(format!("高解析修復只在文生圖、圖生圖有作用：這次（{mode}）沒有套用"));
        }
    }
    if p.get("layout").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) && !(fam == families::MOSS && sampled) {
        out.push(format!("版面框只在 MOSS 的文生圖、圖生圖有作用：這次（{name}・{mode}）沒有套用"));
    }
    if p.get("artist_mixer").is_some_and(|am| {
        truthy(Some(am))
            && truthy(am.get("enabled"))
            && am.get("chain").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty())
    }) && fam != families::ANIMA
    {
        out.push(format!("畫師混合器（Anima-Artist-Mixer）只在 Anima 家族有作用：這次（{name}）沒有套用"));
    }
    if mode == "upscale" {
        if let Some(up) = p.get("upscale") {
            let is_steppe = up
                .get("upscaler")
                .and_then(Value::as_str)
                .is_some_and(|s| s.starts_with("steppe:"));
            if is_steppe && truthy(up.get("refine")) {
                out.push("Steppe 一步潛空間放大本身免二採：AI 精修細節已自動略過".into());
            }
        }
    }
    // 跟 graphs::sample 同一個條件：Qwen 2.1 的 Turbo 走固定的 ManualSigmas
    let model = p.get("model").and_then(Value::as_str).unwrap_or("").to_lowercase();
    let qturbo = fam == families::QWEN21 && (model.contains("turbo") || crate::graphs::is_official_qwen21_turbo(&Value::Object(p.clone())));
    if fam == families::QWEN21 && model.contains("turbo") {
        if let Some(n) = p.get("steps").and_then(crate::py::int).filter(|n| *n != 8) {
            out.push(format!("Qwen 2.1 Turbo 用固定的蒸餾排程：步數 {n} 和排程器沒有作用（要調步數請換非 Turbo 的模型）"));
        }
    }
    // 跟 graphs::user_shift 同一份家族清單
    if p.get("shift").and_then(Value::as_f64).is_some_and(|v| v > 0.0) {
        if !matches!(fam, families::ANIMA | families::QWEN21 | families::MOSS | families::KREA2 | families::MMIMG) {
            out.push(format!("shift 只對 Anima、Qwen 2.1、MOSS、Krea 2、MiniMax H3 Image 有作用：這次（{name}）沒有套用"));
        } else if qturbo {
            out.push("Qwen 2.1 Turbo 用固定的蒸餾排程（直接給 sigma）：shift 沒有作用".into());
        }
    }
    if fam == families::MMIMG && matches!(mode, "txt2img" | "img2img" | "multiref" | "inpaint" | "outpaint" | "detail") {
        if let Some(n) = p.get("steps").and_then(crate::py::int).filter(|n| *n != 6) {
            out.push(format!("MiniMax H3 Image 是 6 步蒸餾模型：步數 {n} 可能讓畫質變差（建議用 6 步）"));
        }
        if let Some(c) = p.get("cfg").and_then(crate::py::float).filter(|c| (*c - 1.0).abs() > 0.01) {
            out.push(format!("MiniMax H3 Image 建議 CFG 1：目前 CFG {c} 可能過曝或失真"));
        }
    }
    out
}

/// 從 ComfyUI 目前可用的 UNET 清單挑一顆 MiniMax H3 Image 模型（優先 w4a8 量化版，8GB 友善）
pub(super) async fn pick_mmimage_model(app: &Shared) -> Option<String> {
    let (all, _) = app.comfy.image_unets().await.ok()?;
    let roots = app.paths.unet_roots();
    let names: Vec<String> = all
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .filter(|n| families::family_of(&roots, n) == families::MMIMG)
        .collect();
    names
        .iter()
        .find(|n| n.to_lowercase().contains("w4a8"))
        .or_else(|| names.first())
        .cloned()
}

/// strip / sheet / diff 若指定或自動選用 MiniMax H3 Image，先解析本機實際檔名寫進 p["mm_edit_model"]
async fn resolve_mm_edit_model(app: &Shared, p: &mut Map<String, Value>) -> Result<(), super::ApiError> {
    let mode = p.get("mode").and_then(Value::as_str).unwrap_or("");
    if !matches!(mode, "strip" | "sheet" | "diff") {
        return Ok(());
    }
    let eng = p
        .get(mode)
        .and_then(|v| v.get("engine"))
        .and_then(Value::as_str)
        .unwrap_or("auto");
    let model = p.get("model").and_then(Value::as_str).unwrap_or("");
    let cur_is_mm = !model.starts_with(image_wf::PREFIX)
        && families::family_of(&app.paths.unet_roots(), model) == families::MMIMG;
    let want_mm = eng == families::MMIMG || (eng == "auto" && cur_is_mm);
    if !want_mm {
        p.shift_remove("mm_edit_model");
        return Ok(());
    }
    let explicit = p.get("strip").and_then(|v| v["edit_model"].as_str()).filter(|s| !s.is_empty() && mode == "strip");
    let chosen = if let Some(name) = explicit {
        name.to_owned()
    } else if cur_is_mm && !model.is_empty() {
        model.to_string()
    } else {
        pick_mmimage_model(app)
            .await
            .ok_or_else(|| bad("找不到 MiniMax H3 Image 模型，請先安裝或把改圖引擎換回 Qwen 2.1"))?
    };
    p.insert("mm_edit_model".into(), json!(chosen));
    Ok(())
}

/// 決定用哪個流程、家族，並照家族篩 LoRA。不碰 ComfyUI（匯出內建工作流也用它）
/// 影片要用哪個模型：請求指定的（重跑、放大成正式版）→ 設定裡選的
pub(crate) fn video_engine(paths: &crate::paths::Paths, p: &Map<String, Value>) -> String {
    let e = match p.get("video_engine").and_then(Value::as_str).filter(|e| !e.is_empty()) {
        Some(e) => e.to_string(),
        None => settings::load(&paths.settings).get("video_engine").and_then(Value::as_str).unwrap_or(video_wf::BUILTIN).to_string(),
    };
    video_wf::normalize_engine(&e).to_string()
}

fn prepare(app: &Shared, mut p: Map<String, Value>) -> Result<Prepared, super::ApiError> {
    let paths = &app.paths;
    // 這兩個每次重新判斷（重跑舊任務時 params 裡留著上一次的）
    p.shift_remove("image_workflow");
    p.shift_remove("wf_model_from_page");
    let mode = p.get("mode").and_then(Value::as_str).unwrap_or("txt2img").to_string();
    let video = mode == "video";
    let mut flow = None;
    // 影片模型：請求指定的（重跑、放大成正式版）→ 設定裡選的。記進 params，重跑時用同一個
    if video {
        let engine = video_engine(paths, &p);
        // 內建 H3 在 submit_jobs 就轉去 api_h3，不經過這裡（匯出內建工作流這類呼叫也不支援 H3）
        if engine == video_wf::BUILTIN {
            return Err(bad("內建影片（MiniMax H3）不經過生圖流程：從「動起來」或導演台送出"));
        }
        flow = Some(Flow::Video(video_wf::load(&video_wf::dir(&paths.data), &engine).map_err(bad)?));
        p.insert("video_engine".into(), json!(engine));
    }
    let is_remote_node = p
        .get("node")
        .and_then(Value::as_str)
        .is_some_and(|id| app.pool.is_remote(id));
    let model = p.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    let fam: String;
    // 篩 LoRA 用的家族；None＝不篩（工作流組認不出家族）
    let lora_fam: Option<String>;
    let from_set = model.strip_prefix(image_wf::PREFIX).map(str::to_string);
    if let Some(id) = &from_set {
        // 生成頁模型選單選了「⚙ 工作流：…」：模型照工作流，模式限它有的
        let modes = || image_wf::MODES.map(image_wf::mode_name).join("、");
        if !image_wf::MODES.contains(&mode.as_str()) {
            return Err(bad(format!("匯入的工作流只能做{}：這個功能請換回一般模型", modes())));
        }
        let set = image_wf::load(&image_wf::dir(&paths.data), id).map_err(bad)?;
        if !image_wf::has_mode(&set, &mode) {
            let have: Vec<&str> = image_wf::modes_of(&set).into_iter().map(image_wf::mode_name).collect();
            return Err(bad(format!(
                "工作流「{}」沒有{}的工作流（只有：{}）。到「設定 → 模型與工作流」補一個，或換回一般模型",
                set["name"].as_str().unwrap_or(id),
                image_wf::mode_name(&mode),
                have.join("、")
            )));
        }
        lora_fam = Some(api_wf::set_family(paths, &set)).filter(|f| f != families::OTHER);
        p.insert("image_workflow".into(), json!(id));
        flow = Some(Flow::Image { set, mode: mode.clone() });
        fam = "custom".to_string();
    } else {
        if !video && !is_remote_node {
            if let Some(e) = families::missing_model(&paths.unet_roots(), &model) {
                return Err(bad(e));
            }
        }
        fam = if is_remote_node {
            families::family_of_remote(&paths.unet_roots(), &model).to_string()
        } else {
            families::family_of(&paths.unet_roots(), &model).to_string()
        };
        lora_fam = Some(fam.clone());
        // 內建功能被使用者的工作流取代了（「取代內建功能」）：這個家族的這個模式有指定工作流組、而且組裡有這個模式
        if !video && flow.is_none() {
            let flows = settings::load(&paths.settings).get("feature_flows").cloned().unwrap_or(Value::Null);
            let builtin = truthy(p.get("builtin"));
            if let Some(id) = image_wf::pick_flow(&flows, &fam, &mode, builtin) {
                let needs_snapref = matches!(fam.as_str(), ANIMA | MOSS) && mode == "multiref" && p.contains_key("snapref");
                match image_wf::load(&image_wf::dir(&paths.data), id) {
                    Ok(set) if image_wf::has_mode(&set, &mode) => {
                        if needs_snapref && (fam == MOSS || !image_wf::has_multiref_snapref(&set) || p["snapref"]["two_characters"] == true || p["snapref"]["mode"] == "mix" || p["snapref"]["adapter"].is_string()) {
                            eprintln!("取代內建功能：工作流組「{id}」的多圖參考沒有可用的受管 SnapRef 槽位，改用內建的");
                        } else {
                            p.insert("image_workflow".into(), json!(id));
                            p.insert("wf_model_from_page".into(), json!(true));
                            flow = Some(Flow::Image { set, mode: mode.clone() });
                        }
                    }
                    // 工作流組被刪了、或那個模式被刪了：回到內建
                    _ => eprintln!("取代內建功能：找不到工作流組「{id}」的{}，改用內建的", image_wf::mode_name(&mode)),
                }
            }
        }
    }
    // 檔頭認得出是 SD 1.5／Flux／SD3，但內建流程沒有它們的節點圖：以前會靜默走 Anima 那條（UNETLoader＋Anima 的文字編碼器），
    // ComfyUI 才報一個看不懂的形狀錯誤。認不出來的（other）照舊放行：新微調的檔頭可能只是沒見過
    if !video && flow.is_none() && fam != families::OTHER && fam != "custom" && !families::is_builtin(&fam) {
        return Err(bad(format!(
            "「{model}」是{}的模型，內建流程不會畫。到「設定 → 模型與工作流」匯入它用的 ComfyUI 工作流，再從模型選單選「⚙ 工作流」那一項",
            families::label(&fam)
        )));
    }
    if !video && flow.is_none() && families::is_gguf(&model) && !families::supports_image_gguf(&fam) {
        return Err(bad(format!("「{model}」無法用內建生圖流程載入。GGUF 需符合支援的繪圖架構，SDXL 需整包 checkpoint。請匯入模型作者提供的 ComfyUI 工作流。")));
    }
    let mut notes = if flow.is_none() && !video { ignored_notes(&p, &fam, &mode) } else { vec![] };
    if let Some(Flow::Image { set, mode: m }) = &flow {
        if m == "multiref" {
            if let Ok(a) = image_wf::analyze(&set["graphs"][m.as_str()], m) {
                let count=p.get("refs").and_then(Value::as_array).map_or(0,|rs|rs.iter().filter(|r|r["image"].as_str().is_some_and(|x|!x.is_empty())).count());
                let kept:Vec<_>=a.refs.iter().filter(|(n,_)|*n>count).map(|(n,_)|format!("ref{n}")).collect();
                if !kept.is_empty(){ notes.push(format!("{} 未提供新圖，沿用工作流原圖。",kept.join("、"))); }
                if a.snapref.is_some() {notes.push("自訂參考工作流：權重檔與進階分支依範本；請核對匯出的實際設定。".into());}
            }
        }
    }
    p.insert("family".into(), json!(fam));
    // 一鍵脫衣：改圖指令和精修 tag 是外部內容補丁（feature_strip），這裡照 target／keep 算好塞進 params，
    // graph 本身不含露骨文字；沒裝補丁就擋下。
    if mode == "strip" {
        let pack = crate::feature_strip::load(&paths.data, &paths.res).ok_or_else(|| {
            bad("還沒安裝「一鍵脫衣」的內容補丁。到「設定 → 外掛功能」匯入，或把 pack.json 放進 <資料>\\plugins\\strip\\")
        })?;
        let st = p.get("strip").cloned().unwrap_or_else(|| json!({}));
        let g = |k: &str, d: &str| st.get(k).and_then(Value::as_str).unwrap_or(d).to_string();
        let (target, keep) = (g("target", "female"), g("keep", "all"));
        let mut stm = st.as_object().cloned().unwrap_or_default();
        stm.insert("qwen_prompt".into(), json!(pack.qwen_prompt(&target, &keep, &g("extra", ""))));
        stm.insert("refine_tags".into(), json!(pack.refine_tags(&target, &keep, &g("tags", ""))));
        p.insert("strip".into(), Value::Object(stm));
    }
    // LoRA 照家族篩。工作流組認不出家族就全留；認得出家族時，家族看不出來（other）的 LoRA 也留（可能只是檔頭格式沒見過）
    let lora_roots = paths.lora_roots();
    let lora_meta = app.db.lora_meta().unwrap_or_default();
    if mode == "strip" {
        let st = &p["strip"];
        let engine = st["engine"].as_str().unwrap_or("auto");
        let edit = if engine == families::MMIMG || (engine == "auto" && fam == families::MMIMG) {
            families::MMIMG
        } else { families::QWEN21 };
        let safe = |s: &str| !s.contains([':', '\0']) && !s.split(['/', '\\']).any(|v| matches!(v, "" | "." | ".."));
        for (stage, expected) in [("edit", edit), ("refine", st["refine_family"].as_str().unwrap_or(ANIMA))] {
            if stage == "refine" && st["refine"] == false { continue; }
            let key = format!("{stage}_model");
            if let Some(name) = st[&key].as_str() {
                if !safe(name) { return Err(bad("請從模型清單選擇底模")); }
                let roots = paths.unet_roots();
                let actual = if is_remote_node { families::family_of_remote(&roots, name) } else {
                    if let Some(e) = families::missing_model(&roots, name) { return Err(bad(e)); }
                    families::family_of(&roots, name)
                };
                if actual != expected { return Err(bad(format!("底模「{name}」與 {expected} 不相容，請重新選擇"))); }
            } else if stage == "refine" && expected != ANIMA {
                return Err(bad("請指定精修底模"));
            }
            for item in st[format!("{stage}_loras")].as_array().into_iter().flatten() {
                let name = item["name"].as_str().unwrap_or("");
                if !safe(name) || !(-2.0..=3.0).contains(&item["strength"].as_f64().unwrap_or(1.0)) {
                    return Err(bad("請檢查 LoRA 名稱與權重"));
                }
                let actual = if is_remote_node { families::lora_family_remote(&lora_roots, name, lora_meta.get(name)) }
                    else { families::lora_family(&lora_roots, name, lora_meta.get(name)) };
                if actual != expected { return Err(bad(format!("LoRA「{name}」與 {expected} 不相容"))); }
            }
        }
    }
    let (mut kept, mut skipped) = (vec![], vec![]);
    for l in p.get("loras").and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = l["name"].as_str() else { continue };
        let fits = match &lora_fam {
            None => true,
            Some(f) => {
                let lf = if is_remote_node {
                    families::lora_family_remote(&lora_roots, name, lora_meta.get(name))
                } else {
                    families::lora_family(&lora_roots, name, lora_meta.get(name))
                };
                lf == f || ((from_set.is_some() || is_remote_node) && lf == families::OTHER)
            }
        };
        if fits {
            kept.push(l.clone());
        } else {
            skipped.push(name.to_string());
        }
    }
    p.insert("loras".into(), json!(kept));
    // 以前內建 LTX 的影片 LoRA 欄位（舊網頁、重跑舊任務會帶來）：LTX 退場，丟掉
    p.shift_remove("video_loras");
    Ok(Prepared { p, video, flow, fam, skipped, notes })
}

fn training_note(training_local: bool, to_local_comfy: bool) -> Option<&'static str> {
    (training_local && to_local_comfy).then_some("本機正在訓練 LoRA，出圖可能很慢或讓訓練失敗")
}

fn add_job_notes(app: &Shared, jobs: &mut [Value], ignored: &[String]) {
    let local = super::api_train::training_id().and_then(|id| super::api_train::load(app, &id).ok())
        .is_some_and(|p| p["run"]["target"] == "local");
    for job in jobs {
        let mut notes = ignored.to_vec();
        // submit_one 只在非主節點寫 node；內建 H3 直接送本機。
        if let Some(note) = training_note(local, job["node"].is_null()) {
            if !notes.iter().any(|s| s == note) { notes.push(note.into()); }
        }
        if !notes.is_empty() { job["notes"] = json!(notes); }
    }
}

/// 同 submit，回傳 [{"job": 任務編號, "seed": 種子}]（導演台自己等任務跑完）。
/// 有因為家族不合而略過的 LoRA，每個 job 多一個 skipped_loras（檔名清單）；有給了卻沒作用的參數，多一個 notes（白話句子）
pub async fn submit_jobs(
    app: &Shared,
    p: Map<String, Value>,
    count: i64,
) -> Result<Vec<Value>, super::ApiError> {
    super::api_tela::jobs::cool().await;
    // 影片用內建的 H3（請求指定、或設定選的；舊的 ltx23 也算）：換成 H3 參數排進本機 ComfyUI。匯入的影片工作流照舊走 prepare
    if p.get("mode").and_then(Value::as_str) == Some("video") && video_engine(&app.paths, &p) == video_wf::BUILTIN {
        let mut jobs = super::api_h3::submit_from_gen(app, &p, count).await?;
        add_job_notes(app, &mut jobs, &[]);
        return Ok(jobs);
    }
    // 工作節點：任何一台在線就能送（只有主節點時＝主節點在線）
    if !app.pool.loads().iter().any(|l| l.online) {
        return Err(bad("ComfyUI 沒有連線。解法：重新開啟「繪匣 PaintDeck」。"));
    }
    // 站剛開、還沒問過 ComfyUI 模型放哪些資料夾（每分鐘問一次）就找不到模型檔：先問一次再判斷家族（第一百九十一筆）
    let model = p.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    if !model.starts_with(image_wf::PREFIX) && families::missing_model(&app.paths.unet_roots(), &model).is_some() {
        let u = app.comfy.url().to_string();
        let _ = blocking(move || crate::model_dirs::refresh_live(&u)).await;
    }
    let mut p = p;
    resolve_mm_edit_model(app, &mut p).await?;
    let mut prep = prepare(app, p)?;
    // 舊配方或 API 可繞過選單直送。只查實際要使用的節點，不用主機的檔案清單限制自動分派。
    if !prep.video && prep.flow.is_none() {
        if let Some(name) = prep.p.get("model").and_then(Value::as_str).filter(|s| families::is_gguf(s)) {
            let target = prep.p.get("node").and_then(Value::as_str).and_then(|id| app.pool.get(id))
                .or_else(|| app.pool.single().then(|| app.comfy.clone()));
            if let Some(c) = target {
                let list = c.options("UnetLoaderGGUF", "unet_name").await
                    .map_err(|e| bad(format!("讀不到 UnetLoaderGGUF。請確認目前的 ComfyUI 已啟用 ComfyUI-GGUF。{}", e.0)))?;
                if !list.iter().any(|v| v.as_str() == Some(name)) {
                    return Err(bad(format!("UnetLoaderGGUF 找不到「{name}」。請確認檔案在這台 ComfyUI 的 models/diffusion_models 或 models/unet，再重新整理模型清單。")));
                }
            }
        }
    }
    prepare_snapref(app, &mut prep).await?;
    let Prepared { mut p, video, flow, fam, skipped, notes } = prep;
    // AI 改寫的 llama-server 在 GPU 上會占掉 5～6GB，ComfyUI 會爆顯存：先關掉（正在改寫就等它寫完）
    if !video && flow.is_none() && app.pool.single() && p.get("mode").and_then(Value::as_str)==Some("txt2img")
        && !p.contains_key("hires") && !p.contains_key("steppe") && !p.contains_key("control") {
        let bytes=p.get("model").and_then(Value::as_str).and_then(|n|families::resolve(&app.paths.unet_roots(),n)).and_then(|p|p.metadata().ok()).map(|m|m.len());
        let dim=|k:&str|p.get(k).and_then(Value::as_i64).unwrap_or(0).max(0);
        app.pe.before_image(bytes,count,dim("width").saturating_mul(dim("height"))).await.map_err(bad)?;
    } else {
        app.pe.release_for_generation().await.map_err(bad)?;
    }
    if video {
        // 影片模型＋文字編碼器約 42GB，比 32GB 記憶體大：上一個任務留下的模型不清掉，取樣每步會慢 5 倍（2026-10-11 實測）。
        // /free 回傳是空的，失敗也照送（只是會比較慢）
        if let Err(e) = app
            .comfy
            .post(
                "/free",
                &json!({"unload_models": true, "free_memory": true}),
            )
            .await
        {
            eprintln!("影片前 ComfyUI /free：{}", e.0);
        }
    }
    if count > 1 {
        let batch_id = format!(
            "b_{:x}_{:06x}",
            (now() * 1000.0) as u64,
            rand::random::<u32>() & 0xff_ffff
        );
        p.insert("_batch".into(), json!(batch_id));
    }
    let p = Value::Object(p);
    let mut jobs: Vec<Value> = vec![];
    for i in 0..count {
        match submit_one(app, &p, i, video, &fam, flow.as_ref()).await {
            Ok(j) => jobs.push(j),
            Err(e) => {
                // 送到一半失敗：前面已經排進 ComfyUI 的幾張也收回，免得網頁說失敗、背景卻還在畫（使用者再按一次就重複了）
                let pids: Vec<String> = jobs.iter().filter_map(|j| j["job"].as_str().map(str::to_owned)).collect();
                app.pool.cancel(&pids).await;
                return Err(e);
            }
        }
    }
    if !skipped.is_empty() {
        for j in &mut jobs {
            j["skipped_loras"] = json!(skipped);
        }
    }
    add_job_notes(app, &mut jobs, &notes);
    Ok(jobs)
}

/// 組圖失敗 → 回給網頁的錯誤（找不到輸入圖片的補上解法）
fn build_error(e: graphs::GraphError) -> super::ApiError {
    if e.0.starts_with("找不到輸入圖片：") {
        return bad(format!("{}。解法：重新放一次圖片（上傳暫存可能被清掉了）。", e.0));
    }
    bad(e.0)
}

/// 送出第 i 張（種子 +i），回傳 {"job", "seed"}。flow＝自訂的影片工作流或生圖工作流組；沒有就用內建的
async fn submit_one(
    app: &Shared,
    p: &Value,
    i: i64,
    video: bool,
    fam: &str,
    flow: Option<&Flow>,
) -> Result<Value, super::ApiError> {
    let paths = &app.paths;
    {
        let mut pp = p.clone();
        if video {
            // 封面（第一格）的檔名：縮圖 API 看到 mp4 會去找 AnimaWeb/_poster/<poster>_*.png
            pp["poster"] = json!(format!("{:016x}", random_seed() as u64 ^ (i as u64) << 48));
        }
        let p = pp;
        let (pp, input) = (p.clone(), paths.input.clone());
        let built = match flow.cloned() {
            Some(Flow::Image { set, mode }) => blocking(move || image_wf::build(&pp, &set, &mode, &input, i)).await,
            Some(Flow::Video(wf)) => blocking(move || video_wf::build(&pp, &wf, &input, i)).await,
            None => blocking(move || graphs::build_for_submit(&pp, &input, i)).await,
        };
        let (nodes, mut info) = built.map_err(build_error)?;
        info["idea"] = if truthy(p.get("idea")) {
            p["idea"].clone()
        } else {
            json!("")
        };
        let mut params = p.clone();
        params["seed"] = info["seed"].clone();
        params["prompt_resolved"] = info["prompt"].clone();
        // 工作節點：挑一台送（網頁「丟哪台」＝params.node；只有主節點時跟以前一樣）
        let manual = p.get("node").and_then(Value::as_str).map(str::to_owned);
        let (pid, node) = app
            .pool
            .submit(&Value::Object(nodes), &json!({"anima_params": params}), fam, manual.as_deref(), video)
            .await
            .map_err(bad)?;
        if node != crate::nodes::MAIN {
            params["_node"] = json!(node);
        }
        app.db.add_job(&pid, &params, &info)?;
        app.pool.sync_job(&pid).await;
        *app.last_family.lock().unwrap_or_else(|e| e.into_inner()) = fam.to_string();
        let mut out = json!({"job": pid, "seed": info["seed"]});
        if node != crate::nodes::MAIN {
            out["node"] = json!(node);
        }
        if let Ok(Some(row)) = app.db.job(&pid) {
            if let Some(status) = row.get("status").and_then(Value::as_str) {
                if matches!(status, "done" | "error" | "cancelled" | "lost") {
                    out["status"] = json!(status);
                    if let Some(err) = row.get("error").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        out["error"] = json!(err);
                    }
                    if status == "done" && app.db.job_image_count(&pid).unwrap_or(0) == 0 {
                        out["cached_empty"] = json!(true);
                    }
                }
            }
        }
        Ok(out)
    }
}

/// POST /api/gen/export_graph {"params": 生成頁的參數, "save"?: true, "dir"?: 從哪個資料夾開始}：把內建功能（照這些參數）組成的節點圖加上槽位標記，
/// ComfyUI 連得上（拿得到 /object_info）就存成 ComfyUI 畫布（UI）格式 JSON（anima_<模式>_<日期>.json，可直接放進 workflows 資料夾）；
/// 連不上則退回 API 格式。不送進 ComfyUI。
/// save：跳「另存新檔」讓使用者選位置 → {"ok", "path", "name", "mode", "family", "filled": 補了哪些佔位圖, "format": "ui"|"api"}｜{"cancelled": true}；沒給就照舊下載。
/// 標記（{{prompt}}、{{negative}}、{{image}}、{{mask}}、{{refN}}、{{model}}、{{sampler}}、Save Image 的 {{mode:…}}）寫在節點標題或文字欄位，
/// 使用者在 ComfyUI 改好再匯入，生圖站才知道要把提示詞、圖、遮罩、模型放哪裡（image_wf::mark_for_export）。
/// 還沒放輸入圖、遮罩、參考圖的，用佔位圖代替（image_wf::export_placeholders）
pub async fn export_graph(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let Some(Value::Object(mut p)) = body.get("params").cloned() else {
        return Err(bad("送來的資料格式不對：缺少 params"));
    };
    validate_generation(&app, &mut p)?;
    // 只匯得出工作流組也有的模式（匯回去才有地方放）
    let m = p.get("mode").and_then(Value::as_str).unwrap_or("txt2img");
    if !image_wf::MODES.contains(&m) {
        let names: Vec<&str> = image_wf::MODES.iter().map(|m| image_wf::mode_name(m)).collect();
        return Err(bad(format!("這個功能沒辦法存成工作流（可以的：{}）", names.join("、"))));
    }
    resolve_seed(&mut p)?;
    // 一定是內建的那份，不管這個功能有沒有被別的工作流取代
    p.insert("builtin".into(), json!(true));
    let mut prep = prepare(&app, p)?;
    prepare_snapref(&app, &mut prep).await?;
    if prep.flow.is_some() {
        return Err(bad("這是匯入的工作流，本來就是 ComfyUI 的工作流：到「設定 → 模型與工作流」按它的「匯出」"));
    }
    let (mut pm, input) = (prep.p, app.paths.input.clone());
    let (pm, filled) = blocking(move || {
        let r = image_wf::export_placeholders(&mut pm, &input);
        (pm, r)
    })
    .await;
    let filled = filled.map_err(bad)?;
    let p = Value::Object(pm);
    let mode = p.get("mode").and_then(Value::as_str).unwrap_or("txt2img").to_string();
    let (pp, input) = (p.clone(), app.paths.input.clone());
    let (nodes, info) = blocking(move || graphs::build(&pp, &input, 0)).await.map_err(build_error)?;
    let mut marked = p;
    marked["prompt_resolved"] = info["prompt"].clone();
    marked["negative_resolved"] = info["negative"].clone();
    // 放大這類沒有主模型的流程，匯回來要靠這個才知道是哪個家族的
    marked["family"] = json!(&prep.fam);
    let graph = image_wf::mark_for_export(&nodes, &marked);
    // ComfyUI 連得上就轉畫布格式（放 workflows 資料夾也開得起來）；連不上照舊存 API 格式並回報 format="api"
    let (out, format) = match app.comfy.object_info_all().await {
        Ok(oi) => match image_wf::api_to_ui(&graph, &oi) {
            Ok(ui) => (ui, "ui"),
            Err(_) => (graph, "api"),
        },
        Err(_) => (graph, "api"),
    };
    let name = format!("anima_{mode}_{}.json", chrono::Local::now().format("%Y%m%d"));
    if !truthy(body.get("save")) {
        return api_wf::json_download(&name, &out);
    }
    match api_wf::json_save("存成 ComfyUI 工作流", &name, &out, body.get("dir").and_then(Value::as_str)).await? {
        Some(path) => ok(json!({"ok": true, "path": path, "name": name, "mode": mode, "family": prep.fam, "filled": filled, "format": format})),
        None => ok(json!({"cancelled": true})),
    }
}

// ---------------------------------------------------------------- 任務面板
pub async fn jobs_list(
    State(app): State<Shared>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let limit = match q.get("limit") {
        Some(s) => s.trim().parse::<i64>().map_err(|_| bad("limit 要是整數"))?,
        None => 60,
    }
    .clamp(1, 300);
    let db = &app.db;
    let mut rows = match q.get("id") {
        Some(id) => db.job_rows(1, Some(id))?,
        None => db.jobs(limit)?,
    };
    let mut avg: HashMap<(String, String), Value> = HashMap::new();
    for r in rows.iter_mut() {
        if !matches!(r["status"].as_str(), Some("queued" | "running")) {
            continue;
        }
        let model = r["summary"]["model"].as_str().map(str::to_owned);
        let mode = r["summary"]["mode"].as_str().map(str::to_owned);
        let k = (
            model.clone().unwrap_or_default(),
            mode.clone().unwrap_or_default(),
        );
        if !avg.contains_key(&k) {
            let a = db
                .avg_seconds(model.as_deref(), mode.as_deref(), 20)?
                .or(db.avg_seconds(model.as_deref(), None, 20)?)
                .or(db.avg_seconds(None, None, 20)?);
            avg.insert(k.clone(), json!(a));
        }
        r.insert("avg_seconds".into(), avg[&k].clone());
    }
    let l = app.comfy.live();
    ok(json!({"jobs": rows, "running": l.running, "progress": l.progress, "now": now()}))
}

/// 用同樣的參數（含種子、已展開的 {a|b}）再跑一次
pub async fn jobs_retry(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let id = body.get("job").and_then(Value::as_str).unwrap_or("");
    let job = app.db.job(id)?.ok_or_else(|| not_found("找不到這個任務"))?;
    let mut p = job["params"].as_object().cloned().unwrap_or_default();
    if truthy(p.get("prompt_resolved")) {
        if let Some(r) = p.shift_remove("prompt_resolved") {
            p.insert("prompt".into(), r);
        }
    }
    if truthy(body.get("new_seed")) {
        p.insert("seed".into(), json!(random_seed()));
    }
    submit(&app, p, 1).await
}

/// 「清掉已結束的」：只刪任務紀錄，圖不動
pub async fn jobs_clear(State(app): State<Shared>) -> ApiResult {
    app.db.run(
        "DELETE FROM jobs WHERE status NOT IN ('queued','running')",
        [],
    )?;
    ok(json!({"ok": true}))
}

pub async fn interrupt(State(app): State<Shared>) -> ApiResult {
    app.pool
        .broadcast("/interrupt", &json!({}))
        .await
        .map_err(internal)?;
    ok(json!({"ok": true}))
}

pub async fn clear_queue(State(app): State<Shared>) -> ApiResult {
    let open = app.db.open_jobs()?;
    app.pool
        .broadcast("/queue", &json!({"clear": true}))
        .await
        .map_err(internal)?;
    app.pool
        .broadcast("/interrupt", &json!({}))
        .await
        .map_err(internal)?;
    // 把資料庫裡還沒結束的任務也收掉；不然它們永遠停在 queued，恢復原廠會一直被擋、導演台／助手的等待也不會停
    for job in open {
        if !app.db.cancel_open_job(&job, true)? { continue; }
        app.hub
            .send(json!({"type": "finish", "job": job, "status": "cancelled"}));
    }
    ok(json!({"ok": true}))
}

pub async fn cancel(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let job = body
        .get("job")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("缺少 job"))?
        .to_string();
    if job.trim().is_empty() { return Err(bad("缺少 job")); }
    let status = app.pool.cancel_one(&job).await.map_err(internal)?;
    ok(json!({"ok": true, "status": status}))
}

// ---------------------------------------------------------------- 系統狀態
fn pick_nvidia_vram<'a>(
    cards: &'a [crate::gpu::NvidiaVram],
    comfy_name: &str,
) -> Option<&'a crate::gpu::NvidiaVram> {
    // ComfyUI 可能在名稱前加上「cuda:0 」。
    let name = comfy_name.trim();
    let name = name
        .strip_prefix("cuda:")
        .and_then(|s| s.split_once(char::is_whitespace))
        .map_or(name, |(_, model)| model.trim_start());
    let mut matches = cards.iter().filter(|card| card.name.eq_ignore_ascii_case(name));
    match (matches.next(), matches.next()) {
        (Some(card), None) => Some(card),
        _ => cards.first(),
    }
}

fn system_vram(device: Option<&Value>, cards: &[crate::gpu::NvidiaVram]) -> Option<Value> {
    let device_data = device.unwrap_or(&Value::Null);
    let comfy_name = device_data["name"]
        .as_str()
        .unwrap_or("")
        .split(" : ")
        .next()
        .unwrap_or("");
    let matched = pick_nvidia_vram(cards, comfy_name);
    let (name, total, free, source) = match matched {
        Some(card) => (
            card.name.as_str(),
            json!(card.total_bytes),
            json!(card.total_bytes.saturating_sub(card.used_bytes)),
            "nvidia-smi",
        ),
        None => {
            let device = device?;
            (comfy_name, device["vram_total"].clone(), device["vram_free"].clone(), "comfyui")
        }
    };
    let mut result = json!({
        "name": name, "total": total, "free": free, "source": source,
        "torch_total": device_data["torch_vram_total"], "torch_free": device_data["torch_vram_free"],
    });
    if let Some(load) = matched.and_then(|card| card.load) {
        result["load"] = json!(load);
    }
    Some(result)
}

pub async fn system(State(app): State<Shared>) -> ApiResult {
    let live = app.comfy.live();
    let mut out = json!({"version": VERSION, "online": live.online, "pe": app.pe.status(), "comfy_url": app.comfy.url()});
    // 自己開的 ComfyUI 沒開起來或自己關掉了：從 comfyui.log 找出來的原因（launcher.rs），離線時才帶
    if !live.online {
        out["comfy_note"] = json!(crate::launcher::note());
    }
    let output = app.paths.output.clone();
    if let Some((free, total)) = crate::maint::disk_usage(&output) {
        let s = output.to_string_lossy().to_string();
        let drive = if s.len() >= 2 && s.as_bytes()[1] == b':' {
            s[..2].to_string()
        } else {
            s
        };
        out["disk"] = json!({"path": drive, "free": free, "total": total});
    }
    let mut device = None;
    if live.online {
        match app.comfy.get("/system_stats").await {
            Ok(st) => {
                let sys = &st["system"];
                out["ram"] = json!({"total": sys["ram_total"], "free": sys["ram_free"]});
                out["comfy_version"] = sys["comfyui_version"].clone();
                if let Some(devs) = st["devices"].as_array() {
                    device = devs.iter().find(|d| d["type"] == "cuda").or(devs.first()).cloned();
                }
            }
            Err(e) => out["error"] = json!(e.0),
        }
    }
    if let Some(vram) = system_vram(device.as_ref(), &crate::gpu::nvidia_vram().await) {
        out["vram"] = vram;
    }
    ok(out)
}

#[cfg(test)]
mod system_tests {
    use super::*;
    use crate::gpu::NvidiaVram;

    fn card(index: u32, name: &str, total_bytes: u64, used_bytes: u64) -> NvidiaVram {
        NvidiaVram { index, name: name.into(), used_bytes, total_bytes, load: None }
    }

    #[test]
    fn picks_unique_nvidia_model_or_first_card() {
        let mut cards = vec![
            card(0, "NVIDIA RTX A4000", 16000, 2000),
            card(1, "NVIDIA GeForce RTX 3070", 8000, 3000),
        ];
        assert_eq!(pick_nvidia_vram(&cards, "cuda:0 NVIDIA GeForce RTX 3070"), Some(&cards[1]));
        assert_eq!(pick_nvidia_vram(&cards, "nvidia geforce rtx 3070"), Some(&cards[1]));
        assert_eq!(pick_nvidia_vram(&cards, "AMD Radeon"), Some(&cards[0]));
        cards.push(card(2, "NVIDIA GeForce RTX 3070", 8000, 4000));
        assert_eq!(pick_nvidia_vram(&cards, "NVIDIA GeForce RTX 3070"), Some(&cards[0]));
    }

    #[test]
    fn nvidia_vram_replaces_comfy_totals_and_works_offline() {
        let device = json!({
            "name": "cuda:0 NVIDIA GeForce RTX 3070 : cudaMallocAsync",
            "vram_total": 7999, "vram_free": 6555, "torch_vram_total": 900, "torch_vram_free": 500,
        });
        let cards = [
            card(0, "NVIDIA RTX A4000", 16000, 20000),
            card(1, "NVIDIA GeForce RTX 3070", 8000, 3000),
        ];
        assert_eq!(
            system_vram(Some(&device), &cards),
            Some(json!({
                "name": "NVIDIA GeForce RTX 3070", "total": 8000, "free": 5000,
                "torch_total": 900, "torch_free": 500, "source": "nvidia-smi",
            })),
        );
        assert_eq!(
            system_vram(None, &cards),
            Some(json!({
                "name": "NVIDIA RTX A4000", "total": 16000, "free": 0,
                "torch_total": null, "torch_free": null, "source": "nvidia-smi",
            })),
        );
    }

    #[test]
    fn keeps_comfy_vram_without_nvidia_readings() {
        let device = json!({
            "name": "AMD Radeon : allocator",
            "vram_total": 7999, "vram_free": 6555, "torch_vram_total": 900, "torch_vram_free": 500,
        });
        assert_eq!(
            system_vram(Some(&device), &[]),
            Some(json!({
                "name": "AMD Radeon", "total": 7999, "free": 6555,
                "torch_total": 900, "torch_free": 500, "source": "comfyui",
            })),
        );
        assert_eq!(system_vram(None, &[]), None);
    }
}

/// 叫 ComfyUI 卸載模型、清顯存，並一併關掉內建改寫模型與本機文字服務（Strata 等）
pub async fn free_vram(State(app): State<Shared>) -> ApiResult {
    use std::time::Duration;
    // 先取消進行中的改寫，再同時處理 ComfyUI 和內建改寫模型，一邊卡住不拖累另一邊
    app.pe.cancel_all();
    let body = json!({"unload_models": true, "free_memory": true});
    let (comfy, stopped) = tokio::join!(
        tokio::time::timeout(Duration::from_secs(6), app.comfy.post("/free", &body)),
        tokio::time::timeout(Duration::from_secs(6), app.pe.stop("網頁按了釋放顯存")),
    );
    let comfy_err = match comfy {
        Ok(Ok(_)) => None,
        Ok(Err(e)) => Some(format!("ComfyUI 沒有回應：{e}")),
        Err(_) => Some("ComfyUI 逾時".to_string()),
    };
    let mut warnings: Vec<String> = comfy_err.iter().cloned().collect();
    let pe_stopped = match stopped {
        Ok(Ok(v)) => v,
        _ => {
            warnings.push("內建改寫模型沒有關閉成功".into());
            false
        }
    };
    let local_released = crate::localsvc::release() > 0;
    // Strata 卸載本身最多等 20 秒；剛取消的改寫要一點時間才會結束，失敗就隔一秒再試一次
    let local = tokio::time::timeout(Duration::from_secs(28), async {
        if crate::localsvc::handoff(false).await.is_ok() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        crate::localsvc::handoff(false).await
    })
    .await
    .unwrap_or_else(|_| Err("本機文字模型卸載逾時".into()));
    if let Err(e) = local {
        warnings.push(e);
    }
    if let Some(e) = comfy_err {
        if !pe_stopped && !local_released {
            return Err(internal(e));
        }
    }
    ok(json!({"ok": true, "pe_stopped": pe_stopped || local_released, "warnings": warnings}))
}

#[cfg(test)]
mod missing_tests {
    use super::missing_params;
    use serde_json::json;

    #[test]
    fn mmimage_defaults_preserve_overrides() {
        let mut p = json!({"steps":9}).as_object().unwrap().clone();
        super::mmimage_defaults(&mut p);
        assert_eq!(p["steps"], 9);
        assert_eq!(p["width"], 2048);
        assert_eq!(p["height"], 2048);
        assert_eq!(p["cfg"], 1);
        assert_eq!(p["sampler"], "euler");
        assert_eq!(p["scheduler"], "simple");
        assert_eq!(crate::pe::skill_guide("t2i","mmimage"), Some("qwen"));
        assert_eq!(crate::agent::family_guide("mmimage"), "qwen");
    }

    fn miss(v: serde_json::Value) -> Vec<&'static str> {
        missing_params(v.as_object().unwrap())
    }

    /// 文生圖要寬高＋步數＋CFG；要取樣的圖片模式要步數＋CFG（尺寸跟輸入圖走）；不取樣的模式、走工作流組的不擋
    #[test]
    fn missing_params_by_mode() {
        assert_eq!(miss(json!({"prompt": "a"})), ["width", "height", "steps", "cfg"]);
        assert_eq!(miss(json!({"mode": "txt2img", "width": 832, "height": 1216, "steps": 8, "cfg": 1})), Vec::<&str>::new());
        for mode in ["img2img", "inpaint", "outpaint", "multiref", "detail"] {
            assert_eq!(miss(json!({"mode": mode})), ["steps", "cfg"], "{mode}");
            assert_eq!(miss(json!({"mode": mode, "steps": null, "cfg": 1})), ["steps"], "{mode}");
            assert!(miss(json!({"mode": mode, "steps": 8, "cfg": 1})).is_empty(), "{mode}");
            assert!(miss(json!({"mode": mode, "image_workflow": "wf_abc"})).is_empty(), "{mode} 走工作流組用工作流裡的值");
        }
        for mode in ["upscale", "rembg", "video", "charsheet"] {
            assert!(miss(json!({"mode": mode})).is_empty(), "{mode}");
        }
    }

    #[test]
    fn notes_when_training() {
        let message = "本機正在訓練 LoRA，出圖可能很慢或讓訓練失敗";
        assert_eq!(super::training_note(true,true), Some(message));
        assert_eq!(super::training_note(true,false), None);
        assert_eq!(super::training_note(false,true), None);
    }

    fn notes(v: serde_json::Value, fam: &str, mode: &str) -> Vec<String> {
        super::ignored_notes(v.as_object().unwrap(), fam, mode)
    }

    /// 開了卻不會生效的參數要講出來；會生效的、沒開的、網頁預設帶的不講
    #[test]
    fn ignored_params_are_reported() {
        let ctl = json!({"control": {"enabled": true, "image": "a.png"}});
        assert!(notes(ctl.clone(), "anima", "txt2img").is_empty());
        assert!(notes(ctl.clone(), "anima", "img2img").is_empty());
        assert!(notes(ctl.clone(), "qwen21", "txt2img")[0].contains("構圖控制"));
        assert!(notes(ctl.clone(), "anima", "inpaint")[0].contains("構圖控制"));
        assert!(notes(json!({"control": [{"enabled": false, "image": "a.png"}, {"enabled": true, "image": ""}]}), "moss", "txt2img").is_empty(), "沒開、沒放圖的不算");
        assert!(notes(json!({"control": [{"enabled": true, "image": "a.png"}]}), "moss", "txt2img")[0].contains("構圖控制"));
        let pose = json!({"pose_control": {"depth": "d.png"}});
        assert!(notes(pose.clone(), "qwen21", "multiref").is_empty());
        assert!(notes(pose.clone(), "moss", "txt2img").is_empty());
        assert!(notes(pose.clone(), "moss", "img2img")[0].contains("姿勢參考圖"));
        assert!(notes(pose.clone(), "sdxl", "txt2img")[0].contains("姿勢參考圖"));
        assert!(notes(json!({"pose_control": {"depth": "", "strength": 0.5}}), "sdxl", "txt2img").is_empty());
        let hi = json!({"hires": {"enabled": true}});
        assert!(notes(hi.clone(), "anima", "txt2img").is_empty());
        assert!(notes(hi.clone(), "anima", "inpaint")[0].contains("高解析修復"));
        assert!(notes(json!({"hires": {"enabled": false}}), "anima", "inpaint").is_empty());
        assert!(notes(json!({"layout": [{"type": "text", "box": [0, 0, 1, 1]}]}), "anima", "txt2img")[0].contains("版面框"));
        assert!(notes(json!({"layout": [{"type": "text", "box": [0, 0, 1, 1]}]}), "moss", "txt2img").is_empty());
        assert!(notes(json!({"layout": []}), "anima", "txt2img").is_empty());
        let turbo = |steps: i64| json!({"model": "qwen_image_2.1_turbo_int8_convrot.safetensors", "steps": steps});
        assert!(notes(turbo(8), "qwen21", "txt2img").is_empty(), "網頁預設的 8 步不講");
        assert!(notes(turbo(20), "qwen21", "txt2img")[0].contains("步數 20"));
        assert!(notes(json!({"model": "qwen_image_2.1_int8.safetensors", "steps": 25}), "qwen21", "txt2img").is_empty());
        assert!(notes(json!({"model": "anima-turbo-v1.1.safetensors", "steps": 12}), "anima", "txt2img").is_empty());
        let am = json!({"artist_mixer": {"enabled": true, "chain": "@wlop::0.7"}});
        assert!(notes(am.clone(), "anima", "txt2img").is_empty());
        assert!(notes(am, "moss", "txt2img")[0].contains("畫師混合器"));
        assert!(notes(json!({"artist_mixer": {"enabled": false, "chain": "@wlop::0.7"}}), "moss", "txt2img").is_empty());
        assert!(notes(json!({"upscale": {"upscaler": "steppe:wan21", "refine": true}}), "anima", "upscale")[0].contains("Steppe"));
        assert!(notes(json!({"upscale": {"upscaler": "steppe:flux2", "refine": false}}), "moss", "upscale").is_empty());
    }
}
