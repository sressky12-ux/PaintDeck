//! AI 改寫提示詞的 API（對照舊版 server.py 的 /api/pe/*；實際工作在 crate::pe::Service）。
use super::{internal, ok, ApiResult, Body, Shared};
use crate::py::str_of;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

/// SSE 串流：status／reasoning／content／zh_delta／result／error／cancelled 事件
pub async fn rewrite(State(app): State<Shared>, Body(mut body): Body) -> Response {
    if !body.is_object() { return sse_error("改寫請求格式有誤"); }
    let route = app.brains.route("rewrite");
    let selected = body["effort"].as_str().unwrap_or_else(|| match body["think"].as_bool() {
        Some(true) => "low", Some(false) => "off", None => &route.effort,
    });
    let level = crate::brains::effort_level("rewrite", selected, crate::brains::rewrite_complex(&body));
    body["effort"] = json!(level);
    body["zh_effort"] = json!(app.brains.level("translate"));
    // API 頁的總機：對照表「AI 改寫」那列（照頁面＝本機，跟以前一樣）。body.brain 可以直接指定 api／api:<id>／cloud
    let page = Some(crate::director::tx(&body["brain"])).filter(|x| !x.is_empty()).unwrap_or_else(|| "page".into());
    let via = match app.brains.resolve("rewrite", &page) {
        Ok((sel, preset, _)) => {
            let remote = match sel {
                crate::brains::Brain::Api { vision: Some(false), .. }
                    if matches!(body["task"].as_str(), Some("caption" | "caption_qwen"))
                        || body["images"].as_array().is_some_and(|a| a.iter().any(|v| crate::py::truthy(Some(v)))) =>
                {
                    return sse_error("API 頁這組連線標了看不到圖：寫說明要選看得到圖的模型（或改回本機）");
                }
                crate::brains::Brain::Api { remote, .. } => Some(remote),
                crate::brains::Brain::Cloud => match app.agent.cloud.endpoints() {
                    Some(e) => Some(e.remote()),
                    None => return sse_error("雲端還沒開好：先到「雲端」開機"),
                },
                crate::brains::Brain::Local(_) => None,
            };
            crate::pe::Via { remote, preset }
        }
        Err(e) => return sse_error(&e),
    };
    app.pe.rewrite_sse_with(body, via)
}

/// 還沒開始改寫就出錯（API 頁的連線沒設定好之類）：照樣用 SSE 的 error 事件回，網頁（pe.js、tagger.js）才會顯示這句話，不是只看到 HTTP 400
fn sse_error(msg: &str) -> Response {
    use axum::http::header;
    let body = format!("event: error\ndata: {}\n\n", json!({"message": msg}));
    ([(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")], body).into_response()
}

#[cfg(test)]
mod sse_tests {
    #[tokio::test]
    async fn sse_error_is_an_error_event() {
        let r = super::sse_error("外接 API 還沒設定");
        assert_eq!(r.status(), 200);
        assert!(r.headers()["content-type"].to_str().unwrap().starts_with("text/event-stream"));
        let b = axum::body::to_bytes(r.into_body(), 4096).await.unwrap();
        let t = String::from_utf8(b.to_vec()).unwrap();
        assert!(t.starts_with("event: error\ndata: ") && t.contains("外接 API 還沒設定"), "{t}");
    }
}

pub async fn cancel(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let rid = str_of(body.get("rid").unwrap_or(&Value::Null));
    ok(json!({"ok": app.pe.cancel(&rid)}))
}

pub async fn compute(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let vision = body["vision"] == true;
    if body["action"] == "target" {
        let mut target = app.pe.compute_target(vision).map_err(super::bad)?;
        let settings = crate::settings::load(&app.paths.settings);
        let key = target["key"].as_str().unwrap_or_default().to_string();
        target["cfg"] = settings.get("agent_profiles").and_then(|v|v.get(&key)).or_else(||settings.get("agent_compute")).cloned().unwrap_or(Value::Null);
        target["mode"] = json!(settings.get("pe_mode"));
        return ok(target);
    }
    if body["action"] != "test" { return Err(super::bad("不支援的測試指令")); }
    let cfg = crate::settings::AgentCompute::parse(&body["cfg"]).ok_or_else(||super::bad("效能參數有誤"))?;
    let profile = body["key"].as_str().unwrap_or_default().to_owned();
    let rid = body["rid"].as_str().filter(|r|r.starts_with("compute-") && r.len()<90).ok_or_else(||super::bad("缺少測試編號"))?.to_owned();
    // 前端中斷請求時仍須等後端收尾、釋放 busy 與模型。
    let task = tokio::spawn(async move { app.pe.compute_bench(&rid,vision,&profile,cfg).await });
    ok(task.await.map_err(internal)?.map_err(super::bad)?)
}

pub async fn status(State(app): State<Shared>) -> ApiResult {
    ok(app.pe.status())
}

/// 姿勢大彙整的選單（id、中文名、類別、人數、有沒有姿勢參考圖、中文說明）
pub async fn poses(State(app): State<Shared>) -> ApiResult {
    ok(json!({"poses": app.pe.poses.menu(), "control_dir": super::POSE_INPUT}))
}

/// 可以自訂的系統提示詞（目前內容、預設內容、有沒有改過）
pub async fn prompts(State(app): State<Shared>) -> ApiResult {
    ok(json!({"prompts": app.pe.prompts_list().map_err(super::bad)?}))
}

/// 儲存自訂系統提示詞：{"id": ..., "text": ...}；text 空白＝還原預設
pub async fn prompt_save(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let id = str_of(body.get("id").unwrap_or(&Value::Null));
    let text = body.get("text").and_then(Value::as_str).unwrap_or("");
    ok(app.pe.prompt_save(&id, text).map_err(super::bad)?)
}

pub async fn stop(State(app): State<Shared>) -> ApiResult {
    let stopped = app.pe.stop("網頁按了關閉").await.map_err(internal)?;
    ok(json!({"stopped": stopped}))
}

/// 舊版會在初次開站時刪除模型並改寫節點。沿用完成標記，回退到舊版也不應再做這件事。
const RETIRE_MARK: &str = "llm_switch_2610.done";

fn upgrade_notice(core: &crate::pe::Core, data: &std::path::Path) -> Option<&'static str> {
    let mark = data.join(RETIRE_MARK);
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&mark) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return None,
        Err(e) => eprintln!("無法寫入舊版相容標記 {}：{e}", mark.display()),
    }
    // 只讀這一站的目錄；不搜尋其他模型庫，也不停止任何服務。
    let legacy_node = std::fs::read_to_string(core.dir.join("pe_core.py"))
        .is_ok_and(|s| s.contains("pe_{kind}_heretic"));
    if !legacy_node && !core.legacy_models_here() {
        return None;
    }
    Some("偵測到舊版 AI 改寫元件，已保留原檔。需要新版時，請到「安裝與修復」選擇 AI 創作助手；更新節點請用「自訂安裝」的「維護繪圖環境」。")
}

pub fn check_legacy_upgrade(app: Shared) {
    let Some(core) = app.pe.core() else { return };
    if let Some(msg) = upgrade_notice(&core, &app.paths.data) {
        app.pe.set_retire(json!({"phase": "notice", "msg": msg}));
    }
}

/// 「下載讀圖檔」：生圖助手、導演台看圖要的 mmproj 不見了，從安裝清單查網址下載到語言模型資料夾。
/// {brain?: "9b"|"35b"} → {ok, have: true}（已經有了）或 {ok, id, name, size}（進度看 /api/models/downloads）
pub async fn mmproj(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let brain = body["brain"].as_str().filter(|b| matches!(*b, "9b" | "35b"));
    match app.pe.mmproj_download(brain).map_err(super::bad)? {
        None => ok(json!({"ok": true, "have": true})),
        Some((dest, url, size, sha)) => {
            let name = dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let id = super::api_models::download_to(url, dest, size, sha);
            ok(json!({"ok": true, "id": id, "name": name, "size": size}))
        }
    }
}

/// POST /api/pe/translate {texts: [...], rid?, brain?}：提示詞框「中英對照」裡對照表查不到的句子、片語一次翻完。
/// 腦袋照 API 頁對照表的「中英對照」那列（照頁面＝設定頁的通用模型，跟 AI 改寫同一顆）；指示在設定頁可以改（translate）。
/// 回 {"zh": [中文或 null, ...]}，跟 texts 一一對應；一次最多 40 段、4000 字（網頁會分批）。取消走 /api/pe/cancel {rid}
pub async fn translate(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let texts: Vec<String> = b["texts"]
        .as_array()
        .ok_or_else(|| super::bad("texts 要是字串陣列"))?
        .iter()
        .map(|t| t.as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    if texts.is_empty() || texts.iter().any(String::is_empty) {
        return Err(super::bad("沒有要翻的句子"));
    }
    let chars: usize = texts.iter().map(|t| t.chars().count()).sum();
    if texts.len() > 40 || chars > 4000 {
        return Err(super::bad("一次最多 40 段、4000 字，請分批送"));
    }
    let user = texts.iter().enumerate().map(|(i, t)| format!("{}. {t}", i + 1)).collect::<Vec<_>>().join("\n");
    let rid = match crate::director::tx(&b["rid"]) {
        r if !r.is_empty() => r,
        _ => format!("ptr-{:x}", super::api_director::random_seed()),
    };
    let max_tokens = (chars as i64 * 2 + 256).min(8192);
    let mut zh = vec![None; texts.len()];
    // 格式壞掉（一段都對不上編號）就再試一次
    for attempt in 0..2 {
        let page = Some(crate::director::tx(&b["brain"])).filter(|x| !x.is_empty()).unwrap_or_else(|| "page".into());
        let system = app.pe.agent_text("translate");
        let (reply, spent) = crate::pe::format_attempt(attempt, super::api_llm::chat(&app, "translate", &page, &rid, &system, &user, &[], max_tokens, if attempt == 0 { 0.2 } else { 0.5 })).await;
        let r = reply.map_err(super::bad)?;
        zh = numbered_lines(&r, texts.len());
        if zh.iter().any(Option::is_some) || spent {
            break;
        }
        eprintln!("中英對照：模型輸出對不上編號（第 {} 次）：{}", attempt + 1, r.chars().take(200).collect::<String>());
    }
    ok(json!({"zh": zh}))
}

/// 模型回的「1. 翻譯」一行一段 → 照編號放回第幾段；沒編號、編號超出、重複的丟掉。
/// 只有一段而且模型沒寫編號：整段就是翻譯
fn numbered_lines(raw: &str, n: usize) -> Vec<Option<String>> {
    static NUM: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^\s*(?:\*\*)?(\d{1,3})\s*(?:\*\*)?\s*[.、:：)）]\s*(.+?)\s*$").unwrap());
    let mut out: Vec<Option<String>> = vec![None; n];
    for line in raw.lines() {
        let Some(c) = NUM.captures(line) else { continue };
        let i: usize = c[1].parse().unwrap_or(0);
        let t = c[2].trim_matches(|ch: char| ch == '*' || ch.is_whitespace());
        if (1..=n).contains(&i) && out[i - 1].is_none() && !t.is_empty() {
            out[i - 1] = Some(t.to_string());
        }
    }
    if n == 1 && out[0].is_none() && !raw.trim().is_empty() {
        out[0] = Some(raw.trim().to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_lines_maps_by_number() {
        let raw = "1. 一位女性坐在長椅上\n\n**2.** 夕陽下的屋頂\n3、她在笑\n9. 多出來的\n2. 重複的不要";
        assert_eq!(
            numbered_lines(raw, 3),
            vec![Some("一位女性坐在長椅上".into()), Some("夕陽下的屋頂".into()), Some("她在笑".into())]
        );
        // 漏掉的留 None
        assert_eq!(numbered_lines("2) 第二段", 2), vec![None, Some("第二段".into())]);
        // 只有一段、沒寫編號
        assert_eq!(numbered_lines("  一隻貓 \n", 1), vec![Some("一隻貓".into())]);
        assert_eq!(numbered_lines("沒有編號", 2), vec![None, None]);
    }

    #[test]
    fn first_launch_preserves_models_custom_node_and_previous_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let models = root.join("models");
        let node = root.join("node");
        let data = root.join("data");
        for dir in [&models, &node, &data] {
            std::fs::create_dir(dir).unwrap();
        }
        let core = crate::pe::Core::with_dirs(&node, &node, &models);
        let files = [
            (models.join("pe_i2i_heretic-Q6_K.gguf"), "original"),
            (models.join("Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf"), "legacy"),
            (models.join("Qwen3.5-9B-The-Defiant-Fable-test.gguf"), "current"),
            (node.join("pe_core.py"), "custom pe_{kind}_heretic model"),
            (node.join("__init__.py"), "hand-edited"),
            (node.join("pe_core.py.old_pe"), "previous backup"),
        ];
        for (path, content) in &files {
            std::fs::write(path, content).unwrap();
        }
        assert!(core.legacy_models_here());
        assert!(upgrade_notice(&core, &data).unwrap().contains("保留原檔"));
        assert!(data.join(RETIRE_MARK).is_file());
        assert!(upgrade_notice(&core, &data).is_none());
        for (path, content) in files {
            assert_eq!(std::fs::read_to_string(path).unwrap(), content);
        }
    }

    #[test]
    fn fresh_launch_skips_other_libraries_and_old_markers() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let other = root.join("external");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("pe_t2i_heretic-6.gguf"), b"other library").unwrap();
        let core = crate::pe::Core::with_dirs(root, root, root);
        assert!(upgrade_notice(&core, root).is_none());
        std::fs::write(root.join(RETIRE_MARK), b"older install").unwrap();
        std::fs::write(root.join("pe_core.py"), b"pe_{kind}_heretic").unwrap();
        assert!(upgrade_notice(&core, root).is_none());
        assert_eq!(std::fs::read(root.join(RETIRE_MARK)).unwrap(), b"older install");
    }
}

pub async fn joycaption(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let core = app.pe.core().ok_or_else(|| super::bad("本機模型服務未就緒"))?;
    if b["check"] == true {
        return ok(json!({"model": core.model_files("joy", None).is_ok(), "server":core.bin.is_file()}));
    }
    let name = b["name"].as_str().ok_or_else(|| super::bad("請選一張圖片"))?;
    let rid = b["rid"].as_str().filter(|v| !v.is_empty()).ok_or_else(|| super::bad("缺少請求編號"))?;
    let prompt = b["prompt"].as_str().filter(|v| !v.trim().is_empty()).unwrap_or("Write a detailed descriptive caption for this image.");
    let caption = app.pe.joycaption(rid, name.to_owned(), prompt).await.map_err(super::bad)?;
    if caption.is_empty() { return Err(super::bad("沒有收到描述，請再試一次")); }
    ok(json!({"prompt":caption}))
}
