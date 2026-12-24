//! 描述可用功能與輸入格式。工具名稱、參數和中文名稱直接取自同一份登錄表。
use super::{LoraInfo, MAX_LORAS};
use crate::agent_tools::{MAX_CALLS, TOOLS};

const REPLY: &str = r#"回覆 {"action":"reply","message":"給使用者的話"}"#;

pub(crate) fn prompt(target: &str, tags_only: bool) -> String {
    let mut s = format!(
        "繪匣｜只寫詞，目標為{}。可交提示詞卡或回覆。每次回傳一個 JSON 物件。\n\
         提示詞卡 {{\"action\":\"prompt\",\"prompt\":\"提示詞\"}}，選填 negative、width、height、note。圖片有指定尺寸就照指定。\n{REPLY}",
        super::guide_zh(target)
    );
    if tags_only {
        s.push_str("\n附圖以辨識標籤提供。");
    }
    s
}

pub(crate) fn tools(model: &str, family: &str, refs: &str, blind: bool) -> String {
    let mut s = format!(
        "繪匣｜目前繪圖模型 {}（{family}）。每次回傳一個 JSON 物件。\n\
         畫圖 {{\"action\":\"generate\",\"prompt\":\"提示詞\"}}，選填 width、height，有指定尺寸就照指定，長寬各 256～2048。\n\
         工具 {{\"action\":\"call\",\"tool\":\"名稱\",\"args\":{{}}}}，每次委託最多 {MAX_CALLS} 次。id 是圖庫編號，ref 是使用者附圖編號。\n\
         {REPLY}\n交圖 {{\"action\":\"finish\",\"best\":[123],\"message\":\"說明\"}}，可選 1 到 3 張。\n可用工具與參數範例",
        if model.is_empty() { family } else { model }
    );
    for t in TOOLS {
        s.push_str(&format!("\n{} {} {}", t.name, t.zh, t.args));
    }
    match refs {
        "one" => s.push_str("\n畫圖可用一張附圖，refs:[1]，denoise 0.2–0.95。"),
        "multi" => s.push_str("\n畫圖可用 refs:[1,2]。多圖用 <image1>、<image2> 依序對應。"),
        _ => {}
    }
    if blind {
        s.push_str("\n此連線無法看圖，若有辨識標籤可供參考。");
    }
    s
}

pub(crate) fn loras(system: &mut String, list: &[LoraInfo], fixed: &[LoraInfo], allow: bool) {
    if !fixed.is_empty() {
        let fixed = fixed.iter().map(|l| l.name.as_str()).collect::<Vec<_>>();
        system.push_str(&format!("\n已套用的 LoRA 為 {}", fixed.join("、")));
    }
    if !allow || fixed.len() >= MAX_LORAS {
        return;
    }
    let mut names = list
        .iter()
        .filter(|l| l.agent_may_pick() && !fixed.iter().any(|f| f.name == l.name))
        .take(60)
        .map(|l| l.name.as_str())
        .peekable();
    if names.peek().is_some() {
        system.push_str(&format!(
            "\n畫圖可加 loras:[{{\"name\":\"檔名\",\"strength\":0.8}}]，還可選 {} 個。可用檔名 {}",
            MAX_LORAS - fixed.len(),
            names.collect::<Vec<_>>().join("、")
        ));
    }
}
