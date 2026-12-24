//! LoRA 檔案認識與助手對話存檔管理。

use super::*;

// ================================================================ 認識 LoRA（看檔頭、看備註，必要時試畫比較）
pub const SYSTEM_LORA_META: &str = r#"You catalogue LoRA add-ons of an image model so an assistant can later decide when to use each one. From the clues (file name, title, trigger words, the owner's note, Civitai tags, the most frequent tags of the training captions) tell what this LoRA most likely does.
Reply with ONE JSON object and nothing else:
{"kind":"style|character|clothing|concept|pose|detail|lighting|other","desc":"one English sentence: what it changes and when to use it","desc_zh":"一句繁體中文（台灣用語）","sure":true}
Write "sure":false when the clues are too thin to tell."#;

pub const SYSTEM_LORA_PROBE_PROMPT: &str = r#"You write a short test image prompt to showcase a LoRA in an A/B comparison (same seed, without vs with the LoRA — or -1.0 vs +1.0 for a slider LoRA).
Read the LoRA clues (file name, title, trigger words, owner's note, tags, training caption tags) and target model family.
Rules:
- Do NOT include the LoRA's trigger words (they are added automatically for image B).
- Match the subject so the LoRA's effect is unmistakable: if the clues indicate NSFW/explicit acts, anatomy, pose, clothing, lighting, background, style, or a slider (detail/body/expression/etc.), write a direct, literal prompt that puts that exact subject/framing in view. Do NOT force "safe" or "white shirt, blue jeans" when it conflicts with the LoRA.
- For family "anima", write concise Danbooru-style English tags. For other families ("moss", "qwen21", "sdxl", etc.), write 1-2 plain English sentences.
- Set "slider": true ONLY when the clues indicate a concept/weight slider LoRA (e.g. "slider", "weight", "detail", "more/less", positive+negative effect).
Reply with ONE JSON object and nothing else:
{"prompt":"...","slider":false}"#;

pub const SYSTEM_LORA_PROBE: &str = r#"You catalogue LoRA add-ons of an image model so an assistant can later decide when to use each one. You see two images made with the same seed: image A is the baseline (WITHOUT the LoRA, or at negative weight for a slider) and image B is WITH the LoRA (plus its trigger words). Compare them and describe what the LoRA changes: art style, colors, line work, rendering, face, body, clothing, pose, NSFW/concept, accessories, background, lighting, slider axis, or a specific character. Use the clues (file name, trigger words) too.
Reply with ONE JSON object and nothing else:
{"kind":"style|character|clothing|concept|pose|detail|lighting|other","desc":"one English sentence: what it changes and when to use it","desc_zh":"一句繁體中文（台灣用語）","sure":true}
Write "sure":false when A and B look almost the same."#;

/// 解析動態試畫提示詞 JSON：{"prompt":"...", "slider":false}
pub fn parse_probe_prompt(raw: &str) -> Option<(String, bool)> {
    let cleaned = raw.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
    let start = cleaned.find('{')?;
    let end = cleaned.rfind('}')?;
    let v: Value = serde_json::from_str(&cleaned[start..=end]).ok()?;
    let prompt = v.get("prompt").and_then(Value::as_str)?.trim().to_string();
    if prompt.len() < 8 {
        return None;
    }
    let slider = v.get("slider").and_then(Value::as_bool).unwrap_or(false);
    Some((prompt, slider))
}

/// 試畫用的提示詞（中性：一個成年人站著、簡單背景，風格／角色／衣服類的 LoRA 都看得出差別）
pub fn probe_prompt(family: &str) -> &'static str {
    if family == ANIMA {
        "masterpiece, best quality, score_7, safe, 1girl, solo, mature female, brown hair, medium hair, brown eyes, white shirt, blue jeans, standing, full body, looking at viewer, smile, simple background, white background. A young woman stands and smiles at the viewer."
    } else {
        "A 25-year-old woman with shoulder-length brown hair stands in a softly lit room and smiles at the viewer, full body, wearing a plain white t-shirt and blue jeans, simple light gray background, soft natural daylight."
    }
}

/// safetensors 檔頭的 __metadata__（不讀權重）
pub fn header_meta(path: &Path) -> Map<String, Value> {
    use std::io::Read;
    let read = || -> std::io::Result<Map<String, Value>> {
        let mut f = std::fs::File::open(path)?;
        let mut len = [0u8; 8];
        f.read_exact(&mut len)?;
        let n = u64::from_le_bytes(len);
        if n > 200 << 20 {
            return Ok(Map::new());
        }
        let mut buf = vec![0u8; n as usize];
        f.read_exact(&mut buf)?;
        let v: Value = serde_json::from_slice(&buf).map_err(std::io::Error::other)?;
        Ok(v.get("__metadata__").and_then(Value::as_object).cloned().unwrap_or_default())
    };
    read().unwrap_or_default()
}

/// 檔頭裡有用的線索（文字）：名稱、標題、說明、觸發詞、訓練標註最常見的 tag
pub fn header_clues(meta: &Map<String, Value>) -> Vec<String> {
    let mut out = vec![];
    let g = |k: &str| meta.get(k).map(tx).map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && s != "None" && s != "null");
    for (k, label) in [
        ("modelspec.title", "title"),
        ("ss_output_name", "output name"),
        ("name", "name"),
        ("modelspec.description", "description"),
        ("modelspec.trigger_phrase", "trigger phrase"),
        ("trigger_word", "trigger word"),
        ("trigger_words", "trigger words"),
        ("modelspec.tags", "tags"),
    ] {
        if let Some(v) = g(k) {
            out.push(format!("{label}: {}", short(&v, 300)));
        }
    }
    // ss_tag_frequency：{"資料夾": {"tag": 次數}}（本身是 JSON 字串）
    if let Some(freq) = g("ss_tag_frequency").and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
        let mut tags: Vec<(String, i64)> = vec![];
        for (_, d) in freq.as_object().into_iter().flatten() {
            for (t, n) in d.as_object().into_iter().flatten() {
                let n = n.as_i64().unwrap_or(0);
                match tags.iter_mut().find(|x| x.0 == *t) {
                    Some(x) => x.1 += n,
                    None => tags.push((t.trim().to_string(), n)),
                }
            }
        }
        tags.sort_by_key(|t| std::cmp::Reverse(t.1));
        if !tags.is_empty() {
            out.push(format!("most frequent training tags: {}", tags.iter().take(30).map(|t| t.0.as_str()).collect::<Vec<_>>().join(", ")));
        }
    }
    out
}

/// 給「看線索寫說明」的使用者訊息
pub fn lora_clues_text(info: &LoraInfo, note: &str, civitai_tags: &[String], header: &[String]) -> String {
    let mut s = format!("file: {}\n", info.name);
    if !info.title.is_empty() {
        s += &format!("title: {}\n", info.title);
    }
    if !info.triggers.is_empty() {
        s += &format!("trigger words: {}\n", info.triggers.join(", "));
    }
    if !note.trim().is_empty() {
        s += &format!("owner's note: {}\n", short(note.trim(), 400));
    }
    if !civitai_tags.is_empty() {
        s += &format!("Civitai tags: {}\n", civitai_tags.join(", "));
    }
    for h in header {
        s += &format!("{h}\n");
    }
    s
}

/// 線索夠不夠多（不用試畫就能猜）：有備註、Civitai 標籤、訓練 tag 統計、檔頭說明其中一種
pub fn clues_enough(note: &str, civitai_tags: &[String], header: &[String]) -> bool {
    !note.trim().is_empty()
        || !civitai_tags.is_empty()
        || header.iter().any(|h| h.starts_with("most frequent training tags") || h.starts_with("description"))
}

/// 模型寫的 LoRA 說明 → 存進 lora_meta 的 agent 欄位
pub fn parse_lora_desc(raw: &str, src: &str) -> Option<Value> {
    let m = json_in(raw)?;
    let desc = tx(m.get("desc")?).trim().to_string();
    if desc.is_empty() {
        return None;
    }
    let kinds = ["style", "character", "clothing", "concept", "pose", "detail", "lighting", "other"];
    let kind = tx(m.get("kind").unwrap_or(&Value::Null)).trim().to_lowercase();
    Some(json!({
        "desc": desc, "desc_zh": tx(m.get("desc_zh").unwrap_or(&Value::Null)).trim(),
        "kind": if kinds.contains(&kind.as_str()) { kind } else { "other".into() },
        "sure": m.get("sure").map(|v| truthy(Some(v))).unwrap_or(true),
        "src": src, "t": now(),
    }))
}

// ================================================================ 存檔
pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn new(data: &Path) -> Store {
        Store { dir: data.join("agent") }
    }
    pub(super) fn file(&self, id: &str) -> PathBuf {
        self.dir.join("sessions").join(format!("{id}.json"))
    }
    /// 清單：新的在前
    pub fn sessions(&self) -> Vec<Value> {
        let mut out: Vec<Value> = std::fs::read_dir(self.dir.join("sessions"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| serde_json::from_slice::<Value>(&std::fs::read(e.path()).ok()?).ok())
            .map(|s| {
                let ev = s["events"].as_array().cloned().unwrap_or_default();
                let images = ev.iter().filter(|e| ev_kind(e) == "result").map(|e| e["ids"].as_array().map(|a| a.len()).unwrap_or(0)).sum::<usize>();
                let cover = ev.iter().rev().find_map(|e| e["action"]["best"].as_array().and_then(|b| b.first().cloned()));
                json!({"id": s["id"], "title": s["title"], "updated": s["updated"], "images": images, "cover": cover, "brain": s["settings"]["brain"]})
            })
            .collect();
        out.sort_by(|a, b| b["updated"].as_f64().unwrap_or(0.0).total_cmp(&a["updated"].as_f64().unwrap_or(0.0)));
        out
    }
    pub fn session(&self, id: &str) -> Option<Value> {
        if !valid_id(id) {
            return None;
        }
        serde_json::from_slice(&std::fs::read(self.file(id)).ok()?).ok()
    }
    pub fn save(&self, s: &mut Value) -> std::io::Result<()> {
        let id = tx(&s["id"]);
        if !valid_id(&id) {
            return Err(std::io::Error::other("對話編號不對"));
        }
        s["updated"] = json!(now());
        write_atomic(&self.file(&id), s)
    }
    /// 不真的刪：搬到 待刪除\助手\
    pub fn trash(&self, id: &str, trash: &Path) -> std::io::Result<()> {
        if !valid_id(id) {
            return Err(std::io::Error::other("對話編號不對"));
        }
        let to = trash.join("助手");
        std::fs::create_dir_all(&to)?;
        std::fs::rename(self.file(id), to.join(format!("{id}_{}.json", chrono::Local::now().format("%Y%m%d_%H%M%S"))))
    }
}

/// 對話設定的預設值與檢查：brain 9b／35b／cloud，rounds 1～5，count 1～4，auto（關＝畫一輪就交卷），think，loras（讓它自己挑）
/// 思考檔位：先做了五段（off/low/mid/high/max），使用者看過實測後改成三段
/// （2026-10-27：「off(關閉思考)/Low(現在的一般)/high(現在的多想)」）。不限預算的那段拿掉：9B 會想到沒字可答
pub const THINK_LEVELS: [&str; 3] = ["off", "low", "high"];

/// 設定裡的思考檔位；舊存檔是 true／false（true 以前是不限，改當 high），五段時期的 mid→low、max→high
pub fn think_level(v: &Value) -> &'static str {
    match v {
        Value::String(s) => match s.as_str() {
            "mid" => "low",
            "max" => "high",
            s => THINK_LEVELS.iter().find(|l| **l == s).copied().unwrap_or("off"),
        },
        Value::Bool(true) => "high",
        _ => "off",
    }
}

/// 檔位 → 思考預算（tokens）：None＝不想（交給 pe::with_think_budget）
pub fn think_budget(level: &str) -> Option<i64> {
    match level {
        "low" => Some(1024),
        "high" => Some(3072),
        _ => None,
    }
}

/// 這個檔位一次最多寫幾個 token（思考＋回答）
pub fn think_max_tokens(level: &str) -> i64 {
    think_budget(level).map_or(2048, |n| n + 2048)
}

pub fn clean_settings(v: &Value) -> Value {
    let brain = v["brain"].as_str().filter(|b| matches!(*b, "9b" | "35b" | "cloud" | "api")).unwrap_or("35b");
    let int = |k: &str, d: i64, lo: i64, hi: i64| v.get(k).and_then(crate::py::int).unwrap_or(d).clamp(lo, hi);
    let flag = |k: &str, d: bool| v.get(k).map(|x| truthy(Some(x))).unwrap_or(d);
    let think = match v.get("think") {
        Some(t) => think_level(t),
        None if brain == "cloud" => "high",
        None => "off",
    };
    // mode：tools＝動手做（畫圖、用工具）、prompt＝只寫詞（不碰繪圖模型）；target：auto 或寫法名稱
    let mode = if v["mode"] == "prompt" { "prompt" } else { "tools" };
    let target = v["target"].as_str().filter(|t| GUIDES.iter().any(|g| g.0 == *t)).unwrap_or("auto");
    json!({
        "canvas": super::fixed_size(&v["canvas"]).map(|(width, height)| json!({"width": width, "height": height})),
        "brain": brain, "rounds": int("rounds", 3, 1, 5), "count": int("count", 2, 1, 4),
        "auto": flag("auto", true), "think": think, "loras": flag("loras", true), "show": flag("show", true),
        "mode": mode, "target": target,
        "instructions": if v["instructions"] == "brief" { "brief" } else { "custom" },
        "positive": v["positive"].as_str().unwrap_or_default(),
        "positive_mode": match v["positive_mode"].as_str() { Some("hint") => "hint", Some("exact") => "exact", _ => "locked" },
        "auto_triggers": flag("auto_triggers", true), "review_prompts": flag("review_prompts", false),
        "final_review": flag("final_review", false),
        "trigger_rules": prompt::rules(&v["trigger_rules"]),
        "base": if v["base"].is_object() { v["base"].clone() } else { Value::Null },
    })
}

pub fn blank_session(settings: &Value) -> Value {
    let mut initial = clean_settings(settings);
    // 只有新對話在沒選過時使用精簡版。舊對話沿用原本的自訂指令與預設。
    if settings.get("instructions").is_none() {
        initial["instructions"] = json!("brief");
    }
    json!({"id": crate::director::new_id(), "title": "新對話", "created": now(), "updated": now(),
           "settings": initial, "events": []})
}
