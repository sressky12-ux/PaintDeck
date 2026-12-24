use super::*;
use super::build::append_text;

/// 像 ComfyUI 預設文生圖工作流匯出（API）的樣子
fn sdxl() -> Value {
    json!({
        "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "sdxl.safetensors"}},
        "5": {"class_type": "EmptyLatentImage", "inputs": {"width": 1024, "height": 1024, "batch_size": 4}},
        "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "a cat", "clip": ["4", 1]}},
        "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "blurry", "clip": ["4", 1]}},
        "3": {"class_type": "KSampler", "inputs": {"seed": 1, "steps": 20, "cfg": 7, "sampler_name": "euler", "scheduler": "normal", "denoise": 1,
               "model": ["4", 0], "positive": ["6", 0], "negative": ["7", 0], "latent_image": ["5", 0]}},
        "8": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["4", 2]}},
        "9": {"class_type": "SaveImage", "inputs": {"images": ["8", 0], "filename_prefix": "ComfyUI"}}
    })
}

/// 圖生圖：Load Image → VAE Encode 取代 Empty Latent
fn sdxl_img2img() -> Value {
    let mut g = sdxl();
    let o = g.as_object_mut().unwrap();
    o.remove("5");
    o.insert("10".into(), json!({"class_type": "LoadImage", "inputs": {"image": "example.png"}}));
    o.insert("11".into(), json!({"class_type": "VAEEncode", "inputs": {"pixels": ["10", 0], "vae": ["4", 2]}}));
    g["3"]["inputs"]["latent_image"] = json!(["11", 0]);
    g["3"]["inputs"]["denoise"] = json!(0.5);
    g
}

/// 局部重繪：輸入圖的 MASK 輸出接 Set Latent Noise Mask
fn sdxl_inpaint() -> Value {
    let mut g = sdxl_img2img();
    g["12"] = json!({"class_type": "SetLatentNoiseMask", "inputs": {"samples": ["11", 0], "mask": ["10", 1]}});
    g["3"]["inputs"]["latent_image"] = json!(["12", 0]);
    g
}

fn wf(g: Value) -> Value {
    json!({"name": "SDXL", "graphs": {"txt2img": g}})
}

/// 測試用的 input 資料夾：放一張 8×6 的原圖 base.png 和遮罩 mask.png（左半邊白＝要重繪）
fn input_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("anima_image_wf_in_{}_{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    image::RgbImage::from_fn(8, 6, |x, y| image::Rgb([10 + x as u8, 20 + y as u8, 30])).save(d.join("base.png")).unwrap();
    image::RgbImage::from_fn(8, 6, |x, _| if x < 4 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 0]) })
        .save(d.join("mask.png"))
        .unwrap();
    d
}

#[test]
fn default_txt2img() {
    let g = sdxl();
    let a = analyze(&g, "txt2img").unwrap();
    assert_eq!(a.prompt, vec![("6".into(), "text".into())]);
    assert_eq!(a.negative, vec![("7".into(), "text".into())]);
    assert_eq!(a.sizes, vec!["5".to_string()]);
    assert_eq!(a.seeds, vec![("3".to_string(), "seed".to_string())]);
    // 主模型：從取樣器的 model 往上游找到 Checkpoint 載入節點，它也輸出 CLIP
    assert_eq!(a.model, Some(ModelSlot { node: "4".into(), key: "ckpt_name".into(), clip: true, marked: false }));
    assert_eq!(a.samplers.len(), 1);
    assert!(a.samplers[0].steps && a.samplers[0].cfg && a.samplers[0].sampler_name && a.samplers[0].scheduler && a.samplers[0].denoise);
    assert!(a.loras.is_empty() && a.image.is_none());
    let wf = wf(g);
    let (n, info) = build(&json!({"prompt": "a dog", "negative": "ugly", "seed": 10, "width": 832, "height": 1217}), &wf, "txt2img", Path::new("."), 2).unwrap();
    assert_eq!(n["6"]["inputs"]["text"], "a dog");
    assert_eq!(n["7"]["inputs"]["text"], "ugly");
    assert_eq!(n["3"]["inputs"]["seed"], 12);
    assert_eq!(n["3"]["inputs"]["steps"], 20); // 步數照工作流
    assert_eq!(n["5"]["inputs"]["width"], 832);
    assert_eq!(n["5"]["inputs"]["height"], 1216); // 對齊 8
    assert_eq!(n["5"]["inputs"]["batch_size"], 1);
    assert_eq!(n["9"]["inputs"]["filename_prefix"], "AnimaWeb/txt2img");
    assert_eq!(info["family"], "custom");
    assert_eq!(info["workflow"], "SDXL");
    assert_eq!((info["width"].as_i64(), info["height"].as_i64()), (Some(832), Some(1216)));
    // 負面空白：整格的照工作流原本寫的
    let (n, _) = build(&json!({"prompt": "x", "seed": 0}), &wf, "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["7"]["inputs"]["text"], "blurry");
    assert!(build(&json!({"prompt": " ", "seed": 0}), &wf, "txt2img", Path::new("."), 0).is_err());
    // 沒有這個模式的圖：講清楚缺哪個
    let e = build(&json!({"prompt": "x", "seed": 0}), &wf, "inpaint", Path::new("."), 0).unwrap_err().0;
    assert!(e.contains("局部重繪"), "{e}");
}

#[test]
fn wildcards_match_builtin_draw() {
    // 同一個種子，抽到的跟內建流程一樣：先提示詞、再負面，同一個亂數
    let mut rng = PyRandom::new(5);
    let want_p = graphs::expand_wildcards("{red|blue|green} hair", &mut rng);
    let want_n = graphs::expand_wildcards("{a|b|c|d}", &mut rng);
    let (n, info) = build(&json!({"prompt": "{red|blue|green} hair", "negative": "{a|b|c|d}", "seed": 5}), &wf(sdxl()), "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["6"]["inputs"]["text"], want_p.as_str());
    assert_eq!(n["7"]["inputs"]["text"], want_n.as_str());
    assert_eq!(info["prompt"], want_p.as_str());
}

#[test]
fn placeholders_and_errors() {
    let mut g = sdxl();
    g["6"]["inputs"]["text"] = json!("masterpiece, {{prompt}}");
    g["7"]["inputs"]["text"] = json!("{{negative}}, lowres");
    let a = analyze(&g, "txt2img").unwrap();
    assert!(a.placeholder && a.negative_placeholder);
    let (n, _) = build(&json!({"prompt": "girl", "negative": "", "seed": 0}), &wf(g), "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["6"]["inputs"]["text"], "masterpiece, girl");
    assert_eq!(n["7"]["inputs"]["text"], ", lowres");
    let mut no_save = sdxl();
    no_save.as_object_mut().unwrap().remove("9");
    assert!(analyze(&no_save, "txt2img").unwrap_err().contains("Save Image"));
    assert!(analyze(&json!({"nodes": [], "links": []}), "txt2img").unwrap_err().contains("匯出（API）"));
    assert!(analyze(&sdxl(), "video").unwrap_err().contains("文生圖"));
}

#[test]
fn marked_slots_win_over_auto() {
    let mut g = sdxl_inpaint();
    g["13"] = json!({"class_type": "LoadImageMask", "inputs": {"image": "m.png", "channel": "red"}, "_meta": {"title": "遮罩 {{mask}}"}});
    g["14"] = json!({"class_type": "LoadImage", "inputs": {"image": "ref.png"}, "_meta": {"title": "{{ref2}}"}});
    g["15"] = json!({"class_type": "LoadImage", "inputs": {"image": "ref.png"}, "_meta": {"title": "{{ref1}} 第一張"}});
    g["10"]["_meta"] = json!({"title": "{{image}}"});
    // 兩個 Checkpoint：標了 {{model}} 的算，不管取樣器接哪個
    g["20"] = json!({"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "other.safetensors"}, "_meta": {"title": "{{model}}"}});
    // 兩個取樣器，只有標的那個算
    g["21"] = json!({"class_type": "KSampler", "inputs": {"seed": 2, "steps": 8, "cfg": 2, "sampler_name": "euler", "scheduler": "simple", "denoise": 1,
               "model": ["4", 0], "positive": ["6", 0], "negative": ["7", 0], "latent_image": ["12", 0]}, "_meta": {"title": "細修 {{sampler}}"}});
    let a = analyze(&g, "inpaint").unwrap();
    assert_eq!(a.image.as_deref(), Some("10"));
    assert_eq!(a.mask.as_deref(), Some("13"));
    assert!(a.image_mask_used);
    assert_eq!(a.refs, vec![(1, "15".to_string()), (2, "14".to_string())]);
    assert_eq!(a.model, Some(ModelSlot { node: "20".into(), key: "ckpt_name".into(), clip: true, marked: true }));
    assert_eq!(a.samplers.len(), 2);
    assert_eq!(a.active_samplers().len(), 1);
    assert_eq!(a.active_samplers()[0].node, "21");
    assert_eq!(a.seeds.len(), 2);
    // 同一個標記標兩個節點、標了卻沒有欄位：錯
    g["16"] = json!({"class_type": "LoadImage", "inputs": {"image": "x.png"}, "_meta": {"title": "{{image}}"}});
    assert!(analyze(&g, "inpaint").unwrap_err().contains("只能標一個"));
    g.as_object_mut().unwrap().remove("16");
    g["17"] = json!({"class_type": "LoadImage", "inputs": {"image": "x.png"}, "_meta": {"title": "{{ref1}}"}});
    assert!(analyze(&g, "inpaint").unwrap_err().contains("ref1"));
    g.as_object_mut().unwrap().remove("17");
    g["22"] = json!({"class_type": "VAELoader", "inputs": {"vae_name": "x.safetensors"}, "_meta": {"title": "{{sampler}}"}});
    assert!(analyze(&g, "inpaint").unwrap_err().contains("{{sampler}}"));
}

#[test]
fn validation_per_mode() {
    // 文生圖不需要輸入圖；圖生圖、放大要
    assert!(analyze(&sdxl(), "txt2img").is_ok());
    assert!(analyze(&sdxl(), "img2img").unwrap_err().contains("Load Image"));
    assert!(analyze(&sdxl(), "upscale").unwrap_err().contains("輸入圖"));
    assert!(analyze(&sdxl_img2img(), "img2img").is_ok());
    // 局部重繪：沒標 {{mask}}、MASK 輸出也沒接去用 → 講清楚怎麼標
    let e = analyze(&sdxl_img2img(), "inpaint").unwrap_err();
    assert!(e.contains("{{mask}}") && e.contains("MASK"), "{e}");
    assert!(analyze(&sdxl_inpaint(), "inpaint").is_ok());
    // 兩個沒標的 Load Image：不猜
    let mut two = sdxl_img2img();
    two["13"] = json!({"class_type": "LoadImage", "inputs": {"image": "b.png"}});
    let e = analyze(&two, "img2img").unwrap_err();
    assert!(e.contains("好幾個 Load Image") && e.contains("{{image}}"), "{e}");
    two["13"]["_meta"] = json!({"title": "{{image}}"});
    assert_eq!(analyze(&two, "img2img").unwrap().image.as_deref(), Some("13"));
    // 多圖參考一定要 {{ref1}}
    assert!(analyze(&sdxl_img2img(), "multiref").unwrap_err().contains("{{ref1}}"));
    // 放大不需要提示詞：沒有文字框也能存
    let upscale = json!({
        "1": {"class_type": "LoadImage", "inputs": {"image": "a.png"}},
        "2": {"class_type": "UpscaleModelLoader", "inputs": {"model_name": "4x.pth"}},
        "3": {"class_type": "ImageUpscaleWithModel", "inputs": {"upscale_model": ["2", 0], "image": ["1", 0]}},
        "4": {"class_type": "SaveImage", "inputs": {"images": ["3", 0], "filename_prefix": "x"}}
    });
    let a = analyze(&upscale, "upscale").unwrap();
    assert!(a.prompt.is_empty() && a.model.is_none() && a.image.as_deref() == Some("1"));
    assert!(analyze(&upscale, "txt2img").unwrap_err().contains("提示詞"));
    // UpscaleModelLoader 的 model_name 不是主模型（不在 model 連線上）
    let d = input_dir("upscale");
    let (n, _) = build(&json!({"seed": 1, "init_image": "base.png"}), &json!({"name": "up", "graphs": {"upscale": upscale}}), "upscale", &d, 0).unwrap();
    assert_eq!(n["1"]["inputs"]["image"], "base.png");
    assert_eq!(n["4"]["inputs"]["filename_prefix"], "AnimaWeb/upscale");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn img2img_denoise_and_page_sampler() {
    let d = input_dir("i2i");
    let mut set_ = json!({"name": "i2i", "graphs": {"img2img": sdxl_img2img()}});
    let p = json!({"prompt": "x", "seed": 3, "init_image": "base.png", "denoise": 0.7, "steps": 30, "cfg": 5.5, "sampler": "dpmpp_2m", "scheduler": "karras", "width": 512, "height": 512});
    let (n, info) = build(&p, &set_, "img2img", &d, 0).unwrap();
    assert_eq!(n["10"]["inputs"]["image"], "base.png");
    assert_eq!(n["3"]["inputs"]["denoise"], 0.7);
    // 沒開「用生成頁的取樣參數」：步數、CFG、取樣器照工作流
    assert_eq!(n["3"]["inputs"]["steps"], 20);
    assert_eq!(n["3"]["inputs"]["cfg"], 7);
    assert_eq!(n["3"]["inputs"]["sampler_name"], "euler");
    assert_eq!(n["9"]["inputs"]["filename_prefix"], "AnimaWeb/img2img");
    assert_eq!((info["width"].as_i64(), info["height"].as_i64()), (Some(8), Some(6)), "圖生圖回報輸入圖的尺寸");
    set_["options"] = json!({"page_sampler": true});
    let (n, _) = build(&p, &set_, "img2img", &d, 0).unwrap();
    assert_eq!(n["3"]["inputs"]["steps"], 30);
    assert_eq!(n["3"]["inputs"]["cfg"], 5.5);
    assert_eq!(n["3"]["inputs"]["sampler_name"], "dpmpp_2m");
    assert_eq!(n["3"]["inputs"]["scheduler"], "karras");
    // 缺輸入圖：要講清楚；檔案不在：用 api_gen 認得的「找不到輸入圖片：」開頭
    let e = build(&json!({"prompt": "x", "seed": 3}), &set_, "img2img", &d, 0).unwrap_err().0;
    assert!(e.contains("輸入圖"), "{e}");
    let e = build(&json!({"prompt": "x", "init_image": "nope.png"}), &set_, "img2img", &d, 0).unwrap_err().0;
    assert!(e.starts_with("找不到輸入圖片：nope.png"), "{e}");
    // 標了 {{sampler}} 的節點：沒開開關也套；只套標的
    let mut g = sdxl_img2img();
    g["3"]["_meta"] = json!({"title": "{{sampler}}"});
    g["21"] = json!({"class_type": "KSampler", "inputs": {"seed": 2, "steps": 8, "cfg": 2, "sampler_name": "euler", "scheduler": "simple", "denoise": 0.3,
               "model": ["4", 0], "positive": ["6", 0], "negative": ["7", 0], "latent_image": ["11", 0]}});
    let (n, _) = build(&p, &json!({"name": "m", "graphs": {"img2img": g}}), "img2img", &d, 0).unwrap();
    assert_eq!(n["3"]["inputs"]["steps"], 30);
    assert_eq!(n["3"]["inputs"]["denoise"], 0.7);
    assert_eq!(n["21"]["inputs"]["steps"], 8);
    assert_eq!(n["21"]["inputs"]["denoise"], 0.3, "沒標的取樣器不動");
    assert_eq!(n["21"]["inputs"]["seed"], 3, "但種子每個都改");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn denoise_falls_back_to_scheduler_nodes() {
    // Flux 這類：取樣用 SamplerCustomAdvanced，重繪幅度在 BasicScheduler
    let g = json!({
        "1": {"class_type": "UNETLoader", "inputs": {"unet_name": "flux.safetensors", "weight_dtype": "default"}},
        "2": {"class_type": "CLIPTextEncode", "inputs": {"text": "x", "clip": ["9", 0]}},
        "3": {"class_type": "BasicGuider", "inputs": {"model": ["1", 0], "conditioning": ["2", 0]}},
        "4": {"class_type": "BasicScheduler", "inputs": {"model": ["1", 0], "scheduler": "simple", "steps": 20, "denoise": 1.0}},
        "5": {"class_type": "RandomNoise", "inputs": {"noise_seed": 1}},
        "6": {"class_type": "KSamplerSelect", "inputs": {"sampler_name": "euler"}},
        "7": {"class_type": "SamplerCustomAdvanced", "inputs": {"noise": ["5", 0], "guider": ["3", 0], "sampler": ["6", 0], "sigmas": ["4", 0], "latent_image": ["10", 0]}},
        "8": {"class_type": "VAEDecode", "inputs": {"samples": ["7", 0], "vae": ["9", 0]}},
        "9": {"class_type": "VAELoader", "inputs": {"vae_name": "ae.safetensors"}},
        "10": {"class_type": "VAEEncode", "inputs": {"pixels": ["11", 0], "vae": ["9", 0]}},
        "11": {"class_type": "LoadImage", "inputs": {"image": "a.png"}},
        "12": {"class_type": "SaveImage", "inputs": {"images": ["8", 0], "filename_prefix": "x"}}
    });
    let a = analyze(&g, "img2img").unwrap();
    // guider 那條線：取樣器 → BasicGuider → UNETLoader，不是 Checkpoint，沒有 CLIP
    assert_eq!(a.model, Some(ModelSlot { node: "1".into(), key: "unet_name".into(), clip: false, marked: false }));
    assert!(a.samplers.is_empty());
    assert_eq!(a.denoise_nodes, vec!["4".to_string()]);
    let d = input_dir("flux");
    let (n, _) = build(&json!({"prompt": "y", "seed": 2, "init_image": "base.png", "denoise": 0.45}), &json!({"name": "f", "graphs": {"img2img": g}}), "img2img", &d, 0).unwrap();
    assert_eq!(n["4"]["inputs"]["denoise"], 0.45);
    assert_eq!(n["5"]["inputs"]["noise_seed"], 2);
    assert_eq!(n["2"]["inputs"]["text"], "y");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn inpaint_writes_alpha_masks() {
    let d = input_dir("inpaint");
    let set_ = json!({"name": "inp", "graphs": {"inpaint": sdxl_inpaint()}});
    let p = json!({"prompt": "x", "seed": 1, "init_image": "base.png", "mask": "mask.png", "denoise": 0.8});
    let (n, _) = build(&p, &set_, "inpaint", &d, 0).unwrap();
    // 輸入圖的 MASK 輸出有被用：換成「RGB＝原圖、alpha＝255−遮罩紅色」的 PNG
    let name = n["10"]["inputs"]["image"].as_str().unwrap().to_string();
    assert!(name.starts_with("base_") && name.ends_with("_wfmask.png"), "{name}");
    let img = image::open(d.join(&name)).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (8, 6));
    assert_eq!(img.get_pixel(1, 2).0, [11, 22, 30, 0], "遮罩白色的地方 alpha=0（ComfyUI 的 MASK=1）");
    assert_eq!(img.get_pixel(6, 2).0, [16, 22, 30, 255], "遮罩黑色的地方 alpha=255，RGB 還是原圖");
    assert_eq!(n["3"]["inputs"]["denoise"], 0.8);
    // 同一份內容再組一次：同一個檔名、不重寫
    let (n2, _) = build(&p, &set_, "inpaint", &d, 1).unwrap();
    assert_eq!(n2["10"]["inputs"]["image"].as_str().unwrap(), name);
    // 另外標了 {{mask}} 的 Load Image (as Mask)：RGB＝遮罩、alpha＝255−遮罩
    let mut g = sdxl_inpaint();
    g["13"] = json!({"class_type": "LoadImageMask", "inputs": {"image": "old.png", "channel": "red"}, "_meta": {"title": "{{mask}}"}});
    g["12"]["inputs"]["mask"] = json!(["13", 0]);
    let a = analyze(&g, "inpaint").unwrap();
    assert!(!a.image_mask_used && a.mask.as_deref() == Some("13"));
    let (n, _) = build(&p, &json!({"name": "m", "graphs": {"inpaint": g}}), "inpaint", &d, 0).unwrap();
    assert_eq!(n["10"]["inputs"]["image"], "base.png", "輸入圖的 MASK 沒人用：原圖直接給");
    let name = n["13"]["inputs"]["image"].as_str().unwrap().to_string();
    assert!(name.ends_with("_wfmaskonly.png"), "{name}");
    let img = image::open(d.join(&name)).unwrap().to_rgba8();
    assert_eq!(img.get_pixel(1, 2).0, [255, 255, 255, 0]);
    assert_eq!(img.get_pixel(6, 2).0, [0, 0, 0, 255]);
    // 沒遮罩、遮罩是空的、檔案不在
    assert!(build(&json!({"prompt": "x", "init_image": "base.png"}), &set_, "inpaint", &d, 0).unwrap_err().0.contains("遮罩"));
    image::RgbImage::new(8, 6).save(d.join("empty.png")).unwrap();
    let e = build(&json!({"prompt": "x", "init_image": "base.png", "mask": "empty.png"}), &set_, "inpaint", &d, 0).unwrap_err().0;
    assert!(e.contains("遮罩是空的"), "{e}");
    let e = build(&json!({"prompt": "x", "init_image": "base.png", "mask": "gone.png"}), &set_, "inpaint", &d, 0).unwrap_err().0;
    assert!(e.starts_with("找不到輸入圖片：gone.png"), "{e}");
    // 遮罩尺寸跟原圖不一樣：縮成原圖大小
    image::RgbImage::from_fn(16, 12, |_, _| image::Rgb([255, 255, 255])).save(d.join("big.png")).unwrap();
    let (n, _) = build(&json!({"prompt": "x", "init_image": "base.png", "mask": "big.png"}), &set_, "inpaint", &d, 0).unwrap();
    let img = image::open(d.join(n["10"]["inputs"]["image"].as_str().unwrap())).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (8, 6));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn multiref_images() {
    let d = input_dir("ref");
    std::fs::copy(d.join("base.png"), d.join("r2.png")).unwrap();
    let mut g = sdxl();
    g["10"] = json!({"class_type": "LoadImage", "inputs": {"image": "a.png"}, "_meta": {"title": "{{ref1}}"}});
    g["11"] = json!({"class_type": "LoadImage", "inputs": {"image": "b.png"}, "_meta": {"title": "{{ref2}}"}});
    g["12"] = json!({"class_type": "LoadImage", "inputs": {"image": "c.png"}, "_meta": {"title": "{{ref3}}"}});
    let set_ = json!({"name": "mr", "graphs": {"multiref": g}});
    let p = json!({"prompt": "x", "seed": 1, "refs": [{"image": "base.png", "role": "body"}, {"image": ""}, {"image": "r2.png"}]});
    let (n, _) = build(&p, &set_, "multiref", &d, 0).unwrap();
    // 空的參考圖略過，跟內建一樣照順序數
    assert_eq!(n["10"]["inputs"]["image"], "base.png");
    assert_eq!(n["11"]["inputs"]["image"], "r2.png");
    assert_eq!(n["12"]["inputs"]["image"], "c.png", "生成頁沒給第三張：照工作流原本的");
    assert!(build(&json!({"prompt": "x", "refs": []}), &set_, "multiref", &d, 0).unwrap_err().0.contains("參考圖"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn lora_injection_checkpoint() {
    let mut g = sdxl();
    // 工作流自己有一個 LoRA 節點，接在載入節點後面
    g["20"] = json!({"class_type": "LoraLoader", "inputs": {"model": ["4", 0], "clip": ["4", 1], "lora_name": "mine.safetensors", "strength_model": 0.8, "strength_clip": 0.8}});
    g["3"]["inputs"]["model"] = json!(["20", 0]);
    g["6"]["inputs"]["clip"] = json!(["20", 1]);
    let p = json!({"prompt": "x", "seed": 1, "loras": [
        {"name": "a.safetensors", "strength": 0.6},
        {"name": "b.safetensors", "strength": 1.2, "strength_clip": 0.5},
        {"name": "off.safetensors", "strength": 1, "enabled": false},
        {"name": "zero.safetensors", "strength": 0}]});
    let (n, _) = build(&p, &wf(g), "txt2img", Path::new("."), 0).unwrap();
    // 載入節點 → a → b → 原本的 LoRA 節點 → 取樣器／文字框
    assert_eq!(n["anima_lora_1"]["class_type"], "LoraLoader");
    assert_eq!(n["anima_lora_1"]["inputs"]["model"], json!(["4", 0]));
    assert_eq!(n["anima_lora_1"]["inputs"]["clip"], json!(["4", 1]));
    assert_eq!(n["anima_lora_1"]["inputs"]["strength_model"], 0.6);
    assert_eq!(n["anima_lora_1"]["inputs"]["strength_clip"], 0.6);
    assert_eq!(n["anima_lora_2"]["inputs"]["model"], json!(["anima_lora_1", 0]));
    assert_eq!(n["anima_lora_2"]["inputs"]["clip"], json!(["anima_lora_1", 1]));
    assert_eq!(n["anima_lora_2"]["inputs"]["strength_clip"], 0.5);
    assert_eq!(n["20"]["inputs"]["model"], json!(["anima_lora_2", 0]));
    assert_eq!(n["20"]["inputs"]["clip"], json!(["anima_lora_2", 1]));
    assert_eq!(n["20"]["inputs"]["lora_name"], "mine.safetensors", "原本的 LoRA 節點保留");
    assert!(n.get("anima_lora_3").is_none());
    // VAE 是載入節點的第 2 個輸出，不動
    assert_eq!(n["8"]["inputs"]["vae"], json!(["4", 2]));
    // 沒有原本的 LoRA：取樣器和文字框直接改接到鏈尾
    let (n, _) = build(&p, &wf(sdxl()), "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["3"]["inputs"]["model"], json!(["anima_lora_2", 0]));
    assert_eq!(n["6"]["inputs"]["clip"], json!(["anima_lora_2", 1]));
    assert_eq!(n["7"]["inputs"]["clip"], json!(["anima_lora_2", 1]));
    // 節點編號撞名就往後挑
    let mut g = sdxl();
    g["anima_lora_1"] = json!({"class_type": "LoraLoader", "inputs": {"model": ["4", 0], "clip": ["4", 1], "lora_name": "z", "strength_model": 1, "strength_clip": 1}});
    let (n, _) = build(&json!({"prompt": "x", "loras": [{"name": "a", "strength": 1}]}), &wf(g), "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["anima_lora_2"]["inputs"]["lora_name"], "a");
    assert_eq!(n["anima_lora_1"]["inputs"]["lora_name"], "z");
}

#[test]
fn lora_injection_model_only() {
    // UNETLoader + 獨立的 CLIPLoader（Flux／Anima 這種）：只接 MODEL
    let g = json!({
        "1": {"class_type": "UNETLoader", "inputs": {"unet_name": "u.safetensors", "weight_dtype": "default"}},
        "2": {"class_type": "CLIPLoader", "inputs": {"clip_name": "c.safetensors", "type": "stable_diffusion"}},
        "3": {"class_type": "CLIPTextEncode", "inputs": {"text": "x", "clip": ["2", 0]}},
        "4": {"class_type": "KSampler", "inputs": {"seed": 1, "steps": 20, "cfg": 4, "model": ["1", 0], "positive": ["3", 0], "negative": ["3", 0], "latent_image": ["5", 0]}},
        "5": {"class_type": "EmptyLatentImage", "inputs": {"width": 512, "height": 512, "batch_size": 1}},
        "6": {"class_type": "SaveImage", "inputs": {"images": ["4", 0], "filename_prefix": "x"}}
    });
    let (replaced, _) = build(&json!({"prompt":"y","wf_model_from_page":true,"model":"a.gguf"}), &wf(g.clone()), "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(replaced["1"]["class_type"], "UnetLoaderGGUF");
    assert_eq!(replaced["1"]["inputs"], json!({"unet_name":"a.gguf"}));
    assert_eq!(replaced["4"]["inputs"]["model"], json!(["1", 0]));
    let (n, _) = build(&json!({"prompt": "y", "loras": [{"name": "a", "strength": 0.7}, {"name": "b", "strength": 1}]}), &wf(g), "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["anima_lora_1"]["class_type"], "LoraLoaderModelOnly");
    assert_eq!(n["anima_lora_1"]["inputs"], json!({"model": ["1", 0], "lora_name": "a", "strength_model": 0.7}));
    assert_eq!(n["anima_lora_2"]["inputs"]["model"], json!(["anima_lora_1", 0]));
    assert_eq!(n["4"]["inputs"]["model"], json!(["anima_lora_2", 0]));
    assert_eq!(n["3"]["inputs"]["clip"], json!(["2", 0]), "獨立的 CLIPLoader 不動");
}

#[test]
fn lora_without_loader_is_an_error() {
    let g = json!({
        "1": {"class_type": "CLIPTextEncode", "inputs": {"text": "x", "clip": ["9", 0]}},
        "2": {"class_type": "KSampler", "inputs": {"seed": 1, "steps": 20, "cfg": 4, "model": ["8", 0], "positive": ["1", 0], "negative": ["1", 0], "latent_image": ["5", 0]}},
        "5": {"class_type": "EmptyLatentImage", "inputs": {"width": 512, "height": 512, "batch_size": 1}},
        "6": {"class_type": "SaveImage", "inputs": {"images": ["2", 0], "filename_prefix": "x"}}
    });
    let w = wf(g);
    assert!(build(&json!({"prompt": "y"}), &w, "txt2img", Path::new("."), 0).is_ok());
    let e = build(&json!({"prompt": "y", "loras": [{"name": "a", "strength": 1}]}), &w, "txt2img", Path::new("."), 0).unwrap_err().0;
    assert!(e.contains("{{model}}"), "{e}");
    let e = build(&json!({"prompt": "y", "wf_model_from_page": true, "model": "m"}), &w, "txt2img", Path::new("."), 0).unwrap_err().0;
    assert!(e.contains("{{model}}"), "{e}");
}

#[test]
fn model_from_page_and_overrides() {
    let mut set_ = wf(sdxl());
    set_["graphs"]["txt2img"]["4"]["_meta"] = json!({"title": "{{model}}"});
    let p = json!({"prompt": "x", "seed": 1, "model": "mine.safetensors", "family": "sdxl", "wf_model_from_page": true});
    let (n, info) = build(&p, &set_, "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["4"]["inputs"]["ckpt_name"], "mine.safetensors");
    assert_eq!(info["family"], "sdxl", "取代內建功能時回報原本的家族");
    // 沒開 wf_model_from_page：模型照工作流
    let (n, info) = build(&json!({"prompt": "x", "model": "wf:abc"}), &set_, "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["4"]["inputs"]["ckpt_name"], "sdxl.safetensors");
    assert_eq!(info["family"], "custom");
    // 參數面板：最後套上；連線、不存在的鍵、存圖前綴不理；數字字串轉成數字
    let p = json!({"prompt": "x", "seed": 7, "steps": 99, "wf_overrides": {
        "3.steps": 33, "3.cfg": "4.5", "3.seed": 1234, "3.model": 5, "3.sampler_name": "dpmpp_2m", "99.steps": 1, "3.nope": 1,
        "9.filename_prefix": "hack", "bad key": 1, "3.scheduler": null, "4.ckpt_name": "other.safetensors"}});
    let (n, _) = build(&p, &set_, "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["3"]["inputs"]["steps"], 33);
    assert_eq!(n["3"]["inputs"]["cfg"], 4.5);
    assert_eq!(n["3"]["inputs"]["seed"], 1234, "面板的值比自動槽位優先");
    assert_eq!(n["3"]["inputs"]["model"], json!(["4", 0]), "連線不能改");
    assert_eq!(n["3"]["inputs"]["sampler_name"], "dpmpp_2m");
    assert_eq!(n["3"]["inputs"]["scheduler"], "normal");
    assert!(n["3"]["inputs"].get("nope").is_none() && n.get("99").is_none());
    assert_eq!(n["9"]["inputs"]["filename_prefix"], "AnimaWeb/txt2img");
    assert_eq!(n["4"]["inputs"]["ckpt_name"], "other.safetensors");
}

#[test]
fn fields_from_object_info() {
    let mut g = sdxl();
    g["4"]["inputs"]["ckpt_name"] = json!("someone_elses.safetensors");
    g["20"] = json!({"class_type": "LoraLoader", "inputs": {"model": ["4", 0], "clip": ["4", 1], "lora_name": "mine.safetensors", "strength_model": 0.8, "strength_clip": 0.8}});
    g["21"] = json!({"class_type": "Mystery", "inputs": {"flag": true, "note": "hi", "n": 3, "f": 0.5}});
    let oi = json!({
        "CheckpointLoaderSimple": {"input": {"required": {"ckpt_name": [["sdxl.safetensors", "other.safetensors"]]}}},
        "KSampler": {"input": {"required": {
            "seed": ["INT", {"default": 0, "min": 0, "max": 18446744073709551615u64}],
            "steps": ["INT", {"default": 20, "min": 1, "max": 10000}],
            "cfg": ["FLOAT", {"default": 8.0, "min": 0.0, "max": 100.0, "step": 0.1, "round": 0.01}],
            "sampler_name": ["COMBO", {"options": ["euler", "dpmpp_2m"]}],
            "scheduler": [["normal", "karras"]],
            "denoise": ["FLOAT", {"default": 1.0, "min": 0.0, "max": 1.0, "step": 0.01}],
            "model": ["MODEL"], "positive": ["CONDITIONING"]}}},
        "CLIPTextEncode": {"input": {"required": {"text": ["STRING", {"multiline": true, "dynamicPrompts": true}], "clip": ["CLIP"]}}},
        "EmptyLatentImage": {"input": {"required": {"width": ["INT", {"min": 16, "max": 16384, "step": 8}], "height": ["INT", {}], "batch_size": ["INT", {}]}}},
        "LoraLoader": {"input": {"required": {"lora_name": [["mine.safetensors"]], "strength_model": ["FLOAT", {"min": -100, "max": 100}], "strength_clip": ["FLOAT", {}]}}},
        "SaveImage": {"input": {"required": {"filename_prefix": ["STRING", {}]}}},
        "VAEDecode": {"input": {"required": {}}}
    });
    let fs = fields(&g, "txt2img", &oi);
    let f = |key: &str| fs.iter().find(|f| f["key"] == key).unwrap_or_else(|| panic!("沒有欄位 {key}"));
    // 連線不列
    assert!(fs.iter().all(|f| f["input"] != "model" && f["input"] != "clip" && f["input"] != "samples"));
    // 取樣參數：常用，型別範圍從 object_info 來
    let steps = f("3.steps");
    assert_eq!((steps["type"].as_str(), steps["group"].as_str(), steps["auto"].as_bool()), (Some("INT"), Some("common"), Some(false)));
    assert_eq!((steps["min"].as_i64(), steps["max"].as_i64(), steps["value"].as_i64()), (Some(1), Some(10000), Some(20)));
    assert_eq!(f("3.cfg")["type"], "FLOAT");
    assert_eq!(f("3.cfg")["step"], 0.1);
    // 新舊兩種下拉寫法
    assert_eq!(f("3.sampler_name")["type"], "COMBO");
    assert_eq!(f("3.sampler_name")["options"], json!(["euler", "dpmpp_2m"]));
    assert_eq!(f("3.scheduler")["options"], json!(["normal", "karras"]));
    // 主模型檔：常用；選項裡沒有 → missing
    let ckpt = f("4.ckpt_name");
    assert_eq!((ckpt["group"].as_str(), ckpt["missing"].as_bool(), ckpt["type"].as_str()), (Some("common"), Some(true), Some("COMBO")));
    assert_eq!(f("3.sampler_name")["missing"], false);
    // LoRA 節點：檔名和強度常用
    assert_eq!(f("20.lora_name")["group"], "common");
    assert_eq!(f("20.strength_model")["group"], "common");
    assert_eq!(f("20.strength_clip")["type"], "FLOAT");
    // 生圖站自己填的：auto
    assert_eq!(f("6.text")["auto"], true);
    assert_eq!(f("7.text")["auto"], true);
    assert_eq!(f("6.text")["multiline"], true);
    assert_eq!(f("3.seed")["auto"], true);
    assert_eq!(f("5.width")["auto"], true);
    assert_eq!(f("5.batch_size")["auto"], true);
    assert_eq!(f("9.filename_prefix")["auto"], true);
    assert_eq!(f("3.denoise")["group"], "common");
    // 圖生圖時寬高不是自動填的
    let fs2 = fields(&g, "img2img", &oi);
    assert_eq!(fs2.iter().find(|f| f["key"] == "5.width").unwrap()["auto"], false);
    // 這台 ComfyUI 沒有的節點：看值猜型別、標 node_missing
    assert_eq!(f("21.flag")["type"], "BOOLEAN");
    assert_eq!(f("21.note")["type"], "STRING");
    assert_eq!(f("21.n")["type"], "INT");
    assert_eq!(f("21.f")["type"], "FLOAT");
    assert_eq!(f("21.flag")["node_missing"], true);
    assert_eq!(f("3.steps")["node_missing"], false);
    assert_eq!(f("21.flag")["group"], "advanced");
    // 沒拿到 object_info（空物件）：全部看值猜，不亂標缺節點
    let blind = fields(&g, "txt2img", &json!({}));
    assert!(blind.iter().all(|f| f["node_missing"] == false));
    assert_eq!(blind.iter().find(|f| f["key"] == "3.steps").unwrap()["type"], "INT");
}

#[test]
fn mark_built_in_graph_for_export() {
    // 內建 Anima 文生圖：graphs::build 組出來的
    let dir = std::env::temp_dir();
    let p = json!({"mode": "txt2img", "family": "anima", "model": "anima-test.safetensors", "prompt": "1girl, {red|blue} hair", "negative": "bad hands",
                   "seed": 4, "width": 1024, "height": 1024, "steps": 25, "cfg": 4.5, "sampler": "euler", "scheduler": "simple"});
    let (nodes_, info) = graphs::build(&p, &dir, 0).unwrap();
    let mut pp = p.clone();
    pp["prompt_resolved"] = info["prompt"].clone();
    pp["negative_resolved"] = info["negative"].clone();
    let marked = mark_for_export(&nodes_, &pp);
    let m = marked.as_object().unwrap();
    let texts: Vec<&str> = m.values().filter(|n| n["class_type"] == "CLIPTextEncode").filter_map(|n| n["inputs"]["text"].as_str()).collect();
    assert!(texts.contains(&"{{prompt}}") && texts.contains(&"{{negative}}"), "{texts:?}");
    let unet = m.values().find(|n| n["class_type"] == "UNETLoader").unwrap();
    assert_eq!(unet["_meta"]["title"], "{{model}}");
    let ks = m.values().find(|n| n["class_type"] == "KSampler").unwrap();
    assert_eq!(ks["_meta"]["title"], "{{sampler}}");
    // 記下模式：匯入時自動判斷
    let save = m.values().find(|n| n["class_type"] == "SaveImage").unwrap();
    assert_eq!(save["_meta"]["title"], "{{mode:txt2img}} {{family:anima}}");
    assert_eq!(mode_mark(&marked), Some("txt2img"));
    assert_eq!(family_mark(&marked).as_deref(), Some("anima"));
    // 原本的圖沒被動到
    assert!(nodes_.values().all(|n| n.get("_meta").is_none()));
    // 匯回去：看得懂，提示詞用標記，模型和取樣器找得到
    let a = analyze(&marked, "txt2img").unwrap();
    assert!(a.placeholder && a.negative_placeholder);
    assert_eq!(a.model.as_ref().map(|s| s.marked), Some(true));
    assert!(a.samplers.iter().any(|s| s.marked));
    // 再建一次，同種子同參數 → 跟內建一樣的節點圖（取代內建功能）
    let set_ = json!({"name": "builtin", "graphs": {"txt2img": marked}, "source": "builtin"});
    let p2 = json!({"prompt": "1girl, {red|blue} hair", "negative": "bad hands", "seed": 4, "width": 1024, "height": 1024, "model": "anima-test.safetensors",
                    "wf_model_from_page": true, "family": "anima", "steps": 25, "cfg": 4.5, "sampler": "euler", "scheduler": "simple"});
    let (rebuilt, info2) = build(&p2, &set_, "txt2img", &dir, 0).unwrap();
    assert_eq!(info2["prompt"], info["prompt"]);
    for (id, n) in &nodes_ {
        assert_eq!(rebuilt[id]["class_type"], n["class_type"], "{id}");
        assert_eq!(rebuilt[id]["inputs"], n["inputs"], "節點 {id}");
    }
    assert_eq!(rebuilt.len(), nodes_.len());
}

#[test]
fn mark_inpaint_and_refs_for_export() {
    let d = input_dir("mark");
    let p = json!({"mode": "inpaint", "family": "anima", "model": "anima-test.safetensors", "prompt": "fix", "negative": "", "seed": 1,
                   "init_image": "base.png", "mask": "mask.png", "denoise": 1.0, "steps": 20, "cfg": 4, "sampler": "euler", "scheduler": "simple"});
    let (n, _) = graphs::build(&p, &d, 0).unwrap();
    let marked = mark_for_export(&n, &p);
    let titles: Vec<(String, String)> = marked
        .as_object()
        .unwrap()
        .values()
        .filter_map(|n| Some((n["class_type"].as_str()?.to_string(), n["_meta"]["title"].as_str()?.to_string())))
        .collect();
    assert!(titles.contains(&("LoadImage".into(), "{{image}}".into())), "{titles:?}");
    assert!(titles.contains(&("LoadImageMask".into(), "{{mask}}".into())), "{titles:?}");
    // 匯回去：遮罩、輸入圖都找得到，模式認得出來
    let a = analyze(&marked, "inpaint").unwrap();
    assert!(a.image.is_some() && a.mask.is_some());
    assert_eq!(mode_mark(&marked), Some("inpaint"));
    // 多圖參考的 {{refN}}：直接用 Load Image 節點測
    let mut g = Nodes::new();
    g.insert("1".into(), json!({"class_type": "LoadImage", "inputs": {"image": "a.png"}, "_meta": {"title": "我的圖"}}));
    g.insert("2".into(), json!({"class_type": "LoadImage", "inputs": {"image": "b.png"}}));
    let p = json!({"refs": [{"image": "a.png"}, {"image": "b.png"}]});
    let out = mark_for_export(&g, &p);
    assert_eq!(out["1"]["_meta"]["title"], "我的圖 {{ref1}}", "原本的標題保留");
    assert_eq!(out["2"]["_meta"]["title"], "{{ref2}}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn mode_mark_needs_a_known_mode() {
    let g = |t: &str| json!({"1": {"class_type": "SaveImage", "inputs": {}, "_meta": {"title": t}}});
    assert_eq!(mode_mark(&g("存檔 {{mode:upscale}}")), Some("upscale"));
    assert_eq!(mode_mark(&g("{{mode:video}}")), None);
    assert_eq!(mode_mark(&g("Save Image")), None);
    assert_eq!(mode_mark(&json!({})), None);
    assert_eq!(mode_mark(&json!("不是節點圖")), None);
}

#[test]
fn family_mark_reads_known_codes_only() {
    let g = |t: &str| json!({"1": {"class_type": "SaveImage", "inputs": {}, "_meta": {"title": t}}});
    assert_eq!(family_mark(&g("{{mode:upscale}} {{family:anima}}")).as_deref(), Some("anima"));
    assert_eq!(family_mark(&g("存檔 {{family:qwen21}}")).as_deref(), Some("qwen21"));
    // other、custom、怪字元、沒收尾都不算
    assert_eq!(family_mark(&g("{{family:other}}")), None);
    assert_eq!(family_mark(&g("{{family:custom}}")), None);
    assert_eq!(family_mark(&g("{{family:a b}}")), None);
    assert_eq!(family_mark(&g("{{family:}}")), None);
    assert_eq!(family_mark(&g("{{family:anima")), None);
    assert_eq!(family_mark(&g("Save Image")), None);
    assert_eq!(family_mark(&json!("不是節點圖")), None);
    // 匯出時：family 是 other／custom 就不寫
    let mut n = Nodes::new();
    n.insert("9".into(), json!({"class_type": "SaveImage", "inputs": {"images": ["8", 0]}}));
    for (fam, want) in [("anima", "{{mode:upscale}} {{family:anima}}"), ("other", "{{mode:upscale}}"), ("custom", "{{mode:upscale}}")] {
        let out = mark_for_export(&n, &json!({"mode": "upscale", "family": fam}));
        assert_eq!(out["9"]["_meta"]["title"], want, "{fam}");
    }
}

/// 還沒放圖就匯出：補佔位圖（檔名固定、已經有就不重寫），組得出圖、標記照樣找得到
#[test]
fn export_fills_missing_images() {
    let d = input_dir("holder");
    let base = |mode: &str| {
        json!({"mode": mode, "family": "anima", "model": "anima-test.safetensors", "prompt": "x", "negative": "", "seed": 1, "denoise": 0.6,
               "steps": 20, "cfg": 4, "sampler": "euler", "scheduler": "simple", "width": 1024, "height": 1024})
        .as_object()
        .unwrap()
        .clone()
    };
    // 文生圖不用圖
    let mut p = base("txt2img");
    assert!(export_placeholders(&mut p, &d).unwrap().is_empty());
    assert!(p.get("init_image").is_none());
    // 圖生圖：灰色 1024×1024
    let mut p = base("img2img");
    assert_eq!(export_placeholders(&mut p, &d).unwrap(), vec!["image"]);
    assert_eq!(p["init_image"], EXPORT_PLACEHOLDER);
    assert_eq!(image::image_dimensions(d.join(EXPORT_PLACEHOLDER)).unwrap(), (1024, 1024));
    // 局部重繪、有輸入圖沒遮罩：遮罩跟輸入圖一樣大，中間是白的
    let mut p = base("inpaint");
    p.insert("init_image".into(), json!("base.png"));
    assert_eq!(export_placeholders(&mut p, &d).unwrap(), vec!["mask"]);
    assert_eq!(p["init_image"], "base.png");
    assert_eq!(p["mask"], "anima_export_mask_8x6.png");
    let m = image::open(d.join("anima_export_mask_8x6.png")).unwrap().to_rgb8();
    assert_eq!(m.get_pixel(4, 3).0, [255, 255, 255]);
    assert_eq!(m.get_pixel(0, 0).0, [0, 0, 0]);
    // 暫存檔都改名完了
    assert!(std::fs::read_dir(&d).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".part")));
    // 局部重繪、什麼都沒有：兩個都補，組得出圖，{{image}}、{{mask}} 標得上
    let mut p = base("inpaint");
    assert_eq!(export_placeholders(&mut p, &d).unwrap(), vec!["image", "mask"]);
    assert_eq!(p["mask"], "anima_export_mask_1024x1024.png");
    let pv = Value::Object(p);
    let (n, _) = graphs::build(&pv, &d, 0).unwrap();
    let marked = mark_for_export(&n, &pv);
    let a = analyze(&marked, "inpaint").unwrap();
    assert!(a.image.is_some() && a.mask.is_some());
    // 多圖參考：補一張參考圖；已經有參考圖就不動
    let mut p = base("multiref");
    assert_eq!(export_placeholders(&mut p, &d).unwrap(), vec!["ref"]);
    assert_eq!(p["refs"], json!([{"image": EXPORT_PLACEHOLDER}]));
    let mut p = base("multiref");
    p.insert("refs".into(), json!([{"image": "base.png"}]));
    assert!(export_placeholders(&mut p, &d).unwrap().is_empty());
    // 放大：已經有輸入圖就不動
    let mut p = base("upscale");
    p.insert("init_image".into(), json!("base.png"));
    assert!(export_placeholders(&mut p, &d).unwrap().is_empty());
    // 輸入圖的檔不見了：講清楚怎麼辦，不寫遮罩
    let mut p = base("inpaint");
    p.insert("init_image".into(), json!("gone.png"));
    assert!(export_placeholders(&mut p, &d).unwrap_err().starts_with("找不到輸入圖片：gone.png"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn old_format_is_read_as_txt2img() {
    let d = std::env::temp_dir().join(format!("anima_image_wf_old_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("舊的.json"), serde_json::to_string(&json!({"name": "舊的", "added": 1.5, "graph": sdxl()})).unwrap()).unwrap();
    let loaded = load(&d, "舊的").unwrap();
    assert_eq!(modes_of(&loaded), vec!["txt2img"]);
    assert_eq!(loaded["graphs"]["txt2img"], sdxl());
    assert_eq!(loaded["options"]["page_sampler"], false);
    assert_eq!(loaded["source"], "import");
    assert!(loaded.get("graph").is_none());
    let l = list(&d);
    assert_eq!(l.len(), 1);
    assert_eq!(l[0]["modes"], json!(["txt2img"]));
    assert_eq!(l[0]["info"]["placeholder"], false);
    assert_eq!(l[0]["model_file"], "sdxl.safetensors");
    assert!(l[0].get("error").is_none());
    // 檔案沒被改
    assert!(std::fs::read_to_string(d.join("舊的.json")).unwrap().contains("\"graph\""));
    // 舊格式的組可以直接拿來生圖
    let (n, _) = build(&json!({"prompt": "x", "seed": 0}), &loaded, "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["6"]["inputs"]["text"], "x");
    // 加一個模式進去：舊的 txt2img 保留，檔案變新格式
    save(&d, "", Some("舊的"), "img2img", &sdxl_img2img(), &Meta::default()).unwrap();
    let again = load(&d, "舊的").unwrap();
    assert_eq!(modes_of(&again), vec!["txt2img", "img2img"]);
    assert!(!std::fs::read_to_string(d.join("舊的.json")).unwrap().contains("\"graph\":"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn store_sets_and_modes() {
    let d = std::env::temp_dir().join(format!("anima_image_wf_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let meta = Meta { family: Some("sdxl".into()), source: None };
    let e = save(&d, "我的 SDXL", None, "txt2img", &sdxl(), &meta).unwrap();
    assert_eq!(e["id"], "我的 SDXL");
    assert_eq!(e["family"], "sdxl");
    assert_eq!(e["modes"], json!(["txt2img"]));
    assert_eq!(list(&d).len(), 1);
    assert!(load(&d, "我的 SDXL").is_ok());
    assert!(load(&d, "../x").is_err());
    // 同名再存另一個模式：加進去，不是覆蓋
    let e = save(&d, "我的 SDXL", None, "img2img", &sdxl_img2img(), &Meta::default()).unwrap();
    assert_eq!(e["modes"], json!(["txt2img", "img2img"]));
    assert_eq!(e["family"], "sdxl", "沒給家族：不動");
    assert!(e["summary"]["img2img"]["image"].is_object());
    // 指定既有的組；組不存在要報錯
    save(&d, "ignored", Some("我的 SDXL"), "inpaint", &sdxl_inpaint(), &Meta { family: None, source: Some("builtin".into()) }).unwrap();
    let w = load(&d, "我的 SDXL").unwrap();
    assert_eq!(w["name"], "我的 SDXL", "指定組：名字不變");
    assert_eq!(w["source"], "builtin");
    assert_eq!(modes_of(&w), vec!["txt2img", "img2img", "inpaint"]);
    assert!(save(&d, "x", Some("不存在"), "txt2img", &sdxl(), &Meta::default()).unwrap_err().contains("找不到"));
    // 看不懂的圖不存、不弄壞原本的
    let e = save(&d, "我的 SDXL", None, "upscale", &sdxl(), &Meta::default()).unwrap_err();
    assert!(e.contains("輸入圖"), "{e}");
    assert!(save(&d, "  ", None, "txt2img", &sdxl(), &Meta::default()).unwrap_err().contains("名字"));
    assert_eq!(modes_of(&load(&d, "我的 SDXL").unwrap()).len(), 3);
    // 選項
    let e = set_options(&d, "我的 SDXL", true).unwrap();
    assert_eq!(e["options"]["page_sampler"], true);
    assert_eq!(load(&d, "我的 SDXL").unwrap()["options"]["page_sampler"], true);
    // 刪一個模式、刪到最後一個整組刪掉、整組刪
    assert_eq!(remove(&d, "我的 SDXL", Some("inpaint")), Ok(false));
    assert!(remove(&d, "我的 SDXL", Some("inpaint")).unwrap_err().contains("沒有"));
    assert_eq!(modes_of(&load(&d, "我的 SDXL").unwrap()), vec!["txt2img", "img2img"]);
    assert_eq!(remove(&d, "我的 SDXL", Some("txt2img")), Ok(false));
    assert_eq!(remove(&d, "我的 SDXL", Some("img2img")), Ok(true));
    assert!(list(&d).is_empty());
    save(&d, "再來", None, "txt2img", &sdxl(), &Meta::default()).unwrap();
    assert_eq!(remove(&d, "再來", None), Ok(true));
    assert!(remove(&d, "再來", None).is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn feature_flow_selection() {
    let flows = json!({"anima.inpaint": "我的重繪", "qwen21.upscale": "", "sdxl.txt2img": "x"});
    assert_eq!(pick_flow(&flows, "anima", "inpaint", false), Some("我的重繪"));
    // 請求硬要用內建的、沒指定、指定的是空字串、模式不是工作流組支援的
    assert_eq!(pick_flow(&flows, "anima", "inpaint", true), None);
    assert_eq!(pick_flow(&flows, "anima", "txt2img", false), None);
    assert_eq!(pick_flow(&flows, "qwen21", "upscale", false), None);
    assert_eq!(pick_flow(&flows, "moss", "inpaint", false), None);
    assert_eq!(pick_flow(&json!({"anima.video": "a", "anima.strip": "a"}), "anima", "video", false), None);
    assert_eq!(pick_flow(&json!({"anima.strip": "a"}), "anima", "strip", false), None);
    assert_eq!(pick_flow(&json!({}), "anima", "inpaint", false), None);
    assert_eq!(pick_flow(&Value::Null, "anima", "inpaint", false), None);
    // 鍵的格式
    assert!(flow_key_ok("anima.inpaint") && flow_key_ok("sdxl.multiref"));
    assert!(!flow_key_ok("anima") && !flow_key_ok(".inpaint") && !flow_key_ok("anima.video") && !flow_key_ok("a b.txt2img") && !flow_key_ok("anima.inpaint.x"));
}

// ---------------------------------------------------------------- 老手的工作流（2026-10-22 放寬）
/// SDXL 的雙框編碼節點＋只有 Preview Image：以前「找不到存圖的節點」「找不到提示詞」整個不收
#[test]
fn sdxl_dual_text_and_preview_only() {
    let mut g = sdxl();
    g["6"] = json!({"class_type": "CLIPTextEncodeSDXL", "inputs": {"text_g": "a cat", "text_l": "a cat", "width": 1024, "height": 1024,
                     "crop_w": 0, "crop_h": 0, "target_width": 1024, "target_height": 1024, "clip": ["4", 1]}});
    g["9"] = json!({"class_type": "PreviewImage", "inputs": {"images": ["8", 0]}});
    // 旁邊多一個沒接圖的 Save Image：忽略，不報錯
    g["20"] = json!({"class_type": "SaveImage", "inputs": {"filename_prefix": "x"}});
    let a = analyze(&g, "txt2img").unwrap();
    assert_eq!(a.prompt, vec![("6".into(), "text_g".into()), ("6".into(), "text_l".into())]);
    assert_eq!(a.outputs, vec!["9".to_string()]);
    let (n, _) = build(&json!({"prompt": "a dog", "seed": 1, "width": 1024, "height": 1024}), &wf(g), "txt2img", Path::new("."), 0).unwrap();
    assert_eq!((n["6"]["inputs"]["text_g"].as_str(), n["6"]["inputs"]["text_l"].as_str()), (Some("a dog"), Some("a dog")));
    assert_eq!(n["9"]["class_type"], "SaveImage", "預覽節點換成存圖，圖庫才收得到");
    assert_eq!(n["9"]["inputs"]["images"], json!(["8", 0]));
    assert_eq!(n["9"]["inputs"]["filename_prefix"], "AnimaWeb/txt2img");
    // WAS 的 Image Save 也算；同時有 SaveImage 時只算 SaveImage（不會變成兩張）
    let mut g2 = sdxl();
    g2["21"] = json!({"class_type": "Image Save", "inputs": {"images": ["8", 0], "output_path": "x"}});
    g2["22"] = json!({"class_type": "PreviewImage", "inputs": {"images": ["8", 0]}});
    assert_eq!(analyze(&g2, "txt2img").unwrap().outputs, vec!["9".to_string()]);
    g2.as_object_mut().unwrap().remove("9");
    assert_eq!(analyze(&g2, "txt2img").unwrap().outputs, vec!["21".to_string()]);
    // 影片、Latent 的存檔節點不算圖片輸出
    let mut g3 = sdxl();
    g3["9"] = json!({"class_type": "SaveAnimatedWEBP", "inputs": {"images": ["8", 0]}});
    assert!(analyze(&g3, "txt2img").unwrap_err().contains("找不到存圖的節點"));
}

/// Flux：CLIPTextEncodeFlux（clip_l＋t5xxl）、Guider＋SamplerCustomAdvanced；「用生成頁的步數…」改 BasicScheduler／KSamplerSelect；寬高對齊 16
#[test]
fn flux_text_chain_sampler_and_align() {
    let g = json!({
        "1": {"class_type": "UNETLoader", "inputs": {"unet_name": "flux1-dev.safetensors", "weight_dtype": "default"}},
        "2": {"class_type": "CLIPTextEncodeFlux", "inputs": {"clip_l": "a cat", "t5xxl": "a cat", "guidance": 3.5, "clip": ["12", 0]}},
        "3": {"class_type": "BasicGuider", "inputs": {"model": ["1", 0], "conditioning": ["2", 0]}},
        "4": {"class_type": "BasicScheduler", "inputs": {"model": ["1", 0], "scheduler": "simple", "steps": 20, "denoise": 1.0}},
        "5": {"class_type": "RandomNoise", "inputs": {"noise_seed": 1}},
        "6": {"class_type": "KSamplerSelect", "inputs": {"sampler_name": "euler"}},
        "7": {"class_type": "SamplerCustomAdvanced", "inputs": {"noise": ["5", 0], "guider": ["3", 0], "sampler": ["6", 0], "sigmas": ["4", 0], "latent_image": ["10", 0]}},
        "8": {"class_type": "VAEDecode", "inputs": {"samples": ["7", 0], "vae": ["11", 0]}},
        "9": {"class_type": "SaveImage", "inputs": {"images": ["8", 0], "filename_prefix": "flux"}},
        "10": {"class_type": "EmptySD3LatentImage", "inputs": {"width": 1024, "height": 1024, "batch_size": 1}},
        "11": {"class_type": "VAELoader", "inputs": {"vae_name": "ae.safetensors"}},
        "12": {"class_type": "DualCLIPLoader", "inputs": {"clip_name1": "clip_l.safetensors", "clip_name2": "t5xxl.safetensors", "type": "flux"}}
    });
    let a = analyze(&g, "txt2img").unwrap();
    assert_eq!(a.prompt, vec![("2".into(), "clip_l".into()), ("2".into(), "t5xxl".into())]);
    assert!(a.page_sampler_ok(), "BasicScheduler、KSamplerSelect 可以套生成頁的步數、取樣器");
    let mut set_ = wf(g);
    set_["options"] = json!({"page_sampler": true});
    let p = json!({"prompt": "a dog", "seed": 9, "width": 1000, "height": 1000, "steps": 28, "sampler": "dpmpp_2m", "scheduler": "beta"});
    let (n, _) = build(&p, &set_, "txt2img", Path::new("."), 0).unwrap();
    assert_eq!((n["2"]["inputs"]["clip_l"].as_str(), n["2"]["inputs"]["t5xxl"].as_str()), (Some("a dog"), Some("a dog")));
    assert_eq!(n["5"]["inputs"]["noise_seed"], 9);
    assert_eq!(n["4"]["inputs"]["steps"], 28);
    assert_eq!(n["4"]["inputs"]["scheduler"], "beta");
    assert_eq!(n["6"]["inputs"]["sampler_name"], "dpmpp_2m");
    assert_eq!(n["10"]["inputs"]["width"], 992, "Flux 對齊 16");
    // SDXL 照舊對齊 8
    let (n, _) = build(&json!({"prompt": "x", "seed": 1, "width": 1000, "height": 1000}), &wf(sdxl()), "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["5"]["inputs"]["width"], 1000);
}

/// 種子、寬高、提示詞接在 Primitive 這類節點上：改那個節點（以前種子改不到，每次同一張）
#[test]
fn primitive_seed_size_and_text() {
    let mut g = sdxl();
    g["30"] = json!({"class_type": "PrimitiveInt", "inputs": {"value": 5}});
    g["31"] = json!({"class_type": "PrimitiveStringMultiline", "inputs": {"value": "a cat"}});
    g["32"] = json!({"class_type": "PrimitiveInt", "inputs": {"value": 768}});
    g["3"]["inputs"]["seed"] = json!(["30", 0]);
    g["6"]["inputs"]["text"] = json!(["31", 0]);
    g["5"]["inputs"]["width"] = json!(["32", 0]);
    let a = analyze(&g, "txt2img").unwrap();
    assert_eq!(a.prompt, vec![("31".into(), "value".into())]);
    assert_eq!(a.seeds, vec![("30".into(), "value".into())]);
    assert!(a.warnings.is_empty(), "{:?}", a.warnings);
    let (n, info) = build(&json!({"prompt": "a dog", "seed": 42, "width": 640, "height": 512}), &wf(g.clone()), "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["31"]["inputs"]["value"], "a dog");
    assert_eq!(n["30"]["inputs"]["value"], 42);
    assert_eq!(n["32"]["inputs"]["value"], 640);
    assert_eq!(n["5"]["inputs"]["width"], json!(["32", 0]), "連線保留");
    assert_eq!(n["5"]["inputs"]["height"], 512);
    assert_eq!((info["width"].as_i64(), info["height"].as_i64()), (Some(640), Some(512)));
    // 接到看不懂的節點：收，但提醒
    g["30"] = json!({"class_type": "SomeCustomSeed", "inputs": {"mode": "random"}});
    let a = analyze(&g, "txt2img").unwrap();
    assert!(a.warnings.iter().any(|w| w.contains("種子") && w.contains("#30")), "{:?}", a.warnings);
}

/// SDXL base＋refiner 各一個文字框（文字一樣）＋FaceDetailer 自己的提示詞：base、refiner 一起換，FaceDetailer 保留並提醒
#[test]
fn refiner_and_face_detailer_prompts() {
    let mut g = sdxl();
    g["13"] = json!({"class_type": "CLIPTextEncode", "inputs": {"text": "a cat", "clip": ["4", 1]}});
    g["14"] = json!({"class_type": "KSamplerAdvanced", "inputs": {"noise_seed": 1, "steps": 25, "cfg": 7, "sampler_name": "euler", "scheduler": "normal",
                     "add_noise": "disable", "start_at_step": 20, "end_at_step": 25, "return_with_leftover_noise": "disable",
                     "model": ["4", 0], "positive": ["13", 0], "negative": ["7", 0], "latent_image": ["3", 0]}});
    g["8"]["inputs"]["samples"] = json!(["14", 0]);
    g["15"] = json!({"class_type": "CLIPTextEncode", "inputs": {"text": "detailed face", "clip": ["4", 1]}});
    g["16"] = json!({"class_type": "FaceDetailer", "inputs": {"image": ["8", 0], "model": ["4", 0], "positive": ["15", 0], "negative": ["7", 0],
                     "seed": 1, "steps": 20, "cfg": 7, "sampler_name": "euler", "scheduler": "normal", "denoise": 0.5}});
    g["9"]["inputs"]["images"] = json!(["16", 0]);
    let a = analyze(&g, "txt2img").unwrap();
    assert_eq!(a.prompt, vec![("6".into(), "text".into()), ("13".into(), "text".into())]);
    assert!(a.warnings.iter().any(|w| w.contains("FaceDetailer")), "{:?}", a.warnings);
    assert_eq!(a.negative, vec![("7".into(), "text".into())]);
    let (n, _) = build(&json!({"prompt": "a dog", "negative": "ugly", "seed": 1}), &wf(g), "txt2img", Path::new("."), 0).unwrap();
    assert_eq!((n["6"]["inputs"]["text"].as_str(), n["13"]["inputs"]["text"].as_str()), (Some("a dog"), Some("a dog")));
    assert_eq!(n["15"]["inputs"]["text"], "detailed face");
}

/// 圖生圖有 hires 第二段：重繪幅度只改輸入圖那條路上的第一個取樣節點
#[test]
fn img2img_denoise_only_first_sampler() {
    let d = input_dir("hires");
    let mut g = sdxl_img2img();
    g["40"] = json!({"class_type": "LatentUpscaleBy", "inputs": {"samples": ["3", 0], "upscale_method": "nearest-exact", "scale_by": 1.5}});
    g["41"] = json!({"class_type": "KSampler", "inputs": {"seed": 1, "steps": 15, "cfg": 7, "sampler_name": "euler", "scheduler": "normal", "denoise": 0.45,
                     "model": ["4", 0], "positive": ["6", 0], "negative": ["7", 0], "latent_image": ["40", 0]}});
    g["8"]["inputs"]["samples"] = json!(["41", 0]);
    let p = json!({"prompt": "x", "seed": 3, "init_image": "base.png", "denoise": 0.7});
    let (n, _) = build(&p, &json!({"name": "h", "graphs": {"img2img": g}}), "img2img", &d, 0).unwrap();
    assert_eq!(n["3"]["inputs"]["denoise"], 0.7);
    assert_eq!(n["41"]["inputs"]["denoise"], 0.45, "hires 第二段保留原值");
    let _ = std::fs::remove_dir_all(&d);
}

/// prompt_mode＝append：保留工作流原本的文字，生成頁的接在後面
#[test]
fn prompt_mode_append() {
    let mut set_ = wf(sdxl());
    set_["options"] = json!({"prompt_mode": "append"});
    let (n, _) = build(&json!({"prompt": "a dog", "negative": "ugly", "seed": 1}), &set_, "txt2img", Path::new("."), 0).unwrap();
    assert_eq!(n["6"]["inputs"]["text"], "a cat, a dog");
    assert_eq!(n["7"]["inputs"]["text"], "blurry, ugly");
    assert_eq!(append_text("masterpiece, ", "x"), "masterpiece, x");
    assert_eq!(append_text("", "x"), "x");
    // 選項存檔：只收 replace／append
    let dir = std::env::temp_dir().join(format!("anima_image_wf_pm_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let e = save(&dir, "pm", None, "txt2img", &sdxl(), &Meta::default()).unwrap();
    let id = e["id"].as_str().unwrap().to_string();
    assert!(set_options_all(&dir, &id, None, Some("weird")).is_err());
    set_options_all(&dir, &id, None, Some("append")).unwrap();
    assert_eq!(load(&dir, &id).unwrap()["options"]["prompt_mode"], "append");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Efficiency 的 Eff. Loader：提示詞放在載入節點的 positive／negative 字串欄位；第 1 個輸出不是 CLIP，LoRA 只接模型並提醒
#[test]
fn efficient_loader() {
    let g = json!({
        "1": {"class_type": "Efficient Loader", "inputs": {"ckpt_name": "sdxl.safetensors", "vae_name": "Baked VAE", "clip_skip": -2,
              "positive": "a cat", "negative": "blurry", "empty_latent_width": 1024, "empty_latent_height": 1024, "batch_size": 1}},
        "2": {"class_type": "KSampler", "inputs": {"seed": 1, "steps": 20, "cfg": 7, "sampler_name": "euler", "scheduler": "normal", "denoise": 1,
              "model": ["1", 0], "positive": ["1", 1], "negative": ["1", 2], "latent_image": ["1", 3]}},
        "3": {"class_type": "VAEDecode", "inputs": {"samples": ["2", 0], "vae": ["1", 4]}},
        "4": {"class_type": "SaveImage", "inputs": {"images": ["3", 0], "filename_prefix": "x"}}
    });
    let a = analyze(&g, "txt2img").unwrap();
    assert_eq!(a.prompt, vec![("1".into(), "positive".into())]);
    assert_eq!(a.negative, vec![("1".into(), "negative".into())]);
    let m = a.model.clone().unwrap();
    assert!(m.node == "1" && !m.clip, "{m:?}");
    assert!(a.warnings.iter().any(|w| w.contains("LoRA")), "{:?}", a.warnings);
    let (n, _) = build(&json!({"prompt": "a dog", "negative": "ugly", "seed": 1}), &wf(g), "txt2img", Path::new("."), 0).unwrap();
    assert_eq!((n["1"]["inputs"]["positive"].as_str(), n["1"]["inputs"]["negative"].as_str()), (Some("a dog"), Some("ugly")));
}

// ---------------------------------------------------------------- API → 畫布（UI）格式與匯回往返測試
/// 測試用的假 /object_info：以真實 ComfyUI 節點結構為底（tests/fixtures/object_info_trimmed.json），
/// 補上 img2img、inpaint、upscale、multiref（Anima SnapRef／Qwen 2.1）會用到的節點定義
fn export_object_info() -> Value {
    let mut oi: Value = serde_json::from_str(include_str!("../../tests/fixtures/object_info_trimmed.json")).unwrap();
    let m = oi.as_object_mut().unwrap();
    // 真實 ComfyUI 的 SaveImage 是 output_node=true、沒有輸出孔
    m.insert(
        "SaveImage".into(),
        json!({
            "input": {"required": {"images": ["IMAGE", {}], "filename_prefix": ["STRING", {"default": "ComfyUI"}]}},
            "input_order": {"required": ["images", "filename_prefix"]},
            "output": [],
            "output_name": [],
            "output_node": true,
            "name": "SaveImage",
            "display_name": "Save Image"
        }),
    );
    m.insert(
        "ImageScale".into(),
        json!({
            "input": {"required": {
                "image": ["IMAGE", {}],
                "upscale_method": [["nearest-exact", "bilinear", "area", "bicubic", "lanczos"], {}],
                "width": ["INT", {"default": 512, "min": 0, "max": 16384, "step": 1}],
                "height": ["INT", {"default": 512, "min": 0, "max": 16384, "step": 1}],
                "crop": [["disabled", "center"], {}]
            }},
            "input_order": {"required": ["image", "upscale_method", "width", "height", "crop"]},
            "output": ["IMAGE"],
            "output_name": ["IMAGE"],
            "name": "ImageScale",
            "display_name": "Upscale Image"
        }),
    );
    m.insert(
        "MaskToImage".into(),
        json!({
            "input": {"required": {"mask": ["MASK", {}]}},
            "input_order": {"required": ["mask"]},
            "output": ["IMAGE"],
            "output_name": ["IMAGE"],
            "name": "MaskToImage",
            "display_name": "Convert Mask to Image"
        }),
    );
    m.insert(
        "ImageToMask".into(),
        json!({
            "input": {"required": {"image": ["IMAGE", {}], "channel": [["red", "green", "blue", "alpha"], {}]}},
            "input_order": {"required": ["image", "channel"]},
            "output": ["MASK"],
            "output_name": ["MASK"],
            "name": "ImageToMask",
            "display_name": "Convert Image to Mask"
        }),
    );
    m.insert(
        "GrowMask".into(),
        json!({
            "input": {"required": {
                "mask": ["MASK", {}],
                "expand": ["INT", {"default": 0, "min": -16384, "max": 16384, "step": 1}],
                "tapered_corners": ["BOOLEAN", {"default": true}]
            }},
            "input_order": {"required": ["mask", "expand", "tapered_corners"]},
            "output": ["MASK"],
            "output_name": ["MASK"],
            "name": "GrowMask",
            "display_name": "GrowMask"
        }),
    );
    m.insert(
        "ImageBlur".into(),
        json!({
            "input": {"required": {
                "image": ["IMAGE", {}],
                "blur_radius": ["INT", {"default": 1, "min": 1, "max": 31, "step": 1}],
                "sigma": ["FLOAT", {"default": 1.0, "min": 0.1, "max": 10.0, "step": 0.1}]
            }},
            "input_order": {"required": ["image", "blur_radius", "sigma"]},
            "output": ["IMAGE"],
            "output_name": ["IMAGE"],
            "name": "ImageBlur",
            "display_name": "ImageBlur"
        }),
    );
    m.insert(
        "ImageCompositeMasked".into(),
        json!({
            "input": {
                "required": {
                    "destination": ["IMAGE", {}],
                    "source": ["IMAGE", {}],
                    "x": ["INT", {"default": 0, "min": 0, "max": 16384, "step": 1}],
                    "y": ["INT", {"default": 0, "min": 0, "max": 16384, "step": 1}],
                    "resize_source": ["BOOLEAN", {"default": false}]
                },
                "optional": {"mask": ["MASK", {}]}
            },
            "input_order": {"required": ["destination", "source", "x", "y", "resize_source"], "optional": ["mask"]},
            "output": ["IMAGE"],
            "output_name": ["IMAGE"],
            "name": "ImageCompositeMasked",
            "display_name": "ImageCompositeMasked"
        }),
    );
    m.insert(
        "UpscaleModelLoader".into(),
        json!({
            "input": {"required": {"model_name": [["4x-AnimeSharp.safetensors"], {}]}},
            "input_order": {"required": ["model_name"]},
            "output": ["UPSCALE_MODEL"],
            "output_name": ["UPSCALE_MODEL"],
            "name": "UpscaleModelLoader",
            "display_name": "Load Upscale Model"
        }),
    );
    m.insert(
        "ImageUpscaleWithModel".into(),
        json!({
            "input": {"required": {"upscale_model": ["UPSCALE_MODEL", {}], "image": ["IMAGE", {}]}},
            "input_order": {"required": ["upscale_model", "image"]},
            "output": ["IMAGE"],
            "output_name": ["IMAGE"],
            "name": "ImageUpscaleWithModel",
            "display_name": "Upscale Image (using Model)"
        }),
    );
    // SnapRefSimple（Anima 多圖參考節點）：adapter／mode／fidelity／reference／strength 與選填的 reference_2..8／strength_2..8
    let mut snap_opt = Map::new();
    let mut snap_opt_order = vec![];
    for idx in 2..=8 {
        let rk = format!("reference_{idx}");
        let sk = format!("strength_{idx}");
        snap_opt.insert(rk.clone(), json!([["none", "base.png"], {"default": "none"}]));
        snap_opt.insert(sk.clone(), json!(["FLOAT", {"default": 1.0, "min": 0.0, "max": 2.0, "step": 0.05}]));
        snap_opt_order.push(json!(rk));
        snap_opt_order.push(json!(sk));
    }
    m.insert(
        "SnapRefSimple".into(),
        json!({
            "input": {
                "required": {
                    "model": ["MODEL", {}],
                    "clip": ["CLIP", {}],
                    "vae": ["VAE", {}],
                    "adapter": ["COMBO", {"options": ["snapref_v2s_pre1.safetensors", "snapref_v2a.safetensors"]}],
                    "mode": [["Character & Style", "Character", "Style"], {}],
                    "fidelity": ["FLOAT", {"default": 0.5, "min": 0.0, "max": 1.0, "step": 0.05}],
                    "reference": [["base.png"], {"image_upload": true}],
                    "strength": ["FLOAT", {"default": 1.0, "min": 0.0, "max": 2.0, "step": 0.05}]
                },
                "optional": snap_opt
            },
            "input_order": {
                "required": ["model", "clip", "vae", "adapter", "reference", "mode", "strength", "fidelity"],
                "optional": snap_opt_order
            },
            "output": ["MODEL"],
            "output_name": ["MODEL"],
            "name": "SnapRefSimple",
            "display_name": "SnapRef (Simple)"
        }),
    );
    oi
}

/// 比對原始 API graph 與「API → UI → wf_import」轉回來的 API graph：class_type、inputs、連線、標題標記完全一致
fn assert_api_roundtrip(orig: &Value, back: &Value, case: &str) {
    let a = orig.as_object().expect("orig object");
    let b = back.as_object().expect("back object");
    assert_eq!(a.len(), b.len(), "{case}: 節點數量不同");
    for (id, na) in a {
        let nb = b.get(id).unwrap_or_else(|| panic!("{case}: 少了節點 #{id}"));
        assert_eq!(na["class_type"], nb["class_type"], "{case} #{id}: class_type 不同");
        let ia = na["inputs"].as_object().unwrap();
        let ib = nb["inputs"].as_object().unwrap();
        assert_eq!(ia.len(), ib.len(), "{case} #{id}: inputs 數量不同\norig={ia:?}\nback={ib:?}");
        for (k, va) in ia {
            let vb = ib.get(k).unwrap_or_else(|| panic!("{case} #{id}: 少了輸入 {k}"));
            if let (Some(fa), Some(fb)) = (va.as_f64(), vb.as_f64()) {
                assert!((fa - fb).abs() < 1e-9, "{case} #{id}.{k}: 數值不同 {va} vs {vb}");
            } else {
                assert_eq!(va, vb, "{case} #{id}.{k}: 值或連線不同");
            }
        }
        if let Some(t) = na["_meta"]["title"].as_str().filter(|t| !t.is_empty()) {
            assert_eq!(nb["_meta"]["title"].as_str(), Some(t), "{case} #{id}: 標題標記跑掉");
        }
    }
}

/// 走完整匯出＋匯回管線：graphs::build → mark_for_export → api_to_ui → wf_import::to_api → 比對一致
fn run_export_roundtrip(p: &Value, input: &Path, oi: &Value, case: &str) -> (Value, Value, Value) {
    let (built, info) = graphs::build(p, input, 0).unwrap_or_else(|e| panic!("{case}: build 失敗：{e}"));
    let mut marked_p = p.clone();
    marked_p["prompt_resolved"] = info["prompt"].clone();
    marked_p["negative_resolved"] = info["negative"].clone();
    let orig = mark_for_export(&built, &marked_p);

    let ui = api_to_ui(&orig, oi).unwrap_or_else(|e| panic!("{case}: api_to_ui 失敗：{e}"));
    assert_eq!(ui["version"], json!(0.4), "{case}");
    assert_eq!(ui["groups"], json!([]), "{case}");
    assert_eq!(ui["config"], json!({}), "{case}");
    assert_eq!(ui["extra"], json!({}), "{case}");
    assert!(ui["last_node_id"].as_u64().unwrap_or(0) >= built.len() as u64, "{case}");
    assert_eq!(ui["last_link_id"].as_u64(), ui["links"].as_array().map(|a| a.len() as u64), "{case}");

    let bytes = serde_json::to_vec(&ui).unwrap();
    let imp = crate::wf_import::to_api(&bytes, &format!("{case}.json"), oi)
        .unwrap_or_else(|e| panic!("{case}: wf_import::to_api 失敗：{e}"));
    assert_eq!(imp.source, "ui", "{case}");
    assert!(imp.warnings.is_empty(), "{case}: 匯回不該有警告：{:?}", imp.warnings);
    assert_api_roundtrip(&orig, &imp.graph, case);
    (orig, ui, imp.graph)
}

fn snapref_params(refs: Value) -> Value {
    json!({
        "mode": "multiref", "family": "anima", "model": "anima-test.safetensors",
        "prompt": "1girl smiling", "negative": "blurry",
        "seed": 123, "width": 1024, "height": 1024, "steps": 20, "cfg": 4.0,
        "sampler": "euler", "scheduler": "simple", "refs": refs,
        "snapref": {"mode": "char", "adapter": "snapref_v2s_pre1.safetensors", "fidelity": 0.55}
    })
}

fn multiref_set(graph: &Value) -> Value {
    json!({"name": "參考圖測試", "graphs": {"multiref": graph}})
}

#[test]
fn multiref_replacement_requires_managed_snapref() {
    let p = snapref_params(json!([{"image": "base.png"}]));
    let (mut graph, _) = graphs::build(&p, Path::new(""), 0).unwrap();
    let id = graph.iter().find(|(_, node)| class(Some(node)) == SNAPREF_CLASS).unwrap().0.clone();
    graph[&id]["_meta"]["title"] = json!("角色設定");
    assert!(!has_multiref_snapref(&multiref_set(&json!(graph))), "無匯出標記的過渡組");

    let mut old = mark_for_export(&graph, &p);
    old[&id]["_meta"]["title"] = json!("角色設定");
    assert!(has_multiref_snapref(&multiref_set(&old)), "符合窄條件的舊匯出檔");

    graph[&id]["_meta"]["title"] = json!("角色設定 {{snapref}}");
    assert!(has_multiref_snapref(&multiref_set(&json!(graph))), "明確標記的 SnapRef");

    old["999"] = json!({"class_type": "LoadImage", "inputs": {"image": "base.png"}, "_meta": {"title": "{{ref1}}"}});
    assert!(analyze(&old, "multiref").is_ok());
    assert!(!has_multiref_snapref(&multiref_set(&old)), "使用 LoadImage 參考圖的工作流組");
}

#[test]
fn snapref_import_markers_and_fields() {
    let p = snapref_params(json!([{"image": "base.png"}]));
    let (mut built, _) = graphs::build(&p, Path::new(""), 0).unwrap();
    let id = built.iter().find(|(_, node)| class(Some(node)) == SNAPREF_CLASS).unwrap().0.clone();
    built[&id]["_meta"]["title"] = json!("角色設定");
    let marked = mark_for_export(&built, &p);
    assert_eq!(marked[&id]["_meta"]["title"], "角色設定 {{snapref}}");
    assert_eq!(marked[&id]["inputs"], built[&id]["inputs"]);
    let a = analyze(&marked, "multiref").unwrap();
    let summary = a.summary(&marked);
    assert_eq!(summary["refs"].as_array().unwrap().len(), 8);
    assert_eq!(summary["refs"][7]["node"], id);
    assert_eq!(summary["refs"][7]["n"], 8);
    assert_eq!(summary["refs"][7]["reference"], "reference_8");
    assert_eq!(summary["refs"][7]["strength"], "strength_8");

    let mut old = marked.clone();
    old[&id]["_meta"]["title"] = json!("角色設定");
    assert_eq!(analyze(&old, "multiref").unwrap().snapref, a.snapref);
    for (export_mark, replacement) in [("{{mode:multiref}}", ""), ("{{family:anima}}", "{{family:qwen21}}")] {
        let output = &a.outputs[0];
        let mut g = old.clone();
        let title = g[output]["_meta"]["title"].as_str().unwrap().replace(export_mark, replacement);
        g[output]["_meta"]["title"] = json!(title);
        assert!(analyze(&g, "multiref").unwrap_err().contains("多圖參考需要參考圖"));
    }
    let mut g = old.clone();
    g["999"] = old[&id].clone();
    assert!(analyze(&g, "multiref").unwrap_err().contains("多圖參考需要參考圖"));
    g["999"] = marked[&id].clone();
    g[&id] = marked[&id].clone();
    let e = analyze(&g, "multiref").unwrap_err();
    assert!(e.contains("只能標一顆 SnapRefSimple") && e.contains("#999"), "{e}");
    g["999"] = json!({"class_type": "LoadImage", "inputs": {"image": "base.png"}, "_meta": {"title": "{{snapref}}"}});
    let e = analyze(&g, "multiref").unwrap_err();
    assert!(e.contains("只能用在 SnapRefSimple") && e.contains("#999"), "{e}");
    g["999"]["_meta"]["title"] = json!("{{ref1}}");
    assert!(analyze(&g, "multiref").unwrap_err().contains("爭用參考圖編號"));
    g[&id] = old[&id].clone();
    let load_image = analyze(&g, "multiref").unwrap();
    assert!(load_image.snapref.is_none());
    assert_eq!(load_image.refs, vec![(1, "999".into())]);

    for (key, next) in [
        ("reference", None),
        ("reference_2", None),
        ("reference_3", Some(json!(["999", 0]))),
        ("strength_3", Some(json!(["999", 0]))),
    ] {
        let mut g = marked.clone();
        let inputs = g[&id]["inputs"].as_object_mut().unwrap();
        let expected = if let Some(v) = next {
            inputs.insert(key.into(), v);
            "接了連線"
        } else {
            inputs.shift_remove(key);
            "缺少"
        };
        let err = analyze(&g, "multiref").unwrap_err();
        assert!(err.contains(&format!("#{id}")) && err.contains(key) && err.contains(expected), "{err}");
    }
}

#[test]
fn snapref_import_capacity_and_request_validation() {
    let d = input_dir("snapref_capacity");
    let oi = export_object_info();
    let p = snapref_params(json!([{"image": "base.png"}]));
    let (_, mut ui, _) = run_export_roundtrip(&p, &d, &oi, "snapref_capacity");
    let snap = ui["nodes"].as_array_mut().unwrap().iter_mut().find(|n| n["type"] == SNAPREF_CLASS).unwrap();
    let widgets = snap["widgets_values"].as_array_mut().unwrap();
    // 模擬只保留四組參考圖欄位的畫布存檔。
    widgets.truncate(widgets.len() - 8);
    let import = crate::wf_import::to_api(&serde_json::to_vec(&ui).unwrap(), "snapref_four.json", &oi).unwrap();
    let a = analyze(&import.graph, "multiref").unwrap();
    let snap = a.snapref.unwrap();
    assert_eq!(snap.slots.len(), 4);
    let set_ = multiref_set(&import.graph);
    let request = |refs| build(&json!({"prompt": "x", "refs": refs}), &set_, "multiref", &d, 0);
    let (g, _) = request(json!(vec![json!({"image": "base.png"}); 4])).unwrap();
    assert_eq!(g[&snap.node]["inputs"]["reference_4"], "base.png");
    assert!(g[&snap.node]["inputs"].get("reference_5").is_none());
    for (refs, expected) in [
        (json!(vec![json!({"image": "base.png"}); 5]), "最多可放 4 張參考圖，收到 5 張"),
        (json!([]), "請先加入至少一張參考圖"),
        (json!([{"image": "missing.png"}]), "找不到輸入圖片：missing.png"),
        (json!([{"image": "base.png", "strength": 2.05}]), "強度必須介於 0 和 2 之間"),
        (json!([{"image": "base.png", "strength": -0.05}]), "強度必須介於 0 和 2 之間"),
    ] {
        let err = request(refs).unwrap_err().0;
        assert!(err.contains(expected), "{err}");
    }
    for name in ["..", ".", "../base.png", "sub/base.png", "sub\\base.png", "C:base.png", "none", ""] {
        let err = request(json!([{"image": name}])).unwrap_err().0;
        assert!(err.contains("第 1 張參考圖需要 input 資料夾內的檔名"), "{name}: {err}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// 涵蓋所有可匯出模式（txt2img、img2img、inpaint、upscale、multiref）：
/// Anima 全 5 模式＋Qwen 2.1 multiref＋SDXL txt2img 全部轉畫布再匯回，並通過 image_wf::analyze
#[test]
fn api_to_ui_roundtrip_all_export_modes() {
    let oi = export_object_info();
    let d = input_dir("ui_rt");
    image::RgbImage::from_pixel(8, 6, image::Rgb([40, 80, 120])).save(d.join("ref2.png")).unwrap();

    // 1. Anima 文生圖（含 LoRA 與隨機詞）
    let p = json!({
        "mode": "txt2img", "family": "anima", "model": "anima-test.safetensors",
        "prompt": "1girl, {red|blue} hair", "negative": "bad hands",
        "seed": 42, "width": 1024, "height": 1024, "steps": 25, "cfg": 4.5,
        "sampler": "euler", "scheduler": "simple",
        "loras": [{"name": "style.safetensors", "strength": 0.7, "enabled": true}]
    });
    let (_, ui, back) = run_export_roundtrip(&p, &d, &oi, "anima_txt2img");
    if let Ok(dump) = std::env::var("ANIMA_DUMP_UI_SAMPLE") {
        std::fs::write(dump, serde_json::to_string_pretty(&ui).unwrap()).unwrap();
    }
    // KSampler 的 seed 後面必須有 "fixed"
    let ks = ui["nodes"].as_array().unwrap().iter().find(|n| n["type"] == "KSampler").unwrap();
    assert_eq!(ks["widgets_values"][0], json!(42));
    assert_eq!(ks["widgets_values"][1], json!("fixed"));
    assert_eq!(ks["title"], json!("{{sampler}}"));
    // 文字標記原樣保留在 widgets_values
    let clip_texts: Vec<&str> = ui["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["type"] == "CLIPTextEncode")
        .filter_map(|n| n["widgets_values"][0].as_str())
        .collect();
    assert!(clip_texts.contains(&"{{prompt}}") && clip_texts.contains(&"{{negative}}"), "{clip_texts:?}");
    let a = analyze(&back, "txt2img").unwrap();
    assert!(a.placeholder && a.negative_placeholder);
    assert_eq!(a.model.as_ref().map(|s| s.marked), Some(true));
    assert!(a.samplers.iter().any(|s| s.marked));
    assert!(!a.seeds.is_empty() && !a.sizes.is_empty() && !a.outputs.is_empty());
    assert_eq!(mode_mark(&back), Some("txt2img"));
    assert_eq!(family_mark(&back).as_deref(), Some("anima"));

    // 2. Anima 圖生圖
    let p = json!({
        "mode": "img2img", "family": "anima", "model": "anima-test.safetensors",
        "prompt": "1girl, sunset", "negative": "blurry",
        "init_image": "base.png", "denoise": 0.65,
        "seed": 7, "steps": 20, "cfg": 4.0, "sampler": "euler", "scheduler": "simple"
    });
    let (_, ui, back) = run_export_roundtrip(&p, &d, &oi, "anima_img2img");
    let li = ui["nodes"].as_array().unwrap().iter().find(|n| n["type"] == "LoadImage").unwrap();
    assert_eq!(li["widgets_values"], json!(["base.png", "image"]));
    assert_eq!(li["title"], json!("{{image}}"));
    let a = analyze(&back, "img2img").unwrap();
    assert!(a.placeholder && a.image.is_some() && a.model.is_some());
    assert_eq!(mode_mark(&back), Some("img2img"));
    assert_eq!(family_mark(&back).as_deref(), Some("anima"));

    // 3. Anima 局部重繪
    let p = json!({
        "mode": "inpaint", "family": "anima", "model": "anima-test.safetensors",
        "prompt": "fix eyes", "negative": "bad anatomy",
        "init_image": "base.png", "mask": "mask.png", "denoise": 1.0,
        "seed": 99, "steps": 20, "cfg": 4.0, "sampler": "euler", "scheduler": "simple"
    });
    let (_, ui, back) = run_export_roundtrip(&p, &d, &oi, "anima_inpaint");
    let lm = ui["nodes"].as_array().unwrap().iter().find(|n| n["type"] == "LoadImageMask").unwrap();
    assert_eq!(lm["widgets_values"], json!(["mask.png", "red", "image"]));
    assert_eq!(lm["title"], json!("{{mask}}"));
    let a = analyze(&back, "inpaint").unwrap();
    assert!(a.placeholder && a.image.is_some() && a.mask.is_some() && a.model.is_some());
    assert_eq!(mode_mark(&back), Some("inpaint"));
    assert_eq!(family_mark(&back).as_deref(), Some("anima"));

    // 4. Anima 放大
    let p = json!({
        "mode": "upscale", "family": "anima", "model": "anima-test.safetensors",
        "init_image": "base.png", "seed": 1,
        "upscale": {"scale": 2.0, "upscaler": "4x-AnimeSharp.safetensors", "refine": false}
    });
    let (_, _, back) = run_export_roundtrip(&p, &d, &oi, "anima_upscale");
    let a = analyze(&back, "upscale").unwrap();
    assert!(a.image.is_some() && !a.outputs.is_empty());
    assert_eq!(mode_mark(&back), Some("upscale"));
    assert_eq!(family_mark(&back).as_deref(), Some("anima"));

    // 5. Anima 多圖參考：一張匯出、八張回填，再反過來測清空舊圖。
    let one = json!([{"image": "base.png", "strength": 0.75}]);
    let mut eight = json!((0..8).map(|i| {
        let name = format!("snap{i}.png");
        std::fs::copy(d.join("ref2.png"), d.join(&name)).unwrap();
        json!({"image": name, "strength": f64::from(i) / 4.0})
    }).collect::<Vec<_>>());
    eight[7]["strength"] = json!(2.0);
    for (case, exported, requested) in [
        ("anima_snapref_one_to_eight", &one, &eight),
        ("anima_snapref_eight_to_one", &eight, &json!([{"image": "mask.png"}])),
    ] {
        let (_, _, back) = run_export_roundtrip(&snapref_params(exported.clone()), &d, &oi, case);
        assert_eq!(mode_mark(&back), Some("multiref"));
        assert_eq!(family_mark(&back).as_deref(), Some("anima"));
        let a = analyze(&back, "multiref").unwrap();
        assert!(a.placeholder && a.negative_placeholder && a.model.is_some() && a.refs.is_empty());
        let snap = a.snapref.unwrap();
        assert_eq!(snap.slots.len(), 8);
        let set_ = multiref_set(&back);
        let mut p = json!({"prompt": "new prompt", "seed": 456, "refs": requested});
        let (g, _) = build(&p, &set_, "multiref", &d, 0).unwrap();
        let fields = fields(&back, "multiref", &oi);
        for slot in &snap.slots {
            let r = &requested[slot.n - 1];
            assert_eq!(g[&snap.node]["inputs"][&slot.reference], r["image"].as_str().unwrap_or("none"));
            assert_eq!(g[&snap.node]["inputs"][&slot.strength].as_f64().unwrap(), r["strength"].as_f64().unwrap_or(1.0));
            for key in [&slot.reference, &slot.strength] {
                assert_eq!(fields.iter().find(|f| f["key"] == format!("{}.{key}", snap.node)).unwrap()["auto"], true);
            }
        }
        for key in ["model", "clip", "vae", "adapter", "mode", "fidelity"] {
            assert_eq!(g[&snap.node]["inputs"][key], back[&snap.node]["inputs"][key], "{key}");
        }
        for sampler in &a.samplers {
            assert_eq!(g[&sampler.node]["inputs"]["model"], back[&sampler.node]["inputs"]["model"]);
        }
        let key = format!("{}.strength", snap.node);
        p["wf_overrides"] = json!({(key): 1.25});
        let (g, _) = build(&p, &set_, "multiref", &d, 0).unwrap();
        assert_eq!(g[&snap.node]["inputs"]["strength"], 1.25);
    }

    // 6. Qwen 2.1 多圖參考（含 2 張參考圖、COMFY_AUTOGROW_V3 動態輸入 images.image_1 / images.image_2）：
    //    完整通過 wf_import 轉回＋image_wf::analyze("multiref")
    let p = json!({
        "mode": "multiref", "family": "qwen21", "model": "qwen_image_2.1.safetensors",
        "prompt": "<image1> wearing <image2> dress", "negative": "lowres",
        "seed": 55, "width": 1024, "height": 1024, "steps": 20, "cfg": 4.0,
        "sampler": "euler", "scheduler": "simple",
        "refs": [{"image": "base.png"}, {"image": "ref2.png"}]
    });
    let (_, _, back) = run_export_roundtrip(&p, &d, &oi, "qwen21_multiref");
    let a = analyze(&back, "multiref").unwrap();
    assert!(a.placeholder && a.negative_placeholder);
    assert_eq!(a.refs.len(), 2, "{:?}", a.refs);
    assert_eq!(a.refs[0].0, 1);
    assert_eq!(a.refs[1].0, 2);
    assert!(a.snapref.is_none());
    let qwen_request = json!({"prompt": "new prompt", "refs": [
        {"image": "ref2.png", "strength": 0}, {"image": "mask.png"}
    ]});
    let (g, _) = build(&qwen_request, &multiref_set(&back), "multiref", &d, 0).unwrap();
    assert_eq!(g[&a.refs[0].1]["inputs"]["image"], "ref2.png");
    assert_eq!(g[&a.refs[1].1]["inputs"]["image"], "mask.png");
    assert_eq!(a.model.as_ref().map(|s| s.marked), Some(true));
    assert!(a.samplers.iter().any(|s| s.marked));
    assert_eq!(mode_mark(&back), Some("multiref"));
    assert_eq!(family_mark(&back).as_deref(), Some("qwen21"));

    // 7. SDXL 文生圖（CheckpointLoaderSimple 多輸出 slot 0/1/2）
    let p = json!({
        "mode": "txt2img", "family": "sdxl", "model": "sdxl-test.safetensors",
        "prompt": "1girl, masterpiece", "negative": "worst quality",
        "seed": 88, "width": 1024, "height": 1024, "steps": 24, "cfg": 6.0,
        "sampler": "euler", "scheduler": "normal"
    });
    let (_, _, back) = run_export_roundtrip(&p, &d, &oi, "sdxl_txt2img");
    let a = analyze(&back, "txt2img").unwrap();
    assert!(a.placeholder && a.negative_placeholder);
    assert_eq!(a.model.as_ref().map(|s| (s.marked, s.clip)), Some((true, true)));
    assert_eq!(mode_mark(&back), Some("txt2img"));
    assert_eq!(family_mark(&back).as_deref(), Some("sdxl"));

    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn api_to_ui_non_numeric_ids_layout_and_linked_widgets() {
    let oi = export_object_info();
    // 非數字節點 key＋widget 轉連線孔（EmptyLatentImage.width 接到 PrimitiveInt）＋noise_seed
    let api = json!({
        "prim_w": {"class_type": "PrimitiveInt", "inputs": {"value": 768}},
        "noise": {"class_type": "RandomNoise", "inputs": {"noise_seed": 98765}},
        "lat": {"class_type": "EmptyLatentImage", "inputs": {"width": ["prim_w", 0], "height": 512, "batch_size": 2}, "_meta": {"title": "自訂尺寸"}}
    });
    let ui = api_to_ui(&api, &oi).unwrap();
    let nodes = ui["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 3);
    // 所有節點 id 都是正整數且不重複
    let ids: HashSet<u64> = nodes.iter().map(|n| n["id"].as_u64().unwrap()).collect();
    assert_eq!(ids.len(), 3);
    assert!(ids.iter().all(|&id| id >= 1));
    // RandomNoise 的 noise_seed 後面塞 "fixed"
    let noise = nodes.iter().find(|n| n["type"] == "RandomNoise").unwrap();
    assert_eq!(noise["widgets_values"], json!([98765, "fixed"]));
    // PrimitiveInt 的 value 有 control_after_generate: "fixed"
    let prim = nodes.iter().find(|n| n["type"] == "PrimitiveInt").unwrap();
    assert_eq!(prim["widgets_values"], json!([768, "fixed"]));
    // EmptyLatentImage：深度 1（x 比深度 0 的 prim_w 多 400）、order 比 prim_w 大、標題保留、width 帶 widget 連線
    let lat = nodes.iter().find(|n| n["type"] == "EmptyLatentImage").unwrap();
    assert_eq!(lat["title"], json!("自訂尺寸"));
    assert_eq!(lat["pos"][0].as_u64().unwrap(), prim["pos"][0].as_u64().unwrap() + 400);
    assert!(lat["order"].as_u64().unwrap() > prim["order"].as_u64().unwrap());
    assert_eq!(lat["inputs"][0]["name"], json!("width"));
    assert_eq!(lat["inputs"][0]["widget"]["name"], json!("width"));
    // 同欄節點（prim_w 與 noise 都在第 0 欄）y 座標不重疊
    let (p_y, p_h) = (prim["pos"][1].as_u64().unwrap(), prim["size"][1].as_u64().unwrap());
    let (n_y, n_h) = (noise["pos"][1].as_u64().unwrap(), noise["size"][1].as_u64().unwrap());
    assert!(n_y >= p_y + p_h || p_y >= n_y + n_h, "同欄節點重疊：prim=({p_y},{p_h}) noise=({n_y},{n_h})");
    // 丟回 wf_import 轉回 API：連線與欄位值皆對得上
    let back = crate::wf_import::to_api(&serde_json::to_vec(&ui).unwrap(), "nonnum.json", &oi).unwrap();
    assert!(back.warnings.is_empty(), "{:?}", back.warnings);
    let lat_id = lat["id"].as_u64().unwrap().to_string();
    let prim_id = prim["id"].as_u64().unwrap().to_string();
    assert_eq!(back.graph[&lat_id]["inputs"], json!({"width": [prim_id, 0], "height": 512, "batch_size": 2}));
    assert_eq!(back.graph[&lat_id]["_meta"]["title"], json!("自訂尺寸"));
    let noise_id = noise["id"].as_u64().unwrap().to_string();
    assert_eq!(back.graph[&noise_id]["inputs"], json!({"noise_seed": 98765}));
    // 空輸入或缺少 object_info 報錯
    assert!(api_to_ui(&json!({}), &oi).is_err());
    assert!(api_to_ui(&api, &json!({})).is_err());
    assert!(api_to_ui(&api, &Value::Null).is_err());
}

#[test]
fn sixteen_reference_slots() {
    let mut g=Nodes::new();
    let mut refs=vec![];
    for n in 1..=16 {
        let image=format!("r{n}.png");
        refs.push(json!({"image":image}));
        g.insert(n.to_string(),json!({"class_type":"LoadImage","inputs":{"image":image}}));
    }
    let marked=mark_for_export(&g,&json!({"refs":refs,"mode":"multiref","family":"mmimage"}));
    for n in 1..=16 {assert_eq!(marked[n.to_string()]["_meta"]["title"],format!("{{{{ref{n}}}}}"));}
}
