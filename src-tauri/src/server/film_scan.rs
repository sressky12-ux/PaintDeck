//! 只回傳所選範圍的 64×36 RGB 縮圖。沿用匯出的解碼限制及單一工作槽。
use super::{bad, command, input_options, internal, ApiResult, Multipart, Shared, State, SLOT};
use axum::{extract::Query, response::IntoResponse};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

#[derive(serde::Deserialize)]
pub struct Range {
    start: u32,
    frames: u32,
}

pub async fn analyze(
    State(app): State<Shared>,
    Query(range): Query<Range>,
    mut form: Multipart,
) -> ApiResult {
    if range.start > 12 * 3600 * 24 || !(1..=7200).contains(&range.frames) {
        return Err(bad("請將掃描範圍限制在五分鐘內"));
    }
    let _permit = SLOT.try_acquire().map_err(|_| bad("另一部影片正在處理"))?;
    let ff = crate::studio::tools(&app.paths.data)
        .ffmpeg
        .ok_or_else(|| bad("缺少 FFmpeg"))?;
    let tmp = tempfile::Builder::new()
        .prefix("scan-")
        .tempdir_in(&app.paths.data)
        .map_err(internal)?;
    let mut field = form
        .next_field()
        .await
        .map_err(|_| bad("讀取失敗"))?
        .ok_or_else(|| bad("缺少影片"))?;
    if field.name() != Some("file") {
        return Err(bad("請傳入影片檔"));
    }
    let mut out = tokio::fs::File::create(tmp.path().join("source"))
        .await
        .map_err(internal)?;
    while let Some(chunk) = field.chunk().await.map_err(|_| bad("上傳中斷"))? {
        out.write_all(&chunk).await.map_err(internal)?;
    }
    out.flush().await.map_err(internal)?;
    drop(out);
    let result = tokio::time::timeout(
        Duration::from_secs(180),
        command(&ff, tmp.path())
            .args([
                "-nostdin",
                "-threads",
                "2",
                "-ss",
                &format!("{:.9}", range.start as f64 / 24.0),
            ])
            .args(input_options("source"))
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-vf",
                "fps=24,scale=64:36:flags=area",
                "-frames:v",
                &range.frames.to_string(),
                "-pix_fmt",
                "rgb24",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .output(),
    )
    .await
    .map_err(|_| bad("掃描逾時"))?
    .map_err(internal)?;
    if !result.status.success() || result.stdout.len() != range.frames as usize * 64 * 36 * 3 {
        return Err(bad("未能精準解碼此範圍"));
    }
    Ok((
        [
            ("content-type", "application/octet-stream"),
            ("cache-control", "no-store"),
        ],
        result.stdout,
    )
        .into_response())
}
