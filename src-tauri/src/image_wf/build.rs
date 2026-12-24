//! 組成生圖工作流節點圖與覆寫參數套用。

use super::*;

// ---------------------------------------------------------------- 組成節點圖
pub(super) fn int_of(v: Option<&Value>) -> Option<i64> {
    v.filter(|v| !v.is_null()).and_then(py::int)
}

pub(super) fn float_of(v: Option<&Value>) -> Option<f64> {
    v.filter(|v| !v.is_null() && v.as_str() != Some("")).and_then(py::float)
}

pub(super) fn str_of(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// 輸入圖在 ComfyUI input 資料夾裡的檔：沒有就用「找不到輸入圖片：」開頭的錯誤（api_gen 會補解法）
pub(super) fn input_file(input_dir: &Path, name: &str) -> Result<PathBuf, GraphError> {
    let path = input_dir.join(name);
    if name.is_empty() || !path.is_file() {
        return Err(GraphError(format!("找不到輸入圖片：{name}")));
    }
    Ok(path)
}

/// SnapRef 的檔名限制跟內建多圖參考相同，沒用到的格子要清掉匯入時留下的值。
pub(super) fn fill_snapref(g: &mut Nodes, snap: &SnapRefSlots, refs: &Value, input_dir: &Path) -> Result<Option<(u32, u32)>, GraphError> {
    let refs = refs.as_array().map(Vec::as_slice).unwrap_or_default();
    let capacity = snap.slots.len();
    if refs.is_empty() {
        return Err(GraphError("請先加入至少一張參考圖".into()));
    }
    if refs.len() > capacity {
        return Err(GraphError(format!("SnapRefSimple 節點 #{} 最多可放 {capacity} 張參考圖，收到 {} 張", snap.node, refs.len())));
    }
    let mut input_size = None;
    for slot in &snap.slots {
        let (name, strength) = if let Some(r) = refs.get(slot.n - 1) {
            let name = str_of(r.get("image"))
                .filter(|s| !matches!(*s, "none" | "." | "..") && !s.contains(['/', '\\', ':']))
                .ok_or_else(|| GraphError(format!("第 {} 張參考圖需要 input 資料夾內的檔名", slot.n)))?;
            let path = input_file(input_dir, name)?;
            if slot.n == 1 {
                input_size = image::image_dimensions(&path).ok();
            }
            let strength = match r.get("strength") {
                None => 1.0,
                Some(v) => v.as_f64().filter(|n| (0.0..=2.0).contains(n))
                    .ok_or_else(|| GraphError(format!("SnapRef 第 {} 張參考圖的強度必須介於 0 和 2 之間", slot.n)))?,
            };
            (name, strength)
        } else {
            ("none", 1.0)
        };
        set(g, &snap.node, &slot.reference, json!(name));
        set(g, &snap.node, &slot.strength, json!(strength));
    }
    Ok(input_size)
}

pub(super) fn fnv(parts: &[&[u8]]) -> u32 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for p in parts {
        for b in *p {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    (h ^ (h >> 32)) as u32
}

/// 局部重繪：把遮罩寫成 ComfyUI 讀得懂的 RGBA PNG（Load Image 的 MASK 輸出＝1 − alpha/255，所以重繪的地方 alpha=0）。
/// 回傳 (輸入圖那張, 遮罩那張)：輸入圖的 RGB 是原圖，遮罩那張的 RGB 是遮罩本身（紅色色版＝遮罩，Load Image (as Mask) 讀紅色或 alpha 都對）。
/// 檔名帶遮罩內容的雜湊：同一張原圖排兩個不同遮罩的任務時，後一個不會把前一個還沒跑到的檔蓋掉
pub(super) fn write_masks(input_dir: &Path, init: &str, mask: &str, want_image: bool, want_mask: bool) -> Result<(String, String), GraphError> {
    let bad = |what: &str, e: image::ImageError| GraphError(format!("讀不到{what}：{e}"));
    let init_path = input_file(input_dir, init)?;
    let mask_path = input_file(input_dir, mask)?;
    let base = image::open(&init_path).map_err(|e| bad("輸入圖", e))?.to_rgb8();
    let (w, h) = base.dimensions();
    let mut m = image::open(&mask_path).map_err(|e| bad("遮罩", e))?.to_rgba8();
    if m.dimensions() != (w, h) {
        m = image::imageops::resize(&m, w, h, image::imageops::FilterType::Triangle);
    }
    let red: Vec<u8> = m.pixels().map(|p| p[0]).collect();
    if !red.iter().any(|r| *r > 127) {
        return Err(GraphError("遮罩是空的，請先在圖上塗出要重繪的區域".into()));
    }
    // 輸入圖的像素也算進雜湊：2026-11-10 以前只算檔案長度，同名、同大小、換了內容的圖會沿用舊的暫存檔（拿舊圖去重繪）
    let hash = fnv(&[&red, &w.to_le_bytes(), &h.to_le_bytes(), base.as_raw()]);
    let stem: String = Path::new(init)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "image".into())
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' })
        .collect();
    let (mut name_image, mut name_mask) = (init.to_string(), mask.to_string());
    let save = |name: &str, pixel: &dyn Fn(usize) -> [u8; 4]| -> Result<(), GraphError> {
        let path = input_dir.join(name);
        if path.is_file() {
            return Ok(()); // 同一份內容已經寫過（同一批的第二張、重跑）
        }
        let mut buf = Vec::with_capacity(red.len() * 4);
        for i in 0..red.len() {
            buf.extend_from_slice(&pixel(i));
        }
        let img = image::RgbaImage::from_raw(w, h, buf).ok_or_else(|| GraphError("組遮罩圖失敗".into()))?;
        // 先寫暫存檔再換名：ComfyUI 不會讀到寫一半的檔
        let tmp = input_dir.join(format!("{name}.tmp"));
        img.save_with_format(&tmp, image::ImageFormat::Png)
            .and_then(|_| std::fs::rename(&tmp, &path).map_err(image::ImageError::IoError))
            .map_err(|e| GraphError(format!("寫遮罩圖失敗：{e}")))
    };
    if want_image {
        name_image = format!("{stem}_{hash:08x}_wfmask.png");
        let px = base.as_raw();
        save(&name_image, &|i| [px[i * 3], px[i * 3 + 1], px[i * 3 + 2], 255 - red[i]])?;
    }
    if want_mask {
        name_mask = format!("{stem}_{hash:08x}_wfmaskonly.png");
        save(&name_mask, &|i| [red[i], red[i], red[i], 255 - red[i]])?;
    }
    Ok((name_image, name_mask))
}

/// 把所有指向 (from, slot) 的連線改接到 to
pub(super) fn rewire(g: &mut Nodes, from: &str, slot: i64, to: &Value) {
    for n in g.values_mut() {
        let Some(inp) = n.get_mut("inputs").and_then(Value::as_object_mut) else { continue };
        for v in inp.values_mut() {
            if is_link(v) && v[0].as_str() == Some(from) && v[1].as_i64() == Some(slot) {
                *v = to.clone();
            }
        }
    }
}

/// 生成頁選的 LoRA 接在主模型載入節點後面：Checkpoint 類（也輸出 CLIP）用 LoraLoader，其他用 LoraLoaderModelOnly。
/// 原本接在載入節點後面的每一個節點（含工作流自己的 LoRA 節點）都改接到鏈的尾端
pub(super) fn inject_loras(g: &mut Nodes, slot: &ModelSlot, loras: &[(String, f64, f64)]) {
    if loras.is_empty() {
        return;
    }
    let mut ids: Vec<String> = vec![];
    for _ in loras {
        let mut k = ids.len() + 1;
        while g.contains_key(&format!("anima_lora_{k}")) || ids.contains(&format!("anima_lora_{k}")) {
            k += 1;
        }
        ids.push(format!("anima_lora_{k}"));
    }
    let last = ids.last().cloned().unwrap_or_default();
    rewire(g, &slot.node, 0, &json!([last, 0]));
    if slot.clip {
        rewire(g, &slot.node, 1, &json!([last, 1]));
    }
    let (mut model, mut clip) = (json!([slot.node, 0]), json!([slot.node, 1]));
    for (id, (name, strength, strength_clip)) in ids.iter().zip(loras) {
        let node = if slot.clip {
            json!({"class_type": "LoraLoader", "inputs": {"model": model, "clip": clip, "lora_name": name,
                   "strength_model": strength, "strength_clip": strength_clip}})
        } else {
            json!({"class_type": "LoraLoaderModelOnly", "inputs": {"model": model, "lora_name": name, "strength_model": strength}})
        };
        g.insert(id.clone(), node);
        model = json!([id, 0]);
        clip = json!([id, 1]);
    }
}

/// 參數面板改的值：只改已經存在、不是連線的欄位；不認得的鍵略過。數字欄位收到數字字串就轉成數字
pub(crate) fn apply_overrides(g: &mut Nodes, ov: &Value) {
    for (key, v) in ov.as_object().into_iter().flatten() {
        let Some((id, k)) = key.split_once('.') else { continue };
        // 存圖前綴固定，免得圖庫收不到
        if class(g.get(id)) == "SaveImage" && k == "filename_prefix" {
            continue;
        }
        let Some(old) = input(g, id, k).filter(|o| !is_link(o) && !o.is_array() && !o.is_object()) else { continue };
        let new = match (old, v) {
            (_, Value::Null | Value::Array(_) | Value::Object(_)) => continue,
            (Value::Number(n), Value::String(s)) => match s.trim().parse::<f64>() {
                Ok(f) if n.is_i64() && f.fract() == 0.0 => json!(f as i64),
                Ok(f) => json!(f),
                Err(_) => continue,
            },
            (Value::Bool(_), Value::String(s)) => json!(matches!(s.trim().to_lowercase().as_str(), "true" | "1" | "yes")),
            _ => v.clone(),
        };
        set(g, id, k, new);
    }
}

/// 工作流原本的文字後面接上生成頁的（prompt_mode＝append）：中間用「, 」連接，原本結尾的逗號不重複
pub(super) fn append_text(old: &str, text: &str) -> String {
    let old = old.trim_end().trim_end_matches(',').trim_end();
    if old.is_empty() {
        text.to_string()
    } else {
        format!("{old}, {text}")
    }
}

pub(super) fn fill(g: &mut Nodes, slots: &[(String, String)], placeholder: bool, append: bool, mark: &str, text: &str) {
    for (id, k) in slots {
        let v = if placeholder {
            json!(input(g, id, k).and_then(Value::as_str).unwrap_or("").replace(mark, text))
        } else if append {
            json!(append_text(input(g, id, k).and_then(Value::as_str).unwrap_or(""), text))
        } else {
            json!(text)
        };
        set(g, id, k, v);
    }
}

/// 寬高要對齊幾：Flux、SD3 家族（工作流記的家族、主模型檔名、節點類型看得出來）一律 16，其他 8
pub(super) fn size_align(wf: &Value, g: &Nodes) -> i64 {
    let fam = wf["family"].as_str().unwrap_or("");
    let by_family = fam == crate::families::FLUX || fam == crate::families::SD3;
    let by_node = g.values().any(|n| {
        let c = n["class_type"].as_str().unwrap_or("");
        c == "EmptySD3LatentImage" || c.contains("Flux") || c.contains("SD3")
    });
    let by_file = g.values().filter_map(|n| MODEL_KEYS.iter().find_map(|k| n["inputs"][k].as_str())).any(|f| {
        let f = f.to_lowercase();
        f.contains("flux") || f.contains("sd3")
    });
    if by_family || by_node || by_file {
        16
    } else {
        8
    }
}

/// 某個模式的節點圖，回傳 (nodes, info)，跟 graphs::build 一樣。
/// set＝存檔的工作流組（舊格式也行）；p＝生成頁的參數。
/// 內建功能被取代時 p.wf_model_from_page＝true：主模型換成生成頁選的
pub fn build(p: &Value, set_: &Value, mode: &str, input_dir: &Path, seed_offset: i64) -> Result<(Nodes, Value), GraphError> {
    let wf = normalize(set_.clone());
    let name = wf["name"].as_str().unwrap_or("").to_string();
    let Some(graph) = wf["graphs"].get(mode) else {
        return Err(GraphError(format!("工作流「{name}」沒有{}的工作流：到「設定 → 模型與工作流」補一個", mode_name(mode))));
    };
    let a = analyze(graph, mode).map_err(GraphError)?;
    let mut g = nodes(graph).map_err(GraphError)?.clone();

    // 種子、提示詞（{a|b} 跟內建流程一樣：先抽提示詞再抽負面，同一種子抽到一樣的）
    let seed = int_of(p.get("seed")).unwrap_or(0) + seed_offset;
    let mut rng = PyRandom::new(seed);
    let prompt = graphs::expand_wildcards(p["prompt"].as_str().unwrap_or(""), &mut rng);
    let negative = graphs::expand_wildcards(p["negative"].as_str().unwrap_or(""), &mut rng);
    if prompt.trim().is_empty() && mode != "upscale" {
        return Err(GraphError("要寫提示詞".into()));
    }
    // 沒標 {{prompt}} 時：整格換掉（預設），或保留工作流原本的文字、把生成頁的接在後面
    let append = wf["options"]["prompt_mode"].as_str() == Some("append");
    if !a.prompt.is_empty() && (!prompt.trim().is_empty() || a.placeholder) {
        fill(&mut g, &a.prompt, a.placeholder, append, PROMPT, &prompt);
    }
    // 負面：生成頁空白時，有 {{negative}} 的清掉標記、整格的照工作流原本寫的
    if a.negative_placeholder || !negative.trim().is_empty() {
        fill(&mut g, &a.negative, a.negative_placeholder, append, NEGATIVE, &negative);
    }
    for (id, k) in &a.seeds {
        set(&mut g, id, k, json!(seed));
    }

    // 寬高（只有文生圖照生成頁，Flux／SD3 對齊 16、其他對齊 8）；batch_size 一律 1。欄位接在 Primitive 節點上的，改那個節點
    let align = size_align(&wf, &g);
    let want = |k: &str| int_of(p.get(k)).filter(|v| (64..=8192).contains(v)).map(|v| v / align * align);
    let mut wh = (0, 0);
    for id in &a.sizes {
        let real = |k: &str| a.redirects.get(&(id.clone(), k.to_string())).cloned().unwrap_or_else(|| (id.clone(), k.to_string()));
        let ((wn, wk), (hn, hk), (bn, bk)) = (real("width"), real("height"), real("batch_size"));
        if let (true, Some(w), Some(h)) = (mode == "txt2img", want("width"), want("height")) {
            set(&mut g, &wn, &wk, json!(w));
            set(&mut g, &hn, &hk, json!(h));
        }
        set(&mut g, &bn, &bk, json!(1));
        let get = |n: &str, k: &str| input(&g, n, k).and_then(Value::as_i64).unwrap_or(0);
        let (w, h) = (get(&wn, &wk), get(&hn, &hk));
        if w * h > wh.0 * wh.1 {
            wh = (w, h);
        }
    }

    // 輸入圖、遮罩、參考圖
    let init = str_of(p.get("init_image"));
    let missing_init = || GraphError(format!("{}要一張輸入圖：先放一張圖片", mode_name(mode)));
    let mut input_size = None;
    match (mode, &a.snapref) {
        ("img2img" | "upscale" | "inpaint", _) => {
            let (init, image_id) = (init.ok_or_else(missing_init)?, a.image.as_deref().unwrap_or_default());
            let path = input_file(input_dir, init)?;
            input_size = image::image_dimensions(&path).ok();
            if mode == "inpaint" {
                let mask = str_of(p.get("mask")).ok_or_else(|| GraphError("局部重繪要有遮罩：先在圖上塗出要重繪的區域".into()))?;
                let (img_name, mask_name) = write_masks(input_dir, init, mask, a.image_mask_used, a.mask.is_some())?;
                set(&mut g, image_id, "image", json!(img_name));
                if let Some(mid) = &a.mask {
                    set(&mut g, mid, "image", json!(mask_name));
                }
            } else {
                set(&mut g, image_id, "image", json!(init));
            }
        }
        ("multiref", Some(snap)) => {
            input_size = fill_snapref(&mut g, snap, &p["refs"], input_dir)?;
            if class(g.get(&snap.node)) == SNAPREF_CLASS {
                let cfg=&p["snapref"];
                if let Some(label)=match cfg["mode"].as_str() {
                    Some("char")=>Some("Character"), Some("style")=>Some("Style"),
                    Some("cs")=>Some("Character & Style"), _=>None
                } {
                    if input(&g,&snap.node,"mode").is_some_and(Value::is_string) {
                        set(&mut g,&snap.node,"mode",json!(label));
                    }
                }
                if let Some(v)=cfg["fidelity"].as_f64().filter(|v|(0.0..=1.0).contains(v)) {
                    if super::analyze::is_num(&g,&snap.node,"fidelity") {set(&mut g,&snap.node,"fidelity",json!(v));}
                }
            }
        }
        ("multiref", None) => {
            let refs: Vec<&str> = p
                .get("refs")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|r| str_of(r.get("image")))
                .collect();
            if refs.is_empty() {
                return Err(GraphError("請先加入至少一張參考圖".into()));
            }
            if (1..=refs.len()).any(|i| !a.refs.iter().any(|(n,_)| *n==i)) {
                return Err(GraphError("工作流缺少對應的 refN 槽位，請減少參考圖或補齊標記".into()));
            }
            for (n, id) in &a.refs {
                if let Some(name) = refs.get(n - 1) {
                    let path = input_file(input_dir, name)?;
                    if *n == 1 {
                        input_size = image::image_dimensions(&path).ok();
                    }
                    set(&mut g, id, "image", json!(name));
                }
            }
        }
        _ => {}
    }
    if wh.0 == 0 {
        wh = input_size.map_or((0, 0), |(w, h)| (i64::from(w), i64::from(h)));
    }

    // 重繪幅度（圖生圖、局部重繪）
    if matches!(mode, "img2img" | "inpaint") {
        if let Some(d) = float_of(p.get("denoise")).map(|d| d.clamp(0.0, 1.0)) {
            let active = a.active_samplers();
            let marked = a.samplers.iter().any(|s| s.marked);
            let mut targets: Vec<&str> = if !marked && !a.denoise_path.is_empty() {
                // 沒標 {{sampler}}：只改輸入圖那條路上第一個取樣節點，hires 第二段、FaceDetailer 保留原值
                a.denoise_path.iter().map(String::as_str).collect()
            } else {
                active.iter().filter(|s| s.denoise).map(|s| s.node.as_str()).collect()
            };
            if targets.is_empty() {
                targets = a.denoise_nodes.iter().map(String::as_str).collect();
            }
            for id in targets {
                set(&mut g, id, "denoise", json!(d));
            }
        }
    }

    // 取樣參數：「用生成頁的步數、CFG…」打開，或節點標了 {{sampler}}
    let page_sampler = truthy(wf["options"].get("page_sampler"));
    let (steps, cfg) = (int_of(p.get("steps")), float_of(p.get("cfg")));
    let (sampler, scheduler) = (str_of(p.get("sampler")), str_of(p.get("scheduler")));
    for s in a.active_samplers().into_iter().filter(|s| page_sampler || s.marked) {
        if let (true, Some(v)) = (s.steps, steps) {
            set(&mut g, &s.node, "steps", json!(v));
        }
        if let (true, Some(v)) = (s.cfg, cfg) {
            set(&mut g, &s.node, "cfg", json!(v));
        }
        if let (true, Some(v)) = (s.sampler_name, sampler) {
            set(&mut g, &s.node, "sampler_name", json!(v));
        }
        if let (true, Some(v)) = (s.scheduler, scheduler) {
            set(&mut g, &s.node, "scheduler", json!(v));
        }
    }
    // SamplerCustom 系：步數、排程在 BasicScheduler，取樣器在 KSamplerSelect，CFG 在 CFGGuider
    if page_sampler && !a.samplers.iter().any(|s| s.marked) {
        for s in &a.chain {
            if let (true, Some(v)) = (s.steps, steps) {
                set(&mut g, &s.node, "steps", json!(v));
            }
            if let (true, Some(v)) = (s.cfg, cfg) {
                set(&mut g, &s.node, "cfg", json!(v));
            }
            if let (true, Some(v)) = (s.sampler_name, sampler) {
                set(&mut g, &s.node, "sampler_name", json!(v));
            }
            if let (true, Some(v)) = (s.scheduler, scheduler) {
                set(&mut g, &s.node, "scheduler", json!(v));
            }
        }
    }

    // 主模型：取代內建功能時用生成頁選的
    let from_page = truthy(p.get("wf_model_from_page"));
    if from_page {
        let Some(m) = &a.model else {
            return Err(GraphError(format!(
                "取代內建功能的工作流「{name}」找不到主模型的載入節點：把載入模型的節點標題改成 {MODEL}，再匯出（API）一次"
            )));
        };
        if let Some(model) = str_of(p.get("model")).filter(|m| !m.starts_with(PREFIX)) {
            // 僅處理「從生成頁帶入主模型」的標準單輸出節點。保持同格式原設置及自訂工作流原樣。
            let old = class(g.get(&m.node));
            if m.key == "unet_name" && matches!(old, "UNETLoader" | "UnetLoaderGGUF") {
                let (loader, inputs) = graphs::unet_loader(model);
                if loader != old {
                    g[&m.node]["class_type"] = json!(loader);
                    g[&m.node]["inputs"] = inputs;
                }
            } else if m.key == "ckpt_name" && crate::families::is_gguf(model) {
                return Err(GraphError(format!("工作流「{name}」需要整包 checkpoint，請改用支援 GGUF 主模型的工作流")));
            }
            set(&mut g, &m.node, &m.key, json!(model));
        }
    }

    // LoRA
    let loras: Vec<(String, f64, f64)> = p
        .get("loras")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|l| l.get("enabled").is_none_or(|v| truthy(Some(v))))
        .filter_map(|l| {
            let name = str_of(l.get("name"))?.to_string();
            let strength = float_of(l.get("strength")).unwrap_or(1.0);
            let clip = float_of(l.get("strength_clip")).unwrap_or(strength);
            (strength != 0.0).then_some((name, strength, clip))
        })
        .collect();
    if !loras.is_empty() {
        let Some(m) = &a.model else {
            return Err(GraphError(format!(
                "工作流「{name}」找不到主模型的載入節點，LoRA 接不上去：把載入模型的節點標題改成 {MODEL}，再匯出（API）一次"
            )));
        };
        inject_loras(&mut g, m, &loras);
    }

    // 存圖：Preview Image、WAS 的 Image Save 這類換成 SaveImage（images 照接），檔名前綴改 AnimaWeb/<模式>，圖庫才收得到
    for id in &a.outputs {
        if class(g.get(id)) != "SaveImage" {
            let images = input(&g, id, "images").cloned().unwrap_or(Value::Null);
            let mut save = json!({"class_type": "SaveImage", "inputs": {"images": images, "filename_prefix": ""}});
            if let Some(meta) = g.get(id).and_then(|n| n.get("_meta")) {
                save["_meta"] = meta.clone();
            }
            g.insert(id.clone(), save);
        }
        set(&mut g, id, "filename_prefix", json!(format!("AnimaWeb/{mode}")));
    }
    // 參數面板改的值最後套（比上面的自動槽位優先）
    if let Some(ov) = p.get("wf_overrides") {
        apply_overrides(&mut g, ov);
    }
    let family = if from_page { str_of(p.get("family")).unwrap_or("custom") } else { "custom" };
    let info = json!({"prompt": prompt, "negative": negative, "seed": seed, "width": wh.0, "height": wh.1, "mode": mode,
                      "family": family, "workflow": name});
    Ok((g, info))
}
