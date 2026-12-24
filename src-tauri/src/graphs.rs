//! 把生成參數組成 ComfyUI API 節點圖（POST /prompt 的 "prompt" 欄位）。逐行對照舊版 anima_ui/app/graphs.py：
//! 同樣的參數必須產生完全一樣的節點圖（tests/golden_graphs.rs 拿 Python 版的輸出比對）。
//!
//! 五種模式：txt2img、img2img、inpaint、multiref（Qwen 2.1 限定）、upscale。
//! 兩個家族：anima（CLIPTextEncode＋qwen_image_vae，可用 LLLite、Turbo LoRA）、
//!           qwen21（TextEncodeQwenImage21＋2.1 專用 VAE；圖生圖把輸入圖當參考圖）、
//!           moss（MOSS-Image：moss_image 文字編碼器＋FLUX.2 VAE、AuraFlow 位移、跳第 22 層）、
//!           krea2（Krea 2：Qwen3-VL-4B 文字編碼器＋qwen_image_vae；照 ComfyUI 0.43 內建範本「Text to Image (Krea-2 Turbo)」）。
//! Qwen 2.1 在 2.0.19 拿掉、2.1.3 裝回（使用者要求），跟 MOSS 並存：選哪個模型就走哪一套。
//!
//! 跟 Python 對齊的細節：
//! - Python 的 round() 遇到 .5 取偶數 → f64::round_ties_even
//! - `{a|b}` 用 pyrandom（跟 random.Random(seed) 一致）
//! - 每個欄位的整數／小數型別照舊版（ComfyUI 驗證會看型別，golden test 也會比）
use crate::py::truthy;
use crate::pyrandom::PyRandom;
use serde_json::{json, Map, Value};
use std::path::Path;

/// 生成頁、外掛偵測與安裝提示必須同意目前節點可接收哪些 v4 參數。
pub(crate) fn moss_v4_available(node: &Value) -> bool {
    let opts = &node["input"]["optional"];
    ["mode", "character_strength", "style_strength", "style_share", "multi_character",
     "mix_roles", "reference_8"].iter().all(|key| opts[*key].is_array())
}

pub const CLIP: &str = "qwen_3_06b_base.safetensors";
pub const VAE: &str = "qwen_image_vae.safetensors";
pub const TURBO_LORA: &str = "anima-turbo-lora-v0.2.safetensors";
pub const QWEN21_TE: &str = "qwen3vl_8b_w4a8.safetensors";
pub const QWEN21_VAE: &str = "qwen_image_2.1_vae_bf16.safetensors";
pub const QWEN21_PIXELS: f64 = 1024.0 * 1024.0;
pub const DEPTH_MODEL: &str = "depth_anything_3_mono_large.safetensors";
/// 抽骨架（OpenPose／DWPose 格式，ComfyUI 原生 SDPose；Comfy-Org/SDPose，放 models\checkpoints）
pub const SDPOSE_CKPT: &str = "sdpose_wholebody_fp16.safetensors";
/// MOSS-Image（Comfy-Org/MOSS-Image 的 ComfyUI 版檔案）：Qwen3.5-9B 文字編碼器（w4a8）＋FLUX.2 VAE。
/// 官方建議：Euler、sgm_uniform、50 步、CFG 3、shift 5，負面那一路跳過第 22 層（SkipLayerGuidanceDiTSimple）。
/// ComfyUI 0.38 原本沒有 MOSS：D 槽與安裝精靈都補了官方 commit e087d8f 的 9 個檔（resources\extras\comfy_moss）
pub const MOSS_TE: &str = "qwen3.5_9b_w4a8_gptq.safetensors";
/// MOSS 省記憶體的 4B 文字編碼器（beycanai/Qwen-LM，Apache-2.0）＋把 4B 特徵換到 9B 空間的投影轉接器（models\moss_encoder_adapters\），
/// 由繪匣附帶的 ComfyUI 節點 AnimaMOSS4BCLIPLoader 載入（resources\extras\anima_moss_nodes）。設定 moss_te＝"4b" 才用
pub const MOSS_TE_4B: &str = "Qwen3.5-4B_int8_convrot.safetensors";
pub const MOSS_4B_ADAPTER: &str = "moss_qwen35_4b_to_9b_1600_train.safetensors";
pub const MOSS_VAE: &str = "flux2-vae.safetensors";
/// Krea 2（Comfy-Org/Krea-2 的 ComfyUI 版檔案，ComfyUI 0.43 內建支援）：Qwen3-VL-4B 文字編碼器（CLIPLoader type krea2）＋
/// 跟 Anima 同一顆 qwen_image_vae。官方 Turbo 範本：8 步、CFG 1、euler＋simple、負面＝ConditioningZeroOut（shift 1.15 是模型預設，不用另外接）
pub const MMIMG_MAX_REFS: usize = 16;
pub const MMIMG_DEFAULT_MODEL: &str = "minimax_h3_image_pruned_w4a8.safetensors";
pub const MMIMG_VAE: &str = "minimax_h3_image_vae_fp16.safetensors";
pub const KREA2_TE: &str = "qwen3vl_4b_int8_convrot.safetensors";

/// 依模型家族產生第 n 張參考圖的提示詞標記（Qwen 2.1 用 `<imageN>`，MiniMax H3 Image 用 `<Picture N>`）
pub fn ref_tag(family: &str, n: usize) -> String {
    if family == crate::families::MMIMG {
        format!("<Picture {n}>")
    } else {
        format!("<image{n}>")
    }
}

/// 把外部或使用者提示詞裡的 `<imageN>` 以及獨立的 `图N`/`圖N` 轉成 MiniMax H3 Image 的 `<Picture N>`。
/// 帶詞界保護，避免誤傷「地圖2」「截圖1」「原圖1」「四視圖1」等複合名詞。
pub fn adapt_mmimage_refs(text: &str) -> String {
    use std::sync::OnceLock;
    static IMG_RE: OnceLock<regex::Regex> = OnceLock::new();
    static ZH_RE: OnceLock<regex::Regex> = OnceLock::new();
    let img_re = IMG_RE.get_or_init(|| regex::Regex::new(r"(?i)<image\s*(\d+)>").unwrap());
    let zh_re = ZH_RE.get_or_init(|| regex::Regex::new(r"[图圖]\s*(\d+)").unwrap());
    let step1 = img_re.replace_all(text, "<Picture $1>");
    const BAD_PREFIXES: &[&str] = &[
        "地", "截", "构", "構", "原", "视", "視", "缩", "縮", "插", "底", "草", "拼", "彩", "套",
        "设计", "設計", "设定", "設定", "参考", "參考", "背景", "流程", "示意", "平面", "建筑", "建築",
        "工程", "统计", "統計", "曲线", "曲線", "折线", "折線", "柱状", "柱狀", "圆饼", "圓餅", "线", "線",
    ];
    let mut out = String::with_capacity(step1.len());
    let mut last = 0usize;
    for cap in zh_re.captures_iter(&step1) {
        let m = cap.get(0).unwrap();
        let before = &step1[..m.start()];
        let is_compound = BAD_PREFIXES.iter().any(|p| before.ends_with(p));
        out.push_str(&step1[last..m.start()]);
        if is_compound {
            out.push_str(m.as_str());
        } else {
            out.push_str(&format!("<Picture {}>", &cap[1]));
        }
        last = m.end();
    }
    out.push_str(&step1[last..]);
    out
}

/// 單圖編輯給 MiniMax 時，若指令完全沒提到 `<Picture ` 則補上指向 `<Picture 1>` 的前綴
fn ensure_mm_picture1(text: &str) -> String {
    let t = text.trim();
    if t.is_empty() || t.contains("<Picture ") {
        t.to_string()
    } else {
        format!("Edit <Picture 1>. {t}")
    }
}
/// SDXL 系（Illustrious、NoobAI、Pony）的預設負面詞：NoobAI-XL 1.1 官方說明的負面詞，拿掉 nsfw 和防獸人的那幾個
pub const SDXL_NEG: &str = "worst quality, old, early, low quality, lowres, signature, username, logo, bad hands, mutated hands";

/// SDXL 的加速版（Lightning、Hyper、Turbo、DMD2、LCM）：檔名看得出來就用 8 步、低 CFG
pub fn is_fast_sdxl(model: &str) -> bool {
    let m = model.to_lowercase();
    ["lightning", "hyper", "turbo", "dmd", "lcm"].iter().any(|k| m.contains(k))
}
const MOSS_SHIFT: f64 = 5.0;
const MOSS_SKIP_LAYERS: &str = "22";
const TILED_ABOVE: i64 = 2_400_000;
const TURBO_T: [f64; 6] = [1.0, 0.9375, 0.875, 0.75, 0.5, 0.25];
/// 官方 Qwen-Image-2.1-Turbo 的 8 步排程（Hugging Face model_index.json 的 sample_sigmas，不隨尺寸位移）
const OFFICIAL_TURBO_SIGMAS: [f64; 8] = [
    1.0, 0.978453, 0.95418, 0.926626, 0.89508, 0.845148, 0.704534, 0.414568,
];

pub fn is_turbo_lora(name: &str) -> bool {
    name.to_lowercase().contains("turbo")
}

/// 官方 Turbo：完整模型（qwen_image_2.1_turbo_*），或原版／微調模型掛官方 Turbo LoRA（qwen_image_2.1_turbo_lora_*）
pub fn is_official_qwen21_turbo(p: &Value) -> bool {
    let official = |n: &str| {
        let n = n.to_lowercase().replace('-', "_");
        n.contains("qwen_image_2.1_turbo")
    };
    if official(s(p.get("model"), "")) {
        return true;
    }
    match p.get("loras") {
        Some(Value::Array(ls)) => ls.iter().any(|l| {
            l.get("enabled").map(|v| truthy(Some(v))).unwrap_or(true)
                && f(l.get("strength"), 1.0) != 0.0
                && official(s(l.get("name"), ""))
        }),
        _ => false,
    }
}

/// 官方 Turbo 的排程；改圖（denoise < 1）從 denoise 開始、只留比它小的
pub fn official_turbo_sigmas(denoise: f64) -> String {
    let mut ts: Vec<f64> = if denoise >= 0.999 {
        OFFICIAL_TURBO_SIGMAS.to_vec()
    } else {
        std::iter::once(denoise)
            .chain(
                OFFICIAL_TURBO_SIGMAS
                    .iter()
                    .copied()
                    .filter(|t| *t < denoise),
            )
            .collect()
    };
    ts.push(0.0);
    ts.iter()
        .map(|t| format!("{t:.6}"))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn lllite(kind: &str) -> &'static str {
    match kind {
        "lineart" => "anima-lllite-lineart-1.safetensors",
        "scribble" => "anima-lllite-scribble-1.safetensors",
        "depth" => "anima-lllite-depth-1.safetensors",
        "pose" => "anima-lllite-pose-1.safetensors",
        "inpaint" => "anima-lllite-inpainting-v2.safetensors",
        _ => "anima-lllite-any-test-like-v2.safetensors",
    }
}

#[derive(Debug)]
pub struct GraphError(pub String);
impl std::fmt::Display for GraphError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
type R<T> = Result<T, GraphError>;
fn err<T>(m: impl Into<String>) -> R<T> {
    Err(GraphError(m.into()))
}

// ---------------------------------------------------------------- Python 行為的小工具（真值判斷在 py.rs）
/// Python float(v)
fn f(v: Option<&Value>, default: f64) -> f64 {
    match v {
        None => default,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(default),
        Some(Value::Bool(b)) => *b as i64 as f64,
        _ => default,
    }
}
/// Python int(v)（小數無條件捨去）
fn i(v: Option<&Value>, default: i64) -> i64 {
    match v {
        None => default,
        Some(Value::Number(n)) => n
            .as_i64()
            .unwrap_or_else(|| n.as_f64().map(|x| x.trunc() as i64).unwrap_or(default)),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(default),
        Some(Value::Bool(b)) => *b as i64,
        _ => default,
    }
}
fn s<'a>(v: Option<&'a Value>, default: &'a str) -> &'a str {
    v.and_then(|x| x.as_str()).unwrap_or(default)
}
/// p.get(k, default) 原樣傳下去（例如 sampler_name 不轉型）
fn raw(p: &Value, k: &str, default: Value) -> Value {
    p.get(k).cloned().unwrap_or(default)
}
/// MOSS 照指令改圖（2026-10-30）：編輯 LoRA 訓練時的參考圖版面，對應 comfy_moss 補丁 TextEncodeMOSSImageEdit 的 edit_format
const MOSS_EDIT_FORMATS: [&str; 3] = ["ai-toolkit", "ai-toolkit (kv_cache off)", "Moss-Image-Edit"];

/// p.moss_edit：沒開＝None；"auto"＝照掛的 LoRA 猜（chinoll 的 Moss-Image-Edit 用自己的版面，Civitai 上 ai-toolkit 訓練的用 ai-toolkit）
fn moss_edit_format(p: &Value) -> R<Option<String>> {
    let v = s(p.get("moss_edit"), "");
    if v.is_empty() || v == "off" || p.get("moss_edit") == Some(&Value::Bool(false)) {
        return Ok(None);
    }
    if v != "auto" {
        return if MOSS_EDIT_FORMATS.contains(&v) { Ok(Some(v.to_string())) } else { err(format!("不認得的 MOSS 編輯版面：{v}")) };
    }
    let chinoll = p["loras"].as_array().into_iter().flatten().filter(|l| l["enabled"] != false).any(|l| {
        let n = l["name"].as_str().unwrap_or("").to_lowercase();
        n.contains("chinoll") || n.contains("moss-image-edit") || n.contains("moss_image_edit")
    });
    Ok(Some(if chinoll { "Moss-Image-Edit" } else { "ai-toolkit" }.to_string()))
}

/// Python: `p.get(k) or default`
fn or_f(p: &Value, k: &str, default: f64) -> f64 {
    if truthy(p.get(k)) {
        f(p.get(k), default)
    } else {
        default
    }
}

pub fn snap(v: f64, step: i64, lo: i64) -> i64 {
    lo.max(((v / step as f64).round_ties_even() as i64) * step)
}

/// 保持比例，把 w×h 縮放到大約 pixels 個像素，並對齊 step（Qwen 2.1 要 32）
pub fn fit_pixels(w: i64, h: i64, pixels: f64, step: i64) -> (i64, i64) {
    let sc = (pixels / (w * h) as f64).powf(0.5);
    (
        snap(w as f64 * sc, step, 256),
        snap(h as f64 * sc, step, 256),
    )
}

/// {紅|藍|綠} → 隨機挑一個；可巢狀，每張圖各抽一次
pub fn expand_wildcards(text: &str, rng: &mut PyRandom) -> String {
    let re = regex::Regex::new(r"\{([^{}]*\|[^{}]*)\}").unwrap();
    let mut t = text.to_string();
    while let Some(c) = re.captures(&t) {
        let m = c.get(0).unwrap();
        let opts: Vec<&str> = c.get(1).unwrap().as_str().split('|').collect();
        let pick = rng.choice(&opts).trim().to_string();
        t = format!("{}{}{}", &t[..m.start()], pick, &t[m.end()..]);
    }
    t
}

/// 版面框最多幾個
pub const LAYOUT_MAX: usize = 16;

/// MOSS-Image 版面框（生成頁、導演台拉的框）。params.layout：
/// `[{"type": "character"|"object"|"text", "desc": "外觀描述", "text": "要畫的字（type=text 才用）", "box": [x0, y0, x1, y1]}]`，box 是 0～1、左上角原點。
/// 組成官方的排版 JSON（design\MOSS官方資料\moss_layout_skill.md）：畫面中心當原點的像素、yxyx、左上 floor 右下 ceil，
/// 跟 ComfyUI 的 MOSSImageLayoutPrompt 節點算法一樣，壓成一行當正面提示詞。只有 MOSS 吃這個格式。
pub struct Layout {
    caption: String,
    meta: Vec<String>,
    canvas: Option<&'static str>,
    palette: Vec<String>,
    items: Vec<LayoutItem>,
}

struct LayoutItem {
    kind: &'static str,
    desc: String,
    text: String,
    tags: Vec<String>,
    palette: Vec<String>,
    bbox: [f64; 4],
}

fn layout_strings(value: Option<&Value>, rng: &mut PyRandom) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|item| expand_wildcards(item, rng).trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

impl Layout {
    /// 沒有能用的框就 None（照一般提示詞畫）。描述裡的 {紅|藍} 在這裡抽（組 JSON 之前，免得 | 和大括號弄壞 JSON）
    pub fn from_params(p: &Value, caption: &str, rng: &mut PyRandom) -> Option<Layout> {
        let mut items = vec![];
        for b in p.get("layout")?.as_array()?.iter().take(LAYOUT_MAX) {
            let kind = match s(b.get("type"), "object") {
                "character" => "character",
                "text" => "text",
                _ => "object",
            };
            let Some(v) = b.get("box").and_then(Value::as_array).filter(|a| a.len() == 4) else {
                continue;
            };
            let v: Vec<f64> = v.iter().map(|x| x.as_f64().unwrap_or(0.0).clamp(0.0, 1.0)).collect();
            let (x0, x1, y0, y1) = (v[0].min(v[2]), v[0].max(v[2]), v[1].min(v[3]), v[1].max(v[3]));
            let desc = expand_wildcards(s(b.get("desc"), ""), rng).trim().to_string();
            let text = if kind == "text" { s(b.get("text"), "").to_string() } else { String::new() };
            if x1 - x0 < 0.01 || y1 - y0 < 0.01 || (desc.is_empty() && text.trim().is_empty()) {
                continue;
            }
            items.push(LayoutItem {
                kind,
                desc,
                text,
                tags: layout_strings(b.get("tags"), rng),
                palette: layout_strings(b.get("palette"), rng),
                bbox: [x0, y0, x1, y1],
            });
        }
        if items.is_empty() {
            return None;
        }
        let primary = p.get("layout_summary").and_then(Value::as_object);
        let fallback = p.get("summary").and_then(Value::as_object);
        let summary_field = |key| {
            primary.and_then(|m| m.get(key)).or_else(|| fallback.and_then(|m| m.get(key)))
        };
        let canvas = match summary_field("canvas").and_then(Value::as_str).map(str::trim) {
            Some("single") => Some("single"),
            Some("multi_panel") => Some("multi_panel"),
            Some("collage") => Some("collage"),
            _ => None,
        };
        Some(Layout {
            caption: caption.trim().to_string(),
            meta: layout_strings(summary_field("meta"), rng),
            canvas,
            palette: layout_strings(summary_field("palette"), rng),
            items,
        })
    }

    /// w×h 畫面的排版 JSON（寬高不寫進去，生圖時用同樣的寬高）
    pub fn prompt(&self, w: i64, h: i64) -> String {
        // 0～1 → 像素邊（先四捨五入到小數 9 位再 floor／ceil，跟節點一樣）→ 減掉中心
        let edge = |v: f64, n: i64, up: bool| {
            let x = (v * n as f64 * 1e9).round() / 1e9;
            (if up { x.ceil() } else { x.floor() }) as i64 - n / 2
        };
        let items: Vec<Value> = self
            .items
            .iter()
            .map(|item| {
                let [x0, y0, x1, y1] = item.bbox;
                let mut m = Map::new();
                m.insert("label".into(), json!(item.kind));
                // 官方規則 caption 不能空：只寫了字的文字框補一句
                m.insert("caption".into(), json!(if item.desc.is_empty() { "clear, legible lettering" } else { item.desc.as_str() }));
                if item.kind == "text" {
                    m.insert("text".into(), json!(item.text));
                }
                if !item.tags.is_empty() {
                    m.insert("tags".into(), json!(item.tags));
                }
                if !item.palette.is_empty() {
                    m.insert("palette".into(), json!(item.palette));
                }
                m.insert("bbox".into(), json!([edge(y0, h, false), edge(x0, w, false), edge(y1, h, true), edge(x1, w, true)]));
                Value::Object(m)
            })
            .collect();
        let caption = if self.caption.is_empty() {
            self.items.iter().map(|it| it.desc.as_str()).filter(|d| !d.is_empty()).collect::<Vec<_>>().join(", ")
        } else {
            self.caption.clone()
        };
        let mut summary = Map::new();
        if !self.meta.is_empty() {
            summary.insert("meta".into(), json!(self.meta));
        }
        if let Some(canvas) = self.canvas {
            summary.insert("canvas".into(), json!(canvas));
        }
        if !self.palette.is_empty() {
            summary.insert("palette".into(), json!(self.palette));
        }
        summary.insert("caption".into(), json!(caption));
        json!({"summary": summary, "items": items, "bbox_coord_space": "abs_centralized", "bbox_format": "yxyx"}).to_string()
    }
}

/// Qwen 2.1 Turbo（Noct Q Turbo 內建 Viggle v0.2.1）的 6 步排程，依尺寸位移
pub fn turbo_sigmas(w: i64, h: i64, denoise: f64) -> String {
    let mu = 0.5 + 0.4 * ((w as f64 / 16.0) * (h as f64 / 16.0) - 256.0) / 7936.0;
    let ts: Vec<f64> = if denoise >= 0.999 {
        TURBO_T.to_vec()
    } else {
        std::iter::once(denoise)
            .chain(TURBO_T.iter().copied().filter(|t| *t < denoise))
            .collect()
    };
    let e = mu.exp();
    let mut parts: Vec<String> = ts
        .iter()
        .map(|t| format!("{:.6}", e / (e + 1.0 / t - 1.0)))
        .collect();
    parts.push("0.000000".into());
    parts.join(", ")
}

mod builder;
pub use builder::{Graph, Ref, SNAPREF_MOSS_ADAPTER, SNAPREF_MOSS_MAX};
pub(crate) use builder::unet_loader;
mod edits;
pub use edits::{BG_MODEL, DETECT_MAX, HEAD_PROMPT, MOSS_CONTROL_LORA, POSE_CONTROLNET, POSE_INPUT, SAM3_CKPT, STRIP_QWEN, STRIP_REFINE, bbox_of, detect_graph, diff_prompt, diff_prompt_for, resolve_moss_snapref, resolve_snapref, sheet_prompt, sheet_prompt_for, snapref_options};
pub(crate) use edits::image_size;
mod build;
pub use build::build;
pub(crate) use build::build_for_submit;

#[cfg(test)]
mod tests;
