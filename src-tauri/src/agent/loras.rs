//! LoRA 目錄篩選、提示詞組裝與系統訊息建構。

use super::*;
use super::actions::{int_of, norm};

// ================================================================ LoRA 目錄
/// 助手看得到的一個 LoRA
#[derive(Debug, Clone, PartialEq)]
pub struct LoraInfo {
    /// ComfyUI 的名稱（qwen21\snowglow_qwen21_2000.safetensors）
    pub name: String,
    pub title: String,
    pub triggers: Vec<String>,
    /// 做什麼用的（英文一句；沒有就是空的）
    pub desc: String,
    pub strength: f64,
    pub min: f64,
    pub max: f64,
    pub fav: bool,
}

impl LoraInfo {
    /// 從 /api/state 那種 LoRA 物件（name＋lora_meta 欄位）讀出來
    pub fn from_meta(name: &str, m: &Value) -> LoraInfo {
        let num = |k: &str, d: f64| m.get(k).and_then(crate::py::float).unwrap_or(d);
        let strength = num("strength", 1.0);
        let (lo, hi) = (num("min", 0.0), num("max", 0.0));
        let (min, max) = if hi > lo { (lo, hi) } else { ((strength - 0.6).max(0.1), (strength + 0.6).min(2.0)) };
        let ag = &m["agent"];
        let desc = tx(&ag["desc"]);
        LoraInfo {
            name: name.to_string(),
            title: tx(&m["title"]),
            triggers: m["triggers"].as_array().into_iter().flatten().map(tx).filter(|t| !t.trim().is_empty()).collect(),
            desc: if desc.trim().is_empty() { tx(&m["note"]).lines().next().unwrap_or("").to_string() } else { desc },
            strength,
            min,
            max,
            fav: truthy(m.get("fav")),
        }
    }

    /// 檔名（不含資料夾和副檔名）
    pub fn stem(&self) -> String {
        let base = self.name.rsplit(['/', '\\']).next().unwrap_or(&self.name);
        base.strip_suffix(".safetensors").unwrap_or(base).to_string()
    }

    /// 助手可以自己挑嗎：護欄已拆，所有 LoRA 都可以挑
    pub fn agent_may_pick(&self) -> bool {
        true
    }
}

/// 名字對到目錄裡的 LoRA：完整名稱 → 檔名（不分大小寫、可省副檔名）→ 標題
pub fn find_lora<'a>(list: &'a [LoraInfo], name: &str) -> Option<&'a LoraInfo> {
    let n = name.trim().to_lowercase();
    if n.is_empty() {
        return None;
    }
    let n2 = n.replace('/', "\\");
    let stem = n2.rsplit('\\').next().unwrap_or(&n2).trim_end_matches(".safetensors").to_string();
    list.iter()
        .find(|l| l.name.to_lowercase() == n2)
        .or_else(|| list.iter().find(|l| l.stem().to_lowercase() == stem))
        .or_else(|| list.iter().find(|l| !l.title.is_empty() && l.title.to_lowercase() == n))
}

/// 工作說明裡的 LoRA 段落。fixed＝使用者在生成頁固定掛的（一律套用，不給它選）
pub fn loras_text(list: &[LoraInfo], fixed: &[LoraInfo], allow: bool) -> String {
    let mut out = vec![];
    if !fixed.is_empty() {
        out.push(format!(
            "Always on (chosen by the user, already applied, do not list them in \"loras\"): {}.",
            fixed.iter().map(|l| if l.triggers.is_empty() { l.stem() } else { format!("{} (trigger words: {})", l.stem(), l.triggers.join(", ")) }).collect::<Vec<_>>().join("; ")
        ));
    }
    let free: Vec<&LoraInfo> = list.iter().filter(|l| l.agent_may_pick() && !fixed.iter().any(|f| f.name == l.name)).collect();
    if !allow || free.is_empty() {
        out.push("You cannot add LoRAs: always write \"loras\":[].".into());
        return out.join("\n");
    }
    out.push(format!(
        "Use one only when its description clearly matches what the user wants (at most {} in total). Put its trigger words in the prompt. Start at its default strength; if its effect is too weak raise it by 0.2, if it breaks the picture lower it. If none fits, write \"loras\":[].",
        MAX_LORAS.saturating_sub(fixed.len()).max(1)
    ));
    for l in free.iter().take(60) {
        let mut line = format!("- {}", l.name);
        if !l.title.is_empty() && l.title != l.stem() {
            line += &format!(" | {}", l.title);
        }
        line += &format!(" | {}", if l.desc.trim().is_empty() { "(unknown purpose: guess from the name, use only if the name clearly matches)".to_string() } else { l.desc.trim().to_string() });
        if !l.triggers.is_empty() {
            line += &format!(" | trigger words: {}", l.triggers.join(", "));
        }
        line += &format!(" | strength {} ({}-{})", fmt_num(l.strength), fmt_num(l.min), fmt_num(l.max));
        out.push(line);
    }
    out.join("\n")
}

pub(super) fn fmt_num(x: f64) -> String {
    let s = format!("{x:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// 整份工作說明：system＝工作說明、guide＝這個家族的寫法（都可能是使用者改過的）。工具段落填進 {tools}，沒有就接在最後
pub fn system_prompt(system: &str, guide: &str, family: &str, loras: &str) -> String {
    let sizes = if family == QWEN21 { SIZES_QWEN } else { SIZES_ANIMA };
    crate::agent_tools::with_tools(&system.replace("{model_guide}", guide).replace("{sizes}", sizes).replace("{loras}", loras))
}

/// 只寫詞模式的工作說明：{target}＝寫法的名稱和用途、{guide}＝那份寫法全文、{sizes}＝尺寸
pub fn prompt_system(system: &str, guide: &str, guide_name: &str, family: &str) -> String {
    let sizes = if family == QWEN21 { SIZES_QWEN } else { SIZES_ANIMA };
    let target = GUIDES.iter().find(|g| g.0 == guide_name).map(|g| g.3).unwrap_or("the image model");
    system.replace("{target}", target).replace("{guide}", guide).replace("{sizes}", sizes)
}

/// 只寫詞模式：讀回 {"action":"prompt",…} 或 {"action":"reply",…}；不合格回傳要退回的英文說明。
/// guide_name 決定檢查：Qwen 改圖／多圖可以寫中文，Anima 修 tag，圖片才有尺寸
pub fn parse_prompt_action(raw: &str, family: &str, guide_name: &str) -> Result<Map<String, Value>, String> {
    parse_prompt_for(raw, family, guide_name, false)
}

pub(crate) fn parse_prompt_for(raw: &str, family: &str, guide_name: &str, brief: bool) -> Result<Map<String, Value>, String> {
    let Some(m) = act_json(raw) else {
        return Err("Your reply was not a JSON object. Reply with exactly ONE JSON object, nothing else.".into());
    };
    prompt_fields(&m, family, guide_name, brief)
}

/// 漫畫畫家另有分層文字欄，直接使用同一份已解析的 JSON。
pub(crate) fn parse_prompt_fields(m: &Map<String, Value>, family: &str, guide_name: &str) -> Result<Map<String, Value>, String> {
    prompt_fields(m, family, guide_name, false)
}

pub(crate) fn prompt_fields(m: &Map<String, Value>, family: &str, guide_name: &str, brief: bool) -> Result<Map<String, Value>, String> {
    let action = tx(m.get("action").unwrap_or(&Value::Null)).trim().to_lowercase();
    let is_reply = action == "reply" || (action.is_empty() && !m.contains_key("prompt"));
    if is_reply {
        let msg = tx(m.get("message").or(m.get("say")).or(m.get("note")).unwrap_or(&Value::Null)).trim().to_string();
        if msg.is_empty() {
            return Err("\"message\" is empty. Write your reply to the user in Traditional Chinese.".into());
        }
        return Ok(Map::from_iter([("action".into(), json!("reply")), ("message".into(), json!(msg))]));
    }
    if !matches!(action.as_str(), "prompt" | "generate" | "") {
        return Err(format!("Unknown action \"{action}\". Use prompt or reply."));
    }
    let mut prompt = tx(m.get("prompt").unwrap_or(&Value::Null)).trim().to_string();
    let edit = matches!(guide_name, "qwen_edit" | "qwen_multiref");
    let video = guide_name.ends_with("_video");
    if brief {
        if prompt.is_empty() {
            return Err("提示詞卡需要 prompt。".into());
        }
    } else {
        if prompt.chars().count() < 15 {
            return Err("\"prompt\" is missing or too short. Write the complete prompt.".into());
        }
        if !edit && has_cjk_outside_quotes(&prompt) {
            return Err("The prompt must be written in English (only text that must appear inside the picture may stay in quotes). Reply again.".into());
        }
        let low = norm(&prompt);
        if let Some(p) = GUIDE_ECHO.iter().find(|p| low.contains(*p)) {
            return Err(format!("Your prompt copied the writing instructions (\"{p}\"). Follow them instead: describe the actual picture."));
        }
        match guide_name {
            "anima" => prompt = crate::pe::fix_anima_tags(&prompt),
            "qwen" | "moss" => prompt = crate::pe::strip_ratio(&prompt),
            _ => {}
        }
    }
    let mut out = Map::from_iter([
        ("action".into(), json!("prompt")),
        ("prompt".into(), json!(prompt)),
        ("negative".into(), json!(tx(m.get("negative").or(m.get("negative_prompt")).unwrap_or(&Value::Null)).trim())),
        ("note".into(), json!(tx(m.get("note").or(m.get("message")).or(m.get("say")).unwrap_or(&Value::Null)).trim())),
        ("guide".into(), json!(guide_name)),
    ]);
    if !video && !edit {
        let (dw, dh) = default_size(family);
        let w = m.get("width").and_then(int_of).unwrap_or(dw);
        let h = m.get("height").and_then(int_of).unwrap_or(dh);
        let (w, h) = snap_size_for(prompt_family(guide_name, family), w, h);
        out.insert("width".into(), json!(w));
        out.insert("height".into(), json!(h));
    }
    Ok(out)
}

/// 使用者附圖時的說明（依能不能把圖餵給生圖模型分三種）。工作說明裡有 {images} 就填在那裡，沒有（舊的自訂說明）就接在最後
/// refs_mode：multi＝Qwen 2.1 本機（多圖參考／改圖）、one＝Anima／MOSS 本機（圖生圖重繪一張）、""＝只能看（雲端或其他模型）
pub fn images_text(refs_mode: &str) -> String {
    let head = "The user may attach images to a message. They are shown to you as \"User image N\" (N stays the same for the whole chat). \
Look at them closely before writing anything: they show what the user means (a character, an outfit, a pose, a place, a style) or a picture the user wants changed. \
\"check\" is only about the images YOU generated (judged against the request and the user's images); before your first round it stays [].";
    let how = match refs_mode {
        "multi" => "When the user wants THEIR picture changed or reused (\"this image\", \"same person\", \"change the hair\", \"put her in…\", \"combine these\"), you must use refs. \
To build on user images, add \"refs\":[N,...] to generate (user image numbers, in the order you want them). With refs the image model edits or combines those images: \
one ref = redraw that image following the prompt (change the clothes, the background, the pose, the style…); \
two or more = combine them, and the prompt must name each one as <image1>, <image2>… in the order of refs (for example \"the woman from <image1> wearing the dress from <image2>, standing on a beach\"). \
Describe in the prompt what to keep and what to change. Leave refs out to draw from text only; when a user image is only a loose idea or style reference, describe it in words instead.",
        "one" => "When the user wants THEIR picture changed or redrawn (\"this image\", \"same person, same pose\", \"change the hair / background\"), you must use refs: \
describe the new version in the prompt (the new hair, the new background…) and drop what is being replaced. To redraw a user image, add \"refs\":[N] (exactly one image) and \"denoise\" to generate: 0.3 = touch-ups only; 0.5 = same picture with small changes (expression, small details); \
0.7 = keeps the look and pose, can change the background and lighting; 0.85 = keeps the pose and composition but can change hair color and clothes; 0.95 = keeps only the rough composition. \
Changing the background needs at least 0.7; changing a hair or clothing color needs at least 0.85; turning the person into a zombie or monster, or adding heavy wounds and gore, needs 0.9. \
Remove from the prompt the words for what is being replaced (new background on a beach → no cafe, window or coffee machine words). \
If your result kept too much of the original (old color, old background), raise denoise by 0.1 instead of only repeating words. \
The prompt still describes the whole picture you want. Leave refs out to draw from text only; when the user wants a similar character or style, describe it in the prompt instead. Redrawing keeps the angle and pose: for a turnaround, a back or side view or other angles of the user's character, call the character_sheet tool with \"ref\":N instead. \
To change only the pose, the arms or the hands while keeping everything else, redrawing does not work either (low denoise keeps the old pose, high denoise turns the picture into another person): call the edit tool with \"ref\":N and an instruction that names only that change.",
        _ => return format!("{head}\nYou can look at user images but cannot feed them to the image model: describe in the prompt everything you need from them."),
    };
    // 2026-10-29 使用者轉來回報：要「原圖不變只改手臂」，助手卻先畫一張新的 CG 人再在上面改，新畫風之後洗不掉
    let keep = "When the user wants THEIR picture kept and only something changed, every try starts from the user's picture (refs, or the edit tool with \"ref\":N). \
Never draw a new picture from text first and then fix or edit it toward the user's picture: its new face and style stay for good. \
If a try changed the person or the style, go back to the user's picture with a clearer instruction instead of working on that result. \
Edit your own result (edit with \"id\") only when it already looks like the user's picture and needs one more change.";
    format!("{head}\n{how}\n{keep}")
}

/// 工作說明＋使用者附圖的說明
pub fn with_images(system: &str, refs_mode: &str) -> String {
    let t = images_text(refs_mode);
    if system.contains("{images}") {
        system.replace("{images}", &t)
    } else {
        format!("{system}\n\nUSER IMAGES\n{t}")
    }
}

/// 這個請求（最後一句不是插話的使用者訊息起）附的圖的編號
pub fn request_user_images(events: &[Value]) -> Vec<i64> {
    let start = events.iter().rposition(|e| ev_kind(e) == "user" && !truthy(e.get("mid"))).unwrap_or(0);
    user_images(&events[start..]).iter().filter_map(|i| i["n"].as_i64()).collect()
}

/// 整個對話裡使用者附過的圖（照順序；每張有 n＝第幾張，從 1 開始）
pub fn user_images(events: &[Value]) -> Vec<Value> {
    events
        .iter()
        .filter(|e| ev_kind(e) == "user")
        .flat_map(|e| e["images"].as_array().cloned().unwrap_or_default())
        .filter(|i| i["n"].as_i64().is_some() && !tx(&i["name"]).is_empty())
        .collect()
}
