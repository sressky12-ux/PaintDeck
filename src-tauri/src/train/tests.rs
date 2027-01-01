use super::*;

use serde_json::json;

#[test]
fn kohaku_steps_clamp() {
    assert_eq!(kohaku_auto_params("character", 51, "std")["steps"], 800);
    assert_eq!(kohaku_auto_params("character", 2, "std")["steps"], 400);
    assert_eq!(kohaku_auto_params("character", 500, "full")["steps"], 2000);
    assert_eq!(kohaku_auto_params("character", 51, "light")["steps"], 500);
    assert_eq!(kohaku_auto_params("character", 51, "std")["flip"], false);
    assert_eq!(kohaku_auto_params("style", 51, "std")["flip"], true);
    assert_eq!(kohaku_auto_params("style", 51, "std")["grad_acc"], 1);
    assert_eq!(kohaku_auto_params("style", 51, "std")["saves"], 4);
}

#[test]
fn kohaku_vram_map() {
    for (gb, layer) in [(6.0, "vram_6g"), (8.0, "vram_12g"), (12.0, "vram_12g"), (16.0, "vram_16g"), (24.0, "vram_24g"),
                        (7.0, "vram_6g"), (10.0, "vram_12g"), (14.0, "vram_12g"), (20.0, "vram_16g")] {
        assert_eq!(kohaku_vram_layer(gb), layer);
    }
}

fn kohaku_test_paths() -> KohakuPaths {
    KohakuPaths {
        repo: r"F:\AI 引擎\repo\/".into(),
        weights_root: r"F:\模型".into(),
        data_dir: r#"F:\AI\小克 工作區\訓練\"img""#.into(),
        cache_dir: r"F:\快取".into(),
        out_dir: r"F:\輸出".into(),
        run_name: "examplechr".into(),
        resume: String::new(),
        vram_gb: 8.0,
    }
}

#[test]
fn kohaku_configs_match_proven_recipe() {
    let p = json!({"kind": "character", "trigger": "examplechr", "kohaku_params": {"steps": 800}});
    let (data, train) = kohaku_configs(&p, &kohaku_test_paths());
    let layers: Vec<_> = train.lines().filter(|l| l.starts_with("use_config(")).collect();
    assert_eq!(layers, ["_base/base_lora", "algo/algo_lora", "data/data_folder_nl", "vram/vram_12g", "precision/precision_bf16"]
        .map(|suffix| format!(r#"use_config("F:\\AI 引擎\\repo/configs/moss/{suffix}.py")"#)));
    for line in [
        "STEPS = 800", "GRAD_ACC = 1", "SAVE_EVERY = 200", "DIM = 16", "ALPHA = 16.0", "FLIP = False",
        r#"TIMESTEP_KWARGS = {"mu": -1.09, "s": 0.95, "shift": 1.0, "cutoff": 0.95, "uniform_mix": 0.01}"#,
        r#"PRESET = {"target_name": [r"layers\.(?!22\.)\d+\.proj\.(q|k|v|o)$", r"layers\.(?!22\.)\d+\.proj\.(ffn_up_gate|ffn_down)$"]}"#,
        r#"SCHEDULE = {"mode": "cosine", "warmup": 50, "end": -1, "min_value": 0.1}"#,
        r#"SAVE_FORMAT = "comfy""#, "SAVE_MINUTES = 0", "KEEP_LAST = 20", "SAMPLE_EVERY = 0",
        r#"TRANSFORMER = "moss_image_heal_int8_convrot""#, r#"OUTPUT_DIR = "F:\\輸出""#,
        r#"RUN_NAME = "examplechr""#, r#"WEIGHTS = "F:\\模型""#, r#"CACHE_DIR = "F:\\快取""#,
    ] {
        assert!(train.lines().any(|l| l == line), "找不到 {line}");
    }
    assert!(train.contains(r#""txt_as": "nl""#));
    assert!(train.contains(r#""source": "folder""#));
    assert!(!train.contains("RESUME") && !train.contains("SAMPLE_PROMPTS"));
    let mut lines = data.lines().filter(|l| !l.trim().is_empty());
    assert_eq!(lines.next(), Some("from kohakuengine import use_config"));
    assert_eq!(lines.next(), Some(r#"use_config("train.py")"#));
    for (key, encoder) in [("TEXT", "text_encoder"), ("IMAGE", "vae_encoder")] {
        assert!(data.contains(&format!(r#"{key}_ENCODER = "kohakumoss.encoders.{encoder}""#)));
        assert!(data.contains(&format!(r#"{key}_ENCODER_KWARGS = {{"path": "F:\\模型", "device": "cuda"}}"#)));
    }
}

#[test]
fn kohaku_configs_escape_paths() {
    let k = kohaku_test_paths();
    let (_, train) = kohaku_configs(&json!({}), &k);
    let mut chars = train.split_once(r#""path": ""#).unwrap().1.chars();
    let mut decoded = String::new();
    loop {
        match chars.next().unwrap() {
            '"' => break,
            '\\' => match chars.next().unwrap() {
                c @ ('\\' | '"') => decoded.push(c),
                c => panic!("未預期的跳脫字元 {c}"),
            },
            c => decoded.push(c),
        }
    }
    assert_eq!(decoded, k.data_dir);
    let controls = "\0\t\r\n\u{1f}\u{7f}\u{85}小克";
    let literal = py_str(controls);
    assert!(literal.contains("小克") && !literal.chars().any(char::is_control));
    assert_eq!(serde_json::from_str::<String>(&literal).unwrap(), controls);
}

#[test]
fn kohaku_configs_partial_params() {
    let mut k = kohaku_test_paths();
    k.resume = r"F:\舊版本".into();
    let mut p = json!({"kind": "style", "level": "light", "image_count": 51,
        "kohaku_params": {"dim": 8, "alpha": 4.5, "lr": 0.003, "vram": "vram_12g", "base": r"F:\模型/自選.safetensors"}});
    let (_, train) = kohaku_configs(&p, &k);
    for line in ["STEPS = 500", "SAVE_EVERY = 125", "FLIP = True", "DIM = 8", "ALPHA = 4.5", "LR = 0.003",
                 r#"TRANSFORMER = "自選""#, r#"RESUME = "F:\\舊版本""#] {
        assert!(train.lines().any(|l| l == line), "找不到 {line}");
    }
    assert!(train.contains(r#"/configs/moss/vram/vram_12g.py")"#));
    p["images"] = json!([]);
    assert!(kohaku_configs(&p, &k).1.contains("STEPS = 400\n"));
    p["kohaku_params"]["steps"] = json!(450);
    assert!(kohaku_configs(&p, &k).1.contains("SAVE_EVERY = 113\n"));
    p["kohaku_params"]["steps"] = json!(3);
    assert!(kohaku_configs(&p, &k).1.contains("SAVE_EVERY = 1\n"));
}

#[test]
fn kohaku_configs_apply_loss_mask() {
    let k = kohaku_test_paths();
    for (params, enabled) in [(json!({}), false), (json!({"loss_mask": false}), false), (json!({"loss_mask": true}), true)] {
        let (_, cfg) = kohaku_configs(&json!({"kohaku_params": params}), &k);
        assert_eq!(cfg.lines().any(|line| line == r#"LOSS = "masked_mse""#), enabled);
        assert_eq!(cfg.contains(r#""loss_mask": True"#), enabled);
    }
}

#[test]
fn kohaku_configs_apply_schedule_and_warmup() {
    let k = kohaku_test_paths();
    for (params, expected) in [
        (json!({"schedule": "constant"}), r#"{"mode": "constant", "warmup": 50, "end": -1}"#),
        (json!({"schedule": "constant", "warmup": 0}), r#"{"mode": "constant", "warmup": 0, "end": -1}"#),
        (json!({"schedule": "constant", "steps": 3}), r#"{"mode": "constant", "warmup": 2, "end": -1}"#),
        (json!({"schedule": "cosine", "warmup": 12}), r#"{"mode": "cosine", "warmup": 12, "end": -1, "min_value": 0.1}"#),
    ] {
        let (_, cfg) = kohaku_configs(&json!({"kohaku_params": params}), &k);
        assert!(cfg.contains(&format!("SCHEDULE = {expected}\n")));
    }
}

#[test]
fn kohaku_configs_enable_caption_mix_alongside_masks() {
    let k = kohaku_test_paths();
    let (_, default) = kohaku_configs(&json!({}), &k);
    let (_, mixed) = kohaku_configs(&json!({
        "kohaku_params": {"caption_mix": true, "loss_mask": true, "dim": 32, "alpha": 128, "lr": 0.0001},
    }), &k);
    assert!(!default.contains("caption_mix"));
    assert!(!default.contains("TEXT_DROP"));
    assert!(mixed.contains(r#""txt_as": "nl", "loss_mask": True, "caption_mix": True"#));
    assert!(mixed.contains("DIM = 32\nALPHA = 128.0\nLR = 0.0001\n"));
    assert!(mixed.contains("TEXT_DROP = 0.0\n"));
}

#[test]
fn kohaku_configs_apply_grad_acc_and_saves() {
    let k = kohaku_test_paths();
    for (grad_acc, saves, expected_acc, expected_every) in [
        (2, 6, 2, 134),
        (99, 99, 8, 40),
        (0, -1, 1, 800),
    ] {
        let p = json!({"kohaku_params": {"steps": 800, "grad_acc": grad_acc, "saves": saves}});
        let (_, cfg) = kohaku_configs(&p, &k);
        assert!(cfg.contains(&format!("GRAD_ACC = {expected_acc}\n")));
        assert!(cfg.contains(&format!("SAVE_EVERY = {expected_every}\n")));
    }
}

#[test]
fn kohaku_epochs_from_checkpoints_only() {
    let files = vec!["xk/checkpoints/step_00000400/export/xk-comfy.safetensors".into(),
                     "xk/checkpoints/step_00000200/export/xk-comfy.safetensors".into(),
                     "xk/export/xk-comfy.safetensors".into(),
                     "xk/checkpoints/step_00000200/adapter.safetensors".into()];
    assert_eq!(kohaku_epoch_names(&files), vec![(1, 200, files[1].clone()), (2, 400, files[0].clone())]);
    for step in ["1234567", "123456789", "+0000400", "00000A00"] {
        assert!(kohaku_epoch_names(&[format!("checkpoints/step_{step}/export/x-comfy.safetensors")]).is_empty());
    }
}

#[test]
fn run_names() {
    // 同一個觸發詞的兩個專案（使用者回報 sub2／sub3）：訓練機資料夾、本機檔名都不能撞
    let a = json!({"id": "t97e4fa0ef399", "name": "sub2", "trigger": "xk", "run": {"run_no": 1}});
    let b = json!({"id": "t677f0b36c888", "name": "sub3", "trigger": "xk", "run": {"run_no": 1}});
    assert_eq!(job_name(&a), "t97e4fa0ef399_r1");
    assert_ne!(job_name(&a), job_name(&b));
    assert_eq!(saved_lora_name(&a, 1), "xk_97e4fa_r1");
    assert_eq!(saved_lora_name(&a, 3), "xk_97e4fa_r3");
    assert_ne!(saved_lora_name(&a, 1), saved_lora_name(&b, 1));
    // 沒有輪次的舊紀錄沿用觸發詞（接回升級前送出的遠端訓練）
    assert_eq!(job_name(&json!({"id": "t97e4fa0ef399", "trigger": "xk", "run": {}})), "xk");
    assert_eq!(epoch_title(&a, 2), "sub2（第 2 版）");
    assert_eq!(epoch_title(&json!({"name": "sub2", "trigger": "xk", "run": {"run_no": 2}}), 4), "sub2（第 2 輪・第 4 版）");
    // ai-toolkit 的 name 用工作名稱，不是觸發詞
    let y = toolkit_config(&a, fam("sdxl").unwrap(), "d", "o", "m", 24.0);
    assert!(y.lines().any(|l| l == "  name: \"t97e4fa0ef399_r1\""), "{y}");
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("anima_train_{name}_{}", new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn pattern(w: u32, h: u32) -> image::DynamicImage {
    // 有結構的圖：斜向色塊＋漸層，縮小後 dhash 幾乎不變
    let im = image::RgbImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
        let block = if ((fx * 4.0) as u32 + (fy * 3.0) as u32).is_multiple_of(2) { 200.0 } else { 40.0 };
        let v = (block * 0.7 + fx * 60.0 + fy * 20.0) as u8;
        image::Rgb([v, (fy * 255.0) as u8, 255 - v])
    });
    image::DynamicImage::ImageRgb8(im)
}

#[test]
fn ids_and_triggers() {
    assert!(id_ok("t0123456789ab"));
    assert!(!id_ok("../x"));
    assert!(!id_ok("t0123456789aB"));
    assert!(!id_ok("x0123456789ab"));
    assert!(id_ok(&new_id()));
    assert!(trigger_ok("jgdxstyle"));
    assert!(trigger_ok("my_char-01"));
    assert!(!trigger_ok("a,b"));
    assert!(!trigger_ok("x"));
    assert!(!trigger_ok("has space"));
    assert!(!trigger_ok(&"a".repeat(33)));
    let t = suggest_trigger("小克 Xiaoke!", "style", 7);
    assert!(trigger_ok(&t), "{t}");
    assert!(t.starts_with("xiaoke") && t.ends_with("style"), "{t}");
    assert!(trigger_ok(&suggest_trigger("小克", "character", 0)));
}

#[test]
fn families_complete() {
    let mut seen = std::collections::HashSet::new();
    for f in FAMS {
        assert!(seen.insert(f.id), "重複的家族 {}", f.id);
        assert_eq!(fam(f.id).map(|x| x.id), Some(f.id));
        assert!(f.rank > 0 && f.lr > 0.0 && f.min_vram_gb > 0.0);
    }
    let tags: Vec<&str> = FAMS.iter().filter(|f| f.caption == Caption::Tags).map(|f| f.id).collect();
    assert_eq!(tags, ["anima", "sdxl"]);
    assert!(fam("h3").unwrap().video);
    assert!(FAMS.iter().filter(|f| f.video).count() == 1);
    for (id, base) in [("anima", "Anima"), ("qwen21", "Qwen 2.1"), ("moss", "MOSS Image"), ("krea2", "Krea 2"), ("sdxl", "SDXL 1.0"), ("h3", "MiniMax H3")] {
        assert_eq!(fam(id).unwrap().lora_sub, crate::civitai::base_subdir(base), "{id}");
    }
    assert!(fam("nope").is_none());
}

#[test]
fn project_roundtrip() {
    let d = tmp("proj");
    let mut a = new_project("我的畫風", "style", "anima", "jgdxstyle").unwrap();
    a["created"] = json!(100);
    save(&d, &a).unwrap();
    let mut b = new_project("角色", "character", "sdxl", "xkchr").unwrap();
    b["created"] = json!(200);
    save(&d, &b).unwrap();
    assert_eq!(load(&d, a["id"].as_str().unwrap()).unwrap(), a);
    let l = list(&d);
    assert_eq!(l.len(), 2);
    assert_eq!(l[0]["id"], b["id"]);
    assert!(load(&d, "../x").is_err());
    assert!(new_project("x", "style", "anima", "a,b").is_err());
    assert!(new_project("x", "weird", "anima", "abc").is_err());
    assert!(new_project("x", "style", "nope", "abc").is_err());
    assert!(new_project("  ", "style", "anima", "abc").is_err());
    assert_eq!(new_project("v", "style", "h3", "abcd").unwrap()["media"], "video");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn auto_params_match_history() {
    let a = fam("anima").unwrap();
    let p = auto_params(a, "style", 62, "std");
    assert_eq!(p["steps"], 1250);
    assert_eq!(p["epochs"], 5);
    assert_eq!(p["flip"], true);
    assert_eq!(p["rank"], a.rank);
    assert_eq!(p["alpha"], a.rank);
    assert!(p["why"].as_str().unwrap().contains("62"));
    let p = auto_params(a, "style", 232, "std");
    assert_eq!(p["steps"], 4650);
    assert_eq!(p["epochs"], 10);
    let p = auto_params(a, "character", 20, "std");
    assert_eq!(p["steps"], 600);
    assert_eq!(p["flip"], false);
    assert_eq!(auto_params(a, "style", 5, "std")["steps"], 500);
    assert_eq!(auto_params(a, "style", 1000, "full")["steps"], 6000);
    assert_eq!(auto_params(a, "style", 100, "light")["steps"], 1200);
    assert_eq!(auto_params(a, "style", 100, "std")["epochs"], 8);
    let h = fam("h3").unwrap();
    assert_eq!(auto_params(h, "style", 5, "std")["steps"], 1000);
    assert_eq!(auto_params(h, "style", 1000, "full")["steps"], 8000);
    assert_eq!(auto_params(h, "style", 30, "std")["flip"], false);
}

#[test]
fn fit_size_rules() {
    assert_eq!(fit_size(2048, 2048, TARGET_PX), (1024, 1024));
    assert_eq!(fit_size(800, 600, TARGET_PX), (768, 576));
    let (w, h) = fit_size(4000, 1000, TARGET_PX);
    assert!(u64::from(w) * u64::from(h) <= TARGET_PX && w % 64 == 0 && h % 64 == 0 && w > h, "{w}x{h}");
    assert_eq!(fit_size(30, 20, TARGET_PX), (64, 64));
}

#[test]
fn dupes_found() {
    let big = pattern(512, 384);
    let small = big.resize_exact(256, 192, image::imageops::FilterType::Triangle);
    let other = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(256, 256, |x, _| image::Rgb([255 - x as u8, 0, 0])));
    let grad = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(256, 256, |x, _| image::Rgb([x as u8, 0, 0])));
    let hs = vec![
        ("a".to_string(), dhash(&big)),
        ("b".to_string(), dhash(&small)),
        ("c".to_string(), dhash(&other)),
        ("d".to_string(), dhash(&grad)),
    ];
    assert_eq!(near_dupes(&hs, 6), vec![("a".to_string(), "b".to_string())]);
}

#[test]
fn import_handles_bad_files() {
    let d = tmp("imp");
    let out = d.join("images");
    let txt = d.join("fake.png");
    std::fs::write(&txt, "not an image").unwrap();
    assert!(import_image(&txt, &out, 1).is_err());
    let empty = d.join("empty.png");
    std::fs::write(&empty, b"").unwrap();
    assert!(import_image(&empty, &out, 1).is_err());
    let zh = d.join("中文 檔名 (1).png");
    pattern(300, 200).save(&zh).unwrap();
    let r = import_image(&zh, &out, 1).unwrap();
    assert_eq!(r["file"], "0001.png");
    assert_eq!((r["src_w"].as_u64(), r["src_h"].as_u64()), (Some(300), Some(200)));
    assert_eq!((r["w"].as_u64(), r["h"].as_u64()), (Some(256), Some(192)));
    assert_eq!(r["small"], true);
    assert_eq!(r["src_name"], "中文 檔名 (1).png");
    assert_eq!(r["hash"].as_str().unwrap().len(), 16);
    let saved = image::open(out.join("0001.png")).unwrap();
    assert_eq!((saved.width(), saved.height()), (256, 192));
    // 透明底要鋪白，不能變黑
    let alpha = d.join("alpha.png");
    image::RgbaImage::from_pixel(128, 128, image::Rgba([0, 0, 0, 0])).save(&alpha).unwrap();
    let r = import_image(&alpha, &out, 2).unwrap();
    let px = image::open(out.join(r["file"].as_str().unwrap())).unwrap().to_rgb8();
    assert_eq!(px.get_pixel(10, 10).0, [255, 255, 255]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn report_warns() {
    let items: Vec<Value> = (0..5)
        .map(|i| json!({"file": format!("{i:04}.png"), "w": 1024, "h": 1024, "small": i == 0, "hash": format!("{:016x}", (i as u64) * 0x0101_0101_0101_0101 * 37)}))
        .collect();
    let r = dataset_report(&items, "character");
    assert_eq!(r["count"], 5);
    assert_eq!(r["small"], 1);
    assert_eq!(r["buckets"]["1:1"], 5);
    let w: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(w.iter().any(|x| x.contains("太少")), "{w:?}");
    assert!(w.iter().any(|x| x.contains("偏小")), "{w:?}");
    // 勾掉的不算
    let mut items2 = items.clone();
    items2[0]["off"] = json!(true);
    let r = dataset_report(&items2, "character");
    assert_eq!(r["count"], 4);
    assert_eq!(r["small"], 0);
    // 重複的要列出來
    let mut items3 = items.clone();
    items3[1]["hash"] = items3[2]["hash"].clone();
    let r = dataset_report(&items3, "character");
    assert_eq!(r["dupes"], json!([["0001.png", "0002.png"]]));
}

#[test]
fn trigger_goes_first_once() {
    assert_eq!(with_trigger("1girl, solo, jgdxstyle, smile", "jgdxstyle", true), "jgdxstyle, 1girl, solo, smile");
    assert_eq!(with_trigger("1girl, solo", "jgdxstyle", true), "jgdxstyle, 1girl, solo");
    assert_eq!(with_trigger("", "jgdxstyle", true), "jgdxstyle");
    assert_eq!(with_trigger("A woman walks.", "xkchr", false), "xkchr, A woman walks.");
    assert_eq!(with_trigger("xkchr, A woman walks.", "xkchr", false), "xkchr, A woman walks.");
    assert_eq!(with_trigger("  ", "xkchr", false), "xkchr");
}

#[test]
fn fixed_traits_only_appearance() {
    let caps: Vec<Vec<String>> = (0..10)
        .map(|i| {
            let mut v = vec!["1girl".to_string()];
            if i < 9 {
                v.push("blue_hair".into());
            }
            if i < 3 {
                v.push("smile".into());
            }
            if i < 5 {
                v.push("red eyes".into());
            }
            v
        })
        .collect();
    let r = fixed_traits(&caps, 0.8);
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!(r[0].0, "blue hair");
    assert!((r[0].1 - 0.9).abs() < 1e-9);
    assert!(fixed_traits(&[], 0.8).is_empty());
}

#[test]
fn drop_keeps_others() {
    assert_eq!(drop_tags("xk, 1girl, blue hair, smile, red_eyes", &["Blue_Hair".to_string(), "red eyes".to_string()]), "xk, 1girl, smile");
    assert_eq!(drop_tags("a, b", &[]), "a, b");
}

#[test]
fn style_noise_words() {
    for t in ["masterpiece", "best quality", "score_9", "year 2024", "newest", "@someone", "watercolor (medium)", "signature", "anime coloring", "absurdres"] {
        assert!(style_noise(t), "{t}");
    }
    for t in ["1girl", "blue hair", "smile", "outdoors"] {
        assert!(!style_noise(t), "{t}");
    }
}

#[test]
fn samples_start_with_trigger() {
    for f in FAMS {
        for kind in KINDS {
            let s = sample_prompts(f, kind, "xktrig");
            assert_eq!(s.len(), 4, "{} {kind}", f.id);
            assert!(s.iter().all(|x| x.starts_with("xktrig, ")), "{s:?}");
            let uniq: std::collections::HashSet<&String> = s.iter().collect();
            assert_eq!(uniq.len(), 4);
        }
    }
    // tag 家族給 tag（沒有句點），句子家族給句子
    assert!(!sample_prompts(fam("anima").unwrap(), "style", "x1").iter().any(|s| s.contains('.')));
    assert!(sample_prompts(fam("qwen21").unwrap(), "style", "x1").iter().all(|s| s.contains(' ')));
}

fn proj(family: &str, images: usize) -> Value {
    let mut p = new_project("測試", "style", family, "jgdxstyle").unwrap();
    let f = fam(family).unwrap();
    p["params"] = auto_params(f, "style", images, "std");
    p["samples"] = json!(sample_prompts(f, "style", "jgdxstyle"));
    p
}

#[test]
fn config_has_everything() {
    let s = fam("sdxl").unwrap();
    let y = toolkit_config(&proj("sdxl", 62), s, "D:\\x\\data", "D:\\x\\out", "D:\\m\\sdxl.safetensors", 24.0);
    for want in [
        "job: extension",
        "type: \"sd_trainer\"",
        "name: \"jgdxstyle\"",
        "arch: \"sdxl\"",
        "steps: 1250",
        "save_every: 250",
        "sample_every: 250",
        "max_step_saves_to_keep: 5",
        "folder_path: \"D:\\\\x\\\\data\"",
        "training_folder: \"D:\\\\x\\\\out\"",
        "name_or_path: \"D:\\\\m\\\\sdxl.safetensors\"",
        "noise_scheduler: \"ddpm\"",
        "caption_ext: \"txt\"",
        "caption_dropout_rate: 0.05",
        "lr: 0.0001",
        "optimizer: \"adamw8bit\"",
        "flip_x: true",
        "skip_first_sample: true",
        "- \"jgdxstyle, ",
    ] {
        assert!(y.contains(want), "少了 {want}\n{y}");
    }
    assert!(!y.contains("low_vram: true"), "{y}");
    assert!(!y.contains("quantize: true"), "SDXL 不量化\n{y}");
    assert!(!y.contains('\t'));

    let q = fam("qwen21").unwrap();
    let y = toolkit_config(&proj("qwen21", 100), q, "/w/data", "/w/out", q.base_hint, 24.0);
    for want in ["noise_scheduler: \"flowmatch\"", "linear: 32", "linear_alpha: 32", "arch: \"qwen_image_2\"", "assistant_lora_path: \"ostris/qwen_image_2_turbo_training_adapter", "quantize: true", "qtype: \"convrot8\"", "turbo: true", "timestep_type: \"shift\""] {
        assert!(y.contains(want), "少了 {want}\n{y}");
    }
    assert!(toolkit_config(&proj("sdxl", 62), s, "d", "o", "m", 8.0).contains("low_vram: true"));
    let h = fam("h3").unwrap();
    let y = toolkit_config(&proj("h3", 40), h, "/w/data", "/w/out", h.base_hint, 48.0);
    for want in ["arch: \"minimax_h3\"", "num_frames: 39", "do_audio: true", "fps: 24", "linear: 16"] {
        assert!(y.contains(want), "少了 {want}\n{y}");
    }
    assert!(!y.contains("flip_x: true"));
}

#[test]
fn config_escapes_quotes() {
    let s = fam("sdxl").unwrap();
    let mut p = proj("sdxl", 62);
    p["samples"] = json!(["jgdxstyle, a sign that says \"hi\"\nsecond line"]);
    let y = toolkit_config(&p, s, "d", "o", "m", 24.0);
    assert!(y.contains("- \"jgdxstyle, a sign that says \\\"hi\\\" second line\""), "{y}");
}

fn scored(v: &[(&str, f64)]) -> Vec<(String, f64)> {
    v.iter().map(|(t, s)| (t.to_string(), *s)).collect()
}

#[test]
fn tags_caption_by_kind() {
    let general = scored(&[("smile", 0.95), ("1girl", 0.9), ("blue hair", 0.9), ("signature", 0.8), ("anime coloring", 0.7), ("masterpiece", 0.6), ("outdoors", 0.5)]);
    let chars = scored(&[("hu tao \\(genshin impact\\)", 0.9)]);
    // 畫風：內容照實寫（角色名也留）、畫風／品質／雜訊拿掉、括號還原
    assert_eq!(tags_caption(&general, &chars, "style"), "1girl, smile, blue hair, outdoors, hu tao (genshin impact)");
    // 角色：角色名交給觸發詞，不寫
    assert_eq!(tags_caption(&general, &chars, "character"), "1girl, smile, blue hair, anime coloring, outdoors");
    assert_eq!(tags_caption(&[], &[], "style"), "");
}

#[test]
fn caption_system_by_kind() {
    assert!(caption_system("character", false).contains("hair"));
    assert!(caption_system("style", false).contains("art style"));
    assert!(caption_system("style", true).contains("motion"));
    assert!(!caption_system("concept", false).contains("motion"));
}

#[test]
fn toolkit_reserves_last_version_for_final_save() {
    for (steps, epochs, every, count) in [(1650, 8, 207, 8), (1600, 8, 200, 8), (501, 1, 501, 1), (100, 30, 4, 25)] {
        let p = json!({"id":"t1234567890ab", "trigger":"test", "params":{"steps":steps,"epochs":epochs},"samples":["test"]});
        let f = fam("qwen21").unwrap();
        let cfg = toolkit_config(&p, f, "/data", "/out", "model", 16.0);
        for key in ["save_every", "sample_every"] {
            assert!(cfg.lines().any(|line| line.trim() == format!("{key}: {every}")));
        }
        assert_eq!((steps - 1) / every + 1, count);
        assert!(execution_summary(&p, f, 16.0, "toolkit").iter().any(|s| s.contains(&format!("每 {every} 步存一版（共 {count} 版）"))));
    }
}

#[test]
fn epoch_names_sorted() {
    let files: Vec<String> = ["x/x.safetensors", "x/x_000000500.safetensors", "x/optimizer.pt", "x/x_000000250.safetensors", "x/samples/a.jpg", "y/y_000000100.safetensors", "x/xx_000000100.safetensors"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(
        epoch_names(&files, "x"),
        vec![(1, "x/x_000000250.safetensors".to_string()), (2, "x/x_000000500.safetensors".to_string()), (3, "x/x.safetensors".to_string())]
    );
    assert!(epoch_names(&files, "nope").is_empty());
    assert_eq!(sample_step("x/samples/1731200000__000000250_2.jpg"), Some((250, 2)));
    assert_eq!(sample_step("x/samples/readme.txt"), None);
}

#[test]
fn estimate_is_rough_but_sane() {
    let q = fam("qwen21").unwrap();
    let (hours, usd) = estimate(q, 3000, 0.7);
    // 3000 步 × 3.5 秒 ＋ 開機裝環境 15 分 ≈ 3.17 小時
    assert!((hours - 3.1667).abs() < 0.01, "{hours}");
    assert!((usd - hours * 0.7).abs() < 1e-9);
    assert!(estimate(fam("sdxl").unwrap(), 500, 0.3).0 < 0.5);
}

#[test]
fn civitai_body_matches_old_script() {
    let mut p = new_project("我的畫風", "style", "anima", "jgdxstyle").unwrap();
    p["params"] = json!({"steps": 1500, "epochs": 5});
    let items = vec![("urn:air:other:other:civitai-r2:civitai-prod-settled@a.png".to_string(), "jgdxstyle, 1girl".to_string())];
    let b = civitai_body(&p, fam("anima").unwrap(), &items);
    // 跟舊站 tools\civitai_train.py 的 body() 同一組輸入：只有 tags 的第一個從 anima-ui 換成 paintdeck
    assert_eq!(
        b,
        json!({"tags": ["paintdeck", "jgdxstyle"], "steps": [{"$type": "training", "input": {
            "engine": "ai-toolkit", "ecosystem": "anima", "steps": 1500, "epochs": 5,
            "trainingData": {"type": "blobs", "items": [{"air": "urn:air:other:other:civitai-r2:civitai-prod-settled@a.png", "caption": "jgdxstyle, 1girl"}]}}}]})
    );
    assert_eq!(civitai_body(&p, fam("moss").unwrap(), &items)["steps"][0]["input"]["ecosystem"], "mossImage");
}

#[test]
fn compare_jobs_with_baseline() {
    assert_eq!(compare_jobs(&[2], &[0.8], 42, true), vec![(0,0.0,42), (2,0.8,42)]);
}

#[test]
fn compare_jobs_cross_product_same_seed() {
    let j = compare_jobs(&[2, 5], &[0.6, 1.0], 42, false);
    assert_eq!(j, vec![(2, 0.6, 42), (2, 1.0, 42), (5, 0.6, 42), (5, 1.0, 42)]);
    assert!(compare_jobs(&[], &[1.0], 1, false).is_empty());
}

#[test]
fn compare_block_catches_silent_lora_drop() {
    let sdxl = fam("sdxl").unwrap();
    // 家族對得上：放行
    assert_eq!(compare_block(sdxl, "sdxl", "sdxl", false), None);
    // 生成頁選的是別家模型：LoRA 會被生圖流程略過，要先講
    let e = compare_block(sdxl, "anima", "sdxl", false).unwrap();
    assert!(e.contains("SDXL") && e.contains("生成頁"), "{e}");
    // 模型對、LoRA 檔頭卻被認成別家（或認不出來）：一樣會被略過
    let e = compare_block(sdxl, "sdxl", "other", false).unwrap();
    assert!(e.contains("LoRA"), "{e}");
    // 生成頁選的是匯入的工作流組：生圖流程不照家族篩，放行
    assert_eq!(compare_block(sdxl, "other", "other", true), None);
    // 影片家族沒有生圖對照表
    let e = compare_block(fam("h3").unwrap(), "other", "other", false).unwrap();
    assert!(e.contains("影片"), "{e}");
}

#[test]
fn stale_runs_are_marked() {
    let mk = |target: &str, state: &str, remote: Value| json!({"run": {"target": target, "state": state, "remote": remote}});
    // 本機：繪匣重開後小幫手已經不在 → 中斷
    let mut p = mk("local", "running", Value::Null);
    fix_stale(&mut p, false);
    assert_eq!(p["run"]["state"], "interrupted");
    let mut p = mk("remote", "running", Value::Null);
    fix_stale(&mut p, false);
    assert_eq!(p["run"]["state"], "interrupted");
    // SSH：小幫手斷線後仍在主機上跑，要能接回或停掉
    let mut p = mk("ssh", "running", Value::Null);
    fix_stale(&mut p, false);
    assert_eq!(p["run"]["state"], "detached");
    // 真的還在跑就不動
    let mut p = mk("local", "running", Value::Null);
    fix_stale(&mut p, true);
    assert_eq!(p["run"]["state"], "running");
    // 雲端／C 站：外面還在跑，標成可以接回去
    for (t, r) in [("runpod", json!({"pod": "abc"})), ("civitai", json!({"workflow": "w1"}))] {
        let mut p = mk(t, "starting", r);
        fix_stale(&mut p, false);
        assert_eq!(p["run"]["state"], "detached", "{t}");
    }
    // 沒留下遠端編號的就是中斷
    let mut p = mk("runpod", "starting", Value::Null);
    fix_stale(&mut p, false);
    assert_eq!(p["run"]["state"], "interrupted");
    // 已經結束的、沒跑過的不動
    let mut p = mk("local", "done", Value::Null);
    fix_stale(&mut p, false);
    assert_eq!(p["run"]["state"], "done");
    let mut p = json!({"run": null});
    fix_stale(&mut p, false);
    assert_eq!(p["run"], Value::Null);
}

#[test]
fn ssh_boot_uses_its_folder_and_private_token() {
    let s = boot_script(38200, "/home/player/train", "test_run", "auto", Some(("/opt/kit", "/usr/bin/python3")));
    assert!(s.contains("/home/player/train/token") && s.contains("--host 127.0.0.1 --port 38200"));
    assert!(s.contains("--work /home/player/train/work/test_run"));
    assert!(!s.contains("/workspace") && !s.contains("--token") && !s.contains("TRAIN_AGENT_B64"));
}

#[test]
fn boot_script_has_pinned_commit_and_port() {
    let s = boot_script(8000, "/workspace", "test", "cn", None);
    for expected in [TOOLKIT_COMMIT, "--port 8000", "--retry 5", "--system-site-packages", "-m manager install", CUDA_GATE.0, "UV_PYTHON_INSTALL_MIRROR", "HF_ENDPOINT"] {
        assert!(s.contains(expected), "{expected}");
    }
    assert!(!s.contains('\r'));
}

#[test]
fn import_image_applies_exif_orientation_and_mask() {
    let dir = std::env::temp_dir().join(format!("anima_train_exif_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let src_dir = dir.join("src");
    let dst_dir = dir.join("dst");
    std::fs::create_dir_all(&src_dir).unwrap();

    let mut raw_jpg = Vec::new();
    let img = image::RgbImage::from_pixel(160, 80, image::Rgb([200, 100, 50]));
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut raw_jpg), image::ImageFormat::Jpeg)
        .unwrap();
    let exif_segment: [u8; 36] = [
        0xFF, 0xE1, 0x00, 0x22,
        b'E', b'x', b'i', b'f', 0x00, 0x00,
        b'M', b'M', 0x00, 0x2A, 0x00, 0x00, 0x00, 0x08,
        0x00, 0x01,
        0x01, 0x12, 0x00, 0x03, 0x00, 0x00, 0x00, 0x01, 0x00, 0x06, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00,
    ];
    let mut with_exif = Vec::with_capacity(raw_jpg.len() + exif_segment.len());
    with_exif.extend_from_slice(&raw_jpg[..2]);
    with_exif.extend_from_slice(&exif_segment);
    with_exif.extend_from_slice(&raw_jpg[2..]);

    let src_jpg = src_dir.join("photo.jpg");
    std::fs::write(&src_jpg, &with_exif).unwrap();
    image::GrayImage::from_pixel(160, 80, image::Luma([255])).save(src_dir.join("photo.mask.png")).unwrap();

    let meta = import_image(&src_jpg, &dst_dir, 1).unwrap();
    assert_eq!(meta["src_w"], 80);
    assert_eq!(meta["src_h"], 160);
    assert!(meta["h"].as_u64().unwrap() > meta["w"].as_u64().unwrap());
    assert!(dst_dir.join("0001.mask.png").is_file());
    let out_mask = image::open(dst_dir.join("0001.mask.png")).unwrap();
    assert_eq!(u64::from(out_mask.width()), meta["w"].as_u64().unwrap());
    assert_eq!(u64::from(out_mask.height()), meta["h"].as_u64().unwrap());

    // 遮罩目的地無法寫入時，已存的原圖必須一併回滾清掉，不留孤兒檔
    let blocked_dir = dir.join("blocked");
    std::fs::create_dir_all(blocked_dir.join("0001.mask.png")).unwrap();
    assert!(import_image(&src_jpg, &blocked_dir, 1).is_err());
    assert!(!blocked_dir.join("0001.png").exists());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn smoke_level_pretrained_lora_and_watermark_tags() {
    let f = fam("anima").unwrap();
    let ap = auto_params(f, "style", 30, "smoke");
    assert_eq!(ap["steps"], 100);
    assert_eq!(ap["epochs"], 1);

    let p = json!({
        "id": "t1234567890ab",
        "trigger": "mychar",
        "params": {"steps": 500, "epochs": 2, "pretrained_lora_path": "F:/AI/prev.safetensors"},
        "samples": ["mychar, standing"],
    });
    let cfg = toolkit_config(&p, f, "/data", "/out", "anima-base", 16.0);
    assert_eq!(cfg.matches("pretrained_lora_path:").count(), 1);
    assert!(cfg.contains(r#"pretrained_lora_path: "F:/AI/prev.safetensors""#));
    let kp = kohaku_auto_params("style", 30, "smoke");
    assert_eq!(kp["steps"], 100);
    assert_eq!(kp["saves"], 1);
    let sum = execution_summary(&p, f, 16.0, "toolkit");
    assert!(sum.iter().any(|s| s.contains("追加訓練起點")));

    let wm = watermark_tags(&[("1girl".into(), 0.9), ("watermark".into(), 0.8), ("english_text".into(), 0.7)]);
    assert_eq!(wm, vec!["watermark", "english_text"]);
}
