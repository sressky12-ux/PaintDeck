//! 影音工作台離線輸出。只接受數字剪點和 multipart 內的素材索引。
use super::{bad, internal, ApiResult, Shared};
use axum::{
    body::Body,
    extract::{Multipart, State},
    response::IntoResponse,
};
use futures_util::StreamExt;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command};
use tokio_util::io::ReaderStream;

#[path = "film_scan.rs"]
pub(super) mod scan;
#[path = "film_graph.rs"]
mod film_graph;
use film_graph::{graph, Plan, Streams};

fn command(path: &Path, dir: &Path) -> Command {
    let mut c = Command::new(path);
    c.current_dir(dir)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .args(["-v", "error"]);
    #[cfg(windows)]
    c.creation_flags(0x08000000);
    c
}
fn input_options(name: &str) -> [&str; 6] {
    [
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        "mov,matroska,webm,avi,mpegts,wav,mp3,flac,aac,ogg,png_pipe,image2",
        "-i",
        name,
    ]
}
static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
pub async fn render(State(app): State<Shared>, mut form: Multipart) -> ApiResult {
    let _permit = SLOT.try_acquire().map_err(|_| bad("另一部影片正在輸出"))?;
    let tools = crate::studio::tools(&app.paths.data);
    let ff = tools.ffmpeg.ok_or_else(|| bad("請在剪輯台安裝 FFmpeg"))?;
    let probe = tools.ffprobe.ok_or_else(|| bad("缺少 ffprobe"))?;
    let tmp = tempfile::Builder::new()
        .prefix("film-")
        .tempdir_in(&app.paths.data)
        .map_err(internal)?;
    let dir = tmp.path();
    let mut plan = None;
    let mut files = 0usize;
    while let Some(mut field) = form.next_field().await.map_err(|_| bad("上傳中斷"))? {
        match field.name() {
            Some("plan") if plan.is_none() => {
                let mut bytes = vec![];
                while let Some(chunk) = field.chunk().await.map_err(|_| bad("清單上傳失敗"))?
                {
                    if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
                        return Err(bad("清單過大"));
                    }
                    bytes.extend_from_slice(&chunk)
                }
                plan = Some(
                    serde_json::from_slice::<Plan>(&bytes).map_err(|_| bad("輸出清單格式錯誤"))?,
                );
            }
            Some("file") if files < film_graph::MAX_INPUTS => {
                let mut out = tokio::fs::File::create(dir.join(format!("in{files}")))
                    .await
                    .map_err(internal)?;
                while let Some(chunk) = field.chunk().await.map_err(|_| bad("素材上傳失敗"))?
                {
                    out.write_all(&chunk).await.map_err(internal)?
                }
                out.flush().await.map_err(internal)?;
                files += 1;
            }
            _ => return Err(bad("素材數或欄位無效")),
        }
    }
    let p = plan.ok_or_else(|| bad("缺少剪輯清單"))?;
    let mut streams = vec![];
    for i in 0..files {
        let name = format!("in{i}");
        let r = tokio::time::timeout(
            Duration::from_secs(45),
            command(&probe, dir)
                .args(["-show_entries", "stream=codec_type", "-of", "csv=p=0"])
                .args(input_options(&name))
                .output(),
        )
        .await
        .map_err(|_| bad("讀取素材逾時"))?
        .map_err(internal)?;
        if !r.status.success() {
            return Err(bad(format!("無法解碼素材 {}", i + 1)));
        }
        let text = String::from_utf8_lossy(&r.stdout);
        streams.push(Streams {
            video: text.lines().any(|s| s.starts_with("video")),
            audio: text.lines().any(|s| s.starts_with("audio")),
        });
    }
    let render = graph(&p, &streams).map_err(bad)?;
    let mut cmd = command(&ff, dir);
    cmd.args(["-nostdin", "-filter_complex_threads", "2"]);
    for &f in &render.inputs {
        cmd.args(["-threads", "2"]).args(input_options(&format!("in{f}")));
    }
    let filters = render.filters;
    if filters.len() + render.inputs.len() * 140 < 27000 {
        cmd.args(["-filter_complex", &filters]);
    } else {
        tokio::fs::write(dir.join("filters"), filters)
            .await
            .map_err(internal)?;
        let version = command(&ff, dir)
            .arg("-version")
            .output()
            .await
            .map_err(internal)?;
        let old = String::from_utf8_lossy(&version.stdout)
            .split_whitespace()
            .nth(2)
            .and_then(|v| {
                v.trim_start_matches('n')
                    .split('.')
                    .next()?
                    .parse::<u32>()
                    .ok()
            })
            .is_some_and(|n| n < 7);
        cmd.args([
            if old {
                "-filter_complex_script"
            } else {
                "-/filter_complex"
            },
            "filters",
        ]);
    }
    let r = cmd
        .args([
            "-map",
            "[outv]",
            "-map",
            "[outa]",
            "-c:v",
            "libx264",
            "-threads",
            "4",
            "-preset",
            "veryfast",
            "-crf",
            "18",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-movflags",
            "+faststart",
            "output.mp4",
        ])
        .output()
        .await
        .map_err(internal)?;
    if !r.status.success() {
        return Err(bad(format!(
            "影片輸出失敗：{}",
            String::from_utf8_lossy(&r.stderr)
                .chars()
                .take(400)
                .collect::<String>()
        )));
    }
    let f = tokio::fs::File::open(dir.join("output.mp4"))
        .await
        .map_err(internal)?;
    let size = f.metadata().await.map_err(internal)?.len();
    let stream = ReaderStream::new(f).map(move |item| {
        let _keep = &tmp;
        item
    });
    Ok((
        [
            ("content-type", "video/mp4"),
            ("x-paintdeck-sharpen", if p.clips.iter().any(|c| c.sharpen != 0) { "on" } else { "off" }),
            ("x-paintdeck-frames", render.total.to_string().as_str()),
            ("x-paintdeck-film", "tracks,subtitles,grade,seam"),
            ("content-length", &size.to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}
