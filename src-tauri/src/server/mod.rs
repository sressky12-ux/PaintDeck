//! 內建網頁伺服器（只聽 127.0.0.1）。API 路徑、參數、回應都跟舊版 anima_ui/app/server.py 一樣，方便逐一比對。
//!
//!   網頁        GET  /                     web\index.html（其餘靜態檔在 /static/）
//!   即時事件    WS   /ws                    進度、即時預覽、完成的圖、下載進度
//!   其餘 API 見 router()
mod api_agent;
mod api_agent_tools;
pub(crate) use api_agent_tools::family_defaults as image_defaults;
mod api_assets;
mod api_charsheet;
mod api_bundle;
mod api_cloud;
mod api_colorbook;
mod api_comic;
mod api_director;
mod api_gallery;
mod api_gen;
mod api_h3;
mod api_h3chain;
mod api_shotsheet;
mod api_skills;
mod api_lib;
mod api_llm;
mod api_nodes;
mod api_hub;
mod api_misc;
pub mod api_mixdesk;
mod api_pe;
mod api_play;
mod api_refmod;
mod api_wardrobe;
mod api_booru;
mod api_plugins;
mod api_versions;
mod plugin_archive;
mod api_posewear;
mod api_pwproxy;
mod api_runninghub;
mod api_sdapi;
mod api_film;
mod api_tela;
pub(crate) use api_tela::jobs::cool as cool_tela;
mod api_film_assets;
mod film_presets;
mod api_studio;
mod api_video;
mod api_video_review;
mod api_voice;
mod api_wf;
mod api_models;
mod dependencies;
mod api_update;
mod api_checkup;
mod api_cache;
mod api_diagnostics;
mod api_train;
mod train_ms;
mod train_kohaku;
mod train_run;
mod run_registry;

use crate::civitai::Civitai;
use crate::comfy::Comfy;
use crate::db::Db;
use crate::hub::{Hub, Msg};
use crate::paths::Paths;
use crate::tags::TagIndex;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, FromRequest, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;
use tower_http::services::ServeDir;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// /api/app/show 回應裡的程式名稱（main.rs 用來認出已經在跑的自己）
pub const APP_ID: &str = "anima-2";

pub struct App {
    pub diagnostics: Arc<crate::diagnostics::Store>,
    pub cache: Arc<crate::cache::Control>,
    pub setup: OnceLock<Arc<crate::setup::Setup>>,
    pub updates: Arc<crate::updater::Service>,
    pub paths: Paths,
    pub db: Arc<Db>,
    pub hub: Hub,
    pub comfy: Arc<Comfy>,
    /// 工作節點：主節點（上面的 comfy）＋其他顯卡、遠端 ComfyUI（nodes.rs）
    pub pool: Arc<crate::nodes::Pool>,
    pub civitai: Arc<Civitai>,
    /// AI 改寫（llama-server）
    pub pe: Arc<crate::pe::Service>,
    /// 反推（WD tagger）
    pub tagger: Arc<crate::tagger::Tagger>,
    /// 背景載入完才有（約一兩秒）；載入前自動完成回傳空清單
    pub tags: OnceLock<TagIndex>,
    /// 設定檔「讀 → 改 → 寫」要排隊，免得兩個請求互相蓋掉
    pub settings_lock: Arc<tokio::sync::Mutex<()>>,
    /// 資產庫：加檔、拿檔、刪資產要排隊（免得兩個請求同時加檔撞號、互相蓋掉 data）
    pub assets_lock: tokio::sync::Mutex<()>,
    pub frames_lock: Arc<tokio::sync::Mutex<()>>,
    /// 導演台（專案、角色卡、背景工作）
    pub director: api_director::Director,
    /// 漫畫台（作品、背景工作）
    pub comic: api_comic::Comic,
    /// 最後送進 ComfyUI 的模型家族（submit_jobs 記；漫畫台換家族前看它決定要不要 /free）。空的＝開站後還沒送過
    pub last_family: std::sync::Mutex<String>,
    /// 生圖助手（對話、背景工作、雲端模式）
    pub agent: api_agent::Agent,
    /// API 總機：大模型連線、誰用哪顆腦袋、指令預設（brains.rs）
    pub brains: Arc<crate::brains::Brains>,
    /// 影音工作台的剪輯台（FableCut 伺服器）
    pub studio: crate::studio::Studio,
    /// H3 影片台：背景工作（停止用）
    pub h3: api_h3::H3,
    /// 混音台：呼叫 mixdesk、渲染工作
    pub mixdesk: Arc<crate::mixdesk::Mixdesk>,
    /// 桌面版才有：叫出主視窗（第二次開程式時，新的那個會打 /api/app/show 叫舊的出來）
    pub show_window: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// 桌面版才有：重開生圖站自己開的 ComfyUI（外部模型資料夾改了要重開才生效）。Err＝不能重開的原因
    pub restart_comfy: OnceLock<Box<dyn Fn() -> Result<(), String> + Send + Sync>>,
}

pub type Shared = Arc<App>;

// ---------------------------------------------------------------- 錯誤與請求格式
/// 錯誤回應：{"error": 訊息}
#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

pub fn bad(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}
pub fn not_found(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, msg.into())
}
pub fn internal(msg: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::INTERNAL_SERVER_ERROR, msg.to_string())
}
impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        internal(format!("資料庫錯誤：{e}"))
    }
}

pub type ApiResult = Result<Response, ApiError>;

pub fn ok(v: Value) -> ApiResult {
    Ok(Json(v).into_response())
}

/// JSON 請求內容；格式壞掉回 400（舊版大多回 500，生成那支回 400，這裡統一 400）
pub struct Body(pub Value);

impl<S: Send + Sync> FromRequest<S> for Body {
    type Rejection = ApiError;
    async fn from_request(req: Request, state: &S) -> Result<Self, ApiError> {
        let b = Bytes::from_request(req, state)
            .await
            .map_err(|e| bad(format!("讀不到送來的資料：{e}")))?;
        serde_json::from_slice(&b)
            .map(Body)
            .map_err(|e| bad(format!("送來的資料格式不對：{e}")))
    }
}

/// 在背景執行緒跑會卡住的工作（搬檔案、縮圖、打包 zip、組節點圖）
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    crate::diagnostics::blocking(f).await
}

/// 只留檔名（擋掉 ..\ 之類的路徑）。\ 和 / 都當分隔：Linux 的 Path 只認 /，網頁、Windows 的 ComfyUI 送來的名字常是 \
pub fn basename(name: &str) -> String {
    Path::new(name.rsplit(['/', '\\']).next().unwrap_or(name))
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// 串流回應（圖片、影片、預覽）；找不到回 404
pub async fn file_response(path: PathBuf, cache: Option<&'static str>) -> ApiResult {
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|_| not_found("找不到"))?;
    let metadata = file.metadata().await.map_err(|_| not_found("找不到"))?;
    if !metadata.is_file() {
        return Err(not_found("找不到"));
    }
    let len = metadata.len();
    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("json") => "application/json",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        _ => "application/octet-stream",
    };
    let stream = ReaderStream::with_capacity(file.take(len), 64 * 1024);
    let mut r = (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(mime)),
            (header::CONTENT_LENGTH, HeaderValue::from(len)),
        ],
        axum::body::Body::from_stream(stream),
    )
        .into_response();
    if let Some(c) = cache {
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(c));
    }
    Ok(r)
}

/// 依檔案長度與修改時間算 ETag，讓本機靜態圖／縮圖配合 Cache-Control: no-cache 做 304 驗證
fn file_etag(metadata: &std::fs::Metadata) -> Option<HeaderValue> {
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    HeaderValue::from_str(&format!("\"{:x}-{:x}\"", metadata.len(), mtime)).ok()
}

fn etag_matches(req_headers: &HeaderMap, etag: &str) -> bool {
    req_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.split(',')
                .map(str::trim)
                .any(|cand| cand == "*" || cand == etag || cand.strip_prefix("W/") == Some(etag))
        })
        .unwrap_or(false)
}

/// 串流回應並帶 ETag（If-None-Match 命中回 304）；適合圖庫原圖與縮圖，避免重裝後命中 WebView2 舊快取
pub async fn file_response_checked(
    path: PathBuf,
    req_headers: &HeaderMap,
    cache: Option<&'static str>,
) -> ApiResult {
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|_| not_found("找不到"))?;
    let metadata = file.metadata().await.map_err(|_| not_found("找不到"))?;
    if !metadata.is_file() {
        return Err(not_found("找不到"));
    }
    let etag = file_etag(&metadata);
    if let Some(tag) = etag.as_ref().and_then(|v| v.to_str().ok()) {
        if etag_matches(req_headers, tag) {
            let mut r = StatusCode::NOT_MODIFIED.into_response();
            if let Some(v) = etag {
                r.headers_mut().insert(header::ETAG, v);
            }
            if let Some(c) = cache {
                r.headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static(c));
            }
            return Ok(r);
        }
    }
    let len = metadata.len();
    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("json") => "application/json",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        _ => "application/octet-stream",
    };
    let stream = ReaderStream::with_capacity(file.take(len), 64 * 1024);
    let mut r = (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(mime)),
            (header::CONTENT_LENGTH, HeaderValue::from(len)),
        ],
        axum::body::Body::from_stream(stream),
    )
        .into_response();
    if let Some(v) = etag {
        r.headers_mut().insert(header::ETAG, v);
    }
    if let Some(c) = cache {
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(c));
    }
    Ok(r)
}

// ---------------------------------------------------------------- 網頁與即時事件
/// 網頁的 JS／CSS 網址前綴：每次程式啟動都不同（/static-<啟動時間>）。
/// WebView2 會留著舊版的 JS 模組不重新驗證（2026-10-10 實測：更新後畫面是新的、deck.js 還是舊的），換網址就一定拿到新檔
pub fn static_prefix() -> &'static str {
    static P: OnceLock<String> = OnceLock::new();
    P.get_or_init(|| format!("/static-{:x}", chrono::Local::now().timestamp_millis()))
}

/// 把頁面裡的 "/static/ 換成這次啟動的前綴
pub fn versioned_html(html: &str) -> String {
    html.replace("\"/static/", &format!("\"{}/", static_prefix()))
}

/// 在 index.html 的 </head> 前注入資料庫世代碼，供前端 /img、/thumb 網址自動避開重裝殘留的 WebView2 快取
pub fn with_db_epoch(html: &str, epoch: &str) -> String {
    let tag = format!("<meta name=\"anima-db-epoch\" content=\"{epoch}\">\n</head>");
    if html.contains("</head>") {
        html.replacen("</head>", &tag, 1)
    } else {
        format!("<meta name=\"anima-db-epoch\" content=\"{epoch}\">{html}")
    }
}

async fn index(State(app): State<Shared>) -> ApiResult {
    let html = tokio::fs::read_to_string(app.paths.web.join("index.html"))
        .await
        .map_err(|_| not_found("找不到"))?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        with_db_epoch(&versioned_html(&html), app.db.epoch()),
    )
        .into_response())
}

async fn ws(State(app): State<Shared>, up: WebSocketUpgrade) -> Response {
    up.on_upgrade(move |socket| ws_client(app, socket))
}

async fn ws_client(app: Shared, mut socket: WebSocket) {
    let l = app.comfy.live();
    let hello = json!({"type": "hello", "online": l.online, "remaining": l.queue_remaining, "running": l.running, "progress": l.progress});
    if socket
        .send(Message::Text(hello.to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    let mut rx = app.hub.subscribe();
    loop {
        tokio::select! {
            m = rx.recv() => {
                let out = match m {
                    Ok(Msg::Text(t)) => Message::Text(t.to_string().into()),
                    Ok(Msg::Bin(b)) => Message::Binary(b),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue, // 網頁太慢：跳過舊的預覽
                    Err(_) => break,
                };
                if socket.send(out).await.is_err() {
                    break;
                }
            }
            incoming = socket.recv() => match incoming {
                Some(Ok(_)) => {} // 網頁不會送東西過來
                _ => break,
            },
        }
    }
}

/// 叫出桌面版主視窗；回應帶 app 名稱，讓第二個執行個體分得出 port 上是自己還是舊版生圖站
async fn app_show(State(app): State<Shared>) -> ApiResult {
    let shown = app.show_window.get().map(|f| f()).is_some();
    ok(json!({"ok": shown, "app": APP_ID}))
}

/// 網頁的 JS／CSS 每次都向伺服器確認有沒有更新，避免改版後還在用舊檔
async fn no_stale_static(req: Request, next: Next) -> Response {
    let is_static = req.uri().path().starts_with("/static");
    let mut r = next.run(req).await;
    if is_static {
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    r
}

/// 無頭版的 --allow-host：除了本機名稱，網址還可以用這些（區網 IP、主機名）。沒設＝只收本機
static ALLOW_HOSTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

pub fn allow_hosts(hosts: Vec<String>) {
    let _ = ALLOW_HOSTS.set(hosts.into_iter().map(|h| h.trim().trim_start_matches('[').trim_end_matches(']').to_lowercase()).collect());
}

fn allowed_host(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']').to_lowercase();
    ALLOW_HOSTS.get().is_some_and(|v| v.contains(&h))
}

/// 供 `/sdapi/v1/*` 跨埠本機連線（例如 SillyTavern／智繪姬 st-chatu8 在 8000 埠以瀏覽器直連 8190）驗證來源。
/// 只放行本機回環位址、Tauri 本機來源與 `--allow-host` 明確列出的主機；外網來源一律拒絕。
fn sdapi_cors_origin(req: &Request) -> Option<String> {
    if !req.uri().path().starts_with("/sdapi/") {
        return None;
    }
    let origin = req.headers().get(header::ORIGIN)?.to_str().ok()?;
    let uri = origin.parse::<axum::http::Uri>().ok()?;
    if !matches!(uri.scheme_str(), Some("http" | "https" | "tauri")) {
        return None;
    }
    if uri.path() != "" && uri.path() != "/" {
        return None;
    }
    let auth = uri.authority()?;
    let host = auth.host();
    if matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1" | "tauri.localhost")
        || allowed_host(host)
    {
        Some(origin.to_string())
    } else {
        None
    }
}

/// 限制本機服務只接受以本機名稱開啟的頁面及同源瀏覽器請求。
/// 否則其他網站可以透過 DNS rebinding 或表單向本機 API 送出指令。
/// 無頭版明確用 --allow-host 列出來的名稱也算（同樣要同源）；
/// 唯獨 `/sdapi/v1/*` 允許本機不同埠的頁面直連（供酒館／智繪姬 st-chatu8 拉模型、LoRA 與出圖）。
pub(crate) fn local_request(req: &Request) -> bool {
    let Some(host) = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Ok(authority) = host.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    if !matches!(
        authority.host(),
        "127.0.0.1" | "localhost" | "[::1]" | "::1"
    ) && !allowed_host(authority.host())
    {
        return false;
    }
    if authority.port_u16().is_none() {
        return false;
    }
    if let Some(origin) = req.headers().get(header::ORIGIN) {
        if sdapi_cors_origin(req).is_some() {
            return true;
        }
        let Ok(origin) = origin.to_str() else {
            return false;
        };
        let Ok(uri) = origin.parse::<axum::http::Uri>() else {
            return false;
        };
        if uri.scheme_str() != Some("http")
            || uri.authority() != Some(&authority)
            || uri.path() != "" && uri.path() != "/"
        {
            return false;
        }
    }
    true
}

fn attach_sdapi_cors(headers: &mut HeaderMap, origin: &str, req_headers: Option<&str>) {
    if let Ok(val) = HeaderValue::from_str(origin) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
    }
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    let allow_headers = req_headers
        .filter(|s| !s.trim().is_empty() && s.bytes().all(|b| b.is_ascii() && b >= 0x20))
        .and_then(|s| HeaderValue::from_str(s).ok())
        .unwrap_or_else(|| {
            HeaderValue::from_static(
                "Authorization, Content-Type, Accept, Accept-Language, Cache-Control, Pragma",
            )
        });
    headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, allow_headers);
    headers.insert(
        header::HeaderName::from_static("access-control-allow-private-network"),
        HeaderValue::from_static("true"),
    );
    headers.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
}

async fn only_local(req: Request, next: Next) -> Response {
    if !local_request(&req) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "只接受本機頁面的請求"})),
        )
            .into_response();
    }
    let cors_origin = sdapi_cors_origin(&req);
    if req.uri().path().starts_with("/sdapi/") && *req.method() == axum::http::Method::OPTIONS {
        let req_headers = req
            .headers()
            .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let mut resp = StatusCode::NO_CONTENT.into_response();
        if let Some(origin) = cors_origin {
            attach_sdapi_cors(resp.headers_mut(), &origin, req_headers.as_deref());
        }
        return resp;
    }
    let mut resp = next.run(req).await;
    if let Some(origin) = cors_origin {
        attach_sdapi_cors(resp.headers_mut(), &origin, None);
    }
    resp
}

pub fn attach_setup(app: &Shared, setup: Arc<crate::setup::Setup>) {
    setup.bind_runtime(app.cache.clone(), app.settings_lock.clone());
    let w = setup.clone();
    let _ = app.updates.setup_busy.set(Box::new(move || w.busy()));
    let _ = app.setup.set(setup);
}

pub fn router(app: Shared) -> Router {
    let web = app.paths.web.clone();
    Router::new()
        .route("/", get(index))
        .route("/ws", get(ws))
        // 狀態、設定
        .route("/api/state", get(api_gen::state))
        .route("/api/settings", post(api_gen::set_settings))
        .route("/api/cache", get(api_cache::status))
        .route("/api/cache/clear", post(api_cache::clear))
        .route("/api/settings/export", get(api_gen::settings_export))
        .route("/api/settings/import", post(api_gen::settings_import))
        // 影片模型（內建 MiniMax H3 或匯入的 ComfyUI 工作流）
        .route("/api/video/workflows", get(api_video::list).post(api_video::add))
        .route("/api/video/media/upload", post(api_video::upload_media).layer(DefaultBodyLimit::max(220 * 1024 * 1024)))
        .route("/api/video/workflows/{id}", get(api_video::detail).post(api_video::set_map).delete(api_video::remove))
        // 生圖工作流（匯入的 ComfyUI 工作流，生成頁模型選單選「⚙ 工作流：…」）
        .route("/api/image/workflows", get(api_wf::list).post(api_wf::import))
        .route("/api/image/workflows/{id}", delete(api_wf::remove))
        .route("/api/image/workflows/{id}/options", post(api_wf::set_options))
        .route("/api/image/workflows/{id}/fields", get(api_wf::fields))
        .route("/api/image/workflows/{id}/export", get(api_wf::export).post(api_wf::export_save))
        // 取代內建功能（settings 的 feature_flows）、把內建功能匯出成 ComfyUI 工作流
        .route("/api/feature_flows", get(api_wf::flows_get).post(api_wf::flows_set))
        .route("/api/gen/export_graph", post(api_gen::export_graph))
        // 存好的工作流檔：檔案總管打開並選取
        .route("/api/reveal", post(api_wf::reveal))
        // 模型與工作流：外部模型資料夾、掃描、總覽、加裝（api_models.rs）
        .route("/api/models/dirs", get(api_models::dirs))
        .route("/api/models/dirs/add", post(api_models::dirs_add))
        .route("/api/models/dirs/remove", post(api_models::dirs_remove))
        .route("/api/models/scan", get(api_models::scan_status).post(api_models::scan_start))
        .route("/api/models/scan/cancel", post(api_models::scan_cancel))
        .route("/api/models/scan/apply", post(api_models::scan_apply))
        .route("/api/models/center", get(api_models::center::catalog).post(api_models::center::act))
        .route("/api/models/center/preview", get(api_models::center::preview))
        .route("/api/models/inventory", get(api_models::inventory))
        .route("/api/models/delete", post(api_models::delete))
        .route("/api/models/other_families", get(api_models::other_families_get))
        .route("/api/models/classify", post(api_models::classify))
        .route("/api/models/upload", put(api_models::upload).layer(DefaultBodyLimit::disable()))
        .route("/api/models/import", post(api_models::import_path))
        .route("/api/models/place", post(api_models::place))
        .route("/api/models/discard", post(api_models::discard))
        .route("/api/models/learned", get(api_models::learned))
        .route("/api/models/download", post(api_models::download))
        .route("/api/models/downloads", get(api_models::downloads))
        .route("/api/models/restart_comfy", post(api_models::restart_comfy))
        .route("/api/models/dependencies", post(dependencies::check))
        .route("/api/models/fetch_listed", post(api_models::fetch_listed))
        // 生成與任務
        .route("/api/diagnostics", get(api_diagnostics::list))
        .route("/api/diagnostics/job/{job}", get(api_diagnostics::job))
        .route("/api/diagnostics/preferences", post(api_diagnostics::preferences))
        .route("/api/diagnostics/clear", post(api_diagnostics::clear))
        .route("/api/diagnostics/{id}/report", post(api_diagnostics::report))
        .route("/api/diagnostics/{id}/export", get(api_diagnostics::export))
        .route("/api/diagnostics/{id}/save", post(api_diagnostics::save))
        .route("/api/generate", post(api_gen::generate))
        .route("/api/detail", post(api_play::detail))
        .route("/api/play/models", get(api_play::models))
        .route("/api/play/save_grid", post(api_play::save_grid))
        .route("/api/jobs", get(api_gen::jobs_list))
        .route("/api/jobs/retry", post(api_gen::jobs_retry))
        .route("/api/jobs/clear", post(api_gen::jobs_clear))
        .route("/api/interrupt", post(api_gen::interrupt))
        .route("/api/clear_queue", post(api_gen::clear_queue))
        .route("/api/cancel", post(api_gen::cancel))
        // 系統、維護
        .route("/api/system", get(api_gen::system))
        .route("/api/system/checkup", get(api_checkup::check))
        .route("/api/free", post(api_gen::free_vram))
        .route(
            "/api/reset",
            get(api_misc::reset_info).post(api_misc::reset_do),
        )
        .route("/api/reset/undo", post(api_misc::reset_undo))
        // 輸入圖
        .route("/api/upload", post(api_gallery::upload))
        .route("/api/image/meta", post(api_gallery::image_meta))
        .route("/api/snapref", get(api_gen::snapref))
        .route("/api/to_input", post(api_gallery::to_input))
        .route("/input/{name}", get(api_gallery::input_file))
        // 圖庫
        .route("/api/gallery", get(api_gallery::gallery))
        .route("/api/gallery/import/scan", post(api_gallery::import_scan).layer(DefaultBodyLimit::max(256 * 1024 * 1024)))
        .route("/api/gallery/import", post(api_gallery::import_paths))
        .route("/api/gallery/import/upload", post(api_gallery::import_upload).layer(DefaultBodyLimit::max(256 * 1024 * 1024)))
        .route("/api/gallery/facets", get(api_gallery::facets))
        .route("/api/gallery/clean", post(api_gallery::gallery_clean))
        .route(
            "/api/gallery/prune_missing",
            post(api_gallery::prune_missing),
        )
        .route(
            "/api/gallery/repair_missing",
            post(api_gallery::repair_missing),
        )
        .route(
            "/api/image/{id}",
            get(api_gallery::image_info)
                .post(api_gallery::image_update)
                .delete(api_gallery::image_delete),
        )
        .route("/api/image/{id}/lineage", get(api_gallery::image_lineage))
        .route("/api/images/batch", post(api_gallery::images_batch))
        .route("/api/albums", get(api_gallery::albums).post(api_gallery::album_create))
        .route(
            "/api/albums/{id}",
            get(api_gallery::album_info)
                .post(api_gallery::album_update)
                .delete(api_gallery::album_delete),
        )
        .route("/api/trash/empty", post(api_gallery::trash_empty))
        .route("/api/export", post(api_gallery::export_zip))
        .route("/img/{id}", get(api_gallery::img))
        .route("/thumb/{id}", get(api_gallery::thumb))
        // 提示詞工具、預設組、LoRA
        .route("/api/tags", get(api_misc::tags))
        .route("/api/tags/zh", post(api_misc::tags_zh))
        .route("/api/tags/library", get(api_misc::tags_library))
        // AI（MCP）連線狀態：標題列的燈號
        .route("/api/ai/heartbeat", post(api_misc::ai_heartbeat))
        .route("/api/ai/link", get(api_misc::ai_link))
        .route("/api/tagger", post(api_gallery::tagger))
        .route(
            "/api/presets",
            get(api_misc::presets).post(api_misc::save_preset),
        )
        .route("/api/presets/{id}", delete(api_misc::delete_preset))
        // 提示詞庫（整套設定＋片段）
        // 外掛寫法：使用者自備的提示詞 skill（api_skills.rs）
        .route("/api/skills", get(api_skills::list))
        .route("/api/skills/install", post(api_skills::install))
        .route("/api/skills/bind", post(api_skills::bind))
        .route("/api/skills/remove", post(api_skills::remove))
        .route("/api/skills/open", post(api_skills::open))
        .route("/api/skills/{id}", get(api_skills::get_one))
        .route("/api/recipes", get(api_lib::recipes))
        .route("/api/recipes/{id}", get(api_lib::recipe))
        .route("/api/recipes/{id}/preview", post(api_lib::recipe_preview))
        .route("/api/lib", get(api_lib::list).post(api_lib::save))
        .route("/api/lib/used", post(api_lib::used))
        .route("/api/lib/order", post(api_lib::order))
        .route("/api/lib/folder", post(api_lib::folder))
        .route("/api/lib/{id}", delete(api_lib::delete))
        .route("/api/lib/{id}/thumb", get(api_lib::thumb))
        .route("/api/assets/{id}/file", post(api_assets::add_file))
        .route("/api/assets/{id}/file/remove", post(api_assets::remove_file))
        .route("/api/assets/{id}/to_input", post(api_assets::to_input))
        .route("/api/assets/{id}/apply", post(api_assets::apply))
        .route("/api/assets/{id}/refmod", post(api_assets::make_refmod))
        .route("/api/refmod/status", get(api_refmod::status))
        .route("/api/refmod/install", post(api_refmod::install))
        .route("/api/posewear/index", get(api_posewear::index))
        .route("/api/posewear/use", post(api_posewear::use_item))
        .route("/api/posewear/spa/{name}", get(api_posewear::spa))
        // 衣姿頁前端跟官網同步（ui/posewear/loader.js 用）
        .route("/api/posewear/front/status", get(api_posewear::front_status))
        .route("/api/posewear/front/refresh", get(api_posewear::front_refresh))
        .route("/api/posewear/front/file/{name}", get(api_posewear::front_file))
        // 衣姿整頁的試穿工作台（豆包、Gemini、OpenAI）轉發代理，照搬 posewear 官網的 /api/proxy
        .route(
            "/api/proxy",
            get(api_pwproxy::proxy).post(api_pwproxy::proxy).options(api_pwproxy::preflight).layer(DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route("/api/wardrobe/status", get(api_wardrobe::status))
        .route("/api/wardrobe/install", post(api_wardrobe::install))
        .route("/api/wardrobe/x/{*rest}", get(api_wardrobe::forward).post(api_wardrobe::forward))
        // 畫廊（booru 參考圖）：ComfyUI-Aaalice-Nodes 的 Booru Gallery，繪匣只裝外掛＋轉送
        .route("/api/booru/status", get(api_booru::status))
        .route("/api/booru/install", post(api_booru::install))
        .route("/api/booru/x/{*rest}", get(api_booru::forward).post(api_booru::forward))
        // 選用 ComfyUI 外掛：ComfyUI-Steppe（一步潛空間放大）與 Anima-Artist-Mixer（多畫師融合）
        .route("/api/plugins/status", get(api_plugins::status))
        .route("/api/comfy/versions",post(api_versions::manage))
        .route("/api/plugins/{kind}/install", post(api_plugins::install))
        .route("/api/runninghub", get(api_runninghub::get))
        .route("/api/runninghub/config", post(api_runninghub::config))
        .route("/api/runninghub/test", post(api_runninghub::test))
        .route("/api/assets/file/{name}", get(api_assets::get_file))
        .route("/api/charsheet/prompt", post(api_charsheet::prompt))
        .route("/api/charsheet/tags", post(api_charsheet::tags))
        .route("/api/charsheet/spec", post(api_charsheet::spec))
        .route("/api/loras/meta", post(api_misc::lora_meta))
        .route("/api/loras/delete", post(api_misc::lora_delete))
        .route("/api/loras/preview", post(api_misc::lora_preview_upload))
        .route("/api/loras/preview/set", post(api_misc::lora_preview_set))
        .route("/lora_preview/{file}", get(api_misc::lora_preview))
        .route("/api/loras/local-preview", get(api_misc::lora_local_preview))
        .route("/api/loras/covers", post(api_misc::lora_covers))
        .route("/api/loras/bundled-cover/{file}", get(api_misc::lora_bundled_cover))
        .route("/api/features/strip", get(api_misc::feature_strip))
        .route("/api/features/strip/install", post(api_misc::feature_strip_install))
        .route("/api/civitai/bases", get(api_misc::civitai_bases))
        .route("/api/civitai/search", get(api_misc::civitai_search))
        .route("/api/civitai/download", post(api_misc::civitai_download))
        .route("/api/hub/sources", get(api_hub::sources))
        .route("/api/hub/search", get(api_hub::search))
        .route("/api/hub/files", get(api_hub::files))
        .route("/api/hub/tags", get(api_hub::tags))
        .route("/api/hub/download", post(api_hub::download))
        .route("/api/hub/resolve_lora", post(api_hub::resolve_lora))
        .route("/api/hub/resolve_asset", post(api_hub::resolve_lora))
        .route("/api/hub/workflow", post(api_hub::workflow))
        .route("/api/hub/modelscope", get(api_hub::ms_get).post(api_hub::ms_set))
        .route("/api/hub/modelscope/test", post(api_hub::ms_test))
        .route("/api/hub/rh_run", post(api_hub::rh_run))
        .route("/api/hub/rh_stop", post(api_hub::rh_stop))
        .route("/api/downloads", get(api_misc::downloads))
        .route("/api/downloads/cancel", post(api_misc::download_cancel))
        .route("/api/downloads/source", post(api_models::switch_source))
        .route("/api/downloads/retry", post(api_misc::download_retry))
        .route("/api/downloads/clear", post(api_misc::downloads_clear))
        // AI 改寫提示詞
        .route("/api/pe/joycaption", post(api_pe::joycaption))
        .route("/api/pe/rewrite", post(api_pe::rewrite))
        .route("/api/pe/cancel", post(api_pe::cancel))
        .route("/api/pe/translate", post(api_pe::translate))
        .route("/api/pe/compute", post(api_pe::compute))
        .route("/api/pe/status", get(api_pe::status))
        .route("/api/pe/stop", post(api_pe::stop))
        .route("/api/pe/mmproj", post(api_pe::mmproj))
        .route("/api/poses", get(api_pe::poses))
        .route(
            "/api/pe/prompts",
            get(api_pe::prompts).post(api_pe::prompt_save),
        )
        // 導演台
        .route("/api/director/chars", get(api_director::chars_list).post(api_director::chars_save))
        .route("/api/director/chars/delete", post(api_director::chars_delete))
        .route("/api/director/describe", post(api_director::describe))
        .route("/api/director/file/{name}", get(api_director::file))
        .route("/api/director/projects", get(api_director::projects))
        .route("/api/director/project", post(api_director::project_save))
        .route("/api/director/project/new", post(api_director::project_new))
        .route("/api/director/from_sheet", post(api_director::from_sheet))
        .route("/api/director/take/select", post(api_director::take_select))
        .route("/api/director/tail/candidates", post(api_video_review::candidates))
        .route("/api/director/tail/select", post(api_video_review::select))
        .route("/api/director/review/{id}/{name}", get(api_video_review::image))
        .route("/api/director/project/delete", post(api_director::project_delete))
        .route("/api/director/project/{id}", get(api_director::project_get))
        .route("/api/director/write", post(api_director::write))
        .route("/api/director/run", post(api_director::run))
        .route("/api/director/concat", post(api_director::concat_api))
        .route("/api/director/stop", post(api_director::stop))
        // 漫畫台
        .route("/api/comic/meta", get(api_comic::meta))
        .route("/api/comic/projects", get(api_comic::projects))
        .route("/api/comic/project", post(api_comic::project_save))
        .route("/api/comic/project/new", post(api_comic::project_new))
        .route("/api/comic/project/delete", post(api_comic::project_delete))
        .route("/api/comic/project/{id}", get(api_comic::project_get))
        .route("/api/comic/panels", post(api_comic::panels))
        .route("/api/comic/run", post(api_comic::run))
        .route("/api/comic/stop", post(api_comic::stop))
        .route("/api/comic/fix", post(api_comic::fix))
        .route("/api/comic/letter", post(api_comic::letter))
        .route("/api/comic/prompts", post(api_comic::prompts))
        .route("/api/comic/layout", post(api_comic::layout_preview))
        .route("/api/comic/layout/ai", post(api_comic::layout_ai))
        .route("/api/comic/script", post(api_comic::script))
        .route("/api/comic/advice", post(api_comic::advice))
        .route("/api/comic/run/remove", post(api_comic::run_remove))
        // 整本上色（黑白漫畫，整本丟進來自動上色）
        .route("/api/colorbook", get(api_colorbook::list))
        .route("/api/colorbook/new", post(api_colorbook::new).layer(DefaultBodyLimit::max(800 * 1024 * 1024)))
        .route("/api/colorbook/{id}", get(api_colorbook::get))
        .route("/api/colorbook/{id}/sheet", post(api_colorbook::sheet))
        .route("/api/colorbook/{id}/page", post(api_colorbook::page))
        .route("/api/colorbook/{id}/run", post(api_colorbook::run))
        .route("/api/colorbook/{id}/stop", post(api_colorbook::stop))
        .route("/api/colorbook/{id}/file/{dir}/{name}", get(api_colorbook::file))
        .route("/api/colorbook/{id}/zip", get(api_colorbook::zip))
        .route("/api/colorbook/{id}/delete", post(api_colorbook::delete))
        // 生圖助手
        .route("/api/agent/sessions", get(api_agent::sessions))
        .route("/api/agent/session/new", post(api_agent::session_new))
        .route("/api/agent/session/settings", post(api_agent::session_settings))
        .route("/api/agent/base/model", post(api_agent::base_model))
        .route("/api/agent/session/delete", post(api_agent::session_delete))
        .route("/api/agent/session/{id}", get(api_agent::session_get))
        .route("/api/agent/say", post(api_agent::say))
        .route("/api/agent/stop", post(api_agent::stop))
        .route("/api/agent/confirm", post(api_agent::confirm))
        .route("/api/agent/review", post(api_agent::review))
        .route("/api/agent/fill", post(api_agent::fill))
        .route("/api/agent/loras", get(api_agent::loras))
        .route("/api/agent/loras/learn", post(api_agent::learn))
        .route("/api/agent/loras/stop", post(api_agent::learn_stop))
        .route("/api/agent/cloud", get(api_cloud::status))
        .route("/api/agent/cloud/gpus", get(api_cloud::gpus))
        .route("/api/agent/cloud/config", post(api_cloud::config))
        .route("/api/agent/cloud/test", post(api_cloud::test))
        .route("/api/agent/cloud/ssh_check", post(api_cloud::ssh_check))
        .route("/api/agent/cloud/start", post(api_cloud::start))
        .route("/api/agent/cloud/stop", post(api_cloud::stop))
        .route("/api/agent/cloud/ack-removed", post(api_cloud::ack_removed))
        .route("/api/agent/cloud/idle", post(api_cloud::idle))
        .route("/api/agent/llm_api", get(api_llm::llm_api).post(api_llm::llm_api_config))
        .route("/api/agent/llm_api/test", post(api_llm::llm_api_test))
        .route("/api/llm", get(api_llm::overview))
        .route("/api/llm/profile", post(api_llm::profile_save))
        .route("/api/llm/profile/delete", post(api_llm::profile_delete))
        .route("/api/llm/profile/test", post(api_llm::profile_test))
        .route("/api/llm/profile/models", post(api_llm::profile_models))
        .route("/api/llm/preset/get", post(api_llm::preset_get))
        .route("/api/llm/preset", post(api_llm::preset_save))
        .route("/api/llm/preset/delete", post(api_llm::preset_delete))
        .route("/api/llm/preset/import", post(api_llm::preset_import).layer(DefaultBodyLimit::max(4 * 1024 * 1024)))
        .route("/api/llm/routes", post(api_llm::routes_save))
        .route("/api/nodes", get(api_nodes::overview).post(api_nodes::save))
        .route("/api/nodes/test", post(api_nodes::test))
        .route("/api/nodes/{id}/reconnect", post(api_nodes::reconnect))
        .route("/api/nodes/{id}/models", get(api_nodes::node_models))
        // H3 影片台（導演頁的「H3 影片」分頁）
        .route("/api/h3/info", get(api_h3::info))
        // 素材用 base64 包在 JSON 裡送（影片 15 秒以內、網頁擋 150MB 的檔，base64 多三分之一）：放寬全站 64MB 的限制。再大要改成串流上傳（大 JSON 很吃記憶體）
        .route("/api/h3/media", post(api_h3::media).layer(DefaultBodyLimit::max(220 * 1024 * 1024)))
        .route("/api/h3/preview-graph", post(api_h3::preview_graph))
        .route("/api/h3/generate", post(api_h3::generate))
        .route("/api/h3/stop", post(api_h3::stop))
        .route("/mixdesk", get(api_mixdesk::page))
        .route("/api/mixdesk/status", get(api_mixdesk::status))
        .route("/api/mixdesk/voices", get(api_mixdesk::voices))
        .route("/api/mixdesk/songs", get(api_mixdesk::songs))
        .route("/api/mixdesk/song", get(api_mixdesk::song))
        .route("/api/mixdesk/mtime", get(api_mixdesk::mtime))
        .route("/api/mixdesk/new", post(api_mixdesk::new_song))
        .route("/api/mixdesk/apply", post(api_mixdesk::apply))
        .route("/api/mixdesk/render", post(api_mixdesk::render))
        .route("/api/mixdesk/job/{id}", get(api_mixdesk::job))
        .route("/api/mixdesk/job/{id}/stop", post(api_mixdesk::job_stop))
        .route("/api/mixdesk/file", get(api_mixdesk::file))
        .route("/api/mixdesk/video", get(api_mixdesk::video))
        .route("/api/mixdesk/instruments", get(api_mixdesk::instruments))
        .route("/api/mixdesk/audition", post(api_mixdesk::audition))
        .route("/api/mixdesk/to_studio", post(api_mixdesk::to_studio))
        .route("/api/h3/write", post(api_h3::write))
        .route("/api/train", get(api_train::list).post(api_train::create))
        .route("/api/train/trainer", get(train_run::trainer))
        .route("/api/train/trainer/install", post(train_run::trainer_install))
        .route("/api/train/trainer/remove", post(train_run::trainer_remove))
        .route("/api/train/kohaku/install", post(train_kohaku::install))
        .route("/api/train/kohaku/cancel", post(train_kohaku::cancel))
        .route("/api/train/kohaku/checks", get(train_kohaku::checks))
        .route("/api/train/kohaku/download_heal", post(train_kohaku::download_heal))
        .route("/api/train/kohaku/buildtools", post(train_kohaku::buildtools))
        .route("/api/train/{id}", get(api_train::get).post(api_train::set).delete(api_train::delete))
        .route("/api/train/{id}/images", post(api_train::images_add).layer(DefaultBodyLimit::max(220 * 1024 * 1024)))
        .route("/api/train/{id}/images/set", post(api_train::images_set))
        .route("/api/train/{id}/images/remove", post(api_train::images_remove))
        .route("/api/train/{id}/img/{file}", get(api_train::img))
        .route("/api/train/{id}/caption", post(api_train::caption))
        .route("/api/train/{id}/captions", post(api_train::captions_set))
        .route("/api/train/{id}/traits", get(api_train::traits))
        .route("/api/train/{id}/params", get(api_train::params))
        .route("/api/train/{id}/quote", post(train_run::quote))
        .route("/api/train/{id}/start", post(train_run::start))
        .route("/api/train/{id}/stop", post(api_train::stop))
        .route("/api/train/{id}/ack-removed", post(api_train::ack_removed))
        .route("/api/train/{id}/sample/{file}", get(train_run::sample))
        .route("/api/train/{id}/compare", post(train_run::compare))
        .route("/api/train/{id}/adopt", post(train_run::adopt))
        .route("/api/h3/chains", get(api_h3chain::list))
        .route("/api/h3/chain/save", post(api_h3chain::save))
        .route("/api/h3/chain/take/select", post(api_h3chain::select_take))
        .route("/api/h3/chain/delete", post(api_h3chain::delete))
        .route("/api/h3/chain/run", post(api_h3chain::run))
        .route("/api/h3/chain/stop", post(api_h3chain::stop))
        .route("/api/h3/chain/join", post(api_h3chain::join_api))
        .route("/api/h3/chain/{id}", get(api_h3chain::get))
        .route("/api/h3/chain/{id}/file/{name}", get(api_h3chain::file))
        .route("/api/shotsheet/meta", get(api_shotsheet::meta))
        .route("/api/shotsheet/compose", post(api_shotsheet::compose))
        .route("/api/shotsheet/check", post(api_shotsheet::check))
        .route("/api/shotsheet/check_prompt", post(api_shotsheet::check_prompt))
        .route("/api/shotsheet/danger", post(api_shotsheet::danger))
        .route("/api/shotsheet/polish", post(api_shotsheet::polish))
        .route("/api/shotsheet/template", post(api_shotsheet::template))
        .route("/api/voices", get(api_voice::list).post(api_voice::add).layer(DefaultBodyLimit::max(48 * 1024 * 1024)))
        .route("/api/voices/tts", post(api_voice::tts))
        .route("/api/voices/tts_workflow", post(api_voice::set_tts).layer(DefaultBodyLimit::max(48 * 1024 * 1024)))
        .route("/api/voices/{id}/file", get(api_voice::file))
        .route("/api/voices/{id}", delete(api_voice::remove))
        // 影音工作台（剪輯台＝FableCut、拆幀台）
        .route("/api/film/dependencies", post(api_film_assets::inspect))
        .route("/api/film/presets", get(film_presets::get).put(film_presets::put).layer(DefaultBodyLimit::max(film_presets::MAX_BYTES)))
        .route("/api/film/capabilities",get(api_tela::jobs::capabilities))
        .route("/api/film/jobs",post(api_tela::jobs::submit))
        .route("/api/film/upscale",post(api_tela::jobs::enlarge).layer(DefaultBodyLimit::max(16 * 1024 * 1024 * 1024usize)))
        .route("/api/film/jobs/{id}",get(api_tela::jobs::progress).delete(api_tela::jobs::cancel))
        .route("/api/film/jobs/{id}/draft",get(api_tela::jobs::draft))
        .route("/api/film/jobs/{id}/preview",get(api_tela::jobs::preview))
        .route("/api/film/jobs/{id}/resume",post(api_tela::jobs::resume))
        .route("/api/film/tela/requirements", post(api_tela::jobs::requirements))
        .route("/api/film/tela/catalog", get(api_tela::catalog))
        .route("/api/film/tela", get(api_tela::info).post(api_tela::shoot))
        .route("/api/film/tela/engine", post(api_tela::engine))
        .route("/api/film/tela/unload", post(api_tela::unload))
        .route("/api/film/tela/{id}", get(api_tela::result).delete(api_tela::stop))
        .route("/api/film/scan", post(api_film::scan::analyze).layer(DefaultBodyLimit::max(16 * 1024 * 1024 * 1024usize)))
        .route("/api/film/render", post(api_film::render).layer(DefaultBodyLimit::max(16 * 1024 * 1024 * 1024usize)))
        .route("/api/studio/status", get(api_studio::status))
        .route("/api/studio/start", post(api_studio::start))
        .route("/api/studio/stop", post(api_studio::stop))
        .route("/api/studio/import", post(api_studio::import))
        .route("/api/studio/open", post(api_studio::open_folder))
        .route("/api/studio/exports", get(api_studio::exports))
        .route("/api/studio/exports/save", post(api_studio::export_save))
        .route("/api/studio/ai", get(api_studio::ai))
        .route("/api/studio/frames", get(api_studio::frames_list))
        .route("/api/studio/frames/storage", get(api_studio::frames_storage))
        .route("/api/studio/frames/clear", post(api_studio::frames_clear))
        .route("/api/studio/frames/split", post(api_studio::frames_split))
        .route("/api/studio/frames/split_file", post(api_studio::frames_split_file).layer(DefaultBodyLimit::disable()))
        .route("/api/studio/frames/{sid}/analyze", get(api_studio::frames_analyze))
        .route("/api/studio/frames/{sid}/diff", get(api_studio::frames_diff))
        .route("/api/studio/frames/{sid}/graph", get(api_studio::frames_graph))
        .route("/api/studio/frames/{sid}", get(api_studio::frames_get))
        .route("/api/studio/frames/{sid}/f/{n}", get(api_studio::frame_full))
        .route("/api/studio/frames/{sid}/t/{n}", get(api_studio::frame_thumb))
        .route("/api/studio/frames/{sid}/sheet", get(api_studio::frames_sheet))
        .route("/api/studio/frames/{sid}/edit", post(api_studio::frames_edit))
        .route("/api/studio/frames/{sid}/upload", post(api_studio::frames_upload))
        .route("/api/studio/frames/{sid}/to_input", post(api_studio::frames_to_input))
        .route("/api/studio/frames/{sid}/build", post(api_studio::frames_build))
        .route("/api/studio/frames/{sid}/delete", post(api_studio::frames_delete))
        // 桌面版
        .route("/api/app/show", post(app_show))
        .route("/api/app/update", get(api_update::status))
        .route("/api/app/update/check", post(api_update::check))
        .route("/api/app/update/preferences", post(api_update::preferences))
        .route("/api/app/update/install", post(api_update::install))
        // Stable Diffusion WebUI（A1111）相容：SillyTavern 這類程式選 A1111 來源、網址填繪匣就能出圖（api_sdapi.rs）
        .route("/sdapi/v1/options", get(api_sdapi::options_get).post(api_sdapi::options_set))
        .route("/sdapi/v1/sd-models", get(api_sdapi::sd_models))
        .route("/sdapi/v1/refresh-checkpoints", post(api_sdapi::refresh))
        .route("/sdapi/v1/samplers", get(api_sdapi::samplers))
        .route("/sdapi/v1/schedulers", get(api_sdapi::schedulers))
        .route("/sdapi/v1/upscalers", get(api_sdapi::upscalers))
        .route("/sdapi/v1/loras", get(api_sdapi::loras))
        .route("/sdapi/v1/refresh-loras", post(api_sdapi::refresh))
        .route("/sdapi/v1/latent-upscale-modes", get(api_sdapi::empty_list))
        .route("/sdapi/v1/sd-vae", get(api_sdapi::empty_list))
        .route("/sdapi/v1/sd-modules", get(api_sdapi::empty_list))
        .route("/sdapi/v1/progress", get(api_sdapi::progress))
        .route("/sdapi/v1/interrupt", post(api_sdapi::interrupt))
        .route("/sdapi/v1/txt2img", post(api_sdapi::txt2img))
        .nest_service(static_prefix(), ServeDir::new(web.clone()))
        .nest_service("/static", ServeDir::new(web))
        .layer(middleware::from_fn(no_stale_static))
        .layer(middleware::from_fn_with_state(app.clone(), api_diagnostics::capture))
        .layer(middleware::from_fn(only_local))
        .layer(middleware::from_fn_with_state(app.clone(), update_gate))
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(app)
}

/// 更新中擋住新的修改請求；取得寫鎖後，先前已進入 handler 的請求也已經結束。
pub async fn update_gate(State(app): State<Shared>, req: Request, next: Next) -> Response {
    use std::sync::atomic::Ordering;
    let mutation = !matches!(*req.method(), axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS);
    let _cache_guard = if (mutation && req.uri().path() != "/api/cache/clear") || req.uri().path().starts_with("/thumb/") {
        if app.cache.cleaning.load(Ordering::SeqCst) { return (StatusCode::CONFLICT, Json(json!({"error":"正在清理快取，請稍後再操作"}))).into_response(); }
        let guard = app.cache.gate.read().await;
        if app.cache.cleaning.load(Ordering::SeqCst) { return (StatusCode::CONFLICT, Json(json!({"error":"正在清理快取，請稍後再操作"}))).into_response(); }
        Some(guard)
    } else { None };
    if matches!(*req.method(), axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS)
        || req.uri().path().starts_with("/api/app/update") {
        return next.run(req).await;
    }
    let blocked = || (StatusCode::CONFLICT, Json(json!({"error": "正在更新程式，請稍後再操作"}))).into_response();
    if app.updates.installing.load(Ordering::SeqCst) { return blocked(); }
    let _guard = app.updates.gate.read().await;
    if app.updates.installing.load(Ordering::SeqCst) { return blocked(); }
    next.run(req).await
}

/// 除了生圖佇列，也涵蓋兩段生圖之間的助手／漫畫／影片背景工作，以及各種下載。
pub async fn update_idle(app: &Shared) -> Result<(), String> {
    if app.frames_lock.try_lock().is_err() { return Err("拆幀台正在處理，請稍後再試".into()); }
    if let Some(why) = api_tela::busy_reason() { return Err(why.into()); }
    let live = app.comfy.live();
    let pe = app.pe.status();
    let civitai = app.civitai.downloads.lock().unwrap_or_else(|e| e.into_inner())
        .values().any(|d| matches!(d["status"].as_str(), Some("starting" | "downloading")));
    let busy = live.running.is_some() || live.queue_remaining > 0
        || !app.db.open_jobs().map_err(|_| "無法確認任務狀態，請稍後再更新")?.is_empty()
        || app.h3.any_running() || app.agent.any_running() || app.agent.cloud.preparing() || app.director.any_running() || app.comic.any_running()
        || pe["busy"] == true || pe["waiting"].as_i64().unwrap_or(0) > 0
        || civitai || api_models::any_downloading()
        || app.updates.setup_busy.get().is_some_and(|f| f());
    if busy { return Err("生圖、影片、改寫或模型下載還沒完成，請等工作結束再更新".into()); }
    if live.online {
        let q = app.comfy.get("/queue").await.map_err(|_| "無法確認 ComfyUI 佇列，請稍後再更新")?;
        for key in ["queue_running", "queue_pending"] {
            let a = q[key].as_array().ok_or("無法確認 ComfyUI 佇列，請稍後再更新")?;
            if !a.is_empty() { return Err("ComfyUI 還有工作，請等佇列完成再更新".into()); }
        }
    }
    Ok(())
}

/// 建立資料夾、開資料庫、連 ComfyUI、背景載入 tag 索引並匯入既有圖片
/// 姿勢參考圖（3D 人偶的深度圖／骨架）放進 ComfyUI input\anima_pose，生圖時 LoadImage 讀得到。只補缺的或大小不同的
pub use crate::graphs::POSE_INPUT;

fn copy_pose_controls(res: &Path, input: &Path) {
    let (src, dst) = (res.join("poses").join("control"), input.join(POSE_INPUT));
    let Ok(rd) = std::fs::read_dir(&src) else {
        return;
    };
    if let Err(e) = std::fs::create_dir_all(&dst) {
        eprintln!("建立 {} 失敗：{e}", dst.display());
        return;
    }
    for e in rd.flatten() {
        let to = dst.join(e.file_name());
        let same = match (e.metadata(), std::fs::metadata(&to)) {
            (Ok(a), Ok(b)) => a.len() == b.len(),
            _ => false,
        };
        if !same {
            if let Err(err) = std::fs::copy(e.path(), &to) {
                eprintln!("複製姿勢參考圖 {} 失敗：{err}", to.display());
            }
        }
    }
}

pub async fn start(paths: Paths, comfy_url: &str) -> Result<Shared, String> {
    crate::settings::migrate_plaintext_key(&paths.settings)
        .map_err(|e| format!("保護 Civitai 金鑰失敗：{e}"))?;
    for d in [&paths.thumbs, &paths.previews, &paths.input] {
        std::fs::create_dir_all(d).map_err(|e| format!("建立 {} 失敗：{e}", d.display()))?;
    }
    // Linux 沒有 DPAPI，金鑰（Civitai、雲端、外部 AI…）是明文存在 data/ 裡的設定檔：整個 data/ 只給自己讀（0700）
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&paths.data, std::fs::Permissions::from_mode(0o700));
    }
    // 外部模型資料夾（model_dirs.rs）要比 AI 改寫早讀：AI 改寫的語言模型可能放在外部資料夾
    crate::model_dirs::init(&paths.data);
    crate::model_dirs::ensure_yaml(&paths.comfy_root);
    // 使用者自己 ComfyUI 的 extra_model_paths.yaml 裡的資料夾也算（model_dirs::roots）
    crate::model_dirs::init_comfy(&paths.comfy_root);
    let db = Arc::new(Db::open(&paths.db).map_err(|e| format!("開資料庫失敗：{e}"))?);
    // 程式附的 LoRA 備註（MOSS 合集等）併進資料庫：沒有的才補，要掃 LoRA 資料夾所以放背景
    {
        let (db, res, roots) = (db.clone(), paths.res.clone(), paths.lora_roots());
        std::thread::spawn(move || match crate::setup::merge_lora_notes(&db, &res, &roots) {
            0 => {}
            n => eprintln!("[LoRA 備註] 補上或更新了 {n} 筆"),
        });
    }
    let hub = Hub::new();
    let diagnostics = crate::diagnostics::Store::new(&paths);
    let comfy = Comfy::new(comfy_url, db.clone(), hub.clone());
    comfy.attach_diagnostics(diagnostics.clone());
    comfy.set_local_input(&paths.input);
    comfy.start();
    let civitai = Civitai::new(
        &paths.loras,
        &paths.previews,
        db.clone(),
        hub.clone(),
        &paths.settings,
    );
    let pe = crate::pe::Service::new(
        &paths.pe_node,
        &paths.input,
        comfy.clone(),
        &paths.settings,
        hub.clone(),
        &paths.res,
    );
    pe.start();
    copy_pose_controls(&paths.res, &paths.input);
    let tagger = Arc::new(crate::tagger::Tagger::new(
        &paths.data.join("models").join("tagger"),
    ));
    let data_dir = paths.data.clone();
    let studio = crate::studio::Studio::new(&paths.res, &paths.data);
    let mixdesk = Arc::new(crate::mixdesk::Mixdesk::new(paths.settings.clone()));
    let agent = api_agent::Agent::new(&data_dir);
    let pool = Arc::new(crate::nodes::Pool::new(comfy.clone(), db.clone(), hub.clone(), &data_dir, &paths.input, &paths.output));
    // 要比 App 早建：第一次開站會把 cloud.json 裡舊的單組外接 API 搬進 llm_profiles.json
    let brains = Arc::new(crate::brains::Brains::new(&data_dir, &agent.cloud.cfg_snapshot()));
    let app = Arc::new(App {
        diagnostics,
        cache: Arc::new(crate::cache::Control::default()),
        setup: OnceLock::new(),
        updates: Arc::new(crate::updater::Service::new(&data_dir)),
        paths,
        db,
        hub,
        comfy,
        pool,
        civitai,
        pe,
        tagger,
        tags: OnceLock::new(),
        settings_lock: Arc::new(tokio::sync::Mutex::new(())),
        assets_lock: tokio::sync::Mutex::new(()),
        frames_lock: Arc::new(tokio::sync::Mutex::new(())),
        director: api_director::Director::new(&data_dir),
        comic: api_comic::Comic::new(&data_dir),
        last_family: std::sync::Mutex::new(String::new()),
        agent,
        brains,
        studio,
        h3: api_h3::H3::default(),
        mixdesk,
        show_window: OnceLock::new(),
        restart_comfy: OnceLock::new(),
    });
    api_tela::jobs::recover(app.clone());
    api_cloud::spawn_idle_watch(&app);
    api_diagnostics::start_monitor(&app);
    // 舊版導演台角色卡搬進資產庫（只做一次；失敗下次開導演台或重開站會再試）
    let a = app.clone();
    tokio::spawn(async move {
        if let Err(e) = api_director::migrated(&a).await {
            eprintln!("舊角色卡搬進資產庫失敗：{}", e.1);
        }
    });
    // 升級只在本機查一次舊元件並通知；節點維護與檔案清理由使用者決定。
    let upgrade = app.clone();
    tokio::task::spawn_blocking(move || api_pe::check_legacy_upgrade(upgrade));
    // ComfyUI 開著時，問它看得到哪些模型資料夾（補 yaml 讀不到的，例如別的啟動器用參數帶進去的資料夾）；每分鐘更新一次
    let live_url = comfy_url.to_string();
    tokio::spawn(async move {
        loop {
            let u = live_url.clone();
            let got = blocking(move || crate::model_dirs::refresh_live(&u)).await;
            // 加了資料夾、ComfyUI 還沒讀到：問勤一點，重開好了提示才會很快消失
            let quick = got.is_none() || !crate::model_dirs::pending_restart().is_empty();
            tokio::time::sleep(std::time::Duration::from_secs(if quick { 10 } else { 60 })).await;
        }
    });
    let bg = app.clone();
    tokio::spawn(async move {
        let a = bg.clone();
        // 自己的 data\tags 有就用（可以自己換新版）；全新安裝沒有，就用程式附帶的 resources\tags
        let ix = blocking(move || {
            let mine = a.paths.data.join("tags");
            let dir = if mine.join("danbooru.csv").exists() { mine } else { a.paths.res.join("tags") };
            let mut ix = TagIndex::load(&dir);
            // WeiLin 詞庫的 danbooru 翻譯：不管用哪份 data\tags 都接上（只補對照表沒有的 tag）
            ix.add_zh_file(&a.paths.res.join("tags").join("weilin").join("zh_extra.json"));
            ix.add_library_file(&a.paths.res.join("tags").join("weilin").join("library.json"));
            ix
        })
        .await;
        let _ = bg.tags.set(ix);
        let a = bg.clone();
        let n = blocking(move || crate::imgmeta::import_existing(&a.db, &a.paths.output)).await;
        if n > 0 {
            eprintln!("圖庫匯入既有圖片 {n} 張");
        }
    });
    Ok(app)
}

pub async fn serve(app: Shared, addr: SocketAddr) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    serve_on(router(app), listener).await
}

/// 用已經搶到的 port 開伺服器（桌面版先搶 port，搶不到就知道已經有人在跑；路由另外加了精靈的 API）
pub async fn serve_on(router: Router, listener: tokio::net::TcpListener) -> std::io::Result<()> {
    eprintln!("繪匣 PaintDeck：http://{}", listener.local_addr()?);
    axum::serve(listener, router).await
}

#[cfg(test)]
mod security_tests {
    use super::*;

    fn request_path(path: &str, host: &str, origin: Option<&str>) -> Request {
        let mut req = Request::builder()
            .uri(path)
            .header(header::HOST, host)
            .body(axum::body::Body::empty())
            .unwrap();
        if let Some(origin) = origin {
            req.headers_mut()
                .insert(header::ORIGIN, origin.parse().unwrap());
        }
        req
    }

    fn request(host: &str, origin: Option<&str>) -> Request {
        request_path("/api/state", host, origin)
    }

    #[test]
    fn local_host_and_origin() {
        assert!(local_request(&request(
            "127.0.0.1:8190",
            Some("http://127.0.0.1:8190")
        )));
        assert!(local_request(&request("localhost:8190", None)));
        assert!(!local_request(&request("example.invalid:8190", None)));
        assert!(!local_request(&request("127.0.0.1.evil:8190", None)));
        assert!(!local_request(&request(
            "127.0.0.1:8190",
            Some("https://evil.invalid")
        )));
        assert!(!local_request(&request("127.0.0.1:8190", Some("null"))));
        // 跨埠本機來源只對 /sdapi/v1/* 放行（供 SillyTavern／智繪姬 st-chatu8 瀏覽器直連）
        assert!(!local_request(&request_path(
            "/api/settings",
            "127.0.0.1:8190",
            Some("http://127.0.0.1:8000")
        )));
        assert!(local_request(&request_path(
            "/sdapi/v1/txt2img",
            "127.0.0.1:8190",
            Some("http://127.0.0.1:8000")
        )));
        assert!(local_request(&request_path(
            "/sdapi/v1/loras",
            "127.0.0.1:8190",
            Some("http://localhost:8000")
        )));
        assert!(local_request(&request_path(
            "/sdapi/v1/sd-models",
            "127.0.0.1:8190",
            Some("http://tauri.localhost")
        )));
        assert!(!local_request(&request_path(
            "/sdapi/v1/txt2img",
            "127.0.0.1:8190",
            Some("https://evil.invalid")
        )));
        assert!(!local_request(&request_path(
            "/sdapi/v1/txt2img",
            "127.0.0.1:8190",
            Some("http://127.0.0.1.evil:8000")
        )));
    }
}
