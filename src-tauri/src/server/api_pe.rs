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

/// 升級換模型做完的記號（在 data 資料夾）：有這個檔就不再做
pub const RETIRE_MARK: &str = "llm_switch_2610.done";

/// 2026-10-30 使用者：「把PE版的改寫模型在下一個版本直接砍掉，砍死，再也不見……讓下一個更新的人，自動把舊模型真刪除」。
/// 升級後開站時做一次：
/// 1. 站找得到的官方 PE（LLM 資料夾＋外部模型資料夾）真刪除
/// 2. 已經有 Defiant Fable 9B 的人，程式以前發的 Huihui 9B 也真刪除
///
/// 2026-12-12 起 9B 退場、AI 改寫包換成 Qwen4 35B（約 33GB），這裡不再自動下載語言模型：PE 刪了又沒有別的通用模型，
/// 就叫使用者去「安裝與修復」或 API 頁。Defiant Fable 9B 由使用者在精靈裡自己按刪（setup.rs NINE_B_LEFTOVERS）。
///
/// 全部做完寫 data\llm_switch_2610.done。進度放在 AI 改寫狀態的 retire（/api/state 的 pe.retire），網頁在改寫框裡顯示
pub async fn retire_old_models(app: Shared) {
    let mark = app.paths.data.join(RETIRE_MARK);
    let Some(core) = app.pe.core() else { return };
    if mark.exists() {
        return;
    }
    // 用環境變數 ANIMA_ROOT 開的開發／測試站（正式程式不設，見 main.rs env_config）沒指定 ANIMA_PE_MODELS：
    // 找的多半是使用者真的語言模型資料夾（測試區 fakecomfy\models\LLM 是 junction 過去的），不自動刪檔
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if set("ANIMA_ROOT") && !set("ANIMA_PE_MODELS") {
        eprintln!("[換模型] 測試站（ANIMA_ROOT）沒設 ANIMA_PE_MODELS，不自動刪舊模型");
        return;
    }
    let gb = |b: u64| format!("{:.1} GB", b as f64 / (1u64 << 30) as f64);
    refresh_node(&core.dir, &app.paths.res);
    let plan = core.retire_plan();
    // 舊版留下的 llama-server 還載著 PE：先關掉，不然檔案刪不掉
    if matches!(core.read_state().get("kind").and_then(Value::as_str), Some("t2i" | "i2i")) {
        let _ = app.pe.stop("官方 PE 改寫模型要刪掉了").await;
    }
    let (freed, mut fails) = remove_all(&plan.pe);
    let gone = if plan.pe.is_empty() { String::new() } else { format!("以前的官方 PE 改寫模型已經不再支援，刪掉了（空出 {}）。", gb(freed)) };
    if plan.has_fable && !plan.old.is_empty() {
        let loaded = core.read_state().get("model").and_then(Value::as_str).map(str::to_string);
        let is_old = |m: &str| plan.old.iter().any(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(m)));
        if loaded.as_deref().is_some_and(is_old) {
            let _ = app.pe.stop("舊的 9B 要刪掉了").await;
        }
        fails.extend(remove_all(&plan.old).1);
    }
    if !fails.is_empty() {
        app.pe.set_retire(json!({"phase": "error", "msg": format!(
            "{gone}有幾個舊的改寫模型檔刪不掉（可能正被別的程式開著）：{}。下次開啟繪匣會再試。",
            fails.join("；")
        )}));
        return;
    }
    if let Err(e) = std::fs::write(&mark, b"") {
        eprintln!("寫入 {} 失敗：{e}", mark.display());
    }
    if !plan.pe.is_empty() {
        let msg = if core.model_files("adult", None).is_ok() {
            format!("{gone}AI 改寫照樣用你的通用模型。")
        } else {
            format!("{gone}AI 改寫要換通用模型：到「安裝與修復」勾「AI 改寫、生圖助手」（Qwen4 35B，約 33GB，要 32GB 記憶體），或在 API 頁接外部模型。")
        };
        app.pe.set_retire(json!({"phase": "done", "msg": msg}));
    }
}

/// ComfyUI 裡的「Anima Prompt Enhance」節點：安裝精靈遇到已經有的節點資料夾就跳過，舊安裝的 pe_core.py 還在找官方 PE，
/// PE 刪掉它就壞。認得出是舊版（還在找 pe_{kind}_heretic）才換成程式附帶的新版，舊檔留一份 <檔名>.old_pe
fn refresh_node(node: &std::path::Path, res: &std::path::Path) {
    let old = std::fs::read_to_string(node.join("pe_core.py")).unwrap_or_default();
    if !old.contains("pe_{kind}_heretic") {
        return;
    }
    let src = res.join("extras").join("anima_prompt_enhancer");
    for f in ["pe_core.py", "__init__.py"] {
        let (from, to) = (src.join(f), node.join(f));
        if !from.is_file() {
            continue;
        }
        if to.is_file() {
            let _ = std::fs::copy(&to, node.join(format!("{f}.old_pe")));
        }
        match std::fs::copy(&from, &to) {
            Ok(_) => eprintln!("[換模型] 節點換新 {}", to.display()),
            Err(e) => eprintln!("[換模型] 節點換新 {} 失敗：{e}", to.display()),
        }
    }
}

/// 真刪除這些檔（不進資源回收筒）：回傳（空出的位元組, 刪不掉的原因）
fn remove_all(files: &[std::path::PathBuf]) -> (u64, Vec<String>) {
    let (mut freed, mut fails) = (0, vec![]);
    for f in files {
        let size = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
        match std::fs::remove_file(f) {
            Ok(()) => {
                freed += size;
                eprintln!("[換模型] 刪掉 {}", f.display());
            }
            Err(e) => fails.push(format!("{}（{e}）", f.display())),
        }
    }
    (freed, fails)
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

    /// 舊安裝的 ComfyUI 節點（pe_core.py 還在找 pe_{kind}_heretic）升級時換成程式附帶的新版，舊檔留 .old_pe；
    /// 已經是新版、或使用者自己改成別的，不動
    #[test]
    fn refresh_node_replaces_only_the_old_pe_version() {
        let base = std::env::temp_dir().join(format!("anima_refresh_node_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let node = base.join("custom_nodes").join("anima_prompt_enhancer");
        let src = base.join("res").join("extras").join("anima_prompt_enhancer");
        std::fs::create_dir_all(&node).unwrap();
        std::fs::create_dir_all(&src).unwrap();
        let old = "p = f\"pe_{kind}_heretic-{q}.gguf\"\n";
        std::fs::write(node.join("pe_core.py"), old).unwrap();
        std::fs::write(node.join("__init__.py"), "# old init\n").unwrap();
        std::fs::write(src.join("pe_core.py"), "# general model\n").unwrap();
        std::fs::write(src.join("__init__.py"), "# new init\n").unwrap();
        let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap();
        refresh_node(&node, &base.join("res"));
        assert_eq!(read(&node.join("pe_core.py")), "# general model\n");
        assert_eq!(read(&node.join("__init__.py")), "# new init\n");
        assert_eq!(read(&node.join("pe_core.py.old_pe")), old);
        assert_eq!(read(&node.join("__init__.py.old_pe")), "# old init\n");
        // 新版、使用者改過的：不蓋
        std::fs::write(node.join("pe_core.py"), "# my own edit\n").unwrap();
        refresh_node(&node, &base.join("res"));
        assert_eq!(read(&node.join("pe_core.py")), "# my own edit\n");
        std::fs::remove_dir_all(base).unwrap();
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
