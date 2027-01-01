//! 本機文字影片工作。安裝和推論都在收件後執行，舊版 ticket 仍能取片。
#[path = "film_perf.rs"]
mod perf;
use super::*;
use crate::server::{api_models, file_response};
use serde_json::Value;
use std::{collections::HashMap, sync::LazyLock, time::Instant};
const DIFF: &str = "relayvsr_x2_lightx2v_int8_convrot.safetensors";
const DEC: &str = "relayvsr_flash_vae_x2_fp32.safetensors";
const UP: &str = crate::h3::UPSCALER;
const REPO: &str =
    "https://huggingface.co/Comfy-Org/RelayVSR/resolve/202c35eb0a5bb64b7017d5a09ea9acea87b7a081";
type JobRegistry = HashMap<String, (CancellationToken, PathBuf)>;
static QUEUE: LazyLock<Mutex<JobRegistry>> = LazyLock::new(Default::default);
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
type R<T> = Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
#[derive(Serialize, Deserialize, Copy, Clone, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Fast,
    Balanced,
    Refine,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Order {
    shot: Shot,
    mode: Mode,
    #[serde(default)]
    install: bool,
    #[serde(default)]
    install_only: bool,
    #[serde(default)]
    checkpoint: Option<String>,
    #[serde(default)]
    device: Option<u16>,
    #[serde(default)]
    spectral: bool,
    #[serde(default)]
    keep: bool,
    /// 放大現成的片：draft.mp4 是上傳的原片，跳過生成直接走均衡的第二段
    #[serde(default, skip_serializing_if = "Option::is_none")]
    upscale: Option<Upscale>,
}
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
struct Upscale {
    scale: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<f32>,
}
impl Upscale {
    fn validate(self, (w, h): (u32, u32)) -> R<()> {
        if !(1.0..=4.0).contains(&self.scale) || self.scale == 1.0 {
            return Err("放大倍率要大於 1，最多 4 倍".into());
        }
        if self.detail.is_some_and(|d| !(0.0..=1.0).contains(&d)) {
            return Err("細節強度要在 0～1".into());
        }
        if w.max(h) as f32 * self.scale > 8192.0 {
            return Err(format!("{w}×{h} 放大 {} 倍會超過 8192，請選小一點的倍率", self.scale));
        }
        Ok(())
    }
    /// 2026-12-25 Tela 0.5.26 實測：x2 權重只收兩倍，其他倍率會拒絕。超過兩倍就跑兩輪，最後再縮到指定尺寸。
    fn passes(self) -> u32 {
        if self.scale > 2.0 { 2 } else { 1 }
    }
    fn resize(self) -> Option<String> {
        let ratio = self.scale / 2f32.powi(self.passes() as i32);
        (ratio != 1.0).then(|| format!("scale=round(iw*{ratio}/2)*2:round(ih*{ratio}/2)*2:flags=lanczos"))
    }
}
pub(super) fn valid_size(s: &str) -> bool {
    s.split_once('x').is_some_and(|(a, b)| {
        let ok = |x: &str| {
            x.parse::<u32>()
                .is_ok_and(|v| (128..=8192).contains(&v) && v % 32 == 0 && v.to_string() == x)
        };
        ok(a) && ok(b)
    })
}
fn path(app: &Shared, ticket: &str) -> PathBuf {
    app.paths.data.join("film-tela").join(ticket)
}
pub(super) fn has_jobs() -> bool {
    !QUEUE.lock().unwrap().is_empty()
}
pub(super) fn is_pending(id: &str) -> bool {
    QUEUE.lock().unwrap().contains_key(id)
}
pub(super) fn request_stop(id: &str) -> bool {
    if let Some((t, d)) = QUEUE.lock().unwrap().get(id) {
        // Persist user intent before acknowledging stop, even if the worker is killed during cleanup.
        if let Err(e) = std::fs::write(d.join("cancelled"), b"1") {
            eprintln!("無法記錄影片取消狀態 {id}: {e}");
        }
        t.cancel();
        true
    } else {
        false
    }
}
/// 這張單用哪顆底模：單子指定的 → 鏡頭指定的 → 目前預設
fn base_model(app: &Shared, o: &Order) -> String {
    o.checkpoint.clone().or_else(|| o.shot.checkpoint.clone()).unwrap_or_else(|| crate::tela::default_model(&root(app), &models(app)))
}
#[derive(Serialize)]
struct Asset {
    name: String,
    rel: String,
    size: u64,
    #[serde(skip)]
    url: String,
    #[serde(skip)]
    sha: Option<String>,
}
const UPSCALE: [(&str, &str); 2] = [("diffusion_models", DIFF), ("vae", DEC)];
fn assets(app: &Shared, model: &str, text: &str, mode: Mode) -> R<Vec<Asset>> {
    let mut wanted = vec![
        ("diffusion_models", model),
        ("text_encoders", text),
        ("vae", crate::tela::VAES[0]),
        ("vae", crate::tela::VAES[1]),
    ];
    match mode {
        Mode::Balanced => wanted.extend(UPSCALE),
        Mode::Refine => wanted.push(("latent_upscale_models", UP)),
        _ => {}
    }
    absent(app, &wanted)
}
/// 清單裡還沒裝的檔案和下載來源
fn absent(app: &Shared, wanted: &[(&str, &str)]) -> R<Vec<Asset>> {
    let r = root(app);
    let m = models(app);
    let mut out = vec![];
    for &(k, n) in wanted {
        if crate::tela::locate(&r, &m, k, n).is_some() {
            continue;
        }
        let mut rel = format!("tela/{k}/{n}");
        let (size, url, sha) = match n {
            DIFF => (
                5163295248,
                format!("{REPO}/{k}/{n}"),
                Some("240e75e0c17cf2845d559b25254a230ff7458f81449d7a8c5e7e3fb8275c7b3c".into()),
            ),
            DEC => (
                127759464,
                format!("{REPO}/{k}/{n}"),
                Some("b5bb0339acb5b52545911ea29a51b4c5b805776a779222b5a14591571f42e21c".into()),
            ),
            UP => {
                rel = format!("{k}/{n}");
                (690592672,format!("https://huggingface.co/LBH-123-AI/Minimax_h3_latent_Upscaler/resolve/ac1ced10fad08fc720546129b2470cbc1d9979dc/minimax_h3_latent_upscaler_3d_conv_v1/{n}"),Some("043e5a48e161610ef6c3ea974645220354d06fa618abca15f76d084812eb55c2".into()))
            }
            _ => {
                if k == "vae" {
                    rel = format!("{k}/{n}")
                }
                crate::setup::listed_file(&app.paths.res, &rel)
                    .ok_or_else(|| format!("找不到模型 {n}，請選擇已安裝檔案"))?
            }
        };
        out.push(Asset {
            name: n.into(),
            rel,
            size,
            url,
            sha,
        })
    }
    Ok(out)
}
use crate::tela::engine_for;
fn ready(r: &Path) -> bool {
    let state = crate::tela::load(r);
    crate::tela::exe(r).is_file()
        && state.version.is_some_and(|v| {
            v == crate::tela::MIN_TAG || crate::tela::newer(&v, crate::tela::MIN_TAG)
        })
}
// Plan exactly the selected pair. Do not subtract a guessed filename from the default plan.
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Selection {
    checkpoint: String,
    text_encoder: String,
    mode: Option<Mode>,
}
#[derive(Serialize)]
struct Requirements {
    checkpoint: String,
    text_encoder: String,
    precision: crate::tela::catalog::Precision,
    control: bool,
    missing: Vec<Asset>,
    engine: u64,
    ffmpeg: bool,
}
impl Requirements {
    fn check(&self, install: bool) -> R<()> {
        if !install {
            let mut names: Vec<_> = self.missing.iter().map(|f| f.name.as_str()).collect();
            if self.engine > 0 {
                names.push("Tela")
            }
            if self.ffmpeg {
                names.push("FFmpeg")
            }
            if !names.is_empty() {
                return Err(format!("缺少 {}，請先補齊再拍。", names.join("、")));
            }
        }
        Ok(())
    }
}
fn plan(app: &Shared, sel: Selection) -> R<Requirements> {
    use crate::tela::catalog;
    let (r, m) = (root(app), models(app));
    let name = if sel.checkpoint.is_empty() {
        crate::tela::default_model(&r, &m)
    } else {
        sel.checkpoint
    };
    let text = if sel.text_encoder.is_empty() {
        TEXT.into()
    } else {
        sel.text_encoder
    };
    if !catalog::valid(&name) || !crate::tela::model_name(&text) {
        return Err("底模或文字編碼器名稱無效".into());
    }
    let precision = if name == CHECKPOINT && catalog::path(&r, &m, &name).is_none() {
        catalog::Precision::Int4
    } else {
        catalog::verify(&r, &m, &name)?.1
    };
    let missing = assets(app, &name, &text, sel.mode.unwrap_or(Mode::Fast))?;
    let engine = if ready(&r) {
        0
    } else {
        engine_for(&crate::gpu::detect(false).0).size
    };
    Ok(Requirements {
        checkpoint: name,
        text_encoder: text,
        precision,
        control: precision.control(),
        missing,
        engine,
        ffmpeg: crate::studio::tools(&app.paths.data).ffmpeg.is_none(),
    })
}
pub(crate) async fn requirements(State(app): State<Shared>, Json(sel): Json<Selection>) -> ApiResult {
    let plan = blocking(move || plan(&app, sel)).await.map_err(bad)?;
    Ok(Json(plan).into_response())
}

pub(crate) async fn capabilities(State(app): State<Shared>) -> ApiResult {
    let vram = crate::gpu::nvidia_vram()
        .await
        .into_iter()
        .map(|v| json!({"index":v.index,"name":v.name,"used":v.used_bytes,"total":v.total_bytes}))
        .collect::<Vec<_>>();
    let report=blocking(move||{
 let r=root(&app);let m=models(&app);
 let (devices,detected)=crate::gpu::detect(false);
 let engine=engine_for(&devices);
 let inventory=crate::tela::catalog::scan(&r,&m);
 let default=&inventory.default;
 let choices=inventory.choices();
 let texts=crate::tela::text_encoders(&r,&m);
 let needed=|mode|assets(&app,default,TEXT,mode).map(|items|json!(items)).unwrap_or_else(|e|json!({"error":e}));
 json!({"catalog":inventory,"model_free":crate::maint::disk_usage(&m).map(|x|x.0),"data_free":crate::maint::disk_usage(&app.paths.data).map(|x|x.0),"ram_free":crate::setup::ram_available(),"devices":devices,"detected":detected,"vram":vram,"ram":crate::setup::ram_total(),"choices":choices,"default":default,"text_encoders":texts,"engine":engine.tag,"engine_size":if ready(&r){0}else{engine.size},"cuda":if engine.url.contains("cu134"){"cu134"}else{"cu128"},"ffmpeg":crate::studio::tools(&app.paths.data).ffmpeg.is_some(),"fast":needed(Mode::Fast),"balanced":needed(Mode::Balanced),"refine":needed(Mode::Refine),"upscale":absent(&app,&UPSCALE).map(|items|json!(items)).unwrap_or_else(|e|json!({"error":e}))})
 }).await;
    Ok(Json(report).into_response())
}
async fn stage(d: &Path, s: &str) -> R<()> {
    fs::write(d.join("phase.tmp"), s).await.map_err(err)?;
    fs::rename(d.join("phase.tmp"), d.join("phase"))
        .await
        .map_err(err)
}
async fn ensure(app: &Shared, o: &Order, d: &Path, mode: Mode) -> R<()> {
    let r = root(app);
    let dir = r.clone();
    if !blocking(move || ready(&dir)).await {
        if !o.install {
            return Err("尚未安裝支援的 Tela，請選擇自動安裝".into());
        }
        stage(d, "安裝 Tela").await?;
        if ENGINE.lock().unwrap().is_none() {
            let rel = blocking(|| engine_for(&crate::gpu::detect(false).0)).await;
            start(r.clone(), rel, "拍攝補件")?;
        }
        while ENGINE.lock().unwrap().is_some() {
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        if !ready(&r) {
            return Err(NOTE
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| "引擎安裝失敗".into()));
        }
    }
    let model = base_model(app, o);
    let text = o.shot.text_encoder().to_owned();
    let copy = app.clone();
    let only = o.upscale.is_some();
    let missing = blocking(move || if only { absent(&copy, &UPSCALE) } else { assets(&copy, &model, &text, mode) }).await?;
    let need: u64 = missing.iter().map(|a| a.size).sum();
    if o.install && crate::maint::disk_usage(&models(app)).is_some_and(|(free, _)| free < need) {
        return Err(format!(
            "模型磁碟空間不足，尚需下載 {:.2} GB",
            need as f64 / 1e9
        ));
    }
    for asset in missing {
        if !o.install {
            return Err(format!("缺少 {}，請選擇自動安裝", asset.name));
        }
        stage(d, &format!("下載與驗證 {}", asset.name)).await?;
        let dest = models(app).join(asset.rel);
        if let Some(p) = dest.parent() {
            fs::create_dir_all(p).await.map_err(err)?;
        }
        api_models::download_wait(asset.url, dest.clone(), asset.size, asset.sha).await?;
        if fs::metadata(dest).await.map_err(err)?.len() != asset.size {
            return Err("下載大小不符".into());
        }
    }
    Ok(())
}
fn executable(app: &Shared, o: &Order, d: &Path) -> Command {
    let mut c = cmd(&crate::tela::exe(&root(app)), d);
    for (k, v) in crate::tela::model_env(&root(app), &models(app)) {
        c.env(k, v);
    }
    if let Some(gpu) = o.device {
        c.env("CUDA_VISIBLE_DEVICES", gpu.to_string());
    }
    c.env("TMP", d).env("TEMP", d).env("TELA_OUTPUT_DIR", d);
    c
}
fn log_to(c: &mut Command, d: &Path, n: &str) -> R<()> {
    let f = std::fs::File::create(d.join(n)).map_err(err)?;
    c.stdout(f.try_clone().map_err(err)?).stderr(f);
    Ok(())
}
/// 要一次性 render 的鏡頭：未開保活、Refine（雙輪放大）、或 extra 含純開關／非標準旗標時走一次性 render。
/// 其餘（純文字、首尾幀、參考圖、釘格、22 格動作接續、無聲、分窗、負向詞、LoRA、進階取樣）皆可走常駐 serve。
fn one_shot(o: &Order) -> bool {
    let s = &o.shot;
    !o.keep
        || s.media.is_some()
        || o.mode == Mode::Refine
        || o.upscale.is_some()
        || s.tune().extra.iter().any(|(f, v)| !f.starts_with("--") || v.is_empty())
}
fn mime_for(name: &str) -> &'static str {
    match Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}
fn data_uri(path: &Path, mime: &str) -> R<String> {
    use base64::Engine;
    let bytes = std::fs::read(path).map_err(|e| format!("讀取素材 {} 失敗：{e}", path.display()))?;
    Ok(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}
/// 組成 `POST /v1/videos` JSON 請求體：媒體一律以 data URI 送出，無須開放 `--allow-local-paths`。
fn serve_body(s: &Shot, d: &Path, input: &Path, preview: bool) -> R<Value> {
    let mut body = json!({
        "prompt": s.prompt,
        "frames": s.frames,
        "seed": s.seed,
        "size": s.size,
        "steps": s.steps,
        "audio": if s.silent { "none" } else { "generate" },
    });
    if let Some(neg) = s.negative() {
        body["prompt_neg"] = json!(neg);
    }
    if preview {
        body["preview"] = json!("on");
    }
    if !s.refs.is_empty() {
        let mut refs = Vec::with_capacity(s.refs.len());
        for f in &s.refs {
            refs.push(data_uri(&input.join(f), mime_for(f))?);
        }
        body["refs"] = json!(refs);
    }
    let mut opts: Vec<String> = vec![];
    if let Some(f) = &s.first {
        opts.push(format!("first-frame={}", data_uri(&input.join(f), mime_for(f))?));
    }
    if let Some(f) = &s.last {
        opts.push(format!("last-frame={}", data_uri(&input.join(f), mime_for(f))?));
    }
    if !s.motion.is_empty() {
        opts.push(format!("extend={}:{MOTION}:no-audio", data_uri(&d.join("tail.mp4"), "video/mp4")?));
    }
    if s.pins.iter().any(Option::is_some) {
        let csv = s.pins.iter().map(|p| p.map_or("none".into(), |n| n.to_string())).collect::<Vec<_>>().join(",");
        opts.push(format!("pins={csv}"));
    }
    if let Some((frames, overlap, blend, rope)) = s.window() {
        opts.push(format!("window-frames={frames}"));
        opts.push(format!("window-overlap={overlap}"));
        opts.push(format!("window-blend={blend}"));
        opts.push(format!("window-rope={rope}"));
    }
    for (flag, value) in &s.tune().extra {
        let k = flag.trim_start_matches('-');
        if !k.is_empty() && !value.is_empty() {
            opts.push(format!("{k}={value}"));
        }
    }
    if !opts.is_empty() {
        body["options"] = json!(opts);
    }
    Ok(body)
}
/// 引擎參數；budget 另外給，常駐服務要用「使用者選的預算」當重用依據，不是當下算出來的數字
fn arguments(app: &Shared, o: &Order, budget: &str) -> R<Vec<String>> {
    let s = &o.shot;
    let (r, m) = (root(app), models(app));
    let mut roots = app.paths.lora_roots();
    roots.push(r.join("models/loras"));
    let kit = kit(&r, &m, &roots, s, &base_model(app, o))?;
    let upscaler = crate::tela::locate(&r, &m, "latent_upscale_models", UP);
    order_args(o, engine_args(s, &kit, budget), upscaler.as_deref())
}
fn order_args(o: &Order, mut args: Vec<String>, upscaler: Option<&Path>) -> R<Vec<String>> {
    let s = &o.shot;
    // 2026-12-25 Tela 0.5.26：Spectral 遇到動作接續和分窗會直接拒拍；釘格拍得出來，但姿勢圖會整張消失
    let fits = s.motion.is_empty() && s.window().is_none() && s.pins.iter().all(Option::is_none);
    if o.spectral && s.tune().spectral.is_none() && fits {
        args.extend(["--spectral".into(), "on".into()]);
    }
    if o.mode == Mode::Refine && s.custom("--latent-upscaler").is_none() {
        let (w, h) = s.size.split_once('x').ok_or("尺寸不符")?;
        let up = upscaler.ok_or_else(|| format!("模型不在原處：{UP}"))?;
        args.extend([
            "--latent-upscaler".into(),
            format!("{}:denoise=0.3:size={}x{}", up.display(), w.parse::<u32>().map_err(err)? * 2, h.parse::<u32>().map_err(err)? * 2),
        ]);
    }
    Ok(args)
}
struct Server {
    process: tokio::process::Child,
    client: reqwest::Client,
    base: String,
    token: String,
    log_dir: PathBuf,
    model_name: String,
    lora_names: Vec<String>,
    idle_secs: u32,
    preview_on: bool,
    native_idle: bool,
    key: (Vec<String>, Option<u16>, PathBuf, u32, bool),
}
static WARM: tokio::sync::Mutex<Option<Server>> = tokio::sync::Mutex::const_new(None);
pub(crate) async fn cool() {
    if let Some(mut s) = WARM.lock().await.take() {
        let _ = s.process.kill().await;
        let _ = tokio::time::timeout(Duration::from_secs(5), s.process.wait()).await;
    }
}
pub(crate) async fn warm_status() -> Value {
    let mut guard = WARM.lock().await;
    if let Some(s) = guard.as_mut() {
        if s.process.try_wait().ok().flatten().is_some() {
            *guard = None;
        }
    }
    match guard.as_ref() {
        Some(s) => json!({
            "active": true,
            "model": s.model_name,
            "loras": s.lora_names,
            "idle_unload_seconds": s.idle_secs,
            "preview": s.preview_on,
            "native_idle": s.native_idle,
        }),
        None => json!({"active": false}),
    }
}
fn clear_preview(d: &Path) {
    let _ = std::fs::remove_file(d.join("preview.png"));
    let _ = std::fs::remove_file(d.join("preview.meta"));
    let _ = std::fs::remove_file(d.join("preview.png.tmp"));
    let _ = std::fs::remove_file(d.join("preview.meta.tmp"));
}
impl Server {
    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.client
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
    }
    async fn serve(app: &Shared, o: &Order, d: &Path, key: Vec<String>, idle_secs: u32, caps: crate::tela::ServeCaps) -> R<Self> {
        let args = arguments(app, o, &budget_arg(&o.shot, o.device.unwrap_or(0).into()).await)?;
        let socket = std::net::TcpListener::bind("127.0.0.1:0").map_err(err)?;
        let address = socket.local_addr().map_err(err)?.to_string();
        let token = format!("{:032x}", rand::random::<u128>());
        let mut c = executable(app, o, d);
        log_to(&mut c, d, "serve.log")?;
        c.env("TELA_API_KEY", &token)
            .args(["serve", "--listen", &address])
            .args(&args);
        if caps.preview {
            c.args(["--preview", "on"]);
        }
        if caps.idle_unload && idle_secs > 0 {
            c.args(["--idle-unload-seconds", &idle_secs.to_string()]);
        }
        drop(socket);
        let process = c.spawn().map_err(err)?;
        bind(&process);
        let mut s = Self {
            process,
            client: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(60))
                .build()
                .map_err(err)?,
            base: format!("http://{address}"),
            token,
            log_dir: d.to_owned(),
            model_name: base_model(app, o),
            lora_names: o.shot.loras.iter().map(|l| l.name.clone()).collect(),
            idle_secs,
            preview_on: caps.preview,
            native_idle: caps.idle_unload,
            key: (key, o.device, root(app), idle_secs, caps.preview),
        };
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(300) {
            if s.process.try_wait().map_err(err)?.is_some() {
                return Err(render_error(d, "serve.log", "Tela 服務未啟動，請檢查 serve.log".into(), &o.shot));
            }
            if let Ok(r) = s.get("/health").send().await {
                if let Ok(v) = r.json::<Value>().await {
                    if v["ready"] == true {
                        return Ok(s);
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
        Err("等待 Tela 就緒逾時".into())
    }
    async fn generate(&self, body: Value, d: &Path) -> R<()> {
        let res = self
            .client
            .post(format!("{}/v1/videos", self.base))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .map_err(err)?
            .error_for_status()
            .map_err(err)?
            .json::<Value>()
            .await
            .map_err(err)?;
        let id = res["id"].as_str().ok_or("Tela 沒有回傳任務編號")?;
        let route = format!("/v1/videos/{id}");
        let mut last_seq: Option<String> = None;
        let mut last_pv = Instant::now() - Duration::from_secs(2);
        loop {
            let state = self
                .get(&route)
                .send()
                .await
                .map_err(err)?
                .error_for_status()
                .map_err(err)?
                .json::<Value>()
                .await
                .map_err(err)?;
            match state["status"].as_str() {
                Some("completed") => break,
                Some("queued" | "in_progress") => {
                    stage(
                        d,
                        &format!("生成中 · {}%", state["progress"].as_u64().unwrap_or(0)),
                    )
                    .await?;
                    if self.preview_on && last_pv.elapsed() >= Duration::from_secs(1) {
                        last_pv = Instant::now();
                        if let Ok(pr) = self.get(&format!("{route}/preview")).timeout(Duration::from_secs(4)).send().await {
                            if pr.status().is_success() {
                                let seq = pr.headers().get("x-tela-preview-seq").and_then(|v| v.to_str().ok()).map(str::to_owned);
                                if seq.is_none() || seq != last_seq {
                                    let step = pr.headers().get("x-tela-preview-step").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u32>().ok());
                                    let steps = pr.headers().get("x-tela-preview-steps").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u32>().ok());
                                    if let Ok(bytes) = pr.bytes().await {
                                        if bytes.len() > 64 {
                                            let tmp = d.join("preview.png.tmp");
                                            if fs::write(&tmp, &bytes).await.is_ok() {
                                                let _ = fs::rename(&tmp, d.join("preview.png")).await;
                                            }
                                            let meta = json!({"step": step, "steps": steps, "seq": seq});
                                            let mtmp = d.join("preview.meta.tmp");
                                            if fs::write(&mtmp, serde_json::to_vec(&meta).unwrap_or_default()).await.is_ok() {
                                                let _ = fs::rename(&mtmp, d.join("preview.meta")).await;
                                            }
                                            last_seq = seq;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {
                    clear_preview(d);
                    return Err("Tela 服務生成失敗，請查看服務記錄".into());
                }
            }
            tokio::time::sleep(Duration::from_millis(550)).await;
        }
        let bytes = self
            .get(&format!("{route}/content"))
            .send()
            .await
            .map_err(err)?
            .error_for_status()
            .map_err(err)?
            .bytes()
            .await
            .map_err(err)?;
        fs::write(d.join("work.mp4"), bytes).await.map_err(err)?;
        clear_preview(d);
        let _ = self
            .client
            .delete(format!("{}{route}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await;
        Ok(())
    }
}
/// 拍一次。自動換上的新版 Tela 還沒成功過就失敗時，退回上一版再試一次。
async fn shoot_once(app: &Shared, o: &Order, d: &Path, ff: &Path) -> R<()> {
    let s = &o.shot;
    let home = root(app);
    let mut result = generate(app, o, d, ff).await;
    let mut fell = None;
    if result.is_err() && blame_engine(s) {
        // 常駐服務還開著的話，Windows 換不了執行檔
        cool().await;
        if let Some((bad_tag, back)) = fall_back(&home).await {
            note(format!("Tela {bad_tag} 拍攝失敗，已退回 {back} 重拍"));
            stage(d, &format!("新版 Tela 拍攝失敗，改用 {back} 重拍")).await?;
            let _ = fs::remove_file(d.join("work.mp4")).await;
            result = generate(app, o, d, ff).await;
            note(if result.is_ok() {
                format!("Tela {bad_tag} 跟目前的模型不相容，已退回 {back}（之後不再自動裝 {bad_tag}）")
            } else {
                format!("退回 {back} 重拍也失敗：問題不在 Tela 版本，請看任務目錄的 render.log")
            });
            fell = Some(bad_tag);
        }
    }
    settle(&home, result.is_ok(), fell).await;
    result?;
    trim(ff, d, "work.mp4", s).await
}
async fn generate(app: &Shared, o: &Order, d: &Path, ff: &Path) -> R<()> {
    let s = &o.shot;
    if !one_shot(o) {
        let key = arguments(app, o, &s.budget.to_string())?;
        let r = root(app);
        let (caps, idle_secs) = blocking(move || {
            let st = crate::tela::load(&r);
            (crate::tela::serve_caps(&r), crate::tela::idle_unload(&st))
        })
        .await;
        motion_tail(ff, d, s, &app.paths.input).await?;
        let d_body = d.to_owned();
        let inp_body = app.paths.input.clone();
        let body = {
            let s_bytes = serde_json::to_vec(s).map_err(err)?;
            blocking(move || {
                let s_copy: Shot = serde_json::from_slice(&s_bytes).map_err(err)?;
                serve_body(&s_copy, &d_body, &inp_body, caps.preview)
            })
            .await?
        };
        let mut srv = WARM.lock().await.take();
        if let Some(prev) = srv.as_mut() {
            if prev.key.0 != key
                || prev.key.1 != o.device
                || prev.key.2 != root(app)
                || prev.key.3 != idle_secs
                || prev.key.4 != caps.preview
                || prev.process.try_wait().map_err(err)?.is_some()
            {
                let _ = prev.process.kill().await;
                let _ = tokio::time::timeout(Duration::from_secs(5), prev.process.wait()).await;
                srv = None;
            }
        }
        let reused = srv.is_some();
        let mut server = match srv {
            Some(p) => p,
            None => {
                stage(d, "載入 Tela 服務").await?;
                Server::serve(app, o, d, key, idle_secs, caps).await?
            }
        };
        server
            .generate(body, d)
            .await
            .map_err(|e| render_error(&server.log_dir, "serve.log", e, s))?;
        // A shared service log contains multiple tickets. Do not attribute its last timing to this one.
        let timing = json!({"kind": if reused {"service_reused"} else {"service_started"}});
        let _ = fs::write(d.join("timing.json"), timing.to_string()).await;
        if o.mode == Mode::Fast {
            let token = server.token.clone();
            let native_idle = server.native_idle;
            *WARM.lock().await = Some(server);
            // 舊版 Tela 沒有 --idle-unload-seconds 時，沿用 90 秒後結束常駐進程的保底策略
            if !native_idle && idle_secs > 0 {
                let wait_secs = idle_secs.min(90) as u64;
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(wait_secs)).await;
                    let mut w = WARM.lock().await;
                    if w.as_ref().is_some_and(|v| v.token == token) {
                        if let Some(mut old) = w.take() {
                            let _ = old.process.kill().await;
                            let _ = tokio::time::timeout(Duration::from_secs(5), old.process.wait()).await;
                        }
                    }
                });
            }
        } else {
            let _ = server.process.kill().await;
            let _ = tokio::time::timeout(Duration::from_secs(5), server.process.wait()).await;
        }
    } else {
        cool().await;
        write_prompts(d, s).await?;
        motion_tail(ff, d, s, &app.paths.input).await?;
        // 常駐服務收掉之後才量顯存，不然會把它佔的也算進去
        let args = arguments(app, o, &budget_arg(s, o.device.unwrap_or(0).into()).await)?;
        let mut c = executable(app, o, d);
        log_to(&mut c, d, "render.log")?;
        c.arg("render").args(args).args(shot_args(s, &app.paths.input)).args(["-o", "work.mp4"]);
        let done = run(&mut c, "Tela 拍攝").await;
        if !s.motion.is_empty() {
            let _ = fs::remove_file(d.join("tail.mp4")).await;
        }
        done.map_err(|e| render_error(d, "render.log", e, s))?;
        let timing = perf::from_log(d).await;
        let _ = fs::write(d.join("timing.json"), timing.to_string()).await;
    }
    Ok(())
}
/// 整支解得開才算完成；有聲的片一定要有音軌
async fn publish(ff: &Path, d: &Path, name: &str, silent: bool) -> R<()> {
    let mut c = cmd(ff, d);
    c.args(["-v", "error", "-xerror", "-i", "work.mp4", "-map", "0:v:0"]);
    if !silent {
        c.args(["-map", "0:a:0"]);
    }
    run(c.args(["-f", "null", "-"]), "驗證影音").await?;
    fs::rename(d.join("work.mp4"), d.join(name))
        .await
        .map_err(err)
}
struct Lease {
    _permit: tokio::sync::OwnedRwLockWriteGuard<()>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        *ACTIVE.lock().unwrap() = None;
    }
}
#[derive(Debug, PartialEq, Eq)]
enum QueueState {
    Idle,
    Busy,
    Offline,
    Unknown,
}

fn queue_state(q: &Value) -> QueueState {
    match (q["queue_running"].as_array(), q["queue_pending"].as_array()) {
        (Some(a), Some(b)) if a.is_empty() && b.is_empty() => QueueState::Idle,
        (Some(_), Some(_)) => QueueState::Busy,
        _ => QueueState::Unknown,
    }
}

async fn refused_locally(url: &str) -> bool {
    let Some(addr) = loopback(url) else {
        return false;
    };
    // Windows can take just over two seconds to report a loopback refusal.
    // Only an explicit refusal qualifies. Timeouts never mean the device is idle.
    matches!(tokio::time::timeout(Duration::from_secs(4), tokio::net::TcpStream::connect(addr)).await,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused)
}

async fn probe_queue(app: &Shared) -> QueueState {
    match tokio::time::timeout(Duration::from_secs(2), app.comfy.get("/queue")).await {
        Ok(Ok(q)) => queue_state(&q),
        Ok(Err(_)) | Err(_) => {
            let live = app.comfy.live();
            if !live.online && live.queue_remaining <= 0 && refused_locally(app.comfy.url()).await {
                QueueState::Offline
            } else {
                QueueState::Unknown
            }
        }
    }
}

fn loopback(url: &str) -> Option<std::net::SocketAddr> {
    let u = reqwest::Url::parse(url).ok()?;
    let ip: std::net::IpAddr = u.host_str()?.trim_matches(['[', ']']).parse().ok()?;
    ip.is_loopback()
        .then_some(std::net::SocketAddr::new(ip, u.port_or_known_default()?))
}

pub(super) async fn confirmed_idle(app: &Shared) -> R<bool> {
    match probe_queue(app).await {
        QueueState::Idle => Ok(true),
        QueueState::Busy => Ok(false),
        QueueState::Offline => {
            tokio::time::sleep(Duration::from_millis(500)).await;
            Ok(matches!(
                probe_queue(app).await,
                QueueState::Offline | QueueState::Idle
            ))
        }
        QueueState::Unknown => Err("無法確認 ComfyUI 工作佇列，請檢查連線後重試".into()),
    }
}

async fn acquire(s: &Shot, d: &Path, cancel: &CancellationToken, app: &Shared) -> R<Lease> {
    stage(d, "等待顯卡").await?;
    let mut failures = 0;
    loop {
        let permit = app.comfy.gpu_gate.clone().write_owned().await;
        let idle = match confirmed_idle(app).await {
            Ok(idle) => {
                if failures > 0 {
                    stage(d, "等待顯卡").await?;
                }
                failures = 0;
                idle
            }
            Err(e) => {
                failures += 1;
                if failures >= 5 {
                    return Err(e);
                }
                stage(d, "等候 ComfyUI 回應").await?;
                false
            }
        };
        if idle {
            let mut a = ACTIVE.lock().unwrap();
            if a.is_none() && !SWAP.load(Ordering::SeqCst) {
                *a = Some((s.ticket.clone(), cancel.clone()));
                return Ok(Lease { _permit: permit });
            }
        }
        drop(permit);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
async fn tools(app: &Shared, o: &Order, d: &Path) -> R<PathBuf> {
    if let Some(ff) = crate::studio::tools(&app.paths.data).ffmpeg {
        return Ok(ff);
    }
    if !cfg!(windows) || !o.install {
        return Err("請先安裝 FFmpeg 和 FFprobe".to_owned());
    }
    stage(d, "安裝 FFmpeg").await?;
    let (url, size) = crate::setup::FFMPEG;
    let tools = app.paths.data.join("tools");
    fs::create_dir_all(&tools).await.map_err(err)?;
    let z = tools.join("ffmpeg-9.0.2-essentials_build.zip");
    let digest = "60f467265b1e312373dbcd92200c2618a74850f98d3d078e94296bb3fa2047ba";
    let check = z.clone();
    if !blocking(move || {
        crate::setup::sha256_file(&check).is_ok_and(|v| v.eq_ignore_ascii_case(digest))
    })
    .await
    {
        api_models::download_wait(url.into(), z.clone(), size, Some(digest.into())).await?;
    }
    blocking(move || {
        let tmp = tempfile::Builder::new()
            .prefix("ffmpeg-install-")
            .tempdir_in(&tools)
            .map_err(err)?;
        let sub = tmp.path().join("ffmpeg");
        crate::setup::unpack_all(&[z], &sub)?;
        crate::studio::find_ffmpeg_in(tmp.path()).ok_or("壓縮檔缺少 FFmpeg 或 FFprobe")?;
        let target = tools.join("ffmpeg");
        std::fs::create_dir_all(&target).map_err(err)?;
        for file in std::fs::read_dir(&sub).map_err(err)? {
            let file = file.map_err(err)?;
            std::fs::rename(file.path(), target.join(file.file_name())).map_err(err)?;
        }
        crate::studio::find_ffmpeg_in(&tools).ok_or_else(|| "請在安裝精靈修復 FFmpeg".to_owned())
    })
    .await
}
async fn work(app: &Shared, o: &Order, d: &Path, cancel: &CancellationToken) -> R<()> {
    if d.join("result.mp4").is_file() {
        return Ok(());
    }
    let s = &o.shot;
    let initial = Instant::now();
    if !s.loras.is_empty() {
        let mut roots = app.paths.lora_roots();
        roots.push(root(app).join("models/loras"));
        resolve_loras(&roots, &s.loras)?;
    }
    let prior = if d.join("draft.mp4").is_file() {
        fs::read_to_string(d.join("first.ms"))
            .await
            .ok()
            .and_then(|s| s.parse::<u128>().ok())
            .unwrap_or(0)
    } else {
        0
    };
    if let Some(model)=s.media.as_ref().and_then(|m|m.controlnet.as_deref()) {
        if !crate::tela::model_name(model) || crate::tela::locate(&root(app),&models(app),"model_patches",model).is_none(){
            return Err("找不到指定的 H3 ControlNet，請重新掃描".into());
        }
    }
    if s.inputs().any(|n| !app.paths.input.join(n).is_file()) {
        return Err("拍攝素材已遺失，請重新選取".into());
    }
    let ff = tools(app, o, d).await?;
    if o.install_only {
        ensure(app, o, d, o.mode).await?;
        return stage(d, "安裝完成").await;
    }
    if d.join("work.mp4").is_file() {
        fs::remove_file(d.join("work.mp4")).await.map_err(err)?;
    }
    if !d.join("draft.mp4").is_file() {
        ensure(
            app,
            o,
            d,
            if o.mode == Mode::Balanced {
                Mode::Fast
            } else {
                o.mode
            },
        )
        .await?;
        let lease = acquire(s, d, cancel, app).await?;
        stage(
            d,
            if o.mode == Mode::Refine {
                "原生雙輪細修"
            } else {
                "生成初稿"
            },
        )
        .await?;
        shoot_once(app, o, d, &ff).await?;
        publish(
            &ff,
            d,
            if o.mode == Mode::Balanced {
                "draft.mp4"
            } else {
                "result.mp4"
            },
            s.silent,
        )
        .await?;
        drop(lease);
        fs::write(
            d.join("first.ms"),
            initial.elapsed().as_millis().to_string(),
        )
        .await
        .map_err(err)?;
    }
    if o.mode == Mode::Balanced {
        stage(d, if o.upscale.is_some() { "準備放大" } else { "初稿可播放，準備高清放大" }).await?;
        ensure(app, o, d, Mode::Balanced).await?;
        let _lease = acquire(s, d, cancel, app).await?;
        cool().await;
        stage(d, &format!("RelayVSR 放大 {} 倍", o.upscale.map_or(2.0, |u| u.scale))).await?;
        let mut c = executable(app, o, d);
        log_to(&mut c, d, "upscale.log")?;
        let r = root(app);
        let m = models(app);
        let file = crate::tela::locate(&r, &m, "diffusion_models", DIFF).ok_or("找不到放大模型")?;
        let vae = crate::tela::locate(&r, &m, "vae", DEC).ok_or("找不到放大解碼器")?;
        let mut spec = format!("{}:vae={}", file.display(), vae.display());
        if let Some(detail) = o.upscale.and_then(|u| u.detail) {
            spec.push_str(&format!(":detail={detail}"));
        }
        run(
            c.args([
                "render",
                "--offline",
                "-i",
                "draft.mp4",
                "--upscaler",
                &spec,
                "--vram-budget",
                &budget_arg(s, o.device.unwrap_or(0).into()).await,
                "--crf",
                &s.tune().crf.unwrap_or(16).to_string(),
                "-o",
                "work.mp4",
            ]),
            "高清放大",
        )
        .await
        .map_err(|e| render_error(d, "upscale.log", e, s))?;
        if let Some(up) = o.upscale {
            finish_size(app, o, d, &ff, &spec, up).await?;
        }
        publish(&ff, d, "result.mp4", s.silent).await?;
    }
    fs::write(
        d.join("total.ms"),
        (prior + initial.elapsed().as_millis()).to_string(),
    )
    .await
    .map_err(err)?;
    stage(d, "成片已就緒").await
}
/// 第一輪之後：需要的話再放大一輪，最後縮到指定倍率
async fn finish_size(app: &Shared, o: &Order, d: &Path, ff: &Path, spec: &str, up: Upscale) -> R<()> {
    let s = &o.shot;
    let crf = s.tune().crf.unwrap_or(16).to_string();
    if up.passes() == 2 {
        stage(d, &format!("RelayVSR 放大 {} 倍 · 第二輪", up.scale)).await?;
        fs::rename(d.join("work.mp4"), d.join("half.mp4")).await.map_err(err)?;
        let budget = budget_arg(s, o.device.unwrap_or(0).into()).await;
        let mut c = executable(app, o, d);
        log_to(&mut c, d, "upscale-2.log")?;
        run(c.args(["render", "--offline", "-i", "half.mp4", "--upscaler", spec, "--vram-budget", &budget, "--crf", &crf, "-o", "work.mp4"]), "高清放大")
            .await
            .map_err(|e| render_error(d, "upscale-2.log", e, s))?;
        fs::remove_file(d.join("half.mp4")).await.map_err(err)?;
    }
    if let Some(filter) = up.resize() {
        stage(d, "縮到指定尺寸").await?;
        run(
            cmd(ff, d).args(["-y", "-v", "error", "-i", "work.mp4", "-vf", &filter, "-c:v", "libx264", "-crf", &crf, "-pix_fmt", "yuv420p", "-c:a", "copy", "-movflags", "+faststart", "sized.mp4"]),
            "縮到指定尺寸",
        )
        .await?;
        fs::rename(d.join("sized.mp4"), d.join("work.mp4")).await.map_err(err)?;
    }
    Ok(())
}
fn validate_order(o: &Order) -> R<()> {
    o.shot.validate()?;
    if !o.shot.motion.is_empty() && o.mode != Mode::Fast {
        return Err("動作接續不能搭配舊的均衡或精修，請重新開拍".into());
    }
    if o.mode == Mode::Refine && (o.spectral || o.shot.tune().spectral.as_deref().is_some_and(|v| v != "off")) {
        return Err("原生精修不能開啟 Spectral".into());
    }
    if matches!((&o.checkpoint,&o.shot.checkpoint),(Some(a),Some(b)) if a!=b) {
        return Err("拍攝單和鏡頭指定了不同底模，請重新選擇。".into());
    }
    if o.checkpoint.as_deref().is_some_and(|c| !crate::tela::catalog::valid(c)) {
        return Err("底模名稱無效".into());
    }
    Ok(())
}
fn launch(app: Shared, o: Order, d: PathBuf, retry: bool) -> R<()> {
    let key = o.shot.ticket.clone();
    let token = CancellationToken::new();
    {
        let mut q = QUEUE.lock().unwrap();
        if q.contains_key(&key) {
            return Ok(());
        }
        if retry {
            match std::fs::remove_file(d.join("cancelled")) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(err(e)),
            }
        } else if d.join("cancelled").exists()
            || d.join("error.txt").exists()
            || !d.join("pending").is_file()
        {
            return Ok(());
        }
        q.insert(key.clone(), (token.clone(), d.clone()));
    }
    tokio::spawn(async move {
        let _ = fs::remove_file(d.join("error.txt")).await;
        let _ = fs::write(d.join("pending"), "1").await;
        let result = tokio::select! {
        biased;
        _=token.cancelled()=>Err("已停止，已完成的檔案保留".to_string()),
        r=async{
            // 排在別的長片後面的時間不算進自己的時限
            let _lock=SERIAL.lock().await;
            tokio::time::timeout(time_limit(14400,&o.shot),work(&app,&o,&d,&token)).await.unwrap_or_else(|_|Err("等待逾時，請重新檢查資源".to_string()))
        }=>r
        };
        if let Err(e) = result {
            let _ = fs::write(d.join("error.txt"), e).await;
            let _ = stage(&d, "任務已停止").await;
        }
        let _ = fs::remove_file(d.join("pending")).await;
        QUEUE.lock().unwrap().remove(&key);
    });
    Ok(())
}
fn resumable(phase: &str, draft: bool) -> bool {
    draft
        || matches!(phase, "排隊中" | "等待顯卡" | "等候 ComfyUI 回應")
        || phase.starts_with("下載與驗證")
        || phase.starts_with("安裝 ")
}

// Resume only jobs that were durably queued or already had a playable draft.
// Never restart a cancelled or interrupted GPU render without an explicit retry.
pub(crate) fn recover(app: Shared) {
    tokio::spawn(async move {
        let Ok(mut dirs) = fs::read_dir(app.paths.data.join("film-tela")).await else {
            return;
        };
        while let Ok(Some(entry)) = dirs.next_entry().await {
            let d = entry.path();
            if !d.join("pending").is_file()
                || d.join("cancelled").exists()
                || d.join("error.txt").exists()
                || d.join("result.mp4").exists()
            {
                continue;
            }
            let Ok(bytes) = fs::read(d.join("order.json")).await else {
                continue;
            };
            let Ok(o) = serde_json::from_slice::<Order>(&bytes) else {
                continue;
            };
            if validate_order(&o).is_err() || path(&app, &o.shot.ticket) != d {
                continue;
            }
            let phase = fs::read_to_string(d.join("phase"))
                .await
                .unwrap_or_default();
            if resumable(&phase, d.join("draft.mp4").is_file()) {
                if let Err(e) = launch(app.clone(), o, d, false) {
                    eprintln!("無法恢復拍攝單 {e}");
                }
            }
        }
    });
}
fn same_order(bytes: &[u8], o: &Order, inherited: bool) -> bool {
    let Ok(mut saved) = serde_json::from_slice::<Order>(bytes) else {
        return false;
    };
    if inherited {
        saved.shot.checkpoint.clone_from(&o.shot.checkpoint);
    }
    match (serde_json::to_value(saved), serde_json::to_value(o)) {
        (Ok(before), Ok(after)) => before == after,
        _ => false,
    }
}
pub(crate) async fn submit(State(app): State<Shared>, Json(mut o): Json<Order>) -> ApiResult {
    validate_order(&o).map_err(bad)?;
    let id = o.shot.ticket.clone();
    let d = path(&app, &id);
    let inherited = o.checkpoint.is_none() && o.shot.checkpoint.is_none();
    // Replays use the persisted selection, even if the default changed, the
    // original file went offline, or the caller lost the first HTTP response.
    if let Ok(saved) = fs::read(d.join("order.json")).await {
        if same_order(&saved, &o, inherited) {
            return Ok((axum::http::StatusCode::ACCEPTED, Json(json!({"ticket":id}))).into_response());
        }
        return Err(bad("任務編號已存在，請確認原拍攝單"));
    }
    if o.upscale.is_none() {
        let selected = Selection {
            checkpoint: o.checkpoint.clone().or_else(|| o.shot.checkpoint.clone()).unwrap_or_default(),
            text_encoder: o.shot.text_encoder().to_owned(),
            mode: Some(o.mode),
        };
        let check = app.clone();
        let needed = blocking(move || plan(&check, selected)).await.map_err(bad)?;
        needed.check(o.install).map_err(bad)?;
        if !o.install_only {
            check_precision(&o.shot, needed.precision).map_err(bad)?;
        }
        if inherited {
            o.shot.checkpoint = Some(needed.checkpoint);
        }
    }

    let bytes = serde_json::to_vec(&o).map_err(internal)?;
    static ACCEPT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _accept = ACCEPT.lock().await;
    fs::create_dir_all(d.parent().unwrap()).await.map_err(internal)?;
    match fs::create_dir(&d).await {
        Ok(()) => {
            fs::write(d.join("order.tmp"), bytes).await.map_err(internal)?;
            fs::rename(d.join("order.tmp"), d.join("order.json")).await.map_err(internal)?;
            stage(&d, "排隊中").await.map_err(bad)?;
            fs::write(d.join("pending"), "1").await.map_err(internal)?;
            launch(app, o, d, false).map_err(bad)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if !fs::read(d.join("order.json"))
                .await
                .is_ok_and(|prev| same_order(&prev, &o, inherited))
            {
                return Err(bad("任務編號已存在，請確認原拍攝單"));
            }
        }
        Err(e) => return Err(internal(e)),
    }
    Ok((axum::http::StatusCode::ACCEPTED, Json(json!({"ticket":id}))).into_response())
}

#[derive(Deserialize)]
pub(crate) struct Enlarge {
    ticket: String,
    scale: f32,
    detail: Option<f32>,
    #[serde(default)]
    budget: u32,
    device: Option<u16>,
    #[serde(default)]
    install: bool,
}
/// 尺寸、格數、有沒有聲音。格數只拿來估時限，讀不到就用片長換算。
async fn measure(probe: &Path, d: &Path, name: &str) -> R<(u32, u32, u32, bool)> {
    let out = tokio::time::timeout(
        Duration::from_secs(45),
        cmd(probe, d).args(["-v", "error", "-show_entries", "stream=codec_type,width,height,nb_frames:format=duration", "-of", "json", name]).output(),
    )
    .await
    .map_err(|_| "讀取影片逾時")?
    .map_err(err)?;
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| "這個檔案不是能讀的影片")?;
    let streams = v["streams"].as_array().ok_or("這個檔案不是能讀的影片")?;
    let kind = |k: &'static str| streams.iter().find(move |s| s["codec_type"] == k);
    let video = kind("video").ok_or("檔案裡沒有畫面")?;
    let side = |k: &str| video[k].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0).ok_or("讀不到影片尺寸");
    let frames = video["nb_frames"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .or_else(|| v["format"]["duration"].as_str()?.parse::<f64>().ok().map(|s| s * 24.0))
        .unwrap_or(0.0);
    Ok((side("width")?, side("height")?, frames.clamp(1.0, 143_000.0) as u32, kind("audio").is_some()))
}
/// 放大工作沿用拍攝單格式，進度、停止、續作和取片才能共用同一套。
fn enlarge_order(q: &Enlarge, (w, h, frames, audio): (u32, u32, u32, bool)) -> R<Order> {
    let up = Upscale { scale: q.scale, detail: q.detail };
    up.validate((w, h))?;
    let grid = |n: u32| n.next_multiple_of(32).clamp(128, 8192);
    let whole = (frames.max(22) - 5).next_multiple_of(17) + 5;
    let o = Order {
        shot: serde_json::from_value(json!({
            "ticket":q.ticket,"prompt":"放大","seed":0,"frames":whole,"keep":frames,"size":format!("{}x{}",grid(w),grid(h)),
            "steps":8,"spark":true,"budget":q.budget,"first":null,"last":null,"refs":[],"motion":[],"silent":!audio
        }))
        .map_err(err)?,
        mode: Mode::Balanced,
        install: q.install,
        install_only: false,
        checkpoint: None,
        device: q.device,
        spectral: false,
        keep: false,
        upscale: Some(up),
    };
    validate_order(&o)?;
    Ok(o)
}
/// 收一支現成的影片來放大：整檔收完、確認能讀，才排進佇列。
pub(crate) async fn enlarge(State(app): State<Shared>, axum::extract::Query(q): axum::extract::Query<Enlarge>, body: Body) -> ApiResult {
    use futures_util::StreamExt;
    if !ticket_ok(&q.ticket) {
        return Err(bad("無效的任務編號"));
    }
    let probe = crate::studio::tools(&app.paths.data).ffprobe.ok_or_else(|| bad("缺少 FFprobe，請在安裝精靈修復 FFmpeg"))?;
    let d = path(&app, &q.ticket);
    let home = d.parent().unwrap();
    fs::create_dir_all(home).await.map_err(internal)?;
    let tmp = tempfile::Builder::new().prefix("upload-").tempdir_in(home).map_err(internal)?;
    let mut file = fs::File::create(tmp.path().join("draft.mp4")).await.map_err(internal)?;
    let mut chunks = body.into_data_stream();
    while let Some(chunk) = chunks.next().await {
        tokio::io::AsyncWriteExt::write_all(&mut file, &chunk.map_err(|_| bad("影片沒有傳完，請再試一次"))?).await.map_err(internal)?;
    }
    tokio::io::AsyncWriteExt::flush(&mut file).await.map_err(internal)?;
    drop(file);
    let o = enlarge_order(&q, measure(&probe, tmp.path(), "draft.mp4").await.map_err(bad)?).map_err(bad)?;
    fs::write(tmp.path().join("order.json"), serde_json::to_vec(&o).map_err(internal)?).await.map_err(internal)?;
    stage(tmp.path(), "排隊中").await.map_err(bad)?;
    fs::write(tmp.path().join("pending"), "1").await.map_err(internal)?;
    if fs::try_exists(&d).await.unwrap_or(true) {
        return Err(bad("任務編號已存在，請確認原拍攝單"));
    }
    fs::rename(tmp.keep(), &d).await.map_err(internal)?;
    launch(app, o, d, false).map_err(bad)?;
    Ok((axum::http::StatusCode::ACCEPTED, Json(json!({"ticket":q.ticket}))).into_response())
}
fn checked(app: &Shared, id: &str) -> R<PathBuf> {
    if !ticket_ok(id) {
        return Err("無效的任務編號".into());
    }
    let d = path(app, id);
    if !d.join("order.json").is_file() {
        return Err("沒有這份拍攝單".into());
    }
    Ok(d)
}
pub(crate) async fn resume(State(app): State<Shared>, Id(id): Id<String>) -> ApiResult {
    let d = checked(&app, &id).map_err(bad)?;
    if d.join("result.mp4").is_file() {
        return Err(bad("已完成"));
    }
    let o: Order = serde_json::from_slice(&fs::read(d.join("order.json")).await.map_err(internal)?)
        .map_err(|e| bad(err(e)))?;
    validate_order(&o).map_err(bad)?;
    if o.shot.ticket != id {
        return Err(bad("任務編號不符"));
    }
    launch(app, o, d, true).map_err(bad)?;
    Ok(Json(json!({"ticket":id})).into_response())
}
pub(crate) async fn progress(State(app): State<Shared>, Id(id): Id<String>) -> ApiResult {
    let d = checked(&app, &id).map_err(bad)?;
    let read = |name: &str| std::fs::read_to_string(d.join(name)).ok();
    let running = is_pending(&id);
    let done = d.join("result.mp4").is_file();
    let phase = read("phase").unwrap_or_default();
    let error = if running || done || phase == "安裝完成" {
        None
    } else {
        Some(read("error.txt").unwrap_or_else(|| "程序中斷，可繼續".into()))
    };
    let pv_meta = read("preview.meta").and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
    Ok(Json(json!({
        "ticket": id,
        "running": running,
        "done": done,
        "phase": phase,
        "error": error,
        "draft": d.join("draft.mp4").is_file(),
        "preview": running && d.join("preview.png").is_file(),
        "preview_step": pv_meta["step"],
        "preview_steps": pv_meta["steps"],
        "preview_seq": pv_meta["seq"],
        "first_ms": read("first.ms"),
        "total_ms": read("total.ms"),
        "timing": if done {read("timing.json").and_then(|s|serde_json::from_str::<Value>(&s).ok())} else {None},
    }))
    .into_response())
}
pub(crate) async fn preview(State(app): State<Shared>, Id(id): Id<String>) -> ApiResult {
    let d = checked(&app, &id).map_err(bad)?;
    file_response(d.join("preview.png"), Some("no-store")).await
}
pub(crate) async fn cancel(Id(id): Id<String>) -> ApiResult {
    Ok(Json(json!({"cancelled":request_stop(&id)})).into_response())
}
pub(crate) async fn draft(State(app): State<Shared>, Id(id): Id<String>) -> ApiResult {
    let d = checked(&app, &id).map_err(bad)?;
    file_response(d.join("draft.mp4"), Some("no-store")).await
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queue_requires_both_arrays_and_no_jobs() {
        assert_eq!(
            queue_state(&json!({"queue_running":[],"queue_pending":[]})),
            QueueState::Idle
        );
        for q in [
            json!({}),
            json!({"queue_pending":[]}),
            json!({"queue_pending":null,"queue_running":[]}),
        ] {
            assert_eq!(queue_state(&q), QueueState::Unknown);
        }
        for q in [
            json!({"queue_running":[1],"queue_pending":[]}),
            json!({"queue_pending":[2],"queue_running":[]}),
        ] {
            assert_eq!(queue_state(&q), QueueState::Busy);
        }
        assert!(loopback("http://127.0.0.1:8188").is_some());
        assert!(loopback("http://[::1]:8188").is_some());
        assert!(loopback("http://192.168.1.10:8188").is_none());
    }
    #[tokio::test]
    async fn closed_loopback_port_is_distinct_from_an_unresponsive_listener() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        assert!(!refused_locally(&url).await);
        drop(listener);
        assert!(refused_locally(&url).await);
        assert!(!refused_locally("https://example.invalid").await);
    }
    #[test]
    fn recovery_only_restarts_safe_phases_or_completed_drafts() {
        for phase in [
            "排隊中",
            "等待顯卡",
            "等候 ComfyUI 回應",
            "下載與驗證模型",
            "安裝 引擎",
        ] {
            assert!(resumable(phase, false));
        }
        for phase in [
            "生成初稿",
            "原生雙輪細修",
            "載入 Tela 服務",
            "任務已停止",
            "",
        ] {
            assert!(!resumable(phase, false));
        }
        assert!(resumable("RelayVSR 兩倍放大", true));
    }
    #[test]
    fn ticket_replay_keeps_original_model_without_relaunch() {
        let a="a.safetensors"; let b="b.safetensors";
        let saved=serde_json::to_vec(&order(json!({"shot":{"checkpoint":a}}))).unwrap();
        let other=order(json!({"shot":{"checkpoint":b}}));
        assert!(same_order(&saved,&order(json!({})),true));
        assert!(same_order(&saved,&other,true)); // racing auto-selection
        assert!(!same_order(&saved,&other,false));
        assert!(!same_order(&saved,&order(json!({"shot":{"seed":9137}})),true));
        assert!(!same_order(b"{}",&other,true));
        assert!(validate_order(&order(json!({"checkpoint":a,"shot":{"checkpoint":b}}))).is_err());
    }
    #[test]
    fn dimensions() {
        for ok in ["352x608", "448x800", "544x960", "640x480", "128x8192", "3840x2176"] {
            assert!(valid_size(ok), "{ok}");
        }
        use crate::tela::catalog::Precision;
        assert_eq!(Precision::Int4.argument(), Some("dit=w4a8"));
        assert_eq!(Precision::Int8.argument(), Some("dit=int8"));
        for p in [Precision::Nvfp4, Precision::Bf16, Precision::Fp16, Precision::Fp32, Precision::Auto] {
            assert_eq!(p.argument(), None);
        }
        for bad in ["--help", "352x../", "32x64", "0x0", "352x604", "8224x128", "0352x608", "352x608x2"] {
            assert!(!valid_size(bad))
        }
    }
    #[test]
    fn names() {
        assert!(crate::tela::model_name("自己的模型.safetensors"));
        for n in [
            "../a.safetensors",
            "-x.safetensors",
            "a:b.safetensors",
            "a.pt",
            ".safetensors",
            " a.safetensors",
            "sub/a.safetensors",
        ] {
            assert!(!crate::tela::model_name(n), "{n}")
        }
    }
    fn order(extra: Value) -> Order {
        let mut v = json!({"shot":{"ticket":"50b8c38d-14c3-42c8-8ea4-b1f2c7b1f0b1","prompt":"紙船漂過池塘","seed":1,"frames":124,
            "size":"960x544","steps":8,"spark":true,"budget":5500,"first":null,"last":null,"refs":[],"motion":[]},"mode":"fast","keep":true});
        for (k, x) in extra.as_object().unwrap() {
            if k == "shot" {
                for (k, x) in x.as_object().unwrap() {
                    v["shot"][k] = x.clone();
                }
            } else {
                v[k] = x.clone();
            }
        }
        serde_json::from_value(v).unwrap()
    }
    #[test]
    fn warm_service_supports_refs_motion_and_window_shots() {
        assert!(!one_shot(&order(json!({}))));
        assert!(!one_shot(&order(json!({"mode":"balanced","shot":{"keep":100,"frames":362}}))));
        for x in [
            json!({"shot":{"first":"h3_a1.png"}}),
            json!({"shot":{"last":"h3_a1.png"}}),
            json!({"shot":{"refs":["h3_a1.png"],"pins":[null]}}),
            json!({"shot":{"silent":true}}),
            json!({"shot":{"tune":{"crf":18}}}),
            json!({"shot":{"frames":379}}),
            json!({"shot":{"motion":vec!["h3_a1.png"; 22]}}),
            json!({"shot":{"tune":{"extra":[["--shift","10/2"]]}}}),
        ] {
            assert!(!one_shot(&order(x.clone())), "{x}");
        }
        for x in [
            json!({"keep":false}),
            json!({"mode":"refine"}),
            json!({"shot":{"tune":{"extra":[["--facefix",""]]}}}),
        ] {
            assert!(one_shot(&order(x.clone())), "{x}");
        }
    }
    #[test]
    fn serve_body_encodes_media_options_and_preview() {
        let dir = tempfile::tempdir().unwrap();
        let inp = dir.path().join("in");
        let work = dir.path().join("job");
        std::fs::create_dir_all(&inp).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(inp.join("h3_a1.png"), b"png1").unwrap();
        std::fs::write(inp.join("h3_a2.png"), b"png2").unwrap();
        std::fs::write(work.join("tail.mp4"), b"mp4tail").unwrap();
        let o = order(json!({"shot":{
            "last":"h3_a1.png",
            "refs":["h3_a2.png"],
            "pins":[12],
            "motion":vec!["h3_a1.png"; 22],
            "silent":true,
            "frames":379,
            "tune":{"negative":"blur","extra":[["--guidance","apg"]]}
        }}));
        let body = serve_body(&o.shot, &work, &inp, true).unwrap();
        assert_eq!(body["audio"], "none");
        assert_eq!(body["preview"], "on");
        assert_eq!(body["prompt_neg"], "blur");
        assert!(body["refs"][0].as_str().unwrap().starts_with("data:image/png;base64,"));
        let opts = body["options"].as_array().unwrap().iter().filter_map(Value::as_str).collect::<Vec<_>>();
        assert!(opts.iter().any(|s| s.starts_with("last-frame=data:image/png;base64,")));
        assert!(opts.iter().any(|s| s.starts_with("extend=data:video/mp4;base64,") && s.ends_with(":22:no-audio")));
        assert!(opts.contains(&"pins=12"));
        assert!(opts.contains(&"window-frames=362"));
        assert!(opts.contains(&"guidance=apg"));
    }
    #[test]
    fn one_way_takes_pictures_and_motion() {
        let shot = json!({"first":"h3_a1.png","last":"h3_a2.png","refs":["h3_a3.png","h3_a4.png"],"pins":[60,null],"silent":true});
        for mode in ["fast", "balanced", "refine"] {
            assert!(validate_order(&order(json!({"mode":mode,"shot":shot}))).is_ok(), "{mode}");
        }
        let motion = vec!["h3_a1.png"; 22];
        assert!(validate_order(&order(json!({"shot":{"motion":motion}}))).is_ok());
        assert!(!one_shot(&order(json!({"shot":{"motion":motion}}))));
        assert!(validate_order(&order(json!({"mode":"balanced","shot":{"motion":motion}}))).is_err());
        assert!(validate_order(&order(json!({"mode":"refine","spectral":true}))).is_err());
        assert!(validate_order(&order(json!({"mode":"refine","shot":{"tune":{"spectral":"speed"}}}))).is_err());
        assert!(validate_order(&order(json!({"checkpoint":"../x.safetensors"}))).is_err());
    }
    #[test]
    fn order_specific_engine_args() {
        let has = |a: &[String], f: &str| a.iter().any(|x| x == f);
        let a = order_args(&order(json!({"spectral":true})), vec![], None).unwrap();
        assert_eq!(a, ["--spectral", "on"]);
        assert!(order_args(&order(json!({"spectral":true,"shot":{"refs":["h3_a1.png"],"pins":[0]}})), vec![], None).unwrap().is_empty(), "有釘格就不開");
        assert!(order_args(&order(json!({"spectral":true,"shot":{"motion":vec!["h3_a1.png"; 22]}})), vec![], None).unwrap().is_empty(), "動作接續會被 Tela 拒拍");
        assert!(order_args(&order(json!({"spectral":true,"shot":{"frames":379}})), vec![], None).unwrap().is_empty(), "分窗會被 Tela 拒拍");
        assert!(order_args(&order(json!({"spectral":true,"shot":{"tune":{"spectral":"speed"}}})), vec![], None).unwrap().is_empty(), "鏡頭自己的設定優先，不重複給");
        let refine = json!({"mode":"refine"});
        assert!(order_args(&order(refine.clone()), vec![], None).is_err(), "沒裝放大器要講清楚");
        let a = order_args(&order(refine), vec![], Some(Path::new("up.safetensors"))).unwrap();
        assert_eq!(a, ["--latent-upscaler", "up.safetensors:denoise=0.3:size=1920x1088"]);
        let own = order(json!({"mode":"refine","shot":{"tune":{"extra":[["--latent-upscaler","mine.safetensors:x2"]]}}}));
        assert!(!has(&order_args(&own, vec![], None).unwrap(), "--latent-upscaler"));
    }
    #[test]
    fn stored_orders_reload_and_reserialize_identically() {
        // 送同一張單會逐位元組比對 order.json：舊單重新序列化不能多出新欄位
        let old = r#"{"shot":{"ticket":"50b8c38d-14c3-42c8-8ea4-b1f2c7b1f0b1","prompt":"紙船漂過池塘","seed":1,"frames":124,"size":"960x544","steps":8,"spark":true,"budget":5500,"first":null,"last":null,"refs":["h3_a1.png","h3_a2.png"],"motion":[],"loras":[{"name":"a.safetensors","strength":0.5}],"pins":[0,60],"silent":false,"checkpoint":null},"mode":"balanced","install":true,"install_only":false,"checkpoint":"eros-v1-int4.safetensors","device":null,"spectral":false,"keep":true}"#;
        let o: Order = serde_json::from_str(old).unwrap();
        assert!(validate_order(&o).is_ok());
        assert_eq!(serde_json::to_string(&o).unwrap(), old);
    }
    #[test]
    fn enlarge_reuses_the_order_and_keeps_old_ones_readable() {
        let q = |scale: f32, detail: Option<f32>| Enlarge {
            ticket: "50b8c38d-14c3-42c8-8ea4-b1f2c7b1f0b1".into(), scale, detail, budget: 0, device: None, install: false,
        };
        // 任意尺寸和片長都收，短到一格也要能過拍攝單檢查
        for (w, h, n) in [(704, 1280, 360), (1921, 1079, 1), (60, 60, 23)] {
            let o = enlarge_order(&q(2.0, None), (w, h, n, false)).unwrap();
            assert!(o.shot.silent && o.mode == Mode::Balanced && o.shot.length() == n);
            let again: Order = serde_json::from_slice(&serde_json::to_vec(&o).unwrap()).unwrap();
            assert_eq!(again.upscale, Some(Upscale { scale: 2.0, detail: None }));
        }
        let up = |scale| Upscale { scale, detail: None };
        assert_eq!([1.5, 2.0, 3.0, 4.0].map(|s| (up(s).passes(), up(s).resize().is_some())), [(1, true), (1, false), (2, true), (2, false)]);
        assert!(up(3.0).resize().unwrap().contains("iw*0.75/2"));
        for (scale, detail) in [(1.0, None), (4.5, None), (f32::NAN, None), (2.0, Some(1.5))] {
            assert!(enlarge_order(&q(scale, detail), (704, 1280, 360, true)).is_err(), "{scale} {detail:?}");
        }
        assert!(enlarge_order(&q(4.0, None), (2560, 1440, 24, true)).is_err());
        assert!(!serde_json::to_string(&order(json!({"mode":"balanced"}))).unwrap().contains("upscale"));
    }
    #[tokio::test]
    async fn publish_checks_audio_unless_silent() {
        let Some(ff) = crate::studio::tools(Path::new("沒有這裡")).ffmpeg else { return };
        let d = tempfile::tempdir().unwrap();
        let video = || async {
            run(cmd(&ff, d.path()).args(["-y", "-v", "error", "-f", "lavfi", "-i", "color=teal:s=64x64:r=24:d=1", "work.mp4"]), "色卡").await.unwrap()
        };
        video().await;
        assert!(publish(&ff, d.path(), "result.mp4", false).await.is_err(), "有聲的片少了音軌不能當成完成");
        assert!(!d.path().join("result.mp4").exists());
        publish(&ff, d.path(), "result.mp4", true).await.unwrap();
        assert!(d.path().join("result.mp4").is_file());
    }
}
