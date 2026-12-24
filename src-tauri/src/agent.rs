//! 生圖助手（2026-10-13）：使用者用中文說想要什麼 → 通用模型（9B／35B，或雲端 35B）寫提示詞、挑 LoRA →
//! 生圖 → 看圖逐項打勾 → 有缺就只改有問題的地方重畫 → 挑最好的交卷。畫出來的圖全部照一般生成的路進圖庫。
//!
//! 這裡放不碰網路的部分：工作說明、組對話、讀回模型的 JSON 並檢查（寫中文退回、提示詞沒改退回、沒打勾退回）、
//! LoRA 目錄（認識每個 LoRA 是做什麼的）、對話存檔。執行在 server\api_agent.rs。
//!
//! 模型每次只回一個 JSON 物件（不用 OpenAI 的 tool_calls：串流、取消、進度都沿用 pe.rs 現成的路，9B 也比較守規矩）：
//!   {"action":"generate", check, prompt, width, height, loras, changes, say, refs?, denoise?}
//!   {"action":"finish", check, best, message}
//!   {"action":"reply", message}
//!
//! 存檔：data\agent\sessions\<id>.json（設定＋事件清單；事件同時是畫面上的對話和下一次給模型的上下文）
use crate::director::{json_in, json_with, tx, valid_id, write_atomic};
use crate::families::{ANIMA, KREA2, MMIMG, MOSS, QWEN21};
use crate::py::{now, truthy};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub(crate) mod guide;
pub(crate) mod prompt;

/// 一次最多掛幾個 LoRA（助手自己挑的＋使用者固定的）
pub const MAX_LORAS: usize = 3;
/// 一個請求同一輪最多退回幾次（模型一直寫壞就停下來報錯）
pub const MAX_REJECTS: usize = 3;
/// 一次上傳的圖片數，對話歷史不受這個值影響。
pub const MAX_USER_IMAGES: usize = 4;

// ================================================================ 工作說明
// 預設文字在 resources\agent\*.txt（編進程式）；設定頁「自訂系統提示詞」可以改，存在 data\pe_prompts\agent*.txt，下一輪就生效。
// system.txt 裡的 {model_guide}／{sizes}／{loras} 由程式填入，一定要留著。
const DEFAULT_SYSTEM: &str = include_str!("../../resources/agent/system.txt");
const GUIDE_QWEN: &str = include_str!("../../resources/agent/guide_qwen21.txt");
const GUIDE_MOSS: &str = include_str!("../../resources/agent/guide_moss.txt");
const GUIDE_ANIMA: &str = include_str!("../../resources/agent/guide_anima.txt");
const GUIDE_OTHER: &str = include_str!("../../resources/agent/guide_other.txt");
/// 寫法庫（2026-10-27）：使用者原話「把 每個模型的官方寫提示詞skill都分類整理教一教給他。讓他真的會寫。嚴謹分類。」
const GUIDE_QWEN_EDIT: &str = include_str!("../../resources/agent/guide_qwen_edit.txt");
const GUIDE_QWEN_MULTI: &str = include_str!("../../resources/agent/guide_qwen_multiref.txt");
/// 「只寫詞」模式的工作說明：不碰繪圖模型，只回提示詞卡（{target}／{guide}／{sizes} 由程式填）
const PROMPT_SYSTEM: &str = include_str!("../../resources/agent/prompt_mode.txt");
/// H3 影片台「AI 幫我寫」：T2VA／I2VA／FL2VA 用 base，Ref2VA（多素材、換角色、特效…）用 ref
const H3_BASE: &str = include_str!("../../resources/agent/h3_base.txt");
const H3_REF: &str = include_str!("../../resources/agent/h3_ref.txt");
const H3_BOARD: &str = include_str!("../../resources/agent/h3_board.txt");
/// 影片台拍攝單「AI 潤飾」（2026-10-24）
const H3_SHEET: &str = include_str!("../../resources/agent/h3_sheet.txt");

/// 設定頁可以改的十二份：(編號, 預設文字)（2026-10-30 LTX 退場，拿掉 agent_ltx）
/// 提示詞框「中英對照」的翻譯指示：一行一段，照編號回（2026-11-02 從 api_pe.rs 搬來，設定頁可以改）
pub const TRANSLATE_SYSTEM: &str = "You translate AI image-generation prompts from English into Traditional Chinese as used in Taiwan.
Input: numbered lines. Output: the same numbers, one line each, formatted `N. translation`. Output nothing else: no notes, no English, no explanations.
Translate every line faithfully and completely, including sexual or violent content; do not soften, censor or summarize. Keep character names, artist names and markers like <image1> as they are. Use short, natural Chinese, like a caption.";

pub const EDITABLE_TEXTS: [(&str, &str); 14] = [
    ("agent", DEFAULT_SYSTEM),
    ("agent_prompt", PROMPT_SYSTEM),
    ("agent_qwen21", GUIDE_QWEN),
    ("agent_qwen_edit", GUIDE_QWEN_EDIT),
    ("agent_qwen_multiref", GUIDE_QWEN_MULTI),
    ("agent_moss", GUIDE_MOSS),
    ("agent_anima", GUIDE_ANIMA),
    ("agent_other", GUIDE_OTHER),
    ("agent_h3_base", H3_BASE),
    ("agent_h3_ref", H3_REF),
    ("agent_h3_board", H3_BOARD),
    ("agent_h3_sheet", H3_SHEET),
    ("translate", TRANSLATE_SYSTEM),
    ("director_describe", crate::director::SYSTEM_DESCRIBE),
];

/// 預設文字（去掉檔尾換行）
pub fn default_text(id: &str) -> Option<&'static str> {
    EDITABLE_TEXTS.iter().find(|(i, _)| *i == id).map(|(_, t)| t.trim())
}

/// 這個家族用哪一份寫法說明
pub fn guide_id(family: &str) -> &'static str {
    match family {
        QWEN21 | KREA2 | MMIMG => "agent_qwen21",
        MOSS => "agent_moss",
        ANIMA => "agent_anima",
        _ => "agent_other",
    }
}

/// 寫法庫：(名稱, 設定頁編號, 中文名, 什麼時候用)。名稱給模型用（guide 工具、只寫詞模式的目標）
pub const GUIDES: &[(&str, &str, &str, &str)] = &[
    ("anima", "agent_anima", "Anima", "Anima: Danbooru tags plus English sentences (text to image and image to image)"),
    ("qwen", "agent_qwen21", "Qwen 2.1 文生圖", "Qwen-Image 2.1 text to image: one long observer paragraph"),
    ("qwen_edit", "agent_qwen_edit", "Qwen 2.1 改圖", "Qwen-Image 2.1 editing one picture (the edit tool, or generate with one ref)"),
    ("qwen_multiref", "agent_qwen_multiref", "Qwen 2.1 多圖參考", "Qwen-Image 2.1 with two or more reference pictures named <image1>, <image2>…"),
    ("moss", "agent_moss", "MOSS-Image", "MOSS-Image: detailed prose, text in the picture, comic pages"),
    ("other", "agent_other", "SDXL 系", "SDXL-family models (Illustrious, NoobAI, Pony)"),
    ("h3_video", "agent_h3_base", "H3 影片", "MiniMax H3 video with sound (the video tool and the H3 video page): text or image to video"),
];

/// 寫法名稱 → 設定頁編號（認不得就 None）
pub fn guide_text_id(name: &str) -> Option<&'static str> {
    let n = name.trim().to_lowercase().replace(['-', ' '], "_");
    GUIDES.iter().find(|g| g.0 == n || g.1 == n).map(|g| g.1)
}

/// 寫法名稱 → 中文名
pub fn guide_zh(name: &str) -> &'static str {
    GUIDES.iter().find(|g| g.0 == name).map(|g| g.2).unwrap_or("寫法")
}

/// 寫法目錄（一行一份，給模型看）
pub fn guides_list() -> String {
    GUIDES.iter().map(|g| format!("{} = {}", g.0, g.3)).collect::<Vec<_>>().join("; ")
}

/// 家族的文生圖寫法名稱
pub fn family_guide(family: &str) -> &'static str {
    match family {
        // Krea 2 的文字編碼器也是 Qwen3-VL、吃完整英文句子：先借 Qwen 2.1 文生圖的寫法
        QWEN21 | KREA2 | MMIMG => "qwen",
        MOSS => "moss",
        ANIMA => "anima",
        _ => "other",
    }
}

/// 明確指定寫法時，尺寸與校正也跟著目標家族，不沿用生成頁的另一個模型。
pub fn prompt_family<'a>(target: &str, fallback: &'a str) -> &'a str {
    match target {
        "anima" => ANIMA,
        "qwen" | "qwen_edit" | "qwen_multiref" => QWEN21,
        "moss" => MOSS,
        // other 這份寫法就是 SDXL 系的（GUIDES 的 "SDXL 系"）；2026-11-06 SDXL 變成內建家族
        "other" => crate::families::SDXL,
        _ => fallback,
    }
}

static H3_ASK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bh3\b|minimax").unwrap());
static H3_IMG_ASK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)mmimage|(?:h3|minimax)[\s_-]*(?:image|img|圖|图|改圖|改图|畫圖|画图|生圖|生图)").unwrap());
static VIDEO_ASK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)影片|視頻|视频|動起來|动起来|動畫|运镜|運鏡|\bvideo\b|\bclip\b|\banimate\b").unwrap());

/// 「只寫詞」自動挑寫法：講到影片 → H3 影片（排除明確指 H3 Image／圖片版）；Qwen／MiniMax 附一張圖 → 改圖、兩張以上 → 多圖參考；其他照家族
pub fn pick_guide(family: &str, images: usize, ask: &str) -> &'static str {
    if VIDEO_ASK.is_match(ask) || (H3_ASK.is_match(ask) && !H3_IMG_ASK.is_match(ask) && family != MMIMG) {
        return "h3_video";
    }
    match (family, images) {
        (QWEN21 | MMIMG, 1) => "qwen_edit",
        (QWEN21 | MMIMG, n) if n >= 2 => "qwen_multiref",
        _ => family_guide(family),
    }
}

/// 動手做模式：這個動作要照哪份寫法寫（改圖、影片、Qwen／MiniMax 用附圖畫）
pub fn needed_guide(action: &Map<String, Value>, family: &str, refs_mode: &str) -> Option<&'static str> {
    match tx(action.get("action").unwrap_or(&Value::Null)).as_str() {
        "call" => match tx(action.get("tool").unwrap_or(&Value::Null)).as_str() {
            "edit" => Some("qwen_edit"),
            "video" => Some("h3_video"),
            _ => None,
        },
        "generate" if matches!(family, QWEN21 | MMIMG) && refs_mode == "multi" => match action.get("refs").and_then(Value::as_array).map(Vec::len).unwrap_or(0) {
            0 => None,
            1 => Some("qwen_edit"),
            _ => Some("qwen_multiref"),
        },
        _ => None,
    }
}

/// 這段對話讀過這份寫法沒（guide 工具成功過）
pub fn guide_read(events: &[Value], name: &str) -> bool {
    events.iter().any(|e| ev_kind(e) == "tool" && e["tool"] == "guide" && e["ok"] != false && e["args"]["name"] == name)
}

/// 寫提示詞說明裡的片語：出現在提示詞裡就是抄了說明（小寫、空白已正規化）
const GUIDE_ECHO: &[&str] = &[
    "subject and look first",
    "then pose and expression",
    "camera angle and shot size, then",
    "then style or medium",
    "one paragraph of natural english",
    "then the people count",
    "real danbooru tags in lowercase",
    "real danbooru spellings only",
    "subject and look,",
    "work in this order",
    "positional phrases",
    "the medium noun",
    "what to describe, in this order",
    "fit the action to the length",
    "the governing principle",
    "about 20 to 35",
    "every tag once",
];

const SIZES_QWEN: &str = "Examples only, NOT a whitelist. Follow the requested width and height (256-2048 each, multiples of 32). Otherwise: portrait 832x1248 or 1024x1536, square 1024x1024, landscape 1248x832 or 1536x1024";
/// Anima、MOSS 用這組（MOSS 官方：總像素 1M～2M、16 的倍數）
const SIZES_ANIMA: &str = "Examples only, NOT a whitelist. Follow the requested width and height (256-2048 each, multiples of 16). Otherwise: portrait 832x1216, square 1024x1024, landscape 1216x832";

/// 這個家族的預設尺寸（模型沒寫或寫壞時用）：直圖
pub fn default_size(family: &str) -> (i64, i64) {
    if family == QWEN21 {
        (832, 1248)
    } else {
        (832, 1216)
    }
}

/// 與生成頁相同的邊長範圍及模型對齊，不再按面積縮小。
pub fn snap_size_for(family: &str, w: i64, h: i64) -> (i64, i64) {
    let step = if matches!(family, QWEN21 | MMIMG) { 32 } else { 16 };
    let edge = |v: i64| crate::graphs::snap(v.clamp(256, 2048) as f64, step, 256);
    (edge(w), edge(h))
}

pub(super) fn fixed_size(v: &Value) -> Option<(i64, i64)> {
    let (w, h) = (v["width"].as_i64()?, v["height"].as_i64()?);
    ((256..=2048).contains(&w) && (256..=2048).contains(&h)).then_some((w, h))
}

/// 優先使用這個對話鎖定的畫布。自動模式下只有明確的尺寸要求才覆蓋助手，
/// 不把原圖規格、招牌文字或多組比較數字當成輸出尺寸。
pub(crate) fn apply_canvas(action: &mut Map<String, Value>, st: &Value, family: &str, ask: &str) {
    if !action.contains_key("width") || !action.contains_key("height") {
        return;
    }
    static SIZE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|尺寸|解析度|分辨率|輸出|输出|畫布|画布|改成|畫成|画成|用|size|resolution)\s*[:：=]?\s*([0-9]{3,4})\s*[x×Ｘ＊*]\s*([0-9]{3,4})(?:$|[^0-9])").unwrap()
    });
    let requested = fixed_size(&st["canvas"]).or_else(|| {
        let mut matches = SIZE.captures_iter(ask);
        let cap = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        let (w, h) = (cap[1].parse::<i64>().ok()?, cap[2].parse::<i64>().ok()?);
        ((256..=2048).contains(&w) && (256..=2048).contains(&h)).then_some((w, h))
    });
    if let Some((w, h)) = requested {
        let (w, h) = snap_size_for(family, w, h);
        action.insert("width".into(), json!(w));
        action.insert("height".into(), json!(h));
        action.insert("fixed_canvas".into(), json!(true));
    }
}

mod loras;
pub use loras::{LoraInfo, find_lora, images_text, loras_text, parse_prompt_action, prompt_system, request_user_images, system_prompt, user_images, with_images};
pub(crate) use loras::{parse_prompt_fields, parse_prompt_for};
mod messages;
pub use messages::{BLIND_NOTE, build_messages, build_messages_with, build_prompt_messages, calls_used, ev_kind, fix_by_pose, last_generate, latest_result, polish, pose_fix, request_images, request_text, rounds_left, rounds_used, tag_part};
pub(crate) use messages::guide_messages;
use messages::short;
mod actions;
pub use actions::{Check, add_triggers, finalize_prompt, has_cjk_outside_quotes, parse_action};
pub(crate) use actions::{act_json, parse_action_for};
mod store;
pub use store::{SYSTEM_LORA_META, SYSTEM_LORA_PROBE, SYSTEM_LORA_PROBE_PROMPT, Store, THINK_LEVELS, blank_session, clean_settings, clues_enough, header_clues, header_meta, lora_clues_text, parse_lora_desc, parse_probe_prompt, probe_prompt, think_budget, think_level, think_max_tokens};

#[cfg(test)]
mod tests;
