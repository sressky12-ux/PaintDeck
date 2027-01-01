//! 只修復有固定區塊校驗表的下載暫存檔。最終仍以整檔 SHA-256 為準。
use super::setup_sources::valid_range;
use reqwest::{header, Client};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

#[derive(serde::Deserialize)]
struct Index {
    sha256: String,
    size: u64,
    chunk_size: usize,
    hashes: Vec<String>,
}

fn catalog() -> &'static Index {
    static INDEX: std::sync::LazyLock<Index> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("qwen4-iq4-xs-1.json")).expect("embedded repair index")
    });
    &INDEX
}

pub(crate) fn indexed(hash: &str) -> bool {
    catalog().sha256.eq_ignore_ascii_case(hash)
}

async fn range(client: &Client, url: &str, offset: u64, total: u64, data: &mut [u8]) -> Option<()> {
    let end = offset + data.len() as u64 - 1;
    let mut r = client
        .get(url)
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::RANGE, format!("bytes={offset}-{end}"))
        .send()
        .await
        .ok()?;
    if !valid_range(&r, offset, end, total) {
        return None;
    }
    let mut pos = 0;
    while let Some(b) = r.chunk().await.ok()? {
        data.get_mut(pos..pos + b.len())?.copy_from_slice(&b);
        pos += b.len();
    }
    (pos == data.len()).then_some(())
}

async fn repair(
    index: &Index,
    path: &Path,
    client: &Client,
    urls: &[String],
    cancel: &AtomicBool,
    note: &impl Fn(String),
) -> Result<(), String> {
    let io = |e: std::io::Error| format!("無法讀寫下載暫存檔：{e}");
    let meta = tokio::fs::symlink_metadata(path).await.map_err(io)?;
    if !meta.is_file() || meta.len() != index.size {
        return Err("暫存檔類型或大小不符，未進行分段修復".into());
    }
    let mut f = tokio::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .await
        .map_err(io)?;
    let mut buf = vec![0; index.chunk_size];
    for (i, want) in index.hashes.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        let offset = i as u64 * index.chunk_size as u64;
        let n = (index.size - offset).min(index.chunk_size as u64) as usize;
        let block = &mut buf[..n];
        if i % 8 == 0 {
            note(format!("定位損壞區段 {}/{}", i + 1, index.hashes.len()));
        }
        f.read_exact(block).await.map_err(io)?;
        if format!("{:x}", Sha256::digest(&*block)) == *want {
            continue;
        }
        note(format!("只補下載損壞區段 {}/{}", i + 1, index.hashes.len()));
        let mut good = false;
        for url in urls {
            if cancel.load(Ordering::Relaxed) {
                return Err("已取消".into());
            }
            if range(client, url, offset, index.size, block)
                .await
                .is_some()
                && format!("{:x}", Sha256::digest(&*block)) == *want
            {
                good = true;
                break;
            }
        }
        if !good {
            return Err(format!(
                "第 {} 段未能取得正確內容，已保留暫存檔。請換來源或手動補檔後重試。",
                i + 1
            ));
        }
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        f.seek(std::io::SeekFrom::Start(offset)).await.map_err(io)?;
        f.write_all(block).await.map_err(io)?;
        f.flush().await.map_err(io)?;
    }
    Ok(())
}

pub(crate) async fn verify(
    path: &Path,
    want: &str,
    client: &Client,
    urls: &[String],
    cancel: &AtomicBool,
    note: impl Fn(String),
) -> Result<String, String> {
    let digest = || {
        let p = path.to_owned();
        tokio::task::spawn_blocking(move || super::sha256_file(&p))
    };
    let got = digest()
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("核對檔案失敗：{e}"))?;
    if cancel.load(Ordering::Relaxed) {
        return Err("已取消".into());
    }
    if got.eq_ignore_ascii_case(want) || !indexed(want) {
        return Ok(got);
    }
    repair(catalog(), path, client, urls, cancel, &note)
        .await
        .map_err(|e| format!("{e} 清單：{want}；修復前：{got}"))?;
    note("修復完成，重新核對整個檔案…".into());
    let result = digest()
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    if cancel.load(Ordering::Relaxed) {
        return Err("已取消".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Router};

    #[test]
    fn index_matches_manifest() {
        let index = catalog();
        let res = Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources");
        let m = crate::setup::detect::manifest(&res, "full")
            .into_iter()
            .find(|m| m.rel.ends_with("UD-IQ4_XS-00001-of-00002.gguf"))
            .unwrap();
        assert_eq!(m.size, index.size);
        assert!(indexed(m.sha256.as_deref().unwrap()));
        assert_eq!(
            index.hashes.len() as u64,
            m.size.div_ceil(index.chunk_size as u64)
        );
        assert!(index
            .hashes
            .iter()
            .all(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())));
    }

    #[tokio::test]
    async fn only_replace_verified_ranges() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let router = Router::new().route(
            "/{kind}",
            get(
                |axum::extract::Path(kind): axum::extract::Path<String>,
                 headers: axum::http::HeaderMap| async move {
                    assert_eq!(headers["range"], "bytes=4-6");
                    let cr = if kind == "wrong" {
                        "bytes 0-2/7"
                    } else {
                        "bytes 4-6/7"
                    };
                    axum::response::Response::builder()
                        .status(206)
                        .header("content-range", cr)
                        .body(axum::body::Body::from(if kind == "bad" {
                            "xyz"
                        } else {
                            "efg"
                        }))
                        .unwrap()
                },
            ),
        );
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("model.part");
        std::fs::write(&p, b"abcd123").unwrap();
        let index = Index {
            size: 7,
            chunk_size: 4,
            sha256: String::new(),
            hashes: b"abcdefg"
                .chunks(4)
                .map(|b| format!("{:x}", Sha256::digest(b)))
                .collect(),
        };
        let client = Client::builder().no_proxy().build().unwrap();
        let cancel = AtomicBool::new(false);
        let mut urls = vec![format!("{base}/wrong"), format!("{base}/bad")];
        assert!(repair(&index, &p, &client, &urls, &cancel, &|_| {})
            .await
            .is_err());
        assert_eq!(std::fs::read(&p).unwrap(), b"abcd123");
        urls.push(format!("{base}/good"));
        repair(&index, &p, &client, &urls, &cancel, &|_| {})
            .await
            .unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"abcdefg");
    }

    #[tokio::test]
    #[ignore = "Requires a local shard, temporary space and network for damaged blocks"]
    async fn live_shard_copy() {
        let src = std::path::PathBuf::from(std::env::var_os("PD_QWEN_TEST_SHARD").unwrap());
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let p = dir.path().join("test.gguf.part");
        std::fs::copy(src, &p).unwrap();
        let res = Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources");
        let m = crate::setup::detect::manifest(&res, "full")
            .into_iter()
            .find(|m| m.sha256.as_deref() == Some(&catalog().sha256))
            .unwrap();
        let urls = [m.url.unwrap()];
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(90))
            .build()
            .unwrap();
        let got = verify(
            &p,
            &catalog().sha256,
            &client,
            &urls,
            &AtomicBool::new(false),
            |s| println!("{s}"),
        )
        .await
        .unwrap();
        assert!(indexed(&got), "{got}");
    }
}
