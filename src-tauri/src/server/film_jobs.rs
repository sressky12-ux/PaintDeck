//! 本機文字影片工作。安裝和推論都在收件後執行，舊版 ticket 仍能取片。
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
}
pub(super) fn valid_size(s: &str) -> bool {
    s.split_once('x').is_some_and(|(a, b)| {
        let ok = |x: &str| {
            x.parse::<u32>()
                .is_ok_and(|v| (256..=2048).contains(&v) && v % 32 == 0 && v.to_string() == x)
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
fn valid_model(n: &str) -> bool {
    lora_name_ok(n)
        && n.ends_with(".safetensors")
        && !n.starts_with('-')
        && !n.contains(['/', '\\'])
}
fn base_model(o: &Order) -> &str {
    o.checkpoint.as_deref().unwrap_or(CHECKPOINT)
}
fn locate(r: &Path, m: &Path, k: &str, n: &str) -> Option<PathBuf> {
    crate::tela::find(r, m, k, n).or_else(|| {
        let p = m.join(k).join(n);
        p.is_file().then_some(p)
    })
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
fn assets(app: &Shared, model: &str, mode: Mode) -> R<Vec<Asset>> {
    let r = root(app);
    let m = models(app);
    let mut out = vec![];
    let mut wanted = vec![
        ("diffusion_models", model),
        ("text_encoders", TEXT),
        ("vae", crate::tela::VAES[0]),
        ("vae", crate::tela::VAES[1]),
    ];
    match mode {
        Mode::Balanced => wanted.extend([("diffusion_models", DIFF), ("vae", DEC)]),
        Mode::Refine => wanted.push(("latent_upscale_models", UP)),
        _ => {}
    }
    for (k, n) in wanted {
        if locate(&r, &m, k, n).is_some() {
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
fn engine_for(gpus: &[Value]) -> Release {
    let mut pin = crate::tela::pinned();
    let new = gpus
        .iter()
        .filter_map(|g| g["driver"].as_str()?.split('.').next()?.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
        >= 580;
    if new && cfg!(windows) {
        pin.url = pin.url.replace("cu128", "cu134");
        pin.size = 482604509;
        pin.sha256 = "615f7e5f58e0d6904fac2bbacbe83673f0e14868e56e6690ee2eb0c481d4b80f".into();
    }
    pin
}
fn ready(r: &Path) -> bool {
    let state = crate::tela::load(r);
    crate::tela::exe(r).is_file()
        && state.version.is_some_and(|v| {
            v == crate::tela::PIN_TAG || crate::tela::newer(&v, crate::tela::PIN_TAG)
        })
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
 let mut choices=std::collections::BTreeSet::new();
 choices.insert(CHECKPOINT.to_string());
 for base in [m.join("tela"),r.join("models")]{
 if let Ok(rd)=std::fs::read_dir(base.join("diffusion_models")){
 for n in rd.flatten().filter_map(|e|e.file_name().into_string().ok()){
 if valid_model(&n)&&n!=DIFF{choices.insert(n);}
 }
 }}
 let needed=|mode|assets(&app,CHECKPOINT,mode).map(|items|json!(items)).unwrap_or_else(|e|json!({"error":e}));
 json!({"model_free":crate::maint::disk_usage(&m).map(|x|x.0),"data_free":crate::maint::disk_usage(&app.paths.data).map(|x|x.0),"ram_free":crate::setup::ram_available(),"devices":devices,"detected":detected,"vram":vram,"ram":crate::setup::ram_total(),"choices":choices,"default":CHECKPOINT,"engine":engine.tag,"engine_size":if ready(&r){0}else{engine.size},"cuda":if engine.url.contains("cu134"){"cu134"}else{"cu128"},"ffmpeg":crate::studio::tools(&app.paths.data).ffmpeg.is_some(),"fast":needed(Mode::Fast),"balanced":needed(Mode::Balanced),"refine":needed(Mode::Refine)})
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
    let model = base_model(o).to_owned();
    let copy = app.clone();
    let missing = blocking(move || assets(&copy, &model, mode)).await?;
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
fn arguments(app: &Shared, o: &Order) -> R<Vec<String>> {
    let s = &o.shot;
    let r = root(app);
    let m = models(app);
    let find = |k, n| {
        locate(&r, &m, k, n)
            .map(|p| p.to_string_lossy().into_owned())
            .ok_or_else(|| format!("模型不在原處：{n}"))
    };
    let checkpoint = find("diffusion_models", base_model(o))?;
    let text = find("text_encoders", TEXT)?;
    let mut args="--offline --quant dit=w4a8 --quant text=w4a8 --preload-codecs off --sampler lcm --shift 12/2 --cfg 1 --crf 16 --pix-fmt yuv420p".split_whitespace().map(String::from).collect::<Vec<_>>();
    args.extend([
        "--checkpoint".into(),
        checkpoint,
        "--text-encoder".into(),
        text,
        "--steps".into(),
        s.steps.to_string(),
        "--vram-budget".into(),
        format!("{}mb", s.budget),
        "--spark".into(),
        if s.spark { "on" } else { "off" }.into(),
    ]);
    if o.spectral {
        args.extend(["--spectral".into(), "on".into()]);
    }
    if o.mode == Mode::Refine {
        let (w, h) = s.size.split_once('x').ok_or("尺寸不符")?;
        let target = format!(
            "{}x{}",
            w.parse::<u32>().map_err(err)? * 2,
            h.parse::<u32>().map_err(err)? * 2
        );
        args.extend([
            "--latent-upscaler".into(),
            format!(
                "{}:denoise=0.3:size={target}",
                find("latent_upscale_models", UP)?
            ),
        ]);
    }
    let mut roots = app.paths.lora_roots();
    roots.push(r.join("models/loras"));
    let ls = resolve_loras(&roots, &s.loras)?;
    if ls.is_empty() {
        args.extend(["--lora".into(), "none".into()]);
    }
    for (p, st) in ls {
        args.extend(["--lora".into(), lora_arg(&p, st)])
    }
    Ok(args)
}
struct Server {
    process: tokio::process::Child,
    client: reqwest::Client,
    base: String,
    token: String,
    log_dir: PathBuf,
    key: (Vec<String>, Option<u16>, PathBuf),
}
static WARM: tokio::sync::Mutex<Option<Server>> = tokio::sync::Mutex::const_new(None);
pub(crate) async fn cool() {
    if let Some(mut s) = WARM.lock().await.take() {
        let _ = s.process.kill().await;
    }
}
impl Server {
    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.client
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
    }
    async fn serve(app: &Shared, o: &Order, d: &Path, args: Vec<String>) -> R<Self> {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").map_err(err)?;
        let address = socket.local_addr().map_err(err)?.to_string();
        let token = format!("{:032x}", rand::random::<u128>());
        let mut c = executable(app, o, d);
        log_to(&mut c, d, "serve.log")?;
        c.env("TELA_API_KEY", &token)
            .args(["serve", "--listen", &address])
            .args(&args);
        drop(socket);
        let mut s = Self {
            process: c.spawn().map_err(err)?,
            client: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(30))
                .build()
                .map_err(err)?,
            base: format!("http://{address}"),
            token,
            log_dir: d.to_owned(),
            key: (args, o.device, root(app)),
        };
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(300) {
            if s.process.try_wait().map_err(err)?.is_some() {
                return Err(render_error(d, "serve.log", "Tela 服務未啟動，請檢查 serve.log".into(), &o.shot.loras));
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
    async fn generate(&self, s: &Shot, d: &Path) -> R<()> {
        let res=self.client.post(format!("{}/v1/videos",self.base)).bearer_auth(&self.token).json(&json!({"prompt":s.prompt,"frames":s.frames,"seed":s.seed,"size":s.size,"steps":s.steps,"audio":"generate"})).send().await.map_err(err)?.error_for_status().map_err(err)?.json::<Value>().await.map_err(err)?;
        let id = res["id"].as_str().ok_or("Tela 沒有回傳任務編號")?;
        let route = format!("/v1/videos/{id}");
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
                    .await?
                }
                _ => return Err("Tela 服務生成失敗，請查看服務記錄".into()),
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
        let _ = self
            .client
            .delete(format!("{}{route}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await;
        Ok(())
    }
}
async fn generate(app: &Shared, o: &Order, d: &Path) -> R<()> {
    let args = arguments(app, o)?;
    let s = &o.shot;
    if o.keep && o.mode != Mode::Refine {
        let mut srv = WARM.lock().await.take();
        if let Some(prev) = srv.as_mut() {
            if prev.key.0 != args
                || prev.key.1 != o.device
                || prev.key.2 != root(app)
                || prev.process.try_wait().map_err(err)?.is_some()
            {
                let _ = prev.process.kill().await;
                srv = None;
            }
        }
        let mut server = match srv {
            Some(p) => p,
            None => {
                stage(d, "載入 Tela 服務").await?;
                Server::serve(app, o, d, args).await?
            }
        };
        server.generate(s, d).await
            .map_err(|e| render_error(&server.log_dir, "serve.log", e, &s.loras))?;
        if o.mode == Mode::Fast {
            let token = server.token.clone();
            *WARM.lock().await = Some(server);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(90)).await;
                let mut w = WARM.lock().await;
                if w.as_ref().is_some_and(|v| v.token == token) {
                    if let Some(mut old) = w.take() {
                        let _ = old.process.kill().await;
                    }
                }
            });
        } else {
            let _ = server.process.kill().await;
        }
    } else {
        cool().await;
        fs::write(d.join("prompt.txt"), &s.prompt)
            .await
            .map_err(err)?;
        let mut c = executable(app, o, d);
        log_to(&mut c, d, "render.log")?;
        run(
            c.arg("render").args(args).args([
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
                "-o",
                "work.mp4",
            ]),
            "Tela 拍攝",
        )
        .await.map_err(|e| render_error(d, "render.log", e, &s.loras))?;
    }
    Ok(())
}
async fn publish(ff: &Path, d: &Path, name: &str) -> R<()> {
    run(
        cmd(ff, d).args([
            "-v", "error", "-xerror", "-i", "work.mp4", "-map", "0:v:0", "-map", "0:a:0", "-f",
            "null", "-",
        ]),
        "驗證影音",
    )
    .await?;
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
    let _lock = SERIAL.lock().await;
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
        generate(app, o, d).await?;
        publish(
            &ff,
            d,
            if o.mode == Mode::Balanced {
                "draft.mp4"
            } else {
                "result.mp4"
            },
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
        stage(d, "初稿可播放，準備高清放大").await?;
        ensure(app, o, d, Mode::Balanced).await?;
        let _lease = acquire(s, d, cancel, app).await?;
        cool().await;
        stage(d, "RelayVSR 兩倍放大").await?;
        let mut c = executable(app, o, d);
        log_to(&mut c, d, "upscale.log")?;
        let r = root(app);
        let m = models(app);
        let file = locate(&r, &m, "diffusion_models", DIFF).ok_or("找不到放大模型")?;
        let vae = locate(&r, &m, "vae", DEC).ok_or("找不到放大解碼器")?;
        let spec = format!("{}:vae={}", file.display(), vae.display());
        run(
            c.args([
                "render",
                "--offline",
                "-i",
                "draft.mp4",
                "--upscaler",
                &spec,
                "--vram-budget",
                &format!("{}mb", s.budget),
                "--crf",
                "16",
                "-o",
                "work.mp4",
            ]),
            "高清放大",
        )
        .await?;
        publish(&ff, d, "result.mp4").await?;
    }
    fs::write(
        d.join("total.ms"),
        (prior + initial.elapsed().as_millis()).to_string(),
    )
    .await
    .map_err(err)?;
    stage(d, "成片已就緒").await
}
fn validate_order(o: &Order) -> R<()> {
    o.shot.validate()?;
    if o.shot.inputs().next().is_some() {
        return Err("含圖片及動作接續的鏡頭請使用原本模式".into());
    }

    if o.spectral && o.mode == Mode::Refine {
        return Err("原生精修不能開啟 Spectral".into());
    }
    if !valid_model(base_model(o)) {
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
        _=tokio::time::sleep(Duration::from_secs(14400))=>Err("等待逾時，請重新檢查資源".to_string()),
        r=work(&app,&o,&d,&token)=>r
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
pub(crate) async fn submit(State(app): State<Shared>, Json(o): Json<Order>) -> ApiResult {
    validate_order(&o).map_err(bad)?;
    let id = o.shot.ticket.clone();
    let d = path(&app, &id);
    let bytes = serde_json::to_vec(&o).map_err(internal)?;
    static ACCEPT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _accept = ACCEPT.lock().await;
    fs::create_dir_all(d.parent().unwrap())
        .await
        .map_err(internal)?;
    match fs::create_dir(&d).await {
        Ok(()) => {
            fs::write(d.join("order.tmp"), bytes)
                .await
                .map_err(internal)?;
            fs::rename(d.join("order.tmp"), d.join("order.json"))
                .await
                .map_err(internal)?;
            stage(&d, "排隊中").await.map_err(bad)?;
            fs::write(d.join("pending"), "1").await.map_err(internal)?;
            launch(app, o, d, false).map_err(bad)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if fs::read(d.join("order.json")).await.ok().as_ref() != Some(&bytes) {
                return Err(bad("任務編號已存在，請確認原拍攝單"));
            }
        }
        Err(e) => return Err(internal(e)),
    }
    Ok((axum::http::StatusCode::ACCEPTED, Json(json!({"ticket":id}))).into_response())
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
    Ok(Json(json!({"ticket":id,"running":running,"done":done,"phase":phase,"error":error,"draft":d.join("draft.mp4").is_file(),"first_ms":read("first.ms"),"total_ms":read("total.ms")})).into_response())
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
    fn dimensions() {
        assert!(valid_size("352x608") && valid_size("448x800") && valid_size("640x480"));
        for bad in ["--help", "352x../", "32x64", "0x0", "352x604"] {
            assert!(!valid_size(bad))
        }
    }
    #[test]
    fn names() {
        assert!(valid_model("自己的模型.safetensors"));
        for n in [
            "../a.safetensors",
            "-x.safetensors",
            "a:b.safetensors",
            "a.pt",
        ] {
            assert!(!valid_model(n))
        }
    }
}
