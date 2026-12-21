//! AI 改寫純函式：請求組裝、SSE 解析與微調補丁。

use super::*;

// ================================================================ 純函式：請求組裝
/// 圖片 → OpenAI 格式的 image_url（data URL）
pub fn image_part(png: &[u8]) -> Value {
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    json!({"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{b64}")}})
}

/// AI 改寫要載入哪一種模型。2026-10-30 官方 PE 整個拿掉（使用者：「直接砍掉，砍死，再也不見，半強迫的使用Qwen 通用的9B模型」），
/// 只剩通用模型：看圖寫說明、改圖、有參考圖＝通用讀圖模型（adult_vision），其他＝通用模型（adult）。缺檔就照實報錯、教人去下載，不再退回 PE
pub fn rewrite_kind(task: &str, captioning: bool, has_images: bool) -> &'static str {
    if captioning || task == "i2i" || has_images {
        "adult_vision"
    } else {
        "adult"
    }
}

/// 舊版留下的 kind 名稱（server_state.json、舊呼叫端的 t2i／i2i＝以前的官方 PE）一律換成通用模型
pub(super) fn general_kind(kind: &str) -> &str {
    match kind {
        "t2i" => "adult",
        "i2i" => "adult_vision",
        k => k,
    }
}

/// 官方 PE 改寫模型（pe_t2i_heretic*、pe_i2i_heretic*，含看圖檔、下載到一半的檔）：升級後真刪除
pub(super) fn is_official_pe(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with("pe_t2i_heretic") || n.starts_with("pe_i2i_heretic")
}

/// 程式以前發的 9B（Huihui abliterated，模型＋看圖檔）：換上 Defiant Fable 之後真刪除
pub(super) fn is_old_huihui(name: &str) -> bool {
    name.to_lowercase().starts_with("huihui-qwen3.5-9b-abliterated")
}

/// 現在預設的 9B（Qwen3.5 Defiant Fable）
pub(super) fn is_fable(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("qwen3.5") && n.contains("defiant-fable") && !n.contains("mmproj")
}

/// 升級換模型要做的事（Core::retire_plan）
#[derive(Debug, Default)]
pub struct RetirePlan {
    /// 要真刪除的官方 PE
    pub pe: Vec<PathBuf>,
    /// 已經有 Defiant Fable 9B 才刪的舊 Huihui 9B
    pub old: Vec<PathBuf>,
    /// 已經有 Defiant Fable 9B
    pub has_fable: bool,
    /// 用過 AI 改寫（有 PE 或任何通用模型）
    pub had_llm: bool,
}

/// 明確指定畫面文字時逐字保留；一般用引號強調衣服／風格不算文字內容。
pub fn missing_visible_text(prompt: &str, request: &str) -> Vec<String> {
    static TEXT: LazyLock<Regex> = LazyLock::new(|| re(r#"(?i)(?:寫(?:著|上|成)?|标[题语]|標[題語]|字樣|字样|副標|副标|招牌|下面|上面|下方|上方|第一行|第二行|reads?|says?|text|caption)\s*[:：]?\s*[「『“\"]([^」』”\"\n]+)[」』”\"]"#));
    let mut missing = Vec::new();
    for c in TEXT.captures_iter(request) {
        let text = c[1].trim();
        if !text.is_empty() && !prompt.contains(text) && !missing.iter().any(|s| s == text) {
            missing.push(text.to_string());
        }
    }
    missing
}

/// 官方模型卡（Qwen/Qwen-Image-2.1-PE-T2I／I2I）的 max_new_tokens：文生圖 16256、改圖 24000（實際會被 -c 的長度擋住）
pub fn official_max_tokens(kind: &str) -> i64 {
    if kind == "i2i" {
        24000
    } else {
        16256
    }
}

/// 取樣參數照官方模型卡的範例：temperature 1、top_k 20、top_p 0.95，不加重複懲罰
/// （舊版 pe_core.py 照 ComfyUI 範本加了 repeat_penalty 1.05；2026-10-09 使用者決定新版對齊官方）。
/// max_tokens 沒給（或 0）就跟舊版一樣：思考 6144、不思考 2048
pub fn payload(
    messages: &Value,
    temperature: f64,
    seed: i64,
    think: bool,
    max_tokens: Option<i64>,
    stream: bool,
) -> Value {
    let max_tokens = max_tokens
        .filter(|n| *n != 0)
        .unwrap_or(if think { 6144 } else { 2048 });
    json!({
        "messages": messages, "stream": stream,
        "temperature": temperature, "top_k": 20, "top_p": 0.95, "min_p": 0.0, "repeat_penalty": 1.0,
        "seed": seed.rem_euclid(1 << 31), "max_tokens": max_tokens,
        "chat_template_kwargs": {"enable_thinking": think},
        "timings_per_token": false,
    })
}

/// 生圖、漫畫試畫及導演共用。保留模型的取樣參數，不對特定字詞加權。
pub(super) fn agent_payload(model: &str, messages: &Value, temperature: f64, seed: i64, max_tokens: i64, think: Option<i64>) -> Value {
    let body = payload(messages, temperature, seed, think.is_some(), Some(max_tokens), true);
    tune_for(model, with_think_budget(body, think))
}

/// AI 改寫開「思考」時的思考預算。沒給的話，官方 max_tokens 16256 幾乎等於整個 -c 16384，模型可以一路想到上下文用完
/// （2026-10-28 有人回報「用 PE 直接雷霆大思考幾萬字」）。同一天實測 9B 三題（雨中撐傘、乳交、後入）：不限 4333～7702 token，
/// 2048／1024／512 每次都想到上限才停，畫出來跟不限、不思考品質一樣（錯都出在 tag，不在想多久）；
/// 在系統提示詞或使用者訊息叫它「想短一點」9B、35B 都不理。取 1024（約 20 秒）
pub const PE_THINK_BUDGET: i64 = 1024;

/// 模型鬼打牆：最後 LOOP_TAIL 個位元組在前面已經整段出現過兩次以上（2026-10-28 用擂台 356 份真實輸出校準：
/// 只抓到 9B 把整份提示詞重抄到 max_tokens、gemma 一直重貼同一個 JSON 這兩份，正常的長輸出沒有誤判）
pub(super) const LOOP_TAIL: usize = 200;

pub fn looping(text: &str) -> bool {
    if text.len() < LOOP_TAIL * 3 {
        return false;
    }
    let mut cut = text.len() - LOOP_TAIL;
    while !text.is_char_boundary(cut) {
        cut += 1;
    }
    text[..cut].matches(&text[cut..]).nth(1).is_some()
}

/// 思考預算：llama-server 每次請求的 thinking_budget_tokens（2026-10-27 用 build 11505 實測：64 會截斷、0＝不想、
/// 不給就想到 max_tokens 用完都可能沒答案）。budget：None＝不想（body 本來就關掉 enable_thinking）、-1＝不限
pub fn with_think_budget(mut body: Value, budget: Option<i64>) -> Value {
    if let Some(n) = budget.filter(|n| *n >= 0) {
        body["thinking_budget_tokens"] = json!(n);
    }
    body
}

/// SSE 一行的種類
#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    Reasoning(String),
    Content(String),
    Refusal(String),
    FinishReason(String),
    Timings(Value),
    Done,
}

/// 解析一行 SSE（"data: {...}"）；不是資料或沒有內容回傳 None
pub fn sse_delta(line: &str) -> Option<Delta> {
    let data = strip(line.strip_prefix("data:")?);
    if data == "[DONE]" {
        return Some(Delta::Done);
    }
    let j: Value = serde_json::from_str(data).ok()?;
    let j = j.as_object()?;
    // (j.get("choices") or [{}])[0]
    let ch = match j.get("choices") {
        Some(Value::Array(a)) if !a.is_empty() => a[0].clone(),
        Some(c) if truthy(Some(c)) => return None, // 不是清單：Python 這裡會出錯，當成沒內容
        _ => json!({}),
    };
    let d = ch.get("delta").filter(|d| truthy(Some(d)));
    if truthy(j.get("timings")) && d.is_none() {
        return Some(Delta::Timings(j["timings"].clone()));
    }
    let text = |k: &str| {
        d.and_then(|d| d.get(k))
            .filter(|v| truthy(Some(v)))
            .map(str_of)
    };
    if let Some(t) = text("reasoning_content") {
        return Some(Delta::Reasoning(t));
    }
    if let Some(t) = text("refusal") {
        return Some(Delta::Refusal(t));
    }
    if let Some(t) = text("content") {
        return Some(Delta::Content(t));
    }
    if let Some(fr) = ch.get("finish_reason").and_then(Value::as_str).filter(|s| *s == "content_filter") {
        return Some(Delta::FinishReason(fr.to_string()));
    }
    if truthy(j.get("timings")) {
        return Some(Delta::Timings(j["timings"].clone()));
    }
    None
}

// ================================================================ 純函式：微調（切句、套補丁）
// 微調不讓模型整段重寫（實測 PE 會順手改掉沒提到的句子、又漏改該改的），改成：程式把提示詞切成編號段落，
// 模型只回「第幾段換成什麼、刪哪段、在哪段後面加什麼」，沒點到的段落原封不動。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegKind {
    Tags,
    Prose,
}

impl SegKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SegKind::Tags => "tags",
            SegKind::Prose => "prose",
        }
    }
}

pub type Seg = (String, SegKind);

pub(super) fn ends_sentence(s: &str) -> bool {
    s.ends_with(['.', '!', '?'])
}

/// 看起來是 tag 串：小寫開頭、至少兩個逗號、不是句號結尾
pub fn is_tags(s: &str) -> bool {
    let s = strip(s);
    match s.chars().next() {
        Some(c) => !c.is_uppercase() && s.matches(',').count() >= 2 && !ends_sentence(s),
        None => false,
    }
}

/// Python 的 _SENT.split()：在「句尾標點 + 空白 + 大寫／引號／括號開頭」的空白處切開。
/// 文字已經是單一空格分隔（squash 過），所以空白一定是一個空格；Rust 的 regex 沒有前後看，手寫。
pub(super) fn split_sentences(t: &str) -> Vec<&str> {
    let cs: Vec<(usize, char)> = t.char_indices().collect();
    let mut out = vec![];
    let mut start = 0;
    for i in 1..cs.len().saturating_sub(1) {
        let (pos, c) = cs[i];
        if c == ' '
            && matches!(cs[i - 1].1, '.' | '!' | '?' | '。')
            && matches!(cs[i + 1].1, 'A'..='Z' | '"' | '“' | '<' | '(' | '（')
        {
            out.push(&t[start..pos]);
            start = pos + 1;
        }
    }
    out.push(&t[start..]);
    out
}

/// → [(段落文字, tags|prose)]。Anima 格式（tag 串＋英文句子）的 tag 串算一段，其餘一句一段。
pub fn split_segments(text: &str) -> Vec<Seg> {
    let full = squash(text);
    let mut t: &str = &full;
    let mut out = vec![];
    if t.chars().next().is_some_and(|c| !c.is_uppercase()) {
        // tag 串和後面的英文句子之間可能是逗號，也可能是句點（"…, atmospheric depth. A single…"）
        // 對照 re.search(r"[,.]\s+(?=[A-Z])", t)：空白只會是一個空格
        let b = t.as_bytes();
        let m = (0..b.len().saturating_sub(2)).find(|&i| {
            matches!(b[i], b',' | b'.') && b[i + 1] == b' ' && b[i + 2].is_ascii_uppercase()
        });
        let head = m.map(|i| &t[..i]).unwrap_or(t);
        if is_tags(&format!("{head},")) {
            let end = if m.is_some_and(|i| b[i] == b'.') {
                "."
            } else {
                ""
            };
            out.push((
                format!("{}{end}", strip(head).trim_end_matches(',')),
                SegKind::Tags,
            ));
            t = m.map(|i| &t[i + 2..]).unwrap_or("");
        }
    }
    for s in split_sentences(t) {
        let s = strip(s);
        if !s.is_empty() {
            out.push((s.to_string(), SegKind::Prose));
        }
    }
    out
}

pub fn join_segments(segs: &[Seg]) -> String {
    let mut out = String::new();
    for (i, (s, _)) in segs.iter().enumerate() {
        if i > 0 {
            let (p, pk) = &segs[i - 1];
            out.push_str(if *pk == SegKind::Tags && !ends_sentence(p) {
                ", "
            } else {
                " "
            });
        }
        out.push_str(s);
    }
    out
}

/// 把模型回的補丁套到上一版。回傳 (新提示詞, 改了幾段)；補丁格式不對回傳 None
pub fn apply_patch(prev: &str, obj: &Map<String, Value>) -> Option<(String, i64)> {
    let segs = split_segments(prev);
    let empty_map = Value::Object(Map::new());
    let empty_list = Value::Array(vec![]);
    let rep = py::or(obj.get("replace"), Some(&empty_map))
        .unwrap_or(&empty_map)
        .as_object()?;
    let dele = py::or(obj.get("delete"), Some(&empty_list))
        .unwrap_or(&empty_list)
        .as_array()?;
    let ins = py::or(obj.get("insert"), Some(&empty_list))
        .unwrap_or(&empty_list)
        .as_array()?;
    // {int(x) for x in dele if str(x).isdigit()}
    let deleted: Vec<i64> = dele
        .iter()
        .map(str_of)
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .filter_map(|s| s.parse().ok())
        .collect();
    let inserts_after = |after: usize| -> Vec<String> {
        ins.iter()
            .filter_map(Value::as_object)
            .filter(|it| str_of(it.get("after").unwrap_or(&Value::Null)) == after.to_string())
            .filter_map(|it| {
                let t = str_of(py::or(it.get("text"), None).unwrap_or(&json!("")));
                let t = strip(&t).to_string();
                (!t.is_empty()).then_some(t)
            })
            .collect()
    };
    let kind_of = |t: &str| {
        if is_tags(t) {
            SegKind::Tags
        } else {
            SegKind::Prose
        }
    };
    let mut n = 0;
    let mut new: Vec<Seg> = vec![];
    for (i, (s, kind)) in segs.iter().enumerate().map(|(i, x)| (i + 1, x)) {
        for t in inserts_after(i - 1) {
            new.push((t.clone(), kind_of(&t)));
            n += 1;
        }
        if deleted.contains(&(i as i64)) {
            n += 1;
            continue;
        }
        let mut s = s.clone();
        if let Some(Value::String(r)) = rep.get(&i.to_string()) {
            let r = strip(r);
            if !r.is_empty() && r != s {
                s = if *kind == SegKind::Tags {
                    r.trim_end_matches(',').to_string()
                } else {
                    r.to_string()
                };
                n += 1;
            }
        }
        new.push((s, *kind));
    }
    for t in inserts_after(segs.len()) {
        new.push((t.clone(), kind_of(&t)));
        n += 1;
    }
    Some((join_segments(&new), n))
}

static RATIO_SENT: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)[^.]*\b(?:aspect ratio|\d{3,4}\s*[x×]\s*\d{3,4}|\d+\s*:\s*\d+\s+(?:ratio|format|frame|aspect))\b[^.]*\.\s*",
    )
});

/// 官方規則：比例、解析度不寫進提示詞（模型偶爾會補一句 The aspect ratio is 2:3.）
pub fn strip_ratio(p: &str) -> String {
    let s = squash(&RATIO_SENT.replace_all(p, ""));
    if s.is_empty() {
        p.to_string()
    } else {
        s
    }
}
