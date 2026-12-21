//! 對話事件轉模型 messages 列表。

use super::*;

// ================================================================ 對話 → 給模型的 messages
/// 事件種類（存檔裡的 kind）：
///   user   {text, mid?}                     使用者說的話（mid＝助手跑到一半插話）
///   act    {action:{...}, round?, secs?}     助手的一個動作（檢查過、正規化過的 JSON）
///   result {round, ids, secs, errors, tool?} 一輪生成的結果（圖庫編號）；tool＝工具做出來的（look＝只是拿來看）
///   tool   {tool, ok, text, zh}             工具的結果（text 給模型、zh 給使用者）
///   confirm {call:{tool,args}, why, state}  要使用者准的工具（state：wait／yes／no）
///   note / error {text}                     只顯示在畫面上（自動補觸發詞、出錯）
pub fn ev_kind(e: &Value) -> &str {
    e["kind"].as_str().unwrap_or("")
}

/// 這個請求用掉幾輪：最後一句「不是插話」的使用者訊息之後的 generate 次數
pub fn rounds_used(events: &[Value]) -> i64 {
    let start = events
        .iter()
        .rposition(|e| ev_kind(e) == "user" && !truthy(e.get("mid")))
        .map(|i| i + 1)
        .unwrap_or(0);
    events[start..]
        .iter()
        .filter(|e| ev_kind(e) == "act" && e["action"]["action"] == "generate")
        .count() as i64
}

/// 使用者最後一句話（插話不算）對到體位庫的體位（事件的 pose，見 Poses::term_note）：照那個體位補正助手寫的提示詞。
/// Anima 補人數、sex、體位 tag，拿掉打架的；MOSS、Qwen 2.1 沒提到體位就接上驗證過的擺法。Anima 另外補使用者講了、模型漏掉的外觀／鏡頭詞。
/// 只看最後一句：下一句講別的（換背景、改穿衣服）就不再硬塞。回傳（提示詞, 給使用者看的一句說明）
pub fn pose_fix(poses: &crate::poses::Poses, events: &[Value], family: &str, prompt: &str) -> (String, Option<String>) {
    let last = events.iter().rev().find(|e| ev_kind(e) == "user" && !truthy(e.get("mid")));
    let pose = last.and_then(|e| e["pose"]["id"].as_str()).and_then(|id| poses.get(id));
    let text = last.map(|e| tx(&e["text"])).unwrap_or_default();
    polish(pose, family == ANIMA, prompt, &text)
}

/// 照使用者這句話補正一份提示詞：對到體位就照體位庫（[`fix_by_pose`]）；Anima 再補 [`crate::poses::asked_tags`]（雙馬尾、黑絲、第一人稱…）。
/// 助手畫圖前（pose_fix）和 AI 改寫的 Anima 版／文生圖版共用。回傳（新提示詞, 給使用者看的說明）
pub fn polish(pose: Option<&crate::poses::Pose>, anima: bool, prompt: &str, text: &str) -> (String, Option<String>) {
    let (s, pose_msg) = match pose {
        Some(p) => fix_by_pose(p, anima, prompt, text),
        None => (prompt.to_string(), None),
    };
    if !anima {
        return (s, pose_msg);
    }
    let (s, added) = crate::poses::insert_tags(&s, &crate::poses::asked_tags(text));
    let asked_msg = (!added.is_empty()).then(|| format!("照你講的補上 {}", added.join(", ")));
    let msg = [pose_msg, asked_msg].into_iter().flatten().collect::<Vec<_>>().join("；");
    (s, (!msg.is_empty()).then_some(msg))
}

/// 照體位庫補正：Anima 補 tag／拿掉打架的 tag，句子型（MOSS、Qwen）沒提到體位就接上擺法。
/// text＝使用者的原話：講了床以外的地點（[`crate::poses::names_place`]）就不寫床、不硬塞體位附帶的場景 tag
pub fn fix_by_pose(p: &crate::poses::Pose, anima: bool, prompt: &str, text: &str) -> (String, Option<String>) {
    let place = crate::poses::names_place(text);
    if !anima {
        return match p.fix_text_at(prompt, place) {
            Some(s) => (s, Some(format!("提示詞沒寫到「{}」，接上體位庫驗證過的擺法", p.zh))),
            None => (prompt.to_string(), None),
        };
    }
    let (s, added, removed) = p.fix_anima_at(prompt, place);
    if added.is_empty() && removed.is_empty() {
        return (s, None);
    }
    let mut msg = format!("照體位庫「{}」補正提示詞", p.zh);
    if !added.is_empty() {
        msg.push_str(&format!("：補上 {}", added.join(", ")));
    }
    if !removed.is_empty() {
        msg.push_str(&format!("；拿掉 {}", removed.join(", ")));
    }
    (s, Some(msg))
}

/// 這個請求叫了幾次工具
pub fn calls_used(events: &[Value]) -> i64 {
    let start = events
        .iter()
        .rposition(|e| ev_kind(e) == "user" && !truthy(e.get("mid")))
        .map(|i| i + 1)
        .unwrap_or(0);
    events[start..]
        .iter()
        .filter(|e| ev_kind(e) == "act" && e["action"]["action"] == "call")
        .count() as i64
}

/// 這個請求使用者說的話（最後一句不是插話的，加上之後的插話）
pub fn request_text(events: &[Value]) -> String {
    let start = events.iter().rposition(|e| ev_kind(e) == "user" && !truthy(e.get("mid"))).unwrap_or(0);
    events[start..].iter().filter(|e| ev_kind(e) == "user").map(|e| tx(&e["text"])).collect::<Vec<_>>().join("\n")
}

/// 這個請求還剩幾輪。auto 關掉＝只畫一輪；用完了但使用者在最後一輪之後插話，多給一輪照他的話改
pub fn rounds_left(events: &[Value], rounds: i64, auto: bool) -> i64 {
    let budget = if auto { rounds } else { 1 };
    let left = budget - rounds_used(events);
    if left > 0 {
        return left;
    }
    let last_act = events.iter().rposition(|e| matches!(ev_kind(e), "act" | "result"));
    let mid_after = events
        .iter()
        .enumerate()
        .any(|(i, e)| ev_kind(e) == "user" && truthy(e.get("mid")) && last_act.is_none_or(|a| i > a));
    if mid_after {
        1
    } else {
        0
    }
}

/// 這個請求裡畫過的所有圖（交卷只能從這些挑）
pub fn request_images(events: &[Value]) -> Vec<i64> {
    let start = events
        .iter()
        .rposition(|e| ev_kind(e) == "user" && !truthy(e.get("mid")))
        .unwrap_or(0);
    // look 工具的結果只是拿來看的圖（2026-10-29 盤點：算進來會讓「只看圖」的請求交卷 best:[] 被退回）
    events[start..]
        .iter()
        .filter(|e| ev_kind(e) == "result" && e["tool"] != "look")
        .flat_map(|e| e["ids"].as_array().cloned().unwrap_or_default())
        .filter_map(|v| v.as_i64())
        .collect()
}

/// 上一個 generate 動作（比對「提示詞有沒有改」）
pub fn last_generate(events: &[Value]) -> Option<&Value> {
    events
        .iter()
        .rev()
        .find(|e| ev_kind(e) == "act" && e["action"]["action"] == "generate")
        .map(|e| &e["action"])
}

/// 最後一件事是不是一輪結果（是的話這次要給它看圖）
pub fn latest_result(events: &[Value]) -> Option<&Value> {
    events.iter().rev().find(|e| matches!(ev_kind(e), "act" | "result")).filter(|e| ev_kind(e) == "result")
}

pub(super) fn short(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        t + "…"
    } else {
        t
    }
}

/// 外接 API 的模型看不到圖時加在工作說明後面：圖換成反推的 tag（見 tag_part）
pub const BLIND_NOTE: &str = "You cannot see pixels in this chat. Wherever an image is mentioned, an automatic image tagger read it for you and its tags are given instead. Tags are usually right about characters, nudity, body parts, sex acts, clothing and framing, but they say little about counts, left and right, hands or text. Treat the tags as what you see: fill check from them, mark an element no only when the tags contradict it, and do not regenerate over something the tags cannot tell you.";

/// 看不到圖的模型拿到的「圖」：反推的 tag 當一段文字（放在 image_url 的位置，組訊息的程式不用分兩路）
pub fn tag_part(character: &[String], general: &[String]) -> Value {
    let mut t = String::from("[Image tagger result");
    if !character.is_empty() {
        t += &format!(" | characters: {}", character.join(", "));
    }
    t += &format!(" | tags: {}]", if general.is_empty() { "(nothing recognized)".to_string() } else { general.join(", ") });
    json!({"type": "text", "text": t})
}

/// 組 messages。look＝這次要給它看的圖（最新一輪：(圖庫編號, image_url 物件)）；舊的圖只留文字。
pub fn build_messages(system: &str, events: &[Value], look: &[(i64, Value)], rounds_left: i64, count: i64) -> Value {
    build_messages_with(system, events, look, &[], rounds_left, count)
}

/// 同上，再加使用者附的圖：uimgs＝(第幾張, image_url 物件)，只有在這裡面的才真的給它看，其他留一行文字
pub fn build_messages_with(system: &str, events: &[Value], look: &[(i64, Value)], uimgs: &[(i64, Value)], rounds_left: i64, count: i64) -> Value {
    build_messages_ending(system, events, look, uimgs, (rounds_left, count), None, false)
}

/// 只寫詞模式：沒有輪數、不看自己的圖，最後一句換成「給提示詞」
pub fn build_prompt_messages(system: &str, events: &[Value], uimgs: &[(i64, Value)]) -> Value {
    build_messages_ending(system, events, &[], uimgs, (0, 0), Some("Reply with ONE JSON object: the prompt action (or reply only if you truly cannot start)."), false)
}

/// 精簡指引只補目前可執行的動作和張數。使用者的話與工具結果沿用原始事件。
pub(crate) fn guide_messages(system: &str, events: &[Value], look: &[(i64, Value)], uimgs: &[(i64, Value)], budget: Option<(i64, i64)>) -> Value {
    let status = budget.map(|(left, count)| format!("本次可再畫 {left} 輪，每輪 {count} 張。")).unwrap_or_default();
    build_messages_ending(system, events, look, uimgs, (0, 0), Some(&status), true)
}

pub(super) fn build_messages_ending(system: &str, events: &[Value], look: &[(i64, Value)], uimgs: &[(i64, Value)], (rounds_left, count): (i64, i64), ending: Option<&str>, brief: bool) -> Value {
    let mut msgs = vec![json!({"role": "system", "content": system})];
    let mut buf: Vec<Value> = vec![];
    let text = |t: String| json!({"type": "text", "text": t});
    let latest_round = latest_result(events).and_then(|e| e["round"].as_i64());
    let flush = |buf: &mut Vec<Value>, msgs: &mut Vec<Value>| {
        if buf.is_empty() {
            buf.push(json!({"type": "text", "text": "(continue)"}));
        }
        let only_text = buf.iter().all(|p| p["type"] == "text");
        let content = if only_text {
            json!(buf.iter().map(|p| tx(&p["text"])).collect::<Vec<_>>().join("\n\n"))
        } else {
            json!(buf.clone())
        };
        msgs.push(json!({"role": "user", "content": content}));
        buf.clear();
    };
    for e in events {
        match ev_kind(e) {
            "user" => {
                let t = tx(&e["text"]);
                buf.push(text(if truthy(e.get("mid")) {
                    format!("The user added while you were working: {t}")
                } else {
                    format!("The user says: {t}")
                }));
                if let Some(n) = e.get("pose").filter(|n| !brief && n.is_object()) {
                    buf.push(text(crate::poses::Poses::term_line(n)));
                }
                for im in e["images"].as_array().into_iter().flatten() {
                    let Some(n) = im["n"].as_i64() else { continue };
                    match uimgs.iter().find(|(k, _)| *k == n) {
                        Some((_, part)) => {
                            buf.push(text(format!("User image {n}:")));
                            buf.push(part.clone());
                        }
                        None => buf.push(text(format!("(User image {n} was attached here; it is no longer shown.)"))),
                    }
                }
            }
            "act" => {
                flush(&mut buf, &mut msgs);
                msgs.push(json!({"role": "assistant", "content": serde_json::to_string(&e["action"]).unwrap_or_default()}));
            }
            "result" => {
                let round = e["round"].as_i64().unwrap_or(0);
                let ids: Vec<i64> = e["ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
                let errs: Vec<String> = e["errors"].as_array().into_iter().flatten().map(tx).filter(|s| !s.is_empty()).collect();
                let err = if errs.is_empty() { String::new() } else { format!(" Errors: {}", errs.join("; ")) };
                let seen = e["tool"] == "look";
                if Some(round) == latest_round && !look.is_empty() && seen {
                    buf.push(text(format!("The images you asked to look at ({} images):", look.len())));
                    for (id, part) in look {
                        buf.push(text(format!("Image id {id}:")));
                        buf.push(part.clone());
                    }
                } else if seen {
                    buf.push(text(format!("You looked at images {ids:?} (no longer shown).")));
                } else if Some(round) == latest_round && !look.is_empty() {
                    buf.push(text(format!("Round {round} results ({} images).{err} Look carefully at each image:", look.len())));
                    for (id, part) in look {
                        buf.push(text(format!("Image id {id}:")));
                        buf.push(part.clone());
                    }
                } else if ids.is_empty() {
                    buf.push(text(format!("Round {round}: no image was made.{err}")));
                } else {
                    buf.push(text(format!("Round {round} results: image ids {ids:?} (no longer shown; rely on your check notes).{err}")));
                }
            }
            "tool" => buf.push(text(format!("Tool {} {}: {}", tx(&e["tool"]), if e["ok"] == false { "failed" } else { "result" }, tx(&e["text"])))),
            _ => {}
        }
    }
    // 剛看完圖：只給「重畫或交卷」兩條路（9B 看到 reply 就會停下來問人）；用 look 看的圖不是它畫的，照請求繼續
    let looked = latest_result(events).is_some_and(|e| e["tool"] == "look");
    let tail = match (rounds_left > 0, look.is_empty()) {
        _ if ending.is_some() => ending.unwrap_or_default().to_string(),
        (_, false) if looked => "Use what you see to carry on with the user's request. ONE JSON object.".to_string(),
        (true, true) => format!("Rounds left for this request: {rounds_left} ({count} images per round). Reply with ONE JSON object."),
        (true, false) => format!(
            "Rounds left for this request: {rounds_left} ({count} images per round). Fill check from what you see, then generate a fix or finish. ONE JSON object."
        ),
        (false, false) => "No rounds are left for this request: fill check from what you see and finish. ONE JSON object.".to_string(),
        (false, true) => "No rounds are left for this request: reply with the finish action (or reply). ONE JSON object.".to_string(),
    };
    if !tail.is_empty() {
        buf.push(text(tail));
    }
    flush(&mut buf, &mut msgs);
    Value::Array(msgs)
}
