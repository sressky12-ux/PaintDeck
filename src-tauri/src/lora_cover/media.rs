//! 下載、拖入和補抓共用。保留 GIF、動態 WebP 和短片，按內容決定副檔名。
//! 只接收已篩選的來源，不把模型下載的授權標頭帶給媒體主機。
use super::Source;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::Path,
    sync::{Mutex, OnceLock},
    time::Duration,
};

pub fn is_clip(url: &str, kind: &str) -> bool {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    kind.eq_ignore_ascii_case("video") || path.ends_with(".mp4") || path.ends_with(".webm")
}

// 動圖只拿原檔，避免 CDN 的轉檔或縮圖參數把動畫變成第一格。
pub fn maybe_animated(url: &str) -> bool {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    path.ends_with(".gif") || path.ends_with(".webp")
}

pub fn sample(url: &str, nsfw: i64, video: bool) -> Value {
    let mut item = json!({"url":url, "nsfw":nsfw});
    if video {
        item["type"] = json!("video");
    }
    item
}

fn civitai_samples(v: &Value, small: bool) -> Vec<Value> {
    v["images"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let raw = item["url"].as_str()?.trim();
            if !raw.starts_with("https://") {
                return None;
            }
            let kind = item["type"].as_str().unwrap_or("image");
            let video = is_clip(raw, kind);
            if !video && !kind.eq_ignore_ascii_case("image") {
                return None;
            }
            let url = if small && !video && !maybe_animated(raw) {
                crate::civitai::img_small(raw, 450)
            } else {
                raw.to_owned()
            };
            Some(sample(&url, item["nsfwLevel"].as_i64().unwrap_or(1), video))
        })
        .collect()
}

fn priority(item: &Value) -> (bool, i64) {
    (item["type"] == "video", item["nsfw"].as_i64().unwrap_or(1))
}

/// 樣張沿用作者順序，選封面才優先取低尺度的圖片。若超過六張，把選中的封面也帶回去。
pub fn civitai_gallery(v: &Value) -> (Value, Vec<Value>) {
    let mut items = civitai_samples(v, true);
    let cover = items
        .iter()
        .min_by_key(|i| priority(i))
        .cloned()
        .unwrap_or(Value::Null);
    items.truncate(6);
    if items.len() == 6 && !items.contains(&cover) {
        items[5] = cover.clone();
    }
    (cover, items)
}

pub fn civitai_sources(v: &Value) -> Vec<Source> {
    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    // 先換下一張小圖；所有縮圖都無效時再試原網址。影片網址不改轉碼參數。
    for small in [true, false] {
        let mut samples = civitai_samples(v, small);
        samples.sort_by_key(priority);
        for item in samples {
            let Some(url) = item["url"].as_str() else {
                continue;
            };
            if seen.insert(url.to_string()) {
                sources.push(Source::Img {
                    url: url.to_string(),
                    nsfw: item["nsfw"].as_i64(),
                });
            }
        }
    }
    sources
}

/// 只留魔搭的公開媒體路徑。表單和匯入的備註都不可信，不接受其他主機、帶帳密的網址或任意查詢參數。
pub fn ms_urls(id: &str, input: &Value) -> Vec<String> {
    if !crate::modelhub::ms_id_ok(id) {
        return Vec::new();
    }
    let mut urls = Vec::new();
    for item in input.as_array().into_iter().flatten().take(12) {
        let Some(raw) = item
            .as_str()
            .or_else(|| item["url"].as_str())
            .filter(|u| u.len() <= 2048)
        else {
            continue;
        };
        let Ok(mut u) = reqwest::Url::parse(raw) else {
            continue;
        };
        if u.scheme() != "https"
            || !u.username().is_empty()
            || u.password().is_some()
            || u.port().is_some()
        {
            continue;
        }
        match u.host_str() {
            Some("resources.modelscope.cn") => {}
            Some("modelscope.cn" | "www.modelscope.cn")
                if u.path().starts_with(&format!("/models/{id}/resolve/")) => {}
            _ => continue,
        }
        u.set_query(None);
        u.set_fragment(None);
        let s = u.to_string();
        if !urls.contains(&s) {
            urls.push(s);
        }
        if urls.len() == 6 {
            break;
        }
    }
    urls
}

pub fn ms_sources(urls: &[String]) -> Vec<Source> {
    let mut out = Vec::new();
    for small in [true, false] {
        for url in urls {
            let url = if small {
                crate::modelhub::ms_thumb(url)
            } else {
                url.clone()
            };
            let s = Source::Img { url, nsfw: None };
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct Saved {
    pub file: String,
    pub nsfw: i64,
}

/// 比對這次補抓的目標。改備註或強度不影響補抓，換來源、版本或預覽則不再寫入。
pub fn identity(meta: Option<&Map<String, Value>>) -> [Option<Value>; 4] {
    ["source", "modelId", "versionId", "preview"].map(|k| meta.and_then(|m| m.get(k)).cloned())
}

pub fn custom(meta: &Map<String, Value>) -> bool {
    meta.get("preview_custom") == Some(&Value::Bool(true))
        || meta
            .get("preview")
            .and_then(Value::as_str)
            .is_some_and(super::is_custom_file)
}

impl Saved {
    pub fn apply(&self, meta: &mut Map<String, Value>) {
        if custom(meta) {
            return;
        }
        meta.insert("preview".into(), json!(self.file));
        meta.insert("preview_nsfw".into(), json!(self.nsfw));
        meta.remove("preview_t");
    }
}

pub type Down = Mutex<HashSet<String>>;

fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .proxy(crate::net::proxy())
            .pool_max_idle_per_host(0)
            .user_agent("Mozilla/5.0 (anima-app lora-cover)")
            .connect_timeout(Duration::from_secs(6))
            .timeout(Duration::from_secs(12))
            .build()
            .expect("建立預覽 HTTP client")
    })
}

const IMAGE_LIMIT: usize = 15 << 20;
const VIDEO_LIMIT: usize = 32 << 20;

// 有些 CDN 會回 200 的登入頁、錯誤訊息或錯誤的 Content-Type，不依網址副檔名判斷。
fn extension(data: &[u8]) -> Option<&'static str> {
    if data.len() < 24 {
        return None;
    }
    if data[4..8] == *b"ftyp"
        && data.windows(4).any(|s| s == b"moov")
        && data.windows(4).any(|s| s == b"mdat")
    {
        return Some("mp4");
    }
    if data.starts_with(b"\x1a\x45\xdf\xa3")
        && data[..data.len().min(128)].windows(4).any(|s| s == b"webm")
    {
        return Some("webm");
    }
    if data.len() > IMAGE_LIMIT || !super::is_image(data) {
        return None;
    }
    if data.starts_with(b"GIF89a") || data.starts_with(b"GIF87a") {
        return (data.last() == Some(&0x3b) && data.contains(&0x2c)).then_some("gif");
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let ext = match reader.format()? {
        image::ImageFormat::Jpeg => "jpg",
        image::ImageFormat::Png => "png",
        image::ImageFormat::WebP => "webp",
        _ => return None,
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 << 20);
    reader.limits(limits);
    reader.decode().ok()?;
    Some(ext)
}

async fn get(client: &reqwest::Client, url: &str, down: &Down) -> Option<Vec<u8>> {
    let host = reqwest::Url::parse(url).ok()?.host_str()?.to_owned();
    if down.lock().ok()?.contains(&host) {
        return None;
    }
    let mut response = match client.get(url).send().await {
        Ok(r) if r.status() == reqwest::StatusCode::OK => r,
        Err(e) if e.is_connect() && !e.is_timeout() => {
            down.lock().ok()?.insert(host);
            return None;
        }
        _ => return None,
    };
    if response
        .content_length()
        .is_some_and(|n| n > VIDEO_LIMIT as u64)
    {
        return None;
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if data.len() + chunk.len() > VIDEO_LIMIT {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    Some(data)
}

// 名稱連同子目錄、內容一起雜湊，避免同名 LoRA 互蓋或更新後仍命中舊快取。
fn save(dir: &Path, name: &str, data: &[u8], nsfw: i64, broken: Option<&str>) -> Option<Saved> {
    let ext = extension(data)?;
    let hash = Sha256::new()
        .chain_update(name)
        .chain_update([0])
        .chain_update(data)
        .finalize();
    let file = format!("cover_{}.{ext}", &format!("{hash:x}")[..24]);
    std::fs::create_dir_all(dir).ok()?;
    let dest = dir.join(&file);
    // 格式合法也可能缺少解碼器。若瀏覽器回報這份內容無法顯示，繼續試下一張。
    // 磁碟上的檔案若已截斷或損毀則允許用原始內容修復。
    if broken == Some(file.as_str())
        && dest.metadata().is_ok_and(|m| m.len() == data.len() as u64)
        && std::fs::read(&dest)
            .as_deref()
            .is_ok_and(|bytes| bytes == data)
    {
        return None;
    }
    let tmp = dir.join(format!("{}.{:016x}.part", file, rand::random::<u64>()));
    std::fs::write(&tmp, data)
        .and_then(|()| std::fs::rename(&tmp, dest))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
        .ok()?;
    Some(Saved { file, nsfw })
}

async fn try_candidates(
    client: &reqwest::Client,
    dir: &Path,
    name: &str,
    sources: &[Source],
    down: &Down,
    broken: Option<&str>,
) -> Option<Saved> {
    for s in sources.iter().take(16) {
        let Source::Img { url, nsfw } = s else {
            continue;
        };
        let Some(data) = get(client, url, down).await else {
            continue;
        };
        let (dir, name, level) = (dir.to_owned(), name.to_owned(), nsfw.unwrap_or(1));
        let rejected = broken.map(str::to_owned);
        if let Ok(Some(saved)) = tokio::task::spawn_blocking(move || {
            save(&dir, &name, &data, level, rejected.as_deref())
        })
        .await
        {
            return Some(saved);
        }
    }
    None
}

/// 封面失敗不會阻止模型入庫。總時間、有無 Content-Length、網路斷線都有限制。
pub async fn fetch(
    dir: &Path,
    name: &str,
    sources: &[Source],
    down: &Down,
    broken: Option<&str>,
) -> Option<Saved> {
    tokio::time::timeout(
        Duration::from_secs(26),
        try_candidates(http(), dir, name, sources, down, broken),
    )
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lora_cover::Covers;

    #[test]
    fn movie_only_version_keeps_the_url_and_rating() {
        let v = json!({"images":[
            {"url":null}, {"url":""},
            {"url":"https://image.civitai.com/x/original=true/sample?id=2","type":"video","nsfwLevel":4},
            {"url":"https://image.civitai.com/x/width=900/b.WEBM?t=3","nsfwLevel":2}
        ]});
        let (cover, images) = civitai_gallery(&v);
        assert_eq!(images.len(), 2);
        assert_eq!(images[0]["url"], v["images"][2]["url"]);
        assert_eq!(
            cover,
            json!({"url":v["images"][3]["url"],"type":"video","nsfw":2})
        );
        assert_eq!(
            civitai_sources(&v)[0],
            Source::Img {
                url: v["images"][3]["url"].as_str().unwrap().into(),
                nsfw: Some(2)
            }
        );
    }

    #[test]
    fn url_fallback_is_ordered_and_deduplicated() {
        let v = json!({"images":[
            {"url":"https://image.civitai.com/x/original=true/a.jpg","nsfwLevel":4},
            {"url":"https://image.civitai.com/x/width=450/b.jpg","nsfwLevel":1},
            {"url":"https://image.civitai.com/x/width=450/b.jpg","nsfwLevel":1},
            {"url":"https://image.civitai.com/x/c.mp4","type":"video"}
        ]});
        let sources = civitai_sources(&v);
        assert_eq!(sources.len(), 4);
        assert!(matches!(&sources[0],Source::Img{url,..} if url.ends_with("b.jpg")));
        assert!(matches!(&sources[1],Source::Img{url,..} if url.ends_with("width=450/a.jpg")));
        assert!(matches!(&sources[2],Source::Img{url,..} if url.ends_with("c.mp4")));
        assert!(matches!(&sources[3],Source::Img{url,..} if url.ends_with("original=true/a.jpg")));
    }

    #[test]
    fn modelscope_only_uses_public_media_and_retains_old_lookup() {
        let id = "author/name";
        let images = json!([
            {"url":"https://resources.modelscope.cn/clip.mp4?signature=abc"},
            {"url":"https://resources.modelscope.cn/a.gif"},
            "http://resources.modelscope.cn/b.gif", "https://resources.modelscope.cn.example.com/test",
            "https://resources.modelscope.cn@other.invalid/example", "https://other.invalid/test",
            "https://modelscope.cn/models/other/repo/resolve/master/a.jpg"
        ]);
        let urls = ms_urls(id, &images);
        assert_eq!(
            urls,
            [
                "https://resources.modelscope.cn/clip.mp4",
                "https://resources.modelscope.cn/a.gif"
            ]
        );
        let sources = ms_sources(&urls);
        assert_eq!(sources.len(), 2);
        assert!(matches!(&sources[0],Source::Img{url,..} if url.ends_with(".mp4")));
        assert!(matches!(&sources[1],Source::Img{url,..} if url.ends_with(".gif")));
        let covers = Covers::parse(&json!({}));
        let mut meta = json!({"source":"modelscope","modelId":id});
        assert_eq!(
            covers.sources("foo", Some(&meta)),
            [Source::ModelScope(id.into())]
        );
        meta["cover_urls"] = json!(urls);
        assert_eq!(covers.sources("foo", Some(&meta)).len(), 3);
    }

    #[test]
    fn animation_urls_are_not_transcoded() {
        for ext in ["gif", "WEBP"] {
            let raw = format!("https://image.civitai.com/test/original=true/animation.{ext}?v=1");
            let v = json!({"images":[{"url":raw}]});
            assert_eq!(civitai_gallery(&v).0["url"], raw);
            let url = format!("https://resources.modelscope.cn/cover-images/a.{ext}");
            assert_eq!(crate::modelhub::ms_thumb(&url), url);
        }
    }

    fn png() -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(8, 6)
            .write_to(&mut buf, image::ImageFormat::Png)
            .unwrap();
        buf.into_inner()
    }

    #[test]
    fn preview_format_uses_body_and_rejects_bad_data() {
        assert_eq!(extension(b"<html>200 login required</html>"), None);
        assert_eq!(extension(&png()[..26]), None);
        assert_eq!(extension(&png()), Some("png"));
        assert_eq!(extension(b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;"),Some("gif"));
        assert_eq!(
            extension(b"\x00\x00\x00\x18ftypisom....moov....mdat...."),
            Some("mp4")
        );
        assert_eq!(
            extension(b"\x1a\x45\xdf\xa3....webm.............."),
            Some("webm")
        );
    }

    #[tokio::test]
    async fn fallback_after_login_error_and_corrupt_image_stores_real_format() {
        use axum::{routing::get, Router};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new()
            .route(
                "/login",
                get(|| async { "<html>Sign in to continue</html>" }),
            )
            .route("/broken", get(|| async { png()[..32].to_vec() }))
            .route("/good.jpg", get(|| async { png() }));
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let choices: Vec<_> = ["/missing", "/login", "/broken", "/good.jpg"]
            .iter()
            .enumerate()
            .map(|(i, p)| Source::Img {
                url: format!("http://{address}{p}"),
                nsfw: Some(i as i64 + 1),
            })
            .collect();
        let dir = std::env::temp_dir().join(format!("anima_cover_{:016x}", rand::random::<u64>()));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let saved = try_candidates(
            &client,
            &dir,
            "moss/a.safetensors",
            &choices,
            &Down::default(),
            None,
        )
        .await
        .unwrap();
        task.abort();
        assert!(saved.file.ends_with(".png"));
        assert_eq!(saved.nsfw, 4);
        assert_eq!(std::fs::read(dir.join(&saved.file)).unwrap(), png());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert!(save(&dir, "moss/a.safetensors", &png(), 4, Some(&saved.file)).is_none());
        std::fs::write(dir.join(&saved.file), b"broken").unwrap();
        assert!(save(&dir, "moss/a.safetensors", &png(), 4, Some(&saved.file)).is_some());
        assert_eq!(std::fs::read(dir.join(&saved.file)).unwrap(), png());
        let second = save(&dir, "sdxl/a.safetensors", &png(), 1, None).unwrap();
        assert_ne!(saved.file, second.file);
        std::fs::remove_file(dir.join(saved.file)).unwrap();
        std::fs::remove_file(dir.join(second.file)).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn repair_only_tracks_source_and_preview() {
        let mut m = json!({"versionId":1,"note":"原始"});
        let original = identity(m.as_object());
        m["note"] = json!("更正");
        assert_eq!(identity(m.as_object()), original);
        m["versionId"] = json!(2);
        assert_ne!(identity(m.as_object()), original);
        m["versionId"] = json!(1);
        m["preview"] = json!("chosen.webp");
        assert_ne!(identity(m.as_object()), original);
    }

    #[test]
    fn late_download_preserves_custom_cover_and_notes() {
        let db = crate::db::Db::open(Path::new(":memory:")).unwrap();
        let name = "a.safetensors";
        db.set_lora_meta(name, &json!({"note":"我的備註","preview":"old.jpg"}))
            .unwrap();
        db.update_lora_meta(name, |m| {
            crate::lora_cover::with_custom_preview(m, "custom_12345678.jpg", 4, 11.0)
        })
        .unwrap();
        let got = Saved {
            file: "new.mp4".into(),
            nsfw: 1,
        };
        let out = db.update_lora_meta(name, |m| got.apply(m)).unwrap();
        assert_eq!(out["preview"], "custom_12345678.jpg");
        assert_eq!(out["preview_orig"], "old.jpg");
        assert_eq!(out["note"], "我的備註");
        assert_eq!(out["preview_nsfw"], 4);
    }
}
