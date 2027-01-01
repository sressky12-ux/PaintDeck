//! Runpod v2. Do not echo raw provider bodies (the response may include env).
use super::{json, Duration, Value};
use reqwest::Method;

pub(super) const ROOT: &str = "https://api.runpod.io/v2";
pub(super) const GPU_PATH: &str = "/catalog/gpus?include=AVAILABILITY&product=POD&cloud=SECURE&count=1";
const LOST: &str = "無法確認建立結果，請先到 RunPod 控制台核對機器，避免重複租用。";

pub(super) fn boot_body(gpu: &str, disk: i64, key: String) -> Value {
    json!({
        "name":super::POD_NAME,"image":super::IMAGE,"gpu":{"id":gpu,"count":1},"cloud":"SECURE",
        "disk":disk,"ports":["22/tcp"],"startSsh":true,"env":{"PUBLIC_KEY":key},
    })
}
pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}
pub(super) fn confirmed(expected: &str, b: &Value) -> bool {
    valid_id(expected) && b["confirmed_removed"] == true && b["pod"].as_str() == Some(expected)
}

fn endpoints(method: &Method, path: &str) -> bool {
    match *method {
        Method::GET if path == "/pods" || path == GPU_PATH => true,
        Method::POST => path == "/pods",
        Method::GET | Method::DELETE => path.strip_prefix("/pods/").is_some_and(valid_id),
        _ => false,
    }
}
fn port(v: &Value) -> Option<u16> {
    u16::try_from(v.as_u64()?).ok().filter(|&p| p > 0)
}
fn direct(host: &Value, p: &Value) -> Option<(String, u16)> {
    let addr = host.as_str()?.parse::<std::net::IpAddr>().ok()?;
    Some((addr.to_string(), port(p)?))
}
pub(super) fn ssh(pod: &Value) -> Result<Option<(String, u16)>, String> {
    match pod["status"].as_str() {
        Some("STARTING" | "PROVISIONING") => return Ok(None),
        Some("RUNNING") => {}
        Some("ERROR" | "EXITED" | "TERMINATED") => return Err("RunPod 機器已停止或啟動失敗，請確認機器狀態。".into()),
        _ => return Err("RunPod 未回傳可辨識的機器狀態。".into()),
    }
    // The proxy does not carry port forwarding. Only use a direct TCP mapping.
    let endpoint = &pod["ssh"]["direct"];
    let found = direct(&endpoint["host"], &endpoint["port"]).or_else(|| {
        pod["runtime"]["ports"]
            .as_array()?
            .iter()
            .filter(|p| p["private"] == 22 && p["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("tcp")))
            .find_map(|p| direct(&p["ip"], &p["public"]))
    });
    Ok(found)
}
fn response(method: &Method, path: &str, status: u16, raw: &[u8]) -> Result<Value, String> {
    let parsed: Value = serde_json::from_slice(raw).unwrap_or_default();
    if !(200..300).contains(&status) {
        // 404 can also mean this credential cannot see the pod. Do not erase its id.
        let why = match status {
            400 => "卡片或地區無可用容量，或參數不符合租用條件",
            401 => "請檢查 RunPod 金鑰",
            402 => "帳戶餘額不足",
            403 => "金鑰權限不足，請檢查是否允許存取這項資源",
            404 => "找不到機器或帳號無權存取。請至控制台核對是否仍在計費",
            409 => "資源衝突或超過帳戶上限",
            413 => "部署內容超過 100 KB，請縮減開機參數",
            422 => "部署欄位與 RunPod 的 API 規格不符",
            429 => "請求過於頻繁，請稍後再試",
            _ if method == Method::POST => LOST,
            _ => "連線異常，請至 RunPod 控制台核對狀態",
        };
        return Err(format!("RunPod 回應 {status}：{why}"));
    }
    let good = match *method {
        Method::POST => status == 201 && parsed["id"].as_str().is_some_and(valid_id),
        Method::DELETE => status == 204,
        Method::GET if path == "/pods" => parsed["pods"].is_array(),
        Method::GET if path == GPU_PATH => parsed["gpus"].is_array(),
        Method::GET => path.strip_prefix("/pods/") == parsed["id"].as_str() && parsed["status"].is_string(),
        _ => false,
    };
    if !good {
        return Err(if method == Method::POST {
            LOST.to_owned()
        } else {
            format!("RunPod 回傳非預期的結果（{status}），請在控制台確認。")
        });
    }
    Ok(parsed)
}

pub(super) async fn request(
    http: &reqwest::Client,
    base: &str,
    key: &str,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> Result<Value, String> {
    if !endpoints(&method, path) || (method == Method::POST) != body.is_some() {
        return Err("RunPod 機器編號或操作錯誤，未送出。".into());
    }
    let mut req = http
        .request(method.clone(), format!("{base}{path}"))
        .bearer_auth(key)
        .timeout(Duration::from_secs(45));
    if let Some(json) = body {
        let payload = serde_json::to_vec(json).map_err(|_| "RunPod 建立參數無效")?;
        if payload.len() > 102400 {
            return Err("建立機器的設定超出 100 KB，未送出。".into());
        }
        // One idempotency key per confirmed creation. A lost reply must not create two pods.
        req = req
            .header("Idempotency-Key", format!("paintdeck-{:032x}", rand::random::<u128>()))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(payload);
    }
    for i in 0..=1 {
        let sent = req.try_clone().ok_or("無法組成 RunPod 請求")?.send().await;
        let reply = match sent {
            Ok(r) => r,
            Err(_) if method == Method::POST && i == 0 => continue,
            Err(e) => {
                return Err(if method == Method::POST {
                    LOST.into()
                } else {
                    format!("連不到 RunPod：{}", crate::net::explain(&e, base))
                })
            }
        };
        let code = reply.status().as_u16();
        let raw = reply.bytes().await.unwrap_or_default();
        if method == Method::POST && i == 0 && (code >= 500 || (code == 201 && raw.is_empty())) {
            tokio::time::sleep(Duration::from_millis(400)).await;
            continue;
        }
        return response(&method, path, code, &raw);
    }
    Err(LOST.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn runpod_states_and_price_catalog() {
        use crate::server::api_cloud::{gpu_choices, parse_catalog};
        let live = parse_catalog(&json!({"gpus":[
            {"id":"NVIDIA A40","name":"A40","memory":48,"secure":true,"price":{"secure":1.01},"availability":"MEDIUM"},
            {"id":"NVIDIA RTX A6000","name":"A6000","memory":48,"secure":true,"price":{"secure":0.9},"availability":"NONE"},
            {"id":"NVIDIA misc","memory":80,"secure":false,"price":{"community":0.1}}
        ]}));
        assert_eq!(live.len(), 2);
        let choices = gpu_choices(&live);
        assert_eq!(choices[0].ids[0], "NVIDIA A40");
        assert_eq!(choices[0].stock.as_deref(), Some("Medium"));
        assert_eq!(choices[0].price_hi, 1.01);
        for status in ["STARTING", "PROVISIONING"] {
            assert_eq!(ssh(&json!({"status":status})).unwrap(), None);
        }
        for status in ["ERROR", "EXITED", "TERMINATED", "NOPE"] {
            assert!(ssh(&json!({"status":status})).is_err());
        }
        let mut pod = json!({"status":"RUNNING","runtime":{"ports":[
            {"type":"http","private":22,"ip":"192.0.2.1","public":1200},
            {"type":"tcp","private":22,"ip":"192.0.2.9","public":92000},
            {"type":"tcp","private":22,"ip":"192.0.2.2","public":2202}]}});
        assert_eq!(ssh(&pod).unwrap(), Some(("192.0.2.2".into(), 2202)));
        pod["ssh"] = json!({"direct":{"port":2203,"host":"192.0.2.3"}});
        assert_eq!(ssh(&pod).unwrap(), Some(("192.0.2.3".into(), 2203)));
    }
    #[test]
    fn runpod_only_retires_confirmed_deletion() {
        let input = json!({"pod":"p1","confirmed_removed":true});
        assert!(confirmed("p1", &input));
        assert!(!confirmed("p2", &input));
        assert!(!confirmed("p1", &json!({"pod":"p1"})));
        assert!(!confirmed("../p", &json!({"pod":"../p","confirmed_removed":true})));
        assert!(response(&Method::DELETE, "/pods/p1", 204, b"").is_ok());
        for code in [200, 202, 302, 401, 404, 409, 429, 500] {
            let err = response(&Method::DELETE, "/pods/p1", code, br#"{"detail":"private-env"}"#).unwrap_err();
            assert!(!err.contains("private-env"));
        }
        assert!(response(&Method::GET, "/pods", 200, br#"{"pods":[],"pagination":{}}"#).is_ok());
        assert!(response(&Method::GET, "/pods/p1", 200, br#"{"id":"p2","status":"RUNNING"}"#).is_err());
        assert!(response(&Method::POST, "/pods", 202, br#"{"id":"q1"}"#).is_err());
        assert!(response(&Method::POST, "/pods", 201, br#"{"env":{"TRAIN_TOKEN":"sensitive"}}"#)
            .unwrap_err()
            .contains("控制台"));
        for path in ["/pods/", "/pods/p?purge=true", "/pods/../x", "/pods/a/b", "/pods/#", "/pods/%20"] {
            assert!(!endpoints(&Method::DELETE, path));
        }
    }
    #[tokio::test]
    async fn runpod_v2_local_contract() {
        use axum::{
            http::{HeaderMap, StatusCode},
            routing::post,
            Json, Router,
        };
        use std::sync::{Arc, Mutex};
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let app = Router::new().route(
            "/v2/pods",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let rows = log.clone();
                async move {
                    assert_eq!(headers["authorization"], "Bearer LOCAL-ONLY");
                    let mut r = rows.lock().unwrap();
                    r.push((headers["idempotency-key"].to_str().unwrap().to_owned(), body));
                    if r.len() == 1 {
                        (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})))
                    } else {
                        (StatusCode::CREATED, Json(json!({"id":"p123","status":"PROVISIONING","cost":0.7})))
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v2", listener.local_addr().unwrap());
        let task = tokio::spawn(async { axum::serve(listener, app).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let body = boot_body("NVIDIA A40", 90, "test-only".into());
        let pod = request(&http, &base, "LOCAL-ONLY", Method::POST, "/pods", Some(&body))
            .await
            .unwrap();
        task.abort();
        assert_eq!(pod["id"], "p123");
        let rows = seen.lock().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].0.is_empty());
        assert_eq!(rows[0], rows[1]);
        assert_eq!(rows[0].1["gpu"], json!({"id":"NVIDIA A40","count":1}));
        assert_eq!(body["ports"], json!(["22/tcp"]));
        assert_eq!(body["startSsh"], true);
        assert_eq!(body["disk"], 90);
        assert!(body["queue"].is_null());
        assert!(body["image"].is_string());
        assert!(body["gpuTypeIds"].is_null());
    }
}
