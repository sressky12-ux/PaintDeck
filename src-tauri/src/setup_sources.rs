//! Small, bounded probes for listed models only. Never expose full URLs in progress.
use super::Setup;
use serde_json::{Map, Value};
pub(crate) trait Reporter: Sync {
    fn client(&self) -> &reqwest::Client;
    fn edit(&self, key: &str, f: &mut dyn FnMut(&mut Map<String, Value>));
}
impl Reporter for Setup {
    fn client(&self) -> &reqwest::Client {
        &self.http
    }
    fn edit(&self, key: &str, f: &mut dyn FnMut(&mut Map<String, Value>)) {
        self.item(key, f)
    }
}
impl dyn Reporter + '_ {
    fn item(&self, key: &str, mut f: impl FnMut(&mut Map<String, Value>)) {
        self.edit(key, &mut f)
    }
}
use reqwest::{header, Response};
use serde_json::json;

use std::time::{Duration, Instant};

const SAMPLE: u64 = 1024 * 1024;
const MIN_SIZE: u64 = 32 * SAMPLE;
const SLOW: u64 = 512 * 1024;
const WINDOW: Duration = Duration::from_secs(20);

fn host(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(crate) fn valid_range(r: &Response, start: u64, end: u64, total: u64) -> bool {
    r.status().as_u16() == 206
        && r.headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(crate::dl::parse_range)
            .is_some_and(|v| v.span == Some((start, end)) && v.total == Some(total))
        && r.content_length().is_none_or(|n| n == end - start + 1)
}

async fn probe(client: &reqwest::Client, url: &str, size: u64) -> u64 {
    let start = Instant::now();
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        let mut r = client
            .get(url)
            .header(header::ACCEPT_ENCODING, "identity")
            .header(header::RANGE, format!("bytes=0-{}", SAMPLE - 1))
            .send()
            .await
            .ok()?;
        if !valid_range(&r, 0, SAMPLE - 1, size)
            || r.url().path().contains("/login")
            || r.headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|s| s.starts_with("text/html"))
        {
            return None;
        }
        let mut got = 0;
        while got < SAMPLE {
            got += r.chunk().await.ok()??.len() as u64;
        }
        (got == SAMPLE).then(|| (got as f64 / start.elapsed().as_secs_f64().max(0.001)) as u64)
    })
    .await;
    result.ok().flatten().unwrap_or(0)
}

pub(crate) struct Sources {
    pub urls: Vec<String>,
    pub current: usize,
    pub verified: bool,
    pub manual: bool,
    recheck: Option<Instant>,
    since: Instant,
    bytes: u64,
}

impl Sources {
    pub async fn new(
        s: &dyn Reporter,
        key: &str,
        mut urls: Vec<String>,
        size: Option<u64>,
        hash: Option<&str>,
        have: u64,
    ) -> Self {
        let verified = urls.len() > 1
            && key.starts_with("model/")
            && size.is_some_and(|n| n > 0)
            && hash.is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
        if verified && size.unwrap_or_default().saturating_sub(have) >= MIN_SIZE {
            s.item(key, |it| {
                it.insert("source_note".into(), json!("正在比較下載速度…"));
            });
            let rates = futures_util::future::join_all(
                urls.iter().map(|u| probe(s.client(), u, size.unwrap())),
            )
            .await;
            let mut pairs: Vec<_> = urls.into_iter().zip(rates).collect();
            pairs.sort_by_key(|(_, rate)| std::cmp::Reverse(*rate));
            urls = pairs.into_iter().map(|(url, _)| url).collect();
        }
        Self {
            urls,
            current: 0,
            verified,
            manual: false,
            recheck: None,
            since: Instant::now(),
            bytes: 0,
        }
    }

    pub fn begin(&mut self, s: &dyn Reporter, key: &str, have: u64) {
        self.bytes = have;
        self.since = Instant::now();
        s.item(key, |it| {
            it.insert("source".into(), json!(host(&self.urls[self.current])));
            it.insert("source_note".into(), json!("連線中…"));
            it.insert("rate".into(), json!(0));
            if self.verified {
                it.insert(
                    "sources".into(),
                    json!(self.urls.iter().map(|u| host(u)).collect::<Vec<_>>()),
                );
            }
        });
    }

    pub fn requested(&self, s: &dyn Reporter, key: &str) -> Option<usize> {
        if !self.verified {
            return None;
        }
        let mut next = None;
        s.item(key, |it| {
            if let Some(v) = it.remove("switch_to") {
                next = self
                    .urls
                    .iter()
                    .position(|u| v.as_str() == Some(host(u).as_str()))
                    .filter(|i| *i != self.current);
            }
        });
        next
    }

    pub async fn update(
        &mut self,
        s: &dyn Reporter,
        key: &str,
        done: u64,
        size: u64,
    ) -> Option<usize> {
        if let Some(i) = self.requested(s, key) {
            self.manual = true;
            return Some(i);
        }
        let elapsed = self.since.elapsed();
        let rate =
            (done.saturating_sub(self.bytes) as f64 / elapsed.as_secs_f64().max(0.01)) as u64;
        s.item(key, |it| {
            it.insert("rate".into(), json!(rate));
        });
        if elapsed < WINDOW {
            return None;
        }
        self.since = Instant::now();
        self.bytes = done;
        if self.manual
            || self
                .recheck
                .is_some_and(|t| t.elapsed() < Duration::from_secs(120))
            || !self.verified
            || rate >= SLOW
            || size.saturating_sub(done) < MIN_SIZE
        {
            return None;
        }
        self.recheck = Some(Instant::now());
        s.item(key, |it| {
            it.insert("source_note".into(), json!("速度偏慢，正在比較其他來源…"));
        });
        let alternatives = self
            .urls
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != self.current)
            .map(|(i, url)| async move { (i, probe(s.client(), url, size).await) });
        let rates = futures_util::future::join_all(alternatives).await;
        s.item(key, |it| {
            it.remove("source_note");
        });
        if let Some(i) = self.requested(s, key) {
            self.manual = true;
            return Some(i);
        }
        rates
            .into_iter()
            .filter(|(_, r)| *r > rate * 2 && *r > 128 * 1024)
            .max_by_key(|(_, r)| *r)
            .map(|(i, _)| i)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use super::super::FetchErr;
    use axum::{http::HeaderMap, routing::get, Router};
    use std::path::PathBuf;
    const KEY: &str = "model/demo";
    const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    async fn server() -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let routes=Router::new().route("/{kind}",get(|axum::extract::Path(kind):axum::extract::Path<String>,headers:HeaderMap| async move{
            let range=headers.get("range").and_then(|v|v.to_str().ok()).unwrap_or("");
            let probe=range=="bytes=0-1048575";
            if kind=="slow" {tokio::time::sleep(Duration::from_millis(350)).await;}
            if kind=="full" {return axum::response::Response::builder().status(200).body(axum::body::Body::from("abcdef")).unwrap()}
            if kind=="broken" {return axum::response::Response::builder().status(503).body(axum::body::Body::empty()).unwrap()}
            let mut cr=if probe{format!("bytes 0-1048575/{}",MIN_SIZE * 2)}else{"bytes 3-5/6".to_string()};
            if kind=="wrong"{cr="bytes 0-2/6".to_string();}
            if !probe {assert_eq!(range,"bytes=3-");}
            axum::response::Response::builder().status(206).header("content-range",cr)
                .body(axum::body::Body::from(if probe{vec![1u8;SAMPLE as usize]}else{b"def".to_vec()})).unwrap()
        }));
        tokio::spawn(async move { axum::serve(l, routes).await.unwrap() });
        format!("http://{addr}")
    }
    fn setup() -> (std::sync::Arc<Setup>, PathBuf) {
        use std::sync::{Arc, Mutex, OnceLock};
        let temp = std::env::temp_dir().join(format!(
            "paintdeck-{}.part",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let s = Arc::new(Setup {
            activity: OnceLock::new(),
            settings_lock: OnceLock::new(),
            local_settings_lock: Arc::new(tokio::sync::Mutex::new(())),
            config_path: temp.with_extension("json"),
            res: PathBuf::new(),
            http: reqwest::Client::builder().no_proxy().user_agent(super::super::UA)
                .connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(60)).build().unwrap(),
            prog: Arc::new(Mutex::new(Default::default())),
            cancel: Arc::new(false.into()),
            on_finish: Mutex::new(None),
            comfy_hooks: Mutex::new(None),
        });
        s.add_item(KEY, "fixture", MIN_SIZE * 2);
        s.set_status(KEY, "run", None);
        (s, temp)
    }
    #[tokio::test]
    async fn manual_model_retry_checks_bytes_even_when_offline() {
        let (s, _) = setup();
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("first.gguf");
        let part = dir.path().join("first.gguf.part");
        let url = "https://huggingface.co/name/repo/resolve/4506910f25535c114bb2139213518677e6c1335e/first.gguf";
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        s.with(|p| {
            for host in ["huggingface.co", "hf-mirror.com"] {
                p.down_hosts.insert(host.to_owned(), 2);
            }
        });
        let retry = || s.fetch_checked(KEY, url, &dest, Some(3), Some(hash), dir.path());
        assert!(retry().await.is_err());
        let info = &s.status()["items"][0]["manual"];
        assert_eq!(info["url"], url);
        assert_eq!(info["path"], part.to_string_lossy().as_ref());
        std::fs::write(&part, b"bad").unwrap();
        let err = retry().await.unwrap_err();
        assert!(err.contains(hash) && err.contains("實際") && !dest.exists() && !part.exists());
        std::fs::write(&part, b"abc").unwrap();
        retry().await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"abc");
        assert!(!part.exists());
        assert_eq!(s.status()["overall"]["speed"], 0);
        assert_eq!(s.with(|p| p.recv), 0);
    }

    #[tokio::test]
    async fn changed_size_and_same_size_existing_are_not_trusted() {
        let base=server().await;
        let dir=tempfile::tempdir().unwrap();
        let dest=dir.path().join("fixed.safetensors");
        let (s,_)=setup();
        let hash="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let url=format!("{base}/full");
        // 來源回六位元組而核准的版本只有三位元組，不能重新採納上游大小。
        let fetch=||s.fetch_checked(KEY,&url,&dest,Some(3),Some(hash),dir.path());
        let e=fetch().await.unwrap_err();
        assert!(e.contains("6 位元組")&&e.contains("3 位元組"),"{e}");
        assert!(!dest.exists());
        std::fs::write(&dest,b"bad").unwrap();
        assert!(fetch().await.unwrap_err().contains("SHA-256"));
        assert_eq!(std::fs::read(&dest).unwrap(),b"bad");
        assert!(s.fetch_checked(KEY,&url,&dest,Some(3),None,dir.path()).await.is_err());
    }

    #[tokio::test]
    async fn measures_speed_and_rechecks_without_flapping() {
        let base = server().await;
        let (s, _) = setup();
        let mut routes = Sources::new(
            s.as_ref(),
            KEY,
            vec![
                format!("{base}/slow"),
                format!("{base}/fast"),
                format!("{base}/wrong"),
            ],
            Some(MIN_SIZE * 2),
            Some(HASH),
            0,
        )
        .await;
        assert!(routes.urls[0].ends_with("fast"));
        routes.current = 1;
        routes.since = Instant::now() - WINDOW;
        assert_eq!(
            routes.update(s.as_ref(), KEY, 1024, MIN_SIZE * 2).await,
            Some(0)
        );
        routes.since = Instant::now() - WINDOW;
        assert_eq!(
            routes.update(s.as_ref(), KEY, 2048, MIN_SIZE * 2).await,
            None
        );
    }
    #[tokio::test]
    async fn refuses_wrong_range_and_preserves_partial_on_disconnect() {
        let base = server().await;
        let (s, p) = setup();
        std::fs::write(&p, b"abc").unwrap();
        let urls = ["wrong", "full", "broken", "fast"]
            .map(|name| format!("{base}/{name}"))
            .to_vec();
        let mut routes = Sources::new(s.as_ref(), KEY, urls, Some(6), Some(HASH), 3).await;
        for i in 0..3 {
            routes.current = i;
            assert!(s.fetch_once(KEY, &mut routes, &p, Some(6)).await.is_err());
            assert_eq!(std::fs::read(&p).unwrap(), b"abc");
        }
        routes.current = 3;
        assert!(matches!(
            s.fetch_once(KEY, &mut routes, &p, Some(6)).await,
            Ok(None)
        ));
        assert_eq!(std::fs::read(&p).unwrap(), b"abcdef");
        std::fs::remove_file(p).unwrap();
    }
    #[tokio::test]
    async fn manual_switch_accepts_only_a_listed_host() {
        use axum::{extract::State, Json};
        let (s, _) = setup();
        let mut routes = Sources::new(
            s.as_ref(),
            KEY,
            vec![
                "https://huggingface.co/test".into(),
                "https://hf-mirror.com/test".into(),
            ],
            Some(6),
            Some(HASH),
            0,
        )
        .await;
        routes.begin(s.as_ref(), KEY, 0);
        for (host, status) in [("evil.invalid", 400), ("hf-mirror.com", 200)] {
            let response =
                super::super::api_source(State(s.clone()), Json(json!({"key":KEY,"host":host})))
                    .await;
            assert_eq!(response.status().as_u16(), status);
        }
        assert_eq!(routes.update(s.as_ref(), KEY, 2, 6).await, Some(1));
        assert!(routes.manual);
    }

    #[tokio::test]
    #[ignore = "Downloads one 65.8 MB model across Hugging Face and ModelScope"]
    async fn live_verified_cross_site_resume() {
        let files: Vec<Value> =
            serde_json::from_str(include_str!("../../resources/share/models_full.json")).unwrap();
        let m = files
            .iter()
            .find(|m| m["path"] == "model_patches/anima-lllite-inpainting-v2.safetensors")
            .unwrap();
        let url = m["url"].as_str().unwrap();
        let hash = m["sha256"].as_str().unwrap();
        let n = m["size"].as_u64().unwrap();
        let alt = crate::net::mirrors().get(url).unwrap();
        let (s, p) = setup();
        let r = s
            .http
            .get(url)
            .header(header::RANGE, "bytes=0-1048575")
            .timeout(Duration::from_secs(40))
            .send()
            .await
            .unwrap();
        assert!(valid_range(&r, 0, SAMPLE - 1, n));
        std::fs::write(&p, r.bytes().await.unwrap()).unwrap();
        let mut routes = Sources::new(
            s.as_ref(),
            KEY,
            vec![url.into(), alt.clone()],
            Some(n),
            Some(hash),
            SAMPLE,
        )
        .await;
        routes.current = routes.urls.iter().position(|x| x == alt).unwrap();
        let result = s.fetch_once(KEY, &mut routes, &p, Some(n)).await;
        let digest = super::super::sha256_file(&p).unwrap();
        std::fs::remove_file(p).unwrap();
        match result {
            Ok(None) => (),
            Ok(Some(_)) => panic!("unexpected source change"),
            Err(FetchErr::Retry(e)|FetchErr::Fatal(e)|FetchErr::NoFile(e)|FetchErr::Down(e))=>panic!("{e}"),
        }
        assert_eq!(digest, hash);
    }
}
