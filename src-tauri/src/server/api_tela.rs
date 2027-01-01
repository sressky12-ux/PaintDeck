//! 本機 Tela。只有服務端能選擇程式與模型來源，瀏覽器只提供拍攝資料。
//! 引擎的位置、版本、官方更新規則在 crate::tela；這裡管拍攝、引擎按鈕和背景下載換版。
#[path = "film_jobs.rs"]
pub(super) mod jobs;
#[path = "tela_media.rs"]
mod media;
#[path = "tela_refmod.rs"]
mod native_refmod;
use super::{bad, blocking, internal, ApiResult, Shared};
use axum::{
    body::Body,
    extract::{Path as Id, State},
    response::IntoResponse,
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::Duration,
};
use tokio::{fs, process::Command};
use tokio_util::{io::ReaderStream, sync::CancellationToken};

use crate::tela::{Release, CHECKPOINT, TEXT};
static ACTIVE: Mutex<Option<(String, CancellationToken)>> = Mutex::new(None);
/// 引擎正在下載或換版（給畫面看的說明）：換版時不開拍，拍攝中不換版
static ENGINE: Mutex<Option<String>> = Mutex::new(None);
/// 上一次換版、自動更新或退版的結果（失敗原因或「已退回」）
static NOTE: Mutex<Option<String>> = Mutex::new(None);
static CHECKING: AtomicBool = AtomicBool::new(false);
/// 正在把新版搬進 bin（只有幾秒）：這段時間不開拍；下載中照樣能拍
static SWAP: AtomicBool = AtomicBool::new(false);
fn root(app: &Shared) -> PathBuf {
    crate::tela::root(&app.paths.data)
}
fn models(app: &Shared) -> PathBuf {
    app.paths.comfy_root.join("models")
}
fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
/// 正在拍攝，或還有拍攝單在排隊
pub(super) fn shooting() -> bool {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).is_some() || jobs::has_jobs()
}
/// 現在不能更新或清理的原因；常駐服務閒置不算，它會跟著繪匣一起結束
pub(super) fn busy_reason() -> Option<&'static str> {
    if shooting() {
        Some("影片拍攝中，請等片場拍完或先停止拍攝再更新")
    } else if ENGINE.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        Some("Tela 引擎正在下載或換版，請等它完成再更新")
    } else {
        None
    }
}
fn note(s: impl Into<String>) {
    *NOTE.lock().unwrap() = Some(s.into());
}
/// 引擎狀態（導演台顯示用）；開著自動更新、超過一天沒問官方就在背景問，有新版且閒置就換上
async fn status(app: &Shared) -> serde_json::Value {
    let (root, models) = (root(app), models(app));
    let (r, m) = (root.clone(), models.clone());
    let (mut needs, st, inventory, texts, flags, serve_caps) = blocking(move || {
        use crate::tela::*;
        let inventory = catalog::scan(&r,&m);
        (lacking(&r, &m, &inventory.default, TEXT), load(&r), inventory, text_encoders(&r, &m), flags(&r).into_iter().filter(|f| flag_block(f).is_none()).collect::<Vec<_>>(), serve_caps(&r))
    })
    .await;
    if crate::studio::tools(&app.paths.data).ffmpeg.is_none() {
        needs.push("FFmpeg".into())
    }
    let installed = crate::tela::exe(&root).is_file();
    if st.auto && installed && now().saturating_sub(st.checked) > crate::tela::CHECK_EVERY {
        check_later(root.clone(), true);
    }
    let newer = st.latest.as_ref().filter(|l| installed && st.version.as_deref().is_some_and(|v| crate::tela::newer(&l.tag, v)));
    let warm = jobs::warm_status().await;
    let default=&inventory.default;
    let choices=inventory.installed();
    let has_default=choices.contains(default);
    let expected=if installed{0}else{blocking(||crate::tela::recommended().size).await};
    if !has_default && !needs.contains(default) {needs.push(format!("底模未通過檢查：{default}"));}
    json!({"catalog":inventory,"available":needs.is_empty(),"missing":needs,"model":default,"default":default,"builtin":CHECKPOINT,
        "choices":choices,"text_encoders":texts,"flags":flags,"busy":ACTIVE.lock().unwrap().is_some(),"shooting":shooting(),"pack":"tela",
        "managed_int4":models.join("tela/diffusion_models").join(CHECKPOINT).is_file(),
        "warm":warm,"serve_caps":serve_caps,"idle_unload_seconds":crate::tela::idle_unload(&st),
        "engine":{"installed":installed,"version":st.version,"previous":st.previous,"verified":st.verified,"auto":st.auto,
            "latest":st.latest.as_ref().map(|l| &l.tag),"update":newer.map(|l| &l.tag),"skip":st.skip,"pin":crate::tela::PIN_TAG,"download_bytes":expected,
            "task":ENGINE.lock().unwrap().clone(),"note":NOTE.lock().unwrap().clone()}})
}
pub async fn catalog(State(app):State<Shared>) -> ApiResult {
    let mut roots=app.paths.lora_roots();
    roots.push(root(&app).join("models/loras"));
    let home=root(&app);
    let base=models(&app);
    let (h3,all,options)=blocking(move || {
        let (h3,all)=scan_loras(&roots);
        let mut options=serde_json::Map::new();
        for kind in ["model_patches","refmods","dials","latent_upscale_models","upscale_models"] {
            let mut files=std::collections::BTreeSet::new();
            for parent in [base.join("tela"),home.join("models"),base.clone()] {
                if let Ok(list)=std::fs::read_dir(parent.join(kind)) {
                    for entry in list.flatten() {
                        let Some(name)=entry.file_name().into_string().ok() else {continue};
                        if crate::tela::model_name(&name) && entry.file_type().is_ok_and(|t|t.is_file()) &&
                            (kind!="model_patches" || name.to_ascii_lowercase().contains("h3")) {
                            files.insert(name);
                        }
                    }
                }
            }
            options.insert(kind.into(),json!(files));
        }
        (h3,all,options)
    }).await;
    Ok(Json(json!({"h3_loras":h3,"loras":all,"assets":options})).into_response())
}
pub async fn info(State(app): State<Shared>) -> ApiResult {
    Ok(Json(status(&app).await).into_response())
}
/// 問 GitHub 官方最新版，記進 state.json；auto＝有新版、相容紀錄沒問題、閒置就直接換上
async fn check(root: &Path, auto: bool) -> Result<Option<Release>, String> {
    let client = reqwest::Client::builder()
        .proxy(crate::net::proxy())
        .user_agent("PaintDeck (tela update check)")
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let r = client.get(crate::tela::LATEST_API).send().await.and_then(|r| r.error_for_status()).map_err(|e| format!("問不到官方最新版：{}", e.without_url()))?;
    let latest = crate::tela::parse_latest(&r.json().await.map_err(|e| e.to_string())?)?;
    let r = root.to_path_buf();
    blocking(move || {
        let mut s = crate::tela::load(&r);
        s.checked = now();
        s.latest = Some(latest);
        crate::tela::save(&r, &s)?;
        Ok(crate::tela::should_update(&s, crate::tela::exe(&r).is_file()).filter(|_| auto))
    })
    .await
}
fn check_later(root: PathBuf, auto: bool) {
    if CHECKING.swap(true, Ordering::SeqCst) {
        return;
    }
    tokio::spawn(async move {
        match check(&root, auto).await {
            Ok(Some(rel)) => {
                if let Err(e) = start(root, rel, "自動更新") {
                    eprintln!("Tela 自動更新先跳過：{e}");
                }
            }
            Ok(None) => {}
            // 連不上 GitHub 不吵使用者：明天再問（checked 沒更新就是下次開頁再試）
            Err(e) => eprintln!("Tela 官方版本檢查：{e}"),
        }
        CHECKING.store(false, Ordering::SeqCst);
    });
}
/// 背景下載官方發行檔（進下載清單，可續傳、核對 SHA256），等沒在拍攝時換上；已經在換就拒絕
/// 不管怎麼結束（含 panic），都把「進行中」和換版鎖清掉，不然導演台會一直卡在下載中
struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        SWAP.store(false, Ordering::SeqCst);
        *ENGINE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn start(root: PathBuf, rel: Release, why: &str) -> Result<(), String> {
    {
        let mut e = ENGINE.lock().unwrap();
        if e.is_some() {
            return Err("Tela 正在下載或換版".into());
        }
        *e = Some(format!("{why}：下載 Tela {}（約 {:.1} GB）", rel.tag, rel.size as f64 / 1e9));
    }
    *NOTE.lock().unwrap() = None;
    tokio::spawn(async move {
        let _reset = Reset;
        let dl = root.join("_dl");
        let zip = dl.join(format!("{}-{}", rel.tag, rel.url.rsplit('/').next().unwrap_or(crate::tela::ASSET)));
        let r = async {
            fs::create_dir_all(&dl).await.map_err(|e| e.to_string())?;
            // 上次下載完、換版失敗留下的壓縮檔：大小和 SHA256 都對就不重新下載
            let (z, n, h) = (zip.clone(), rel.size, rel.sha256.clone());
            let have = blocking(move || {
                std::fs::metadata(&z).is_ok_and(|m| m.len() == n) && crate::setup::sha256_file(&z).is_ok_and(|g| g.eq_ignore_ascii_case(&h))
            })
            .await;
            if !have {
                super::api_models::download_wait(rel.url.clone(), zip.clone(), rel.size, Some(rel.sha256.clone())).await?;
            }
            *ENGINE.lock().unwrap() = Some(format!("等拍攝結束後換上 Tela {}", rel.tag));
            loop {
                {
                    let active = ACTIVE.lock().unwrap();
                    if active.is_none() {
                        SWAP.store(true, Ordering::SeqCst);
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            *ENGINE.lock().unwrap() = Some(format!("換上 Tela {}", rel.tag));
            jobs::cool().await;
            let (r, z, t) = (root.clone(), zip.clone(), rel.tag.clone());
            blocking(move || crate::tela::install(&r, &z, &t)).await
        }
        .await;
        // 官方壓縮檔是程式自己下載的暫存：裝好就刪；失敗留著（下次接著下載或重新核對）
        match r {
            Ok(_) => {
                let _ = fs::remove_file(&zip).await;
                let _ = fs::remove_dir(&dl).await;
                note(if rel.tag == crate::tela::PIN_TAG {
                    format!("已裝好 Tela {}", rel.tag)
                } else {
                    format!("已換上 Tela {}，第一次拍攝會確認跟模型相容（失敗會自動退回上一版重拍）", rel.tag)
                });
            }
            Err(e) => note(format!("Tela {} 沒換成：{e}", rel.tag)),
        }
    });
    Ok(())
}
/// 導演台的引擎按鈕：install（裝精靈同一版）、update（換官方最新版）、rollback（退回上一版）、check（現在問官方）、auto（開關自動更新）、
/// model（設預設底模，空白＝還原自動）
fn remove_int4(models: &Path) -> Result<PathBuf, String> {
    let src = models.join("tela/diffusion_models").join(CHECKPOINT);
    if !crate::cache::safe_path(models, &src) || !src.is_file() {
        return Err("找不到安裝清單內的 INT4，或路徑經過連結".into());
    }
    let bin = models.join("待刪除");
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    if !crate::cache::safe_path(models, &bin) {
        return Err("待刪除路徑經過連結".into());
    }
    let dst = bin.join(format!("{CHECKPOINT}.{:016x}.bak", rand::random::<u64>()));
    crate::install_fs::rename(src, &dst).map_err(|e| format!("移除 INT4 失敗：{e}"))?;
    Ok(dst)
}

pub async fn engine(State(app): State<Shared>, Json(b): Json<serde_json::Value>) -> ApiResult {
    let root = root(&app);
    match b["action"].as_str().unwrap_or("") {
        "build_refmod" => return native_refmod::build(app,b["spec"].clone()).await,
        "free_idle" => {
            // Only release idle model caches. Never call the global release action that cancels text tasks.
            let _permit=app.comfy.gpu_gate.try_write().map_err(|_|bad("顯卡正在使用中，未釋放"))?;
            if shooting() || jobs::has_jobs() || SWAP.load(Ordering::SeqCst) || !jobs::confirmed_idle(&app).await.map_err(bad)? {
                return Err(bad("請等拍攝與 ComfyUI 佇列清空"));
            }
            jobs::cool().await;
            if app.comfy.live().online {
                tokio::time::timeout(Duration::from_secs(8),app.comfy.post("/free",&json!({"unload_models":true,"free_memory":true})))
                    .await.map_err(|_|bad("ComfyUI 沒有回應"))?.map_err(|e|bad(e.to_string()))?;
            }
        }
        "remove_int4" => {
            if b["confirm"] != CHECKPOINT {
                return Err(bad("請確認要移除的 INT4 檔名"));
            }
            let m = models(&app);
            {
                let mut engine = ENGINE.lock().unwrap();
                let active = ACTIVE.lock().unwrap();
                if engine.is_some() || active.is_some() || jobs::has_jobs() || SWAP.load(Ordering::SeqCst) {
                    return Err(bad("請等拍攝、排隊或換版結束後再移除 INT4"));
                }
                *engine = Some("正在移除 INT4".into());
                SWAP.store(true, Ordering::SeqCst);
            }
            let task = tokio::spawn(async move {
                let _reset = Reset;
                jobs::cool().await;
                blocking(move || remove_int4(&m)).await
            });
            let dst = task.await.map_err(|e| internal(e.to_string()))?.map_err(bad)?;
            note(format!("INT4 已移到 {}，可按一鍵安裝重新下載", dst.display()));
        }
        "install" => {
            if crate::tela::exe(&root).is_file() {
                return Err(bad("Tela 已經裝好了"));
            }
            start(root, crate::tela::recommended(), "安裝").map_err(bad)?;
        }
        "update" => {
            let rel = check(&root, false).await.map_err(bad)?;
            let r = root.clone();
            let st = blocking(move || crate::tela::load(&r)).await;
            let latest = st.latest.filter(|l| st.version.as_deref().is_some_and(|v| crate::tela::newer(&l.tag, v)));
            let rel = rel.or(latest).ok_or_else(|| bad("已經是官方最新版"))?;
            start(root, rel, "手動更新").map_err(bad)?;
        }
        "rollback" => {
            if ENGINE.lock().unwrap().is_some() || ACTIVE.lock().unwrap().is_some() {
                return Err(bad("正在拍攝或換版，等一下再退回"));
            }
            let s = blocking(move || crate::tela::rollback(&root, false)).await.map_err(bad)?;
            note(format!("已退回 Tela {}", s.version.unwrap_or_default()));
        }
        "check" => {
            check(&root, false).await.map_err(bad)?;
        }
        "auto" => {
            let on = b["auto"].as_bool().ok_or_else(|| bad("auto 要給 true 或 false"))?;
            blocking(move || {
                let mut s = crate::tela::load(&root);
                s.auto = on;
                crate::tela::save(&root, &s)
            })
            .await
            .map_err(internal)?;
        }
        "model" => {
            let name = b["name"].as_str().ok_or_else(|| bad("name 要給底模檔名，空字串＝還原自動"))?.to_owned();
            let m = models(&app);
            blocking(move || set_model(&root, &m, &name)).await.map_err(bad)?;
        }
        "idle" => {
            let secs = b["seconds"].as_u64().filter(|&v| v <= 86400).ok_or_else(|| bad("seconds 要是 0～86400 的整數"))? as u32;
            blocking(move || {
                let mut s = crate::tela::load(&root);
                s.idle_unload_seconds = Some(secs);
                crate::tela::save(&root, &s)
            })
            .await
            .map_err(internal)?;
        }
        "unload" => {
            jobs::cool().await;
            note("已釋放 Tela 常駐服務顯存");
        }
        _ => return Err(bad("action 要是 build_refmod、free_idle、remove_int4、install、update、rollback、check、auto、model、idle 或 unload")),
    }
    Ok(Json(status(&app).await).into_response())
}
pub async fn unload(State(app): State<Shared>) -> ApiResult {
    jobs::cool().await;
    Ok(Json(status(&app).await).into_response())
}
fn set_model(root: &Path, models: &Path, name: &str) -> Result<(), String> {
    if !name.is_empty() {crate::tela::catalog::verify(root,models,name)?;}
    let mut s = crate::tela::load(root);
    s.checkpoint = Some(name.to_owned()).filter(|n| !n.is_empty());
    crate::tela::save(root, &s)
}
fn default_strength() -> f64 {
    1.0
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LoraSpec {
    name: String,
    #[serde(default = "default_strength")]
    strength: f64,
    /// branch（沒給＝這個）、fold、ref
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mode: Option<String>,
}
/// 進階設定。每一項沒給就用繪匣實拍驗過的預設
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Tune {
    #[serde(skip_serializing_if = "Option::is_none")]
    sampler: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shift: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cfg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    negative: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    window: Option<Window>,
    /// DiT 載入方式，沒給＝看底模檔名
    #[serde(skip_serializing_if = "Option::is_none")]
    quant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text_encoder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text_quant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    crf: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spectral: Option<String>,
    /// 自訂 Tela 參數 [旗標, 值]，值空字串＝純開關
    #[serde(skip_serializing_if = "Vec::is_empty")]
    extra: Vec<(String, String)>,
}
/// 長鏡分窗；frames=0＝不強制分窗
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Window {
    #[serde(skip_serializing_if = "Option::is_none")]
    frames: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    overlap: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rope: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Shot {
    ticket: String,
    prompt: String,
    seed: u32,
    frames: u32,
    size: String,
    steps: u8,
    spark: bool,
    budget: u32,
    first: Option<String>,
    last: Option<String>,
    refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media: Option<media::Media>,
    motion: Vec<String>,
    #[serde(default)]
    loras: Vec<LoraSpec>,
    /// 姿勢圖：refs 第 i 張釘在第 pins[i] 格（零起算），null＝不釘格、只當參考。
    #[serde(default)]
    pins: Vec<Option<u32>>,
    /// 成片格數（動作接續已扣掉重疊），比實拍短就裁尾；沒給＝全留。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    keep: Option<u32>,
    /// 不生成聲音（--audio none）。
    #[serde(default)]
    silent: bool,
    /// 底模，空白＝目前預設；INT8 檔會自動用 int8 載入。
    #[serde(default)]
    checkpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tune: Option<Tune>,
}
/// 長鏡分窗：每窗 362 格、重疊 90，Codex 2026-12-25 在 4070 SUPER 實拍 60 秒驗過。
pub(super) const WINDOW_FRAMES: u32 = 362;
/// 動作接續：上一鏡尾巴的 22 格會重拍一次，成片要裁掉
const MOTION: u32 = 22;
fn lora_name_ok(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.len() > 260 || s.starts_with(['/', '\\']) || s.contains(':') || s.chars().any(char::is_control) {
        return false;
    }
    if s.split(['/', '\\']).any(|p| p.is_empty() || p == "." || p == "..") {
        return false;
    }
    let low = s.to_ascii_lowercase();
    low.ends_with(".safetensors") || low.ends_with(".sft") || low.ends_with(".pt")
}
fn scan_loras(roots: &[PathBuf]) -> (Vec<String>, Vec<String>) {
    fn walk(base: &Path, dir: &Path, seen: &mut std::collections::BTreeSet<String>, h3: &mut std::collections::BTreeSet<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() && !p.is_symlink() && p.components().count() < base.components().count()+48 {
                walk(base, &p, seen, h3);
            } else if p.is_file() {
                let Ok(rel) = p.strip_prefix(base) else { continue };
                let name = rel.to_string_lossy().replace('\\', "/");
                if !lora_name_ok(&name) {
                    continue;
                }
                if seen.insert(name.clone()) && crate::families::is_h3(&p) {
                    h3.insert(name);
                }
            }
        }
    }
    let (mut all, mut h3) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
    for r in roots {
        walk(r, r, &mut all, &mut h3);
    }
    (h3.into_iter().collect(), all.into_iter().collect())
}
/// 找到每顆 LoRA 的完整路徑，組成 --lora 的值
fn resolve_loras(roots: &[PathBuf], loras: &[LoraSpec]) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(loras.len());
    for l in loras {
        let found = roots
            .iter()
            .filter_map(|r| crate::comfy::join_inside(r, l.name.trim()))
            .find(|p| p.is_file());
        let Some(path) = found else {
            return Err(format!("找不到影片 LoRA：{}", l.name));
        };
        out.push(lora_arg(&path, l.strength, l.mode.as_deref()));
    }
    Ok(out)
}
fn lora_arg(path: &Path, strength: f64, mode: Option<&str>) -> String {
    let s = format!("{strength:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    let s = if s == "-0" || s.is_empty() { "0" } else { s };
    // Tela 沒寫方式時預設 fold，預先量化的 4 位元底模會拒收，所以沒指定就明寫 branch
    format!("{}:{s}:{}", path.display(), mode.unwrap_or("branch"))
}
fn ticket_ok(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
fn picture(s: &str) -> bool {
    let Some((name, ext)) = s.split_once('.') else {
        return false;
    };
    matches!(ext, "jpg" | "jpeg" | "webp" | "png")
        && name.strip_prefix("h3_").is_some_and(|x| {
            !x.is_empty() && x.len() <= 128 && x.bytes().all(|b| b.is_ascii_hexdigit())
        })
}
impl Shot {
    fn negative(&self) -> Option<&str> {
        self.tune.as_ref().and_then(|t| t.negative.as_deref()).filter(|n| !n.trim().is_empty())
    }
    fn inputs(&self) -> impl Iterator<Item = &String> {
        self.first
            .iter()
            .chain(&self.last)
            .chain(&self.refs)
            .chain(&self.motion)
            .chain(self.media.iter().flat_map(|m|m.items.iter().map(|i| &i.name)))
    }
    fn validate(&self) -> Result<(), String> {
        if !ticket_ok(&self.ticket) || self.prompt.trim().is_empty() || self.prompt.len() > 200_000 || self.prompt.contains('\0') {
            return Err("提示詞或工作識別碼無效".into());
        }
        if !jobs::valid_size(&self.size) {
            return Err("尺寸要是 32 的倍數，每邊 128～8192".into());
        }
        if !(22..=144_000).contains(&self.frames) || !(self.frames - 5).is_multiple_of(17) {
            return Err("實拍格數要是 17 的倍數加 5，22～144000".into());
        }
        if !(1..=200).contains(&self.steps) {
            return Err("步數要在 1～200".into());
        }
        if self.budget != 0 && !(1000..=1_048_576).contains(&self.budget) {
            return Err("顯存預算要是 0（自動）或 1000～1048576 MB".into());
        }
        if !matches!(self.motion.len(), 0 | 22)
            || (!self.motion.is_empty() && self.first.is_some())
            || self.first.iter().chain(&self.last).chain(&self.refs).chain(&self.motion).any(|f| !picture(f))
            || self.motion.iter().any(|f| !f.ends_with(".png"))
        {
            return Err("首幀、參考圖或接續畫面無效".into());
        }
        if self.frames <= self.head() {
            return Err("動作接續要比重疊的 22 格長，最短 39 格".into());
        }
        if self.keep.is_some_and(|k| !(1..=self.frames - self.head()).contains(&k)) {
            return Err(format!("成片格數要在 1～{}", self.frames - self.head()));
        }
        if self.refs.len() > 64 {
            return Err("參考圖最多 64 張".into());
        }
        if !self.pins.is_empty() && self.pins.len() != self.refs.len() {
            return Err("姿勢圖的張數和格號要一樣多".into());
        }
        let mut used = std::collections::BTreeSet::new();
        if self.first.is_some() {
            used.insert(0);
        }
        if self.last.is_some() {
            used.insert(self.frames - 1);
        }
        for &p in self.pins.iter().flatten() {
            if p >= self.frames {
                return Err(format!("姿勢圖的格號 {p} 超出片長（最後一格是 {}）", self.frames - 1));
            }
            if !used.insert(p) {
                return Err(format!("第 {p} 格已經有別的姿勢圖或首尾幀"));
            }
        }
        if self.checkpoint.as_deref().is_some_and(|c| !crate::tela::catalog::valid(c)) {
            return Err("底模名稱無效".into());
        }
        if self.loras.len() > 32
            || self.loras.iter().any(|l| !lora_name_ok(&l.name) || !l.strength.is_finite() || !(-10.0..=10.0).contains(&l.strength))
        {
            return Err("影片 LoRA 名稱或強度無效（最多 32 顆，強度 -10～10）".into());
        }
        if self.loras.iter().any(|l| l.mode.as_deref().is_some_and(|m| !matches!(m, "branch" | "fold" | "ref"))) {
            return Err("影片 LoRA 的套用方式要是 branch、fold 或 ref".into());
        }
        if let Some(m)=&self.media { m.validate(self)?; }
        self.tune.as_ref().map_or(Ok(()), Tune::validate)
    }
    /// 成片前面要裁掉的格數
    fn head(&self) -> u32 {
        if self.motion.is_empty() { 0 } else { MOTION }
    }
    /// 成片格數
    fn length(&self) -> u32 {
        self.keep.unwrap_or(self.frames - self.head())
    }
    fn tune(&self) -> std::borrow::Cow<'_, Tune> {
        self.tune.as_ref().map_or_else(Default::default, std::borrow::Cow::Borrowed)
    }
    fn text_encoder(&self) -> &str {
        self.tune.as_ref().and_then(|t| t.text_encoder.as_deref()).unwrap_or(TEXT)
    }
    /// 使用者自己加的 Tela 參數裡這個旗標的值（有的話繪匣就不再給預設值）
    fn custom(&self, flag: &str) -> Option<&str> {
        self.tune.as_ref()?.extra.iter().rev().find(|(f, _)| f == flag).map(|(_, v)| v.as_str())
    }
    /// 要分窗時的設定（每窗格數, 重疊, 接合, RoPE）；一窗就拍得完＝None
    fn window(&self) -> Option<(u32, u32, String, String)> {
        let w = self.tune().window.clone().unwrap_or_default();
        let size = w.frames.unwrap_or(WINDOW_FRAMES);
        (size > 0 && self.frames > size).then(|| {
            (size, w.overlap.unwrap_or(90), w.blend.unwrap_or_else(|| "warmup:4:22".into()), w.rope.unwrap_or_else(|| "local".into()))
        })
    }
}
/// 只擋真的卡死的工作：90 秒、544×960、8 步在 4070 SUPER 實測 26 分鐘，這裡約給十倍，
/// 再依步數和像素等比放寬，免得拉高規格的片拍到一半被中止
fn time_limit(least: u64, s: &Shot) -> Duration {
    let pixels = s.size.split_once('x').and_then(|(w, h)| Some(w.parse::<f64>().ok()? * h.parse::<f64>().ok()?)).unwrap_or(0.0);
    let work = (f64::from(s.steps) / 8.0).max(1.0) * (pixels / (544.0 * 960.0)).max(1.0);
    Duration::from_secs_f64(least.max(u64::from(s.length()) * 180 / 24) as f64 * work)
}
fn word(s: &str, len: std::ops::RangeInclusive<usize>, more: &str) -> bool {
    len.contains(&s.len()) && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || more.contains(c))
}
/// 旗標的值只能是數字、選項或模型檔名：指到別處的路徑、@檔案、網址都不收；
/// 開頭的 - 只給負數用，不然純開關的「值」會被 Tela 當成下一個旗標，繞過旗標檢查
fn value_ok(v: &str) -> bool {
    static ELSEWHERE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(^|[:=,\s])([/~]|[A-Za-z]:)").unwrap());
    v.chars().count() <= 200
        && v.trim() == v
        && !v.contains(['\\', '@'])
        && !v.contains("..")
        && !v.chars().any(char::is_control)
        && !(v.starts_with('-') && v.parse::<f64>().is_err())
        && !ELSEWHERE.is_match(v)
}
/// 自訂旗標不能用的：繪匣自己管的（有專屬欄位）、會寫檔、連網、換模型根目錄或根本不拍的
fn flag_block(flag: &str) -> Option<&'static str> {
    let name = flag.strip_prefix("--").unwrap_or("");
    if !word(name, 2..=41, "-") || !name.starts_with(|c: char| c.is_ascii_lowercase()) {
        return Some("旗標寫法不對，要像 --spark-topk");
    }
    let ours = [
        "prompt", "prompt-neg", "output", "out", "offline", "checkpoint", "model", "text-encoder", "size", "width", "height", "megapixels", "frames",
        "seconds", "seed", "steps", "ref", "input", "pins", "first-frame", "last-frame", "extend", "lora", "vram-budget", "audio", "sampler", "shift",
        "cfg", "crf", "spark", "spectral",
    ];
    if ours.contains(&name) || name.starts_with("window-") {
        return Some("這項由繪匣管理，請用畫面上的欄位");
    }
    let unsafe_ = [
        "name", "models", "stop-after-step", "stop-preview", "metadata", "from", "request", "shots", "guides", "decode", "dry-run", "explain", "help",
        "version", "reset", "listen", "port", "host", "ffmpeg", "ffprobe",
    ];
    if unsafe_.contains(&name)
        || ["save-", "capture-", "dump-", "export-", "write-", "output-", "api-key"].iter().any(|p| name.starts_with(p))
        || name.ends_with("-dir")
    {
        return Some("這個旗標會寫檔、連網、改模型位置或讓拍攝拿不到成片，不能自訂");
    }
    None
}
impl Tune {
    fn validate(&self) -> Result<(), String> {
        let check = |ok: bool, msg: &str| if ok { Ok(()) } else { Err(msg.to_string()) };
        let each = |v: &Option<String>, f: &dyn Fn(&str) -> bool| v.as_deref().is_none_or(f);
        check(each(&self.sampler, &|s| word(s, 1..=40, "_")), "取樣器名稱無效")?;
        let number = |s: &str| {
            s.len() <= 12 && s.starts_with(|c: char| c.is_ascii_digit()) && s.chars().all(|c| c.is_ascii_digit() || c == '.') && s.parse::<f64>().is_ok()
        };
        check(each(&self.shift, &|s| s.split_once('/').is_some_and(|(a, b)| number(a) && number(b))), "Shift 要寫成 數字/數字，例如 12/2")?;
        check(self.cfg.is_none_or(|c| (0.0..=100.0).contains(&c)), "CFG 要在 0～100")?;
        check(each(&self.negative, &|s| s.len() <= 24000 && !s.contains('\0')), "負面提示詞太長或無效")?;
        check(self.cfg.is_none_or(|c| c <= 1.0) || self.negative.as_deref().is_some_and(|n| !n.trim().is_empty()), "CFG 大於 1 時 Tela 規定要填負面提示詞")?;
        check(each(&self.quant, &|s| word(s, 2..=12, "")), "底模載入方式無效")?;
        check(each(&self.text_encoder, &crate::tela::model_name), "文字編碼器名稱無效")?;
        check(each(&self.text_quant, &|s| word(s, 2..=12, "")), "文字編碼器載入方式無效")?;
        check(self.crf.is_none_or(|c| c <= 51), "CRF 要在 0～51")?;
        check(each(&self.spectral, &|s| word(s, 1..=60, ":.,")), "Spectral 設定無效")?;
        if let Some(w) = &self.window {
            check(w.frames.is_none_or(|n| n <= 144_000) && w.overlap.is_none_or(|n| n <= 144_000), "分窗格數最多 144000")?;
            check(each(&w.blend, &|s| word(s, 1..=40, ":._")) && each(&w.rope, &|s| word(s, 1..=20, "_")), "分窗接合或 RoPE 設定無效")?;
        }
        check(self.extra.len() <= 64, "自訂參數最多 64 項")?;
        for (flag, value) in &self.extra {
            if let Some(why) = flag_block(flag) {
                return Err(format!("自訂參數 {}：{why}", flag.chars().take(48).collect::<String>()));
            }
            check(value_ok(value), &format!("自訂參數 {flag} 的值無效：不能是路徑、網址、@檔案或另一個旗標"))?;
        }
        Ok(())
    }
}
/// 一次拍攝找好的檔案：底模和文字編碼器都是完整路徑，檔案可能在任一個模型根
pub(super) struct Kit {
    checkpoint: String,
    precision: crate::tela::catalog::Precision,
    text: String,
    loras: Vec<String>,
}
fn check_precision(s: &Shot, precision: crate::tela::catalog::Precision) -> Result<(), String> {
    use crate::tela::catalog::Precision;
    let tune = s.tune();
    let quant = tune.quant.as_deref();
    let low = matches!(precision, Precision::Int4 | Precision::Nvfp4);
    if low && quant.is_some_and(|q| matches!(q, "int8" | "bf16" | "fp16" | "fp32")) {
        return Err("已量化的 4 位元底模不能改回原始精度。請切到自動載入或改選底模。".into());
    }
    if low && s.loras.iter().any(|l| l.mode.as_deref() == Some("fold")) {
        return Err("4 位元底模不能合併 LoRA，請改用分支。".into());
    }
    if let Some(media) = &s.media {
        media.control_model(s, precision.control())?;
    }
    Ok(())
}

fn kit(root: &Path, models: &Path, lora_roots: &[PathBuf], s: &Shot, base: &str) -> Result<Kit, String> {
    let (checkpoint,precision)=crate::tela::catalog::verify(root, models, base)?;
    check_precision(s, precision)?;
    let find = |kind, name: &str| {
        crate::tela::locate(root, models, kind, name).map(|p| p.to_string_lossy().into_owned()).ok_or_else(|| format!("模型不在原處：{name}"))
    };
    Ok(Kit {
        checkpoint: checkpoint.to_string_lossy().into_owned(),
        precision,
        text: find("text_encoders", s.text_encoder())?,
        loras: resolve_loras(lora_roots, &s.loras)?,
    })
}
/// 引擎設定：一次性 render 和常駐 serve 共用
fn engine_args(s: &Shot, k: &Kit, budget: &str) -> Vec<String> {
    let t = s.tune();
    let mut a: Vec<String> = vec!["--offline".into()];
    let mut put = |flag: &str, value: &str| a.extend([flag.to_string(), value.to_string()]);
    put("--checkpoint", &k.checkpoint);
    let text = t.text_quant.as_deref().unwrap_or(if s.text_encoder() == TEXT { "w4a8" } else { "auto" });
    put("--quant", &format!("text={text}"));
    if let Some(q) = t.quant.as_ref().map(|q| format!("dit={q}")).or_else(|| k.precision.argument().map(Into::into)) {
        put("--quant", &q);
    }
    put("--text-encoder", &k.text);
    put("--vram-budget", budget);
    for (flag, value) in [("--preload-codecs", "off"), ("--pix-fmt", "yuv420p")] {
        if s.custom(flag).is_none() {
            put(flag, value);
        }
    }
    put("--sampler", t.sampler.as_deref().unwrap_or("lcm"));
    put("--shift", t.shift.as_deref().unwrap_or("12/2"));
    put("--cfg", &t.cfg.unwrap_or(1.0).to_string());
    // --knots 自己就決定了步數，跟 --steps 不能並用
    if s.custom("--knots").is_none() {
        put("--steps", &s.steps.to_string());
    }
    put("--spark", if s.spark { "on" } else { "off" });
    put("--crf", &t.crf.unwrap_or(16).to_string());
    if let Some(v) = &t.spectral {
        put("--spectral", v);
    }
    if k.loras.is_empty() {
        put("--lora", "none");
    }
    for l in &k.loras {
        put("--lora", l);
    }
    a
}
/// 這一鏡的內容：只有一次性 render 用。提示詞走檔案，不會出現在工作管理員的命令列
fn shot_args(s: &Shot, input: &Path) -> Vec<String> {
    let file = |f: &String| input.join(f).to_string_lossy().into_owned();
    let mut a = vec![];
    let mut put = |flag: &str, value: &str| a.extend([flag.to_string(), value.to_string()]);
    put("--size", &s.size);
    put("--frames", &s.frames.to_string());
    put("--seed", &s.seed.to_string());
    let sound = s.media.as_ref().and_then(|m|m.sound_arg(input));
    put("--audio", sound.as_deref().unwrap_or(if s.silent { "none" } else { "generate" }));
    put("--prompt", "@prompt.txt");
    if s.negative().is_some() {
        put("--prompt-neg", "@negative.txt");
    }
    // 全部都不釘格時 Tela 要求整個省略
    if s.pins.iter().any(Option::is_some) {
        put("--pins", &s.pins.iter().map(|p| p.map_or("none".into(), |n| n.to_string())).collect::<Vec<_>>().join(","));
    }
    if let Some((frames, overlap, blend, rope)) = s.window() {
        put("--window-frames", &frames.to_string());
        put("--window-overlap", &overlap.to_string());
        put("--window-blend", &blend);
        put("--window-rope", &rope);
    }
    if let Some(f) = &s.first {
        put("--first-frame", &file(f));
    }
    if !s.motion.is_empty() {
        put("--extend", &format!("tail.mp4:{MOTION}:no-audio"));
    }
    if let Some(f) = &s.last {
        put("--last-frame", &file(f));
    }
    for f in &s.refs {
        put("--ref", &file(f));
    }
    if let Some(m)=&s.media { m.append(input,&mut a); }
    for (flag, value) in &s.tune().extra {
        a.push(flag.clone());
        if !value.is_empty() {
            a.push(value.clone());
        }
    }
    a
}
async fn write_prompts(dir: &Path, s: &Shot) -> Result<(), String> {
    fs::write(dir.join("prompt.txt"), &s.prompt).await.map_err(|e| e.to_string())?;
    if let Some(n) = s.negative() {
        fs::write(dir.join("negative.txt"), n).await.map_err(|e| e.to_string())?;
    }
    Ok(())
}
/// 顯存自動：總量的 5/6 和「現在可用減 512MB」取小，捨去到 100。
/// 2026-12-25 在 12282MB 的卡實測比 Tela 自己的 auto 快 31%，輸出逐值相同
fn auto_budget(card: Option<(u64, u64)>) -> String {
    const MIB: u64 = 1024 * 1024;
    let mb = card.map_or(0, |(total, used)| (total / MIB * 5 / 6).min((total.saturating_sub(used) / MIB).saturating_sub(512)) / 100 * 100);
    // 剩不到 1GB 時任何固定值都太小，交給 Tela 自己排
    if mb < 1000 { "auto".into() } else { format!("{mb}mb") }
}
async fn budget_arg(s: &Shot, device: u32) -> String {
    if s.budget != 0 {
        return format!("{}mb", s.budget);
    }
    let cards = crate::gpu::nvidia_vram().await;
    auto_budget(cards.iter().find(|c| c.index == device).map(|c| (c.total_bytes, c.used_bytes)))
}
/// 動作接續裁頭、成片格數裁尾，合成同一個 filter；不用裁就是 None。
/// 48000Hz、24fps＝每格剛好 2000 個取樣，影音切在同一點
fn trim_filter(s: &Shot) -> Option<String> {
    let (from, to) = (s.head(), s.head() + s.length());
    if from == 0 && to == s.frames {
        return None;
    }
    let mut f = format!("[0:v]trim=start_frame={from}:end_frame={to},setpts=PTS-STARTPTS[v]");
    if !s.silent {
        f.push_str(&format!(";[0:a]aresample=48000,atrim=start_sample={}:end_sample={},asetpts=PTS-STARTPTS[a]", from * 2000, to * 2000));
    }
    Some(f)
}
/// 把 dir 裡的 name 裁成成片長度（不用裁就原封不動，免得多壓一次）
async fn trim(ff: &Path, dir: &Path, name: &str, s: &Shot) -> Result<(), String> {
    let Some(filter) = trim_filter(s) else { return Ok(()) };
    let crf = s.tune().crf.unwrap_or(14).to_string();
    let mut c = cmd(ff, dir);
    c.args(["-y", "-v", "error", "-i", name, "-filter_complex", &filter, "-map", "[v]"]);
    if !s.silent {
        c.args(["-map", "[a]", "-c:a", "aac"]);
    }
    run(c.args(["-c:v", "libx264", "-crf", &crf, "trimmed.mp4"]), "裁切成片").await?;
    crate::install_fs::publish(dir.join("trimmed.mp4"), dir.join(name)).await.map_err(|e| e.to_string())
}
fn cmd(exe: &Path, dir: &Path) -> Command {
    let mut c = Command::new(exe);
    c.current_dir(dir)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    #[cfg(windows)]
    c.creation_flags(0x08000000);
    c
}
/// 綁進整個程式共用的 Job：繪匣被強制結束或更新時，tela 和 ffmpeg 不會留在背景占顯存
fn bind(child: &tokio::process::Child) {
    if let Some(pid) = child.id() {
        crate::job::bind_to_app(pid);
    }
}
async fn run(c: &mut Command, stage: &str) -> Result<(), String> {
    let mut child = c.spawn().map_err(|e| format!("{stage} 無法啟動：{e}"))?;
    bind(&child);
    let r = child.wait().await.map_err(|e| format!("{stage} 無法等待結束：{e}"))?;
    if !r.success() {
        return Err(format!(
            "{stage} 失敗（{r}），請檢查本機模型、記憶體及任務目錄記錄"
        ));
    }
    Ok(())
}
struct RenderJob<'a> {
    root: &'a Path,
    models: &'a Path,
    dir: &'a Path,
    input: &'a Path,
    ff: &'a Path,
    shot: &'a Shot,
    kit: &'a Kit,
}
/// 這一行有沒有夾帶提示詞：取 12 字的片段比對，整句或截斷的引用都抓得到
fn quotes(line: &str, secret: &str) -> bool {
    let secret = secret.trim();
    if secret.chars().count() <= 12 {
        // 太短的（a、cat）到處都是，比對了只會把有用的錯誤吃掉
        return secret.len() >= 4 && line.contains(secret);
    }
    let at: Vec<usize> = line.char_indices().map(|(i, _)| i).chain([line.len()]).collect();
    at.windows(13).any(|w| secret.contains(&line[w[0]..w[12]]))
}
/// 記錄裡最後一行有用的錯誤。旗標名稱（--prompt-neg、--ref-tokens）可以顯示，提示詞內容、金鑰、網址不行
fn useful_line<'a>(text: &'a str, s: &Shot) -> Option<&'a str> {
    static FLAG: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"--[a-z][a-z0-9-]*").unwrap());
    // 單數才是金鑰（HF_TOKEN=…）；複數是參考圖的 token 數量，錯誤訊息常用到
    static TOKEN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"token\b").unwrap());
    // 旗標打錯時 Tela 會接著印整份說明，錯誤在說明前面
    let text = text.split("\nusage: tela").next().unwrap_or(text);
    text.lines().rev().map(str::trim).find(|line| {
        let l = line.to_ascii_lowercase();
        let bare = FLAG.replace_all(&l, "");
        !["api_key", "api-key", "authorization", "http://", "https://", "bearer", "password"].iter().any(|w| l.contains(w))
            && !TOKEN.is_match(&bare)
            && (!bare.contains("prompt") || l.contains("--"))
            && !quotes(line, &s.prompt)
            && !s.negative().is_some_and(|n| quotes(line, n))
            && (l.starts_with("tela: ")
                || ["error", "failed", "invalid", "unsupported", "not supported", "not found", "cannot", "mismatch", "out of memory", "exception"]
                    .iter()
                    .any(|w| l.contains(w)))
    })
}
fn render_error(dir: &Path, log: &str, fallback: String, s: &Shot) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let mut buf = Vec::new();
    if let Ok(mut f) = std::fs::File::open(dir.join(log)) {
        let offset = f.metadata().map_or(0, |m| m.len().saturating_sub(16384));
        if f.seek(SeekFrom::Start(offset)).is_ok() {
            let _ = f.take(16384).read_to_end(&mut buf);
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let selected = s.loras.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join("、");
    let mut msg = match useful_line(&text, s) {
        Some(line) => format!("Tela 拍攝失敗（{log}）：{}", line.chars().filter(|c| !c.is_control()).take(400).collect::<String>()),
        None => fallback,
    };
    if msg.contains("host RAM") && msg.contains("headroom") {
        msg = format!("系統記憶體不足，不是顯存不足。請檢查閒置的本機服務或縮短鏡頭。{msg}");
    }
    if !selected.is_empty() {
        msg.push_str(&format!("。本次 LoRA：{selected}"));
    }
    msg
}

/// 動作接續：上一鏡尾巴的畫格串成無損短片，給 --extend 用
async fn motion_tail(ff: &Path, wd: &Path, s: &Shot, input: &Path) -> Result<(), String> {
    if s.motion.is_empty() {
        return Ok(());
    }
    for (i, f) in s.motion.iter().enumerate() {
        fs::copy(input.join(f), wd.join(format!("f{i:02}.png")))
            .await
            .map_err(|e| e.to_string())?;
    }
    run(
        // 停止後續拍時，上次的 tail.mp4 還在
        cmd(ff, wd).args([
            "-y",
            "-v",
            "error",
            "-framerate",
            "24",
            "-i",
            "f%02d.png",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            "libx264",
            "-crf",
            "0",
            "tail.mp4",
        ]),
        "接續編碼",
    )
    .await?;
    for i in 0..s.motion.len() {
        fs::remove_file(wd.join(format!("f{i:02}.png"))).await.map_err(|e| e.to_string())?;
    }
    Ok(())
}
async fn render(job: &RenderJob<'_>) -> Result<(), String> {
    let (root, models, dir, input, ff, s) = (job.root, job.models, job.dir, job.input, job.ff, job.shot);
    let tmp = tempfile::Builder::new()
        .prefix("media-")
        .tempdir_in(dir)
        .map_err(|e| e.to_string())?;
    let wd = tmp.path();
    let log = std::fs::File::create(dir.join("render.log")).map_err(|e| e.to_string())?;
    motion_tail(ff, wd, s, input).await?;
    let mut c = cmd(&crate::tela::exe(root), wd);
    for (k, v) in crate::tela::model_env(root, models) {
        c.env(k, v);
    }
    write_prompts(wd, s).await?;
    let device = s.custom("--device").and_then(|v| v.parse().ok()).unwrap_or(0);
    c.env("TEMP", wd)
        .env("TMP", wd)
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log)
        .arg("render")
        .args(engine_args(s, job.kit, &budget_arg(s, device).await))
        .args(shot_args(s, input))
        .args(["-o", "raw.mp4"]);
    run(&mut c, "Tela 拍攝").await.map_err(|e| render_error(dir, "render.log", e, s))?;
    trim(ff, wd, "raw.mp4", s).await?;
    fs::rename(wd.join("raw.mp4"), dir.join("result.mp4")).await.map_err(|e| e.to_string())
}
/// 拍一次（可以停；最多兩小時，長片依成片長度放寬）
async fn take(job: &RenderJob<'_>, cancel: &CancellationToken) -> Result<(), String> {
    tokio::select! {
        _ = cancel.cancelled() => Err("拍攝已停止".into()),
        _ = tokio::time::sleep(time_limit(7200, job.shot)) => Err("拍攝逾時".into()),
        r = render(job) => r,
    }
}
/// 目前版本還沒拍成功過、又有上一版：退回上一版（目前版本記成不相容）。回傳 (退掉的版本, 退回的版本)
async fn fall_back(root: &Path) -> Option<(String, String)> {
    let r = root.to_path_buf();
    blocking(move || {
        let s = crate::tela::load(&r);
        if s.verified || !crate::tela::exe_in(&r.join("bin.prev")).is_file() {
            return None;
        }
        let bad_tag = s.version.clone()?;
        let back = crate::tela::rollback(&r, true).ok()?;
        Some((bad_tag, back.version.unwrap_or_default()))
    })
    .await
}
/// 失敗時該不該懷疑是新版 Tela 不相容：用了 LoRA 或自訂設定時多半是那些設定的問題，退版只會冤枉新版
fn blame_engine(s: &Shot) -> bool {
    s.loras.is_empty() && s.tune.is_none() && s.media.is_none()
}
/// 拍完記結果：成功＝目前版本相容；退回後重拍也失敗＝問題不在版本，把退掉的版本從 skip 拿掉（之後自動更新會再試）
async fn settle(root: &Path, ok: bool, fell: Option<String>) {
    let r = root.to_path_buf();
    let _ = blocking(move || {
        let mut s = crate::tela::load(&r);
        if ok && s.verified && fell.is_none() {
            return Ok(());
        }
        if ok {
            s.verified = true;
        } else if let Some(t) = fell {
            s.skip.retain(|x| x != &t);
        } else {
            return Ok(());
        }
        crate::tela::save(&r, &s)
    })
    .await;
}
pub async fn shoot(State(app): State<Shared>, Json(s): Json<Shot>) -> ApiResult {
    s.validate().map_err(bad)?;
    jobs::cool().await;
    let (root, models) = (root(&app), models(&app));
    let base = s.checkpoint.clone().unwrap_or_else(|| crate::tela::default_model(&root, &models));
    let needs = crate::tela::lacking(&root, &models, &base, s.text_encoder());
    if !needs.is_empty() {
        return Err(bad(format!("缺少 Tela 或模型：{}", needs.join("、"))));
    }
    let ff = crate::studio::tools(&app.paths.data)
        .ffmpeg
        .ok_or_else(|| bad("缺少 FFmpeg"))?;
    let input = app.paths.input.clone();
    if s.inputs().any(|n| !input.join(n).is_file()) {
        return Err(bad("拍攝素材已遺失，請重新選取"));
    }
    let mut lora_roots = app.paths.lora_roots();
    lora_roots.push(root.join("models").join("loras"));
    let kit = kit(&root, &models, &lora_roots, &s, &base).map_err(bad)?;
    let permit = app.comfy.gpu_gate.clone().try_write_owned().map_err(|_| bad("顯卡正在使用，請稍後再拍"))?;
    if !jobs::confirmed_idle(&app).await.map_err(bad)? {
        return Err(bad("ComfyUI 有工作，請稍後再拍"));
    }
    let base = app.paths.data.join("film-tela");
    fs::create_dir_all(&base).await.map_err(internal)?;
    let dir = base.join(&s.ticket);
    let cancel = CancellationToken::new();
    {
        let mut active = ACTIVE.lock().unwrap();
        if active.is_some() {
            return Err(bad("另一鏡正在拍攝"));
        }
        if SWAP.load(Ordering::SeqCst) {
            return Err(bad("Tela 正在換版，約一分鐘後再拍"));
        }
        std::fs::create_dir(&dir).map_err(|_| bad("無法建立工作目錄或識別碼重複"))?;
        std::fs::write(
            dir.join("shot.json"),
            serde_json::to_vec(&s).map_err(internal)?,
        )
        .map_err(internal)?;
        *active = Some((s.ticket.clone(), cancel.clone()));
    }
    let ticket = s.ticket.clone();
    tokio::spawn(async move {
        let _permit = permit;
        jobs::cool().await;
        let job = RenderJob {
            root: &root,
            models: &models,
            dir: &dir,
            input: &input,
            ff: &ff,
            shot: &s,
            kit: &kit,
        };
        let mut result = take(&job, &cancel).await;
        // 自動換上的新版還沒拍成功過就失敗：退回上一版重拍一次。舊版成功＝新版跟模型不相容（留在 skip），舊版也失敗＝不是版本的問題
        let mut fell = None;
        if result.is_err() && blame_engine(&s) && !cancel.is_cancelled() {
            if let Some((bad_tag, back)) = fall_back(&root).await {
                note(format!("Tela {bad_tag} 拍攝失敗，已退回 {back} 重拍"));
                result = take(&job, &cancel).await;
                note(if result.is_ok() {
                    format!("Tela {bad_tag} 跟目前的模型不相容，已退回 {back}（之後不再自動裝 {bad_tag}）")
                } else {
                    format!("退回 {back} 重拍也失敗：問題不在 Tela 版本，請看任務目錄的 render.log")
                });
                fell = Some(bad_tag);
            }
        }
        settle(&root, result.is_ok(), fell).await;
        if let Err(e) = result {
            let _ = fs::write(dir.join("error.txt"), e).await;
        }
        *ACTIVE.lock().unwrap() = None;
    });
    Ok(Json(json!({"ticket":ticket})).into_response())
}
pub async fn stop(Id(id): Id<String>) -> ApiResult {
    if jobs::request_stop(&id) {return Ok(Json(json!({"ok":true})).into_response());}
    let active = ACTIVE.lock().unwrap();
    let (_, c) = active
        .as_ref()
        .filter(|(k, _)| k == &id)
        .ok_or_else(|| bad("此鏡沒有執行中的任務"))?;
    c.cancel();
    Ok(Json(json!({"ok":true})).into_response())
}
pub async fn result(State(app): State<Shared>, Id(id): Id<String>) -> ApiResult {
    if !ticket_ok(&id) {
        return Err(bad("工作識別碼無效"));
    }
    let dir = app.paths.data.join("film-tela").join(&id);
    if let Ok(f) = fs::File::open(dir.join("result.mp4")).await {
        return Ok((
            [("content-type", "video/mp4")],
            Body::from_stream(ReaderStream::new(f)),
        )
            .into_response());
    }
    if jobs::is_pending(&id) || ACTIVE
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|(k, _)| k == &id)
    {
        return Ok((axum::http::StatusCode::ACCEPTED, "拍攝中").into_response());
    }
    Err(bad(fs::read_to_string(dir.join("error.txt"))
        .await
        .unwrap_or_else(|_| "任務中斷或不存在".into())))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Shot {
        serde_json::from_value(json!({"ticket":"50b8c38d-14c3-42c8-8ea4-b1f2c7b1f0b1",
            "prompt":"shore","seed":0,"frames":124,"size":"960x544","steps":8,"spark":true,"budget":5500,
            "first":"h3_90f9b8c2dc2a.png","refs":[],"motion":[]})).unwrap()
    }
    #[test]
    fn bounds_and_media() {
        let mut s = sample();
        assert!(s.validate().is_ok());
        s.motion = vec!["h3_abc.png".into(); 22];
        assert!(s.validate().is_err());
        s.first = None;
        assert!(s.validate().is_ok());
        s.motion.pop();
        assert!(s.validate().is_err());
        for n in [
            "../h3_abc.png",
            "h3_a.png/other",
            "h3_a.png:ref",
            "h3_.png",
            "http://host/img.png",
        ] {
            assert!(!picture(n));
        }
        assert!(!ticket_ok("../"));
    }
    fn shot(extra: serde_json::Value) -> Shot {
        let mut v = serde_json::to_value(sample()).unwrap();
        v["first"] = json!(null);
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        serde_json::from_value(v).unwrap()
    }
    fn tuned(tune: serde_json::Value) -> Shot {
        shot(json!({"tune":tune}))
    }
    fn fake_kit(loras: &[&str]) -> Kit {
        Kit { checkpoint: "M/int8/eros-v1-int4.safetensors".into(), precision: crate::tela::catalog::Precision::Int4, text: "M/text.safetensors".into(), loras: loras.iter().map(|l| l.to_string()).collect() }
    }
    fn args(s: &Shot) -> Vec<String> {
        [engine_args(s, &fake_kit(&[]), "5500mb"), shot_args(s, Path::new("in"))].concat()
    }
    /// 旗標後面的值（同一個旗標可以有好幾個）
    fn after(a: &[String], flag: &str) -> Vec<String> {
        a.windows(2).filter(|w| w[0] == flag).map(|w| w[1].clone()).collect()
    }
    fn pic(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("h3_{i:02x}ab.png")).collect()
    }
    #[test]
    fn pose_long_shot_rules() {
        let pins = [0, 170, 323, 459, 612, 782, 952, 1105, 1224, 1449];
        let long = |extra: serde_json::Value| {
            let mut v = json!({"refs":pic(10),"pins":pins,"frames":1450,"silent":true});
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            shot(v)
        };
        let ok = long(json!({}));
        assert!(ok.validate().is_ok(), "潮汐的十姿勢配置要能過");
        assert_eq!(after(&args(&ok), "--pins"), ["0,170,323,459,612,782,952,1105,1224,1449"]);
        assert!(long(json!({"frames":1433})).validate().is_err(), "最後一個釘格超出片長");
        assert!(long(json!({"pins":[5, 3, null, 459, 612, null, 952, 1105, 1224, 0]})).validate().is_ok(), "順序不限，也可以不釘");
        assert!(long(json!({"pins":[5, 5, null, 459, 612, null, 952, 1105, 1224, 0]})).validate().is_err(), "格號不能重複");
        assert!(long(json!({"pins":[0, 1]})).validate().is_err(), "張數和格數要一樣多");
        let first = "h3_90f9b8c2dc2a.png";
        assert!(long(json!({"first":first})).validate().is_err(), "第 0 格撞到首幀");
        assert!(long(json!({"last":first})).validate().is_err(), "最後一格撞到尾幀");
        assert!(shot(json!({"first":first,"last":first,"refs":pic(2),"pins":[1,122]})).validate().is_ok(), "不相撞就能並用");
        assert!(shot(json!({"refs":pic(64)})).validate().is_ok());
        assert!(shot(json!({"refs":pic(65)})).validate().is_err());
    }
    #[test]
    fn unpinned_pictures() {
        let s = shot(json!({"refs":pic(3),"pins":[7,null,0]}));
        assert_eq!(after(&args(&s), "--pins"), ["7,none,0"]);
        assert_eq!(after(&args(&s), "--ref").len(), 3);
        let s = shot(json!({"refs":pic(2),"pins":[null,null]}));
        assert!(s.validate().is_ok() && after(&args(&s), "--pins").is_empty(), "全部不釘時 Tela 要求省略 --pins");
    }
    #[test]
    fn output_limits() {
        for (field, good, bad) in [
            ("frames", vec![json!(22), json!(362), json!(379), json!(2164), json!(143_995)], vec![json!(0), json!(5), json!(21), json!(123), json!(363), json!(144_012)]),
            ("size", vec![json!("128x8192"), json!("448x800")], vec![json!("--help"), json!("96x128"), json!("130x128"), json!("8224x128")]),
            ("steps", vec![json!(1), json!(200)], vec![json!(0), json!(201)]),
            ("budget", vec![json!(0), json!(1000), json!(1_048_576)], vec![json!(1), json!(999), json!(1_048_577)]),
            ("keep", vec![json!(1), json!(124)], vec![json!(0), json!(125)]),
            ("prompt", vec![json!("a".repeat(200_000))], vec![json!("a".repeat(200_001)), json!(" "), json!("a\0b")]),
            ("checkpoint", vec![json!("10Eros_Max_8stepTurbo_v1.0_hybrid-int8_HQ.safetensors")], vec![json!("../x.safetensors"), json!("-x.safetensors")]),
        ] {
            for v in good {
                assert!(shot(json!({field:v})).validate().is_ok(), "{field}");
            }
            for v in bad {
                assert!(shot(json!({field:v})).validate().is_err(), "{field}");
            }
        }
        let motion = vec!["h3_abc.png"; 22];
        assert!(shot(json!({"motion":motion,"frames":22})).validate().is_err(), "只剩重疊，沒有新畫面");
        assert!(shot(json!({"motion":motion,"frames":39,"keep":17,"silent":true})).validate().is_ok());
        assert!(shot(json!({"motion":motion,"frames":39,"keep":18})).validate().is_err());
    }
    #[test]
    fn windows_follow_length_or_user() {
        let flags = ["--window-frames", "--window-overlap", "--window-blend", "--window-rope"];
        let get = |s: &Shot| flags.map(|f| after(&args(s), f).join(""));
        assert_eq!(get(&shot(json!({"frames":362}))), ["", "", "", ""]);
        assert_eq!(get(&shot(json!({"frames":379}))), ["362", "90", "warmup:4:22", "local"], "沒有姿勢圖也要自動分窗");
        assert_eq!(get(&shot(json!({"frames":1450,"tune":{"window":{"frames":0}}}))), ["", "", "", ""]);
        let own = json!({"frames":1450,"tune":{"window":{"frames":243,"overlap":56,"blend":"pin:2","rope":"global"}}});
        assert_eq!(get(&shot(own)), ["243", "56", "pin:2", "global"]);
        for w in [json!({"blend":"--name"}), json!({"rope":"../x"}), json!({"frames":144_001})] {
            assert!(tuned(json!({"window":w})).validate().is_err(), "{w}");
        }
    }
    #[test]
    fn old_request_builds_equivalent_arguments() {
        let mut s = sample();
        s.last = Some("h3_ab.png".into());
        s.refs = pic(2);
        let input = |n: &str| Path::new("in").join(n).to_string_lossy().into_owned();
        let (first, last, a, b) = (input("h3_90f9b8c2dc2a.png"), input("h3_ab.png"), input("h3_00ab.png"), input("h3_01ab.png"));
        // 舊版 render() 寫死的那一組，順序不影響 Tela
        let old = [
            ("--checkpoint", "M/int8/eros-v1-int4.safetensors"), ("--quant", "text=w4a8"), ("--quant", "dit=w4a8"), ("--text-encoder", "M/text.safetensors"),
            ("--vram-budget", "5500mb"), ("--preload-codecs", "off"), ("--sampler", "lcm"), ("--shift", "12/2"), ("--cfg", "1"), ("--steps", "8"),
            ("--spark", "on"), ("--crf", "16"), ("--pix-fmt", "yuv420p"), ("--size", "960x544"), ("--frames", "124"), ("--seed", "0"),
            ("--audio", "generate"), ("--prompt", "@prompt.txt"), ("--lora", "none"), ("--first-frame", &first), ("--last-frame", &last), ("--ref", &a), ("--ref", &b),
        ];
        let mut want: Vec<(String, String)> = old.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let now = args(&s);
        assert_eq!(now[0], "--offline");
        let mut got: Vec<(String, String)> = now[1..].chunks(2).map(|c| (c[0].clone(), c[1].clone())).collect();
        want.sort();
        got.sort();
        assert_eq!(got, want);
        s.first = None;
        s.motion = vec!["h3_abc.png".into(); 22];
        assert_eq!(after(&args(&s), "--extend"), ["tail.mp4:22:no-audio"]);
        assert!(serde_json::to_value(&s).unwrap().get("tune").is_none(), "舊單重新存檔不多出新欄位");
    }
    #[test]
    fn tune_overrides_defaults() {
        let s = shot(json!({"silent":true,"tune":{"sampler":"euler","shift":"7.5/3","cfg":2.5,"negative":"模糊","quant":"bf16","text_encoder":"y.safetensors","crf":0,"spectral":"on",
            "extra":[["--spark-topk","0.3"],["--strict-fastpath",""],["--pix-fmt","yuv444p"],["--knots","1.0,0.5,0.0"]]}}));
        assert!(s.validate().is_ok());
        let a = args(&s);
        for (f, v) in [("--sampler", "euler"), ("--shift", "7.5/3"), ("--cfg", "2.5"), ("--prompt-neg", "@negative.txt"), ("--crf", "0"), ("--spectral", "on"),
            ("--audio", "none"), ("--spark-topk", "0.3"), ("--strict-fastpath", "--pix-fmt"), ("--pix-fmt", "yuv444p")] {
            assert_eq!(after(&a, f), [v], "{f}");
        }
        assert_eq!(after(&a, "--quant"), ["text=auto", "dit=bf16"], "自訂文字編碼器沒指定載入方式就讓 Tela 判斷");
        assert!(after(&a, "--steps").is_empty(), "--knots 和 --steps 不能並用");
        assert!(!a.iter().any(|x| x.contains("模糊") || x.contains("shore")), "提示詞不放命令列");
        for bad in [json!({"sampler":"lcm --name x"}), json!({"sampler":"--name"}), json!({"shift":"12"}), json!({"shift":"a/2"}), json!({"shift":"-1/2"}), json!({"cfg":101}),
            json!({"cfg":1.5}), json!({"cfg":3,"negative":"  "}), json!({"negative":"a".repeat(24001)}), json!({"quant":"int8,x"}), json!({"text_encoder":"../y.safetensors"}),
            json!({"text_quant":"W4"}), json!({"crf":52}), json!({"spectral":"/x"})] {
            assert!(tuned(bad.clone()).validate().is_err(), "{bad}");
        }
    }
    #[test]
    fn custom_flags_cannot_escape() {
        for (flag, value) in [("--spark-topk", "0.3"), ("--brand-new-flag2", ""), ("--quant", "attn=fp8"), ("--step-cache-alpha", "-0.15"), ("--refmod", "臉部:0.8:2"),
            ("--latent-upscaler", "none:denoise=0.3:steps=2"), ("--upscaler", "relayvsr:x2:detail=0.5"), ("--guidance", "zero-star,apg:0.5")] {
            assert!(tuned(json!({"extra":[[flag,value]]})).validate().is_ok(), "{flag} {value}");
        }
        for flag in ["-o", "--o", "spark", "--Spark", "--spark=on", "--spark topk", "--", "---x", "--9a", "--output", "--out", "--prompt", "--prompt-neg", "--offline", "--checkpoint",
            "--model", "--text-encoder", "--size", "--width", "--frames", "--seconds", "--seed", "--steps", "--ref", "--input", "--pins", "--first-frame", "--last-frame",
            "--extend", "--lora", "--vram-budget", "--audio", "--window-frames", "--window-anything", "--name", "--save-request", "--save-anything", "--capture-hessians",
            "--spill-dir", "--cache-dir", "--models", "--api-key", "--api-key-file", "--stop-after-step", "--stop-preview", "--metadata", "--from", "--request", "--shots",
            "--guides", "--reset", "--dry-run", "--ffmpeg", "--listen"] {
            assert!(tuned(json!({"extra":[[flag,""]]})).validate().is_err(), "{flag}");
        }
        for value in ["C:\\x", "C:/x", "c:x", "/etc/passwd", "..", "a/../b", "@secret.txt", "a\nb", "--name", "-o", "~/x", "relayvsr:vae=C:/x", "x:/y", "vae=/y", "https://evil.example/x", " 1", &"a".repeat(201)] {
            assert!(tuned(json!({"extra":[["--dial",value]]})).validate().is_err(), "{value}");
        }
    }
    #[test]
    fn automatic_budget() {
        const MIB: u64 = 1024 * 1024;
        let card = |total: u64, used: u64| auto_budget(Some((total * MIB, used * MIB)));
        assert_eq!(card(12282, 0), "10200mb");
        assert_eq!(card(12282, 1503), "10200mb");
        assert_eq!(card(12282, 6000), "5700mb", "別的程式佔著就讓出來");
        assert_eq!(card(12282, 12000), "auto");
        assert_eq!(auto_budget(None), "auto");
    }
    #[test]
    fn active_shot_blocks_update() {
        *ACTIVE.lock().unwrap() = Some(("測試".into(), CancellationToken::new()));
        let reason = busy_reason();
        *ACTIVE.lock().unwrap() = None;
        assert!(reason.is_some_and(|r| r.contains("影片拍攝中")));
        assert!(!shooting());
    }
    #[test]
    fn long_films_get_longer_limits() {
        assert_eq!(time_limit(7200, &sample()).as_secs(), 7200);
        assert_eq!(time_limit(7200, &shot(json!({"frames":2164,"keep":2160}))).as_secs(), 16200);
        assert_eq!(time_limit(14400, &shot(json!({"frames":1450}))).as_secs(), 14400);
    }
    #[test]
    fn only_plain_shots_can_blame_the_engine() {
        assert!(blame_engine(&sample()));
        assert!(!blame_engine(&tuned(json!({"extra":[["--spark-topk","7"]]}))));
        assert!(!blame_engine(&shot(json!({"loras":[{"name":"a.safetensors"}]}))));
    }
    #[test]
    fn kit_finds_files_in_either_root() {
        let d = tempfile::tempdir().unwrap();
        let (root, models) = (d.path().join("tela"), d.path().join("models"));
        let put = |p: PathBuf| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        };
        crate::tela::catalog::fixture(&root.join("models/diffusion_models/other-int8.safetensors"),"I8");
        put(models.join("tela/text_encoders").join(TEXT));
        put(d.path().join("loras/a.safetensors"));
        let s = shot(json!({"loras":[{"name":"a.safetensors","strength":0.5,"mode":"fold"}]}));
        let k = kit(&root, &models, &[d.path().join("loras")], &s, "other-int8.safetensors").unwrap();
        assert!(Path::new(&k.checkpoint).is_absolute() && Path::new(&k.checkpoint).is_file() && Path::new(&k.text).is_file());
        assert!(k.loras[0].ends_with("a.safetensors:0.5:fold"));
        assert!(after(&engine_args(&s, &k, "auto"), "--quant").contains(&"dit=int8".to_string()));
        assert!(kit(&root, &models, &[], &sample(), "gone.safetensors").is_err_and(|e| e.contains("gone.safetensors")));
    }
    #[test]
    fn choosing_the_default_model() {
        let d = tempfile::tempdir().unwrap();
        let (root, models) = (d.path().join("tela"), d.path().join("models"));
        let dir = models.join("tela/diffusion_models");
        std::fs::create_dir_all(&dir).unwrap();
        crate::tela::catalog::fixture(&dir.join("a.safetensors"), "BF16");
        crate::tela::catalog::fixture(&dir.join(CHECKPOINT), "I8");
        std::fs::write(dir.join("broken.safetensors"), b"x").unwrap();
        assert!(set_model(&root, &models, "broken.safetensors").is_err());
        set_model(&root, &models, "a.safetensors").unwrap();
        assert_eq!(crate::tela::default_model(&root, &models), "a.safetensors");
        for bad in ["gone.safetensors", "../a.safetensors", "sub/a.safetensors"] {
            assert!(set_model(&root, &models, bad).is_err());
        }
        set_model(&root, &models, "").unwrap();
        assert_eq!(crate::tela::default_model(&root, &models), CHECKPOINT);
    }
    #[test]
    fn trim_combines_head_and_tail() {
        let motion = vec!["h3_abc.png"; 22];
        let f = |v| trim_filter(&shot(v));
        assert_eq!(f(json!({})), None);
        assert_eq!(f(json!({"keep":124})), None, "剛好全留就不重新編碼");
        assert_eq!(f(json!({"keep":120,"silent":true})).unwrap(), "[0:v]trim=start_frame=0:end_frame=120,setpts=PTS-STARTPTS[v]");
        assert_eq!(f(json!({"motion":motion,"silent":true})).unwrap(), "[0:v]trim=start_frame=22:end_frame=124,setpts=PTS-STARTPTS[v]");
        assert_eq!(f(json!({"motion":motion,"keep":96})).unwrap(),
            "[0:v]trim=start_frame=22:end_frame=118,setpts=PTS-STARTPTS[v];[0:a]aresample=48000,atrim=start_sample=44000:end_sample=236000,asetpts=PTS-STARTPTS[a]");
    }
    #[tokio::test]
    async fn trims_synthetic_clip() {
        let tools = crate::studio::tools(Path::new("沒有這裡"));
        let (Some(ff), Some(probe)) = (tools.ffmpeg, tools.ffprobe) else { return };
        let d = tempfile::tempdir().unwrap();
        for (extra, frames, seconds) in [
            (json!({"motion":vec!["h3_abc.png"; 22],"frames":56,"keep":24}), 24, Some(1.0)),
            (json!({"motion":vec!["h3_abc.png"; 22],"frames":56,"silent":true}), 34, None),
            (json!({"frames":56,"keep":48,"silent":true}), 48, None),
            (json!({"frames":56,"keep":48}), 48, Some(2.0)),
        ] {
            let s = shot(extra);
            let mut c = cmd(&ff, d.path());
            c.args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc=s=64x64:r=24:d=2.3333333"]);
            if !s.silent {
                c.args(["-f", "lavfi", "-i", "sine=r=48000:d=2.3333333", "-c:a", "aac"]);
            }
            run(c.args(["-frames:v", "56", "-pix_fmt", "yuv420p", "raw.mp4"]), "合成測試片").await.unwrap();
            trim(&ff, d.path(), "raw.mp4", &s).await.unwrap();
            let out = Command::new(&probe).current_dir(d.path())
                .args(["-v", "error", "-count_frames", "-show_entries", "stream=codec_type,nb_read_frames,duration", "-of", "json", "raw.mp4"]).output().await.unwrap();
            let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            let streams = v["streams"].as_array().unwrap();
            assert_eq!(streams[0]["nb_read_frames"], frames.to_string());
            assert_eq!(streams.len(), 1 + usize::from(seconds.is_some()));
            if let Some(t) = seconds {
                let got: f64 = streams[1]["duration"].as_str().unwrap().parse().unwrap();
                assert!((got - t).abs() < 0.03, "音訊 {got} 秒，要 {t} 秒");
            }
        }
    }
    /// 真的 Tela 認不認得組出來的參數；只驗參數、不載入模型。PD_TELA_ROOT＝Tela 根，PD_COMFY_MODELS＝ComfyUI models
    #[test]
    #[ignore]
    fn real_tela_accepts_arguments() {
        let (root, models) = (PathBuf::from(std::env::var_os("PD_TELA_ROOT").unwrap()), PathBuf::from(std::env::var_os("PD_COMFY_MODELS").unwrap()));
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("prompt.txt"), "紙船漂過池塘").unwrap();
        std::fs::write(d.path().join("negative.txt"), "模糊").unwrap();
        for n in pic(3).iter().chain([&"tail.mp4".to_string()]) {
            std::fs::write(d.path().join(n), b"x").unwrap();
        }
        let dry = |s: &Shot, base: &str, budget: &str| {
            s.validate().unwrap();
            let k = kit(&root, &models, &[], s, base).unwrap();
            let mut c = std::process::Command::new(crate::tela::exe(&root));
            c.current_dir(d.path()).env("TELA_CACHE", d.path().join("cache")).envs(crate::tela::model_env(&root, &models));
            let out = c.arg("render").args(engine_args(s, &k, budget)).args(shot_args(s, d.path())).args(["-o", "raw.mp4", "--dry-run"]).output().unwrap();
            (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
        };
        for base in crate::tela::installed(&root, &models) {
            for (extra, budget) in [
                (json!({}), "10200mb"),
                (json!({"frames":2164,"keep":2160,"silent":true,"refs":pic(3),"pins":[0,null,612]}), "auto"),
                (json!({"motion":vec!["h3_abc.png"; 22],"frames":379,"silent":true}), "auto"),
                (json!({"first":"h3_00ab.png","last":"h3_01ab.png","refs":["h3_02ab.png"],"pins":[60]}), "1000mb"),
                (json!({"tune":{"sampler":"euler","shift":"12/3","cfg":3.5,"negative":"模糊","text_quant":"auto","crf":0,"extra":[["--spark-topk","0.3"],["--strict-fastpath",""],["--knots","1.0,0.5,0.0"]]}}), "auto"),
                (json!({"tune":{"spectral":"on"}}), "auto"),
            ] {
                let (ok, text) = dry(&shot(extra.clone()), &base, budget);
                assert!(ok, "{base} {extra}：{text}");
            }
        }
        let base = crate::tela::default_model(&root, &models);
        let s = tuned(json!({"extra":[["--spark-topk","7"]]}));
        let (ok, text) = dry(&s, &base, "auto");
        assert!(!ok && useful_line(&text, &s) == Some("tela: spark-topk=7: must be in (0, 1)"), "{text}");
        let s = tuned(json!({"extra":[["--no-such-flag","7"]]}));
        let (ok, text) = dry(&s, &base, "auto");
        assert!(!ok && useful_line(&text, &s) == Some("tela: unknown option 'no-such-flag'"), "{text}");
        let flags = crate::tela::flags(&root);
        assert!(flags.len() > 80 && flags.iter().any(|f| f == "--spark-topk" || f == "--spark") && !flags.iter().any(|f| f == "--listen"), "{flags:?}");
    }
    #[test]
    fn int4_removal_is_scoped_and_reversible() {
        let dir = tempfile::tempdir().unwrap();
        let models = dir.path();
        let d = models.join("tela/diffusion_models");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(CHECKPOINT), b"int4").unwrap();
        std::fs::write(d.join("other.safetensors"), b"other").unwrap();
        let backup = remove_int4(models).unwrap();
        assert_eq!(std::fs::read(backup).unwrap(), b"int4");
        assert!(remove_int4(models).is_err());
        assert!(d.join("other.safetensors").exists());
    }

    #[test]
    fn error_lines_keep_flags_but_hide_prompt_and_keys() {
        let d = tempfile::tempdir().unwrap();
        let s = shot(json!({"prompt":"紙船漂過池塘，水面有細雨和倒影，鏡頭慢慢拉遠","tune":{"cfg":3,"negative":"watermark, blurry and shaky footage"},
            "loras":[{"name":"style.safetensors"}]}));
        let show = |log: &str| {
            std::fs::write(d.path().join("render.log"), log).unwrap();
            render_error(d.path(), "render.log", "exit 1".into(), &s)
        };
        let flag = "tela: cfg: --cfg > 1.0 requires a non-empty --prompt-neg (negative prompt)";
        assert!(show(flag).contains(flag));
        assert!(show("tela: decoded frames: needs 0.06 GiB host RAM, only 0.01 GiB headroom").starts_with("系統記憶體不足"));
        assert!(show("tela: ref-tokens: --ref-tokens codec requires the CodecOPSD LoRA").contains("CodecOPSD"));
        assert!(show("tela: unknown option 'bogus'\nusage: tela render [--x]\nenv: invalid --help text").contains("'bogus'"));
        let m = show("error: unsupported LoRA rank\nerror: prompt hidden\nerror: api_key hidden");
        assert!(m.contains("unsupported LoRA rank") && m.contains("style.safetensors") && !m.contains("hidden"), "{m}");
        for leak in ["tela: invalid --prompt '紙船漂過池塘，水面有細雨和倒影，鏡頭慢慢拉遠'", "error: cannot encode: 水面有細雨和倒影，鏡頭慢慢…", "tela: --prompt-neg failed: blurry and shaky foo",
            "tela: --api-key abcdef invalid", "error: HF_TOKEN=abcdef invalid", "error: cannot fetch https://host/x?key=abcdef"] {
            assert!(show(leak).starts_with("exit 1"), "{leak}");
        }
    }

    #[test]
    fn validates_and_formats_loras() {
        let mut s = sample();
        s.loras = vec![LoraSpec { name: "h3/style_a.safetensors".into(), strength: 0.75, mode: None }];
        assert!(s.validate().is_ok());
        assert_eq!(lora_arg(Path::new("F:\\loras\\style_a.safetensors"), 0.75, None), "F:\\loras\\style_a.safetensors:0.75:branch");
        assert_eq!(lora_arg(Path::new("a.safetensors"), 1.0, Some("ref")), "a.safetensors:1:ref");
        assert_eq!(lora_arg(Path::new("中文 路徑/sub/a.safetensors"), -0.625, None), "中文 路徑/sub/a.safetensors:-0.625:branch");
        for bad_name in ["", "../a.safetensors", "/abs.safetensors", "a.safetensors:1:ref", "not_a_lora.txt"] {
            s.loras = vec![LoraSpec { name: bad_name.into(), strength: 1.0, mode: None }];
            assert!(s.validate().is_err(), "{bad_name}");
        }
        let one = |strength: f64, mode: Option<&str>| LoraSpec { name: "ok.safetensors".into(), strength, mode: mode.map(Into::into) };
        for (loras, ok) in [
            (vec![one(-10.0, Some("fold")), one(10.0, Some("branch"))], true),
            (vec![one(10.5, None)], false),
            (vec![one(1.0, Some("ref:x"))], false),
            (vec![one(1.0, None); 32], true),
            (vec![one(1.0, None); 33], false),
        ] {
            s.loras = loras;
            assert_eq!(s.validate().is_ok(), ok, "{:?}", s.loras);
        }
    }
}
