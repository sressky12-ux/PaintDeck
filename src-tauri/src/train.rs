//! 訓練台（煉 LoRA）的純邏輯：專案檔、家族表、參數計算、訓練圖整理、描述處理、ai-toolkit 設定檔、C 站請求內容。
//! HTTP 與背景工作在 server\api_train.rs。設計：design\訓練台_設計.md。
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const KINDS: [&str; 3] = ["style", "character", "concept"];
/// 訓練圖縮到大約這個像素數（1024×1024）
pub const TARGET_PX: u64 = 1_048_576;
/// 原圖超過這個像素數不收（解碼會吃掉幾百 MB 記憶體）
pub const MAX_SRC_PX: u64 = 50_000_000;
/// 原圖小於這個像素數算「偏小」
const SMALL_PX: u64 = 500_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Caption {
    /// Danbooru tag（Anima、SDXL）
    Tags,
    /// 英文句子（Qwen、MOSS、Krea 2、H3）
    Sentence,
}

/// 一個可以煉 LoRA 的模型家族。數字出處：ai-toolkit 介面的預設值（extensions_built_in\diffusion_models\ui.tsx，
/// commit 9ab33b1）＋使用者自己煉過的紀錄（設計稿第 5 節）。
pub struct Fam {
    pub id: &'static str,
    pub label: &'static str,
    pub caption: Caption,
    /// ai-toolkit 的 model.arch
    pub arch: &'static str,
    /// 訓練用的底模（Hugging Face repo；SDXL 會換成使用者自己的 checkpoint）
    pub base_hint: &'static str,
    /// 給人看的一句話：為什麼用這顆底模
    pub base_note: &'static str,
    pub rank: u32,
    pub lr: f64,
    pub res: [u32; 2],
    /// 本機至少要多少顯存才讓選
    pub min_vram_gb: f64,
    /// C 站訓練 API 的 ecosystem
    pub civitai: Option<&'static str>,
    /// 魔塔訓練頁的底模代號
    pub modelscope: Option<&'static str>,
    /// 煉好的 LoRA 放 loras 底下哪個資料夾（跟下載中心 civitai::base_subdir 同一套）
    pub lora_sub: &'static str,
    pub video: bool,
    /// (qtype, qtype_te)：這個家族預設要量化才塞得進顯卡
    pub quant: Option<(&'static str, &'static str)>,
    pub timestep: Option<&'static str>,
    /// Turbo 模型用的 training adapter
    pub adapter: Option<&'static str>,
    pub sample_cfg: f64,
    pub sample_steps: u32,
    /// model.model_kwargs 底下的幾行（已經是 YAML）
    pub model_kwargs: &'static [&'static str],
    /// network.network_kwargs.ignore_if_contains
    pub ignore: &'static [&'static str],
    /// 底模在 Hugging Face 要先按同意才能下載的話，放那一頁的網址
    pub gate: Option<&'static str>,
    /// 24GB 級雲端顯卡上每一步大概幾秒（估價用，粗估）
    pub sec_per_step: f64,
}

pub const FAMS: &[Fam] = &[
    Fam {
        id: "anima",
        label: "Anima（動漫）",
        caption: Caption::Tags,
        arch: "anima",
        base_hint: "circlestone-labs/Anima-Base-v1.0-Diffusers",
        base_note: "在 Anima Base 上煉，Turbo 上一樣能用",
        rank: 32,
        lr: 1e-4,
        res: [768, 1024],
        min_vram_gb: 10.0,
        civitai: Some("anima"),
        modelscope: None,
        lora_sub: "",
        video: false,
        quant: None,
        timestep: Some("weighted"),
        adapter: None,
        sample_cfg: 4.0,
        sample_steps: 25,
        model_kwargs: &[],
        ignore: &[],
        gate: None,
        sec_per_step: 1.2,
    },
    Fam {
        id: "sdxl",
        label: "SDXL 系（Illustrious、NoobAI、Pony…）",
        caption: Caption::Tags,
        arch: "sdxl",
        base_hint: "stabilityai/stable-diffusion-xl-base-1.0",
        base_note: "用你自己的 SDXL 整包模型當底模，煉出來最合那一系",
        rank: 16,
        lr: 1e-4,
        res: [768, 1024],
        min_vram_gb: 8.0,
        civitai: Some("sdxl"),
        modelscope: None,
        lora_sub: "sdxl",
        video: false,
        quant: None,
        timestep: None,
        adapter: None,
        sample_cfg: 6.0,
        sample_steps: 20,
        model_kwargs: &[],
        ignore: &[],
        gate: None,
        sec_per_step: 0.8,
    },
    Fam {
        id: "qwen21",
        label: "Qwen 2.1（寫實／通用）",
        caption: Caption::Sentence,
        arch: "qwen_image_2",
        base_hint: "Comfy-Org/Qwen-Image-2.1/diffusion_models/qwen_image_2.1_turbo_int8_convrot.safetensors",
        base_note: "Turbo 版＋training adapter，煉出來直接配 8 步用",
        rank: 32,
        lr: 1e-4,
        res: [768, 1024],
        min_vram_gb: 16.0,
        civitai: Some("qwen21"),
        modelscope: Some("QWEN_IMAGE_2_1"),
        lora_sub: "qwen21",
        video: false,
        quant: Some(("convrot8", "convrot8")),
        timestep: Some("shift"),
        adapter: Some("ostris/qwen_image_2_turbo_training_adapter/qwen_image_2_turbo_training_adapter_v1.safetensors"),
        sample_cfg: 1.0,
        sample_steps: 8,
        model_kwargs: &["turbo: true", "rgba: false"],
        ignore: &[],
        gate: None,
        sec_per_step: 3.5,
    },
    Fam {
        id: "moss",
        label: "MOSS-Image",
        caption: Caption::Sentence,
        arch: "moss_image",
        base_hint: "OpenMOSS-Team/MOSS-Image-Base",
        base_note: "在 MOSS Base 上煉，SFT 和 Base 都能用",
        rank: 32,
        lr: 1e-4,
        res: [768, 1024],
        min_vram_gb: 16.0,
        civitai: Some("mossImage"),
        modelscope: Some("MOSS_IMAGE_SFT"),
        lora_sub: "moss",
        video: false,
        quant: Some(("convrot8", "convrot8")),
        timestep: Some("shift"),
        adapter: None,
        sample_cfg: 3.0,
        sample_steps: 30,
        model_kwargs: &["uncond_skip_layers: [ 22 ]"],
        ignore: &["layers.22."],
        gate: None,
        sec_per_step: 3.0,
    },
    Fam {
        id: "krea2",
        label: "Krea 2",
        caption: Caption::Sentence,
        arch: "krea2",
        base_hint: "krea/Krea-2-Raw",
        base_note: "官方建議在 Raw 上煉、套到 Turbo 用",
        rank: 32,
        lr: 1e-4,
        res: [768, 1024],
        min_vram_gb: 16.0,
        civitai: Some("krea2"),
        modelscope: Some("KREA_2"),
        lora_sub: "krea2",
        video: false,
        quant: Some(("qfloat8", "qfloat8")),
        timestep: Some("linear"),
        adapter: None,
        sample_cfg: 4.0,
        sample_steps: 25,
        model_kwargs: &[],
        ignore: &[],
        gate: Some("https://huggingface.co/krea/Krea-2-Raw"),
        sec_per_step: 3.0,
    },
    Fam {
        id: "h3",
        label: "MiniMax H3（影片）",
        caption: Caption::Sentence,
        arch: "minimax_h3",
        base_hint: "Comfy-Org/MiniMax-H3",
        base_note: "配 H3 的 training adapter 煉，訓練素材是影片（會帶聲音）",
        rank: 16,
        lr: 1e-4,
        res: [512, 768],
        min_vram_gb: 24.0,
        civitai: Some("minimaxh3"),
        modelscope: None,
        lora_sub: "other\\minimax_h3_aab83455",
        video: true,
        quant: Some(("convrot8", "nvfp4")),
        timestep: Some("shift"),
        adapter: Some("ostris/minimax_h3_training_adapter/minimax_h3_training_adapter_v3.safetensors"),
        sample_cfg: 1.0,
        sample_steps: 28,
        model_kwargs: &[],
        ignore: &["adaln_proj"],
        gate: None,
        sec_per_step: 8.0,
    },
];

pub fn fam(id: &str) -> Option<&'static Fam> {
    FAMS.iter().find(|f| f.id == id)
}

/// 專案代號：t ＋ 12 位小寫十六進位（同時擋掉路徑穿越）
pub fn id_ok(id: &str) -> bool {
    id.len() == 13 && id.starts_with('t') && id[1..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn new_id() -> String {
    format!("t{:012x}", rand::random_range(0..(1u64 << 48)))
}

/// 觸發詞只收英數、底線、連字號，2～32 字（逗號、引號、換行會弄壞描述檔和設定檔）
pub fn trigger_ok(s: &str) -> bool {
    (2..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// 自動給一個不容易撞到常用字的觸發詞：名字裡的英數＋兩個子音＋種類字尾
pub fn suggest_trigger(name: &str, kind: &str, salt: u32) -> String {
    const CONS: &[u8] = b"bcdfghjkmnpqrtvwxz";
    let mut base: String = name.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).take(12).collect();
    if base.len() < 2 {
        base = "lora".into();
    }
    let n = CONS.len() as u32;
    let tail = match kind {
        "character" => "chr",
        "concept" => "cpt",
        _ => "style",
    };
    format!("{base}{}{}{tail}", CONS[(salt % n) as usize] as char, CONS[((salt / n) % n) as usize] as char)
}

pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "character" => "角色",
        "concept" => "概念／服裝／物件",
        _ => "畫風",
    }
}

pub fn new_project(name: &str, kind: &str, family: &str, trigger: &str) -> Result<Value, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err("專案名字要 1～60 個字".into());
    }
    if !KINDS.contains(&kind) {
        return Err("煉什麼只能選畫風、角色、概念".into());
    }
    let f = fam(family).ok_or("沒有這個模型家族")?;
    if !trigger_ok(trigger) {
        return Err("觸發詞只能用英文、數字、底線、連字號，2～32 個字".into());
    }
    let now = chrono::Utc::now().timestamp();
    let mut project = json!({
        "id": new_id(),
        "name": name,
        "kind": kind,
        "family": f.id,
        "media": if f.video { "video" } else { "image" },
        "trigger": trigger,
        "created": now,
        "updated": now,
        "images": [],
        "level": "std",
        "params": null,
        "samples": [],
        "run": null,
        "adopted": null,
    });
    if f.id == "moss" {
        project["engine"] = json!("kohakumoss");
    }
    Ok(project)
}

pub fn dir(data: &Path) -> PathBuf {
    data.join("train")
}

pub fn load(dir: &Path, id: &str) -> Result<Value, String> {
    if !id_ok(id) {
        return Err("專案代號不對".into());
    }
    let raw = std::fs::read(dir.join(id).join("project.json")).map_err(|_| "找不到這個訓練專案".to_string())?;
    serde_json::from_slice(&raw).map_err(|e| format!("專案檔壞了：{e}"))
}

pub fn save(dir: &Path, p: &Value) -> Result<(), String> {
    let id = p.get("id").and_then(Value::as_str).filter(|i| id_ok(i)).ok_or("專案代號不對")?;
    crate::director::write_atomic(&dir.join(id).join("project.json"), p).map_err(|e| format!("專案存不進去：{e}"))
}

/// 全部專案，新的在前
pub fn list(dir: &Path) -> Vec<Value> {
    let mut out: Vec<Value> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| load(dir, &e.file_name().to_string_lossy()).ok())
        .collect();
    out.sort_by_key(|p| std::cmp::Reverse(p.get("created").and_then(Value::as_i64).unwrap_or(0)));
    out
}

mod dataset;
pub use dataset::{auto_params, dataset_report, dhash, drop_tags, fit_size, fixed_traits, import_image, near_dupes, sample_prompts, style_noise, with_trigger};
mod configs;
pub use configs::{HEAL_FILE, HEAL_SHA256, HEAL_SIZE, HEAL_URL, KOHAKU_COMMIT, KohakuPaths, epoch_title, job_name, kohaku_auto_params, kohaku_configs, kohaku_epoch_names, kohaku_vram_layer, lora_name, py_str, saved_lora_name, toolkit_config};
pub(crate) use configs::{kohaku_grad_acc, kohaku_save_summary, kohaku_saves};
mod artifacts;
pub use artifacts::{CUDA_GATE, TOOLKIT_COMMIT, TOOLKIT_IMAGE, TOOLKIT_VERSION, boot_script, caption_system, civitai_body, compare_block, compare_jobs, epoch_names, estimate, execution_summary, fix_stale, image_boot_script, sample_step, tags_caption, watermark_tags};

#[cfg(test)]
mod tests;
