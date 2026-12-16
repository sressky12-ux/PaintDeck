//! 本機 Tela。只有服務端能選擇程式與模型來源，瀏覽器只提供拍攝資料。
use super::{bad, internal, ApiResult, Shared};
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
    sync::Mutex,
    time::Duration,
};
use tokio::{fs, process::Command};
use tokio_util::{io::ReaderStream, sync::CancellationToken};

const CHECKPOINT: &str = "eros-v1-int4.safetensors";
const TEXT: &str = "qwen3vl_32b_minimax_h3_int4.safetensors";
const BIN: &str = if cfg!(windows) {
    "bin/bin/tela.exe"
} else {
    "bin/bin/tela"
};
static ACTIVE: Mutex<Option<(String, CancellationToken)>> = Mutex::new(None);
fn root(app: &Shared) -> PathBuf {
    std::env::var_os("PAINTDECK_TELA_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| app.paths.data.join("tela"))
}
fn missing(root: &Path) -> Vec<String> {
    [
        BIN,
        "models/diffusion_models/eros-v1-int4.safetensors",
        "models/text_encoders/qwen3vl_32b_minimax_h3_int4.safetensors",
        "models/vae/minimax_h3_video_vae_int8_convrot.safetensors",
        "models/vae/minimax_h3_audio_vae_fp32.safetensors",
    ]
    .into_iter()
    .filter(|p| !root.join(p).is_file())
    .map(String::from)
    .collect()
}
pub async fn info(State(app): State<Shared>) -> ApiResult {
    let mut needs = missing(&root(&app));
    if crate::studio::tools(&app.paths.data).ffmpeg.is_none() {
        needs.push("FFmpeg".into())
    }
    Ok(Json(json!({"available":needs.is_empty(),"missing":needs,"model":CHECKPOINT,"busy":ACTIVE.lock().unwrap().is_some()})).into_response())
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
        if !matches!(
            self.size.as_str(),
            "864x480" | "960x544" | "1344x768" | "1920x1088"
        ) || !(4..=16).contains(&self.steps)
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
async fn render(root: &Path, dir: &Path, input: &Path, ff: &Path, s: &Shot) -> Result<(), String> {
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
    let mut c = cmd(&root.join(BIN), wd);
    c.env("TELA_MODELS", root.join("models"))
        .env("TEMP", wd)
        .env("TMP", wd)
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log)
        .args([
            "render",
            "--offline",
            "--checkpoint",
            CHECKPOINT,
            "--lora",
            "none",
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
    run(c.args(["-o", "raw.mp4"]), "Tela 拍攝").await?;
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
pub async fn shoot(State(app): State<Shared>, Json(s): Json<Shot>) -> ApiResult {
    s.validate().map_err(bad)?;
    let root = root(&app);
    if !missing(&root).is_empty() {
        return Err(bad("缺少 Tela 或模型"));
    }
    let ff = crate::studio::tools(&app.paths.data)
        .ffmpeg
        .ok_or_else(|| bad("缺少 FFmpeg"))?;
    let input = app.paths.input.clone();
    if s.inputs().any(|n| !input.join(n).is_file()) {
        return Err(bad("拍攝素材已遺失，請重新選取"));
    }
    if let Ok(q) = app.comfy.get("/queue").await {
        if ["queue_running", "queue_pending"]
            .iter()
            .any(|k| q[*k].as_array().is_some_and(|a| !a.is_empty()))
        {
            return Err(bad("ComfyUI 有工作，請稍後再拍"));
        }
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
        let result = tokio::select! {
        _=cancel.cancelled()=>Err("拍攝已停止".into()),
        _=tokio::time::sleep(Duration::from_secs(7200))=>Err("拍攝逾時".into()),
        r=render(&root,&dir,&input,&ff,&s)=>r,
        };
        if let Err(e) = result {
            let _ = fs::write(dir.join("error.txt"), e).await;
        }
        *ACTIVE.lock().unwrap() = None;
    });
    Ok(Json(json!({"ticket":ticket})).into_response())
}
pub async fn stop(Id(id): Id<String>) -> ApiResult {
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
    if ACTIVE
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
}
