//! 讀回模型動作、解析驗證與防呆檢查。

use super::*;

// ================================================================ 讀回模型的動作並檢查
/// 檢查時要知道的事
pub struct Check<'a> {
    pub family: &'a str,
    pub rounds_left: i64,
    /// 上一輪的 generate（比對提示詞有沒有改）
    pub last: Option<&'a Value>,
    /// 這次有沒有給它看圖（有就一定要逐項打勾）
    pub saw_images: bool,
    /// 這個請求畫過的圖（交卷只能挑這些）
    pub images: &'a [i64],
    pub catalog: &'a [LoraInfo],
    pub fixed: &'a [LoraInfo],
    pub allow_loras: bool,
    /// 已經提醒過「打了 no 還有輪數卻交卷」：第二次就放行
    pub nudged: bool,
    /// 使用者附過的圖的編號（refs 只能挑這些）
    pub user_images: &'a [i64],
    /// 這個請求附的圖（附了卻沒用 refs：提醒一次）
    pub request_user_images: &'a [i64],
    /// 能不能把使用者的圖餵給生圖模型：multi／one／""（見 images_text）
    pub refs_mode: &'a str,
    /// 這個請求使用者說的話（判斷「要新角度」之類）
    pub ask: &'a str,
    /// 這個請求還能叫幾次工具（agent_tools::MAX_CALLS）
    pub calls_left: i64,
}

static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""[^"]*"|“[^”]*”|「[^」]*」|『[^』]*』"#).unwrap());
static CJK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}]").unwrap());
static IMAGE_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(?:image|Picture )(\d+)>").unwrap());
// 9B 會把 JSON 欄位寫進提示詞裡（"…, refs:[1], denoise:0.75, 832x1216"）
static FIELD_IN_PROMPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)"?\b(refs?|denoise)"?\s*[:=]\s*(\[[^\]]*\]|[0-9]+(?:\.[0-9]+)?)"#).unwrap());
// 單獨一項的尺寸：832x1216、1216、832（三位數 200 以上才算，年齡的 20 不動），還有抄進來的 loras:[]
static SIZE_ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:\d{3,4}\s*[x×]\s*\d{3,4}|[2-9]\d{2}|\d{4}|loras?\s*[:=].*)$").unwrap());
// 要角色的新角度：三視圖、轉身、背面、側面、多視角…
static NEW_VIEW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)三視圖|三视图|四視圖|四视图|多視角|多视角|轉身|转身|背面|背影|側面|侧面|設定圖|设定图|turn-?around|back view|side view|character sheet|other angles?").unwrap());
// 要換姿勢、手臂、手勢（圖生圖做不到：低重繪留著舊姿勢，高重繪變成另一個人）
static POSE_CHANGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)姿勢|姿势|姿態|姿态|動作|动作|手臂|胳膊|手勢|手势|舉起|举起|抬起|抬手|舉手|举手|叉腰|插腰|\bpose\b|\barms?\b|\braise").unwrap());
// 說自己「不用 refs」：英文 no／without，中文「不帶 refs」（2026-10-29 實測 Fable 寫「用文字重繪，不帶 refs」被當成說要用、連擋三次）
static NO_REFS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:\bno|without|not use|don't use|不帶|不带|不用|沒有|没有|不使用|不加|無|无)\s*(?:the\s*)?refs").unwrap());
/// 要換姿勢時圖生圖最多准到多少重繪（再高就是畫成另一個人，改叫 edit）
pub(super) const POSE_REDRAW_MAX: f64 = 0.5;
// 「姿勢不變」那種反過來的說法
static KEEP_POSE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:姿勢|姿势|動作|动作|pose)\s*(?:不變|不变|不要變|不要变|保持|一樣|一样)|(?:同樣|同样|一樣的|一样的|保持)\s*(?:的)?\s*(?:姿勢|姿势|動作|动作)|same pose|keep (?:the )?pose").unwrap());
static NO_ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[:：]\s*(?:no\b|not\b|missing|wrong|✗|❌|否|沒有|不對)").unwrap());

/// 引號外面有中日韓文字（要畫進圖裡的字可以放引號裡）
pub fn has_cjk_outside_quotes(s: &str) -> bool {
    CJK.is_match(&QUOTED.replace_all(s, ""))
}

pub(super) fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// check 的一項：字串照用；9B 有時寫成 {"element":"…","check":"no - …"}（或把這個物件包成字串），攤平成「element: no - …」
pub(super) fn check_item(v: &Value) -> String {
    let obj = match v {
        Value::Object(o) => Some(o.clone()),
        Value::String(s) if s.trim_start().starts_with('{') => serde_json::from_str::<Map<String, Value>>(s.trim()).ok(),
        _ => None,
    };
    let Some(o) = obj else { return tx(v) };
    let word = |v: &Value| match v {
        Value::Bool(b) => (if *b { "yes" } else { "no" }).to_string(),
        v => tx(v).trim().to_string(),
    };
    let pick = |keys: &[&str]| keys.iter().find_map(|k| o.get(*k)).map(word);
    match (pick(&["element", "item", "name", "requirement"]), pick(&["check", "status", "result", "ok", "answer", "done"])) {
        (Some(l), Some(r)) => format!("{l}: {r}"),
        _ => o.values().map(word).collect::<Vec<_>>().join(": "),
    }
}

pub(super) fn str_list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a.iter().map(check_item).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => s.lines().map(|l| l.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        _ => vec![],
    }
}

/// refs 的一項：數字、"1"、"User image 1"、"<image1>"、{"n":1} 都算
pub(super) fn ref_num(v: &Value) -> Option<i64> {
    match v {
        Value::String(s) => int_of(v).or_else(|| {
            let d: String = s.chars().rev().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
            d.chars().rev().collect::<String>().parse().ok()
        }),
        Value::Object(o) => ["n", "image", "id", "index", "number"].iter().find_map(|k| o.get(*k).and_then(ref_num)),
        _ => int_of(v),
    }
}

pub(super) fn int_of(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().trim_start_matches('#').parse().ok(),
        _ => None,
    }
}

/// 9B 常把 check 寫成不合法的 JSON：["hair":null, …] 或 [{"element":"hair": "yes"}, …]。
/// 找出 "check":[…] 那段，每一項取出字串（去掉 element／value 這類鍵名）接成「hair: yes」，換成合法陣列再讀一次
pub(super) fn repair_check(raw: &str) -> Option<Map<String, Value>> {
    let key = raw.find("\"check\"")?;
    let open = key + raw[key..].find('[')?;
    let b = raw.as_bytes();
    let (mut depth, mut in_str, mut esc, mut close) = (0i32, false, false, None);
    let mut cuts = vec![open + 1];
    for (i, &ch) in b.iter().enumerate().skip(open) {
        if in_str {
            match ch {
                _ if esc => esc = false,
                b'\\' => esc = true,
                b'"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match ch {
            b'"' => in_str = true,
            b'[' | b'{' => depth += 1,
            b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            b',' if depth == 1 => cuts.push(i + 1),
            _ => {}
        }
    }
    let close = close?;
    cuts.push(close + 1);
    static LIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""((?:[^"\\]|\\.)*)"|\btrue\b|\bfalse\b"#).unwrap());
    const KEYS: &[&str] = &["element", "item", "name", "requirement", "check", "status", "result", "ok", "answer", "done", "value", "note", "why"];
    let items: Vec<String> = cuts
        .windows(2)
        .map(|w| {
            let part = &raw[w[0]..w[1] - 1];
            LIT.captures_iter(part)
                .map(|c| match c.get(1) {
                    Some(m) => serde_json::from_str::<String>(&format!("\"{}\"", m.as_str())).unwrap_or_else(|_| m.as_str().to_string()),
                    None => (if &c[0] == "true" { "yes" } else { "no" }).to_string(),
                })
                .filter(|t| !KEYS.contains(&t.trim().to_lowercase().as_str()))
                .collect::<Vec<_>>()
                .join(": ")
        })
        .filter(|t| !t.trim().is_empty())
        .collect();
    let fixed = format!("{}{}{}", &raw[..open], json!(items), &raw[close + 1..]);
    act_json(&fixed)
}

/// 35B 會把 prompt 的 tag 寫完先關掉字串，英文句子另外當成沒有鍵名的字串放在後面：
/// "prompt": "masterpiece, …, from side", "She lies on her back…", "width": 832（2026-10-28 擂台交配按壓連 4 次這樣，內容是對的）。
/// 把這種落單的字串接回 prompt
pub(super) fn repair_prompt_tail(raw: &str) -> Option<Map<String, Value>> {
    static TAIL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"("prompt"\s*:\s*"(?:[^"\\]|\\.)*)"\s*,\s*"((?:[^"\\]|\\.)*)"\s*([,}])"#).unwrap()
    });
    let mut fixed = raw.to_string();
    while let Some(c) = TAIL.captures(&fixed) {
        let joined = format!("{}, {}\"{}", &c[1], &c[2], &c[3]);
        fixed.replace_range(c.get(0)?.range(), &joined);
    }
    (fixed != raw).then(|| act_json(&fixed)).flatten()
}

/// 9B 會把 refs／denoise 寫進提示詞字串裡、而且沒把字串收好（"prompt":"…, refs:[1],"width":832）：整個 JSON 壞掉。
/// 把那一段拆回成欄位（2026-10-29 真模型實測 heretic-v2 連三次都這樣）
pub(super) fn repair_field_leak(raw: &str) -> Option<Map<String, Value>> {
    static LEAK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"("prompt"\s*:\s*"(?:[^"\\]|\\.)*?)\s*,?\s*\b(refs?|denoise)\s*[:=]\s*(\[[^\]]*\]|[0-9]+(?:\.[0-9]+)?)\s*,\s*""#).unwrap()
    });
    let fixed = LEAK.replace(raw, r#"${1}","${2}":${3},""#).to_string();
    (fixed != raw).then(|| act_json(&fixed)).flatten()
}

/// 模型輸出 → 正規化的動作；不合格回傳要退回給它的英文說明
/// 助手回覆的 JSON 會有的鍵：前面有破限預設的雜訊時，從左到右找第一個有這些鍵的物件（外層壞掉就交給下面的修補）
pub(super) const ACT_KEYS: &[&str] = &["action", "prompt", "tool", "best", "message", "reply", "say", "note"];
pub(crate) fn act_json(raw: &str) -> Option<Map<String, Value>> {
    json_with(raw, ACT_KEYS)
}

pub fn parse_action(raw: &str, c: &Check) -> Result<Map<String, Value>, String> {
    parse_action_for(raw, c, false)
}

pub(crate) fn parse_action_for(raw: &str, c: &Check, brief: bool) -> Result<Map<String, Value>, String> {
    let Some(m) = act_json(raw).or_else(|| repair_check(raw)).or_else(|| repair_prompt_tail(raw)).or_else(|| repair_field_leak(raw)) else {
        return Err("Your reply was not a JSON object. Reply with exactly ONE JSON object, nothing else.".into());
    };
    let mut action = tx(m.get("action").unwrap_or(&Value::Null)).trim().to_lowercase();
    // 9B 會把工具名直接寫在 action（{"action":"upscale","id":5}），或只寫 tool
    if crate::agent_tools::find(&action).is_some() || (action.is_empty() && m.contains_key("tool")) {
        return parse_call(&m, if action.is_empty() { None } else { Some(action.as_str()) }, c);
    }
    if action.is_empty() {
        action = if m.contains_key("prompt") {
            "generate"
        } else if m.contains_key("best") {
            "finish"
        } else {
            "reply"
        }
        .into();
    }
    let check = str_list(m.get("check"));
    match action.as_str() {
        "generate" => parse_generate(&m, check, c, brief),
        "call" | "tool" | "use" => parse_call(&m, None, c),
        "finish" => {
            let mut best: Vec<i64> = m.get("best").and_then(Value::as_array).into_iter().flatten().filter_map(int_of).collect();
            if best.is_empty() {
                if let Some(b) = m.get("best").and_then(int_of) {
                    best.push(b);
                }
            }
            best.retain(|b| c.images.contains(b));
            best.dedup();
            best.truncate(3);
            if best.is_empty() && !c.images.is_empty() {
                return Err(format!("\"best\" must list 1 to 3 ids of images you were shown in this request: {:?}.", c.images));
            }
            if !brief && c.saw_images && check.is_empty() {
                return Err("Fill \"check\" first: every element the user asked for, each as \"element: yes\" or \"element: no - what is wrong\", judged on what you actually see.".into());
            }
            let missing: Vec<&String> = check.iter().filter(|i| NO_ITEM.is_match(i)).collect();
            if !brief && !missing.is_empty() && c.rounds_left > 0 && !c.nudged {
                return Err(format!(
                    "You marked these as not done: {}. {} round(s) remain. Fix them with a generate action; only if they really cannot be fixed, finish again and say so in the message.",
                    missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("; "),
                    c.rounds_left
                ));
            }
            let msg = tx(m.get("message").unwrap_or(&Value::Null)).trim().to_string();
            Ok(Map::from_iter([
                ("action".into(), json!("finish")),
                ("check".into(), json!(check)),
                ("best".into(), json!(best)),
                ("message".into(), json!(if msg.is_empty() { "完成了。".to_string() } else { msg })),
            ]))
        }
        "reply" => {
            // 看完圖停下來問「你喜歡哪張」：退回一次，請它自己交卷或再修；真的非問不可，第二次放行
            if !brief && c.saw_images && !c.nudged {
                return Err(format!(
                    "You were shown the images of this request. Do not stop to ask the user which one they like: finish with \"check\" and \"best\", or generate to fix what is wrong ({} round(s) remain). Reply only if you really cannot go on without the user's answer.",
                    c.rounds_left
                ));
            }
            let msg = tx(m.get("message").or(m.get("say")).unwrap_or(&Value::Null)).trim().to_string();
            if msg.is_empty() {
                return Err("\"message\" is empty. Write your reply to the user in Traditional Chinese.".into());
            }
            Ok(Map::from_iter([("action".into(), json!("reply")), ("message".into(), json!(msg))]))
        }
        other => Err(format!("Unknown action \"{other}\". Use generate, call, finish or reply.")),
    }
}

/// {"action":"call","tool":…,"args":{…},"say":…}；args 寫在最外層也收（9B 常這樣）。named＝工具名寫在 action 的情況
pub(super) fn parse_call(m: &Map<String, Value>, named: Option<&str>, c: &Check) -> Result<Map<String, Value>, String> {
    if c.calls_left <= 0 {
        return Err(format!("You already used {} tool calls for this request. Finish (or reply) now.", crate::agent_tools::MAX_CALLS));
    }
    let tool = named.map(str::to_string).unwrap_or_else(|| tx(m.get("tool").or(m.get("name")).unwrap_or(&Value::Null)).trim().to_string());
    if tool.is_empty() {
        return Err("A call needs \"tool\": {\"action\":\"call\",\"tool\":\"name\",\"args\":{...}}.".into());
    }
    let args = match m.get("args").or(m.get("arguments")).or(m.get("params")) {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(json!({})),
        Some(v) => v.clone(),
        None => Value::Object(m.iter().filter(|(k, _)| !["action", "tool", "name", "say", "check"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()),
    };
    let (args, level, why) = crate::agent_tools::check_call(&tool, &args)?;
    let name = crate::agent_tools::find(&tool).map(|t| t.name).unwrap_or_default();
    // 「id」是圖庫編號、「ref」才是使用者附的圖。這個請求還沒畫過圖、id 又剛好是使用者圖片的號碼（1～4）：
    // 一定是把附圖寫成 id，照送會改到圖庫第 N 張（2026-10-29 真模型實測 9B 寫 {"id":1}）
    if let Some(n) = args.get("id").and_then(Value::as_i64).filter(|n| c.images.is_empty() && c.user_images.contains(n)) {
        return Err(format!("\"id\" is a gallery image id, not the user's picture. For user image {n} write \"ref\":{n} instead of \"id\"."));
    }
    let mut out = Map::from_iter([
        ("action".into(), json!("call")),
        ("tool".into(), json!(name)),
        ("args".into(), args),
        ("say".into(), json!(tx(m.get("say").unwrap_or(&Value::Null)).trim())),
    ]);
    if level == crate::agent_tools::Level::Confirm {
        out.insert("confirm".into(), json!(why));
    }
    Ok(out)
}

/// 提示詞裡混進的 refs／denoise 撈出來當欄位，連同單獨一項的「832x1216」從提示詞拿掉
pub(super) fn lift_fields(prompt: &str) -> (String, Map<String, Value>) {
    let mut got = Map::new();
    for cap in FIELD_IN_PROMPT.captures_iter(prompt) {
        let key = if cap[1].eq_ignore_ascii_case("denoise") { "denoise" } else { "refs" };
        let v = &cap[2];
        let val = if v.starts_with('[') {
            json!(v.trim_matches(|c| c == '[' || c == ']').split(',').filter_map(|x| x.trim().parse::<i64>().ok()).collect::<Vec<_>>())
        } else if key == "refs" {
            json!([v.parse::<i64>().unwrap_or(0)])
        } else {
            json!(v.parse::<f64>().unwrap_or(0.0))
        };
        got.entry(key).or_insert(val);
    }
    if got.is_empty() && !prompt.split(',').any(|i| SIZE_ITEM.is_match(i.trim())) {
        return (prompt.to_string(), got);
    }
    let cleaned = FIELD_IN_PROMPT.replace_all(prompt, "");
    let items: Vec<&str> = cleaned.split(',').map(str::trim).filter(|i| !i.is_empty() && !SIZE_ITEM.is_match(i)).collect();
    (items.join(", "), got)
}

pub(super) fn parse_generate(m: &Map<String, Value>, check: Vec<String>, c: &Check, brief: bool) -> Result<Map<String, Value>, String> {
    if c.rounds_left <= 0 {
        return Err("No rounds are left. Reply with the finish action now, choosing the best images you were shown.".into());
    }
    let raw_prompt = tx(m.get("prompt").unwrap_or(&Value::Null));
    let (prompt, lifted) = if brief { (raw_prompt.trim().to_string(), Map::new()) } else { lift_fields(raw_prompt.trim()) };
    let mut merged = m.clone();
    for (k, v) in lifted {
        merged.entry(k).or_insert(v);
    }
    let m = &merged;
    if brief {
        if prompt.is_empty() {
            return Err("畫圖需要 prompt。".into());
        }
    } else {
        if prompt.chars().count() < 15 {
            return Err("\"prompt\" is missing or too short. Write the complete prompt.".into());
        }
        // Qwen／MiniMax 用附圖改圖／合成：允許中文指令
        let qwen_refs = matches!(c.family, QWEN21 | MMIMG) && c.refs_mode == "multi" && ["refs", "ref", "references", "reference_images", "user_images", "images"].iter().any(|k| m.get(*k).is_some_and(|v| ref_num(v).is_some() || v.as_array().is_some_and(|a| !a.is_empty())));
        if !qwen_refs && has_cjk_outside_quotes(&prompt) {
            return Err("The prompt must be written in English: translate and expand the request into English (only text that must appear inside the picture may stay in quotes). Reply again.".into());
        }
        // 9B 偶爾把「怎麼寫提示詞」的說明整句抄進提示詞
        let low = norm(&prompt);
        if let Some(p) = GUIDE_ECHO.iter().find(|p| low.contains(*p)) {
            return Err(format!("Your prompt copied the writing instructions (\"{p}\"). Follow them instead: describe the actual picture."));
        }
    }
    if !brief && c.saw_images && check.is_empty() {
        return Err("Fill \"check\" first: every element the user asked for, each as \"element: yes\" or \"element: no - what is wrong\", judged on what you actually see. Then write the new prompt.".into());
    }
    // 還沒看過自己畫的圖就填 check（9B 會把使用者附的圖拿來打勾）：清空
    let check = if c.saw_images { check } else { vec![] };
    // 自己打勾全部 yes 還要重畫＝為了變化而重畫：退回一次請它交卷；它改口標出 no 或堅持第二次就放行
    if !brief && c.saw_images && !c.nudged && !check.iter().any(|i| NO_ITEM.is_match(i)) {
        return Err("Everything in your check is yes. Do not regenerate just for variety: finish with \"best\". If something is actually wrong, mark it \"element: no - what is wrong\" in check and generate again.".into());
    }
    let (dw, dh) = default_size(c.family);
    let w = m.get("width").and_then(int_of).unwrap_or(dw);
    let h = m.get("height").and_then(int_of).unwrap_or(dh);
    let (w, h) = snap_size_for(c.family, w, h);
    // LoRA：名字要對得到目錄；強度夾在範圍裡；跟使用者固定的加起來最多 MAX_LORAS 個
    let mut loras: Vec<Value> = vec![];
    if c.allow_loras {
        let mut unknown = vec![];
        for l in m.get("loras").and_then(Value::as_array).into_iter().flatten() {
            let (name, st) = match l {
                Value::String(s) => (s.clone(), None),
                Value::Object(o) => (tx(o.get("name").unwrap_or(&Value::Null)), o.get("strength").and_then(crate::py::float)),
                _ => continue,
            };
            if name.trim().is_empty() {
                continue;
            }
            match find_lora(c.catalog, &name) {
                Some(info) if c.fixed.iter().any(|f| f.name == info.name) => {}
                // 只接受目錄裡可供助手挑選的檔名
                Some(info) if !info.agent_may_pick() => unknown.push(name),
                Some(info) => {
                    if loras.iter().any(|x| x["name"] == json!(info.name)) {
                        continue;
                    }
                    let s = st.unwrap_or(info.strength).clamp(info.min.min(info.strength), info.max.max(info.strength));
                    loras.push(json!({"name": info.name, "strength": (s * 100.0).round() / 100.0}));
                }
                None => unknown.push(name),
            }
        }
        if !unknown.is_empty() {
            return Err(format!("Unknown LoRA name(s): {}. Use exact names from the LoRA list, or \"loras\":[].", unknown.join(", ")));
        }
        loras.truncate(MAX_LORAS.saturating_sub(c.fixed.len()));
    }
    // 使用者的圖：refs＝要餵給生圖模型的圖（使用者圖片編號）。9B 會寫成 "User image 1"、"<image1>"、{"n":1} 或換個鍵名
    let raw_refs = ["refs", "ref", "references", "reference_images", "user_images", "images"].iter().find_map(|k| m.get(*k));
    let mut refs: Vec<i64> = match raw_refs {
        Some(Value::Array(a)) => a.iter().filter_map(ref_num).collect(),
        Some(v) => ref_num(v).into_iter().collect(),
        None => vec![],
    };
    refs.dedup();
    if refs.is_empty() && raw_refs.is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)) && v.as_array().is_none_or(|a| !a.is_empty())) {
        return Err("\"refs\" must list user image numbers, like \"refs\":[1].".into());
    }
    let mut denoise = Value::Null;
    let example = |n: i64| if c.refs_mode == "one" { format!("\"refs\":[{n}],\"denoise\":0.85") } else { format!("\"refs\":[{n}]") };
    // 提示詞點名了 <image1> 卻沒有 refs：生圖模型根本拿不到那張圖（只會當成字）。
    // Qwen 多圖參考時意思很清楚（<imageK>＝這個請求附的第 K 張），直接補上；補不了才退回
    let max_tag = IMAGE_TAG.captures_iter(&prompt).filter_map(|t| t[1].parse::<usize>().ok()).max().unwrap_or(0);
    if refs.is_empty() && c.refs_mode == "multi" && max_tag >= 1 && max_tag <= c.request_user_images.len() {
        refs = c.request_user_images[..max_tag].to_vec();
    }
    if refs.is_empty() && IMAGE_TAG.is_match(&prompt) {
        return Err(if c.refs_mode.is_empty() || c.user_images.is_empty() {
            "Remove the <imageN> tags from the prompt: this image model cannot take images here, so describe what you need from them in words.".to_string()
        } else {
            format!("Your prompt names <image1>, but \"refs\" is empty, so the image model never gets that picture. Add the field, for example {}.", example(*c.request_user_images.first().or(c.user_images.last()).unwrap_or(&1)))
        });
    }
    if !brief && refs.is_empty() && c.refs_mode == "one" && !c.request_user_images.is_empty() && !c.nudged && POSE_CHANGE.is_match(c.ask) && !KEEP_POSE.is_match(c.ask) {
        return Err(format!(
            "The user attached image(s) {:?} to this request, but your JSON has no \"refs\". To change the pose, arms or hands of THEIR picture and keep everything else, \
edit it: {{\"action\":\"call\",\"tool\":\"edit\",\"args\":{{\"ref\":{},\"instruction\":\"the one change in plain words\"}}}}. If you only take ideas from it, send the same JSON again without refs.",
            c.request_user_images,
            c.request_user_images[0]
        ));
    }
    if !brief && refs.is_empty() && !c.refs_mode.is_empty() && !c.request_user_images.is_empty() && !c.nudged {
        return Err(format!(
            "The user attached image(s) {:?} to this request, but your JSON has no \"refs\". If they want that picture changed, redrawn or combined (same person, pose or layout), \
put the field in the JSON itself, for example {}. If you only take ideas from it, send the same JSON again without refs.",
            c.request_user_images,
            example(c.request_user_images[0])
        ));
    }
    // 上一輪還用著使用者的圖，這輪拿掉 refs＝改成只照文字畫一張新的（另一個人、另一種畫風），之後怎麼修都洗不回去。
    // 「附了圖沒用」的提醒只在第一輪；2026-10-29 使用者轉來回報：助手先畫一張結構差不多的 CG 人，再在它自己的圖上改姿勢
    let last_refs: Vec<i64> = c.last.and_then(|l| l["refs"].as_array()).map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
    // 新請求也算：「同一張，頭髮再短一點」不會再附圖，拿掉 refs 一樣會畫成別人（真的要新圖，照原樣再送一次就放行）
    if !brief && refs.is_empty() && !c.refs_mode.is_empty() && !last_refs.is_empty() && !c.nudged {
        return Err(format!(
            "Your previous round built on user image(s) {last_refs:?}, but this JSON has no \"refs\", so the image model would draw a new picture from text only (another face and style that later rounds cannot remove). \
Keep the user's picture as the base, for example {}. If this really should be a new picture from text, send the same JSON again.",
            example(last_refs[0])
        ));
    }
    // 嘴上說用了 refs（say／changes），JSON 卻沒有：9B 常這樣，提醒到它補上或改口
    let said = format!("{} {}", tx(m.get("say").unwrap_or(&Value::Null)), tx(m.get("changes").unwrap_or(&Value::Null))).to_lowercase();
    if !brief && refs.is_empty() && !c.refs_mode.is_empty() && !c.user_images.is_empty() && said.contains("refs") && !NO_REFS.is_match(&said) {
        return Err(format!(
            "You wrote that you use refs, but the JSON has no \"refs\" field. Add it as its own field, for example {}, or stop mentioning refs.",
            example(*c.request_user_images.first().or(c.user_images.last()).unwrap_or(&1))
        ));
    }
    if !refs.is_empty() {
        if c.refs_mode.is_empty() {
            return Err("This image model cannot take user images as input here. Remove \"refs\" and describe what you need from the images in the prompt.".into());
        }
        if let Some(bad) = refs.iter().find(|r| !c.user_images.contains(r)) {
            return Err(format!("\"refs\" has {bad}, but the user images are {:?}. Use those numbers, or leave refs out.", c.user_images));
        }
        if c.refs_mode == "one" {
            if refs.len() > 1 {
                return Err("This image model can redraw only ONE user image at a time: \"refs\":[N] with a single number.".into());
            }
            // 圖生圖只是在原圖上重畫，角度和姿勢都會留著：三視圖、背面、側面要用 character_sheet（2026-10-26 朋友回報「三視圖畫出原圖」）
            if !brief && NEW_VIEW.is_match(c.ask) {
                return Err(format!(
                    "Redrawing with refs keeps the original angle and pose, so it cannot make a turnaround or new views of the character. Use the tool instead: {{\"action\":\"call\",\"tool\":\"character_sheet\",\"args\":{{\"ref\":{},\"kind\":\"turnaround\"}}}}",
                    refs[0]
                ));
            }
            let d = m.get("denoise").and_then(crate::py::float).unwrap_or(0.7).clamp(0.2, 0.95);
            // 換姿勢、手臂：圖生圖低重繪留著舊姿勢、高重繪變成另一個人（結構差不多的別人），改用 Qwen 2.1 照指令改圖。
            // 不靠「提醒過一次」放行：那個旗標常被前一條提醒用掉（2026-10-29 真模型實測就是這樣漏的）；只修小地方（0.5 以下）照放
            if !brief && d > POSE_REDRAW_MAX && POSE_CHANGE.is_match(c.ask) && !KEEP_POSE.is_match(c.ask) {
                return Err(format!(
                    "Redrawing cannot change only the pose: low denoise keeps the old pose and high denoise turns the picture into another person. \
Edit the user's picture instead: {{\"action\":\"call\",\"tool\":\"edit\",\"args\":{{\"ref\":{},\"instruction\":\"the one change in plain words, keep the person, clothes, style and background unchanged\"}}}}. \
If the pose should stay as it is and only small details change, use a denoise of {POSE_REDRAW_MAX} or lower.",
                    refs[0]
                ));
            }
            denoise = json!((d * 100.0).round() / 100.0);
        } else {
            refs.truncate(MAX_USER_IMAGES);
            let tags: Vec<i64> = IMAGE_TAG.captures_iter(&prompt).filter_map(|c| c[1].parse().ok()).collect();
            if let Some(t) = tags.iter().find(|t| **t < 1 || **t as usize > refs.len()) {
                return Err(format!("The prompt names <image{t}>, but refs has only {} image(s). <imageK> means the K-th entry of refs.", refs.len()));
            }
            if refs.len() >= 2 && tags.is_empty() {
                return Err("With two or more refs, name each one in the prompt as <image1>, <image2>… (in the order of refs) and say what to take from it.".into());
            }
        }
    }
    // 只比這個請求裡的上一輪：新請求「再來一張」照抄上一份提示詞是對的（換種子）
    if let Some(last) = c.last.filter(|_| !brief && !c.images.is_empty()) {
        if norm(&tx(&last["prompt"])) == norm(&prompt) && last["loras"] == json!(loras) && last.get("refs").cloned().unwrap_or(json!([])) == json!(refs)
            && last.get("denoise").cloned().unwrap_or(Value::Null) == denoise
        {
            return Err("Your prompt and LoRAs are identical to the previous round, so the result would not improve. Change the words that fix the problems you found (or finish).".into());
        }
    }
    Ok(Map::from_iter([
        ("action".into(), json!("generate")),
        ("check".into(), json!(check)),
        ("prompt".into(), json!(prompt)),
        ("width".into(), json!(w)),
        ("height".into(), json!(h)),
        ("loras".into(), json!(loras)),
        ("changes".into(), json!(tx(m.get("changes").unwrap_or(&Value::Null)).trim())),
        ("say".into(), json!(tx(m.get("say").unwrap_or(&Value::Null)).trim())),
        ("refs".into(), json!(refs)),
        ("denoise".into(), denoise),
    ]))
}

/// 掛了 LoRA 卻沒寫觸發詞：補在提示詞最前面（Anima 補在品質／評級 tag 後面）。回傳 (新提示詞, 補了哪些)
pub fn add_triggers(prompt: &str, loras: &[&LoraInfo], family: &str) -> (String, Vec<String>) {
    let add = prompt::missing(prompt, loras);
    if add.is_empty() {
        return (prompt.to_string(), add);
    }
    let joined = add.join(", ");
    if family == ANIMA {
        // 品質 tag 後面的評級（masterpiece, best quality[, score_7], <rating>）之後
        let parts: Vec<&str> = prompt.split(',').collect();
        if let Some(r) = parts.iter().take(4).position(|t| ["safe", "sensitive", "nsfw", "explicit"].contains(&t.trim())) {
            if r + 1 < parts.len() {
                return (format!("{}, {joined},{}", parts[..=r].join(","), parts[r + 1..].join(",")), add);
            }
        }
    }
    (format!("{joined}, {prompt}"), add)
}

/// 完整寫法模式的繪圖提示詞會套用姿勢和 Anima 標籤整理，最後補 LoRA 觸發詞。
/// 觸發詞放最後，前面哪一步改了字都不會把它弄丟（2026-11-11 網友回報：做愛場景 @4x0style 被清掉）。
/// 回傳（提示詞, 補了哪些觸發詞, 體位補正的說明）
pub fn finalize_prompt(
    poses: &crate::poses::Poses,
    events: &[Value],
    family: &str,
    prompt: &str,
    loras: &[&LoraInfo],
) -> (String, Vec<String>, Option<String>) {
    let mut used = prompt.to_string();
    // 使用者講的是體位庫裡的體位：程式保證那個體位真的寫進去（2026-10-28 擂台：沒有這步 9B 46 題全錯）
    let (posed, pose_msg) = pose_fix(poses, events, family, &used);
    used = posed;
    if family == ANIMA {
        used = crate::pe::fix_anima_tags(&used);
    }
    let (used, added) = add_triggers(&used, loras, family);
    (used, added, pose_msg)
}
