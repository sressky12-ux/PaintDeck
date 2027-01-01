//! 設定頁「模型與工作流」（2026-10-21）：外部模型資料夾（原地使用電腦裡本來就有的模型，model_dirs.rs）、掃描、
//! 模型總覽、加裝模型（拖檔案上傳、從電腦裡的路徑複製、貼網址下載）、重開 ComfyUI。
//!
//!   GET  /api/models/dirs                  外部資料夾清單＋分類
//!   POST /api/models/dirs/add  {path, kind}     kind＝auto 會自己看（ComfyUI／A1111 資料夾會展開成好幾筆）
//!   POST /api/models/dirs/remove {kind, path}
//!   POST /api/models/scan {roots?}（roots＝只掃這些資料夾，沒給＝每顆硬碟）、GET /api/models/scan、POST /api/models/scan/cancel、POST /api/models/scan/apply {dirs}
//!   GET  /api/models/inventory             每一類有哪些模型檔＋安裝精靈清單還缺哪些
//!   POST /api/models/delete {root, name}  永久刪除模型總覽中的檔案
//!   POST /api/models/classify {path}       猜一個檔是哪一類
//!   PUT  /api/models/upload?name=&kind=    檔案本體當請求內容（拖進視窗任何地方的檔，ui\js\modeldrop.js），先寫進 models\_incoming 再歸位；
//!                                          LoRA 照家族分子資料夾（lora_sub），撞名回 conflict＋id，放好的 LoRA 背景補資料（learn_lora）
//!   POST /api/models/import {path, kind}   從電腦裡的路徑複製進來
//!   POST /api/models/place {name, kind, id?, same?}  _incoming 裡猜不出分類的檔，使用者選好分類後歸位（id＝收件回應給的，同名檔另放時要帶）；
//!                                          same＝撞名時的做法 replace（舊的進待刪除）／rename（新的改名）
//!   POST /api/models/discard {id}          撞名時取消：丟掉暫存的那份
//!   GET  /api/models/learned?name=         放好的 LoRA 補資料進度（status looking／civitai／header／none／error）
//!   POST /api/models/download {url, kind}、GET /api/models/downloads   貼網址下載（Hugging Face、Civitai、一般直接連結）
//!   POST /api/models/fetch_listed {rel}   下載安裝清單裡的某個檔（生成頁缺 MOSS LoRA 時的一鍵下載）
//!   POST /api/models/restart_comfy         重開 ComfyUI（外部資料夾改了要重開才生效；只有生圖站自己開的 ComfyUI 能重開）
pub(super) mod center;
use super::{bad, blocking, internal, not_found, ok, ApiError, ApiResult, Body, Shared};
use crate::model_dirs::{self, Dir};
use crate::{dl, families, settings};
use axum::extract::{Query, State};
use futures_util::StreamExt;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::AsyncWriteExt;

pub(super) fn models_root(app: &Shared) -> PathBuf {
    app.paths.comfy_root.join("models")
}

fn incoming(app: &Shared) -> PathBuf {
    models_root(app).join("_incoming")
}

/// 歸位（看同名、搬進去）一次只做一件：兩個同名檔同時歸位時，後到的看得到先到的、不會蓋掉它
static PLACING: Mutex<()> = Mutex::new(());

fn placing() -> std::sync::MutexGuard<'static, ()> {
    PLACING.lock().unwrap_or_else(|e| e.into_inner())
}

/// 這次收件自己的暫存資料夾 _incoming/.up_<編號>：同名的模型同時上傳、複製時各寫各的，不會互相截斷或搬走對方的檔
fn staging(incoming: &Path) -> std::io::Result<(String, PathBuf)> {
    std::fs::create_dir_all(incoming)?;
    loop {
        let id = format!("{:016x}", rand::random::<u64>());
        let d = incoming.join(format!(".up_{id}"));
        match std::fs::create_dir(&d) {
            Ok(()) => return Ok((id, d)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

fn staging_id_ok(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|c| c.is_ascii_hexdigit())
}

/// 暫存資料夾裡收好的檔歸位。猜不出分類時：_incoming/<檔名> 還空著就搬過去（照舊用檔名指定分類），
/// 被同名的佔了就留在自己的暫存資料夾、回 id，網頁指定分類時帶回來
fn finish_staged(models: &Path, incoming: &Path, id: &str, stage: &Path, name: &str, kind: &str) -> Value {
    let mut v = place_file(models, &stage.join(name), Some(kind), None, OnSame::Ask);
    if v["conflict"] == true {
        // 撞名：留在自己的暫存資料夾，等網頁選「取代／改名／取消」（POST /api/models/place 帶 id＋same，或 /api/models/discard）
        v["id"] = json!(id);
    } else if v["need_kind"] == true {
        let _g = placing();
        let flat = incoming.join(name);
        if flat.exists() || crate::install_fs::rename(stage.join(name), &flat).is_err() {
            v["id"] = json!(id);
        }
    }
    let _ = std::fs::remove_dir(stage); // 空了才刪得掉；還留著待選分類的檔就不動
    v
}

fn dir_json(d: &Dir) -> Value {
    let (files, bytes) = model_dirs::count_models(&d.path);
    json!({"kind": d.kind, "label": model_dirs::kind_label(&d.kind), "path": d.path.to_string_lossy(), "source": d.source,
           "added": d.added, "exists": d.path.is_dir(), "files": files, "bytes": bytes})
}

fn kinds() -> Vec<Value> {
    model_dirs::KINDS.iter().map(|(k, l)| json!({"id": k, "label": l})).collect()
}

/// 外部資料夾清單。restart＝這個程式能不能自己重開 ComfyUI
pub async fn dirs(State(app): State<Shared>) -> ApiResult {
    let list = blocking(|| model_dirs::current().iter().map(dir_json).collect::<Vec<_>>()).await;
    let yaml = model_dirs::yaml_path(&app.paths.comfy_root);
    // 另外沿用的：使用者自己 ComfyUI 的 extra_model_paths.yaml（唯讀，生圖站不改它）
    let comfy = app.paths.comfy_root.clone();
    let comfy_yaml = blocking(move || model_dirs::comfy_extra_view(&comfy)).await;
    ok(json!({"dirs": list, "kinds": kinds(), "yaml": yaml.to_string_lossy(), "yaml_exists": yaml.is_file(),
              "comfy_yaml": comfy_yaml,
              "comfy_models": models_root(&app).to_string_lossy(), "can_restart": app.restart_comfy.get().is_some()}))
}

/// 「讀清單 → 改 → 整批存回」要排隊：兩個請求同時進來時後存的會把先存的那批蓋掉
static DIRS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 存清單：回 (存好的清單, 警告)。清單裡有資料夾找不到不會讓整批失敗（見 model_dirs::save_checked）
async fn save_merged(app: &Shared, add: Vec<Dir>) -> Result<(Vec<Dir>, Vec<String>), super::ApiError> {
    let _g = DIRS_LOCK.lock().await;
    let mut all = model_dirs::current();
    all.extend(add);
    let (data, comfyui) = (app.paths.data.clone(), app.paths.comfy_root.clone());
    blocking(move || model_dirs::save_checked(&data, &comfyui, all)).await.map_err(bad)
}

pub async fn dirs_add(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let path = PathBuf::from(body["path"].as_str().unwrap_or("").trim().trim_matches('"'));
    let kind = body["kind"].as_str().unwrap_or("auto").to_string();
    let (p2, k2) = (path.clone(), kind.clone());
    let add = blocking(move || model_dirs::expand(&p2, &k2)).await.map_err(bad)?;
    let before = model_dirs::current();
    let (saved, warnings) = save_merged(&app, add.clone()).await?;
    // 真的新加進清單的（生圖站自己的 models\<分類>、本來就在清單裡的不算）
    let has = |list: &[Dir], d: &Dir| list.iter().any(|x| x.kind == d.kind && model_dirs::same(&x.path, &d.path));
    let added: Vec<Value> = add
        .iter()
        .filter(|d| has(&saved, d) && !has(&before, d))
        .map(|d| json!({"kind": d.kind, "label": model_dirs::kind_label(&d.kind), "path": d.path.to_string_lossy()}))
        .collect();
    ok(json!({"ok": true, "added": added, "restart": !added.is_empty(), "warnings": warnings}))
}

pub async fn dirs_remove(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let (kind, path) = (body["kind"].as_str().unwrap_or(""), body["path"].as_str().unwrap_or(""));
    let _g = DIRS_LOCK.lock().await;
    let all: Vec<Dir> = model_dirs::current().into_iter().filter(|d| !(d.kind == kind && d.path == Path::new(path))).collect();
    let (data, comfyui) = (app.paths.data.clone(), app.paths.comfy_root.clone());
    let (_, warnings) = blocking(move || model_dirs::save_checked(&data, &comfyui, all)).await.map_err(bad)?;
    ok(json!({"ok": true, "restart": true, "warnings": warnings}))
}

// ---------------------------------------------------------------- 掃描
/// {roots?: [資料夾…]}＝只掃這些（沒給、或請求是空的＝每顆硬碟）
pub async fn scan_start(State(app): State<Shared>, body: axum::body::Bytes) -> ApiResult {
    let only = blocking(move || model_dirs::scan_scope(&body)).await.map_err(bad)?;
    let wants = crate::setup::manifest_wants(&app.paths.res);
    if !model_dirs::scan_start(wants, only) {
        return Err(bad("已經在掃描了"));
    }
    ok(json!({"ok": true}))
}

pub async fn scan_status(State(app): State<Shared>) -> ApiResult {
    let comfyui = app.paths.comfy_root.clone();
    ok(blocking(move || model_dirs::scan_view(&comfyui, &model_dirs::current())).await)
}

pub async fn scan_cancel() -> ApiResult {
    model_dirs::scan_cancel();
    ok(json!({"ok": true}))
}

pub async fn scan_apply(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let mut add = vec![];
    for d in body["dirs"].as_array().into_iter().flatten() {
        let (Some(kind), Some(path)) = (d["kind"].as_str(), d["path"].as_str()) else {
            return Err(bad("dirs 每一項要有 kind、path"));
        };
        add.push(Dir { kind: kind.into(), path: path.into(), source: "scan".into(), added: String::new() });
    }
    let (saved, warnings) = save_merged(&app, add).await?;
    ok(json!({"ok": true, "dirs": saved.len(), "restart": true, "warnings": warnings}))
}

// ---------------------------------------------------------------- 總覽
/// checkpoints、主模型資料夾裡「生圖站內建流程不會畫、要靠匯入工作流才能用」的模型各家族有幾個，例如 {"sdxl": 12, "flux": 2}。
/// 家族只有 sdxl、sd15、flux、sd3 會算（看檔頭判斷，結果依檔案快取）；沒有就是空物件。網頁拿來提示「這些模型可以用『匯入工作流』來用」
pub fn other_families(comfyui: &Path) -> Map<String, Value> {
    let mut count: Map<String, Value> = Map::new();
    // Stable-diffusion 資料夾兩邊都算（model_dirs::effective），同一個檔只數一次
    let mut seen: Vec<PathBuf> = vec![];
    for kind in ["checkpoints", "diffusion_models"] {
        for f in model_dirs::list_kind(comfyui, kind) {
            let p = Path::new(f["root"].as_str().unwrap_or("")).join(f["name"].as_str().unwrap_or(""));
            if seen.iter().any(|s| model_dirs::same(s, &p)) {
                continue;
            }
            seen.push(p.clone());
            let fam = families::detect(&p);
            if fam != families::OTHER && !families::is_builtin(fam) {
                let n = count.get(fam).and_then(Value::as_u64).unwrap_or(0) + 1;
                count.insert(fam.to_string(), json!(n));
            }
        }
    }
    count
}

/// GET /api/models/other_families：上面那個統計（20 秒內重複問不重算）
pub async fn other_families_get(State(app): State<Shared>) -> ApiResult {
    let comfyui = app.paths.comfy_root.clone();
    let m = blocking(move || {
        let mut cache = OTHER_FAMILIES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((root, t, m)) = cache.as_ref() {
            if *root == comfyui && t.elapsed() < std::time::Duration::from_secs(20) {
                return m.clone();
            }
        }
        let m = other_families(&comfyui);
        *cache = Some((comfyui, std::time::Instant::now(), m.clone()));
        m
    }).await;
    ok(json!({"other_families": m}))
}

type OtherFamilies = (PathBuf, std::time::Instant, Map<String, Value>);
static OTHER_FAMILIES: Mutex<Option<OtherFamilies>> = Mutex::new(None);

pub async fn inventory(State(app): State<Shared>) -> ApiResult {
    let (comfyui, res) = (app.paths.comfy_root.clone(), app.paths.res.clone());
    let v = blocking(move || {
        let mut groups: Vec<Value> = vec![];
        for (kind, label) in model_dirs::KINDS {
            let mut files = model_dirs::list_kind(&comfyui, kind);
            if matches!(*kind, "diffusion_models" | "loras" | "checkpoints") {
                for f in files.iter_mut() {
                    let p = Path::new(f["root"].as_str().unwrap_or("")).join(f["name"].as_str().unwrap_or(""));
                    f["family"] = json!(families::detect(&p));
                    // SDXL 再細分 Pony／Illustrious／NoobAI（看檔頭 metadata，看不出來就是 null）
                    f["sub"] = json!(families::sublabel(&p));
                }
            }
            groups.push(json!({"kind": kind, "label": label, "files": files}));
        }
        let missing = crate::setup::missing_report(&res, &comfyui.join("models"), &model_dirs::current());
        let other = other_families(&comfyui);
        json!({"groups": groups, "missing": missing, "other_families": other, "families": families::FAMILY_NAMES.iter().map(|(k, l)| json!({"id": k, "label": l})).collect::<Vec<_>>()})
    })
    .await;
    ok(v)
}

pub async fn delete(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let (Some(root), Some(name)) = (body["root"].as_str(), body["name"].as_str()) else {
        return Err(bad("請提供模型總覽中的資料夾與檔名"));
    };
    let (root, name, comfyui) = (root.to_owned(), name.to_owned(), app.paths.comfy_root.clone());
    let _g = DIRS_LOCK.lock().await;
    blocking(move || delete_model(&comfyui, &root, &name)).await?;
    ok(json!({"ok": true}))
}

fn delete_model(comfyui: &Path, root: &str, name: &str) -> Result<(), ApiError> {
    let relative = Path::new(name);
    // 總覽的檔名固定用 / 分隔；拒絕絕對路徑、跳層及 Windows 的磁碟機／替代資料流語法。
    if root.split(['/', '\\']).any(|part| part == "..")
        || name.contains(['\\', ':', '\0'])
        || name.split('/').any(|part| matches!(part, "" | "." | ".."))
        || !model_dirs::is_model_file(relative)
    {
        return Err(bad("模型檔案路徑不合法"));
    }

    // 用總覽相同的掃描結果核對根目錄及檔名，也保留同分類同名檔的優先順序。
    if !model_dirs::KINDS.iter().any(|(kind, _)| {
        model_dirs::list_kind(comfyui, kind).iter().any(|f| f["root"] == root && f["name"] == name)
    }) {
        return Err(bad("模型總覽裡找不到這個檔案，請重新整理後再試"));
    }

    let root = Path::new(root).canonicalize().map_err(model_delete_error)?;
    let path = root.join(relative);
    // 允許設定好的根目錄本身是 junction，根底下則只刪一般模型檔。
    let unsafe_path = || bad("模型檔案必須位於設定的模型資料夾底下，且路徑不能經過連結");
    if !crate::cache::safe_path(&root, &path) {
        return Err(unsafe_path());
    }
    let target = path.canonicalize().map_err(model_delete_error)?;
    if !target.starts_with(&root) || !model_dirs::is_model_file(&target) {
        return Err(unsafe_path());
    }
    if !target.metadata().map_err(model_delete_error)?.is_file() {
        return Err(bad("只能刪除一般模型檔案"));
    }
    std::fs::remove_file(&target).map_err(model_delete_error)?;
    *OTHER_FAMILIES.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

fn model_delete_error(error: std::io::Error) -> ApiError {
    use std::io::ErrorKind;
    if error.kind() == ErrorKind::ResourceBusy || (cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33))) {
        return bad("檔案正在被使用，請先關掉 ComfyUI 或等它跑完再刪");
    }
    match error.kind() {
        ErrorKind::NotFound => not_found("模型檔案已不存在，請重新整理模型總覽"),
        ErrorKind::PermissionDenied => bad("沒有權限刪除模型檔案，請確認檔案權限以及是否正在使用"),
        _ => internal(format!("無法刪除模型檔案：{error}")),
    }
}

pub async fn classify(Body(body): Body) -> ApiResult {
    let p = PathBuf::from(body["path"].as_str().unwrap_or("").trim().trim_matches('"'));
    if !p.is_file() {
        return Err(bad(format!("找不到檔案 {}", p.display())));
    }
    let (kind, fam, why) = blocking(move || model_dirs::classify_file(&p)).await;
    ok(json!({"kind": kind, "family": fam, "why": why}))
}

// ---------------------------------------------------------------- 加裝：歸位
/// 只留檔名，副檔名要是模型檔
fn model_name(raw: &str) -> Result<String, super::ApiError> {
    let n = super::basename(raw.trim());
    if n.is_empty() || n.starts_with('.') || !model_dirs::is_model_file(Path::new(&n)) {
        return Err(bad(format!("「{raw}」不是模型檔（要是 {} 其中一種）", model_dirs::EXTS.join("、"))));
    }
    Ok(n)
}

/// 要放的位置已經有同名的檔時怎麼辦（2026-12-10 全域拖放：使用者要「每次都問我」）
#[derive(Clone, Copy)]
enum OnSame<'a> {
    /// 不動任何檔，回 conflict 讓網頁問（src 留在原地等下一步）
    Ask,
    /// 舊的搬到這個待刪除資料夾，新的放進去
    Replace(&'a Path),
    /// 新的改名成「檔名_2」「檔名_3」…放進去
    Rename,
}

/// LoRA 放 loras 底下哪個子資料夾：跟 Civitai 下載的 base_subdir 同一套，H3 影片 LoRA 放 h3；Anima 和認不出來的放根目錄
fn lora_sub(src: &Path, fam: &str) -> &'static str {
    if families::is_h3(src) {
        return "h3";
    }
    match fam {
        families::QWEN21 => "qwen21",
        families::MOSS => "moss",
        families::KREA2 => "krea2",
        families::SDXL => "sdxl",
        families::SD15 => "sd15",
        _ => "",
    }
}

/// 「檔名_2.副檔名」起找第一個沒人用的名字
fn free_name(dir: &Path, name: &str) -> String {
    let p = Path::new(name);
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..).map(|i| format!("{stem}_{i}{ext}")).find(|n| !dir.join(n).exists()).unwrap_or_default()
}

/// ComfyUI 列這個檔時的名稱（子資料夾用反斜線），LoRA 備註也用它當鍵（同 civitai.rs 的 meta_name）
fn rel_name(sub: &str, name: &str) -> String {
    if sub.is_empty() {
        name.to_string()
    } else {
        format!("{}\\{name}", sub.replace('/', "\\"))
    }
}

/// _incoming 裡的檔（已經是正式檔名）放進 models\<分類>（sub＝分類底下的子資料夾，例如下載中心的 LoRA 照家族分；
/// 沒給而且是 LoRA＝照 lora_sub 分）。kind 空的＝自己猜；猜不出來就留在 _incoming 等使用者選
fn place_file(models: &Path, src: &Path, kind: Option<&str>, sub: Option<&str>, same: OnSame) -> Value {
    let name = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let (guess, fam, why) = model_dirs::classify_file(src);
    let kind = kind.filter(|k| !k.is_empty() && *k != "auto").and_then(model_dirs::canonical).or(guess);
    let fam = if kind.is_some_and(|k| k == "diffusion_models" || k == "loras") && fam == families::OTHER {
        families::detect(src)
    } else {
        fam
    };
    let Some(k) = kind else {
        return json!({"name": name, "placed": false, "need_kind": true, "why": why, "family": fam});
    };
    let sub = match sub {
        Some(s) => s.to_string(),
        None if k == "loras" => lora_sub(src, fam).to_string(),
        None => String::new(),
    };
    let dir = models.join(k).join(&sub);
    let _g = placing();
    let mut file = name.clone();
    if dir.join(&file).exists() {
        match same {
            OnSame::Ask => {
                let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                let (old, new) = (size(&dir.join(&file)), size(src));
                return json!({"name": name, "placed": false, "conflict": true, "kind": k, "label": model_dirs::kind_label(k),
                              "rel": rel_name(&sub, &name), "path": dir.join(&file).to_string_lossy(), "family": fam, "why": why,
                              "old_size": old, "new_size": new, "same_size": old == new});
            }
            OnSame::Replace(trash) => {
                let old = dir.join(&file);
                if let Err(e) = std::fs::create_dir_all(trash).and_then(|_| crate::maint::move_path(&old, &trash.join(&file))) {
                    return json!({"name": name, "placed": false, "kind": k, "error": format!("舊的 {} 搬到待刪除失敗：{e}", old.display())});
                }
            }
            OnSame::Rename => file = free_name(&dir, &name),
        }
    }
    let dst = dir.join(&file);
    let r = std::fs::create_dir_all(&dir).and_then(|_| crate::install_fs::rename(src, &dst));
    match r {
        Ok(()) => json!({"name": file, "placed": true, "kind": k, "label": model_dirs::kind_label(k), "path": dst.to_string_lossy(),
                         "rel": rel_name(&sub, &file), "family": fam, "why": why}),
        Err(e) => json!({"name": name, "placed": false, "kind": k, "error": format!("搬到 {} 失敗：{e}", dst.display())}),
    }
}

/// 下載來的檔撞名：下載清單沒有「取代／改名」可按，照舊丟掉這份（原檔在網路上）、回錯誤
fn drop_conflict(mut v: Value, src: &Path) -> Value {
    if v["conflict"] == true {
        let _ = std::fs::remove_file(src);
        v["error"] = json!(format!("{} 已經有同名的檔，這次下載的沒有放進去：要換新的就先把舊的改名或移走，再下載一次", v["path"].as_str().unwrap_or("")));
    }
    v
}

/// 拖進來的檔：請求內容就是檔案本體（不整個讀進記憶體，邊收邊寫）
pub async fn upload(State(app): State<Shared>, Query(q): Query<HashMap<String, String>>, body: axum::body::Body) -> ApiResult {
    let name = model_name(q.get("name").map(String::as_str).unwrap_or(""))?;
    let kind = q.get("kind").cloned().unwrap_or_default();
    let dir = incoming(&app);
    let d2 = dir.clone();
    let (id, stage) = blocking(move || staging(&d2)).await.map_err(|e| internal(format!("建立暫存資料夾失敗：{e}")))?;
    let part = stage.join(format!("{name}.part"));
    let mut f = match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&part).await {
        Ok(f) => f,
        Err(e) => {
            let _ = tokio::fs::remove_dir(&stage).await;
            return Err(internal(format!("建立 {} 失敗：{e}", part.display())));
        }
    };
    let mut stream = body.into_data_stream();
    let mut n: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                drop(f);
                let _ = tokio::fs::remove_dir_all(&stage).await;
                return Err(bad(format!("上傳中斷：{e}")));
            }
        };
        n += chunk.len() as u64;
        if let Err(e) = f.write_all(&chunk).await {
            drop(f);
            let _ = tokio::fs::remove_dir_all(&stage).await;
            return Err(internal(format!("寫入失敗（硬碟滿了？）：{e}")));
        }
    }
    let flushed = f.flush().await;
    drop(f);
    if let Err(e) = flushed {
        let _ = tokio::fs::remove_dir_all(&stage).await;
        return Err(internal(e));
    }
    if n == 0 {
        let _ = tokio::fs::remove_dir_all(&stage).await;
        return Err(bad("收到的檔案是空的"));
    }
    if let Err(e) = crate::install_fs::publish(&part, stage.join(&name)).await {
        let _ = tokio::fs::remove_dir_all(&stage).await;
        return Err(internal(e));
    }
    let models = models_root(&app);
    ok(learn_after(&app, blocking(move || finish_staged(&models, &dir, &id, &stage, &name, &kind)).await))
}

/// 從電腦裡的路徑複製進來（原本的檔不動）
pub async fn import_path(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let src = PathBuf::from(body["path"].as_str().unwrap_or("").trim().trim_matches('"'));
    if !src.is_file() {
        return Err(bad(format!("找不到檔案 {}", src.display())));
    }
    let name = model_name(&src.to_string_lossy())?;
    let kind = body["kind"].as_str().unwrap_or("").to_string();
    let (dir, models) = (incoming(&app), models_root(&app));
    let r = blocking(move || -> Result<Value, String> {
        let (id, stage) = staging(&dir).map_err(|e| format!("建立暫存資料夾失敗：{e}"))?;
        if let Err(e) = std::fs::copy(&src, stage.join(&name)) {
            let _ = std::fs::remove_dir_all(&stage);
            return Err(format!("複製失敗（硬碟滿了？）：{e}"));
        }
        Ok(finish_staged(&models, &dir, &id, &stage, &name, &kind))
    })
    .await
    .map_err(bad)?;
    ok(learn_after(&app, r))
}

/// _incoming 裡的檔選好分類後歸位
pub async fn place(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let name = model_name(body["name"].as_str().unwrap_or(""))?;
    let kind = body["kind"].as_str().unwrap_or("").to_string();
    if model_dirs::canonical(&kind).is_none() {
        return Err(bad("選一個分類"));
    }
    // id＝收件時同名的已經在 _incoming 等分類，這份留在自己的暫存資料夾（上傳回應會帶 id）
    let stage = match body["id"].as_str().filter(|s| !s.is_empty()) {
        Some(id) if staging_id_ok(id) => Some(incoming(&app).join(format!(".up_{id}"))),
        Some(_) => return Err(bad("id 不對")),
        None => None,
    };
    let src = stage.as_deref().unwrap_or(&incoming(&app)).join(&name);
    if !src.is_file() {
        return Err(bad(format!("找不到 {}（可能已經歸位了）", src.display())));
    }
    let models = models_root(&app);
    // same：撞名時使用者選的做法（replace＝舊的搬到 <資料>\待刪除\模型\<時間>\、rename＝新的改名）；沒給＝再回一次 conflict
    let trash = app.paths.root.join("待刪除").join("模型").join(chrono::Local::now().format("%Y%m%d_%H%M%S").to_string());
    let same = body["same"].as_str().unwrap_or("").to_string();
    let v = blocking(move || {
        let same = match same.as_str() {
            "replace" => OnSame::Replace(&trash),
            "rename" => OnSame::Rename,
            _ => OnSame::Ask,
        };
        let v = place_file(&models, &src, Some(&kind), None, same);
        if let Some(d) = stage {
            let _ = std::fs::remove_dir(d);
        }
        v
    })
    .await;
    ok(learn_after(&app, v))
}

/// 撞名時按「取消」：丟掉生圖站自己收下的那份暫存（使用者原本的檔沒動過）
pub async fn discard(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let id = body["id"].as_str().unwrap_or("");
    if !staging_id_ok(id) {
        return Err(bad("id 不對"));
    }
    let stage = incoming(&app).join(format!(".up_{id}"));
    if !stage.is_dir() {
        return ok(json!({"ok": true}));
    }
    blocking(move || std::fs::remove_dir_all(&stage)).await.map_err(internal)?;
    ok(json!({"ok": true}))
}

// ---------------------------------------------------------------- 加裝的 LoRA 自動補資料（2026-12-10 全域拖放）
/// LoRA 名稱（rel）→ 補資料的進度：looking／civitai／header／none／error（網頁 GET /api/models/learned?name= 輪詢）
static LEARNED: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());

fn learned_set(rel: &str, v: Value) {
    let mut g = LEARNED.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|(n, _)| n != rel);
    if g.len() >= 200 {
        g.remove(0);
    }
    g.push((rel.to_string(), v));
}

pub async fn learned(Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let name = q.get("name").map(String::as_str).unwrap_or("");
    let g = LEARNED.lock().unwrap_or_else(|e| e.into_inner());
    ok(g.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone()).unwrap_or(json!({"status": "unknown"})))
}

/// 放好的是 LoRA 就在背景補資料，回應加 learning:true 讓網頁知道要輪詢
fn learn_after(app: &Shared, mut v: Value) -> Value {
    if v["placed"] != true || v["kind"] != "loras" {
        return v;
    }
    let (Some(path), Some(rel)) = (v["path"].as_str().map(PathBuf::from), v["rel"].as_str().map(str::to_string)) else {
        return v;
    };
    v["learning"] = json!(true);
    learned_set(&rel, json!({"status": "looking"}));
    let app = app.clone();
    tokio::spawn(async move {
        let r = learn_lora(&app, &path, &rel).await;
        learned_set(&rel, r.unwrap_or_else(|e| json!({"status": "error", "error": e})));
    });
    v
}

/// 先拿 SHA256 問 Civitai（觸發詞、底模、版本編號；預覽圖由 LoRA 庫照版本編號自己抓），查不到再看檔頭猜觸發詞。
/// 已經有的備註（使用者寫的強度、說明）不蓋；觸發詞只在原本空的時候才填
async fn learn_lora(app: &Shared, path: &Path, rel: &str) -> Result<Value, String> {
    let p = path.to_path_buf();
    let (sha, header) = blocking(move || (crate::setup::sha256_file(&p).map_err(|e| e.to_string()), crate::agent::header_meta(&p))).await;
    let sha = sha?;
    let empty_triggers = |m: &Map<String, Value>| m.get("triggers").and_then(Value::as_array).is_none_or(Vec::is_empty);
    let found = app.civitai.version_by_hash(&sha).await;
    let mut meta = app.db.lora_meta().map_err(|e| e.to_string())?.get(rel).and_then(Value::as_object).cloned().unwrap_or_default();
    let status = match &found {
        Ok(Some(v)) => {
            let m = &v["model"];
            for (k, val) in [
                ("title", m["name"].clone()),
                ("modelId", v["modelId"].clone()),
                ("versionId", v["id"].clone()),
                ("version", v["name"].clone()),
                ("base_model", v["baseModel"].clone()),
                ("nsfw", m["nsfw"].clone()),
                ("url", json!(format!("https://civitai.com/models/{}", v["modelId"]))),
            ] {
                if !val.is_null() {
                    meta.insert(k.into(), val);
                }
            }
            if empty_triggers(&meta) {
                meta.insert("triggers".into(), v["trainedWords"].as_array().cloned().map(Value::Array).unwrap_or(json!([])));
            }
            "civitai"
        }
        _ => {
            let t = header_triggers(&header);
            if t.is_empty() || !empty_triggers(&meta) {
                "none"
            } else {
                meta.insert("triggers".into(), json!(t));
                "header"
            }
        }
    };
    if status != "none" {
        meta.entry("strength").or_insert(json!(0.8));
        app.db.set_lora_meta(rel, &Value::Object(meta.clone())).map_err(|e| e.to_string())?;
    }
    let mut out = json!({"status": status, "triggers": meta.get("triggers").cloned().unwrap_or(json!([])),
                         "title": meta.get("title").cloned().unwrap_or(Value::Null), "url": meta.get("url").cloned().unwrap_or(Value::Null)});
    if let Err(e) = found {
        // 連不上 C 站不算失敗（檔案已經放好了），只是講一聲
        out["civitai_error"] = json!(e);
    }
    Ok(out)
}

/// 檔頭猜觸發詞：modelspec.trigger_phrase／trigger_word(s)；都沒有就看 kohya 的訓練資料夾名「次數_觸發詞」，
/// 而且那個詞真的出現在該資料夾的標註裡才算（資料夾名常常只是隨便取的）
fn header_triggers(meta: &Map<String, Value>) -> Vec<String> {
    let text = |k: &str| meta.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && *s != "None" && *s != "null");
    for k in ["modelspec.trigger_phrase", "trigger_word", "trigger_words"] {
        if let Some(t) = text(k) {
            return t.split(',').map(str::trim).filter(|s| !s.is_empty()).take(5).map(str::to_string).collect();
        }
    }
    let Some(freq) = text("ss_tag_frequency").and_then(|s| serde_json::from_str::<Value>(s).ok()) else {
        return vec![];
    };
    let mut out: Vec<String> = vec![];
    for (dir, tags) in freq.as_object().into_iter().flatten() {
        let Some((n, word)) = dir.split_once('_') else { continue };
        if !n.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        // 「10_examplechr 1girl」這種「觸發詞 類別」的寫法：整串找不到就試第一個詞
        let word = word.trim();
        let first = word.split_whitespace().next().unwrap_or("");
        let hit = [word, first].into_iter().find(|w| !w.is_empty() && tags.get(*w).is_some());
        if let Some(w) = hit.filter(|w| !out.iter().any(|x| x == w)) {
            out.push(w.to_string());
        }
    }
    out
}

// ---------------------------------------------------------------- 貼網址下載
static DLS: Mutex<Vec<Map<String, Value>>> = Mutex::new(Vec::new());
/// 網址的短記號 → 正在下載它的 id：同一個網址不要同時開兩個下載（兩個一起寫同一個 .part 會壞掉）
static RUNNING: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

fn dl_set(id: u64, f: impl FnOnce(&mut Map<String, Value>)) {
    let mut g = DLS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = g.iter_mut().find(|d| d["id"] == id) {
        f(d)
    }
}

/// 下載 id → 取消旗標（dl::Job.cancel）
static STOPS: Mutex<Vec<(u64, Arc<AtomicBool>)>> = Mutex::new(Vec::new());
/// 下載 id → 重新下載要的參數（下載清單的「重試」）
static RETRY: Mutex<Vec<(u64, Retry)>> = Mutex::new(Vec::new());

#[derive(Clone)]
enum Retry {
    /// 貼網址下載
    Url { url: String, kind: String },
    /// 下載中心（C 站主模型／VAE、魔塔）
    Known { k: Known, done: Option<OnPlaced>, mismatch: Option<&'static str> },
    /// 位置、大小已知的檔（讀圖用的 mmproj 之類）
    To { url: String, dest: PathBuf, size: u64, sha256: Option<String> },
}

fn stop_flag(id: u64) -> Arc<AtomicBool> {
    let mut g = STOPS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, f)) = g.iter().find(|(i, _)| *i == id) {
        return f.clone();
    }
    let f = Arc::new(AtomicBool::new(false));
    g.push((id, f.clone()));
    f
}

fn remember_retry(id: u64, r: Retry) {
    let mut g = RETRY.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|(i, _)| *i != id);
    g.push((id, r));
}

/// 下載沒成功：使用者按了取消＝狀態 cancelled，下載到一半的 .part 一起刪掉；其他失敗＝error（.part 留著，重試接著下載）
fn dl_fail(id: u64, e: String) {
    let cancelled = stop_flag(id).load(Ordering::SeqCst);
    dl_set(id, |d| {
        d.remove("note");
        if cancelled {
            if let Some(p) = d.get("_part").and_then(Value::as_str) {
                let _ = std::fs::remove_file(p);
            }
            d.insert("status".into(), json!("cancelled"));
            d.insert("error".into(), json!("已取消"));
        } else {
            d.insert("status".into(), json!("error"));
            d.insert("error".into(), json!(e));
        }
    });
}

/// 取消下載中的那一筆；不是下載中的回 false
pub(super) fn cancel_download(id: u64) -> bool {
    let running = DLS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|d| d["id"] == id && d["status"] == "run");
    if running {
        stop_flag(id).store(true, Ordering::SeqCst);
    }
    running
}

/// 失敗、取消的那一筆重新下載（.part 還在就接著下載），回傳新的 id；沒有可重試的參數回 None
pub(super) fn retry_download(app: &Shared, id: u64) -> Option<u64> {
    let r = RETRY.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == id).map(|(_, r)| r.clone())?;
    if DLS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|d| d["id"] == id && d["status"] == "run") {
        return Some(id);
    }
    // 舊的那筆從清單拿掉（新的一筆會接在最後）
    DLS.lock().unwrap_or_else(|e| e.into_inner()).retain(|d| d["id"] != id);
    RETRY.lock().unwrap_or_else(|e| e.into_inner()).retain(|(i, _)| *i != id);
    Some(match r {
        Retry::Url { url, kind } => start_url_download(app, url, kind),
        Retry::Known { k, done, mismatch } => start_known_download(app, k, done, mismatch),
        Retry::To { url, dest, size, sha256 } => download_to(url, dest, size, sha256),
    })
}

/// 從清單拿掉已經結束（完成、失敗、取消）的那幾筆
pub(super) fn clear_finished_downloads() {
    let mut g = DLS.lock().unwrap_or_else(|e| e.into_inner());
    let gone: Vec<u64> = g.iter().filter(|d| d["status"] != "run").filter_map(|d| d["id"].as_u64()).collect();
    g.retain(|d| d["status"] == "run");
    drop(g);
    RETRY.lock().unwrap_or_else(|e| e.into_inner()).retain(|(i, _)| !gone.contains(i));
    STOPS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(i, _)| !gone.contains(i));
}

/// 網頁上的網址 → 真的下載網址。Hugging Face 的 /blob/ 換 /resolve/；Civitai 模型頁換成下載 API
pub fn download_url(raw: &str) -> Result<String, String> {
    let u = reqwest::Url::parse(raw.trim()).map_err(|_| "網址看不懂：要是 https:// 開頭的完整網址".to_string())?;
    if !matches!(u.scheme(), "https" | "http") {
        return Err("只能下載 http／https 網址".into());
    }
    let host = u.host_str().unwrap_or("").to_lowercase();
    if host.ends_with("huggingface.co") {
        return Ok(u.as_str().replacen("/blob/", "/resolve/", 1));
    }
    if host.ends_with("civitai.com") && u.path().starts_with("/models/") {
        let version = u.query_pairs().find(|(k, _)| k == "modelVersionId").map(|(_, v)| v.to_string());
        return match version {
            Some(v) if v.chars().all(|c| c.is_ascii_digit()) => Ok(format!("https://civitai.com/api/download/models/{v}")),
            _ => Err("Civitai 的網址要選好版本：在模型頁點一下想要的版本，網址會多出 ?modelVersionId=…，再貼一次".into()),
        };
    }
    Ok(u.to_string())
}

/// %E4%B8%AD → 中（網址、Content-Disposition 裡的檔名）
fn pct_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).ok()?, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// Content-Disposition 的 filename*=UTF-8''… 或 filename="…"
fn disposition_name(v: &str) -> Option<String> {
    if let Some(i) = v.find("filename*=") {
        let s = v[i + 10..].split(';').next()?.trim();
        let s = s.split("''").last()?;
        return pct_decode(s.trim_matches('"'));
    }
    let i = v.find("filename=")?;
    Some(v[i + 9..].split(';').next()?.trim().trim_matches('"').to_string())
}

/// 在下載清單（/api/models/downloads）登記一筆：回傳（id, 是不是同一個網址已經在下載）
fn dl_begin(url: &str) -> (u64, bool) {
    dl_begin_tagged(url, dl::tag(url))
}

fn dl_begin_tagged(url: &str, tag: String) -> (u64, bool) {
    let mut g = DLS.lock().unwrap_or_else(|e| e.into_inner());
    let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    // 這個網址正在下載：回傳那一個的 id（status 不是 run 的留著也沒關係，會被換掉）
    if let Some(&(_, old)) = running.iter().find(|(t, _)| *t == tag) {
        if g.iter().any(|d| d["id"] == old && d["status"] == "run") {
            return (old, true);
        }
    }
    // 編號一路往上數、不重用：清除或重試把舊紀錄拿掉之後，網頁手上的舊編號不會對到新的下載
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::SeqCst).max(g.iter().filter_map(|d| d["id"].as_u64()).max().unwrap_or(0) + 1);
    running.retain(|(t, _)| *t != tag);
    running.push((tag, id));
    STOPS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(i, _)| *i != id);
    // 網址只留給人看的部分（不會有金鑰：Civitai 金鑰放在標頭）
    let shown = reqwest::Url::parse(url).map(|u| format!("{}{}", u.host_str().unwrap_or(""), u.path())).unwrap_or_default();
    let mut m = Map::new();
    m.insert("id".into(), json!(id));
    m.insert("source".into(), json!("models"));
    m.insert("started".into(), json!(crate::py::now()));
    m.insert("url".into(), json!(shown));
    m.insert("status".into(), json!("run"));
    m.insert("done".into(), json!(0));
    m.insert("total".into(), json!(null));
    g.push(m);
    (id, false)
}

/// 下載一個位置、大小（和 SHA256）都已經知道的檔（例如讀圖用的 mmproj）。先存成「檔名.verify」，核對過才改成正式檔名，
/// 核對不過就丟掉（是這次自己下載的暫存檔）。進度在 /api/models/downloads；回傳 id
pub(crate) fn download_to(url: String, dest: PathBuf, size: u64, sha256: Option<String>) -> u64 {
    let (id, already) = dl_begin(&url);
    if already {
        return id;
    }
    remember_retry(id, Retry::To { url: url.clone(), dest: dest.clone(), size, sha256: sha256.clone() });
    let name = dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    dl_set(id, |d| {
        d.insert("name".into(), json!(name));
        d.insert("total".into(), json!(size));
    });
    tokio::spawn(async move {
        match fetch_to(id, &url, &dest, size, sha256.as_deref()).await {
            Ok(()) => dl_set(id, |d| {
                d.remove("note"); // 「核對中」只在下載中顯示
                d.insert("status".into(), json!("done"));
                d.insert("result".into(), json!({"placed": true, "path": dest.to_string_lossy(), "name": name}));
            }),
            Err(e) => dl_fail(id, e),
        }
    });
    id
}

/// 跟 download_to 一樣（進下載清單、續傳、核對），但等下載結束才回來：Tela 引擎更新下載完要接著解開換上
pub(crate) async fn download_wait(url: String, dest: PathBuf, size: u64, sha256: Option<String>) -> Result<(), String> {
    let id = download_to(url, dest, size, sha256);
    loop {
        let st = DLS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|d| d["id"] == id)
            .map(|d| {
                let get = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                (get("status"), get("error"))
            });
        match st {
            Some((s, _)) if s == "done" => return Ok(()),
            Some((s, e)) if s != "run" => return Err(if e.is_empty() { "下載失敗".into() } else { e }),
            None => return Err("下載紀錄不見了（清單被清掉了？）".into()),
            _ => tokio::time::sleep(std::time::Duration::from_millis(800)).await,
        }
    }
}

/// 測試用：download_to 那幾筆的進度（已下載, 總大小, 全部結束了沒, 失敗的原因）。
/// 2026-12-12 以前升級自動補下載 9B 也用它，9B 退場後只剩測試在用
#[cfg(test)]
pub(crate) fn progress_of(ids: &[u64]) -> (u64, u64, bool, Vec<String>) {
    let g = DLS.lock().unwrap_or_else(|e| e.into_inner());
    let (mut done, mut total, mut over, mut fails) = (0, 0, true, vec![]);
    for id in ids {
        let Some(d) = g.iter().find(|d| d["id"] == *id) else {
            fails.push("下載紀錄不見了".to_string());
            continue;
        };
        let size = d["total"].as_u64().unwrap_or(0);
        total += size;
        match d["status"].as_str().unwrap_or("") {
            "done" => done += size,
            "error" => {
                done += d["done"].as_u64().unwrap_or(0);
                fails.push(d["error"].as_str().unwrap_or("下載失敗").to_string());
            }
            _ => {
                done += d["done"].as_u64().unwrap_or(0);
                over = false;
            }
        }
    }
    (done, total, over, fails)
}

async fn fetch_to(id: u64, url: &str, dest: &Path, size: u64, sha256: Option<&str>) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .proxy(crate::net::proxy())
        .user_agent("Mozilla/5.0 (anima-app models)")
        .connect_timeout(std::time::Duration::from_secs(20))
        .read_timeout(std::time::Duration::from_secs(90))
        .build()
        .map_err(|e| e.to_string())?;
    let tmp = PathBuf::from(format!("{}.verify", dest.display()));
    let stop = stop_flag(id);
    dl_set(id, |d| {
        d.insert("_part".into(), json!(dl::part_path(&tmp, None).to_string_lossy()));
    });
    let job = dl::Job { size: Some(size), cancel: Some(&stop), ..dl::Job::new(&client, url) };
    struct Listed<'a>(u64,&'a reqwest::Client);
    impl crate::setup::setup_sources::Reporter for Listed<'_>{
        fn client(&self)->&reqwest::Client{self.1}
        fn edit(&self,_:&str,f:&mut dyn FnMut(&mut Map<String,Value>)){dl_set(self.0,f)}
    }
    let reporter=Listed(id,&client);
    let listed=sha256.filter(|h|h.len()==64 && h.bytes().all(|b|b.is_ascii_hexdigit())).map(|h|(&reporter as &dyn crate::setup::setup_sources::Reporter,h));
    // 分段修復失敗保留的完整 .verify，重試時直接驗證，不重新下載整片。
    if !sha256.is_some_and(crate::setup::repair::indexed)
        || !tokio::fs::symlink_metadata(&tmp).await.is_ok_and(|m| m.is_file() && m.len() == size) {
    dl::fetch_inner(&job, dl::Dest::Path(tmp.clone()), &mut |done, total| {
        dl_set(id, |d| {
            d.insert("done".into(), json!(done));
            if total.is_some() {
                d.insert("total".into(), json!(total));
            }
        });
    },listed)
    .await?;
    }
    dl_set(id,|d|{
        for key in ["sources","source_note","switch_to","rate"]{d.remove(key);}
    });
    if let Some(want) = sha256 {
        dl_set(id, |d| {
            d.insert("note".into(), json!("核對檔案內容中…"));
        });
        let got = crate::setup::repair::verify(&tmp, want, &client, &crate::net::candidates(url), &stop, |msg| {
            dl_set(id, |d| { d.insert("note".into(), json!(msg)); });
        }).await?;
        if !got.eq_ignore_ascii_case(want) {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err("下載完了，但內容跟來源公布的檔案核對不上（SHA256 不同），可能是下載途中壞掉：已經丟掉，再按一次會重新下載".into());
        }
    }
    if dest.try_exists().map_err(|e|e.to_string())? {
        return Err("已出現同名檔案，請重新檢查，原檔未變更".into());
    }
    crate::install_fs::publish(&tmp, dest).await.map_err(|e| format!("改名成 {} 失敗：{e}", dest.display()))
}

pub async fn download(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let url = download_url(body["url"].as_str().unwrap_or("")).map_err(bad)?;
    let kind = body["kind"].as_str().unwrap_or("").to_string();
    ok(json!({"ok": true, "id": start_url_download(&app, url, kind)}))
}

/// 貼網址下載不經下載中心。只從已知下載路徑擷取公開代號，不存 query 或把其他站的檔案送去查詢。
fn pasted_lora_origin(raw: &str) -> Option<(&'static str, Value)> {
    let u = reqwest::Url::parse(raw).ok()?;
    let path = u.path().trim_end_matches('/');
    match u.host_str()? {
        "civitai.com" | "www.civitai.com" => {
            let id = path.strip_prefix("/api/download/models/")?.parse::<i64>().ok()?;
            (id > 0).then(|| ("civitai", json!(id)))
        }
        "modelscope.cn" | "www.modelscope.cn" => {
            let (id, _) = path.strip_prefix("/models/")?.split_once("/resolve/")?;
            crate::modelhub::ms_id_ok(id).then(|| ("modelscope", json!(id)))
        }
        _ => None,
    }
}

/// 貼網址下載的本體（重試也走這裡）：回傳下載清單的 id
fn start_url_download(app: &Shared, url: String, kind: String) -> u64 {
    let (id, already) = dl_begin(&url);
    if already {
        return id;
    }
    remember_retry(id, Retry::Url { url: url.clone(), kind: kind.clone() });
    let key = settings::civitai_key(&settings::load(&app.paths.settings));
    let (dir, models) = (incoming(app), models_root(app));
    let db = app.db.clone();
    tokio::spawn(async move {
        // 以前失敗留下的 .part 留著等續傳，不自動刪（規則：不刪使用者硬碟上的檔；dl::sweep 留著備用）
        let r = fetch(id, &url, &key, &dir).await;
        match r {
            Ok(path) => {
                let res = blocking(move || drop_conflict(place_file(&models, &path, Some(&kind), None, OnSame::Ask), &path)).await;
                if res["placed"] == true && res["kind"] == "loras" {
                    if let (Some(rel), Some((site, key))) = (res["rel"].as_str(), pasted_lora_origin(&url)) {
                        let _ = db.update_lora_meta(rel, |m| {
                            m.insert("source".into(), json!(site));
                            m.remove("cover_urls");
                            if site=="civitai" {
                                m.insert("versionId".into(), key);
                            } else {
                                m.remove("versionId");
                                m.insert("modelId".into(), key);
                            }
                        });
                    }
                }
                dl_set(id, |d| {
                    d.insert("status".into(), json!(if res["placed"] == true { "done" } else if res["need_kind"] == true { "need_kind" } else { "error" }));
                    if let Some(e) = res.get("error") {
                        d.insert("error".into(), e.clone());
                    }
                    d.insert("result".into(), res);
                });
            }
            Err(e) => dl_fail(id, e),
        }
    });
    id
}

/// 下載到 dir 裡（先寫 檔名.記號.part，下載完才改名）。斷線會自動接著下載，用法和重試規則見 dl.rs；
/// 就算最後還是失敗，已經下載的部分也留著，再貼一次同一個網址會接著下載
async fn fetch(id: u64, url: &str, civitai_key: &str, dir: &Path) -> Result<PathBuf, String> {
    let client = reqwest::Client::builder()
        .proxy(crate::net::proxy())
        .user_agent("Mozilla/5.0 (anima-app models)")
        .connect_timeout(std::time::Duration::from_secs(20))
        .read_timeout(std::time::Duration::from_secs(90))
        .build()
        .map_err(|e| e.to_string())?;
    let tag = dl::tag(url);
    let stop = stop_flag(id);
    let job = dl::Job {
        // Civitai 的金鑰放在標頭（dl 只會送給 civitai.com），不在網址裡
        bearer: Some(civitai_key).filter(|k| !k.is_empty() && url.contains("civitai.com")),
        tag: Some(&tag),
        cancel: Some(&stop),
        ..dl::Job::new(&client, url)
    };
    // 檔名要看伺服器的回應（Content-Disposition、轉址後網址的最後一段）才知道
    let pick = dl::Dest::Pick(Box::new(|h: &dl::Head| {
        let name = h
            .disposition
            .as_deref()
            .and_then(disposition_name)
            .or_else(|| h.last_segment.as_deref().and_then(pct_decode))
            .unwrap_or_default();
        let name = super::basename(&name);
        if name.is_empty() || !model_dirs::is_model_file(Path::new(&name)) {
            return Err(format!("下載的檔名「{name}」不是模型檔（要是 {} 其中一種）", model_dirs::EXTS.join("、")));
        }
        dl_set(id, |d| {
            d.insert("name".into(), json!(name));
            d.insert("total".into(), json!(h.total));
            d.insert("_part".into(), json!(dl::part_path(&dir.join(&name), Some(&tag)).to_string_lossy()));
        });
        Ok(dir.join(&name))
    }));
    dl::fetch(&job, pick, &mut |done, total| {
        dl_set(id, |d| {
            d.insert("done".into(), json!(done));
            if total.is_some() {
                d.insert("total".into(), json!(total));
            }
        });
    })
    .await
}

/// 下載中心（api_hub）要下載的一個檔：網址、檔名、大小、SHA256 都是來源（C 站、魔塔）的清單給的
#[derive(Clone)]
pub(crate) struct Known {
    pub url: String,
    pub name: String,
    /// 確切大小（魔塔的清單是確切的；C 站的 sizeKB 只是約數，給 None）
    pub size: Option<u64>,
    pub sha256: Option<String>,
    /// 放哪一類（loras、vae…）；None＝看檔頭自己猜（主模型：UNET 還是整包 checkpoint）
    pub kind: Option<String>,
    /// 分類底下的子資料夾（LoRA 照家族分：qwen21、moss…）
    pub sub: Option<String>,
    /// C 站金鑰（只會送給 civitai.com）
    pub bearer: Option<String>,
    /// 魔塔登入的 Cookie（只會送給 modelscope.cn）
    pub cookie: Option<String>,
}

/// 魔搭 LoRA 歸位後才寫入的來源資料。跟著下載參數重試，不保留整個 App。
type OnPlaced = Map<String, Value>;

async fn save_ms_lora(db: &crate::db::Db, dir: &Path, rel: &str, info: OnPlaced) {
    use crate::lora_cover::media;
    let urls = media::ms_urls(info["modelId"].as_str().unwrap_or(""), &info["cover_urls"]);
    let saved = media::fetch(dir, rel, &media::ms_sources(&urls), &media::Down::default(), None).await;
    let _ = db.update_lora_meta(rel, |meta| {
        meta.remove("versionId");
        meta.extend(info);
        meta.entry("strength").or_insert(json!(0.8));
        if let Some(saved) = saved { saved.apply(meta); }
    });
}

/// 下載中心的下載：先存 _incoming（.part 續傳），有 SHA256 就核對（不合就丟掉這次自己下載的暫存檔），再歸位（place_file）。
/// 歸位成功後照 done 寫入 LoRA 的來源、觸發詞和預覽。進度跟貼網址下載一樣在 /api/models/downloads；回傳 id
pub(crate) fn download_known(app: &Shared, k: Known, done: Option<OnPlaced>) -> u64 {
    start_known_download(app, k, done, None)
}

pub(super) fn start_known_download(app: &Shared, k: Known, done: Option<OnPlaced>, mismatch: Option<&'static str>) -> u64 {
    // 同網址的普通下載不保證核對。獨立登記與暫存，避免共用未驗證的 id 或互刪檔案。
    let (dir, (id, already)) = if mismatch.is_some() {
        let tag = format!("verified-{}", dl::tag(&k.url));
        (incoming(app).join(&tag), dl_begin_tagged(&k.url, tag))
    } else {
        (incoming(app), dl_begin(&k.url))
    };
    if already {
        return id;
    }
    remember_retry(id, Retry::Known { k: k.clone(), done: done.clone(), mismatch });
    let name = super::basename(&k.name);
    dl_set(id, |d| {
        d.insert("name".into(), json!(name));
        d.insert("total".into(), json!(k.size));
    });
    let models = models_root(app);
    let (db, previews) = (app.db.clone(), app.paths.previews.clone());
    tokio::spawn(async move {
        let r = fetch_known(id, &k, &dir.join(&name), mismatch).await;
        match r {
            Ok(path) => {
                let (kind, sub) = (k.kind.clone(), k.sub.clone());
                let res = blocking(move || drop_conflict(place_file(&models, &path, kind.as_deref(), sub.as_deref(), OnSame::Ask), &path)).await;
                if res["placed"] == true && res["kind"] == "loras" {
                    if let (Some(info), Some(rel)) = (done, res["rel"].as_str()) {
                        save_ms_lora(&db, &previews, rel, info).await;
                    }
                }
                dl_set(id, |d| {
                    d.remove("note");
                    d.insert("status".into(), json!(if res["placed"] == true { "done" } else if res["need_kind"] == true { "need_kind" } else { "error" }));
                    if let Some(e) = res.get("error") {
                        d.insert("error".into(), e.clone());
                    }
                    d.insert("result".into(), res);
                });
            }
            Err(e) => dl_fail(id, e),
        }
    });
    id
}

async fn fetch_known(id: u64, k: &Known, dest: &Path, mismatch: Option<&str>) -> Result<PathBuf, String> {
    if super::basename(&k.name).is_empty() || !model_dirs::is_model_file(dest) {
        return Err(format!("「{}」不是模型檔（要是 {} 其中一種）", k.name, model_dirs::EXTS.join("、")));
    }
    let client = reqwest::Client::builder()
        .proxy(crate::net::proxy())
        .user_agent("Mozilla/5.0 (anima-app models)")
        .connect_timeout(std::time::Duration::from_secs(20))
        .read_timeout(std::time::Duration::from_secs(90))
        .build()
        .map_err(|e| e.to_string())?;
    let tag = dl::tag(&k.url);
    let stop = stop_flag(id);
    dl_set(id, |d| {
        d.insert("_part".into(), json!(dl::part_path(dest, Some(&tag)).to_string_lossy()));
    });
    let job = dl::Job {
        cancel: Some(&stop),
        bearer: k.bearer.as_deref(),
        cookie: k.cookie.as_deref(),
        // 自訂核對會在傳輸完成後驗大小，讓錯檔走同一條清除與錯誤回報流程。
        size: if mismatch.is_some() { None } else { k.size },
        tag: Some(&tag),
        ..dl::Job::new(&client, &k.url)
    };
    dl::fetch(&job, dl::Dest::Path(dest.to_path_buf()), &mut |done, total| {
        dl_set(id, |d| {
            d.insert("done".into(), json!(done));
            if total.is_some() {
                d.insert("total".into(), json!(total));
            }
        });
    })
    .await?;
    if let Some(want) = k.sha256.as_deref().filter(|s| !s.is_empty()) {
        dl_set(id, |d| {
            d.insert("note".into(), json!("核對檔案內容中…"));
        });
        let path = dest.to_owned();
        let size = mismatch.and(k.size);
        let want = want.to_owned();
        let matches = blocking(move || -> std::io::Result<bool> {
            if let Some(size) = size {
                if path.metadata()?.len() != size {
                    return Ok(false);
                }
            }
            Ok(crate::setup::sha256_file(&path)?.eq_ignore_ascii_case(&want))
        }).await.map_err(|e| e.to_string())?;
        if !matches {
            let _ = tokio::fs::remove_file(dest).await;
            return Err(mismatch.unwrap_or("下載完了，但內容跟來源公布的檔案核對不上（SHA256 不同），可能是下載途中壞掉：已經丟掉，再按一次會重新下載").into());
        }
    }
    Ok(dest.to_path_buf())
}

pub async fn switch_source(Body(b):Body)->ApiResult{
    let (Some(id),Some(host))=(b["id"].as_u64(),b["host"].as_str()) else{return Err(bad("請指定下載項目和來源"))};
    let mut accepted=false;
    dl_set(id,|d|{
        if d["status"]=="run" && d.get("sources").and_then(Value::as_array).is_some_and(|a|a.iter().any(|x|x==host)){
            d.insert("switch_to".into(),json!(host));
            accepted=true;
        }
    });
    if !accepted {return Err(bad("這個下載目前無法切換到指定來源"))}
    ok(json!({"ok":true}))
}

pub async fn downloads() -> ApiResult {
    let g = DLS.lock().unwrap_or_else(|e| e.into_inner());
    let list: Vec<Map<String, Value>> = g
        .iter()
        .rev()
        .take(30)
        .map(|d| d.iter().filter(|(k, _)| !k.starts_with('_')).map(|(k, v)| (k.clone(), v.clone())).collect())
        .collect();
    ok(json!({"downloads": list}))
}

pub(super) fn any_downloading() -> bool {
    DLS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|d| d["status"] == "run")
}

// ---------------------------------------------------------------- 重開 ComfyUI
pub async fn restart_comfy(State(app): State<Shared>) -> ApiResult {
    let Some(f) = app.restart_comfy.get() else {
        return Err(bad("這個 ComfyUI 不是生圖站開的：請自己把 ComfyUI 關掉再開一次，新的模型資料夾才會生效"));
    };
    f().map_err(bad)?;
    crate::setup::set_updated(vec![]); // 開站換新的元件，重開後就生效了
    ok(json!({"ok": true}))
}

/// 生成頁缺 MOSS 加速／編輯 LoRA 時一鍵下載：{rel: "loras/moss/xxx.safetensors"}，只認安裝清單裡的檔（setup::listed_file）。
/// 已經有＝{ok, have: true}；不然開始下載，回 {ok, id, name, size}（進度看 /api/models/downloads）
pub async fn fetch_listed(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    if let Some(id) = body["check_pack"].as_str() {
        let (res, models, data, id) = (app.paths.res.clone(), models_root(&app), app.paths.data.clone(), id.to_owned());
        return ok(blocking(move || crate::setup::feature_missing(&res,&models,&data,&id)).await.ok_or_else(|| bad("找不到這一包"))?);
    }
    let rel = body["rel"].as_str().unwrap_or_default();
    let (size, url, sha) = crate::setup::listed_file(&app.paths.res, rel).ok_or_else(|| bad(format!("安裝清單裡沒有 {rel}")))?;
    let expected=sha.as_deref().ok_or_else(||bad("清單缺少 SHA-256，請更新後重試"))?;
    let dest = models_root(&app).join(rel);
    if dest.is_file() {
        if std::fs::metadata(&dest).map_or(true, |m| m.len() != size) {
            return Err(bad(format!("{rel} 已存在但大小不同，請到安裝與修復檢查，原檔未變更")));
        }
        if body["check"]==true {
            if !crate::setup::integrity::candidate(&dest,size,Some(expected)) {
                return Err(bad("檔案內容不同，請到安裝與修復檢查，原檔未變更"));
            }
        } else {
            crate::setup::integrity::check(&dest,expected,&Default::default(),false).await.map_err(bad)?;
        }
        return ok(json!({"ok": true, "have": true}));
    }
    // LoRA 在別的資料夾已經有同一顆（大小＋SHA256）：不下載，回它在 ComfyUI 的名稱（lora）讓生成頁直接用
    let (res, models, extra, roots) = (app.paths.res.clone(), models_root(&app), crate::model_dirs::load(&app.paths.data), app.paths.lora_roots());
    let rel2 = rel.to_string();
    let found = blocking(move || {
        let f = crate::setup::lora_elsewhere(&res, &models, &extra, &rel2)?;
        roots.iter().find_map(|r| f.strip_prefix(r).ok()).map(|p| p.to_string_lossy().replace('/', "\\"))
    })
    .await;
    if let Some(lora) = found {
        return ok(json!({"ok": true, "have": true, "lora": lora}));
    }
    // check：只問有沒有、不下載（生成頁 MOSS 4B 文字編碼器，不在 LoRA 清單裡看不到）
    if body["check"].as_bool() == Some(true) {
        return ok(json!({"ok": true, "have": false}));
    }
    let name = dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let id = download_to(url, dest, size, sha);
    ok(json!({"ok": true, "id": id, "name": name, "size": size}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同名模型同時收件：各自的暫存資料夾、各自的檔；歸位不覆寫，第二份等分類時帶 id 找得到
    #[test]
    fn same_name_uploads_do_not_clobber() {
        let base = std::env::temp_dir().join(format!("anima_models_stage_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (models, inc) = (base.join("models"), base.join("models").join("_incoming"));
        let (id1, s1) = staging(&inc).unwrap();
        let (id2, s2) = staging(&inc).unwrap();
        assert_ne!(s1, s2);
        assert!(staging_id_ok(&id1) && staging_id_ok(&id2) && !staging_id_ok("../x"));
        // 猜不出分類的檔（不是模型格式的內容）：第一份搬到 _incoming/<名字>，第二份留在自己的暫存資料夾、回 id
        std::fs::write(s1.join("same.safetensors"), b"first").unwrap();
        std::fs::write(s2.join("same.safetensors"), b"second").unwrap();
        let a = finish_staged(&models, &inc, &id1, &s1, "same.safetensors", "");
        let b = finish_staged(&models, &inc, &id2, &s2, "same.safetensors", "");
        assert_eq!(a["need_kind"], true, "{a}");
        {
            assert!(a.get("id").is_none());
            assert_eq!(std::fs::read(inc.join("same.safetensors")).unwrap(), b"first");
            assert_eq!(b["id"], json!(id2));
            assert_eq!(std::fs::read(s2.join("same.safetensors")).unwrap(), b"second");
            // 指定分類歸位：第一份放進去；第二份同名，不覆寫、回 conflict，第二份留在原地等使用者選
            let p1 = place_file(&models, &inc.join("same.safetensors"), Some("loras"), None, OnSame::Ask);
            assert_eq!(p1["placed"], true);
            let p2 = place_file(&models, &s2.join("same.safetensors"), Some("loras"), None, OnSame::Ask);
            assert_eq!(p2["placed"], false);
            assert_eq!(p2["conflict"], true);
            assert_eq!(p2["same_size"], false);
            assert!(s2.join("same.safetensors").is_file());
            assert_eq!(std::fs::read(models.join("loras").join("same.safetensors")).unwrap(), b"first");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 撞名三種選擇：改名放進去、舊的搬待刪除再放、下載來的照舊丟掉
    #[test]
    fn same_name_rename_replace_and_download_drop() {
        let base = std::env::temp_dir().join(format!("anima_models_same_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (models, inc, trash) = (base.join("models"), base.join("in"), base.join("trash"));
        let lora = models.join("loras");
        std::fs::create_dir_all(&lora).unwrap();
        std::fs::create_dir_all(&inc).unwrap();
        std::fs::write(lora.join("x.safetensors"), b"old").unwrap();
        std::fs::write(lora.join("x_2.safetensors"), b"old2").unwrap();
        // 改名：_2 被佔了 → _3
        std::fs::write(inc.join("x.safetensors"), b"new").unwrap();
        let r = place_file(&models, &inc.join("x.safetensors"), Some("loras"), Some(""), OnSame::Rename);
        assert_eq!(r["placed"], true, "{r}");
        assert_eq!(r["name"], "x_3.safetensors");
        assert_eq!(r["rel"], "x_3.safetensors");
        assert_eq!(std::fs::read(lora.join("x.safetensors")).unwrap(), b"old");
        // 取代：舊的進待刪除，不是真的刪
        std::fs::write(inc.join("x.safetensors"), b"newer").unwrap();
        let r = place_file(&models, &inc.join("x.safetensors"), Some("loras"), Some(""), OnSame::Replace(&trash));
        assert_eq!(r["placed"], true, "{r}");
        assert_eq!(std::fs::read(lora.join("x.safetensors")).unwrap(), b"newer");
        assert_eq!(std::fs::read(trash.join("x.safetensors")).unwrap(), b"old");
        // 下載來的撞名：丟掉這份、回錯誤
        std::fs::write(inc.join("x.safetensors"), b"dl").unwrap();
        let r = drop_conflict(place_file(&models, &inc.join("x.safetensors"), Some("loras"), Some(""), OnSame::Ask), &inc.join("x.safetensors"));
        assert!(r["error"].as_str().is_some_and(|e| e.contains("同名")), "{r}");
        assert!(!inc.join("x.safetensors").exists());
        // 子資料夾的名稱用反斜線（ComfyUI 在 Windows 列出來的樣子）
        assert_eq!(rel_name("qwen21", "a.safetensors"), "qwen21\\a.safetensors");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 檔頭猜觸發詞：寫明的優先；kohya 資料夾名要真的出現在標註裡才算
    #[test]
    fn header_trigger_guess() {
        let m = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<Map<String, Value>>();
        assert_eq!(header_triggers(&m(&[("modelspec.trigger_phrase", "abc style, xyz")])), vec!["abc style", "xyz"]);
        let freq = r#"{"10_examplechr 1girl": {"examplechr": 30, "1girl": 30}, "5_misc": {"1girl": 3}}"#;
        assert_eq!(header_triggers(&m(&[("ss_tag_frequency", freq)])), vec!["examplechr"]);
        assert!(header_triggers(&m(&[("ss_tag_frequency", r#"{"img": {"1girl": 9}}"#)])).is_empty());
        assert!(header_triggers(&m(&[("modelspec.trigger_phrase", "None")])).is_empty());
    }

    #[test]
    fn pasted_lora_origin_drops_query_and_checks_host() {
        assert_eq!(pasted_lora_origin("https://civitai.com/api/download/models/123?token=fake"), Some(("civitai", json!(123))));
        assert_eq!(pasted_lora_origin("https://modelscope.cn/models/a/b/resolve/master/x.safetensors"), Some(("modelscope", json!("a/b"))));
        assert_eq!(pasted_lora_origin("https://othercivitai.com/api/download/models/123"), None);
        assert_eq!(pasted_lora_origin("https://modelscope.cn/models/a/b/c/resolve/main/x"), None);
    }

    #[test]
    fn download_urls() {
        assert_eq!(
            download_url("https://huggingface.co/a/b/blob/main/x.safetensors").unwrap(),
            "https://huggingface.co/a/b/resolve/main/x.safetensors"
        );
        assert_eq!(
            download_url("https://civitai.com/models/123/some-name?modelVersionId=456").unwrap(),
            "https://civitai.com/api/download/models/456"
        );
        assert!(download_url("https://civitai.com/models/123").is_err());
        assert!(download_url("ftp://x/y.safetensors").is_err());
        assert!(download_url("not a url").is_err());
        assert_eq!(download_url("https://example.com/a.safetensors").unwrap(), "https://example.com/a.safetensors");
    }

    #[test]
    fn disposition() {
        assert_eq!(disposition_name("attachment; filename=\"a b.safetensors\"").as_deref(), Some("a b.safetensors"));
        assert_eq!(disposition_name("attachment; filename*=UTF-8''%E4%B8%AD.safetensors").as_deref(), Some("中.safetensors"));
    }
}
