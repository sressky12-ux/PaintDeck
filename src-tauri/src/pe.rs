//! AI 改寫提示詞（llama-server 跑通用模型：Qwen3.5 Defiant Fable 9B／Qwen3.6 35B；官方 PE 2026-10-30 起拿掉）。
//!
//! 前半（Core 和純函式）對照 ComfyUI 自訂節點的 pe_core.py；後半（Service）對照舊站的 app\pe.py。
//! ComfyUI 的「Anima Prompt Enhance」節點繼續用 Python 的 pe_core.py，兩邊共存：
//!   - 同一個 port（127.0.0.1:8199），同一時間只會有一個 llama-server
//!   - 狀態寫在同一個 server_state.json（pid、哪個模型、GPU 層數、最後使用時間），誰啟動的都看得到、都能關
//!   - 啟動／關閉用同一個 server.lock 互斥：Python 用 msvcrt.locking 鎖第 0 個位元組，這裡用 LockFileEx 鎖同一個範圍
//!   - 同一個 cache.sqlite，cache_key 算法一樣，兩邊的快取互通（有圖的請求除外：縮圖後的 PNG 位元組跟 PIL 不同）
use crate::comfy::Comfy;
use crate::hub::Hub;
use crate::py::{self, dumps, now, squash, str_of, strip, truthy};
use crate::settings::{self, AgentCompute};
use base64::Engine;
use bytes::Bytes;
use futures_util::StreamExt;
use regex::Regex;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, OwnedMutexGuard};
use tokio_util::sync::CancellationToken;

pub const HOST: &str = "127.0.0.1";
pub const PORT: u16 = 8199;
pub const CTX: i64 = 16384;
/// 生圖助手（adult_vision@9b／35b）的上下文：工作說明＋LoRA 目錄＋工具就要 5～9K，再加每輪的圖和思考，16K 第二輪就滿。
/// Qwen3.5／3.6 是混合注意力（只有約四分之一層有 KV），32K 多出來的顯存只有幾百 MB；雲端助手也是 32768
pub const AGENT_CTX: i64 = 32768;
/// MoE 模型 GPU 模式放 CPU 的專家層數（-ncmoe）
pub const MOE_CPU_LAYERS: i64 = 30;
pub const CAPTION_ASK: &str = "Write the caption for this image.";
pub const NOCT_ANIME_HEAD: &str = "An anime illustration of";
/// 缺讀圖用 mmproj 時錯誤訊息裡的按鈕名字（網頁 ui\js\pe.js 認這幾個字附上按鈕）
pub const MMPROJ_BUTTON: &str = "下載讀圖檔";
/// 「下載讀圖檔」要抓的檔：（存到哪, 網址, 大小, sha256）
pub type MmprojGet = (PathBuf, String, u64, Option<String>);

/// 任務 → (系統提示詞檔, 用哪個模型)。改寫、微調、中文摘要都可以用目前已載入的模型，只有讀圖一定要 i2i
pub fn task_info(task: &str) -> Option<(&'static str, &'static str)> {
    Some(match task {
        "t2i" => ("t2i_official.txt", "t2i"), // 文生圖（Qwen-Image 官方 JSON 版，MOSS 用）
        "i2i" => ("i2i_official.txt", "i2i"), // 圖生圖、局部重繪、多圖參考（官方 JSON 版，要讀圖）
        "anima" => ("anima.txt", "t2i"),      // Anima 動漫：tag＋英文句子
        "refine" => ("refine.txt", "t2i"),    // 微調：上一版＋調整指令，只改提到的部分
        "zh" => ("zh_summary.txt", "t2i"),    // 英文結果 → 繁體中文摘要
        "caption" => ("caption.txt", "i2i"),  // 看圖寫英文說明（含畫風）
        "caption_qwen" => ("caption_qwen.txt", "i2i"), // 看圖寫 Qwen-Image 官方格式的長段落（JSON，MOSS 用）
        "adult" => ("", "adult"), // 成人（體位）：通用版去審查模型＋姿勢大彙整，系統提示詞在 poses.rs
        _ => return None,
    })
}

#[derive(Debug, Clone)]
pub struct PeError(pub String);
impl std::fmt::Display for PeError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for PeError {}

fn err<T>(msg: impl Into<String>) -> Result<T, PeError> {
    Err(PeError(msg.into()))
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("內建的正規表示式")
}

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
fn general_kind(kind: &str) -> &str {
    match kind {
        "t2i" => "adult",
        "i2i" => "adult_vision",
        k => k,
    }
}

/// 官方 PE 改寫模型（pe_t2i_heretic*、pe_i2i_heretic*，含看圖檔、下載到一半的檔）：升級後真刪除
fn is_official_pe(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with("pe_t2i_heretic") || n.starts_with("pe_i2i_heretic")
}

/// 程式以前發的 9B（Huihui abliterated，模型＋看圖檔）：換上 Defiant Fable 之後真刪除
fn is_old_huihui(name: &str) -> bool {
    name.to_lowercase().starts_with("huihui-qwen3.5-9b-abliterated")
}

/// 現在預設的 9B（Qwen3.5 Defiant Fable）
fn is_fable(name: &str) -> bool {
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
fn agent_payload(model: &str, messages: &Value, temperature: f64, seed: i64, max_tokens: i64, think: Option<i64>) -> Value {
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
const LOOP_TAIL: usize = 200;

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

fn ends_sentence(s: &str) -> bool {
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
fn split_sentences(t: &str) -> Vec<&str> {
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

// ================================================================ 純函式：解析輸出
static THINK: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)<think>.*?</think>"));
static CAPTION_META: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:let me|double-check|constraints?|forbidden|instructions? say|my (?:sentence|caption|draft)|sentence \d|draft:|one sentence caption|wait,|check:)",
    )
});
static CAPTION_HEAD: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:caption|description)\s*:\s*"));
static FENCE: LazyLock<Regex> = LazyLock::new(|| re(r"^```(?:json)?\s*|\s*```$"));
static TRAIL_COMMA: LazyLock<Regex> = LazyLock::new(|| re(r",\s*}"));
static TRUNCATED: LazyLock<Regex> = LazyLock::new(|| re(r#"(?s)"rewritten_prompt"\s*:\s*"(.*)"#));
static KEY_STR: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?s)"rewritten_prompt"\s*:\s*"((?:[^"\\]|\\.)*)""#));
static WH: LazyLock<Regex> = LazyLock::new(|| re(r#""wh_ratio"\s*:\s*"([^"]*)""#));
static RATIO_OK: LazyLock<Regex> = LazyLock::new(|| re(r"^\d+(\.\d+)?\s*:\s*\d+(\.\d+)?$"));
static RATIO_OK_TIGHT: LazyLock<Regex> = LazyLock::new(|| re(r"^\d+(\.\d+)?:\d+(\.\d+)?$"));
static NOCT_LEAD: LazyLock<Regex> = LazyLock::new(|| {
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
    static VIA: std::sync::Arc<Via>;
    static RETRY_SPENT: std::cell::Cell<bool>;
}

/// 每次格式解析和 API 共用一次重送。並行的翻譯／改寫各有自己的額度。
pub(crate) async fn format_attempt<T>(attempt: i64, call: impl std::future::Future<Output = T>) -> (T, bool) {
    RETRY_SPENT.scope(std::cell::Cell::new(attempt > 0), async { (call.await, RETRY_SPENT.with(std::cell::Cell::get)) }).await
}

fn claim_refusal_retry() -> bool {
    RETRY_SPENT.try_with(|spent| !spent.replace(true)).unwrap_or(true)
}

fn take_rewrite_flag(body: &mut Value) -> bool {
    body.as_object_mut().and_then(|m| m.remove(crate::brains::REWRITE_FLAG)) == Some(Value::Bool(true))
}

/// 逐次退掉不相容的欄位；使用者自填的 extra_body 要保留。
fn api_400_fallback(body: &mut Value, added_safety: &mut bool) -> bool {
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
fn context_overflow(err: &str) -> bool {
    let e = err.to_lowercase();
    err.starts_with("llama-server 回應 4") && (e.contains("context") || e.contains("too many tokens")
        || e.contains("max_tokens") || e.contains("max_completion_tokens"))
}

fn fit_context(body: &mut Value, err: &str) -> bool {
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

fn via() -> Option<std::sync::Arc<Via>> {
    VIA.try_with(|v| v.clone()).ok()
}

/// 外接模型的快取用 Via 裡的連線和模型名稱區分，本機才需要查模型檔。
fn rewrite_model_name(core: &Core, kind: &str) -> Result<String, PeError> {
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

fn effort_word(budget: Option<i64>) -> &'static str {
    match budget { None | Some(0) => "off", Some(1..=1024) => "low", _ => "high" }
}

// Strata 的 Qwen4 讀 reasoning_effort。本機自動連線也可能由 llama.cpp 接手。
fn api_effort(remote: &Remote, body: &mut Value, budget: Option<i64>) {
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

fn request_budget(body: &Value) -> Option<i64> {
    match body["effort"].as_str() {
        Some(level) => crate::agent::think_budget(level),
        None if truthy(body.get("think")) => Some(PE_THINK_BUDGET),
        _ => None,
    }
}

fn budget_payload(msgs: &Value, temperature: f64, seed: i64, tokens: i64, budget: Option<i64>) -> Value {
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
    fn plain(prompt: String, repaired: bool) -> Parsed {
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
fn braces(t: &str) -> (Option<usize>, Option<usize>) {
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
fn append_text(msg: &mut Value, t: &str) {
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

fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

/// json.dumps(..., sort_keys=True)：物件的鍵照字碼排序（巢狀的也是）
fn sort_keys(v: &Value) -> Value {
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

// ================================================================ Core：檔案位置、llama-server、快取（pe_core.py）
pub struct Core {
    pub dir: PathBuf,
    pub prompts: PathBuf,
    pub models: PathBuf,
    /// 正式服務逐檔搜尋所有 LLM 來源；with_dirs 的隔離測試只搜尋指定位置。
    model_dirs: Vec<PathBuf>,
    search_external: bool,
    pub bin: PathBuf,
    state: PathBuf,
    lock: PathBuf,
    log: PathBuf,
    cache: PathBuf,
    cache_lock: Mutex<()>,
    /// 使用者自訂的系統提示詞（data\pe_prompts\<編號>.txt）；有檔就用它，沒有就用節點 prompts 裡的預設
    pub overrides: Option<PathBuf>,
    /// 程式附帶的 prompts（resources\extras\anima_prompt_enhancer\prompts），節點裡缺檔時用
    pub bundled: Option<PathBuf>,
    /// 程式的 resources 資料夾：缺讀圖用的 mmproj 時，從安裝清單（models_full.json）查下載網址
    pub res: Option<PathBuf>,
    /// 通用模型（成人／體位用）選哪個：auto＝有 35B-A3B 就用它，35b，9b（設定頁的 pe_general）
    general: Mutex<String>,
}

/// llama-server 的狀態檔內容（沒在跑就是空的）
pub type State = Map<String, Value>;

impl Core {
    /// node_dir：ComfyUI\custom_nodes\anima_prompt_enhancer。
    /// 模型放在 ComfyUI\models\LLM（本機是 junction 到 D:\AI\ComfyUI_models\LLM）；可用環境變數 ANIMA_PE_MODELS 改位置
    pub fn new(node_dir: &Path) -> Core {
        let models = std::env::var_os("ANIMA_PE_MODELS")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| node_dir.join("..").join("..").join("models").join("LLM"));
        let mut core = Core::with_dirs(node_dir, &node_dir.join("prompts"), &models);
        core.search_external = std::env::var_os("ANIMA_PE_MODELS").filter(|v| !v.is_empty()).is_none();
        core
    }

    pub fn with_dirs(node_dir: &Path, prompts: &Path, models: &Path) -> Core {
        Core {
            dir: node_dir.to_path_buf(),
            prompts: prompts.to_path_buf(),
            models: models.to_path_buf(),
            model_dirs: vec![],
            search_external: false,
            bin: node_dir.join("bin").join(crate::paths::exe("llama-server")),
            state: node_dir.join("server_state.json"),
            lock: node_dir.join("server.lock"),
            log: node_dir.join("llama-server.log"),
            cache: node_dir.join("cache.sqlite"),
            cache_lock: Mutex::new(()),
            overrides: None,
            bundled: None,
            res: None,
            general: Mutex::new("auto".into()),
        }
    }

    pub fn url(&self) -> String {
        format!("http://{HOST}:{PORT}")
    }

    // ---------------------------------------------------------------- 模型檔
    fn model_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.models.clone()];
        roots.extend(self.model_dirs.iter().cloned());
        // 設定頁新加入的 LLM 路徑立即生效，不必重開程式。
        if self.search_external { roots.extend(crate::model_dirs::roots("LLM")); }
        roots.dedup();
        roots
    }

    /// 只列語言模型檔；不讀圖庫，不追子資料夾連結（避免循環）。
    fn model_candidates(&self) -> Vec<PathBuf> {
        self.llm_files(&|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("gguf")))
    }

    /// LLM 資料夾＋外部模型資料夾（往下 4 層）裡 keep 說要的檔
    fn llm_files(&self, keep: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
        fn collect(dir: &Path, depth: usize, keep: &dyn Fn(&Path) -> bool, out: &mut Vec<PathBuf>) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() && depth < 4 {
                    collect(&e.path(), depth + 1, keep, out);
                } else if e.path().is_file() && keep(&e.path()) {
                    out.push(e.path());
                }
            }
        }
        let mut out = vec![];
        for root in self.model_roots() { collect(&root, 0, keep, &mut out); }
        out
    }

    /// 外掛寫法挑段用的意思座標模型（檔名有 embedding 的 gguf，例如 Qwen3-Embedding-0.6B-Q8_0.gguf；embed.rs 用）
    pub fn embedding_model(&self) -> Option<PathBuf> {
        let mut v: Vec<PathBuf> = self.model_candidates().into_iter().filter(|p| is_embedding(&file_name(p))).collect();
        v.sort();
        v.into_iter().next()
    }

    /// (模型路徑, mmproj 路徑)；找不到就是錯誤
    /// _quant：以前挑官方 PE 的量化版本用，PE 拿掉之後沒作用了（留著免得動到每個呼叫端）
    pub fn model_files(
        &self,
        kind: &str,
        _quant: Option<&str>,
    ) -> Result<(PathBuf, Option<PathBuf>), PeError> {
        self.model_files_for(kind, None)
    }

    fn model_files_for(&self, kind: &str, requested: Option<&str>) -> Result<(PathBuf, Option<PathBuf>), PeError> {
        let dir = self.models.display();
        // 助手：adult_vision@9b／adult_vision@35b 指定腦袋
        let (kind, brain) = match kind.split_once('@') {
            Some((k, b)) => (k, Some(b)),
            None => (kind, None),
        };
        if kind == "joy" {
            let files = self.model_candidates();
            let get = |name: &str| files.iter().find(|p| file_name(p).eq_ignore_ascii_case(name))
                .cloned().ok_or_else(|| PeError(format!("缺少 {name}，請到「安裝與修復」補裝 JoyCaption Beta One")));
            return Ok((get("Llama-Joycaption-Beta-One-Hf-Llava-Q4_K_M.gguf")?,
                Some(get("llama-joycaption-beta-one-llava-mmproj-model-f16.gguf")?)));
        }
        let kind = general_kind(kind);
        if kind == "adult" || kind == "adult_vision" {
            // 通用版去審查模型：Qwen3.6-35B-A3B heretic 或 Qwen3.5-9B abliterated。
            // adult 只寫文字、不載 mmproj；adult_vision（導演台看角色圖）同一個模型加上它的 mmproj
            let (mmprojs, files) = self.general_files();
            let pref = requested.map(str::to_owned)
                .unwrap_or_else(|| self.general.lock().map(|g| g.clone()).unwrap_or_default());
            // 2026-10-29 使用者：「讓別人自己決定要用什麼模型」：設定頁可以直接指定 LLM 資料夾裡的某個檔。
            // 那個檔不見了（搬走、刪掉）就照自動挑，不讓改寫整個壞掉
            let chosen = (!matches!(pref.as_str(), "" | "auto" | "9b" | "35b"))
                .then(|| files.iter().find(|p| file_name(p).eq_ignore_ascii_case(&pref)).cloned())
                .flatten();
            let big = |p: &PathBuf| is_big_brain(&file_name(p));
            let moe = chosen.clone().filter(big).or_else(|| pick_big(&files));
            let q9 = chosen.clone().filter(|p| !big(p)).or_else(|| pick_small(&files));
            let found = match (brain, &chosen) {
                // 共用入口（H3／拍攝單／預演等）維持依 9b／35b 類別挑選，避免設定頁純文字自製檔誤殺其他功能；
                // 生圖助手與認識 LoRA 的自訂 GGUF 優先覆蓋＋blind 降級統一走 Core::resolve_local_agent
                (Some(b), _) => if b == "9b" { q9.or(moe) } else { moe.or(q9) },
                (None, Some(c)) => Some(c.clone()),
                (None, None) => if pref == "9b" { q9.or(moe) } else { moe.or(q9) },
            };
            let model = found.ok_or_else(|| {
                PeError(format!(
                    "找不到 AI 改寫用的通用模型（Qwen4-35B-A3B／Qwen3.6-35B-A3B 這類 35B 的 .gguf，放在 {dir} 或設定頁加的外部 LLM 資料夾）。到「安裝與修復」勾「AI 改寫、生圖助手」會下載 Qwen4 35B（約 33GB，要 32GB 記憶體）；記憶體不夠可以在 API 頁接外部模型"
                ))
            })?;
            if kind == "adult" {
                return Ok((model, None));
            }
            return match pair_mmproj(&model, &mmprojs, &self.model_roots()) {
                Some(m) => Ok((model, Some(m))),
                None => err(self.mmproj_missing_msg(&model, &mmproj_family(&model))),
            };
        }
        err(format!("不認得的模型種類：{kind}"))
    }

    /// 升級換模型要做的事：站找得到的（LLM 資料夾＋外部模型資料夾）官方 PE、舊 Huihui 9B，有沒有新 9B、有沒有用過改寫
    /// 要刪的連下載到一半的暫存檔（<檔名>.verify、.verify.part）一起算；有沒有新 9B 只看下載完的 .gguf
    pub fn retire_plan(&self) -> RetirePlan {
        let all = self.llm_files(&|p| is_official_pe(&file_name(p)) || is_old_huihui(&file_name(p)));
        let names = |f: fn(&str) -> bool| all.iter().filter(|p| f(&file_name(p))).cloned().collect::<Vec<_>>();
        let pe = names(is_official_pe);
        let had_llm = !pe.is_empty() || !self.general_files().1.is_empty();
        let has_fable = self.model_candidates().iter().any(|p| is_fable(&file_name(p)));
        RetirePlan { has_fable, old: names(is_old_huihui), pe, had_llm }
    }

    /// 缺讀圖用的 mmproj：講清楚去哪下載、放哪裡、檔名怎麼取。安裝清單裡有這個系列的（9B）就給網址，
    /// 網頁看到 MMPROJ_BUTTON 這幾個字會附上一鍵下載的按鈕（/api/pe/mmproj）
    fn mmproj_missing_msg(&self, model: &Path, fam: &str) -> String {
        // 模型資料夾是 custom_nodes\anima_prompt_enhancer\..\..\models\LLM 這種寫法：把 .. 消掉，給人看的路徑才看得懂
        let mut tidy = PathBuf::new();
        for c in self.models.components() {
            match c {
                std::path::Component::ParentDir if tidy.file_name().is_some() => {
                    tidy.pop();
                }
                std::path::Component::CurDir => {}
                c => tidy.push(c),
            }
        }
        let dir = tidy.display().to_string().replace('/', "\\");
        let m = file_name(model);
        match self.res.as_deref().and_then(|r| crate::setup::mmproj_source(r, fam)) {
            Some((name, size, url, _)) => format!(
                "找不到 {m} 讀圖用的 mmproj 檔（生圖助手、導演台要看圖就得有它）。按下面的「{MMPROJ_BUTTON}」會自動下載（約 {} MB）。\
                 也可以自己下載：{url} （大陸連不上就把網址裡的 huggingface.co 換成 hf-mirror.com），下載好放進 {dir} ，檔名保持「{name}」",
                size / 1_000_000
            ),
            None => format!(
                "找不到 {m} 讀圖用的 mmproj 檔（生圖助手、導演台要看圖就得有它）。請到下載這個模型的 Hugging Face 頁面，\
                 在同一個 repo 裡找檔名有 mmproj 的檔（通常叫 xxx.mmproj-f16.gguf），放進 {dir} ；檔名要同時有「mmproj」和「{fam}」"
            ),
        }
    }

    /// 「下載讀圖檔」要抓什麼：Ok(None)＝已經有了；Ok(Some(（存到哪, 網址, 大小, sha256）))；Err＝清單裡沒有來源或根本沒有模型
    pub fn mmproj_download(&self, brain: Option<&str>) -> Result<Option<MmprojGet>, PeError> {
        let kind = match brain {
            Some(b) => format!("adult_vision@{b}"),
            None => "adult_vision".into(),
        };
        let model = match self.model_files(&kind, None) {
            Ok(_) => return Ok(None),
            Err(_) => self.model_files(&kind.replace("adult_vision", "adult"), None)?.0,
        };
        // 安裝清單只有 Qwen 的看圖檔（3.5、3.6、4）；使用者自己指定的別家模型沒有來源，照 mmproj_missing_msg 教他去哪找
        let fam = mmproj_family(&model);
        match self.res.as_deref().filter(|_| fam.starts_with("qwen")).and_then(|r| crate::setup::mmproj_source(r, &fam)) {
            Some((name, size, url, sha)) => Ok(Some((model.parent().unwrap_or(&self.models).join(name), url, size, sha))),
            None => err(self.mmproj_missing_msg(&model, &fam)),
        }
    }

    /// (看圖檔, 能對話的通用模型)：LLM 資料夾裡的 gguf，扣掉挑段用的 embedding 和官方 PE（pe_*，已經不支援），照路徑排序
    fn general_files(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let (mmprojs, mut files): (Vec<PathBuf>, Vec<PathBuf>) = self
            .model_candidates()
            .into_iter()
            .filter(|p| !file_name(p).to_lowercase().contains("joycaption"))
            .partition(|p| file_name(p).to_lowercase().contains("mmproj"));
        files.retain(|p| {
            let n = file_name(p);
            !is_embedding(&n) && !n.to_lowercase().starts_with("pe_") && !is_aux_gguf(&n)
        });
        files.sort();
        (mmprojs, files)
    }

    /// 安裝精靈和執行端共用候選檔與視覺投影配對。分片要同目錄、同前綴，不能拼兩份殘包。
    pub(crate) fn installed_qwen(models: &Path, extra: Vec<PathBuf>, wanted: &[(&str, u64)]) -> Vec<String> {
        let mut core = Self::with_dirs(models, models, &models.join("LLM"));
        core.model_dirs = extra;
        let (projections, files) = core.general_files();
        let roots = core.model_roots();
        let mut found = Vec::new();
        let matches_size = |p: &Path, size| {
            use std::io::Read;
            let mut header = [0; 4];
            size >= 4 && std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == size)
                && std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut header)).is_ok()
                && &header == b"GGUF"
        };
        for model in files {
            let name = file_name(&model);
            let Some(family) = qwen_family(&name) else { continue };
            let mut group = Vec::new();
            let mut complete = true;
            for &(rel, size) in wanted {
                let want = rel.trim_start_matches("LLM/");
                if qwen_family(want).as_ref() != Some(&family) || want.to_lowercase().contains("mmproj") { continue; }
                let candidate = match split_part(want) {
                    Some(_) if split_part(&name).is_some() => model.with_file_name(want),
                    None if split_part(&name).is_none() => model.clone(),
                    _ => { complete = false; break; }
                };
                if !matches_size(&candidate, size) || (split_part(want).is_some_and(|(n,_)| n==1) && !name.eq_ignore_ascii_case(want)) {
                    complete = false;
                    break;
                }
                group.push(rel.to_owned());
            }
            if !complete || group.is_empty() { continue; }
            found.extend(group);
            if let Some(mm) = pair_mmproj(&model, &projections, &roots) {
                for &(rel, size) in wanted {
                    if rel.to_lowercase().contains("mmproj") && qwen_family(rel).as_ref() == Some(&family) && matches_size(&mm, size) {
                        found.push(rel.to_owned());
                    }
                }
            }
        }
        found
    }

    /// 設定頁「通用模型」選單可以指定的檔：名字、大小、配不配得到看圖檔、是不是 Qwen 系列（別家不保證寫得出生圖站要的 JSON）
    pub fn general_choices(&self) -> Vec<Value> {
        let (mmprojs, files) = self.general_files();
        let roots = self.model_roots();
        files
            .iter()
            .map(|p| {
                let n = file_name(p);
                json!({"name": n, "size": std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                       "vision": pair_mmproj(p, &mmprojs, &roots).is_some(), "qwen": qwen_family(&n).is_some(), "big": is_big_brain(&n)})
            })
            .collect()
    }

    /// 設定頁「通用模型」：auto／35b／9b，或 LLM 資料夾裡某個 .gguf 檔名
    pub fn set_general(&self, pref: &str) {
        if let Ok(mut g) = self.general.lock() {
            *g = pref.to_string();
        }
    }

    /// 生圖助手／認識 LoRA 專用的原子本機模型解析（單次快照 pref，整輪鎖定 model 與 mmproj，無 TOCTOU 競態）。
    /// - 設定頁明確指定了實際存在的自製 .gguf：無條件優先使用該檔（不依 9B／35B 大小分類過濾）；若 want_vision=true 但缺對應 mmproj，自動降級為 blind（純文字＋反推驗收）。
    /// - 未指定自製檔（auto／9b／35b 或指定檔已刪除）：照 brain（9b／35b）挑選內建模型；want_vision=true 時缺 mmproj 照舊報錯，絕不靜默吞掉內建缺檔。
    pub fn resolve_local_agent(
        &self,
        pref: &str,
        brain: &str,
        want_vision: bool,
    ) -> Result<LocalAgentPlan, PeError> {
        let dir = self.models.display();
        let (mmprojs, files) = self.general_files();
        let chosen = (!matches!(pref, "" | "auto" | "9b" | "35b"))
            .then(|| files.iter().find(|p| file_name(p).eq_ignore_ascii_case(pref)).cloned())
            .flatten();
        if let Some(c) = chosen {
            let mm = if want_vision { pair_mmproj(&c, &mmprojs, &self.model_roots()) } else { None };
            let blind = want_vision && mm.is_none();
            let vision = mm.is_some();
            return Ok(LocalAgentPlan {
                kind: agent_kind_for(brain, vision),
                model: c,
                mmproj: mm,
                custom: true,
                blind,
            });
        }
        let moe = pick_big(&files);
        let q9 = pick_small(&files);
        let found = if brain == "9b" { q9.or(moe) } else { moe.or(q9) };
        let model = found.ok_or_else(|| {
            PeError(format!(
                "找不到 AI 改寫用的通用模型（Qwen4-35B-A3B／Qwen3.6-35B-A3B 這類 35B 的 .gguf，放在 {dir} 或設定頁加的外部 LLM 資料夾）。到「安裝與修復」勾「AI 改寫、生圖助手」會下載 Qwen4 35B（約 33GB，要 32GB 記憶體）；記憶體不夠可以在 API 頁接外部模型"
            ))
        })?;
        if !want_vision {
            return Ok(LocalAgentPlan {
                kind: agent_kind_for(brain, false),
                model,
                mmproj: None,
                custom: false,
                blind: false,
            });
        }
        match pair_mmproj(&model, &mmprojs, &self.model_roots()) {
            Some(mm) => Ok(LocalAgentPlan {
                kind: agent_kind_for(brain, true),
                model,
                mmproj: Some(mm),
                custom: false,
                blind: false,
            }),
            None => err(self.mmproj_missing_msg(&model, &mmproj_family(&model))),
        }
    }

    pub fn available(&self) -> Value {
        let name = |k: &str| {
            self.model_files(k, None)
                .map(|(p, _)| json!(file_name(&p)))
                .unwrap_or(Value::Null)
        };
        json!({"adult": name("adult"), "vision": name("adult_vision"), "server": self.bin.exists()})
    }

    pub fn system_prompt(&self, task: &str) -> Result<String, PeError> {
        if let Some(t) = self.override_text(task) {
            return Ok(t);
        }
        self.default_prompt(task)
    }

    /// 節點 prompts 資料夾裡的預設系統提示詞（ComfyUI 節點也用同一份，網頁上改的不會動到它）
    pub fn default_prompt(&self, task: &str) -> Result<String, PeError> {
        let (file, _) =
            task_info(task).ok_or_else(|| PeError(format!("未知的改寫類型：{task}")))?;
        // 程式附帶的那份優先，沒有才讀節點資料夾。2026-10-29 盤點：安裝程式不覆蓋已經有的節點，
        // 已安裝的人一直讀 10-11 的舊 anima.txt／t2i_official.txt，之後改的規則（體位、paizuri…）都沒生效。
        // 使用者自己改的走 override_text（data\pe_prompts），不靠改節點檔
        let p = self.bundled.as_ref().map(|d| d.join(file)).filter(|b| b.is_file()).unwrap_or_else(|| self.prompts.join(file));
        read_prompt(&p).map_err(|e| PeError(format!("讀不到系統提示詞 {}：{e}", p.display())))
    }

    /// 在用的預設提示詞跟 ComfyUI 節點資料夾那份不一樣時回傳它（快取鍵要帶它的雜湊，不能跟節點的舊結果共用）
    pub fn default_differs_from_node(&self, task: &str) -> Option<String> {
        let (file, _) = task_info(task)?;
        let used = self.default_prompt(task).ok()?;
        (read_prompt(&self.prompts.join(file)).ok().as_deref() != Some(used.as_str())).then_some(used)
    }

    /// 使用者自訂的版本（沒有就是 None）
    pub fn override_text(&self, id: &str) -> Option<String> {
        let p = self.overrides.as_ref()?.join(format!("{id}.txt"));
        std::fs::read_to_string(p)
            .ok()
            .map(|s| strip(&s).replace("\r\n", "\n"))
            .filter(|s| !s.is_empty())
    }

    // ---------------------------------------------------------------- 請求
    /// 組出 chat messages。images：PNG 位元組（只有讀圖的任務用）
    #[allow(clippy::too_many_arguments)]
    pub fn build_messages(
        &self,
        task: &str,
        idea: &str,
        images: &[Vec<u8>],
        prev: &str,
        instruction: &str,
        noct_anime: bool,
        ratio: &str,
    ) -> Result<Value, PeError> {
        let sys_p = self.system_prompt(task)?;
        let content = match task {
            "refine" => {
                let segs: Vec<String> = split_segments(prev)
                    .iter()
                    .enumerate()
                    .map(|(i, (s, _))| format!("[{}] {s}", i + 1))
                    .collect();
                let ratio = if ratio.is_empty() { "unknown" } else { ratio };
                json!(format!(
                    "SEGMENTS:\n{}\n\nCURRENT RATIO: {ratio}\n\nCHANGE REQUEST:\n{}",
                    segs.join("\n"),
                    strip(instruction)
                ))
            }
            "zh" => json!(strip(idea)),
            "caption" | "caption_qwen" => {
                let mut parts: Vec<Value> = images.iter().take(1).map(|b| image_part(b)).collect();
                let idea = strip(idea);
                let ask = match images.first().and_then(|b| image_ratio(b)) {
                    // 模型看到的是縮過的圖，方向常常說錯：直接告訴它
                    Some(r) if task == "caption_qwen" && idea.is_empty() => {
                        let o = match r.as_str() {
                            "1:1" => "square",
                            "2:3" | "3:4" | "9:16" | "1:2" => "vertical",
                            _ => "wide",
                        };
                        format!("Write the description for this image. It is a {o} image, aspect ratio {r}.")
                    }
                    _ if idea.is_empty() => CAPTION_ASK.to_string(),
                    _ => idea.to_string(),
                };
                // 反推視窗送來的 tag 提示（caption_hint）放在 instruction（寫說明用不到它）
                let ask = if instruction.is_empty() { ask } else { format!("{ask}\n\n{}", strip(instruction)) };
                parts.push(json!({"type": "text", "text": ask}));
                Value::Array(parts)
            }
            "i2i" => {
                let mut parts = vec![];
                if images.len() > 1 {
                    for (i, b) in images.iter().enumerate() {
                        parts.push(json!({"type": "text", "text": format!("<image{}>", i + 1)}));
                        parts.push(image_part(b));
                    }
                } else {
                    parts.extend(images.iter().map(|b| image_part(b)));
                }
                let mut text = strip(idea).to_string();
                if !prev.is_empty() && !instruction.is_empty() {
                    text = format!(
                        "{text}\n\nA previous rewrite of this instruction was:\n{}\nRewrite it again with only this adjustment, keeping everything else the same: {}",
                        strip(prev),
                        strip(instruction)
                    );
                }
                parts.push(json!({"type": "text", "text": text}));
                Value::Array(parts)
            }
            _ => {
                let mut text = strip(idea).to_string();
                if noct_anime {
                    text.push_str(&format!(
                        "\n\n(The image is an anime illustration. The description must begin with the exact words \"{NOCT_ANIME_HEAD}\".)"
                    ));
                }
                json!(text)
            }
        };
        Ok(json!([{"role": "system", "content": sys_p}, {"role": "user", "content": content}]))
    }

    // ---------------------------------------------------------------- 快取
    /// 輸入＋任務＋參數＋seed＋系統提示詞內容＋模型檔名 → 雜湊（跟 Python 算出一樣的值）。圖片用內容雜湊
    pub fn cache_key(&self, parts: &[(&str, Value)], images: Option<&[Vec<u8>]>) -> String {
        let mut norm = Map::new();
        for (k, v) in parts {
            norm.insert(k.to_string(), v.clone());
        }
        if let Some(imgs) = images {
            norm.insert(
                "images".into(),
                json!(imgs.iter().map(|b| sha256_hex(b)).collect::<Vec<_>>()),
            );
        }
        if let Some(task) = norm
            .get("task")
            .and_then(Value::as_str)
            .filter(|t| task_info(t).is_some())
        {
            // 讀不到系統提示詞時 Python 會出錯；這裡當成空字串，接下來組請求時還是會回報錯誤
            let sys_p = self.system_prompt(task).unwrap_or_default();
            norm.insert(
                "_sys".into(),
                json!(sha256_hex(sys_p.as_bytes())[..16].to_string()),
            );
        }
        sha256_hex(dumps(&sort_keys(&Value::Object(norm))).as_bytes())
    }

    fn cache_con(&self) -> rusqlite::Result<rusqlite::Connection> {
        let con = rusqlite::Connection::open(&self.cache)?;
        con.busy_timeout(Duration::from_secs(10))?;
        con.execute(
            "CREATE TABLE IF NOT EXISTS cache (key TEXT PRIMARY KEY, value TEXT, created REAL)",
            [],
        )?;
        Ok(con)
    }

    pub fn clear_cache(&self) -> Result<u64, String> {
        let _guard = self.cache_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !self.cache.exists() { return Ok(0); }
        let size = || [self.cache.clone(), PathBuf::from(format!("{}-wal", self.cache.display())), PathBuf::from(format!("{}-shm", self.cache.display()))]
            .iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum::<u64>();
        let before = size();
        let con = self.cache_con().map_err(|e| format!("讀取改寫快取失敗：{e}"))?;
        con.execute("DELETE FROM cache", []).map_err(|e| format!("清理改寫快取失敗：{e}"))?;
        con.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);").map_err(|e| format!("壓縮改寫快取失敗：{e}"))?;
        drop(con);
        Ok(before.saturating_sub(size()))
    }

    pub fn cache_get(&self, key: &str) -> Option<Map<String, Value>> {
        let _g = self.cache_lock.lock().unwrap_or_else(|e| e.into_inner());
        let con = self.cache_con().ok()?;
        let text: String = con
            .query_row("SELECT value FROM cache WHERE key=?", [key], |r| r.get(0))
            .ok()?;
        serde_json::from_str::<Value>(&text)
            .ok()?
            .as_object()
            .cloned()
    }

    pub fn cache_put(&self, key: &str, value: &Value) {
        let _g = self.cache_lock.lock().unwrap_or_else(|e| e.into_inner());
        let r = self.cache_con().and_then(|con| {
            con.execute(
                "INSERT OR REPLACE INTO cache VALUES(?,?,?)",
                rusqlite::params![key, dumps(value), now()],
            )
        });
        if let Err(e) = r {
            eprintln!("AI 改寫快取寫入失敗：{e}");
        }
    }

    // ---------------------------------------------------------------- 程序與狀態
    pub fn read_state(&self) -> State {
        let Ok(text) = std::fs::read_to_string(&self.state) else {
            return State::new();
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(s)) if s.get("pid").and_then(py::int).is_some_and(win::pid_alive) => s,
            _ => State::new(),
        }
    }

    fn write_state(&self, s: &State) {
        let tmp = self.state.with_extension("json.tmp");
        let r = std::fs::write(&tmp, dumps(&Value::Object(s.clone())))
            .and_then(|_| std::fs::rename(&tmp, &self.state));
        if let Err(e) = r {
            self.log_line(&format!("寫狀態檔失敗：{e}"));
        }
    }

    /// 記錄最後使用時間（閒置自動關閉用）
    pub fn touch(&self) {
        let mut s = self.read_state();
        if !s.is_empty() {
            s.insert("last_used".into(), json!(now()));
            self.write_state(&s);
        }
    }

    pub fn set_busy(&self, n: i64) {
        let mut s = self.read_state();
        if !s.is_empty() {
            s.insert("busy".into(), json!(n.max(0)));
            s.insert("last_used".into(), json!(now()));
            self.write_state(&s);
        }
    }

    pub fn health(&self, timeout: Duration) -> bool {
        health(timeout)
    }

    fn log_line(&self, msg: &str) {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.log) {
            let _ = writeln!(
                f,
                "[anima-pe {}] {msg}",
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
            );
        }
    }

    /// log 最後 n 行（llama-server 的輸出也在裡面）
    pub fn log_tail(&self, n: usize) -> String {
        let Ok(mut f) = File::open(&self.log) else {
            return String::new();
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let _ = f.seek(SeekFrom::Start(len.saturating_sub(64 * 1024)));
        let mut buf = vec![];
        if f.read_to_end(&mut buf).is_err() {
            return String::new();
        }
        let text = String::from_utf8_lossy(&buf);
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        lines[lines.len().saturating_sub(n)..].concat()
    }

    /// 關掉 llama-server（不管是誰開的）。回傳是否真的有關到東西
    pub fn stop(&self, reason: &str) -> Result<bool, PeError> {
        let _g = win::FileLock::acquire(&self.lock, Duration::from_secs(180))?;
        Ok(self.stop_locked(reason))
    }

    fn stop_locked(&self, reason: &str) -> bool {
        let s = self.read_state();
        crate::diagnostics::event("llm_stop_requested", json!({"reason":reason,"state":s}));
        let mut pids: Vec<i64> = s.get("pid").and_then(py::int).into_iter().collect();
        if let Some(orphan) = win::port_owner(PORT).filter(|o| !pids.contains(o)) {
            pids.push(orphan);
        }
        for &pid in &pids {
            if pid != 0 {
                win::kill(pid);
            }
        }
        let _ = std::fs::remove_file(&self.state);
        if !pids.is_empty() {
            self.log_line(&format!("stop pid={} {reason}", py::repr(&json!(pids))));
        }
        !pids.is_empty()
    }

    /// 產生 llama-server 重用比對鍵：納入完整模型路徑與 mmproj 路徑，確保換目錄同名 GGUF 或補上新 mmproj 一定重啟生效
    pub fn ensure_key(kind: &str, ngl: i64, model: &Path, mmproj: Option<&Path>) -> Value {
        let ctx = if kind == "joy" { 4096 } else if kind.starts_with("adult_vision@") || kind.starts_with("adult@") {
            AGENT_CTX
        } else {
            CTX
        };
        let norm = |p: &Path| {
            std::fs::canonicalize(p)
                .unwrap_or_else(|_| p.to_path_buf())
                .to_string_lossy()
                .into_owned()
        };
        json!({
            "kind": kind,
            "ngl": ngl,
            "model": file_name(model),
            "model_path": norm(model),
            "mmproj_path": mmproj.map(norm).unwrap_or_default(),
            "ctx": ctx,
        })
    }

    fn compute_key(kind: &str, ngl: i64, model: &Path, mmproj: Option<&Path>, cfg: AgentCompute) -> Value {
        let mut key = Self::ensure_key(kind, ngl, model, mmproj);
        if matches!(kind, "adult@35b" | "adult_vision@35b") {
            let mut effective = cfg;
            if ngl < 99 || !is_moe(&file_name(model)) {
                effective.cpu_moe = None;
                effective.fit_mib = None;
            }
            if ngl < 99 || is_moe(&file_name(model)) { effective.gpu_layers = None; }
            if ngl == 0 { effective.kv = None; effective.flash = None; }
            if let Some(ctx) = effective.ctx { key["ctx"] = json!(ctx); }
            key["agent_compute"] = json!(effective);
        }
        key
    }

    /// 確保 llama-server 跑著對的模型（kind＝t2i／i2i）和對的 GPU 層數。已經在跑就直接用；不對就重開。
    /// before_start(ngl, 第幾次)：真的要啟動前呼叫（生圖站用來叫 ComfyUI 釋放顯存、等它放完）。
    /// 第一次因為顯存不夠失敗，會用「第 1 次」再叫一次（等久一點）重試一次。回傳 (是否新啟動, 載入秒數)
    pub fn ensure(
        &self,
        kind: &str,
        ngl: i64,
        before_start: impl Fn(i64, u32),
        timeout: Duration,
    ) -> Result<(bool, f64), PeError> {
        let (model, mmproj) = self.model_files(kind, None)?;
        self.ensure_resolved(kind, &model, mmproj.as_deref(), ngl, AgentCompute::default(), before_start, timeout)
    }

    /// 以已鎖定的 (model, mmproj) 路徑啟動或重用 llama-server，避免跨步驟重讀設定造成競態
    #[allow(clippy::too_many_arguments)]
    fn ensure_resolved(
        &self,
        kind: &str,
        model: &Path,
        mmproj: Option<&Path>,
        ngl: i64,
        cfg: AgentCompute,
        before_start: impl Fn(i64, u32),
        timeout: Duration,
    ) -> Result<(bool, f64), PeError> {
        let model_name = file_name(model);
        crate::diagnostics::snapshot("llm_model_requested", &json!({"kind":kind,"gpu_layers_requested":ngl,"model":model,"mmproj":mmproj,"loaded_confirmed":false}));
        let want = Self::compute_key(kind, ngl, model, mmproj, cfg);
        let ctx = want["ctx"].as_i64().unwrap_or(CTX);
        let _g = win::FileLock::acquire(&self.lock, Duration::from_secs(180))?;
        let mut s = self.read_state();
        let same = !s.is_empty()
            && want
                .as_object()
                .into_iter()
                .flatten()
                .all(|(k, v)| s.get(k) == Some(v));
        if same && health(Duration::from_millis(1500)) {
            s.insert("last_used".into(), json!(now()));
            self.write_state(&s);
            crate::diagnostics::event("llm_loaded_confirmed", json!({"reused":true,"state":s}));
            return Ok((false, 0.0));
        }
        let was = if s.is_empty() {
            "沒在跑".to_string()
        } else {
            py::repr(&Value::Object(s.clone()))
        };
        self.stop_locked(&format!("重開：要 {}，原本 {was}", py::repr(&want)));
        before_start(ngl, 0);
        let mut args: Vec<String> = vec![
            "-m".into(),
            model.to_string_lossy().into(),
            "--host".into(),
            HOST.into(),
            "--port".into(),
            PORT.to_string(),
            "-c".into(),
            ctx.to_string(),
            "-ngl".into(),
            ngl.to_string(),
            "--jinja".into(),
            "--no-webui".into(),
            "-np".into(),
            "1".into(),
            "--reasoning-format".into(),
            "deepseek".into(),
        ];
        if let Some(mm) = &mmproj {
            args.extend(["--mmproj".into(), mm.to_string_lossy().into()]);
            if ngl == 0 {
                args.push("--no-mmproj-offload".into());
            }
        }
        apply_compute_args(&mut args, &model_name, ngl, &want);
        let shown: Vec<String> = std::iter::once(file_name(&self.bin))
            .chain(args.iter().map(|a| {
                if Path::new(a).is_absolute() {
                    file_name(Path::new(a))
                } else {
                    a.clone()
                }
            }))
            .collect();
        if !self.bin.exists() {
            self.log_line(&format!("start {}", shown.join(" ")));
            return err(format!(
                "找不到 llama-server.exe（{}）：到「安裝與修復」勾「AI 改寫、生圖助手」安裝",
                self.bin.display()
            ));
        }
        // 顯存不夠（通常是 ComfyUI 還沒放完）：再叫一次釋放、等久一點，重試一次
        let (pid, load) = match self.launch(&args, &shown, kind, timeout) {
            Err(e) if ngl > 0 && vram_short(&self.log_tail(200)) => {
                self.log_line("顯存不夠，再叫 ComfyUI 釋放一次、等久一點重試");
                crate::diagnostics::event("llm_vram_retry", json!({"kind":kind,"model":model_name,"first_error":e.0}));
                before_start(ngl, 1);
                self.launch(&args, &shown, kind, timeout).map_err(|e| {
                    if vram_short(&self.log_tail(200)) {
                        PeError(format!(
                            "顯示卡記憶體不夠，載不下 {model_name}（已經叫 ComfyUI 釋放顯存、等過兩次）。\
                             可以到「設定 → AI 改寫提示詞 → 執行方式」改成「部分放顯卡」或「CPU」，或關掉其他吃顯卡的程式再試。\n{}",
                            e.0
                        ))
                    } else {
                        e
                    }
                })?
            }
            r => r?,
        };
        let mut st = want.as_object().cloned().unwrap_or_default();
        st.insert("pid".into(), json!(pid));
        st.insert("started".into(), json!(now()));
        st.insert("last_used".into(), json!(now()));
        st.insert("busy".into(), json!(0));
        st.insert("load_seconds".into(), json!(py::round(load, 2)));
        self.write_state(&st);
        self.log_line(&format!("ready pid={pid} load={load:.1}s"));
        crate::diagnostics::event("llm_loaded_confirmed", json!({"pid":pid,"model":model_name,"kind":kind,"load_seconds":load}));
        Ok((true, load))
    }

    /// 開一次 llama-server、等到 /health 通。回傳 (pid, 載入秒數)；中途結束或逾時是錯誤（log 最後幾行附在訊息裡）
    fn launch(&self, args: &[String], shown: &[String], kind: &str, timeout: Duration) -> Result<(i64, f64), PeError> {
        self.log_line(&format!("start {}", shown.join(" ")));
        crate::diagnostics::snapshot("llm_launch_attempt", &json!({"binary":self.bin,"arguments":args,"kind":kind,"loaded_confirmed":false}));
        let logf = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)
            .map_err(|e| PeError(format!("開不了 log 檔：{e}")))?;
        let logf2 = logf
            .try_clone()
            .map_err(|e| PeError(format!("開不了 log 檔：{e}")))?;
        let t0 = Instant::now();
        let mut cmd = std::process::Command::new(&self.bin);
        cmd.args(args)
            .stdout(logf)
            .stderr(logf2)
            .stdin(std::process::Stdio::null())
            .current_dir(self.bin.parent().unwrap_or(&self.dir));
        win::no_window(&mut cmd);
        // Linux 官方編好的 llama.cpp：libllama、libggml-*、CUDA 執行檔都放在 llama-server 旁邊，要讓它找得到（同雲端那支 LD_LIBRARY_PATH=$PWD）
        if !cfg!(windows) {
            if let Some(dir) = self.bin.parent() {
                let mut v = dir.as_os_str().to_os_string();
                if let Some(old) = std::env::var_os("LD_LIBRARY_PATH").filter(|o| !o.is_empty()) {
                    v.push(":");
                    v.push(old);
                }
                cmd.env("LD_LIBRARY_PATH", v);
            }
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| PeError(format!("llama-server 啟動失敗：{e}")))?;
        let pid = child.id() as i64;
        crate::diagnostics::event("llm_process_started", json!({"pid":pid}));
        // 綁進整個程式共用的 Job：生圖站被強制結束時 llama-server（占顯存）不會變孤兒（閒置自動關靠的是生圖站自己的執行緒）
        crate::job::bind_child(&child);
        if !win::no_throttle(pid) {
            self.log_line("關閉節能限速失敗");
        }
        loop {
            if let Ok(Some(code)) = child.try_wait() {
                crate::diagnostics::event("llm_process_exited", json!({"pid":pid,"exit_code":code.code(),"loaded_confirmed":false}));
                crate::diagnostics::snapshot("llm_startup_error_log", &json!({"scope":"last 64 KiB of shared llama log; may include earlier attempts","text":self.log_tail(2000)}));
                let code = code
                    .code()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "?".into());
                if llama_too_old(&self.log_tail(200)) {
                    return err(format!(
                        "這顆模型要新版 llama.cpp 才讀得動（Qwen4 要 b12969 以後）：到「安裝與修復」重跑一次「AI 改寫、生圖助手」，會自動更新 llama.cpp。log 最後幾行：\n{}",
                        self.log_tail(15)
                    ));
                }
                return err(format!(
                    "llama-server 啟動失敗（結束碼 {code}）。log 最後幾行：\n{}",
                    self.log_tail(15)
                ));
            }
            if health(Duration::from_secs(1)) {
                break;
            }
            if t0.elapsed() > timeout {
                win::kill(pid);
                crate::diagnostics::snapshot("llm_startup_timeout_log", &json!({"scope":"last 64 KiB of shared llama log","text":self.log_tail(2000)}));
                return err(format!(
                    "llama-server {} 秒內沒有載入完成，已關閉。log 最後幾行：\n{}",
                    timeout.as_secs(),
                    self.log_tail(15)
                ));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        Ok((pid, t0.elapsed().as_secs_f64()))
    }
}

/// 跨程序檔案鎖（測試用；平常由 Core::ensure／stop 使用）
pub use win::FileLock;

/// 檔名看起來是 MoE：有「A3B」「A22B」這種「啟用參數量」的字（Qwen4-35B-A3B、Qwen3.6-35B-A3B 只有約 3B 參數在算）
pub fn is_moe(name: &str) -> bool {
    name.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| w.len() > 2 && w.starts_with('a') && w.ends_with('b') && w[1..w.len() - 1].bytes().all(|c| c.is_ascii_digit()))
}

/// 檔名裡的 Qwen 系列：「Qwen4-35B-A3B…」→ qwen4、「Qwen3.6-35B…」→ qwen3.6；沒寫版本號或不是 Qwen＝None。
/// 2026-12-12 使用者：「不規定要哪個版本的，只要是 qwen4 35b 的那個就能支援，包含其他模型也是同樣標準」——認系列和大小，不認作者、量化、檔名後綴
fn qwen_family(name: &str) -> Option<String> {
    let n = name.to_lowercase();
    let i = n.find("qwen")? + 4;
    let v: String = n[i..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let v = v.trim_end_matches('.');
    (!v.is_empty()).then(|| format!("qwen{v}"))
}

/// Qwen 版本（主版號, 小版號），挑模型時新版優先；不是 Qwen＝(0, 0)
fn qwen_version(name: &str) -> (u32, u32) {
    let Some(f) = qwen_family(name) else { return (0, 0) };
    let mut it = f[4..].split('.').map(|x| x.parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// 分檔編號：「…-00002-of-00003.gguf」→ (2, 3)
fn split_part(name: &str) -> Option<(u32, u32)> {
    let n = name.to_lowercase();
    let stem = n.strip_suffix(".gguf").unwrap_or(&n);
    let (head, total) = stem.rsplit_once("-of-")?;
    Some((head.rsplit('-').next()?.parse().ok()?, total.parse().ok()?))
}

/// 不是拿來對話的附屬 .gguf：分檔的第 2 片以後（llama.cpp 指第 1 片會自己接著讀；Qwen4 的第 2 片是 n-gram 查詢表）、
/// MTP／DFlash 草稿頭、imatrix、LoRA 轉接檔（AtomicChat、unsloth、ggml-org 的 Qwen4 repo 都附這些）
fn is_aux_gguf(name: &str) -> bool {
    let n = name.to_lowercase();
    split_part(&n).is_some_and(|(k, _)| k != 1)
        || n.starts_with("mtp-")
        || n.starts_with("dflash-")
        || n.contains("imatrix")
        || name_words(&n).contains("lora")
}

/// 35B 那一類裡挑一顆：Qwen 新版優先（Qwen4 → Qwen3.6 → …），同版 MoE 優先，再來別家的 MoE／30B 以上
fn pick_big(files: &[PathBuf]) -> Option<PathBuf> {
    files
        .iter()
        .filter(|p| is_big_brain(&file_name(p)))
        .min_by_key(|p| {
            let n = file_name(p);
            (std::cmp::Reverse(qwen_version(&n)), !is_moe(&n), (*p).clone())
        })
        .cloned()
}

/// 9B 那一類：2026-10-29 擂台贏的 DavidAU Defiant Fable 有就優先，再來 Huihui abliterated、任何一顆 Qwen3.5，
/// 最後任何一顆小的 Qwen（新版優先）
fn pick_small(files: &[PathBuf]) -> Option<PathBuf> {
    let pick = |want: &dyn Fn(&str) -> bool| files.iter().find(|p| want(&file_name(p).to_lowercase())).cloned();
    pick(&|n| n.contains("qwen3.5") && n.contains("defiant-fable"))
        .or_else(|| pick(&|n| n.contains("qwen3.5") && n.contains("abliterated")))
        .or_else(|| pick(&|n| n.contains("qwen3.5") && !is_big_brain(n)))
        .or_else(|| {
            files
                .iter()
                .filter(|p| !is_big_brain(&file_name(p)) && qwen_family(&file_name(p)).is_some())
                .min_by_key(|p| (std::cmp::Reverse(qwen_version(&file_name(p))), (*p).clone()))
                .cloned()
        })
}

/// 沿用同一份啟動比對資料，確保改參數後不會誤用先前的程序。
fn apply_compute_args(args: &mut Vec<String>, model_name: &str, ngl: i64, want: &Value) {
    if ngl == 0 {
        args.extend(["--device".into(), "none".into()]); // 真正的 CPU 模式：連提示詞處理都不碰顯卡
    } else if is_moe(model_name) {
        // -ncmoe 指定前 N 層的專家權重留在 CPU，其餘由 llama.cpp 分配。
        let i = args.iter().position(|a| a == "-ngl").expect("-ngl") + 1;
        if let Some(margin) = want["agent_compute"]["fit_mib"].as_u64() {
            // --fit 只會調整未指定的參數。保留固定上下文，移除 -ngl，略過 -ncmoe。
            args.drain(i - 1..=i);
            let reserve = margin + if args.iter().any(|s| s == "--mmproj") { 1024 } else { 0 };
            args.extend(["--fit".into(), "on".into(), "--fit-target".into(), reserve.to_string()]);
        } else {
            args[i] = "99".into();
            let cpu_layers = want["agent_compute"]["cpu_moe"].as_i64().unwrap_or_else(|| moe_cpu_layers(model_name, ngl));
            args.extend(["-ncmoe".into(), cpu_layers.to_string()]);
        }
    } else if let Some(layers) = want["agent_compute"]["gpu_layers"].as_u64() {
        if let Some(i) = args.iter().position(|s| s == "-ngl") { args[i+1] = layers.to_string(); }
        if layers == 0 && args.iter().any(|s| s == "--mmproj") { args.push("--no-mmproj-offload".into()); }
    }
    let cfg = &want["agent_compute"];
    if ngl > 0 && (is_moe(model_name) || cfg["kv"].is_number() || cfg["flash"].is_boolean()) {
        let cache = match cfg["kv"].as_u64() { Some(4) => "q4_0", Some(16) => "f16", _ => "q8_0" };
        let fa = if cfg["flash"] == false { "off" } else { "on" };
        args.extend(["-ctk", cache, "-ctv", cache, "-fa", fa].map(String::from));
    }
    for (opt, flag) in [("threads", "-t"), ("batch_threads", "-tb")] {
        if let Some(n) = want["agent_compute"][opt].as_u64() {
            args.extend([flag.to_owned(), n.to_string()]);
        }
    }
}

/// Qwen4 35B 預設保守配置。8GB 卡純文字短測 37 可跑，看圖另測。
fn moe_cpu_layers(model_name: &str, ngl: i64) -> i64 {
    if ngl < 99 || qwen_version(model_name).0 >= 4 {
        99
    } else {
        MOE_CPU_LAYERS
    }
}

/// llama-server 這次啟動是不是因為 llama.cpp 太舊、不認得模型才失敗（Qwen4 要 b12969 以後；舊的 b11505 報 unknown pre-tokenizer type: 'qwen4'）
pub fn llama_too_old(log: &str) -> bool {
    let last = log.rfind("] start ").map_or(log, |i| &log[i..]).to_lowercase();
    ["unknown pre-tokenizer type", "unknown model architecture"].iter().any(|k| last.contains(k))
}

/// 算「35B 那一類」的大腦（助手選 35B 時用）：MoE，或檔名寫了 30B 以上
fn is_big_brain(name: &str) -> bool {
    let n = name.to_lowercase();
    is_moe(&n) || n.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w.strip_suffix('b').and_then(|d| d.parse::<u32>().ok()).is_some_and(|b| b >= 30))
}

/// 看圖檔要跟模型同一個系列：Qwen 照版本（qwen4／qwen3.6／qwen3.5…），別家用檔名第一個像名字的字（gemma、llama、mistral…）
fn mmproj_family(model: &Path) -> String {
    let n = file_name(model).to_lowercase();
    if let Some(f) = qwen_family(&n) {
        return f;
    }
    n.split(|c: char| !c.is_ascii_alphanumeric())
        .find(|w| w.len() >= 3 && w.chars().next().is_some_and(|c| c.is_ascii_alphabetic()))
        .unwrap_or("mmproj")
        .to_string()
}

/// 模型配哪個看圖檔：同系列裡挑檔名跟模型最像的（同系列有好幾個不同人做的看圖檔時，免得照字母排序配到別人的）
fn pair_mmproj(model: &Path, mmprojs: &[PathBuf], roots: &[PathBuf]) -> Option<PathBuf> {
    let fam = mmproj_family(model);
    let words = name_words(&file_name(model));
    let qwen = qwen_family(&file_name(model)).is_some();
    // Qwen 要版本一模一樣（qwen4 的看圖檔不能配 qwen4.5）；別家照舊看檔名有沒有那個字
    let same = |p: &PathBuf| {
        let n = file_name(p).to_lowercase();
        if qwen { qwen_family(&n).as_deref() == Some(fam.as_str()) } else { n.contains(&fam) }
    };
    let mut mm: Vec<&PathBuf> = mmprojs.iter().filter(|p| same(p)).collect();
    if mm.is_empty() {
        // 沒寫系列的看圖檔（unsloth、SC117 的 Qwen4 repo 都叫 mmproj-F16.gguf）：放在模型自己的資料夾或上一層（整個 repo 下載下來的樣子），
        // 而且那個資料夾名字有這個系列，才算這顆的；直接丟在 LLM 根目錄（roots）的不知道是誰的，不配
        let dir_of = |p: &Path| p.parent().map(Path::to_path_buf);
        let near: Vec<PathBuf> = [dir_of(model), dir_of(model).and_then(|d| dir_of(&d))].into_iter().flatten().collect();
        mm = mmprojs
            .iter()
            .filter(|p| {
                let n = file_name(p).to_lowercase();
                let unnamed = if qwen { qwen_family(&n).is_none() } else { !n.contains(&fam) };
                let dir = p.parent().map(Path::to_path_buf);
                unnamed && dir.as_ref().is_some_and(|d| near.contains(d) && !roots.contains(d) && file_name(d).to_lowercase().contains(&fam))
            })
            .collect();
    }
    mm.sort_by_key(|p| (std::cmp::Reverse(name_words(&file_name(p)).intersection(&words).count()), (*p).clone()));
    mm.first().map(|p| (*p).clone())
}

/// 讀系統提示詞檔：換行統一成 \n（跟 Python 文字模式讀檔一樣）：git 在 Windows checkout 可能把 .txt 換成 CRLF
fn read_prompt(p: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(p).map(|s| strip(&s).replace("\r\n", "\n"))
}

/// 檔名拆成小寫的字（配看圖檔用）：「Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf」→ huihui、qwen3、5、9b、abliterated…
fn name_words(name: &str) -> std::collections::HashSet<String> {
    name.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty() && *w != "gguf" && *w != "mmproj").map(str::to_string).collect()
}

/// 意思座標模型（不是拿來對話的 LLM）
pub fn is_embedding(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("embedding") && !n.contains("mmproj")
}

/// llama-server 這次啟動（log 裡最後一個「] start 」之後）是不是顯存不夠才失敗的。
/// Vulkan（A 卡、Intel）是 ErrorOutOfDeviceMemory／unable to allocate，CUDA 是 cudaMalloc failed: out of memory
pub fn vram_short(log: &str) -> bool {
    let last = log.rfind("] start ").map_or(log, |i| &log[i..]).to_lowercase();
    ["erroroutofdevicememory", "out of memory", "unable to allocate", "failed to allocate"]
        .iter()
        .any(|k| last.contains(k))
}

/// 載入這顆模型大概要多少顯存（等 ComfyUI 讓位時「夠了就走」用；估多估少都只影響等多久）
pub fn vram_need(model_bytes: u64, mmproj_bytes: u64, moe: bool, ngl: i64) -> u64 {
    const G: u64 = 1 << 30;
    match (moe, ngl >= 99) {
        (true, true) => 8 * G,
        (true, false) => 3 * G + G / 2,
        (false, _) => model_bytes + mmproj_bytes + G + G / 2,
    }
}

/// POST /free 之後等顯存真的放出來。ComfyUI 的 /free 只是設旗標就回 200，卸載在它的背景執行緒做，
/// 所以要一直看剩下的顯存：夠了（enough）、一段時間都沒再增加（stable：放完了，再等也沒用）、到上限（timeout）就走
pub struct VramWait {
    need: u64,
    max: Duration,
    settle: Duration,
    /// (秒, 剩下的顯存)
    seen: Vec<(f64, u64)>,
}

impl VramWait {
    pub fn new(need: u64, max: Duration, settle: Duration) -> VramWait {
        VramWait { need, max, settle, seen: vec![] }
    }

    pub fn push(&mut self, t: f64, free: u64) -> Option<&'static str> {
        self.seen.push((t, free));
        if free >= self.need {
            return Some("enough");
        }
        if t >= self.max.as_secs_f64() {
            return Some("timeout");
        }
        // 最後一次「明顯增加」（多 64MB 以上）之後過了 settle 秒都沒再增加
        const STEP: u64 = 64 << 20;
        let mut since = self.seen[0].0;
        for w in self.seen.windows(2) {
            if w[1].1 > w[0].1 + STEP {
                since = w[1].0;
            }
        }
        (t - since >= self.settle.as_secs_f64()).then_some("stable")
    }
}

/// 助手選了 35B，實際找到的卻是別顆（機器上沒有 35B 就會用 9B）
pub fn brain_fell_back(brain: &str, model: &str) -> bool {
    brain == "35b" && !is_moe(model)
}

/// MoE（35B-A3B）照模型卡「不思考」的建議加 presence_penalty 1.5：不加的話偶爾會一直重複同樣的句子寫到上限
/// （2026-10-10 實測 16 次：不加最長 1097 token，加了 204～450）
pub fn tune_for(model: &str, mut p: Value) -> Value {
    if model.to_ascii_lowercase().contains("qwen4") && p["chat_template_kwargs"].is_object() {
        let budget = p["thinking_budget_tokens"].as_i64();
        if budget.is_some() || p["chat_template_kwargs"]["enable_thinking"] == false {
            p["chat_template_kwargs"]["reasoning_effort"] = json!(effort_word(budget));
        }
    }
    if is_moe(model) {
        p["presence_penalty"] = json!(1.5);
    }
    p
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// GET /health 回 200＝模型載入完成（載入中是 503）。用最陽春的 HTTP，不需要 async
fn health(timeout: Duration) -> bool {
    use std::net::{SocketAddr, TcpStream};
    let addr: SocketAddr = ([127, 0, 0, 1], PORT).into();
    let Ok(mut s) = TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    if s.write_all(
        format!("GET /health HTTP/1.1\r\nHost: {HOST}:{PORT}\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    )
    .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 64];
    let mut n = 0;
    while n < 12 {
        match s.read(&mut buf[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    let line = String::from_utf8_lossy(&buf[..n]);
    line.split_whitespace().nth(1) == Some("200")
}

// ================================================================ Windows：程序、檔案鎖
#[cfg(windows)]
pub mod win {
    use super::PeError;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, UnlockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, ProcessPowerThrottling, SetPriorityClass,
        SetProcessInformation, ABOVE_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW,
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
    };

    const STILL_ACTIVE: u32 = 259;

    pub fn no_window(cmd: &mut std::process::Command) {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    /// 檔案總管打開資料夾
    pub fn open_folder(dir: &Path) -> std::io::Result<()> {
        std::process::Command::new("explorer.exe").arg(dir).spawn().map(|_| ())
    }

    /// 檔案總管打開檔案所在的資料夾、選取它。路徑有空白時 /select, 後面要整段加引號，不能交給 Command 自己加（explorer 認不得）
    pub fn reveal(file: &Path) -> std::io::Result<()> {
        std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", file.display()))
            .spawn()
            .map(|_| ())
    }

    pub fn pid_alive(pid: i64) -> bool {
        let Ok(pid) = u32::try_from(pid) else {
            return false;
        };
        if pid == 0 {
            return false;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code);
            CloseHandle(h);
            ok != 0 && code == STILL_ACTIVE
        }
    }

    /// 關掉 Windows 對這個程序的節能限速（EcoQoS／Power Throttling）。
    /// 從背景程序（沒有視窗的伺服器、ComfyUI）啟動的 llama-server 會被當成背景工作降速，實測 57 → 26 token／秒
    pub fn no_throttle(pid: i64) -> bool {
        let Ok(pid) = u32::try_from(pid) else {
            return false;
        };
        unsafe {
            let h = OpenProcess(
                PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            );
            if h.is_null() {
                return false;
            }
            let set = |mask: u32| {
                // ControlMask＝這幾項由我們控制，StateMask=0＝不限速
                let st = PROCESS_POWER_THROTTLING_STATE {
                    Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                    ControlMask: mask,
                    StateMask: 0,
                };
                SetProcessInformation(
                    h,
                    ProcessPowerThrottling,
                    &st as *const _ as *const _,
                    size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
                ) != 0
            };
            // Windows 10 不認得 IGNORE_TIMER_RESOLUTION（錯誤 87，參數不正確），整個設定都不生效：失敗就只關執行速度限制。
            // 舊版 pe_core.py 只試第一種，在 Windows 10 上其實一直沒關成功（2026-10-09 實測 GetLastError=87）
            let ok = set(PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION)
                || set(PROCESS_POWER_THROTTLING_EXECUTION_SPEED);
            SetPriorityClass(h, ABOVE_NORMAL_PRIORITY_CLASS); // 背景執行時也不被搶走 CPU
            CloseHandle(h);
            ok
        }
    }

    fn run(prog: &str, args: &[&str]) -> Option<String> {
        let mut c = std::process::Command::new(prog);
        c.args(args).creation_flags(CREATE_NO_WINDOW);
        c.output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
    }

    /// port 被誰占用（沒有狀態檔的孤兒程序）。只回傳 llama-server.exe 的 pid
    pub fn port_owner(port: u16) -> Option<i64> {
        let out = run("netstat", &["-ano", "-p", "TCP"])?;
        for line in out.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 5
                && parts[1].ends_with(&format!(":{port}"))
                && parts[3] == "LISTENING"
            {
                let pid: i64 = parts[4].parse().ok()?;
                let img = run(
                    "tasklist",
                    &["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"],
                )?;
                return img.to_lowercase().contains("llama-server").then_some(pid);
            }
        }
        None
    }

    pub fn kill(pid: i64) {
        let _ = run("taskkill", &["/PID", &pid.to_string(), "/T", "/F"]);
        for _ in 0..50 {
            if !pid_alive(pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// 跨程序互斥（ComfyUI 的 Python 和生圖站各自是不同程序）：鎖檔案第 0 個位元組，跟 msvcrt.locking 同一個範圍
    pub struct FileLock(std::fs::File);

    impl FileLock {
        pub fn acquire(path: &Path, timeout: Duration) -> Result<FileLock, PeError> {
            let f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .read(true)
                .open(path)
                .map_err(|e| PeError(format!("開不了 {}：{e}", path.display())))?;
            let t0 = Instant::now();
            loop {
                let mut ov = unsafe { std::mem::zeroed() };
                let ok = unsafe {
                    LockFileEx(
                        f.as_raw_handle() as HANDLE,
                        LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                        0,
                        1,
                        0,
                        &mut ov,
                    )
                };
                if ok != 0 {
                    return Ok(FileLock(f));
                }
                if t0.elapsed() > timeout {
                    return Err(PeError(
                        "等 llama-server 啟動／關閉逾時（另一邊卡住了？）".into(),
                    ));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    impl Drop for FileLock {
        fn drop(&mut self) {
            let mut ov = unsafe { std::mem::zeroed() };
            unsafe { UnlockFileEx(self.0.as_raw_handle() as HANDLE, 0, 1, 0, &mut ov) };
        }
    }
}

/// Linux（和其他 Unix）：同一組函式用 /proc 和 POSIX 訊號做。跟 ComfyUI 那邊的 pe_core.py 同一套作法（flock、/proc/net/tcp）
#[cfg(not(windows))]
pub mod win {
    use super::PeError;
    use std::os::unix::io::AsRawFd;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    pub fn no_window(_cmd: &mut std::process::Command) {}

    /// 用桌面環境的預設程式開（資料夾＝檔案管理員、網址＝瀏覽器）：xdg-open
    pub fn xdg_open(target: &std::ffi::OsStr) -> std::io::Result<()> {
        std::process::Command::new("xdg-open")
            .arg(target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
    }

    /// 檔案管理員打開資料夾
    pub fn open_folder(dir: &Path) -> std::io::Result<()> {
        xdg_open(dir.as_os_str())
    }

    /// 桌面的對話框：GNOME／Xfce 有 zenity、KDE 有 kdialog（用外部程式，不在別的執行緒碰 Tauri 正在用的 GTK）。
    /// 回傳 (結束代碼是 0, 標準輸出)；兩個都沒有＝None
    fn dialog(zenity: &[&str], kdialog: &[&str]) -> Option<(bool, String)> {
        for (prog, args) in [("zenity", zenity), ("kdialog", kdialog)] {
            if let Ok(o) = std::process::Command::new(prog).args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output() {
                return Some((o.status.success(), String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string()));
            }
        }
        None
    }

    /// 選資料夾（取消、沒有對話框程式＝None）
    pub fn pick_folder(title: &str, start: Option<&Path>) -> Option<PathBuf> {
        let start = start.and_then(|s| s.ancestors().find(|a| a.is_dir())).map(|s| format!("{}/", s.display())).unwrap_or_default();
        let (ok, out) = dialog(
            &["--file-selection", "--directory", "--title", title, "--filename", &start],
            &["--getexistingdirectory", if start.is_empty() { "." } else { &start }, "--title", title],
        )?;
        (ok && !out.is_empty()).then(|| PathBuf::from(out))
    }

    /// 另存新檔（JSON）
    pub fn save_file(title: &str, name: &str, start: Option<&Path>) -> Option<PathBuf> {
        let initial = start.filter(|s| s.is_dir()).map(|s| s.join(name)).unwrap_or_else(|| PathBuf::from(name));
        let initial = initial.display().to_string();
        let (ok, out) = dialog(
            &["--file-selection", "--save", "--confirm-overwrite", "--title", title, "--filename", &initial, "--file-filter", "JSON | *.json"],
            &["--getsavefilename", &initial, "*.json", "--title", title],
        )?;
        (ok && !out.is_empty()).then(|| PathBuf::from(out))
    }

    /// 是／否。沒有對話框程式＝None（呼叫的人決定預設）
    pub fn ask_yes_no(title: &str, msg: &str) -> Option<bool> {
        dialog(
            &["--question", "--no-markup", "--title", title, "--text", msg, "--default-cancel"],
            &["--yesno", msg, "--title", title],
        )
        .map(|(ok, _)| ok)
    }

    /// 錯誤訊息（沒有對話框程式就算了，訊息已經印在終端機）
    pub fn show_error(title: &str, msg: &str) {
        let _ = dialog(&["--error", "--no-markup", "--title", title, "--text", msg], &["--error", msg, "--title", title]);
    }

    /// 檔案管理員打開檔案所在的資料夾並選取它：先問 freedesktop 的 FileManager1（Nautilus、Dolphin、Nemo 都有），不行就只開資料夾
    pub fn reveal(file: &Path) -> std::io::Result<()> {
        let uri = format!("file://{}", file.display().to_string().replace('%', "%25").replace(' ', "%20").replace('#', "%23"));
        let shown = std::process::Command::new("dbus-send")
            .args(["--session", "--print-reply", "--dest=org.freedesktop.FileManager1", "/org/freedesktop/FileManager1",
                   "org.freedesktop.FileManager1.ShowItems"])
            .arg(format!("array:string:{uri}"))
            .arg("string:")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if shown {
            return Ok(());
        }
        open_folder(file.parent().unwrap_or(file))
    }

    /// /proc/<pid>/stat 的狀態欄（第三欄；程式名在括號裡、可能有空白，從最後一個「)」後面算）
    fn state(pid: i64) -> Option<char> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        s.rsplit_once(')')?.1.split_whitespace().next()?.chars().next()
    }

    /// 父程序 pid（/proc/<pid>/stat 第四欄）
    fn ppid(pid: i64) -> Option<i64> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        s.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
    }

    pub fn pid_alive(pid: i64) -> bool {
        // 殭屍（Z）、已結束（X）不算活著
        pid > 0 && state(pid).is_some_and(|c| c != 'Z' && c != 'X')
    }

    /// Linux 沒有 Windows 那種背景節能限速
    pub fn no_throttle(_pid: i64) -> bool {
        true
    }

    fn procs() -> Vec<i64> {
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .collect()
    }

    /// port 被誰占用：/proc/net/tcp(6) 找 LISTEN（0A）在這個 port 的 socket inode，再找開著它的程序。只回傳 llama-server 的 pid
    pub fn port_owner(port: u16) -> Option<i64> {
        let mut inodes = vec![];
        for f in ["/proc/net/tcp", "/proc/net/tcp6"] {
            let Ok(text) = std::fs::read_to_string(f) else { continue };
            for line in text.lines().skip(1) {
                let p: Vec<&str> = line.split_whitespace().collect();
                let local = p.get(1).and_then(|a| a.rsplit_once(':')).and_then(|(_, h)| u16::from_str_radix(h, 16).ok());
                if p.len() > 9 && p[3] == "0A" && local == Some(port) {
                    inodes.push(format!("socket:[{}]", p[9]));
                }
            }
        }
        if inodes.is_empty() {
            return None;
        }
        for pid in procs() {
            let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
            let owns = fds.flatten().any(|fd| {
                std::fs::read_link(fd.path()).is_ok_and(|l| inodes.iter().any(|i| l.as_os_str() == i.as_str()))
            });
            if owns {
                let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
                return comm.contains("llama-server").then_some(pid);
            }
        }
        None
    }

    fn signal(pid: i64, sig: i32) {
        if let Ok(p) = i32::try_from(pid) {
            if p > 0 {
                unsafe { libc::kill(p, sig) };
            }
        }
    }

    /// 連子程序一起關（同 Windows 的 taskkill /T /F）：先 SIGTERM，等一下還在的再 SIGKILL
    pub fn kill(pid: i64) {
        if pid <= 0 {
            return;
        }
        let mut tree = vec![pid];
        let all = procs();
        let mut i = 0;
        while i < tree.len() {
            let parent = tree[i];
            let kids: Vec<i64> = all.iter().copied().filter(|&c| ppid(c) == Some(parent) && !tree.contains(&c)).collect();
            tree.extend(kids);
            i += 1;
        }
        for &p in tree.iter().rev() {
            signal(p, libc::SIGTERM);
        }
        let t0 = Instant::now();
        while tree.iter().any(|&p| pid_alive(p)) && t0.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(100));
        }
        for &p in tree.iter().filter(|&&p| pid_alive(p)) {
            signal(p, libc::SIGKILL);
        }
        for _ in 0..20 {
            if !pid_alive(pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// 跨程序互斥：flock（pe_core.py 在 Linux 也用 fcntl.flock，兩邊鎖同一個檔才會互斥）
    pub struct FileLock(std::fs::File);

    impl FileLock {
        pub fn acquire(path: &Path, timeout: Duration) -> Result<FileLock, PeError> {
            let f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .read(true)
                .open(path)
                .map_err(|e| PeError(format!("開不了 {}：{e}", path.display())))?;
            let t0 = Instant::now();
            loop {
                if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                    return Ok(FileLock(f));
                }
                if t0.elapsed() > timeout {
                    return Err(PeError("等 llama-server 啟動／關閉逾時（另一邊卡住了？）".into()));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    impl Drop for FileLock {
        fn drop(&mut self) {
            unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
        }
    }
}

// ================================================================ Service：網站這一側（舊站 pe.py）
// 顯存協調：GPU 模式啟動前先等生圖任務跑完，再叫 ComfyUI /free；按下生成前先關掉 llama-server。
// 串流（SSE）給網頁、可中途取消、一次只跑一個改寫（其他排隊）；閒置 N 秒自動關閉。

pub const TASKS: [&str; 7] = [
    "t2i",
    "i2i",
    "anima",
    "refine",
    "caption",
    "caption_qwen",
    "adult",
];

pub fn modes() -> Value {
    json!({"gpu": "GPU（最快）", "partial": "部分放顯卡", "cpu": "CPU（不占顯存，很慢）"})
}

/// 改寫中斷的原因
#[derive(Debug)]
pub enum Fail {
    /// 網頁關掉或按了取消
    Cancelled,
    Error(String),
}

impl From<PeError> for Fail {
    fn from(e: PeError) -> Fail {
        Fail::Error(e.0)
    }
}

/// 送 SSE 事件給網頁；網頁斷線就算取消
struct Emitter {
    tx: mpsc::Sender<Bytes>,
    cancel: CancellationToken,
}

impl Emitter {
    async fn wait_to_resend(&self) -> Result<(), Fail> {
        tokio::select! {
            _ = self.cancel.cancelled() => Err(Fail::Cancelled),
            _ = self.tx.closed() => Err(Fail::Cancelled),
            _ = tokio::time::sleep(Duration::from_millis(2500)) => self.check(),
        }
    }

    async fn emit(&self, ev: &str, data: Value) -> Result<(), Fail> {
        if matches!(ev, "status" | "error" | "cancelled" | "result") {
            crate::diagnostics::event("llm_sse", json!({"event":ev,"data":data}));
            if ev == "error" { crate::diagnostics::failure(&data.to_string()); }
            if ev == "cancelled" { if let Some(run)=crate::diagnostics::current() {run.cancel();} }
        }
        let msg = format!("event: {ev}\ndata: {}\n\n", dumps(&data));
        if self.tx.send(Bytes::from(msg)).await.is_err() {
            self.cancel.cancel(); // 網頁關掉或按了取消（fetch 被中斷）
            return Err(Fail::Cancelled);
        }
        Ok(())
    }

    fn check(&self) -> Result<(), Fail> {
        if self.cancel.is_cancelled() {
            Err(Fail::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// 排隊人數（離開時自動減一）
struct Waiting<'a>(&'a AtomicI64);
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct Service {
    core: Option<Arc<Core>>,
    error: Option<String>,
    input_dir: PathBuf,
    comfy: Arc<Comfy>,
    settings_path: PathBuf,
    hub: Hub,
    /// 一次只跑一個改寫
    lock: Arc<tokio::sync::Mutex<()>>,
    working_compute: Mutex<HashMap<String, AgentCompute>>,
    waiting: AtomicI64,
    /// 請求編號 → 取消用
    cancels: Mutex<HashMap<String, CancellationToken>>,
    /// 上一次改寫的摘要（秒數等），狀態列用
    last: Mutex<Value>,
    /// 升級換模型（拿掉官方 PE、換新 9B，server\api_pe.rs retire_old_models）做到哪：{phase, msg, pct}；沒在做＝null
    retire: Mutex<Value>,
    http: reqwest::Client,
    /// 外接 API 用（要走使用者設的代理；上面那個只連本機）
    ext: reqwest::Client,
    /// 姿勢大彙整（成人改寫用）
    pub poses: Arc<crate::poses::Poses>,
    /// 外掛寫法挑段用的意思座標（CPU 的 Qwen3-Embedding，另一顆 llama-server）
    pub embed: Arc<crate::embed::Embedder>,
}

impl Service {
    pub fn new(
        node_dir: &Path,
        input_dir: &Path,
        comfy: Arc<Comfy>,
        settings_path: &Path,
        hub: Hub,
        res: &Path,
    ) -> Arc<Service> {
        let (core, error) = if node_dir.join("pe_core.py").exists() {
            let mut c = Core::new(node_dir);
            c.overrides = settings_path.parent().map(|d| d.join("pe_prompts"));
            c.bundled = Some(res.join("extras").join("anima_prompt_enhancer").join("prompts"));
            c.res = Some(res.to_path_buf());
            (Some(Arc::new(c)), None)
        } else {
            (
                None,
                Some(format!(
                    "找不到 {}\\pe_core.py（ComfyUI 自訂節點 anima_prompt_enhancer）",
                    node_dir.display()
                )),
            )
        };
        let http = reqwest::Client::builder()
            .no_proxy() // llama-server 在本機
            .read_timeout(Duration::from_secs(900))
            .build()
            .expect("建立 HTTP client");
        let ext = reqwest::Client::builder()
            .proxy(crate::net::proxy())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(300))
            .build()
            .expect("建立 HTTP client");
        Arc::new(Service {
            error,
            input_dir: input_dir.to_path_buf(),
            comfy,
            settings_path: settings_path.to_path_buf(),
            hub,
            lock: Arc::new(tokio::sync::Mutex::new(())),
            working_compute: Mutex::new(HashMap::new()),
            waiting: AtomicI64::new(0),
            cancels: Mutex::new(HashMap::new()),
            last: Mutex::new(Value::Null),
            retire: Mutex::new(Value::Null),
            http,
            ext,
            poses: Arc::new(crate::poses::Poses::load(res)),
            embed: crate::embed::Embedder::new(core.clone()),
            core,
        })
    }

    // ---------------------------------------------------------------- 自訂系統提示詞（設定頁）
    /// 網頁上列出來可以改的系統提示詞：(編號, 名稱, 說明, 一定要保留的佔位符)
    const EDITABLE: [(&'static str, &'static str, &'static str, &'static [&'static str]); 25] = [
        ("t2i", "文生圖改寫（MOSS-Image）", "想法 → Qwen-Image 官方格式的英文長段落（MOSS 也吃這種寫法）。模型要回 JSON：{\"rewritten_prompt\": ..., \"wh_ratio\": ...}，改格式會讀不出來。", &[]),
        ("i2i", "改圖改寫（會讀參考圖）", "改圖、局部重繪、多圖參考用（Qwen 2.1）。一樣要回 JSON（rewritten_prompt、wh_ratio）。", &[]),
        ("anima", "Anima 改寫", "寫成 Danbooru tag＋英文句子。一樣要回 JSON（rewritten_prompt）。", &[]),
        ("zh", "中文對照", "把英文提示詞寫成繁體中文摘要。", &[]),
        ("caption", "看圖寫說明", "看一張圖寫英文說明（含畫風）。", &[]),
        ("caption_qwen", "看圖寫英文段落（MOSS 用）", "看一張圖寫 Qwen-Image 官方格式的英文長段落（反推用 MOSS 時）。要回 JSON：{\"rewritten_prompt\": ..., \"wh_ratio\": ...}。", &[]),
        ("adult_pose", "成人（體位）：對到姿勢時", "通用版模型只寫開頭句和人物／場景／光線，姿勢由程式插入。四個大括號佔位符會換成方向、畫風、性行為名稱、鏡頭，一定要留著；模型要回 JSON：{\"opening\": ..., \"details\": ...}。", &["{orientation}", "{style}", "{act}", "{camera}"]),
        ("adult", "成人（體位）：沒對到姿勢時", "整段交給通用版改寫，直接輸出提示詞文字。", &[]),
        ("adult_pose_anima", "成人（體位）Anima：對到姿勢時", "Anima 用。品質、評級、人數、姿勢 tag 和姿勢原文由程式加，模型只寫外觀／場景 tag 和幾句細節。{act} 會換成姿勢名稱，要留著；模型要回 JSON：{\"tags\": ..., \"details\": ...}。", &["{act}"]),
        ("adult_anima", "成人（體位）Anima：沒對到姿勢時", "Anima 用。整段交給通用版寫成 tag＋英文句子，直接輸出提示詞文字。", &[]),
        ("adult_pick", "成人（體位）：讓 AI 挑姿勢", "程式會在後面自動接上姿勢目錄（一行一筆 id｜中文｜英文）；模型要回 JSON：{\"id\": \"姿勢編號或 none\"}。", &[]),
        ("agent", "生圖助手：工作說明", "助手的角色、每輪要回的三種 JSON（generate／finish／reply）和規則。{model_guide} 換成下面那份寫法、{sizes} 換成尺寸、{loras} 換成 LoRA 清單，一定要留著；JSON 格式改了程式會讀不出來。改完下一輪就生效。", &["{model_guide}", "{sizes}", "{loras}"]),
        ("agent_prompt", "生圖助手：只寫詞模式的工作說明", "助手切到「只寫詞」時用：不畫圖，只回提示詞卡。{target} 換成寫法的用途、{guide} 換成那份寫法、{sizes} 換成尺寸，一定要留著；模型要回 JSON：{\"action\":\"prompt\", …} 或 {\"action\":\"reply\", …}。", &["{target}", "{guide}", "{sizes}"]),
        ("agent_qwen21", "生圖助手：Qwen 2.1 文生圖寫法", "生圖模型是 Qwen 2.1 時，填進工作說明的 {model_guide}；只寫詞模式寫 Qwen 文生圖也用它。", &[]),
        ("agent_qwen_edit", "生圖助手：Qwen 2.1 改圖寫法", "改一張圖（改圖工具、Qwen 附一張圖畫）用。助手第一次要寫改圖指令時會先讀它。", &[]),
        ("agent_qwen_multiref", "生圖助手：Qwen 2.1 多圖參考寫法", "兩張以上參考圖（<image1>、<image2>…）用。", &[]),
        ("agent_moss", "生圖助手：MOSS-Image 提示詞寫法", "生圖模型是 MOSS-Image 時，填進工作說明的 {model_guide}。", &[]),
        ("agent_anima", "生圖助手：Anima 提示詞寫法", "生圖模型是 Anima 時，填進工作說明的 {model_guide}。", &[]),
        ("agent_other", "生圖助手：其他模型提示詞寫法", "其他生圖模型（SDXL 系）用的 {model_guide}。", &[]),
        ("agent_h3_base", "H3 影片台：AI 幫我寫（文生、圖生、首尾幀）", "H3 影片台按「AI 幫我寫」時用（文生影片、圖生影片、首尾幀、接續）。照 MiniMax H3 官方寫法輸出一段英文提示詞，不要加說明。", &[]),
        ("agent_h3_ref", "H3 影片台：AI 幫我寫（多素材參考）", "H3 影片台按「AI 幫我寫」時用（多素材參考、關鍵幀、換角色、特效、換畫風、動作控制）。素材依序叫 <Picture N>、<Video N>、<Audio N>。", &[]),
        ("agent_h3_board", "H3 影片台：AI 幫我寫滿分鏡（素材板）", "H3 影片台素材板按「AI 幫我寫滿分鏡」時用。照素材板的用途寫，回 JSON 分鏡（每一鏡從第幾秒、鏡頭、畫面、台詞、聲音），網頁再組成官方格式。", &[]),
        ("agent_h3_sheet", "影片台：拍攝單 AI 潤飾", "影片台拍攝單按「AI 潤飾」時用。把程式組好的那段提示詞改得更好演：部位＋位置、補看得到的結果，時間戳、<d> 台詞、<Picture N> 一字不改；要回兩個 ```text 區塊（提示詞、另一種語言的對照）。", &[]),
        ("translate", "中英對照：AI 翻句子", "提示詞框「中英對照」裡對照表翻不了的句子交給 AI 翻成繁體中文。模型要一行一段、照編號回「1. 翻譯」，改格式會對不上。", &[]),
        ("director_describe", "導演台：看圖寫角色外觀", "導演台加角色時看參考圖寫外觀說明（只寫固定外觀，不寫姿勢、表情、背景）。", &[]),
    ];

    /// 自訂系統提示詞的字數上限（prompt_save 和設定檔匯入共用）
    pub const PROMPT_MAX_CHARS: usize = 60_000;

    /// 設定檔匯出入用：可以自訂的系統提示詞 (編號, 一定要保留的佔位符)
    pub fn prompt_rules() -> Vec<(&'static str, &'static [&'static str])> {
        Self::EDITABLE.iter().map(|(id, _, _, keep)| (*id, *keep)).collect()
    }

    fn default_system(&self, core: &Core, id: &str) -> String {
        if let Some(t) = crate::agent::default_text(id) {
            return t.into();
        }
        match id {
            "adult_pose" => crate::poses::SYSTEM_POSE.into(),
            "adult" => crate::poses::SYSTEM_ADULT.into(),
            "adult_pose_anima" => crate::poses::SYSTEM_POSE_ANIMA.into(),
            "adult_anima" => crate::poses::SYSTEM_ADULT_ANIMA.into(),
            "adult_pick" => crate::poses::SYSTEM_PICK.trim_end().into(),
            _ => core.default_prompt(id).unwrap_or_default(),
        }
    }

    pub fn prompts_list(&self) -> Result<Value, String> {
        let core = self
            .core
            .as_ref()
            .ok_or_else(|| self.error.clone().unwrap_or_default())?;
        Ok(json!(Self::EDITABLE
            .iter()
            .map(|(id, name, desc, keep)| {
                let custom = core.override_text(id);
                let default = self.default_system(core, id);
                json!({"id": id, "name": name, "desc": desc, "keep": keep, "custom": custom.is_some(),
                       "text": custom.unwrap_or_else(|| default.clone()), "default": default})
            })
            .collect::<Vec<_>>()))
    }

    /// 生圖助手的說明（agent／agent_qwen21／agent_moss／agent_anima／agent_other）和 H3 影片台的寫法（agent_h3_base／agent_h3_ref）：設定頁改過就用改過的，沒有就用預設
    pub fn agent_text(&self, id: &str) -> String {
        self.core
            .as_ref()
            .and_then(|c| c.override_text(id))
            .unwrap_or_else(|| crate::agent::default_text(id).unwrap_or_default().to_string())
    }

    /// 生圖助手本機這顆腦袋實際會載入的模型檔名（找不到模型就是 None，之後載入時會報錯）
    pub fn agent_model(&self, brain: &str) -> Option<String> {
        let core = self.core.as_ref()?;
        core.set_general(self.opt("pe_general").as_str().unwrap_or("auto"));
        core.model_files(&agent_kind(brain), None).ok().map(|(m, _)| file_name(&m))
    }

    /// 生圖助手／認識 LoRA 專用的原子本機模型解析（一次快照 pe_general 並鎖定 model／mmproj／blind）
    pub fn resolve_local_agent(&self, brain: &str, want_vision: bool) -> Result<LocalAgentPlan, String> {
        let core = self
            .core
            .as_ref()
            .ok_or_else(|| self.error.clone().unwrap_or_else(|| "AI 改寫沒裝好".into()))?;
        let pref = self.opt("pe_general");
        let pref = pref.as_str().unwrap_or("auto");
        core.set_general(pref);
        core.resolve_local_agent(pref, brain, want_vision).map_err(|e| e.0)
    }

    /// 「下載讀圖檔」按鈕：見 Core::mmproj_download。brain＝9b／35b（不給就照設定頁的通用模型）
    pub fn clear_cache(&self) -> Result<u64, String> {
        self.core.as_ref().map(|c| c.clear_cache()).unwrap_or_else(|| Err("AI 改寫尚未就緒，暫時無法清理改寫快取".into()))
    }

    pub fn mmproj_download(&self, brain: Option<&str>) -> Result<Option<MmprojGet>, String> {
        let Some(core) = &self.core else {
            return Err(self.error.clone().unwrap_or_else(|| "AI 改寫沒裝好".into()));
        };
        core.set_general(self.opt("pe_general").as_str().unwrap_or("auto"));
        core.mmproj_download(brain).map_err(|e| e.0)
    }

    /// 儲存自訂版本；text 空白（或跟預設一樣）＝還原預設（刪掉自訂檔）
    pub fn prompt_save(&self, id: &str, text: &str) -> Result<Value, String> {
        let core = self
            .core
            .as_ref()
            .ok_or_else(|| self.error.clone().unwrap_or_default())?;
        let (_, name, _, keep) = Self::EDITABLE
            .iter()
            .find(|e| e.0 == id)
            .ok_or_else(|| format!("沒有這個提示詞：{id}"))?;
        let dir = core.overrides.as_ref().ok_or("沒有資料資料夾")?;
        let path = dir.join(format!("{id}.txt"));
        let text = strip(text);
        if text.is_empty() || text == strip(&self.default_system(core, id)) {
            if path.exists() {
                std::fs::remove_file(&path).map_err(|e| format!("還原預設失敗：{e}"))?;
            }
            return Ok(json!({"custom": false}));
        }
        if text.chars().count() > Self::PROMPT_MAX_CHARS {
            return Err("太長了（上限六萬字）".into());
        }
        let missing: Vec<&str> = keep.iter().copied().filter(|k| !text.contains(k)).collect();
        if !missing.is_empty() {
            return Err(format!("「{name}」一定要留著 {}，程式要靠它們填入內容", missing.join("、")));
        }
        std::fs::create_dir_all(dir).map_err(|e| format!("建立 {} 失敗：{e}", dir.display()))?;
        std::fs::write(&path, text).map_err(|e| format!("儲存失敗：{e}"))?;
        Ok(json!({"custom": true}))
    }

    /// 背景：閒置自動關閉
    pub fn start(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move { me.idle_loop().await });
        self.embed.start();
    }

    // ---------------------------------------------------------------- 設定與狀態
    fn opt(&self, k: &str) -> Value {
        let d = settings::pe_defaults()
            .get(k)
            .cloned()
            .unwrap_or(Value::Null);
        match settings::load(&self.settings_path).get(k) {
            None | Some(Value::Null) => d,
            Some(v) => v.clone(),
        }
    }

    fn ngl(&self) -> i64 {
        match self.opt("pe_mode").as_str() {
            Some("cpu") => 0,
            Some("partial") => py::int(&self.opt("pe_partial_layers")).unwrap_or(16),
            _ => 99,
        }
    }

    fn locked(&self) -> bool {
        self.lock.try_lock().is_err()
    }

    /// 漫畫試畫沿用漫畫助手選單。鎖定本機檔案，明選的模型遺失時不可悄悄換另一顆。
    pub fn comic_artist(&self, name: &str) -> Result<LocalAgentPlan, String> {
        if name == "35b" {
            return self.resolve_local_agent(name, false);
        }
        let core = self.core.as_ref().ok_or_else(|| "請先安裝本機生圖助手".to_string())?;
        let brain = if is_big_brain(name) { "35b" } else { "9b" };
        let plan = core.resolve_local_agent(name, brain, false).map_err(|e| e.0)?;
        if !plan.custom || plan.model_name() != name {
            return Err("找不到指定的本機畫家，請重新選擇漫畫助手模型".into());
        }
        Ok(plan)
    }

    pub fn has_general_model(&self, name: &str) -> bool {
        self.core.as_ref().is_some_and(|core| {
            core.general_files().1.iter().any(|file| file_name(file) == name)
        })
    }

    pub fn status(&self) -> Value {
        let Some(core) = &self.core else {
            return json!({"ok": false, "error": self.error});
        };
        core.set_general(self.opt("pe_general").as_str().unwrap_or("auto"));
        let st = core.read_state();
        let idle = py::int(&self.opt("pe_idle")).unwrap_or(120);
        let busy = truthy(st.get("busy"));
        let left = if !st.is_empty() && !busy {
            let last = st.get("last_used").and_then(py::float).unwrap_or_else(now);
            json!(((idle as f64 - (now() - last)).trunc() as i64).max(0))
        } else {
            Value::Null
        };
        let g = |k: &str| st.get(k).cloned().unwrap_or(Value::Null);
        json!({"ok": true, "available": core.available(), "general_models": core.general_choices(), "running": !st.is_empty(), "kind": g("kind"), "ngl": g("ngl"),
               "load_seconds": g("load_seconds"), "busy": busy || self.locked(), "waiting": self.waiting.load(Ordering::SeqCst),
               "idle_left": left, "mode": self.opt("pe_mode"), "modes": modes(),
               "last": self.last.lock().unwrap_or_else(|e| e.into_inner()).clone(),
               "retire": self.retire.lock().unwrap_or_else(|e| e.into_inner()).clone()})
    }

    /// 檔案位置那一層（升級換模型要看 LLM 資料夾）；找不到 AI 改寫節點＝None
    pub fn core(&self) -> Option<Arc<Core>> {
        self.core.clone()
    }

    /// 升級換模型的進度（見 retire 欄位），順便推給網頁
    pub fn set_retire(&self, v: Value) {
        *self.retire.lock().unwrap_or_else(|e| e.into_inner()) = v;
        self.push_status();
    }

    fn push_status(&self) {
        let mut m = Map::from_iter([("type".to_string(), json!("pe"))]);
        if let Value::Object(s) = self.status() {
            m.extend(s);
        }
        self.hub.send(Value::Object(m));
    }

    async fn idle_loop(self: Arc<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if self.locked() {
                continue;
            }
            let c = core.clone();
            let st = run_blocking(move || c.read_state()).await;
            let idle = py::int(&self.opt("pe_idle")).unwrap_or(120) as f64;
            let last = st.get("last_used").and_then(py::float).unwrap_or(0.0);
            if !st.is_empty() && !truthy(st.get("busy")) && now() - last > idle {
                let c = core.clone();
                match run_blocking(move || c.stop("閒置逾時")).await {
                    Ok(_) => eprintln!("llama-server 閒置 {idle} 秒，已關閉"),
                    Err(e) => eprintln!("閒置檢查失敗：{e}"),
                }
                self.push_status();
            }
        }
    }

    pub async fn stop(&self, reason: &str) -> Result<bool, PeError> {
        let Some(core) = self.core.clone() else {
            return Ok(false);
        };
        let r = {
            let _g = self.lock.lock().await;
            let reason = reason.to_string();
            run_blocking(move || core.stop(&reason)).await
        };
        self.push_status();
        r
    }

    /// 按下生成前呼叫：GPU／部分模式的 llama-server 占著顯存，ComfyUI 會爆或變很慢，先關掉（正在改寫就等它寫完）
    pub async fn release_for_generation(&self) -> Result<(), String> {
        self.handoff_generation(false,false).await
    }

    pub async fn before_image(&self,model:Option<u64>,batch:i64,pixels:i64)->Result<(),String>{
        let mode=crate::localsvc::resources::mode(self.opt("memory_policy").as_str());
        let has_local=crate::localsvc::counts().2>0 || self.core.clone().is_some_and(|c| !c.read_state().is_empty());
        let keep=has_local && crate::localsvc::resources::plan(&self.comfy,mode,model,batch,pixels).await;
        self.handoff_generation(keep,mode=="low").await
    }

    async fn handoff_generation(&self,keep:bool,low:bool)->Result<(),String>{
        crate::localsvc::handoff(keep).await?;
        if keep {return Ok(())}
        let Some(core) = self.core.clone() else {
            return Ok(());
        };
        let c = core.clone();
        let st = run_blocking(move || c.read_state()).await;
        if st.is_empty() || (!low && st.get("ngl").and_then(py::int).unwrap_or(0) == 0) {
            return Ok(()); // 沒在跑；CPU 模式不占顯存
        }
        {
            let _g = self.lock.lock().await;
            if let Err(e) = run_blocking(move || core.stop("生圖前讓出顯存")).await {
                eprintln!("生圖前關閉 llama-server 失敗：{e}");
            }
        }
        self.push_status();
        Ok(())
    }

    pub fn cancel(&self, rid: &str) -> bool {
        match self
            .cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(rid)
        {
            Some(t) => {
                t.cancel();
                true
            }
            None => false,
        }
    }

    // ---------------------------------------------------------------- 圖片
    /// 參考圖縮到看得清楚就好（張數越多越小），轉成 PNG
    fn load_images(input_dir: &Path, names: &[String]) -> Result<Vec<Vec<u8>>, PeError> {
        Self::load_paths(&Self::input_paths(input_dir, names))
    }

    fn input_paths(dir: &Path, names: &[String]) -> Vec<PathBuf> {
        names.iter().map(|name| dir.join(file_name(Path::new(name)))).collect()
    }

    fn load_paths(paths: &[PathBuf]) -> Result<Vec<Vec<u8>>, PeError> {
        let n = paths.len();
        let budget = if n <= 1 {
            1024.0 * 1024.0
        } else if n <= 3 {
            640.0 * 640.0
        } else {
            448.0 * 448.0
        };
        paths
            .iter()
            .map(|p| {
                let base = file_name(p);
                let im = image::open(p)
                    .map_err(|e| PeError(format!("讀不到參考圖 {base}：{e}")))?
                    .to_rgb8();
                let (w, h) = (im.width() as f64, im.height() as f64);
                let s = (budget / (w * h)).sqrt();
                let im = if s < 1.0 {
                    let (nw, nh) = (((w * s) as u32).max(28), ((h * s) as u32).max(28));
                    image::imageops::resize(&im, nw, nh, image::imageops::FilterType::Lanczos3)
                } else {
                    im
                };
                let mut out = std::io::Cursor::new(Vec::new());
                im.write_to(&mut out, image::ImageFormat::Png)
                    .map_err(|e| PeError(format!("參考圖轉 PNG 失敗：{e}")))?;
                Ok(out.into_inner())
            })
            .collect()
    }

    // ---------------------------------------------------------------- 串流到 llama-server
    /// 送出請求、邊收邊轉給網頁。zh＝中文摘要：內容改送 zh_delta、思考不送。回傳 (內容, 思考, timings)
    async fn chat(
        &self,
        core: &Core,
        body: &Value,
        em: &Emitter,
        zh: bool,
    ) -> Result<(String, String, Value), Fail> {
        let Some(v) = via() else {
            return self.chat_at(&core.url(), None, body, em, zh).await;
        };
        let mut b = body.clone();
        if v.preset.is_some() {
            b["messages"] = crate::brains::apply(v.preset.as_ref(), &body["messages"], crate::brains::format_note("rewrite"));
        }
        let params = v.preset.as_ref().map(|p| p.params.clone()).unwrap_or_default();
        match &v.remote {
            Some(r) if r.api => {
                let t = b["temperature"].as_f64().unwrap_or(0.7);
                let mt = b["max_tokens"].as_i64().unwrap_or(4096);
                let budget = b["thinking_budget_tokens"].as_i64();
                let mut ab = api_body(&r.model, &b["messages"], t, mt, budget.is_some());
                crate::brains::apply_params(&mut ab, &params, true);
                api_effort(r, &mut ab, budget);
                let (text, think, t) = self.send_api(r, ab, em, zh).await?;
                Ok((crate::brains::with_prefill(v.preset.as_ref(), &text), think, t))
            }
            Some(r) => {
                crate::brains::apply_params(&mut b, &params, false);
                b["model"] = json!(r.model);
                if let Some(m) = b.as_object_mut().filter(|_| r.key.is_some() || r.model != "remote-a3b") {
                    for k in ["timings_per_token", "repeat_penalty", "thinking_budget_tokens", "logit_bias"] {
                        m.remove(k);
                    }
                }
                self.chat_at(&r.base, r.key.as_deref(), &b, em, zh).await
            }
            None => {
                crate::brains::apply_params(&mut b, &params, false);
                self.chat_at(&core.url(), None, &b, em, zh).await
            }
        }
    }

    /// 同 chat，送到指定的 OpenAI 相容網址（雲端助手：SSH 通道的 llama-server，或使用者填的網址＋金鑰）
    async fn chat_at(
        &self,
        base: &str,
        key: Option<&str>,
        body: &Value,
        em: &Emitter,
        zh: bool,
    ) -> Result<(String, String, Value), Fail> {
        self.chat_via(&self.http, base, key, body, em, zh).await
    }

    /// 送一次；伺服器說超過上下文就照 fit_context 收小再送（最多幾次，收不動就把原本的錯誤交出去）
    async fn chat_via(
        &self,
        http: &reqwest::Client,
        base: &str,
        key: Option<&str>,
        body: &Value,
        em: &Emitter,
        zh: bool,
    ) -> Result<(String, String, Value), Fail> {
        let mut smaller: Option<Value> = None;
        for _ in 0..12 {
            let b = smaller.as_ref().unwrap_or(body);
            match self.chat_once(http, base, key, b, em, zh).await {
                Err(Fail::Error(e)) => {
                    let mut nb = b.clone();
                    if !fit_context(&mut nb, &e) {
                        if context_overflow(&e) {
                            return Err(Fail::Error(format!("模型無法容納這次的完整內容。已保留對話和附圖，可換容量更大的模型，或另開對話。原始訊息｜{e}")));
                        }
                        return Err(Fail::Error(e));
                    }
                    em.emit("status", json!({"phase": "generating", "msg": "保留完整對話與附圖，縮短回答上限後重試…"})).await?;
                    smaller = Some(nb);
                }
                other => return other,
            }
        }
        self.chat_once(http, base, key, smaller.as_ref().unwrap_or(body), em, zh).await
    }

    async fn chat_once(
        &self,
        http: &reqwest::Client,
        base: &str,
        key: Option<&str>,
        body: &Value,
        em: &Emitter,
        zh: bool,
    ) -> Result<(String, String, Value), Fail> {
        if let Some(run)=crate::diagnostics::current() {
            crate::diagnostics::remember_secret(&run.store,key);
            run.snapshot("llm_request",body);
        }
        let mut req = http.post(chat_url(base)).json(body);
        if let Some(k) = key.filter(|k| !k.is_empty()) {
            req = req.bearer_auth(k);
        }
        let r = req
            .send()
            .await
            .map_err(|e| Fail::Error(format!("連不到 llama-server：{}", e.without_url())))?;
        let status = r.status();
        if status.as_u16() >= 400 {
            let text = r.text().await.unwrap_or_default();
            return Err(Fail::Error(format!(
                "llama-server 回應 {}：{}",
                status.as_u16(),
                text.chars().take(300).collect::<String>()
            )));
        }
        let (mut content, mut reasoning, mut timings) = (String::new(), String::new(), json!({}));
        let mut stream = r.bytes_stream();
        let mut buf: Vec<u8> = vec![];
        let mut finished = false;
        let (mut refusal, mut finish_reason) = (String::new(), String::new());
        // 上次檢查鬼打牆時的長度：每多 256 個位元組看一次
        let mut seen = (0, 0);
        while !finished {
            let chunk = tokio::select! {
                _ = em.cancel.cancelled() => return Err(Fail::Cancelled),
                c = stream.next() => c,
            };
            let last = match chunk {
                Some(Ok(b)) => {
                    buf.extend_from_slice(&b);
                    false
                }
                Some(Err(e)) => return Err(Fail::Error(format!("llama-server 連線中斷：{}", e.without_url()))),
                None => true,
            };
            // 一行一行處理；最後一段沒有換行也要處理
            let mut lines: Vec<Vec<u8>> = vec![];
            while let Some(i) = buf.iter().position(|&c| c == b'\n') {
                lines.push(buf.drain(..=i).collect());
            }
            if last && !buf.is_empty() {
                lines.push(std::mem::take(&mut buf));
            }
            for raw in lines {
                em.check()?;
                let raw_s = String::from_utf8_lossy(&raw);
                let sline = strip(&raw_s);
                if let Some(data) = sline.strip_prefix("data:").map(strip).filter(|d| *d != "[DONE]") {
                    if let Ok(j) = serde_json::from_str::<Value>(data) {
                        if let Some(ch) = j.get("choices").and_then(Value::as_array).and_then(|a| a.first()) {
                            if let Some(r) = ch.get("delta").and_then(|d| d.get("refusal")).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                                refusal.push_str(r);
                            }
                            if let Some(fr) = ch.get("finish_reason").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                                finish_reason = fr.to_string();
                            }
                        }
                    }
                }
                match sse_delta(sline) {
                    Some(Delta::Content(t)) => {
                        content.push_str(&t);
                        em.emit(if zh { "zh_delta" } else { "content" }, json!({"text": t}))
                            .await?;
                    }
                    Some(Delta::Reasoning(t)) => {
                        reasoning.push_str(&t);
                        if !zh {
                            em.emit("reasoning", json!({"text": t})).await?;
                        }
                    }
                    Some(Delta::Refusal(_) | Delta::FinishReason(_)) => {}
                    Some(Delta::Timings(v)) => timings = v,
                    Some(Delta::Done) => {
                        finished = true;
                        break;
                    }
                    None => {}
                }
            }
            finished |= last;
            if !finished && (content.len() >= seen.0 + 256 || reasoning.len() >= seen.1 + 256) {
                seen = (content.len(), reasoning.len());
                if looping(&content) || looping(&reasoning) {
                    // 斷線 llama-server 就停；寫到一半的交給呼叫的人照常解析（第一份通常是完整的，壞了就照原本的規則重試）
                    eprintln!("模型一直重複同一段，提早停下（內容 {} 字、思考 {} 字）", content.chars().count(), reasoning.chars().count());
                    em.emit("status", json!({"phase": "loop", "msg": "模型開始一直重複同一段，先停下來"})).await?;
                    break;
                }
            }
        }
        crate::diagnostics::snapshot("llm_response", &json!({"content":content,"timings":timings,"finish_reason":finish_reason,"visible_reasoning_chars":reasoning.chars().count()}));
        if !refusal.trim().is_empty() || finish_reason == "content_filter" {
            return Err(Fail::Error(format!("模型拒絕回覆（{}）", if !refusal.trim().is_empty() { refusal.trim() } else { "content_filter" })));
        }
        Ok((content, reasoning, timings))
    }

    /// 排隊拿改寫鎖；排隊時每秒送一次心跳，網頁關掉或取消就放棄
    async fn acquire(&self, em: &Emitter) -> Result<OwnedMutexGuard<()>, Fail> {
        if self.locked() {
            em.emit(
                "status",
                json!({"phase": "queued", "msg": "前面還有改寫在跑，排隊中…"}),
            )
            .await?;
        }
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let _w = Waiting(&self.waiting);
        loop {
            em.check()?;
            match tokio::time::timeout(Duration::from_secs(1), self.lock.clone().lock_owned()).await
            {
                Ok(g) => return Ok(g),
                Err(_) => em.emit("ping", json!({})).await?,
            }
        }
    }

    /// 確保 llama-server 跑著對的模型；GPU 模式先等生圖任務跑完（8GB 放不下兩邊）。回傳載入秒數
    async fn ensure(
        &self,
        core: &Arc<Core>,
        kind: &str,
        ngl: i64,
        em: &Emitter,
    ) -> Result<f64, Fail> {
        if via().is_some_and(|v| v.remote.is_some()) { return Ok(0.0); }
        let (c, k) = (core.clone(), kind.to_string());
        let (model, mm) = run_blocking(move || c.model_files(&k, None)).await?;
        self.ensure_profiled(core, kind, (&model, mm.as_deref()), ngl, em).await.map(|(load, _)| load)
    }

    async fn ensure_with_files(
        &self,
        core: &Arc<Core>,
        kind: &str,
        resolved: (&Path, Option<&Path>),
        ngl: i64,
        em: &Emitter,
        cfg: AgentCompute,
    ) -> Result<f64, Fail> {
        // 這次改寫走外接 API／雲端：不用載本機模型
        if via().is_some_and(|v| v.remote.is_some()) {
            return Ok(0.0);
        }
        if ngl > 0 {
            let mut notified = false;
            loop {
                let l = self.comfy.live();
                if l.running.is_none() && l.queue_remaining == 0 {
                    break;
                }
                if !notified {
                    em.emit("status", json!({"phase": "wait_gen", "msg": "生圖任務還在跑，等它跑完再改寫（8GB 顯卡放不下兩邊）…"})).await?;
                    notified = true;
                }
                em.check()?;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
        let (model_path, mmproj_path) = (resolved.0.to_path_buf(), resolved.1.map(Path::to_path_buf));
        let c = core.clone();
        let want_key = Core::compute_key(kind, ngl, &model_path, mmproj_path.as_deref(), cfg);
        let ready = run_blocking(move || {
            let st = c.read_state();
            !st.is_empty()
                && want_key
                    .as_object()
                    .into_iter()
                    .flatten()
                    .all(|(k, v)| st.get(k) == Some(v))
                && c.health(Duration::from_millis(1500))
        })
        .await;
        if !ready {
            let how = if ngl == 0 {
                "CPU".to_string()
            } else if ngl >= 99 {
                "GPU".to_string()
            } else {
                format!("GPU {ngl} 層")
            };
            em.emit(
                "status",
                json!({"phase": "loading", "msg": format!("載入改寫模型（{kind}，{how}）…")}),
            )
            .await?;
        }
        // 這顆模型大概要多少顯存：ComfyUI 放出這麼多就不用再等
        let need = {
            let (m, mm) = (model_path.clone(), mmproj_path.clone());
            run_blocking(move || {
                let size = |p: &Path| std::fs::metadata(p).map_or(0, |x| x.len());
                vram_need(size(&m), mm.as_deref().map_or(0, size), is_moe(&file_name(&m)), ngl)
            })
            .await
        };
        let (c, kind, comfy, rt, log) = (
            core.clone(),
            kind.to_string(),
            self.comfy.clone(),
            tokio::runtime::Handle::current(),
            core.clone(),
        );
        // 在 llama-server 啟動前（背景執行緒）叫 ComfyUI 卸載模型、釋放顯存。/free 只是設旗標就回 200，
        // 真的卸載在 ComfyUI 的背景執行緒，所以要看 /system_stats 等它放完（2026-10-26 A 卡朋友固定等 1 秒會爆顯存）
        let free_comfy = move |ngl: i64, attempt: u32| {
            if ngl == 0 {
                return;
            }
            let body = json!({"unload_models": true, "free_memory": true});
            match rt.block_on(tokio::time::timeout(
                Duration::from_secs(15),
                comfy.post("/free", &body),
            )) {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => return eprintln!("ComfyUI /free 失敗：{e}"),
                Err(_) => return eprintln!("ComfyUI /free 失敗：逾時"),
            }
            let (max, settle) = if attempt == 0 { (20, 4) } else { (45, 8) };
            let mut w = VramWait::new(need, Duration::from_secs(max), Duration::from_secs(settle));
            let t0 = Instant::now();
            let why = loop {
                let stats = rt.block_on(tokio::time::timeout(Duration::from_secs(3), comfy.get("/system_stats")));
                // 別的程式也能用的顯存＝vram_free 扣掉 PyTorch 自己快取著的那份
                let free = stats.ok().and_then(Result::ok).and_then(|s| {
                    let d = s["devices"].get(0)?;
                    Some(d["vram_free"].as_u64()?.saturating_sub(d["torch_vram_free"].as_u64().unwrap_or(0)))
                });
                let Some(free) = free else {
                    std::thread::sleep(Duration::from_secs(if attempt == 0 { 1 } else { 3 }));
                    break "no_stats";
                };
                if let Some(why) = w.push(t0.elapsed().as_secs_f64(), free) {
                    log.log_line(&format!("等 ComfyUI 讓出顯存：{why}，剩 {:.1}GB／要約 {:.1}GB，{:.1} 秒", free as f64 / 1e9, need as f64 / 1e9, t0.elapsed().as_secs_f64()));
                    break why;
                }
                std::thread::sleep(Duration::from_millis(500));
            };
            crate::diagnostics::event("comfy_vram_wait", json!({"attempt": attempt, "result": why, "need": need, "seconds": t0.elapsed().as_secs_f64()}));
        };
        let (started, load) = run_blocking(move || {
            c.ensure_resolved(
                &kind,
                &model_path,
                mmproj_path.as_deref(),
                ngl,
                cfg,
                free_comfy,
                Duration::from_secs(180),
            )
        })
        .await?;
        if started {
            self.push_status();
        }
        Ok(load)
    }

    /// （持有改寫鎖時呼叫）送出請求；JSON 壞掉就換種子重試一次。回傳 (原始輸出, 思考, timings, 解析結果)
    #[allow(clippy::too_many_arguments)]
    async fn generate(
        &self,
        core: &Core,
        msgs: &Value,
        task: &str,
        prev: &str,
        temperature: f64,
        seed: i64,
        think: Option<i64>,
        kind: &str,
        request: &str,
        em: &Emitter,
    ) -> Result<(String, String, Value, Option<Parsed>), Fail> {
        let (mut raw, mut reasoning, mut timings, mut parsed) =
            (String::new(), String::new(), json!({}), None);
        // 通用模型（Anima、Qwen 反推走這條）是 MoE 時要加 presence_penalty，跟聊天一樣
        let model_name = if matches!(kind, "adult" | "adult_vision") {
            rewrite_model_name(core, kind).unwrap_or_default()
        } else {
            String::new()
        };
        let mut msgs = msgs.clone();
        core.set_busy(1);
        let r: Result<(), Fail> = async {
            for attempt in 0..2 {
                if attempt > 0 {
                    em.emit(
                        "status",
                        json!({"phase": "retry", "msg": "輸出格式壞掉，換個種子重試一次…"}),
                    )
                    .await?;
                    em.emit("reset", json!({})).await?;
                }
                em.emit("status", json!({"phase": "generating", "msg": "改寫中…"}))
                    .await?;
                let (reply, spent) = format_attempt(attempt, self
                    .chat(
                        core,
                        &tune_for(
                            &model_name,
                            with_think_budget(
                                payload(
                                    &msgs,
                                    temperature,
                                    seed + attempt,
                                    think.is_some(),
                                    Some(official_max_tokens(kind)),
                                    true,
                                ),
                                think,
                            ),
                        ),
                        em,
                        false,
                    )).await;
                (raw, reasoning, timings) = reply?;
                parsed = parse_output(&raw, task, prev);
                if let Some(p) = &parsed {
                    let missing = missing_visible_text(&p.prompt, request);
                    if !missing.is_empty() {
                        if let Some(a) = msgs.as_array_mut() {
                            a.push(json!({"role":"assistant","content":raw}));
                            a.push(json!({"role":"user","content":format!("Your rewritten prompt omitted these exact strings to display in the image: {}. Include every string verbatim, in quotes, at its requested position. Return the complete corrected JSON.", dumps(&json!(missing)))}));
                        }
                        parsed = None;
                        if spent { break; }
                        continue;
                    }
                }
                // Anima 只給 tag、沒寫英文句子：換種子再寫一次，第二次還是沒有就用這份
                if task == "anima"
                    && attempt == 0
                    && !spent
                    && parsed.as_ref().is_some_and(|p| !anima_has_sentences(&p.prompt))
                {
                    eprintln!("Anima 改寫沒有英文句子，換種子重寫");
                    continue;
                }
                if parsed.is_some() || spent {
                    break;
                }
                eprintln!(
                    "改寫輸出無法解析：{:?}",
                    raw.chars().take(300).collect::<String>()
                );
            }
            Ok(())
        }
        .await;
        core.set_busy(0);
        r?;
        Ok((raw, reasoning, timings, parsed))
    }

    /// 一次改寫。回傳結果（給網頁的 result 事件）
    async fn rewrite(&self, core: &Arc<Core>, body: &Value, em: &Emitter) -> Result<Value, Fail> {
        let s = |k: &str| match body.get(k) {
            Some(Value::String(v)) => strip(v).to_string(),
            Some(v) if truthy(Some(v)) => str_of(v),
            _ => String::new(),
        };
        let task = match body.get("task") {
            None => "t2i".to_string(),
            Some(v) => str_of(v),
        };
        if !TASKS.contains(&task.as_str()) {
            return Err(Fail::Error(format!("未知的改寫類型：{task}")));
        }
        let (mut idea, mut prev, mut instruction) = (s("idea"), s("prev"), s("instruction"));
        let last_version = prev.clone();
        // 微調＝「原本的想法＋調整指令」合成一句新想法，照原本的類型（base）重新改寫一次。
        // 改寫模型（Qwen-Image 2.1 PE）只學過「簡短想法 → 完整提示詞」和「改圖指令 → 精確指令」兩種工作；
        // 舊版叫它回逐段補丁，2026-10-09 實測會寫出「換成一字不改的原文、刪除欄位寫文字」這種補丁，
        // 新舊段落並存。官方範例和社群工具也都沒有多輪修改，所以新版不再用補丁（apply_patch 只留著跟 pe_core.py 對照）
        let mut refined: Option<String> = None;
        let task = if task == "refine" {
            let source = if idea.is_empty() {
                prev.clone()
            } else {
                idea.clone()
            };
            if source.is_empty() || instruction.is_empty() {
                return Err(Fail::Error(
                    "微調需要原本的想法（或上一版）和調整指令".into(),
                ));
            }
            idea = merge_request(&source, &instruction);
            (prev, instruction) = (String::new(), String::new());
            refined = Some(idea.clone());
            match body.get("base").map(str_of).as_deref() {
                Some(b @ ("t2i" | "anima" | "i2i" | "adult")) => b.to_string(),
                _ => "t2i".to_string(),
            }
        } else {
            task
        };
        let captioning = task == "caption" || task == "caption_qwen";
        if captioning {
            let tags: Vec<String> = body.get("tags").and_then(Value::as_array).into_iter().flatten().map(str_of).collect();
            (prev, instruction) = (String::new(), caption_hint(&tags));
        }
        if !captioning && idea.is_empty() {
            return Err(Fail::Error("請先輸入想法".into()));
        }
        if task == "adult" {
            return self.adult(core, body, &idea, refined, em).await;
        }
        let mut names: Vec<String> = body
            .get("images")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|n| truthy(Some(n)))
            .map(str_of)
            .take(10)
            .collect();
        if task == "i2i" && names.is_empty() {
            return Err(Fail::Error("圖生圖類的改寫需要參考圖".into()));
        }
        if captioning {
            if names.is_empty() {
                return Err(Fail::Error("寫說明需要一張圖".into()));
            }
            names.truncate(1);
        }
        let images = if names.is_empty() {
            vec![]
        } else {
            let dir = self.input_dir.clone();
            run_blocking(move || Service::load_images(&dir, &names)).await?
        };
        let temperature = match body.get("temperature") {
            None => py::float(&self.opt("pe_temperature")).unwrap_or(1.0),
            Some(v) => py::float(v).ok_or_else(|| Fail::Error("temperature 要是數字".into()))?,
        };
        let seed = match py::or(body.get("seed"), None) {
            None => 0,
            Some(v) => py::int(v).ok_or_else(|| Fail::Error("seed 要是整數".into()))?,
        };
        let think = if body.get("effort").is_none() && body.get("think").is_none() && truthy(Some(&self.opt("pe_think"))) {
            Some(PE_THINK_BUDGET)
        } else { request_budget(body) };
        let noct = truthy(body.get("noct_anime"));
        let ratio = py::or(body.get("ratio"), None)
            .map(str_of)
            .unwrap_or_default(); // 不去空白（跟舊版的快取鍵一致）
        let want_zh = truthy(Some(
            &body.get("zh").cloned().unwrap_or_else(|| self.opt("pe_zh")),
        ));
        let ngl = self.ngl();
        // 用哪顆模型：一律通用模型 9B／35B（2026-10-27 預設改通用、2026-10-30 官方 PE 整個拿掉，見 rewrite_kind）
        core.set_general(self.opt("pe_general").as_str().unwrap_or("auto"));
        let kind = rewrite_kind(&task, captioning, !images.is_empty()).to_string();
        let model_name = rewrite_model_name(core, &kind)?;
        let mut parts = vec![
            ("task", json!(task)),
            ("idea", json!(idea)),
            ("prev", json!(prev)),
            ("instruction", json!(instruction)),
            ("ratio", json!(ratio)),
            ("temperature", json!(py::round(temperature, 3))),
            ("seed", json!(seed)),
            ("think", json!(think.is_some())),
            ("effort", json!(effort_word(think))),
            ("noct_anime", json!(noct)),
            ("model", json!(model_name)),
        ];
        // 自訂了系統提示詞：快取要分開（沒自訂時鍵跟舊版 Python 一樣，兩邊共用快取）
        if let Some(t) = core.override_text(&task).or_else(|| core.default_differs_from_node(&task)) {
            parts.push(("system", json!(sha256_hex(t.as_bytes()))));
        }
        // Anima 版、文生圖版也照助手的做法查體位庫（網頁選「自動」永遠不會走「成人（體位）」；2026-10-28 實測 9B 不認得乳交，
        // 五種思考設定都寫成 nipple clamp、chest milking，畫出夾鍊子、兩根）：附 Term 那行，寫完照體位庫補正
        let pose_note = matches!(task.as_str(), "anima" | "t2i").then(|| self.poses.term_note(&idea)).flatten();
        if let Some(n) = &pose_note {
            parts.push(("pose", n["id"].clone()));
        }
        // 外掛寫法（2026-10-29）：這個家族的寫法接了使用者的 skill，照想法挑段接在使用者訊息後面（快取鍵帶挑到的內容）。
        // 裝了 Qwen3-Embedding 就照意思挑，沒有就照關鍵字（embed.rs）
        let skill = skill_guide(&task, &s("family"))
            .zip(self.settings_path.parent())
            .and_then(|(g, data)| crate::skills::for_guide(data, &self.settings_path, g));
        let skill_note = match &skill {
            Some(sk) => Some(self.embed.pick_block(sk, &format!("{idea} {instruction}"), crate::skills::PICK_WRITE).await),
            None => None,
        }
        .filter(|t| !t.is_empty());
        if let Some(t) = &skill_note {
            parts.push(("skill", json!(sha256_hex(t.as_bytes()))));
        }
        if let Some(v) = via() {
            parts.extend(v.cache_parts());
        }
        let key = core.cache_key(&parts, Some(&images));
        let use_cache = truthy(Some(&body.get("cache").cloned().unwrap_or(json!(true))));
        let t0 = Instant::now();
        let mut result = match use_cache.then(|| core.cache_get(&key)).flatten()
            .filter(|hit| missing_visible_text(hit.get("prompt").and_then(Value::as_str).unwrap_or(""), &idea).is_empty()) {
            Some(mut hit) => {
                // 舊快取可能是校正規則加入前存的（重複套用結果不變）
                if task == "anima" {
                    if let Some(p) = hit.get("prompt").and_then(Value::as_str) {
                        let fixed = fix_anima_tags(p);
                        hit.insert("prompt".into(), json!(fixed));
                    }
                }
                hit.insert("cached".into(), json!(true));
                hit.insert("seconds".into(), json!(0.0));
                hit.insert("load_seconds".into(), json!(0.0));
                em.emit("status", json!({"phase": "cached", "msg": "同樣的輸入改寫過了，直接用上次的結果（快取）"})).await?;
                hit
            }
            None => {
                let mut msgs =
                    core.build_messages(&task, &idea, &images, &prev, &instruction, noct, &ratio)?;
                if let (Some(t), Some(m)) = (&skill_note, msgs.get_mut(1)) {
                    append_text(m, t);
                }
                if let (Some(n), Some(Value::String(u))) = (&pose_note, msgs.get_mut(1).map(|m| &mut m["content"])) {
                    u.push_str("\n\n");
                    u.push_str(&crate::poses::Poses::term_line(n));
                }
                let (load, (raw, reasoning, timings, parsed)) = {
                    let _g = self.acquire(em).await?;
                    let load = self.ensure(core, &kind, ngl, em).await?;
                    (
                        load,
                        self.generate(
                            core,
                            &msgs,
                            &task,
                            &prev,
                            temperature,
                            seed,
                            think,
                            &kind,
                            &idea,
                            em,
                        )
                        .await?,
                    )
                };
                let tps = match timings.get("predicted_per_second").and_then(py::float) {
                    Some(x) if x != 0.0 => json!(py::round(x, 1)),
                    _ => json!(0), // Python：round(0, 1) 是整數 0
                };
                let mut r = Map::new();
                r.insert("reasoning".into(), json!(reasoning));
                r.insert(
                    "tokens".into(),
                    timings.get("predicted_n").cloned().unwrap_or(Value::Null),
                );
                r.insert("tps".into(), tps);
                r.insert("cached".into(), json!(false));
                r.insert("load_seconds".into(), json!(py::round(load, 2)));
                r.insert(
                    "seconds".into(),
                    json!(py::round(t0.elapsed().as_secs_f64(), 2)),
                );
                r.insert("model_kind".into(), json!(kind));
                match parsed {
                    None => {
                        // 讀不出來就退回原文：微調退回上一版
                        let back = if refined.is_some() && !last_version.is_empty() {
                            &last_version
                        } else {
                            &idea
                        };
                        let n = raw.chars().count();
                        r.insert("prompt".into(), json!(back));
                        r.insert("wh_ratio".into(), json!(""));
                        r.insert("ratio_follow".into(), json!(""));
                        r.insert("fallback".into(), json!(true));
                        r.insert("note".into(), json!("模型輸出的格式壞掉，重試後還是讀不出來，先退回原文。可以按「重新改寫」再試一次。"));
                        r.insert(
                            "raw".into(),
                            json!(raw.chars().skip(n.saturating_sub(1500)).collect::<String>()),
                        );
                    }
                    Some(p) => {
                        let pose = pose_note.as_ref().and_then(|n| n["id"].as_str()).and_then(|id| self.poses.get(id));
                        let (posed, pose_msg) = crate::agent::polish(pose, task == "anima", &p.prompt, &idea);
                        let prompt = if noct {
                            fix_noct_anime(&posed)
                        } else if task == "anima" {
                            fix_anima_tags(&posed)
                        } else {
                            posed
                        };
                        r.insert("prompt".into(), json!(prompt));
                        let ratio = if task == "caption_qwen" {
                            images.first().and_then(|b| image_ratio(b)).unwrap_or(p.wh_ratio.clone())
                        } else {
                            p.wh_ratio.clone()
                        };
                        r.insert("wh_ratio".into(), json!(ratio));
                        r.insert("ratio_follow".into(), json!(p.ratio_follow));
                        r.insert("fallback".into(), json!(false));
                        // 體位庫補正寫在說明裡，使用者看得到改了什麼
                        let note = [result_note(&p).to_string(), pose_msg.unwrap_or_default()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("；");
                        r.insert("note".into(), json!(note));
                        let keep: Map<String, Value> = [
                            "prompt",
                            "wh_ratio",
                            "ratio_follow",
                            "reasoning",
                            "fallback",
                            "note",
                            "tokens",
                        ]
                        .iter()
                        .map(|k| (k.to_string(), r[*k].clone()))
                        .collect();
                        core.cache_put(&key, &Value::Object(keep));
                    }
                }
                r
            }
        };
        if let Some(i) = &refined {
            result.insert("idea".into(), json!(i)); // 合成後的想法：下一次微調從這裡接著改
        }
        if want_zh && !truthy(result.get("fallback")) {
            let prompt = result.get("prompt").map(str_of).unwrap_or_default();
            let (zh, secs) = self.zh(core, &prompt, em, crate::agent::think_budget(body["zh_effort"].as_str().unwrap_or("off"))).await?;
            result.insert("zh".into(), json!(zh));
            result.insert("zh_seconds".into(), json!(secs));
        }
        let mut last: Map<String, Value> = [
            "seconds",
            "load_seconds",
            "tokens",
            "tps",
            "cached",
            "model_kind",
        ]
        .iter()
        .map(|k| {
            (
                k.to_string(),
                result.get(*k).cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
        last.insert("at".into(), json!(now()));
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Value::Object(last);
        if truthy(Some(&self.opt("pe_close_after"))) && !self.locked() {
            let c = core.clone();
            if let Err(e) = run_blocking(move || c.stop("設定：改寫完立刻關閉")).await {
                eprintln!("改寫完關閉 llama-server 失敗：{e}");
            }
        } else {
            core.touch();
        }
        self.push_status();
        Ok(Value::Object(result))
    }

    /// 成人（體位）改寫：姿勢（選單 → 名稱／口語比對 → 模型從目錄挑）＋通用版去審查模型寫開頭和細節，
    /// 姿勢的幾何描述由程式原封不動插在中間（poses.rs 開頭有實測說明）。對不到姿勢就整段交給通用版改寫。
    async fn adult(
        &self,
        core: &Arc<Core>,
        body: &Value,
        idea: &str,
        refined: Option<String>,
        em: &Emitter,
    ) -> Result<Value, Fail> {
        let poses = self.poses.clone();
        let temperature = body.get("temperature").and_then(py::float).unwrap_or(0.7);
        let seed = body.get("seed").and_then(py::int).unwrap_or(1);
        let use_control = truthy(body.get("pose_control"));
        let anime = truthy(body.get("noct_anime"))
            || [
                "動漫",
                "anime",
                "插畫",
                "二次元",
                "卡通",
                "illustration",
                "manga",
            ]
            .iter()
            .any(|k| idea.to_lowercase().contains(k));
        let want = body.get("pose").map(str_of).unwrap_or_default();
        // 目前的生圖模型是 Anima：寫成 Danbooru tag＋英文句子（姿勢 tag 由程式加）
        let anima = body.get("target").map(str_of).as_deref() == Some("anima");
        core.set_general(self.opt("pe_general").as_str().unwrap_or("auto"));
        let model_name = rewrite_model_name(core, "adult")?;
        // 系統提示詞：設定頁可以自訂（data\pe_prompts\adult_*.txt），沒有就用 poses.rs 的預設
        let sys_pose = if anima {
            core.override_text("adult_pose_anima")
                .unwrap_or_else(|| crate::poses::SYSTEM_POSE_ANIMA.into())
        } else {
            core.override_text("adult_pose")
                .unwrap_or_else(|| crate::poses::SYSTEM_POSE.into())
        };
        let sys_adult = if anima {
            core.override_text("adult_anima")
                .unwrap_or_else(|| crate::poses::SYSTEM_ADULT_ANIMA.into())
        } else {
            core.override_text("adult")
                .unwrap_or_else(|| crate::poses::SYSTEM_ADULT.into())
        };
        let sys_pick = core
            .override_text("adult_pick")
            .unwrap_or_else(|| crate::poses::SYSTEM_PICK.into());
        let want_zh = truthy(Some(
            &body.get("zh").cloned().unwrap_or_else(|| self.opt("pe_zh")),
        ));
        let mut parts = vec![
            ("task", json!("adult")),
            ("effort", json!(effort_word(request_budget(body)))),
            ("idea", json!(idea)),
            ("pose", json!(want)),
            ("pose_control", json!(use_control)),
            ("anime", json!(anime)),
            ("temperature", json!(py::round(temperature, 3))),
            ("seed", json!(seed)),
            ("model", json!(model_name)),
            ("poses", json!(poses.list.len())),
            (
                "system",
                json!(sha256_hex(
                    format!(
                        "{sys_pose}
{sys_adult}
{sys_pick}"
                    )
                    .as_bytes()
                )),
            ),
        ];
        if anima {
            parts.push(("target", json!("anima")));
        }
        if let Some(v) = via() {
            parts.extend(v.cache_parts());
        }
        let key = core.cache_key(&parts, None);
        let t0 = Instant::now();
        let ngl = self.ngl();
        let use_cache = truthy(Some(&body.get("cache").cloned().unwrap_or(json!(true))));
        let mut result = if let Some(mut hit) = use_cache.then(|| core.cache_get(&key)).flatten() {
            hit.insert("cached".into(), json!(true));
            hit.insert("seconds".into(), json!(0.0));
            hit.insert("load_seconds".into(), json!(0.0));
            em.emit(
                "status",
                json!({"phase": "cached", "msg": "同樣的輸入改寫過了，直接用上次的結果（快取）"}),
            )
            .await?;
            hit
        } else {
            let _g = self.acquire(em).await?;
            let load = self.ensure(core, "adult", ngl, em).await?;
            core.set_busy(1);
            let r: Result<Map<String, Value>, Fail> = async {
                // 1. 姿勢：選單指定 → 想法裡的名稱／口語 → 模型從目錄挑
                let mut how = String::new();
                let mut pose = match want.as_str() {
                    "" | "auto" => None,
                    "none" => {
                        how = "不用姿勢".into();
                        None
                    }
                    id => poses.get(id).inspect(|_| how = "選單".into()),
                };
                if pose.is_none() && how.is_empty() {
                    if let Some((p, name)) = poses.find(idea) {
                        how = format!("想法裡的「{name}」");
                        pose = Some(p);
                    }
                }
                // 護欄已拆：不再用 looks_sexual 擋，成人改寫模式沒對到體位就直接讓助手挑
                if pose.is_none() && how.is_empty() && !poses.list.is_empty() {
                    em.emit("status", json!({"phase": "pick", "msg": "從姿勢大彙整挑姿勢…"})).await?;
                    let msgs = json!([
                        {"role": "system", "content": format!("{sys_pick}{}", poses.catalog())},
                        {"role": "user", "content": idea},
                    ]);
                    let (raw, _, _) = self
                        .chat(core, &budget_payload(&msgs, 0.2, seed, 200, request_budget(body)), em, false)
                        .await?;
                    let id = json_obj(&raw)
                        .and_then(|o| o.get("id").map(str_of))
                        .unwrap_or_default();
                    if let Some(p) = poses.get(id.trim()) {
                        how = "模型挑選".into();
                        pose = Some(p);
                    }
                }
                em.emit("reset", json!({})).await?;
                em.emit("status", json!({"phase": "generating", "msg": "改寫中…"})).await?;
                let style = if anime { "anime illustration" } else { "realistic photograph" };
                let mut r = Map::new();
                let (prompt, ratio, timings, fallback) = match pose {
                    Some(p) => {
                        let (camera, orient) = p.camera(idea, use_control);
                        let act = if anima { p.english.first().cloned().unwrap_or_else(|| p.zh.clone()) } else { p.act_phrase() };
                        let sys = sys_pose
                            .replace("{orientation}", &orient)
                            .replace("{style}", style)
                            .replace("{act}", &act)
                            .replace("{camera}", &camera);
                        let msgs = json!([{"role": "system", "content": sys}, {"role": "user", "content": idea}]);
                        let mut out = None;
                        let mut timings = json!({});
                        for attempt in 0..2 {
                            let (reply, spent) = format_attempt(attempt, self
                                .chat(core, &tune_for(&model_name, budget_payload(&msgs, temperature, seed + attempt, 1500, request_budget(body))), em, false)).await;
                            let (raw, _, t) = reply?;
                            timings = t;
                            out = json_obj(&raw).and_then(|o| {
                                let de = o.get("details").map(str_of).unwrap_or_default();
                                if anima {
                                    // 模型有時把 tags 寫成陣列：接成逗號分隔
                                    let tags = match o.get("tags") {
                                        Some(Value::Array(a)) => a.iter().map(str_of).collect::<Vec<_>>().join(", "),
                                        v => v.map(str_of).unwrap_or_default(),
                                    };
                                    // 沒有逗號＝tag 黏成一串分不開：第一次重寫，第二次就只用程式加的 tag
                                    let tags = if tags.contains(',') { tags } else if !spent { return None } else { String::new() };
                                    return Some(p.assemble_anima(&tags, &de));
                                }
                                let op = o.get("opening").map(str_of).filter(|s| !s.trim().is_empty())?;
                                Some(p.assemble(&op, &de))
                            });
                            if out.is_some() || spent {
                                break;
                            }
                            em.emit("reset", json!({})).await?;
                        }
                        r.insert("pose".into(), json!({"id": p.id, "zh": p.zh, "how": how,
                            "control": p.control.as_ref().filter(|_| use_control).map(|c| json!({"depth": c.depth, "pose": c.pose}))}));
                        match out {
                            Some(prompt) => (prompt, crate::poses::wh_ratio(&orient).to_string(), timings, false),
                            None => (idea.to_string(), String::new(), timings, true),
                        }
                    }
                    None => {
                        let msgs = json!([
                            {"role": "system", "content": sys_adult},
                            {"role": "user", "content": idea},
                        ]);
                        let (raw, _, t) = self
                            .chat(core, &tune_for(&model_name, budget_payload(&msgs, temperature, seed, 1500, request_budget(body))), em, false)
                            .await?;
                        let text = THINK.replace_all(&raw, "");
                        let text = FENCE.replace_all(strip(&text), "");
                        let text = if anima { crate::poses::safe_anima(text.trim()) } else { crate::poses::adultify(text.trim()) };
                        r.insert("pose".into(), json!({"id": null, "how": if how.is_empty() { "沒對到姿勢".to_string() } else { how }}));
                        let empty = text.is_empty();
                        (if empty { idea.to_string() } else { text }, String::new(), t, empty)
                    }
                };
                let tps = match timings.get("predicted_per_second").and_then(py::float) {
                    Some(x) if x != 0.0 => json!(py::round(x, 1)),
                    _ => json!(0),
                };
                r.insert("prompt".into(), json!(prompt));
                r.insert("wh_ratio".into(), json!(ratio));
                r.insert("ratio_follow".into(), json!(""));
                r.insert("fallback".into(), json!(fallback));
                r.insert("note".into(), json!(if fallback { "模型輸出的格式壞掉，先退回原文。可以按「重新改寫」再試一次。" } else { "" }));
                r.insert("reasoning".into(), json!(""));
                r.insert("tokens".into(), timings.get("predicted_n").cloned().unwrap_or(Value::Null));
                r.insert("tps".into(), tps);
                Ok(r)
            }
            .await;
            core.set_busy(0);
            let mut r = r?;
            if !truthy(r.get("fallback")) {
                core.cache_put(&key, &Value::Object(r.clone()));
            }
            r.insert("cached".into(), json!(false));
            r.insert("load_seconds".into(), json!(py::round(load, 2)));
            r.insert(
                "seconds".into(),
                json!(py::round(t0.elapsed().as_secs_f64(), 2)),
            );
            r
        };
        result.insert("model_kind".into(), json!("adult"));
        if let Some(i) = &refined {
            result.insert("idea".into(), json!(i));
        }
        if want_zh && !truthy(result.get("fallback")) {
            let prompt = result.get("prompt").map(str_of).unwrap_or_default();
            let (zh, secs) = self.zh(core, &prompt, em, crate::agent::think_budget(body["zh_effort"].as_str().unwrap_or("off"))).await?;
            result.insert("zh".into(), json!(zh));
            result.insert("zh_seconds".into(), json!(secs));
        }
        let mut last: Map<String, Value> = [
            "seconds",
            "load_seconds",
            "tokens",
            "tps",
            "cached",
            "model_kind",
        ]
        .iter()
        .map(|k| {
            (
                k.to_string(),
                result.get(*k).cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
        last.insert("at".into(), json!(now()));
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Value::Object(last);
        if truthy(Some(&self.opt("pe_close_after"))) && !self.locked() {
            let c = core.clone();
            if let Err(e) = run_blocking(move || c.stop("設定：改寫完立刻關閉")).await {
                eprintln!("改寫完關閉 llama-server 失敗：{e}");
            }
        } else {
            core.touch();
        }
        self.push_status();
        Ok(Value::Object(result))
    }

    /// 英文結果 → 繁體中文摘要（另一次請求，用目前已載入的模型）
    async fn zh(
        &self,
        core: &Arc<Core>,
        prompt: &str,
        em: &Emitter,
        budget: Option<i64>,
    ) -> Result<(String, f64), Fail> {
        let mut parts = vec![("task", json!("zh")), ("idea", json!(prompt)), ("effort", json!(effort_word(budget)))];
        if let Some(v) = via() { parts.extend(v.cache_parts()); }
        if let Some(t) = core.override_text("zh") {
            parts.push(("system", json!(sha256_hex(t.as_bytes()))));
        }
        let key = core.cache_key(&parts, None);
        if let Some(hit) = core.cache_get(&key) {
            return Ok((hit.get("prompt").map(str_of).unwrap_or_default(), 0.0));
        }
        let t0 = Instant::now();
        em.emit("status", json!({"phase": "zh", "msg": "產生中文對照…"}))
            .await?;
        let raw = {
            let _g = self.acquire(em).await?;
            let st = core.read_state();
            let ngl = self.ngl();
            let kind = match st.get("kind") {
                Some(k) if !st.is_empty() && st.get("ngl").and_then(py::int) == Some(ngl) => {
                    general_kind(&str_of(k)).to_string()
                }
                _ => "adult".to_string(),
            };
            self.ensure(core, &kind, ngl, em).await?;
            let msgs = core.build_messages("zh", prompt, &[], "", "", false, "")?;
            core.set_busy(1);
            let r = self
                .chat(
                    core,
                    &budget_payload(&msgs, 0.7, 0, 1024, budget),
                    em,
                    true,
                )
                .await;
            core.set_busy(0);
            r?.0
        };
        let zh = parse_output(&raw, "zh", "")
            .map(|p| p.prompt)
            .unwrap_or_default();
        if !zh.is_empty() {
            core.cache_put(&key, &json!({"prompt": zh}));
        }
        Ok((zh, py::round(t0.elapsed().as_secs_f64(), 2)))
    }

    /// 反推固定走本機，獨立於改寫的遠端 API、預設與提示詞。
    pub async fn joycaption(self: &Arc<Self>, rid: &str, name: String, prompt: &str) -> Result<String, String> {
        let core = self.core.clone().ok_or_else(|| self.error.clone().unwrap_or_default())?;
        let session = core.clone();
        self.hub_chat(Some(&session), rid, "joycaption", |em| async move {
            let dir = self.input_dir.clone();
            let images = run_blocking(move || Service::load_images(&dir, &[name])).await?;
            let img = images.first().ok_or_else(|| PeError("請先選一張圖片".into()))?;
            let messages = json!([
                {"role":"system","content":"You are a helpful image captioner."},
                {"role":"user","content":[image_part(img),{"type":"text","text":prompt}]}
            ]);
            let _guard = self.acquire(&em).await?;
            self.ensure(&core, "joy", self.ngl(), &em).await?;
            let mut body = payload(&messages, 0.6, 1, false, Some(512), true);
            body["top_p"] = json!(0.9);
            core.set_busy(1);
            let result = self.chat(&core, &body, &em, false).await;
            core.set_busy(0);
            let (raw, _, _) = result?;
            Ok(raw.trim().to_owned())
        }).await
    }


    /// 導演台用：交給通用版去審查模型（35B／9B，有 mmproj 可以看圖）一次對話，回傳去掉思考和 ``` 的文字。
    /// images＝ComfyUI input 裡的檔名。進度（載入中、寫了幾個字）用 hub 送 {"type":"director_llm", rid, msg}；
    /// 網頁按取消走 /api/pe/cancel（同一個 rid）。
    pub async fn general_chat(
        self: &Arc<Self>,
        rid: &str,
        system: &str,
        user: &str,
        images: &[String],
        max_tokens: i64,
        temperature: f64,
    ) -> Result<String, String> {
        self.general_chat_as(rid, system, user, images, max_tokens, temperature, None).await
    }

    /// 同上，但可以指定通用模型：None＝照設定頁的 pe_general（auto 會優先 35B），
    /// "35b"／"9b" 強制那一顆（漫畫台排分鏡預設就用 35B）。
    #[allow(clippy::too_many_arguments)]
    pub async fn general_chat_as(
        self: &Arc<Self>,
        rid: &str,
        system: &str,
        user: &str,
        images: &[String],
        max_tokens: i64,
        temperature: f64,
        model: Option<&str>,
    ) -> Result<String, String> {
        self.general_chat_local(rid, system, user, Self::input_paths(&self.input_dir, images), max_tokens, temperature, model, None, None, None).await
    }

    /// 本機那條，可以套指令預設（API 頁）
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn general_chat_local(
        self: &Arc<Self>,
        rid: &str,
        system: &str,
        user: &str,
        images: Vec<PathBuf>,
        max_tokens: i64,
        temperature: f64,
        model: Option<&str>,
        preset: Option<&crate::brains::Preset>,
        format_note: Option<&str>,
        budget: Option<i64>,
    ) -> Result<String, String> {
        let core = self
            .core
            .clone()
            .ok_or_else(|| self.error.clone().unwrap_or_default())?;
        let c = core.clone();
        let wanted = model.map(str::to_owned);
        self.hub_chat(Some(&core), rid, "director_llm", |em| async move {
            let core = c;
            let imgs = if images.is_empty() {
                vec![]
            } else {
                run_blocking(move || Service::load_paths(&images)).await?
            };
            let explicit = wanted.as_deref().is_some_and(|n| n.to_ascii_lowercase().ends_with(".gguf"));
            let choice = wanted.unwrap_or_else(|| self.opt("pe_general").as_str().unwrap_or("auto").to_string());
            // 本次選擇與權重設定綁在同一份檔案，不寫回全站偏好，也不受 /api/state 更新影響。
            let kind = if imgs.is_empty() { "adult" } else { "adult_vision" };
            let c = core.clone();
            let (model, mmproj) = run_blocking(move || {
                let files = c.model_files_for(kind, Some(&choice))?;
                if explicit && !file_name(&files.0).eq_ignore_ascii_case(&choice) {
                    return err("指定的本機語言模型已不在清單裡，請重新選擇");
                }
                Ok(files)
            }).await?;
            let model_name = file_name(&model);
            let content = if imgs.is_empty() {
                json!(user)
            } else {
                let mut parts: Vec<Value> = imgs.iter().map(|b| image_part(b)).collect();
                parts.push(json!({"type": "text", "text": user}));
                Value::Array(parts)
            };
            let msgs = crate::brains::apply(preset, &json!([{"role": "system", "content": system}, {"role": "user", "content": content}]), format_note);
            crate::diagnostics::snapshot("general_chat_request",&json!({"rid":rid,"messages":msgs,"max_tokens":max_tokens,"temperature":temperature,"kind":kind,"model":model_name}));
            let _g = self.acquire(&em).await?;
            let (_, loaded) = self.ensure_profiled(&core, kind, (&model, mmproj.as_deref()), self.ngl(), &em).await?;
            em.emit("status", json!({"phase": "generating", "msg": "撰寫中…"})).await?;
            core.set_busy(1);
            let seed = (now() * 1000.0) as i64;
            let mut b = tune_for(&model_name, budget_payload(&msgs, temperature, seed, max_tokens, budget));
            if let Some(p) = preset {
                crate::brains::apply_params(&mut b, &p.params, false);
            }
            let out = self.chat(&core, &b, &em, false).await;
            core.set_busy(0);
            let (raw, _, _) = out?;
            self.remember_compute(loaded);
            Ok(clean_reply(&raw))
        })
        .await
    }

    /// 照 API 頁的總機選好的腦袋做一次對話（翻譯、導演台…）。brain＝brains::resolve 的結果；
    /// Cloud 時 cloud＝呼叫端解好的雲端 Remote。Local("")＝照設定頁的 pe_general
    #[allow(clippy::too_many_arguments)]
    pub async fn general_chat_with(
        self: &Arc<Self>,
        rid: &str,
        system: &str,
        user: &str,
        images: &[String],
        max_tokens: i64,
        temperature: f64,
        brain: &crate::brains::Brain,
        cloud: Option<&Remote>,
        preset: Option<&crate::brains::Preset>,
        format_note: Option<&str>,
        budget: Option<i64>,
    ) -> Result<String, String> {
        self.general_chat_paths(rid, system, user, Self::input_paths(&self.input_dir, images),
            max_tokens, temperature, brain, cloud, preset, format_note, budget).await
    }

    /// Only for paths already resolved and checked by the server (gallery, assets or input).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn general_chat_paths(
        self: &Arc<Self>,
        rid: &str,
        system: &str,
        user: &str,
        images: Vec<PathBuf>,
        max_tokens: i64,
        temperature: f64,
        brain: &crate::brains::Brain,
        cloud: Option<&Remote>,
        preset: Option<&crate::brains::Preset>,
        format_note: Option<&str>,
        budget: Option<i64>,
    ) -> Result<String, String> {
        use crate::brains::Brain;
        let (remote, api) = match brain {
            Brain::Local(m) => {
                let m = Some(m.as_str()).filter(|m| !m.is_empty() && *m != "auto" && *m != "page");
                return self.general_chat_local(rid, system, user, images, max_tokens, temperature, m, preset, format_note, budget).await;
            }
            Brain::Cloud => (cloud.ok_or("雲端斷線了：到「雲端」那裡看狀態")?, false),
            Brain::Api { remote, .. } => (remote, true),
        };
        // 看不到圖的 API 模型不送圖（呼叫端要自己給文字說明）
        let send_images = !matches!(brain, Brain::Api { vision: Some(false), .. });
        self.hub_chat(None, rid, "director_llm", |em| async move {
            let imgs = if images.is_empty() || !send_images {
                vec![]
            } else {
                run_blocking(move || Service::load_paths(&images)).await?
            };
            let content = if imgs.is_empty() {
                json!(user)
            } else {
                let mut parts: Vec<Value> = imgs.iter().map(|b| image_part(b)).collect();
                parts.push(json!({"type": "text", "text": user}));
                Value::Array(parts)
            };
            let msgs = crate::brains::apply(preset, &json!([{"role": "system", "content": system}, {"role": "user", "content": content}]), format_note);
            crate::diagnostics::snapshot("general_chat_request", &json!({"rid": rid, "messages": msgs, "max_tokens": max_tokens, "temperature": temperature, "api": api, "model": remote.model}));
            em.check()?;
            em.emit("status", json!({"phase": "generating", "msg": "撰寫中…"})).await?;
            let out = if api {
                let mut b = api_body(&remote.model, &msgs, temperature, max_tokens + budget.unwrap_or(0), budget.is_some());
                if let Some(p) = preset {
                    crate::brains::apply_params(&mut b, &p.params, true);
                }
                api_effort(remote, &mut b, budget);
                self.send_api(remote, b, &em, false).await.map(|(text, think, t)| (crate::brains::with_prefill(preset, &text), think, t))
            } else {
                let seed = (now() * 1000.0) as i64;
                let mut b = budget_payload(&msgs, temperature, seed, max_tokens, budget);
                if let Some(p) = preset {
                    crate::brains::apply_params(&mut b, &p.params, false);
                }
                b["model"] = json!(remote.model);
                if let Some(m) = b.as_object_mut().filter(|_| remote.key.is_some() || remote.model != "remote-a3b") {
                    for k in ["timings_per_token", "repeat_penalty", "thinking_budget_tokens", "logit_bias"] {
                        m.remove(k);
                    }
                }
                self.chat_at(&remote.base, remote.key.as_deref(), &b, &em, false).await
            };
            let (raw, _, _) = out?;
            Ok(clean_reply(&raw))
        })
        .await
    }

    /// 一次只測一組草稿，不寫設定。共用助手鎖和取消通道，避免搶走進行中的模型。
    pub async fn compute_bench(&self, id: &str, vision: bool, profile: &str, cfg: AgentCompute) -> Result<Value, String> {
        let plan = self.resolve_local_agent("35b", vision)?;
        let name = file_name(&plan.model);
        if format!("{}:{name}",plan.kind) != profile || vision != plan.mmproj.is_some() {
            return Err("模型已切換或缺少看圖檔，請重開效能設定".into());
        }
        let core = self.core().ok_or("本機引擎尚未就緒")?;
        let _guard = self.lock.clone().try_lock_owned().map_err(|_|"助手忙碌中，請稍後再測")?;
        let live = self.comfy.live();
        if live.running.is_some() || live.queue_remaining > 0 || truthy(core.read_state().get("busy")) {
            return Err("請等目前工作完成再測".into());
        }
        let ngl = self.ngl();
        if ngl < 99 { return Err("請先在設定頁選 GPU 執行方式".into()); }
        let content = if vision {
            let mut png = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(512,512).write_to(&mut png,image::ImageFormat::Png).map_err(|e|e.to_string())?;
            json!([image_part(png.get_ref()),{"type":"text","text":"Describe the colors and composition in detail."}])
        } else { json!("用繁體中文詳細介紹台灣山區的氣候與地形。".repeat(8)) };
        let c = core.clone();
        let result = self.hub_chat(None,id,"compute_bench",|em| async move {
            let load = self.ensure_with_files(&c, &plan.kind, (&plan.model,plan.mmproj.as_deref()),ngl,&em,cfg).await?;
            em.check()?;
            c.set_busy(1);
            let mut scores = Vec::new();
            for (j, count) in [32,96,96].into_iter().enumerate() {
                em.check()?;
                let b = json!({"messages":[{"role":"user","content":content}],"seed":42,"temperature":0,
                    "stream":true,"max_tokens":count,"ignore_eos":true,"cache_prompt":false,"timings_per_token":true});
                let (_,_,t) = tokio::time::timeout(Duration::from_secs(150),self.chat_at(&c.url(),None,&b,&em,false))
                    .await.map_err(|_|Fail::Error("效能測試逾時".into()))??;
                if j > 0 {
                    let speed = t["predicted_per_second"].as_f64().filter(|v|*v > 0.0)
                        .ok_or_else(||Fail::Error("引擎未回報有效產字速度".into()))?;
                    scores.push(speed);
                }
            }
            Ok(json!({"speed":(scores[0]+scores[1])/2.0,"low":scores[0].min(scores[1]),"runs":scores,"load":load}))
        }).await;
        core.set_busy(0);
        if !core.read_state().is_empty() {
            run_blocking(move || core.stop("結束效能測試")).await.map_err(|e|e.0)?;
        }
        self.push_status();
        result
    }

    pub fn compute_target(&self, vision: bool) -> Result<Value, String> {
        let p = self.resolve_local_agent("35b", vision)?;
        if vision && p.mmproj.is_none() { return Err("這顆模型缺少看圖投影檔".into()); }
        let name = file_name(&p.model);
        Ok(json!({"name":name, "moe":is_moe(&name), "key":format!("{}:{name}",p.kind)}))
    }

    // 同檔案、同用途共用已儲存的配置。沒有逐檔設定就維持各入口原預設，不套別顆的舊全域設定。
    fn shared_profile<'a>(settings: &Value, kind: &'a str, name: &str) -> (&'a str, AgentCompute) {
        let profile = match general_kind(kind) {
            "adult" | "adult@35b" | "adult@9b" => "adult@35b",
            "adult_vision" | "adult_vision@35b" | "adult_vision@9b" => "adult_vision@35b",
            _ => return (kind, AgentCompute::default()),
        };
        let key = format!("{profile}:{name}");
        if let Some(cfg) = settings.get("agent_profiles").and_then(|v| v.get(&key)).and_then(AgentCompute::parse) {
            return (profile, cfg);
        }
        let legacy = if kind == profile { settings.get("agent_compute").and_then(AgentCompute::parse) } else { None };
        (kind, legacy.unwrap_or_default())
    }

    async fn ensure_profiled(
        &self, core: &Arc<Core>, kind: &str, files: (&Path, Option<&Path>), ngl: i64, em: &Emitter,
    ) -> Result<(f64, Option<(String, AgentCompute)>), Fail> {
        let name = file_name(files.0);
        let (kind, cfg) = Self::shared_profile(&Value::Object(settings::load(&self.settings_path)), kind, &name);
        let key = format!("{kind}:{name}");
        let (seconds, used) = match self.ensure_with_files(core, kind, files, ngl, em, cfg).await {
            Ok(load) => (load, cfg),
            Err(Fail::Error(reason)) if cfg != AgentCompute::default() => {
                em.check()?;
                let old = self.working_compute.lock().unwrap_or_else(|e| e.into_inner()).get(&key)
                    .copied().filter(|old| *old != cfg).unwrap_or_default();
                em.emit("status", json!({"phase":"loading","msg":"載入失敗，暫時退回可用設定…"})).await?;
                crate::diagnostics::event("agent_compute_fallback", json!({"reason":reason,"profile":key}));
                (self.ensure_with_files(core, kind, files, ngl, em, old).await?, old)
            }
            Err(e) => return Err(e),
        };
        Ok((seconds, matches!(kind, "adult@35b" | "adult_vision@35b").then_some((key, used))))
    }

    fn remember_compute(&self, loaded: Option<(String, AgentCompute)>) {
        if let Some((key, used)) = loaded {
            self.working_compute.lock().unwrap_or_else(|e| e.into_inner()).insert(key, used);
        }
    }

    /// 共用對話入口（H3／拍攝單／預演等使用）：維持原 9b／35b 挑選規則，不受生圖助手自訂 GGUF 覆蓋牽連
    #[allow(clippy::too_many_arguments)]
    pub async fn agent_chat(
        self: &Arc<Self>,
        rid: &str,
        messages: &Value,
        max_tokens: i64,
        temperature: f64,
        think: Option<i64>,
        brain: &str,
        remote: Option<&Remote>,
        preset: Option<&crate::brains::Preset>,
        format_note: Option<&str>,
    ) -> Result<(String, String), String> {
        self.agent_chat_with_plan(rid, messages, max_tokens, temperature, think, brain, remote, preset, format_note, None).await
    }

    /// 生圖助手／認識 LoRA 專用：本機模式傳入該輪鎖定的 `LocalAgentPlan`，整輪沿用同一組 (kind, model, mmproj) 零競態
    #[allow(clippy::too_many_arguments)]
    pub async fn agent_chat_with_plan(
        self: &Arc<Self>,
        rid: &str,
        messages: &Value,
        max_tokens: i64,
        temperature: f64,
        think: Option<i64>,
        brain: &str,
        remote: Option<&Remote>,
        preset: Option<&crate::brains::Preset>,
        format_note: Option<&str>,
        plan: Option<&LocalAgentPlan>,
    ) -> Result<(String, String), String> {
        // 指令預設（API 頁）：第一則 system 當內建指令，前後照預設加段、格式提醒、最後加預填；取樣參數有填的蓋過去
        let assembled = crate::brains::apply(preset, messages, format_note);
        let messages = &assembled;
        let tune = |b: &mut Value, api: bool| {
            if let Some(p) = preset {
                crate::brains::apply_params(b, &p.params, api);
            }
        };
        crate::diagnostics::snapshot("assistant_request", &json!({"rid":rid,"messages":messages,"max_tokens":max_tokens,"temperature":temperature,"think":think,"brain":brain,"remote":remote.is_some()}));
        let local = if remote.is_none() { self.core.as_ref() } else { None };
        self.hub_chat(local, rid, "agent_llm", |em| async move {
            let seed = (now() * 1000.0) as i64;
            let body = |model: &str| agent_payload(model, messages, temperature, seed, max_tokens, think);
            let busy = if think.is_some() { "思考中…" } else { "撰寫中…" };
            let out = match remote {
                Some(r) if r.api => {
                    em.emit("status", json!({"phase": "generating", "msg": busy})).await?;
                    let mut b = api_body(&r.model, messages, temperature, max_tokens, think.is_some());
                    tune(&mut b, true);
                    api_effort(r, &mut b, think);
                    // 外接 API 只回預填後面的部分：接回去，跟本機一樣
                    self.send_api(r, b, &em, false).await.map(|(text, think, t)| (crate::brains::with_prefill(preset, &text), think, t))
                }
                Some(r) => {
                    em.emit("status", json!({"phase": "generating", "msg": busy})).await?;
                    // 自己架的雲端一律是 35B-A3B（MoE，模型名稱 remote-a3b）；網址模式用使用者填的名稱
                    let mut b = body(&r.model);
                    tune(&mut b, false);
                    b["model"] = json!(r.model);
                    if r.key.is_some() || r.model != "remote-a3b" {
                        // 別家伺服器（vLLM、OpenRouter…）不一定認得 llama.cpp 專用的欄位
                        if let Some(m) = b.as_object_mut() {
                            m.remove("timings_per_token");
                            m.remove("repeat_penalty");
                            m.remove("thinking_budget_tokens");
                            m.remove("logit_bias"); // OpenAI 那種要 token id，字串版只有 llama.cpp 認得
                        }
                    }
                    self.chat_at(&r.base, r.key.as_deref(), &b, &em, false).await
                }
                None => {
                    let core = local.cloned().ok_or_else(|| Fail::Error(self.error.clone().unwrap_or_default()))?;
                    let (kind, model_path, mmproj_path) = match plan {
                        Some(p) => (p.kind.clone(), p.model.clone(), p.mmproj.clone()),
                        None => {
                            let k = agent_kind(brain);
                            let (m, mm) = core.model_files(&k, None)?;
                            (k, m, mm)
                        }
                    };
                    let model_name = file_name(&model_path);
                    let _g = self.acquire(&em).await?;
                    let files = (model_path.as_path(), mmproj_path.as_deref());
                    let (_, loaded) = self.ensure_profiled(&core, &kind, files, self.ngl(), &em).await?;
                    em.emit("status", json!({"phase": "generating", "msg": busy})).await?;
                    core.set_busy(1);
                    let mut b = body(&model_name);
                    tune(&mut b, false);
                    let out = self.chat(&core, &b, &em, false).await;
                    core.set_busy(0);
                    if out.is_ok() { self.remember_compute(loaded); }
                    out
                }
            };
            let (raw, reasoning, _) = out?;
            Ok((clean_reply(&raw), reasoning))
        })
        .await
    }

    /// 外接 API 送一次（走使用者代理的 ext client）。有的模型不准關思考（GLM 5.3）或不認得 thinking 欄位：400 時拿掉再送一次
    async fn send_api(&self, r: &Remote, mut b: Value, em: &Emitter, zh: bool) -> Result<(String, String, Value), Fail> {
        // 本機模型（Strata 等）：先讓 ComfyUI 讓出顯存，需要時由繪匣開服務（localsvc.rs）
        if crate::localsvc::lookup(&r.base).is_some() {
            em.emit("status", json!({"phase": "loading", "msg": "讓 ComfyUI 讓出顯存、等本機模型…"})).await?;
        }
        let _local = crate::localsvc::prepare(&r.base, &self.comfy, &self.http).await.map_err(Fail::Error)?;
        // 400 分階段撤回不相容的欄位；空回／拒答的重送跟外層格式檢查共用額度。
        let rewrite = take_rewrite_flag(&mut b);
        let mut added_safety = rewrite && crate::brains::add_gemini_settings(&mut b, &r.base, &r.provider);
        let mut can_resend = rewrite;
        let out = loop {
            em.check()?;
            let reply = self.chat_via(&self.ext, &r.base, r.key.as_deref(), &b, em, zh).await;
            match reply {
                Err(Fail::Error(e)) if e.starts_with("llama-server 回應 400：") && api_400_fallback(&mut b, &mut added_safety) => continue,
                Ok((ref text, _, _)) if can_resend && crate::brains::looks_refused(text) && claim_refusal_retry() => {
                    can_resend = false;
                    em.emit("status", json!({"phase": "generating", "msg": "回覆是空的或被拒絕，重送一次…"})).await?;
                    em.emit("reset", json!({})).await?;
                    em.wait_to_resend().await?;
                }
                Ok((text, think, t)) if rewrite => break Ok((crate::brains::unarmor(&text), think, t)),
                other => break other,
            }
        };
        out.map_err(|f| match f {
            Fail::Error(e) => Fail::Error(e.replace("llama-server", "外接 API")),
            other => other,
        })
    }

    /// 背景對話共用：登記取消、把 SSE 事件轉成 hub 訊息 {"type": event, rid, msg}（狀態原文照送，思考／內容只報字數，一秒最多一次），
    /// 跑完收尾（local＝用了本機 llama-server：重設閒置計時，或照設定立刻關閉）
    async fn hub_chat<T, Fut>(
        &self,
        local_core: Option<&Arc<Core>>,
        rid: &str,
        event: &'static str,
        work: impl FnOnce(Emitter) -> Fut,
    ) -> Result<T, String>
    where
        Fut: std::future::Future<Output = Result<T, Fail>>,
    {
        let cancel = CancellationToken::new();
        self.cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(rid.to_string(), cancel.clone());
        let (tx, mut rx) = mpsc::channel::<Bytes>(64);
        let (hub, rid2) = (self.hub.clone(), rid.to_string());
        let drain = tokio::spawn(async move {
            let (mut chars, mut thought, mut last) = (0usize, 0usize, Instant::now());
            while let Some(b) = rx.recv().await {
                let text = String::from_utf8_lossy(&b);
                let mut ev = "";
                for line in text.lines() {
                    if let Some(e) = line.strip_prefix("event: ") {
                        ev = match e {
                            "status" => "status",
                            "content" => "content",
                            "reasoning" => "reasoning",
                            _ => "",
                        };
                    } else if let Some(d) = line.strip_prefix("data: ") {
                        let v: Value = serde_json::from_str(d).unwrap_or(Value::Null);
                        let n = v.get("text").and_then(Value::as_str).map(|t| t.chars().count()).unwrap_or(0);
                        let msg = match ev {
                            "status" => {
                                hub.send(json!({"type": event, "rid": rid2, "msg": v.get("msg").cloned().unwrap_or(Value::Null)}));
                                continue;
                            }
                            "content" => {
                                chars += n;
                                format!("撰寫中…（{chars} 字）")
                            }
                            "reasoning" => {
                                thought += n;
                                format!("思考中…（{thought} 字）")
                            }
                            _ => continue,
                        };
                        if last.elapsed() > Duration::from_secs(1) {
                            last = Instant::now();
                            hub.send(json!({"type": event, "rid": rid2, "msg": msg}));
                        }
                    }
                }
            }
        });
        let r = work(Emitter { tx, cancel }).await;
        let _ = drain.await;
        self.cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(rid);
        if let Some(core) = local_core {
            if truthy(Some(&self.opt("pe_close_after"))) && !self.locked() {
                let c = core.clone();
                if let Err(e) = run_blocking(move || c.stop("設定：改寫完立刻關閉")).await {
                    eprintln!("改寫完關閉 llama-server 失敗：{e}");
                }
            } else {
                core.touch();
            }
            self.push_status();
        }
        match r {
            Ok(t) => Ok(t),
            Err(Fail::Cancelled) => Err("已取消".into()),
            Err(Fail::Error(e)) => Err(e),
        }
    }

    /// POST /api/pe/rewrite：SSE 串流 status／reasoning／content／zh_delta／result／error／cancelled 事件
    pub fn rewrite_sse(self: &Arc<Self>, body: Value) -> axum::response::Response {
        self.rewrite_sse_with(body, Via::default())
    }

    /// 同上，via＝API 頁總機選的腦袋與指令預設（預設值＝本機、不套預設，跟以前一模一樣）
    pub fn rewrite_sse_with(self: &Arc<Self>, body: Value, via: Via) -> axum::response::Response {
        use axum::http::header;
        use axum::response::IntoResponse;
        let rid = str_of(py::or(body.get("rid"), None).unwrap_or(&json!(now())));
        let cancel = CancellationToken::new();
        self.cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(rid.clone(), cancel.clone());
        let (tx, rx) = mpsc::channel::<Bytes>(64);
        let me = self.clone();
        crate::diagnostics::spawn(async move {
            let em = Emitter { tx, cancel };
            let r = match &me.core {
                None => Err(Fail::Error(me.error.clone().unwrap_or_default())),
                Some(core) if via.is_default() => me.rewrite(core, &body, &em).await,
                Some(core) => VIA.scope(std::sync::Arc::new(via), me.rewrite(core, &body, &em)).await,
            };
            let r = match r {
                Ok(res) => em.emit("result", res).await,
                Err(e) => Err(e),
            };
            match r {
                Ok(()) => {}
                Err(Fail::Cancelled) => {
                    eprintln!("改寫已取消（{rid}）");
                    let _ = em.emit("cancelled", json!({})).await;
                }
                Err(Fail::Error(msg)) => {
                    eprintln!("改寫失敗：{msg}");
                    let _ = em.emit("error", json!({"message": msg})).await;
                }
            }
            me.cancels
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&rid);
            if let Some(core) = &me.core {
                core.set_busy(0);
            }
        });
        let stream = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|b| (Ok::<_, std::io::Error>(b), rx))
        });
        (
            [
                (header::CONTENT_TYPE, "text/event-stream; charset=utf-8"),
                (header::CACHE_CONTROL, "no-cache"),
                (header::HeaderName::from_static("x-accel-buffering"), "no"),
            ],
            axum::body::Body::from_stream(stream),
        )
            .into_response()
    }
}

/// 在背景執行緒跑會卡住的工作（檔案鎖、等 llama-server 載入、關程序）
async fn run_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    crate::diagnostics::blocking(f).await
}

#[cfg(test)]
mod tests {
    #[test]
    fn saved_compute_follows_the_selected_file_across_local_calls() {
        let settings = json!({"agent_compute":{"cpu_moe":37},"agent_profiles":{
            "adult@35b:Qwen4-35B-A3B.gguf":{"fit_mib":1280},
            "adult_vision@35b:Qwen4-35B-A3B.gguf":{"fit_mib":2048}
        }});
        let name = "Qwen4-35B-A3B.gguf";
        for entry in ["adult", "t2i", "adult@35b", "adult@9b"] {
            let (kind, cfg) = Service::shared_profile(&settings, entry, name);
            assert_eq!(kind, "adult@35b");
            let want = Core::compute_key(kind, 99, Path::new(name), None, cfg);
            let mut args = vec!["-ngl".to_owned(), "99".to_owned()];
            apply_compute_args(&mut args, name, 99, &want);
            assert_eq!(args.join(" "), "--fit on --fit-target 1280 -ctk q8_0 -ctv q8_0 -fa on");
            assert_eq!(want["ctx"], AGENT_CTX);
        }
        for kind in ["adult_vision", "i2i", "adult_vision@35b"] {
            assert_eq!(Service::shared_profile(&settings, kind, name).1.fit_mib, Some(2048));
        }
        assert_eq!(Service::shared_profile(&settings,"joy",name).1, AgentCompute::default());
        assert_eq!(Service::shared_profile(&settings,"adult","other.gguf"), ("adult", AgentCompute::default()));
        assert_eq!(Service::shared_profile(&settings,"adult@35b","other.gguf").1.cpu_moe, Some(37));
    }

    #[test]
    fn agent_compute_scope_and_limits() {
        for invalid in [json!({"threads":0}), json!({"batch_threads":129}), json!({"cpu_moe":100}),
                        json!({"threads":"8"}), json!({"cpu_moe":-1}), json!({"cpu_moe":1.5}), json!({"args":"-m"})] {
            assert!(AgentCompute::parse(&invalid).is_none());
        }
        let cfg = AgentCompute::parse(&json!({"cpu_moe":37,"threads":6,"batch_threads":8})).unwrap();
        let key = |kind, ngl, cfg| Core::compute_key(kind, ngl, Path::new("Qwen4-35B-A3B.gguf"), None, cfg);
        let args_for = |cfg| {
            let mut args = vec!["-ngl".to_owned(), "99".to_owned()];
            apply_compute_args(&mut args, "Qwen4-35B-A3B.gguf", 99, &key("adult@35b", 99, cfg));
            args.join(" ")
        };
        let base = AgentCompute::default();
        assert!(AgentCompute::parse(&json!({"fit_mib":513})).is_none());
        assert!(AgentCompute::parse(&json!({"ctx":99999})).is_none());
        assert!(AgentCompute::parse(&json!({"flash":false,"kv":4})).is_none());
        let custom = AgentCompute::parse(&json!({"ctx":16384,"kv":16,"flash":false,"fit_mib":1536})).unwrap();
        assert_eq!(key("adult@35b",99,custom)["ctx"],16384);
        assert_eq!(args_for(custom),"--fit on --fit-target 1536 -ctk f16 -ctv f16 -fa off");
        let auto = AgentCompute::parse(&json!({"fit_mib":1280})).unwrap();
        assert!(AgentCompute::parse(&json!({"fit_mib":1280,"cpu_moe":37})).is_none());
        assert!(AgentCompute::parse(&json!({"fit_mib":0})).is_none());
        assert_eq!(args_for(auto), "--fit on --fit-target 1280 -ctk q8_0 -ctv q8_0 -fa on");
        let mut vision = vec!["-ngl".to_owned(), "99".to_owned(), "--mmproj".to_owned(), "v.gguf".to_owned()];
        apply_compute_args(&mut vision, "Qwen4-35B-A3B.gguf", 99, &key("adult_vision@35b", 99, auto));
        assert_eq!(vision.join(" "), "--mmproj v.gguf --fit on --fit-target 2304 -ctk q8_0 -ctv q8_0 -fa on");
        assert!(key("adult@35b", 16, auto)["agent_compute"].get("fit_mib").is_none());
        assert_eq!(args_for(base), "-ngl 99 -ncmoe 99 -ctk q8_0 -ctv q8_0 -fa on");
        assert_eq!(args_for(cfg), "-ngl 99 -ncmoe 37 -ctk q8_0 -ctv q8_0 -fa on -t 6 -tb 8");
        assert!(args_for(AgentCompute { cpu_moe: Some(0), ..base }).contains("-ncmoe 0 "));
        for k in ["adult@35b", "adult_vision@35b"] {
            assert_eq!(key(k,99,cfg)["agent_compute"]["cpu_moe"], 37);
            assert_ne!(key(k,99,cfg), key(k,99,AgentCompute::default()));
            for ngl in [0, 16] {
                assert!(key(k,ngl,cfg)["agent_compute"]["cpu_moe"].is_null());
                assert_eq!(key(k,ngl,cfg)["agent_compute"]["threads"],6);
            }
        }
        for k in ["adult", "adult@9b", "joy"] {
            assert!(key(k,99,cfg).get("agent_compute").is_none());
        }
        assert!(Core::compute_key("adult@35b",99,Path::new("dense.gguf"),None,cfg)["agent_compute"]["cpu_moe"].is_null());
    }

    /// 2026-10-26 朋友（AMD 9070 16GB）回報的 log：只認這次啟動之後的顯存不足，舊的那次不算
    #[test]
    fn vram_short_reads_only_the_latest_start() {
        let amd = "[anima-pe 2026-10-26 10:00:00] start llama-server.exe -m Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf\n\
            ggml_vulkan: Device memory allocation of size 1053204992 failed.\n\
            ggml_vulkan: vk::Device::allocateMemory: ErrorOutOfDeviceMemory\n\
            0.03.835.605 E llama_model_load: error loading model: unable to allocate Vulkan0 buffer\n";
        assert!(vram_short(amd));
        assert!(vram_short("[anima-pe x] start a\nggml_backend_cuda_buffer_type_alloc_buffer: allocating 5000.00 MiB on device 0: cudaMalloc failed: out of memory\n"));
        // 上一次爆、這一次是別的錯：不算
        let later = format!("{amd}[anima-pe 2026-10-26 10:01:00] start llama-server.exe -m x.gguf\nerror: invalid argument: -ncmoe\n");
        assert!(!vram_short(&later));
        assert!(!vram_short("[anima-pe x] start a\nerror loading model: file not found\n"));
    }

    /// 顯存要多少：一般模型＝檔案＋mmproj＋1.5GB；MoE 照實測（GPU 約 7.6GB、部分約 3GB）
    #[test]
    fn vram_need_by_model_kind() {
        const G: u64 = 1 << 30;
        assert_eq!(vram_need(5 * G, G, false, 99), 7 * G + G / 2);
        assert_eq!(vram_need(20 * G, G, true, 99), 8 * G);
        assert_eq!(vram_need(20 * G, G, true, 16), 3 * G + G / 2);
    }

    /// /free 之後等顯存：夠了就走、到上限就走、一陣子都沒再增加（ComfyUI 放完了）也走；不能一開始還沒動就走
    #[test]
    fn vram_wait_stops_when_enough_stable_or_timeout() {
        const G: u64 = 1 << 30;
        let mut w = VramWait::new(8 * G, Duration::from_secs(20), Duration::from_secs(4));
        assert_eq!(w.push(0.0, 2 * G), None);
        assert_eq!(w.push(1.0, 2 * G), None, "ComfyUI 可能還沒開始卸載");
        assert_eq!(w.push(2.0, 5 * G), None);
        assert_eq!(w.push(2.5, 9 * G), Some("enough"));

        let mut w = VramWait::new(8 * G, Duration::from_secs(20), Duration::from_secs(4));
        for t in [0.0, 1.0, 2.0] {
            assert_eq!(w.push(t, 3 * G), None);
        }
        assert_eq!(w.push(3.0, 6 * G), None);
        assert_eq!(w.push(5.0, 6 * G), None, "增加後還沒穩定滿 4 秒");
        assert_eq!(w.push(7.5, 6 * G), Some("stable"));

        let mut w = VramWait::new(8 * G, Duration::from_secs(3), Duration::from_secs(10));
        let mut t = 0.0;
        let mut got = None;
        while got.is_none() && t < 10.0 {
            got = w.push(t, t as u64 * G / 4);
            t += 0.5;
        }
        assert_eq!(got, Some("timeout"));
    }

    /// 助手選 35B、機器上只有 9B：要講出來，不能默默換掉
    #[test]
    fn brain_fallback_is_reported() {
        assert!(brain_fell_back("35b", "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf"));
        assert!(!brain_fell_back("35b", "Qwen3.6-35B-A3B-heretic.Q4_K_M.gguf"));
        assert!(!brain_fell_back("9b", "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf"));
        assert!(!brain_fell_back("cloud", "whatever.gguf"));
    }

    #[test]
    fn setup_qwen_checks_siblings_and_projection() {
        let tmp = std::env::temp_dir().join(format!("anima_setup_scan_{}_{}", std::process::id(), rand::random::<u64>()));
        let base = tmp.join("Qwen4-35B");
        let group = base.join("quant");
        std::fs::create_dir_all(&group).unwrap();
        let wanted = [("LLM/Qwen4-35B-00001-of-00002.gguf",5),("LLM/Qwen4-35B-00002-of-00002.gguf",4),("LLM/mmproj-Qwen4-35B.gguf",6)];
        let scan = || Core::installed_qwen(&tmp, vec![tmp.clone()], &wanted);
        std::fs::write(group.join("Qwen4-35B-00001-of-00002.gguf"), b"GGUF1").unwrap();
        std::fs::write(base.join("mmproj-F16.gguf"), b"GGUF12").unwrap();
        assert!(scan().is_empty());
        std::fs::write(group.join("Qwen4-35B-00002-of-00002.gguf"), b"1234").unwrap();
        assert!(scan().is_empty());
        std::fs::write(group.join("Qwen4-35B-00002-of-00002.gguf"), b"GGUF").unwrap();
        assert_eq!(scan().len(), 3);
        std::fs::write(base.join("mmproj-F16.gguf"), b"x").unwrap();
        assert_eq!(scan().len(), 2);
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn model_names_are_read_by_family_and_size() {
        assert!(is_moe("Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf") && is_moe("Qwen3-235B-A22B-Q2_K.gguf"));
        assert!(!is_moe("Qwen3.5-9B-abliterated.Q4_K_M.gguf") && !is_moe("alpaca-70b.gguf"));
        assert_eq!(qwen_family("Qwen4-35B-A3B.gguf").as_deref(), Some("qwen4"));
        assert_eq!(qwen_family("Huihui-Qwen3.5-9B-abliterated.gguf").as_deref(), Some("qwen3.5"));
        assert_eq!(qwen_family("mmproj-F16.gguf"), None);
        assert!(qwen_version("Qwen4-35B-A3B.gguf") > qwen_version("Qwen3.6-35B-A3B.gguf") && qwen_version("Qwen3.6-35B") == (3, 6));
        assert_eq!(split_part("Qwen4-35B-A3B-Q4_K_M-00002-of-00003.gguf"), Some((2, 3)));
        assert!(is_aux_gguf("Qwen4-35B-A3B-UD-IQ4_XS-00002-of-00002.gguf") && !is_aux_gguf("Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf"));
        assert!(is_aux_gguf("Qwen4-35B-A3B-Uncensored-LoRA.gguf") && is_aux_gguf("mtp-Qwen4-35B-A3B-Q8_0.gguf") && is_aux_gguf("dflash-Qwen4-35B-A3B-Q4_K_M.gguf"));
        assert!(!is_aux_gguf("Qwen3.6-35B-A3B-heretic-APEX-I-Compact.gguf") && !is_aux_gguf("Explorer-Qwen3.5-9B.gguf"));
        // Qwen4 預設全部專家放 CPU；Qwen3.6 照舊留 30 層；部分模式一律全放
        assert_eq!((moe_cpu_layers("Qwen4-35B-A3B.gguf", 99), moe_cpu_layers("Qwen3.6-35B-A3B.gguf", 99), moe_cpu_layers("Qwen3.6-35B-A3B.gguf", 20)), (99, MOE_CPU_LAYERS, 99));
        // 舊 llama.cpp（b11505）讀 Qwen4 的錯誤；只看最後一次啟動
        let old = "[1] start llama-server -m Qwen4.gguf\nE llama_model_load: error loading model: error loading model vocabulary: unknown pre-tokenizer type: 'qwen4'\n";
        assert!(llama_too_old(old));
        assert!(!llama_too_old(&format!("{old}[2] start llama-server -m Qwen3.5.gguf\ncudaMalloc failed: out of memory\n")));
    }

    /// 2026-12-12 使用者：「不規定要哪個版本的，只要是 qwen4 35b 的那個就能支援，包含其他模型也是同樣標準」
    #[test]
    fn any_qwen4_35b_is_found_and_preferred_as_the_35b() {
        let base = std::env::temp_dir().join(format!("anima_pe_qwen4_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let core = Core::with_dirs(&base, &base, &base);
        let put = |rel: &str| {
            let p = base.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"test").unwrap();
        };
        for n in ["Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-IQ3_M.gguf", "Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf",
                  "Qwen3.6-35B-A3B-heretic-APEX-I-Compact.gguf", "Qwen3.6-35B-A3B-heretic-APEX.mmproj-f16.gguf"] {
            put(n);
        }
        // 整個 repo 下載下來的樣子（SC117／unsloth）：分檔在子資料夾、看圖檔沒寫系列、旁邊還有 MTP 草稿頭
        let repo = "Qwen4-35B-A3B-abliterated-UD-GGUF";
        put(&format!("{repo}/UD-IQ4_XS/Qwen4-35B-A3B-abliterated-UD-IQ4_XS-00001-of-00002.gguf"));
        put(&format!("{repo}/UD-IQ4_XS/Qwen4-35B-A3B-abliterated-UD-IQ4_XS-00002-of-00002.gguf"));
        put(&format!("{repo}/mmproj-F16.gguf"));
        put(&format!("{repo}/MTP/mtp-Qwen4-35B-A3B-Q8_0.gguf"));
        let (m, mm) = core.model_files("adult_vision@35b", None).unwrap();
        assert_eq!(file_name(&m), "Qwen4-35B-A3B-abliterated-UD-IQ4_XS-00001-of-00002.gguf", "Qwen4 比 Qwen3.6 新，35B 先挑它");
        assert_eq!(mm.map(|p| file_name(&p)).as_deref(), Some("mmproj-F16.gguf"));
        assert_eq!(file_name(&core.model_files("adult@9b", None).unwrap().0), "Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-IQ3_M.gguf");
        let names: Vec<String> = core.general_choices().iter().map(|v| v["name"].as_str().unwrap_or_default().to_string()).collect();
        assert!(names.iter().all(|n| !n.contains("00002-of") && !n.starts_with("mtp-")), "分檔第 2 片、MTP 不能出現在設定頁選單：{names:?}");
        let plan = core.resolve_local_agent("35b", "35b", true).unwrap();
        assert!(file_name(&plan.model).starts_with("Qwen4-") && plan.mmproj.is_some() && !plan.blind);
        // 別人做的 Qwen4（AtomicChat：檔名不同、附 LoRA 轉接檔、看圖檔寫了系列）丟在根目錄也一樣認得，看圖檔不會配到 Qwen3.6 的
        std::fs::remove_dir_all(base.join(repo)).unwrap();
        for n in ["Qwen4-35B-A3B-Uncensored-AD-IQ4_XS-00001-of-00002.gguf", "Qwen4-35B-A3B-Uncensored-AD-IQ4_XS-00002-of-00002.gguf",
                  "Qwen4-35B-A3B-Uncensored-LoRA.gguf", "mmproj-Qwen4-35B-A3B-F16.gguf"] {
            put(n);
        }
        let (m, mm) = core.model_files("adult_vision@35b", None).unwrap();
        assert_eq!(file_name(&m), "Qwen4-35B-A3B-Uncensored-AD-IQ4_XS-00001-of-00002.gguf");
        assert_eq!(mm.map(|p| file_name(&p)).as_deref(), Some("mmproj-Qwen4-35B-A3B-F16.gguf"));
        // 根目錄裡沒寫系列的看圖檔不知道是誰的：不配（Qwen4 的看圖檔拿掉後，35B 看圖要報缺）
        std::fs::remove_file(base.join("mmproj-Qwen4-35B-A3B-F16.gguf")).unwrap();
        put("mmproj-F16.gguf");
        assert!(core.model_files("adult_vision@35b", None).is_err());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn clearing_rewrite_cache_compacts_and_next_request_can_cache_again() {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../待刪除").join(format!("pe-cache-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&base).unwrap();
        let core = Core::with_dirs(&base, &base, &base);
        core.cache_put("fixture", &json!({"prompt":"x".repeat(100_000)}));
        assert!(core.cache_get("fixture").is_some());
        assert!(core.clear_cache().unwrap() > 0);
        assert!(core.cache_get("fixture").is_none());
        core.cache_put("again", &json!({"prompt":"works"}));
        assert_eq!(core.cache_get("again").unwrap()["prompt"], "works");
    }
    #[test]
    fn bundled_prompts_beat_the_old_node_copy() {
        // 已安裝的節點資料夾留著舊版 anima.txt：程式附帶的新版優先，快取鍵要分開
        let base = std::env::temp_dir().join(format!("anima_pe_bundled_{}", std::process::id()));
        let (node, res) = (base.join("node"), base.join("res"));
        std::fs::create_dir_all(&node).unwrap();
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(node.join("anima.txt"), "OLD rules\r\n").unwrap();
        std::fs::write(res.join("anima.txt"), "NEW rules\n").unwrap();
        std::fs::write(node.join("zh_summary.txt"), "same\n").unwrap();
        std::fs::write(res.join("zh_summary.txt"), "same\r\n").unwrap();
        let mut core = Core::with_dirs(&node, &node, &base);
        assert_eq!(core.default_prompt("anima").unwrap(), "OLD rules");
        assert_eq!(core.default_differs_from_node("anima"), None);
        core.bundled = Some(res.clone());
        assert_eq!(core.default_prompt("anima").unwrap(), "NEW rules");
        assert_eq!(core.default_differs_from_node("anima").as_deref(), Some("NEW rules"));
        assert_eq!(core.default_differs_from_node("zh"), None, "內容一樣（只差換行）就跟節點共用快取");
        // 程式沒附帶的檔照舊讀節點
        std::fs::write(node.join("refine.txt"), "node only\n").unwrap();
        assert_eq!(core.default_prompt("refine").unwrap(), "node only");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn embedding_model_is_found_but_never_used_as_the_brain() {
        let base = std::env::temp_dir().join(format!("anima_pe_embed_{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let core = Core::with_dirs(&base, &base, &base);
        std::fs::write(base.join("Qwen3-Embedding-0.6B-Q8_0.gguf"), b"test").unwrap();
        assert_eq!(core.embedding_model().map(|p| file_name(&p)).as_deref(), Some("Qwen3-Embedding-0.6B-Q8_0.gguf"));
        assert!(core.model_files("adult", None).is_err(), "只有意思座標模型時不能拿它當腦袋");
        std::fs::write(base.join("Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf"), b"test").unwrap();
        assert_eq!(file_name(&core.model_files("adult", None).unwrap().0), "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf");
        assert!(is_embedding("Qwen3-Embedding-0.6B-Q8_0.gguf") && !is_embedding("mmproj-embedding.gguf") && !is_embedding("Qwen3.5-9B.gguf"));
        // 兩組 Qwen3.5 看圖檔：配跟模型檔名最像的（照字母排會配到 Aria 那個）
        std::fs::write(base.join("Aria-Qwen3.5-9B-mmproj-F16.gguf"), b"test").unwrap();
        std::fs::write(base.join("Huihui-Qwen3.5-9B-abliterated.mmproj-f16.gguf"), b"test").unwrap();
        let (_, mm) = core.model_files("adult_vision", None).unwrap();
        assert_eq!(file_name(&mm.unwrap()), "Huihui-Qwen3.5-9B-abliterated.mmproj-f16.gguf");
        // 擂台贏的 Defiant Fable 放進來：它優先，看圖檔也配它自己的
        std::fs::write(base.join("Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-Q4_K_M.gguf"), b"test").unwrap();
        std::fs::write(base.join("Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf"), b"test").unwrap();
        let (m, mm) = core.model_files("adult_vision", None).unwrap();
        assert_eq!(file_name(&m), "Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-Q4_K_M.gguf");
        assert_eq!(file_name(&mm.unwrap()), "Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf");
        std::fs::remove_dir_all(&base).ok();
    }

    /// 2026-10-29 使用者：「讓別人自己決定要用什麼模型，但同時又要確保通用性」
    #[test]
    fn users_pick_their_own_general_model() {
        let base = std::env::temp_dir().join(format!("anima_pe_pick_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let core = Core::with_dirs(&base, &base, &base);
        let put = |n: &str| std::fs::write(base.join(n), b"test").unwrap();
        // 別人做的 Qwen3.5 9B（不是 Fable、也不是 Huihui）自動模式也認得
        put("Qwen3.5-9B-heretic-v2-Q4_K_M.gguf");
        put("mmproj-Qwen3.5-9b-heretic-v2-F16.gguf");
        assert_eq!(file_name(&core.model_files("adult", None).unwrap().0), "Qwen3.5-9B-heretic-v2-Q4_K_M.gguf");
        // 官方 PE、挑段模型不會出現在選單上
        put("pe_t2i_heretic-Q4_K_M.gguf");
        put("Qwen3-Embedding-0.6B-Q8_0.gguf");
        put("gemma-3-12b-it-abliterated-Q4_K_M.gguf");
        put("Qwen3.6-35B-A3B-heretic.gguf");
        let names: Vec<String> = core.general_choices().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect();
        assert_eq!(names, ["Qwen3.5-9B-heretic-v2-Q4_K_M.gguf", "Qwen3.6-35B-A3B-heretic.gguf", "gemma-3-12b-it-abliterated-Q4_K_M.gguf"]);
        let gemma = core.general_choices().into_iter().find(|c| c["name"] == "gemma-3-12b-it-abliterated-Q4_K_M.gguf").unwrap();
        assert!(gemma["qwen"] == false && gemma["vision"] == false && gemma["big"] == false);
        // 自動：有 35B 用 35B
        assert_eq!(file_name(&core.model_files("adult", None).unwrap().0), "Qwen3.6-35B-A3B-heretic.gguf");
        // 指定別家的檔：照用；看圖檔配同系列的（gemma），沒有就講清楚要放什麼，不給 Qwen 的下載
        core.set_general("gemma-3-12b-it-abliterated-Q4_K_M.gguf");
        assert_eq!(file_name(&core.model_files("adult", None).unwrap().0), "gemma-3-12b-it-abliterated-Q4_K_M.gguf");
        let e = core.model_files("adult_vision", None).unwrap_err().0;
        assert!(e.contains("gemma") && e.contains("mmproj"), "{e}");
        put("mmproj-gemma-3-12b-it-f16.gguf");
        assert_eq!(file_name(&core.model_files("adult_vision", None).unwrap().1.unwrap()), "mmproj-gemma-3-12b-it-f16.gguf");
        // 共用 model_files 帶 @brain（給 H3／拍攝單／預演等）仍依大小分類挑選，不被設定頁純文字自製檔誤傷
        assert_eq!(file_name(&core.model_files("adult@35b", None).unwrap().0), "Qwen3.6-35B-A3B-heretic.gguf");
        assert_eq!(file_name(&core.model_files("adult@9b", None).unwrap().0), "gemma-3-12b-it-abliterated-Q4_K_M.gguf");
        // 指定的檔不見了：照自動／助手腦袋挑內建，不會整個壞掉
        core.set_general("deleted-model.gguf");
        assert_eq!(file_name(&core.model_files("adult", None).unwrap().0), "Qwen3.6-35B-A3B-heretic.gguf");
        assert_eq!(file_name(&core.model_files("adult@9b", None).unwrap().0), "Qwen3.5-9B-heretic-v2-Q4_K_M.gguf");
        assert_eq!(file_name(&core.model_files("adult@35b", None).unwrap().0), "Qwen3.6-35B-A3B-heretic.gguf");
        assert!(is_big_brain("Llama-3.3-70B-Q4.gguf") && is_big_brain("Qwen3-30B-A3B.gguf") && !is_big_brain("Qwen3.5-9B-Q4.gguf"));
        std::fs::remove_dir_all(&base).ok();
    }

    /// 生圖助手原子本機模型解析（resolve_local_agent）與共用入口隔離、重用鍵驗證：
    /// 1. 32B/A3B 自製檔在 brain="9b" 一樣命中（有對應 mmproj → 不是 blind）
    /// 2. 無參數標記的自製純文字檔在 brain="35b" 一樣命中：want_vision=true 降級 blind=true + adult@35b；want_vision=false 不觸發 blind
    /// 3. 共用 model_files("adult_vision@35b") 給 H3／拍攝單／預演用時，不被純文字自製檔牽連報缺 mmproj
    /// 4. 指定不存在檔名或 auto／9b／35b 退回內建：want_vision=true 缺 mmproj 必報錯；want_vision=false（只寫詞無圖）可用純文字
    /// 5. ensure_key 比對完整模型路徑與 mmproj 路徑（換目錄同名檔或補新 mmproj 都會觸發重啟）
    #[test]
    fn custom_general_overrides_agent_brain_and_blind_fallback() {
        let base = std::env::temp_dir().join(format!("anima_pe_custom_agent_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let core = Core::with_dirs(&base, &base, &base);
        let put = |n: &str| std::fs::write(base.join(n), b"test").unwrap();
        put("Qwen3.5-9B-The-Defiant-Fable-Q4_K_M.gguf");
        put("Qwen3.6-35B-A3B-heretic.gguf");
        put("mmproj-Qwen3.6-35B-A3B-F16.gguf");
        put("MyPrompt-32B-A3B-Q4_K_M.gguf");
        put("mmproj-MyPrompt-32B-F16.gguf");
        put("custom-writer.gguf");

        // 1. 指定 32B/A3B 自製檔：生圖助手 brain="9b" 一樣命中（有對應 mmproj → blind=false）
        let p1 = core.resolve_local_agent("MyPrompt-32B-A3B-Q4_K_M.gguf", "9b", true).unwrap();
        assert_eq!(p1.model_name(), "MyPrompt-32B-A3B-Q4_K_M.gguf");
        assert_eq!(file_name(p1.mmproj.as_ref().unwrap()), "mmproj-MyPrompt-32B-F16.gguf");
        assert_eq!((p1.kind.as_str(), p1.custom, p1.blind), ("adult_vision@9b", true, false));

        // 2. 指定無參數標記的自製純文字檔：brain="35b" 一樣命中
        let p2v = core.resolve_local_agent("custom-writer.gguf", "35b", true).unwrap();
        assert_eq!(p2v.model_name(), "custom-writer.gguf");
        assert_eq!(p2v.mmproj, None);
        assert_eq!((p2v.kind.as_str(), p2v.custom, p2v.blind), ("adult@35b", true, true));
        // 只寫詞且無附圖（want_vision=false）：一樣用自製純文字檔，但不算降級（blind=false）
        let p2t = core.resolve_local_agent("custom-writer.gguf", "35b", false).unwrap();
        assert_eq!(p2t.model_name(), "custom-writer.gguf");
        assert_eq!((p2t.kind.as_str(), p2t.custom, p2t.blind), ("adult@35b", true, false));

        // 3. 共用入口隔離：設定頁選純文字自製檔時，H3／拍攝單／預演明選 35B 仍走內建 35B＋mmproj，不報缺 mmproj
        core.set_general("custom-writer.gguf");
        let (shared_m, shared_mm) = core.model_files("adult_vision@35b", None).unwrap();
        assert_eq!(file_name(&shared_m), "Qwen3.6-35B-A3B-heretic.gguf");
        assert_eq!(file_name(&shared_mm.unwrap()), "mmproj-Qwen3.6-35B-A3B-F16.gguf");

        // 4. 指定不存在檔名或 auto／9b／35b 退回內建：9B 缺 mmproj 時 want_vision=true 必報錯，want_vision=false 可純文字
        for pref in ["not-found-custom.gguf", "auto", "9b", "35b"] {
            assert!(core.resolve_local_agent(pref, "9b", true).is_err(), "內建 9B 缺 mmproj 不可靜默降級（pref={pref}）");
            let t9 = core.resolve_local_agent(pref, "9b", false).unwrap();
            assert_eq!(t9.model_name(), "Qwen3.5-9B-The-Defiant-Fable-Q4_K_M.gguf");
            assert_eq!((t9.kind.as_str(), t9.custom, t9.blind), ("adult@9b", false, false));
            let v35 = core.resolve_local_agent(pref, "35b", true).unwrap();
            assert_eq!(v35.model_name(), "Qwen3.6-35B-A3B-heretic.gguf");
            assert_eq!((v35.custom, v35.blind), (false, false));
        }

        // 5. ensure_key 比對完整路徑與 mmproj，以及 ctx（adult=16K, adult@*=32K, adult_vision@*=32K）
        let k_rewrite = Core::ensure_key("adult", 99, &base.join("custom-writer.gguf"), None);
        let k_agent_t = Core::ensure_key("adult@9b", 99, &base.join("custom-writer.gguf"), None);
        let k_agent_v1 = Core::ensure_key("adult_vision@9b", 99, &base.join("MyPrompt-32B-A3B-Q4_K_M.gguf"), Some(&base.join("mmproj-MyPrompt-32B-F16.gguf")));
        let k_agent_v2 = Core::ensure_key("adult_vision@9b", 99, &base.join("MyPrompt-32B-A3B-Q4_K_M.gguf"), Some(&base.join("mmproj-Qwen3.6-35B-A3B-F16.gguf")));
        assert_eq!(k_rewrite["ctx"], CTX);
        assert_eq!(k_agent_t["ctx"], AGENT_CTX);
        assert_eq!(k_agent_v1["ctx"], AGENT_CTX);
        assert_ne!(k_rewrite, k_agent_t);
        assert_ne!(k_agent_v1, k_agent_v2, "更換 mmproj 必須讓重用鍵不同以觸發重啟");
        let dir2 = base.join("alt");
        std::fs::create_dir_all(&dir2).unwrap();
        std::fs::write(dir2.join("custom-writer.gguf"), b"test2").unwrap();
        assert_ne!(
            Core::ensure_key("adult@9b", 99, &base.join("custom-writer.gguf"), None),
            Core::ensure_key("adult@9b", 99, &dir2.join("custom-writer.gguf"), None),
            "不同資料夾同名模型必須讓重用鍵不同"
        );
        std::fs::remove_dir_all(&base).ok();
    }

    /// 只剩官方 PE 的舊安裝：當成沒有改寫模型（講清楚去下載通用模型），PE 檔永遠不會被載入；
    /// 通用模型放在外部模型資料夾的子資料夾也找得到；舊的 kind 名稱（server_state 可能留著 t2i／i2i）照通用模型處理
    #[test]
    fn general_models_search_every_llm_root_and_never_pick_pe() {
        let base = std::env::temp_dir().join(format!("anima_pe_roots_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let own = base.join("own");
        let extra = base.join("extra").join("LLM9B");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::write(own.join("pe_t2i_heretic-Q4_K_M.gguf"), b"test").unwrap();
        std::fs::write(own.join("pe_i2i_heretic-Q4_K_M.gguf"), b"test").unwrap();
        std::fs::write(own.join("pe_i2i_heretic.mmproj-bf16.gguf"), b"test").unwrap();
        let mut c = Core::with_dirs(&base, &base, &own);
        let e = c.model_files("adult", None).unwrap_err().0;
        assert!(e.contains("安裝與修復") && e.contains("AI 改寫、生圖助手"), "{e}");
        assert!(c.model_files("t2i", None).is_err() && c.model_files("i2i", None).is_err());
        let fable = extra.join("Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-IQ3_M.gguf");
        std::fs::write(&fable, b"test").unwrap();
        std::fs::write(extra.join("Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf"), b"test").unwrap();
        c.model_dirs.push(base.join("extra"));
        assert_eq!(c.model_files("adult", None).unwrap().0, fable);
        assert_eq!(c.model_files("t2i", None).unwrap(), (fable.clone(), None));
        let (m, mm) = c.model_files("i2i", None).unwrap();
        assert_eq!(m, fable);
        assert_eq!(mm.unwrap(), extra.join("Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf"));
        assert!(c.available().get("t2i").is_none() && c.available()["adult"].is_string());
        std::fs::remove_dir_all(base).unwrap();
    }

    /// 2026-10-30 使用者：「把PE版的改寫模型在下一個版本直接砍掉…讓下一個更新的人，自動把舊模型真刪除，換新的上去。」
    /// 要刪的：站找得到的官方 PE（不分大小寫、各種量化、看圖檔）；換好新 9B 才刪的：程式以前發的 Huihui 9B（模型＋看圖檔）。
    /// 使用者自己放的別家模型、35B 不動
    #[test]
    fn retire_plan_finds_pe_and_old_huihui() {
        let base = std::env::temp_dir().join(format!("anima_pe_retire_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let own = base.join("own");
        let extra = base.join("extra").join("sub");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&extra).unwrap();
        let put = |d: &Path, n: &str| std::fs::write(d.join(n), b"test").unwrap();
        let names = |v: &[PathBuf]| v.iter().map(|p| file_name(p)).collect::<Vec<_>>();
        let mut c = Core::with_dirs(&base, &base, &own);
        let p = c.retire_plan();
        assert!(p.pe.is_empty() && p.old.is_empty() && !p.has_fable && !p.had_llm);
        put(&own, "pe_t2i_heretic-Q4_K_M.gguf");
        put(&own, "pe_i2i_heretic.mmproj-bf16.gguf");
        put(&extra, "PE_I2I_HERETIC-Q6_K.gguf");
        put(&own, "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf");
        put(&own, "Huihui-Qwen3.5-9B-abliterated.mmproj-f16.gguf");
        put(&own, "Qwen3.6-35B-A3B-heretic.gguf");
        put(&own, "Qwen3.5-9B.mmproj-bf16.gguf");
        // 下載到一半的暫存檔（api_models 的 <檔名>.verify／.verify.part）也一起刪，不留幾 GB 的殘檔
        put(&own, "pe_t2i_heretic-Q4_K_M.gguf.verify");
        put(&extra, "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf.verify.part");
        c.model_dirs.push(base.join("extra"));
        let mut p = c.retire_plan();
        p.pe.sort_by_key(|x| file_name(x).to_lowercase());
        p.old.sort_by_key(|x| file_name(x).to_lowercase());
        assert_eq!(
            names(&p.pe),
            ["PE_I2I_HERETIC-Q6_K.gguf", "pe_i2i_heretic.mmproj-bf16.gguf", "pe_t2i_heretic-Q4_K_M.gguf", "pe_t2i_heretic-Q4_K_M.gguf.verify"]
        );
        assert_eq!(
            names(&p.old),
            [
                "Huihui-Qwen3.5-9B-abliterated.mmproj-f16.gguf",
                "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf",
                "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf.verify.part"
            ]
        );
        assert!(!p.has_fable && p.had_llm);
        // 新 9B 下載到一半不算有
        put(&own, "Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-IQ3_M.gguf.verify.part");
        assert!(!c.retire_plan().has_fable);
        put(&own, "Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-IQ3_M.gguf");
        assert!(c.retire_plan().has_fable);
        // 只有 PE、沒有任何通用模型：也算用過改寫（要換上新的）
        let only = base.join("only");
        std::fs::create_dir_all(&only).unwrap();
        put(&only, "pe_t2i_heretic-Q4_K_M.gguf");
        let p = Core::with_dirs(&base, &base, &only).retire_plan();
        assert!(p.had_llm && !p.has_fable && p.old.is_empty());
        std::fs::remove_dir_all(base).unwrap();
    }

    /// 提示詞檔是 CRLF（git 在 Windows checkout）也讀成 \n，跟 Python 版一致（GitHub CI 抓到的）
    #[test]
    fn default_prompt_normalizes_crlf() {
        let base = std::env::temp_dir().join(format!("anima_pe_crlf_{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let (file, _) = task_info("caption").unwrap();
        std::fs::write(base.join(file), "line one\r\n\r\nline two\r\n").unwrap();
        let c = Core::with_dirs(&base, &base, &base);
        assert_eq!(c.default_prompt("caption").unwrap(), "line one\n\nline two");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 缺讀圖用的 mmproj：訊息要有下載網址、整理過的資料夾（沒有 ..）、按鈕名字；有了就不算缺。
    /// 2026-12-12 起 9B 退場、安裝清單沒有它的看圖檔：只教放哪裡、不給按鈕；Qwen4、Qwen3.6 的 35B 有
    #[test]
    fn mmproj_missing_tells_where() {
        let base = std::env::temp_dir().join("anima_mmproj_test");
        let _ = std::fs::remove_dir_all(&base);
        let llm = base.join("models").join("LLM");
        std::fs::create_dir_all(&llm).unwrap();
        std::fs::create_dir_all(base.join("node").join("x")).unwrap();
        let q4 = "Qwen4-35B-A3B-abliterated-UD-IQ4_XS-00001-of-00002.gguf";
        std::fs::write(llm.join(q4), b"").unwrap();
        let models = base.join("node").join("x").join("..").join("..").join("models").join("LLM");
        let mut c = Core::with_dirs(&base.join("node"), &base.join("node"), &models);
        c.res = Some(crate::paths::default_res());
        let e = c.model_files("adult_vision@35b", None).unwrap_err().0;
        assert!(e.contains(MMPROJ_BUTTON) && e.contains("mmproj-Qwen4-35B-A3B-F16.gguf") && !e.contains(".."), "{e}");
        let (dest, url, size, sha) = c.mmproj_download(Some("35b")).unwrap().unwrap();
        assert_eq!(dest, models.join("mmproj-Qwen4-35B-A3B-F16.gguf"));
        assert!(url.ends_with("/mmproj-F16.gguf") && size > 500_000_000 && sha.is_some());
        // 放好以後就不缺了
        std::fs::write(llm.join("mmproj-Qwen4-35B-A3B-F16.gguf"), b"").unwrap();
        assert!(c.model_files("adult_vision@35b", None).unwrap().1.is_some());
        assert!(c.mmproj_download(Some("35b")).unwrap().is_none());
        // 舊 9B 缺看圖檔：清單沒有來源了，不給按鈕
        std::fs::write(llm.join("Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-Q4_K_M.gguf"), b"").unwrap();
        let e = c.model_files("adult_vision@9b", None).unwrap_err().0;
        assert!(!e.contains(MMPROJ_BUTTON) && !e.contains(".."), "{e}");
        // 只有 Qwen3.6 35B（選配包）：缺看圖檔時也給下載按鈕，存到 35B 主檔旁邊
        for n in [q4, "mmproj-Qwen4-35B-A3B-F16.gguf"] {
            std::fs::remove_file(llm.join(n)).unwrap();
        }
        std::fs::write(llm.join("Qwen3.6-35B-A3B-heretic.gguf"), b"").unwrap();
        let e = c.model_files("adult_vision@35b", None).unwrap_err().0;
        assert!(e.contains(MMPROJ_BUTTON) && e.contains("mmproj-Qwen3.6-35B"), "{e}");
        let (dest, url, _, sha) = c.mmproj_download(Some("35b")).unwrap().unwrap();
        assert!(dest.ends_with("mmproj-Qwen3.6-35B-A3B-uncensored-heretic-Native-MTP-Preserved-APEX-F16.gguf"), "{dest:?}");
        assert!(url.contains("SC117/") && sha.is_some(), "{url}");
        let _ = std::fs::remove_dir_all(&base);
    }


    #[test]
    fn nested_json_unwrapped() {
        let raw = r#"{"rewritten_prompt": "{\"rewritten_prompt\": \"The image is a photo.\", \"wh_ratio\": \"2:3\"}", "wh_ratio": "2:3"}"#;
        assert_eq!(parse_output(raw, "t2i", "").unwrap().prompt, "The image is a photo.");
    }

    #[test]
    fn anima_tags_cleanup() {
        // 2026-10-11 實測的幾種矛盾
        let p = "masterpiece, best quality, score_7, sensitive, 2girls, solo, 1girl, kissing, nipples, nipples, cowboy shot, full body, from side, from front, Two women kiss on a sofa.";
        assert_eq!(
            fix_anima_tags(p),
            "masterpiece, best quality, score_7, nsfw, 2girls, kissing, nipples, cowboy shot, from side, Two women kiss on a sofa."
        );
        let p = "masterpiece, score_7, nsfw, 1girl, 1boy, hetero, solo, sex, missionary, on back, on stomach, She lies on her back, sweating.";
        assert_eq!(
            fix_anima_tags(p),
            "masterpiece, score_7, explicit, 1girl, 1boy, hetero, sex, missionary, on back, She lies on her back, sweating."
        );
        // 沒問題的保持原樣（solo 只有一人時保留）
        let p = "masterpiece, best quality, score_7, safe, 1girl, solo, long hair, smile, upper body, She smiles, and the wind blows.";
        assert_eq!(fix_anima_tags(p), p);
        assert!(anima_has_sentences(p));
        let p = "masterpiece, score_8, sensitive, 3girls, heterochromia (if applicable, or distinct eye colors), ganyu (genshin impact), 跪姿, bikini, Three girls splash water.";
        assert_eq!(
            fix_anima_tags(p),
            "masterpiece, score_7, sensitive, 3girls, ganyu (genshin impact), bikini, Three girls splash water."
        );
        assert!(!anima_has_sentences("masterpiece, score_7, safe, 1girl, solo, beach, blue sky"));
    }
    use super::*;

    #[test]
    fn sentences_split_only_before_capitals() {
        assert_eq!(split_sentences("A b. C d. e f."), vec!["A b.", "C d. e f."]);
        assert_eq!(split_sentences(""), vec![""]);
    }

    #[test]
    fn via_cache_parts_empty_by_default() {
        assert!(Via::default().cache_parts().is_empty(), "本機不套預設：快取鍵跟以前一樣");
        assert!(Via::default().is_default());
        let r = Remote { base: "https://api.deepseek.com/v1".into(), key: Some("k".into()), model: "m".into(), api: true, provider: "deepseek".into() };
        let v = Via { remote: Some(r), preset: Some(crate::brains::Preset::new_default("p")) };
        let parts = v.cache_parts();
        assert_eq!(parts[0], ("brain", json!("https://api.deepseek.com/v1|m")));
        assert_eq!(parts[1].0, "preset");
        assert!(!serde_json::to_string(&json!(parts.iter().map(|p| p.1.clone()).collect::<Vec<_>>())).unwrap().contains("\"k\""), "金鑰不進快取鍵");
        let mut p2 = crate::brains::Preset::new_default("p");
        p2.prefill = "x".into();
        let v2 = Via { remote: None, preset: Some(p2) };
        assert_ne!(v2.cache_parts()[0].1, parts[1].1, "預設內容不同，鍵不同");
    }

    #[test]
    fn editable_has_translate_and_describe() {
        for id in ["translate", "director_describe"] {
            assert!(Service::EDITABLE.iter().any(|e| e.0 == id), "{id} 要能在設定頁改");
        }
        assert_eq!(crate::agent::default_text("translate"), Some(crate::agent::TRANSLATE_SYSTEM.trim()));
        assert!(crate::agent::TRANSLATE_SYSTEM.contains("formatted `N. translation`"));
    }

    #[test]
    fn chat_url_keeps_vendor_versions() {
        assert_eq!(chat_url("http://127.0.0.1:8199"), "http://127.0.0.1:8199/v1/chat/completions");
        assert_eq!(chat_url("https://api.deepseek.com/v1/"), "https://api.deepseek.com/v1/chat/completions");
        assert_eq!(chat_url("https://open.bigmodel.cn/api/paas/v4"), "https://open.bigmodel.cn/api/paas/v4/chat/completions");
        assert_eq!(chat_url("https://x.ai/api/chat/completions"), "https://x.ai/api/chat/completions");
        assert_eq!(chat_url("https://vendor.com/api"), "https://vendor.com/api/v1/chat/completions");
        assert_eq!(chat_url("https://vendor.com/video"), "https://vendor.com/video/v1/chat/completions");
        // Gemini 的 OpenAI 相容接口：版本號在中間（/v1beta/openai），不能再補 /v1
        assert_eq!(chat_url("https://generativelanguage.googleapis.com/v1beta/openai"), "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions");
        assert_eq!(chat_url("https://dashscope.aliyuncs.com/compatible-mode/v1"), "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions");
    }

    #[tokio::test]
    async fn remote_caption_needs_no_local_models() {
        let dir = Path::new("missing-model-directory");
        let core = Core::with_dirs(dir, dir, dir);
        assert!(rewrite_model_name(&core, "adult_vision").is_err());
        let remote = Remote { base: "https://example.invalid".into(), model: "vision".into(), key: None, api: true, provider: String::new() };
        VIA.scope(Arc::new(Via { remote: Some(remote), preset: None }), async {
            assert_eq!(rewrite_model_name(&core, "adult_vision").unwrap(), "");
            assert_eq!(via().unwrap().cache_parts()[0].1, "https://example.invalid|vision");
        }).await;
    }

    #[test]
    fn rewrite_fallback_preserves_provider_options() {
        let host = "https://generativelanguage.googleapis.com/v1beta/openai";
        let mut b = json!({"model":"alias", "thinking":{}, "extra_body":{"google":{"custom":1},"other":2}});
        assert!(!crate::brains::add_gemini_settings(&mut b, "https://proxy.example/generativelanguage.googleapis.com", "custom"));
        assert!(crate::brains::add_gemini_settings(&mut b.clone(), "https://proxy.example", "gemini"));
        let mut added = crate::brains::add_gemini_settings(&mut b, host, "custom");
        assert!(added);
        assert!(api_400_fallback(&mut b, &mut added));
        assert!(b.get("thinking").is_none() && b.pointer("/extra_body/google/safety_settings").is_some());
        assert!(api_400_fallback(&mut b, &mut added));
        assert_eq!(b["extra_body"], json!({"google":{"custom":1},"other":2}));
        assert!(!api_400_fallback(&mut b, &mut added));
        b["extra_body"]["google"]["safety_settings"] = json!([]);
        let mut added = crate::brains::add_gemini_settings(&mut b, host, "custom");
        assert!(!api_400_fallback(&mut b, &mut added));
        assert_eq!(b["extra_body"]["google"]["safety_settings"], json!([]));
        let mut bare = json!({"model":"alias"});
        let mut added = crate::brains::add_gemini_settings(&mut bare, host, "custom");
        assert!(api_400_fallback(&mut bare, &mut added));
        assert!(bare.get("extra_body").is_none());
    }

    #[test]
    fn rewrite_flag_requires_true() {
        for (flag, want) in [(json!(false), false), (json!("true"), false), (Value::Null, false), (json!(true), true)] {
            let mut b = json!({(crate::brains::REWRITE_FLAG):flag});
            assert_eq!(take_rewrite_flag(&mut b), want);
            assert_eq!(b, json!({}));
        }
    }

    #[tokio::test]
    async fn refusal_backoff_stops_on_cancel() {
        let (tx, _rx) = mpsc::channel(1);
        let em = Emitter { tx, cancel: CancellationToken::new() };
        let wait = async { tokio::join!(em.wait_to_resend(), async { tokio::task::yield_now().await; em.cancel.cancel(); }).0 };
        assert!(matches!(tokio::time::timeout(Duration::from_secs(1), wait).await, Ok(Err(Fail::Cancelled))));
    }

    #[tokio::test]
    async fn format_and_refusal_share_one_retry() {
        let mut sends = 0;
        for attempt in 0..2 {
            let (_, spent) = format_attempt(attempt, async {
                sends += 1;
                if claim_refusal_retry() { sends += 1; }
            }).await;
            if spent { break; }
        }
        assert_eq!(sends, 2);
        let (can_resend, _) = format_attempt(1, async { claim_refusal_retry() }).await;
        assert!(!can_resend);
    }

    #[test]
    fn strata_effort_distinguishes_all_levels() {
        let mut r = Remote { base:"http://127.0.0.1:39141/v1".into(), model:"qwen4-35b-a3b".into(), provider:"custom".into(), key:None, api:true };
        for (level, budget) in [("off",None),("low",Some(1024)),("high",Some(3072))] {
            let mut b = api_body(&r.model, &json!([]), 0.7, 300, budget.is_some());
            api_effort(&r, &mut b, budget);
            assert_eq!(b["reasoning_effort"], level);
            assert_eq!(b["chat_template_kwargs"]["enable_thinking"], budget.is_some());
            assert_eq!(b["thinking_budget_tokens"], json!(budget));
            assert!(b.get("thinking").is_none());
        }
        r.base = "https://example.org/v1".into();
        let mut b = json!({});
        api_effort(&r, &mut b, Some(1024));
        assert_eq!(b, json!({}));
    }

    #[test]
    fn api_body_only_standard_fields() {
        let b = api_body("m", &json!([]), 1.5, 2048, false);
        for k in ["seed", "top_k", "min_p", "logit_bias", "repeat_penalty", "chat_template_kwargs", "timings_per_token"] {
            assert!(b.get(k).is_none(), "{k}");
        }
        assert_eq!(b["temperature"], json!(1.0));
        assert_eq!(b["max_tokens"], json!(8192));
        assert_eq!(b["thinking"]["type"], "disabled");
        assert_eq!(api_body("m", &json!([]), 0.7, 2048, true)["thinking"]["type"], "enabled");
    }

    #[test]
    fn caption_hint_unescapes_and_empty() {
        assert_eq!(caption_hint(&[]), "");
        let h = caption_hint(&["nipples".into(), " ".into(), r"hu tao \(genshin impact\)".into()]);
        assert!(h.ends_with("Tags: nipples, hu tao (genshin impact)"), "{h}");
    }

    #[test]
    fn payload_seed_wraps_like_python() {
        // Python：-3 % 2**31 == 2147483645
        assert_eq!(
            payload(&json!([]), 1.0, -3, false, None, true)["seed"],
            json!(2147483645i64)
        );
    }

    /// 2026-10-30 官方 PE 拿掉了：文字一律通用模型，有圖或看圖寫說明一律通用讀圖模型，沒有退路
    #[test]
    fn rewrite_always_uses_the_general_model() {
        assert_eq!(rewrite_kind("t2i", false, false), "adult");
        assert_eq!(rewrite_kind("zh", false, false), "adult");
        assert_eq!(rewrite_kind("anima", false, false), "adult");
        assert_eq!(rewrite_kind("i2i", false, false), "adult_vision");
        assert_eq!(rewrite_kind("t2i", false, true), "adult_vision");
        assert_eq!(rewrite_kind("caption", true, true), "adult_vision");
    }

    #[test]
    fn payload_sets_thinking_budget() {
        let b = with_think_budget(payload(&json!([]), 0.7, 1, true, Some(2000), true), Some(256));
        assert_eq!((b["thinking_budget_tokens"].clone(), b["chat_template_kwargs"]["enable_thinking"].clone()), (json!(256), json!(true)));
        let unlimited = with_think_budget(payload(&json!([]), 0.7, 1, true, Some(2000), true), Some(-1));
        assert!(unlimited.get("thinking_budget_tokens").is_none());
        let off = with_think_budget(payload(&json!([]), 0.7, 1, false, Some(2000), true), None);
        assert!(off.get("thinking_budget_tokens").is_none() && off["chat_template_kwargs"]["enable_thinking"] == json!(false));
    }

    #[test]
    fn skill_rules_go_after_the_users_words() {
        assert_eq!((skill_guide("t2i", "moss"), skill_guide("t2i", "qwen21"), skill_guide("t2i", ""), skill_guide("anima", "")), (Some("moss"), Some("qwen"), None, Some("anima")));
        let mut m = json!({"role": "user", "content": "海邊"});
        append_text(&mut m, "RULES");
        assert_eq!(m["content"], "海邊\n\nRULES");
        let mut m = json!({"role": "user", "content": [{"type": "image_url"}, {"type": "text", "text": "改背景"}]});
        append_text(&mut m, "RULES");
        assert_eq!(m["content"][1]["text"], "改背景\n\nRULES");
        let mut m = json!({"role": "user", "content": [{"type": "image_url"}]});
        append_text(&mut m, "RULES");
        assert_eq!(m["content"][1], json!({"type": "text", "text": "RULES"}));
    }

    #[test]
    fn looping_catches_a_model_copying_itself() {
        // 2026-10-28 擂台 9B 把整份提示詞一直重抄（節錄同樣的句型）
        let block = "1girl, 1boy, hetero, long hair, red hair, large breasts, kneeling, on knees, upright torso, hands on breasts, holding breasts, thighs, bed, center, left pillow, upper right, downlooking, sunlight, warm colors, ";
        let start = "{\"action\":\"generate\",\"prompt\":\"masterpiece, best quality, ";
        assert!(!looping(&format!("{start}{block}")));
        assert!(!looping(&format!("{start}{block}{block}")), "重複一次還不算");
        assert!(looping(&format!("{start}{block}{block}{block}")));
        // 短句一直循環、中文（多位元組）也抓得到，切點不會落在字中間
        assert!(looping(&"好的，我再想一下。".repeat(40)));
        assert!(looping(&format!("{}{}", "思考：", "等等，讓我重新確認構圖。".repeat(30))));
        // 正常的長提示詞：用詞會重複，但不會整段一樣
        let normal = (1..=40).map(|i| format!("detail number {i} of the scene, with its own lighting and color note")).collect::<Vec<_>>().join(", ");
        assert!(!looping(&normal));
        assert!(!looping(""));
    }

    /// 假的 llama-server 一直串流同一段：生圖站要自己斷線，不能等它寫到 max_tokens
    #[tokio::test]
    async fn chat_hangs_up_on_a_looping_model() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut req = vec![0u8; 65536];
            let _ = s.read(&mut req).await;
            s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n").await.unwrap();
            let line = format!("data: {}\n\n", json!({"choices": [{"delta": {"content": "1girl, 1boy, kneeling, paizuri, red hair, large breasts, bed, sunlight, "}}]}));
            let mut sent = 0;
            for _ in 0..3000 {
                if s.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                sent += 1;
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            sent
        });
        let dir = std::env::temp_dir().join(format!("anima_pe_loop_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hub = crate::hub::Hub::new();
        let db = Arc::new(crate::db::Db::open(&dir.join("t.db")).unwrap());
        let svc = Service::new(&dir, &dir, crate::comfy::Comfy::new("http://127.0.0.1:1", db, hub.clone()), &dir.join("settings.json"), hub, &dir);
        let (tx, mut rx) = mpsc::channel(8192);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let em = Emitter { tx, cancel: CancellationToken::new() };
        let Ok((content, _, _)) = svc.chat_at(&base, None, &json!({}), &em, false).await else { panic!("chat_at 失敗") };
        assert!(looping(&content), "停下來的時候已經在重複");
        assert!(content.len() < 2000, "最多多看一輪就要停：收了 {} 位元組", content.len());
        let sent = server.await.unwrap();
        assert!(sent < 3000, "斷線後假伺服器就寫不進去：寫了 {sent} 段");
    }

    #[test]
    fn agent_payload_does_not_bias_tokens() {
        let messages = json!([{"role":"user", "content":"intimate, sensual, suggestive, implied"}]);
        for model in ["Qwen4-35B-A3B-UD-IQ4_XS.gguf", "remote-a3b", "custom"] {
            for think in [None, Some(256)] {
                let b = agent_payload(model, &messages, 0.7, 1, 2000, think);
                assert!(b.get("logit_bias").is_none(), "{model} {think:?}");
                assert_eq!(b["messages"], messages);
                assert_eq!(b["chat_template_kwargs"]["enable_thinking"], think.is_some());
            }
        }
    }

    #[test]
    fn visible_text_keeps_exact_strings_without_enforcing_style_quotes() {
        let ask = "黑板上面清楚寫「今日特調」，下面寫「拿鐵 120」";
        assert_eq!(missing_visible_text("Chalk lettering reads \"今日特調\".", ask), vec!["拿鐵 120"]);
        assert!(missing_visible_text("Chalk lettering reads \"今日特調\" and \"拿鐵 120\".", ask).is_empty());
        assert_eq!(missing_visible_text("Today's special, latte 120", ask), vec!["今日特調", "拿鐵 120"]);
        assert!(missing_visible_text("A red dress.", "穿「紅色洋裝」的成年女性").is_empty());
        assert_eq!(missing_visible_text("Autumn books", "海報大標題「秋日書市」，下面「10月27日」"), vec!["秋日書市", "10月27日"]);
        assert_eq!(missing_visible_text("A sign", "The sign reads \"OPEN\""), vec!["OPEN"]);
    }
}

#[cfg(test)]
mod fit_context_tests {
    use super::fit_context;
    use serde_json::json;

    #[test]
    fn vllm_max_tokens_shrinks_to_what_fits() {
        let mut b = json!({"max_tokens": 8192, "messages": [{"role": "user", "content": "hi"}]});
        let e = "llama-server 回應 400：{\"object\":\"error\",\"message\":\"This model's maximum context length is 16384 tokens. However, you requested 17000 tokens (8808 in the messages, 8192 in the completion).\"}";
        assert!(fit_context(&mut b, e));
        assert_eq!(b["max_tokens"], json!(16384 - 8808 - 64));
    }

    #[test]
    fn preset_or_rejection_never_replaces_the_request_on_overflow() {
        for suffix in ["Rejected: invalid JSON", "開始輸出"] {
            let mut b = json!({"max_tokens": 512, "messages":[
                {"role":"system","content":"sys"}, {"role":"user","content":"The user says: 畫海港"},
                {"role":"assistant","content":"bad response"}, {"role":"user","content":suffix}
            ]});
            let original = b.clone();
            assert!(!fit_context(&mut b, "llama-server 回應 400：exceed_context_size"));
            assert_eq!(b, original);
        }
    }

    #[test]
    fn context_error_keeps_every_message_and_image() {
        let img = json!({"type": "image_url", "image_url": {"url": "data:image/jpeg;base64,AA"}});
        let mut b = json!({"max_tokens": 4096, "messages": [
            {"role": "system", "content": "sys"},
            {"role": "user", "content": [{"type": "text", "text": "a"}, img.clone()]},
            {"role": "assistant", "content": "{}"},
            {"role": "user", "content": [{"type": "text", "text": "b"}, img.clone()]},
        ]});
        let e = "llama-server 回應 400：{\"error\":{\"code\":400,\"message\":\"the request exceeds the available context size, try increasing it\",\"type\":\"exceed_context_size_error\"}}";
        let original = b.clone();
        assert!(!fit_context(&mut b, e));
        assert_eq!(b, original);
    }

    #[test]
    fn other_errors_are_left_alone() {
        let mut b = json!({"max_tokens": 8192, "messages": [{"role": "user", "content": "hi"}]});
        assert!(!fit_context(&mut b, "llama-server 回應 401：invalid api key"));
        assert!(!fit_context(&mut b, "llama-server 回應 500：context length exceeded"));
        assert!(!fit_context(&mut b, "連不到 llama-server：timeout"));
        assert_eq!(b["max_tokens"], json!(8192));
    }
}
