//! 設定頁「工作節點」：多張顯卡、區網／SSH 遠端 ComfyUI（設計：design\多節點生成_設計.md、docs\superpowers\specs\2026-12-06-remote-comfyui-ssh-design.md）。
//! 資料與挑節點的規則在 crate::nodes；這裡只管 HTTP。
//!   GET  /api/nodes                {nodes:[…設定＋online/queue/running/tunnel_state/tunnel_error/local_port], gpus, ram_gb, bind, ram_guard, main_port}
//!   POST /api/nodes                {nodes?, bind?, ram_guard?} → 存檔、遠端節點（含 SSH 通道）馬上生效；本機節點改了回 restart_needed
//!   POST /api/nodes/test           {mode?:"url"|"ssh", url?, ssh?, token?, id?} → 顯卡、顯存、ComfyUI 版本
//!   POST /api/nodes/{id}/reconnect 重建單一 SSH 遠端節點的本機轉發通道
//!   GET  /api/nodes/{id}/models    動態查詢指定節點（遠端或本機）的模型／LoRA／採樣器清單（P2）
use super::{api_gen, bad, not_found, ok, ApiResult, Body, Shared};
use crate::nodes::{self, Cfg, SshNodeCfg};
use axum::extract::{Path as UrlPath, State};
use serde_json::{json, Value};
use std::time::Duration;

fn main_port(app: &Shared) -> u16 {
    nodes::port_of(app.comfy.url()).unwrap_or(8188)
}

pub async fn overview(State(app): State<Shared>) -> ApiResult {
    let cfg = app.pool.cfg();
    let live: Vec<Value> = match app.pool.status() {
        Value::Array(a) => a,
        _ => vec![],
    };
    let tunnels = app.pool.tunnel_status();
    let rows: Vec<Value> = std::iter::once(json!({
        "id": nodes::MAIN, "name": "主節點", "kind": "main", "url": app.comfy.url(), "enabled": true
    }))
    .chain(cfg.nodes.iter().map(|n| n.view()))
    .map(|mut v| {
        let id = v["id"].as_str().unwrap_or("").to_string();
        if let Some(l) = live.iter().find(|l| l["id"] == v["id"]) {
            for k in ["online", "queue", "running"] {
                v[k] = l[k].clone();
            }
        } else {
            v["online"] = json!(false);
        }
        if let Some((st, err, lp)) = tunnels.get(&id) {
            v["tunnel_state"] = json!(st);
            if !err.is_empty() {
                v["tunnel_error"] = json!(err);
            }
            if let Some(p) = lp {
                v["local_port"] = json!(p);
            }
        }
        v
    })
    .collect();
    let (gpus, _) = crate::gpu::detect(false);
    ok(json!({
        "nodes": rows,
        "gpus": nodes::cuda_list(&gpus),
        "ram_gb": (nodes::ram_gb() * 10.0).round() / 10.0,
        "ram_guard_gb": nodes::RAM_GUARD_GB,
        "bind": cfg.bind,
        "ram_guard": cfg.ram_guard,
        "main_port": main_port(&app),
        "can_restart": app.restart_comfy.get().is_some()
    }))
}

pub async fn save(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let (cfg, restart) = Cfg::update(&app.pool.cfg(), &b, main_port(&app)).map_err(bad)?;
    app.pool.reload(cfg).map_err(bad)?;
    ok(json!({"ok": true, "restart_needed": restart}))
}

async fn probe_comfy_stats(url: &str, token: Option<&str>, no_proxy: bool) -> Result<Value, String> {
    let mut builder = reqwest::Client::builder().timeout(Duration::from_secs(12));
    builder = if no_proxy {
        builder.no_proxy()
    } else {
        builder.proxy(crate::net::proxy())
    };
    let http = builder.build().map_err(|e| e.to_string())?;
    let mut req = http.get(format!("{url}/system_stats"));
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    let r = req.send().await.map_err(|e| format!("連不上 {url}：{e}"))?;
    let st = r.status();
    if st.as_u16() == 401 || st.as_u16() == 403 {
        return Err(format!("{url} 要密碼（token 不對或沒填）：HTTP {st}"));
    }
    let v: Value = r.json().await.map_err(|_| format!("{url} 回的不是 ComfyUI（HTTP {st}）"))?;
    if v["system"].is_null() {
        return Err(format!("{url} 回的不是 ComfyUI"));
    }
    let dev = &v["devices"][0];
    let gb = |x: &Value| x.as_f64().map(|b| (b / 1024f64.powi(3) * 10.0).round() / 10.0);
    Ok(json!({
        "ok": true,
        "comfy": v["system"]["comfyui_version"],
        "gpu": dev["name"],
        "vram_gb": gb(&dev["vram_total"]),
        "ram_gb": gb(&v["system"]["ram_total"])
    }))
}

struct TempChild(Option<std::process::Child>);
impl Drop for TempChild {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// 連一台 ComfyUI 看看：支援 url 模式與 ssh 金鑰直連模式
pub async fn test(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let token = b["token"]
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let id = b["id"].as_str().unwrap_or("");
            app.pool.cfg().get(id).and_then(|n| n.token.clone())
        });
    let mode = b["mode"].as_str().unwrap_or("url").trim();
    if mode == "ssh" {
        let ssh_v = b.get("ssh").ok_or_else(|| bad("缺少 SSH 設定"))?;
        let host = ssh_v["host"].as_str().unwrap_or("").trim().to_string();
        if host.is_empty() {
            return Err(bad("先貼上 SSH 登入指令再測試"));
        }
        let port = ssh_v["port"].as_u64().filter(|p| (1..=65535).contains(p)).unwrap_or(22) as u16;
        let user = ssh_v["user"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("root").to_string();
        let remote_port = ssh_v["remote_port"].as_u64().filter(|p| (1..=65535).contains(p)).unwrap_or(8188) as u16;
        let key = ssh_v["key"].as_str().unwrap_or("").trim().to_string();
        let cfg = SshNodeCfg { host, port, user, remote_port, key };
        cfg.validate().map_err(bad)?;

        let ssh_dir = app.pool.ssh_dir().to_path_buf();
        // 確保共用 ed25519 公鑰存在
        let _ = crate::ssh_util::ensure_key(&ssh_dir).await.map_err(bad)?;
        let spec = cfg.to_spec(&format!("test-{}-{}", cfg.host, cfg.port));

        // 步驟 1：先測 SSH 通道與抓 GPU 資訊，能精準區分「SSH 不通」vs「ComfyUI 沒開」
        let out = crate::ssh_util::run_ssh_cmd(
            &ssh_dir,
            &spec,
            "echo ok && nvidia-smi --query-gpu=name,memory.total --format=csv,noheader 2>/dev/null | head -1",
            Duration::from_secs(20),
        )
        .await
        .map_err(|why| {
            bad(format!(
                "SSH 連不上（{why}）。檢查一下：機器開機了嗎、登入指令有沒有貼對、第 2 步公鑰授權指令有沒有在那台機器跑過"
            ))
        })?;
        let gpu_line = out.lines().nth(1).unwrap_or("").trim().to_string();

        // 步驟 2：開一條短命通道（Drop 時立刻殺掉），連遠端 127.0.0.1:remote_port 測 ComfyUI
        let lp = crate::ssh_util::pick_local_port(&[]).map_err(bad)?;
        let child = crate::ssh_util::spawn_forward_tunnel(&ssh_dir, &spec, lp, cfg.remote_port).map_err(bad)?;
        let mut guard = TempChild(Some(child));
        let local_url = format!("http://127.0.0.1:{lp}");

        // 等 SSH 通道就緒（最多 5 秒）
        let mut last_err = String::new();
        for _ in 0..10 {
            if let Some(c) = guard.0.as_mut() {
                if let Ok(Some(st)) = c.try_wait() {
                    last_err = format!("SSH 埠轉發中斷（exit {:?}）", st.code());
                    break;
                }
            }
            match probe_comfy_stats(&local_url, token.as_deref(), true).await {
                Ok(v) => return ok(v),
                Err(e) => {
                    last_err = e;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        }
        let gpu_hint = if gpu_line.is_empty() {
            String::new()
        } else {
            format!("（顯卡：{gpu_line}）")
        };
        return Err(bad(format!(
            "SSH 已連上{gpu_hint}，但遠端埠 {} 沒偵測到 ComfyUI：請確認遠端已啟動 ComfyUI、或改填正確的遠端埠（{}）",
            cfg.remote_port, last_err
        )));
    }

    let url = b["url"].as_str().unwrap_or("").trim().trim_end_matches('/').to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(bad("網址要 http:// 或 https:// 開頭"));
    }
    let v = probe_comfy_stats(&url, token.as_deref(), false).await.map_err(bad)?;
    ok(v)
}

/// POST /api/nodes/{id}/reconnect：重建單一 SSH 節點的本機埠轉發通道
pub async fn reconnect(State(app): State<Shared>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let (state, error) = app.pool.reconnect(&id).map_err(bad)?;
    ok(json!({"ok": true, "id": id, "tunnel_state": state, "tunnel_error": error}))
}

/// GET /api/nodes/{id}/models：動態查詢指定節點的模型與 LoRA 清單（P2）
pub async fn node_models(State(app): State<Shared>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let c = app
        .pool
        .get(&id)
        .ok_or_else(|| not_found("找不到這個工作節點（可能尚未啟用或已刪除）"))?;
    let cfg = app.pool.cfg();
    let (name, is_remote) = if id == nodes::MAIN {
        ("主節點".to_string(), false)
    } else if let Some(n) = cfg.get(&id) {
        (n.name.clone(), n.kind == "remote")
    } else {
        (id.clone(), false)
    };
    let live = c.live();
    if !live.online {
        return Err(bad(format!("「{name}」目前離線，讀不到它的模型清單")));
    }
    let models = api_gen::query_node_models(&app, &c, true, is_remote).await?;
    ok(json!({
        "ok": true,
        "id": id,
        "name": name,
        "remote": is_remote,
        "online": true,
        "models": models
    }))
}
