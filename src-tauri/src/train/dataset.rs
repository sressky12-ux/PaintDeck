//! 訓練參數計算、訓練圖片整理與描述標籤處理。

use super::*;
use super::configs::save_interval;

// ================================================================ 參數

/// 兩種引擎共用強度倍率、取整方式和步數說明，各自決定上下限與存檔間隔。
pub(super) fn training_steps(images: usize, level: &str, per: f64, unit: &str, lo: f64, hi: f64) -> (u64, String) {
    if level == "smoke" {
        return (100, "試跑模式：固定 100 步（先確認資料、模型與環境能跑通，不建議直接當成品）".into());
    }
    let (mult, level_name) = match level {
        "light" => (0.6, "輕"),
        "full" => (1.5, "充分"),
        _ => (1.0, "標準"),
    };
    let raw = images as f64 * per * mult;
    let steps = ((raw / 50.0).round() * 50.0).clamp(lo, hi) as u64;
    let mut why = format!("{images} {unit} × 每{unit}約看 {} 次", per * mult);
    if (raw - steps as f64).abs() < 50.0 {
        why.push_str(&format!(" ≈ {steps} 步"));
    } else if raw < lo {
        why.push_str(&format!(" 只有 {raw:.0} 步，太少會學不起來，拉到下限 {steps} 步"));
    } else {
        why.push_str(&format!(" 有 {raw:.0} 步，再多只會背圖，壓到上限 {steps} 步"));
    }
    why.push_str(&format!("（{level_name}）"));
    (steps, why)
}

/// 照「每張圖看幾次」算步數。回 {steps, epochs, rank, alpha, lr, optimizer, resolution, batch, caption_dropout, flip, why}
pub fn auto_params(fam: &Fam, kind: &str, images: usize, level: &str) -> Value {
    let per = match kind {
        "character" => 30.0,
        "concept" => 25.0,
        _ => 20.0,
    };
    let (lo, hi) = if fam.video { (1000.0, 8000.0) } else { (500.0, 6000.0) };
    let unit = if fam.video { "段" } else { "張" };
    let (steps, mut why) = training_steps(images, level, per, unit, lo, hi);
    let epochs = if level == "smoke" {
        1
    } else if steps <= 1500 {
        5
    } else if steps <= 3000 {
        8
    } else {
        10
    };
    why.push_str(&format!("；每 {} 步存一版，共 {epochs} 版", save_interval(steps, epochs)));
    json!({
        "steps": steps,
        "epochs": epochs,
        "rank": fam.rank,
        "alpha": fam.rank,
        "lr": fam.lr,
        "optimizer": "adamw8bit",
        "resolution": fam.res,
        "batch": 1,
        "caption_dropout": 0.05,
        "flip": kind != "character" && !fam.video,
        "why": why,
    })
}

// ================================================================ 訓練圖

/// 不放大、邊長對齊 64、面積不超過 target
pub fn fit_size(w: u32, h: u32, target_px: u64) -> (u32, u32) {
    let (wf, hf) = (f64::from(w.max(1)), f64::from(h.max(1)));
    let s = (target_px as f64 / (wf * hf)).sqrt().min(1.0);
    let al = |v: f64| (((v * s + 1e-6) / 64.0).floor() as u32 * 64).max(64);
    (al(wf), al(hf))
}

/// 差異雜湊：縮成 9×8 灰階，每格跟右邊那格比
pub fn dhash(img: &image::DynamicImage) -> u64 {
    let g = img.resize_exact(9, 8, image::imageops::FilterType::Triangle).to_luma8();
    let mut h = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            h = (h << 1) | u64::from(g.get_pixel(x, y).0[0] > g.get_pixel(x + 1, y).0[0]);
        }
    }
    h
}

/// 幾乎一樣的圖（雜湊差 max_bits 個位元以內），回 (前面那張, 後面那張)
pub fn near_dupes(hashes: &[(String, u64)], max_bits: u32) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (i, (a, ha)) in hashes.iter().enumerate() {
        for (b, hb) in &hashes[i + 1..] {
            if (ha ^ hb).count_ones() <= max_bits {
                out.push((a.clone(), b.clone()));
            }
        }
    }
    out
}

/// 把一張原圖整理進專案資料夾：先依 EXIF 轉正、透明底鋪白、縮到約 100 萬像素（置中裁到 64 的倍數）、存成 NNNN.png。
/// 若原圖旁有同名 `.mask.png`，會套用同一方向與裁切一起存成 NNNN.mask.png。原圖不動。
pub fn import_image(src: &Path, dst_dir: &Path, index: usize) -> Result<Value, String> {
    use image::ImageDecoder;
    let open = || image::ImageReader::open(src).and_then(image::ImageReader::with_guessed_format).map_err(|e| format!("打不開：{e}"));
    let mut dec = open()?.into_decoder().map_err(|_| "這個檔不是看得懂的圖片".to_string())?;
    let (raw_w, raw_h) = dec.dimensions();
    if raw_w == 0 || raw_h == 0 {
        return Err("這個檔不是看得懂的圖片".into());
    }
    if u64::from(raw_w) * u64::from(raw_h) > MAX_SRC_PX {
        return Err(format!("圖太大（{raw_w}×{raw_h}，超過 5000 萬像素），請先縮小再放進來"));
    }
    let orient = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut decoded = image::DynamicImage::from_decoder(dec).map_err(|_| "這張圖解不開（檔案可能壞了）".to_string())?;
    decoded.apply_orientation(orient);
    let (sw, sh) = (decoded.width(), decoded.height());
    let rgba = decoded.to_rgba8();
    let mut rgb = image::RgbImage::new(sw, sh);
    for (o, p) in rgb.pixels_mut().zip(rgba.pixels()) {
        let a = u32::from(p.0[3]);
        for c in 0..3 {
            o.0[c] = ((u32::from(p.0[c]) * a + 255 * (255 - a) + 127) / 255) as u8;
        }
    }
    let (tw, th) = fit_size(sw, sh, TARGET_PX);
    let scale = (f64::from(tw) / f64::from(sw)).max(f64::from(th) / f64::from(sh));
    let (rw, rh) = (((f64::from(sw) * scale).ceil() as u32).max(tw), ((f64::from(sh) * scale).ceil() as u32).max(th));
    let img = image::DynamicImage::ImageRgb8(rgb);
    let img = if (rw, rh) == (sw, sh) { img } else { img.resize_exact(rw, rh, image::imageops::FilterType::CatmullRom) };
    let img = img.crop_imm((rw - tw) / 2, (rh - th) / 2, tw, th);
    // 若原圖旁有同名 .mask.png，先驗證並處理完再一起存檔，避免遮罩失敗留下孤兒原圖
    let mask_out = if let Some(stem) = src.file_stem().and_then(|s| s.to_str()) {
        let sidecar = src.with_file_name(format!("{stem}.mask.png"));
        if sidecar.is_file() {
            let mut m = image::ImageReader::open(&sidecar)
                .and_then(image::ImageReader::with_guessed_format)
                .map_err(|e| format!("遮罩打不開：{e}"))?
                .decode()
                .map_err(|_| "遮罩圖解不開（檔案可能壞了）".to_string())?;
            if orient != image::metadata::Orientation::NoTransforms && (m.width(), m.height()) == (raw_w, raw_h) {
                m.apply_orientation(orient);
            }
            if (m.width(), m.height()) != (sw, sh) {
                return Err(format!("遮罩尺寸（{}×{}）與轉正後的原圖（{sw}×{sh}）不符", m.width(), m.height()));
            }
            let m = if (rw, rh) == (sw, sh) { m } else { m.resize_exact(rw, rh, image::imageops::FilterType::CatmullRom) };
            Some(m.crop_imm((rw - tw) / 2, (rh - th) / 2, tw, th))
        } else {
            None
        }
    } else {
        None
    };
    std::fs::create_dir_all(dst_dir).map_err(|e| format!("建不了資料夾：{e}"))?;
    let file = format!("{index:04}.png");
    let img_path = dst_dir.join(&file);
    img.save(&img_path).map_err(|e| format!("存不進去：{e}"))?;
    if let Some(m) = mask_out {
        if let Err(e) = m.save(dst_dir.join(format!("{index:04}.mask.png"))) {
            let _ = std::fs::remove_file(&img_path);
            return Err(format!("遮罩存不進去：{e}"));
        }
    }
    Ok(json!({
        "file": file,
        "w": tw,
        "h": th,
        "src_w": sw,
        "src_h": sh,
        "small": u64::from(sw) * u64::from(sh) < SMALL_PX,
        "hash": format!("{:016x}", dhash(&img)),
        "src_name": src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
    }))
}

pub(super) fn on(item: &Value) -> bool {
    item.get("off").and_then(Value::as_bool) != Some(true)
}

pub(super) fn bucket(w: u64, h: u64) -> &'static str {
    const B: [(&str, f64); 7] = [("1:1", 1.0), ("4:3", 4.0 / 3.0), ("3:4", 0.75), ("3:2", 1.5), ("2:3", 2.0 / 3.0), ("16:9", 16.0 / 9.0), ("9:16", 9.0 / 16.0)];
    let r = (w.max(1) as f64 / h.max(1) as f64).ln();
    B.iter().min_by(|a, b| (a.1.ln() - r).abs().total_cmp(&(b.1.ln() - r).abs())).map_or("1:1", |b| b.0)
}

/// 訓練圖的體檢：張數夠不夠、有沒有偏小的、有沒有幾乎一樣的、長寬比分布。勾掉的（off）不算。
pub fn dataset_report(items: &[Value], kind: &str) -> Value {
    let live: Vec<&Value> = items.iter().filter(|i| on(i)).collect();
    let small = live.iter().filter(|i| i.get("small").and_then(Value::as_bool) == Some(true)).count();
    let hashes: Vec<(String, u64)> = live
        .iter()
        .filter_map(|i| Some((i.get("file")?.as_str()?.to_string(), u64::from_str_radix(i.get("hash")?.as_str()?, 16).ok()?)))
        .collect();
    let dupes = near_dupes(&hashes, 6);
    let mut buckets = Map::new();
    for i in &live {
        let b = bucket(i.get("w").and_then(Value::as_u64).unwrap_or(1), i.get("h").and_then(Value::as_u64).unwrap_or(1));
        let n = buckets.get(b).and_then(Value::as_u64).unwrap_or(0);
        buckets.insert(b.into(), json!(n + 1));
    }
    let (lo, hi) = match kind {
        "character" => (15, 60),
        "concept" => (20, 100),
        _ => (30, 200),
    };
    let (n, k) = (live.len(), kind_label(kind));
    let mut warnings = Vec::new();
    if n == 0 {
        warnings.push("還沒有訓練圖".to_string());
    } else if n < lo {
        warnings.push(format!("只有 {n} 張，太少：煉{k}建議 {lo}～{hi} 張，太少容易只會背這幾張圖"));
    } else if n > hi {
        warnings.push(format!("有 {n} 張，偏多：煉{k}建議 {lo}～{hi} 張，挑品質好、變化多的就夠"));
    }
    if small > 0 {
        warnings.push(format!("有 {small} 張圖偏小（不到 50 萬像素），煉出來容易糊，建議換大一點的或勾掉"));
    }
    if !dupes.is_empty() {
        warnings.push(format!("有 {} 組幾乎一樣的圖，重複的圖會被學得特別重，建議各留一張", dupes.len()));
    }
    json!({
        "count": n,
        "small": small,
        "dupes": dupes.iter().map(|(a, b)| json!([a, b])).collect::<Vec<_>>(),
        "buckets": buckets,
        "suggest": [lo, hi],
        "warnings": warnings,
    })
}

// ================================================================ 描述

pub(super) fn norm(tag: &str) -> String {
    tag.trim().to_lowercase().replace('_', " ").replace('\\', "")
}

/// 觸發詞放最前面、只出現一次
pub fn with_trigger(caption: &str, trigger: &str, tags: bool) -> String {
    let c = caption.trim();
    if c.is_empty() {
        return trigger.to_string();
    }
    if tags {
        let rest: Vec<&str> = c.split(',').map(str::trim).filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case(trigger)).collect();
        return std::iter::once(trigger).chain(rest).collect::<Vec<_>>().join(", ");
    }
    let head = c.split(',').next().unwrap_or("").trim();
    if head.eq_ignore_ascii_case(trigger) {
        c.to_string()
    } else {
        format!("{trigger}, {c}")
    }
}

pub(super) const APPEARANCE: &[&str] = &[
    "ahoge", "twintails", "ponytail", "side ponytail", "braid", "twin braids", "single braid", "hair bun", "double bun", "bangs",
    "blunt bangs", "sidelocks", "hair between eyes", "hair over one eye", "freckles", "mole", "mole under eye", "mole under mouth",
    "fang", "fangs", "heterochromia", "dark-skinned female", "dark-skinned male", "tan", "halo", "antenna hair", "drill hair",
    "hime cut", "bob cut", "facial mark", "scar on face", "eyepatch", "thick eyebrows", "beard", "mustache",
];

pub(super) fn appearance(t: &str) -> bool {
    [" hair", " eyes", " ears", " tail", " skin", " horns", " horn", " pupils", " sclera", " wings"].iter().any(|s| t.ends_with(s)) || APPEARANCE.contains(&t)
}

/// 角色每張都有的固定外觀（出現比例 ≥ min_ratio）：建議從描述拿掉，讓觸發詞把它吃進去
pub fn fixed_traits(captions: &[Vec<String>], min_ratio: f64) -> Vec<(String, f64)> {
    if captions.is_empty() {
        return Vec::new();
    }
    let mut n: HashMap<String, usize> = HashMap::new();
    for c in captions {
        let mut seen: Vec<String> = c.iter().map(|t| norm(t)).filter(|t| appearance(t)).collect();
        seen.sort();
        seen.dedup();
        for t in seen {
            *n.entry(t).or_default() += 1;
        }
    }
    let total = captions.len() as f64;
    let mut out: Vec<(String, f64)> = n.into_iter().map(|(t, k)| (t, k as f64 / total)).filter(|(_, r)| *r >= min_ratio).collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

pub fn drop_tags(caption: &str, drop: &[String]) -> String {
    let d: Vec<String> = drop.iter().map(|t| norm(t)).collect();
    caption.split(',').map(str::trim).filter(|t| !t.is_empty() && !d.contains(&norm(t))).collect::<Vec<_>>().join(", ")
}

pub(super) const QUALITY: &[&str] = &[
    "masterpiece", "best quality", "high quality", "good quality", "normal quality", "low quality", "worst quality", "amazing quality",
    "great quality", "very aesthetic", "aesthetic", "very awa", "newest", "recent", "mid", "early", "old", "official art",
];

/// 畫風／畫師／品質／年份類：煉畫風時不要寫進描述（寫了，這些詞就會把畫風分走）
pub fn style_noise(tag: &str) -> bool {
    let t = norm(tag);
    QUALITY.contains(&t.as_str())
        || crate::tagclean::NOISE.contains(&t.as_str())
        || crate::tagclean::REAL.contains(&t.as_str())
        || t.starts_with("score ")
        || t.starts_with("year ")
        || t.starts_with('@')
        || t.starts_with("artist:")
        || t.ends_with("(medium)")
        || t.ends_with("(style)")
}

/// 訓練中途出樣張用的 4 句：觸發詞＋資料集裡多半沒有的題材，用來看是不是只會背圖
pub fn sample_prompts(fam: &Fam, kind: &str, trigger: &str) -> Vec<String> {
    let rest: [&str; 4] = match (fam.caption, kind) {
        (Caption::Tags, "character") => [
            "solo, upper body, smile, looking at viewer, white background",
            "solo, full body, standing, school uniform, classroom",
            "solo, swimsuit, beach, from side, blue sky",
            "solo, sitting, cafe, holding cup, night",
        ],
        (Caption::Tags, "concept") => [
            "1girl, solo, standing, white background",
            "1boy, solo, street, day, full body",
            "1girl, sitting, indoors, from above",
            "2girls, outdoors, night, city lights",
        ],
        (Caption::Tags, _) => [
            "1girl, astronaut, floating, holding cup, space, full body",
            "1boy, old man, wizard, riding bicycle, street, full body",
            "no humans, cat, chef hat, kitchen, pizza",
            "scenery, night, rain, street lamp, city",
        ],
        (Caption::Sentence, "character") => [
            "portrait, smiling at the camera, plain white background",
            "standing in a classroom wearing a school uniform, full body",
            "walking on a beach in summer clothes, seen from the side",
            "sitting in a cafe at night holding a cup of coffee",
        ],
        (Caption::Sentence, "concept") => [
            "a young woman standing against a plain white background",
            "a man walking down a sunny street, full body",
            "a woman sitting indoors, seen from above",
            "two friends outdoors at night with city lights behind them",
        ],
        (Caption::Sentence, _) => [
            "a woman astronaut floating with a cup of tea, full body, white background",
            "a grumpy old wizard riding a bicycle, full body, white background",
            "a cat chef tossing pizza dough in a busy kitchen",
            "a couple dancing in the rain under a street lamp",
        ],
    };
    rest.iter().map(|r| format!("{trigger}, {r}")).collect()
}
