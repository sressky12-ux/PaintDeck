//! AI 改寫純函式：輸出解析、外接 API 組裝與縮圖。

use super::*;
use super::proc::file_name;

// ================================================================ 純函式：解析輸出
pub(super) static THINK: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)<think>.*?</think>"));
pub(super) static CAPTION_META: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:let me|double-check|constraints?|forbidden|instructions? say|my (?:sentence|caption|draft)|sentence \d|draft:|one sentence caption|wait,|check:)",
    )
});
pub(super) static CAPTION_HEAD: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:caption|description)\s*:\s*"));
pub(super) static FENCE: LazyLock<Regex> = LazyLock::new(|| re(r"^```(?:json)?\s*|\s*```$"));
pub(super) static TRAIL_COMMA: LazyLock<Regex> = LazyLock::new(|| re(r",\s*}"));
pub(super) static TRUNCATED: LazyLock<Regex> = LazyLock::new(|| re(r#"(?s)"rewritten_prompt"\s*:\s*"(.*)"#));
pub(super) static KEY_STR: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?s)"rewritten_prompt"\s*:\s*"((?:[^"\\]|\\.)*)""#));
pub(super) static WH: LazyLock<Regex> = LazyLock::new(|| re(r#""wh_ratio"\s*:\s*"([^"]*)""#));
pub(super) static RATIO_OK: LazyLock<Regex> = LazyLock::new(|| re(r"^\d+(\.\d+)?\s*:\s*\d+(\.\d+)?$"));
pub(super) static RATIO_OK_TIGHT: LazyLock<Regex> = LazyLock::new(|| re(r"^\d+(\.\d+)?:\d+(\.\d+)?$"));
pub(super) static NOCT_LEAD: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:The image is|This is|A|An)\s+(?:a|an)?\s*(?:[\w-]+\s+){0,4}?(?:illustration|photograph|image|scene|portrait|picture|artwork)\s+of\s+",
    )
});

/// 通用模型的回覆：去掉 <think> 和 ``` 圍欄
pub fn clean_reply(raw: &str) -> String {
    // 結構化回覆的字串要保留原文；純文字沿用只移除成對 <think> 的規則。
    let text = if raw.contains('{') { crate::director::strip_think(raw) } else { THINK.replace_all(raw, "") };
    FENCE.replace_all(strip(&text), "").trim().to_string()
}

/// 寫說明時附上反推視窗的 tag：WD tagger 對裸露、性器官、體位很準，讀圖模型自己看常常漏掉或看錯
/// （2026-10-15 實測 48 張成人圖，35B 配新版 caption.txt 寫到 61%，附 tag 後見 HANDOFF）
pub fn caption_hint(tags: &[String]) -> String {
    let tags: Vec<String> = tags
        .iter()
        .map(|t| t.replace("\\(", "(").replace("\\)", ")").trim().to_string())
        .filter(|t| !t.is_empty())
        .take(80)
        .collect();
    if tags.is_empty() {
        return String::new();
    }
    format!(
        "An automatic tagger found these tags in the image. They are usually right about nudity, body parts and sex acts but can be wrong: check each against the image, describe every one you can confirm, and trust the image when they disagree.\nTags: {}",
        tags.join(", ")
    )
}

/// 雲端腦袋：OpenAI 相容的網址（不含 /v1）、金鑰（自己架的走 SSH 通道，沒有）、模型名稱
/// api＝外接 API（DeepSeek、GLM…）：只送標準欄位、走系統代理
#[derive(Clone)]
pub struct Remote {
    pub base: String,
    pub key: Option<String>,
    pub model: String,
    pub api: bool,
    pub provider: String,
}

/// AI 改寫這一次走哪裡（API 頁的總機選的）：remote＝外接 API 或雲端（None＝本機），preset＝指令預設。
/// 掛在改寫的背景工作上（task-local），chat() 和 ensure() 看到就改道，改寫、成人體位、中文對照三條路都吃得到
#[derive(Clone, Default)]
pub struct Via {
    pub remote: Option<Remote>,
    pub preset: Option<crate::brains::Preset>,
}

impl Via {
    pub fn is_default(&self) -> bool {
        self.remote.is_none() && self.preset.is_none()
    }
    /// 快取鍵要多加的欄位：走本機又沒套預設時一個都不加（鍵跟以前一樣、照舊跟 Python 版共用快取）
    pub fn cache_parts(&self) -> Vec<(&'static str, Value)> {
        let mut v = vec![];
        if let Some(r) = &self.remote {
            v.push(("brain", json!(format!("{}|{}", r.base, r.model))));
        }
        if let Some(p) = &self.preset {
            v.push(("preset", json!(sha256_hex(serde_json::to_string(p).unwrap_or_default().as_bytes()))));
        }
        v
    }
}

tokio::task_local! {
    pub(super) static VIA: std::sync::Arc<Via>;
    static RETRY_SPENT: std::cell::Cell<bool>;
}

/// 每次格式解析和 API 共用一次重送。並行的翻譯／改寫各有自己的額度。
pub(crate) async fn format_attempt<T>(attempt: i64, call: impl std::future::Future<Output = T>) -> (T, bool) {
    RETRY_SPENT.scope(std::cell::Cell::new(attempt > 0), async { (call.await, RETRY_SPENT.with(std::cell::Cell::get)) }).await
}

pub(super) fn claim_refusal_retry() -> bool {
    RETRY_SPENT.try_with(|spent| !spent.replace(true)).unwrap_or(true)
}

pub(super) fn take_rewrite_flag(body: &mut Value) -> bool {
    body.as_object_mut().and_then(|m| m.remove(crate::brains::REWRITE_FLAG)) == Some(Value::Bool(true))
}

/// 逐次退掉不相容的欄位；使用者自填的 extra_body 要保留。
pub(super) fn api_400_fallback(body: &mut Value, added_safety: &mut bool) -> bool {
    let Some(obj) = body.as_object_mut() else { return false };
    if obj.remove("thinking").is_some() { return true; }
    if obj.remove("thinking_budget_tokens").is_some() { return true; }
    if obj.remove("chat_template_kwargs").is_some() { return true; }
    if obj.remove("reasoning_effort").is_some() { return true; }
    if !std::mem::take(added_safety) { return false; }
    let Some(extra) = obj.get_mut("extra_body").and_then(Value::as_object_mut) else { return false };
    let Some(google) = extra.get_mut("google").and_then(Value::as_object_mut) else { return false };
    google.remove("safety_settings");
    if google.is_empty() { extra.remove("google"); }
    if extra.is_empty() { obj.remove("extra_body"); }
    true
}

/// 容量不足只調整回答預算。使用者要求、工具結果和附圖逐字保留。
pub(super) fn context_overflow(err: &str) -> bool {
    let e = err.to_lowercase();
    err.starts_with("llama-server 回應 4") && (e.contains("context") || e.contains("too many tokens")
        || e.contains("max_tokens") || e.contains("max_completion_tokens"))
}

pub(super) fn fit_context(body: &mut Value, err: &str) -> bool {
    if !context_overflow(err) {
        return false;
    }
    let e = err.to_lowercase();
    static CTX_N: LazyLock<Regex> = LazyLock::new(|| re(r"(?:maximum context length is|context length of|n_ctx\D{0,4})\s*(\d+)"));
    static IN_N: LazyLock<Regex> = LazyLock::new(|| re(r"(\d+) in the messages|has (\d+) input tokens|(\d+) input tokens|n_prompt_tokens\D{0,4}(\d+)"));
    let num = |r: &Regex| r.captures(&e).and_then(|c| c.iter().skip(1).flatten().next()).and_then(|m| m.as_str().parse::<i64>().ok());
    let max = body["max_tokens"].as_i64().unwrap_or(0);
    let prompt_only = e.contains("exceed_context_size");
    if !prompt_only && max > 1024 {
        let fit = match (num(&CTX_N), num(&IN_N)) {
            (Some(ctx), Some(input)) => ctx - input - 64,
            _ => max / 2,
        };
        if fit >= 1024 && fit < max {
            body["max_tokens"] = json!(fit);
            return true;
        }
    }
    false
}

pub(super) fn via() -> Option<std::sync::Arc<Via>> {
    VIA.try_with(|v| v.clone()).ok()
}

/// 外接模型的快取用 Via 裡的連線和模型名稱區分，本機才需要查模型檔。
pub(super) fn rewrite_model_name(core: &Core, kind: &str) -> Result<String, PeError> {
    if via().is_some_and(|v| v.remote.is_some()) {
        Ok(String::new())
    } else {
        Ok(file_name(&core.model_files(kind, None)?.0))
    }
}

/// 網址 → chat completions 的完整路徑。GLM 的版本號不是 /v1（.../api/paas/v4），有寫版本號就照它的，沒寫才補 /v1
pub fn chat_url(base: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        return base.to_string();
    }
    // 網址路徑裡任何一段像版本號（v1、v4、v1beta）就照它的；Gemini 是 /v1beta/openai，版本號不在最後
    let path = base.split_once("://").map_or(base, |(_, r)| r).split_once('/').map_or("", |(_, p)| p);
    let is_ver = |seg: &str| {
        let d: String = seg.strip_prefix('v').unwrap_or("").chars().take_while(char::is_ascii_digit).collect();
        !d.is_empty() && seg[1 + d.len()..].chars().all(|c| c.is_ascii_lowercase())
    };
    let versioned = path.split('/').any(is_ver);
    if versioned {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

/// 外接 API 的請求：只放各家都認得的欄位（seed、top_k、min_p、logit_bias 是 llama.cpp 的；GLM 的 temperature 上限 1）。
/// max_tokens 留寬一點：GLM 5.3 一定會先想，想的字也算在裡面
pub fn api_body(model: &str, messages: &Value, temperature: f64, max_tokens: i64, think: bool) -> Value {
    json!({
        "model": model, "messages": messages, "stream": true,
        "temperature": temperature.clamp(0.0, 1.0), "top_p": 0.95, "max_tokens": max_tokens.max(8192),
        "thinking": {"type": if think { "enabled" } else { "disabled" }},
    })
}

pub(super) fn effort_word(budget: Option<i64>) -> &'static str {
    match budget { None | Some(0) => "off", Some(1..=1024) => "low", _ => "high" }
}

// Strata 的 Qwen4 讀 reasoning_effort。本機自動連線也可能由 llama.cpp 接手。
pub(super) fn api_effort(remote: &Remote, body: &mut Value, budget: Option<i64>) {
    let local_qwen = remote.model.to_ascii_lowercase().contains("qwen4")
        && crate::localsvc::strata_base(&remote.base);
    if remote.provider == "strata" || local_qwen {
        let level = effort_word(budget);
        body.as_object_mut().unwrap().remove("thinking");
        body["reasoning_effort"] = json!(level);
        if local_qwen {
            body["chat_template_kwargs"] = json!({"enable_thinking":level != "off","reasoning_effort":level});
            if let Some(n) = budget { body["thinking_budget_tokens"] = json!(n); }
        }
    }
}

pub(super) fn request_budget(body: &Value) -> Option<i64> {
    match body["effort"].as_str() {
        Some(level) => crate::agent::think_budget(level),
        None if truthy(body.get("think")) => Some(PE_THINK_BUDGET),
        _ => None,
    }
}

pub(super) fn budget_payload(msgs: &Value, temperature: f64, seed: i64, tokens: i64, budget: Option<i64>) -> Value {
    with_think_budget(payload(msgs, temperature, seed, budget.is_some(), Some(tokens + budget.unwrap_or(0)), true), budget)
}

/// 生圖助手／認識 LoRA 鎖定單次請求的本機模型計畫：避免判斷 blind／NO_35B 與實際啟動 llama-server 之間重讀設定造成競態
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalAgentPlan {
    pub kind: String,
    pub model: PathBuf,
    pub mmproj: Option<PathBuf>,
    pub custom: bool,
    pub blind: bool,
}

impl LocalAgentPlan {
    pub fn model_name(&self) -> String {
        file_name(&self.model)
    }
}

/// 助手要的 llama-server 種類：vision＝true 用 adult_vision（看圖），false 用 adult（純文字，不檢查 mmproj）
pub fn agent_kind_for(brain: &str, vision: bool) -> String {
    let base = if vision { "adult_vision" } else { "adult" };
    format!("{base}@{}", if brain == "35b" { "35b" } else { "9b" })
}

/// 助手要的 llama-server 種類（預設看圖版 adult_vision@9b／35b）
pub fn agent_kind(brain: &str) -> String {
    agent_kind_for(brain, true)
}

/// 圖檔 → OpenAI 格式的 image_url（JPEG data URL，長邊縮到 side）。給助手看結果用：JPEG 比 PNG 小很多，走雲端通道也快
pub fn image_url_jpeg(path: &Path, side: u32) -> Result<Value, String> {
    let im = image::open(path)
        .map_err(|e| format!("讀不到圖 {}：{e}", file_name(path)))?
        .to_rgb8();
    let (w, h) = (im.width(), im.height());
    let s = side as f64 / w.max(h) as f64;
    let im = if s < 1.0 {
        image::imageops::resize(&im, ((w as f64 * s) as u32).max(28), ((h as f64 * s) as u32).max(28), image::imageops::FilterType::Lanczos3)
    } else {
        im
    };
    let mut out = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
        .encode_image(&im)
        .map_err(|e| format!("圖片轉 JPEG 失敗：{e}"))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(out.into_inner());
    Ok(json!({"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{b64}")}}))
}

/// 微調用的新想法：原本的想法（或上一版提示詞）＋調整指令。模型看得懂任何語言，會自己整合；衝突時以調整為準
pub fn merge_request(source: &str, instruction: &str) -> String {
    format!("{}\n\n調整：{}", strip(source), strip(instruction))
}

/// 解析出來的改寫結果
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    pub prompt: String,
    pub wh_ratio: String,
    pub ratio_follow: String,
    /// JSON 有小問題、已自動修補
    pub repaired: bool,
    /// 微調：改了幾段
    pub changed: Option<i64>,
}

impl Parsed {
    pub(super) fn plain(prompt: String, repaired: bool) -> Parsed {
        Parsed {
            prompt,
            wh_ratio: String::new(),
            ratio_follow: String::new(),
            repaired,
            changed: None,
        }
    }

    /// 跟 Python 回傳的 dict 一樣的 JSON（比對用）
    pub fn to_value(&self) -> Value {
        let mut v = json!({"prompt": self.prompt, "wh_ratio": self.wh_ratio, "ratio_follow": self.ratio_follow, "repaired": self.repaired});
        if let Some(n) = self.changed {
            v["changed"] = json!(n);
        }
        v
    }
}

/// t.find("{")、t.rfind("}") 之間的 JSON 物件
pub(super) fn braces(t: &str) -> (Option<usize>, Option<usize>) {
    (t.find('{'), t.rfind('}'))
}

/// 從模型輸出拿出提示詞與比例；完全救不回來回傳 None。
/// 中文摘要（zh）是純文字，直接回傳；微調（refine）的輸出是補丁，套到 prev 上，另外回傳改了幾段
pub fn parse_output(text: &str, task: &str, prev: &str) -> Option<Parsed> {
    let no_think = THINK.replace_all(text, "");
    let mut t = strip(&no_think).to_string();
    if let Some((_, after)) = t.split_once("</think>") {
        t = strip(after).to_string();
    }
    if task == "zh" {
        return (!t.is_empty()).then(|| Parsed::plain(t, false));
    }
    if task == "caption" {
        // 純文字；偶爾會加「Caption:」或整段包在引號裡
        let c = CAPTION_HEAD.replace(&t, "");
        let c = strip(strip(&c).trim_matches(['"', '“', '”']));
        // PE 模型偶爾把自己的檢查過程（Let me double-check… / Sentence 1…）一起寫出來：當成失敗，讓呼叫端換種子重寫
        if c.chars().count() <= 20 || CAPTION_META.is_match(c) {
            return None;
        }
        return Some(Parsed::plain(squash(c), false));
    }
    let t = FENCE.replace_all(strip(&t), "").to_string();
    let obj_of = |s: &str| {
        serde_json::from_str::<Value>(s)
            .ok()
            .and_then(|v| v.as_object().cloned())
    };
    if task == "refine" {
        let obj = match braces(&t) {
            (Some(a), Some(b)) if b > a => obj_of(&t[a..=b]),
            _ => None,
        };
        if let Some(obj) = obj.filter(|o| !truthy(o.get("rewritten_prompt"))) {
            let (p, n) = apply_patch(prev, &obj)?;
            let ratio =
                str_of(py::or(obj.get("wh_ratio"), None).unwrap_or(&json!(""))).replace(' ', "");
            let ok = RATIO_OK_TIGHT.is_match(&ratio);
            return Some(Parsed {
                prompt: strip_ratio(&p),
                wh_ratio: if ok { ratio } else { String::new() },
                ratio_follow: String::new(),
                repaired: false,
                changed: Some(n),
            });
        }
    }
    let mut repaired = false;
    let mut obj: Option<Map<String, Value>> = None;
    match braces(&t) {
        (Some(a), Some(b)) if b > a => {
            let chunk = &t[a..=b];
            obj = obj_of(chunk);
            if obj.is_none() {
                // 常見壞法：字串裡有真的換行、結尾多逗號、單引號
                let fix = TRAIL_COMMA
                    .replace_all(&chunk.replace(['\r', '\n'], " "), "}")
                    .to_string();
                obj = obj_of(&fix);
                repaired = obj.is_some();
            }
        }
        (Some(a), _) => {
            // 被截斷：只有開頭沒有結尾
            if let Some(m) = TRUNCATED.captures(&t[a..]) {
                let p = m[1].trim_end_matches(['"', '}', ' ', '\n']);
                obj = Some(Map::from_iter([("rewritten_prompt".to_string(), json!(p))]));
                repaired = true;
            }
        }
        _ => {}
    }
    if obj.is_none() {
        if let Some(m) = KEY_STR.captures(&t) {
            let raw = &m[1];
            let p = serde_json::from_str::<String>(&format!("\"{raw}\""))
                .unwrap_or_else(|_| raw.to_string());
            let mut o = Map::from_iter([("rewritten_prompt".to_string(), json!(p))]);
            if let Some(r) = WH.captures(&t) {
                o.insert("wh_ratio".into(), json!(&r[1]));
            }
            obj = Some(o);
            repaired = true;
        }
    }
    let Some(obj) = obj else {
        // 沒有 JSON 但看起來是一整段描述（例如用了純文字版系統提示詞）：當成結果，標記為修補
        if t.chars().count() > 80 && !t.contains('{') {
            return Some(Parsed::plain(squash(&t), true));
        }
        return None;
    };
    let p = match py::or(py::or(obj.get("rewritten_prompt"), obj.get("prompt")), None) {
        Some(Value::String(p)) if !strip(p).is_empty() => p.clone(),
        _ => return None,
    };
    // 通用模型偶爾包兩層：rewritten_prompt 裡又是一整個 {"rewritten_prompt": ...}（2026-10-11 實測）
    let p = match strip(&p).starts_with('{').then(|| obj_of(strip(&p))).flatten() {
        Some(inner) => match inner.get("rewritten_prompt") {
            Some(Value::String(q)) if !strip(q).is_empty() => q.clone(),
            _ => p,
        },
        None => p,
    };
    let ratio = str_of(py::or(obj.get("wh_ratio"), None).unwrap_or(&json!("")));
    let ratio = strip(&ratio);
    let ratio = if !ratio.is_empty() && !RATIO_OK.is_match(ratio) {
        ""
    } else {
        ratio
    };
    Some(Parsed {
        prompt: strip_ratio(&squash(&p)),
        wh_ratio: ratio.replace(' ', ""),
        ratio_follow: str_of(py::or(obj.get("ratio_follow"), None).unwrap_or(&json!(""))),
        repaired,
        changed: None,
    })
}

/// Noct Q Anime：提示詞一定要以 An anime illustration of 開頭（沒寫 anime 會畫成照片）
/// 從模型輸出裡挖出第一個 JSON 物件（去掉思考段落和 ``` 圍欄）
pub fn json_obj(text: &str) -> Option<Map<String, Value>> {
    let t = THINK.replace_all(text, "");
    let (a, b) = (t.find('{')?, t.rfind('}')?);
    if b <= a {
        return None;
    }
    let s = TRAIL_COMMA.replace_all(&t[a..=b], "}");
    serde_json::from_str::<Value>(&s).ok()?.as_object().cloned()
}

/// Anima 提示詞的「tag 段」到第一個英文句子為止（tag 全小寫、字數少）
pub(crate) fn anima_split(p: &str) -> (Vec<String>, String) {
    let parts = comma_parts(p, &[',']);
    let mut tags = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let t = part.trim();
        let head = t.split('(').next().unwrap_or(t);
        let sentence = head.split_whitespace().count() >= 6
            || t.chars().next().is_some_and(|c| c.is_uppercase());
        if sentence {
            return (tags, parts[i..].join(",").trim().to_string());
        }
        if !t.is_empty() {
            tags.push(t.to_string());
        }
    }
    (tags, String::new())
}

pub(crate) fn comma_parts<'a>(p: &'a str, separators: &[char]) -> Vec<&'a str> {
    // 括號裡的逗號不切（"heterochromia (if applicable, or …)" 要當成同一個 tag）
    let mut parts: Vec<&str> = Vec::new();
    let (mut depth, mut start) = (0i32, 0);
    for (i, c) in p.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            _ if depth == 0 && separators.contains(&c) => {
                parts.push(&p[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&p[start..]);
    parts
}

/// 圖的實際長寬比換成最接近的官方比例（讀圖模型看到的是縮過的圖，自己報的比例常常不對）
pub fn image_ratio(png: &[u8]) -> Option<String> {
    const RATIOS: [(u32, u32); 10] = [
        (1, 1), (3, 2), (2, 3), (4, 3), (3, 4), (16, 9), (9, 16), (2, 1), (1, 2), (21, 9),
    ];
    let im = image::load_from_memory(png).ok()?;
    let r = (im.width() as f64 / im.height().max(1) as f64).ln();
    RATIOS
        .iter()
        .min_by(|a, b| {
            let d = |&(w, h): &(u32, u32)| ((w as f64 / h as f64).ln() - r).abs();
            d(a).total_cmp(&d(b))
        })
        .map(|(w, h)| format!("{w}:{h}"))
}

/// Anima 改寫有沒有寫英文句子（模型偶爾只給 tag）
pub fn anima_has_sentences(p: &str) -> bool {
    !anima_split(p).1.is_empty()
}

/// 改寫模型寫 Anima tag 偶爾自相矛盾（2026-10-11 實測：2girls 配 solo、nipples 卻標 sensitive、
/// cowboy shot 跟 full body 並存、on back 跟 on stomach 並存），提示詞擋不完，這裡照 Danbooru 慣例收尾
pub fn fix_anima_tags(p: &str) -> String {
    const RATINGS: [&str; 4] = ["safe", "sensitive", "nsfw", "explicit"];
    const EXPLICIT: [&str; 12] = [
        "sex", "vaginal", "anal", "penis", "pussy", "vagina", "penetration", "fellatio",
        "oral", "paizuri", "cum", "handjob",
    ];
    const NSFW: [&str; 6] = ["nipples", "nude", "completely nude", "naked", "topless", "bottomless"];
    const FRAMING: [&str; 5] = ["close-up", "portrait", "upper body", "cowboy shot", "full body"];
    const ANGLE: [&str; 5] = ["from front", "from side", "from behind", "from above", "from below"];
    const LYING: [&str; 2] = ["on back", "on stomach"];
    let (tags, rest) = anima_split(p);
    let has = |set: &[&str]| tags.iter().any(|t| set.contains(&t.to_lowercase().as_str()));
    let need = if has(&EXPLICIT) {
        3
    } else if has(&NSFW) {
        2
    } else {
        0
    };
    let group = tags.iter().any(|t| {
        let t = t.to_lowercase();
        ["2girls", "3girls", "4girls", "multiple girls", "2boys", "multiple boys"]
                .contains(&t.as_str())
    }) || (has(&["1girl"]) && has(&["1boy"]));
    let several_girls = has(&["2girls", "3girls", "4girls", "multiple girls"]);
    let mut seen: Vec<String> = Vec::new();
    let (mut framing, mut angle, mut lying, mut rated) = (false, false, false, false);
    let mut out: Vec<String> = Vec::new();
    for t in &tags {
        // 品質 tag 固定 score_7（模型偶爾自己改成 score_8）
        let t = &if t.starts_with("score_") {
            "score_7".to_string()
        } else {
            t.clone()
        };
        let k = t.to_lowercase();
        if seen.contains(&k) {
            continue;
        }
        // Danbooru tag 是英文；模型偶爾把使用者的中文詞原樣塞進來（"跪姿"）
        if !k.is_ascii() && !k.chars().any(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        // 括號裡寫成一句話的是模型的自言自語（"heterochromia (if applicable, or distinct eye colors)"），
        // 角色名的作品標註（"ganyu (genshin impact)"）只有一兩個字，保留
        if let Some((_, inner)) = k.split_once('(') {
            if inner.split_whitespace().count() >= 3 {
                continue;
            }
        }
        seen.push(k.clone());
        if (k == "solo" && group) || (k == "1girl" && several_girls) {
            continue;
        }
        if let Some(r) = RATINGS.iter().position(|r| *r == k) {
            if rated {
                continue;
            }
            rated = true;
            out.push(RATINGS[r.max(need)].to_string());
            continue;
        }
        // 鏡頭、角度、躺姿各只留第一個
        let mut dup = false;
        for (set, flag) in [
            (&FRAMING[..], &mut framing),
            (&ANGLE[..], &mut angle),
            (&LYING[..], &mut lying),
        ] {
            if set.contains(&k.as_str()) {
                dup |= *flag;
                *flag = true;
            }
        }
        if !dup {
            out.push(t.clone());
        }
    }
    let mut s = out.join(", ");
    if !rest.is_empty() {
        if !s.is_empty() { s.push_str(", "); }
        s.push_str(&rest);
    }
    s
}

pub fn fix_noct_anime(p: &str) -> String {
    if p.to_lowercase()
        .starts_with(&NOCT_ANIME_HEAD.to_lowercase())
    {
        return p.to_string();
    }
    let rest = match NOCT_LEAD.find(p) {
        Some(m) => p[m.end()..].to_string(),
        None => {
            let mut cs = p.chars();
            match cs.next() {
                Some(c) => c.to_lowercase().chain(cs).collect(),
                None => String::new(),
            }
        }
    };
    format!("{NOCT_ANIME_HEAD} {rest}")
}

pub fn result_note(res: &Parsed) -> &'static str {
    if res.changed == Some(0) {
        return "模型這次沒有改動任何句子，可以換個說法再調整一次。";
    }
    if res.repaired {
        "輸出的 JSON 有小問題，已自動修補。"
    } else {
        ""
    }
}

/// 改寫類型＋生成頁的模型家族 → 要用哪份寫法的外掛 skill（agent::GUIDES 的名稱）；文生圖版不知道家族就不接
pub fn skill_guide(task: &str, family: &str) -> Option<&'static str> {
    match (task, family) {
        ("anima", _) => Some("anima"),
        ("t2i", "moss") => Some("moss"),
        ("t2i", "qwen21" | "krea2" | "mmimage") => Some("qwen"),
        ("i2i", _) => Some("qwen_edit"),
        _ => None,
    }
}

/// 在一則訊息後面接一段字（內容是字串，或附圖時的 [圖…, {"type":"text"}] 陣列）
pub(super) fn append_text(msg: &mut Value, t: &str) {
    match &mut msg["content"] {
        Value::String(u) => {
            u.push_str("\n\n");
            u.push_str(t);
        }
        Value::Array(parts) => match parts.iter().rposition(|p| p["type"] == "text") {
            Some(i) => {
                let old = parts[i]["text"].as_str().unwrap_or("").to_string();
                parts[i]["text"] = json!(format!("{old}\n\n{t}"));
            }
            None => parts.push(json!({"type": "text", "text": t})),
        },
        _ => {}
    }
}

pub(super) fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

/// json.dumps(..., sort_keys=True)：物件的鍵照字碼排序（巢狀的也是）
pub(super) fn sort_keys(v: &Value) -> Value {
    match v {
        Value::Object(o) => {
            let mut ks: Vec<&String> = o.keys().collect();
            ks.sort();
            Value::Object(
                ks.into_iter()
                    .map(|k| (k.clone(), sort_keys(&o[k])))
                    .collect(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(sort_keys).collect()),
        other => other.clone(),
    }
}
