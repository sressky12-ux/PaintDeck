//! 回傳選取區間的縮圖或立體聲樣本峰值。沿用匯出的解碼限制及單一工作槽。
use super::{ApiResult, Multipart, SLOT, Shared, State, bad, command, input_options, internal};
use axum::{extract::Query, response::IntoResponse};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

#[derive(serde::Deserialize)]
pub struct Range {
    start: u32,
    frames: u32,
    #[serde(default)]
    audio: bool,
}

fn peak_result(buf: &[u8]) -> Option<serde_json::Value> {
    let raw = std::str::from_utf8(buf)
        .ok()?
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("lavfi.astats.Overall.Peak_level="))?;
    if raw == "-inf" {
        return Some(serde_json::json!({"peak_db":null,"silent":true}));
    }
    let db = raw.parse::<f64>().ok().filter(|n| n.is_finite())?;
    Some(serde_json::json!({"peak_db":db,"silent":false}))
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
    if range.audio {
        // Mirror film_graph::audio: resample, stereo, then trim by sample. Never sum L+R for a peak.
        // astats is cumulative; regrouping bounds the metadata output to 3000 records in 5 min.
        let first = u64::from(range.start) * 2000;
        let end = first + u64::from(range.frames) * 2000;
        let filter = format!(
            "aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,atrim=start_sample={first}:end_sample={end},asetnsamples=n=4800:p=0,astats=metadata=1:reset=0:measure_perchannel=none:measure_overall=Peak_level,ametadata=mode=print:key=lavfi.astats.Overall.Peak_level:file=-"
        );
        let scan = tokio::time::timeout(
            Duration::from_secs(180),
            command(&ff, tmp.path())
                .args(["-nostdin", "-threads", "2"])
                .args(input_options("source"))
                .args(["-map", "0:a:0", "-vn", "-af", &filter, "-f", "null", "-"])
                .output(),
        )
        .await
        .map_err(|_| bad("聲音掃描逾時"))?
        .map_err(internal)?;
        if !scan.status.success() {
            return Err(bad("片段沒有可解碼的音軌，或 FFmpeg 不支援峰值掃描"));
        }
        let peak = peak_result(&scan.stdout).ok_or_else(|| bad("選取範圍沒有聲音樣本"))?;
        return Ok(([("cache-control", "no-store")], axum::Json(peak)).into_response());
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_query_is_opt_in() {
        let range: Range = serde_json::from_str(r#"{"start":1,"frames":2}"#).unwrap();
        assert!(!range.audio);
    }
    #[test]
    fn last_peak_and_silence() {
        let line = b"frame:0\nlavfi.astats.Overall.Peak_level=-8.2\r\nframe:1\nlavfi.astats.Overall.Peak_level=0.34\r\n";
        assert_eq!(peak_result(line).unwrap()["peak_db"], 0.34);
        assert_eq!(
            peak_result(b"lavfi.astats.Overall.Peak_level=-inf").unwrap()["silent"],
            true
        );
        assert!(peak_result(b"lavfi.astats.Overall.Peak_level=NaN").is_none());
        assert!(peak_result(b"").is_none());
    }
}
