//! 與 ComfyUI 的連線：送出任務、聽 websocket 進度與即時預覽、把完成的圖存進圖庫（對照舊版 comfy.py）。
//!
//! 所有任務都用同一個 client_id 送出，所以伺服器自己收得到進度與預覽，網頁關掉也不影響；圖完成時一定會進圖庫。
use crate::db::Db;
use crate::hub::Hub;
use crate::py::dumps;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

/// ComfyUI 的事件只送給「最後一個用這個 client_id 連上的」：正式站（8190）用 anima-web，
/// 其他 port 的測試站加上 port，借用同一個 ComfyUI 時才不會把正式站的完成通知搶走（2026-10-28 測試站關掉後，正式站整個收不到圖）
pub fn client_id_for(port: Option<&str>) -> String {
    match port.map(str::trim).filter(|p| !p.is_empty() && *p != "8190") {
        Some(p) => format!("anima-web-{p}"),
        None => "anima-web".into(),
    }
}

static CLIENT_ID: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| client_id_for(std::env::var("ANIMA_PORT").ok().as_deref()));

#[derive(Debug, Clone)]
pub struct ComfyError(pub String);
impl std::fmt::Display for ComfyError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ComfyError {}

pub(crate) enum ComfyGetError {
    Transport(ComfyError),
    Response(ComfyError),
}

impl From<ComfyGetError> for ComfyError {
    fn from(error: ComfyGetError) -> Self {
        match error {
            ComfyGetError::Transport(e) | ComfyGetError::Response(e) => e,
        }
    }
}

/// 即時狀態（網頁的 hello／state 會帶）
#[derive(Debug, Clone, Default)]
pub struct Live {
    pub online: bool,
    pub queue_remaining: i64,
    /// 目前執行中的 prompt_id
    pub running: Option<String>,
    /// {"value":, "max":}
    pub progress: Option<Value>,
}

/// 這台 ComfyUI 是哪個工作節點（nodes.rs）。主節點＝None
pub struct NodeInfo {
    pub id: String,
    /// 存檔前綴標記（gpu1 → g1）
    pub tag: String,
    /// 遠端：輸入圖從哪裡上傳、成品抓回哪裡（本機的 ComfyUI input、output）
    pub remote: Option<(std::path::PathBuf, std::path::PathBuf)>,
}

/// 外來的相對路徑（工作流裡的檔名、遠端回報的 subfolder／filename、場景裡記的參考圖）接到 root 底下；
/// 正規化後仍在 root 內才給。擋：空的、絕對路徑（/x、C:\x）、UNC（\\server\x）、..、.、冒號（磁碟代號、NTFS 資料流）、
/// 控制字元，以及已經存在、但連結（junction／symlink）指到 root 外面的那一段。/ 和 \ 都當分隔
pub fn join_inside(root: &std::path::Path, rel: &str) -> Option<std::path::PathBuf> {
    if rel.is_empty() || rel.starts_with(['/', '\\']) {
        return None;
    }
    let mut out = root.to_path_buf();
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." || part == ".." || part.contains(':') || part.chars().any(char::is_control) {
            return None;
        }
        out.push(part);
    }
    // 連結檢查：從目標往上找第一個已經存在的路徑，實際位置要在 root 的實際位置底下
    if let Ok(base) = std::fs::canonicalize(root) {
        let mut probe = out.as_path();
        while std::fs::symlink_metadata(probe).is_err() {
            match probe.parent() {
                Some(p) if p.starts_with(root) && p != root => probe = p,
                _ => break,
            }
        }
        if std::fs::symlink_metadata(probe).is_ok() {
            match std::fs::canonicalize(probe) {
                Ok(real) if real.starts_with(&base) => {}
                _ => return None,
            }
        }
    }
    Some(out)
}

/// 這件工作是哪個節點的（送出時 params 記 _node；沒有＝主節點）
pub fn owner_of(params: &Value) -> &str {
    params.get("_node").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(crate::nodes::MAIN)
}

/// 節點圖裡每個 combo 欄位（object_info 給的是選項清單）的值不在清單裡＝這台缺那個檔（模型、LoRA…）
pub fn missing_in(nodes: &Value, info: &Value) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for n in nodes.as_object().into_iter().flat_map(|o| o.values()) {
        let class = n["class_type"].as_str().unwrap_or("");
        if class == "SnapRefSimple" && info.get(class).is_none() {
            out.push("SnapRef 節點".into());
            continue;
        }
        let spec = &info[class]["input"];
        for (k, v) in n["inputs"].as_object().into_iter().flatten() {
            // 遠端會在送出前上傳參考圖，object_info 裡可能還沒有它。
            if class == "SnapRefSimple" && (k == "reference" || k.starts_with("reference_")) { continue; }
            let Some(val) = v.as_str() else { continue };
            let opts = ["required", "optional"].iter().find_map(|g| spec[*g][k][0].as_array());
            if let Some(opts) = opts.filter(|o| o.first().is_some_and(Value::is_string)) {
                if !opts.iter().any(|o| o.as_str() == Some(val)) && !out.iter().any(|x| x == val) {
                    out.push(val.to_string());
                }
            }
        }
    }
    out
}

pub struct Comfy {
    // Keep queue inspection and Tela use exclusive with /prompt on this ComfyUI connection.
    pub(crate) gpu_gate: Arc<tokio::sync::RwLock<()>>,
    url: String,
    ws_url: String,
    client_id: String,
    node: Option<NodeInfo>,
    /// 節點從設定拿掉了：websocket 迴圈看到就結束
    closed: std::sync::atomic::AtomicBool,
    http: reqwest::Client,
    db: Arc<Db>,
    hub: Hub,
    live: Mutex<Live>,
    diagnostics: OnceLock<Arc<crate::diagnostics::Store>>,
    /// 主節點：繪匣存輸入圖的資料夾（paths.input）。連到的 ComfyUI 讀的 input 不是這裡時（自己開的 ComfyUI 加了
    /// --input-directory／--base-directory、或連到別份安裝），送出被 LoadImage 打回來就從這裡上傳再送（2026-11-14 回報）
    local_input: OnceLock<std::path::PathBuf>,
    /// 已經發現這台 ComfyUI 看不到 local_input：之後每次送出前先上傳輸入圖
    upload_local: std::sync::atomic::AtomicBool,
    /// 遠端節點：運算完成、但有成品沒抓回本機的工作（prompt_id → 原因）。execution_success 看到它就不標完成
    fetch_failed: Mutex<HashMap<String, String>>,
}

impl Comfy {
    /// 連的是哪個 ComfyUI（狀態列「ComfyUI 原生介面」用；可能不是 8188，見 launcher::find_running）
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn new(url: &str, db: Arc<Db>, hub: Hub) -> Arc<Comfy> {
        Comfy::new_node(url, db, hub, None, None)
    }

    /// 工作節點（nodes.rs）：client_id 加標記，免得幾台都用同一個 id 搶事件；token＝遠端要的 Bearer 金鑰
    pub fn new_node(url: &str, db: Arc<Db>, hub: Hub, node: Option<NodeInfo>, token: Option<&str>) -> Arc<Comfy> {
        let url = url.trim_end_matches('/').to_string();
        let client_id = match &node {
            Some(n) => format!("{}-{}", CLIENT_ID.as_str(), n.tag),
            None => CLIENT_ID.to_string(),
        };
        let ws_url = format!("{}/ws?clientId={client_id}", url.replacen("http", "ws", 1));
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(v) = token.filter(|t| !t.is_empty()).and_then(|t| reqwest::header::HeaderValue::from_str(&format!("Bearer {t}")).ok()) {
            headers.insert(reqwest::header::AUTHORIZATION, v);
        }
        // 本機的 ComfyUI 直連；雲端網址模式照代理設定（net.rs）
        let http = reqwest::Client::builder()
            .proxy(crate::net::proxy())
            .default_headers(headers)
            .read_timeout(Duration::from_secs(600))
            .build()
            .expect("建立 HTTP client");
        Arc::new(Comfy {
            gpu_gate: Default::default(),
            url,
            ws_url,
            client_id,
            node,
            closed: std::sync::atomic::AtomicBool::new(false),
            http,
            db,
            hub,
            live: Mutex::new(Live::default()),
            diagnostics: OnceLock::new(),
            local_input: OnceLock::new(),
            upload_local: std::sync::atomic::AtomicBool::new(false),
            fetch_failed: Mutex::new(HashMap::new()),
        })
    }

    /// 背景連 websocket（斷線每 3 秒重連）
    pub fn start(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move { me.ws_loop().await });
    }

    pub fn attach_diagnostics(&self, store: Arc<crate::diagnostics::Store>) { let _ = self.diagnostics.set(store); }

    /// 主節點：告訴它繪匣把輸入圖存在哪（見 local_input）
    pub fn set_local_input(&self, dir: &std::path::Path) { let _ = self.local_input.set(dir.to_path_buf()); }

    /// 節點 id（主節點 main）
    pub fn node_id(&self) -> &str {
        self.node.as_ref().map(|n| n.id.as_str()).unwrap_or(crate::nodes::MAIN)
    }
    pub fn is_remote(&self) -> bool {
        self.node.as_ref().is_some_and(|n| n.remote.is_some())
    }
    /// 這件工作歸不歸這台管（重連補收、標遺失只管自己的）
    fn owns(&self, pid: &str) -> bool {
        match self.db.job(pid) {
            Ok(Some(j)) => owner_of(&j["params"]) == self.node_id(),
            _ => self.node.is_none(),
        }
    }
    /// 上線：主節點照舊送 comfy（狀態列）；其他節點送 node 事件，不蓋掉主節點的狀態
    fn send_online(&self, online: bool) {
        match &self.node {
            None => self.hub.send(json!({"type": "comfy", "online": online})),
            Some(n) => self.hub.send(json!({"type": "node", "id": n.id, "online": online})),
        }
    }

    /// 這張節點圖這台缺哪些檔（模型、LoRA、文字編碼器…）
    pub async fn missing_models(&self, nodes: &Value) -> Result<Vec<String>, ComfyError> {
        let info = self.object_info_all().await?;
        Ok(missing_in(nodes, &info))
    }

    /// 遠端節點：成品從那台的 /view 抓回本機 output 的同一個路徑（之後照一般流程收進圖庫）
    async fn fetch_outputs(&self, output: &Value) -> Result<(), ComfyError> {
        let Some((_, out_dir)) = self.node.as_ref().and_then(|n| n.remote.as_ref()) else { return Ok(()) };
        for im in ["images", "gifs"].into_iter().flat_map(|k| output[k].as_array().into_iter().flatten()) {
            if im.get("type").and_then(Value::as_str) != Some("output") {
                continue;
            }
            let (Some(f), sub) = (im["filename"].as_str(), im.get("subfolder").and_then(Value::as_str).unwrap_or("")) else { continue };
            // 名字是遠端回的：子資料夾、檔名都要正規化後還在這個節點的 output 裡（含連結），不然不寫
            let rel = if sub.is_empty() { f.to_string() } else { format!("{sub}/{f}") };
            let dest = join_inside(out_dir, &rel).filter(|_| !f.contains(['/', '\\'])).ok_or_else(|| ComfyError(format!("遠端回的成品名稱不安全，沒有存：{rel}")))?;
            if dest.exists() {
                continue;
            }
            let bytes = self.view(f, sub, "output").await?;
            if let Some(d) = dest.parent() {
                std::fs::create_dir_all(d).map_err(|e| ComfyError(format!("建立 {} 失敗：{e}", d.display())))?;
            }
            std::fs::write(&dest, bytes).map_err(|e| ComfyError(format!("存 {} 失敗：{e}", dest.display())))?;
        }
        Ok(())
    }

    /// 遠端節點：節點圖用到的輸入圖先傳過去（ComfyUI 的 /upload/image，同名覆蓋）
    async fn upload_inputs(&self, nodes: &Value) -> Result<(), ComfyError> {
        if let Some((in_dir, _)) = self.node.as_ref().and_then(|n| n.remote.as_ref()) {
            return self.upload_from(in_dir, nodes).await;
        }
        match self.local_input.get() {
            Some(dir) if self.upload_local.load(std::sync::atomic::Ordering::Relaxed) => self.upload_from(dir, nodes).await,
            _ => Ok(()),
        }
    }

    /// 節點圖用到的輸入圖從 in_dir 讀出來，用 /upload/image 傳給這台 ComfyUI（同名覆蓋）
    async fn upload_from(&self, in_dir: &std::path::Path, nodes: &Value) -> Result<(), ComfyError> {
        for f in crate::nodes::input_files(nodes) {
            // 只傳 input 裡的檔：工作流寫的檔名不能讓它讀到 input 外面（絕對路徑、..、連結）
            let local = join_inside(in_dir, &f).ok_or_else(|| ComfyError(format!("輸入圖的檔名不安全，沒有傳：{f}")))?;
            let bytes = std::fs::read(&local).map_err(|e| ComfyError(format!("讀不到輸入圖 {f}：{e}")))?;
            let (sub, name) = match f.rsplit_once('/') {
                Some((s, n)) => (s.to_string(), n.to_string()),
                None => (String::new(), f.clone()),
            };
            let boundary = format!("anima{:016x}", rand::random::<u64>());
            let body = crate::runninghub::multipart(&boundary, &[("overwrite", "true"), ("type", "input"), ("subfolder", &sub)], "image", &name, &bytes);
            let r = self
                .http
                .post(format!("{}/upload/image", self.url))
                .header(reqwest::header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
                .body(body)
                .send()
                .await
                .map_err(conn_err)?;
            if !r.status().is_success() {
                return Err(ComfyError(format!("輸入圖 {f} 傳不上節點（{}）", r.status())));
            }
        }
        Ok(())
    }

    pub fn live(&self) -> Live {
        self.live.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn with_live<T>(&self, f: impl FnOnce(&mut Live) -> T) -> T {
        f(&mut self.live.lock().unwrap_or_else(|e| e.into_inner()))
    }

    // ---------------------------------------------------------------- REST
    pub async fn get(&self, path: &str) -> Result<Value, ComfyError> {
        self.get_checked(path).await.map_err(ComfyError::from)
    }

    async fn get_checked(&self, path: &str) -> Result<Value, ComfyGetError> {
        use ComfyGetError::{Response, Transport};
        let r = self
            .http
            .get(format!("{}{path}", self.url))
            .send()
            .await
            .map_err(|e| Transport(conn_err(e)))?;
        let status = r.status();
        let body = r.text().await.map_err(|e| Transport(conn_err(e)))?;
        if status.is_client_error() || status.is_server_error() {
            return Err(Response(ComfyError(format!(
                "ComfyUI 回應 {status}：{}",
                head(&body, 300)
            ))));
        }
        serde_json::from_str(&body)
            .map_err(|e| Response(ComfyError(format!("ComfyUI 回傳的不是 JSON：{e}"))))
    }

    /// 讀 ComfyUI 存的圖（/view）：kind 是 output／input／temp
    pub async fn view(&self, filename: &str, subfolder: &str, kind: &str) -> Result<Vec<u8>, ComfyError> {
        let r = self
            .http
            .get(format!("{}/view", self.url))
            .query(&[("filename", filename), ("subfolder", subfolder), ("type", kind)])
            .send()
            .await
            .map_err(conn_err)?;
        let status = r.status();
        if !status.is_success() {
            return Err(ComfyError(format!("ComfyUI 回應 {status}（讀 {filename}）")));
        }
        Ok(r.bytes().await.map_err(conn_err)?.to_vec())
    }

    /// 原樣轉一個請求給 ComfyUI（外掛自己的 HTTP API：隨機頁的隨機產生器轉送 /anima-wardrobe-v6/…）。
    /// url 要是這台 ComfyUI 底下的網址；回 (狀態碼, content-type, 內容)，狀態碼不管好壞都原樣回
    pub async fn forward(&self, method: reqwest::Method, url: reqwest::Url, body: Option<(Vec<u8>, String)>) -> Result<(u16, String, Vec<u8>), ComfyError> {
        if !url.as_str().starts_with(&format!("{}/", self.url)) {
            return Err(ComfyError(format!("不是這台 ComfyUI 的網址：{url}")));
        }
        let mut rq = self.http.request(method, url).timeout(Duration::from_secs(120));
        if let Some((b, ct)) = body {
            rq = rq.header(reqwest::header::CONTENT_TYPE, ct).body(b);
        }
        let r = rq.send().await.map_err(conn_err)?;
        let status = r.status().as_u16();
        let ct = r.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream").to_string();
        Ok((status, ct, r.bytes().await.map_err(conn_err)?.to_vec()))
    }

    pub async fn post(&self, path: &str, payload: &Value) -> Result<Value, ComfyError> {
        let (ok, data) = self.post_raw(path, payload).await?;
        if !ok {
            return Err(ComfyError(explain(&data)));
        }
        Ok(data)
    }

    /// POST → (成功與否, 回應)。/prompt 驗證失敗時要看回應裡的 node_errors
    async fn post_raw(&self, path: &str, payload: &Value) -> Result<(bool, Value), ComfyError> {
        let _permit = if path == "/prompt" && self.node.is_none() {
            let permit = self.gpu_gate.read().await;
            crate::server::cool_tela().await;
            Some(permit)
        } else { None };
        if path == "/prompt" { crate::diagnostics::snapshot("comfy_request", payload); }
        else if path == "/free" { crate::diagnostics::event("unload_requested", payload.clone()); }
        let r = self
            .http
            .post(format!("{}{path}", self.url))
            .json(payload)
            .send()
            .await
            .map_err(conn_err)?;
        let status = r.status();
        let body = r.text().await.map_err(conn_err)?;
        let data: Value = serde_json::from_str(&body).unwrap_or_else(|_| json!({"raw": body}));
        if matches!(path, "/prompt" | "/free") { crate::diagnostics::event("comfy_http_response", json!({"path":path,"status":status.as_u16(),"data":data})); }
        Ok((status.as_u16() < 400, data))
    }

    pub async fn submit(&self, nodes: &Value, extra_pnginfo: &Value) -> Result<String, ComfyError> {
        if let Some(run) = crate::diagnostics::current() {
            let result = self.submit_recorded(nodes, extra_pnginfo).await;
            if let Err(e) = &result { run.fail(&e.0); }
            return result;
        }
        let fallback = self.diagnostics.get().and_then(|store| store.begin("/comfy/submit", extra_pnginfo));
        if let Some(run) = fallback {
            let result = crate::diagnostics::scope(run.clone(), self.submit_recorded(nodes, extra_pnginfo)).await;
            run.http_finished(if result.is_ok() {200} else {500});
            if let Err(e) = &result { run.fail(&e.0); }
            result
        } else { self.submit_recorded(nodes, extra_pnginfo).await }
    }

    async fn submit_recorded(&self, nodes: &Value, extra_pnginfo: &Value) -> Result<String, ComfyError> {
        crate::diagnostics::snapshot("workflow_requested", nodes);
        crate::diagnostics::snapshot("generation_parameters", extra_pnginfo);
        // 預設的文字編碼器／VAE 檔名換成這台 ComfyUI 手上有的同家版本（別人的電腦檔名常常不一樣）
        let mut nodes = nodes.clone();
        fix_loaders(self, &mut nodes).await?;
        drop_missing_optional(self, &mut nodes).await;
        crate::diagnostics::snapshot("workflow_api", &nodes);
        // 工作節點：存檔前綴加標記（兩台同秒存檔才不會撞名）、遠端先把輸入圖傳過去
        if let Some(n) = &self.node {
            crate::nodes::tag_prefixes(&mut nodes, &n.tag);
        }
        self.upload_inputs(&nodes).await?;
        let cid = self.client_id.clone();
        let payload = |n: &Value| json!({"prompt": n, "client_id": cid, "extra_data": {"extra_pnginfo": extra_pnginfo}});
        let (mut ok, mut r) = self.post_raw("/prompt", &payload(&nodes)).await?;
        // 模型檔名只差在斜線方向、子資料夾（別台電腦的工作流）：照 ComfyUI 附的清單換成同一個檔，再送一次
        if !ok {
            // Long dropdowns are omitted from validation errors. Ask the same server,
            // once per loader type, and only after a rejected prompt.
            for class in ["LoraLoaderModelOnly", "LoraLoader"] {
                if let Some(errors) = r.get_mut("node_errors").and_then(Value::as_object_mut) {
                    let mut list = None;
                    for (id, info) in errors {
                        if nodes[id]["class_type"] != class || !info["errors"].as_array().into_iter().flatten().any(|e|
                            e["type"] == "value_not_in_list" && e["extra_info"]["input_name"] == "lora_name") {
                            continue;
                        }
                        if list.is_none() {
                            list = self.options(class, "lora_name").await.ok();
                        }
                        let Some(options) = &list else { break };
                        if let Some(errors) = info["errors"].as_array_mut() {
                            fill_lora_choices(errors, options);
                        }
                    }
                }
            }
        }
        if !ok && fix_listed_names(&mut nodes, &r) {
            crate::diagnostics::snapshot("workflow_retry_resolved_names", &nodes);
            (ok, r) = self.post_raw("/prompt", &payload(&nodes)).await?;
        }
        // 主節點的 LoadImage 說圖無效，但繪匣存圖的資料夾裡明明有：這台 ComfyUI 讀的是別的 input 資料夾 → 上傳再送一次，之後都先上傳
        if !ok && self.node.is_none() && !self.upload_local.load(std::sync::atomic::Ordering::Relaxed) && invalid_input_image(&r) {
            if let Some(dir) = self.local_input.get() {
                let files = crate::nodes::input_files(&nodes);
                if !files.is_empty() && files.iter().all(|f| join_inside(dir, f).is_some_and(|p| p.is_file())) {
                    eprintln!("ComfyUI 看不到繪匣 input 資料夾（{}）的圖，改用上傳", dir.display());
                    self.upload_from(dir, &nodes).await?;
                    self.upload_local.store(true, std::sync::atomic::Ordering::Relaxed);
                    crate::diagnostics::snapshot("workflow_retry_uploaded_inputs", &json!(files));
                    (ok, r) = self.post_raw("/prompt", &payload(&nodes)).await?;
                }
            }
        }
        match r.get("prompt_id").and_then(Value::as_str) {
            // 有 prompt_id＝已經排進佇列：node_errors 只是某些輸出節點跑不了（其他的照跑），記下來就好
            Some(id) if ok => {
                if let Some(run) = crate::diagnostics::current() { run.store.bind_job(&run.id, id); }
                if crate::py::truthy(r.get("node_errors")) {
                    eprintln!("ComfyUI 收下了，但有些節點跑不了：{}", explain(&json!({"node_errors": r["node_errors"]})));
                }
                Ok(id.to_owned())
            }
            _ => Err(ComfyError(explain(&r))),
        }
    }

    pub async fn object_info(&self, node: &str) -> Result<Value, ComfyError> {
        self.object_info_checked(node).await.map_err(ComfyError::from)
    }

    async fn object_info_checked(&self, node: &str) -> Result<Value, ComfyGetError> {
        let mut v = self.get_checked(&format!("/object_info/{node}")).await?;
        v.get_mut(node).map(Value::take).ok_or_else(|| {
            ComfyGetError::Response(ComfyError(format!("ComfyUI 沒有 {node} 節點")))
        })
    }

    /// 某個節點某個欄位的選項（模型清單、取樣器…）
    pub async fn options(&self, node: &str, field: &str) -> Result<Vec<Value>, ComfyError> {
        self.options_checked(node, field).await.map_err(ComfyError::from)
    }

    /// ComfyUI-GGUF 用獨立的檔名清單。一般載入器即使看得到 .gguf，也不能代替 GGUF 節點。
    pub(crate) async fn image_unets(&self) -> Result<(Vec<Value>, bool), ComfyGetError> {
        let (mut regular, missing) = match self.options_checked("UNETLoader", "unet_name").await {
            Ok(names) => (names, None),
            Err(e @ ComfyGetError::Response(_)) => (Vec::new(), Some(e)),
            Err(e) => return Err(e),
        };
        // 額外節點是選配，沒有安裝不能讓一般模型清單報錯。
        let gguf = self.options_checked("UnetLoaderGGUF", "unet_name").await.ok();
        merge_image_unets(&mut regular, gguf.as_deref().unwrap_or_default());
        // 只提供 GGUF 的遠端仍可用。若兩邊都沒有清單，維持原先的一般載入器錯誤。
        if let Some(e) = missing.filter(|_| regular.is_empty()) {
            return Err(e);
        }
        Ok((regular, gguf.is_some()))
    }

    pub(crate) async fn options_checked(&self, node: &str, field: &str) -> Result<Vec<Value>, ComfyGetError> {
        let info = self.object_info_checked(node).await?;
        let spec = &info["input"]["required"][field];
        if let Some(list) = spec[0].as_array() {
            return Ok(list.clone());
        }
        spec[1]["options"].as_array().cloned().ok_or_else(|| ComfyGetError::Response(ComfyError(format!("無法辨識 {node}.{field} 的清單格式"))))
    }

    /// ComfyUI 全部節點的資訊（GET /object_info，整份可能好幾 MB）。快取 60 秒；
    /// 工作流匯入（UI 格式要靠它把 widgets_values 對回欄位名）和參數面板（欄位型別、範圍、選項）用
    pub async fn object_info_all(&self) -> Result<Arc<Value>, ComfyError> {
        type Cached = Option<(String, std::time::Instant, Arc<Value>)>;
        const TTL: Duration = Duration::from_secs(60);
        static CACHE: Mutex<Cached> = Mutex::new(None);
        let fresh = |c: &Cached| c.as_ref().filter(|(u, t, _)| *u == self.url && t.elapsed() < TTL).map(|(_, _, v)| v.clone());
        if let Some(v) = fresh(&CACHE.lock().unwrap_or_else(|e| e.into_inner())) {
            return Ok(v);
        }
        if !self.live().online {
            return Err(ComfyError("ComfyUI 沒有連線，讀不到節點資訊。解法：重新開啟「繪匣 PaintDeck」。".into()));
        }
        let v = Arc::new(self.get("/object_info").await?);
        *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((self.url.clone(), std::time::Instant::now(), v.clone()));
        Ok(v)
    }

    // ---------------------------------------------------------------- websocket
    /// 測試用：不開 websocket，直接設在線與佇列數
    #[doc(hidden)]
    pub fn set_live_for_test(&self, online: bool, queue: i64) {
        self.with_live(|l| {
            l.online = online;
            l.queue_remaining = queue;
        });
    }

    /// 節點從設定拿掉：停掉背景連線（下次重連前就結束）
    pub fn close(&self) {
        self.closed.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    async fn ws_loop(self: Arc<Self>) {
        loop {
            if self.closed.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            // 連不上＝ComfyUI 沒開或重啟中：等一下再試
            if let Ok((ws, _)) = tokio_tungstenite::connect_async(self.ws_url.as_str()).await {
                self.with_live(|l| l.online = true);
                self.send_online(true);
                self.recover().await;
                let (_, mut rx) = ws.split();
                while let Some(msg) = rx.next().await {
                    match msg {
                        Ok(Message::Text(t)) => {
                            if let Ok(m) = serde_json::from_str::<Value>(t.as_str()) {
                                self.on_json(&m).await;
                            }
                        }
                        Ok(Message::Binary(b)) => self.on_binary(&b),
                        Ok(Message::Close(_)) => break,
                        Ok(_) => {}
                        Err(e) => {
                            eprintln!("ComfyUI 連線中斷：{e}");
                            break;
                        }
                    }
                }
            }
            if self.with_live(|l| std::mem::replace(&mut l.online, false)) {
                self.send_online(false);
                if let Some(store) = self.diagnostics.get() { store.disconnected(); }
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }

    fn on_binary(&self, b: &[u8]) {
        if b.len() < 8 {
            return;
        }
        let event = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        let img = match event {
            1 => &b[8..], // PREVIEW_IMAGE: [type][format][image]
            4 => {
                // PREVIEW_IMAGE_WITH_METADATA: [type][meta len][meta json][image]
                let n = u32::from_be_bytes([b[4], b[5], b[6], b[7]]) as usize;
                match b.get(8 + n..) {
                    Some(x) => x,
                    None => return,
                }
            }
            _ => return,
        };
        self.hub.send_bin(bytes::Bytes::copy_from_slice(img));
    }

    async fn on_json(&self, m: &Value) {
        let t = m.get("type").and_then(Value::as_str).unwrap_or("");
        let empty = json!({});
        let d = m.get("data").unwrap_or(&empty);
        let pid = d
            .get("prompt_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(store) = self.diagnostics.get() {
            if let Some(job) = pid.as_deref() { store.job_event(job, t, d); }
        }
        match t {
            "status" => {
                let n = d["status"]["exec_info"]["queue_remaining"]
                    .as_i64()
                    .unwrap_or(0);
                self.with_live(|l| l.queue_remaining = n);
                match &self.node {
                    None => self.hub.send(json!({"type": "queue", "remaining": n})),
                    Some(nd) => self.hub.send(json!({"type": "node", "id": nd.id, "remaining": n})),
                }
            }
            "execution_start" => {
                self.with_live(|l| {
                    l.running = pid.clone();
                    l.progress = None;
                });
                if let Some(p) = &pid {
                    if matches!(self.db.job(p), Ok(Some(_))) {
                        let _ = self.db.set_job(p, "running", None);
                    }
                }
                self.hub.send(json!({"type": "start", "job": pid}));
            }
            "progress" => {
                let prog = json!({"value": d.get("value").cloned().unwrap_or(Value::Null), "max": d.get("max").cloned().unwrap_or(Value::Null)});
                self.with_live(|l| l.progress = Some(prog.clone()));
                self.hub.send(json!({"type": "progress", "job": pid, "value": prog["value"], "max": prog["max"]}));
            }
            "executed" => {
                let out = d.get("output").cloned().unwrap_or_else(|| json!({}));
                if let Err(e) = self.fetch_outputs(&out).await {
                    // 運算做完了，但成品沒收齊：記下來，後面的 execution_success 不能把它標成完成
                    let msg = self.fetch_error(pid.as_deref(), &e.0);
                    if let Some(p) = &pid {
                        self.fetch_failed.lock().unwrap_or_else(|e| e.into_inner()).insert(p.clone(), msg.clone());
                    }
                    self.finish(pid.as_deref(), "error", Some(msg));
                    return;
                }
                self.store(pid.as_deref(), &out);
            }
            "execution_success" => {
                let failed = pid.as_deref().and_then(|p| self.fetch_failed.lock().unwrap_or_else(|e| e.into_inner()).remove(p));
                match failed {
                    Some(msg) => self.finish(pid.as_deref(), "error", Some(msg)),
                    None => self.finish(pid.as_deref(), "done", None),
                }
            }
            "execution_interrupted" => self.finish(pid.as_deref(), "cancelled", None),
            "execution_error" => {
                let s = |k: &str| py_str(d.get(k));
                let msg = format!(
                    "{}: {}",
                    s("node_type"),
                    d.get("exception_message")
                        .map(|v| py_str(Some(v)))
                        .unwrap_or_default()
                );
                self.finish(pid.as_deref(), "error", Some(friendly(msg.trim())));
            }
            _ => {}
        }
    }

    fn store(&self, pid: Option<&str>, output: &Value) {
        let Some(pid) = pid else { return };
        let Ok(Some(job)) = self.db.job(pid) else {
            return; // 不是生圖站送出的任務（例如直接在 ComfyUI 介面跑的）
        };
        // gifs：Video Combine（VHS）存的影片（自訂影片工作流）
        let saved = ["images", "gifs"].into_iter().flat_map(|k| output[k].as_array().into_iter().flatten());
        for im in saved {
            if im.get("type").and_then(Value::as_str) != Some("output") {
                continue;
            }
            let (Some(fname), sub) = (
                im["filename"].as_str(),
                im.get("subfolder").and_then(Value::as_str).unwrap_or(""),
            ) else {
                continue;
            };
            // 影片的封面（第一格）只拿來做縮圖，不進圖庫
            if sub.replace('\\', "/").starts_with("AnimaWeb/_poster") {
                continue;
            }
            // 逐檔去重：同一個工作已經收過的檔（斷線前收到一部分）不再推一次
            match self.db.add_image_with_status(
                fname,
                sub,
                "output",
                &job["info"],
                &job["params"],
                Some(pid),
            ) {
                Ok((_, false)) => {}
                // 整本上色的原始輸出：只記一筆給背景工作找（跑完就搬走、從圖庫隱藏），不推到網頁的圖庫
                // 漫畫台修角色的每一格也一樣（2026-11-16）
                Ok(_) if job["params"].get("colorbook").is_some() || job["params"]["comic"]["kind"] == "fix_part" => {}
                Ok((iid, true)) => {
                    let image = self
                        .db
                        .image(iid)
                        .ok()
                        .flatten()
                        .map(|r| {
                            let mut rows = [r];
                            let _ = self.db.add_gen_seconds(&mut rows);
                            let [r] = rows;
                            Value::Object(r)
                        })
                        .unwrap_or(Value::Null);
                    self.hub
                        .send(json!({"type": "image", "job": pid, "image": image}));
                }
                Err(e) => eprintln!("圖片存進圖庫失敗：{e}"),
            }
        }
    }

    fn finish(&self, pid: Option<&str>, status: &str, error: Option<String>) {
        if let Some(p) = pid {
            if matches!(self.db.job(p), Ok(Some(_))) {
                let _ = self.db.set_job(p, status, error.as_deref());
            }
        }
        self.with_live(|l| {
            if l.running.as_deref() == pid {
                l.running = None;
                l.progress = None;
            }
        });
        self.hub
            .send(json!({"type": "finish", "job": pid, "status": status, "error": error, "diagnostic_id": pid.and_then(|p|self.diagnostics.get().and_then(|s|s.job_id(p)))}));
    }

    /// 重新連上時，補收斷線期間完成的任務
    async fn recover(&self) {
        // 只管自己的工作：別台的工作在這台佇列裡本來就找不到，不能標成遺失
        for pid in self.db.open_jobs().unwrap_or_default().into_iter().filter(|p| self.owns(p)) {
            let Ok(h) = self.get(&format!("/history/{pid}")).await else {
                continue;
            };
            if h.get(&pid).is_some() {
                self.collect_history(&pid, &h).await;
            } else if let Ok(q) = self.get("/queue").await {
                let live: Vec<&str> = ["queue_running", "queue_pending"]
                    .iter()
                    .flat_map(|k| q[*k].as_array().into_iter().flatten())
                    .filter_map(|x| x[1].as_str())
                    .collect();
                if !live.contains(&pid.as_str()) {
                    let _ = self
                        .db
                        .set_job(&pid, "lost", Some("ComfyUI 重啟，任務遺失"));
                }
            }
        }
    }

    /// 抓圖失敗的訊息：帶節點與遠端工作編號（之後重新連線或到那台 ComfyUI 還找得到）
    fn fetch_error(&self, pid: Option<&str>, e: &str) -> String {
        format!("運算完成，但從節點「{}」抓成品回來失敗：{e}（遠端工作編號 {}）", self.node_id(), pid.unwrap_or("?"))
    }

    /// 斷線接回／補收：/history 的每個輸出逐一抓回本機、逐檔收進圖庫（已經收過的檔不重複）；
    /// 有任何一個輸出抓不回來就不標完成
    async fn collect_history(&self, pid: &str, h: &Value) {
        let mut failed = None;
        for out in h[pid]["outputs"].as_object().into_iter().flat_map(|o| o.values()) {
            match self.fetch_outputs(out).await {
                Ok(()) => self.store(Some(pid), out),
                Err(e) => failed = failed.or(Some(e.0)),
            }
        }
        self.store_history(pid, h, failed.map(|e| self.fetch_error(Some(pid), &e)));
    }

    /// 把 /history 裡這個任務的狀態寫回（成品已經由 collect_history 逐檔收好）。fetch_err＝有成品沒抓回本機
    fn store_history(&self, pid: &str, h: &Value, fetch_err: Option<String>) {
        let Some(entry) = h.get(pid) else { return };
        if let Some(store) = self.diagnostics.get() {
            store.job_event(pid, "history_snapshot", &json!({"status":entry["status"],"outputs":entry["outputs"]}));
            if entry["status"]["status_str"] == "success" {
                store.job_event(pid, "execution_success", &entry["status"]);
            } else if entry["status"]["completed"] == true || entry["status"]["status_str"] == "error" {
                store.job_event(pid, "execution_error", &entry["status"]);
            }
        }
        let was_open = self
            .db
            .job(pid)
            .ok()
            .flatten()
            .and_then(|j| j.get("status").and_then(Value::as_str).map(|s| matches!(s, "queued" | "running")))
            .unwrap_or(false);
        let ok = entry["status"]["status_str"].as_str() == Some("success");
        let (status, err) = match (ok, fetch_err) {
            (true, None) => ("done", None),
            (true, Some(e)) => ("error", Some(e)),
            (false, _) => ("error", Some("執行失敗".to_string())),
        };
        let _ = self.db.set_job(pid, status, err.as_deref());
        if was_open {
            self.with_live(|l| {
                if l.running.as_deref() == Some(pid) {
                    l.running = None;
                    l.progress = None;
                }
            });
            self.hub.send(json!({
                "type": "finish",
                "job": pid,
                "status": status,
                "error": err,
                "diagnostic_id": self.diagnostics.get().and_then(|s| s.job_id(pid)),
            }));
        }
    }

    /// 送出後才登記的任務如果跑得太快（例如接片不重新編碼，不到一秒），
    /// websocket 的結果會比登記早到而被略過；登記完呼叫這個，從 /history 補收
    pub async fn sync_job(&self, pid: &str) {
        if let Ok(h) = self.get(&format!("/history/{pid}")).await {
            if h.get(pid).is_some() {
                self.collect_history(pid, &h).await;
            }
        }
    }
}

fn conn_err(e: reqwest::Error) -> ComfyError {
    ComfyError(friendly(&format!("Cannot connect to ComfyUI: {e}")))
}

fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Python 的 str(x)：字串原樣、None → "None"、其他用 JSON 寫法
fn py_str(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "None".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => {
            if *b {
                "True".into()
            } else {
                "False".into()
            }
        }
        Some(other) => other.to_string(),
    }
}

/// /prompt 的回應：有 LoadImage／LoadImageMask 因為「Invalid image file」被打回來（檔案不在那台 ComfyUI 的 input）
pub fn invalid_input_image(r: &Value) -> bool {
    r.get("node_errors").and_then(Value::as_object).is_some_and(|ne| {
        ne.values().any(|n| {
            matches!(n["class_type"].as_str(), Some("LoadImage" | "LoadImageMask" | "SnapRefSimple"))
                && n["errors"].as_array().into_iter().flatten().any(|e| {
                    let t = format!("{} {}", py_str(e.get("message")), py_str(e.get("details"))).to_lowercase();
                    t.contains("invalid image file")
                })
        })
    })
}

/// 把 ComfyUI 的驗證錯誤整理成看得懂的一句話
pub fn explain(data: &Value) -> String {
    let mut parts: Vec<String> = vec![];
    if let Some(e) = data.get("error").filter(|e| e.is_object()) {
        parts.push(
            e.get("message")
                .map(|m| py_str(Some(m)))
                .unwrap_or_default(),
        );
    }
    if let Some(ne) = data.get("node_errors").and_then(Value::as_object) {
        for n in ne.values() {
            for e in n["errors"].as_array().into_iter().flatten() {
                let details = e
                    .get("details")
                    .map(|d| py_str(Some(d)))
                    .unwrap_or_default();
                parts.push(
                    format!(
                        "{}：{} {}",
                        py_str(n.get("class_type")),
                        py_str(e.get("message")),
                        details
                    )
                    .trim()
                    .to_string(),
                );
            }
        }
    }
    let joined = parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("；");
    friendly(&if joined.is_empty() {
        head(&dumps(data), 300)
    } else {
        joined
    })
}

/// 常見錯誤 → 白話說明＋解法（原文附在後面，方便查）
const FRIENDLY: &[(&[&str], &str)] = &[
    // 要排在「少了節點」前面：MOSS 照指令改圖的節點在繪匣的 comfy_moss 補丁裡（2026-10-30），舊補丁沒有
    (&["textencodemossimageedit"],
     "這台 ComfyUI 的 MOSS 支援還是舊版，沒有「照指令改圖」要的節點。解法：ComfyUI 是 0.38.0 的話，到「設定 → 安裝與修復」再按一次安裝，會自動換上新的 MOSS 支援；其他版本請更新 ComfyUI 到 0.43 以後。"),
    // 新版 ComfyUI：missing_node_type「Node 'X' not found. The custom node may not be installed.」；舊版：「Cannot execute because node X does not exist.」
    (&["custom node may not be installed", "cannot execute because node"],
     "這台 ComfyUI 少了工作流要用的節點（自訂節點沒裝，或 ComfyUI 版本太舊）。解法：用 ComfyUI Manager 安裝缺少的節點（名稱在下面的原始訊息裡），裝完重開 ComfyUI；匯入的工作流也可以到「設定 → 模型與工作流」看缺哪些節點。"),
    (&["out of memory", "outofmemory", "cuda error: out", "allocation on device"],
     "顯示卡記憶體（VRAM）不夠。解法：張數改少、尺寸改小、關掉吃顯卡的遊戲；或到右上角狀態列按「釋放顯存」再試一次。"),
    // 要排在「value not in list」前面：CLIPLoader 的 type 選單沒有 moss_image＝ComfyUI 程式太舊，跟模型檔無關（2026-10-30 有人因此重下模型）
    (&["'moss_image' not in"],
     "這台 ComfyUI 的程式還沒有 MOSS-Image 支援（模型檔沒問題，不用重新下載；官方正式版到 0.40.0 都還沒有 MOSS）。解法：ComfyUI 是 0.38.0 的話，到「設定 → 安裝與修復」再按一次安裝，會自動補上；其他版本的免安裝版執行 ComfyUI 資料夾裡的 update\\update_comfyui.bat 更新到最新開發版（不要用 update_comfyui_stable.bat），或讓安裝精靈另外下載一份 ComfyUI。"),
    (&["value not in list lora_name"],
     "ComfyUI 找不到指定的 LoRA。解法：到 LoRA 分頁按「重新整理清單」（影片的在影片台重新整理），核對子資料夾與檔名後重新選取。"),
    // 要排在「value not in list」前面：H3 影片的模型檔沒裝（2026-10-30 回報：站叫人去 LoRA 分頁刷新，方向錯）
    (&["minimax_h3", "10eros_max_h3", "qwen3vl_32b_minimax"],
     "這台 ComfyUI 缺 MiniMax H3 的模型檔（檔名在下面的原始訊息裡；文字編碼器是圖片和影片共用的）。解法：到安裝精靈，畫圖、改圖勾「MiniMax H3 Image 圖片（選配）」，做影片勾「H3 影片（本機，選配）」或在 H3 影片台改用雲端。"),
    (&["value not in list"],
     "找不到選的模型或 LoRA 檔（可能被移走或改名；匯入的工作流也可能寫著你沒有的檔）。解法：LoRA 分頁按「重新整理清單」，重新選一次模型／LoRA；用「⚙ 生圖工作流」時，到左欄「工作流參數」把標紅的欄位換成你有的檔（檔名在下面的原始訊息裡）。"),
    (&["mat1 and mat2", "size mismatch", "shapes cannot be multiplied", "lora key not loaded"],
     "模型和 LoRA 不相容（多半是家族不同，例如 Anima 的 LoRA 套在 MOSS-Image 上）。解法：把劃掉的 LoRA 移除，或換回對應的模型。"),
    (&["no such file", "filenotfound", "invalid image file", "cannot identify image"],
     "找不到輸入圖片，或圖片壞掉了。解法：重新放一次圖片；換了圖還是一樣的話，多半是繪匣連到的 ComfyUI 讀的 input 資料夾跟繪匣存圖的地方不同（自己開的 ComfyUI 加了 --input-directory，或「設定 → 安裝與修復」指的 ComfyUI 跟正在跑的不是同一份），把兩邊改成同一份再試。"),
    (&["cannot connect", "connection refused", "connect call failed"],
     "連不到 ComfyUI。解法：重新開啟「繪匣 PaintDeck」。"),
    // A 卡（ROCm）：矩陣運算走到 hipBLASLt，這張卡沒有它的 kernel（2026-11-06 回報：RX 6750 XT，
    // SamplerCustomAdvanced: CUDA error: HIPBLAS_STATUS_INVALID_VALUE when calling hipblasLtMatmulAlgoGetHeuristic）。新版繪匣開 ComfyUI 時會自己關掉
    (&["hipblaslt", "hipblas_status_invalid_value", "hipblas_status_not_supported"],
     "A 卡的矩陣運算庫 hipBLASLt 不支援這張卡（RX 6000 系列最常見，跟模型、提示詞無關）。解法：把「繪匣 PaintDeck」更新到最新版（設定 → 程式更新）再重開，新版開 ComfyUI 時會自動改用 rocBLAS。你是自己開 ComfyUI 的話，啟動前加兩個環境變數再開：DISABLE_ADDMM_CUDA_LT=1、TORCH_BLAS_PREFER_HIPBLASLT=0。"),
    // A 卡（ROCm）：PyTorch 沒有這張卡架構的 kernel。CPU 內顯（Ryzen 7000／9000 的 610M、筆電 780M）排在 0 號被 ComfyUI 拿去用（2026-11-04 回報），
    // 或精靈選錯架構、kpack 檔不完整（2026-11-05 回報：i5-12400F＋RX 6750 GRE，沒有內顯，照舊說明填 --cuda-device 1 反而開不起來）
    (&["invalid kernel file", "hiperrorinvalidkernelfile", "invalid device function", "hiperrorinvaliddevicefunction", "device kernel image is invalid", "hiperrorinvalidimage"],
     "A 卡的 PyTorch 沒有這張卡能用的程式（架構對不上，或套件檔不完整）。解法：先重開「繪匣 PaintDeck」，新版開 ComfyUI 前會自動檢查、補裝這張卡的套件（約 100MB）；還是不行，到「設定 → 安裝與修復…」第二頁把「A 卡架構」選成你的顯示卡型號（例如 RX 6700／6750 是 gfx1031），按安裝補裝。電腦同時有 AMD 獨顯和 CPU 內顯（Ryzen 7000／9000 桌機、筆電）時，才到「設定 → ComfyUI 啟動方式」的額外參數試 --cuda-device 1；只有一張卡（例如 Intel CPU）不要填，填了 ComfyUI 會開不起來。RX 6000 系列（含 680M／610M 內顯）重開時會自動換成 RX 6000 專用的 PyTorch（約 1.1GB，只要換一次）。RX 5000 這類更舊的卡，AMD 官方的 Windows 版 ROCm 還在實驗階段，上面都試過還是一樣的話，可以改用 ZLUDA 版的 ComfyUI（例如秋葉的 A 卡整合包），在「設定 → 安裝與修復…」第二頁選「用我自己的 ComfyUI」指過去。"),
    (&["expected all tensors to be on the same device"],
     "ComfyUI 模型載入狀態異常。解法：狀態列按「釋放顯存」，或重開 ComfyUI。"),
];

fn merge_image_unets(regular: &mut Vec<Value>, gguf: &[Value]) {
    let mut seen = std::collections::HashSet::new();
    let mut take = |item: &Value, quantized| item.as_str().is_some_and(|name| {
        !name.trim().is_empty() && crate::families::is_gguf(name) == quantized && seen.insert(name.to_owned())
    });
    regular.retain(|item| take(item, false));
    regular.extend(gguf.iter().filter(|item| take(item, true)).cloned());
}

/// 拿掉「not in ['a', 'b', …]」裡的可選檔清單，留下「not in []」
fn without_choices(low: &str) -> String {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"not in \[(?:'[^']*'|[^\]'])*\]").expect("regex")).replace_all(low, "not in []").into_owned()
}

/// 缺的檔裡有 MiniMax H3 Image（圖片）專用的主模型或 VAE → 說明缺哪幾個、去哪補。
/// 文字編碼器跟 H3 影片共用，只缺它看不出是圖片還是影片，留給 FRIENDLY 講
fn mmimage_missing(low: &str) -> Option<String> {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"value not in list (unet_name|vae_name|clip_name): '([^']+)'").expect("regex"));
    let miss: Vec<(String, String)> = re.captures_iter(low).map(|c| (c[1].to_string(), c[2].to_string())).collect();
    if !miss.iter().any(|(_, n)| n.contains("minimax_h3_image")) {
        return None;
    }
    let mut names: Vec<&str> = vec![];
    for (field, n) in &miss {
        let label = match field.as_str() {
            "unet_name" if n.contains("minimax_h3_image") => "主模型",
            "vae_name" if n.contains("minimax_h3_image") => "VAE",
            "clip_name" if n.contains("minimax_h3") => "文字編碼器（跟 H3 影片共用）",
            _ => continue,
        };
        if !names.contains(&label) {
            names.push(label);
        }
    }
    Some(format!(
        "MiniMax H3 Image（改圖、畫圖用，不是影片）還缺：{}。解法：到「設定 → 安裝與修復」的安裝精靈勾「MiniMax H3 Image 圖片（選配）」補下載；不想下載的話，把改圖引擎或模型改選 Qwen 2.1。",
        names.join("、")
    ))
}

pub fn friendly(msg: &str) -> String {
    if msg.is_empty() {
        return String::new();
    }
    // ComfyUI 的訊息是「Value not in list」＋details「vae_name: '…' not in […]」，explain 用空白接起來，中間沒有冒號
    // （2026-12-22 回報：以前比對的是有冒號的寫法，H3 Image 缺檔的說明從來沒出現過，全被講成缺 H3 影片）。
    // 可選檔清單也可能含有 MiniMax，先拿掉，只看缺少的檔。
    let low = without_choices(&msg.to_lowercase().replace("value not in list: ", "value not in list "));
    let failed = low.as_str();
    if let Some(text) = mmimage_missing(&low) {
        return format!("{text}\n（原始訊息：{}）", head(msg, 300));
    }
    let hint = if failed.contains("unexpected architecture type in gguf") {
        Some("目前的 ComfyUI-GGUF 不支援這個模型架構。請查看模型作者指定的節點與版本")
    } else if failed.contains("value not in list unet_name:") && failed.contains(".gguf") {
        Some("這台 ComfyUI 的 GGUF 清單找不到該檔，請確認模型資料夾與檔名並重新整理清單")
    } else if low.contains("minimaxh3imageconditioning") && ["not found", "does not exist", "missing_node_type", "not installed"].iter().any(|s| low.contains(s)) {
        Some("ComfyUI 版本太舊，要 0.45 以上才有 MiniMax H3 Image")
    } else { None };
    if let Some(text) = hint { return format!("{text}\n（原始訊息：{}）", head(msg, 300)); }
    for (keys, text) in FRIENDLY {
        if keys.iter().any(|k| low.contains(k)) {
            return format!("{text}\n（原始訊息：{}）", head(msg, 300));
        }
    }
    msg.to_string()
}

/// 檔名在 ComfyUI 的清單裡找不到，但其實是同一個檔：斜線方向不同（Windows 的 \ 和 Linux 的 /）、大小寫不同、
/// 或模型放在子資料夾裡（工作流寫 a.safetensors，清單是 SDXL\a.safetensors）→ 回清單裡那一個。只比檔名時要剛好一個對得上才換
pub fn match_listed(cur: &str, have: &[String]) -> Option<String> {
    if cur.is_empty() || have.iter().any(|h| h == cur) {
        return None;
    }
    let key = |s: &str| s.replace('\\', "/").to_lowercase();
    let k = key(cur);
    if let Some(h) = have.iter().find(|h| key(h) == k) {
        return Some(h.clone());
    }
    let base = |s: &str| s.rsplit('/').next().unwrap_or("").to_string();
    let b = base(&k);
    let hits: Vec<&String> = have.iter().filter(|h| base(&key(h)) == b).collect();
    if let [one] = hits[..] {
        Some(one.clone())
    } else {
        None
    }
}

fn fill_lora_choices(errors: &mut [Value], options: &[Value]) {
    for e in errors {
        if e["type"] == "value_not_in_list" && e["extra_info"]["input_name"] == "lora_name"
            && !options.is_empty() {
            e["extra_info"]["input_config"] = json!([options]);
        }
    }
}

/// /prompt 回的 value_not_in_list：照 ComfyUI 附的清單（extra_info.input_config，舊格式 [清單, {…}]、新格式 ["COMBO", {"options": 清單}]）
/// 把對得上的檔名換掉。有換到回 true
fn fix_listed_names(nodes: &mut Value, r: &Value) -> bool {
    let mut changed = false;
    for (id, n) in r["node_errors"].as_object().into_iter().flatten() {
        for e in n["errors"].as_array().into_iter().flatten().filter(|e| e["type"] == "value_not_in_list") {
            let x = &e["extra_info"];
            let (Some(field), Some(cur)) = (x["input_name"].as_str(), x["received_value"].as_str()) else {
                continue;
            };
            let cfg = &x["input_config"];
            let have: Vec<String> = cfg[0].as_array().or_else(|| cfg[1]["options"].as_array()).into_iter().flatten()
                .filter_map(|v| v.as_str().map(str::to_owned)).collect();
            let Some(h) = match_listed(cur, &have) else { continue };
            // 只改送出去的那個值（節點、欄位要真的存在）
            if nodes.get(id).and_then(|n| n["inputs"].get(field)).and_then(Value::as_str) == Some(cur) {
                nodes[id]["inputs"][field] = json!(h);
                changed = true;
            }
        }
    }
    changed
}

// ---------------------------------------------------------------- 預設檔名換成手上有的版本（文字編碼器、VAE、修臉、去背、深度、構圖控制）
/// 生圖站內建流程寫死的模型檔名：ComfyUI 沒有這個檔時，換成同一家的其他版本或改過名字的檔（比對時不分大小寫、- 和 _ 當成一樣）。
/// 別人的 ComfyUI 常放官方倉庫的其他版本（MOSS 文字編碼器有 bf16／int8_convrot／w4a8_gptq，VAE 有 flux2-vae／flux2-vae_small），
/// 或改過名字的（moss_image_vae_bf16）。只換這幾個預設名稱：使用者自己的工作流照原樣送。
struct Alt {
    /// 載入這個檔的節點和欄位
    class: &'static str,
    field: &'static str,
    /// 生圖站寫死的預設檔名
    name: &'static str,
    /// 給人看的名字
    label: &'static str,
    /// 候選的關鍵字，依序（比對前先把 - 和空白換成 _、轉小寫）
    keys: &'static [&'static str],
    /// 這種檔要放的資料夾（ComfyUI\models 底下）和去哪下載（找不到時照這個講）
    folder: &'static str,
    from: &'static str,
    /// 這個資料夾裡只有一個檔的話（使用者改了名字），就用那一個
    single: bool,
}

// 表格用的建構函式：一列一個欄位，比拆成結構體好讀
#[allow(clippy::too_many_arguments)]
const fn alt(class: &'static str, field: &'static str, name: &'static str, label: &'static str, keys: &'static [&'static str], folder: &'static str, from: &'static str, single: bool) -> Alt {
    Alt { class, field, name, label, keys, folder, from, single }
}

const LOADER_ALTS: &[Alt] = &[
    alt("CLIPLoader","clip_name",crate::h3::TE,"MiniMax H3 的文字編碼器",&["qwen3vl_32b_minimax_h3"],"text_encoders","繪匣安裝清單",false),
    alt("CLIPLoader","clip_name",crate::graphs::KREA2_TE,"Krea 2 文字編碼器",&["qwen3vl_4b"],"text_encoders","Comfy-Org/Krea-2",false),
    alt("VAELoader","vae_name",crate::graphs::MMIMG_VAE,"H3 Image 圖片 VAE",&["minimax_h3_image_vae"],"vae","MiniMax H3 Image",false),
    alt("AnimaMOSS4BCLIPLoader","clip_name",crate::graphs::MOSS_TE_4B,"MOSS 4B 文字編碼器",&["qwen3.5_4b"],"text_encoders","繪匣安裝清單",false),
    alt("AnimaMOSS4BCLIPLoader","adapter_name",crate::graphs::MOSS_4B_ADAPTER,"MOSS 4B 轉接器",&["moss_qwen35_4b_to_9b_1600_train"],"moss_encoder_adapters","繪匣安裝清單",false),
    alt("CLIPLoader", "clip_name", crate::graphs::MOSS_TE, "MOSS-Image 的文字編碼器（Qwen3.5 9B）", &["qwen3.5_9b_w4a8", "qwen3.5_9b_int8", "qwen3.5_9b_fp8", "qwen3.5_9b"], "text_encoders", "Hugging Face 的 Comfy-Org/MOSS-Image", false),
    alt("VAELoader", "vae_name", crate::graphs::MOSS_VAE, "MOSS-Image 的 VAE（flux2-vae）", &["flux2_vae.", "moss_image_vae", "flux2_vae"], "vae", "Hugging Face 的 Comfy-Org/MOSS-Image", false),
    alt("CLIPLoader", "clip_name", crate::graphs::QWEN21_TE, "Qwen 2.1 的文字編碼器（Qwen3-VL 8B）", &["qwen3vl_8b_w4a8", "qwen3vl_8b", "qwen3_vl_8b"], "text_encoders", "Hugging Face 的 Comfy-Org/Qwen-Image-2.1", false),
    alt("VAELoader", "vae_name", crate::graphs::QWEN21_VAE, "Qwen 2.1 的 VAE", &["qwen_image_2.1_vae", "qwen_image_2_1_vae"], "vae", "Hugging Face 的 Comfy-Org/Qwen-Image-2.1", false),
    alt("CLIPLoader", "clip_name", crate::graphs::CLIP, "Anima 的文字編碼器（Qwen3 0.6B）", &["qwen_3_06b", "qwen3_0.6b", "qwen_3_0.6b"], "text_encoders", "Hugging Face 的 circlestone-labs/Anima", false),
    alt("VAELoader", "vae_name", crate::graphs::VAE, "Anima 的 VAE（qwen_image_vae）", &["qwen_image_vae"], "vae", "Hugging Face 的 circlestone-labs/Anima", false),
    // 修臉／修手（SAM3）放在 checkpoints，那裡有很多檔，所以不能用「只有一個檔」判斷
    alt("CheckpointLoaderSimple", "ckpt_name", crate::graphs::SAM3_CKPT, "修臉／修手用的偵測模型（SAM 3.1）", &["sam3.1_multiplex", "sam3.1", "sam_3.1", "sam3"], "checkpoints", "Hugging Face 的 Comfy-Org/sam3.1", false),
    alt("LoadBackgroundRemovalModel", "bg_removal_name", crate::graphs::BG_MODEL, "一鍵去背用的模型（BiRefNet）", &["birefnet", "bg_removal", "rmbg"], "background_removal", "Hugging Face 的 Comfy-Org/BiRefNet", true),
    alt("LoadDA3Model", "model_name", crate::graphs::DEPTH_MODEL, "深度估計模型（Depth Anything 3）", &["depth_anything_3_mono_large", "depth_anything_3_mono", "depth_anything_3", "da3_mono", "da3"], "geometry_estimation", "Hugging Face 的 Comfy-Org/Depth-Anything-3", true),
    alt("ModelPatchLoader", "name", crate::graphs::POSE_CONTROLNET, "Qwen 2.1 的姿勢參考模型（Fun ControlNet）", &["qwen_image_2.1_fun_controlnet_union", "fun_controlnet_union"], "model_patches", "Hugging Face 的 Comfy-Org/Qwen-Image-2.1", false),
    alt("ModelPatchLoader", "name", "anima-lllite-lineart-1.safetensors", "Anima 構圖控制（線稿）", &["lllite_lineart"], "model_patches", "Hugging Face 的 Comfy-Org/Anima-LLLite", false),
    alt("ModelPatchLoader", "name", "anima-lllite-scribble-1.safetensors", "Anima 構圖控制（塗鴉）", &["lllite_scribble"], "model_patches", "Hugging Face 的 Comfy-Org/Anima-LLLite", false),
    alt("ModelPatchLoader", "name", "anima-lllite-depth-1.safetensors", "Anima 構圖控制（深度）", &["lllite_depth"], "model_patches", "Hugging Face 的 Comfy-Org/Anima-LLLite", false),
    alt("ModelPatchLoader", "name", "anima-lllite-inpainting-v2.safetensors", "Anima 局部重繪的構圖控制", &["lllite_inpaint"], "model_patches", "Hugging Face 的 Comfy-Org/Anima-LLLite", false),
    alt("ModelPatchLoader", "name", "anima-lllite-any-test-like-v2.safetensors", "Anima 構圖控制（通用）", &["lllite_any"], "model_patches", "Hugging Face 的 Comfy-Org/Anima-LLLite", false),
    alt("ModelPatchLoader", "name", "anima-lllite-pose-1.safetensors", "Anima 構圖控制（姿勢骨架）", &["lllite_pose"], "model_patches", "Hugging Face 的 Comfy-Org/Anima-LLLite", false),
    alt("CheckpointLoaderSimple", "ckpt_name", crate::graphs::SDPOSE_CKPT, "抽骨架用的模型（SDPose）", &["sdpose_wholebody", "sdpose"], "checkpoints", "Hugging Face 的 Comfy-Org/SDPose", false),
];

fn norm(s: &str) -> String {
    s.to_lowercase().replace(['-', ' '], "_")
}

/// 預設檔名 name 在 have 裡沒有時，挑同一家的替代品。
/// Ok(None)＝不用換（有這個檔，或不是生圖站的預設名稱）；Err＝是預設名稱但同一家一個都沒有（給人看的原因，講清楚缺哪個檔、放哪、去哪下載）
pub fn pick_alternative(name: &str, have: &[String]) -> Result<Option<String>, String> {
    if have.iter().any(|h| h == name) {
        return Ok(None);
    }
    let Some(a) = LOADER_ALTS.iter().find(|a| a.name == name) else {
        return Ok(None);
    };
    if let Some(path) = match_listed(name, have) { return Ok(Some(path)); }
    for k in a.keys {
        let k = norm(k);
        // Anima 的 qwen_image_vae 不能拿 Qwen 2.1 的 VAE（qwen_image_2.1_vae）來頂
        if let Some(h) = have.iter().find(|h| {
            let h = norm(h.rsplit(['/', '\\']).next().unwrap_or(h));
            if matches!(a.folder, "text_encoders" | "vae" | "moss_encoder_adapters") {
                if h.ends_with(".gguf") || h.contains("adapter") || h.contains("lora") || h.contains("instruct") {return false;}
                if k.ends_with('.') { return h.contains(&k); }
                let compact = |v: &str| v.replace(['_', '.'], "");
                let base = compact(&h);
                return base.contains(&compact(&k)) && !(name==crate::graphs::VAE && base.contains("qwenimage21"));
            }
            h.contains(&k) && !(name == crate::graphs::VAE && h.contains("2.1"))
        }) {
            return Ok(Some(h.clone()));
        }
    }
    // 資料夾裡只有一個檔：多半是使用者改了名字
    if a.single {
        let files: Vec<&String> = have.iter().filter(|h| !h.is_empty() && !h.eq_ignore_ascii_case("none")).collect();
        if let [only] = files[..] {
            return Ok(Some(only.clone()));
        }
    }
    Err(format!(
        "ComfyUI 裡找不到{}：生圖站要的是 {name}（或同系列的其他版本）。解法：把檔案放進 ComfyUI 的 models\\{} 資料夾（下載：{}），或到「設定 → 安裝與修復」再按一次安裝補下載；放好之後重開 ComfyUI",
        a.label, a.folder, a.from
    ))
}

/// 送出前：預設檔名（ALTS 那幾個）ComfyUI 卻沒有的，換成手上有的同家版本，找不到就講清楚缺什麼
async fn fix_loaders(comfy: &Comfy, nodes: &mut Value) -> Result<(), ComfyError> {
    let mut pairs: Vec<(&str, &str)> = vec![];
    for a in LOADER_ALTS {
        if !pairs.contains(&(a.class, a.field)) {
            pairs.push((a.class, a.field));
        }
    }
    for (cls, field) in pairs {
        let Some(map) = nodes.as_object_mut() else { return Ok(()) };
        let is_default = |v: &str| LOADER_ALTS.iter().any(|a| a.class == cls && a.field == field && a.name == v);
        let targets: Vec<String> = map
            .iter()
            .filter(|(_, n)| n["class_type"] == cls)
            .filter(|(_, n)| n["inputs"][field].as_str().is_some_and(is_default))
            .map(|(id, _)| id.clone())
            .collect();
        if targets.is_empty() {
            continue;
        }
        // 讀不到清單（舊版 ComfyUI、連線問題）就照原樣送，讓 ComfyUI 自己報錯
        let Ok(list) = comfy.options(cls, field).await else { continue };
        let have: Vec<String> = list.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
        let map = nodes.as_object_mut().expect("上面確認過是物件");
        for id in targets {
            let cur = map[&id]["inputs"][field].as_str().unwrap_or_default().to_string();
            if let Some(alt) = pick_alternative(&cur, &have).map_err(ComfyError)? {
                map[&id]["inputs"][field] = json!(alt);
            }
        }
    }
    Ok(())
}

/// 只是加速、拿掉也照樣能跑的節點（MODEL 進、MODEL 出）：舊版 ComfyUI 沒有就拆掉，不讓整張圖報錯
const OPTIONAL_MODEL_NODES: &[&str] = &["LazyCache"];

async fn drop_missing_optional(comfy: &Comfy, nodes: &mut Value) {
    for cls in OPTIONAL_MODEL_NODES {
        let used = nodes.as_object().is_some_and(|m| m.values().any(|n| n["class_type"] == *cls));
        // 讀不到（沒這個節點、連線問題）一律拆掉：拆了只是少加速
        if used && comfy.object_info(cls).await.is_err() {
            strip_model_passthrough(nodes, cls);
        }
    }
}

/// 拆掉某類節點，原本接它輸出的線改接它的 model 輸入
fn strip_model_passthrough(nodes: &mut Value, cls: &str) {
    let Some(map) = nodes.as_object_mut() else { return };
    let ids: Vec<String> = map.iter().filter(|(_, n)| n["class_type"] == cls).map(|(id, _)| id.clone()).collect();
    for id in ids {
        let Some(node) = map.remove(&id) else { continue };
        let upstream = node["inputs"]["model"].clone();
        for v in map.values_mut().filter_map(|n| n["inputs"].as_object_mut()).flat_map(|i| i.values_mut()) {
            if v.as_array().is_some_and(|a| a.len() == 2 && a[0].as_str() == Some(id.as_str())) {
                *v = upstream.clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn join_inside_blocks_escapes() {
        use super::join_inside;
        let root = std::env::temp_dir().join(format!("anima_join_inside_{}", std::process::id()));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        // 正常檔名、子資料夾（/ 和 \ 都可以）
        assert_eq!(join_inside(&root, "a.png"), Some(root.join("a.png")));
        assert_eq!(join_inside(&root, "sub/a.png"), Some(root.join("sub").join("a.png")));
        assert_eq!(join_inside(&root, r"sub\a.png"), Some(root.join("sub").join("a.png")));
        // 絕對路徑、..、磁碟代號、UNC、NTFS 資料流、空的
        for bad in ["/etc/passwd", r"\Windows\x", "../x.png", r"..\x.png", "sub/../../x.png", r"C:\Windows\x.png", "C:x.png",
                    r"\\server\share\x.png", "//server/share/x.png", "a.png:stream", ".", "", "sub//a.png", "a\u{0}.png"] {
            assert_eq!(join_inside(&root, bad), None, "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn join_inside_blocks_links_out() {
        use super::join_inside;
        let base = std::env::temp_dir().join(format!("anima_join_link_{}", std::process::id()));
        let (root, outside) = (base.join("root"), base.join("outside"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("out")).unwrap();
        assert_eq!(join_inside(&root, "out/x.png"), None);
        assert!(join_inside(&root, "in/x.png").is_some());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn strip_optional_rewires_model() {
        use serde_json::json;
        let mut n = json!({
            "1": {"class_type": "UNETLoader", "inputs": {}},
            "2": {"class_type": "LazyCache", "inputs": {"model": ["1", 0]}},
            "3": {"class_type": "LazyCache", "inputs": {"model": ["2", 0]}},
            "4": {"class_type": "KSampler", "inputs": {"model": ["3", 0], "seed": 1}}
        });
        super::strip_model_passthrough(&mut n, "LazyCache");
        assert_eq!(n.as_object().unwrap().len(), 2);
        assert_eq!(n["4"]["inputs"]["model"], json!(["1", 0]));
        assert_eq!(n["4"]["inputs"]["seed"], 1);
    }

    #[test]
    fn mmimage_friendly_errors() {
        for (msg, want) in [
            ("Value not in list: unet_name: 'minimax_h3_image_pruned_w4a8.safetensors'", "還缺：主模型。"),
            ("Value not in list vae_name: 'minimax_h3_image_vae_fp16.safetensors'", "還缺：VAE。"),
            ("Cannot execute because node MiniMaxH3ImageConditioning does not exist", "ComfyUI 版本太舊，要 0.45 以上才有 MiniMax H3 Image"),
        ] { assert!(super::friendly(msg).contains(want), "{msg}"); }
    }

    /// 2026-12-22 回報：一鍵脫衣選 H3 Image、只缺 VAE 和文字編碼器，被叫去裝「H3 影片」。格式照真的 ComfyUI /prompt 回應
    #[test]
    fn mmimage_missing_files_from_real_response() {
        let err = |details: &str| json!([{"type": "value_not_in_list", "message": "Value not in list", "details": details}]);
        let r = json!({"error": {"message": "Prompt outputs failed validation"}, "node_errors": {
            "8": {"class_type": "VAELoader", "errors": err("vae_name: 'minimax_h3_image_vae_fp16.safetensors' not in ['flux2-vae.safetensors', 'qwen_image_vae.safetensors']")},
            "7": {"class_type": "CLIPLoader", "errors": err("clip_name: 'qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors' not in ['a.safetensors']")}}});
        let m = super::explain(&r);
        assert!(m.contains("MiniMax H3 Image 圖片（選配）") && m.contains("Qwen 2.1"), "{m}");
        assert!(m.contains("VAE") && m.contains("文字編碼器") && !m.contains("主模型") && !m.contains("H3 影片（本機"), "{m}");
        // 清單裡剛好有 MiniMax 的檔、缺的是別的：不能講成 H3
        let r = json!({"node_errors": {"1": {"class_type": "UNETLoader", "errors": err("unet_name: 'anima-x.safetensors' not in ['minimax_h3_image_pruned_w4a8.safetensors', '10Eros_Max_h3.safetensors']")}}});
        let m = super::explain(&r);
        assert!(m.contains("找不到選的模型") && !m.contains("安裝精靈，畫圖"), "{m}");
        // LoRA 放在 minimax_h3 資料夾：講 LoRA，不講模型沒裝
        let r = json!({"node_errors": {"1": {"class_type": "LoraLoader", "errors": err("lora_name: 'minimax_h3/a.safetensors' not in ['b.safetensors']")}}});
        assert!(super::explain(&r).contains("找不到指定的 LoRA"));
    }

    #[test]
    fn test_stations_get_their_own_client_id() {
        assert_eq!(client_id_for(None), "anima-web");
        assert_eq!(client_id_for(Some("8190")), "anima-web");
        assert_eq!(client_id_for(Some("8191")), "anima-web-8191");
    }

    use super::*;

    #[tokio::test]
    async fn rejected_lora_uses_target_server_catalog_once() {
        use axum::{http::StatusCode, routing::{get, post}, Json, Router};
        let app = Router::new()
            .route("/object_info/LoraLoaderModelOnly", get(|| async {
                let mut names: Vec<_> = (0..75).map(|i| format!("{i}.safetensors")).collect();
                names.push(r"other\minimax_h3\style.safetensors".to_owned());
                Json(json!({"LoraLoaderModelOnly":{"input":{"required":{"lora_name":["COMBO",{"options":names}]}}}}))
            }))
            .route("/prompt", post(|Json(v): Json<Value>| async move {
                let name = &v["prompt"]["7"]["inputs"]["lora_name"];
                if name == r"other\minimax_h3\style.safetensors" {
                    (StatusCode::OK, Json(json!({"prompt_id":"accepted"})))
                } else {
                    (StatusCode::BAD_REQUEST, Json(json!({"error":{"message":"Prompt outputs failed validation"},
                        "node_errors":{"7":{"errors":[{"type":"value_not_in_list","extra_info":{
                            "input_name":"lora_name","received_value":name,"input_config":null}}]}}})))
                }
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let d = tempfile::tempdir().unwrap();
        let c = Comfy::new(&url, Arc::new(Db::open(&d.path().join("test.db")).unwrap()), Hub::new());
        let graph = json!({"7":{"class_type":"LoraLoaderModelOnly","inputs":{
            "lora_name":"other/minimax_h3/style.safetensors","strength_model":0.85}}});
        assert_eq!(c.submit(&graph, &json!({})).await.unwrap(), "accepted");
        server.abort();
    }

    /// 2026-11-14 有人回報：主頁圖生圖一律「LoadImage：Invalid image file: aw_image_….png」，文生圖、反推（本機 ONNX 讀檔）正常。
    /// 繪匣把圖存進自己認定的 ComfyUI\input，連到的 ComfyUI 讀的是別的 input → 第一次被打回來就上傳再送，之後先上傳
    #[tokio::test]
    async fn main_node_uploads_inputs_when_comfy_reads_another_input_dir() {
        use axum::extract::{Multipart, State};
        use axum::routing::post;
        use axum::{http::StatusCode, Json, Router};
        type St = Arc<Mutex<(Vec<String>, usize)>>;
        let st: St = Arc::new(Mutex::new((vec![], 0)));
        let app = Router::new()
            .route(
                "/upload/image",
                post(|State(s): State<St>, mut mp: Multipart| async move {
                    while let Ok(Some(f)) = mp.next_field().await {
                        if f.name() == Some("image") {
                            let name = f.file_name().unwrap_or_default().to_string();
                            let _ = f.bytes().await;
                            s.lock().unwrap().0.push(name);
                        }
                    }
                    Json(json!({}))
                }),
            )
            .route(
                "/prompt",
                post(|State(s): State<St>, Json(v): Json<Value>| async move {
                    let mut g = s.lock().unwrap();
                    g.1 += 1;
                    let f = v["prompt"]["1"]["inputs"]["image"].as_str().unwrap_or_default().to_string();
                    if g.0.contains(&f) {
                        (StatusCode::OK, Json(json!({"prompt_id": format!("p{}", g.1), "node_errors": {}})))
                    } else {
                        (StatusCode::BAD_REQUEST, Json(json!({
                            "error": {"type": "prompt_outputs_failed_validation", "message": "Prompt outputs failed validation"},
                            "node_errors": {"1": {"class_type": "LoadImage", "errors": [{"type": "custom_validation_failed", "message": "Custom validation failed for node", "details": format!("image - Invalid image file: {f}")}]}}
                        })))
                    }
                }),
            )
            .with_state(st.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

        let d = std::env::temp_dir().join(format!("anima_comfy_input_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let db = Arc::new(Db::open(&d.join("t.db")).unwrap());
        let c = Comfy::new(&url, db, Hub::new());
        let g = |f: &str| json!({"1": {"class_type": "LoadImage", "inputs": {"image": f}}, "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "x"}}});

        let filming = c.gpu_gate.write().await;
        let blocked = tokio::time::timeout(std::time::Duration::from_millis(50),c.post_raw("/prompt", &json!({}))).await;
        assert!(blocked.is_err());
        drop(filming);

        // 沒設 local_input：照舊回錯誤，不亂傳
        let e = c.submit(&g("aw_a.png"), &json!({})).await.unwrap_err();
        assert!(e.0.contains("找不到輸入圖片"), "{e}");
        assert!(st.lock().unwrap().0.is_empty());

        // 檔案不在繪匣的 input：照舊回錯誤
        c.set_local_input(&d);
        assert!(c.submit(&g("aw_a.png"), &json!({})).await.is_err());
        assert!(st.lock().unwrap().0.is_empty());

        // 繪匣的 input 有這張：上傳後重送成功
        std::fs::write(d.join("aw_a.png"), b"png").unwrap();
        assert_eq!(c.submit(&g("aw_a.png"), &json!({})).await.unwrap(), "p4");
        assert_eq!(st.lock().unwrap().0, ["aw_a.png"]);

        // 之後送出前就先上傳，一次成功
        std::fs::write(d.join("aw_b.png"), b"png").unwrap();
        assert_eq!(c.submit(&g("aw_b.png"), &json!({})).await.unwrap(), "p5");
        assert_eq!(st.lock().unwrap().0, ["aw_a.png", "aw_b.png"]);
        drop(c);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn invalid_input_image_only_for_load_image() {
        let bad = |cls: &str, details: &str| json!({"node_errors": {"1": {"class_type": cls, "errors": [{"message": "Custom validation failed for node", "details": details}]}}});
        assert!(invalid_input_image(&bad("LoadImage", "image - Invalid image file: a.png")));
        assert!(invalid_input_image(&bad("LoadImageMask", "image - Invalid image file: m.png")));
        assert!(!invalid_input_image(&bad("CLIPLoader", "Invalid image file")));
        assert!(!invalid_input_image(&bad("LoadImage", "Value not in list")));
        assert!(!invalid_input_image(&json!({"error": {"message": "x"}})));
    }

    fn have(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// 2026-10-21 有人回報：MOSS 的 VAE、文字編碼器檔名跟生圖站預設的不一樣，ComfyUI 拒絕執行
    #[test]
    fn moss_alternatives() {
        let vaes = have(&["flux2-vae_small.safetensors", "moss_image_vae_bf16.safetensors", "qwen_image_vae.safetensors", "pixel_space"]);
        assert_eq!(pick_alternative(crate::graphs::MOSS_VAE, &vaes), Ok(Some("moss_image_vae_bf16.safetensors".into())));
        assert_eq!(pick_alternative(crate::graphs::MOSS_VAE, &have(&["flux2-vae_small.safetensors"])), Ok(Some("flux2-vae_small.safetensors".into())));
        assert_eq!(pick_alternative(crate::graphs::MOSS_VAE, &have(&["flux2-vae.safetensors"])), Ok(None));
        let tes = have(&["qwen_3_06b_base.safetensors", "qwen3.5_9b_bf16.safetensors", "Qwen3.5-9B-int8_convrot.safetensors"]);
        assert_eq!(pick_alternative(crate::graphs::MOSS_TE, &tes), Ok(Some("Qwen3.5-9B-int8_convrot.safetensors".into())));
        assert_eq!(pick_alternative(crate::graphs::MOSS_TE, &have(&["qwen3.5_9b_bf16.safetensors"])), Ok(Some("qwen3.5_9b_bf16.safetensors".into())));
        let e = pick_alternative(crate::graphs::MOSS_TE, &have(&["qwen_3_06b_base.safetensors"])).unwrap_err();
        assert!(e.contains("MOSS") && e.contains(crate::graphs::MOSS_TE), "{e}");
    }

    /// 2026-10-30 有人回報：ComfyUI 程式沒有 MOSS 支援，以前講成「找不到模型或 LoRA 檔」，害人去重下模型
    #[test]
    fn image_unets_use_the_right_loader_list() {
        let mut names = vec![json!("a.safetensors"), json!("ignored.gguf"), json!("a.safetensors")];
        let other = vec![json!("a.safetensors"), json!("sub/a.GGUF"), json!("sub/a.GGUF"), Value::Null];
        merge_image_unets(&mut names, &other);
        assert_eq!(names, [json!("a.safetensors"), json!("sub/a.GGUF")]);
        merge_image_unets(&mut names, &[]);
        assert_eq!(names, [json!("a.safetensors")]);
    }

    #[test]
    fn friendly_video_models() {
        let m = friendly("CLIPLoader: Value not in list: clip_name: 'qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors' not in ['a.safetensors']");
        assert!(m.contains("H3 影片（本機，選配）") && !m.contains("LoRA 分頁"), "{m}");
        let g = friendly("UNETLoader: Value not in list: unet_name: 'anima-base.safetensors' not in ['b.safetensors']");
        assert!(g.contains("LoRA 分頁") && !g.contains("H3"), "{g}");
    }

    /// 2026-11-04 回報：A 卡按生圖跳 TextEncodeQwenImage21: CUDA error: invalid kernel file，原文看不懂
    #[test]
    fn friendly_amd_kernel_file() {
        let m = friendly("TextEncodeQwenImage21: CUDA error: invalid kernel file\nSearch for `hipErrorInvalidKernelFile' in https://rocm.docs.amd.com/");
        assert!(m.contains("--cuda-device 1") && m.contains("內顯") && !m.contains("VRAM"), "{m}");
        // 2026-11-05 回報：第一次是 device kernel image is invalid，單卡的人不能叫他填 --cuda-device
        let m = friendly("TextEncodeQwenImage21: CUDA error: device kernel image is invalid\nSearch for `hipErrorInvalidImage'");
        assert!(m.contains("自動檢查") && m.contains("gfx1031") && m.contains("不要填"), "{m}");
    }

    /// 2026-11-06 回報：RX 6750 XT 換成 RX 6000 專用 PyTorch 之後，按生圖跳 hipBLASLt 的錯
    #[test]
    fn friendly_amd_hipblaslt() {
        let m = friendly("SamplerCustomAdvanced: CUDA error: HIPBLAS_STATUS_INVALID_VALUE when calling hipblasLtMatmulAlgoGetHeuristic( ltHandle, computeDesc.descriptor(), Adesc.descriptor(), Bdesc.descriptor(), Cdesc.descriptor(), Cdesc.descriptor(), preference.descriptor(), 1, &heuristicResult, &returnedResult)");
        assert!(m.contains("hipBLASLt") && m.contains("DISABLE_ADDMM_CUDA_LT=1") && !m.contains("VRAM") && !m.contains("架構對不上"), "{m}");
    }

    #[test]
    fn moss_type_missing_is_not_a_missing_file() {
        let m = friendly("Prompt outputs failed validation；CLIPLoader: Value not in list: type: 'moss_image' not in (list of length 29)");
        assert!(m.contains("MOSS-Image 支援") && m.contains("update_comfyui.bat") && !m.contains("找不到選的模型"), "{m}");
    }

    #[test]
    fn long_lora_list_without_inline_config() {
        let mut graph = json!({"7":{"class_type":"LoraLoaderModelOnly","inputs":{"lora_name":"other/minimax_h3/style.safetensors"}}});
        let mut r = json!({"node_errors":{"7":{"errors":[{"type":"value_not_in_list","extra_info":{
            "input_name":"lora_name","received_value":"other/minimax_h3/style.safetensors","input_config":null}}]}}});
        assert!(!fix_listed_names(&mut graph, &r));
        let mut choices: Vec<_> = (0..75).map(|i| json!(format!("{i}.safetensors"))).collect();
        choices.push(json!(r"other\minimax_h3\style.safetensors"));
        fill_lora_choices(r["node_errors"]["7"]["errors"].as_array_mut().unwrap(), &choices);
        assert!(fix_listed_names(&mut graph, &r));
        assert_eq!(graph["7"]["inputs"]["lora_name"], choices[75]);
    }

    #[test]
    fn listed_names_match_slashes_and_subfolders() {
        let list = have(&["SDXL\\juggernaut.safetensors", "anima\\Style.safetensors", "a\\dup.safetensors", "b\\dup.safetensors"]);
        // 斜線方向、大小寫
        assert_eq!(match_listed("SDXL/juggernaut.safetensors", &list), Some("SDXL\\juggernaut.safetensors".into()));
        assert_eq!(match_listed("anima/style.safetensors", &list), Some("anima\\Style.safetensors".into()));
        // 沒寫子資料夾、清單裡只有一個同名的
        assert_eq!(match_listed("juggernaut.safetensors", &list), Some("SDXL\\juggernaut.safetensors".into()));
        assert_eq!(match_listed("other/juggernaut.safetensors", &list), Some("SDXL\\juggernaut.safetensors".into()));
        // 好幾個同名的：不猜；本來就有的、清單裡沒有的：不換
        assert_eq!(match_listed("dup.safetensors", &list), None);
        assert_eq!(match_listed("SDXL\\juggernaut.safetensors", &list), None);
        assert_eq!(match_listed("missing.safetensors", &list), None);

        // ComfyUI 的 value_not_in_list 回應 → 換掉再送
        let mut nodes = json!({"4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "SDXL/juggernaut.safetensors"}},
                               "5": {"class_type": "LoraLoader", "inputs": {"lora_name": "nope.safetensors"}}});
        let r = json!({"error": {"type": "prompt_outputs_failed_validation"}, "node_errors": {
            "4": {"class_type": "CheckpointLoaderSimple", "errors": [{"type": "value_not_in_list", "message": "Value not in list",
                  "extra_info": {"input_name": "ckpt_name", "received_value": "SDXL/juggernaut.safetensors", "input_config": [["SDXL\\juggernaut.safetensors"], {}]}}]},
            "5": {"class_type": "LoraLoader", "errors": [{"type": "value_not_in_list", "message": "Value not in list",
                  "extra_info": {"input_name": "lora_name", "received_value": "nope.safetensors", "input_config": ["COMBO", {"options": ["x.safetensors"]}]}}]},
            "9": {"class_type": "Ghost", "errors": [{"type": "value_not_in_list",
                  "extra_info": {"input_name": "f", "received_value": "x.safetensors", "input_config": ["COMBO", {"options": ["y\\x.safetensors"]}]}}]}}});
        assert!(fix_listed_names(&mut nodes, &r));
        assert_eq!(nodes["4"]["inputs"]["ckpt_name"], "SDXL\\juggernaut.safetensors");
        assert_eq!(nodes["5"]["inputs"]["lora_name"], "nope.safetensors");
        assert!(nodes.get("9").is_none(), "不存在的節點不能被建出來");
        assert!(!fix_listed_names(&mut nodes, &json!({"node_errors": {}})));
    }

    #[test]
    fn other_families_and_custom_names() {
        // Anima 的 VAE 不能拿 Qwen 2.1 的頂
        assert!(pick_alternative(crate::graphs::VAE, &have(&["qwen_image_2.1_vae_bf16.safetensors"])).is_err());
        assert_eq!(pick_alternative(crate::graphs::VAE, &have(&["qwen_image_vae_fp16.safetensors"])), Ok(Some("qwen_image_vae_fp16.safetensors".into())));
        assert_eq!(pick_alternative(crate::graphs::QWEN21_VAE, &have(&["qwen_image_vae.safetensors", "qwen_image_2.1_vae_fp32.safetensors"])), Ok(Some("qwen_image_2.1_vae_fp32.safetensors".into())));
        assert_eq!(pick_alternative(crate::graphs::QWEN21_TE, &have(&["qwen3vl_8b_bf16.safetensors"])), Ok(Some("qwen3vl_8b_bf16.safetensors".into())));
        // 不是生圖站預設的名稱（使用者自己的工作流）：不管
        assert_eq!(pick_alternative("my_custom_vae.safetensors", &have(&["x.safetensors"])), Ok(None));
    }

    /// MOSS 照指令改圖（2026-10-30）：ComfyUI 還是舊補丁、沒有 TextEncodeMOSSImageEdit → 叫人重跑安裝精靈，不是去 Manager 找節點
    #[test]
    fn moss_edit_node_missing_points_to_setup() {
        let v = json!({"error": {"type": "missing_node_type", "message": "Node 'TextEncodeMOSSImageEdit' not found. The custom node may not be installed."}, "node_errors": {}});
        let e = explain(&v);
        assert!(e.contains("安裝與修復") && !e.contains("ComfyUI Manager"), "{e}");
    }

    /// 匯入的工作流用到沒裝的自訂節點：新舊版 ComfyUI 的回應都要翻成白話，節點名稱留在原始訊息裡
    #[test]
    fn missing_node_is_explained() {
        let new = json!({"error": {"type": "missing_node_type", "message": "Node 'Impact Pack Detailer' not found. The custom node may not be installed."}, "node_errors": {}});
        let old = json!({"error": {"type": "invalid_prompt", "message": "Cannot execute because node FaceDetailer does not exist."}, "node_errors": {}});
        for (v, name) in [(new, "Impact Pack Detailer"), (old, "FaceDetailer")] {
            let e = explain(&v);
            assert!(e.contains("ComfyUI Manager") && e.contains(name), "{e}");
        }
    }
}

#[cfg(test)]
mod node_tests {
    use super::*;

    #[test]
    fn missing_models_from_object_info() {
        let info = json!({
            "UNETLoader": {"input": {"required": {"unet_name": [["anima.safetensors", "qwen.safetensors"]], "weight_dtype": [["default", "fp8"]]}}},
            "LoraLoaderModelOnly": {"input": {"required": {"lora_name": [["a.safetensors"]], "strength_model": ["FLOAT", {"default": 1.0}]}}},
            "CLIPTextEncode": {"input": {"required": {"text": ["STRING", {"multiline": true}]}}}
        });
        let nodes = json!({
            "1": {"class_type": "UNETLoader", "inputs": {"unet_name": "anima.safetensors", "weight_dtype": "default"}},
            "2": {"class_type": "LoraLoaderModelOnly", "inputs": {"lora_name": "missing.safetensors", "strength_model": 0.8, "model": ["1", 0]}},
            "3": {"class_type": "CLIPTextEncode", "inputs": {"text": "missing.safetensors? no, just text"}},
            "4": {"class_type": "LoraLoaderModelOnly", "inputs": {"lora_name": "missing.safetensors"}}
        });
        assert_eq!(missing_in(&nodes, &info), vec!["missing.safetensors"]);
        // 這台根本沒有這個節點：不算缺檔（ComfyUI 會自己報缺節點）
        assert!(missing_in(&json!({"1": {"class_type": "Nope", "inputs": {"x": "y"}}}), &info).is_empty());
    }

    #[test]
    fn owner_defaults_to_main() {
        assert_eq!(owner_of(&json!({})), "main");
        assert_eq!(owner_of(&json!({"_node": ""})), "main");
        assert_eq!(owner_of(&json!({"_node": "gpu1"})), "gpu1");
    }
}
