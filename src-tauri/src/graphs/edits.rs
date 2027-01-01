//! 換家族改圖、四視圖、差分、擴圖、修臉、去背與 SnapRef 規則。

use super::*;
use super::builder::{Lllite, model_chain};

// ---------------------------------------------------------------- 換家族改圖（兩段：Qwen 2.1 改 → Anima 精修 → 差異遮罩貼回）
// 「一鍵脫衣」用這套引擎，改圖指令和精修 tag 是外部內容補丁（feature_strip），這裡只有中性的 graph 機制。
pub const STRIP_QWEN: &str = "qwen_image_2.1_turbo_int8_convrot.safetensors";
pub const STRIP_REFINE: &str = "anima-turbo-v1.1.safetensors";
/// 輸出最多幾像素（原圖比這小就照原尺寸）
pub(super) const STRIP_MAX_OUT: i64 = 2048 * 2048;

/// 一鍵脫衣、四視圖編輯的 Qwen 那段：生成頁選的是 Qwen 就照它（模型、步數、CFG、LoRA），缺失的取樣欄位補齊安全預設；不然用官方 Turbo、不掛 LoRA
pub(super) fn edit_qwen_params(p: &Value, fam: &str) -> Value {
    let mut qp = if fam == "qwen21" {
        p.clone()
    } else {
        json!({"model": STRIP_QWEN, "cfg": 1, "sampler": "euler", "scheduler": "simple", "steps": 8, "loras": []})
    };
    if let Some(m) = qp.as_object_mut() {
        if m.get("cfg").and_then(Value::as_f64).is_none() { m.insert("cfg".into(), json!(1.0)); }
        if m.get("steps").and_then(Value::as_i64).is_none() { m.insert("steps".into(), json!(8)); }
        if m.get("sampler").and_then(Value::as_str).is_none_or(str::is_empty) { m.insert("sampler".into(), json!("euler")); }
        if m.get("scheduler").and_then(Value::as_str).is_none_or(str::is_empty) { m.insert("scheduler".into(), json!("simple")); }
    }
    qp["pose_control"] = Value::Null;
    qp
}

// ---------------------------------------------------------------- 四視圖編輯
// 來源：使用者給的 ComfyUI 工作流「Qwen21_四视图编辑_文字与服装参考_统一版」的保持要求（原文簡體，照抄）。
// 2026-10-18 實測（E:\AI\anima_ui\data\lora_train\jgdx_v2\showcase\agentimg\fourview_*.py）：官方 Turbo、參考圖約 1280×1280，
// 點名衣物改色（「红色西装外套」）、圖2 換衣、全裸都成功，五個視角同步改；只寫「上衣」兩個種子都沒改到。
pub(super) const SHEET_KEEP: &str = "【保持要求】\n以图1为待编辑原图，仅执行上面的修改要求。保持图1的人物身份、脸部、发型、身体比例、肩宽、腰胯比例、四肢长度、体型、站姿、表情、视角和四视图排版一致。\n四个视图呈现同一角色、同一套服装，服装的颜色、材质、剪裁与装饰在各视角对应，侧面和背面结构合理延续正面。局部特写与全身视图同步修改。\n未要求修改的内容保持原样，尽量延续图1的画风、光照与背景。不改变画面中的视图数量，不添加额外人物。";
pub(super) const SHEET_REF: &str = "【有图2时】\n图2仅提供本次指定的服装或材质参考；人物身份、身材、姿势与构图仍以图1为准。若图2包含模特，不采用该模特的脸、发型、身材或姿势。衣服适配图1原有身体比例，宽松衣物可自然改变服装外轮廓。";

/// 一鍵脫衣、四視圖編輯、差分是否改用 MiniMax H3 Image（engine == "mmimage"，或 "auto" 且生成頁選的是 mmimage）
pub(super) fn edit_uses_mmimage(p: &Value, sub_key: &str, fam: &str) -> bool {
    let eng = p.get(sub_key).and_then(|v| v.get("engine")).and_then(Value::as_str).unwrap_or("auto");
    eng == crate::families::MMIMG || (eng == "auto" && fam == crate::families::MMIMG)
}

/// 一鍵脫衣、四視圖編輯、差分的 MiniMax H3 Image 那段：生成頁選的是 mmimage 就照它並補齊缺失取樣欄位，不然用解析到的 mm_edit_model，強制關 mm_pe
pub(super) fn edit_mmimage_params(p: &Value, fam: &str) -> Value {
    let mut mp = if fam == crate::families::MMIMG {
        p.clone()
    } else {
        let model = s(p.get("mm_edit_model"), MMIMG_DEFAULT_MODEL);
        json!({"model": model, "cfg": 1, "sampler": "euler", "scheduler": "simple", "steps": 6, "loras": []})
    };
    if let Some(m) = mp.as_object_mut() {
        if m.get("cfg").and_then(Value::as_f64).is_none() { m.insert("cfg".into(), json!(1.0)); }
        if m.get("steps").and_then(Value::as_i64).is_none() { m.insert("steps".into(), json!(6)); }
        if m.get("sampler").and_then(Value::as_str).is_none_or(str::is_empty) { m.insert("sampler".into(), json!("euler")); }
        if m.get("scheduler").and_then(Value::as_str).is_none_or(str::is_empty) { m.insert("scheduler".into(), json!("simple")); }
    }
    mp["mm_pe"] = json!("");
    mp["pose_control"] = Value::Null;
    mp
}

/// 四視圖編輯給 Qwen 的完整指令：本次修改要求＋保持要求（＋有圖2時的說明）
pub fn sheet_prompt(req: &str, has_ref: bool) -> String {
    sheet_prompt_for(req, has_ref, "qwen21")
}

/// 四視圖編輯完整指令（依家族決定圖1／圖2或 `<Picture 1>`／`<Picture 2>`）
pub fn sheet_prompt_for(req: &str, has_ref: bool, family: &str) -> String {
    let mut s = format!("【本次修改要求】\n{}\n\n{SHEET_KEEP}", req.trim());
    if has_ref {
        s.push_str("\n\n");
        s.push_str(SHEET_REF);
    }
    if family == crate::families::MMIMG {
        adapt_mmimage_refs(&s)
    } else {
        s
    }
}

// ---------------------------------------------------------------- 差分、擴圖、修臉、去背
/// 差分（表情、動作）：一張角色圖、一個修改要求，Qwen 2.1 改圖重繪 1.0；保持要求照四視圖那份的寫法（簡體）
pub(super) const DIFF_KEEP: &str = "【保持要求】\n以图1为待编辑原图，仅执行上面的修改要求。保持图1的人物身份、脸部特征、发型、发色、瞳色、服装、体型、画风、光照、镜头和背景一致；未要求修改的部分保持原样。不添加额外人物，不改变画面比例。";

/// 差分給 Qwen 的完整指令
pub fn diff_prompt(req: &str) -> String {
    diff_prompt_for(req, "qwen21")
}

/// 差分完整指令（依家族決定圖1或 `<Picture 1>`）
pub fn diff_prompt_for(req: &str, family: &str) -> String {
    let s = format!("【本次修改要求】\n{}\n\n{DIFF_KEEP}", req.trim());
    if family == crate::families::MMIMG {
        adapt_mmimage_refs(&s)
    } else {
        s
    }
}

/// 擴圖時給 Qwen 2.1 的前綴（只進節點圖，不進圖庫記的提示詞）
pub(super) const OUTPAINT_HINT: &str = "Extend the scene naturally into the empty gray borders so the whole frame is one seamless picture, with no gray areas or frames left.";
/// 擴圖時給 MiniMax H3 Image 的前綴（餵未補灰邊的原圖當 `<Picture 1>`，2026-11-28 探針 p2a 實測優於餵灰邊圖）
pub(super) const MMIMG_OUTPAINT_HINT: &str = "Extend <Picture 1> seamlessly outward into the surrounding canvas so the entire frame forms one continuous, natural scene matching its lighting and style.";

/// 修臉／修手用的偵測模型（ComfyUI 0.38 原生 SAM3_Detect；Comfy-Org/sam3.1，放 models\checkpoints）
pub const SAM3_CKPT: &str = "sam3.1_multiplex_fp16.safetensors";
/// SAM3 找每顆頭的詞：後面的「:8」＝最多 8 個（ComfyUI 的 SAM3 詞不加 :N 只回分數最高的 1 個，2026-11-17 查 sam3_clip._parse_prompts）
pub const HEAD_PROMPT: &str = "head:8";
/// SAM3 每個詞最多找幾個（修臉修手、動作控制找人、漫畫找頭）
pub const DETECT_MAX: u32 = 8;
/// 去背模型（ComfyUI 0.38 原生 RemoveBackground；Comfy-Org/BiRefNet，放 models\background_removal）
pub const BG_MODEL: &str = "birefnet.safetensors";

/// SAM3 偵測：每個詞（face、hand…）各找一次，每個物件一張黑白遮罩（原圖尺寸、分數高的在前），
/// 存成 temp 的圖（PreviewImage，不進 output、不會被收進圖庫）
pub fn detect_graph(image: &str, words: &[&str], threshold: f64) -> Map<String, Value> {
    let mut g = Graph::new("anima");
    let ck = g.add("CheckpointLoaderSimple", json!({"ckpt_name": SAM3_CKPT}));
    let li = g.add("LoadImage", json!({"image": image}));
    for w in words {
        // 沒寫「:N」的詞 SAM3 只回分數最高的 1 個（ComfyUI sam3_clip._parse_prompts），一律補上限
        let w = if w.contains(':') { w.to_string() } else { format!("{w}:{DETECT_MAX}") };
        let cond = g.add("CLIPTextEncode", json!({"text": w, "clip": Graph::slot(&ck, 1)}));
        let det = g.add(
            "SAM3_Detect",
            json!({"model": ck, "image": li, "conditioning": cond, "threshold": threshold.clamp(0.05, 0.95), "refine_iterations": 2, "individual_masks": true}),
        );
        let mi = g.add("MaskToImage", json!({"mask": det}));
        g.add("PreviewImage", json!({"images": mi}));
    }
    g.nodes
}

/// 一張黑白遮罩圖的白色外框（亮度 > 127）；用在 SAM3 讀回來的遮罩
pub fn bbox_of(img: &image::GrayImage) -> Option<(u32, u32, u32, u32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p.0[0] > 127 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    (x0 < x1).then_some((x0, y0, x1, y1))
}

/// Qwen 2.1 Fun ControlNet（姿勢參考圖用）與參考圖在 ComfyUI input 底下的資料夾（MOSS 也用同一個資料夾的深度圖）
pub const POSE_CONTROLNET: &str = "qwen_image_2.1_fun_controlnet_union_int8_convrot.safetensors";
pub const POSE_INPUT: &str = "anima_pose";

/// uploaded＝這次上傳到 input 根目錄的控制圖；其餘是內建體位圖（anima_pose 底下）
pub(super) fn pose_image(pc: &Value, file: &str) -> String {
    if truthy(pc.get("uploaded")) { file.to_string() } else { format!("{POSE_INPUT}/{file}") }
}
/// MOSS 色彩／深度控制的轉接器（darask0/MOSS-Image-color-depth-control，Apache-2.0）：一般 LoRA 載入器掛在模型上，
/// 圖由 ComfyUI 0.43 內建的 MOSSImageControl 送進條件。精靈清單放在 loras\moss\
pub const MOSS_CONTROL_LORA: &str = "moss\\moss-color-depth-control.safetensors";

/// MOSS 色彩／深度控制要掛的轉接器（moss_control 開著，或姿勢參考圖帶了 adapter）：沒有＝None
pub(super) fn moss_control_adapter(p: &Value) -> Option<String> {
    let mc = p.get("moss_control").filter(|c| truthy(Some(c)) && truthy(c.get("enabled")) && truthy(c.get("image")));
    let pose = p.get("pose_control").and_then(|pc| pc.get("adapter")).and_then(Value::as_str).filter(|a| !a.is_empty());
    match (mc, pose) {
        (Some(c), _) => Some(c.get("adapter").and_then(Value::as_str).filter(|a| !a.is_empty()).unwrap_or(MOSS_CONTROL_LORA).to_string()),
        (None, Some(a)) => Some(a.to_string()),
        _ => None,
    }
}

/// MOSS 色彩／深度控制：參考圖 → 深度圖（DA3，近＝白，跟 Anima 深度控制同一套）＋色塊圖（模糊後減成幾種顏色：顏色只當區塊編號）→
/// MOSSImageControl 包住正負條件。官方建議：真實照片的圖 end 1.0；3D 人偶這類合成圖 0.5（前一半步數定構圖，後面讓模型畫表面）
pub(super) fn moss_control(g: &mut Graph, p: &Value, pos: Ref, neg: Ref, w: i64, h: i64) -> (Ref, Ref) {
    let empty = json!({});
    let pose_depth = p.get("pose_control").filter(|pc| pc.get("adapter").and_then(Value::as_str).is_some_and(|a| !a.is_empty()))
        .and_then(|pc| pc.get("depth")).and_then(Value::as_str).filter(|x| !x.is_empty());
    let mc = p.get("moss_control").filter(|c| truthy(Some(c)) && truthy(c.get("enabled")) && truthy(c.get("image")));
    let (mut kw, depth_img, color_img) = match (mc, pose_depth) {
        (Some(c), _) => {
            let want = |k: &str| c.get(k).map(|v| truthy(Some(v))).unwrap_or(true);
            let pre = if truthy(c.get("precomputed_depth")) { "none" } else { "depth" };
            let depth = want("depth").then(|| control_image(g, &json!({"image": c["image"], "preprocess": pre}), w, h));
            let color = want("color").then(|| {
                let li = g.add("LoadImage", json!({"image": c["image"]}));
                let src = g.scale(&li, w, h, "center", "lanczos");
                let bl = g.add("ImageBlur", json!({"image": src, "blur_radius": 15, "sigma": 6.0}));
                g.add("ImageQuantize", json!({"image": bl, "colors": i(c.get("colors"), 8).clamp(2, 32), "dither": "none"}))
            });
            (json!({"strength": f(c.get("strength"), 1.0), "start_percent": f(c.get("start"), 0.0), "end_percent": f(c.get("end"), 1.0)}), depth, color)
        }
        (None, Some(file)) => {
            let pc = p.get("pose_control").unwrap_or(&empty);
            let li = g.add("LoadImage", json!({"image": pose_image(pc, file)}));
            let depth = Some(g.scale(&li, w, h, "center", "lanczos"));
            (json!({"strength": f(pc.get("strength"), 1.0), "start_percent": 0.0, "end_percent": f(pc.get("end"), 0.5)}), depth, None)
        }
        (None, None) => return (pos, neg),
    };
    let vae = g.vae();
    kw["positive"] = pos;
    kw["negative"] = neg;
    kw["vae"] = vae;
    if let Some(d) = depth_img {
        kw["depth_map"] = d;
    }
    if let Some(c) = color_img {
        kw["color_map"] = c;
    }
    let ctl = g.add("MOSSImageControl", kw);
    (Graph::slot(&ctl, 0), Graph::slot(&ctl, 1))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sample(
    g: &mut Graph,
    model: &Ref,
    pos: &Ref,
    neg: &Ref,
    latent: &Ref,
    p: &Value,
    seed: i64,
    denoise: f64,
    steps: Option<&Value>,
    size: (i64, i64),
) -> Ref {
    let model_name = s(p.get("model"), "").to_lowercase();
    let official = g.family == "qwen21" && is_official_qwen21_turbo(p);
    if official || (g.family == "qwen21" && model_name.contains("turbo")) {
        // 蒸餾模型對排程很敏感：官方 Turbo 用官方的 8 步，Noct Q Turbo（Viggle）用作者的 ManualSigmas
        let guider = g.add(
            "CFGGuider",
            json!({"model": model, "positive": pos, "negative": neg, "cfg": f(p.get("cfg"), 1.0)}),
        );
        let noise = g.add("RandomNoise", json!({"noise_seed": seed}));
        let sampler = g.add(
            "KSamplerSelect",
            json!({"sampler_name": raw(p, "sampler", json!("euler"))}),
        );
        let sigmas = g.add(
            "ManualSigmas",
            json!({"sigmas": if official { official_turbo_sigmas(denoise) } else { turbo_sigmas(size.0, size.1, denoise) }}),
        );
        return g.add("SamplerCustomAdvanced", json!({"noise": noise, "guider": guider, "sampler": sampler, "sigmas": sigmas, "latent_image": latent}));
    }
    let st = if truthy(steps) {
        i(steps, 0)
    } else {
        i(p.get("steps"), 8)
    };
    g.add("KSampler", json!({
        "model": model, "positive": pos, "negative": neg, "latent_image": latent, "seed": seed, "steps": st,
        "cfg": f(p.get("cfg"), 1.0), "sampler_name": raw(p, "sampler", json!("euler")),
        "scheduler": raw(p, "scheduler", json!("simple")), "denoise": denoise,
    }))
}

pub(super) fn control_image(g: &mut Graph, c: &Value, w: i64, h: i64) -> Ref {
    let mut img = g.add("LoadImage", json!({"image": c.get("image")}));
    match s(c.get("preprocess"), "none") {
        "canny" => {
            img = g.add("Canny", json!({"image": img, "low_threshold": f(c.get("low"), 0.17), "high_threshold": f(c.get("high"), 0.45)}));
        }
        "depth" => {
            let dm = g.add(
                "LoadDA3Model",
                json!({"model_name": DEPTH_MODEL, "weight_dtype": "default"}),
            );
            let geo = g.add("DA3Inference", json!({"da3_model": dm, "image": img, "resolution": 504, "resize_method": "upper_bound_resize", "mode": "mono"}));
            img = g.add("DA3Render", json!({"da3_geometry": geo, "output": "depth", "output.normalization": "v2_style", "output.apply_sky_clip": false}));
        }
        "pose" => {
            // 照 ComfyUI 官方藍圖「Image to Pose Map (SDPose Multi-Person)」：先框人、每個框各抽一次骨架，再畫成 DWPose 那種彩色骨架圖。
            // 藍圖的框人用 RT-DETR，這裡改用修臉已經在用的 SAM3（少下載一個模型）；一個人都沒框到時 SDPose 自己改抽整張圖。
            // 不畫腳尖：Anima 的 pose LLLite 是拿 easy_dwpose 的圖訓練的，只有身體、手、臉。
            let sam = g.add("CheckpointLoaderSimple", json!({"ckpt_name": SAM3_CKPT}));
            let who = g.add("CLIPTextEncode", json!({"text": "person", "clip": Graph::slot(&sam, 1)}));
            let det = g.add("SAM3_Detect", json!({"model": sam, "image": img, "conditioning": who, "threshold": 0.4, "refine_iterations": 0, "individual_masks": true}));
            let sp = g.add("CheckpointLoaderSimple", json!({"ckpt_name": SDPOSE_CKPT}));
            let kp = g.add("SDPoseKeypointExtractor", json!({"model": sp, "vae": Graph::slot(&sp, 2), "image": img, "batch_size": 1, "bboxes": Graph::slot(&det, 1)}));
            img = g.add("SDPoseDrawKeypoints", json!({"keypoints": kp, "draw_body": true, "draw_hands": true, "draw_face": true, "draw_feet": false,
                                                       "stick_width": 4, "face_point_size": 2, "score_threshold": 0.5, "draw_head": true}));
        }
        _ => {}
    }
    if truthy(c.get("invert")) {
        img = g.add("ImageInvert", json!({"image": img}));
    }
    g.scale(&img, w, h, "center", "lanczos")
}

pub(super) fn control_list(g: &mut Graph, p: &Value, w: i64, h: i64) -> Vec<Lllite> {
    if g.family != "anima" {
        return vec![];
    }
    // 構圖控制：一張（物件）或疊好幾張（陣列，例如深度＋骨架），依序接在模型上
    let items = match p.get("control") {
        Some(Value::Array(a)) => a.clone(),
        Some(c) => vec![c.clone()],
        None => vec![],
    };
    let mut out = vec![];
    for c in items.iter().filter(|c| truthy(Some(c)) && truthy(c.get("enabled")) && truthy(c.get("image"))) {
        let img = control_image(g, c, w, h);
        out.push((
            lllite(s(c.get("type"), "any")),
            img,
            None,
            f(c.get("strength"), 1.0),
            f(c.get("start"), 0.0),
            f(c.get("end"), 1.0),
        ));
    }
    // 體位庫的姿勢參考圖（3D 人偶的深度圖＋骨架）：深度 LLLite 鎖住兩個人的輪廓和前後，姿勢 LLLite 分出哪隻是左手右腳。
    // 2026-10-28 實測：只掛骨架太弱（作者也說 pose 那顆比較弱），深度圖才拉得動雙人體位；Anima 熟的體位（背後式）不掛反而最好
    if let Some(pc) = p.get("pose_control").filter(|v| v.is_object()) {
        for (k, st, end) in [("depth", f(pc.get("depth_strength"), 0.8), f(pc.get("depth_end"), 0.6)),
                             ("pose", f(pc.get("pose_strength"), 1.0), f(pc.get("pose_end"), 1.0))] {
            let Some(file) = pc.get(k).and_then(Value::as_str).filter(|x| !x.is_empty()) else {
                continue;
            };
            let li = g.add("LoadImage", json!({"image": pose_image(pc, file)}));
            let img = g.scale(&li, w, h, "center", "lanczos");
            out.push((lllite(k), img, None, st, 0.0, end));
        }
    }
    out
}

/// 生成後直接走 Steppe 潛空間一步放大（免 VAEDecode→VAEEncode，圖庫只存最終 2x/4x 大圖）。
/// 僅支援與 Steppe 權重同款 VAE 的家族：Anima／Qwen 2.1／Krea 2（Wan 2.1 VAE）與 MOSS（FLUX.2 VAE）。
pub(super) fn steppe_latent(g: &mut Graph, lat: Ref, p: &Value, seed: i64, w: i64, h: i64) -> (Ref, i64, i64, bool) {
    let empty = json!({});
    let st = p.get("steppe").filter(|v| truthy(Some(v))).unwrap_or(&empty);
    if !truthy(st.get("enabled"))
        || !matches!(g.family.as_str(), "anima" | "qwen21" | "krea2" | "moss")
    {
        return (lat, w, h, false);
    }
    let steppe_model = if g.family == "moss" {
        "steppe_flux_2_200M_1step.safetensors"
    } else {
        "steppe_wan_2_1_200M_1step.safetensors"
    };
    let sc = f(st.get("scale"), 2.0);
    let passes: i64 = if sc >= 3.5 { 2 } else { 1 };
    let mult = if passes == 2 { 4 } else { 2 };
    let hff = f(st.get("hff"), 0.9).clamp(-1.0, 1.0);
    let loader = g.add(
        "SteppeLoadUpscaler",
        json!({"model_name": steppe_model, "dtype": "auto", "compile": false}),
    );
    let mut cur = lat;
    for pass in 0..passes {
        cur = g.add(
            "SteppeUpscaleLatent",
            json!({
                "upscaler": loader,
                "latent": cur,
                "spatial": true,
                "temporal": false,
                "hff": hff,
                "guidance": 1.0,
                "steps": 0,
                "seed": seed.wrapping_add(pass),
            }),
        );
    }
    (cur, w * mult, h * mult, true)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn hires(
    g: &mut Graph,
    image: Ref,
    p: &Value,
    model: &Ref,
    pos: &Ref,
    neg: &Ref,
    seed: i64,
    w: i64,
    h: i64,
    lay: Option<&Layout>,
    negative: &str,
) -> (Ref, i64, i64) {
    let empty = json!({});
    let hf = p.get("hires").filter(|v| truthy(Some(v))).unwrap_or(&empty);
    if !truthy(hf.get("enabled")) {
        return (image, w, h);
    }
    let st = if g.family == "qwen21" { 32 } else { 16 };
    let sc = f(hf.get("scale"), 1.5);
    let (ww, hh) = (snap(w as f64 * sc, st, 256), snap(h as f64 * sc, st, 256));
    // 版面框的座標是像素：放大後要照新尺寸重算一次。
    // 重算出來的是全新的正面條件：開著 MOSS 色彩／深度控制時要照新尺寸重新包一次，
    // 不然第二段變成「正面沒控制、負面還帶著第一段的控制」（2026-11-13 審查）
    let (pos, neg) = &match lay {
        Some(l) => {
            let t = g.text(&l.prompt(ww, hh));
            if moss_control_adapter(p).is_some() {
                let n = g.neg_text(&t, negative, f(p.get("cfg"), 0.0));
                moss_control(g, p, t, n, ww, hh)
            } else {
                (t, neg.clone())
            }
        }
        None => (pos.clone(), neg.clone()),
    };
    let up = g.add(
        "UpscaleModelLoader",
        json!({"model_name": raw(hf, "upscaler", json!("4x-AnimeSharp.safetensors"))}),
    );
    let img = g.add(
        "ImageUpscaleWithModel",
        json!({"upscale_model": up, "image": image}),
    );
    let img = g.scale(&img, ww, hh, "disabled", "lanczos");
    let lat = g.encode(&img, ww, hh);
    let mut pass = p.clone();
    if let Some(cfg) = hf["cfg"].as_f64() {
        pass["cfg"] = json!(cfg.clamp(1.0, 15.0));
    }
    let smp = sample(
        g,
        model,
        pos,
        neg,
        &lat,
        &pass,
        seed + 1,
        f(hf.get("denoise"), 0.4),
        hf.get("steps"),
        (ww, hh),
    );
    (g.decode(&smp, ww, hh), ww, hh)
}

pub(crate) fn image_size(path: &Path) -> R<(i64, i64)> {
    image::image_dimensions(path)
        .map(|(w, h)| (w as i64, h as i64))
        .map_err(|_| {
            GraphError(format!(
                "找不到輸入圖片：{}",
                path.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            ))
        })
}

/// 遮罩的白色區域外框 (x0, y0, x1, y1)，跟 PIL getbbox 一樣右下角不含；沒塗東西回傳 None
pub(super) fn mask_bbox(path: &Path) -> R<Option<(i64, i64, i64, i64)>> {
    let img = image::open(path).map_err(|_| GraphError("讀不到遮罩圖".into()))?;
    let rgb = img.to_rgb8();
    let (mut x0, mut y0, mut x1, mut y1) = (i64::MAX, i64::MAX, -1i64, -1i64);
    for (x, y, px) in rgb.enumerate_pixels() {
        // PIL convert("L")：L = (R*19595 + G*38470 + B*7471 + 0x8000) >> 16
        let l = (px[0] as u32 * 19595 + px[1] as u32 * 38470 + px[2] as u32 * 7471 + 0x8000) >> 16;
        if l > 127 {
            let (x, y) = (x as i64, y as i64);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    Ok(if x1 < 0 {
        None
    } else {
        Some((x0, y0, x1 + 1, y1 + 1))
    })
}

/// MiniMax H3 Image 取樣：denoise == 1.0 走標準 6 步 KSampler；denoise < 1.0 改走 KSamplerAdvanced 精準切在 6 步 PDD 網格上
#[allow(clippy::too_many_arguments)]
pub(super) fn mmimage_sample(g: &mut Graph, model: &Ref, positive: &Ref, negative: &Ref, latent: &Ref, p: &Value, seed: i64, denoise: f64) -> Ref {
    let steps = i(p.get("steps"), 6).max(1);
    let cfg = f(p.get("cfg"), 1.0);
    let sampler = s(p.get("sampler"), "euler");
    let scheduler = s(p.get("scheduler"), "simple");
    if denoise >= 0.999 {
        g.add("KSampler", json!({
            "model": model, "positive": positive, "negative": negative,
            "latent_image": latent, "seed": seed, "steps": steps, "cfg": cfg,
            "sampler_name": sampler, "scheduler": scheduler, "denoise": 1.0,
        }))
    } else {
        let start_at = (((1.0 - denoise.clamp(0.05, 1.0)) * steps as f64).round() as i64).clamp(0, steps - 1);
        g.add("KSamplerAdvanced", json!({
            "add_noise": "enable", "noise_seed": seed, "steps": steps, "cfg": cfg,
            "sampler_name": sampler, "scheduler": scheduler,
            "start_at_step": start_at, "end_at_step": steps,
            "return_with_leftover_noise": "disable",
            "model": model, "positive": positive, "negative": negative, "latent_image": latent,
        }))
    }
}

/// MiniMax H3 Image 解碼：照 vae_tiled 決定用 VAEDecodeTiled 或 VAEDecode
pub(super) fn mmimage_decode(g: &mut Graph, samples: &Ref, p: &Value) -> Ref {
    let vae = g.vae();
    let tile = i(p.get("vae_tiled"), 0);
    if tile > 0 {
        g.add("VAEDecodeTiled", json!({"samples": samples, "vae": vae, "tile_size": tile, "overlap": 64, "temporal_size": 64, "temporal_overlap": 8}))
    } else {
        g.add("VAEDecode", json!({"samples": samples, "vae": vae}))
    }
}

/// MiniMax H3 Image 共用條件編碼：回傳 (positive, negative, empty_latent)
#[allow(clippy::too_many_arguments)]
pub(super) fn mmimage_cond(g: &mut Graph, p: &Value, prompt: &str, images: &[Ref], width: Value, height: Value, allow_pe: bool) -> (Ref, Ref, Ref) {
    let clip = g.clip();
    let vae = g.vae();
    let mut cond = json!({"clip": clip, "vae": vae, "width": width, "height": height, "prompt": prompt});
    for (index, img) in images.iter().enumerate() {
        cond[format!("images.image_{}", index + 1)] = img.clone();
    }
    let edit = !images.is_empty();
    if allow_pe {
        if let Some(pe) = p["mm_pe"].as_str().filter(|s| !s.is_empty()) {
            let (system, instruction) = if edit {
                (include_str!("../../../resources/share/mmimage_pe_edit.txt"), include_str!("../../../resources/share/mmimage_instruction_edit.txt"))
            } else {
                (include_str!("../../../resources/share/mmimage_pe_t2i.txt"), include_str!("../../../resources/share/mmimage_instruction_t2i.txt"))
            };
            let pe_clip = g.add("CLIPLoader", json!({"clip_name": pe, "type": "minimax", "device": "default"}));
            let mut inputs = json!({"clip": pe_clip, "system_prompt": system, "prompt": instruction.replace("{input text}", prompt),
                "max_length": if edit { 8196 } else { 8192 }, "sampling_mode": "on", "sampling_mode.temperature": 1.0,
                "sampling_mode.top_k": 20, "sampling_mode.top_p": 0.95, "sampling_mode.min_p": 0.0,
                "sampling_mode.repetition_penalty": 1.0, "sampling_mode.presence_penalty": 0.0, "sampling_mode.seed": 0,
                "thinking": true, "use_default_template": true, "mtp": "auto"});
            for (index, img) in images.iter().enumerate() {
                inputs[format!("images.image{}", index + 1)] = img.clone();
            }
            let generated = g.add("TextGenerateV2", inputs);
            cond["prompt"] = g.add("JsonExtractString", json!({"json_string": generated, "key": "expanded_caption"}));
        }
    }
    let positive = g.add("MiniMaxH3ImageConditioning", cond);
    let negative = g.add("ConditioningZeroOut", json!({"conditioning": positive}));
    let latent = Graph::slot(&positive, 1);
    (positive, negative, latent)
}

/// ComfyUI v0.46.2 的 image_minimax_h3_image_t2i／edit 共用同一組條件與取樣節點（涵蓋 txt2img、img2img、multiref）。
pub(super) fn mmimage_graph(g: &mut Graph, p: &Value, input_dir: &Path, mode: &str, prompt: &str, seed: i64) -> R<(Ref, i64, i64)> {
    let model = model_chain(g, p, vec![]);
    let inp = |name: &Value| input_dir.join(name.as_str().unwrap_or(""));
    match mode {
        "txt2img" => {
            let (w, h) = (snap(f(p.get("width"), 2048.0), 32, 32), snap(f(p.get("height"), 2048.0), 32, 32));
            let (pos, neg, lat) = mmimage_cond(g, p, prompt, &[], json!(w), json!(h), true);
            let samples = mmimage_sample(g, &model, &pos, &neg, &lat, p, seed, 1.0);
            let image = mmimage_decode(g, &samples, p);
            Ok((image, w, h))
        }
        "img2img" => {
            let init = p.get("init_image").cloned().unwrap_or(Value::Null);
            let (ow, oh) = image_size(&inp(&init))?;
            let max_px = or_f(p, "mm_max_pixels", or_f(p, "pixels", 1280.0 * 1280.0));
            let (w, h) = if s(p.get("size_mode"), "auto") == "auto" {
                fit_pixels(ow, oh, max_px, 32)
            } else {
                (snap(f(p.get("width"), 2048.0), 32, 256), snap(f(p.get("height"), 2048.0), 32, 256))
            };
            let li = g.add("LoadImage", json!({"image": init}));
            let src = g.scale(&li, w, h, "center", "lanczos");
            let denoise = f(p.get("denoise"), 1.0).clamp(0.05, 1.0);
            let mp = adapt_mmimage_refs(prompt);
            let (pos, neg, empty_lat) = mmimage_cond(g, p, &mp, std::slice::from_ref(&src), json!(w), json!(h), true);
            let lat = if denoise >= 0.999 { empty_lat } else { g.encode(&src, w, h) };
            let samples = mmimage_sample(g, &model, &pos, &neg, &lat, p, seed, denoise);
            let image = mmimage_decode(g, &samples, p);
            Ok((image, w, h))
        }
        "multiref" => {
            let refs = p["refs"].as_array().map(Vec::as_slice).unwrap_or_default();
            if refs.is_empty() || refs.len() > MMIMG_MAX_REFS {
                return err(format!("MiniMax H3 Image 多圖參考需要 1～{MMIMG_MAX_REFS} 張圖，目前有 {} 張", refs.len()));
            }
            let max_px = p.get("mm_max_pixels").and_then(Value::as_f64).filter(|v| *v > 0.0);
            let auto = s(p.get("size_mode"), "auto") == "auto";
            let (mut w, mut h) = (snap(f(p.get("width"), 2048.0), 32, 32), snap(f(p.get("height"), 2048.0), 32, 32));
            let (mut cond_w, mut cond_h) = (json!(w), json!(h));
            let mut images = vec![];
            for (index, r) in refs.iter().enumerate() {
                let Some(name) = r["image"].as_str().filter(|s| !s.is_empty()) else {
                    return err(format!("第 {} 張參考圖沒有檔名", index + 1));
                };
                let mut img = g.add("LoadImage", json!({"image": name}));
                if index == 0 {
                    if let Some(cap_px) = max_px {
                        let (rw, rh) = image_size(&inp(&r["image"]))
                            .or_else(|_| {
                                let (rw, rh) = (i(r.get("width"), 0), i(r.get("height"), 0));
                                if rw > 0 && rh > 0 { Ok((rw, rh)) } else { err("無法得知參考圖尺寸") }
                            })?;
                        if auto {
                            let (tw, th) = fit_pixels(rw, rh, cap_px, 32);
                            (w, h) = (tw, th);
                            (cond_w, cond_h) = (json!(w), json!(h));
                        }
                        img = g.scale(&img, w, h, "center", "lanczos");
                    } else {
                        // 手動多圖參考：沿用官方 4MP 對齊 32 節點鏈（並從硬碟 fallback 讀真實尺寸，避免 DB 記 0×0）
                        // 只信任這次提交的實檔。非方圖仍守原先的兩次取樣及裁切規則。
                        let exact = g.fixed_input && !name.contains(['/', '\\', ':'])
                            && image_size(&inp(&r["image"])).ok() == Some((2048, 2048));
                        if !exact {
                            img = g.add("ResizeImageMaskNode", json!({"input": img, "resize_type": "scale total pixels", "resize_type.megapixels": 4, "scale_method": "area"}));
                            img = g.add("ResizeImageMaskNode", json!({"input": img, "resize_type": "scale to multiple", "resize_type.multiple": 32, "scale_method": "area"}));
                        }
                        if auto {
                            let size = g.add("GetImageSize", json!({"image": img}));
                            cond_w = size.clone();
                            cond_h = Graph::slot(&size, 1);
                            let (rw, rh) = (f(r.get("width"), 0.0), f(r.get("height"), 0.0));
                            let (rw, rh) = if rw > 0.0 && rh > 0.0 {
                                (rw, rh)
                            } else if let Ok((iw, ih)) = image_size(&inp(&r["image"])) {
                                (iw as f64, ih as f64)
                            } else {
                                (0.0, 0.0)
                            };
                            if rw > 0.0 && rh > 0.0 {
                                let scale = (4194304.0 / (rw * rh)).sqrt();
                                (w, h) = ((rw * scale).round() as i64 / 32 * 32, (rh * scale).round() as i64 / 32 * 32);
                            } else {
                                (w, h) = (0, 0);
                            }
                        }
                    }
                }
                images.push(img);
            }
            let mp = adapt_mmimage_refs(prompt);
            let (pos, neg, lat) = mmimage_cond(g, p, &mp, &images, cond_w, cond_h, true);
            let samples = mmimage_sample(g, &model, &pos, &neg, &lat, p, seed, 1.0);
            let image = mmimage_decode(g, &samples, p);
            Ok((image, w, h))
        }
        _ => err(format!("MiniMax H3 Image 不支援模式：{mode}")),
    }
}

pub(super) const SNAP_MODES: [(&str, &str); 4] = [("mix", "Mix"), ("cs", "Character & Style"), ("char", "Character"), ("style", "Style")];

pub fn snapref_options(node: &Value) -> Value {
    let choices = |key: &str| {
        let spec = node["input"]["required"].get(key).unwrap_or(&node["input"]["optional"][key]);
        spec[0].as_array().or_else(|| spec[1]["options"].as_array()).into_iter()
            .flatten().filter_map(Value::as_str).collect::<Vec<_>>()
    };
    let modes = choices("mode");
    let mut adapters = choices("adapter");
    adapters.retain(|n| n.to_lowercase().contains("snapref"));
    adapters.sort_by_cached_key(|n| (!n.to_lowercase().contains("snapref_v3"), n.to_lowercase().contains("fp8"),
        std::cmp::Reverse(n.rsplit(['/', '\\']).next().unwrap_or(n).to_lowercase())));
    // 新節點的 mode 是所有權重的聯集，舊版角色權重沒有 style branch。
    let style_adapters: Vec<_> = adapters.iter().filter(|name| {
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name).to_lowercase();
        !base.contains("v2a") && !base.contains("v1")
    }).collect();
    let optional = &node["input"]["optional"];
    let mix = optional["mix_roles"].is_array();
    let duo: Vec<_> = adapters.iter().filter(|n| {
        let low = n.to_ascii_lowercase();
        (optional["two_characters"].is_array() && low.contains("snapref_v3"))
            || (optional["multi_character"].is_array() && low.contains("snapref_moss_v4"))
    }).collect();
    json!({"installed":node["input"].is_object(), "adapters":adapters, "duo_adapters":duo, "style_adapters":style_adapters,
        "modes":SNAP_MODES.iter().filter(|(id, label)| modes.contains(label) && (*id != "mix" || mix) && (!matches!(*id,"style"|"mix") || !style_adapters.is_empty()))
            .map(|(id, _)| id).collect::<Vec<_>>()})
}

pub fn resolve_snapref(p: &mut Map<String, Value>, options: &Value) -> R<()> {
    if options["installed"] != true { return err("沒有安裝 SnapRef 節點，請到下載中心安裝"); }
    let adapters = options["adapters"].as_array().filter(|a| !a.is_empty())
        .ok_or_else(|| GraphError("沒有安裝 SnapRef 權重，請到下載中心安裝".into()))?;
    let cfg = p.entry("snapref").or_insert_with(|| json!({})).as_object_mut()
        .ok_or_else(|| GraphError("snapref 必須是物件".into()))?;
    let mode = cfg.entry("mode").or_insert_with(|| json!("cs"));
    if !options["modes"].as_array().is_some_and(|a| a.contains(mode)) {
        return err(if mode == "style" { "這個權重沒有只要畫風模式，請改用 v2s" } else { "SnapRef 節點不支援指定的模式" });
    }
    let style = mode == "style" || mode == "mix";
    let compatible = if style { options["style_adapters"].as_array().unwrap_or(adapters) } else { adapters };
    let adapter = cfg.entry("adapter").or_insert_with(|| compatible[0].clone());
    if !adapters.contains(adapter) { return err(format!("找不到指定的 SnapRef 權重：{adapter}")); }
    if !compatible.contains(adapter) { return err("畫風或混合模式需要 v2s 或 v3"); }
    if cfg.get("two_characters") == Some(&json!(true)) && !options["duo_adapters"].as_array().is_some_and(|a| a.contains(&cfg["adapter"])) {
        return err("雙角色需要新版 SnapRef 節點與 Anima v3 權重");
    }
    Ok(())
}

/// 自動只配對同系列權重。明選的舊作與自訂 adapter 不覆寫。
pub fn resolve_moss_snapref(p: &mut Map<String, Value>, options: &Value) -> R<()> {
    if options["installed"] != true {
        return err("沒有 SnapRef-Moss 節點，請在安裝精靈補裝「多人與畫風參考」並重開 ComfyUI");
    }
    let adapters = options["adapters"].as_array().filter(|a| !a.is_empty())
        .ok_or_else(|| GraphError("沒有 SnapRef-Moss 權重。請先安裝「多人與畫風參考」，再選 MOSS Base ＋ v4。".into()))?;
    let model = p.get("model").and_then(Value::as_str).unwrap_or("").to_lowercase();
    let base = model.contains("moss_image_base");
    let want = if base { "snapref_moss_v4" } else { "_pre1" };
    let cfg = p.entry("snapref").or_insert_with(|| json!({})).as_object_mut()
        .ok_or_else(|| GraphError("snapref 必須是物件".into()))?;
    if cfg.get("adapter").and_then(Value::as_str).is_none_or(str::is_empty) {
        let Some(auto) = adapters.iter().find(|a| a.as_str().is_some_and(|n|n.to_lowercase().contains(want))) else {
            return err(if base {"MOSS Base 需要 SnapRef v4，請先補裝「多人與畫風參考」。"}
                       else {"請切換到 MOSS Base 搭配 v4。SFT 舊作僅能沿用本機既有的參考權重。"});
        };
        cfg.insert("adapter".into(),auto.clone());
    }
    let adapter=&cfg["adapter"];
    if !adapters.contains(adapter) {
        return err(format!("找不到指定的 SnapRef-Moss 權重：{adapter}"));
    }
    if adapter.as_str().unwrap_or("").to_lowercase().contains("snapref_moss_v4") {
        if options["moss_v4"]!=true {return err("SnapRef Moss v4 需要新版節點（4.1.0），請更新節點並重開 ComfyUI");}
        let mode=cfg.entry("mode").or_insert(json!("cs"));
        if !options["modes"].as_array().is_some_and(|ms|ms.contains(mode)) {return err("此節點不支援選取的 MOSS 模式");}
        for key in ["character_strength","style_strength"] {snap_number(cfg.get(key),2.0,key)?;}
    } else {
        cfg.remove("mode");
        if cfg.get("two_characters")==Some(&json!(true)) {return err("分開角色需要 SnapRef Moss v4");}
    }
    Ok(())
}

pub(super) fn snap_number(value: Option<&Value>, max: f64, label: &str) -> R<f64> {
    match value {
        None => Ok(1.0),
        Some(v) => v.as_f64().filter(|n| (0.0..=max).contains(n))
            .ok_or_else(|| GraphError(format!("SnapRef {label} 必須介於 0 和 {max} 之間"))),
    }
}
