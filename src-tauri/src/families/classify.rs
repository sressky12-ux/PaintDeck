//! 模型與 LoRA 家族分類器（Probe）與公開查詢 API。

use super::*;
use super::header::{Header, Meta, is_safetensors, read_header};

// ---------------------------------------------------------------- 分類
pub(super) fn find(t: &[&str], pat: &[&str]) -> Option<usize> {
    if pat.is_empty() || t.len() < pat.len() {
        return None;
    }
    (0..=t.len() - pat.len()).find(|&i| t[i..i + pat.len()] == *pat)
}

pub(super) fn has(t: &[&str], pat: &[&str]) -> bool {
    find(t, pat).is_some()
}

/// 第一次出現 pat 之後的 token
pub(super) fn after<'a>(t: &'a [&'a str], pat: &[&str]) -> Option<&'a [&'a str]> {
    find(t, pat).map(|i| &t[i + pat.len()..])
}

pub(super) fn num(r: &[&str], i: usize) -> Option<u32> {
    r.get(i)?.parse().ok()
}

pub(super) fn bump(slot: &mut Option<u32>, n: u32) {
    *slot = Some(slot.map_or(n, |m| m.max(n)));
}

/// 掃一遍權重名稱得到的證據
#[derive(Default)]
pub(super) struct Probe {
    // 舊規則（用原始權重名稱，一字不改）
    pub(super) moss: bool,
    pub(super) qwen_strong: bool,
    pub(super) qwen_weak: bool,
    pub(super) anima: bool,
    // Flux／SD3 一族
    pub(super) dbl_max: Option<u32>,
    pub(super) sgl_max: Option<u32>,
    pub(super) flux_diff: bool,
    pub(super) joint: bool,
    pub(super) tb_max: Option<u32>,
    pub(super) ctx_stream: bool,
    pub(super) pos_embed: bool,
    pub(super) hunyuan: bool,
    pub(super) flux2: bool,
    // SD UNet 一族
    pub(super) in_max: Option<u32>,
    pub(super) out_max: Option<u32>,
    pub(super) unet_ctx: bool,
    /// transformer_blocks 有第 2 層以上（只有 SDXL 才有）
    pub(super) depth2: bool,
    /// 結構證據：編號、區塊數量不可能是另一邊
    pub(super) sdxl_struct: bool,
    pub(super) sd15_struct: bool,
    /// 軟證據：文字編碼器、條件嵌入（SD2 unCLIP、SDPose 之類的 SD2 改版也有 label_emb，所以不如結構可靠）
    pub(super) sdxl_soft: bool,
    pub(super) sd15_soft: bool,
    // 影片模型（Wan 2.x、LTX-Video／LTX-2）：架構名稱跟 Anima（.blocks.）、Qwen（transformer_blocks）撞名，要先認出來排除
    pub(super) wan: bool,
    pub(super) ltx: bool,
    /// MiniMax H3：blocks.N.attn.qkv_proj、video／audio_patch_proj（Anima 的注意力是分開的 q_proj／k_proj／v_proj）
    pub(super) h3: bool,
    /// transformer_blocks 底下有 attn1／attn2（LTX 的命名；Qwen-Image 是 attn、SD 的 UNet 才有 input_blocks 之類的結構）
    pub(super) attn12: bool,
    /// Anima 自己才有的名稱（Cosmos predict2 的 adaln_modulation、llm_adapter）
    pub(super) anima_strong: bool,
    /// Krea 2：txtfusion／text_fusion、注意力 attn.wq／wk／wv／wo（kohya 底線版也是）、diffusers 版的 attn.to_gate、ff.gate／up／down
    pub(super) krea2: bool,
}

impl Probe {
    pub(super) fn new(keys: &[String]) -> Probe {
        let mut p = Probe::default();
        for k in keys {
            p.legacy(k);
            p.structure(k);
        }
        p
    }

    pub(super) fn legacy(&mut self, k: &str) {
        self.moss |= k.contains("shared_block_modulation") || k.contains(".proj.ffn_up_gate");
        self.qwen_strong |= k.contains("txt_in.text_norm");
        self.qwen_weak |= k.contains("transformer_blocks");
        self.anima_strong |= k.contains("llm_adapter") || k.contains("adaln_modulation");
        self.anima |= k.contains("llm_adapter")
            || k.contains("adaln_modulation")
            || k.contains(".blocks.")
            || k.starts_with("blocks.")
            || k.starts_with("lora_unet_blocks_");
    }

    /// 名稱切成小寫 token（. 和 _ 都當分隔），這樣 checkpoint 的 input_blocks.4.1、
    /// kohya LoRA 的 lora_unet_input_blocks_4_1、diffusers 的 unet.down_blocks.0 都用同一套規則看
    pub(super) fn structure(&mut self, k: &str) {
        let low = k.to_ascii_lowercase();
        let t: Vec<&str> = low.split(['.', '_']).filter(|s| !s.is_empty()).collect();
        let t = &t[..];
        self.video_evidence(t);
        let wqkvo = |x: &&str| matches!(*x, "wq" | "wk" | "wv" | "wo");
        self.krea2 |= t.contains(&"txtfusion")
            || has(t, &["text", "fusion"])
            || find(t, &["attn"]).is_some_and(|i| t.get(i + 1).is_some_and(wqkvo))
            || has(t, &["attn", "to", "gate"])
            || find(t, &["ff"]).is_some_and(|i| matches!(t.get(i + 1), Some(&"gate") | Some(&"up") | Some(&"down")));
        // MOSS 的 LoRA 也有 kohya 底線版（lora_unet_layers_0_proj_qkv）和只練注意力層的（沒有 ffn_up_gate）：認 layers.N.proj.<qkv|q|k|v|o|ffn>
        self.moss |= has(t, &["shared", "block", "modulation"])
            || after(t, &["layers"]).is_some_and(|r| num(r, 0).is_some() && r.get(1) == Some(&"proj") && r.get(2).is_some_and(|x| matches!(*x, "qkv" | "q" | "k" | "v" | "o" | "ffn")));
        // Flux／SD3／HunyuanVideo 一族
        if let Some(n) = after(t, &["double", "blocks"]).and_then(|r| num(r, 0)) {
            bump(&mut self.dbl_max, n);
        }
        if let Some(n) = after(t, &["single", "blocks"]).and_then(|r| num(r, 0)) {
            bump(&mut self.sgl_max, n);
        }
        self.flux_diff |= has(t, &["single", "transformer", "blocks"]);
        self.joint |= has(t, &["joint", "blocks"]);
        self.pos_embed |= has(t, &["pos", "embed"]);
        self.ctx_stream |= has(t, &["ff", "context"]) || has(t, &["norm1", "context"]);
        // HunyuanVideo 的 double／single_blocks 跟 Flux 同名，但 mod／mlp／modulation 的名字不同
        self.hunyuan |= has(t, &["individual", "token", "refiner"])
            || has(t, &["img", "mod", "linear"])
            || has(t, &["img", "mlp", "fc1"])
            || has(t, &["modulation", "linear"]);
        self.flux2 |= has(t, &["double", "stream", "modulation"]);
        let tb = find(t, &["transformer", "blocks"])
            .filter(|&i| i == 0 || t[i - 1] != "single")
            .and_then(|i| num(&t[i + 2..], 0));
        if let Some(n) = tb {
            bump(&mut self.tb_max, n);
        }
        // 文字編碼器與條件嵌入
        if has(t, &["label", "emb"])
            || has(t, &["add", "embedding"])
            || has(t, &["conditioner", "embedders"])
            || has(t, &["te2", "text", "model"])
            || has(t, &["text", "encoder", "2", "text", "model"])
        {
            self.sdxl_soft = true;
        }
        if has(t, &["cond", "stage", "model"]) || has(t, &["lora", "te", "text", "model"]) {
            self.sd15_soft = true;
        }
        // UNet：VAE（encoder／decoder 裡也有 up_blocks、down_blocks）與 ControlNet 的零卷積不算
        if t.iter()
            .any(|x| matches!(*x, "encoder" | "decoder" | "controlnet" | "first"))
        {
            return;
        }
        let mut unet = false;
        if let Some(r) = after(t, &["input", "blocks"]) {
            unet = true;
            if let Some(n) = num(r, 0) {
                bump(&mut self.in_max, n);
                // SD1.x 的 input_blocks.1、.2 有注意力（.1）、.9 以後只有 SD1.x 才有；SDXL 的 input_blocks 只到 8
                if n >= 9 || ((n == 1 || n == 2) && num(r, 1) == Some(1)) {
                    self.sd15_struct = true;
                }
            }
        }
        if let Some(r) = after(t, &["output", "blocks"]) {
            unet = true;
            if let Some(n) = num(r, 0) {
                bump(&mut self.out_max, n);
                if n >= 9 {
                    self.sd15_struct = true;
                }
                // SDXL 的 output_blocks.0、.1 有注意力（.1），SD1.x 的這兩個只有 ResBlock
                if n <= 1 && num(r, 1) == Some(1) {
                    self.sdxl_struct = true;
                }
            }
        }
        unet |= has(t, &["middle", "block"]) || has(t, &["mid", "block"]);
        // diffusers 命名：SD1.x 有 4 個 down／up block（down_blocks.0 就有注意力、up_blocks.0 沒有），SDXL 只有 3 個
        if let Some(r) = after(t, &["down", "blocks"]) {
            unet = true;
            if num(r, 0) == Some(3) || (num(r, 0) == Some(0) && r.get(1) == Some(&"attentions")) {
                self.sd15_struct = true;
            }
        }
        if let Some(r) = after(t, &["up", "blocks"]) {
            unet = true;
            let attn = r.get(1) == Some(&"attentions");
            match num(r, 0) {
                Some(3) => self.sd15_struct = true,
                Some(2) if attn => self.sd15_struct = true,
                Some(0) if attn => self.sdxl_struct = true,
                _ => {}
            }
        }
        // SD1.x／2.x 的 transformer_blocks 永遠只有 0 一層；SDXL 的有 2 層和 10 層
        if unet && tb.is_some_and(|n| n >= 1) {
            self.depth2 = true;
        }
        self.unet_ctx |= unet;
    }

    /// Wan、LTX 的權重名稱特徵（ComfyUI model_detection.py 也是靠這些認的）
    pub(super) fn video_evidence(&mut self, t: &[&str]) {
        // Wan 2.x：head.modulation；注意力叫 self_attn.q／.k／.v／.o（Anima 是 q_proj），前饋叫 ffn.0／ffn.2（Anima 是 mlp.layer1）；
        // i2v 有 cross_attn.k_img。patch_embedding、time_projection、text_embedding 別的模型（CLIP Vision…）也有，不算證據
        let qkvo = |x: &&str| matches!(*x, "q" | "k" | "v" | "o");
        let attn_plain = |name: &str| {
            find(t, &[name, "attn"]).is_some_and(|i| t.get(i + 2).is_some_and(qkvo) && t.get(i + 3) != Some(&"proj"))
        };
        self.wan |= has(t, &["head", "modulation"])
            || has(t, &["k", "img"])
            || find(t, &["ffn"]).is_some_and(|i| matches!(t.get(i + 1), Some(&"0") | Some(&"2")))
            || attn_plain("self")
            || attn_plain("cross");
        // LTX-Video、LTX-2（含音訊）：adaln_single、scale_shift_table、patchify_proj、caption_projection、audio／video 互相注意
        self.ltx |= has(t, &["adaln", "single"])
            || has(t, &["scale", "shift", "table"])
            || has(t, &["patchify", "proj"])
            || has(t, &["caption", "projection"])
            || has(t, &["audio", "to", "video"])
            || has(t, &["video", "to", "audio"]);
        self.h3 |= has(t, &["attn", "qkv", "proj"])
            || has(t, &["video", "patch", "proj"])
            || has(t, &["audio", "patch", "proj"]);
        if find(t, &["transformer", "blocks"]).is_some() && (has(t, &["attn1"]) || has(t, &["attn2"])) {
            self.attn12 = true;
        }
    }

    /// 影片模型：不是 Anima 也不是 Qwen，也不是任何生圖家族
    pub(super) fn is_video(&self) -> bool {
        (self.wan && !self.anima_strong) || (self.h3 && !self.anima_strong) || self.ltx || (self.attn12 && !self.unet_ctx && !self.depth2 && self.dit_family().is_none())
    }

    /// 影片模型裡的 LTX（LTX-Video／LTX-2）：有 LTX 自己的名稱，或 transformer_blocks.N.attn1／attn2 又不是 Wan
    pub(super) fn is_ltx(&self) -> bool {
        self.ltx || (self.is_video() && self.attn12 && !self.wan)
    }

    /// 影片模型裡的 MiniMax H3：blocks.N.attn.qkv_proj、video_patch_proj／audio_patch_proj（Anima、Wan、LTX 都沒有這些名稱）
    pub(super) fn is_h3(&self) -> bool {
        self.h3 && !self.anima_strong && !self.ltx && !self.wan
    }

    /// Flux／SD3（DiT）
    pub(super) fn dit_family(&self) -> Option<&'static str> {
        if self.hunyuan || self.flux2 {
            return None;
        }
        if self.joint {
            return Some(SD3);
        }
        if self.dbl_max.is_some() || self.sgl_max.is_some() {
            // Flux.1 是 19 個 double（0..18）＋38 個 single（0..37）；比這多的是 HunyuanVideo、Flux.2 之類
            let ok = self.dbl_max.unwrap_or(0) <= 18 && self.sgl_max.unwrap_or(0) <= 37;
            return ok.then_some(FLUX);
        }
        if self.flux_diff {
            return Some(FLUX);
        }
        // diffusers 格式只有雙流區塊：Flux 與 SD3 都有 ff_context（Qwen-Image 沒有）。
        // SD3 有 pos_embed、而且至少 24 個區塊；Flux 只有 19 個
        if self.ctx_stream && self.tb_max.is_some() {
            let sd3 = self.pos_embed || self.tb_max.is_some_and(|n| n >= 19);
            return Some(if sd3 { SD3 } else { FLUX });
        }
        None
    }

    /// SDXL／SD1.5
    pub(super) fn unet_family(&self) -> Option<&'static str> {
        // 結構證據優先（SD2 系的 UNet 加了 label_emb 還是 SD1.x 的結構：input_blocks 到 11）
        if self.sdxl_struct || self.depth2 {
            return Some(SDXL);
        }
        if self.sd15_struct {
            return Some(SD15);
        }
        if self.sdxl_soft {
            return Some(SDXL);
        }
        if self.sd15_soft {
            return Some(SD15);
        }
        // 沒有決定性證據、但用原始 UNet 命名（input_blocks_4_1…）而且沒有 SD1.x 才有的編號：
        // 會這樣命名 LoRA 的是 kohya 訓練 SDXL（SD1.x 的 kohya LoRA 用 down_blocks 命名）
        let weak = self.in_max.is_some_and(|n| n >= 4) || self.out_max.is_some_and(|n| n >= 3);
        weak.then_some(SDXL)
    }
}

/// metadata 判斷（權重名稱看不出來時才用）
pub(super) fn meta_family(m: &Meta) -> Option<&'static str> {
    let a = m.arch.as_str();
    if a.contains("flux-2") || a.contains("flux.2") || a.contains("flux2") {
        return None; // Flux.2 的 LoRA 跟 Flux.1 不通用
    }
    if a.contains("stable-diffusion-xl") || a.contains("sdxl") {
        return Some(SDXL);
    }
    if a.contains("stable-diffusion-3") || a.contains("stable-diffusion-v3") || a.contains("sd3") {
        return Some(SD3);
    }
    if a.contains("stable-diffusion-v1") || a.contains("stable-diffusion-v2") {
        return Some(SD15);
    }
    if a.contains("flux") {
        return Some(FLUX);
    }
    let b = m.base_ver.as_str();
    if b.starts_with("sdxl") {
        return Some(SDXL);
    }
    if b.starts_with("sd_v") {
        return Some(SD15);
    }
    if b.contains("flux") {
        return Some(FLUX);
    }
    if b.contains("sd3") {
        return Some(SD3);
    }
    let n = m.net_module.as_str();
    if n.contains("flux") {
        return Some(FLUX);
    }
    if n.contains("sd3") {
        return Some(SD3);
    }
    match m.gguf_arch.as_str() {
        "flux" => Some(FLUX),
        "sdxl" => Some(SDXL),
        "sd1" | "sd2" => Some(SD15),
        "sd3" => Some(SD3),
        _ => None,
    }
}

pub(super) fn classify_with(keys: &[String], meta: Option<&Meta>) -> &'static str {
    // 圖片與影片模型共用注意力層，先看三種投影來分辨。
    let has = |weight: &str| keys.iter().any(|k| k == weight || k.strip_suffix(weight).is_some_and(|prefix| prefix.ends_with('.')));
    if has("video_patch_proj.weight") && has("condition_proj.weight") && !has("audio_patch_proj.weight") {
        return MMIMG;
    }
    let p = Probe::new(keys);
    if p.moss {
        MOSS
    } else if p.krea2 {
        KREA2
    } else if p.qwen_strong {
        QWEN21
    } else if p.is_video() {
        OTHER
    } else if let Some(f) = p.dit_family().or_else(|| p.unet_family()) {
        f
    } else if p.unet_ctx {
        // UNet 的命名（input_blocks、down_blocks…）但看不出是 SD1.x 還是 SDXL：不是 Qwen 也不是 Anima，只能靠 metadata
        meta.and_then(meta_family).unwrap_or(OTHER)
    } else if p.qwen_weak {
        QWEN21
    } else if p.anima {
        ANIMA
    } else {
        meta.and_then(meta_family).unwrap_or(OTHER)
    }
}

/// 只看權重名稱
pub(super) fn classify(keys: &[String]) -> &'static str {
    classify_with(keys, None)
}

/// SDXL 子標籤：從 modelspec.title、ss_sd_model_name（訓練底模檔名）、modelspec.description、ss_output_name 找品牌字；
/// 都沒有時，ss_tag_frequency 裡有 score_9 就是 Pony 系
pub(super) fn sub_of(m: &Meta) -> Option<&'static str> {
    [&m.title, &m.base_name, &m.desc, &m.out_name]
        .into_iter()
        .find_map(|h| brand(h))
        .or(m.score9.then_some("Pony"))
}

pub(super) fn brand(text: &str) -> Option<&'static str> {
    let c: String = text
        .chars()
        .filter(|c| !matches!(c, '-' | '_' | ' ' | '.'))
        .collect();
    let c = c.replace("ponytail", "");
    if c.contains("noobai") {
        Some("NoobAI")
    } else if c.contains("illustrious") {
        Some("Illustrious")
    } else if c.contains("pony") || c.contains("pdxl") {
        Some("Pony")
    } else if c.contains("animagine") {
        Some("Animagine")
    } else {
        None
    }
}

// GGUF 也有影片、語言模型和編碼器。依 ComfyUI model_detection 的特徵，避免把一般
// Cosmos 當 Anima，或用 Qwen-Image 2.1 的編碼器載入上一代 Qwen-Image。
pub(super) fn gguf_family(h: &Header) -> &'static str {
    let arch = h.meta.gguf_arch.as_str();
    let has = |suffix: &str| h.keys.iter().any(|k| {
        k == suffix || k.strip_suffix(suffix).is_some_and(|prefix| prefix.ends_with('.'))
    });
    let compat = matches!(arch, "" | "pig" | "cow");
    if (compat || matches!(arch, "cosmos" | "anima"))
        && has("blocks.0.mlp.layer1.weight") && has("llm_adapter.blocks.0.cross_attn.q_proj.weight")
    {
        return ANIMA;
    }
    if (compat || matches!(arch, "qwen_image" | "qwen_image21" | "qwen_image_2.1"))
        && has("txt_in.text_norm.weight") && has("modulation.1.weight")
        && has("transformer_blocks.0.attn.norm_q.weight") && has("img_in.weight") && has("proj_out.weight")
        && (has("transformer_blocks.0.img_mlp.gate_up.weight") || has("transformer_blocks.0.img_mlp.proj.weight"))
    {
        return QWEN21;
    }
    match classify_with(&h.keys, Some(&h.meta)) {
        family @ (SD15 | SDXL | FLUX | SD3) => family,
        MOSS if has("shared_block_modulation.weight") && has("layers.0.proj.ffn_up_gate.weight") => MOSS,
        KREA2 if has("txtfusion.projector.weight") => KREA2,
        MMIMG => MMIMG,
        _ => OTHER,
    }
}

pub(super) fn info_of(path: &Path) -> Info {
    let Ok(h) = read_header(path) else {
        return NO_INFO;
    };
    let family = if is_gguf(path) { gguf_family(&h) } else { classify_with(&h.keys, Some(&h.meta)) };
    Info {
        family,
        sub: if family == SDXL {
            sub_of(&h.meta)
        } else {
            None
        },
        ltx: family == OTHER && !h.meta.ic_lora && is_ltx_keys(&h.keys),
        h3: family == OTHER && is_h3_keys(&h.keys),
    }
}

pub(super) fn cached(path: &Path) -> Info {
    if !is_safetensors(path) && !is_gguf(path) {
        return NO_INFO;
    }
    let Ok(mtime) = path.metadata().and_then(|m| m.modified()) else {
        return NO_INFO;
    };
    let key = (path.to_path_buf(), mtime);
    if let Some(i) = cache().get_or_insert_with(HashMap::new).get(&key) {
        return *i;
    }
    let info = info_of(path); // 讀檔不要拿著鎖
    cache().get_or_insert_with(HashMap::new).insert(key, info);
    info
}

// ---------------------------------------------------------------- 對外
/// 已經讀好的權重名稱（model_dirs 判斷分類時順便判斷家族）。只看權重名稱，沒有 metadata 可以補；
/// 要讓 metadata 也參與，請改用 [`detect`]（讀檔頭、有快取）
pub fn detect_keys(keys: &[String]) -> &'static str {
    classify(keys)
}

/// 這些權重名稱是不是影片模型（Wan 2.x、LTX-Video／LTX-2）。生圖站不認它們（家族是 other），
/// 但 model_dirs 判斷分類時要知道它是「主模型」，不是看不出來
pub fn is_video_keys(keys: &[String]) -> bool {
    Probe::new(keys).is_video()
}

/// 這個檔（.safetensors、.sft、.gguf）是不是影片模型：讀檔頭的權重名稱。model_dirs 分類 GGUF 時用
/// （GGUF 的 general.architecture 各家轉檔工具寫法不一，H3 的不在已知清單裡）
pub fn is_video_file(path: &Path) -> bool {
    read_header(path).is_ok_and(|h| is_video_keys(&h.keys))
}

/// 這些權重名稱是不是 LTX（影片 LoRA 下拉只列這種）
pub fn is_ltx_keys(keys: &[String]) -> bool {
    Probe::new(keys).is_ltx()
}

/// 這些權重名稱是不是 MiniMax H3（H3 影片台的模型、LoRA 選單靠它認，不靠檔名）
pub fn is_h3_keys(keys: &[String]) -> bool {
    Probe::new(keys).is_h3()
}

/// 檔案屬於哪個家族：anima／qwen21／moss／sdxl／sd15／flux／sd3／other。
/// 看 .safetensors、.sft 的檔頭或 .gguf 的張量名稱，不載入權重；結果依（路徑、修改時間）快取
pub fn detect(path: &Path) -> &'static str {
    cached(path).family
}

/// 這個檔是不是 MiniMax H3 影片模型／LoRA（看檔頭、有快取）
pub fn is_h3(path: &Path) -> bool {
    cached(path).h3
}

/// SDXL 微調的子標籤："Pony"、"Illustrious"、"NoobAI"、"Animagine"。
/// 只在 [`detect`] 是 sdxl、而且檔頭 metadata 看得出來時才有（看不出來很正常，不要當必要條件）
pub fn sublabel(path: &Path) -> Option<&'static str> {
    cached(path).sub
}

/// ComfyUI 回傳的相對名稱（可能含子資料夾，用 / 或 \）→ 實際檔案路徑
pub fn resolve(roots: &[PathBuf], name: &str) -> Option<PathBuf> {
    let rel: PathBuf = name.split(['/', '\\']).collect();
    roots.iter().map(|r| r.join(&rel)).find(|p| p.exists())
}

/// 生圖前檢查：選了模型、卻在所有模型資料夾都找不到這個檔 → 給畫面看的說明（不要讓 family_of 猜成 other、用錯流程）
pub fn missing_model(roots: &[PathBuf], name: &str) -> Option<String> {
    (!name.is_empty() && resolve(roots, name).is_none()).then(|| {
        format!("找不到模型檔「{name}」：ComfyUI 的模型資料夾裡沒有這個檔。剛開站的話等幾秒再按一次；還是不行就到模型選單重選一次，或確認檔案還在")
    })
}

pub fn family_of(roots: &[PathBuf], name: &str) -> &'static str {
    resolve(roots, name).map(|p| detect(&p)).unwrap_or(OTHER)
}

/// 僅限遠端 ComfyUI 節點、且本機沒有同名檔案可讀檔頭時的檔名推測（盡量精準、寧缺勿濫）。
pub fn family_from_name(name: &str) -> &'static str {
    let b = name.replace('\\', "/").to_lowercase();
    if b.contains("minimax") && (b.contains("image") || b.contains("mmimage")) {
        MMIMG
    } else if b.contains("moss") {
        MOSS
    } else if b.contains("qwen") && (b.contains("2.1") || b.contains("2_1") || b.contains("21") || b.contains("image_2") || b.contains("image-2")) {
        QWEN21
    } else if b.contains("krea2") || b.contains("krea_2") || b.contains("krea-2") || b.contains("krea 2") {
        KREA2
    } else if b.contains("anima") {
        ANIMA
    } else if b.contains("sdxl") || b.contains("pony") || b.contains("illustrious") || b.contains("noobai") || b.contains("animagine") {
        SDXL
    } else if b.contains("flux") {
        FLUX
    } else if b.contains("sd3") {
        SD3
    } else if b.contains("sd15") || b.contains("sd1.5") || b.contains("sd_1.5") {
        SD15
    } else {
        OTHER
    }
}

/// 遠端節點模型家族：本機剛好有同名檔時仍以檔頭為準，找不到才從遠端檔名推測
pub fn family_of_remote(roots: &[PathBuf], name: &str) -> &'static str {
    if is_gguf(name) {
        // GGUF 同時裝得下文字、影片與圖片模型。讀得到檔頭時連 other 都要採信。
        if let Some(path) = resolve(roots, name) {
            return detect(&path);
        }
        // 只有遠端檔名可參考。限制 Anima 的字界，避免 Animagine、animation；
        // Qwen-Image 要明確寫 2.1，不能把 2509、2512 或 Qwen3 當成 2.1。
        let lower = name.to_lowercase();
        let words: Vec<_> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
        if words.iter().any(|w| matches!(*w, "llm" | "llama" | "mmproj" | "clip" | "vae" | "wan" | "ltx" | "ltxv" | "sdxl" | "animagine" | "flux" | "video")) {
            return OTHER;
        }
        if lower.contains("qwen") {
            let tokens = words.join("-");
            return if tokens.contains("qwen-image-2-1-") || tokens.contains("qwen-image-21-") || tokens.contains("qwen21-") {
                QWEN21
            } else {
                OTHER
            };
        }
        return match family_from_name(name) {
            ANIMA if !words.contains(&"anima") => OTHER,
            family => family,
        };
    }
    match family_of(roots, name) {
        OTHER => family_from_name(name),
        f => f,
    }
}

/// 遠端節點 LoRA 家族：本機檔頭 → lora_meta base_model → 子資料夾／檔名推測
pub fn lora_family_remote(roots: &[PathBuf], name: &str, meta: Option<&serde_json::Value>) -> &'static str {
    match lora_family(roots, name, meta) {
        OTHER => family_from_name(name),
        f => f,
    }
}

/// Civitai 寫的底模（baseModel，例如 "Anima"、"MOSS Image"）對到內建家族；
/// "Qwen" 不寫 2.1 的是第一代 Qwen-Image，架構不同，不猜
pub fn from_base_model(base: &str) -> Option<&'static str> {
    let b = base.to_lowercase();
    if b.contains("minimax") && b.contains("image") {
        Some(MMIMG) // 要排在前面：H3 影片寫 "MiniMax H3"，圖片版多一個 Image
    } else if b.contains("anima") {
        Some(ANIMA)
    } else if b.contains("moss") {
        Some(MOSS)
    } else if b.contains("krea 2") || b.contains("krea2") || b.contains("krea-2") {
        Some(KREA2)
    } else if b.contains("qwen") && b.contains("2.1") {
        Some(QWEN21)
    } else if b.contains("sdxl") || b.contains("pony") || b.contains("illustrious") || b.contains("noobai") {
        // C 站寫 "SDXL 1.0"、"Pony"、"Illustrious"、"NoobAI"（Flux.1 Krea、SD 1.5 都不含這些字）
        Some(SDXL)
    } else {
        None
    }
}

/// LoRA 的家族：先看檔頭；認不出來（other）才用 Civitai 資料（lora_meta）寫的底模補。
/// 2026-10-28：使用者回報新格式的 MOSS LoRA 被判成 other，選單選不到、生成時被略過
pub fn lora_family(roots: &[PathBuf], name: &str, meta: Option<&serde_json::Value>) -> &'static str {
    match family_of(roots, name) {
        OTHER => meta
            .and_then(|m| m.get("base_model"))
            .and_then(serde_json::Value::as_str)
            .and_then(from_base_model)
            .unwrap_or(OTHER),
        f => f,
    }
}

/// 這個名稱的檔案是不是 LTX 影片模型／LoRA（看檔頭、有快取）
pub fn is_ltx_of(roots: &[PathBuf], name: &str) -> bool {
    resolve(roots, name).is_some_and(|p| cached(&p).ltx)
}

/// 這個名稱的檔案是不是 MiniMax H3 影片模型／LoRA（看檔頭、有快取；.safetensors 和 .gguf 都認）。
/// 2026-11-10：H3 影片台以前只列檔名有 h3／10eros／minimax 的，下載中心抓回來、檔名沒寫這些字的 H3 模型和 LoRA 永遠選不到
pub fn is_h3_of(roots: &[PathBuf], name: &str) -> bool {
    resolve(roots, name).is_some_and(|p| cached(&p).h3)
}

/// 同 [`family_of`]，回子標籤
pub fn sublabel_of(roots: &[PathBuf], name: &str) -> Option<&'static str> {
    resolve(roots, name).and_then(|p| sublabel(&p))
}
