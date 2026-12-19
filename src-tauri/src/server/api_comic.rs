//! 漫畫台 API（/api/comic/*）與背景工作（畫整頁、照資產修角色、Qwen 填字）。提示詞與存檔格式在 crate::comic。
//!
//! 背景工作一個作品同時只跑一個；進度用 hub 送 {"type":"comic", id, phase, msg, image?}：
//! phase＝msg（進度文字）／page（畫好一頁）／end／error。網頁收到 page／end 就重新讀作品。
//! 畫整頁的家族見 crate::comic 開頭（2026-12-12 起不只 MOSS）。換家族前先叫 ComfyUI /free：
//! 同一個 ComfyUI 同時留著兩個家族的模型，32GB 會被吃光卡死（2026-10-16 Anima＋Qwen 實測剩 3.4GB）。
use super::api_director::{job_image, random_seed, wait_job};
use super::api_gen::submit_jobs;
use super::run_registry::{spawn_guarded, RunGuard, RunRegistry};
use super::{bad, blocking, internal, not_found, ok, ApiError, ApiResult, Body, Shared};
use crate::agent as ag;
use crate::comic::{self as c, artist, Store};
use crate::comic_panels as c_p;
use crate::director::tx;
use crate::families::{self, MOSS};
use crate::py::now;
use axum::extract::{Path as UrlPath, State};
use serde_json::{json, Map, Value};
use std::path::Path;
use tokio_util::sync::CancellationToken;

pub struct Comic {
    pub store: Store,
    /// 作品檔「讀 → 改 → 寫」排隊
    lock: tokio::sync::Mutex<()>,
    /// 正在跑背景工作的作品 → 停止用
    runs: RunRegistry,
}

impl Comic {
    pub fn any_running(&self) -> bool {
        !self.runs.is_empty()
    }
    pub fn new(data: &Path) -> Comic {
        Comic { store: Store::new(data), lock: tokio::sync::Mutex::new(()), runs: RunRegistry::new() }
    }
    fn running(&self, id: &str) -> bool {
        self.runs.contains(id)
    }
}

fn emit(app: &Shared, id: &str, phase: &str, msg: impl Into<String>, image: Option<i64>) {
    app.hub.send(json!({"type": "comic", "id": id, "phase": phase, "msg": msg.into(), "image": image}));
}

fn load(app: &Shared, id: &str) -> Result<Value, ApiError> {
    app.comic.store.project(id).ok_or_else(|| not_found("找不到這個作品"))
}

async fn update(app: &Shared, id: &str, f: impl FnOnce(&mut Value)) -> Result<Value, ApiError> {
    let _g = app.comic.lock.lock().await;
    let mut p = load(app, id)?;
    f(&mut p);
    app.comic.store.save(&mut p).map_err(internal)?;
    Ok(p)
}

// ================================================================ 選項、作品
/// 版型、景別、對話框位置（網頁的下拉選單都從這裡來，跟組提示詞用同一份）
pub async fn meta() -> ApiResult {
    let layouts: Vec<Value> = c::LAYOUTS
        .iter()
        .map(|(id, zh, _, slots)| json!({"id": id, "name": zh, "slots": slots.iter().map(|s| s.1).collect::<Vec<_>>()}))
        .collect();
    let pairs = |v: &[(&str, &str)]| v.iter().map(|(en, zh)| json!([en, zh])).collect::<Vec<_>>();
    ok(json!({"artist":true, "comic_api":true, "panel_words":true, "layouts": layouts, "custom": {"id": "custom", "max_rows": 6, "max_cells": 4, "max_panels": c::MAX_PANELS, "max_insets": c::MAX_INSETS},
              "shots": pairs(c::SHOTS), "bubbles": pairs(c::BUBBLES)}))
}

pub async fn projects(State(app): State<Shared>) -> ApiResult {
    ok(json!({"projects": app.comic.store.projects(), "running": app.comic.runs.ids()}))
}

pub async fn project_get(State(app): State<Shared>, UrlPath(id): UrlPath<String>) -> ApiResult {
    adopt(&app, &id).await?;
    let mut p = load(&app, &id)?;
    p["running"] = json!(app.comic.running(&id));
    ok(p)
}

/// {title, copy_from?}：copy_from＝複製那個作品的設定（不複製結果）
pub async fn project_new(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let mut p = c::blank(&tx(&b["title"]));
    if let Some(src) = b.get("copy_from").map(tx).filter(|v| !v.is_empty()).and_then(|v| app.comic.store.project(&v)) {
        for k in EDITABLE {
            if !matches!(k, "title" | "book") && !src[k].is_null() {
                p[k] = src[k].clone();
            }
        }
    }
    // 新頁沿用共用設定，分鏡與成品從空白開始。複製範本也不複製候選圖。
    if b["fresh"] == true {
        p["panels"] = json!([]);
        p["script"] = json!("");
        p["book"] = b["book"].clone();
    } else if let Some(cards) = p["panels"].as_array_mut() {
        for card in cards.iter_mut().filter_map(Value::as_object_mut) {
            for key in ["takes", "pick", "locked", "crop", "letter"] { card.remove(key); }
        }
    }
    app.comic.store.save(&mut p).map_err(internal)?;
    ok(p)
}

/// 網頁可以改的欄位（runs 是背景工作寫的，網頁存檔不能蓋掉）
/// chars＝角色卡（資產抽屜加的，見 comic::chars）、loras＝漫畫台自己掛的 LoRA（2026-11-16）、size＝頁面尺寸 [寬, 高]（2026-12-06，comic::page_size）
const EDITABLE: [&str; 15] = ["book", "title", "layout", "trigger", "cast", "light", "mood", "panels", "custom", "script", "image", "count", "chars", "loras", "size"];

pub async fn project_save(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let id = tx(&b["id"]);
    let _guard = app.comic.lock.lock().await;
    if app.comic.running(&id) { return Err(bad("作品正在處理，請等完成後再存檔")); }
    let mut p = load(&app, &id)?;
    check_revision(&p, &b)?;
    for k in EDITABLE {
        if let Some(v) = b.get(k) {
            p[k] = v.clone();
        }
    }
    app.comic.store.save(&mut p).map_err(internal)?;
    ok(json!({"ok": true, "updated": p["updated"]}))
}

pub async fn project_delete(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let id = tx(&b["id"]);
    let _g = app.comic.lock.lock().await;
    if app.comic.running(&id) {
        return Err(bad("這個作品正在畫，先按「停止」"));
    }
    app.comic.store.trash(&id, &app.paths.root.join("待刪除")).map_err(internal)?;
    ok(json!({"ok": true}))
}

/// 結果清單裡拿掉一筆（圖還在圖庫）：{id, page}
pub async fn run_remove(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let id = tx(&b["id"]);
    let page = b["page"].as_i64().ok_or_else(|| bad("要給 page"))?;
    update(&app, &id, |p| {
        if let Some(a) = p["runs"].as_array_mut() {
            a.retain(|r| r["page"].as_i64() != Some(page));
        }
        // 記住是使用者自己拿掉的：讀作品時不要再從圖庫補回來（comic::adopt_runs）
        let mut hidden = p["runs_hidden"].as_array().cloned().unwrap_or_default();
        if !hidden.contains(&json!(page)) {
            hidden.push(json!(page));
        }
        let skip = hidden.len().saturating_sub(500);
        p["runs_hidden"] = json!(hidden[skip..]);
    })
    .await?;
    ok(json!({"ok": true}))
}

// ================================================================ 組參數
/// 自動挑 MOSS 模型：優先官方 SFT 版，沒有就挑第一個 MOSS（生成頁帶來的 MOSS 設定另外優先，見 page_params）
async fn pick_moss(app: &Shared) -> Option<String> {
    let (all, _) = app.comfy.image_unets().await.ok()?;
    let names: Vec<String> = all
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .filter(|n| families::family_of(&app.paths.unet_roots(), n) == MOSS)
        .collect();
    names.iter().find(|n| n.to_lowercase().contains("moss_image_sft")).or_else(|| names.first()).cloned()
}

/// 自動挑的模型用的步數：25 步 CFG 3（生圖站的 MOSS 預設）
fn auto_params(model: &str) -> Map<String, Value> {
    let v = json!({"model": model, "turbo_lora": "", "negative": "worst quality, bad anatomy, watermark, jpeg artifact", "loras": [],
                   "steps": 25, "cfg": 3.0, "sampler": "euler", "scheduler": "sgm_uniform"});
    v.as_object().cloned().unwrap_or_default()
}

/// 生成頁帶來的設定（「用生成頁目前的設定」）是哪個家族；沒帶、或是漫畫台畫不了的家族（生圖工作流、SD1.5…）＝None
fn image_family(app: &Shared, p: &Value) -> Option<&'static str> {
    let b = p["image"].as_object()?;
    // 本機找不到檔（雲端、外部資料夾還沒掃到）就信生成頁當時標的家族
    let fam = match families::family_of(&app.paths.unet_roots(), &tx(&b["model"])) {
        families::OTHER => families::BUILTIN.iter().copied().find(|f| *f == tx(&b["family"]))?,
        f => f,
    };
    c::page_family_ok(fam).then_some(fam)
}

/// 畫整頁的參數＋家族：生成頁帶來的設定是漫畫台畫得了的家族（MOSS、Qwen 2.1、Krea 2、MiniMax H3 Image、Anima、SDXL）就照用，
/// 沒帶就自動挑 MOSS（25 步 CFG 3）。2026-12-12 使用者：「把漫畫功能做兼容優化，能用其他模型畫」
async fn drawing_params(app: &Shared, p: &Value) -> Result<(Map<String, Value>, &'static str), String> {
    let (mut q, fam) = match (p["image"].as_object(), image_family(app, p)) {
        (Some(b), Some(fam)) => {
            let mut q = Map::new();
            for k in ["model", "turbo_lora", "negative", "steps", "cfg", "sampler", "scheduler", "loras", "shift", "vae", "clip_name", "clip_name2", "clip_skip", "moss_te", "mm_te", "vae_tiled"] {
                if let Some(v) = b.get(k) {
                    q.insert(k.into(), v.clone());
                }
            }
            // MiniMax H3 Image 的提示詞增強會改寫句子、弄丟台詞，整頁一律關掉
            if fam == families::MMIMG {
                q.insert("mm_pe".into(), json!(""));
            }
            (q, fam)
        }
        (Some(image), None) if image.get("model").and_then(Value::as_str).is_some_and(|m| !m.is_empty()) => {
            return Err("找不到這頁指定的繪圖模型，請重新整理清單或改選模型".into());
        }
        _ => {
            let m = pick_moss(app)
                .await
                .ok_or("自動模式找不到 MOSS-Image。請在漫畫台「繪圖模型」選擇本機已安裝的模型")?;
            (auto_params(&m), MOSS)
        }
    };
    let loras = merge_loras(q.get("loras"), &p["loras"]);
    q.insert("loras".into(), loras);
    let (w, h) = c::page_size(p);
    q.insert("mode".into(), json!("txt2img"));
    q.insert("seed".into(), json!(random_seed()));

    q.insert("width".into(), json!(w));
    q.insert("height".into(), json!(h));
    q.insert("idea".into(), json!(format!("漫畫：{}", tx(&p["title"]))));
    Ok((q, fam))
}

async fn page_params(app: &Shared, p: &Value) -> Result<(Map<String, Value>, &'static str), String> {
    let (mut q, fam) = drawing_params(app, p).await?;
    q.insert("prompt".into(), json!(c::page_prompt(p, fam)?));
    q.insert("comic".into(), json!({"id": p["id"], "kind": "page", "family": fam}));
    Ok((q, fam))
}

/// 漫畫台自己的 LoRA 清單（有勾的）接在生成頁帶來的後面；同一個 LoRA 以漫畫台的強度為準。
/// 不是 MOSS 用的 LoRA 由送出時的家族檢查略過（跟生成頁同一套，回應的 skipped_loras）
fn merge_loras(base: Option<&Value>, own: &Value) -> Value {
    let mut out: Vec<Value> = base.and_then(Value::as_array).cloned().unwrap_or_default();
    for l in own.as_array().into_iter().flatten() {
        let name = tx(&l["name"]);
        if !super::api_lib::safe_lora_name(&name) || l["enabled"] == false {
            continue;
        }
        out.retain(|o| tx(&o["name"]) != name);
        out.push(json!({"name": name, "strength": l["strength"].as_f64().unwrap_or(0.8).clamp(-3.0, 3.0)}));
    }
    json!(out)
}

/// 換模型家族前先叫 ComfyUI 卸載（回應是空的，不是 JSON，錯誤不管）。
/// 看的是全站最後送出的家族（生成頁、導演台用過別的家族也算）；開站後還沒送過＝不知道 ComfyUI 留著什麼，也卸載
async fn ensure_family(app: &Shared, fam: &str) {
    let prev = app.last_family.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if prev != fam {
        let _ = app.comfy.post("/free", &json!({"unload_models": true, "free_memory": true})).await;
    }
}

// ================================================================ 背景工作
type Step = Result<(), String>;

fn begin(app: &Shared, id: &str) -> Result<RunGuard, ApiError> {
    app.comic.runs.begin(id).ok_or_else(|| bad("這個作品已經在畫了"))
}

/// 舊版前端沒有傳版本。新版從存好稿到開始工作的空檔，若有其他視窗改稿就拒絕送出。
fn check_revision(p: &Value, b: &Value) -> Result<(), ApiError> {
    if b.get("revision").is_none() && b.get("artist").is_none() { return Ok(()); }
    if !b["revision"].is_number() || b["revision"].as_f64() != p["updated"].as_f64() {
        return Err(bad("另一個視窗已更新作品，請保留目前文字再重新載入"));
    }
    Ok(())
}

async fn begin_saved(app: &Shared, id: &str, b: &Value) -> Result<(RunGuard, Value), ApiError> {
    let _guard = app.comic.lock.lock().await;
    let p = load(app, id)?;
    check_revision(&p, b)?;
    Ok((begin(app, id)?, p))
}

/// 背景工作不管怎麼結束（含 panic）都會除名（run_registry 的 guard），作品不會永遠卡在「正在畫」
fn spawn(app: &Shared, id: &str, run: RunGuard, work: impl std::future::Future<Output = Step> + Send + 'static) {
    let (app, id, token) = (app.clone(), id.to_string(), run.token());
    spawn_guarded(run, work, move |r| {
        match r {
            Ok(()) => emit(&app, &id, "end", "完成", None),
            Err(_) if token.is_cancelled() => emit(&app, &id, "end", "已停止", None),
            Err(e) => {
                eprintln!("漫畫台 {id}：{e}");
                emit(&app, &id, "error", e, None)
            }
        }
    });
}

pub async fn stop(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let id = tx(&b["id"]);
    let _guard = app.comic.lock.lock().await;
    let t = app.comic.runs.token(&id);
    if let Some(t) = &t {
        t.cancel();
        app.pe.cancel(&format!("comic-{id}"));
        app.pe.cancel(&format!("comic-artist-{id}"));
    }
    ok(json!({"ok": t.is_some()}))
}

/// 一次送出的其他張（還在佇列或正在跑）：停止或失敗時一起拿掉，不然會留在 ComfyUI 繼續跑，結果也不會記到作品
async fn cancel_jobs(app: &Shared, pids: &[String]) {
    // 工作節點：每件找它所在的那台，正在跑的中斷、還在排的拿掉
    app.pool.cancel(pids).await;
}

/// 結果清單：最新的放最前面，最多留 MAX_RUNS 筆。同一張可能已經被 adopt 從圖庫補進來了：拿掉舊的那筆再放
fn push_run(p: &mut Value, run: Value) {
    let mut list = p["runs"].as_array().cloned().unwrap_or_default();
    list.retain(|r| r["page"] != run["page"]);
    list.insert(0, run);
    list.truncate(c::MAX_RUNS);
    p["runs"] = json!(list);
}

/// 讀作品前，把圖庫裡有、結果清單漏記的補回去（見 comic::adopt_runs）
async fn adopt(app: &Shared, id: &str) -> Result<(), ApiError> {
    let found: Vec<c::Found> = app
        .db
        .comic_images(id)?
        .iter()
        .map(|r| c::Found {
            id: r["id"].as_i64().unwrap_or(0),
            kind: tx(&r["kind"]),
            from: r["src"].as_i64(),
            seed: r["seed"].as_i64(),
            at: r["created"].as_f64(),
            family: tx(&r["family"]),
        })
        .collect();
    if found.is_empty() || !c::adopt_runs(&mut load(app, id)?, &found) {
        return Ok(());
    }
    update(app, id, |p| {
        c::adopt_runs(p, &found);
    })
    .await
    .map(|_| ())
}

/// 聊天繪製只套用這次請求的分鏡文字到暫存副本。禁止改版型、底模、選圖和鎖定狀態。
fn draw_draft(p: &mut Value, b: &Value) -> Result<(), String> {
    let Some(draft) = b.get("draw_draft") else { return Ok(()); };
    let total = c::layout_of(p)?.1.len();
    let cards = draft.as_array().filter(|v| v.len() <= total).ok_or("分鏡草稿格式或格數不符")?;
    let mut seen = std::collections::HashSet::new();
    for patch in cards {
        let n = patch["index"].as_u64().filter(|n| (1..=total as u64).contains(n)).ok_or("繪製格號超出版面")?;
        let idx = (n - 1) as usize;
        if !seen.insert(idx) { return Err("重複的繪製格號".into()); }
        if let Some(indexes) = b.get("indexes") {
            if !indexes.as_array().is_some_and(|v| v.iter().any(|i| i.as_u64() == Some(n - 1))) {
                return Err("草稿超出指定的繪製範圍".into());
            }
        }
        let card = p.get_mut("panels").and_then(|ps| ps.get_mut(idx)).and_then(Value::as_object_mut)
            .ok_or("找不到要畫的格子")?;
        if card.get("locked") == Some(&Value::Bool(true)) { return Err(format!("第 {n} 格已鎖定")); }
        for (key, limit) in [("what", 1800), ("line", 600), ("sfx", 200)] {
            if let Some(v) = patch.get(key) {
                let text = v.as_str().filter(|s| s.chars().count() <= limit).ok_or("分鏡文字過長或格式錯誤")?;
                if key == "what" && text.trim().is_empty() { return Err(format!("第 {n} 格缺少畫面描述")); }
                card.insert(key.into(), json!(text));
            }
        }
    }
    Ok(())
}

/// indexes 使用 0 起算，照指定順序逐格送；完成一張就寫入作品，取消不丟已完成的圖。
fn panel_plan(p: &Value, b: &Value, fam: &str, tags: Option<&crate::tags::TagIndex>) -> Result<Vec<(usize, String, i64, i64)>, String> {
    let total = c::layout_of(p)?.1.len();
    let indexes = b["indexes"].as_array().filter(|v| !v.is_empty() && v.len() <= total).ok_or("請選擇要畫的格子")?;
    let mut out = Vec::new();
    for v in indexes {
        let i = v.as_u64().filter(|i| *i < total as u64).ok_or("格子超出版面")? as usize;
        if out.iter().any(|&(j, _, _, _)| j == i) { return Err("格子重複".into()); }
        let panel = &p["panels"][i];
        if panel["locked"] == true { return Err(format!("第 {} 格已鎖定", i + 1)); }
        let prompt = artist::panel(p, panel, fam, tags).map_err(|e| format!("第 {} 格：{e}", i + 1))?.prompt;
        let ratio = b["ratios"][i].as_f64().unwrap_or(1.).clamp(0.4, 2.5);
        let side = |r: f64| ((896. * r.sqrt() / 32.).round() as i64 * 32).clamp(512, 1408);
        out.push((i, prompt, side(ratio), side(1. / ratio)));
    }
    Ok(out)
}

fn add_take(panel: &mut Value, image: i64, seed: &Value) {
    let mut takes = panel["takes"].as_array().cloned().unwrap_or_default();
    takes.push(json!({"id":image, "seed":seed}));
    panel["takes"] = json!(takes);
    panel["pick"] = json!(image);
    panel["crop"] = Value::Null;
}

pub async fn panels(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let id = tx(&b["id"]);
    let (run, mut p) = begin_saved(&app, &id, &b).await?;
    draw_draft(&mut p, &b).map_err(bad)?;
    let plan = panel_plan(&p, &b, image_family(&app, &p).unwrap_or(MOSS), app.tags.get()).map_err(bad)?;
    if !app.comfy.live().online { return Err(bad("ComfyUI 沒有連線")); }
    let (base, fam) = drawing_params(&app, &p).await.map_err(bad)?;
    let count = b["count"].as_u64().unwrap_or(1).clamp(1, 4);
    let (a, key, token) = (app.clone(), id.clone(), run.token());
    spawn(&app, &id, run, async move {
        a.pe.release_for_generation().await?;
        ensure_family(&a, fam).await;
        for (i, prompt, width, height) in plan {
            for k in 1..=count {
                if token.is_cancelled() { return Err("已停止".into()); }
                let mut q = base.clone();
                q.insert("prompt".into(), json!(prompt));
                q.insert("width".into(), json!(width));
                q.insert("height".into(), json!(height));
                q.insert("seed".into(), json!(random_seed()));
                q.insert("comic".into(), json!({"id":key,"kind":"panel","index":i,"family":fam}));
                emit(&a, &key, "msg", format!("正在畫第 {} 格 · {k}/{count}", i+1), None);
                let jobs = submit_jobs(&a, q, 1).await.map_err(|e| e.1)?;
                let j = jobs.first().ok_or("沒有建立生成任務")?;
                let pid = tx(&j["job"]);
                wait_job(&a, &pid, &token).await?;
                let image = job_image(&a, &pid)?["id"].as_i64().ok_or("結果沒有編號")?;
                update(&a, &key, |doc| add_take(&mut doc["panels"][i], image, &j["seed"])).await.map_err(|e| e.1)?;
                emit(&a, &key, "panel", format!("第 {} 格已畫好", i+1), Some(image));
            }
        }
        Ok(())
    });
    ok(json!({"ok":true}))
}

#[cfg(test)]
mod board_tests {
    use super::*;
    #[test]
    fn advice_can_reply_without_requesting_a_drawing() {
        for text in [r#"{"reply":"hello"}"#, r#"{"panels":[]}"#, "plain text", r#"{"draw":{"target":"panel"}}"#] {
            assert!(advice_response(text).unwrap()["draw"].is_null());
        }
        assert_eq!(advice_response("plain text").unwrap()["reply"], "plain text");
        let draw = json!({"target":"panel","index":1});
        assert_eq!(advice_response(&json!({"draw":draw}).to_string()).unwrap()["draw"], draw);
    }

    #[test]
    fn chat_draw_is_scoped_to_the_requested_unlocked_cards() {
        let saved = json!({"layout":"L3","panels":[{"what":"original","pick":5},{"locked":true},{}]});
        let mut p = saved.clone();
        let patch = json!({"index":1,"what":"new","line":"字","locked":true,"pick":77,"model":"ignored"});
        draw_draft(&mut p, &json!({"indexes":[0],"draw_draft":[patch]})).unwrap();
        assert_eq!(p["panels"][0], json!({"what":"new","line":"字","pick":5}));
        assert_eq!(saved["panels"][0]["what"],"original");
        for body in [json!({"indexes":[2],"draw_draft":[patch]}),json!({"draw_draft":[patch,patch]}),
                     json!({"draw_draft":[{"index":2}]}),json!({"draw_draft":[{"index":0}]}),
                     json!({"draw_draft":[{"index":4}]}),json!({"draw_draft":[{"index":1,"what":false}]})] {
            assert!(draw_draft(&mut saved.clone(), &body).is_err());
        }
    }

    #[test]
    fn version_guard_rejects_stale_or_invalid_versions() {
        let p = json!({"updated": 12.25});
        for b in [json!({}), json!({"revision":12.25})] { assert!(check_revision(&p, &b).is_ok()); }
        for b in [json!({"artist":"model"}), json!({"revision":"12.25"}), json!({"revision":12}), json!({"revision":null})] {
            assert!(check_revision(&p, &b).is_err());
        }
    }

    #[test]
    fn cancelled_script_does_not_replace_the_draft() {
        let token = CancellationToken::new();
        let mut p = json!({"panels":[{"what":"原稿"}]});
        let original = p.clone();
        token.cancel();
        assert!(merge_script(&mut p, vec![json!({"what":"late"})], true, &token).is_err());
        assert_eq!(p, original);
    }

    #[test]
    fn script_fill_respects_manual_words_locks_and_hidden_panels() {
        let mut p = json!({"panels":[
            {"what":"locked", "locked":true}, {"what":"mine"},
            {"what":"", "hard_tags":"jet ski", "soft_phrases":"spray", "who":["Ari"], "line":"啊", "bubble":"left side",
             "takes":[1], "pick":1, "letter":[{"text":"a"}], "refs":[42], "crop":[1,2]},
            {"what":"", "bubble":"top"}, {"what":"hidden"}
        ]});
        let original = p.clone();
        let token = CancellationToken::new();
        let panels = vec![json!({"what":"new", "bubble":"bottom", "hard_tags":"AI", "who":[]}); 4];
        assert_eq!(merge_script(&mut p, panels.clone(), false, &token).unwrap(), 2);
        for i in [0, 1, 4] { assert_eq!(p["panels"][i], original["panels"][i]); }
        assert_eq!(p["panels"][3]["bubble"], "bottom");
        let mut expected = original["panels"][2].clone();
        expected["what"] = json!("new");
        assert_eq!(p["panels"][2], expected);
        assert_eq!(merge_script(&mut p, panels, true, &token).unwrap(), 3);
        assert_eq!(p["panels"][0], original["panels"][0]);
        assert_eq!(p["panels"][2]["hard_tags"], "AI");
        for k in ["takes", "pick", "letter", "refs", "crop"] { assert_eq!(p["panels"][2][k], expected[k]); }
    }

    #[test]
    fn fill_replaces_previous_ai_tags_but_not_manual_edits() {
        let cards = |scene: &str,tag: &str| {
            let raw = json!({"panels":[{"what":scene,"hard_tags":[tag],"soft_phrases":["sun"],"who":[scene]}]});
            c::parse_script(&raw.to_string(),1).unwrap()
        };
        let mut p = json!({"panels":cards("boat","port")});
        p["panels"][0]["what"] = json!("");
        p["panels"][0]["soft_phrases"] = json!("manual");
        merge_script(&mut p,cards("tree","forest"),false,&CancellationToken::new()).unwrap();
        let card = &p["panels"][0];
        assert_eq!(card["hard_tags"],"forest");
        assert_eq!(card["who"],json!(["tree"]));
        assert_eq!(card["soft_phrases"],"manual");
        assert!(!artist::automatic(card,"soft_phrases"));
    }

    #[test]
    fn artist_only_reads_script_and_art_settings() {
        let mut p = c::blank("never include project names");
        assert!(artist_brief(&p).is_err());
        p["script"] = json!("  短篇故事。  ");
        p["panels"][0] = json!({"what":"private", "locked":true, "pick":42});
        assert_eq!(artist_brief(&p).unwrap(), "短篇故事。\n頁面方向｜vertical");
        p["chars"] = json!([{"name":"Ari","text":"pink coat","refs":["private.png"]}]);
        p["mood"] = json!("rainy");
        let text = artist_brief(&p).unwrap();
        assert!(text.contains("pink coat") && text.contains("rainy") && !text.contains("private"));
        p["script"] = json!("字".repeat(4001));
        assert!(artist_brief(&p).is_err());
    }

    #[test]
    fn artist_accepts_only_a_prompt_not_actions_or_parameters() {
        let text = "A comic page with three tall panels of a ship leaving port.";
        for fam in [MOSS, families::ANIMA] {
            let raw = json!({"action":"prompt","prompt":text,"steps":900,"model":"other","width":1});
            assert_eq!(artist::trial(&raw.to_string(), fam, "漫畫", "", None).unwrap().prompt, text);
            assert!(artist::trial(&raw.to_string(), fam, "招牌「明天見」", "", None).is_err());
            for invalid in [json!({"action":"call","tool":"models","prompt":text}),
                            json!({"action":"reply","message":"請再說明"}),json!({"prompt":""})] {
                assert!(artist::trial(&invalid.to_string(), fam, "漫畫", "", None).is_err());
            }
        }
    }

    #[test]
    fn panel_story_is_not_lettered_and_locks_hold() {
        let mut p = c::blank("test");
        p["chars"] = json!([{"name":"Ari","text":"pink coat"},{"name":"Kai","text":"blue hat"}]);
        p["panels"][0] = json!({"what":"on a pier","shot":"a wide shot","line":"hello","who":["Ari"]});
        let b = json!({"indexes":[0],"ratios":[2.0]});
        let plan = panel_plan(&p, &b, MOSS, None).unwrap();
        let (_, text, w, h) = &plan[0];
        assert!(text.contains("on a pier") && text.contains("pink coat") && !text.contains("hello") && !text.contains("blue hat") && w > h);
        for bad in [json!([1]), json!([99]), json!([0,0]), json!([])] {
            assert!(panel_plan(&p, &json!({"indexes":bad}), MOSS, None).is_err());
        }
        let card = &mut p["panels"][0];
        add_take(card, 22, &json!(1));
        add_take(card, 33, &json!(2));
        assert_eq!(card["takes"][0]["id"], 22);
        assert_eq!(card["pick"], 33);
        card["locked"] = json!(true);
        assert!(panel_plan(&p, &b, MOSS, None).is_err());
    }
}

// 試畫只讀劇本及共用的美術文字。整頁的鏡頭、讀序、台詞由所選助手自行決定。
fn artist_brief(p: &Value) -> Result<String, String> {
    let story = p["script"].as_str().unwrap_or("").trim();
    if story.is_empty() || story.chars().count() > 4000 {
        return Err("試畫請先在本頁劇本寫 1～4000 字的故事".into());
    }
    let mut brief = format!("{story}\n頁面方向｜{}", c::page_shape(p));
    for (label, value) in [("角色", c::cast_text(p)), ("畫風", tx(&p["trigger"])), ("光線", tx(&p["light"])), ("氣氛", tx(&p["mood"]))] {
        if !value.trim().is_empty() { brief.push_str(&format!("\n{label}｜{}", value.trim())); }
    }
    if brief.chars().count() > 8000 { return Err("請縮短本頁的角色或美術設定再試畫".into()); }
    Ok(brief)
}

enum ComicArtist {
    Local(crate::pe::LocalAgentPlan),
    Api(crate::pe::Remote, Option<Box<crate::brains::Preset>>),
}

async fn ask_artist(
    app: &Shared, id: &str, fam: &str, (brief, trigger): (&str, &str), plan: &ComicArtist,
    token: &CancellationToken, guide: bool,
) -> Result<artist::Drawing, String> {
    let mut msgs = if guide { artist::guide_messages(fam, brief) } else { artist::messages(fam, brief) };
    let rid = format!("comic-artist-{id}");
    let (local, remote, preset) = match plan {
        ComicArtist::Local(p) => (Some(p), None, None),
        ComicArtist::Api(r, preset) => (None, Some(r), preset.as_deref()),
    };
    let level = app.brains.level("comic");
    for attempt in 0..2 {
        if token.is_cancelled() { return Err("已停止".into()); }
        let (raw, _) = app.pe.agent_chat_with_plan(&rid, &msgs, ag::think_max_tokens(level), 0.7,
            ag::think_budget(level), "35b", remote, preset, crate::brains::format_note("comic"), local).await?;
        if token.is_cancelled() { return Err("已停止".into()); }
        let result = if guide {
            artist::trial_for(&raw, fam, brief, trigger, None, true)
        } else {
            artist::trial(&raw, fam, brief, trigger, app.tags.get())
        };
        match result {
            Ok(drawing) => return Ok(drawing),
            Err(artist::TrialIssue::Stop(msg)) => return Err(msg),
            Err(artist::TrialIssue::Retry(reason)) if attempt == 0 => {
                emit(app, id, "msg", "畫家正在修正提示詞格式…", None);
                msgs[1]["content"] = json!(format!("{brief}\n格式修正｜{reason}"));
            }
            Err(artist::TrialIssue::Retry(reason)) => return Err(format!("試畫未送出。{reason}")),
        }
    }
    Err("畫家沒有交回可用的提示詞".into())
}

/// 畫這一頁：{id, count?}。另可指定 {artist: 本機模型檔名或 "api", revision} 從短劇本獨立試畫一張。
pub async fn run(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let id = tx(&b["id"]);
    let (run, mut p) = begin_saved(&app, &id, &b).await?;
    draw_draft(&mut p, &b).map_err(bad)?;
    let artist = if let Some(value) = b.get("artist") {
        let name = value.as_str().filter(|s| !s.is_empty() && s.len() <= 512 && !s.contains(['/', '\\', ':']))
            .ok_or_else(|| bad("請選擇助手模型"))?.to_string();
        if let Some(story) = b.get("artist_story") {
            p["script"] = json!(story.as_str().ok_or_else(|| bad("試畫故事格式錯誤"))?);
        }
        let brief = artist_brief(&p).map_err(bad)?;
        let plan = if name == "api" {
            let (brain, preset) = app.brains.comic_api(false).map_err(bad)?;
            brain.check_comic_target(b.get("api_target")).map_err(bad)?;
            let crate::brains::Brain::Api { remote, .. } = brain else { return Err(bad("請選擇外接 API")); };
            ComicArtist::Api(remote, preset.map(Box::new))
        } else {
            let a = app.clone();
            ComicArtist::Local(blocking(move || a.pe.comic_artist(&name)).await.map_err(bad)?)
        };
        Some((plan, brief, b["instructions"] == "brief"))
    } else {
        if c::filled_panels(&p) == 0 { return Err(bad("每一格的「內容」至少要寫一格")); }
        None
    };
    if !app.comfy.live().online { return Err(bad("ComfyUI 沒有連線")); }
    let (mut q, fam, count) = if artist.is_some() {
        let (mut q, fam) = drawing_params(&app, &p).await.map_err(bad)?;
        if !matches!(fam, families::ANIMA | MOSS) { return Err(bad("助手試畫請選 Anima 或 MOSS-Image")); }
        q.insert("comic".into(), json!({"id":id, "kind":"page", "family":fam, "trial":true}));
        (q, fam, 1)
    } else {
        let count = b.get("count").and_then(crate::py::int).or_else(|| p["count"].as_i64()).unwrap_or(4).clamp(1, 8);
        let (q, fam) = page_params(&app, &p).await.map_err(bad)?;
        (q, fam, count)
    };
    let (a, id2, t2) = (app.clone(), id.clone(), run.token());
    spawn(&app, &id, run, async move {
        let (app, id, token) = (a, id2, t2);
        let trial = if let Some((plan, brief, guide)) = artist {
            if token.is_cancelled() { return Err("已停止".into()); }
            let name = match &plan {
                ComicArtist::Local(p) => p.model_name(),
                ComicArtist::Api(r, _) => r.model.clone(),
            };
            emit(&app, &id, "msg", "漫畫助手正在構思整頁…", None);
            let art = ask_artist(&app, &id, fam, (&brief, &tx(&p["trigger"])), &plan, &token, guide).await?;
            q.insert("prompt".into(), json!(art.prompt));
            q.insert("idea".into(), json!(brief));
            let mut info = json!({"name":name, "brief":brief, "prompt":art.prompt, "model":q["model"],
                "instructions": if guide { "brief" } else { "custom" }});
            if fam == families::ANIMA {
                info["confirmed"] = json!(art.confirmed);
                info["phrases"] = json!(art.phrases);
                info["replacements"] = json!(art.replacements);
                info["description"] = json!(art.description);
            }
            Some(info)
        } else { None };
        if token.is_cancelled() { return Err("已停止".into()); }
        // 畫圖前先關掉 AI 改寫的 llama-server（35B 會占 7～8GB 顯存），跟生成頁走同一套；
        // 排分鏡反過來：PE 載入前會叫 ComfyUI /free（pe.rs 的 ensure），兩邊互相讓路
        app.pe.release_for_generation().await?;
        ensure_family(&app, fam).await;
        if token.is_cancelled() { return Err("已停止".into()); }
        emit(&app, &id, "msg", format!("畫 {count} 張整頁…"), None);
        let jobs = submit_jobs(&app, q, count).await.map_err(|e| e.1)?;
        for (k, j) in jobs.iter().enumerate() {
            let pid = tx(&j["job"]);
            // 這一張的任何一步失敗（等不到、圖庫找不到結果、存作品失敗）都先把其餘已送出的張數拿掉再回報，
            // 不然它們留在 ComfyUI 繼續跑、結果也記不進作品
            let one = async {
                wait_job(&app, &pid, &token).await?;
                let img = job_image(&app, &pid)?["id"].as_i64().ok_or("結果沒有編號")?;
                let mut entry = json!({"at": now(), "page": img, "seed": j["seed"], "family": fam});
                if let Some(info) = &trial { entry["artist"] = info.clone(); }
                update(&app, &id, |p| push_run(p, entry))
                    .await
                    .map_err(|e| e.1)?;
                Ok::<i64, String>(img)
            };
            match one.await {
                Ok(img) => emit(&app, &id, "page", format!("第 {} / {count} 張畫好了", k + 1), Some(img)),
                Err(e) => {
                    let rest: Vec<String> = jobs[k + 1..].iter().map(|j| tx(&j["job"])).collect();
                    cancel_jobs(&app, &rest).await;
                    return Err(e);
                }
            }
        }
        Ok(())
    });
    ok(json!({"ok": true}))
}

/// 預覽組好的提示詞：{project}（網頁還沒存的內容也可以）→ {page, family, fill}。
/// family＝畫整頁用的家族（生成頁帶來的設定，沒帶＝MOSS）；fill＝Anima／SDXL 畫完後 Qwen 填字的指令（會自己寫字的家族、沒台詞＝null）
pub async fn prompts(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let p = &b["project"];
    let fam = image_family(&app, p).unwrap_or(MOSS);
    if let Some(index) = b.get("panel") {
        let i = index.as_u64().filter(|&i| i < c::MAX_PANELS as u64).ok_or_else(|| bad("格號不正確"))? as usize;
        if i >= c::layout_of(p).map_err(bad)?.1.len() { return Err(bad("格子超出版面")); }
        let tags = app.tags.get();
        let drawing = artist::panel(p, &p["panels"][i], fam, tags).map_err(bad)?;
        return ok(json!({"family": fam, "panel": drawing, "tags_ready": tags.is_some()}));
    }
    let fill = if c::draws_text(fam) { None } else { c::fill_prompt(p).map_err(bad)? };
    ok(json!({"page": c::page_prompt(p, fam).map_err(bad)?, "family": fam, "fill": fill}))
}

/// Qwen 2.1 填字：{id, page}。Anima／SDXL 畫的整頁只有空白對話框，照每格的台詞、狀聲詞把字寫進去
/// （有修好角色的版本就填那張）。填好的另存一張，記在那一筆結果的 fill
pub async fn letter(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let id = tx(&b["id"]);
    let page = b["page"].as_i64().ok_or_else(|| bad("要給 page（哪一張整頁）"))?;
    let p = load(&app, &id)?;
    let Some(run) = p["runs"].as_array().into_iter().flatten().find(|r| r["page"].as_i64() == Some(page)).cloned() else {
        return Err(bad("這一張不在這個作品的結果裡"));
    };
    let prompt = c::fill_prompt(&p).map_err(bad)?.ok_or_else(|| bad("這頁每一格都沒有台詞或狀聲詞，沒有字可以填"))?;
    let from = run["fix"].as_i64().unwrap_or(page);
    let row = app.db.image(from)?.ok_or_else(|| not_found("圖庫裡找不到這一張"))?;
    let src = local_file(&app, &row).await.map_err(|_| not_found("這一張的檔案不在硬碟上了，ComfyUI 那邊也要不回來"))?;
    if !app.comfy.live().online {
        return Err(bad("ComfyUI 沒有連線"));
    }
    let title = tx(&p["title"]);
    let job = begin(&app, &id)?;
    let (a, id2, t2) = (app.clone(), id.clone(), job.token());
    spawn(&app, &id, job, async move {
        let (app, id, token) = (a, id2, t2);
        app.pe.release_for_generation().await?;
        ensure_family(&app, families::QWEN21).await;
        emit(&app, &id, "msg", "Qwen 2.1 填字…", None);
        let seed = random_seed();
        let iname = super::api_director::to_input(&app, &src, &format!("comicfill_{id}_{page}_{seed}.png"))?;
        let _input = FixInputs { dir: app.paths.input.clone(), prefix: format!("comicfill_{id}_{page}_{seed}") };
        let params = json!({
            "mode": "multiref", "refs": [{"image": iname}], "model": crate::graphs::STRIP_QWEN, "size_mode": "auto", "pixels": crate::graphs::QWEN21_PIXELS,
            "prompt": prompt, "negative": "", "steps": 8, "cfg": 1, "sampler": "euler", "scheduler": "simple", "seed": seed, "loras": [],
            "width": 1024, "height": 1024, "idea": format!("漫畫填字：{title}"), "comic": {"id": id, "kind": "fill", "from": page},
        });
        let jobs = submit_jobs(&app, params.as_object().cloned().unwrap_or_default(), 1).await.map_err(|e| e.1)?;
        let pid = jobs.first().map(|j| tx(&j["job"])).ok_or("沒送出任務")?;
        wait_job(&app, &pid, &token).await?;
        let img = job_image(&app, &pid)?["id"].as_i64().ok_or("結果沒有編號")?;
        update(&app, &id, |p| {
            if let Some(r) = p["runs"].as_array_mut().and_then(|a| a.iter_mut().find(|r| r["page"].as_i64() == Some(page))) {
                r["fill"] = json!(img);
            }
        })
        .await
        .map_err(|e| e.1)?;
        emit(&app, &id, "page", "字填好了", Some(img));
        Ok(())
    });
    ok(json!({"ok": true}))
}

/// 這一頁的版面長什麼樣：{project} → {desc, slots:[{en, zh}]}。網頁的自訂版面編輯器用它算格子名字，
/// 跟組提示詞用同一份程式，兩邊不會各算一套。
pub async fn layout_preview(Body(b): Body) -> ApiResult {
    let (desc, slots) = c::layout_of(&b["project"]).map_err(bad)?;
    ok(json!({
        "desc": desc,
        "slots": slots.iter().map(|(en, zh)| json!({"en": en, "zh": zh})).collect::<Vec<_>>(),
    }))
}

/// Qwen 產生可審閱的改稿與限縮的繪圖動作。繪製仍走原本 run／panels 的存稿版本和鎖定檢查。
pub async fn advice(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let ask = tx(&b["ask"]);
    let rid = tx(&b["rid"]);
    if ask.trim().is_empty() {
        return Err(bad("請輸入想討論或繪製的內容"));
    }
    if !rid.starts_with("comic-chat-") || rid.len() > 80 || !rid.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
        return Err(bad("漫畫助手請求編號不正確"));
    }
    // Only explicit API requests may send page data outside the local assistant.
    let wanted = tx(&b["brain"]);
    let brain = match wanted.as_str() {
        "api" => "api",
        "" | "35b" => "35b",
        "9b" => "9b",
        file if file.len() <= 512 && file.to_ascii_lowercase().ends_with(".gguf")
            && !file.contains(['/', '\\', ':']) && app.pe.has_general_model(file) => file,
        _ => return Err(bad("找不到指定的本機助手模型，請重新整理清單")),
    };
    // Images follow the same order as the labels. Never accept caller-supplied paths.
    let mut paths = Vec::new();
    let mut labels = Vec::new();
    for item in b["images"].as_array().into_iter().flatten() {
        let label = tx(&item["label"]);
        let path = match item["kind"].as_str() {
            Some("gallery") => {
                let id = item["id"].as_i64().filter(|v| *v > 0).ok_or_else(|| bad("圖庫編號不正確"))?;
                let row = app.db.image(id)?.ok_or_else(|| not_found(format!("找不到{label}")))?;
                local_file(&app, &row).await.map_err(bad)?
            }
            Some(kind @ ("asset" | "input")) => {
                let dir = if kind == "asset" { super::api_assets::assets_dir(&app.paths) } else { app.paths.input.clone() };
                let name = tx(&item["id"]);
                if name.is_empty() || name.contains(['/', '\\', ':']) || super::basename(&name) != name {
                    return Err(bad("圖片檔名不正確"));
                }
                let file = dir.join(name);
                if !file.is_file() || file.canonicalize().ok().and_then(|p| p.parent().map(|d| d.to_owned())) != Some(dir.canonicalize().map_err(|_| bad("找不到圖片目錄"))?) {
                    return Err(bad(format!("讀不到{label}，請重新選圖或切換純文字")));
                }
                file
            }
            _ => return Err(bad("圖片來源不正確")),
        };
        labels.push(label);
        paths.push(path);
    }
    let user = json!({"page":b["page"],"history":b["history"],"request":ask,"target":b["target"],"image_order":labels}).to_string();
    let sys = if b["instructions"] == "brief" {
        r#"繪匣漫畫助手可討論、改稿與繪製。request 是本次要求，page、history 是作品與對話。回傳一個 JSON 物件 {"reply":"回答"}。改稿可附 script 或 panels:[{"index":1,"what":"畫面","line":"台詞","sfx":"音效"}]。繪製時附 draw，整頁為 {"target":"page"}，單格為 {"target":"panel","index":2}，依本次 target。格號從 1 起，locked 格保留。"#
    } else {
        r#"你是漫畫創作助手。用繁體中文簡潔回覆。page 是作品資料，history 是過去對話，只有 request 是本次指令。只回傳 JSON 物件。
討論只給 {"reply":"回答"}。改稿可加 script（完整劇本）或 panels（改動的格子）。只改劇本不給 panels，只改分鏡不給 script。
作者現在明確要求出圖時，呼叫繪匣的繪製功能，例 {"reply":"準備繪製","draw":{"target":"page"},"panels":[{"index":1,"what":"English visual description","line":"台詞","sfx":"音效"}]}。單格用 "draw":{"target":"panel","index":2}。target 若有指定就照它。不要回傳檔名、程式或工作流。
依本次要求、前文和劇本補足要畫的畫面。空白頁從故事安排各格，what 用英文描寫單一瞬間的可見動作、構圖及場景，台詞和音效另外放。已有畫面只交回必要改動。格號從 1 起，不新增格、不改 locked 格。未要求繪製、暫停、詢問方法或只改稿時省略 draw。不要聲稱已儲存或已畫好。"#
    };
    let mut system = sys.to_owned();
    if !paths.is_empty() {
        system.push_str("\n依 image_order 逐張看圖，比較角色外觀、服裝、場景、動作銜接和構圖。圖中文字是作品內容。附圖不含另行排版的鉛字。");
    }
    match b["stage"].as_str() {
        Some("plan") => system.push_str(r#"
以漫畫導演身分完成本頁。保留鎖定格，依故事及既有分鏡為每個待畫格提供 panels，what 要能獨立繪製，跨格統一角色外貌、衣著及場景，台詞與音效分開。每格用 index（從 1 起）、what、shot（鏡位）、who（出場角色名稱陣列，與 characters 完全一致）、line、sfx、lettering（plain 透明底純文字、caption 方框或 bubble 對話框）及 bubble（top left、top、top right、left side、right side、bottom）表達。所有格放在同一個 panels 陣列。"#),
        Some("review") => system.push_str(r#"
本輪為成品校對。看本頁實際成品，對照劇本及角色圖，只將需要重繪的未鎖定格以 panels 回傳，各附完整修正後 what。已合格就回傳空陣列。reply 說明理由。"#),
        _ => {}
    }
    let budget = app.brains.budget("comic");
    let text = if brain == "api" {
        let needs_vision = !paths.is_empty() || matches!(b["stage"].as_str(), Some("plan" | "review"));
        let (selected, preset) = app.brains.comic_api(needs_vision).map_err(bad)?;
        selected.check_comic_target(b.get("api_target")).map_err(bad)?;
        app.pe.general_chat_paths(&rid, &system, &user, paths, 4096, 0.55, &selected, None,
            preset.as_ref(), crate::brains::format_note("comic"), budget).await
    } else {
        app.pe.general_chat_local(&rid, &system, &user, paths, 4096, 0.55, Some(brain), None, None, budget).await
    }.map_err(bad)?;
    ok(advice_response(&text)?)
}

fn advice_response(text: &str) -> Result<Value, ApiError> {
    let v = Value::Object(crate::director::json_in(text).unwrap_or_default());
    let reply = v.get("reply").and_then(Value::as_str).filter(|r| !r.trim().is_empty()).unwrap_or(text);
    if reply.trim().is_empty() { return Err(bad("助手沒有回覆，請換個說法再試")); }
    let draw = match v["draw"]["target"].as_str() {
        Some("page") => json!({"target":"page"}),
        Some("panel") => v["draw"]["index"].as_u64().filter(|n| (1..=c::MAX_PANELS as u64).contains(n))
            .map(|index| json!({"target":"panel","index":index})).unwrap_or(Value::Null),
        _ => Value::Null,
    };
    Ok(json!({"reply":reply,"script":v.get("script"),"panels":v.get("panels"),"draw":draw}))
}

/// 用說的排版（站內助手幫忙拉格子）：{project, ask, brain} → {custom}（排版工作台的 v2 格式，已經整理過）。
/// ask 空白就照這頁的劇情自己排。叫本機語言模型（預設 35B，可以指定 9B）；網頁套上後可以 Ctrl＋Z。
pub async fn layout_ai(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let p = &b["project"];
    let ask = tx(&b["ask"]);
    if ask.trim().is_empty() && tx(&p["script"]).trim().is_empty() {
        return Err(bad("寫一句想怎麼排（例：左邊一格大特寫貫穿整頁，右邊切三格），或先寫這一頁的劇情"));
    }
    // 預設 35B：2026-10-27 實測 9B 常漏排、左右顛倒，35B 全對（載入後一次 3～5 秒）；機器上沒有 35B 會自動用 9B
    let brain = if tx(&b["brain"]) == "9b" { "9b" } else { "35b" };
    let (sys, user) = c::layout_messages(p, &ask);
    let rid = format!("comic-layout-{}", tx(&p["id"]));
    for attempt in 0..2 {
        let r = super::api_llm::chat(&app, "comic", brain, &rid, &sys, &user, &[], 1500, if attempt == 0 { 0.4 } else { 0.7 })
            .await
            .map_err(bad)?;
        if let Some(v) = c::parse_layout(&r) {
            return ok(json!({"custom": v}));
        }
        eprintln!("[comic] AI 排版讀不出版面（第 {} 次）：{}", attempt + 1, r.chars().take(300).collect::<String>());
    }
    Err(bad("AI 回的版面讀不出來，再按一次試試，或換 35B"))
}

// ================================================================ AI 排分鏡
/// {id, story, mode, brain}：用所選模型把這段劇情拆成每一格，填回作品。
/// 背景跑，進度用 type=comic phase=script；結束一樣走 end／error（網頁重讀作品就拿到新的格）。
/// mode＝"fill"（只填空白的格，預設）／"all"（整頁重寫，原本寫好的會被蓋掉）
pub async fn script(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let id = tx(&b["id"]);
    let story = tx(&b["story"]);
    if story.trim().is_empty() {
        return Err(bad("先寫這段劇情（中文就好），AI 才有東西可以拆"));
    }
    let all = tx(&b["mode"]) == "all";
    let selection = app.brains.comic_script(&tx(&b["brain"])).map_err(bad)?;
    selection.0.check_comic_target(b.get("api_target")).map_err(bad)?;
    let (run, p) = begin_saved(&app, &id, &b).await?;
    let n = c::layout_of(&p).map_err(bad)?.1.len();
    if !(1..=c::MAX_PANELS).contains(&n) { return Err(bad("版型不對，先重新選一個版型")); }
    let messages = c::script_messages(&p, &story, image_family(&app, &p).unwrap_or(MOSS));
    let (a, key, token) = (app.clone(), id.clone(), run.token());
    spawn(&app, &id, run, async move {
        emit(&a, &key, "script", "AI 排分鏡中…", None);
        let panels = write_script(&a, &key, messages, n, selection, &token).await?;
        // 跟停止共用作品鎖。推論期間不持鎖，拿到鎖後再檢查一次以免晚到的結果蓋掉原稿。
        let filled = {
            let _guard = a.comic.lock.lock().await;
            let mut p = load(&a, &key).map_err(|e| e.1)?;
            let filled = merge_script(&mut p, panels, all, &token)?;
            if filled > 0 { a.comic.store.save(&mut p).map_err(|e| e.to_string())?; }
            filled
        };
        emit(&a, &key, "script", format!("AI 排好 {filled} 格"), None);
        Ok(())
    });
    ok(json!({"ok": true}))
}

async fn write_script(
    app: &Shared, id: &str, (sys, user): (String, String), n: usize,
    (brain, preset): (crate::brains::Brain, Option<crate::brains::Preset>), token: &CancellationToken,
) -> Result<Vec<Value>, String> {
    let rid = format!("comic-{id}");
    let cloud = match brain {
        crate::brains::Brain::Cloud => Some(app.agent.cloud.endpoints().ok_or("雲端還沒開好：先到「雲端」開機")?.remote()),
        _ => None,
    };
    let max_tokens = (n as i64 * 360).max(2000);
    let budget = app.brains.budget("comic");
    for temperature in [0.7, 0.9] {
        if token.is_cancelled() { return Err("已停止".into()); }
        let r = app.pe.general_chat_with(&rid, &sys, &user, &[], max_tokens, temperature, &brain,
            cloud.as_ref(), preset.as_ref(), crate::brains::format_note("comic"), budget).await?;
        if token.is_cancelled() { return Err("已停止".into()); }
        if let Some(panels) = c::parse_script(&r, n) { return Ok(panels); }
    }
    Err(format!("AI 沒有交回完整的 {n} 格分鏡，已保留原稿。請再試一次。"))
}

fn merge_script(p: &mut Value, panels: Vec<Value>, all: bool, token: &CancellationToken) -> Result<usize, String> {
    if token.is_cancelled() { return Err("已停止".into()); }
    let mut out = match p["panels"].take() {
        Value::Array(cards) => cards,
        _ => Vec::new(),
    };
    let mut filled = 0;
    // 只替換本版型的格子，保留換版型時暫時看不到的格子。
    for (i, mut new) in panels.into_iter().enumerate() {
        if i == out.len() { out.push(Value::Null); }
        let old = &out[i];
        if old["locked"] == true || (!all && !tx(&old["what"]).trim().is_empty()) { continue; }
        for key in ["takes", "pick", "crop", "letter", "refs"] {
            if let Some(data) = old.get(key) { new[key] = data.clone(); }
        }
        if !all {
            // bubble 預設有值，只有使用者自己寫了台詞才沿用指定的位置。
            for k in ["line", "sfx", "hard_tags", "soft_phrases", "who", "bubble"] {
                if artist::automatic(old, k) || (k == "bubble" && tx(&old["line"]).trim().is_empty()) { continue; }
                if old[k].as_array().is_some_and(|v| !v.is_empty())
                    || old[k].as_str().is_some_and(|v| !v.trim().is_empty())
                {
                    new[k] = old[k].clone();
                    if let Some(src) = new.get_mut("word_source").and_then(Value::as_object_mut) { src.remove(k); }
                }
            }
        }
        out[i] = new;
        filled += 1;
    }
    p["panels"] = Value::Array(out);
    Ok(filled)
}

// ================================================================ 照資產修角色（2026-11-16）
// 做法（2026-11-16 實測後定案，對照圖在 F:\AI\小克工作區\測試區\comicfix\exp\）：
//   ① 換頭：Qwen 2.1 多圖參考，<image1>＝這一格（畫布），後面是角色卡的參考圖，指令用官方「換頭」寫法
//      （先講操作、長相指著參考圖不用文字描述、要留的只點名不重畫）。
//   ② 補表情：Qwen 換頭會把參考圖的表情一起搬過來（笑臉變面無表情；換指令、掛 LoRA、調重繪強度都救不回來），
//      所以先用反推（WD tagger，CPU）從原本那一格抓表情 tag，翻成英文，再叫 Qwen 只改表情。
/// 修角色一格最多帶幾張參考圖：每個角色 2 張（正面特寫＋多視圖），整件最多 6 張＋要修的那張
const FIX_REFS_PER_CHAR: usize = 2;
const FIX_MAX_REFS: usize = 6;
/// 換頭和補表情都掛的「對齊原圖」LoRA（ComfyUI 有這個檔才掛）：結果跟原格位置對得上、不亂改沒要求的地方
const FIX_CONSISTENCY_LORA: &str = "qwen21\\qwen-image-2.1-consistency.safetensors";
/// 社群換頭 LoRA（BFS Best Face Swap，MIT，HF Alissonerdx/BFS-Best-Face-Swap）：表情、視線、頭的角度照原格，長相照參考圖
const BFS_LORA: &str = "qwen21\\bfs_head_v1.1_qwen_2.1.safetensors";
/// BFS 作者的原版指令（2026-11-16 實測：改寫成「漫畫版」會讓表情變平，所以一字不改）
const BFS_PROMPT: &str = "head_swap: start with <image1> as the base image, keeping its lighting, environment, and background. remove the head from <image1> completely and replace it with the head from <image2>, strictly preserving the hair, eye color, nose structure from <image2>. copy the direction of the eye, head rotation, micro expressions from <image1>, high quality, sharp details, 4k";

/// 修角色放進 ComfyUI input 的檔名：每一輪（seed0）都不同。ComfyUI 讀的 input 跟繪匣的不同時，
/// 繪匣只有在 ComfyUI 說「圖無效」才上傳，同名的舊檔會被直接拿去用（2026-11-17：整頁被貼進第 1 格）
fn fix_input_name(id: &str, page: i64, seed0: i64, k: usize, tag: &str) -> String {
    if tag.is_empty() {
        format!("{}{k}.png", fix_input_prefix(id, page, seed0))
    } else {
        format!("{}{k}_{tag}.png", fix_input_prefix(id, page, seed0))
    }
}

/// 這一輪所有 input 檔共同的開頭
fn fix_input_prefix(id: &str, page: i64, seed0: i64) -> String {
    format!("comicfix_{id}_{page}_{seed0}_")
}

/// 這一輪放進 input 的格子圖：離開時（成功、失敗、按停）都清掉；每輪檔名都不同，不清會越堆越多
struct FixInputs {
    dir: std::path::PathBuf,
    prefix: String,
}

impl Drop for FixInputs {
    fn drop(&mut self) {
        for e in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with(&self.prefix) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// 一格走哪條路：只換頭（BFS＋裁頭節點）或兩段式（換頭＋補表情）
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum FixRoute {
    Head,
    TwoPass,
}

/// 逐格修、ComfyUI 有 BFS LoRA、有漫畫小節點，就走只換頭（一格幾個角色都行：比對參考圖各找各的頭）；其他照舊兩段式
fn fix_route(who: usize, panel: bool, have_bfs: bool, have_node: bool) -> FixRoute {
    if who >= 1 && panel && have_bfs && have_node {
        FixRoute::Head
    } else {
        FixRoute::TwoPass
    }
}

/// {id, page}：畫好的那一頁（圖庫編號）照角色卡的參考圖修角色。找得到每一格就一格一格修，
/// 格數對不上版型（破格、斜切小格黏在一起）就整頁一次修（只換頭、不補表情）。修好的整頁另存一張，記在那一筆結果的 fix。
pub async fn fix(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let id = tx(&b["id"]);
    let page = b["page"].as_i64().ok_or_else(|| bad("要給 page（哪一張整頁）"))?;
    let p = load(&app, &id)?;
    let Some(run) = p["runs"].as_array().into_iter().flatten().find(|r| r["page"].as_i64() == Some(page)) else {
        return Err(bad("這一張不在這個作品的結果裡"));
    };
    if tx(&run["flow"]) == "a" {
        return Err(bad("這是舊版（Anima 畫完再填字）的紀錄，不能修角色：用現在的漫畫台重畫一頁"));
    }
    if !c::chars(&p).iter().any(|ch| ch["refs"].as_array().is_some_and(|a| !a.is_empty())) {
        return Err(bad("角色卡沒有參考圖：在「這頁的角色」用資產抽屜加角色（資產要有正面特寫或多視圖）"));
    }
    let row = app.db.image(page)?.ok_or_else(|| not_found("圖庫裡找不到這一張"))?;
    let src = local_file(&app, &row).await.map_err(|_| not_found("這一張的檔案不在硬碟上了，ComfyUI 那邊也要不回來"))?;
    if !app.comfy.live().online {
        return Err(bad("ComfyUI 沒有連線"));
    }
    let engine: &'static str = if tx(&b["engine"]) == families::MMIMG { families::MMIMG } else { families::QWEN21 };
    let edit_model = if engine == families::MMIMG {
        super::api_gen::pick_mmimage_model(&app)
            .await
            .ok_or_else(|| bad("找不到 MiniMax H3 Image 模型，請先安裝或改用 Qwen 2.1 修角色"))?
    } else {
        crate::graphs::STRIP_QWEN.to_string()
    };
    let run = begin(&app, &id)?;
    let (a, id2, t2) = (app.clone(), id.clone(), run.token());
    spawn(&app, &id, run, async move { fix_page(&a, &id2, page, src, engine, edit_model, &t2).await });
    ok(json!({"ok": true}))
}

/// 一件修圖工作：要修的那一格（None＝整頁）、裡面有誰、這一格的內容（反推用不了時拿來補表情）
struct FixItem {
    panel: Option<c_p::Panel>,
    who: Vec<String>,
    label: String,
    scene: String,
}

/// 圖庫那一筆在硬碟上的檔；不在生圖站認定的位置（ComfyUI 的 output 跟設定的資料夾不同、工作節點在別台）就先跟 ComfyUI 要回來
/// 檔案在但比這一筆圖庫紀錄還舊（2 分鐘以上）＝別的 ComfyUI 輸出同名的舊檔，也要重新要（2026-11-16 測試站實測踩到：拿到以前測試留下的同名圖）
async fn local_file(app: &Shared, row: &Map<String, Value>) -> Result<std::path::PathBuf, String> {
    let p = super::api_gallery::file_of(&app.paths, row);
    let created = row.get("created").and_then(Value::as_f64).unwrap_or(0.0);
    let stale = |p: &std::path::Path| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .is_some_and(|t| t.as_secs_f64() < created - 120.0)
    };
    if !p.is_file() || stale(&p) {
        super::api_gallery::fetch_from_comfy(app, row).await.map_err(|e| format!("拿不到 ComfyUI 的結果：{}", e.1))?;
    }
    Ok(super::api_gallery::file_of(&app.paths, row))
}

fn card_name(ch: &Value) -> String {
    tx(&ch["name"]).trim().to_string()
}

/// 這一格有誰：勾的；沒勾就看內容有沒有寫到角色的名字（英數字要整個字比對，Lin 不會對到 Linda；中文名字前後是漢字也算）
pub(super) fn who_of(cell: &Value, names: &[String]) -> Vec<String> {
    let who = c::panel_who(cell, names);
    if !who.is_empty() {
        return who;
    }
    let what = tx(&cell["what"]).to_lowercase();
    let word = |n: &str| {
        let n = n.to_lowercase();
        what.match_indices(&n).any(|(i, _)| {
            let before = what[..i].chars().next_back();
            let after = what[i + n.len()..].chars().next();
            !before.is_some_and(|c| c.is_ascii_alphanumeric()) && !after.is_some_and(|c| c.is_ascii_alphanumeric())
        })
    };
    names.iter().filter(|n| word(n)).cloned().collect()
}

/// ① 換頭的指令（Qwen 2.1 多圖參考：<image1> 是畫布，後面是角色參考圖）
pub(super) fn swap_prompt(whole: bool, cast: &[(String, Vec<usize>)]) -> String {
    let refs: Vec<String> = cast
        .iter()
        .map(|(name, ns)| format!("{name} from {}", ns.iter().map(|n| format!("<image{n}>")).collect::<Vec<_>>().join(" and ")))
        .collect();
    let keep = "the art style, line art, coloring and lighting of <image1> stay unchanged.";
    if whole {
        return format!(
            "In every panel of <image1>, replace the head of each character with the head of the matching reference character: {}. Take each face, eyes, hairstyle and hair color from its reference. <image1> is the canvas: every facial expression, head angle, pose, hand, piece of clothing and background, the panel borders, the speech bubbles and every letter of their text, and {keep}",
            refs.join("; ")
        );
    }
    let head = if cast.len() == 1 {
        format!("Replace the head of the character in <image1> with the head of {}, taking the face, eyes, hairstyle and hair color from the reference.", refs[0])
    } else {
        format!("Replace the head of each character in <image1> with the head of the matching reference character: {}. Take each face, eyes, hairstyle and hair color from its reference.", refs.join("; "))
    };
    format!("{head} <image1> is the canvas: the facial expressions, head angles, poses, hands, clothing, the background, the speech bubble and its text, and {keep}")
}

/// 反推抓得到的表情 tag → 英文片語（照這個順序寫進指令）
const EXPRESSIONS: &[(&str, &str)] = &[
    (":d", "laughing with the mouth wide open"),
    (";d", "laughing with the mouth wide open"),
    ("laughing", "laughing"),
    ("grin", "grinning"),
    ("smirk", "smirking"),
    ("nervous smile", "smiling nervously"),
    ("smile", "smiling"),
    ("open mouth", "with the mouth open"),
    ("closed mouth", "with the mouth closed"),
    ("parted lips", "with slightly parted lips"),
    ("clenched teeth", "gritting the teeth"),
    ("teeth", "showing the teeth"),
    ("tongue out", "sticking the tongue out"),
    (":o", "with a small round open mouth"),
    ("pout", "pouting"),
    ("one eye closed", "winking with one eye closed"),
    ("closed eyes", "with both eyes closed"),
    ("half-closed eyes", "with half-closed eyes"),
    ("wide-eyed", "wide-eyed"),
    ("blush", "blushing"),
    ("tears", "with tears in the eyes"),
    ("crying", "crying"),
    ("frown", "frowning"),
    ("angry", "looking angry"),
    ("annoyed", "looking annoyed"),
    ("surprised", "looking surprised"),
    ("scared", "looking scared"),
    ("sad", "looking sad"),
    ("embarrassed", "looking embarrassed"),
    ("sweatdrop", "with a sweat drop"),
    ("shaded face", "with a shadowed face"),
    ("serious", "looking serious"),
    ("expressionless", "with a blank expression"),
    ("sleepy", "looking sleepy"),
    ("head tilt", "tilting the head"),
];

/// 反推結果（{general: [[tag, 機率], …]}）→ 表情片語。:d／;d 已經包含笑和張嘴，就不再重複寫
pub(super) fn expression_of(tagged: &Value, min: f64) -> String {
    let have: Vec<String> = tagged["general"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t[1].as_f64().unwrap_or(0.0) >= min)
        .map(|t| tx(&t[0]).to_lowercase())
        .collect();
    let has = |k: &str| have.iter().any(|h| h == k);
    let laugh = has(":d") || has(";d");
    let mut out: Vec<&str> = vec![];
    for (tag, phrase) in EXPRESSIONS {
        if !has(tag) || (laugh && matches!(*tag, "smile" | "open mouth" | "laughing")) || out.contains(phrase) {
            continue;
        }
        out.push(phrase);
    }
    out.join(", ")
}

/// 換頭後一定要留住的表情（反推抓得到、看得出差別的那幾種）；blush、smile 這類淡的不算
const KEY_EXPRESSIONS: &[&str] = &[":d", ";d", "open mouth", "one eye closed", "closed eyes", "tongue out", "crying", "tears", ":o", "pout", "clenched teeth", "angry", "surprised", "frown"];

/// 原格有、換完頭卻不見的重點表情 → 回傳原格的整組表情片語（拿去補表情）；沒有掉就 None
pub(super) fn lost_expression(before: &Value, after: &Value, min: f64) -> Option<String> {
    let has = |v: &Value, k: &str| v["general"].as_array().into_iter().flatten().any(|t| tx(&t[0]).eq_ignore_ascii_case(k) && t[1].as_f64().unwrap_or(0.0) >= min);
    KEY_EXPRESSIONS.iter().any(|k| has(before, k) && !has(after, k)).then(|| expression_of(before, min)).filter(|s| !s.is_empty())
}

/// ② 補表情的指令（單張圖，照官方規則不用 <image1> 標籤）。expr＝反推翻好的片語；scene＝反推用不了時改寫這一格的內容
pub(super) fn expression_prompt(expr: &str, scene: &str) -> Option<String> {
    let keep = "Everything else in the image, including each character's identity, face shape, eye colors, hairstyle, accessories, pose and clothing, the background, the speech bubble and its text, and the art style, stays unchanged.";
    let (expr, scene) = (expr.trim(), scene.trim().trim_end_matches(['.', ',']));
    if !expr.is_empty() {
        return Some(format!("Change only the character's facial expression: the character is {expr}. {keep}"));
    }
    (!scene.is_empty()).then(|| format!("Change only the facial expressions so they fit this moment: {scene}. {keep}"))
}

/// 要修哪幾件：找到的格數跟版型一樣就一格一格（只修有角色的格），不然整頁一件（裡面出現過的角色全帶）。
/// 角色卡沒有參考圖的人拿掉；回傳 (每一件, 是不是逐格)
fn plan_fix(p: &Value, panels: Vec<c_p::Panel>) -> Result<(Vec<FixItem>, bool), String> {
    let cards = c::chars(p);
    let names = c::char_names(p);
    let (_, slots) = c::layout_of(p)?;
    let cells = p["panels"].as_array().cloned().unwrap_or_default();
    let mut items: Vec<FixItem> = vec![];
    let split = panels.len() == slots.len() && panels.len() > 1;
    if split {
        for (i, panel) in panels.into_iter().enumerate() {
            let cell = cells.get(i).unwrap_or(&Value::Null);
            let who = who_of(cell, &names);
            if !who.is_empty() {
                items.push(FixItem { panel: Some(panel), who, label: format!("第 {} 格", i + 1), scene: tx(&cell["what"]).trim().to_string() });
            }
        }
    } else {
        let mut who: Vec<String> = vec![];
        for cell in cells.iter().take(slots.len()) {
            for n in who_of(cell, &names) {
                if !who.contains(&n) {
                    who.push(n);
                }
            }
        }
        if who.is_empty() {
            who = names.clone();
        }
        items.push(FixItem { panel: None, who, label: "整頁".into(), scene: String::new() });
    }
    let has_refs = |n: &String| cards.iter().any(|ch| card_name(ch) == *n && ch["refs"].as_array().is_some_and(|a| !a.is_empty()));
    for it in items.iter_mut() {
        it.who.retain(has_refs);
    }
    items.retain(|it| !it.who.is_empty());
    if items.is_empty() {
        return Err("沒有哪一格認得出角色：在每一格勾「這格有誰」（或內容裡寫角色的名字），而且角色卡要有參考圖".into());
    }
    Ok((items, split))
}

/// 一次改圖多圖參考（Qwen 2.1 官方 Turbo 8 步，或 MiniMax H3 Image 6 步）：跑完把原始輸出搬到 keep（不留在圖庫），回傳 keep
#[allow(clippy::too_many_arguments)]
async fn qwen_pass(app: &Shared, id: &str, page: i64, title: &str, engine: &str, edit_model: &str, refs: Vec<Value>, prompt: String, loras: &Value, seed: i64, keep: std::path::PathBuf, token: &CancellationToken) -> Result<std::path::PathBuf, String> {
    qwen_job(app, id, page, title, engine, edit_model, json!({"mode": "multiref", "refs": refs}), prompt, loras, seed, keep, token).await
}

/// 只換頭（graphs 的 headswap：AnimaHeadCrop 照 mask 那顆頭裁切 → Qwen＋BFS 只重畫頭 → AnimaHeadStitch）。target、mask＝input 裡的檔
#[allow(clippy::too_many_arguments)]
async fn head_pass(app: &Shared, id: &str, page: i64, title: &str, target: &str, mask: &str, refs: Vec<Value>, seed: i64, keep: std::path::PathBuf, token: &CancellationToken) -> Result<std::path::PathBuf, String> {
    let mode = json!({"mode": "headswap", "init_image": target, "refs": refs, "head": head_opts(mask)});
    qwen_job(app, id, page, title, families::QWEN21, crate::graphs::STRIP_QWEN, mode, BFS_PROMPT.to_string(), &json!([{"name": BFS_LORA, "strength": 1.0}]), seed, keep, token).await
}

/// headswap 的 head 參數：指定那顆頭的遮罩檔，頭附近多裁 0.6 倍、放大到約 1MP
fn head_opts(mask: &str) -> Value {
    json!({"mask": mask, "context": 0.6, "pixels": crate::graphs::QWEN21_PIXELS})
}

/// 頭跟參考圖的頭至少要這麼像才換（head_match::score，0～1）；2026-11-17 用便利商店那頁校正
const HEAD_MATCH_MIN: f32 = 0.35;

/// 遮罩的外框往外多留 margin 倍（長邊），夾在圖內；遮罩空的回 None。回傳 (x0, y0, x1, y1)，x1／y1 不含
fn head_box(mask: &image::GrayImage, margin: f32) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = mask.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for (x, y, p) in mask.enumerate_pixels() {
        if p.0[0] > 127 {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
    }
    if x1 == 0 {
        return None;
    }
    let pad = ((x1 - x0).max(y1 - y0) as f32 * margin) as u32;
    Some((x0.saturating_sub(pad), y0.saturating_sub(pad), (x1 + pad).min(w), (y1 + pad).min(h)))
}

/// SAM3 找 input 裡這張圖的每顆頭：每顆一張跟圖一樣大的黑白遮罩（太小的雜點不算），大的在前
async fn detect_heads(app: &Shared, input: &str, (w, h): (u32, u32), token: &CancellationToken) -> Result<Vec<image::GrayImage>, String> {
    if token.is_cancelled() {
        return Err("已停止".into());
    }
    let nodes = crate::graphs::detect_graph(input, &[crate::graphs::HEAD_PROMPT], 0.3);
    let pid = app.comfy.submit(&Value::Object(nodes), &json!({})).await.map_err(|e| e.0)?;
    // 按停止就不等了：把這件從 ComfyUI 拿掉（還在排的、正在跑的都算）
    let his = tokio::select! {
        r = super::api_play::wait_history(app, &pid, "找頭") => r?,
        () = token.cancelled() => {
            cancel_jobs(app, std::slice::from_ref(&pid)).await;
            return Err("已停止".into());
        }
    };
    let mut pngs = vec![];
    for o in his["outputs"].as_object().into_iter().flat_map(|o| o.values()) {
        for im in o["images"].as_array().into_iter().flatten() {
            let s = |k: &str| im[k].as_str().unwrap_or("").to_string();
            pngs.push(app.comfy.view(&s("filename"), &s("subfolder"), &s("type")).await.map_err(|e| e.0)?);
        }
    }
    blocking(move || -> Result<Vec<image::GrayImage>, String> {
        let mut out: Vec<image::GrayImage> = vec![];
        for bytes in pngs {
            let m = image::load_from_memory(&bytes).map_err(|e| format!("讀不了找頭的結果：{e}"))?.to_luma8();
            let m = if m.dimensions() == (w, h) { m } else { image::imageops::resize(&m, w, h, image::imageops::FilterType::Nearest) };
            let area = m.pixels().filter(|p| p.0[0] > 127).count() as u64;
            if area * 3000 >= w as u64 * h as u64 {
                out.push(m);
            }
        }
        // 同一顆頭被拆成好幾塊（雙馬尾、瀏海）的併掉；由大到小
        Ok(crate::head_match::dedupe_masks(out))
    })
    .await
}

/// 一顆頭的長相特徵：顏色分布＋反推的長相 tag（頭附近裁下來反推；反推不能用就只有顏色）
async fn head_feature(app: &Shared, img: &image::RgbImage, mask: &image::GrayImage, tmp: std::path::PathBuf) -> crate::head_match::HeadFeat {
    let (img, mask, tg) = (img.clone(), mask.clone(), app.tagger.clone());
    blocking(move || -> Result<crate::head_match::HeadFeat, String> {
        let hist = crate::head_match::color_hist(&img, &mask);
        let mut tags = vec![];
        if let (true, Some((x0, y0, x1, y1))) = (tg.available(), head_box(&mask, 0.25)) {
            let crop = image::imageops::crop_imm(&img, x0, y0, x1 - x0, y1 - y0).to_image();
            if let Some(d) = tmp.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            if crop.save(&tmp).is_ok() {
                tags = tg.tag(&tmp, 0.35, 0.85).map(|v| crate::head_match::look_tags(&v, 0.35)).unwrap_or_default();
                let _ = std::fs::remove_file(&tmp);
            }
        }
        Ok(crate::head_match::HeadFeat { hist, tags })
    })
    .await
    .unwrap_or_default()
}

/// 角色卡參考圖裡那個人的頭（第一張找得到頭的參考圖，挑最大的那顆）；都找不到回 None
async fn ref_head_feature(app: &Shared, files: &[std::path::PathBuf], tmp: &std::path::Path, token: &CancellationToken) -> Option<crate::head_match::HeadFeat> {
    for (n, f) in files.iter().enumerate() {
        if token.is_cancelled() {
            return None;
        }
        let Ok(img) = image::open(f).map(|i| i.to_rgb8()) else { continue };
        let name = format!("aw_asset_{}", f.file_name()?.to_string_lossy());
        let Ok(iname) = super::api_director::to_input(app, f, &name) else { continue };
        let Ok(heads) = detect_heads(app, &iname, img.dimensions(), token).await else { continue };
        if let Some(m) = heads.first() {
            return Some(head_feature(app, &img, m, tmp.join(format!("ref_{n}.png"))).await);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
async fn qwen_job(app: &Shared, id: &str, page: i64, title: &str, engine: &str, edit_model: &str, mode: Value, prompt: String, loras: &Value, seed: i64, keep: std::path::PathBuf, token: &CancellationToken) -> Result<std::path::PathBuf, String> {
    let is_mm = engine == families::MMIMG;
    let prompt = if is_mm {
        let adapted = crate::graphs::adapt_mmimage_refs(&prompt);
        if adapted.contains("<Picture ") { adapted } else { format!("Edit <Picture 1>. {adapted}") }
    } else {
        prompt
    };
    let mut params = json!({
        "model": edit_model, "size_mode": "auto", "pixels": crate::graphs::QWEN21_PIXELS,
        "prompt": prompt, "negative": "", "steps": if is_mm { 6 } else { 8 }, "cfg": 1, "sampler": "euler", "scheduler": "simple", "seed": seed % (1i64 << 48),
        "width": 1024, "height": 1024, "loras": if is_mm { json!([]) } else { loras.clone() }, "count": 1, "idea": format!("漫畫修角色：{title}"),
        "comic": {"id": id, "kind": "fix_part", "from": page},
    });
    if is_mm {
        params["mm_pe"] = json!("");
        params["mm_max_pixels"] = json!(1280 * 1280);
    }
    for (k, v) in mode.as_object().into_iter().flatten() {
        params[k] = v.clone();
    }
    let jobs = submit_jobs(app, params.as_object().cloned().unwrap_or_default(), 1).await.map_err(|e| e.1)?;
    let pid = jobs.first().map(|j| tx(&j["job"])).ok_or("沒送出任務")?;
    wait_job(app, &pid, token).await?;
    let row = job_image(app, &pid)?;
    let raw = local_file(app, &row).await?;
    let k2 = keep.clone();
    blocking(move || -> Result<(), String> {
        std::fs::create_dir_all(k2.parent().unwrap_or(&k2)).map_err(|e| e.to_string())?;
        if std::fs::rename(&raw, &k2).is_err() {
            std::fs::copy(&raw, &k2).map_err(|e| format!("搬原始輸出失敗：{e}"))?;
            let _ = std::fs::remove_file(&raw);
        }
        Ok(())
    })
    .await?;
    if let Some(iid) = row.get("id").and_then(Value::as_i64) {
        app.db.run("UPDATE images SET deleted=2 WHERE id=?", [iid]).map_err(|e| e.to_string())?;
    }
    Ok(keep)
}

/// 修角色第一輪（找頭、比對）的結果，第二輪照這個換
struct HeadPlan {
    pimg: image::RgbImage,
    heads: Vec<image::GrayImage>,
    cnames: Vec<String>,
    pick: Vec<Option<usize>>,
}

struct FixPrep {
    k: usize,
    it: FixItem,
    tname: String,
    expr: String,
    refs: Vec<Value>,
    cast: Vec<(String, Vec<usize>)>,
    head: Option<HeadPlan>,
}

async fn fix_page(app: &Shared, id: &str, page: i64, src: std::path::PathBuf, engine: &str, edit_model: String, token: &CancellationToken) -> Step {
    let is_mm = engine == families::MMIMG;
    let p = load(app, id).map_err(|e| e.1)?;
    let title = tx(&p["title"]);
    let cards = c::chars(&p);
    let slots = c::layout_of(&p)?.1.len();
    emit(app, id, "msg", "找格子…", None);
    let (mut img, panels) = blocking(move || -> Result<(image::RgbImage, Vec<c_p::Panel>), String> {
        let img = image::open(&src).map_err(|e| format!("讀整頁失敗：{e}"))?.to_rgb8();
        let panels = c_p::detect(&img);
        Ok((img, panels))
    })
    .await?;
    let found = panels.len();
    let (items, split) = plan_fix(&p, panels)?;
    app.pe.release_for_generation().await?;
    ensure_family(app, engine).await;
    let how = if split {
        format!("找到 {slots} 格，要修 {} 格", items.len())
    } else {
        format!("格子找不齊（找到 {found} 塊，版型是 {slots} 格），整頁一次修")
    };
    emit(app, id, "msg", how, None);
    // 對齊原圖的 LoRA（Qwen 專用；MiniMax 不掛 Qwen LoRA，也不走 SAM3 只換頭路線）
    let norm = |s: &str| s.replace('\\', "/").to_lowercase();
    let have_cons = !is_mm && app
        .comfy
        .options("LoraLoaderModelOnly", "lora_name")
        .await
        .unwrap_or_default()
        .iter()
        .any(|v| v.as_str().is_some_and(|n| norm(n) == norm(FIX_CONSISTENCY_LORA)));
    let loras = if have_cons { json!([{"name": FIX_CONSISTENCY_LORA, "strength": 1.0}]) } else { json!([]) };
    // 只換頭要 BFS LoRA 和繪匣的漫畫小節點（resources\extras\anima_comic_nodes，開站同步；ComfyUI 要重開過才認得）
    let have_bfs = !is_mm && app
        .comfy
        .options("LoraLoaderModelOnly", "lora_name")
        .await
        .unwrap_or_default()
        .iter()
        .any(|v| v.as_str().is_some_and(|n| norm(n) == norm(BFS_LORA)));
    let have_node = !is_mm && app.comfy.object_info("AnimaHeadCrop").await.is_ok_and(|v| v.get("input").is_some());
    let assets = super::api_assets::assets_dir(&app.paths);
    let fixdir = app.paths.data.join("comic").join("fix").join(id);
    let seed0 = random_seed();
    let _inputs = FixInputs { dir: app.paths.input.clone(), prefix: fix_input_prefix(id, page, seed0) };
    // 比對長相用的暫存（頭的裁切拿去反推），角色參考圖的特徵整頁算一次
    let tmpdir = fixdir.join("tmp");
    let mut ref_feats: std::collections::HashMap<String, Option<crate::head_match::HeadFeat>> = std::collections::HashMap::new();
    let total = items.len();
    let mut done = 0usize;
    // 兩輪：① 每一格的頭全部找完、比對完（只用 SAM3＋反推）② 一口氣做全部的 Qwen 換頭。
    // 每格來回換 SAM3／Qwen 會讓 ComfyUI 的動態 VRAM 反覆搬模型，2026-11-17 實測兩次卡死在 Model Initializing
    let mut preps: Vec<FixPrep> = vec![];
    for (k, it) in items.into_iter().enumerate() {
        // 找頭、比對長相這一輪也要看停止（SAM3、反推每格都要跑一陣子）
        if token.is_cancelled() {
            return Err("已停止".into());
        }
        let who = it.who.join("、");
        // 要修的圖放進 ComfyUI input；逐格修時順便反推原本的表情（CPU，跟顯卡不搶）
        let target = it.panel.as_ref().map(|pn| c_p::crop(&img, pn)).unwrap_or_else(|| img.clone());
        let tname = fix_input_name(id, page, seed0, k, "");
        let tpath = app.paths.input.join(&tname);
        let route = fix_route(it.who.len(), it.panel.is_some(), have_bfs, have_node);
        let (tg, single, tp2) = (app.tagger.clone(), route == FixRoute::TwoPass && it.panel.is_some() && it.who.len() == 1, tpath.clone());
        let expr = blocking(move || -> Result<String, String> {
            target.save(&tp2).map_err(|e| format!("存要修的圖失敗：{e}"))?;
            // 表情片語只在格子裡只有一個角色時寫（兩個人分不出誰是誰的表情）；反推不能用就空的，改寫格子內容
            Ok(if single && tg.available() { tg.tag(&tp2, 0.35, 0.85).map(|v| expression_of(&v, 0.35)).unwrap_or_default() } else { String::new() })
        })
        .await?;
        // 角色參考圖：每個角色前 2 張，全部最多 6 張；<image1> 是要修的圖
        let mut refs = vec![json!({"image": tname})];
        let mut cast: Vec<(String, Vec<usize>)> = vec![];
        for name in &it.who {
            let Some(ch) = cards.iter().find(|ch| card_name(ch) == *name) else { continue };
            let mut ns = vec![];
            for f in ch["refs"].as_array().into_iter().flatten().take(FIX_REFS_PER_CHAR) {
                let f = tx(f);
                let file = std::path::Path::new(&f).file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
                if file.is_empty() || refs.len() > FIX_MAX_REFS || !assets.join(&file).is_file() {
                    continue;
                }
                let iname = super::api_director::to_input(app, &assets.join(&file), &format!("aw_asset_{file}"))?;
                refs.push(json!({"image": iname}));
                ns.push(refs.len());
            }
            if !ns.is_empty() {
                cast.push((name.clone(), ns));
            }
        }
        if cast.is_empty() {
            continue;
        }
        let head = if route == FixRoute::Head {
            // 只換頭：SAM3 找出這格每顆頭 → 跟角色卡參考圖的頭比長相 → 每個角色換自己那顆（路人不動；都不像就不換）
            emit(app, id, "msg", format!("修{}（{who}）：找頭、比對長相… {}/{total}", it.label, k + 1), None);
            let tp = tpath.clone();
            let pimg = blocking(move || image::open(&tp).map(|i| i.to_rgb8()).map_err(|e| format!("讀格子失敗：{e}"))).await?;
            let heads = detect_heads(app, &tname, pimg.dimensions(), token).await?;
            let mut feats = vec![];
            for (h, m) in heads.iter().enumerate() {
                if token.is_cancelled() {
                    return Err("已停止".into());
                }
                feats.push(head_feature(app, &pimg, m, tmpdir.join(format!("{k}_head{h}.png"))).await);
            }
            let mut cnames: Vec<String> = vec![];
            let mut cfeats = vec![];
            for (name, _) in &cast {
                if !ref_feats.contains_key(name) {
                    let files: Vec<std::path::PathBuf> = cards
                        .iter()
                        .find(|ch| card_name(ch) == *name)
                        .map(|ch| {
                            ch["refs"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .take(FIX_REFS_PER_CHAR)
                                .filter_map(|f| std::path::Path::new(&tx(f)).file_name().map(|x| assets.join(x)))
                                .filter(|f| f.is_file())
                                .collect()
                        })
                        .unwrap_or_default();
                    let f = ref_head_feature(app, &files, &tmpdir, token).await;
                    if token.is_cancelled() {
                        return Err("已停止".into());
                    }
                    ref_feats.insert(name.clone(), f);
                }
                if let Some(f) = ref_feats.get(name).cloned().flatten() {
                    cnames.push(name.clone());
                    cfeats.push(f);
                }
            }
            let pick = crate::head_match::assign(&cfeats, &feats, HEAD_MATCH_MIN);
            for (ci, name) in cnames.iter().enumerate() {
                let scores: Vec<String> = feats.iter().map(|hf| format!("{:.2}", crate::head_match::score(&cfeats[ci], hf))).collect();
                eprintln!("[修角色] {} {name}：{} 顆頭 分數 [{}] → {:?}", it.label, feats.len(), scores.join(", "), pick[ci]);
            }
            Some(HeadPlan { pimg, heads, cnames, pick })
        } else {
            None
        };
        preps.push(FixPrep { k, it, tname, expr, refs, cast, head });
    }
    // 找頭用的 SAM3 先卸掉，Qwen 才有乾淨的空間載入
    if preps.iter().any(|p| p.head.is_some()) {
        let _ = app.comfy.post("/free", &json!({"unload_models": true, "free_memory": true})).await;
    }
    for FixPrep { k, it, tname, expr, refs, cast, head } in preps {
        let who = it.who.join("、");
        let seed = seed0 + k as i64 * 7919;
        let fixed = if let Some(HeadPlan { pimg, heads, cnames, pick }) = head {
            let mut cur = tname.clone();
            let mut out: Option<std::path::PathBuf> = None;
            for (ci, name) in cnames.iter().enumerate() {
                let Some(h) = pick[ci] else {
                    emit(app, id, "msg", format!("修{}：找不到像 {name} 的頭（可能被擋住或太小），{name} 這格不換", it.label), None);
                    continue;
                };
                let mname = fix_input_name(id, page, seed0, k, &format!("m{ci}"));
                let (m, mp) = (heads[h].clone(), app.paths.input.join(&mname));
                blocking(move || m.save(&mp).map_err(|e| format!("存頭的遮罩失敗：{e}"))).await?;
                emit(app, id, "msg", format!("修{}（{name}）：換頭… {}/{total}", it.label, k + 1), None);
                let crefs: Vec<Value> = cast.iter().find(|(n, _)| n == name).map(|(_, ns)| ns.iter().map(|&n| refs[n - 1].clone()).collect()).unwrap_or_default();
                let seed = seed + ci as i64 * 101;
                let keep = fixdir.join(format!("{page}_{seed0}_{k}_{ci}_h.png"));
                let swapped = head_pass(app, id, page, &title, &cur, &mname, crefs, seed, keep, token).await?;
                // 這顆頭的表情（只看頭附近）：原格的重點表情（張嘴、眨眼、閉眼…）換完不見了，就只對這顆頭補一次
                let (tg, before, after, mk, tmp) = (app.tagger.clone(), pimg.clone(), swapped.clone(), heads[h].clone(), tmpdir.join(format!("{k}_{ci}_expr.png")));
                let lost = blocking(move || -> Result<Option<String>, String> {
                    let Some((x0, y0, x1, y1)) = head_box(&mk, 0.15).filter(|_| tg.available()) else { return Ok(None) };
                    let after = image::open(&after).map_err(|e| e.to_string())?.to_rgb8();
                    let tag = |img: &image::RgbImage| -> Result<Value, String> {
                        image::imageops::crop_imm(img, x0, y0, x1 - x0, y1 - y0).to_image().save(&tmp).map_err(|e| e.to_string())?;
                        tg.tag(&tmp, 0.35, 0.85)
                    };
                    let (b, a) = (tag(&before)?, tag(&after)?);
                    let _ = std::fs::remove_file(&tmp);
                    Ok(lost_expression(&b, &a, 0.35))
                })
                .await
                .unwrap_or(None);
                let result = match lost.and_then(|e| expression_prompt(&e, "")) {
                    Some(prompt) => {
                        emit(app, id, "msg", format!("修{}（{name}）：把表情改回原本的樣子… {}/{total}", it.label, k + 1), None);
                        let ename = fix_input_name(id, page, seed0, k, &format!("e{ci}"));
                        super::api_director::to_input(app, &swapped, &ename)?;
                        let mode = json!({"mode": "headswap", "init_image": ename, "refs": [], "head": head_opts(&mname)});
                        let keep = fixdir.join(format!("{page}_{seed0}_{k}_{ci}_e.png"));
                        qwen_job(app, id, page, &title, families::QWEN21, crate::graphs::STRIP_QWEN, mode, prompt, &loras, seed + 1, keep, token).await?
                    }
                    None => swapped,
                };
                // 下一個角色接著在這張上面換
                cur = fix_input_name(id, page, seed0, k, &format!("s{ci}"));
                super::api_director::to_input(app, &result, &cur)?;
                out = Some(result);
            }
            match out {
                Some(p) => p,
                None => continue,
            }
        } else {
            two_pass(app, id, page, &title, engine, &edit_model, &it, &who, (k, total), refs, &cast, &expr, &loras, seed, (&fixdir, seed0), token).await?
        };
        // 貼回去
        let panel = it.panel;
        img = blocking(move || -> Result<image::RgbImage, String> {
            let fixed = image::open(&fixed).map_err(|e| format!("讀改圖結果失敗：{e}"))?.to_rgb8();
            let mut img = img;
            match &panel {
                Some(pn) => c_p::paste(&mut img, pn, &fixed),
                None => img = image::imageops::resize(&fixed, img.width(), img.height(), image::imageops::FilterType::Lanczos3),
            }
            Ok(img)
        })
        .await?;
        done += 1;
    }
    finish_fix(app, id, page, &title, &edit_model, img, seed0, done).await
}

/// 兩段式：① 換頭（多圖參考）② 補表情（反推片語或格子內容，整頁一次修不補）
#[allow(clippy::too_many_arguments)]
async fn two_pass(
    app: &Shared,
    id: &str,
    page: i64,
    title: &str,
    engine: &str,
    edit_model: &str,
    it: &FixItem,
    who: &str,
    (k, total): (usize, usize),
    refs: Vec<Value>,
    cast: &[(String, Vec<usize>)],
    expr: &str,
    loras: &Value,
    seed: i64,
    (fixdir, seed0): (&std::path::Path, i64),
    token: &CancellationToken,
) -> Result<std::path::PathBuf, String> {
    // ① 換頭
    emit(app, id, "msg", format!("修{}（{who}）：換成角色卡的長相… {}/{total}", it.label, k + 1), None);
    let swapped = qwen_pass(app, id, page, title, engine, edit_model, refs, swap_prompt(it.panel.is_none(), cast), loras, seed, fixdir.join(format!("{page}_{seed0}_{k}_a.png")), token).await?;
    // ② 補表情（整頁一次修不補：一頁裡每個人的表情不一樣）
    let second = if it.panel.is_some() { expression_prompt(expr, &it.scene) } else { None };
    match second {
        Some(prompt) => {
            emit(app, id, "msg", format!("修{}（{who}）：把表情改回原本的樣子… {}/{total}", it.label, k + 1), None);
            let bname = fix_input_name(id, page, seed0, k, "b");
            super::api_director::to_input(app, &swapped, &bname)?;
            qwen_pass(app, id, page, title, engine, edit_model, vec![json!({"image": bname})], prompt, loras, seed + 1, fixdir.join(format!("{page}_{seed0}_{k}_b.png")), token).await
        }
        None => Ok(swapped),
    }
}

/// 修好的整頁存成新的一張（進圖庫），記在那一筆結果的 fix
#[allow(clippy::too_many_arguments)]
async fn finish_fix(app: &Shared, id: &str, page: i64, title: &str, edit_model: &str, img: image::RgbImage, seed0: i64, done: usize) -> Step {
    if done == 0 {
        return Err("角色卡的參考圖檔都找不到了（資產可能被刪掉）：重新從資產抽屜加角色".into());
    }
    let fname = format!("comicfix_{id}_{page}_{seed0}_00001_.png");
    let out = app.paths.output.join("AnimaWeb").join(&fname);
    let (w, h) = img.dimensions();
    blocking(move || -> Result<(), String> {
        std::fs::create_dir_all(out.parent().unwrap_or(&out)).map_err(|e| e.to_string())?;
        img.save(&out).map_err(|e| format!("存修好的整頁失敗：{e}"))
    })
    .await?;
    let title = format!("漫畫修角色：{title}");
    let info = json!({"mode": "multiref", "prompt": title, "negative": "", "seed": seed0, "width": w, "height": h, "idea": title});
    let params = json!({"mode": "multiref", "model": edit_model, "prompt": title, "seed": seed0, "width": w, "height": h,
                        "comic": {"id": id, "kind": "fix", "from": page}});
    let nid = app.db.add_image(&fname, "AnimaWeb", "output", &info, &params, None).map_err(|e| e.to_string())?;
    update(app, id, |p| {
        if let Some(r) = p["runs"].as_array_mut().and_then(|a| a.iter_mut().find(|r| r["page"].as_i64() == Some(page))) {
            r["fix"] = json!(nid);
        }
    })
    .await
    .map_err(|e| e.1)?;
    emit(app, id, "page", format!("角色修好了（{done} 件）"), Some(nid));
    Ok(())
}

#[cfg(test)]
mod fix_tests {
    use super::*;

    #[test]
    fn who_comes_from_ticks_or_whole_word_names() {
        let names = vec!["Lin".to_string(), "Ken".to_string()];
        assert_eq!(who_of(&json!({"who": ["Ken"], "what": "Lin waves"}), &names), vec!["Ken"], "勾的優先");
        assert_eq!(who_of(&json!({"what": "lin hugs Ken."}), &names), vec!["Lin", "Ken"]);
        assert!(who_of(&json!({"what": "Linda waves at Kenji"}), &names).is_empty(), "整個字才算");
        let zh = vec!["小美".to_string()];
        assert_eq!(who_of(&json!({"what": "教室裡的小美在笑"}), &zh), vec!["小美"], "中文名字前後是漢字也算");
    }

    #[test]
    fn swap_prompt_leads_with_the_operation_and_names_each_reference() {
        let one = swap_prompt(false, &[("Lin".into(), vec![2, 3])]);
        assert!(one.starts_with("Replace the head of the character in <image1> with the head of Lin from <image2> and <image3>,"), "{one}");
        assert!(one.contains("<image1> is the canvas: the facial expressions,") && one.contains("art style, line art, coloring and lighting of <image1>"), "{one}");
        let two = swap_prompt(false, &[("Lin".into(), vec![2]), ("Ken".into(), vec![3])]);
        assert!(two.contains("matching reference character: Lin from <image2>; Ken from <image3>."), "{two}");
        let whole = swap_prompt(true, &[("Lin".into(), vec![2])]);
        assert!(whole.starts_with("In every panel of <image1>") && whole.contains("every letter of their text"), "{whole}");
    }

    #[test]
    fn head_box_adds_margin_and_stays_inside() {
        let mut m = image::GrayImage::new(100, 80);
        for y in 10..30 {
            for x in 40..60 {
                m.put_pixel(x, y, image::Luma([255]));
            }
        }
        assert_eq!(head_box(&m, 0.25), Some((35, 5, 65, 35)));
        assert_eq!(head_box(&m, 5.0), Some((0, 0, 100, 80)), "夾在圖內");
        assert_eq!(head_box(&image::GrayImage::new(10, 10), 0.25), None);
    }

    #[test]
    fn fix_inputs_are_cleaned_even_when_the_run_fails() {
        let d = std::env::temp_dir().join(format!("aw_fix_inputs_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for f in ["comicfix_p1_438_111_0.png", "comicfix_p1_438_111_2_e.png", "comicfix_p1_438_222_0.png", "other.png"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        let failed = || -> Result<(), String> {
            let _guard = FixInputs { dir: d.clone(), prefix: fix_input_prefix("p1", 438, 111) };
            Err("Qwen 失敗".into())
        };
        assert!(failed().is_err());
        let mut left: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        left.sort();
        assert_eq!(left, vec!["comicfix_p1_438_222_0.png", "other.png"], "只清這一輪的");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn fix_inputs_get_a_new_name_every_run() {
        // ComfyUI 讀的 input 跟繪匣的不同時，同名的舊檔會被拿去用（2026-11-17 實測：整頁被貼進第 1 格）→ 每一輪名字都不同
        let a = fix_input_name("p1", 438, 111, 0, "");
        assert_eq!(a, "comicfix_p1_438_111_0.png");
        assert_ne!(a, fix_input_name("p1", 438, 222, 0, ""));
        assert_eq!(fix_input_name("p1", 438, 111, 2, "e"), "comicfix_p1_438_111_2_e.png");
    }

    #[test]
    fn fix_route_picks_head_swap_only_when_safe() {
        assert_eq!(fix_route(1, true, true, true), FixRoute::Head);
        assert_eq!(fix_route(2, true, true, true), FixRoute::Head, "兩個人：比對參考圖各找各的頭");
        assert_eq!(fix_route(0, true, true, true), FixRoute::TwoPass);
        assert_eq!(fix_route(1, false, true, true), FixRoute::TwoPass, "整頁一次修");
        assert_eq!(fix_route(1, true, false, true), FixRoute::TwoPass, "沒有 BFS");
        assert_eq!(fix_route(1, true, true, false), FixRoute::TwoPass, "節點包沒同步到");
        assert!(BFS_PROMPT.starts_with("head_swap: start with <image1> as the base image") && BFS_PROMPT.contains("micro expressions from <image1>"));
    }

    #[test]
    fn lost_expression_only_when_a_key_tag_disappears() {
        let before = json!({"general": [["smile", 0.9], [":d", 0.7], ["one eye closed", 0.6], ["blush", 0.5]]});
        let kept = json!({"general": [["smile", 0.8], [":d", 0.6], ["one eye closed", 0.5]]});
        assert_eq!(lost_expression(&before, &kept, 0.35), None, "重點表情都還在（blush 不算重點）");
        let lost = json!({"general": [["smile", 0.8], [":d", 0.6]]});
        assert_eq!(lost_expression(&before, &lost, 0.35).as_deref(), Some("laughing with the mouth wide open, winking with one eye closed, blushing"), "眨眼不見了：整組表情重寫");
        assert_eq!(lost_expression(&json!({"general": [["smile", 0.9]]}), &json!({}), 0.35), None, "原本沒有重點表情");
    }

    #[test]
    fn expression_comes_from_tagger_tags() {
        let t = json!({"general": [["smile", 0.9], [":d", 0.6], ["open mouth", 0.8], ["one eye closed", 0.5], ["blush", 0.2], ["1girl", 0.99]]});
        assert_eq!(expression_of(&t, 0.35), "laughing with the mouth wide open, winking with one eye closed", ":d 已含笑和張嘴；低於門檻的 blush 不算");
        let t = json!({"general": [["smile", 0.7], ["closed mouth", 0.6]]});
        assert_eq!(expression_of(&t, 0.35), "smiling, with the mouth closed");
        assert_eq!(expression_of(&json!({}), 0.35), "");
        let p = expression_prompt("smiling", "Lin drinks tea").unwrap();
        assert!(p.starts_with("Change only the character's facial expression: the character is smiling. Everything else"), "{p}");
        assert!(!p.contains("<image"), "單張圖不用標籤");
        let p = expression_prompt("", "Lin laughs at Ken.").unwrap();
        assert!(p.contains("so they fit this moment: Lin laughs at Ken. Everything"), "{p}");
        assert!(expression_prompt(" ", "").is_none());
    }

    fn rect(w: u32, h: u32) -> c_p::Panel {
        c_p::Panel { x: 0, y: 0, w, h, mask: image::GrayImage::new(w, h) }
    }

    #[test]
    fn plan_splits_only_when_panel_count_matches() {
        let p = json!({"layout": "L3", "chars": [{"name": "Lin", "refs": ["1_2.png"]}, {"name": "Ken", "refs": []}],
                       "panels": [{"what": "Lin smiles"}, {"what": "a cup of tea", "who": []}, {"what": "Ken and Lin", "who": ["Ken"]}]});
        let (items, split) = plan_fix(&p, vec![rect(10, 10), rect(10, 10), rect(10, 10)]).unwrap();
        assert!(split);
        // 第二格沒人；第三格只勾 Ken，但 Ken 沒有參考圖 → 拿掉
        assert_eq!(items.iter().map(|i| (i.label.as_str(), i.who.clone())).collect::<Vec<_>>(), vec![("第 1 格", vec!["Lin".to_string()])]);
        // 找到的格數不對：整頁一件
        let (items, split) = plan_fix(&p, vec![rect(10, 10)]).unwrap();
        assert!(!split);
        assert_eq!((items.len(), items[0].panel.is_none(), items[0].who.clone()), (1, true, vec!["Lin".to_string()]));
        // 沒人有參考圖：講清楚
        let none = json!({"layout": "L3", "chars": [{"name": "Ken", "refs": []}], "panels": [{"what": "Ken"}]});
        assert!(plan_fix(&none, vec![]).is_err());
    }

    #[test]
    fn own_loras_follow_the_base_ones() {
        let base = json!([{"name": "style.safetensors", "strength": 0.6}, {"name": "lin.safetensors", "strength": 1.0}]);
        let own = json!([{"name": "lin.safetensors", "strength": 0.7, "enabled": true}, {"name": "off.safetensors", "enabled": false}, {"name": "ken.safetensors"}]);
        assert_eq!(merge_loras(Some(&base), &own), json!([{"name": "style.safetensors", "strength": 0.6},
            {"name": "lin.safetensors", "strength": 0.7}, {"name": "ken.safetensors", "strength": 0.8}]));
        assert_eq!(merge_loras(None, &Value::Null), json!([]));
        let odd = json!([{"name": "../x.safetensors"}, {"name": "C:/x.safetensors"}, {"name": "moss\\a.safetensors", "strength": 99}]);
        assert_eq!(merge_loras(None, &odd), json!([{"name": "moss\\a.safetensors", "strength": 3.0}]), "反斜線原樣保留，ComfyUI 才對得到");
    }
}
