use super::*;
use super::actions::{lift_fields, repair_check};

#[test]
fn pose_fix_uses_the_latest_request_and_explains_itself() {
    let poses = crate::poses::Poses::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("resources"));
    let pz = poses.get("paizuri").unwrap();
    // Anima：補 tag、拿掉打架的，說明列出改了什麼（2026-10-28 AI 改寫實測 9B 寫成 nipple clamp、missionary）
    let (s, msg) = fix_by_pose(pz, true, "explicit, 1girl, 1boy, hetero, missionary, nipple clamp, She squeezes him.", "幫我畫乳交");
    assert!(s.contains("paizuri") && !s.contains("missionary"), "{s}");
    let msg = msg.unwrap();
    assert!(msg.starts_with("照體位庫「") && msg.contains("補上") && msg.contains("拿掉 missionary"), "{msg}");
    // 已經寫對：不動、不囉嗦
    assert_eq!(fix_by_pose(pz, true, "explicit, 1girl, 1boy, hetero, paizuri, penis", "乳交"), ("explicit, 1girl, 1boy, hetero, paizuri, penis".to_string(), None));
    // 句子型：沒提到體位才接擺法
    assert!(fix_by_pose(pz, false, "A woman on a bed.", "乳交").1.unwrap().contains("接上體位庫"));
    // 助手：看最後一個（不是途中補充的）使用者訊息的體位
    let ev = |pose: &str, mid: bool| json!({"kind": "user", "text": "x", "mid": mid, "pose": {"id": pose}});
    let events = vec![ev("doggy_style", false), ev("paizuri", false), ev("doggy_style", true)];
    let (s, _) = pose_fix(&poses, &events, ANIMA, "explicit, 1girl, 1boy, hetero, doggystyle");
    assert!(s.contains("paizuri"), "{s}");
}

fn lora(name: &str, trig: &[&str]) -> LoraInfo {
    LoraInfo {
        name: name.into(),
        title: String::new(),
        triggers: trig.iter().map(|s| s.to_string()).collect(),
        desc: "glow style".into(),
        strength: 1.0,
        min: 0.4,
        max: 1.6,
        fav: false,
    }
}

fn check<'a>(cat: &'a [LoraInfo], last: Option<&'a Value>, imgs: &'a [i64], saw: bool, left: i64) -> Check<'a> {
    Check { family: QWEN21, rounds_left: left, last, saw_images: saw, images: imgs, catalog: cat, fixed: &[], allow_loras: true, nudged: false, user_images: &[1, 2], request_user_images: &[], refs_mode: "multi", ask: "", calls_left: 12 }
}

#[test]
fn guide_actions_only_need_executable_fields() {
    let c = Check { family: ANIMA, refs_mode: "one", ask: "換個角度", ..check(&[], None, &[22], true, 1) };
    let one = r#"{"action":"generate","prompt":"雨巷","refs":[1]}"#;
    assert_eq!(parse_action_for(one, &c, true).unwrap()["prompt"], "雨巷");
    assert!(parse_action_for(one, &c, false).is_err());
    assert!(parse_action_for(&one.replace("[1]", "[97]"), &c, true).is_err());
    assert!(parse_action_for(&one.replace("雨巷", ""), &c, true).is_err());
    assert!(parse_action_for(one, &Check { rounds_left: 0, ..c }, true).is_err());
    let card = r#"{"action":"prompt","prompt":"score_9, 月色, from above, from below"}"#;
    assert_eq!(parse_prompt_for(card, ANIMA, "anima", true).unwrap()["prompt"], "score_9, 月色, from above, from below");
}

#[test]
fn guide_lists_real_tools_without_losing_earlier_requests() {
    let sys = guide::tools("demo.gguf", ANIMA, "one", false);
    for tool in crate::agent_tools::TOOLS {
        assert!(sys.contains(&format!("\n{} {} {}", tool.name, tool.zh, tool.args)));
    }
    assert!(sys.chars().count() < 2200);
    assert!(!sys.contains(GUIDE_ANIMA));
    let events = json!([
        {"kind":"user","text":"舊段落"}, {"kind":"user","text":"第一句"},
        {"kind":"user","text":"第二句"}, {"kind":"user","text":"第三句"},
        {"kind":"user","text":"插話","mid":true}
    ]);
    let m = guide_messages(&sys, events.as_array().unwrap(), &[], &[], Some((2, 1))).to_string();
    assert!(m.contains("舊段落") && !m.contains("Earlier in this chat"));
    for word in ["第一句", "第二句", "第三句", "插話", "可再畫 2 輪"] { assert!(m.contains(word)); }
    let card = guide::prompt("anima", false);
    assert!(!card.contains("generate") && !card.contains("gallery"));
    assert_eq!(clean_settings(&json!({"instructions":"brief"}))["instructions"], "brief");
    assert_eq!(clean_settings(&json!({"instructions":"custom"}))["instructions"], "custom");
}

#[test]
fn sizes_snap() {
    assert_eq!(snap_size_for(ANIMA, 1280, 720), (1280, 720));
    assert_eq!(snap_size_for(MOSS, 1920, 1080), (1920, 1088));
    assert_eq!(snap_size_for(QWEN21, 832, 1248), (832, 1248));
    assert_eq!(snap_size_for(MMIMG, 100, 5000), (256, 2048));
    assert_eq!(snap_size_for(ANIMA, 2048, 2048), (2048, 2048));
}

#[test]
fn canvas_override_and_auto() {
    let auto = clean_settings(&json!({}));
    let fixed = clean_settings(&json!({"canvas":{"width":1536,"height":1536}}));
    let initial = || json!({"width":832,"height":1216}).as_object().unwrap().clone();
    let mut a = initial();
    apply_canvas(&mut a, &auto, ANIMA, "原圖 1024x1024，尺寸 1280×720");
    assert_eq!((&a["width"], &a["height"]), (&json!(1280), &json!(720)));
    assert_eq!(a["fixed_canvas"], true);
    apply_canvas(&mut a, &fixed, ANIMA, "尺寸 768x768");
    assert_eq!(a["width"], 1536);
    assert_eq!(a["height"], 1536);
    let mut a = initial();
    apply_canvas(&mut a, &auto, MOSS, "原圖 640x640，改背景");
    assert_eq!(a, initial());
    assert!(clean_settings(&json!({"canvas":{"width":1024}}))["canvas"].is_null());
    let mut v = Map::new();
    apply_canvas(&mut v, &fixed, MOSS, "");
    assert!(v.is_empty());
}

#[test]
fn canvas_from_generate_and_prompt_card() {
    let c = Check { family: ANIMA, refs_mode: "one", ask: "尺寸 1280×720", ..check(&[], None, &[], false, 1) };
    let raw = r#"{"action":"generate","prompt":"An orange cat in a garden","width":832,"height":1216}"#;
    let mut a = parse_action_for(raw, &c, true).unwrap();
    apply_canvas(&mut a, &clean_settings(&json!({})), c.family, c.ask);
    a.insert("model".into(), json!("anima-turbo-v1.1.safetensors"));
    a.insert("family".into(), json!(ANIMA));
    a.insert("mode".into(), json!("txt2img"));
    let (_, meta) = crate::graphs::build(&Value::Object(a), std::path::Path::new("."), 0).unwrap();
    assert_eq!((meta["width"].as_i64(), meta["height"].as_i64()), (Some(1280), Some(720)));
    let card = r#"{"action":"prompt","prompt":"An orange cat in a garden","width":1536,"height":1536}"#;
    let mut p = parse_prompt_for(card, MOSS, "moss", true).unwrap();
    assert_eq!(p["width"], 1536);
    apply_canvas(&mut p, &json!({"canvas":{"width":1280,"height":720}}), QWEN21, "");
    assert_eq!((p["width"].as_i64(), p["height"].as_i64()), (Some(1280), Some(704)));
}

#[test]
fn short_reply_aliases() {
    let c = check(&[], None, &[], false, 2);
    assert_eq!(parse_action(r#"{"say":"Hello"}"#, &c).unwrap()["message"], "Hello");
    assert_eq!(parse_prompt_action(r#"{"note":"Hello"}"#, ANIMA, "anima").unwrap()["message"], "Hello");
}

#[test]
fn cjk_only_outside_quotes() {
    assert!(has_cjk_outside_quotes("一個女孩站在雪地"));
    assert!(!has_cjk_outside_quotes("A shop sign that reads \"咖啡\" above the door"));
    assert!(!has_cjk_outside_quotes("A banner with 「新年快樂」 on it"));
    assert!(!has_cjk_outside_quotes("A girl, — long hair"));
}

#[test]
fn generate_rules() {
    let cat = vec![lora("qwen21\\snowglow_qwen21_2000.safetensors", &["snowglow"])];
    let imgs = [5, 6];
    // 中文提示詞退回
    let r = parse_action(r#"{"action":"generate","prompt":"一個銀髮女大學生站在下雪的校園裡回頭看","width":832,"height":1248}"#, &check(&cat, None, &[], false, 3));
    assert!(r.unwrap_err().contains("English"));
    // 把寫法說明抄進提示詞（2026-10-13 9B 實測抄過）退回
    let echo = r#"{"action":"generate","prompt":"A 25-year-old woman in a cafe by the window, warm lighting, cinematic feel, subject and look first, then pose and expression, outfit, setting"}"#;
    assert!(parse_action(echo, &check(&cat, None, &[], false, 3)).unwrap_err().contains("copied the writing"));
    // 看過圖沒打勾退回
    let p = r#"{"action":"generate","check":[],"prompt":"A 20-year-old woman with silver hair in a snowy campus at night","loras":[{"name":"snowglow_qwen21_2000","strength":3}]}"#;
    assert!(parse_action(p, &check(&cat, None, &imgs, true, 2)).unwrap_err().contains("check"));
    // 全部 yes 還重畫：退回一次；有 no 或第二次放行
    let ok_all = r#"{"action":"generate","check":["silver hair: yes","snow: yes"],"prompt":"A 20-year-old woman with long silver hair in a snowy campus at night"}"#;
    assert!(parse_action(ok_all, &check(&cat, None, &imgs, true, 2)).unwrap_err().starts_with("Everything in your check"));
    let one_no = ok_all.replace("snow: yes", "snow: no - it is raining");
    assert!(parse_action(&one_no, &check(&cat, None, &imgs, true, 2)).is_ok());
    let mut c = check(&cat, None, &imgs, true, 2);
    c.nudged = true;
    assert!(parse_action(ok_all, &c).is_ok());
    // LoRA 名稱模糊對到、強度夾住、尺寸補預設
    let a = parse_action(p, &check(&cat, None, &[], false, 3)).unwrap();
    assert_eq!(a["loras"], json!([{"name": "qwen21\\snowglow_qwen21_2000.safetensors", "strength": 1.6}]));
    assert_eq!((a["width"].clone(), a["height"].clone()), (json!(832), json!(1248)));
    // 提示詞沒改退回（同一個請求裡的上一輪才比；新請求「再來一張」照抄是對的）
    let last = Value::Object(a.clone());
    let r = parse_action(p, &check(&cat, Some(&last), &[5], false, 2));
    assert!(r.unwrap_err().contains("identical"));
    assert!(parse_action(p, &check(&cat, Some(&last), &[], false, 2)).is_ok());
    // 不認得的 LoRA 退回
    let r = parse_action(r#"{"action":"generate","prompt":"A woman standing in the rain at night","loras":[{"name":"nope"}]}"#, &check(&cat, None, &[], false, 3));
    assert!(r.unwrap_err().contains("Unknown LoRA"));
    // 沒有輪數了不能再畫
    let r = parse_action(r#"{"action":"generate","prompt":"A woman standing in the rain at night"}"#, &check(&cat, None, &[], false, 0));
    assert!(r.unwrap_err().contains("finish"));
}

#[test]
fn finish_rules() {
    let imgs = [231, 232];
    // 只能挑看過的圖
    let r = parse_action(r#"{"action":"finish","check":["silver hair: yes"],"best":[999],"message":"好了"}"#, &check(&[], None, &imgs, true, 1));
    assert!(r.is_err());
    // 打了 no、還有輪數：提醒一次
    let raw = r#"```json
{"action":"finish","check":["three books: no - there are four","left hand milk tea: yes"],"best":["231"],"message":"選 231"}
```"#;
    assert!(parse_action(raw, &check(&[], None, &imgs, true, 1)).unwrap_err().contains("three books"));
    let mut c = check(&[], None, &imgs, true, 1);
    c.nudged = true;
    let a = parse_action(raw, &c).unwrap();
    assert_eq!(a["best"], json!([231]));
    // 沒有輪數了：打了 no 也放行
    assert!(parse_action(raw, &check(&[], None, &imgs, true, 0)).is_ok());
    // reply
    let a = parse_action(r#"{"action":"reply","message":"要直的還是橫的？"}"#, &check(&[], None, &[], false, 3)).unwrap();
    assert_eq!(a["action"], json!("reply"));
    assert!(parse_action("我覺得很好", &check(&[], None, &[], false, 3)).is_err());
    // 9B 把 check 寫成物件（或包成字串的物件）：攤平後一樣抓得到 no
    let obj = r#"{"action":"finish","check":[{"element":"three books","check":"yes"},"{\"element\":\"milk tea in left hand\",\"check\":\"no - right hand\"}",{"item":"rain","ok":true}],"best":[231]}"#;
    let e = parse_action(obj, &check(&[], None, &imgs, true, 1)).unwrap_err();
    assert!(e.contains("milk tea in left hand: no - right hand") && !e.contains("three books"), "{e}");
    let mut c = check(&[], None, &imgs, true, 1);
    c.nudged = true;
    assert_eq!(parse_action(obj, &c).unwrap()["check"], json!(["three books: yes", "milk tea in left hand: no - right hand", "rain: yes"]));
    // 看完圖就問「你喜歡哪張」：退回一次，第二次放行
    let ask = r#"{"action":"reply","message":"你比較喜歡哪一張？"}"#;
    assert!(parse_action(ask, &check(&[], None, &imgs, true, 2)).unwrap_err().starts_with("You were shown"));
    let mut c = check(&[], None, &imgs, true, 2);
    c.nudged = true;
    assert!(parse_action(ask, &c).is_ok());
}

#[test]
fn outfit_groups_are_alternatives() {
    let l = lora("outfits", &["black jacket, white sweater, black skirt", "red bodysuit, thigh strap", "black dress, high heels"]);
    let (out, add) = add_triggers("black dress, night sky", &[&l], ANIMA);
    assert_eq!(out, "black dress, night sky");
    assert!(add.is_empty());
    let l = lora("quality", &["masterpiece, best quality, very aesthetic,"]);
    let (out, add) = add_triggers("best quality, masterpiece, very aesthetic, night", &[&l], ANIMA);
    assert!(add.is_empty(), "{out}");
}

#[test]
fn triggers_added() {
    let l = lora("x.safetensors", &["jgdxstyle"]);
    let (p, add) = add_triggers("A knight in spiked armor", &[&l], QWEN21);
    assert_eq!(p, "jgdxstyle, A knight in spiked armor");
    assert_eq!(add, vec!["jgdxstyle"]);
    let (p, add) = add_triggers("JGDXstyle, a knight", &[&l], QWEN21);
    assert!(add.is_empty() && p == "JGDXstyle, a knight");
    let (p, _) = add_triggers("masterpiece, best quality, score_7, safe, 1girl, solo", &[&l], ANIMA);
    assert_eq!(p, "masterpiece, best quality, score_7, safe, jgdxstyle, 1girl, solo");
    // 新寫法沒有 score_7：一樣補在評級後面
    let (p, _) = add_triggers("masterpiece, best quality, safe, 1girl, solo", &[&l], ANIMA);
    assert_eq!(p, "masterpiece, best quality, safe, jgdxstyle, 1girl, solo");
    let (p, _) = add_triggers("1girl, solo, long hair", &[&l], ANIMA);
    assert_eq!(p, "jgdxstyle, 1girl, solo, long hair");
}

/// 2026-11-11 網友回報：9B 助手一進做愛場景，LoRA 觸發詞（@4x0style）就不見、怎麼叫它加都沒用。
/// 原因是色圖的清理把想法裡沒寫的 @ 開頭字全當成亂編的畫師刪掉，連觸發詞一起刪。觸發詞一定要活到送出
#[test]
fn sex_scene_keeps_lora_triggers() {
    let poses = crate::poses::Poses::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("resources"));
    let events = vec![json!({"kind": "user", "text": "換成從後面幹她", "pose": {"id": "doggy_style"}})];
    let l1 = lora("anima\\4x0.safetensors", &["@4x0style"]);
    let l2 = lora("anima\\mine.safetensors", &["My_Style"]);
    let model = "masterpiece, best quality, score_7, explicit, 1girl, 1boy, hetero, @4x0style, long hair, penis, sex from behind, A man penetrates her from behind.";
    let (used, added, _) = finalize_prompt(&poses, &events, ANIMA, model, &[&l1, &l2]);
    assert!(used.contains("@4x0style"), "{used}");
    assert!(used.contains("My_Style"), "{used}");
    assert_eq!(added, vec!["My_Style"]);
    assert!(used.contains("doggystyle"), "體位照樣補：{used}");
    // 模型自己把觸發詞弄丟（只寫了 LoRA 的標題）：程式補回去
    let lost = "masterpiece, best quality, score_7, explicit, 1girl, 1boy, hetero, Chen bin style, penis, sex, A man fucks her.";
    let (used, added, _) = finalize_prompt(&poses, &events, ANIMA, lost, &[&l1]);
    assert!(used.contains("@4x0style"), "{used}");
    assert_eq!(added, vec!["@4x0style"]);
}

#[test]
fn rounds_and_messages() {
    let ev = vec![
        json!({"kind": "user", "text": "畫雪夜"}),
        json!({"kind": "act", "action": {"action": "generate", "prompt": "p1", "loras": []}, "round": 1}),
        json!({"kind": "result", "round": 1, "ids": [1, 2]}),
        json!({"kind": "user", "text": "頭髮長一點", "mid": true}),
        json!({"kind": "act", "action": {"action": "generate", "prompt": "p2", "loras": []}, "round": 2}),
        json!({"kind": "result", "round": 2, "ids": [3, 4]}),
    ];
    assert_eq!(rounds_used(&ev), 2);
    assert_eq!(rounds_left(&ev, 3, true), 1);
    assert_eq!(rounds_left(&ev, 2, true), 0);
    assert_eq!(rounds_left(&ev, 3, false), 0);
    let mut ev3 = ev.clone();
    ev3.push(json!({"kind": "user", "text": "再亮一點", "mid": true}));
    assert_eq!(rounds_left(&ev3, 2, true), 1);
    assert_eq!(request_images(&ev), vec![1, 2, 3, 4]);
    assert_eq!(last_generate(&ev).unwrap()["prompt"], json!("p2"));
    let img = json!({"type": "image_url", "image_url": {"url": "data:x"}});
    let m = build_messages("SYS", &ev, &[(3, img.clone()), (4, img)], 1, 2);
    let a = m.as_array().unwrap();
    let roles: Vec<&str> = a.iter().map(|x| x["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["system", "user", "assistant", "user", "assistant", "user"]);
    // 舊的一輪只有文字、插話跟結果放在同一則；最新一輪附圖
    assert!(a[3]["content"].as_str().unwrap().contains("no longer shown"));
    assert!(a[3]["content"].as_str().unwrap().contains("頭髮長一點"));
    let last = a[5]["content"].as_array().unwrap();
    assert_eq!(last.iter().filter(|p| p["type"] == "image_url").count(), 2);
    assert!(last.last().unwrap()["text"].as_str().unwrap().contains("Rounds left for this request: 1"));
    // 新的請求：輪數重算
    let mut ev2 = ev.clone();
    ev2.push(json!({"kind": "act", "action": {"action": "finish", "best": [3]}}));
    ev2.push(json!({"kind": "user", "text": "再來一張側臉"}));
    assert_eq!(rounds_used(&ev2), 0);
    assert!(request_images(&ev2).is_empty());
    // look 拿來看的圖不算這個請求畫的
    let mut ev4 = ev2.clone();
    ev4.push(json!({"kind": "result", "round": 1, "ids": [9], "tool": "look"}));
    assert!(request_images(&ev4).is_empty());
    assert!(latest_result(&ev2).is_none());
}

#[test]
fn pose_term_reaches_model() {
    let ev = vec![json!({"kind": "user", "text": "幫我畫個乳交圖。", "pose": {"said": "乳交", "zh": "乳交", "en": "paizuri / titjob", "geometry": "Her breasts are pressed together around his penis."}})];
    let m = build_messages("SYS", &ev, &[], 2, 2);
    let u = m[1]["content"].as_str().unwrap();
    assert!(u.contains("「乳交」") && u.contains("paizuri / titjob") && u.contains("around his penis"), "{u}");
}

#[test]
fn long_chats_keep_every_request_and_action_in_both_modes() {
    let first = "雨".repeat(501) + "右眼的眼罩要保留";
    let mut ev = vec![json!({"kind": "user", "text": first})];
    for i in 0..18 {
        ev.push(json!({"kind": "act", "action": {"action": "generate", "prompt": format!("prompt number {i}"), "loras": []}, "round": i + 1}));
        ev.push(json!({"kind": "result", "round": i + 1, "ids": [i]}));
        ev.push(json!({"kind": "user", "text":format!("第 {i} 次調整")}));
    }
    for m in [build_messages("SYS", &ev, &[], 1, 2), guide_messages("SYS", &ev, &[], &[], Some((1, 2))),
              build_prompt_messages("SYS", &ev, &[]), guide_messages("SYS", &ev, &[], &[], None)] {
        let a = m.as_array().unwrap();
        assert_eq!(a.iter().filter(|x| x["role"] == "assistant").count(), 18);
        assert!(a[1]["content"].as_str().unwrap().contains(&first));
        for i in 0..18 {
            assert!(a[2*i+2]["content"].as_str().unwrap().contains(&format!("prompt number {i}")));
            assert!(a[2*i+3]["content"].as_str().unwrap().contains(&format!("第 {i} 次調整")));
        }
    }
}

#[test]
fn lora_catalog_and_meta() {
    let m = json!({"triggers": ["snowglow"], "strength": 1.1, "agent": {"desc": "Soft snowy glow style."}, "fav": true});
    let l = LoraInfo::from_meta("qwen21\\snowglow.safetensors", &m);
    assert_eq!(l.stem(), "snowglow");
    assert!(l.fav && (l.min - 0.5).abs() < 1e-9 && (l.max - 1.7).abs() < 1e-9);
    let one = std::slice::from_ref(&l);
    let t = loras_text(one, &[], true);
    assert!(t.contains("qwen21\\snowglow.safetensors | Soft snowy glow style. | trigger words: snowglow | strength 1.1 (0.5-1.7)"));
    assert!(loras_text(one, &[], false).contains("cannot add"));
    assert!(loras_text(one, one, true).contains("Always on"));
    let mut meta = Map::new();
    meta.insert("ss_tag_frequency".into(), json!("{\"10_x\": {\"1girl\": 30, \"silver hair\": 12}, \"5_y\": {\"silver hair\": 20}}"));
    meta.insert("ss_output_name".into(), json!("snowglow"));
    let c = header_clues(&meta);
    assert!(c.contains(&"output name: snowglow".to_string()));
    assert!(c.contains(&"most frequent training tags: silver hair, 1girl".to_string()));
    assert!(clues_enough("", &[], &c));
    assert!(!clues_enough("", &[], &["output name: x".into()]));
    let d = parse_lora_desc(r#"{"kind":"Style","desc":"Adds a glowing snow look.","desc_zh":"雪光","sure":false}"#, "probe").unwrap();
    assert_eq!(d["kind"], json!("style"));
    assert_eq!(d["sure"], json!(false));
    assert!(parse_lora_desc("沒有", "meta").is_none());
    // 2026-11-11 護欄已拆：agent_may_pick 恆回 true，助手可以挑所有 LoRA（含調年齡的）
    let age = LoraInfo::from_meta("qwen21\\PornMaster_QI2.1_Age_Slider_V1.safetensors", &json!({}));
    assert!(age.agent_may_pick());
    assert!(LoraInfo::from_meta("qwen21\\fwaun-style_qwen_image_2_1_v50.safetensors", &json!({})).agent_may_pick());
    assert!(LoraInfo::from_meta("x\\backstage_light.safetensors", &json!({})).agent_may_pick());
    assert!(LoraInfo::from_meta("x\\style.safetensors", &json!({"note": "讓角色看起來年紀小一點"})).agent_may_pick());
    let t = loras_text(&[age, LoraInfo::from_meta("qwen21\\glow.safetensors", &json!({}))], &[], true);
    assert!(t.contains("Age_Slider") && t.contains("glow"));
}

#[test]
fn h3_writer_texts_editable() {
    // H3 影片台「AI 幫我寫」的兩份說明：編進來了、設定頁列得到
    assert!(default_text("agent_h3_base").is_some_and(|t| t.contains("MiniMax H3")));
    assert!(default_text("agent_h3_ref").is_some_and(|t| t.contains("Ref2VA")));
    let rules = crate::pe::Service::prompt_rules();
    assert!(default_text("agent_h3_board").is_some_and(|t| t.contains("JSON")));
    for id in ["agent_h3_base", "agent_h3_ref", "agent_h3_board", "agent_h3_sheet"] {
        assert!(rules.iter().any(|(i, _)| *i == id), "{id}");
    }
}

#[test]
fn prompt_texts_from_files() {
    // resources\agent 的四份都編進來了、工作說明留著三個佔位符、填完不剩大括號
    for (id, _) in EDITABLE_TEXTS {
        assert!(default_text(id).is_some_and(|t| t.len() > 40), "{id}");
    }
    let sys = default_text("agent").unwrap();
    assert!(sys.starts_with("You are a commissioned artist") && !sys.ends_with('\n'));
    for k in ["{model_guide}", "{sizes}", "{loras}", "{tools}"] {
        assert!(sys.contains(k), "{k}");
    }
    let full = system_prompt(sys, default_text(guide_id(ANIMA)).unwrap(), ANIMA, "(none)");
    assert!(full.contains("WRITE ONLY WHAT WAS ASKED") && full.contains("832x1216") && !full.contains("{model_guide}"));
    assert!(full.contains("- character_sheet ") && !full.contains("{tools}") && full.matches("Besides drawing").count() == 1, "工具段落填在 {{tools}}，不重複接");
    assert_eq!(guide_id(QWEN21), "agent_qwen21");
    assert_eq!(guide_id(MOSS), "agent_moss");
    assert!(default_text("agent_moss").unwrap().contains("MOSS"));
    assert_eq!(default_size(MOSS), (832, 1216));
    assert!(system_prompt("{sizes}", "", MOSS, "").contains("832x1216") && system_prompt("{sizes}", "", QWEN21, "").contains("832x1248"));
    // 使用者改過的說明照用
    assert!(system_prompt("Be brief. {model_guide}", "GUIDE", QWEN21, "").starts_with("Be brief. GUIDE"));
}

#[test]
fn settings_clamped() {
    let s = clean_settings(&json!({"brain": "cloud", "rounds": 9, "count": 0}));
    assert_eq!(s["rounds"], json!(5));
    assert_eq!(s["count"], json!(1));
    assert_eq!(s["think"], json!("high"));
    assert_eq!(s["show"], json!(true));
    assert_eq!(clean_settings(&json!({"brain": "x"}))["brain"], json!("35b"));
    let b = blank_session(&json!({}));
    assert_eq!(b["settings"]["instructions"], "brief");
    assert_eq!(blank_session(&json!({"instructions":"custom"}))["settings"]["instructions"], "custom");
    assert_eq!(clean_settings(&json!({}))["instructions"], "custom");
    assert!(valid_id(&tx(&b["id"])));
}

#[test]
fn think_levels_map_to_budgets() {
    let lv = |t: Value| clean_settings(&json!({"think": t}))["think"].clone();
    assert_eq!((lv(json!(true)), lv(json!(false)), lv(json!("hyper"))), (json!("high"), json!("off"), json!("off")));
    // 五段時期存下來的
    assert_eq!((lv(json!("low")), lv(json!("mid")), lv(json!("high")), lv(json!("max"))), (json!("low"), json!("low"), json!("high"), json!("high")));
    assert_eq!(clean_settings(&json!({}))["think"], json!("off"));
    assert_eq!(clean_settings(&json!({"brain": "cloud"}))["think"], json!("high"));
    assert_eq!((think_budget("off"), think_budget("low"), think_budget("high")), (None, Some(1024), Some(3072)));
    assert_eq!((think_max_tokens("off"), think_max_tokens("low"), think_max_tokens("high")), (2048, 3072, 5120));
}

#[test]
fn parse_action_accepts_call() {
    let cat: Vec<LoraInfo> = vec![];
    let mut c = check(&cat, None, &[], false, 3);
    let a = parse_action(r#"{"action":"call","tool":"upscale","args":{"id":5},"say":"放大"}"#, &c).unwrap();
    assert_eq!((a["tool"].clone(), a["args"]["id"].clone(), a["args"]["scale"].clone()), (json!("upscale"), json!(5), json!(2.0)));
    // 工具名寫在 action、參數寫在外層
    let a = parse_action(r#"{"action":"remove_bg","id":7}"#, &c).unwrap();
    assert_eq!((a["action"].clone(), a["tool"].clone(), a["args"]["id"].clone()), (json!("call"), json!("remove_bg"), json!(7)));
    let a = parse_action(r#"{"action":"call","tool":"trash","args":{"ids":[1]}}"#, &c).unwrap();
    assert!(a["confirm"].as_str().unwrap().contains("回收區"));
    assert!(parse_action(r#"{"action":"call","tool":"api","args":{"method":"POST","path":"/api/trash/empty"}}"#, &c).unwrap_err().starts_with("Not allowed"));
    c.calls_left = 0;
    assert!(parse_action(r#"{"action":"call","tool":"gallery","args":{}}"#, &c).unwrap_err().contains("tool calls"));
}

#[test]
fn parse_action_takes_back_sentences_written_outside_the_prompt() {
    let cat: Vec<LoraInfo> = vec![];
    let c = Check {
        family: ANIMA, rounds_left: 3, last: None, saw_images: false, images: &[], catalog: &cat, fixed: &[],
        allow_loras: true, nudged: false, user_images: &[], request_user_images: &[], refs_mode: "", ask: "", calls_left: 12,
    };
    // 2026-10-28 擂台 35B「交配按壓」原樣（節錄）
    let raw = "{\n  \"action\": \"generate\",\n  \"check\": [],\n  \"prompt\": \"masterpiece, best quality, score_7, nsfw, 1girl, 1boy, hetero, mating press position, on back, from side\",\n  \"She lies on her back on the bed with her knees folded tightly against her chest. He kneels above her.\",\n  \"width\": 832,\n  \"height\": 1248,\n  \"loras\": [],\n  \"changes\": \"\",\n  \"say\": \"生成交配按壓姿勢\"\n}";
    let a = parse_action(raw, &c).unwrap();
    let p = a["prompt"].as_str().unwrap();
    assert!(p.starts_with("masterpiece") && p.ends_with("He kneels above her."), "{p}");
    assert_eq!(a["width"], json!(832));
    // 正常的 JSON 不受影響
    let ok = r#"{"action":"generate","prompt":"masterpiece, 1girl. She smiles.","say":"好"}"#;
    assert_eq!(parse_action(ok, &c).unwrap()["prompt"], json!("masterpiece, 1girl. She smiles."));
}

#[test]
fn img2img_cannot_turn_the_character() {
    let cat: Vec<LoraInfo> = vec![];
    let ck = |ask: &'static str| Check {
        family: ANIMA, rounds_left: 3, last: None, saw_images: false, images: &[], catalog: &cat, fixed: &[],
        allow_loras: true, nudged: false, user_images: &[1], request_user_images: &[1], refs_mode: "one", ask, calls_left: 12,
    };
    let g = r#"{"action":"generate","prompt":"masterpiece, best quality, 1girl, turnaround, front view, side view, back view","refs":[1],"denoise":0.8}"#;
    let e = parse_action(g, &ck("幫我畫這個角色的三視圖")).unwrap_err();
    assert!(e.contains("character_sheet") && e.contains("\"ref\":1"), "{e}");
    assert!(parse_action(g, &ck("頭髮改成紅色")).is_ok());
}

#[test]
fn keeps_building_on_the_users_picture() {
    // 2026-10-29 回報：要「原圖不變只改手臂」，助手先畫一張新的 CG 人再改
    let cat: Vec<LoraInfo> = vec![];
    let ck = |ask: &'static str, last: Option<&'static Value>, images: &'static [i64], nudged: bool| Check {
        family: ANIMA, rounds_left: 3, last, saw_images: false, images, catalog: &cat, fixed: &[],
        allow_loras: true, nudged, user_images: &[1], request_user_images: &[], refs_mode: "one", ask, calls_left: 12,
    };
    // 換姿勢：圖生圖做不到，導去 edit ref；說了姿勢不變、或提醒過一次就放行
    let g = r#"{"action":"generate","prompt":"masterpiece, best quality, 1girl, raising her right arm","refs":[1],"denoise":0.9}"#;
    let e = parse_action(g, &ck("保持原圖不變，把她的手臂換個姿勢", None, &[], false)).unwrap_err();
    assert!(e.starts_with("Redrawing cannot change only the pose") && e.contains("\"tool\":\"edit\"") && e.contains("\"ref\":1"), "{e}");
    assert!(parse_action(g, &ck("姿勢不變，頭髮改成紅色", None, &[], false)).is_ok());
    // 提醒過別的事（nudged）也照擋；只修小地方（重繪 0.5 以下）放行
    assert!(parse_action(g, &ck("把手臂換個姿勢", None, &[], true)).is_err());
    let small = r#"{"action":"generate","prompt":"masterpiece, best quality, 1girl, no tattoo on arm","refs":[1],"denoise":0.4}"#;
    assert!(parse_action(small, &ck("把手臂上的刺青去掉", None, &[], false)).is_ok());
    // 改圖工具把使用者的圖寫成 id：退回叫它用 ref；這個請求畫過圖之後的 id 照收
    let edit_id = r#"{"action":"call","tool":"edit","args":{"id":1,"instruction":"右手比 V"}}"#;
    let e = parse_action(edit_id, &ck("把手臂換個姿勢", None, &[], false)).unwrap_err();
    assert!(e.contains("\"ref\":1"), "{e}");
    assert!(parse_action(edit_id, &ck("把手臂換個姿勢", None, &[7], false)).is_ok());
    assert!(parse_action(r#"{"action":"call","tool":"edit","args":{"ref":1,"instruction":"右手比 V"}}"#, &ck("把手臂換個姿勢", None, &[], false)).is_ok());
    // 中文說「不帶 refs」不算說要用
    let no = r#"{"action":"generate","prompt":"masterpiece, best quality, 1girl, red hair","say":"用文字重繪，不帶 refs。"}"#;
    assert!(parse_action(no, &ck("頭髮改成紅色", None, &[], false)).is_ok());
    assert!(parse_action(&no.replace("不帶 refs", "用 refs"), &ck("頭髮改成紅色", None, &[], false)).unwrap_err().starts_with("You wrote that you use refs"));
    // refs 寫進提示詞字串又沒收好：拆回欄位
    let leak = r#"{"action":"generate","check":[],"prompt":"masterpiece, best quality, 1girl, red hair, from front, refs:[1],"width":832,"height":1216,"loras":[],"denoise":0.85,"say":"改紅髮"}"#;
    let a = parse_action(leak, &ck("頭髮改成紅色", None, &[], false)).unwrap();
    assert_eq!((a["refs"].clone(), a["denoise"].clone()), (json!([1]), json!(0.85)));
    assert!(!tx(&a["prompt"]).contains("refs"), "{a:?}");
    // 上一輪用著使用者的圖，這輪拿掉 refs：提醒一次
    static LAST: LazyLock<Value> = LazyLock::new(|| json!({"action": "generate", "prompt": "1girl", "refs": [1], "denoise": 0.5}));
    let plain = r#"{"action":"generate","prompt":"masterpiece, best quality, 1girl, red hair","refs":[]}"#;
    let e = parse_action(plain, &ck("頭髮改成紅色", Some(&LAST), &[7], false)).unwrap_err();
    assert!(e.starts_with("Your previous round built on user image(s) [1]") && e.contains("\"refs\":[1]"), "{e}");
    assert!(parse_action(plain, &ck("頭髮改成紅色", Some(&LAST), &[7], true)).is_ok());
    // 上一輪是別的請求（「同一張，頭髮再短一點」不會再附圖）也提醒一次；真的要新圖就照原樣再送
    assert!(parse_action(plain, &ck("同一張，頭髮再短一點", Some(&LAST), &[], false)).is_err());
    assert!(parse_action(plain, &ck("畫一隻貓", Some(&LAST), &[], true)).is_ok());
    // 說明裡有「從使用者的圖開始」和換姿勢改用 edit
    let t = images_text("one");
    assert!(t.contains("every try starts from the user's picture") && t.contains("call the edit tool with \"ref\":N"), "{t}");
    assert!(images_text("multi").contains("every try starts from the user's picture"));
    assert!(!images_text("").contains("every try"));
}

#[test]
fn tool_events_reach_the_model() {
    let ev = vec![
        json!({"kind": "user", "text": "放大最後一張"}),
        json!({"kind": "act", "action": {"action": "call", "tool": "gallery", "args": {}}}),
        json!({"kind": "tool", "tool": "gallery", "ok": true, "text": "[{\"id\":9}]"}),
        json!({"kind": "act", "action": {"action": "call", "tool": "look", "args": {"ids": [9]}}}),
        json!({"kind": "tool", "tool": "look", "ok": true, "text": "shown below"}),
        json!({"kind": "result", "round": 1, "ids": [9], "tool": "look"}),
    ];
    assert_eq!(calls_used(&ev), 2);
    assert_eq!(rounds_used(&ev), 0);
    let look = vec![(9, json!({"type": "image_url", "image_url": {"url": "data:x"}}))];
    let m = build_messages_with("SYS", &ev, &look, &[], 3, 2);
    let all = serde_json::to_string(&m).unwrap();
    assert!(all.contains("Tool gallery result: [{\\\"id\\\":9}]"), "{all}");
    assert!(all.contains("The images you asked to look at") && all.contains("carry on with the user's request"));
    assert_eq!(request_text(&ev), "放大最後一張");
}

#[test]
fn user_images_refs() {
    let cat: Vec<LoraInfo> = vec![];
    let ck = |mode: &'static str| Check {
        family: QWEN21, rounds_left: 3, last: None, saw_images: false, images: &[], catalog: &cat, fixed: &[],
        allow_loras: true, nudged: false, user_images: &[1, 2], request_user_images: &[], refs_mode: mode, ask: "", calls_left: 12,
    };
    let gen = |extra: &str| format!(r#"{{"action":"generate","prompt":"The woman from <image1> wearing the dress from <image2> on a beach","width":832,"height":1248{extra}}}"#);
    // Qwen：兩張合成，提示詞用 <image1>／<image2>
    let a = parse_action(&gen(r#","refs":[1,2]"#), &ck("multi")).unwrap();
    assert_eq!(a["refs"], json!([1, 2]));
    assert_eq!(a["denoise"], Value::Null);
    // 編號不存在、標記超過 refs 數量、兩張卻沒寫標記
    assert!(parse_action(&gen(r#","refs":[3]"#), &ck("multi")).unwrap_err().contains("user images are [1, 2]"));
    assert!(parse_action(&gen(r#","refs":[1]"#), &ck("multi")).unwrap_err().contains("<image2>"));
    let plain = r#"{"action":"generate","prompt":"A woman in a red dress standing on a beach at sunset","refs":[1,2]}"#;
    assert!(parse_action(plain, &ck("multi")).unwrap_err().contains("name each one"));
    // Anima：只能一張，denoise 夾在範圍裡；雲端不能用
    let one = r#"{"action":"generate","prompt":"A woman in a red dress standing on a beach at sunset","refs":2,"denoise":1.4}"#;
    let a = parse_action(one, &ck("one")).unwrap();
    assert_eq!((a["refs"].clone(), a["denoise"].clone()), (json!([2]), json!(0.95)));
    assert!(parse_action(plain, &ck("one")).unwrap_err().contains("ONE user image"));
    assert!(parse_action(plain, &ck("")).unwrap_err().contains("cannot take user images"));
    // 沒有 refs＝照舊
    let no_refs = r#"{"action":"generate","prompt":"A woman in a red dress standing on a beach at sunset"}"#;
    assert_eq!(parse_action(no_refs, &ck("")).unwrap()["refs"], json!([]));

    // 對話裡的圖：編號接著數、只有 uimgs 裡的才真的給它看
    let ev = vec![
        json!({"kind": "user", "text": "照這兩張", "images": [{"n": 1, "name": "a.png"}, {"n": 2, "name": "b.png"}]}),
        json!({"kind": "user", "text": "", "mid": true, "images": [{"n": 3, "name": "c.png"}]}),
    ];
    assert_eq!(user_images(&ev).len(), 3);
    let img = json!({"type": "image_url", "image_url": {"url": "data:image/jpeg;base64,AA"}});
    let m = build_messages_with("SYS", &ev, &[], &[(2, img.clone()), (3, img)], 1, 2);
    let s = m.to_string();
    assert!(s.contains("(User image 1 was attached here") && s.contains("User image 2:") && s.contains("User image 3:"));
    assert_eq!(s.matches("data:image").count(), 2);
    // 工作說明：有 {images} 填進去，沒有就接在最後
    assert!(with_images("A {images} B", "one").contains("\"denoise\""));
    // 這個請求附了圖卻沒用 refs：提醒一次，第二次（nudged）放行
    let plain_one = r#"{"action":"generate","prompt":"A woman with long blonde hair on a beach at sunset"}"#;
    // 提示詞有 <image1> 卻沒 refs：這個請求有附圖就照 <imageK> 補上，沒有才退回（nudged 也一樣）
    let mut c4 = ck("multi");
    c4.nudged = true;
    assert!(parse_action(r#"{"action":"generate","prompt":"the woman from <image1> wearing a red apron"}"#, &c4).unwrap_err().starts_with("Your prompt names <image1>"));
    c4.request_user_images = &[1, 2];
    let a = parse_action(r#"{"action":"generate","prompt":"the woman from <image1> next to the knight from <image2> in the rain"}"#, &c4).unwrap();
    assert_eq!(a["refs"], json!([1, 2]));
    // check 寫成不合法的 JSON 也救得回來
    let bad = r#"{"action":"generate","check":["20":null,"long hair":null],"prompt":"masterpiece, best quality, 1girl, long hair, rain"}"#;
    assert_eq!(parse_action(bad, &ck("")).unwrap()["prompt"], json!("masterpiece, best quality, 1girl, long hair, rain"));
    let bad2 = r#"{"action":"finish","check":[{"element":"1girl": "yes"}, {"element":"cloudy eyes": "no - still brown"}],"best":[5]}"#;
    assert_eq!(repair_check(bad2).unwrap()["check"], json!(["1girl: yes", "cloudy eyes: no - still brown"]));
    assert!(parse_action(r#"{"action":"generate","prompt":"the woman from <image1> wearing a red apron"}"#, &ck("")).unwrap_err().starts_with("Remove the <imageN>"));
    // 說用了 refs 卻沒寫：nudged 也要退回
    let mut c3 = ck("one");
    c3.nudged = true;
    assert!(parse_action(r#"{"action":"generate","prompt":"1girl, long golden hair, sunset beach","say":"用 refs 重畫"}"#, &c3).unwrap_err().starts_with("You wrote that you use refs"));
    assert!(parse_action(r#"{"action":"generate","prompt":"1girl, long golden hair, sunset beach","say":"這次不用 refs，without refs"}"#, &c3).is_ok());
    // refs／denoise 寫進提示詞裡：撈出來，提示詞拿掉這些（連同 832x1216）
    let a = parse_action(r#"{"action":"generate","prompt":"1girl, golden long hair, sunset beach, refs:[1], denoise:0.75, 832x1216, portrait"}"#, &ck("one")).unwrap();
    assert_eq!((a["refs"].clone(), a["denoise"].clone()), (json!([1]), json!(0.75)));
    assert_eq!(a["prompt"], json!("1girl, golden long hair, sunset beach, portrait"));
    assert_eq!(lift_fields("A tall woman, height 170cm").0, "A tall woman, height 170cm");
    assert_eq!(lift_fields("1girl, 1216, 832, loras:[], masterpiece, 20").0, "1girl, masterpiece, 20");
    // refs 寫成字串、物件、別的鍵名也收
    for (raw, want) in [
        (r#""refs":["User image 2"]"#, vec![2]),
        (r#""refs":["<image1>"]"#, vec![1]),
        (r#""ref":1"#, vec![1]),
        (r#""images":[{"n":2}]"#, vec![2]),
    ] {
        let a = parse_action(&format!(r#"{{"action":"generate","prompt":"Redraw her with long blonde hair on a beach at sunset",{raw}}}"#), &ck("one")).unwrap();
        assert_eq!(a["refs"], json!(want), "{raw}");
    }
    assert!(parse_action(r#"{"action":"generate","prompt":"Redraw her with long blonde hair on a beach at sunset","refs":["the barista"]}"#, &ck("one")).is_err());
    let mut c1 = ck("one");
    c1.request_user_images = &[1];
    assert!(parse_action(plain_one, &c1).unwrap_err().starts_with("The user attached image(s) [1]"));
    c1.nudged = true;
    assert!(parse_action(plain_one, &c1).is_ok());
    assert_eq!(request_user_images(&ev), vec![1, 2, 3]);
    // 第一輪寫了 check 也清空
    let a = parse_action(r#"{"action":"generate","check":["hair: yes"],"prompt":"A woman with long blonde hair on a beach at sunset"}"#, &ck("")).unwrap();
    assert_eq!(a["check"], json!([]));
    // 只調高重繪強度也算有改
    let prev = parse_action(r#"{"action":"generate","prompt":"1girl, long golden hair, sunset beach","refs":[1],"denoise":0.75}"#, &ck("one")).unwrap();
    let prev_v = Value::Object(prev);
    let mut c2 = ck("one");
    c2.last = Some(&prev_v);
    c2.images = &[5];
    assert!(parse_action(r#"{"action":"generate","prompt":"1girl, long golden hair, sunset beach","refs":[1],"denoise":0.85}"#, &c2).is_ok());
    assert!(parse_action(r#"{"action":"generate","prompt":"1girl, long golden hair, sunset beach","refs":[1],"denoise":0.75}"#, &c2).is_err());
    assert!(with_images("A", "").ends_with("cannot feed them to the image model: describe in the prompt everything you need from them."));
}

#[test]
fn guides_are_picked_by_model_images_and_video() {
    assert_eq!(pick_guide(ANIMA, 0, "畫一個女孩"), "anima");
    assert_eq!(pick_guide(QWEN21, 0, "畫一個女孩"), "qwen");
    assert_eq!(pick_guide(QWEN21, 1, "把背景換成海邊"), "qwen_edit");
    assert_eq!(pick_guide(QWEN21, 3, "三個人合照"), "qwen_multiref");
    assert_eq!(pick_guide(ANIMA, 1, "照這張重畫"), "anima", "Anima 圖生圖照一般寫法");
    assert_eq!(pick_guide(MOSS, 0, "寫一段影片：她轉頭微笑"), "h3_video", "LTX 退場：影片一律照 H3 寫");
    assert_eq!(pick_guide(MOSS, 0, "幫我寫 H3 的提示詞"), "h3_video");
    assert_eq!(pick_guide("other", 0, "1girl"), "other");
    // 每一份寫法都有預設文字
    for g in GUIDES {
        assert!(default_text(g.1).is_some_and(|t| t.len() > 200), "{} 沒有寫法", g.0);
        assert_eq!(guide_text_id(g.0), Some(g.1));
    }
    assert_eq!(guide_text_id("Qwen-Edit"), Some("agent_qwen_edit"));
    assert_eq!(guide_text_id("nope"), None);
}

#[test]
fn edits_and_videos_wait_for_their_guide() {
    let call = |tool: &str| json!({"action": "call", "tool": tool, "args": {}}).as_object().cloned().unwrap();
    assert_eq!(needed_guide(&call("edit"), ANIMA, "one"), Some("qwen_edit"));
    assert_eq!(needed_guide(&call("video"), ANIMA, "one"), Some("h3_video"));
    assert_eq!(guide_text_id("ltx_video"), None);
    assert_eq!(needed_guide(&call("upscale"), ANIMA, "one"), None);
    let gen = |refs: Value| json!({"action": "generate", "prompt": "x", "refs": refs}).as_object().cloned().unwrap();
    assert_eq!(needed_guide(&gen(json!([])), QWEN21, "multi"), None);
    assert_eq!(needed_guide(&gen(json!([1])), QWEN21, "multi"), Some("qwen_edit"));
    assert_eq!(needed_guide(&gen(json!([1, 2])), QWEN21, "multi"), Some("qwen_multiref"));
    assert_eq!(needed_guide(&gen(json!([1])), ANIMA, "one"), None);
    let ev = vec![json!({"kind": "tool", "tool": "guide", "ok": true, "args": {"name": "qwen_edit"}})];
    assert!(guide_read(&ev, "qwen_edit"));
    assert!(!guide_read(&ev, "h3_video"));
    let failed = vec![json!({"kind": "tool", "tool": "guide", "ok": false, "args": {"name": "qwen_edit"}})];
    assert!(!guide_read(&failed, "qwen_edit"));
}

#[test]
fn qwen_refs_may_be_written_in_chinese() {
    let c = check(&[], None, &[], false, 3);
    assert!(parse_action(r#"{"action":"generate","prompt":"把她的白T恤換成黑色皮夾克，其他部分保持不變","refs":[1]}"#, &c).is_ok());
    assert!(parse_action(r#"{"action":"generate","prompt":"一個女孩坐在海邊的木棧道上看夕陽"}"#, &c).unwrap_err().contains("English"));
}

#[test]
fn prompt_mode_reads_cards() {
    let a = parse_prompt_action(r#"{"action":"prompt","prompt":"The image is a vertical anime-style illustration of a girl at a desk.","negative":"","width":800,"height":1250,"note":"沒指定背景，我放在傍晚的教室"}"#, QWEN21, "qwen").unwrap();
    assert_eq!((a["action"].clone(), a["guide"].clone(), a["width"].clone(), a["height"].clone()), (json!("prompt"), json!("qwen"), json!(800), json!(1248)));
    assert_eq!(a["note"], "沒指定背景，我放在傍晚的教室");
    // 改圖：中文指令可以、沒有尺寸
    let e = parse_prompt_action(r#"{"prompt":"把背景換成夜晚的海邊，人物的臉、髮型、衣服和姿勢保持不變。"}"#, QWEN21, "qwen_edit").unwrap();
    assert!(e.get("width").is_none());
    // 文生圖寫中文、抄寫法、太短：退回
    assert!(parse_prompt_action(r#"{"action":"prompt","prompt":"一個女孩坐在書桌前，桌上疊著三本書"}"#, QWEN21, "qwen").unwrap_err().contains("English"));
    assert!(parse_prompt_action(r#"{"action":"prompt","prompt":"Work in this order: the opening sentence first, then the rest."}"#, QWEN21, "qwen").unwrap_err().contains("copied"));
    assert!(parse_prompt_action(r#"{"action":"prompt","prompt":"a cat"}"#, QWEN21, "qwen").is_err());
    // Anima 修 tag
    let an = parse_prompt_action(r#"{"action":"prompt","prompt":"masterpiece, best quality, score_7, 1girl, solo, long hair, holding cup, She smiles."}"#, ANIMA, "anima").unwrap();
    assert!(tx(&an["prompt"]).starts_with("masterpiece, best quality, score_7"), "{}", an["prompt"]);
    // 只回話
    let r = parse_prompt_action(r#"{"action":"reply","message":"你想要直的還是橫的？"}"#, QWEN21, "qwen").unwrap();
    assert_eq!(r["action"], "reply");
    assert!(parse_prompt_action(r#"{"action":"generate_image"}"#, QWEN21, "qwen").is_err());
    let sys = prompt_system(default_text("agent_prompt").unwrap(), "GUIDE TEXT", "qwen_edit", QWEN21);
    assert!(sys.contains("GUIDE TEXT") && sys.contains("editing one picture") && sys.contains("832x1248"));
    assert!(!sys.contains("{guide}") && !sys.contains("{target}") && !sys.contains("{sizes}"));
}

#[test]
fn settings_keep_mode_and_target() {
    let s = clean_settings(&json!({"mode": "prompt", "target": "qwen_edit"}));
    assert_eq!((s["mode"].clone(), s["target"].clone()), (json!("prompt"), json!("qwen_edit")));
    let s = clean_settings(&json!({"mode": "weird", "target": "../x"}));
    assert_eq!((s["mode"].clone(), s["target"].clone()), (json!("tools"), json!("auto")));
}

#[test]
fn explicit_prompt_target_uses_its_own_family() {
    assert_eq!(prompt_family("qwen", ANIMA), QWEN21);
    assert_eq!(prompt_family("qwen_edit", ANIMA), QWEN21);
    assert_eq!(prompt_family("anima", QWEN21), ANIMA);
    assert_eq!(prompt_family("auto", MOSS), MOSS);
    let family = prompt_family("qwen", ANIMA);
    let system = prompt_system(default_text("agent_prompt").unwrap(), "GUIDE", "qwen", family);
    assert!(system.contains("832x1248"));
    let a = parse_prompt_action(r#"{"prompt":"An orange cat sleeping on a wooden chair."}"#, family, "qwen").unwrap();
    assert_eq!((a["width"].as_i64(), a["height"].as_i64()), (Some(832), Some(1248)));
}
