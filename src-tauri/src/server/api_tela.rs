//! 本機 Tela。只有服務端能選擇程式與模型來源，瀏覽器只提供拍攝資料。
//! 引擎的位置、版本、官方更新規則在 crate::tela；這裡管拍攝、引擎按鈕和背景下載換版。
#[path = "film_jobs.rs"]
pub(super) mod jobs;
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
fn note(s: impl Into<String>) {
    *NOTE.lock().unwrap() = Some(s.into());
}
/// 引擎狀態（導演台顯示用）；開著自動更新、超過一天沒問官方就在背景問，有新版且閒置就換上
async fn status(app: &Shared) -> serde_json::Value {
    let (root, models) = (root(app), models(app));
    let (r, m) = (root.clone(), models.clone());
    let (mut needs,st)=blocking(move || (crate::tela::missing(&r,&m),crate::tela::load(&r))).await;
    if crate::studio::tools(&app.paths.data).ffmpeg.is_none() {
        needs.push("FFmpeg".into())
    }
    let installed = crate::tela::exe(&root).is_file();
    if st.auto && installed && now().saturating_sub(st.checked) > crate::tela::CHECK_EVERY {
        check_later(root.clone(), true);
    }
    let newer = st.latest.as_ref().filter(|l| installed && st.version.as_deref().is_some_and(|v| crate::tela::newer(&l.tag, v)));
    json!({"available":needs.is_empty(),"missing":needs,"model":CHECKPOINT,"busy":ACTIVE.lock().unwrap().is_some(),"pack":"tela",
        "managed_int4":models.join("tela/diffusion_models").join(CHECKPOINT).is_file(),
        "engine":{"installed":installed,"version":st.version,"previous":st.previous,"verified":st.verified,"auto":st.auto,
            "latest":st.latest.as_ref().map(|l| &l.tag),"update":newer.map(|l| &l.tag),"skip":st.skip,"pin":crate::tela::PIN_TAG,
            "task":ENGINE.lock().unwrap().clone(),"note":NOTE.lock().unwrap().clone()}})
}
pub async fn catalog(State(app):State<Shared>) -> ApiResult {
    let mut roots=app.paths.lora_roots();
    roots.push(root(&app).join("models/loras"));
    let (h3,all)=blocking(move ||scan_loras(&roots)).await;
    Ok(Json(json!({"h3_loras":h3,"loras":all})).into_response())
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
/// 導演台的引擎按鈕：install（裝精靈同一版）、update（換官方最新版）、rollback（退回上一版）、check（現在問官方）、auto（開關自動更新）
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
            start(root, crate::tela::pinned(), "安裝").map_err(bad)?;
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
        _ => return Err(bad("action 要是 remove_int4、install、update、rollback、check 或 auto")),
    }
    Ok(Json(status(&app).await).into_response())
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
    motion: Vec<String>,
    #[serde(default)]
    loras: Vec<LoraSpec>,
}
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
fn resolve_loras(roots: &[PathBuf], loras: &[LoraSpec]) -> Result<Vec<(PathBuf, f64)>, String> {
    let mut out = Vec::with_capacity(loras.len());
    for l in loras {
        let found = roots
            .iter()
            .filter_map(|r| crate::comfy::join_inside(r, l.name.trim()))
            .find(|p| p.is_file());
        let Some(path) = found else {
            return Err(format!("找不到影片 LoRA：{}", l.name));
        };
        out.push((path, l.strength));
    }
    Ok(out)
}
fn lora_arg(path: &Path, strength: f64) -> String {
    let s = format!("{strength:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    let s = if s == "-0" || s.is_empty() { "0" } else { s };
    // Both render and serve use pre-quantized H3 W4A8. Tela defaults to
    // :fold, which its self-contained 4-bit loader rejects.
    format!("{}:{s}:branch", path.display())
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
    fn inputs(&self) -> impl Iterator<Item = &String> {
        self.first
            .iter()
            .chain(&self.last)
            .chain(&self.refs)
            .chain(&self.motion)
    }
    fn validate(&self) -> Result<(), String> {
        if !ticket_ok(&self.ticket)
            || self.prompt.trim().is_empty()
            || self.prompt.len() > 24000
            || self.prompt.contains('\0')
        {
            return Err("提示詞或工作識別碼無效".into());
        }
        if !jobs::valid_size(&self.size) || !(4..=16).contains(&self.steps)
            || !(3000..=24000).contains(&self.budget)
            || !(39..=362).contains(&self.frames)
            || !(self.frames - 5).is_multiple_of(17)
        {
            return Err("Tela 尺寸、格數、步數或顯存預算不符".into());
        }
        if self.refs.len() > 2
            || !matches!(self.motion.len(), 0 | 22)
            || (!self.motion.is_empty() && self.first.is_some())
            || self.inputs().any(|f| !picture(f))
            || self.motion.iter().any(|f| !f.ends_with(".png"))
        {
            return Err("首幀、參考圖或接續畫面無效".into());
        }
        if self.loras.len() > 8
            || self
                .loras
                .iter()
                .any(|l| !lora_name_ok(&l.name) || !l.strength.is_finite() || !(-2.0..=2.0).contains(&l.strength))
        {
            return Err("影片 LoRA 名稱或強度無效（最多 8 顆，強度 -2～2）".into());
        }
        Ok(())
    }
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
async fn run(c: &mut Command, stage: &str) -> Result<(), String> {
    let r = c
        .status()
        .await
        .map_err(|e| format!("{stage} 無法啟動：{e}"))?;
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
    loras: &'a [(PathBuf, f64)],
}
fn render_error(dir: &Path, log: &str, fallback: String, loras: &[LoraSpec]) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let mut buf = Vec::new();
    if let Ok(mut f) = std::fs::File::open(dir.join(log)) {
        let offset = f.metadata().map_or(0, |m| m.len().saturating_sub(16384));
        if f.seek(SeekFrom::Start(offset)).is_ok() {
            let _ = f.take(16384).read_to_end(&mut buf);
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let detail = text.lines().rev().find(|line| {
        let l = line.to_ascii_lowercase();
        !["token", "api_key", "authorization", "prompt", "http://", "https://", "bearer", "password"].iter().any(|s| l.contains(s))
            && ["error", "failed", "invalid", "unsupported", "not supported", "not found", "cannot", "mismatch", "out of memory", "exception"].iter().any(|s| l.contains(s))
    });
    let selected = loras.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join("、");
    let mut msg = match detail {
        Some(line) => format!("Tela 拍攝失敗（{log}）：{}", line.trim().chars().filter(|c| !c.is_control()).take(400).collect::<String>()),
        None => fallback,
    };
    if !selected.is_empty() {
        msg.push_str(&format!("。本次 LoRA：{selected}"));
    }
    msg
}

async fn render(job: &RenderJob<'_>) -> Result<(), String> {
    let (root, models, dir, input, ff, s, resolved_loras) = (
        job.root, job.models, job.dir, job.input, job.ff, job.shot, job.loras,
    );
    let tmp = tempfile::Builder::new()
        .prefix("media-")
        .tempdir_in(dir)
        .map_err(|e| e.to_string())?;
    let wd = tmp.path();
    let log = std::fs::File::create(dir.join("render.log")).map_err(|e| e.to_string())?;
    let file = |f: &String| input.join(f);
    if !s.motion.is_empty() {
        for (i, f) in s.motion.iter().enumerate() {
            fs::copy(file(f), wd.join(format!("f{i:02}.png")))
                .await
                .map_err(|e| e.to_string())?;
        }
        run(
            cmd(ff, wd).args([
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
    }
    let mut c = cmd(&crate::tela::exe(root), wd);
    for (k, v) in crate::tela::model_env(root, models) {
        c.env(k, v);
    }
    c.env("TEMP", wd)
        .env("TMP", wd)
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log)
        .args([
            "render",
            "--offline",
            "--checkpoint",
            CHECKPOINT,
            "--quant",
            "dit=w4a8",
            "--quant",
            "text=w4a8",
            "--text-encoder",
            TEXT,
            "--vram-budget",
            &format!("{}mb", s.budget),
            "--preload-codecs",
            "off",
            "--sampler",
            "lcm",
            "--shift",
            "12/2",
            "--cfg",
            "1",
            "--steps",
            &s.steps.to_string(),
            "--spark",
            if s.spark { "on" } else { "off" },
            "--crf",
            "16",
            "--pix-fmt",
            "yuv420p",
            "--size",
            &s.size,
            "--frames",
            &s.frames.to_string(),
            "--seed",
            &s.seed.to_string(),
            "--audio",
            "generate",
            "--prompt",
            "@prompt.txt",
        ]);
    if resolved_loras.is_empty() {
        c.args(["--lora", "none"]);
    } else {
        for (p, st) in resolved_loras {
            c.arg("--lora").arg(lora_arg(p, *st));
        }
    }
    fs::write(wd.join("prompt.txt"), &s.prompt)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(f) = &s.first {
        c.arg("--first-frame").arg(file(f));
    }
    if !s.motion.is_empty() {
        c.args(["--extend", "tail.mp4:22:no-audio"]);
    }
    if let Some(f) = &s.last {
        c.arg("--last-frame").arg(file(f));
    }
    for f in &s.refs {
        c.arg("--ref").arg(file(f));
    }
    run(c.args(["-o", "raw.mp4"]), "Tela 拍攝").await
        .map_err(|e| render_error(dir, "render.log", e, &s.loras))?;
    let mut output = wd.join("raw.mp4");
    if !s.motion.is_empty() {
        let filter=format!("[0:v]trim=start_frame=22:end_frame={},setpts=PTS-STARTPTS[v];[0:a]aresample=48000,atrim=start_sample=44000:end_sample={},asetpts=PTS-STARTPTS[a]",s.frames,s.frames*2000);
        run(
            cmd(ff, wd).args([
                "-v",
                "error",
                "-i",
                "raw.mp4",
                "-filter_complex",
                &filter,
                "-map",
                "[v]",
                "-map",
                "[a]",
                "-c:v",
                "libx264",
                "-crf",
                "14",
                "-c:a",
                "aac",
                "clip.mp4",
            ]),
            "裁切重疊",
        )
        .await?;
        output = wd.join("clip.mp4");
    }
    fs::rename(output, dir.join("result.mp4"))
        .await
        .map_err(|e| e.to_string())
}
/// 拍一次（可以停、最多兩小時）
async fn take(job: &RenderJob<'_>, cancel: &CancellationToken) -> Result<(), String> {
    tokio::select! {
        _ = cancel.cancelled() => Err("拍攝已停止".into()),
        _ = tokio::time::sleep(Duration::from_secs(7200)) => Err("拍攝逾時".into()),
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
    if !crate::tela::missing(&root, &models).is_empty() {
        return Err(bad("缺少 Tela 或模型"));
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
    let resolved_loras = resolve_loras(&lora_roots, &s.loras).map_err(bad)?;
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
            loras: &resolved_loras,
        };
        let mut result = take(&job, &cancel).await;
        // 自動換上的新版還沒拍成功過就失敗：退回上一版重拍一次。舊版成功＝新版跟模型不相容（留在 skip），舊版也失敗＝不是版本的問題
        let mut fell = None;
        if result.is_err() && resolved_loras.is_empty() && !cancel.is_cancelled() {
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
    #[test]
    fn rejects_invalid_output_options() {
        let mut s = sample();
        for n in [0, 22, 123, 363] {
            s.frames = n;
            assert!(s.validate().is_err());
        }
        s.frames = 362;
        assert!(s.validate().is_ok());
        s.size = "--help".into();
        assert!(s.validate().is_err());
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
    fn reports_lora_failure_without_prompt_or_key() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("render.log"), "error: unsupported LoRA rank\nerror: prompt hidden\nerror: api_key hidden").unwrap();
        let msg = render_error(d.path(), "render.log", "exit 1".into(), &[LoraSpec { name: "style.safetensors".into(), strength: 1.0 }]);
        assert!(msg.contains("unsupported LoRA rank") && msg.contains("style.safetensors") && !msg.contains("hidden"));
    }

    #[test]
    fn validates_and_formats_loras() {
        let mut s = sample();
        s.loras = vec![LoraSpec { name: "h3/style_a.safetensors".into(), strength: 0.75 }];
        assert!(s.validate().is_ok());
        assert_eq!(lora_arg(Path::new("F:\\loras\\style_a.safetensors"), 0.75), "F:\\loras\\style_a.safetensors:0.75:branch");
        assert_eq!(lora_arg(Path::new("a.safetensors"), 1.0), "a.safetensors:1:branch");
        assert_eq!(lora_arg(Path::new("中文 路徑/sub/a.safetensors"), -0.625), "中文 路徑/sub/a.safetensors:-0.625:branch");
        for bad_name in ["", "../a.safetensors", "/abs.safetensors", "a.safetensors:1:ref", "not_a_lora.txt"] {
            s.loras = vec![LoraSpec { name: bad_name.into(), strength: 1.0 }];
            assert!(s.validate().is_err(), "{bad_name}");
        }
        s.loras = vec![LoraSpec { name: "ok.safetensors".into(), strength: 2.5 }];
        assert!(s.validate().is_err());
        s.loras = vec![LoraSpec { name: "ok.safetensors".into(), strength: 1.0 }; 9];
        assert!(s.validate().is_err());
    }
}
