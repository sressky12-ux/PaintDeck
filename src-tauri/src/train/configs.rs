//! ai-toolkit 與 KohakuMoss 訓練設定檔產生器。

use super::*;
use super::dataset::training_steps;

// ================================================================ ai-toolkit 設定檔

/// YAML 雙引號字串（跳脫 \ 和 "，換行壓成空白）
pub(super) fn yq(s: &str) -> String {
    let flat: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("\"{}\"", flat.replace('\\', "\\\\").replace('"', "\\\""))
}

pub(super) fn pnum(p: &Value, key: &str, default: f64) -> f64 {
    p.get("params").and_then(|x| x.get(key)).and_then(Value::as_f64).unwrap_or(default)
}

/// LoRA 的檔名＝觸發詞（只有英數、底線、連字號，放哪個系統都安全）
pub fn lora_name(p: &Value) -> &str {
    p.get("trigger").and_then(Value::as_str).filter(|t| trigger_ok(t)).unwrap_or("lora")
}

/// 產生 ai-toolkit 的訓練設定（YAML）。骨架照使用者煉 Qwen 2.1 用過的 jgdxstyle_qwen21.yaml。
pub fn toolkit_config(p: &Value, fam: &Fam, data_dir: &str, out_dir: &str, model: &str, vram_gb: f64) -> String {
    let steps = (pnum(p, "steps", 1000.0) as u64).max(1);
    let epochs = (pnum(p, "epochs", 5.0) as u64).max(1);
    // ai-toolkit 結束時另存成品，間隔向上取整，讓最後一版留給成品。
    let every = save_interval(steps, epochs);
    let rank = pnum(p, "rank", f64::from(fam.rank)) as u64;
    let alpha = pnum(p, "alpha", rank as f64) as u64;
    let res: Vec<String> = p
        .get("params")
        .and_then(|x| x.get("resolution"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_u64).map(|v| v.to_string()).collect())
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| fam.res.iter().map(u32::to_string).collect());
    let optimizer = p.get("params").and_then(|x| x.get("optimizer")).and_then(Value::as_str).unwrap_or("adamw8bit");
    let flip = p.get("params").and_then(|x| x.get("flip")).and_then(Value::as_bool).unwrap_or(false) && !fam.video;
    let low_vram = vram_gb < fam.min_vram_gb * 1.5;
    let sched = if fam.id == "sdxl" { "ddpm" } else { "flowmatch" };
    let side = if fam.video { 768 } else { 1024 };

    let mut y: Vec<String> = Vec::new();
    let mut add = |indent: usize, s: String| y.push(format!("{}{s}", " ".repeat(indent)));
    add(0, "---".into());
    add(0, "job: extension".into());
    add(0, "config:".into());
    add(2, format!("name: {}", yq(&job_name(p))));
    add(2, "process:".into());
    add(4, "- type: \"sd_trainer\"".into());
    add(6, format!("training_folder: {}", yq(out_dir)));
    add(6, "performance_log_every: 50".into());
    add(6, "device: cuda:0".into());
    add(6, "network:".into());
    add(8, "type: \"lora\"".into());
    add(8, format!("linear: {rank}"));
    add(8, format!("linear_alpha: {alpha}"));
    if let Some(prev) = p.get("params").and_then(|x| x.get("pretrained_lora_path")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        add(8, format!("pretrained_lora_path: {}", yq(prev)));
    }
    if !fam.ignore.is_empty() {
        add(8, "network_kwargs:".into());
        add(10, "ignore_if_contains:".into());
        for i in fam.ignore {
            add(12, format!("- {}", yq(i)));
        }
    }
    add(6, "save:".into());
    add(8, "dtype: float16".into());
    add(8, format!("save_every: {every}"));
    add(8, format!("max_step_saves_to_keep: {epochs}"));
    add(6, "datasets:".into());
    add(8, format!("- folder_path: {}", yq(data_dir)));
    add(10, "caption_ext: \"txt\"".into());
    add(10, format!("caption_dropout_rate: {}", pnum(p, "caption_dropout", 0.05)));
    add(10, "shuffle_tokens: false".into());
    add(10, "cache_latents_to_disk: true".into());
    add(10, format!("resolution: [ {} ]", res.join(", ")));
    if flip {
        add(10, "flip_x: true".into());
    }
    if fam.video {
        add(10, "num_frames: 39".into());
        add(10, "fps: 24".into());
        add(10, "auto_frame_count: true".into());
        add(10, "do_audio: true".into());
        add(10, "do_i2v: false".into());
    }
    add(6, "train:".into());
    add(8, format!("batch_size: {}", (pnum(p, "batch", 1.0) as u64).max(1)));
    add(8, format!("steps: {steps}"));
    add(8, "gradient_accumulation: 1".into());
    add(8, "train_unet: true".into());
    add(8, "train_text_encoder: false".into());
    add(8, "gradient_checkpointing: true".into());
    add(8, format!("noise_scheduler: {}", yq(sched)));
    if let Some(t) = fam.timestep {
        add(8, format!("timestep_type: {}", yq(t)));
    }
    add(8, format!("optimizer: {}", yq(optimizer)));
    add(8, format!("lr: {}", pnum(p, "lr", fam.lr)));
    add(8, "dtype: bf16".into());
    // 還沒開始煉的那張樣張不用畫：8GB 顯卡上光這一張就要等十分鐘，而且它只是底模本來的樣子
    add(8, "skip_first_sample: true".into());
    if fam.quant.is_some() {
        add(8, "cache_text_embeddings: true".into());
    }
    if fam.video {
        add(8, "audio_loss_multiplier: 1.0".into());
    }
    add(6, "model:".into());
    add(8, format!("name_or_path: {}", yq(model)));
    add(8, format!("arch: {}", yq(fam.arch)));
    if let Some(a) = fam.adapter {
        add(8, format!("assistant_lora_path: {}", yq(a)));
    }
    if !fam.model_kwargs.is_empty() {
        add(8, "model_kwargs:".into());
        for k in fam.model_kwargs {
            add(10, (*k).to_string());
        }
    }
    if let Some((q, qte)) = fam.quant {
        add(8, "quantize: true".into());
        add(8, format!("qtype: {}", yq(q)));
        add(8, "quantize_te: true".into());
        add(8, format!("qtype_te: {}", yq(qte)));
    }
    add(8, format!("low_vram: {low_vram}"));
    add(6, "sample:".into());
    add(8, format!("sampler: {}", yq(sched)));
    add(8, format!("sample_every: {every}"));
    add(8, format!("width: {side}"));
    add(8, format!("height: {side}"));
    add(8, "prompts:".into());
    for s in p.get("samples").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).filter(|s| !s.trim().is_empty()) {
        add(10, format!("- {}", yq(s.trim())));
    }
    add(8, "neg: \"\"".into());
    add(8, "seed: 42".into());
    add(8, "walk_seed: false".into());
    add(8, format!("guidance_scale: {}", fam.sample_cfg));
    add(8, format!("sample_steps: {}", fam.sample_steps));
    if fam.video {
        add(8, "num_frames: 49".into());
        add(8, "fps: 24".into());
    }
    add(0, "meta:".into());
    add(2, "name: \"[name]\"".into());
    add(2, "version: '1.0'".into());
    y.join("\n") + "\n"
}

// ================================================================ KohakuMoss

pub const KOHAKU_COMMIT: &str = "78416a26f947ea075feb1c4d48db5f069d515c02";
pub const HEAL_FILE: &str = "moss_image_heal_int8_convrot.safetensors";
pub const HEAL_URL: &str = "https://huggingface.co/KBlueLeaf/MOSS-Image-heal/resolve/main/comfyui/moss_image_heal_int8_convrot.safetensors";
pub const HEAL_SIZE: u64 = 5_413_698_934;
pub const HEAL_SHA256: &str = "a844ae30c48792c42e19ac0d130691f373ee8d901d7c3868d9a82d881fd4b2c8";

pub(super) const KOHAKU_DEFAULT_SAVES: u64 = 4;

pub(crate) fn kohaku_grad_acc(params: &Value) -> u64 {
    kohaku_bounded_int(&params["grad_acc"], 1, 8)
}

pub(crate) fn kohaku_saves(params: &Value) -> u64 {
    kohaku_bounded_int(&params["saves"], KOHAKU_DEFAULT_SAVES, 20)
}

pub(super) fn kohaku_bounded_int(value: &Value, default: u64, max: u64) -> u64 {
    value.as_u64().map(|n| n.clamp(1, max))
        .or_else(|| value.as_i64().map(|_| 1))
        .unwrap_or(default)
}

pub(super) fn save_interval(steps: u64, saves: u64) -> u64 {
    steps.div_ceil(saves).max(1)
}

pub(crate) fn kohaku_save_summary(steps: u64, saves: u64) -> String {
    let every = save_interval(steps, saves);
    // 引擎會在最後一步補存剩下不足一個間隔的步數。
    format!("每 {every} 步存一版，共 {} 版", steps.div_ceil(every))
}

pub fn kohaku_auto_params(kind: &str, images: usize, level: &str) -> Value {
    let (steps, mut why) = training_steps(images, level, 16.0, "張", 400.0, 2000.0);
    let saves = if level == "smoke" { 1 } else { KOHAKU_DEFAULT_SAVES };
    why.push('；');
    why.push_str(&kohaku_save_summary(steps, saves));
    if kind != "character" {
        why.push_str("（預設值還沒實測）");
    }
    json!({
        "steps": steps, "saves": saves, "grad_acc": 1, "dim": 16, "alpha": 16, "lr": 0.0001,
        "schedule": "cosine", "warmup": 50, "caption_mix": false,
        "base": HEAL_FILE, "vram": "auto", "flip": kind != "character", "loss_mask": false, "why": why,
    })
}

/// 6 GB 檔位還沒實測。8 GB 卡直接用 12g 檔：RTX 3070 實測（2026-12-04，187 張 1344×704）
/// 8g 6.93 s/step、12g 5.92 s/step，峰值只多 0.3 GB（2.67 GB）；開煉前本來就會叫 ComfyUI 放顯存。
/// 8g 檔仍可在參數頁手動選。
pub fn kohaku_vram_layer(vram_gb: f64) -> &'static str {
    if vram_gb <= 7.0 {
        "vram_6g"
    } else if vram_gb <= 14.0 {
        "vram_12g"
    } else if vram_gb <= 20.0 {
        "vram_16g"
    } else {
        "vram_24g"
    }
}

pub struct KohakuPaths {
    pub repo: String,
    pub weights_root: String,
    pub data_dir: String,
    pub cache_dir: String,
    pub out_dir: String,
    pub run_name: String,
    pub resume: String,
    pub vram_gb: f64,
}

/// Python 雙引號字串常值，保留中文與路徑分隔符號。
pub fn py_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 依序回傳同一工作資料夾的 data.py、train.py 內容。
pub fn kohaku_configs(p: &Value, k: &KohakuPaths) -> (String, String) {
    let kind = p["kind"].as_str().unwrap_or("style");
    let images = p["images"].as_array().map(Vec::len)
        .unwrap_or_else(|| p["image_count"].as_u64().unwrap_or(0) as usize);
    let defaults = kohaku_auto_params(kind, images, p["level"].as_str().unwrap_or("std"));
    let params = &p["kohaku_params"];
    let uint = |key: &str| params[key].as_u64().unwrap_or_else(|| defaults[key].as_u64().unwrap());
    let float = |key: &str| params[key].as_f64().unwrap_or_else(|| defaults[key].as_f64().unwrap());
    let steps = uint("steps");
    let warmup = uint("warmup").min(steps.saturating_sub(1));
    let schedule = if params["schedule"] == "constant" {
        format!(r#"{{"mode": "constant", "warmup": {warmup}, "end": -1}}"#)
    } else {
        format!(r#"{{"mode": "cosine", "warmup": {warmup}, "end": -1, "min_value": 0.1}}"#)
    };
    let grad_acc = kohaku_grad_acc(params);
    let save_every = save_interval(steps, kohaku_saves(params));
    let flip = params["flip"].as_bool().unwrap_or_else(|| defaults["flip"].as_bool().unwrap());
    let base = params["base"].as_str().unwrap_or(HEAL_FILE);
    let filename = base.rsplit(['/', '\\']).next().unwrap_or(base);
    let transformer = filename.strip_suffix(".safetensors").unwrap_or(filename);
    let vram = match params["vram"].as_str() {
        Some(v @ ("vram_6g" | "vram_8g" | "vram_12g" | "vram_16g" | "vram_24g")) => v,
        _ => kohaku_vram_layer(k.vram_gb),
    };

    // 小幫手把設定寫在工作資料夾；引擎的五層設定要從 repo 的絕對路徑載入。
    let repo = k.repo.trim_end_matches(['/', '\\']);
    let mut train = String::from("from kohakuengine import use_config\n\n");
    let vram_path = format!("vram/{vram}.py");
    for layer in ["_base/base_lora.py", "algo/algo_lora.py", "data/data_folder_nl.py", &vram_path, "precision/precision_bf16.py"] {
        train.push_str(&format!("use_config({})\n", py_str(&format!("{repo}/configs/moss/{layer}"))));
    }
    let weights = py_str(&k.weights_root);
    let mask_source = if params["loss_mask"] == true { ", \"loss_mask\": True" } else { "" };
    let caption_source = if params["caption_mix"] == true { ", \"caption_mix\": True" } else { "" };
    train.push_str(&format!(r#"
WEIGHTS = {weights}
TRANSFORMER = {transformer}
DATASETS = [{{"source": "folder", "path": {data_dir}, "txt_as": "nl"{mask_source}{caption_source}}}]
CACHE_DIR = {cache_dir}
FLIP = {flip}
STEPS = {steps}
GRAD_ACC = {grad_acc}
DIM = {dim}
ALPHA = {alpha:?}
LR = {lr}
SCHEDULE = {schedule}
TIMESTEP_KWARGS = {{"mu": -1.09, "s": 0.95, "shift": 1.0, "cutoff": 0.95, "uniform_mix": 0.01}}
PRESET = {{"target_name": [r"layers\.(?!22\.)\d+\.proj\.(q|k|v|o)$", r"layers\.(?!22\.)\d+\.proj\.(ffn_up_gate|ffn_down)$"]}}
SAVE_EVERY = {save_every}
SAVE_MINUTES = 0
KEEP_LAST = 20
SAMPLE_EVERY = 0
SAVE_FORMAT = "comfy"
OUTPUT_DIR = {out_dir}
RUN_NAME = {run_name}
"#,
        transformer = py_str(transformer), data_dir = py_str(&k.data_dir), cache_dir = py_str(&k.cache_dir),
        flip = if flip { "True" } else { "False" }, dim = uint("dim"), alpha = float("alpha"), lr = float("lr"),
        out_dir = py_str(&k.out_dir), run_name = py_str(&k.run_name),
    ));
    if params["loss_mask"] == true {
        train.push_str("LOSS = \"masked_mse\"\n");
    }
    if params["caption_mix"] == true {
        train.push_str("TEXT_DROP = 0.0\n");
    }
    if !k.resume.is_empty() {
        train.push_str(&format!("RESUME = {}\n", py_str(&k.resume)));
    }

    let data = format!(r#"from kohakuengine import use_config

use_config("train.py")
TEXT_ENCODER = "kohakumoss.encoders.text_encoder"
TEXT_ENCODER_KWARGS = {{"path": {weights}, "device": "cuda"}}
IMAGE_ENCODER = "kohakumoss.encoders.vae_encoder"
IMAGE_ENCODER_KWARGS = {{"path": {weights}, "device": "cuda"}}
"#);
    (data, train)
}

/// 從 checkpoint 的 ComfyUI 匯出檔認版本，略過 run 根目錄的最終匯出。
pub fn kohaku_epoch_names(files: &[String]) -> Vec<(u32, u64, String)> {
    let mut found: Vec<(u64, &String)> = files.iter().filter_map(|file| {
        let mut parts = file.rsplit('/');
        parts.next()?.strip_suffix("-comfy.safetensors")?;
        if parts.next()? != "export" {
            return None;
        }
        let step = parts.next()?.strip_prefix("step_")?;
        if parts.next()? != "checkpoints" || step.len() != 8 || !step.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some((step.parse().ok()?, file))
    }).collect();
    found.sort();
    found.into_iter().enumerate().map(|(i, (step, file))| (i as u32 + 1, step, file.clone())).collect()
}

/// 訓練機上這一輪的工作名稱（ai-toolkit 的 name＝輸出資料夾，KohakuMoss 的 run 資料夾也是這個格式）：專案代號＋輪次。
/// 觸發詞相同的兩個專案、同一專案的兩輪各有自己的資料夾，ai-toolkit 不會把別人的存檔當成自己的接著煉。
/// 沒有輪次的舊紀錄（升級前送出、還沒收完的遠端訓練）沿用觸發詞，才接得回去
pub fn job_name(p: &Value) -> String {
    match (p["id"].as_str().filter(|id| id_ok(id)), p["run"]["run_no"].as_u64()) {
        (Some(id), Some(n)) => format!("{id}_r{n}"),
        _ => lora_name(p).to_owned(),
    }
}

/// 收回本機的 LoRA 名字（資料夾＋檔名前綴）：觸發詞_專案短碼_r輪次，例如 xkchr_97e4fa_r2。
/// 觸發詞只管提示詞怎麼叫它；檔名帶專案和輪次，兩個專案用同一個觸發詞也不會互相覆蓋
pub fn saved_lora_name(p: &Value, run_no: u32) -> String {
    let trigger = lora_name(p);
    match p["id"].as_str().filter(|id| id_ok(id)) {
        Some(id) => format!("{trigger}_{}_r{}", &id[1..7], run_no.max(1)),
        None => trigger.to_owned(),
    }
}

/// LoRA 庫顯示的名字：專案名＋第幾輪＋第幾版
pub fn epoch_title(p: &Value, n: u64) -> String {
    let name = p["name"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| lora_name(p));
    match p["run"]["run_no"].as_u64().filter(|r| *r > 1) {
        Some(r) => format!("{name}（第 {r} 輪・第 {n} 版）"),
        None => format!("{name}（第 {n} 版）"),
    }
}
