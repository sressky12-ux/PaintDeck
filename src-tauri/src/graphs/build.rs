//! 各生圖模式主組圖流程（graphs::build）。

use super::*;
use super::builder::model_chain;
use super::edits::pose_image;
use super::edits::{MMIMG_OUTPAINT_HINT, OUTPAINT_HINT, SNAP_MODES, STRIP_MAX_OUT, control_list, edit_mmimage_params, edit_qwen_params, edit_uses_mmimage, hires, mask_bbox, mmimage_cond, mmimage_decode, mmimage_graph, mmimage_sample, moss_control, sample, snap_number, steppe_latent};

pub fn build(p: &Value, input_dir: &Path, seed_offset: i64) -> R<(Map<String, Value>, Value)> {
    build_inner(p, input_dir, seed_offset, false)
}

/// 只有立即執行的內建流程知道實際輸入；匯出時必須保留可替換圖片的完整節點鏈。
pub(crate) fn build_for_submit(p: &Value, input_dir: &Path, seed_offset: i64) -> R<(Map<String, Value>, Value)> {
    build_inner(p, input_dir, seed_offset, true)
}

fn build_inner(p: &Value, input_dir: &Path, seed_offset: i64, fixed_input: bool) -> R<(Map<String, Value>, Value)> {
    // 內建影片 2026-10-30 起是 MiniMax H3（h3::build，經 server\api_h3.rs），LTX 的節點圖拿掉了
    if s(p.get("mode"), "") == "video" {
        return err("內建影片改用 MiniMax H3，請從「動起來」或導演台送出");
    }
    let seed = i(p.get("seed"), 0) + seed_offset;
    let mut rng = PyRandom::new(seed);
    let mut prompt = expand_wildcards(s(p.get("prompt"), ""), &mut rng);
    let negative = expand_wildcards(s(p.get("negative"), ""), &mut rng);
    let mode = s(p.get("mode"), "txt2img").to_string();
    let mut fam = p
        .get("family")
        .and_then(|v| v.as_str())
        .filter(|x| !x.is_empty())
        .unwrap_or("anima")
        .to_string();
    if crate::families::is_gguf(s(p.get("model"), "")) && !crate::families::supports_image_gguf(&fam) {
        return err("這個 GGUF 無法搭配內建生圖流程。請匯入相容的 ComfyUI 工作流。");
    }
    let q = fam == "qwen21";
    let mm = fam == crate::families::MMIMG;
    let step = if q || mm { 32 } else { 16 };
    let mut g = Graph::new(&fam);
    g.fixed_input = fixed_input;
    g.moss_4b = s(p.get("moss_te"), "") == "4b";
    for field in ["clip_name", "clip_name2", "vae", "mm_te"] {
        if let Some(name) = p[field].as_str().filter(|v| !v.is_empty()) {
            if name.contains([':', '\0']) || name.split(['/', '\\']).any(|part| matches!(part, "" | "." | "..")) {
                return err("編碼器或 VAE 請選用 ComfyUI 清單中的相對檔名");
            }
        }
    }
    g.clip_name = p["clip_name"].as_str().filter(|v| !v.is_empty()).map(str::to_owned);
    let second = p["clip_name2"].as_str().filter(|v| !v.is_empty());
    if fam == "sdxl" {
        if g.clip_name.is_some() != second.is_some() || (second.is_some() && second == g.clip_name.as_deref()) {
            return err("SDXL 外接編碼器需要兩個不同的檔案，請分別選 CLIP-L 和 CLIP-G");
        }
        if !p["clip_skip"].is_null() && !matches!(p["clip_skip"].as_i64(), Some(1..=12)) {
            return err("SDXL 的 CLIP Skip 請填 1 到 12 的整數，或留白");
        }
    } else if second.is_some() || !p["clip_skip"].is_null() {
        return err("只有 SDXL 支援雙編碼器與 CLIP Skip");
    } else if g.clip_name.is_some() && (mm || (fam == "moss" && g.moss_4b)) {
        return err("此模式使用專用文字編碼器，請清除額外的 CLIP 選擇");
    }
    let check_range = |c: &Value| {
        let (start, end) = (f(c.get("start"), 0.0), f(c.get("end"), 1.0));
        !truthy(c.get("enabled")) || (start >= 0.0 && start < end && end <= 1.0)
    };
    let control = &p["control"];
    if (fam == "anima" && !control.as_array().map_or_else(|| check_range(control), |cs| cs.iter().all(check_range)))
        || (fam == "moss" && !check_range(&p["moss_control"])) {
        return err("構圖控制的起點必須早於結束點，範圍為 0 到 1");
    }
    g.mm_te = p["mm_te"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    g.vae_name = p["vae"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let inp = |name: &Value| input_dir.join(name.as_str().unwrap_or(""));
    let empty = json!({});

    let (img, w, h);
    match mode.as_str() {
        "txt2img" if g.mmimage() => (img, w, h) = mmimage_graph(&mut g, p, input_dir, "txt2img", &prompt, seed)?,
        "txt2img" => {
            let (w0, h0) = (
                snap(f(p.get("width"), 0.0), step, 256),
                snap(f(p.get("height"), 0.0), step, 256),
            );
            let cl = control_list(&mut g, p, w0, h0);
            let model = model_chain(&mut g, p, cl);
            let lay = if g.moss() { Layout::from_params(p, &prompt, &mut rng) } else { None };
            let (pos, neg) = if q {
                let (a, b, _) = g.qtext(&prompt, &negative, &[]);
                (a, b)
            } else {
                let t = lay.as_ref().map_or_else(|| prompt.clone(), |l| l.prompt(w0, h0));
                let pos = g.text(&t);
                let neg = g.neg_text(&pos, &negative, f(p.get("cfg"), 0.0));
                (pos, neg)
            };
            let (pos, neg) = if g.moss() { moss_control(&mut g, p, pos, neg, w0, h0) } else { (pos, neg) };
            // 姿勢參考圖（MOSS）：MOSS 沒有 ControlNet，改成從 3D 人偶的深度圖出發、重繪 0.95（Qwen 2.1 走 model_chain 裡的 Fun ControlNet）。
            // 2026-10-17 實測（E:\AI\moss_test\exp_replace.py p1／p2）：0.95 是寫實照片、姿勢和鏡頭跟著深度圖；0.85 會留下深度圖的平塗和黑底
            let pose_depth = p
                .get("pose_control")
                .and_then(|pc| pc.get("depth"))
                .and_then(Value::as_str)
                .filter(|x| g.moss() && !x.is_empty())
                // 有色彩／深度控制轉接器：深度圖走 MOSSImageControl（上面），從空白畫
                .filter(|_| !p["pose_control"].get("adapter").and_then(Value::as_str).is_some_and(|a| !a.is_empty()));
            let (lat, denoise) = match pose_depth {
                Some(file) => {
                    let li = g.add("LoadImage", json!({"image": pose_image(&p["pose_control"], file)}));
                    let src = g.scale(&li, w0, h0, "center", "lanczos");
                    (g.encode(&src, w0, h0), f(p["pose_control"].get("denoise"), 0.95))
                }
                None => (g.empty_latent(w0, h0), 1.0),
            };
            let smp = sample(
                &mut g,
                &model,
                &pos,
                &neg,
                &lat,
                p,
                seed,
                denoise,
                None,
                (w0, h0),
            );
            let (smp, w1, h1, stepped) = steppe_latent(&mut g, smp, p, seed, w0, h0);
            let im = g.decode(&smp, w1, h1);
            (img, w, h) = if stepped {
                (im, w1, h1)
            } else {
                hires(&mut g, im, p, &model, &pos, &neg, seed, w0, h0, lay.as_ref(), &negative)
            };
        }
        "img2img" if g.mmimage() => (img, w, h) = mmimage_graph(&mut g, p, input_dir, "img2img", &prompt, seed)?,
        "img2img" => {
            let init = p.get("init_image").cloned().unwrap_or(Value::Null);
            let (ow, oh) = image_size(&inp(&init))?;
            let edit = if g.moss() { moss_edit_format(p)? } else { None };
            let (w0, h0) = if s(p.get("size_mode"), "auto") == "auto" {
                // MOSS 照指令改圖：參考圖約 0.5MP（edit_pixels 可改）。參考圖的鍵值每層都存、正負各一份，
                // 1MP 時約 4GB，8GB 顯卡會開始搬記憶體、一步一分鐘多（2026-10-30 實測 768×1344）；0.5MP 一步約 4 秒
                let px = if edit.is_some() { or_f(p, "edit_pixels", 512.0 * 1024.0) } else { or_f(p, "pixels", if q { QWEN21_PIXELS } else { 1024.0 * 1536.0 }) };
                fit_pixels(ow, oh, px, step)
            } else {
                (
                    snap(f(p.get("width"), 0.0), step, 256),
                    snap(f(p.get("height"), 0.0), step, 256),
                )
            };
            let li = g.add("LoadImage", json!({"image": init}));
            let src = g.scale(&li, w0, h0, "center", "lanczos");
            let cl = control_list(&mut g, p, w0, h0);
            let model = model_chain(&mut g, p, cl);
            // 照指令改圖從空白畫，參考圖只走條件：重繪固定 1
            let denoise = if edit.is_some() { 1.0 } else { f(p.get("denoise"), if q { 1.0 } else { 0.6 }) };
            let lay = if g.moss() && edit.is_none() { Layout::from_params(p, &prompt, &mut rng) } else { None };
            let (pos, neg, lat);
            if let Some(fmt) = &edit {
                let (clip, vae) = (g.clip(), g.vae());
                pos = g.add("TextEncodeMOSSImageEdit", json!({"clip": clip, "prompt": prompt, "vae": vae, "edit_format": fmt, "images.image_0": src, "image_strength": 1.0}));
                neg = g.add("TextEncodeMOSSImageEdit", json!({"clip": clip, "prompt": negative, "vae": vae, "edit_format": fmt, "images.image_0": src, "image_strength": 1.0}));
                lat = g.empty_latent(w0, h0);
            } else if q {
                let (a, b, e) = g.qtext(&prompt, &negative, std::slice::from_ref(&src));
                pos = a;
                neg = b;
                // 1.0：照參考圖整張重畫（官方改圖流程）；低於 1：從原圖像素出發
                lat = if denoise >= 0.999 {
                    e
                } else {
                    g.encode(&src, w0, h0)
                };
            } else {
                pos = g.text(&lay.as_ref().map_or_else(|| prompt.clone(), |l| l.prompt(w0, h0)));
                neg = g.neg_text(&pos, &negative, f(p.get("cfg"), 0.0));
                lat = g.encode(&src, w0, h0);
            }
            let smp = sample(
                &mut g,
                &model,
                &pos,
                &neg,
                &lat,
                p,
                seed,
                denoise.min(1.0),
                None,
                (w0, h0),
            );
            let (smp, w1, h1, stepped) = steppe_latent(&mut g, smp, p, seed, w0, h0);
            let im = g.decode(&smp, w1, h1);
            (img, w, h) = if stepped {
                (im, w1, h1)
            } else {
                hires(&mut g, im, p, &model, &pos, &neg, seed, w0, h0, lay.as_ref(), &negative)
            };
        }
        "inpaint" | "outpaint" => {
            // 擴圖＝局部重繪的特例：ImagePadForOutpaint 把畫布往外補灰、外圈當遮罩（往原圖內羽化），整張重畫遮罩那圈
            let outpaint = mode == "outpaint";
            let init = p.get("init_image").cloned().unwrap_or(Value::Null);
            let mask_name = p.get("mask").cloned().unwrap_or(Value::Null);
            let (mut ow, mut oh) = image_size(&inp(&init))?;
            let ip = p
                .get("inpaint")
                .filter(|v| truthy(Some(v)))
                .unwrap_or(&empty);
            let (orig, full_mask, orig_unpadded);
            if outpaint {
                let op = p.get("outpaint").filter(|v| v.is_object()).unwrap_or(&empty);
                // 節點要 8 的倍數：往上取
                let side = |k: &str| (i(op.get(k), 0).clamp(0, 2048) + 7) / 8 * 8;
                let (l, t, r, b) = (side("left"), side("top"), side("right"), side("bottom"));
                if l + t + r + b == 0 {
                    return err("擴圖：至少要選一邊往外擴");
                }
                let li = g.add("LoadImage", json!({"image": init}));
                let feather = i(op.get("feather"), 40).clamp(0, 400);
                let pad = g.add(
                    "ImagePadForOutpaint",
                    json!({"image": li, "left": l, "top": t, "right": r, "bottom": b, "feathering": feather}),
                );
                orig_unpadded = Some(li);
                orig = pad.clone();
                full_mask = Graph::slot(&pad, 1);
                (ow, oh) = (ow + l + r, oh + t + b);
                if ow * oh > 4096 * 4096 {
                    return err("擴圖後超過 4096×4096，請把往外擴的像素改小");
                }
            } else {
                orig_unpadded = None;
                orig = g.add("LoadImage", json!({"image": init}));
                full_mask = g.add(
                    "LoadImageMask",
                    json!({"image": mask_name, "channel": "red"}),
                );
            }
            let (rx, ry, rw, rh, region, rmask);
            if !outpaint && s(ip.get("area"), "") == "masked" {
                let Some(bb) = mask_bbox(&inp(&mask_name))? else {
                    return err("遮罩是空的，請先在圖上塗出要重繪的區域");
                };
                let pad = i(ip.get("padding"), 64).clamp(0, 1024);
                let (x0, y0) = ((bb.0 - pad).max(0), (bb.1 - pad).max(0));
                let (x1, y1) = (ow.min(bb.2 + pad), oh.min(bb.3 + pad));
                (rx, ry, rw, rh) = (x0, y0, x1 - x0, y1 - y0);
                region = g.add(
                    "ImageCrop",
                    json!({"image": orig, "width": rw, "height": rh, "x": rx, "y": ry}),
                );
                let mi = g.add("MaskToImage", json!({"mask": full_mask}));
                let crop = g.add(
                    "ImageCrop",
                    json!({"image": mi, "width": rw, "height": rh, "x": rx, "y": ry}),
                );
                rmask = g.add("ImageToMask", json!({"channel": "red", "image": crop}));
            } else {
                (rx, ry, rw, rh) = (0, 0, ow, oh);
                region = orig.clone();
                rmask = full_mask.clone();
            }
            let (w0, h0) = fit_pixels(rw, rh, f(ip.get("pixels"), 1024.0 * 1024.0).clamp(256.0 * 256.0, 4096.0 * 4096.0), step);
            let work = g.scale(&region, w0, h0, "disabled", "lanczos");
            let mut wmask = g.mask_scale(&rmask, w0, h0);
            let grow = i(ip.get("grow"), 8);
            if grow != 0 {
                let expand = 1i64.max((grow as f64 * w0 as f64 / rw as f64).trunc() as i64);
                wmask = g.add(
                    "GrowMask",
                    json!({"mask": wmask, "expand": expand, "tapered_corners": true}),
                );
            }
            let mut lll = vec![];
            if s(ip.get("method"), "lllite") == "lllite" && g.family == "anima" {
                lll.push((
                    lllite("inpaint"),
                    work.clone(),
                    Some(wmask.clone()),
                    f(ip.get("strength"), 1.0),
                    0.0,
                    1.0,
                ));
            }
            let model = model_chain(&mut g, p, lll);
            let out = if g.mmimage() {
                // MiniMax H3 Image：擴圖餵未補灰邊的原圖當 <Picture 1>（探針 p2a 實測接縫最自然），重繪則餵裁切區 work
                let ref_img = if outpaint { orig_unpadded.unwrap_or_else(|| work.clone()) } else { work.clone() };
                let mp = if outpaint {
                    let tail = adapt_mmimage_refs(&prompt);
                    if tail.trim().is_empty() { MMIMG_OUTPAINT_HINT.to_string() } else { format!("{MMIMG_OUTPAINT_HINT} {tail}") }
                } else {
                    ensure_mm_picture1(&adapt_mmimage_refs(&prompt))
                };
                let (pos, neg, _) = mmimage_cond(&mut g, p, &mp, std::slice::from_ref(&ref_img), json!(w0), json!(h0), false);
                let enc = g.encode(&work, w0, h0);
                let lat = g.add("SetLatentNoiseMask", json!({"samples": enc, "mask": wmask}));
                let smp = mmimage_sample(&mut g, &model, &pos, &neg, &lat, p, seed, f(p.get("denoise"), 1.0));
                mmimage_decode(&mut g, &smp, p)
            } else {
                // Qwen 2.1：整塊區域當參考圖，重繪處才接得上周圍（擴圖時它會照參考圖把灰邊畫出來：補一句叫它延伸場景）
                let (pos, neg) = if q {
                    let qp = if outpaint { format!("{OUTPAINT_HINT} {prompt}") } else { prompt.clone() };
                    let (a, b, _) = g.qtext(&qp, &negative, std::slice::from_ref(&work));
                    (a, b)
                } else {
                    let pos = g.text(&prompt);
                    let neg = g.neg_text(&pos, &negative, f(p.get("cfg"), 0.0));
                    (pos, neg)
                };
                let enc = g.encode(&work, w0, h0);
                let lat = g.add("SetLatentNoiseMask", json!({"samples": enc, "mask": wmask}));
                let smp = sample(
                    &mut g,
                    &model,
                    &pos,
                    &neg,
                    &lat,
                    p,
                    seed,
                    f(p.get("denoise"), 1.0),
                    None,
                    (w0, h0),
                );
                g.decode(&smp, w0, h0)
            };
            // 縮回原尺寸後貼回原圖：遮罩外的像素完全保留，邊緣用模糊遮罩過渡
            let out = g.scale(&out, rw, rh, "disabled", "lanczos");
            let cmask = if grow != 0 {
                g.add(
                    "GrowMask",
                    json!({"mask": rmask, "expand": grow, "tapered_corners": true}),
                )
            } else {
                rmask.clone()
            };
            let cmask = g.mask_blur(&cmask, i(ip.get("blur"), 12));
            img = g.add("ImageCompositeMasked", json!({"destination": orig, "source": out, "x": rx, "y": ry, "resize_source": false, "mask": cmask}));
            (w, h) = (ow, oh);
        }
        "multiref" if fam == "anima" => {
            let cfg = &p["snapref"];
            let refs = p["refs"].as_array().filter(|a| (1..=8).contains(&a.len()))
                .ok_or_else(|| GraphError("SnapRef 需要 1～8 張參考圖".into()))?;
            let adapter = cfg["adapter"].as_str().ok_or_else(|| GraphError("沒有指定 SnapRef 權重".into()))?;
            let mode = SNAP_MODES.iter().find(|(id, _)| Some(*id) == cfg["mode"].as_str())
                .ok_or_else(|| GraphError("不支援的 SnapRef 模式".into()))?.1;
            let model = model_chain(&mut g, p, vec![]);
            let mut inputs = json!({"model":model, "clip":g.clip(), "vae":g.vae(), "adapter":adapter, "mode":mode,
                "fidelity":snap_number(cfg.get("fidelity"), 1.0, "Fidelity")?});
            for index in 0..8 {
                let suffix = if index == 0 { String::new() } else { format!("_{}", index + 1) };
                let (image, strength) = match refs.get(index) {
                    Some(r) => (r["image"].as_str().filter(|s| !s.is_empty() && *s != "none"
                        && !s.contains(['/', '\\', ':']) && *s != "." && *s != "..")
                        .ok_or_else(|| GraphError(format!("第 {} 張參考圖需要 input 資料夾內的檔名", index + 1)))?,
                        snap_number(r.get("strength"), 2.0, "Strength")?),
                    None => ("none", 1.0),
                };
                inputs[format!("reference{suffix}")] = json!(image);
                inputs[format!("strength{suffix}")] = json!(strength);
            }
            let mut characters = 0;
            let mut roles = Vec::new();
            for (i,r) in refs.iter().enumerate() {
                let role = if mode == "Mix" { r["snap_role"].as_str().unwrap_or(if i == 0 {"char"} else {"style"}) }
                    else if mode == "Style" { "style" } else { "char" };
                if !matches!(role, "cs"|"char"|"style") { return err("無效的 SnapRef 圖片用途"); }
                if role != "style" && r["strength"].as_f64().unwrap_or(1.0) > 0.0 { characters += 1; }
                roles.push(role);
            }
            if mode == "Mix" { inputs["mix_roles"] = json!(roles.join(",")); }
            if cfg["two_characters"] == true {
                if characters != 2 { return err("雙角色請各放一張有效的角色圖，畫風圖不計入"); }
                inputs["two_characters"] = json!(true);
            }
            let model = g.add("SnapRefSimple", inputs);
            let (w0, h0) = (snap(f(p.get("width"), 0.0), step, 256), snap(f(p.get("height"), 0.0), step, 256));
            let (pos, neg, lat) = (g.text(&prompt), g.text(&negative), g.empty_latent(w0, h0));
            let samples = sample(&mut g, &model, &pos, &neg, &lat, p, seed, 1.0, None, (w0, h0));
            let (samples, w1, h1, _) = steppe_latent(&mut g, samples, p, seed, w0, h0);
            (w, h) = (w1, h1);
            img = g.decode(&samples, w, h);
        }
        "multiref" if g.moss() => {
            let n = p["refs"].as_array().map_or(0, |a| a.iter().filter(|r| truthy(r.get("image"))).count());
            let cfg=&p["snapref"];
            let v4=cfg["adapter"].as_str().unwrap_or("").to_lowercase().contains("snapref_moss_v4");
            let cap=if v4 {SNAPREF_MOSS_MAX} else {4};
            if !(1..=cap).contains(&n) || p["refs"].as_array().is_none_or(|r|r.len()!=n) {
                return err(format!("MOSS SnapRef 需要 1～{cap} 張有效參考圖"));
            }
            let mut chars=0;
            for (i,r) in p["refs"].as_array().unwrap().iter().enumerate() {
                let file=r["image"].as_str().unwrap_or("");
                if matches!(file,""|"none"|"."|"..") || file.contains(['/', '\\', ':']) {return err("MOSS 參考圖檔名無效");}
                let strength=snap_number(r.get("strength"),2.0,"圖片強度")?;
                let role=if cfg["mode"]=="mix" {r["snap_role"].as_str().unwrap_or(if i==0{"char"}else{"style"})}else{"char"};
                if !matches!(role,"cs"|"style"|"char"){return err("MOSS 圖片用途無效");}
                if strength>0.0 && role!="style" {chars+=1;}
            }
            if cfg["two_characters"]==true && (!v4 || cfg["mode"]=="style" || chars<2 || cfg["character_strength"].as_f64()==Some(0.0)) {
                return err("分開角色需要 v4 及至少兩張有效角色圖");
            }
            let model = model_chain(&mut g, p, vec![]);
            let (w0, h0) = (snap(f(p.get("width"), 0.0), step, 256), snap(f(p.get("height"), 0.0), step, 256));
            let (pos, neg, lat) = (g.text(&prompt), g.text(&negative), g.empty_latent(w0, h0));
            let samples = sample(&mut g, &model, &pos, &neg, &lat, p, seed, 1.0, None, (w0, h0));
            let (samples, w1, h1, _) = steppe_latent(&mut g, samples, p, seed, w0, h0);
            (w, h) = (w1, h1);
            img = g.decode(&samples, w, h);
        }
        "multiref" if g.mmimage() => (img, w, h) = mmimage_graph(&mut g, p, input_dir, "multiref", &prompt, seed)?,
        "multiref" => {
            // 多圖參考（Qwen 2.1 最多 10 張；MiniMax H3 Image 走上方分支最多 16 張）
            if !q {
                return err("多圖參考支援 Qwen 2.1、MiniMax H3 Image、Anima 與 MOSS（SnapRef）模型，請先切換模型");
            }
            let refs: Vec<&Value> = match p.get("refs") {
                Some(Value::Array(a)) => a
                    .iter()
                    .filter(|r| truthy(r.get("image")))
                    .take(10)
                    .collect(),
                _ => vec![],
            };
            if refs.is_empty() {
                return err("請先加入至少一張參考圖");
            }
            let auto = s(p.get("size_mode"), "auto") == "auto";
            let (rw0, rh0) = image_size(&inp(&refs[0]["image"]))?;
            let (w0, h0) = if auto {
                fit_pixels(rw0, rh0, or_f(p, "pixels", QWEN21_PIXELS), step)
            } else {
                (
                    snap(f(p.get("width"), 0.0), step, 256),
                    snap(f(p.get("height"), 0.0), step, 256),
                )
            };
            let mut imgs = vec![];
            for (k, r) in refs.iter().enumerate() {
                let (tw, th) = if k == 0 && auto {
                    (w0, h0)
                } else {
                    let (iw, ih) = image_size(&inp(&r["image"]))?;
                    fit_pixels(iw, ih, or_f(p, "ref_pixels", 512.0 * 1024.0), step)
                };
                let li = g.add("LoadImage", json!({"image": r["image"]}));
                imgs.push(g.scale(&li, tw, th, "center", "lanczos"));
            }
            let model = model_chain(&mut g, p, vec![]);
            let (pos, neg, mut lat) = g.qtext(&prompt, &negative, &imgs);
            if !auto {
                lat = g.add(
                    "EmptyLatentImage",
                    json!({"width": w0, "height": h0, "batch_size": 1}),
                );
            }
            let smp = sample(
                &mut g,
                &model,
                &pos,
                &neg,
                &lat,
                p,
                seed,
                1.0,
                None,
                (w0, h0),
            );
            let (smp, w1, h1, _) = steppe_latent(&mut g, smp, p, seed, w0, h0);
            img = g.decode(&smp, w1, h1);
            (w, h) = (w1, h1);
        }
        "headswap" => {
            // 漫畫修角色只換頭（2026-11-16）：SAM3 找頭 → AnimaHeadCrop 裁頭放大 → Qwen 多圖參考（<image1>＝頭部裁切）
            // 只在頭部遮罩裡重畫（SetLatentNoiseMask）→ AnimaHeadStitch 對齊顏色貼回原圖；節點在 resources\extras\anima_comic_nodes
            if !q {
                return err("多圖參考只支援 Qwen 2.1 模型（Noct Q），請先在「模型」換成 Qwen 2.1");
            }
            let init = p.get("init_image").cloned().unwrap_or(Value::Null);
            let (ow, oh) = image_size(&inp(&init))?;
            // refs 空的＝只改頭部（補表情），<image1> 一張圖
            let refs: Vec<&Value> = p.get("refs").and_then(Value::as_array).into_iter().flatten().filter(|r| truthy(r.get("image"))).take(9).collect();
            let hd = p.get("head").filter(|v| v.is_object()).unwrap_or(&empty);
            let pixels = f(hd.get("pixels"), QWEN21_PIXELS).clamp(256.0 * 256.0, 2048.0 * 2048.0);
            let src = g.add("LoadImage", json!({"image": init}));
            // head.mask＝已經挑好的那顆頭（input 裡的黑白遮罩，比對參考圖挑的）；沒給才在這裡跑 SAM3、照 index 挑
            let (det, index) = match hd.get("mask").and_then(Value::as_str).filter(|m| !m.is_empty()) {
                Some(m) => (g.add("LoadImageMask", json!({"image": m, "channel": "red"})), 0),
                None => {
                    let sam = g.add("CheckpointLoaderSimple", json!({"ckpt_name": SAM3_CKPT}));
                    let word = g.add("CLIPTextEncode", json!({"text": s(hd.get("word"), HEAD_PROMPT), "clip": Graph::slot(&sam, 1)}));
                    let det = g.add(
                        "SAM3_Detect",
                        json!({"model": sam, "image": src, "conditioning": word, "threshold": f(hd.get("threshold"), 0.35).clamp(0.05, 0.95),
                               "refine_iterations": 2, "individual_masks": true}),
                    );
                    (det, i(hd.get("index"), 0).clamp(0, 16))
                }
            };
            let crop = g.add(
                "AnimaHeadCrop",
                json!({"image": src, "masks": det, "index": index, "context": f(hd.get("context"), 0.6).clamp(0.0, 3.0),
                       "pixels": pixels as i64, "grow": i(hd.get("grow"), 16).clamp(0, 128), "blur": i(hd.get("blur"), 12).clamp(0, 128)}),
            );
            let mut imgs = vec![crop.clone()];
            for r in &refs {
                let (iw, ih) = image_size(&inp(&r["image"]))?;
                let (tw, th) = fit_pixels(iw, ih, or_f(p, "ref_pixels", 512.0 * 1024.0), step);
                let li = g.add("LoadImage", json!({"image": r["image"]}));
                imgs.push(g.scale(&li, tw, th, "center", "lanczos"));
            }
            let model = model_chain(&mut g, p, vec![]);
            let (pos, neg, _) = g.qtext(&prompt, &negative, &imgs);
            // 裁切的實際尺寸要到 ComfyUI 裡才知道（約 pixels 個像素），編碼／解碼照 pixels 判斷要不要分塊
            let side = pixels.sqrt() as i64;
            let enc = g.encode(&crop, side, side);
            let lat = g.add("SetLatentNoiseMask", json!({"samples": enc, "mask": Graph::slot(&crop, 1)}));
            let smp = sample(&mut g, &model, &pos, &neg, &lat, p, seed, 1.0, None, (side, side));
            let fixed = g.decode(&smp, side, side);
            img = g.add(
                "AnimaHeadStitch",
                json!({"image": src, "fixed": fixed, "mask": Graph::slot(&crop, 1), "stitch": Graph::slot(&crop, 2), "color_match": true}),
            );
            (w, h) = (ow, oh);
        }
        "strip" => {
            // 一鍵脫衣：改圖引擎（Qwen 2.1 或 MiniMax H3 Image）→（可選）Anima 低重繪精修 →（可選）只把改到的地方貼回
            let init = p.get("init_image").cloned().unwrap_or(Value::Null);
            let (ow, oh) = image_size(&inp(&init))?;
            let st = p.get("strip").filter(|v| v.is_object()).unwrap_or(&empty);
            let use_mm = edit_uses_mmimage(p, "strip", &fam);
            let (w0, h0) = fit_pixels(ow, oh, QWEN21_PIXELS, 32);
            let li = g.add("LoadImage", json!({"image": init}));
            // 拉伸、不裁切：最後再拉回原尺寸，構圖一點都不少
            let src = g.scale(&li, w0, h0, "disabled", "lanczos");
            let raw_prompt = s(st.get("qwen_prompt"), "").to_string();
            let edit_family = if use_mm { "mmimage" } else { "qwen21" };
            let mut edit = if use_mm { edit_mmimage_params(p, &fam) } else { edit_qwen_params(p, &fam) };
            if let Some(name) = st["edit_model"].as_str().filter(|m| !m.is_empty()) {
                if edit["model"] != name {
                    let mut custom = Value::Object(crate::server::image_defaults(edit_family, name, ""));
                    custom["loras"] = edit["loras"].clone();
                    edit = custom;
                }
            }
            if st["edit_loras"].is_array() { edit["loras"] = st["edit_loras"].clone(); }
            let (qimg, qprompt, edit_fam) = if use_mm {
                let mp = edit;
                g.switch_family(crate::families::MMIMG);
                let sp = ensure_mm_picture1(&adapt_mmimage_refs(&raw_prompt));
                let mmodel = model_chain(&mut g, &mp, vec![]);
                let (mpos, mneg, mlat) = mmimage_cond(&mut g, &mp, &sp, std::slice::from_ref(&src), json!(w0), json!(h0), false);
                let ms = mmimage_sample(&mut g, &mmodel, &mpos, &mneg, &mlat, &mp, seed, 1.0);
                (mmimage_decode(&mut g, &ms, &mp), sp, crate::families::MMIMG)
            } else {
                // 改圖指令和精修 tag 由內容補丁算好塞進 params（server::api_gen::prepare），graph 本身不含露骨文字
                // 生成頁選的是 Qwen 模型就用它（連同步數、CFG、LoRA）；不然用官方 Turbo，LoRA 留給 Anima 精修那段
                let qp = edit;
                g.switch_family("qwen21");
                let qmodel = model_chain(&mut g, &qp, vec![]);
                let (qpos, qneg, qlat) = g.qtext(&raw_prompt, "", std::slice::from_ref(&src));
                let qs = sample(&mut g, &qmodel, &qpos, &qneg, &qlat, &qp, seed, 1.0, None, (w0, h0));
                (g.decode(&qs, w0, h0), raw_prompt, "qwen21")
            };
            let refine = st.get("refine").map(|v| truthy(Some(v))).unwrap_or(true);
            let (out, ow2, oh2) = if !refine {
                (qimg, w0, h0)
            } else {
                // 舊配方沒有 refine_family，保留舊的 Turbo 取樣與加速策略。
                let rf = s(st.get("refine_family"), "anima");
                if !matches!(rf, "anima" | "sdxl" | "moss" | "krea2" | "qwen21" | "mmimage") {
                    return err("無法辨識精修模型家族");
                }
                let name = s(st.get("refine_model"), STRIP_REFINE);
                let mut ap = if st["refine_family"].is_string() {
                    Value::Object(crate::server::image_defaults(rf, name, ""))
                } else {
                    let turbo = name.to_lowercase().contains("turbo");
                    json!({"model":name,"turbo_lora":!turbo,"steps":if turbo {8} else {10},
                        "cfg":1,"sampler":"euler","scheduler":"simple"})
                };
                ap["loras"] = if st["refine_loras"].is_array() {
                    st["refine_loras"].clone()
                } else if fam == rf {
                    p.get("loras").cloned().unwrap_or(json!([]))
                } else { json!([]) };
                g.switch_family(rf);
                let grid = if g.q() || g.mmimage() { 32 } else { 16 };
                let (aw, ah) = fit_pixels(w0, h0, 1024.0 * 1536.0, grid);
                let qup = g.scale(&qimg, aw, ah, "disabled", "lanczos");
                let amodel = model_chain(&mut g, &ap, vec![]);
                let tags = s(st.get("refine_tags"), "");
                let neg = s(ap.get("negative"), "");
                let refs = std::slice::from_ref(&qup);
                let (apos, aneg) = if g.q() {
                    let (a, b, _) = g.qtext(tags, neg, refs);
                    (a, b)
                } else if g.mmimage() {
                    let (a, b, _) = mmimage_cond(&mut g, &ap, &ensure_mm_picture1(tags), refs, json!(aw), json!(ah), false);
                    (a, b)
                } else {
                    let a = g.text(tags);
                    let b = g.neg_text(&a, neg, f(ap.get("cfg"), 1.0));
                    (a, b)
                };
                let alat = g.encode(&qup, aw, ah);
                let den = f(st.get("refine_denoise"), 0.35).clamp(0.1, 0.8);
                let rimg = if g.mmimage() {
                    let samples = mmimage_sample(&mut g, &amodel, &apos, &aneg, &alat, &ap, seed, den);
                    mmimage_decode(&mut g, &samples, &ap)
                } else {
                    let samples = sample(&mut g, &amodel, &apos, &aneg, &alat, &ap, seed, den, None, (aw, ah));
                    g.decode(&samples, aw, ah)
                };
                let merged = if st.get("merge").map(|v| truthy(Some(v))).unwrap_or(true) {
                    // 改到的地方＝原圖和一採結果雙向相減（ComfyUI ImageBlend difference 為單向 clamp(A-B,0,1)，深色衣物需雙向才不會漏遮罩）；
                    // 先縮一點去掉線條錯位的雜點，再撐大、縮回補洞，最後柔化邊緣
                    let diff_a = g.add("ImageBlend", json!({"image1": src, "image2": qimg, "blend_factor": 1.0, "blend_mode": "difference"}));
                    let diff_b = g.add("ImageBlend", json!({"image1": qimg, "image2": src, "blend_factor": 1.0, "blend_mode": "difference"}));
                    let th = f(st.get("threshold"), 0.15);
                    let mut m: Option<Ref> = None;
                    for diff in [&diff_a, &diff_b] {
                        for ch in ["red", "green", "blue"] {
                            let c = g.add("ImageToMask", json!({"image": diff, "channel": ch}));
                            let t = g.add("ThresholdMask", json!({"mask": c, "value": th}));
                            m = Some(match m {
                                None => t,
                                Some(prev) => g.add("MaskComposite", json!({"destination": prev, "source": t, "x": 0, "y": 0, "operation": "or"})),
                            });
                        }
                    }
                    let mut m = m.unwrap();
                    for e in [-2, 20, -14] {
                        m = g.add("GrowMask", json!({"mask": m, "expand": e, "tapered_corners": true}));
                    }
                    let m = g.mask_blur(&m, 6);
                    let m = g.mask_scale(&m, aw, ah);
                    g.add("ImageCompositeMasked", json!({"destination": qup, "source": rimg, "x": 0, "y": 0, "resize_source": false, "mask": m}))
                } else {
                    rimg
                };
                (merged, aw, ah)
            };
            // 輸出回到原圖尺寸（2026-10-29 實測 832×1216 的原圖出來變 1024×1536，長寬比差 2.5%）；太大的原圖照比例縮到 STRIP_MAX_OUT
            let (tw, th) = if ow * oh <= STRIP_MAX_OUT { (ow, oh) } else { fit_pixels(ow, oh, STRIP_MAX_OUT as f64, 8) };
            img = if (ow2, oh2) != (tw, th) { g.scale(&out, tw, th, "disabled", "lanczos") } else { out };
            (w, h) = (tw, th);
            prompt = qprompt;
            fam = edit_fam.into();
        }
        "sheet" => {
            // 四視圖編輯：圖1＝角色設定稿（構圖、尺寸照它），圖2＝可選的服裝參考；支援 Qwen 2.1 與 MiniMax H3 Image
            let init = p.get("init_image").cloned().unwrap_or(Value::Null);
            let (ow, oh) = image_size(&inp(&init))?;
            let sh = p.get("sheet").filter(|v| v.is_object()).unwrap_or(&empty);
            let req = s(sh.get("req"), "").trim().to_string();
            if req.is_empty() {
                return err("請先寫「修改要求」（或從常用要求挑一個）");
            }
            let use_mm = edit_uses_mmimage(p, "sheet", &fam);
            let (w0, h0) = fit_pixels(ow, oh, 1280.0 * 1280.0, 32);
            let li = g.add("LoadImage", json!({"image": init}));
            let mut imgs = vec![g.scale(&li, w0, h0, "center", "lanczos")];
            let rf = sh.get("ref").filter(|v| truthy(Some(v))).cloned();
            if let Some(rf) = &rf {
                let (rw, rh) = image_size(&inp(rf))?;
                let (tw, th) = fit_pixels(rw, rh, 1024.0 * 1024.0, 32);
                let ri = g.add("LoadImage", json!({"image": rf}));
                imgs.push(g.scale(&ri, tw, th, "center", "lanczos"));
            }
            if use_mm {
                let mp = edit_mmimage_params(p, &fam);
                g.switch_family(crate::families::MMIMG);
                let sp = sheet_prompt_for(&req, rf.is_some(), crate::families::MMIMG);
                let model = model_chain(&mut g, &mp, vec![]);
                let (pos, neg, lat) = mmimage_cond(&mut g, &mp, &sp, &imgs, json!(w0), json!(h0), false);
                let smp = mmimage_sample(&mut g, &model, &pos, &neg, &lat, &mp, seed, 1.0);
                img = mmimage_decode(&mut g, &smp, &mp);
                (w, h) = (w0, h0);
                prompt = sp;
                fam = crate::families::MMIMG.into();
            } else {
                let qp = edit_qwen_params(p, &fam);
                g.switch_family("qwen21");
                let sp = sheet_prompt(&req, rf.is_some());
                let model = model_chain(&mut g, &qp, vec![]);
                let (pos, neg, lat) = g.qtext(&sp, "", &imgs);
                let smp = sample(&mut g, &model, &pos, &neg, &lat, &qp, seed, 1.0, None, (w0, h0));
                img = g.decode(&smp, w0, h0);
                (w, h) = (w0, h0);
                prompt = sp;
                fam = "qwen21".into();
            }
        }
        "diff" => {
            // 差分：一張角色圖改表情／動作，支援 Qwen 2.1 與 MiniMax H3 Image
            let init = p.get("init_image").cloned().unwrap_or(Value::Null);
            let (ow, oh) = image_size(&inp(&init))?;
            let req = p.get("diff").map(|d| s(d.get("req"), "")).unwrap_or("").trim().to_string();
            if req.is_empty() {
                return err("差分：請先選或寫一個要改的表情／動作");
            }
            let use_mm = edit_uses_mmimage(p, "diff", &fam);
            let (w0, h0) = fit_pixels(ow, oh, QWEN21_PIXELS, 32);
            let li = g.add("LoadImage", json!({"image": init}));
            let src = g.scale(&li, w0, h0, "center", "lanczos");
            if use_mm {
                let mp = edit_mmimage_params(p, &fam);
                g.switch_family(crate::families::MMIMG);
                let dp = diff_prompt_for(&req, crate::families::MMIMG);
                let model = model_chain(&mut g, &mp, vec![]);
                let (pos, neg, lat) = mmimage_cond(&mut g, &mp, &dp, std::slice::from_ref(&src), json!(w0), json!(h0), false);
                let smp = mmimage_sample(&mut g, &model, &pos, &neg, &lat, &mp, seed, 1.0);
                img = mmimage_decode(&mut g, &smp, &mp);
                (w, h) = (w0, h0);
                prompt = dp;
                fam = crate::families::MMIMG.into();
            } else {
                let qp = edit_qwen_params(p, &fam);
                g.switch_family("qwen21");
                let dp = diff_prompt(&req);
                let model = model_chain(&mut g, &qp, vec![]);
                let (pos, neg, lat) = g.qtext(&dp, "", std::slice::from_ref(&src));
                let smp = sample(&mut g, &model, &pos, &neg, &lat, &qp, seed, 1.0, None, (w0, h0));
                img = g.decode(&smp, w0, h0);
                (w, h) = (w0, h0);
                prompt = dp;
                fam = "qwen21".into();
            }
        }
        "detail" => {
            // 修臉／修手：/api/detail 先用 SAM3 找出每個物件的遮罩（存在 input），這裡每個遮罩各裁一塊、放大重畫、貼回；
            // 一段接一段（下一段的底圖是上一段貼好的），共用同一組模型，不用 LLLite（低重繪不需要）
            let init = p.get("init_image").cloned().unwrap_or(Value::Null);
            let (ow, oh) = image_size(&inp(&init))?;
            let dt = p.get("detail").filter(|v| v.is_object()).unwrap_or(&empty);
            let masks: Vec<Value> = dt
                .get("masks")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|m| truthy(Some(m)))
                .take(8)
                .cloned()
                .collect();
            if masks.is_empty() {
                return err("修細節：沒有偵測到要修的地方");
            }
            let den = f(p.get("denoise"), 0.4).clamp(0.05, 1.0);
            let grow = i(dt.get("grow"), 8).clamp(0, 64);
            let blur = i(dt.get("blur"), 8).clamp(0, 64);
            let pixels = f(dt.get("pixels"), 1024.0 * 1024.0).clamp(256.0 * 256.0, 1536.0 * 1536.0);
            let extra = s(dt.get("extra"), "").trim();
            let text = if extra.is_empty() { prompt.clone() } else { format!("{prompt}, {extra}") };
            let model = model_chain(&mut g, p, vec![]);
            let cfg = f(p.get("cfg"), 0.0);
            let shared = (!q && !mm).then(|| {
                let pos = g.text(&text);
                (pos.clone(), g.neg_text(&pos, &negative, cfg))
            });
            let mut cur = g.add("LoadImage", json!({"image": init}));
            for (k, m) in masks.iter().enumerate() {
                let Some(bb) = mask_bbox(&inp(m))? else {
                    continue;
                };
                // 外框四周多留一點（物件越大留越多），重畫時才看得到周圍、接得上
                let pad = 24.max((bb.2 - bb.0).max(bb.3 - bb.1) / 3);
                let (x0, y0) = ((bb.0 - pad).max(0), (bb.1 - pad).max(0));
                let (x1, y1) = (ow.min(bb.2 + pad), oh.min(bb.3 + pad));
                let (rw, rh) = (x1 - x0, y1 - y0);
                let region = g.add("ImageCrop", json!({"image": cur, "width": rw, "height": rh, "x": x0, "y": y0}));
                let lm = g.add("LoadImageMask", json!({"image": m, "channel": "red"}));
                let mi = g.add("MaskToImage", json!({"mask": lm}));
                let crop = g.add("ImageCrop", json!({"image": mi, "width": rw, "height": rh, "x": x0, "y": y0}));
                let rmask = g.add("ImageToMask", json!({"channel": "red", "image": crop}));
                let (w0, h0) = fit_pixels(rw, rh, pixels, step);
                let work = g.scale(&region, w0, h0, "disabled", "lanczos");
                let mut wmask = g.mask_scale(&rmask, w0, h0);
                if grow > 0 {
                    let expand = 1i64.max((grow as f64 * w0 as f64 / rw as f64).trunc() as i64);
                    wmask = g.add("GrowMask", json!({"mask": wmask, "expand": expand, "tapered_corners": true}));
                }
                let out = if mm {
                    let mp = ensure_mm_picture1(&adapt_mmimage_refs(&text));
                    let (pos, neg, _) = mmimage_cond(&mut g, p, &mp, std::slice::from_ref(&work), json!(w0), json!(h0), false);
                    let enc = g.encode(&work, w0, h0);
                    let lat = g.add("SetLatentNoiseMask", json!({"samples": enc, "mask": wmask}));
                    let smp = mmimage_sample(&mut g, &model, &pos, &neg, &lat, p, seed + k as i64, den);
                    mmimage_decode(&mut g, &smp, p)
                } else {
                    let (pos, neg) = match &shared {
                        Some(x) => x.clone(),
                        None => {
                            let (a, b, _) = g.qtext(&text, &negative, std::slice::from_ref(&work));
                            (a, b)
                        }
                    };
                    let enc = g.encode(&work, w0, h0);
                    let lat = g.add("SetLatentNoiseMask", json!({"samples": enc, "mask": wmask}));
                    let smp = sample(&mut g, &model, &pos, &neg, &lat, p, seed + k as i64, den, None, (w0, h0));
                    g.decode(&smp, w0, h0)
                };
                let out = g.scale(&out, rw, rh, "disabled", "lanczos");
                let cmask = if grow > 0 {
                    g.add("GrowMask", json!({"mask": rmask, "expand": grow, "tapered_corners": true}))
                } else {
                    rmask.clone()
                };
                let cmask = g.mask_blur(&cmask, blur);
                cur = g.add(
                    "ImageCompositeMasked",
                    json!({"destination": cur, "source": out, "x": x0, "y": y0, "resize_source": false, "mask": cmask}),
                );
            }
            img = cur;
            (w, h) = (ow, oh);
        }
        "rembg" => {
            // 一鍵去背：BiRefNet 出前景遮罩 → 當透明度接回原圖（官方藍圖 Remove Background (BiRefNet) 的接法），存成透明 PNG
            let init = p.get("init_image").cloned().unwrap_or(Value::Null);
            let (ow, oh) = image_size(&inp(&init))?;
            let li = g.add("LoadImage", json!({"image": init}));
            let bm = g.add("LoadBackgroundRemovalModel", json!({"bg_removal_name": s(p.get("bg_model"), BG_MODEL)}));
            let m = g.add("RemoveBackground", json!({"bg_removal_model": bm, "image": li}));
            let inv = g.add("InvertMask", json!({"mask": m}));
            img = g.add("JoinImageWithAlpha", json!({"image": li, "alpha": inv}));
            (w, h) = (ow, oh);
        }
        "upscale" => {
            let init = p.get("init_image").cloned().unwrap_or(Value::Null);
            let (ow, oh) = image_size(&inp(&init))?;
            let up = p
                .get("upscale")
                .filter(|v| truthy(Some(v)))
                .unwrap_or(&empty);
            let sc = f(up.get("scale"), 2.0);
            let upscaler_name = s(up.get("upscaler"), "4x-AnimeSharp.safetensors");
            if let Some(kind) = upscaler_name.strip_prefix("steppe:") {
                let use_flux2 = kind == "flux2"
                    || (kind == "auto" && matches!(fam.as_str(), "moss" | "flux"));
                let (vae_name, steppe_model) = if use_flux2 {
                    ("flux2-vae.safetensors", "steppe_flux_2_200M_1step.safetensors")
                } else {
                    ("qwen_image_vae.safetensors", "steppe_wan_2_1_200M_1step.safetensors")
                };
                let passes: i64 = if sc >= 3.5 { 2 } else { 1 };
                let mult = if passes == 2 { 4 } else { 2 };
                let hff = f(up.get("hff"), 0.9).clamp(-1.0, 1.0);
                let li = g.add("LoadImage", json!({"image": init}));
                let vae = g.add("VAELoader", json!({"vae_name": vae_name}));
                let mut lat = g.add("VAEEncode", json!({"pixels": li, "vae": vae}));
                let loader = g.add(
                    "SteppeLoadUpscaler",
                    json!({"model_name": steppe_model, "dtype": "auto", "compile": false}),
                );
                for pass in 0..passes {
                    lat = g.add(
                        "SteppeUpscaleLatent",
                        json!({
                            "upscaler": loader,
                            "latent": lat,
                            "spatial": true,
                            "temporal": false,
                            "hff": hff,
                            "guidance": 1.0,
                            "steps": 0,
                            "seed": seed.wrapping_add(pass),
                        }),
                    );
                }
                let im = g.add("VAEDecode", json!({"samples": lat, "vae": vae}));
                (img, w, h) = (im, ow * mult, oh * mult);
            } else {
                let st = if q || mm { 32 } else { 8 };
                let (w0, h0) = (snap(ow as f64 * sc, st, 64), snap(oh as f64 * sc, st, 64));
                let loader = g.add(
                    "UpscaleModelLoader",
                    json!({"model_name": raw(up, "upscaler", json!("4x-AnimeSharp.safetensors"))}),
                );
                let li = g.add("LoadImage", json!({"image": init}));
                let im = g.add(
                    "ImageUpscaleWithModel",
                    json!({"upscale_model": loader, "image": li}),
                );
                let mut im = g.scale(&im, w0, h0, "disabled", "lanczos");
                if truthy(up.get("refine")) {
                    let model = model_chain(&mut g, p, vec![]);
                    if mm {
                        let mp = ensure_mm_picture1(&adapt_mmimage_refs(&prompt));
                        let (pos, neg, _) = mmimage_cond(&mut g, p, &mp, std::slice::from_ref(&im), json!(w0), json!(h0), false);
                        let lat = g.encode(&im, w0, h0);
                        let smp = mmimage_sample(&mut g, &model, &pos, &neg, &lat, p, seed, f(up.get("denoise"), 0.3));
                        im = mmimage_decode(&mut g, &smp, p);
                    } else {
                        let (pos, neg) = if q {
                            let (a, b, _) = g.qtext(&prompt, &negative, &[]);
                            (a, b)
                        } else {
                            let pos = g.text(&prompt);
                            let neg = g.neg_text(&pos, &negative, f(p.get("cfg"), 0.0));
                            (pos, neg)
                        };
                        let lat = g.encode(&im, w0, h0);
                        let smp = sample(
                            &mut g,
                            &model,
                            &pos,
                            &neg,
                            &lat,
                            p,
                            seed,
                            f(up.get("denoise"), 0.3),
                            None,
                            (w0, h0),
                        );
                        im = g.decode(&smp, w0, h0);
                    }
                }
                (img, w, h) = (im, w0, h0);
            }
        }
        other => return err(format!("未知的模式：{other}")),
    }
    g.add(
        "SaveImage",
        json!({"images": img, "filename_prefix": format!("AnimaWeb/{mode}")}),
    );
    let info = json!({"prompt": prompt, "negative": negative, "seed": seed, "width": w, "height": h, "mode": mode, "family": fam});
    Ok((g.nodes, info))
}
