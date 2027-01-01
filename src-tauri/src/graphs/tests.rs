use super::*;
use super::builder::user_shift;
use super::edits::{OUTPAINT_HINT, SNAP_MODES};

/// 生成頁「進階」：shift、VAE 只套在選的那個家族；沒給就跟以前一模一樣
#[test]
fn advanced_shift_and_vae() {
    let dir = std::env::temp_dir();
    let base = |fam: &str, model: &str, extra: Value| {
        let mut p = json!({"mode": "txt2img", "family": fam, "model": model, "prompt": "a cat", "negative": "",
                           "seed": 1, "width": 1024, "height": 1024, "steps": 20, "cfg": 4, "sampler": "euler", "scheduler": "simple"});
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        build(&p, &dir, 0).unwrap().0
    };
    let by = |n: &Map<String, Value>, c: &str| n.values().filter(|v| v["class_type"] == c).cloned().collect::<Vec<_>>();
    // 沒給：Anima 不接 ModelSampling，VAE 照預設
    let n = base("anima", "anima.safetensors", json!({}));
    assert!(by(&n, "ModelSamplingAuraFlow").is_empty());
    assert_eq!(by(&n, "VAELoader")[0]["inputs"]["vae_name"], VAE);
    // 給了：接 AuraFlow、換 VAE
    let n = base("anima", "anima.safetensors", json!({"shift": 4.5, "vae": "my_vae.safetensors"}));
    assert_eq!(by(&n, "ModelSamplingAuraFlow")[0]["inputs"]["shift"], 4.5);
    assert_eq!(by(&n, "VAELoader")[0]["inputs"]["vae_name"], "my_vae.safetensors");
    // MOSS：換掉預設的 5；0、負數、空白＝預設
    let n = base("moss", "moss_image_sft_int8_convrot.safetensors", json!({"shift": 3.0}));
    assert_eq!(by(&n, "ModelSamplingAuraFlow")[0]["inputs"]["shift"], 3.0);
    let n = base("moss", "moss_image_sft_int8_convrot.safetensors", json!({"shift": 0}));
    assert_eq!(by(&n, "ModelSamplingAuraFlow")[0]["inputs"]["shift"], 5.0);
    // SDXL：shift 不接；指定 VAE 時不用 checkpoint 裡的
    let n = base("sdxl", "x.safetensors", json!({"shift": 3.0, "vae": "sdxl_vae.safetensors"}));
    assert!(by(&n, "ModelSamplingAuraFlow").is_empty());
    assert_eq!(by(&n, "VAELoader")[0]["inputs"]["vae_name"], "sdxl_vae.safetensors");
    let dec = by(&n, "VAEDecode");
    let vl = n.iter().find(|(_, v)| v["class_type"] == "VAELoader").unwrap().0;
    assert_eq!(dec[0]["inputs"]["vae"][0], json!(vl));
    // 中途換家族（一鍵脫衣先 Qwen 再 Anima）：換過去的那段照家族預設
    let mut g = Graph::new("anima");
    g.vae_name = Some("my_vae.safetensors".into());
    g.switch_family("qwen21");
    let v = g.vae();
    assert_eq!(g.nodes[v[0].as_str().unwrap()]["inputs"]["vae_name"], QWEN21_VAE);
    assert!(user_shift(&g, &json!({"shift": 3.0})).is_none());
}

#[test]
fn moss_txt2img_graph() {
    let dir = std::env::temp_dir();
    let p = json!({"mode": "txt2img", "family": "moss", "model": "moss_image_sft_int8_convrot.safetensors", "prompt": "a cat", "negative": "",
                   "seed": 1, "width": 1024, "height": 1024, "steps": 50, "cfg": 3, "sampler": "euler", "scheduler": "sgm_uniform"});
    let (n, info) = build(&p, &dir, 0).unwrap();
    let by = |c: &str| n.values().find(|v| v["class_type"] == c).cloned();
    let clip = by("CLIPLoader").unwrap();
    assert_eq!(clip["inputs"]["type"], "moss_image");
    assert_eq!(clip["inputs"]["clip_name"], MOSS_TE);
    assert_eq!(by("VAELoader").unwrap()["inputs"]["vae_name"], MOSS_VAE);
    assert!(by("EmptyFlux2LatentImage").is_some() && by("EmptyLatentImage").is_none());
    assert_eq!(by("ModelSamplingAuraFlow").unwrap()["inputs"]["shift"], 5.0);
    assert!(by("ModelSamplingSD3").is_none());
    assert_eq!(by("SkipLayerGuidanceDiTSimple").unwrap()["inputs"]["single_layers"], "22");
    let ks = by("KSampler").unwrap();
    assert_eq!(ks["inputs"]["scheduler"], "sgm_uniform");
    assert_eq!(info["family"], "moss");
    // CFG 1：沒有負面那一路，不接跳層
    let mut p1 = p.clone();
    p1["cfg"] = json!(1);
    let (n1, _) = build(&p1, &dir, 0).unwrap();
    assert!(!n1.values().any(|v| v["class_type"] == "SkipLayerGuidanceDiTSimple"));
    assert!(n1.values().any(|v| v["class_type"] == "ModelSamplingAuraFlow"));
    // LazyCache：CFG>1 預設接在跳層後面、KSampler 吃它；CFG 1 或 moss_cache=false 不接
    let lc = n.iter().find(|(_, v)| v["class_type"] == "LazyCache").map(|(id, _)| id.clone()).unwrap();
    assert_eq!(n[&lc]["inputs"]["reuse_threshold"], 0.2);
    assert_eq!(ks["inputs"]["model"][0], json!(lc));
    assert!(!n1.values().any(|v| v["class_type"] == "LazyCache"));
    let mut p2 = p.clone();
    p2["moss_cache"] = json!(false);
    let (n2, _) = build(&p2, &dir, 0).unwrap();
    assert!(!n2.values().any(|v| v["class_type"] == "LazyCache"));
    assert!(n2.values().any(|v| v["class_type"] == "SkipLayerGuidanceDiTSimple"));
}

fn mm_case(count: usize) -> Value {
    let refs: Vec<_> = (1..=count).map(|i| json!({"image": format!("{i}.png")})).collect();
    json!({"family":"mmimage", "model":"main.safetensors", "prompt":"change the scene",
           "mode": if count == 0 { "txt2img" } else { "multiref" }, "refs":refs, "width":2048, "height":2304})
}

#[test]
fn snapref_graph_modes_and_slots() {
    let node = json!({"input":{"optional":{"mix_roles":["STRING"]},"required":{"mode":[["Character & Style","Character","Style","Mix"]],
        "adapter":["COMBO",{"options":["snapref_v2s_fp8","snapref_v2a","snapref_v2s"]}]}}});
    let options = snapref_options(&node);
    for (id, label) in SNAP_MODES {
        for count in [1, 8] {
            let mut p = mm_case(count);
            p["family"] = json!("anima");
            p["snapref"] = json!({"mode":id, "fidelity":0.35});
            p["refs"][0]["strength"] = json!(0.0);
            resolve_snapref(p.as_object_mut().unwrap(), &options).unwrap();
            let (n, info) = build(&p, Path::new("."), 0).unwrap();
            let k = &by_class(&n, "KSampler")[0]["inputs"];
            let sn = &n[k["model"][0].as_str().unwrap()];
            assert_eq!(sn["class_type"], "SnapRefSimple");
            let s = &sn["inputs"];
            assert_eq!(s["mode"], label);
            assert_eq!(s["adapter"], "snapref_v2s");
            assert_eq!(s["fidelity"], 0.35);
            assert_eq!(s["reference"], "1.png");
            assert_eq!(s["strength"], 0.0);
            for i in 2..=8 {
                assert_eq!(s[format!("reference_{i}")], if i <= count { format!("{i}.png") } else { "none".into() });
                assert_eq!(s[format!("strength_{i}")], 1.0);
            }
            assert_eq!((&info["width"], &info["height"]), (&p["width"], &p["height"]));
        }
    }
}

#[test]
fn snapref_v3_duo_mix() {
    let node = json!({"input":{"optional":{"mix_roles":["STRING"],"two_characters":["BOOLEAN"]},
        "required":{"mode":[["Mix","Character"]],"adapter":[["snapref_v2s","snapref_v3_fp8.safetensors"]]}}});
    let caps = snapref_options(&node);
    let mut p = mm_case(3);
    p["family"] = json!("anima");
    p["snapref"] = json!({"mode":"mix","two_characters":true});
    p["refs"][1]["snap_role"] = json!("char");
    resolve_snapref(p.as_object_mut().unwrap(), &caps).unwrap();
    let (g, _) = build(&p, Path::new("."), 0).unwrap();
    let n = &by_class(&g, "SnapRefSimple")[0]["inputs"];
    assert_eq!(n["two_characters"],true);
    assert_eq!(n["mix_roles"],"char,char,style");
    p["refs"][2]["snap_role"] = json!("cs");
    assert!(build(&p, Path::new("."), 0).is_err());
    p["snapref"]["adapter"] = json!("snapref_v2s");
    assert!(resolve_snapref(p.as_object_mut().unwrap(), &caps).is_err());
}

#[test]
fn snapref_missing_capabilities() {
    let mut p = Map::new();
    assert!(resolve_snapref(&mut p, &snapref_options(&Value::Null)).unwrap_err().0.contains("節點"));
    let mut node = json!({"input":{"required":{"adapter":[[]], "mode":[["Character"]]}}});
    assert!(resolve_snapref(&mut p, &snapref_options(&node)).unwrap_err().0.contains("權重"));
    node["input"]["required"]["adapter"] = json!([["snapref_v2a"]]);
    p.insert("snapref".into(), json!({"mode":"style"}));
    assert!(resolve_snapref(&mut p, &snapref_options(&node)).unwrap_err().0.contains("v2s"));
}

#[test]
fn qwen_multiref_still_uses_image_encoder() {
    let dir = std::env::temp_dir();
    let file = format!("aw_qwen_snapref_regression_{}.png", std::process::id());
    image::RgbImage::new(32, 64).save(dir.join(&file)).unwrap();
    let mut p = mm_case(2);
    p["family"] = json!("qwen21");
    p["refs"] = json!([{"image":file},{"image":file}]);
    let (n, _) = build(&p, &dir, 0).unwrap();
    let encoder = &by_class(&n, "TextEncodeQwenImage21")[0]["inputs"];
    assert!(encoder["images.image_1"].is_array() && encoder["images.image_2"].is_array());
    assert!(by_class(&n, "SnapRefSimple").is_empty());
    std::fs::remove_file(dir.join(file)).unwrap();
}

#[test]
fn image_gguf_changes_only_the_unet() {
    for family in ["anima", "qwen21", "moss", "krea2", "mmimage"] {
        let mut p = mm_case(0);
        p["family"] = json!(family);
        p["loras"] = json!([{"name":"style.safetensors","strength":0.7}]);
        let (mut regular, _) = build(&p, Path::new("."), 0).unwrap();
        let model = r"sub\主模型-Q5.GGUF";
        p["model"] = json!(model);
        let (gguf, _) = build(&p, Path::new("."), 0).unwrap();
        let id = regular.iter().find(|(_, n)| n["class_type"] == "UNETLoader").unwrap().0.clone();
        regular[&id]["class_type"] = json!("UnetLoaderGGUF");
        regular[&id]["inputs"] = json!({"unet_name":model});
        assert_eq!(gguf, regular, "{family} 的 LoRA、CLIP、VAE 和採樣器接線要保持不變");
    }
    let bad = json!({"model":"sdxl.gguf","family":"sdxl"});
    assert!(build(&bad, Path::new("."), 0).is_err());
}

#[test]
fn mmimage_txt2img_graph() {
    let (n, _) = build(&mm_case(0), Path::new("."), 0).unwrap();
    let input = |c| by_class(&n, c)[0]["inputs"].clone();
    assert_eq!(input("UNETLoader")["unet_name"], "main.safetensors");
    assert_eq!(input("VAELoader")["vae_name"], "minimax_h3_image_vae_fp16.safetensors");
    assert_eq!(input("CLIPLoader")["type"], "minimax");
    assert_eq!(input("CLIPLoader")["clip_name"], crate::h3::TE);
    let c = input("MiniMaxH3ImageConditioning");
    assert_eq!((&c["width"], &c["height"]), (&json!(2048), &json!(2304)));
    assert!(c.get("images.image_1").is_none());
    let k = input("KSampler");
    assert_eq!((&k["steps"], &k["cfg"], &k["denoise"]), (&json!(6), &json!(1.0), &json!(1.0)));
    assert_eq!((&k["sampler_name"], &k["scheduler"]), (&json!("euler"), &json!("simple")));
    assert_eq!(n[k["negative"][0].as_str().unwrap()]["class_type"], "ConditioningZeroOut");
    assert_eq!(input("ConditioningZeroOut")["conditioning"], k["positive"]);
}

#[test]
fn mmimage_multiref_16() {
    let (n, _) = build(&mm_case(16), Path::new("."), 0).unwrap();
    let c = &by_class(&n, "MiniMaxH3ImageConditioning")[0]["inputs"];
    for i in 1..=16 {
        let mut node = &n[c[format!("images.image_{i}")][0].as_str().unwrap()];
        if i == 1 {
            for (k, v) in [("resize_type.multiple", 32), ("resize_type.megapixels", 4)] {
                assert_eq!(node["class_type"], "ResizeImageMaskNode");
                assert_eq!(node["inputs"][k], v);
                node = &n[node["inputs"]["input"][0].as_str().unwrap()];
            }
        }
        assert_eq!(node["inputs"]["image"], format!("{i}.png"));
    }
}

#[test]
fn mmimage_refs_over_limit() {
    assert!(build(&mm_case(17), Path::new("."), 0).unwrap_err().0.contains("16"));
}

#[test]
fn mmimage_pe_on() {
    for count in [0, 3] {
        let mut p = mm_case(count);
        p["mm_pe"] = json!("pe.safetensors");
        let (n, _) = build(&p, Path::new("."), 0).unwrap();
        let c = &by_class(&n, "MiniMaxH3ImageConditioning")[0]["inputs"];
        let extract = &n[c["prompt"][0].as_str().unwrap()];
        assert_eq!(extract["class_type"], "JsonExtractString");
        assert_eq!(extract["inputs"]["key"], "expanded_caption");
        let gen = &n[extract["inputs"]["json_string"][0].as_str().unwrap()];
        assert_eq!(gen["class_type"], "TextGenerateV2");
        assert_eq!(n[gen["inputs"]["clip"][0].as_str().unwrap()]["inputs"]["clip_name"], "pe.safetensors");
        for i in 1..=count {
            assert_eq!(gen["inputs"][format!("images.image{i}")], c[format!("images.image_{i}")]);
        }
    }
}

#[test]
fn mmimage_tiled_decode() {
    let mut p = mm_case(0);
    let (plain, _) = build(&p, Path::new("."), 0).unwrap();
    assert_eq!(by_class(&plain, "VAEDecode").len(), 1);
    p["vae_tiled"] = json!(512);
    let (n, _) = build(&p, Path::new("."), 0).unwrap();
    assert_eq!(by_class(&n, "VAEDecodeTiled")[0]["inputs"]["tile_size"], 512);
}

#[test]
fn krea2_txt2img_graph() {
    // 照 ComfyUI 內建範本 Text to Image (Krea-2 Turbo)：CLIPLoader type krea2、qwen_image_vae、負面＝ConditioningZeroOut、KSampler 8 步 CFG 1
    let dir = std::env::temp_dir();
    let p = json!({"mode": "txt2img", "family": "krea2", "model": "krea2_turbo_int8_convrot.safetensors", "prompt": "a cat", "negative": "blurry",
                   "seed": 1, "width": 1024, "height": 1024, "steps": 8, "cfg": 1, "sampler": "euler", "scheduler": "simple",
                   "loras": [{"name": "krea2_darkbrush.safetensors", "strength": 0.8}]});
    let (n, info) = build(&p, &dir, 0).unwrap();
    let by = |n: &Map<String, Value>, c: &str| n.values().filter(|v| v["class_type"] == c).cloned().collect::<Vec<_>>();
    let clip = &by(&n, "CLIPLoader")[0];
    assert_eq!((clip["inputs"]["type"].clone(), clip["inputs"]["clip_name"].clone()), (json!("krea2"), json!(KREA2_TE)));
    assert_eq!(by(&n, "VAELoader")[0]["inputs"]["vae_name"], VAE);
    assert_eq!(by(&n, "EmptyLatentImage").len(), 1);
    let zero = &by(&n, "ConditioningZeroOut");
    assert_eq!(zero.len(), 1);
    assert_eq!(by(&n, "CLIPTextEncode").len(), 1, "CFG 1 不用編碼負面詞");
    let ks = &by(&n, "KSampler")[0]["inputs"];
    assert_eq!((ks["steps"].clone(), ks["cfg"].clone(), ks["scheduler"].clone()), (json!(8), json!(1.0), json!("simple")));
    assert_eq!(n[ks["negative"][0].as_str().unwrap()]["class_type"], "ConditioningZeroOut");
    assert_eq!(by(&n, "LoraLoaderModelOnly")[0]["inputs"]["lora_name"], "krea2_darkbrush.safetensors");
    assert!(by(&n, "ModelSamplingAuraFlow").is_empty() && by(&n, "AnimaLLLiteApply").is_empty());
    assert_eq!(info["family"], "krea2");
    // Raw（CFG > 1）：負面詞照常編碼
    let mut raw = p.clone();
    raw["cfg"] = json!(4);
    let (n2, _) = build(&raw, &dir, 0).unwrap();
    assert!(by(&n2, "ConditioningZeroOut").is_empty());
    assert_eq!(by(&n2, "CLIPTextEncode").len(), 2);
}

#[test]
fn advanced_encoder_routes() {
    let dir = std::env::temp_dir();
    let mut p = json!({"family":"anima","mode":"txt2img","model":"a","width":768,"height":1024,
        "steps":20,"cfg":5,"seed":1,"clip_name":"sub/test.safetensors","vae":"v.safetensors"});
    for family in ["anima", "moss", "qwen21", "krea2"] {
        p["family"] = json!(family);
        let (n, _) = build(&p, &dir, 0).unwrap();
        assert_eq!(by_class(&n, "CLIPLoader")[0]["inputs"]["clip_name"], p["clip_name"]);
        assert_eq!(by_class(&n, "VAELoader")[0]["inputs"]["vae_name"], p["vae"]);
    }
    p["family"] = json!("sdxl");
    assert!(build(&p, &dir, 0).is_err());
    p["clip_name2"] = json!("g.safetensors");
    p["clip_skip"] = json!(3);
    p["loras"] = json!([{"name":"a","strength":0,"strength_clip":0.4}]);
    p["hires"] = json!({"enabled":true,"steps":11,"cfg":2.5});
    let (n, _) = build(&p, &dir, 0).unwrap();
    let layer = &by_class(&n, "CLIPSetLastLayer")[0]["inputs"];
    assert_eq!(layer["stop_at_clip_layer"], -3);
    let lo = &n[layer["clip"][0].as_str().unwrap()]["inputs"];
    assert_eq!(lo["strength_clip"], 0.4);
    assert_eq!(n[lo["clip"][0].as_str().unwrap()]["inputs"]["clip_name2"], "g.safetensors");
    let samplers = by_class(&n,"KSampler");
    assert!(samplers.iter().any(|v| v["inputs"]["steps"] == 11 && v["inputs"]["cfg"] == 2.5));
    assert!(samplers.iter().any(|v| v["inputs"]["steps"] == 20 && v["inputs"]["cfg"] == 5.0));
    p["clip_skip"] = json!(13);
    assert!(build(&p, &dir, 0).is_err());
    p["clip_skip"] = Value::Null;
    p["clip_name"] = json!("../bad");
    assert!(build(&p, &dir, 0).is_err());
}

#[test]
fn sdxl_checkpoint_graphs() {
    // SDXL：CheckpointLoaderSimple 一顆給 MODEL／CLIP／VAE；LoRA 用 LoraLoader 連 CLIP 一起套；負面詞照常編碼
    let dir = play_dir("sdxl", 640, 480, &[(100, 100, 300, 300)]);
    let p = json!({"mode": "txt2img", "family": "sdxl", "model": "NoobAI-XL-v1.1.safetensors", "prompt": "1girl", "negative": SDXL_NEG,
                   "seed": 1, "width": 832, "height": 1216, "steps": 28, "cfg": 5, "sampler": "euler_ancestral", "scheduler": "normal",
                   "turbo_lora": "anima-turbo-lora-v0.2.safetensors",
                   "loras": [{"name": "a.safetensors", "strength": 0.8}, {"name": "off.safetensors", "enabled": false}, {"name": "b.safetensors", "strength": 0.5}],
                   "hires": {"enabled": true, "scale": 1.5, "denoise": 0.4}});
    let (n, info) = build(&p, &dir, 0).unwrap();
    for c in ["UNETLoader", "CLIPLoader", "VAELoader", "LoraLoaderModelOnly", "AnimaLLLiteApply"] {
        assert!(by_class(&n, c).is_empty(), "SDXL 不該有 {c}");
    }
    let ck = by_class(&n, "CheckpointLoaderSimple");
    assert_eq!(ck.len(), 1);
    assert_eq!(ck[0]["inputs"]["ckpt_name"], "NoobAI-XL-v1.1.safetensors");
    let ck_id = n.iter().find(|(_, v)| v["class_type"] == "CheckpointLoaderSimple").unwrap().0.clone();
    let lo = by_class(&n, "LoraLoader");
    assert_eq!(lo.len(), 2, "停用的 LoRA 不接");
    assert_eq!((lo[0]["inputs"]["model"].clone(), lo[0]["inputs"]["clip"].clone()), (json!([ck_id, 0]), json!([ck_id, 1])));
    assert_eq!((lo[1]["inputs"]["lora_name"].clone(), lo[1]["inputs"]["strength_clip"].clone()), (json!("b.safetensors"), json!(0.5)));
    let last = n.iter().find(|(_, v)| v["inputs"]["lora_name"] == "b.safetensors").unwrap().0.clone();
    let te = by_class(&n, "CLIPTextEncode");
    assert_eq!(te.len(), 2, "CFG 5：正負都要編碼");
    assert!(te.iter().all(|x| x["inputs"]["clip"] == json!([last, 1])), "文字編碼器要接最後一顆 LoRA 的 CLIP");
    assert!(te.iter().any(|x| x["inputs"]["text"] == SDXL_NEG));
    let ks = by_class(&n, "KSampler");
    assert_eq!(ks.len(), 2, "高解析修復第二段");
    assert!(ks.iter().all(|k| k["inputs"]["model"] == json!([last, 0])));
    assert_eq!((ks[0]["inputs"]["sampler_name"].clone(), ks[0]["inputs"]["cfg"].clone()), (json!("euler_ancestral"), json!(5.0)));
    assert!(by_class(&n, "VAEDecode").iter().chain(by_class(&n, "VAEEncode").iter()).all(|x| x["inputs"]["vae"] == json!([ck_id, 2])));
    assert_eq!(by_class(&n, "EmptyLatentImage").len(), 1);
    assert_eq!((info["family"].clone(), info["width"].clone()), (json!("sdxl"), json!(1248)));
    // 圖生圖、局部重繪、修細節、放大精修：都只有一顆 checkpoint，VAE 也從它拿
    let cases = [
        json!({"mode": "img2img", "init_image": "in.png", "denoise": 0.6}),
        json!({"mode": "inpaint", "init_image": "in.png", "mask": "m0.png", "inpaint": {"area": "masked", "method": "lllite"}}),
        json!({"mode": "detail", "init_image": "in.png", "detail": {"masks": ["m0.png"]}}),
        json!({"mode": "upscale", "init_image": "in.png", "upscale": {"scale": 2, "refine": true}}),
    ];
    for c in cases {
        let mut q = p.clone();
        q["hires"] = json!({});
        for (k, v) in c.as_object().unwrap() {
            q[k] = v.clone();
        }
        let (n, _) = build(&q, &dir, 0).unwrap_or_else(|e| panic!("{c}: {e}"));
        assert_eq!(by_class(&n, "CheckpointLoaderSimple").len(), 1, "{c}");
        for cl in ["UNETLoader", "CLIPLoader", "VAELoader", "AnimaLLLiteApply"] {
            assert!(by_class(&n, cl).is_empty(), "{c} 不該有 {cl}");
        }
        let ck_id = n.iter().find(|(_, v)| v["class_type"] == "CheckpointLoaderSimple").unwrap().0.clone();
        assert!(by_class(&n, "VAEEncode").iter().all(|x| x["inputs"]["vae"] == json!([ck_id, 2])), "{c}");
    }
    assert!(is_fast_sdxl("sdxl_lightning_8step.safetensors") && is_fast_sdxl("noobai_DMD2.safetensors") && !is_fast_sdxl("NoobAI-XL-v1.1.safetensors"));
}

#[test]
fn moss_layout_prompt() {
    // 官方 layout.md 的例子：1536×1024 的杯子 [176,224,800,864]（xyxy 像素）→ [-288,-592,352,32]
    let p = json!({"layout": [
        {"type": "object", "desc": "a {white|white} ceramic cup", "box": [176.0 / 1536.0, 224.0 / 1024.0, 800.0 / 1536.0, 864.0 / 1024.0]},
        {"type": "text", "desc": "", "text": "把日常，过成诗。", "box": [0.6, 0.25, 0.9, 0.45]},
        {"type": "character", "desc": "", "box": [0.1, 0.1, 0.5, 0.5]},
        {"type": "character", "desc": "too small", "box": [0.1, 0.1, 0.105, 0.5]}]});
    let mut rng = PyRandom::new(1);
    let l = Layout::from_params(&p, " warm studio photo ", &mut rng).unwrap();
    let v: Value = serde_json::from_str(&l.prompt(1536, 1024)).unwrap();
    assert_eq!(v["summary"]["caption"], "warm studio photo");
    assert_eq!(v["bbox_coord_space"], "abs_centralized");
    assert_eq!(v["bbox_format"], "yxyx");
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "沒描述的框、太小的框不要");
    assert_eq!(items[0], json!({"label": "object", "caption": "a white ceramic cup", "bbox": [-288, -592, 352, 32]}));
    assert_eq!(items[1]["label"], "text");
    assert_eq!(items[1]["text"], "把日常，过成诗。");
    assert_eq!(items[1]["caption"], "clear, legible lettering");
    // 一行、鍵的順序照官方
    let s = l.prompt(1536, 1024);
    assert!(!s.contains('\n') && s.starts_with("{\"summary\""));
    assert_eq!(s, concat!(
        r#"{"summary":{"caption":"warm studio photo"},"items":[{"label":"object","caption":"a white ceramic cup","bbox":[-288,-592,352,32]},"#,
        r#"{"label":"text","caption":"clear, legible lettering","text":"把日常，过成诗。","bbox":[-256,153,-51,615]}],"#,
        r#""bbox_coord_space":"abs_centralized","bbox_format":"yxyx"}"#,
    ));

    // 接進節點圖：MOSS 才包成 JSON；圖庫記的 prompt 還是使用者寫的那句；高解析修復照放大後的尺寸重算
    let dir = std::env::temp_dir();
    let mut q = json!({"mode": "txt2img", "family": "moss", "model": "m.safetensors", "prompt": "a cat {red|red} sofa", "negative": "",
                       "seed": 1, "width": 1024, "height": 1024, "steps": 25, "cfg": 3, "sampler": "euler", "scheduler": "sgm_uniform",
                       "layout": [{"type": "character", "desc": "a cat", "box": [0.25, 0.25, 0.75, 0.75]}],
                       "hires": {"enabled": true, "scale": 1.5, "denoise": 0.4}});
    let texts = |n: &Map<String, Value>| -> Vec<String> {
        n.values().filter(|v| v["class_type"] == "CLIPTextEncode").map(|v| v["inputs"]["text"].as_str().unwrap().to_string()).collect()
    };
    let (n, info) = build(&q, &dir, 0).unwrap();
    assert_eq!(info["prompt"], "a cat red sofa");
    let t = texts(&n);
    let lays: Vec<Value> = t.iter().filter_map(|x| serde_json::from_str::<Value>(x).ok()).collect();
    assert_eq!(lays.len(), 2);
    assert_eq!(lays[0]["summary"]["caption"], "a cat red sofa");
    assert_eq!(lays[0]["items"][0]["bbox"], json!([-256, -256, 256, 256]));
    assert_eq!(lays[1]["items"][0]["bbox"], json!([-384, -384, 384, 384]));
    let mut with_metadata = q.clone();
    with_metadata["layout_summary"] = json!({"meta": ["illustration"], "canvas": "single", "palette": ["red"]});
    with_metadata["layout"][0]["tags"] = json!(["{tabby|calico}"]);
    with_metadata["layout"][0]["palette"] = json!(["brown"]);
    let (n, _) = build(&with_metadata, &dir, 0).unwrap();
    let lays: Vec<Value> = texts(&n).iter().filter_map(|text| serde_json::from_str(text).ok()).collect();
    assert_eq!(lays.len(), 2);
    for (lay, radius) in lays.iter().zip([256, 384]) {
        assert_eq!(lay["summary"], json!({"meta": ["illustration"], "canvas": "single", "palette": ["red"], "caption": "a cat red sofa"}));
        assert_eq!(lay["items"][0]["palette"], json!(["brown"]));
        assert_eq!(lay["items"][0]["bbox"], json!([-radius, -radius, radius, radius]));
    }
    let tags = &lays[0]["items"][0]["tags"];
    assert!(tags == &json!(["tabby"]) || tags == &json!(["calico"]));
    assert_eq!(tags, &lays[1]["items"][0]["tags"]);
    // 版面框＋色彩／深度控制＋高解析修復：兩段的正負條件都要來自同一顆控制節點，第二段照新尺寸重新包一次
    let mut qc = q.clone();
    qc["moss_control"] = json!({"enabled": true, "image": "ctl.png", "color": false});
    let (n, _) = build(&qc, &dir, 0).unwrap();
    let ks: Vec<&Value> = n.values().filter(|v| v["class_type"] == "KSampler").collect();
    assert_eq!(ks.len(), 2);
    let src = |k: &Value, side: &str| k["inputs"][side][0].as_str().unwrap().to_string();
    for k in &ks {
        assert_eq!(src(k, "positive"), src(k, "negative"), "正負條件要來自同一顆控制節點");
        assert_eq!(n[&src(k, "positive")]["class_type"], "MOSSImageControl");
    }
    assert_ne!(src(ks[0], "positive"), src(ks[1], "positive"), "第二段重新包一次");
    q["family"] = json!("anima");
    let (n, _) = build(&q, &dir, 0).unwrap();
    assert!(texts(&n).iter().all(|x| !x.starts_with('{')), "Anima 不吃排版 JSON");
    q["family"] = json!("moss");
    q["layout"] = json!([]);
    let (n, _) = build(&q, &dir, 0).unwrap();
    assert!(texts(&n).contains(&"a cat red sofa".to_string()));
}

#[test]
fn moss_layout_metadata_key_order_and_wildcards() {
    let p = json!({
        "layout_summary": {"meta": [" {poster|poster} ", " ", 5], "canvas": " multi_panel ", "palette": [" {red|red} "]},
        "layout": [{"type": "text", "desc": " serif ", "text": " Title ", "box": [0, 0, 1, 1],
                    "tags": [" {headline|headline} ", " ", false], "palette": [" {ivory|ivory} "]}],
    });
    let layout = Layout::from_params(&p, " cover ", &mut PyRandom::new(1)).unwrap();
    assert_eq!(layout.prompt(256, 128), concat!(
        r#"{"summary":{"meta":["poster"],"canvas":"multi_panel","palette":["red"],"caption":"cover"},"#,
        r#""items":[{"label":"text","caption":"serif","text":" Title ","tags":["headline"],"palette":["ivory"],"bbox":[-64,-128,64,128]}],"#,
        r#""bbox_coord_space":"abs_centralized","bbox_format":"yxyx"}"#,
    ));
}

#[test]
fn moss_layout_summary_fallback() {
    let mut p = json!({
        "summary": {"meta": [" poster "], "canvas": " collage ", "palette": [" blue "], "caption": "ignored"},
        "layout": [{"desc": "cup", "box": [0, 0, 1, 1]}],
    });
    let prompt = |params: &Value| -> Value {
        let layout = Layout::from_params(params, "scene", &mut PyRandom::new(1)).unwrap();
        serde_json::from_str(&layout.prompt(256, 128)).unwrap()
    };
    let expected = json!({"meta": ["poster"], "canvas": "collage", "palette": ["blue"], "caption": "scene"});
    assert_eq!(prompt(&p)["summary"], expected);
    p["layout_summary"] = json!("ignored");
    assert_eq!(prompt(&p)["summary"], expected);
    p["layout_summary"] = json!({"meta": ["comic"], "canvas": "single"});
    assert_eq!(prompt(&p)["summary"], json!({"meta": ["comic"], "canvas": "single", "palette": ["blue"], "caption": "scene"}));
    p["summary"] = json!("ignored");
    assert_eq!(prompt(&p)["summary"], json!({"meta": ["comic"], "canvas": "single", "caption": "scene"}));
}

#[test]
fn moss_layout_omits_invalid_and_empty_metadata() {
    for canvas in [json!("triptych"), json!("  "), json!(7), Value::Null] {
        let p = json!({
            "layout_summary": {"meta": [], "canvas": canvas, "palette": ["  ", null]},
            "summary": {"canvas": "single", "meta": ["fallback"], "palette": ["fallback"]},
            "layout": [{"desc": "cup", "text": "ignored", "box": [0, 0, 1, 1], "tags": [" "], "palette": []}],
        });
        let layout = Layout::from_params(&p, "", &mut PyRandom::new(1)).unwrap();
        let prompt: Value = serde_json::from_str(&layout.prompt(256, 128)).unwrap();
        assert_eq!(prompt["summary"], json!({"caption": "cup"}));
        assert_eq!(prompt["items"], json!([{"label": "object", "caption": "cup", "bbox": [-64, -128, 64, 128]}]));
    }
}

#[test]
fn moss_edit_uses_reference_conditioning() {
    // 2026-10-30 MOSS 照指令改圖（編輯 LoRA，ComfyUI PR #17296／#17320 移植進 comfy_moss 補丁）：參考圖進 TextEncodeMOSSImageEdit、從空白畫、重繪 1
    let dir = std::env::temp_dir();
    let img = dir.join("aw_test_moss_edit.png");
    image::RgbImage::new(768, 1344).save(&img).unwrap();
    let mut p = json!({"mode": "img2img", "family": "moss", "model": "moss_image_sft_int8_convrot.safetensors", "prompt": "make the blazer red", "negative": "",
                   "seed": 1, "steps": 20, "cfg": 3, "sampler": "euler", "scheduler": "sgm_uniform", "init_image": "aw_test_moss_edit.png",
                   "size_mode": "auto", "denoise": 0.6, "moss_edit": "auto",
                   "loras": [{"name": "moss/moss_edit_chinoll.safetensors", "strength": 1.0, "enabled": true}]});
    let (n, info) = build(&p, &dir, 0).unwrap();
    let enc: Vec<&Value> = n.values().filter(|v| v["class_type"] == "TextEncodeMOSSImageEdit").collect();
    assert_eq!(enc.len(), 2, "正、負各一個");
    assert!(enc.iter().all(|e| e["inputs"]["edit_format"] == "Moss-Image-Edit" && e["inputs"]["images.image_0"].is_array() && e["inputs"]["vae"].is_array()));
    assert!(!n.values().any(|v| v["class_type"] == "CLIPTextEncode" || v["class_type"] == "VAEEncode"));
    assert!(n.values().any(|v| v["class_type"] == "EmptyFlux2LatentImage"));
    assert_eq!(n.values().find(|v| v["class_type"] == "KSampler").unwrap()["inputs"]["denoise"], 1.0);
    let (w, h) = (info["width"].as_i64().unwrap(), info["height"].as_i64().unwrap());
    assert!(w % 16 == 0 && h % 16 == 0 && w * h <= 512 * 1024 + 16 * 1024 && h > w, "8GB 顯卡：參考圖約 0.5MP，{w}x{h}");
    // 別的編輯 LoRA（Civitai 的 ai-toolkit 訓練）用 ai-toolkit 版面；也可以直接指定
    p["loras"] = json!([{"name": "moss/anime2real_edit.safetensors", "strength": 1.0, "enabled": true}]);
    let (n, _) = build(&p, &dir, 0).unwrap();
    assert!(n.values().any(|v| v["class_type"] == "TextEncodeMOSSImageEdit" && v["inputs"]["edit_format"] == "ai-toolkit"));
    p["moss_edit"] = json!("Moss-Image-Edit");
    let (n, _) = build(&p, &dir, 0).unwrap();
    assert!(n.values().any(|v| v["class_type"] == "TextEncodeMOSSImageEdit" && v["inputs"]["edit_format"] == "Moss-Image-Edit"));
    p["moss_edit"] = json!("nope");
    assert!(build(&p, &dir, 0).is_err());
    let _ = std::fs::remove_file(img);
}

#[test]
fn moss_multiref_uses_snapref_after_loras() {
    // Base 預設 v4；接在 LoRA 後、ModelSamplingAuraFlow 前
    let dir = std::env::temp_dir();
    let p = json!({"mode": "multiref", "family": "moss", "model": "moss_image_base_int8_convrot.safetensors", "prompt": "a girl", "negative": "",
                   "seed": 1, "steps": 25, "cfg": 3, "sampler": "euler", "scheduler": "sgm_uniform", "width": 1536, "height": 1024,
                   "loras": [{"name": "moss/style.safetensors", "strength": 0.8, "enabled": true}],
                   "refs": [{"image": "face.png"}, {"image": "body.png", "strength": 0.5}],
                   "snapref": {"fidelity": 0.7}});
    let (n, info) = build(&p, &dir, 0).unwrap();
    assert_eq!((info["width"].as_i64(), info["height"].as_i64()), (Some(1536), Some(1024)));
    let (id, sr) = n.iter().find(|(_, v)| v["class_type"] == "SnapRefMoss").unwrap();
    let i = &sr["inputs"];
    assert_eq!((i["reference_1"].as_str(), i["reference_2"].as_str(), i["weight_2"].as_f64()), (Some("face.png"), Some("body.png"), Some(0.5)));
    assert!(i.get("reference_3").is_none());
    assert_eq!(i["adapter"], "snapref_moss_v4_fp8.safetensors");
    assert_eq!(i["mode"], "Character & Style");
    assert_eq!((i["strength"].as_f64(), i["fidelity"].as_f64(), i["adapter"].as_str()), (Some(1.0), Some(0.7), Some(SNAPREF_MOSS_ADAPTER)));
    assert_eq!(n[i["model"][0].as_str().unwrap()]["class_type"], "LoraLoaderModelOnly");
    let ms = n.values().find(|v| v["class_type"] == "ModelSamplingAuraFlow").unwrap();
    assert_eq!(ms["inputs"]["model"][0].as_str(), Some(id.as_str()));
    assert!(!n.values().any(|v| v["class_type"] == "VAEEncode"), "從空白畫");
    // 一般文生圖就算帶了 refs 也不接
    let mut t = p.clone();
    t["mode"] = json!("txt2img");
    let (n, _) = build(&t, &dir, 0).unwrap();
    assert!(!n.values().any(|v| v["class_type"] == "SnapRefMoss"));
    // 超過 4 張擋下
    let mut many = p.clone();
    many["refs"] = json!([{"image":"a.png"},{"image":"b.png"},{"image":"c.png"},{"image":"d.png"},{"image":"e.png"}]);
    assert!(build(&many, &dir, 0).unwrap_err().0.contains("1～4"));
}

#[test]
fn moss_img2img_and_no_multiref() {
    let dir = std::env::temp_dir();
    let img = dir.join("aw_test_moss_i2i.png");
    image::RgbImage::new(832, 1216).save(&img).unwrap();
    let p = json!({"mode": "img2img", "family": "moss", "model": "moss_image_sft_int8_convrot.safetensors", "prompt": "a cat", "negative": "",
                   "seed": 1, "steps": 25, "cfg": 3, "sampler": "euler", "scheduler": "sgm_uniform", "init_image": "aw_test_moss_i2i.png",
                   "size_mode": "auto", "pixels": 1048576, "denoise": 0.85});
    let (n, info) = build(&p, &dir, 0).unwrap();
    let ks = n.values().find(|v| v["class_type"] == "KSampler").unwrap();
    assert_eq!(ks["inputs"]["denoise"], 0.85);
    assert!(n.values().any(|v| v["class_type"] == "VAEEncode"));
    assert!(!n.values().any(|v| v["class_type"] == "EmptyFlux2LatentImage"));
    assert_eq!(info["width"].as_i64().unwrap() % 16, 0);
    // 姿勢參考圖：MOSS 從深度圖出發重繪 0.95；Anima 改接 LLLite（深度＋骨架），還是從空白開始畫
    let pose = json!({"mode": "txt2img", "family": "moss", "model": "m.safetensors", "prompt": "a", "negative": "", "seed": 1, "steps": 25, "cfg": 3,
                      "width": 832, "height": 1216, "pose_control": {"depth": "cowgirl_depth.png", "pose": "cowgirl_pose.png"}});
    let (n, _) = build(&pose, &dir, 0).unwrap();
    assert!(n.values().any(|v| v["class_type"] == "LoadImage" && v["inputs"]["image"] == "anima_pose/cowgirl_depth.png"));
    assert_eq!(n.values().find(|v| v["class_type"] == "KSampler").unwrap()["inputs"]["denoise"], 0.95);
    let mut a = pose.clone();
    a["family"] = json!("anima");
    let (n, _) = build(&a, &dir, 0).unwrap();
    assert_eq!(n.values().filter(|v| v["class_type"] == "AnimaLLLiteApply").count(), 2);
    assert_eq!(n.values().find(|v| v["class_type"] == "KSampler").unwrap()["inputs"]["denoise"], 1.0);
    let mut m = p.clone();
    m["mode"] = json!("multiref");
    assert!(build(&m, &dir, 0).unwrap_err().0.contains("SnapRef"), "MOSS 多圖參考走 SnapRef，沒給參考圖要擋");
    let _ = std::fs::remove_file(img);
}

#[test]
fn adapt_mmimage_refs_preserves_compounds() {
    assert_eq!(adapt_mmimage_refs("把图1的衣服换成<image2>的款式"), "把<Picture 1>的衣服换成<Picture 2>的款式");
    assert_eq!(adapt_mmimage_refs("保留地圖2、截圖1、原圖1、四視圖1，但把圖1改成圖2"), "保留地圖2、截圖1、原圖1、四視圖1，但把<Picture 1>改成<Picture 2>");
}

#[test]
fn mmimage_all_edit_modes_and_rembg_upscale() {
    let dir = play_dir("mm_edits", 768, 512, &[(100, 100, 300, 300)]);
    let base = json!({"family": "mmimage", "model": MMIMG_DEFAULT_MODEL, "prompt": "edit <image1>", "negative": "",
                      "seed": 7, "steps": 6, "cfg": 1, "sampler": "euler", "scheduler": "simple", "init_image": "in.png"});
    // img2img (denoise=1.0 → KSampler 完整 6 步參考改圖；denoise<1.0 → KSamplerAdvanced PDD 切步)
    let mut p = base.clone();
    p["mode"] = json!("img2img");
    p["denoise"] = json!(1.0);
    let (n, info) = build(&p, &dir, 0).unwrap();
    assert_eq!(by_class(&n, "KSampler").len(), 1);
    assert!(by_class(&n, "VAEEncode").is_empty());
    assert_eq!(by_class(&n, "MiniMaxH3ImageConditioning")[0]["inputs"]["prompt"], "edit <Picture 1>");
    assert_eq!(info["width"].as_i64().unwrap() % 32, 0);
    p["denoise"] = json!(0.5);
    let (n, _) = build(&p, &dir, 0).unwrap();
    assert_eq!(by_class(&n, "KSamplerAdvanced").len(), 1);
    assert_eq!(by_class(&n, "KSamplerAdvanced")[0]["inputs"]["start_at_step"], 3);
    assert_eq!(by_class(&n, "VAEEncode").len(), 1);
    // inpaint & outpaint & detail
    let mut inp = base.clone();
    inp["mode"] = json!("inpaint");
    inp["mask"] = json!("m0.png");
    let (n, _) = build(&inp, &dir, 0).unwrap();
    assert_eq!(by_class(&n, "SetLatentNoiseMask").len(), 1);
    assert_eq!(by_class(&n, "MiniMaxH3ImageConditioning").len(), 1);
    let mut outp = base.clone();
    outp["mode"] = json!("outpaint");
    outp["outpaint"] = json!({"left": 128, "right": 128, "top": 0, "bottom": 0, "feather": 40});
    let (n, _) = build(&outp, &dir, 0).unwrap();
    let cond = &by_class(&n, "MiniMaxH3ImageConditioning")[0]["inputs"];
    // 餵未補灰邊原圖（LoadImage）進 MiniMaxH3ImageConditioning
    assert_eq!(n[cond["images.image_1"][0].as_str().unwrap()]["class_type"], "LoadImage");
    let mut det = base.clone();
    det["mode"] = json!("detail");
    det["denoise"] = json!(0.4);
    det["detail"] = json!({"masks": ["m0.png"]});
    let (n, _) = build(&det, &dir, 0).unwrap();
    assert_eq!(by_class(&n, "KSamplerAdvanced").len(), 1);
    assert_eq!(by_class(&n, "SetLatentNoiseMask").len(), 1);
    // rembg & upscale (refine=false / true) 不再被攔截
    let mut rb = base.clone();
    rb["mode"] = json!("rembg");
    let (n, _) = build(&rb, &dir, 0).unwrap();
    assert_eq!(by_class(&n, "RemoveBackground").len(), 1);
    let mut up = base.clone();
    up["mode"] = json!("upscale");
    up["upscale"] = json!({"scale": 2, "refine": false});
    let (n, _) = build(&up, &dir, 0).unwrap();
    assert_eq!(by_class(&n, "ImageUpscaleWithModel").len(), 1);
    assert!(by_class(&n, "KSamplerAdvanced").is_empty());
    up["upscale"] = json!({"scale": 2, "refine": true, "denoise": 0.3});
    let (n, _) = build(&up, &dir, 0).unwrap();
    assert_eq!(by_class(&n, "KSamplerAdvanced").len(), 1);
    // strip / sheet / diff 指定 engine: "mmimage"
    let mut st = base.clone();
    st["family"] = json!("anima");
    st["model"] = json!("anima-turbo-v1.1.safetensors");
    st["mode"] = json!("strip");
    st["strip"] = json!({"engine": "mmimage", "refine": false, "qwen_prompt": "edit image"});
    let (n, info) = build(&st, &dir, 0).unwrap();
    assert_eq!(by_class(&n, "MiniMaxH3ImageConditioning").len(), 1);
    assert_eq!(info["family"], "mmimage");
    let mut sh = st.clone();
    sh["mode"] = json!("sheet");
    sh["sheet"] = json!({"engine": "mmimage", "req": "把图1的上衣改黑"});
    let (n, info) = build(&sh, &dir, 0).unwrap();
    assert!(by_class(&n, "MiniMaxH3ImageConditioning")[0]["inputs"]["prompt"].as_str().unwrap().contains("<Picture 1>"));
    assert_eq!(info["family"], "mmimage");
    let mut df = st.clone();
    df["mode"] = json!("diff");
    df["diff"] = json!({"engine": "mmimage", "req": "微笑"});
    let (n, info) = build(&df, &dir, 0).unwrap();
    assert!(by_class(&n, "MiniMaxH3ImageConditioning")[0]["inputs"]["prompt"].as_str().unwrap().contains("<Picture 1>"));
    assert_eq!(info["family"], "mmimage");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn strip_graph() {
    let dir = std::env::temp_dir();
    let img = dir.join("aw_test_strip.png");
    image::RgbImage::new(1024, 1536).save(&img).unwrap();
    // 改圖指令和精修 tag 由內容補丁算好塞進 params（prepare）；graph 只負責把它們放進節點
    let p = json!({"mode": "strip", "family": "anima", "model": "anima-turbo-v1.1.safetensors", "prompt": "", "negative": "", "seed": 5,
                   "init_image": "aw_test_strip.png", "loras": [{"name": "style.safetensors", "strength": 0.8}],
                   "strip": {"qwen_prompt": "改圖指令 A", "refine_tags": "refine tags A"}});
    let (n, info) = build(&p, &dir, 0).unwrap();
    let all = |c: &str| n.values().filter(|v| v["class_type"] == c).cloned().collect::<Vec<_>>();
    // 兩段：Qwen 官方 Turbo 改圖＋Anima 精修，各自的文字編碼器
    let unets: Vec<_> = all("UNETLoader").iter().map(|v| v["inputs"]["unet_name"].as_str().unwrap().to_string()).collect();
    assert_eq!(unets, vec![STRIP_QWEN.to_string(), STRIP_REFINE.to_string()]);
    assert_eq!(all("CLIPLoader").len(), 2);
    // params 的 qwen_prompt 進 Qwen 文字編碼，refine_tags 進 Anima 文字編碼
    let te = &all("TextEncodeQwenImage21")[0]["inputs"];
    assert_eq!(te["prompt"], "改圖指令 A");
    assert!(te.get("images.image_1").is_some());
    assert!(n.values().any(|v| v["inputs"]["text"] == "refine tags A"));
    // Anima 生成頁掛的 LoRA 只套在精修那段
    assert_eq!(all("LoraLoaderModelOnly").len(), 1);
    assert_eq!(all("KSampler")[0]["inputs"]["denoise"], 0.35);
    let blends = all("ImageBlend");
    assert_eq!(blends.len(), 2);
    assert!(blends.iter().all(|b| b["inputs"]["blend_mode"] == "difference"));
    assert_eq!(blends[0]["inputs"]["image1"], blends[1]["inputs"]["image2"]);
    assert_eq!(blends[0]["inputs"]["image2"], blends[1]["inputs"]["image1"]);
    assert_eq!(all("ImageCompositeMasked").len(), 1);
    assert_eq!(all("SaveImage")[0]["inputs"]["filename_prefix"], "AnimaWeb/strip");
    assert_eq!(info["mode"], "strip");
    assert_eq!(info["family"], "qwen21");
    // 精修那段約 150 萬像素：1024×1536 的原圖會回到原尺寸
    assert_eq!((info["width"].as_i64().unwrap(), info["height"].as_i64().unwrap()), (1024, 1536));
    // 不精修：只有 Qwen 那段，沒有貼回
    let mut p2 = p.clone();
    p2["strip"] = json!({"refine": false, "qwen_prompt": "只改這段"});
    let (n2, info2) = build(&p2, &dir, 0).unwrap();
    assert!(!n2.values().any(|v| v["class_type"] == "KSampler" || v["class_type"] == "ImageBlend"));
    assert!(n2.values().any(|v| v["class_type"] == "TextEncodeQwenImage21" && v["inputs"]["prompt"] == "只改這段"));
    assert_eq!((info2["width"].as_i64().unwrap(), info2["height"].as_i64().unwrap()), (1024, 1536));
    // 832×1216 的原圖：中間拉伸不裁切，最後拉回原尺寸（以前出來是 1024×1536）
    image::RgbImage::new(832, 1216).save(&img).unwrap();
    let (n4, info4) = build(&p, &dir, 0).unwrap();
    assert_eq!((info4["width"].as_i64().unwrap(), info4["height"].as_i64().unwrap()), (832, 1216));
    let scales: Vec<_> = n4.values().filter(|v| v["class_type"] == "ImageScale").map(|v| (v["inputs"]["width"].clone(), v["inputs"]["crop"].clone())).collect();
    assert!(scales.contains(&(json!(832), json!("disabled"))), "{scales:?}");
    assert!(scales.iter().all(|(_, c)| c == "disabled"), "{scales:?}");
    for rf in ["anima","sdxl","moss","krea2","qwen21","mmimage"] {
        let mut stage = p.clone();
        stage["strip"]["edit_model"] = json!("first.safetensors");
        stage["strip"]["edit_loras"] = json!([{"name":"edit.safetensors","strength":0.6}]);
        stage["strip"]["refine_model"] = json!("second.safetensors");
        stage["strip"]["refine_family"] = json!(rf);
        stage["strip"]["refine_loras"] = json!([{"name":"second-lora.safetensors","strength":0.7}]);
        let (nodes, _) = build(&stage, &dir, 0).unwrap();
        for (lo, model) in [("edit.safetensors","first.safetensors"),("second-lora.safetensors","second.safetensors")] {
            let loader = nodes.values().find(|n| n["inputs"]["lora_name"] == lo).unwrap();
            let base = &nodes[loader["inputs"]["model"][0].as_str().unwrap()]["inputs"];
            assert!(base["ckpt_name"] == model || base["unet_name"] == model);
        }
        assert!(!nodes.values().any(|n| n["inputs"]["lora_name"] == "style.safetensors"));
    }
    // 精修但不貼回
    let mut p3 = p.clone();
    p3["strip"] = json!({"merge": false, "refine_denoise": 0.4, "qwen_prompt": "x", "refine_tags": "y"});
    let (n3, _) = build(&p3, &dir, 0).unwrap();
    assert!(!n3.values().any(|v| v["class_type"] == "ImageCompositeMasked"));
    let _ = std::fs::remove_file(img);
}

#[test]
fn sheet_graph() {
    let dir = std::env::temp_dir();
    let sheet = dir.join("aw_test_sheet.png");
    let cloth = dir.join("aw_test_sheet_cloth.png");
    image::RgbImage::new(1536, 1024).save(&sheet).unwrap();
    image::RgbImage::new(832, 1216).save(&cloth).unwrap();
    let p = json!({"mode": "sheet", "family": "anima", "model": "anima-turbo-v1.1.safetensors", "prompt": "", "negative": "", "seed": 3,
                   "init_image": "aw_test_sheet.png", "loras": [{"name": "style.safetensors", "strength": 0.8}],
                   "sheet": {"req": "把上衣改成黑色", "ref": null}});
    let (n, info) = build(&p, &dir, 0).unwrap();
    let all = |n: &Map<String, Value>, c: &str| n.values().filter(|v| v["class_type"] == c).cloned().collect::<Vec<_>>();
    assert_eq!(all(&n, "UNETLoader")[0]["inputs"]["unet_name"], STRIP_QWEN);
    assert!(all(&n, "LoraLoaderModelOnly").is_empty());  // Anima 的 LoRA 不套到 Qwen
    let te = &all(&n, "TextEncodeQwenImage21")[0]["inputs"];
    let pr = te["prompt"].as_str().unwrap();
    assert!(pr.starts_with("【本次修改要求】\n把上衣改成黑色") && pr.contains("四视图排版") && !pr.contains("【有图2时】"));
    assert!(te.get("images.image_1").is_some() && te.get("images.image_2").is_none());
    assert_eq!(all(&n, "ManualSigmas").len(), 1);  // 官方 Turbo 8 步
    assert_eq!(info["mode"], "sheet");
    assert_eq!(info["family"], "qwen21");
    let (w, h) = (info["width"].as_i64().unwrap(), info["height"].as_i64().unwrap());
    assert!(w % 32 == 0 && h % 32 == 0 && w > h, "{w}x{h}");
    // 有服裝參考：第二張圖、加「有图2时」那段
    let mut p2 = p.clone();
    p2["sheet"]["ref"] = json!("aw_test_sheet_cloth.png");
    let (n2, _) = build(&p2, &dir, 0).unwrap();
    let te2 = &all(&n2, "TextEncodeQwenImage21")[0]["inputs"];
    assert!(te2.get("images.image_2").is_some() && te2["prompt"].as_str().unwrap().contains("【有图2时】"));
    // 沒寫要求要擋
    let mut p3 = p.clone();
    p3["sheet"]["req"] = json!("  ");
    assert!(build(&p3, &dir, 0).unwrap_err().0.contains("修改要求"));
    let _ = std::fs::remove_file(sheet);
    let _ = std::fs::remove_file(cloth);
}

/// 測試用的輸入資料夾：一張 w×h 的圖＋（可選）幾張遮罩（白色矩形）
fn play_dir(tag: &str, w: u32, h: u32, rects: &[(u32, u32, u32, u32)]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("aw_test_{tag}"));
    std::fs::create_dir_all(&dir).unwrap();
    image::RgbImage::new(w, h).save(dir.join("in.png")).unwrap();
    for (k, r) in rects.iter().enumerate() {
        let mut m = image::GrayImage::new(w, h);
        for y in r.1..r.3 {
            for x in r.0..r.2 {
                m.put_pixel(x, y, image::Luma([255]));
            }
        }
        m.save(dir.join(format!("m{k}.png"))).unwrap();
    }
    dir
}

fn by_class(n: &Map<String, Value>, c: &str) -> Vec<Value> {
    n.values().filter(|v| v["class_type"] == c).cloned().collect()
}

#[test]
fn headswap_locks_everything_but_the_head() {
    let dir = play_dir("headswap", 400, 300, &[]);
    image::RgbImage::new(512, 512).save(dir.join("ref.png")).unwrap();
    let p = json!({"mode": "headswap", "family": "qwen21", "model": STRIP_QWEN, "prompt": "head_swap: …", "negative": "", "seed": 1,
                   "steps": 8, "cfg": 1, "sampler": "euler", "scheduler": "simple", "init_image": "in.png", "refs": [{"image": "ref.png"}],
                   "loras": [{"name": "qwen21\\bfs_head_v1.1_qwen_2.1.safetensors", "strength": 1.0}],
                   "head": {"threshold": 0.35, "index": 0, "context": 0.6, "pixels": 1048576}});
    let (n, _) = build(&p, &dir, 0).unwrap();
    let id_of = |c: &str| n.iter().find(|(_, v)| v["class_type"] == c).map(|(k, _)| k.clone()).unwrap_or_else(|| panic!("沒有 {c}"));
    let src = n.iter().find(|(_, v)| v["class_type"] == "LoadImage" && v["inputs"]["image"] == "in.png").map(|(k, _)| k.clone()).unwrap();
    let det = &n[&id_of("SAM3_Detect")]["inputs"];
    assert_eq!((det["image"][0].as_str(), det["individual_masks"].as_bool()), (Some(src.as_str()), Some(true)));
    // SAM3 的詞不加「:N」只回 1 個（ComfyUI sam3_clip._parse_prompts）：要每顆頭都抓
    let word = &n[det["conditioning"][0].as_str().unwrap()]["inputs"]["text"];
    assert_eq!(word, HEAD_PROMPT);
    assert!(HEAD_PROMPT.ends_with(":8"));
    let crop_id = id_of("AnimaHeadCrop");
    let crop = &n[&crop_id]["inputs"];
    assert_eq!((crop["masks"][0].as_str(), crop["image"][0].as_str()), (Some(id_of("SAM3_Detect").as_str()), Some(src.as_str())));
    assert_eq!((crop["context"].as_f64(), crop["pixels"].as_i64()), (Some(0.6), Some(1048576)));
    // 只讓頭重畫：裁切 → VAEEncode → SetLatentNoiseMask（遮罩＝AnimaHeadCrop 第 1 個輸出）→ 取樣
    let nm = &n[&id_of("SetLatentNoiseMask")]["inputs"];
    assert_eq!(nm["mask"], json!([crop_id.clone(), 1]));
    assert_eq!(n[nm["samples"][0].as_str().unwrap()]["class_type"], "VAEEncode");
    let nm_id = id_of("SetLatentNoiseMask");
    assert!(n.values().any(|v| v["inputs"]["latent_image"][0] == nm_id.as_str()), "取樣要吃 SetLatentNoiseMask");
    // <image1>＝頭部裁切
    let te = &by_class(&n, "TextEncodeQwenImage21")[0]["inputs"];
    assert_eq!(te["images.image_1"], json!([crop_id.clone(), 0]));
    assert!(te["images.image_2"].is_array());
    // 貼回原圖
    let st = &n[&id_of("AnimaHeadStitch")]["inputs"];
    assert_eq!((st["image"][0].as_str(), st["stitch"].clone(), st["mask"].clone()), (Some(src.as_str()), json!([crop_id.clone(), 2]), json!([crop_id, 1])));
    assert!(by_class(&n, "LoraLoaderModelOnly").iter().any(|l| l["inputs"]["lora_name"] == "qwen21\\bfs_head_v1.1_qwen_2.1.safetensors"));
    // 指定了哪顆頭（比對挑好的遮罩檔）：不再跑 SAM3，遮罩直接進 AnimaHeadCrop
    let mut picked = p.clone();
    picked["head"]["mask"] = json!("m.png");
    let (n2, _) = build(&picked, &dir, 0).unwrap();
    assert!(by_class(&n2, "SAM3_Detect").is_empty());
    let crop2 = &by_class(&n2, "AnimaHeadCrop")[0]["inputs"];
    let lm = &n2[crop2["masks"][0].as_str().unwrap()];
    assert_eq!((lm["class_type"].as_str(), lm["inputs"]["image"].as_str(), crop2["index"].as_i64()), (Some("LoadImageMask"), Some("m.png"), Some(0)));
    // 沒參考圖：單張改頭部（補表情用），只有 <image1>
    let mut no = p.clone();
    no["refs"] = json!([]);
    let (n, _) = build(&no, &dir, 0).unwrap();
    let te = &by_class(&n, "TextEncodeQwenImage21")[0]["inputs"];
    assert!(te["images.image_1"].is_array() && te.get("images.image_2").is_none());
    assert_eq!(by_class(&n, "SetLatentNoiseMask").len(), 1);
    // 不是 Qwen：擋
    let mut moss = p.clone();
    moss["family"] = json!("moss");
    moss["model"] = json!("moss_image_sft_int8_convrot.safetensors");
    assert!(build(&moss, &dir, 0).unwrap_err().0.contains("只支援 Qwen 2.1"));
}

#[test]
fn pose_control_graph() {
    let dir = std::env::temp_dir();
    let p = json!({"mode": "txt2img", "family": "anima", "model": "anima-turbo-v1.1.safetensors", "prompt": "1girl", "negative": "",
                   "seed": 1, "width": 832, "height": 1216, "steps": 8, "cfg": 1, "sampler": "euler", "scheduler": "simple",
                   "control": {"enabled": true, "type": "pose", "preprocess": "none", "image": "skel.png", "strength": 1.0, "end": 0.8}});
    let (n, _) = build(&p, &dir, 0).unwrap();
    let ll = &by_class(&n, "AnimaLLLiteApply")[0]["inputs"];
    let patch = &n[ll["model_patch"][0].as_str().unwrap()];
    assert_eq!(patch["inputs"]["name"], "anima-lllite-pose-1.safetensors");
    assert_eq!(ll["end_percent"], 0.8);
    // 自己畫好的骨架圖：直接用，不抽
    assert!(by_class(&n, "SDPoseKeypointExtractor").is_empty());
    // 從照片抽骨架：SAM3 框人 → SDPose 抽點 → 畫成骨架圖，再接 LLLite
    let mut q = p.clone();
    q["control"]["preprocess"] = json!("pose");
    let (n, _) = build(&q, &dir, 0).unwrap();
    let ex = &by_class(&n, "SDPoseKeypointExtractor")[0]["inputs"];
    assert_eq!(n[ex["model"][0].as_str().unwrap()]["inputs"]["ckpt_name"], SDPOSE_CKPT);
    assert_eq!(ex["vae"][1], 2);
    let det = &n[ex["bboxes"][0].as_str().unwrap()];
    assert_eq!((det["class_type"].as_str(), ex["bboxes"][1].as_i64()), (Some("SAM3_Detect"), Some(1)));
    let draw = by_class(&n, "SDPoseDrawKeypoints");
    assert_eq!(draw.len(), 1);
    // 控制圖縮成畫面大小後才進 LLLite
    let ll = &by_class(&n, "AnimaLLLiteApply")[0]["inputs"];
    let scaled = &n[ll["image"][0].as_str().unwrap()];
    assert_ne!(scaled["class_type"], "SDPoseDrawKeypoints");
    // 疊兩張（陣列）：深度＋骨架各一個 LLLite，照順序接
    let mut two = p.clone();
    two["control"] = json!([{"enabled": true, "type": "depth", "preprocess": "none", "image": "d.png", "strength": 0.8, "end": 0.6},
                            {"enabled": true, "type": "pose", "preprocess": "none", "image": "skel.png"}]);
    let (n, _) = build(&two, &dir, 0).unwrap();
    let names: Vec<String> = by_class(&n, "ModelPatchLoader").iter().map(|v| v["inputs"]["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&"anima-lllite-depth-1.safetensors".into()) && names.contains(&"anima-lllite-pose-1.safetensors".into()));
    assert_eq!(by_class(&n, "AnimaLLLiteApply").len(), 2);
    // 體位庫的姿勢參考圖：Anima 也吃（深度 0.8／前 60%，骨架 1.0）
    let mut pc = p.clone();
    pc["control"] = Value::Null;
    pc["pose_control"] = json!({"depth": "cowgirl_depth.png", "pose": "cowgirl_pose.png"});
    let (n, _) = build(&pc, &dir, 0).unwrap();
    let ll = by_class(&n, "AnimaLLLiteApply");
    assert_eq!(ll.len(), 2);
    let depth = ll.iter().find(|v| n[v["inputs"]["model_patch"][0].as_str().unwrap()]["inputs"]["name"] == "anima-lllite-depth-1.safetensors").unwrap();
    assert_eq!((depth["inputs"]["strength"].as_f64(), depth["inputs"]["end_percent"].as_f64()), (Some(0.8), Some(0.6)));
    assert!(by_class(&n, "LoadImage").iter().any(|v| v["inputs"]["image"] == format!("{POSE_INPUT}/cowgirl_pose.png")));
    // Qwen 2.1：各層自己的強度、結束點；上傳的控制圖在 input 根目錄，不加 anima_pose
    let mut qw = json!({"mode": "txt2img", "family": "qwen21", "model": "qwen_image_2.1_turbo.safetensors", "prompt": "a girl", "negative": "", "seed": 1,
                        "width": 832, "height": 1216, "steps": 8, "cfg": 1, "sampler": "euler", "scheduler": "simple",
                        "pose_control": {"uploaded": true, "depth": "d.png", "pose": "s.png", "depth_strength": 0.42, "depth_end": 0.6, "pose_strength": 0.88, "pose_end": 0.92}});
    let inputs = tempfile::tempdir().unwrap();
    image::RgbImage::new(512, 512).save(inputs.path().join("in.png")).unwrap();
    let layers = |p: &Value, submit: bool| -> Vec<(String, f64, f64)> {
        let builder = if submit { build_for_submit } else { build };
        let (n, _) = builder(p, inputs.path(), 0).unwrap();
        let mut v: Vec<_> = by_class(&n, "ZImageFunControlnet").iter().map(|c| {
            let c = &c["inputs"];
            (n[c["image"][0].as_str().unwrap()]["inputs"]["image"].as_str().unwrap().to_string(), c["strength"].as_f64().unwrap(), c["end_percent"].as_f64().unwrap())
        }).collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    };
    for params in [
        json!({"mode":"txt2img"}),
        json!({"mode":"img2img","init_image":"in.png","denoise":0.6}),
        json!({"mode":"multiref","refs":[{"image":"in.png"},{"image":"in.png"}]}),
    ] {
        let mut case = qw.clone();
        case.as_object_mut().unwrap().extend(params.as_object().unwrap().clone());
        for submit in [false, true] {
            assert_eq!(layers(&case, submit), [("d.png".to_string(), 0.42, 0.6), ("s.png".to_string(), 0.88, 0.92)], "{params}, submit={submit}");
        }
    }
    qw["pose_control"] = json!({"depth": "d.png", "pose": "s.png", "strength": 0.36});
    assert_eq!(layers(&qw, true), [("anima_pose/d.png".to_string(), 0.36, 0.8), ("anima_pose/s.png".to_string(), 0.36, 0.8)]);
    // Qwen 2.1／MOSS 沒有 LLLite：控制整段不進圖
    let mut m = q.clone();
    m["family"] = json!("moss");
    m["model"] = json!("moss_image_sft_int8_convrot.safetensors");
    let (n, _) = build(&m, &dir, 0).unwrap();
    assert!(by_class(&n, "SDPoseKeypointExtractor").is_empty() && by_class(&n, "AnimaLLLiteApply").is_empty());
}

/// MOSS 色彩／深度控制（2026-10-31，ComfyUI 0.43 內建 MOSSImageControl＋darask0 的轉接器 LoRA）：
/// 一張參考圖 → DA3 深度圖＋模糊後減色的色塊圖 → 條件；轉接器用一般 LoRA 載入器掛在模型上
#[test]
fn moss_control_maps_and_adapter() {
    let dir = std::env::temp_dir();
    let p = json!({"mode": "txt2img", "family": "moss", "model": "moss_image_sft_int8_convrot.safetensors", "prompt": "a girl", "negative": "",
                   "seed": 1, "width": 768, "height": 1024, "steps": 20, "cfg": 3, "sampler": "euler", "scheduler": "sgm_uniform",
                   "moss_control": {"enabled": true, "image": "ref.png", "strength": 0.8, "end": 0.6}});
    let (n, _) = build(&p, &dir, 0).unwrap();
    let ctl = &by_class(&n, "MOSSImageControl")[0]["inputs"];
    assert_eq!((ctl["strength"].as_f64(), ctl["end_percent"].as_f64()), (Some(0.8), Some(0.6)));
    assert!(ctl.get("depth_map").is_some() && ctl.get("color_map").is_some());
    assert!(!by_class(&n, "DA3Inference").is_empty() && !by_class(&n, "ImageQuantize").is_empty());
    assert!(by_class(&n, "LoraLoaderModelOnly").iter().any(|v| v["inputs"]["lora_name"] == MOSS_CONTROL_LORA));
    // 取樣器吃的是控制後的條件
    let ks = &by_class(&n, "KSampler")[0]["inputs"];
    assert_eq!(n[ks["positive"][0].as_str().unwrap()]["class_type"], "MOSSImageControl");
    // 只要深度
    let mut d = p.clone();
    d["moss_control"]["color"] = json!(false);
    let (n, _) = build(&d, &dir, 0).unwrap();
    let ctl = &by_class(&n, "MOSSImageControl")[0]["inputs"];
    assert!(ctl.get("color_map").is_none() && ctl.get("depth_map").is_some());
    // 已經是深度圖：直接用，不再估一次
    d["moss_control"]["precomputed_depth"] = json!(true);
    let (n, _) = build(&d, &dir, 0).unwrap();
    assert!(by_class(&n, "DA3Inference").is_empty() && by_class(&n, "MOSSImageControl")[0]["inputs"].get("depth_map").is_some());
    // 姿勢參考圖＋有轉接器：深度圖直接當控制、前一半步數，從空白畫（不再用重繪 0.95 的老辦法）
    let mut pc = p.clone();
    pc["moss_control"] = Value::Null;
    pc["pose_control"] = json!({"depth": "cowgirl_depth.png", "pose": "cowgirl_pose.png", "adapter": MOSS_CONTROL_LORA});
    let (n, _) = build(&pc, &dir, 0).unwrap();
    let ctl = &by_class(&n, "MOSSImageControl")[0]["inputs"];
    assert_eq!(ctl["end_percent"].as_f64(), Some(0.5));
    assert!(ctl.get("color_map").is_none());
    assert_eq!(by_class(&n, "KSampler")[0]["inputs"]["denoise"], 1.0);
    assert!(!by_class(&n, "EmptyFlux2LatentImage").is_empty());
    // 沒轉接器：照舊從深度圖重繪 0.95
    pc["pose_control"]["adapter"] = Value::Null;
    let (n, _) = build(&pc, &dir, 0).unwrap();
    assert!(by_class(&n, "MOSSImageControl").is_empty());
    assert_eq!(by_class(&n, "KSampler")[0]["inputs"]["denoise"], 0.95);
    // 別的家族不吃
    let mut a = p.clone();
    a["family"] = json!("anima");
    let (n, _) = build(&a, &dir, 0).unwrap();
    assert!(by_class(&n, "MOSSImageControl").is_empty());
}

/// MOSS 4B 文字編碼器（2026-10-31）：設定選 4B → 繪匣附帶的 AnimaMOSS4BCLIPLoader（4B＋投影轉接器）取代 9B 的 CLIPLoader
#[test]
fn moss_4b_encoder_uses_projection_loader() {
    let dir = std::env::temp_dir();
    let mut p = json!({"mode": "txt2img", "family": "moss", "model": "moss_image_sft_int8_convrot.safetensors", "prompt": "a cat", "negative": "",
                       "seed": 1, "width": 768, "height": 1024, "steps": 20, "cfg": 3, "sampler": "euler", "scheduler": "sgm_uniform", "moss_te": "4b"});
    let (n, _) = build(&p, &dir, 0).unwrap();
    let ld = &by_class(&n, "AnimaMOSS4BCLIPLoader")[0]["inputs"];
    assert_eq!((ld["clip_name"].as_str(), ld["adapter_name"].as_str()), (Some(MOSS_TE_4B), Some(MOSS_4B_ADAPTER)));
    assert!(by_class(&n, "CLIPLoader").is_empty());
    // 預設 9B 照舊；別的家族不理這個設定
    p["moss_te"] = json!("9b");
    let (n, _) = build(&p, &dir, 0).unwrap();
    assert!(by_class(&n, "AnimaMOSS4BCLIPLoader").is_empty());
    p["moss_te"] = json!("4b");
    p["family"] = json!("anima");
    let (n, _) = build(&p, &dir, 0).unwrap();
    assert!(by_class(&n, "AnimaMOSS4BCLIPLoader").is_empty());
}

#[test]
fn outpaint_graph() {
    let dir = play_dir("outpaint", 640, 480, &[]);
    let base = json!({"mode": "outpaint", "family": "anima", "model": "anima-turbo-v1.1.safetensors", "prompt": "a beach", "negative": "",
                      "seed": 3, "steps": 8, "cfg": 1, "sampler": "euler", "scheduler": "simple", "init_image": "in.png",
                      "outpaint": {"left": 100, "right": 0, "top": 0, "bottom": 64}, "inpaint": {"method": "lllite"}});
    let (n, info) = build(&base, &dir, 0).unwrap();
    let pad = &by_class(&n, "ImagePadForOutpaint")[0]["inputs"];
    // 100 → 104（8 的倍數往上取）
    assert_eq!((pad["left"].as_i64(), pad["bottom"].as_i64(), pad["feathering"].as_i64()), (Some(104), Some(64), Some(40)));
    assert_eq!((info["width"].as_i64(), info["height"].as_i64()), (Some(744), Some(544)));
    assert!(by_class(&n, "LoadImageMask").is_empty(), "擴圖不用遮罩檔");
    assert!(by_class(&n, "ImageCrop").is_empty(), "擴圖整張重畫");
    assert_eq!(by_class(&n, "KSampler")[0]["inputs"]["denoise"], 1.0);
    assert_eq!(info["prompt"], "a beach");
    // 遮罩接 ImagePadForOutpaint 的第 2 個輸出
    let comp = &by_class(&n, "ImageCompositeMasked")[0]["inputs"];
    assert_eq!(comp["destination"][1], 0);
    // 沒選邊：報錯
    let mut none = base.clone();
    none["outpaint"] = json!({});
    assert!(build(&none, &dir, 0).is_err());
    // Qwen 2.1：節點圖補延伸場景的句子，圖庫記的提示詞不變
    let mut q = base.clone();
    q["family"] = json!("qwen21");
    let (n, info) = build(&q, &dir, 0).unwrap();
    let te = by_class(&n, "TextEncodeQwenImage21");
    assert!(te[0]["inputs"]["prompt"].as_str().unwrap().starts_with(OUTPAINT_HINT));
    assert_eq!(info["prompt"], "a beach");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn detail_graph() {
    let dir = play_dir("detail", 1024, 1024, &[(400, 200, 500, 320), (100, 800, 140, 860), (0, 0, 0, 0)]);
    let p = json!({"mode": "detail", "family": "anima", "model": "anima-turbo-v1.1.safetensors", "prompt": "1girl", "negative": "",
                   "seed": 9, "steps": 8, "cfg": 1, "sampler": "euler", "scheduler": "simple", "init_image": "in.png",
                   "detail": {"masks": ["m0.png", "m1.png", "m2.png"], "extra": "detailed face"}});
    let (n, info) = build(&p, &dir, 0).unwrap();
    // 空遮罩那張跳過：兩段
    let ks = by_class(&n, "KSampler");
    assert_eq!(ks.len(), 2);
    assert_eq!(ks[0]["inputs"]["denoise"], 0.4);
    assert_ne!(ks[0]["inputs"]["seed"], ks[1]["inputs"]["seed"]);
    assert_eq!(by_class(&n, "UNETLoader").len(), 1, "共用一組模型");
    assert_eq!(by_class(&n, "CLIPTextEncode")[0]["inputs"]["text"], "1girl, detailed face");
    // 第一塊：外框 100×120，四周留 max(24, 120/3=40)
    let crop = &by_class(&n, "ImageCrop")[0]["inputs"];
    assert_eq!((crop["x"].as_i64(), crop["y"].as_i64(), crop["width"].as_i64(), crop["height"].as_i64()), (Some(360), Some(160), Some(180), Some(200)));
    // 第二段貼在第一段的結果上
    let comps = by_class(&n, "ImageCompositeMasked");
    assert_eq!(comps.len(), 2);
    let last = by_class(&n, "SaveImage")[0]["inputs"]["images"][0].as_str().unwrap().to_string();
    assert_eq!(n[&last]["class_type"], "ImageCompositeMasked");
    let prev = n[&last]["inputs"]["destination"][0].as_str().unwrap().to_string();
    assert_eq!(n[&prev]["class_type"], "ImageCompositeMasked");
    assert_eq!((info["width"].as_i64(), info["height"].as_i64()), (Some(1024), Some(1024)));
    let mut empty = p.clone();
    empty["detail"]["masks"] = json!([]);
    assert!(build(&empty, &dir, 0).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rembg_diff_detect_graphs() {
    let dir = play_dir("rembg", 512, 768, &[]);
    let p = json!({"mode": "rembg", "family": "anima", "model": "x.safetensors", "prompt": "", "negative": "", "seed": 1, "init_image": "in.png"});
    let (n, info) = build(&p, &dir, 0).unwrap();
    assert_eq!(by_class(&n, "LoadBackgroundRemovalModel")[0]["inputs"]["bg_removal_name"], BG_MODEL);
    assert_eq!(by_class(&n, "JoinImageWithAlpha").len(), 1);
    assert!(by_class(&n, "UNETLoader").is_empty() && by_class(&n, "KSampler").is_empty());
    assert_eq!((info["width"].as_i64(), info["height"].as_i64()), (Some(512), Some(768)));

    let d = json!({"mode": "diff", "family": "anima", "model": "anima-turbo-v1.1.safetensors", "prompt": "", "negative": "", "seed": 1,
                   "init_image": "in.png", "diff": {"req": "把表情改成开心的大笑"}});
    let (n, info) = build(&d, &dir, 0).unwrap();
    assert_eq!(by_class(&n, "UNETLoader")[0]["inputs"]["unet_name"], STRIP_QWEN);
    let te = by_class(&n, "TextEncodeQwenImage21");
    assert!(te[0]["inputs"]["prompt"].as_str().unwrap().contains("开心的大笑") && te[0]["inputs"]["prompt"].as_str().unwrap().contains("保持要求"));
    assert_eq!(info["family"], "qwen21");
    let mut e = d.clone();
    e["diff"] = json!({"req": "  "});
    assert!(build(&e, &dir, 0).is_err());

    let g = detect_graph("in.png", &["face", "hand"], 0.5);
    let det = g.values().find(|v| v["class_type"] == "SAM3_Detect").unwrap();
    assert_eq!(det["inputs"]["individual_masks"], true);
    assert_eq!(g.values().filter(|v| v["class_type"] == "PreviewImage").count(), 2);
    assert_eq!(g.values().filter(|v| v["class_type"] == "CheckpointLoaderSimple").count(), 1);
    // SAM3 的詞沒寫「:N」只回 1 個（ComfyUI sam3_clip._parse_prompts）→ 一張圖好幾張臉、兩隻手都要找到
    let words: Vec<&str> = g.values().filter(|v| v["class_type"] == "CLIPTextEncode").filter_map(|v| v["inputs"]["text"].as_str()).collect();
    assert!(words.contains(&"face:8") && words.contains(&"hand:8"), "{words:?}");
    let g = detect_graph("in.png", &["head:3"], 0.5);
    assert!(g.values().any(|v| v["inputs"]["text"] == "head:3"), "自己寫了上限就照用");
    assert!(!g.values().any(|v| v["class_type"] == "SaveImage"), "偵測結果不能進 output");
    let mut m = image::GrayImage::new(50, 40);
    assert_eq!(bbox_of(&m), None);
    m.put_pixel(10, 5, image::Luma([255]));
    m.put_pixel(20, 30, image::Luma([200]));
    assert_eq!(bbox_of(&m), Some((10, 5, 21, 31)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn steppe_upscale_and_artist_mixer_graphs() {
    let dir = play_dir("steppe_am", 832, 1216, &[]);
    // 1) Steppe 2x Wan 2.1 VAE (Anima/Qwen)
    let p2 = json!({
        "mode": "upscale", "family": "anima", "model": "anima-turbo-v1.2.safetensors",
        "prompt": "", "negative": "", "seed": 42, "init_image": "in.png",
        "upscale": {"upscaler": "steppe:wan21", "scale": 2, "hff": 0.85}
    });
    let (n2, i2) = build(&p2, &dir, 0).unwrap();
    assert_eq!(by_class(&n2, "SteppeLoadUpscaler")[0]["inputs"]["model_name"], "steppe_wan_2_1_200M_1step.safetensors");
    assert_eq!(by_class(&n2, "VAELoader")[0]["inputs"]["vae_name"], "qwen_image_vae.safetensors");
    assert_eq!(by_class(&n2, "SteppeUpscaleLatent").len(), 1);
    assert!(by_class(&n2, "UNETLoader").is_empty(), "Steppe 獨立放大不載入主模型");
    assert_eq!((i2["width"].as_i64(), i2["height"].as_i64()), (Some(1664), Some(2432)));

    // 2) Steppe 4x FLUX.2 VAE (MOSS) — chains two SteppeUpscaleLatent passes
    let p4 = json!({
        "mode": "upscale", "family": "moss", "model": "moss_image_sft.safetensors",
        "prompt": "", "negative": "", "seed": 99, "init_image": "in.png",
        "upscale": {"upscaler": "steppe:flux2", "scale": 4, "hff": 0.9}
    });
    let (n4, i4) = build(&p4, &dir, 0).unwrap();
    assert_eq!(by_class(&n4, "SteppeLoadUpscaler")[0]["inputs"]["model_name"], "steppe_flux_2_200M_1step.safetensors");
    assert_eq!(by_class(&n4, "VAELoader")[0]["inputs"]["vae_name"], "flux2-vae.safetensors");
    assert_eq!(by_class(&n4, "SteppeUpscaleLatent").len(), 2);
    assert_eq!((i4["width"].as_i64(), i4["height"].as_i64()), (Some(3328), Some(4864)));

    // 3) Anima-Artist-Mixer in txt2img
    let pam = json!({
        "mode": "txt2img", "family": "anima", "model": "anima-turbo-v1.2.safetensors",
        "prompt": "1girl, solo", "negative": "", "width": 832, "height": 1216,
        "steps": 8, "cfg": 1.0, "seed": 7,
        "artist_mixer": {"enabled": true, "chain": "@fuzichoco::0.6\n@wlop::0.7", "strength": 1.1}
    });
    let (nam, _) = build(&pam, &dir, 0).unwrap();
    assert_eq!(by_class(&nam, "AnimaArtistPack").len(), 1);
    let ca = &by_class(&nam, "AnimaArtistCrossAttn")[0]["inputs"];
    assert_eq!(ca["combine_mode"], "output_avg");
    assert_eq!(ca["fusion_mode"], "interpolate");
    assert_eq!(ca["enabled"], true);
    assert_eq!(ca["apply_to_uncond"], false);
    assert!((ca["strength"].as_f64().unwrap() - 1.1).abs() < 1e-6);

    // 4) Inline Steppe 2x in txt2img (direct latent upscale before VAEDecode, single output image)
    let p_inline = json!({
        "mode": "txt2img", "family": "anima", "model": "anima-turbo-v1.2.safetensors",
        "prompt": "1girl, solo", "negative": "", "width": 832, "height": 1216,
        "steps": 10, "cfg": 1.0, "seed": 7,
        "steppe": {"enabled": true, "scale": 2, "hff": 0.9}
    });
    let (nin, iin) = build(&p_inline, &dir, 0).unwrap();
    assert_eq!(by_class(&nin, "SteppeLoadUpscaler")[0]["inputs"]["model_name"], "steppe_wan_2_1_200M_1step.safetensors");
    assert_eq!(by_class(&nin, "SteppeUpscaleLatent").len(), 1);
    assert_eq!(by_class(&nin, "VAEDecode").len() + by_class(&nin, "VAEDecodeTiled").len(), 1, "直出 Steppe 只做一次解碼，圖庫只存大圖");
    assert_eq!((iin["width"].as_i64(), iin["height"].as_i64()), (Some(1664), Some(2432)));

    let p_moss_in = json!({
        "mode": "txt2img", "family": "moss", "model": "moss_image_base_int8_convrot.safetensors",
        "prompt": "a girl", "negative": "", "width": 1024, "height": 1024,
        "steps": 25, "cfg": 3.0, "seed": 9,
        "steppe": {"enabled": true, "scale": 2, "hff": 0.85}
    });
    let (nmin, imin) = build(&p_moss_in, &dir, 0).unwrap();
    assert_eq!(by_class(&nmin, "SteppeLoadUpscaler")[0]["inputs"]["model_name"], "steppe_flux_2_200M_1step.safetensors");
    assert_eq!(by_class(&nmin, "SteppeUpscaleLatent").len(), 1);
    assert_eq!((imin["width"].as_i64(), imin["height"].as_i64()), (Some(2048), Some(2048)));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn moss_v4_branch_roundtrip() {
    let adapter="snapref_moss_v4_fp8.safetensors";
    let mut p=json!({"mode":"multiref","family":"moss","model":"moss_image_base_int8_convrot.safetensors","prompt":"park","seed":1,"width":768,"height":1024,"steps":20,"cfg":3,"sampler":"euler","scheduler":"sgm_uniform","snapref":{"adapter":adapter,"mode":"cs","two_characters":true,"style_strength":0.45},"refs":[{"image":"a.png"},{"image":"b.png"}]});
    let mut options=json!({"installed":true,"adapters":[adapter],"modes":["cs"]});
    assert!(resolve_moss_snapref(p.as_object_mut().unwrap(),&options).is_err());
    options["moss_v4"]=json!(true);
    resolve_moss_snapref(p.as_object_mut().unwrap(),&options).unwrap();
    let (g,_)=build(&p,&std::env::temp_dir(),0).unwrap();
    let i=&by_class(&g,"SnapRefMoss")[0]["inputs"];
    assert_eq!(i["mode"],"Character & Style");
    assert_eq!(i["multi_character"],true);
    assert_eq!(i["style_strength"],0.45);
    let marked=crate::image_wf::mark_for_export(&g,&p);
    let analysis=crate::image_wf::analyze(&marked,"multiref").unwrap();
    assert_eq!(analysis.snapref.unwrap().slots.len(),2);
}

#[test]
fn moss_auto_adapter_prefers_v4_only_on_base() {
    let (old, v4) = ("snapref_moss_v1_pre1_fp8.safetensors", "snapref_moss_v4_fp8.safetensors");
    let pick = |model: &str, node: bool, cfg: Value| {
        let mut p = json!({"model":model,"snapref":cfg});
        let options = json!({"installed":true,"adapters":[old,v4],"modes":["cs"],"moss_v4":node});
        resolve_moss_snapref(p.as_object_mut().unwrap(), &options).unwrap();
        p["snapref"]["adapter"].as_str().unwrap().to_owned()
    };
    let base = "moss_image_base_int8_convrot.safetensors";
    assert_eq!(pick(base, true, json!({})), v4);
    for (model,list,version) in [(base,vec![old,v4],false),(base,vec![old],true),("moss_image_sft_fp8.safetensors",vec![v4],true)] {
        let mut p=json!({"model":model,"snapref":{}});
        let options=json!({"installed":true,"adapters":list,"modes":["cs"],"moss_v4":version});
        assert!(resolve_moss_snapref(p.as_object_mut().unwrap(),&options).is_err());
    }
    assert_eq!(pick("moss_image_sft_fp8.safetensors", true, json!({})), old);
    assert_eq!(pick(base, true, json!({"adapter":old})), old);
}

#[test]
fn moss_v4_contract_is_shared() {
    let mut n = json!({"input":{"optional":{"mode":[],"character_strength":[],"style_strength":[],
        "multi_character":[],"mix_roles":[],"reference_8":[]}}});
    assert!(!super::moss_v4_available(&n));
    n["input"]["optional"]["style_share"] = json!(["FLOAT"]);
    assert!(super::moss_v4_available(&n));
    assert!(!super::moss_v4_available(&json!({})));
    n["input"]["required"] = json!({"adapter":[["snapref_moss_v1_pre1_fp8.safetensors","snapref_moss_v4_fp8.safetensors"]]});
    n["input"]["optional"]["mode"] = json!([["Auto","Character","Style","Character & Style","Mix"]]);
    let opts = snapref_options(&n);
    assert_eq!(opts["duo_adapters"], json!(["snapref_moss_v4_fp8.safetensors"]));
    assert_eq!(opts["style_adapters"], json!(["snapref_moss_v4_fp8.safetensors"]));
}

#[test]
fn only_skip_identity_scale_on_live_verified_square() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let mut p = mm_case(1);
    p["refs"][0]["width"] = json!(2048);
    p["refs"][0]["height"] = json!(2048);
    let count = |live: bool| {
        let nodes = if live {build_for_submit(&p,root,0)} else {build(&p,root,0)}.unwrap().0;
        by_class(&nodes,"ResizeImageMaskNode").len()
    };
    assert_eq!(count(true),2);
    image::GrayImage::new(2048,2048).save(root.join("1.png")).unwrap();
    assert_eq!(count(true),0);
    assert_eq!(count(false),2);
    image::GrayImage::new(960,528).save(root.join("1.png")).unwrap();
    assert_eq!(count(true),2);
}
