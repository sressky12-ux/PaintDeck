//! .pdFilm stores the already-normalized guide, not its original upload.
//! A second pass through x264/AAC changes both the guide and the output, even at the same seed.
use super::{run_tool, Kind};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

fn archive_name(name: &str, kind: Kind) -> bool {
    let ext = match kind {
        Kind::Video => ".mp4",
        Kind::Audio => ".wav",
        _ => return false,
    };
    let Some(body) = name.strip_prefix("h3_").and_then(|s| s.strip_suffix(ext)) else {
        return false;
    };
    let stem = if let Some(v) = body.strip_suffix("_full") {
        v
    } else if let Some((v, t)) = body.split_once("_t") {
        if !(1..=10).contains(&t.len()) || !t.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        v
    } else {
        body
    };
    (1..=128).contains(&stem.len()) && stem.bytes().all(|b| b.is_ascii_hexdigit())
}
fn regular_equal(path: &Path, data: &[u8]) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    if !meta.is_file() || meta.len() != data.len() as u64 {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 32768];
    data.chunks(buf.len())
        .all(|c| f.read_exact(&mut buf[..c.len()]).is_ok() && c == &buf[..c.len()])
}
// The container duration can include a longer audio stream. Match the actual 24 fps picture count.
pub(super) fn frames(stream: &Value) -> Option<u64> {
    if stream["codec_type"] != "video" || stream["avg_frame_rate"] != "24/1" {
        return None;
    }
    stream["nb_frames"]
        .as_str()?
        .parse::<u64>()
        .ok()
        .filter(|&n| n > 0)
}
fn check(v: &Value, kind: Kind) -> bool {
    let Some(streams) = v["streams"].as_array() else {
        return false;
    };
    let seconds = |x: &Value| {
        x.as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .is_some_and(|n| n.is_finite() && n > 0.)
    };
    if !seconds(&v["format"]["duration"]) {
        return false;
    }
    if kind == Kind::Audio {
        return streams.len() == 1
            && streams[0]["codec_type"] == "audio"
            && streams[0]["codec_name"] == "pcm_s16le"
            && streams[0]["channels"] == 2
            && streams[0]["sample_rate"] == "48000";
    }
    if kind != Kind::Video || !(1..=2).contains(&streams.len()) {
        return false;
    }
    let s = &streams[0];
    let bounded = |key: &str| {
        s[key]
            .as_u64()
            .is_some_and(|n| (2..=16384).contains(&n) && n % 2 == 0)
    };
    s["codec_type"] == "video"
        && s["codec_name"] == "h264"
        && s["pix_fmt"] == "yuv420p"
        && bounded("width")
        && bounded("height")
        && frames(s).is_some_and(|n| n >= 5)
        && (streams.len() == 1
            || streams[1]["codec_type"] == "audio" && streams[1]["codec_name"] == "aac")
}

pub(super) fn restore(
    input: &Path,
    probe: &Path,
    original: &str,
    bytes: &[u8],
    kind: Kind,
) -> Result<Value, String> {
    let (suffix, mux, label, signature) = match kind {
        Kind::Video => (".mp4", "mov", "video", bytes.get(4..8) == Some(b"ftyp")),
        Kind::Audio => (
            ".wav",
            "wav",
            "audio",
            bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"),
        ),
        _ => return Err("只用於作品參考影音".into()),
    };
    if !archive_name(original, kind) || !signature {
        return Err("備份的影音檔名或內容不符".into());
    }
    // Never use the archive's proposed name as a write target, or replace a local file.
    // This namespace is different from the normalizer's 12-digit keys.
    let fresh = format!("h3_{:x}_full{suffix}", Sha256::digest(bytes));
    let old = input.join(original);
    let reuse = regular_equal(&old, bytes);
    let name = if reuse { original.to_owned() } else { fresh };
    let dst = input.join(&name);
    let mut pending = None;
    if !reuse && !regular_equal(&dst, bytes) {
        if dst.try_exists().map_err(|e| e.to_string())? {
            return Err("同名參考檔內容不同，未覆寫".into());
        }
        let mut part = tempfile::Builder::new()
            .prefix(".pd-media-")
            .suffix(suffix)
            .tempfile_in(input)
            .map_err(|e| e.to_string())?;
        part.write_all(bytes).map_err(|e| e.to_string())?;
        pending = Some(part.into_temp_path());
    }
    let file: &Path = pending.as_deref().unwrap_or(dst.as_path());
    let mut args=["-v","error","-protocol_whitelist","file","-f",mux,
        "-show_entries","stream=codec_name,codec_type,width,height,pix_fmt,nb_frames,avg_frame_rate,sample_rate,channels:format=duration",
        "-of","json"].map(String::from).to_vec();
    args.push(file.to_string_lossy().into_owned());
    let data = run_tool(probe, &args).map_err(|_| "無法確認備份影音格式，請從原作重新備份")?;
    let v: Value = serde_json::from_str(&data).map_err(|_| "讀不到備份影音資訊")?;
    if !check(&v, kind) {
        return Err("備份影音不是已轉好的 24 fps MP4 或 48 kHz WAV，請從原作重新備份".into());
    }
    if let Some(part) = pending {
        if part.persist_noclobber(&dst).is_err() && !regular_equal(&dst, bytes) {
            return Err("參考檔儲存失敗或同名衝突，未覆寫".into());
        }
    }
    let st = &v["streams"][0];
    let secs = v["format"]["duration"]
        .as_str()
        .and_then(|x| x.parse::<f64>().ok());
    Ok(
        json!({"name":name,"kind":label,"w":st["width"].as_u64().unwrap_or(0),
        "h":st["height"].as_u64().unwrap_or(0),"secs":secs,"frames":frames(st),"audio":kind==Kind::Audio||!v["streams"][1].is_null(),"preserved":true}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn take_picture_count_not_soundtrack_duration() {
        let mut v = json!({"codec_type":"video","avg_frame_rate":"24/1","nb_frames":"56","duration":"2.54"});
        assert_eq!(frames(&v), Some(56));
        v["nb_frames"] = json!("N/A");
        assert_eq!(frames(&v), None);
        v["nb_frames"] = json!("0");
        assert_eq!(frames(&v), None);
        v["nb_frames"] = json!("56");
        v["avg_frame_rate"] = json!("30000/1001");
        assert_eq!(frames(&v), None);
    }

    #[test]
    fn typed_names() {
        for n in ["h3_af.mp4", "h3_cde_t12233.mp4", "h3_0_full.mp4"] {
            assert!(archive_name(n, Kind::Video))
        }
        for n in [
            "h3_.mp4",
            "../h3_f.mp4",
            "h3_a/b.mp4",
            "h3_x.mp4",
            "h3_a_t.mp4",
            "h3_a_full.wav",
            "h3_ab.mp4:foo",
        ] {
            assert!(!archive_name(n, Kind::Video))
        }
        assert!(archive_name("h3_ae1_full.wav", Kind::Audio));
    }
    #[test]
    fn only_canonical_formats() {
        let mut v = json!({"format":{"duration":"2.33"},"streams":[{"codec_type":"video","codec_name":"h264","width":960,"height":544,"pix_fmt":"yuv420p","nb_frames":"56","avg_frame_rate":"24/1"}]});
        assert!(check(&v, Kind::Video));
        assert!(!check(&v, Kind::Audio));
        for (field, value) in [
            ("width", json!(1)),
            ("height", json!(65536)),
            ("avg_frame_rate", json!("30/1")),
            ("pix_fmt", json!("rgb24")),
            ("nb_frames", json!("4")),
            ("codec_name", json!("hevc")),
        ] {
            let mut bad = v.clone();
            bad["streams"][0][field] = value;
            assert!(!check(&bad, Kind::Video))
        }
        v["streams"]
            .as_array_mut()
            .unwrap()
            .push(json!({"codec_type":"audio","codec_name":"aac"}));
        assert!(check(&v, Kind::Video));
        v["streams"][1]["codec_type"] = json!("attachment");
        assert!(!check(&v, Kind::Video));
        let mut a = json!({"format":{"duration":"4.35"},"streams":[{"codec_type":"audio","codec_name":"pcm_s16le","sample_rate":"48000","channels":2}]});
        assert!(check(&a, Kind::Audio));
        a["streams"][0]["channels"] = json!(6);
        assert!(!check(&a, Kind::Audio));
    }
    #[test]
    fn compare_content_not_names() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("h3_f_full.mp4");
        let mut data = vec![9; 98377];
        assert!(!regular_equal(&p, &data));
        fs::write(&p, &data).unwrap();
        assert!(regular_equal(&p, &data));
        data[75000] = 7;
        assert!(!regular_equal(&p, &data));
        assert!(restore(
            dir.path(),
            Path::new("not_called"),
            "h3_f_full.mp4",
            &data,
            Kind::Video
        )
        .is_err());
        assert_eq!(fs::read(p).unwrap()[75000], 9);
    }
}
