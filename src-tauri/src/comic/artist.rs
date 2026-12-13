//! 漫畫畫家只交畫面。模型語法、標籤與送件參數留在繪匣。
use super::{char_names, char_sentence, chars, field, panel_who, sentence};
use crate::{
    agent,
    families::{ANIMA, MOSS},
    tags::TagIndex,
};
use serde::Serialize;
use serde_json::{json, Value};

const ARTIST: &str = "Create one comic page from the brief. Choose the panel count, layout, shots and pacing. Give each panel one readable moment. Keep appearances and locations consistent. Reveal a twist only once, at the intended beat. Respect the supplied art direction. Quote all dialogue, visible wording and non-English names. Preserve requested wording verbatim. Write the visual description in English. Return just one JSON object, no tools or settings.";
const ANIMA_PAGE: &str = r#"{"hard_tags":[],"soft_phrases":[],"prompt":"..."}
List short English terms for important visible subjects or objects in hard_tags. Put optional visual accents in soft_phrases. Use plain words without weights or artist names. In prompt, describe the page layout, action and spatial relationships panel by panel in sentences. Tell the story visually. Leave lettering out unless explicitly requested."#;
const MOSS_PAGE: &str = r#"{"prompt":"..."}
Describe the page in flowing prose, including composition, light, continuity and the action in each panel. Quote each spoken line and place it near its speaker in the requested language (default Traditional Chinese). Keep any reveal visual. No tag list."#;

pub(crate) fn messages(family: &str, brief: &str) -> Value {
    let format = if family == ANIMA {
        ANIMA_PAGE
    } else {
        MOSS_PAGE
    };
    json!([{"role":"system","content":format!("{ARTIST}\n{format}")},
           {"role":"user","content":brief}])
}

/// 精簡指引保留模型與作品提供的文字，輸出只收繪圖描述。
pub(crate) fn guide_messages(family: &str, brief: &str) -> Value {
    let model = if family == ANIMA { "Anima" } else { "MOSS-Image" };
    let system = format!(r#"繪匣會用 {model} 畫一頁漫畫。可用劇本、頁面方向和作者提供的設定。回傳一個 JSON 物件 {{"prompt":"整頁的繪圖提示詞"}}。"#);
    json!([{"role":"system","content":system},{"role":"user","content":brief}])
}

/// AI 可以交字串陣列或逗號分隔文字。存檔與手動編輯共用後者。
pub(super) fn terms(value: &Value) -> String {
    match value {
        Value::String(s) => s.trim().to_owned(),
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    }
}

const SEPARATORS: &[char] = &[',', '，', '、', ';', '；'];

// 畫家建議的是畫面內容。明確指定畫師和權重留給使用者，與手動編輯分開處理。
pub(super) fn suggested(value: &Value) -> String {
    let words = terms(value);
    crate::pe::comma_parts(&words, SEPARATORS)
        .into_iter()
        .filter_map(|t| {
            let mut t = t.trim();
            while let Some(inner) = t.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
                t = inner
                    .rsplit_once(':')
                    .filter(|(_, w)| w.trim().parse::<f32>().is_ok())
                    .map_or(inner, |(k, _)| k)
                    .trim();
            }
            if t.is_empty() || t.contains('@') || agent::has_cjk_outside_quotes(t) {
                None
            } else {
                Some(t)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// 舊作品和手動改過的詞不視為 AI 建議。原文留在作品內供使用者比對。
pub(crate) fn automatic(card: &Value, key: &str) -> bool {
    card["word_source"]
        .get(key)
        .is_some_and(|old| old == &card[key])
}

fn trigger_once(trigger: &str, prose: &str) -> String {
    let t = trigger.trim().trim_end_matches([',', '.']).trim();
    if t.is_empty() {
        return String::new();
    }
    let text = prose.to_lowercase();
    let key = t.to_lowercase();
    if text.match_indices(&key).any(|(i, _)| {
        let part = |c: char| c.is_alphanumeric() || c == '_';
        !text[..i].ends_with(part) && !text[i + key.len()..].starts_with(part)
    }) {
        String::new()
    } else {
        t.to_owned()
    }
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct Drawing {
    pub prompt: String,
    pub confirmed: Vec<String>,
    pub phrases: Vec<String>,
    pub replacements: Vec<String>,
    pub description: String,
}

// 手動輸入的 (tag:1.2) 只校正詞名，不動數值。一般括號是名稱的一部分。
fn verified(index: &TagIndex, raw: &str) -> Option<String> {
    let weighted = raw.strip_prefix('(').and_then(|s| s.strip_suffix(')'));
    let (name, weight) = if let Some(inner) = weighted {
        let (name, weight) = inner.rsplit_once(':')?;
        let weight = weight.trim();
        if !weight.parse::<f32>().ok()?.is_finite() {
            return None;
        }
        (name.trim(), Some(weight))
    } else {
        (raw, None)
    };
    let plain = name
        .strip_prefix('@')
        .unwrap_or(name)
        .replace(r"\(", "(")
        .replace(r"\)", ")");
    let (tag, category) = index.exact_tag(&plain)?;
    // 畫師要明確寫 @，不把同名的一般詞變成畫師。
    let artist = name.starts_with('@');
    if artist != (category == 1) {
        return None;
    }
    let face =
        !tag.chars().any(|c| c.is_alphanumeric()) || (tag.len() == 3 && tag.as_bytes()[1] == b'_');
    let mut text = if face {
        tag.to_owned()
    } else {
        tag.replace('_', " ")
    }
    .replace('(', r"\(")
    .replace(')', r"\)");
    if artist {
        text.insert(0, '@');
    }
    Some(if let Some(w) = weight {
        format!("({text}:{w})")
    } else {
        text
    })
}

impl Drawing {
    fn anima(row: &Value, index: Option<&TagIndex>) -> Self {
        let mut parts = Self::default();
        for (key, verify) in [("hard_tags", true), ("soft_phrases", false)] {
            if automatic(row, key) && row["word_source"]["what"] != row["what"] {
                continue;
            }
            let input = terms(&row[key]);
            for term in crate::pe::comma_parts(&input, SEPARATORS)
                .into_iter()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let hit = if verify {
                    index.and_then(|ix| verified(ix, term))
                } else {
                    None
                };
                let item = hit.as_deref().unwrap_or(term);
                if parts
                    .confirmed
                    .iter()
                    .chain(&parts.phrases)
                    .any(|x| x.eq_ignore_ascii_case(item))
                {
                    continue;
                }
                match hit {
                    Some(s) => {
                        if !term.replace('_', " ").eq_ignore_ascii_case(&s) && term != s {
                            parts.replacements.push(format!("{term} → {s}"));
                        }
                        parts.confirmed.push(s)
                    }
                    None => parts.phrases.push(term.to_owned()),
                }
            }
        }
        parts
    }

    fn compose(mut self, trigger: &str, base: &str, prose: String) -> Self {
        self.description = prose;
        let style = trigger_once(trigger, &self.description);
        let mut words = vec![style.as_str(), base];
        words.extend(
            self.confirmed
                .iter()
                .chain(&self.phrases)
                .map(String::as_str),
        );
        words.push(&self.description);
        words.retain(|w| !w.is_empty());
        self.prompt = words.join(", ");
        self
    }

    fn prose(text: String) -> Self {
        Self {
            prompt: text,
            ..Self::default()
        }
    }
}

#[derive(Debug)]
pub(crate) enum TrialIssue {
    Retry(String),
    Stop(String),
}

/// 只接收畫面文字，繪製參數由作品決定。
pub(crate) fn trial(
    raw: &str,
    family: &str,
    brief: &str,
    trigger: &str,
    index: Option<&TagIndex>,
) -> Result<Drawing, TrialIssue> {
    trial_for(raw, family, brief, trigger, index, false)
}

pub(crate) fn trial_for(
    raw: &str, family: &str, brief: &str, trigger: &str, index: Option<&TagIndex>, guide: bool,
) -> Result<Drawing, TrialIssue> {
    use TrialIssue::{Retry, Stop};
    let invalid = || Retry("請用一個 JSON 物件回傳完整的 prompt 字串。".to_owned());
    let fields = agent::act_json(raw).ok_or_else(invalid)?;
    if fields.contains_key("tool") {
        return Err(Stop("畫家回傳工具要求，沒有送出繪製。".into()));
    }
    if fields.get("action").is_some_and(|a| a == "reply") {
        let msg = ["message", "say", "note"]
            .iter()
            .find_map(|k| fields.get(*k)?.as_str().filter(|s| !s.trim().is_empty()))
            .unwrap_or("請補充這一頁的劇情。");
        return Err(Stop(format!(
            "畫家回覆｜{}",
            msg.chars().take(500).collect::<String>()
        )));
    }
    if fields.get("action").is_some_and(|a| a != "prompt") {
        return Err(invalid());
    }
    let prompt = fields
        .get("prompt")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    if guide {
        let text = prompt.trim();
        if text.is_empty() { return Err(invalid()); }
        if !matches!(family, ANIMA | MOSS) { return Err(Stop("試畫只支援 Anima 與 MOSS-Image".into())); }
        let key = trigger_once(trigger, text);
        let separator = if family == ANIMA { ", " } else { ". " };
        return Ok(Drawing::prose(if key.is_empty() { text.to_owned() } else { format!("{key}{separator}{text}") }));
    }
    if prompt.trim().chars().count() < 15 {
        return Err(Retry("畫面敘述太短，請補足場景與動作。".into()));
    }
    if agent::has_cjk_outside_quotes(prompt) {
        return Err(Retry(
            "畫面請用英文，中文名字、台詞和畫面文字請放在引號內。".into(),
        ));
    }
    let action = agent::parse_prompt_fields(&fields, family, agent::family_guide(family))
        .map_err(|_| Retry("回覆混入寫作指令，請只描述實際畫面。".into()))?;
    let prose = action["prompt"]
        .as_str()
        .ok_or_else(invalid)?
        .trim()
        .to_owned();
    let missing = crate::pe::missing_visible_text(&prose, brief);
    if !missing.is_empty() {
        return Err(Retry(format!(
            "請逐字補上指定文字「{}」。",
            missing.join("」、「")
        )));
    }
    match family {
        ANIMA => {
            let mut row = Value::Object(fields);
            let structured = row.get("hard_tags").is_some() || row.get("soft_phrases").is_some();
            for key in ["hard_tags", "soft_phrases"] {
                row[key] = json!(suggested(&row[key]));
            }
            // 舊式回覆已包含完整提示詞。
            let base = if structured {
                "masterpiece, best quality, comic"
            } else {
                ""
            };
            Ok(Drawing::anima(&row, index).compose(trigger, base, prose))
        }
        MOSS => {
            let key = trigger_once(trigger, &prose);
            Ok(Drawing::prose(if key.is_empty() {
                prose
            } else {
                format!("{key}. {prose}")
            }))
        }
        _ => Err(Stop("試畫只支援 Anima 與 MOSS-Image".to_owned())),
    }
}

/// 同一個組裝器供預覽和實際送件。逐格時不把台詞、狀聲詞或別格的角色交給出圖模型。
pub(crate) fn panel(
    p: &Value,
    card: &Value,
    family: &str,
    index: Option<&TagIndex>,
) -> Result<Drawing, String> {
    if !matches!(family, ANIMA | MOSS) {
        return super::single_prompt(p, card).map(Drawing::prose);
    }
    let what = field(card, "what");
    if what.is_empty() {
        return Err("請先寫這一格的畫面".into());
    }
    let trigger = field(p, "trigger");
    let mut lines = Vec::new();
    if family == MOSS && !trigger.is_empty() {
        lines.push(sentence(&trigger));
    }
    let shot = field(card, "shot");
    let frame = if shot.is_empty() {
        "a single shot"
    } else {
        &shot
    };
    lines.push(format!("A single unlettered illustration, {frame}."));
    lines.push(sentence(&what));
    let names = panel_who(card, &char_names(p));
    lines.extend(
        chars(p)
            .iter()
            .filter(|c| names.contains(&field(c, "name")))
            .map(char_sentence),
    );
    for key in ["cast", "light", "mood"] {
        let s = field(p, key);
        if !s.is_empty() {
            lines.push(sentence(&s));
        }
    }
    if !field(card, "line").is_empty() {
        let place = super::bubble(&field(card, "bubble")).0;
        lines.push(format!("Keep a clear patch of background at the {place}."));
    }
    let prose = lines.join(" ");
    Ok(if family == ANIMA {
        Drawing::anima(card, index).compose(&trigger, "masterpiece, best quality", prose)
    } else {
        Drawing::prose(prose)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comic::{blank, parse_script, script_messages};

    fn index() -> TagIndex {
        TagIndex::from_csv(&b"jet_ski,0,23,jetski\nsee-through_raincoat,0,10,transparent_raincoat\nport,0,2,\nink_pen,1,3,\ncoat_(style),0,1,\n"[..])
    }

    #[test]
    fn messages_only_include_the_current_brief_and_this_family() {
        for fam in [ANIMA, MOSS] {
            let m = messages(fam, "港口。");
            let sys = m[0]["content"].as_str().unwrap();
            assert_eq!(m.as_array().unwrap().len(), 2);
            assert_eq!(m[1]["content"], "港口。");
            assert_eq!(sys.contains("hard_tags"), fam == ANIMA);
            assert!(sys.len() < 1100 && !sys.contains("gallery") && !sys.contains("silver hair"));
            let (board, _) = script_messages(&blank("test"), "海港", fam);
            assert_eq!(board.contains("hard_tags"), fam == ANIMA);
            assert!(!board.contains("all panels at once"));
        }
    }

    #[test]
    fn canonical_tags_then_free_phrases_then_story() {
        let raw = json!({"hard_tags":["Jet Ski", "jetski", "(transparent_raincoat:1.25)", "port view", "coat_(style)"],
            "soft_phrases":["low fog", "low fog", "JET SKI"], "prompt":"A rider looks down at a distant port.",
            "model":"other","steps":99,"negative":"waste","seed":5});
        let ix = index();
        let mut row = raw.clone();
        row["hard_tags"][2] = json!("see-through_raincoat");
        let a = trial(&row.to_string(), ANIMA, "港口", "styleKey", Some(&ix)).unwrap();
        assert_eq!(
            a.confirmed,
            ["jet ski", "see-through raincoat", r"coat \(style\)"]
        );
        assert_eq!(a.phrases, ["port view", "low fog"]);
        assert_eq!(
            a.prompt,
            r"styleKey, masterpiece, best quality, comic, jet ski, see-through raincoat, coat \(style\), port view, low fog, A rider looks down at a distant port."
        );
        assert!(!a.prompt.contains("other"));
        let m = trial(&raw.to_string(), MOSS, "港口", "", Some(&ix)).unwrap();
        assert_eq!(m.prompt, raw["prompt"]);
        let cold = trial(&raw.to_string(), ANIMA, "港口", "", None).unwrap();
        assert!(cold.confirmed.is_empty() && cold.phrases.iter().any(|s| s == "jetski"));
    }

    #[test]
    fn guide_uses_the_selected_model_and_preserves_the_prompt() {
        for family in [ANIMA, MOSS] {
            let msgs = guide_messages(family, "夜雨");
            assert_eq!(msgs[1]["content"], "夜雨");
            assert!(msgs[0]["content"].as_str().unwrap().chars().count() < 100);
            let prompt = "雨巷，score_9";
            let raw = json!({"prompt":prompt,"hard_tags":["surprise"],"model":"wrong","steps":900});
            assert_eq!(trial_for(&raw.to_string(), family, "夜雨", "", None, true).unwrap().prompt, prompt);
            for bad in [json!({"prompt":""}),json!({"tool":"models","prompt":prompt}),json!({"action":"call","prompt":prompt})] {
                assert!(trial_for(&bad.to_string(), family, "夜雨", "", None, true).is_err());
            }
        }
    }

    #[test]
    fn trial_quotes_and_style_are_checked_without_overriding_user_settings() {
        let ix = index();
        let raw = json!({"prompt":"The first panel shows 「阿青」 on a pier saying 「走吧」.",
            "hard_tags":["(jetski:1.8)","@ink_pen","(port: 2)"],"soft_phrases":["海面","ocean breeze"]});
        let a = trial(&raw.to_string(), ANIMA, "港口", "", Some(&ix)).unwrap();
        assert_eq!(a.confirmed, ["jet ski", "port"]);
        assert_eq!(a.phrases, ["ocean breeze"]);
        assert_eq!(a.replacements, ["jetski → jet ski"]);
        let m = trial(&raw.to_string(), MOSS, "港口", "rainArt,", None).unwrap();
        assert!(m.prompt.starts_with("rainArt. The first panel"));
        let b = json!({"prompt":"rainArt, a quiet port in the early morning."});
        for fam in [MOSS, ANIMA] {
            let p = trial(&b.to_string(), fam, "", "rainArt", None)
                .unwrap()
                .prompt;
            assert_eq!(p.matches("rainArt").count(), 1);
            assert!(
                matches!(trial(r#"{"action":"reply","message":"第幾頁？"}"#,fam,"","",None),Err(TrialIssue::Stop(msg)) if msg.contains("第幾頁"))
            );
            assert!(
                matches!(trial(r#"{"prompt":"A pier at dawn. 阿青 is leaving."}"#,fam,"","",None),Err(TrialIssue::Retry(msg)) if msg.contains("引號"))
            );
        }
    }

    #[test]
    fn manual_words_keep_weights_emoticons_and_unknowns() {
        let ix = TagIndex::from_csv(&b"jet_ski,0,10,jetski\no_o,0,2,\n>_<,0,2,\n^_^,0,2,\n"[..]);
        let row = json!({"hard_tags":"(jetski: 1.20)，o_o；>_<、^_^，rider, (transparent_raincoat:1.25)"});
        let d = Drawing::anima(&row, Some(&ix));
        assert_eq!(d.confirmed, ["(jet ski:1.20)", "o_o", ">_<", "^_^"]);
        assert_eq!(d.phrases, ["rider", "(transparent_raincoat:1.25)"]);
    }

    #[test]
    fn changed_scene_skips_only_untouched_ai_suggestions() {
        let raw = json!({"panels":[{"what":"a port","hard_tags":["port"],"soft_phrases":["morning sun"]}]});
        let mut c = parse_script(&raw.to_string(), 1).unwrap().remove(0);
        let p = blank("test");
        c["what"] = json!("a forest");
        c["soft_phrases"] = json!("tree shadows");
        let d = panel(&p, &c, ANIMA, Some(&index())).unwrap();
        assert!(!d.prompt.contains("port"));
        assert!(d.prompt.contains("tree shadows"));
        c["what"] = json!("a port");
        assert_eq!(
            panel(&p, &c, ANIMA, Some(&index())).unwrap().confirmed,
            ["port"]
        );
    }

    #[test]
    fn no_guessed_artist_or_prefix_and_no_corruption_of_weights() {
        let ix = index();
        assert_eq!(verified(&ix, "@ink_pen").as_deref(), Some("@ink pen"));
        for term in ["ink_pen", "@port", "jet", "(jet_ski:NaN)", "port view"] {
            assert!(verified(&ix, term).is_none());
        }
        let x = Drawing::anima(
            &json!({"hard_tags":"(jet_ski, port:1.1), port, jetski"}),
            Some(&ix),
        );
        assert_eq!(x.confirmed, ["port", "jet ski"]);
        assert_eq!(x.phrases, ["(jet_ski, port:1.1)"]);
    }

    #[test]
    fn board_roundtrip_and_switch_family_keep_dialogue_out() {
        let ix = index();
        let raw = json!({"panels":[{"what":"a boat crossing the bay","shot":"an over-the-shoulder shot",
            "line":"等一下","sfx":"嘩啦","bubble":"top right","hard_tags":["jetski","port"],"soft_phrases":"low fog"}]});
        let card = &parse_script(&raw.to_string(), 1).unwrap()[0];
        assert_eq!(card["shot"], "an over-the-shoulder shot");
        assert_eq!(card["hard_tags"], "jetski, port");
        for fam in [ANIMA, MOSS] {
            let drawing = panel(&blank("test"), card, fam, Some(&ix)).unwrap();
            let text = drawing.prompt;
            assert!(text.contains("a boat crossing") && text.contains("top right"));
            assert!(!text.contains("等一下") && !text.contains("嘩啦"));
            assert_eq!(text.contains("jet ski, port, low fog"), fam == ANIMA);
        }
    }
}
