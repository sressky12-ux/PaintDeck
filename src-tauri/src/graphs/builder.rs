//! ComfyUI 節點圖建置器（Graph）、UNet／CLIP／VAE／LoRA 接線。

use super::*;
use super::edits::{moss_control_adapter, pose_image};

// ---------------------------------------------------------------- 節點圖
pub type Ref = Value; // ["節點編號", 輸出序號]

pub struct Graph {
    pub family: String,
    pub nodes: Map<String, Value>,
    pub(super) n: usize,
    pub(super) clip: Option<Ref>,
    pub(super) clip_name: Option<String>,
    pub(super) vae: Option<Ref>,
    /// MOSS 用 4B 文字編碼器（params.moss_te＝"4b"）
    pub(super) moss_4b: bool,
    /// MiniMax H3 Image 指定文字編碼器（params.mm_te，空白用 crate::h3::TE）
    pub(super) mm_te: Option<String>,
    pub(super) fixed_input: bool,
    /// 生成頁選的模型的家族（switch_family 不會改它）：使用者指定的 VAE、shift 只套在這個家族上，
    /// 一鍵脫衣這種中途換家族的流程，換過去的那段照各家族預設
    pub(super) home: String,
    /// 使用者指定的 VAE（params.vae，空白＝照家族預設）
    pub(super) vae_name: Option<String>,
}

impl Graph {
    pub fn new(family: &str) -> Self {
        Graph {
            family: family.into(),
            nodes: Map::new(),
            n: 0,
            clip: None,
            clip_name: None,
            vae: None,
            moss_4b: false,
            mm_te: None,
            fixed_input: false,
            home: family.into(),
            vae_name: None,
        }
    }
    pub(super) fn q(&self) -> bool {
        self.family == "qwen21"
    }
    /// 一張圖裡換家族（一鍵脫衣：先 Qwen 再 Anima）：文字編碼器、VAE 要重新載入對應家族的
    pub(super) fn switch_family(&mut self, fam: &str) {
        self.family = fam.into();
        self.clip = None;
        self.vae = None;
    }
    pub(super) fn moss(&self) -> bool {
        self.family == "moss"
    }
    pub(super) fn mmimage(&self) -> bool {
        self.family == crate::families::MMIMG
    }
    pub(super) fn krea2(&self) -> bool {
        self.family == "krea2"
    }
    /// SDXL：整包 checkpoint，文字編碼器和 VAE 從 CheckpointLoaderSimple 拿（model_chain 設好 clip／vae）
    pub(super) fn sdxl(&self) -> bool {
        self.family == "sdxl"
    }
    /// 一般 CLIPTextEncode 家族的負面條件。Krea 2 在 CFG ≤ 1（Turbo）時跟官方範本一樣把正面條件歸零當負面，省掉一次 4B 編碼
    pub(super) fn neg_text(&mut self, pos: &Ref, negative: &str, cfg: f64) -> Ref {
        if self.krea2() && cfg <= 1.0 {
            return self.add("ConditioningZeroOut", json!({"conditioning": pos}));
        }
        self.text(negative)
    }
    /// 空白 latent：MOSS 用 FLUX.2 的 latent 空間（128 通道），其他家族用一般的
    pub(super) fn empty_latent(&mut self, w: i64, h: i64) -> Ref {
        let cls = if self.moss() { "EmptyFlux2LatentImage" } else { "EmptyLatentImage" };
        self.add(cls, json!({"width": w, "height": h, "batch_size": 1}))
    }
    pub fn add(&mut self, cls: &str, inputs: Value) -> Ref {
        self.n += 1;
        let id = self.n.to_string();
        self.nodes
            .insert(id.clone(), json!({"class_type": cls, "inputs": inputs}));
        json!([id, 0])
    }
    pub(super) fn slot(r: &Ref, i: i64) -> Ref {
        json!([r[0].clone(), i])
    }
    pub(super) fn clip(&mut self) -> Ref {
        if self.clip.is_none() {
            let custom = self.clip_name.clone().filter(|_| self.family == self.home);
            let c = if self.q() {
                self.add(
                    "CLIPLoader",
                    json!({"clip_name": custom.as_deref().unwrap_or(QWEN21_TE), "type": "qwen_image", "device": "default"}),
                )
            } else if self.moss() && self.moss_4b {
                self.add("AnimaMOSS4BCLIPLoader", json!({"clip_name": MOSS_TE_4B, "adapter_name": MOSS_4B_ADAPTER}))
            } else if self.moss() {
                self.add(
                    "CLIPLoader",
                    json!({"clip_name": custom.as_deref().unwrap_or(MOSS_TE), "type": "moss_image", "device": "default"}),
                )
            } else if self.krea2() {
                self.add(
                    "CLIPLoader",
                    json!({"clip_name": custom.as_deref().unwrap_or(KREA2_TE), "type": "krea2", "device": "default"}),
                )
            } else if self.mmimage() {
                let te = self.mm_te.as_deref().filter(|s| !s.is_empty()).unwrap_or(crate::h3::TE);
                self.add(
                    "CLIPLoader",
                    json!({"clip_name": te, "type": "minimax", "device": "default"}),
                )
            } else {
                self.add(
                    "CLIPLoader",
                    json!({"clip_name": custom.as_deref().unwrap_or(CLIP), "type": "stable_diffusion", "device": "default"}),
                )
            };
            self.clip = Some(c);
        }
        self.clip.clone().unwrap()
    }
    /// 使用者指定的 VAE（只在生成頁選的那個家族）
    pub(super) fn user_vae(&self) -> Option<String> {
        self.vae_name.clone().filter(|_| self.family == self.home)
    }
    pub(super) fn vae(&mut self) -> Ref {
        if self.vae.is_none() {
            if let Some(v) = self.user_vae() {
                let r = self.add("VAELoader", json!({"vae_name": v}));
                self.vae = Some(r);
                return self.vae.clone().unwrap();
            }
            let name = if self.q() {
                QWEN21_VAE
            } else if self.moss() {
                MOSS_VAE
            } else if self.mmimage() {
                MMIMG_VAE
            } else {
                VAE
            };
            self.vae = Some(self.add("VAELoader", json!({"vae_name": name})));
        }
        self.vae.clone().unwrap()
    }
    pub(super) fn text(&mut self, t: &str) -> Ref {
        let clip = self.clip();
        self.add("CLIPTextEncode", json!({"text": t, "clip": clip}))
    }
    /// Qwen 2.1：正負提示詞一起編碼，參考圖同時給視覺編碼器與 VAE。回傳 (正向, 負向, 空 latent)
    pub(super) fn qtext(&mut self, prompt: &str, negative: &str, images: &[Ref]) -> (Ref, Ref, Ref) {
        // 順序跟 Python 一樣：先準備 kw（有圖才建 VAE），呼叫 add 時才求 clip()，所以 VAE 節點編號在 CLIP 前面
        let mut kw = Map::new();
        for (k, im) in images.iter().enumerate() {
            kw.insert(format!("images.image_{}", k + 1), im.clone());
        }
        if !images.is_empty() {
            let v = self.vae();
            kw.insert("vae".into(), v);
        }
        let clip = self.clip();
        kw.insert("clip".into(), clip);
        kw.insert("prompt".into(), json!(prompt));
        kw.insert("negative_prompt".into(), json!(negative));
        kw.insert("resolution".into(), json!(0));
        let r = self.add("TextEncodeQwenImage21", Value::Object(kw));
        (r.clone(), Self::slot(&r, 1), Self::slot(&r, 2))
    }
    pub(super) fn encode(&mut self, image: &Ref, w: i64, h: i64) -> Ref {
        let vae = self.vae();
        if w * h > TILED_ABOVE {
            return self.add("VAEEncodeTiled", json!({"pixels": image, "vae": vae, "tile_size": 512, "overlap": 64, "temporal_size": 64, "temporal_overlap": 8}));
        }
        self.add("VAEEncode", json!({"pixels": image, "vae": vae}))
    }
    pub(super) fn decode(&mut self, latent: &Ref, w: i64, h: i64) -> Ref {
        let vae = self.vae();
        if w * h > TILED_ABOVE {
            return self.add("VAEDecodeTiled", json!({"samples": latent, "vae": vae, "tile_size": 512, "overlap": 64, "temporal_size": 64, "temporal_overlap": 8}));
        }
        self.add("VAEDecode", json!({"samples": latent, "vae": vae}))
    }
    pub(super) fn scale(&mut self, image: &Ref, w: i64, h: i64, crop: &str, method: &str) -> Ref {
        self.add("ImageScale", json!({"image": image, "upscale_method": method, "width": w, "height": h, "crop": crop}))
    }
    pub(super) fn mask_scale(&mut self, mask: &Ref, w: i64, h: i64) -> Ref {
        let img = self.add("MaskToImage", json!({"mask": mask}));
        let img = self.scale(&img, w, h, "disabled", "bilinear");
        self.add("ImageToMask", json!({"image": img, "channel": "red"}))
    }
    pub(super) fn mask_blur(&mut self, mask: &Ref, radius: i64) -> Ref {
        if radius <= 0 {
            return mask.clone();
        }
        let img = self.add("MaskToImage", json!({"mask": mask}));
        // ImageBlur 的 sigma 上限 10、半徑上限 31。高斯模糊疊加時變異數相加。
        let sigma = radius.min(64) as f64 / 2.0;
        let passes = (sigma / 10.0).powi(2).ceil() as u32;
        let per_pass = sigma / (passes as f64).sqrt();
        let mut img = img;
        for _ in 0..passes {
            img = self.add("ImageBlur", json!({
                "image": img, "blur_radius": (2.0 * per_pass).ceil() as i64, "sigma": per_pass
            }));
        }
        self.add("ImageToMask", json!({"image": img, "channel": "red"}))
    }
}

#[test]
pub(super) fn mask_blur_respects_node_limits() {
    for radius in [-1, 0, 1, 12, 20, 21, 31, 48, 64, i64::MAX] {
        let mut g = Graph::new("anima");
        let input = json!(["mask", 0]);
        let output = g.mask_blur(&input, radius);
        if radius <= 0 {
            assert_eq!(input, output);
            assert!(g.nodes.is_empty());
            continue;
        }
        let mut variance = 0.0;
        for node in g.nodes.values().filter(|n| n["class_type"] == "ImageBlur") {
            let args = &node["inputs"];
            let sigma = args["sigma"].as_f64().unwrap();
            assert!((0.1..=10.0).contains(&sigma));
            assert!((1..=31).contains(&args["blur_radius"].as_i64().unwrap()));
            variance += sigma * sigma;
        }
        assert!((variance.sqrt() - radius.min(64) as f64 / 2.0).abs() < 1e-8);
    }
}

/// LLLite：(patch 檔名, 控制圖, 遮罩, 強度, 開始, 結束)
pub(super) type Lllite = (&'static str, Ref, Option<Ref>, f64, f64, f64);

/// 精靈提供 Base ＋ SnapRef-Moss v4；舊作的本機權重由 resolve_moss_snapref 依底模先配對。
pub const SNAPREF_MOSS_ADAPTER: &str = "snapref_moss_v4_fp8.safetensors";
pub const SNAPREF_MOSS_MAX: usize = 8;

/// 多圖參考＋MOSS：v4 最多 8 張（strength＝各張權重 0～2）、snapref.fidelity（0～1）、snapref.adapter；
/// 不是這種情況或沒圖＝None
pub(super) fn moss_snapref(p: &Value) -> Option<Value> {
    if s(p.get("mode"), "") != "multiref" {
        return None;
    }
    let refs: Vec<(&str, f64)> = p.get("refs")?.as_array()?.iter()
        .filter_map(|r| r["image"].as_str().filter(|x| !x.is_empty() && *x != "none").map(|x| (x, f(r.get("strength"), 1.0).clamp(0.0, 2.0))))
        .take(SNAPREF_MOSS_MAX)
        .collect();
    if refs.is_empty() {
        return None;
    }
    let cfg = &p["snapref"];
    let adapter = cfg["adapter"].as_str().filter(|x| !x.is_empty()).unwrap_or(SNAPREF_MOSS_ADAPTER);
    let mut kw = json!({"adapter": adapter, "strength": f(cfg.get("strength"), 1.0).clamp(0.0, 2.0),
                        "fidelity": f(cfg.get("fidelity"), 1.0).clamp(0.0, 1.0)});
    if kw["adapter"].as_str().unwrap_or("").to_lowercase().contains("snapref_moss_v4") {
        let mode=cfg["mode"].as_str().unwrap_or("cs");
        kw["mode"]=json!(match mode {"char"=>"Character","style"=>"Style","mix"=>"Mix",_=>"Character & Style"});
        kw["style_share"]=json!(-1.0);
        for key in ["character_strength","style_strength"] {kw[key]=json!(f(cfg.get(key),1.0));}
        kw["multi_character"]=json!(cfg["two_characters"]==true);
        if mode=="mix" {
            let roles:Vec<_>=p["refs"].as_array()?.iter().enumerate().map(|(i,r)|r["snap_role"].as_str().unwrap_or(if i==0{"char"}else{"style"})).collect();
            kw["mix_roles"]=json!(roles.join(","));
        }
    }
    for (i, (img, w)) in refs.into_iter().enumerate() {
        kw[format!("reference_{}", i + 1)] = json!(img);
        kw[format!("weight_{}", i + 1)] = json!(w);
    }
    Some(kw)
}

/// 一般主模型與 GGUF 的節點都只輸出 MODEL，但必填欄位不同。
pub(crate) fn unet_loader(name: &str) -> (&'static str, Value) {
    if crate::families::is_gguf(name) {
        ("UnetLoaderGGUF", json!({"unet_name": name}))
    } else {
        ("UNETLoader", json!({"unet_name": name, "weight_dtype": "default"}))
    }
}

pub(super) fn model_chain(g: &mut Graph, p: &Value, lll: Vec<Lllite>) -> Ref {
    let model_name = s(p.get("model"), "");
    if g.sdxl() {
        return sdxl_chain(g, p);
    }
    let (loader, inputs) = unet_loader(model_name);
    let mut m = g.add(loader, inputs);
    for (patch, img, mask, st, a, b) in lll {
        let pl = g.add("ModelPatchLoader", json!({"name": patch}));
        let mut kw = json!({"model": m, "model_patch": pl, "image": img, "strength": st, "start_percent": a, "end_percent": b});
        if let Some(mk) = mask {
            kw["mask"] = mk;
        }
        m = g.add("AnimaLLLiteApply", kw);
    }
    let tl = p.get("turbo_lora");
    if truthy(tl) && !model_name.to_lowercase().contains("turbo") && g.family == "anima" {
        let name = tl.and_then(|v| v.as_str()).unwrap_or(TURBO_LORA);
        m = g.add(
            "LoraLoaderModelOnly",
            json!({"model": m, "lora_name": name, "strength_model": 1.0}),
        );
    }
    if let Some(Value::Array(ls)) = p.get("loras") {
        for l in ls {
            let enabled = l.get("enabled").map(|v| truthy(Some(v))).unwrap_or(true);
            let st = f(l.get("strength"), 1.0);
            if enabled && st != 0.0 {
                m = g.add(
                    "LoraLoaderModelOnly",
                    json!({"model": m, "lora_name": l.get("name"), "strength_model": st}),
                );
            }
        }
    }
    if g.family == "anima" {
        if let Some(am) = p
            .get("artist_mixer")
            .filter(|v| v.is_object() && truthy(v.get("enabled")))
        {
            let chain = s(am.get("chain"), "");
            if !chain.trim().is_empty() {
                let base_prompt = s(p.get("prompt"), "");
                let clip = g.clip();
                let pack = g.add(
                    "AnimaArtistPack",
                    json!({
                        "clip": clip,
                        "artist_chain": chain,
                        "base_prompt": base_prompt,
                    }),
                );
                m = g.add(
                    "AnimaArtistCrossAttn",
                    json!({
                        "model": m,
                        "artist_pack": pack,
                        "combine_mode": s(am.get("combine_mode"), "output_avg"),
                        "fusion_mode": s(am.get("fusion_mode"), "interpolate"),
                        "strength": f(am.get("strength"), 1.0),
                        "enabled": true,
                        "apply_to_uncond": truthy(am.get("apply_to_uncond")),
                        "uncond_strength": f(am.get("uncond_strength"), 1.0),
                    }),
                );
            }
        }
    }
    if g.moss() {
        if let Some(a) = moss_control_adapter(p) {
            m = g.add("LoraLoaderModelOnly", json!({"model": m, "lora_name": a, "strength_model": 1.0}));
        }
    }
    // 姿勢參考圖（Qwen 2.1）：3D 人偶的深度圖＋骨架，各接一個 Fun ControlNet。
    // 2026-10-10 實測：強度各 0.55、只管前 80% 步數，第一人稱和身體貼合明顯變好（報告\Qwen-Image-2.1-Turbo資料_20261010.md）；
    // 有給 depth_strength／depth_end、pose_strength／pose_end 就各層用自己的
    if g.family == "qwen21" {
        if let Some(pc) = p.get("pose_control").filter(|v| v.is_object()) {
            let st = f(pc.get("strength"), 0.55);
            let mut patch: Option<Ref> = None;
            for (k, sk, ek) in [("depth", "depth_strength", "depth_end"), ("pose", "pose_strength", "pose_end")] {
                let Some(file) = pc.get(k).and_then(Value::as_str).filter(|x| !x.is_empty()) else {
                    continue;
                };
                let pl = patch
                    .get_or_insert_with(|| {
                        g.add("ModelPatchLoader", json!({"name": POSE_CONTROLNET}))
                    })
                    .clone();
                let img = g.add(
                    "LoadImage",
                    json!({"image": pose_image(pc, file)}),
                );
                let vae = g.vae();
                m = g.add(
                    "ZImageFunControlnet",
                    json!({"model": m, "model_patch": pl, "vae": vae, "strength": f(pc.get(sk), st), "image": img, "end_percent": f(pc.get(ek), 0.8)}),
                );
            }
        }
    }
    if g.moss() {
        // SnapRef 接在 LoRA 後、取樣設定前（2026-12-08 實測的接法）
        if let Some(mut kw) = moss_snapref(p) {
            kw["model"] = m;
            kw["vae"] = g.vae();
            m = g.add("SnapRefMoss", kw);
        }
        // 原生 MOSS 的時間步倍率是 1：不能用 ModelSamplingSD3（它固定乘 1000，2026-10-17 實測整張變雜訊），AuraFlow 這個是倍率 1
        let sh = user_shift(g, p).unwrap_or(MOSS_SHIFT);
        m = g.add("ModelSamplingAuraFlow", json!({"model": m, "shift": sh}));
        // 官方：負面那一路跳過第 22 層（CFG 1 時沒有負面那一路，不用接）
        if f(p.get("cfg"), 0.0) > 1.0 {
            m = g.add(
                "SkipLayerGuidanceDiTSimple",
                json!({"model": m, "double_layers": "", "single_layers": MOSS_SKIP_LAYERS, "start_percent": 0.0, "end_percent": 1.0}),
            );
            // 2026-11-29 實測（RTX 3070 8GB、1024²、25 步、CFG 3）：LazyCache 預設值 31→25 秒，畫面幾乎不變。
            // 加速 LoRA（CFG 1、步數少）沒測過就不接；params.moss_cache=false 可關；這台 ComfyUI 沒有這個節點時送出前會拆掉（comfy::drop_missing_optional）
            if p.get("moss_cache").is_none_or(|v| truthy(Some(v))) {
                m = g.add(
                    "LazyCache",
                    json!({"model": m, "reuse_threshold": 0.2, "start_percent": 0.15, "end_percent": 0.95, "verbose": false}),
                );
            }
        }
    } else if let Some(sh) = user_shift(g, p) {
        m = g.add("ModelSamplingAuraFlow", json!({"model": m, "shift": sh}));
    }
    m
}

/// 生成頁「進階」的 shift（params.shift，空白＝模型預設）：只在 Anima／Qwen 2.1／MOSS／Krea 2／MiniMax H3 Image、
/// 而且是生成頁選的那個家族才接。一律用 ModelSamplingAuraFlow（倍率 1 的線性 shift）：
/// Anima、MOSS、H3 Image 本來就是這種取樣（ComfyUI 預設 shift 3／5／1）；Qwen 2.1、Krea 2 原本是 Flux 式時間偏移 mu，
/// 線性 shift＝e^mu 時兩邊算出來的 sigma 一樣（預設約 1.99、3.16），所以同一個數字在每個家族意思都一樣
pub(super) fn user_shift(g: &Graph, p: &Value) -> Option<f64> {
    let sh = p.get("shift").and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0)?;
    let ok = matches!(g.family.as_str(), "anima" | "qwen21" | "moss" | "krea2") || g.mmimage();
    (ok && g.family == g.home).then_some(sh.min(100.0))
}

/// SDXL：CheckpointLoaderSimple 一次給 MODEL／CLIP／VAE；LoRA 用 LoraLoader（連文字編碼器一起套，跟 A1111 一樣）。
/// 沒指定層數時保留 checkpoint 原本的編碼方式。外接雙編碼器要先接 LoRA 再選層。
pub(super) fn sdxl_chain(g: &mut Graph, p: &Value) -> Ref {
    let ck = g.add("CheckpointLoaderSimple", json!({"ckpt_name": p.get("model")}));
    let (mut m, mut clip) = (ck.clone(), Graph::slot(&ck, 1));
    if let (Some(l), Some(big)) = (p["clip_name"].as_str(), p["clip_name2"].as_str()) {
        if !l.is_empty() && g.family == g.home {
            clip = g.add("DualCLIPLoader", json!({"clip_name1": l, "clip_name2": big, "type": "sdxl"}));
        }
    }
    g.vae = Some(match g.user_vae() {
        Some(v) => g.add("VAELoader", json!({"vae_name": v})),
        None => Graph::slot(&ck, 2),
    });
    if let Some(Value::Array(ls)) = p.get("loras") {
        for l in ls {
            let enabled = l.get("enabled").map(|v| truthy(Some(v))).unwrap_or(true);
            let st = f(l.get("strength"), 1.0);
            let text = f(l.get("strength_clip"), st);
            if enabled && (st != 0.0 || text != 0.0) {
                let lo = g.add(
                    "LoraLoader",
                    json!({"model": m, "clip": clip, "lora_name": l.get("name"), "strength_model": st, "strength_clip": text}),
                );
                (m, clip) = (lo.clone(), Graph::slot(&lo, 1));
            }
        }
    }
    if let Some(skip) = p["clip_skip"].as_i64().filter(|_| g.family == g.home) {
        clip = g.add("CLIPSetLastLayer", json!({"clip": clip, "stop_at_clip_layer": -skip}));
    }
    g.clip = Some(clip);
    m
}
