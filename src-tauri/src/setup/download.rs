//! 安裝進度、Setup 核心狀態與可續傳下載管線。

use super::*;
use super::install::{FetchErr, ItemProgress, basename};

use FetchErr::*;

// ---------------------------------------------------------------- 安裝進度
#[derive(Default)]
pub(super) struct Progress {
    pub(super) running: bool,
    pub(super) finished: bool,
    pub(super) can_enter: bool,
    pub(super) checked_packs: Vec<Value>,
    pub(super) restore: Vec<integrity::Restore>,
    pub(super) request: Option<Value>,
    pub(super) phase: String,
    /// 每一項：{key, label, status: wait|run|done|skip|error, done, total, error}
    pub(super) items: Vec<Map<String, Value>>,
    pub(super) log: Vec<String>,
    pub(super) problems: Vec<String>,
    /// 這次安裝裡「整個檔都連不上」的網站和次數：同一個網站兩個檔都這樣（被擋、梯子沒開），後面的檔直接跳過
    pub(super) down_hosts: std::collections::HashMap<String, u32>,
    /// 使用者按了「停止」而結束的（網頁用來分「取消」跟「失敗」）
    pub(super) cancelled: bool,
    /// 這次安裝實際收到的位元組數（只增不減；續傳時 .part 本來就有的那段不算，算速度才準）
    pub(super) recv: u64,
    /// 最近幾秒的（時間, recv），算下載速度用
    pub(super) samples: std::collections::VecDeque<(Instant, u64)>,
}

/// 算下載速度看多久以內的紀錄
pub(super) const SPEED_WINDOW: Duration = Duration::from_secs(20);

/// 總進度：（要下載的總位元組, 已經下載的位元組）。只算有大小的下載項（單位是 % 的解壓縮不算）；
/// 已有或略過的檔案的不算進去；完成的算滿，其他照目前進度（最多算到總大小，免得估計值偏小時超過 100%）
pub(super) fn bytes_overall(items: &[Map<String, Value>]) -> (u64, u64) {
    let (mut total, mut done) = (0u64, 0u64);
    for it in items {
        let t = it["total"].as_u64().unwrap_or(0);
        if t == 0 || it.get("unit").is_some_and(|u| u == "%") || matches!(it["status"].as_str(), Some("skip" | "existing")) {
            continue;
        }
        total += t;
        done += if it["status"] == "done" { t } else { it["done"].as_u64().unwrap_or(0).min(t) };
    }
    (total, done)
}

/// 位元組 → 「1.9 GB」這種（給錯誤訊息用）
pub(super) fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["位元組", "KB", "MB", "GB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < 3 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} 位元組") } else { format!("{v:.1} {}", UNITS[i]) }
}

/// 檔案已經在、但大小不對：說清楚是哪個檔、為什麼、怎麼做
pub(super) fn wrong_size_msg(dest: &Path, have: u64, want: u64) -> String {
    let name = dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let dir = dest.parent().map(|d| d.display().to_string()).unwrap_or_default();
    format!(
        "資料夾 {dir} 裡已經有一個叫「{name}」的檔案，但大小不對（現在 {}，需要 {}）：可能是上次下載到一半被中斷，或是別的版本的同名檔。請用檔案總管打開這個資料夾，把這個檔案刪掉（想留著的話，先改成別的名字或搬到別處），再按「重試」，程式會重新下載正確的檔案",
        human_bytes(have),
        human_bytes(want)
    )
}

/// 伺服器給的檔大小跟清單不一樣（part＝下載暫存檔 xxx.part）：對方換了檔或給錯檔，不下載；講清楚只少這一個、其他照裝
pub(super) fn changed_msg(part: &Path, got: u64, want: u64) -> String {
    let name = part.file_name().map(|n| n.to_string_lossy().trim_end_matches(".part").to_string()).unwrap_or_default();
    format!(
        "「{name}」來源網站上的檔案（{got} 位元組）跟程式要的版本（{want} 位元組）不一樣，多半是上傳的人換了檔案，所以先不下載這一個。其他項目照常安裝，只是少了這個檔。請把這則訊息截圖給作者，等作者更新清單後再按「重試」"
    )
}

/// 下載完的檔 SHA256 跟清單（來源公布的）不一樣
pub(super) fn sha_mismatch_msg(dest: &Path, url: &str) -> String {
    let name = dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let host = reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
    format!(
        "「{name}」內容與安裝清單不符（SHA256 不同；最後來源：{host}），未安裝。請換來源後重試；若實際校驗碼一直相同，請回報下方兩個校驗碼，不必反覆下載。"
    )
}

fn model_hint(url: &str, dest: &Path, size: Option<u64>, hash: Option<&str>) -> Option<Value> {
    let u = reqwest::Url::parse(url).ok()?;
    let rev = u.path().split_once("/resolve/")?.1.split('/').next()?;
    if u.scheme() != "https" || u.host_str() != Some("huggingface.co") || u.port().is_some()
        || !u.username().is_empty() || u.password().is_some() || u.query().is_some() || u.fragment().is_some()
        || rev.len() != 40 || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(json!({"url":url,"path":format!("{}.part",dest.display()),"size":size?,"sha256":hash?}))
}

/// GitHub 的檔案沒有鏡像（大陸沒開梯子常常連不上）：失敗時教使用者用別的方法自己下載、放到程式找檔案的位置
/// （fetch 看到檔案已經在、大小也對就直接跳過下載）。不是 GitHub 的網址回 None
pub(super) fn manual_hint(url: &str, dest: &Path, size: Option<u64>) -> Option<String> {
    let u = reqwest::Url::parse(url).ok()?;
    let host = u.host_str()?;
    if host != "github.com" && !host.ends_with(".githubusercontent.com") {
        return None;
    }
    let name = dest.file_name()?.to_string_lossy().to_string();
    let dir = dest.parent()?.display().to_string();
    let sz = size.map(|n| format!("，大小要剛好是 {n} 位元組（約 {}）", human_bytes(n))).unwrap_or_default();
    Some(format!(
        "也可以用別的方法把檔案下載下來（換個網路、開梯子、用瀏覽器或下載工具抓，或請朋友下載後傳給你）。網址：{url} 。下載好後，把檔案放進資料夾 {dir}（沒有這個資料夾就自己建一個），檔名要叫「{name}」{sz}，再按「重試」（剪輯台那邊是「再試一次」），程式發現檔案已經在、大小也對，就會跳過下載直接往下裝"
    ))
}

/// 放進一筆新的 (時間, recv) 並丟掉太舊的；回傳每秒位元組數（紀錄不到 1 秒、或沒在動＝0）
pub(super) fn speed_push(samples: &mut std::collections::VecDeque<(Instant, u64)>, now: Instant, recv: u64) -> f64 {
    samples.push_back((now, recv));
    while samples.len() > 2 && now.duration_since(samples[0].0) > SPEED_WINDOW {
        samples.pop_front();
    }
    let (t0, r0) = samples[0];
    let dt = now.duration_since(t0).as_secs_f64();
    if dt < 1.0 {
        0.0
    } else {
        recv.saturating_sub(r0) as f64 / dt
    }
}

pub(super) enum InstallJob { Engine, Studio, Verify, Restore(Box<integrity::Restore>), Packs(Vec<String>, choices::Options) }

pub struct Setup {
    pub(super) activity: std::sync::OnceLock<Arc<crate::cache::Control>>,
    pub(super) settings_lock: std::sync::OnceLock<Arc<tokio::sync::Mutex<()>>>,
    pub(super) local_settings_lock: Arc<tokio::sync::Mutex<()>>,
    pub config_path: PathBuf,
    pub res: PathBuf,
    pub(super) http: reqwest::Client,
    pub(super) prog: Arc<Mutex<Progress>>,
    pub(super) cancel: Arc<AtomicBool>,
    /// 桌面版：精靈完成時要做的事（第一次啟動＝切換到正式畫面；已經在正式畫面、換了位置＝重開程式）。回傳 "reload" 或 "restart"
    pub(super) on_finish: Mutex<Option<FinishFn>>,
    /// 正式畫面：關掉／再開生圖站自己開的 ComfyUI（換 PyTorch 時 DLL 不能被占用）。第一次啟動的精靈沒有 ComfyUI 在跑，不用設
    pub(super) comfy_hooks: Mutex<Option<(HookFn, HookFn)>>,
}

pub(super) struct Cancelled;

pub(super) type FinishFn = Box<dyn Fn(&Config) -> &'static str + Send + Sync>;
pub(super) type HookFn = Box<dyn Fn() + Send + Sync>;

impl Setup {
    pub fn busy(&self) -> bool {
        self.prog.lock().unwrap_or_else(|e| e.into_inner()).running
    }
    pub fn new(config_path: &Path, res: &Path) -> Arc<Setup> {
        // 代理和下載來源設定：config.json 旁邊的 net.json（net.rs）
        crate::net::init(&config_path.with_file_name("net.json"));
        // 顯示卡選擇、ComfyUI 啟動方式：config.json 旁邊的 comfy.json（gpu.rs）
        gpu::init(&config_path.with_file_name("comfy.json"));
        let http = reqwest::Client::builder()
            .proxy(crate::net::proxy())
            // 不留閒置連線：代理是「開新連線時」才決定的，留著舊連線的話，改了代理設定或梯子開關後
            // 「測試連線」和下載還會走舊的路（測試員實測：關掉代理後還是從舊通道出去）
            .pool_max_idle_per_host(0)
            .user_agent(UA)
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(60))
            .build()
            .expect("建立 HTTP client");
        Arc::new(Setup {
            activity: std::sync::OnceLock::new(),
            settings_lock: std::sync::OnceLock::new(),
            local_settings_lock: Arc::new(tokio::sync::Mutex::new(())),
            config_path: config_path.to_path_buf(),
            res: res.to_path_buf(),
            http,
            prog: Arc::new(Mutex::new(Progress::default())),
            cancel: Arc::new(AtomicBool::new(false)),
            on_finish: Mutex::new(None),
            comfy_hooks: Mutex::new(None),
        })
    }

    /// 正式畫面設定：stop＝關掉生圖站開的 ComfyUI、start＝再開一次（換 PyTorch 用）
    pub fn bind_runtime(&self, activity: Arc<crate::cache::Control>, settings_lock: Arc<tokio::sync::Mutex<()>>) {
        let _ = self.activity.set(activity);
        let _ = self.settings_lock.set(settings_lock);
    }

    pub fn set_comfy_hooks(&self, stop: impl Fn() + Send + Sync + 'static, start: impl Fn() + Send + Sync + 'static) {
        *self.comfy_hooks.lock().unwrap_or_else(|e| e.into_inner()) = Some((Box::new(stop), Box::new(start)));
    }

    pub(super) fn comfy_hook(&self, start: bool) {
        if let Some((stop_f, start_f)) = self.comfy_hooks.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            if start {
                start_f()
            } else {
                stop_f()
            }
        }
    }

    /// 設定（或換掉）精靈完成時要做的事：第一次啟動時是「切到正式畫面」，切過去之後換成「位置變了就重開」
    pub fn set_on_finish(&self, f: impl Fn(&Config) -> &'static str + Send + Sync + 'static) {
        *self.on_finish.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(f));
    }

    pub fn config(&self) -> Option<Config> {
        Config::load(&self.config_path)
    }

    pub(super) fn with<T>(&self, f: impl FnOnce(&mut Progress) -> T) -> T {
        f(&mut self.prog.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(super) fn say(&self, msg: impl Into<String>) {
        let line = format!("{} {}", chrono::Local::now().format("%H:%M:%S"), msg.into());
        eprintln!("[精靈] {line}");
        self.with(|p| {
            p.log.push(line);
            let n = p.log.len();
            if n > 200 {
                p.log.drain(..n - 200);
            }
        });
    }

    pub(super) fn item(&self, key: &str, f: impl FnOnce(&mut Map<String, Value>)) {
        self.with(|p| {
            if let Some(it) = p.items.iter_mut().find(|i| i["key"] == key) {
                f(it);
            }
        });
    }

    pub(super) fn add_item(&self, key: &str, label: &str, total: u64) {
        self.with(|p| {
            if !p.items.iter().any(|i| i["key"] == key) {
                let m = json!({"key": key, "label": label, "status": "wait", "done": 0, "total": total});
                p.items.push(m.as_object().cloned().unwrap_or_default());
            }
        });
    }

    pub(super) fn set_status(&self, key: &str, status: &str, error: Option<String>) {
        self.item(key, |it| {
            it.insert("status".into(), json!(status));
            if let Some(e) = error {
                it.insert("error".into(), json!(e));
            }
        });
    }

    /// 給背景執行緒更新某一項的進度
    pub(super) fn prog_handle(&self, key: &str) -> ItemProgress {
        ItemProgress {
            prog: self.prog.clone(),
            key: key.to_string(),
        }
    }

    pub(super) fn status(&self) -> Value {
        self.with(|p| {
            // 總進度：已下載／總共、速度、大約剩多久（速度太慢或還沒開始就不給時間）
            let (total, done) = bytes_overall(&p.items);
            let speed = if p.running { speed_push(&mut p.samples, Instant::now(), p.recv) } else { 0.0 };
            let eta = (speed >= 1024.0 && total > done).then(|| ((total - done) as f64 / speed).ceil() as u64);
            json!({"can_enter":p.can_enter,"checked_packs":p.checked_packs,"request":p.request,"running": p.running, "finished": p.finished, "cancelled": p.cancelled, "phase": p.phase, "items": p.items, "log": p.log, "problems": p.problems,
                   "overall": {"total": total, "done": done, "speed": speed.round() as u64, "eta": eta}})
        })
    }

    // ------------------------------------------------------------ 下載（可續傳）
    /// 下載到 dest（先寫 dest.part）；dest 已經存在且大小對就略過（所以自己用別的方法把檔案放到 dest、再按重試也行）。
    /// Civitai 網址會帶 token（金鑰從資料夾的 settings.json 讀，不印出）。
    /// 失敗的是 GitHub 的檔（沒有鏡像）：訊息後面補上「自己下載、放到哪裡」的做法
    pub(super) async fn fetch(
        &self,
        key: &str,
        url: &str,
        dest: &Path,
        size: Option<u64>,
        data_root: &Path,
    ) -> Result<(), String> {
        self.fetch_checked(key, url, dest, size, None, data_root).await
    }

    /// 同 fetch，另外下載完核對 SHA256（清單有寫的話）：大小一樣、內容不同的檔（作者重傳、下載壞掉）也擋得下來。
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn fetch_checked(
        &self,
        key: &str,
        url: &str,
        dest: &Path,
        size: Option<u64>,
        sha256: Option<&str>,
        data_root: &Path,
    ) -> Result<(), String> {
        if key.starts_with("model/") && sha256.is_none() {
            return Err("清單缺少 SHA-256，請更新安裝清單再試。".into());
        }
        if let Ok(m) = std::fs::metadata(dest) {
            if let Some(n) = size.filter(|n| *n != m.len()) {
                return Err(wrong_size_msg(dest, m.len(), n));
            }
            if let Some(expected) = sha256 {
                self.set_status(key, "run", None);
                integrity::check(dest, expected, &self.cancel, false).await?;
            }
            self.set_status(key, "existing", None);
            return Ok(());
        }
        let result = self.fetch_core(key, url, dest, size, sha256, data_root).await;
        // 只給固定版本的公開模型連結，絕不傳遞登入資訊、簽名參數或重新導向後的網址。
        if result.is_err() && key.starts_with("model/") && !self.cancel.load(Ordering::SeqCst)
        {
            if let Some(info) = model_hint(url, dest, size, sha256) {
                self.item(key, |it| { it.insert("manual".into(), info); });
            }
        }
        match result {
            Err(e) if !self.cancel.load(Ordering::SeqCst) => match manual_hint(url, dest, size) {
                Some(h) => Err(format!("{}。{h}", e.trim_end_matches('。'))),
                None => Err(e),
            },
            r => r,
        }
    }

    /// 這一項在網頁上顯示的名字（記錄裡用，比檔案路徑好懂）
    pub(super) fn label_of(&self, key: &str) -> String {
        self.with(|p| p.items.iter().find(|i| i["key"] == key).and_then(|i| i["label"].as_str().map(str::to_string))).unwrap_or_else(|| key.to_string())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn fetch_core(
        &self,
        key: &str,
        url: &str,
        dest: &Path,
        size: Option<u64>,
        sha256: Option<&str>,
        data_root: &Path,
    ) -> Result<(), String> {
        if let Some(d) = dest.parent() {
            tokio::fs::create_dir_all(d)
                .await
                .map_err(|e| format!("建立 {} 失敗：{e}", d.display()))?;
        }
        // 測試用：ANIMA_DL_MIRROR＝本機的鏡像網址，所有下載改抓「鏡像/檔名」（不用真的從網路下載幾 GB）。
        // 鏡像也必須符合完全相同的大小與指紋。
        let mut real = match std::env::var("ANIMA_DL_MIRROR") {
            Ok(m) if !m.is_empty() => format!(
                "{}/{}",
                m.trim_end_matches('/'),
                basename(url.split('?').next().unwrap_or(url))
            ),
            _ => url.to_string(),
        };
        if real.contains("civitai.com/api/download") {
            let k = settings::civitai_key(&settings::load(
                &data_root.join("data").join("settings.json"),
            ));
            if !k.is_empty() {
                real += if real.contains('?') { "&" } else { "?" };
                real += &format!("token={k}");
            }
        }
        let part = PathBuf::from(format!("{}.part", dest.display()));
        self.set_status(key, "run", None);
        // 同一個檔的幾個來源（Hugging Face 連不上換 hf-mirror.com…，見 net.rs）：這個來源連不上或不給檔就換下一個。
        // 換來源也接著 .part 下載（同一個檔，大小照樣核對）
        let urls = crate::net::candidates(&real);
        let host_of = |u: &str| reqwest::Url::parse(u).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        let part_len = || std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        // 完整的手動補檔也要走同一條校驗路徑；本輪來源全斷線時仍可離線安裝。
        let local_part = size.is_some_and(|n| n > 0 && part_len() == n);
        if !local_part
            && urls.iter().all(|u| self.with(|p| p.down_hosts.get(&host_of(u)).copied().unwrap_or(0) >= 2)) {
            return Err(format!(
                "前面已經有兩個檔連不上 {}，這個先跳過了（開好梯子、或到「網路」換下載來源後，按「重試」會接著下載）",
                host_of(&urls[0])
            ));
        }
        let mut routes = setup_sources::Sources::new(self,key,urls,size,sha256,part_len()).await;
        // 連續「沒有進度」的失敗次數：有收到資料就歸零（大檔在常斷線的網路上也能一段一段下完）。
        // 從來沒連上過的來源只試 3 次，連得上但一直斷的試 8 次
        let (mut fails, mut responded) = (0u32, false);
        let last_err = loop {
            if self.cancel.load(Ordering::SeqCst) {
                return Err("已取消".into());
            }
            let before = part_len();
            let r = match self.fetch_once(key, &mut routes, &part, size).await {
                Ok(Some(index)) => {
                    routes.urls.swap(0,index);
                    routes.current=0;
                    self.say(format!("{} 改從 {} 續傳",self.label_of(key),host_of(&routes.urls[0])));
                    fails=0;
                    continue;
                }
                Ok(None) => Ok(()),
                Err(e) => Err(e),
            };
            let progressed = part_len() > before;
            match r {
                Ok(()) => {
                    self.item(key,|it|{
                        it.remove("sources");it.remove("switch_to");it.remove("rate");
                        it.insert("source_note".into(),json!("正在核對檔案…"));
                    });
                    if let Some(want) = sha256 {
                        self.say(format!("{} 下載好了，核對檔案內容中…", self.label_of(key)));
                        let got = repair::verify(&part, want, &self.http, &routes.urls, &self.cancel, |msg| {
                            self.item(key, |it| { it.insert("source_note".into(), json!(msg)); });
                        }).await?;
                        if !got.eq_ignore_ascii_case(want) {
                            // 內容跟作者公布的不一樣（下載壞了或對方換了檔）：.part 是程式自己的暫存檔，丟掉下次重抓
                            let source = if local_part { "file://local/" } else { &routes.urls[routes.current] };
                            let msg = sha_mismatch_msg(dest, source);
                            let cleanup = match tokio::fs::remove_file(&part).await {
                                Ok(()) => String::new(),
                                Err(e) => format!(" 暫存檔無法移除，請先移開 {}：{e}", part.display()),
                            };
                            return Err(format!("{msg} 清單：{want}；實際：{got}。{cleanup}"));
                        }
                    }
                    if self.cancel.load(Ordering::SeqCst) {
                        return Err("已取消".into());
                    }
                    if dest.try_exists().map_err(|e| e.to_string())? {
                        return Err("目的地已有同名檔案，已保留原檔。請重新檢查。".into());
                    }
                    crate::install_fs::publish(&part, dest)
                        .await
                        .map_err(|e| format!("改名失敗：{e}"))?;
                    if let Some(want) = sha256 {
                        integrity::remember(dest, want);
                    }
                    crate::net::used(&routes.urls[routes.current]);
                    self.set_status(key, "done", None);
                    return Ok(());
                }
                Err(Retry(e)) if routes.verified && routes.current+1<routes.urls.len() => {
                    routes.current+=1;
                    self.say(format!("{} 中斷，嘗試 {} 續傳（{e}）",self.label_of(key),host_of(&routes.urls[routes.current])));
                }
                Err(Down(e) | NoFile(e)) if routes.current + 1 < routes.urls.len() => {
                    routes.current += 1;
                    let next = reqwest::Url::parse(&routes.urls[routes.current]).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
                    self.say(format!("{}：{e} → 改從 {next} 下載", self.label_of(key)));
                }
                Err(Fatal(e) | NoFile(e)) => return Err(e),
                Err(err) => {
                    // Retry＝連上了才斷（伺服器有回應）；Down＝根本連不上
                    let (was_retry, e) = match err {
                        Retry(e) => (true, e),
                        Down(e) => (false, e),
                        Fatal(e) | NoFile(e) => return Err(e),
                    };
                    responded |= progressed || was_retry;
                    fails = if progressed { 1 } else { fails + 1 };
                    if fails >= if responded { 8 } else { 3 } {
                        break e;
                    }
                    let wait = 5 * fails.min(6);
                    self.say(format!("{} 中斷（連續第 {fails} 次）：{}。{wait} 秒後接著下載", self.label_of(key), e.trim_end_matches('。')));
                    tokio::time::sleep(Duration::from_secs(wait as u64)).await;
                }
            }
        };
        if !responded {
            self.with(|p| {
                for u in &routes.urls {
                    *p.down_hosts.entry(host_of(u)).or_default() += 1;
                }
            });
        }
        Err(format!("下載一直失敗：{last_err}"))
    }

    pub(super) async fn fetch_once(
        &self,
        key: &str,
        routes: &mut setup_sources::Sources,
        part: &Path,
        size: Option<u64>,
    ) -> Result<Option<usize>, FetchErr> {
        let have = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
        if size == Some(have) && have > 0 {
            return Ok(None); // 上次已經下載完、只差改名
        }
        routes.begin(self,key,have);
        let url = routes.urls[routes.current].clone();
        let url = url.as_str();
        let mut rb = self.http.get(url).header(reqwest::header::ACCEPT_ENCODING,"identity");
        if have > 0 {
            rb = rb.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let mut r = rb.send().await.map_err(|e| Down(crate::net::explain(&e, url)))?;
        let code = r.status().as_u16();
        let ctype = r
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        if code == 401
            || code == 403
            || r.url().path().contains("/login")
            || ctype.starts_with("text/html")
        {
            return Err(NoFile(if url.contains("civitai.com") {
                "要登入才能下載（Civitai 的模型：到「設定」填入你的 Civitai API key 再重試）".into()
            } else {
                format!("伺服器沒有給檔案（HTTP {code}，可能要登入或網址失效）")
            }));
        }
        if routes.verified && have>0 && matches!(code,200|416) && size.is_some_and(|n|n>have){
            return Err(NoFile("這個來源無法續傳，已保留下載進度".into()));
        }
        if code==206 && size.is_some_and(|n| n==0 || have>=n || !setup_sources::valid_range(&r,have,n-1,n)){
            return Err(NoFile("來源回傳的續傳位置或檔案大小不符".into()));
        }
        if code == 416 {
            // 伺服器說範圍不對：.part 比檔案還大，從頭來
            let _ = std::fs::remove_file(part);
            return Err(Retry("續傳位置不對，重新下載".into()));
        }
        if code >= 400 {
            return Err(if code >= 500 || code == 429 {
                Retry(format!("HTTP {code}"))
            } else {
                NoFile(format!("下載失敗（HTTP {code}）"))
            });
        }
        let resume = have > 0 && code == 206;
        let start = if resume { have } else { 0 };
        let total = r.content_length().map(|n| n + start).or(size);
        if let (Some(t), Some(want)) = (total, size) {
            if t != want {
                // 伺服器上的檔案跟清單不一樣（換版了或給錯檔）：不下載，免得存成大小不對的檔
                return Err(NoFile(changed_msg(part, t, want)));
            }
        }
        self.item(key, |it| {
            it.remove("source_note");
            it.insert("done".into(), json!(start));
            if let Some(t) = total {
                it.insert("total".into(), json!(t));
            }
        });
        let mut f = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resume)
            .truncate(!resume)
            .open(part)
            .await
            .map_err(|e| Fatal(format!("寫入 {} 失敗：{e}", part.display())))?;
        let (mut done, mut tick) = (start, Instant::now());
        let mut last_data=Instant::now();
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                let _ = f.flush().await;
                return Err(Fatal("已取消".into()));
            }
            let chunk = match tokio::time::timeout(Duration::from_secs(1), r.chunk()).await {
                Ok(Ok(Some(c))) => {last_data=Instant::now();c},
                Ok(Ok(None)) => break,
                Ok(Err(e)) => {
                    f.flush().await.map_err(|e|Fatal(e.to_string()))?;
                    return Err(Retry(crate::net::explain(&e, url)));
                }
                Err(_) if last_data.elapsed()>=Duration::from_secs(60)=>{
                    f.flush().await.map_err(|e|Fatal(e.to_string()))?;
                    return Err(Retry("60 秒沒有收到資料".into()));
                }
                Err(_) => {
                    if let Some(i)=routes.update(self,key,done,total.unwrap_or(0)).await{
                        f.flush().await.map_err(|e|Fatal(e.to_string()))?;
                        return Ok(Some(i));
                    }
                    continue;
                }
            };
            f.write_all(&chunk)
                .await
                .map_err(|e| Fatal(format!("寫入失敗（硬碟滿了？）：{e}")))?;
            done += chunk.len() as u64;
            self.with(|p| p.recv += chunk.len() as u64);
            if tick.elapsed() > Duration::from_millis(400) {
                tick = Instant::now();
                if total!=Some(done) {
                    if let Some(i)=routes.update(self,key,done,total.unwrap_or(0)).await{
                        f.flush().await.map_err(|e|Fatal(e.to_string()))?;
                        return Ok(Some(i));
                    }
                }
                self.item(key, |it| {
                    it.insert("done".into(), json!(done));
                });
            }
        }
        f.flush().await.map_err(|e| Fatal(e.to_string()))?;
        drop(f);
        self.item(key, |it| {
            it.insert("done".into(), json!(done));
        });
        if let Some(t) = total.filter(|&t| t != done) {
            return Err(Retry(format!("大小不符：收到 {done}，應該是 {t}")));
        }
        Ok(None)
    }

}
