//! MiniMax H3 影片（2026-10-22）：組 ComfyUI API 節點圖，給「H3 影片」分頁用。設計在 design\H3影片台設計.md。
//! 節點名、輸入名照 ComfyUI comfy_extras\nodes_minimax_h3.py；Autogrow 輸入在 API 格式寫成 `ref_images.ref_image_0`。
//!
//! 模式（玩法牆的每個玩法背後是其中一個）：
//! - t2v 文生、i2v 首幀、fl2v 首尾幀、continue 接續上一支（MiniMaxH3ImageToVideo）
//! - ref2v 多素材參考、keys 多關鍵幀（MiniMaxH3ReferenceToVideo＋AddGuide）
//! - swap 換角色、vfx 特效改片、style 換畫風（原影片接 AddGuide 第 0 格＋對應 LoRA，社群 Alissonerdx 的做法）
//! - control 動作控制（Fun ControlNet Union：參考影片抽骨架／深度／線稿）
//!
//! 所有素材檔名都是 ComfyUI input 裡的檔名（雲端也上傳成同一個名字）。
use crate::graphs::{self, GraphError};
use crate::py::truthy;
use serde_json::{json, Map, Value};
use std::path::Path;

pub mod patch;
use patch::{Hits, Patch, Titles};

/// 10Eros-Max beta5 TURBO-hybrid int8（無審核、Turbo 已烤進去、8 步；TenStrip/10Eros-Max）
pub const MODEL: &str = "10Eros_Max_h3_TURBO-hybrid_beta5_int8.safetensors";
/// 同一顆的 w4a8 量化版（14GB）：3070 8GB 實測 512×768 5 秒約 200 秒，比 Q3 GGUF 快 1.8 倍、顯存一樣（2026-10-30）
pub const MODEL_W4A8: &str = "10Eros_Max_h3_TURBO-hybrid_beta5_w4a8_14gb_optimized.safetensors";

/// 給小顯存卡的版本（GGUF、w4a8）：沒指定 ff_chunks 就自動切塊
pub fn low_vram_model(name: &str) -> bool {
    let l = name.to_lowercase();
    l.ends_with(".gguf") || l.contains("w4a8")
}
pub const TE: &str = "qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors";
pub fn te_name(v: &Value) -> Result<Option<&str>, String> {
    if v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()) {
        return Ok(None);
    }
    let name = v.as_str().unwrap_or("").trim();
    if !file_name_ok(name) {
        return Err("文字編碼器檔名不對，請填 ComfyUI 清單裡的名稱".into());
    }
    Ok(Some(name))
}

/// ComfyUI 清單裡的名稱：可以帶子資料夾，不能是絕對路徑或往上層跳
fn file_name_ok(name: &str) -> bool {
    !(name.contains(':') || name.chars().any(char::is_control) || name.split(['/', '\\']).any(|part| matches!(part, "" | "." | "..")))
}

/// 使用者指定的模型檔（VAE、放大權重）；沒指定＝預設那顆
pub fn file_or<'a>(p: &'a Value, k: &str, default: &'a str) -> Result<&'a str, String> {
    match s(p, k) {
        "" => Ok(default),
        n if file_name_ok(n) => Ok(n),
        n => Err(format!("{k} 的檔名不對：{n}，請填 ComfyUI 清單裡的名稱")),
    }
}

pub fn pick_cloud_te(names: &[String]) -> Option<&str> {
    names.iter().filter(|n| basename(n).starts_with("qwen3vl_32b_minimax_h3")).min_by_key(|n| match basename(n) {
        TE => 0,
        "qwen3vl_32b_minimax_h3_bf16.safetensors" => 1,
        "qwen3vl_32b_minimax_h3_int8_convrot.safetensors" => 2,
        _ => 3,
    }).map(String::as_str)
}

pub fn pick_cloud_model(names: &[String]) -> Option<&str> {
    names.iter().filter(|n| {
        let base = basename(n);
        base.starts_with("minimax_h3_ref2va") || base.starts_with("10Eros")
    }).min_by_key(|n| {
        let base = basename(n);
        if base == MODEL { 0 } else if base.contains("bf16") { 1 } else if base.contains("int8") { 2 } else { 3 }
    }).map(String::as_str)
}

pub const VAE: &str = "minimax_h3_video_vae_int8_convrot.safetensors";
pub const AVAE: &str = "minimax_h3_audio_vae_fp32.safetensors";
/// 二采用的 3D 潛空間放大（HF LBH-123-AI/Minimax_h3_latent_Upscaler 的 3d_conv_v1；YZ金魚工作流用的是它的舊檔名），放 models\latent_upscale_models
pub const UPSCALER: &str = "minimax_h3_latent_upscaler_3d_conv_v1_fp16.safetensors";
/// 官方 ref2va（社群的換角色、特效、換畫風、動態桌布 LoRA 都是在它上面練的），沒有 Turbo：自動加 DMD 8 步 Turbo LoRA
pub const OFFICIAL_REF2VA: &str = "minimax_h3_ref2va_pruned_int8_convrot.safetensors";
pub const TURBO_REF2VA: &str = "minimax_h3_dmd_ref2va_8step_turbo_pruned.safetensors";

/// 官方 ref2va 主模型（沒烤 Turbo）：不管哪種精度（pruned int8、bf16、w4a8、GGUF…）檔名都是 minimax_h3_ref2va 開頭。
/// 2026-11-10 以前只認 OFFICIAL_REF2VA 那一個檔名，下載中心抓別的精度回來用 8 步跑不會補 Turbo LoRA、出來是糊的
pub fn official_ref2va(model_name: &str) -> bool {
    let n = basename(model_name).to_lowercase();
    n.starts_with("minimax_h3_ref2va") && !n.contains("turbo") && !n.contains("dmd")
}
pub const FPS: i64 = 24;
/// 舊玩法＋素材板（board：任何素材組合，見 design\H3素材板_設計.md）
pub const MODES: &[&str] = &["t2v", "i2v", "fl2v", "ref2v", "keys", "continue", "swap", "vfx", "style", "live", "control", "board"];
pub const MAX_IMAGES: usize = 9;
pub const MAX_VIDEOS: usize = 3;
pub const MAX_AUDIOS: usize = 3;
/// 官方建議的參考素材總數；節點只限各類各自的數量，超過只提醒
pub const MAX_REFS: usize = 12;
/// H3 訓練過的最長格數（約 15 秒）：再長節點照跑，但沒有官方驗證，也更吃顯存
pub const TRAINED_FRAMES: i64 = 362;
/// AnimaH3AddRefLatents 一顆能接幾張圖
const REF_NODE_IMAGES: usize = 8;
/// 接續上一支：取最後幾格當第 0 格的引導（17k+5：22＝約 0.9 秒）
pub const CONTINUE_FRAMES: i64 = 22;
/// 二采：放大倍數、多跑幾步（upscale、refine_steps 可改）
const UPSCALE: f64 = 1.5;
const REFINE_STEPS: i64 = 4;

/// 社群 LoRA（HF Alissonerdx/Minimax-H3-ComfyUI）：(模式, 檔名, 觸發詞)
pub const MODE_LORAS: &[(&str, &str, &str)] = &[
    ("swap", "minimax_h3_character_swap_v1.1_ref2va_fro.safetensors", "body_swap:"),
    ("vfx", "minimax_h3_vfx_edit_v1.0_r128.safetensors", "vfx_edit:"),
    ("style", "minimax_h3_style_transfer_v1.0_r64.safetensors", "style_transfer:"),
    ("live", "minimax_h3_live_wallpaper_v1.0_ref2va_r64.safetensors", "live_wallpaper:"),
];
/// Fun ControlNet Union（Comfy-Org/MiniMax-H3 model_patches）
pub const CONTROL_PATCH: &str = "minimax_h3_fun_controlnet_union_pruned_int8_convrot.safetensors";

type R<T> = Result<T, GraphError>;
fn err<T>(m: impl Into<String>) -> R<T> {
    Err(GraphError(m.into()))
}

fn s<'a>(p: &'a Value, k: &str) -> &'a str {
    p.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("")
}
fn num(p: &Value, k: &str) -> Option<f64> {
    match p.get(k)? {
        Value::Number(n) => n.as_f64(),
        Value::String(t) => t.trim().parse().ok(),
        _ => None,
    }
}
fn strs(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::trim).filter(|x| !x.is_empty()).map(str::to_owned).collect()
}

/// 秒數 → 格數：H3 只吃 17k＋5（5、10、15 秒＝124、243、362），夾在 1～15 秒
pub fn frames(secs: f64) -> i64 {
    let secs = if secs.is_finite() { secs.clamp(1.0, 15.0) } else { 5.0 };
    snap_frames(secs)
}

fn snap_frames(secs: f64) -> i64 {
    let n = ((secs * FPS as f64).round() as i64).max(5);
    n + (5 - n % 17).rem_euclid(17)
}

/// 使用者指定的秒數 → 格數：只對齊 17k＋5，長短由使用者決定（節點自己會擋超過它上限的格數）。
/// 144000 格（100 分鐘）只防溢位；沒填或不是正數照舊當成 1 秒起跳
pub fn length_of(secs: f64) -> i64 {
    if secs.is_finite() && secs > 0.0 { snap_frames(secs.min(6000.0)) } else { frames(secs) }
}

/// 畫質 → 像素數（跟 ComfyUI ResolutionSelector 一樣用 1024×1024 當 1MP：high 0.98＝16:9 的 1344×768）
pub fn quality_pixels(q: &str) -> f64 {
    let mp = match q {
        "fast" => 0.4,
        "high" => 0.98,
        _ => 0.6,
    };
    mp * 1_048_576.0
}

fn aspect_wh(a: &str) -> (i64, i64) {
    match a {
        "9:16" => (9, 16),
        "1:1" => (1, 1),
        "4:3" => (4, 3),
        "3:4" => (3, 4),
        "21:9" => (21, 9),
        // 其他比例照「寬:高」讀
        _ => a.split_once(':').and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?))).filter(|(w, h)| (1..=10000).contains(w) && (1..=10000).contains(h)).unwrap_or((16, 9)),
    }
}

/// 直接指定的畫面尺寸 "寬x高"（或 [寬, 高]）。H3 的潛空間一格 16 像素、DiT 兩格一組，所以一定要是 32 的倍數；
/// 32～16384 是 ComfyUI 節點收的範圍
pub fn size_param(p: &Value) -> Result<Option<(i64, i64)>, String> {
    let (w, h) = match &p["size"] {
        Value::Null => return Ok(None),
        Value::String(t) if t.trim().is_empty() => return Ok(None),
        Value::String(t) => t.trim().to_lowercase().split_once(['x', '×']).and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?))),
        Value::Array(a) if a.len() == 2 => a[0].as_i64().zip(a[1].as_i64()),
        _ => None,
    }
    .ok_or("畫面尺寸請寫成「寬x高」，例如 960x544")?;
    let near = |v: i64| (v.clamp(32, 16384) + 16) / 32 * 32;
    if (w, h) != (near(w), near(h)) {
        return Err(format!("畫面尺寸 {w}x{h} 不行：寬高都要是 32 的倍數（32～16384），最接近的是 {}x{}", near(w), near(h)));
    }
    Ok(Some((w, h)))
}

/// 目標像素數：megapixels（自訂）優先，沒有就照畫質檔位
fn pixels_of(quality: &str, megapixels: Option<f64>) -> f64 {
    megapixels.filter(|m| m.is_finite() && *m > 0.0).map_or_else(|| quality_pixels(quality), |m| m * 1_048_576.0)
}
fn target_pixels(p: &Value) -> f64 {
    pixels_of(s(p, "quality"), num(p, "megapixels"))
}

/// 畫布大小：有首幀（或原影片）就照它的比例，不然照比例選項；對齊 32
pub fn canvas(aspect: &str, quality: &str, from: Option<(i64, i64)>) -> (i64, i64) {
    canvas_mp(aspect, quality, None, from)
}

/// 同 canvas；有給百萬像素（megapixels）就用它，不看畫質檔位
pub fn canvas_mp(aspect: &str, quality: &str, megapixels: Option<f64>, from: Option<(i64, i64)>) -> (i64, i64) {
    let (w, h) = from.filter(|(w, h)| *w > 0 && *h > 0).unwrap_or_else(|| aspect_wh(aspect));
    graphs::fit_pixels(w, h, pixels_of(quality, megapixels), 32)
}

/// 提示詞裡提到、卻沒有對應素材的標籤（<Picture N>／<Video N>／<Audio N>）。
/// 編號照 ComfyUI：Picture＝圖的順序；Audio 先算配了原聲的影片（照影片順序）再算單獨的聲音
pub fn missing_refs(prompt: &str, n_img: usize, n_vid: usize, n_aud: usize) -> Vec<String> {
    let re = regex::Regex::new(r"<(Picture|Video|Audio) (\d+)>").unwrap();
    let mut out: Vec<String> = vec![];
    for c in re.captures_iter(prompt) {
        let n: usize = c[2].parse().unwrap_or(0);
        let have = match &c[1] {
            "Picture" => n_img,
            "Video" => n_vid,
            _ => n_aud,
        };
        let tag = c[0].to_string();
        if (n == 0 || n > have) && !out.contains(&tag) {
            out.push(tag);
        }
    }
    out
}

struct G {
    nodes: Map<String, Value>,
    n: usize,
    titles: Titles,
}

impl G {
    fn new() -> G {
        G { nodes: Map::new(), n: 0, titles: Titles::new() }
    }
    /// 加一顆有名字的節點（名字只給覆寫、預覽用，不進節點圖）
    fn named(&mut self, title: impl Into<String>, cls: &str, inputs: Value) -> Value {
        let r = self.add(cls, inputs);
        self.titles.insert(self.n.to_string(), title.into());
        r
    }
    fn add(&mut self, cls: &str, inputs: Value) -> Value {
        self.n += 1;
        let id = self.n.to_string();
        self.nodes.insert(id.clone(), json!({"class_type": cls, "inputs": inputs}));
        json!([id, 0])
    }
    fn out(r: &Value, i: i64) -> Value {
        json!([r[0].clone(), i])
    }
}

/// 參考素材（多素材、多關鍵幀、換角色…）
#[derive(Default)]
struct Refs {
    images: Vec<String>,
    videos: Vec<String>,
    video_audio: Vec<bool>,
    audios: Vec<String>,
}

impl Refs {
    fn from(p: &Value) -> Refs {
        let r = &p["refs"];
        let videos = strs(&r["videos"]);
        let flags: Vec<bool> = r["video_audio"].as_array().map(|a| a.iter().map(|v| truthy(Some(v))).collect()).unwrap_or_default();
        Refs {
            images: strs(&r["images"]),
            video_audio: (0..videos.len()).map(|i| flags.get(i).copied().unwrap_or(false)).collect(),
            videos,
            audios: strs(&r["audios"]),
        }
    }
    /// <Audio N> 的總數：配了原聲的影片＋單獨的聲音
    fn audio_count(&self) -> usize {
        self.video_audio.iter().filter(|b| **b).count() + self.audios.len()
    }
    fn check(&self) -> R<()> {
        if self.images.len() > MAX_IMAGES {
            return err(format!("參考圖最多 {MAX_IMAGES} 張（現在 {} 張）；只要釘在時間點、不當參考的圖可以取消「當參考」", self.images.len()));
        }
        if self.videos.len() > MAX_VIDEOS {
            return err(format!("參考影片最多 {MAX_VIDEOS} 段（現在 {} 段）", self.videos.len()));
        }
        if self.audios.len() > MAX_AUDIOS {
            return err(format!("參考聲音最多 {MAX_AUDIOS} 段（現在 {} 段）", self.audios.len()));
        }
        Ok(())
    }
    /// 節點收、但官方沒有這樣用的組合：照拍，只提醒
    fn warn(&self, out: &mut Vec<String>) {
        let total = self.images.len() + self.videos.len() + self.audios.len();
        if total > MAX_REFS {
            out.push(format!("參考素材共 {total} 個，超過官方建議的 {MAX_REFS} 個，可能互相干擾"));
        }
        if !self.audios.is_empty() && self.images.is_empty() && self.videos.is_empty() {
            out.push("只有參考聲音、沒有圖或影片：官方建議至少搭配一張圖或一段影片".into());
        }
    }
}

/// 一支片要用到的素材：舊玩法照模式填、素材板（board）照 items 填；build 照它組節點圖
#[derive(Default)]
struct Plan {
    refs: Refs,
    /// 走參考路（MiniMaxH3ReferenceToVideo）；不然走關鍵幀路（MiniMaxH3ImageToVideo）
    uses_refs: bool,
    /// 關鍵幀路的首幀、尾幀
    first: String,
    last: String,
    /// 參考路釘在某一格的圖（圖也放進 refs.images，提示詞才提得到）：(檔名, 秒；-1＝最後一格)
    pins: Vec<(String, f64)>,
    /// 原封不動釘進去的聲音：(檔名, 秒)
    audio_pins: Vec<(String, f64)>,
    /// 接續：上一支的尾段當開頭
    prev: String,
    // 影音台按時間軸取樣的連續 PNG，保留重複幀與順序。
    motion: Vec<String>,
    // 只在動作接續使用，釘在裁切後仍可見的最後一格。
    motion_end: Option<String>,
    continue_audio: bool,
    /// 整段改造：原影片整段當引導
    source: String,
    keep_audio: bool,
    /// 骨架控制的影片
    control: String,
    /// 社群 LoRA（swap／vfx／style／live）
    lora_mode: String,
    /// 參考圖照原尺寸（動態桌布）
    max_size: bool,
}

/// 素材板一格：{kind: image|video|audio, name, use, secs?, audio?, lora?, as_ref?}
/// as_ref: false＝這張圖只釘在時間點，不當參考圖（不佔 9 張的名額，提示詞也叫不到它）
fn board_plan(p: &Value) -> R<Plan> {
    let mut pl = Plan { lora_mode: s(p, "lora_mode").to_string(), ..Default::default() };
    // 圖照素材板順序：(檔名, 釘在第幾秒)
    let mut images: Vec<(String, Option<f64>, bool)> = vec![];
    for it in p["items"].as_array().into_iter().flatten() {
        let name = s(it, "name").to_string();
        if name.is_empty() {
            continue;
        }
        let audio = truthy(it.get("audio"));
        match (s(it, "kind"), s(it, "use")) {
            ("image", "motion") => pl.motion.push(name),
            ("image", "motion_end") => {
                if pl.motion_end.replace(name).is_some() {
                    return err("動作接續只能指定一張收尾畫面");
                }
            }
            ("image", "ref") => images.push((name, None, true)),
            ("image", "anchor") => images.push((name, Some(num(it, "secs").unwrap_or(0.0)), it["as_ref"] != false)),
            ("video", "ref") => {
                pl.refs.videos.push(name);
                pl.refs.video_audio.push(audio);
            }
            ("video", "continue") => {
                // 接著拍和整段改造都把影片釘在第 0 格，疊在一起會搶同一段畫面
                if !pl.prev.is_empty() || !pl.source.is_empty() {
                    return err("「接著拍」「整段改造」的影片都從第 0 格開始，合起來只能放一段");
                }
                (pl.prev, pl.continue_audio) = (name, audio);
            }
            ("video", "guide") => {
                if !pl.prev.is_empty() || !pl.source.is_empty() {
                    return err("「接著拍」「整段改造」的影片都從第 0 格開始，合起來只能放一段");
                }
                (pl.source, pl.keep_audio) = (name, audio);
                let l = s(it, "lora");
                if !l.is_empty() {
                    pl.lora_mode = l.to_string();
                }
            }
            ("video", "control") => {
                if !std::mem::replace(&mut pl.control, name).is_empty() {
                    return err("「骨架控制」的影片只能放一段；第二段請用 control2");
                }
            }
            ("audio", "ref") => pl.refs.audios.push(name),
            ("audio", "anchor") => pl.audio_pins.push((name, num(it, "secs").unwrap_or(0.0))),
            (k, u) => return err(format!("素材板看不懂這一格：{k}／{u}")),
        }
    }
    if pl.motion_end.is_some() && pl.motion.is_empty() {
        return err("指定動作收尾畫面需要先有接續的畫面");
    }
    if !pl.motion.is_empty() {
        guide_frames_ok(pl.motion.len() as i64)?;
        if !pl.prev.is_empty() || !pl.source.is_empty() || !pl.control.is_empty() {
            return err("動作接續的前段會佔掉開頭的格數，跟「接著拍」「整段改造」「骨架控制」的影片對不齊：請先移除那段影片");
        }
    }
    if !pl.lora_mode.is_empty() && !MODE_LORAS.iter().any(|(m, ..)| *m == pl.lora_mode) {
        return err(format!("沒有這個改造方式：{}", pl.lora_mode));
    }
    if pl.lora_mode == "live" {
        pl.max_size = true;
    }
    // 同一格只能釘一張：照 AddGuide「四捨五入成第幾格」比（-1＝最後一格）。以前只擋第 0 秒和最後一格，
    // 兩張都釘在 2.5 秒會各接一顆 AddGuide 指向同一格
    let mut slots: Vec<i64> = images.iter().filter_map(|(_, t, _)| *t).chain(pl.motion_end.is_some().then_some(-1.0)).map(|t| if t == -1.0 { -1 } else { (t * FPS as f64).round() as i64 }).collect();
    slots.sort_unstable();
    if slots.windows(2).any(|w| w[0] == w[1]) {
        return err("同一個時間點只能釘一張圖");
    }
    if !pl.prev.is_empty() && slots.contains(&0) {
        return err("「接著上一支拍」的開頭已經是上一支的畫面：第 0 秒不能再釘圖");
    }
    // 有參考素材、或釘在首尾以外的圖 → 參考路：所有圖照順序當參考，釘的再用 AddGuide 釘住
    // 動作接續的成片從前段之後才開始，首尾也要換算成 AddGuide 的格號，不能走 ImageToVideo 的首尾幀
    let middle = images.iter().any(|(_, t, as_ref)| t.is_some_and(|t| t != 0.0 && t != -1.0 || !pl.motion.is_empty() || !as_ref));
    let any_ref = images.iter().any(|(_, t, _)| t.is_none()) || !pl.refs.videos.is_empty() || !pl.refs.audios.is_empty();
    pl.uses_refs = any_ref || middle || !pl.lora_mode.is_empty() || !pl.control.is_empty();
    if pl.uses_refs {
        for (n, t, as_ref) in images {
            if let Some(t) = t {
                pl.pins.push((n.clone(), t));
            }
            if as_ref {
                pl.refs.images.push(n);
            }
        }
    } else {
        for (n, t, _) in images {
            if t == Some(0.0) {
                pl.first = n;
            } else {
                pl.last = n;
            }
        }
    }
    match pl.lora_mode.as_str() {
        "swap" if pl.refs.images.is_empty() => return err("換角色要放一張角色圖"),
        "swap" | "vfx" | "style" if pl.source.is_empty() => return err("換角色、加特效、換畫風要放一段原影片（用途選「整段改造」）"),
        "live" if pl.refs.images.is_empty() => return err("動態桌布要放圖"),
        _ => {}
    }
    Ok(pl)
}

/// 舊玩法（一個模式一組固定的格子）→ Plan
fn legacy_plan(p: &Value, mode: &str, length: i64) -> R<Plan> {
    let mut pl = Plan { refs: Refs::from(p), ..Default::default() };
    let (first, last, source, prev) = (s(p, "first"), s(p, "last"), s(p, "source"), s(p, "prev"));
    let keys: Vec<(String, f64)> = p["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|k| {
            let img = k["image"].as_str().map(str::trim).filter(|x| !x.is_empty())?;
            Some((img.to_string(), num(k, "secs").unwrap_or(0.0)))
        })
        .collect();
    match mode {
        "i2v" | "fl2v" if first.is_empty() => return err("這個玩法要一張首幀圖"),
        "fl2v" if last.is_empty() => return err("首尾幀要再放一張尾幀圖"),
        "continue" if prev.is_empty() => return err("接續要放上一支影片"),
        "keys" if keys.is_empty() => return err("多關鍵幀至少要一張圖，每張填它在第幾秒"),
        "swap" | "vfx" | "style" | "control" if source.is_empty() => return err("這個玩法要放一段原影片"),
        "swap" if pl.refs.images.is_empty() => return err("換角色要放一張角色圖（會變成 <Picture 1>）"),
        "live" if pl.refs.images.is_empty() => return err("動態桌布要放圖"),
        _ => {}
    }
    if mode == "keys" {
        let max_t = length as f64 / FPS as f64;
        // 用跟 AddGuide 一樣的「四捨五入成第幾格」來檢查
        if let Some((_, t)) = keys.iter().find(|(_, t)| *t < 0.0 || (t * FPS as f64).round() as i64 >= length) {
            return err(format!("關鍵幀的秒數 {t} 超出影片長度（0～{max_t:.1} 秒）"));
        }
        // 關鍵幀也要放進 ref_images，提示詞才提得到它（官方 Multiframe 範本的坑）；
        // 同一張圖用兩次也照放：網頁的 <Picture N> 是一格一號
        pl.refs.images.extend(keys.iter().map(|(img, _)| img.clone()));
        pl.pins = keys;
    }
    // 動作控制：有首幀、沒參考素材 → 圖生影片＋控制（動作控制）；其餘照舊走參考生影片
    let control_i2v = mode == "control" && !first.is_empty() && pl.refs.images.is_empty() && pl.refs.videos.is_empty();
    pl.uses_refs = matches!(mode, "ref2v" | "keys" | "swap" | "vfx" | "style" | "live") || (mode == "control" && !control_i2v);
    pl.first = first.to_string();
    pl.last = if mode == "fl2v" { last.to_string() } else { String::new() };
    if mode == "continue" {
        pl.prev = prev.to_string();
        pl.continue_audio = truthy(p.get("continue_audio"));
    }
    match mode {
        "swap" | "vfx" | "style" => {
            pl.source = source.to_string();
            pl.keep_audio = truthy(p.get("keep_audio"));
        }
        "control" => pl.control = source.to_string(),
        _ => {}
    }
    if MODE_LORAS.iter().any(|(m, ..)| *m == mode) {
        pl.lora_mode = mode.to_string();
    }
    pl.max_size = mode == "live" || s(p, "ref_image_size") == "max";
    Ok(pl)
}

/// AddGuide 的連續引導只吃 1 格或 17k＋5 格：其他數量節點會悄悄裁掉尾巴，接點就對不上
fn guide_frames_ok(n: i64) -> R<()> {
    if n == 1 || n >= 5 && n % 17 == 5 {
        Ok(())
    } else {
        err(format!("接續的畫面要 1、5、22、39、56…張（17 的倍數加 5），現在 {n} 張"))
    }
}

/// 秒 → AddGuide 的第幾格（-1＝最後一格）；超出影片長度就擋
fn pin_frame(t: f64, length: i64) -> R<i64> {
    if t == -1.0 {
        return Ok(-1);
    }
    let idx = (t * FPS as f64).round() as i64;
    if t < 0.0 || idx >= length {
        return err(format!("釘的時間 {t} 秒超出影片長度（0～{:.1} 秒）", length as f64 / FPS as f64));
    }
    Ok(idx)
}

/// 兩段式切開編碼／生片模式（本機 32GB 記憶體避免 15GB 文字編碼器與 14GB 主模型同時駐留）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitMode {
    Auto,
    On,
    Off,
}

/// 兩段式切開的輸出：第一段純編碼存成條件檔、第二段讀條件檔並取樣解碼（全程不載入 CLIPLoader）
pub struct SplitBuild {
    pub encode_nodes: Map<String, Value>,
    pub sample_nodes: Map<String, Value>,
    pub info: Value,
    pub cond_output_name: String,
    pub cond_emb_name: String,
    /// cfg 用的負面提示詞另外存一份條件檔：(output 裡的檔名, embeddings 裡的檔名)
    pub negative: Option<(String, String)>,
    pub encode_titles: Titles,
    pub sample_titles: Titles,
}

/// 單張節點圖
pub struct Built {
    pub nodes: Map<String, Value>,
    pub info: Value,
    pub titles: Titles,
}

pub fn split_mode(p: &Value) -> SplitMode {
    match p.get("split_encode") {
        None | Some(Value::Null) => SplitMode::Auto,
        Some(Value::Bool(true)) => SplitMode::On,
        Some(Value::Bool(false)) => SplitMode::Off,
        Some(Value::String(v)) => match v.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => SplitMode::Auto,
            "on" | "true" | "1" => SplitMode::On,
            "off" | "false" | "0" => SplitMode::Off,
            _ => SplitMode::Auto,
        },
        _ => SplitMode::Auto,
    }
}

fn split_block_reason_plan(pl: &Plan, has_add_ref_latents: bool) -> Option<String> {
    if !pl.refs.videos.is_empty() || !pl.refs.audios.is_empty() {
        return Some("含參考影片或參考聲音時暫不支援兩段式切開".into());
    }
    if pl.uses_refs && !pl.refs.images.is_empty() && !has_add_ref_latents {
        return Some("本機缺少 AnimaH3AddRefLatents 節點，多圖參考暫不能兩段式切開".into());
    }
    None
}

/// 檢查參數是否支援兩段式切開（回 Ok(None)＝支援；Ok(Some(原因))＝不支援）
pub fn split_block_reason(p: &Value, has_add_ref_latents: bool) -> R<Option<String>> {
    let mode = match s(p, "h3_mode") {
        "" => "t2v",
        m => m,
    };
    if !MODES.contains(&mode) {
        return err(format!("沒有這個玩法：{mode}"));
    }
    let length = length_of(num(p, "seconds").unwrap_or(5.0));
    let pl = if mode == "board" { board_plan(p)? } else { legacy_plan(p, mode, length)? };
    Ok(split_block_reason_plan(&pl, has_add_ref_latents))
}

/// 請求裡的 LoRA（顆數、強度都不設限；LoraLoaderModelOnly 收 -100～100）
pub fn loras_of(p: &Value) -> Vec<(String, f64)> {
    p["loras"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| {
            let n = l["name"].as_str().map(str::trim).filter(|x| !x.is_empty())?;
            Some((n.to_string(), num(l, "strength").unwrap_or(1.0)))
        })
        .collect()
}

struct Prepared {
    mode: String,
    prompt: String,
    length: i64,
    output_frames: i64,
    pl: Plan,
    two_pass: bool,
    selflift: bool,
    seed: i64,
    refmods: Vec<String>,
    pin_idx: Vec<(String, i64)>,
    audio_idx: Vec<(String, i64)>,
    w: i64,
    h: i64,
    final_wh: (i64, i64),
    model_name: String,
    loras: Vec<(String, f64)>,
    steps: i64,
    chunks: Option<i64>,
    te: String,
    vae: String,
    avae: String,
    upscaler: String,
    upscale: f64,
    refine_steps: i64,
    /// Some＝用 CFGGuider（cfg 1 就是不用，跟以前一樣走 BasicGuider）
    cfg: Option<f64>,
    negative: String,
    silent: bool,
    /// 接著上一支拍：拿它最後幾格當開頭
    continue_frames: i64,
    patch: Patch,
    warnings: Vec<String>,
}

fn prepare(p: &Value, input_dir: &Path, seed_offset: i64) -> R<Prepared> {
    let mode = match s(p, "h3_mode") {
        "" => "t2v",
        m => m,
    };
    if !MODES.contains(&mode) {
        return err(format!("沒有這個玩法：{mode}"));
    }
    let mut prompt = s(p, "prompt").to_string();
    if prompt.is_empty() {
        return err("要寫提示詞：描述畫面、動作和聲音（選了玩法會自動帶範本）");
    }
    let secs = num(p, "seconds").unwrap_or(5.0);
    let length = length_of(secs);
    let mut warnings: Vec<String> = vec![];
    let pl = if mode == "board" { board_plan(p)? } else { legacy_plan(p, mode, length)? };
    // 前段只給模型看，解碼後裁掉；17n+5 補出的尾格也不放進時間軸。
    let (length, output_frames) = if pl.motion.is_empty() {
        (length, length)
    } else {
        if !(secs > 0.0 && secs <= 6000.0) {
            return err("動作接續要填新增的秒數");
        }
        (length_of(secs + pl.motion.len() as f64 / FPS as f64), ((secs * FPS as f64).round() as i64).max(1))
    };
    if length > TRAINED_FRAMES {
        warnings.push(format!("這支要算 {length} 格（{:.1} 秒），超過 H3 訓練過的 {TRAINED_FRAMES} 格（約 15 秒）：照拍，但畫面可能走樣、也更吃顯存", length as f64 / FPS as f64));
    }
    let lora_trigger = MODE_LORAS.iter().find(|(m, ..)| *m == pl.lora_mode);
    if let Some((_, _, trig)) = lora_trigger {
        if !prompt.starts_with(trig) {
            prompt = format!("{trig} {prompt}");
        }
    }
    let two_pass = truthy(p.get("two_pass"));
    let guided = !pl.first.is_empty() || !pl.last.is_empty() || !pl.pins.is_empty() || !pl.audio_pins.is_empty()
        || !pl.motion.is_empty() || !pl.prev.is_empty() || !pl.source.is_empty() || !pl.control.is_empty() || !pl.lora_mode.is_empty();
    if two_pass && (if mode == "board" { guided } else { !matches!(mode, "t2v" | "ref2v") }) {
        return err("這個玩法還不能用高畫質二采（目前只有文生影片、多素材參考可以）：把「高畫質二采」取消勾選");
    }
    let selflift = truthy(p.get("selflift"));
    let continue_frames = num(p, "continue_frames").map(|x| x as i64).unwrap_or(CONTINUE_FRAMES);
    if !pl.prev.is_empty() {
        guide_frames_ok(continue_frames)?;
        if continue_frames >= length {
            return err(format!("接續的 {continue_frames} 格比這支片還長（{length} 格）"));
        }
    }
    let cfg = num(p, "cfg").filter(|c| *c != 1.0);
    if cfg.is_some_and(|c| !(0.0..=100.0).contains(&c)) {
        return err("cfg 要在 0～100 之間");
    }
    let negative = s(p, "negative").to_string();
    if cfg.is_none() && !negative.is_empty() {
        warnings.push("cfg 是 1：負面提示詞不會起作用，要用請把 cfg 調到 1 以上".into());
    }
    let patch = Patch::from(p).map_err(GraphError)?;
    if selflift && two_pass {
        return err("「SelfLift 兩段取樣」跟「高畫質二采」只能選一個");
    }
    let seed = num(p, "seed").map(|x| x as i64).unwrap_or(0) + seed_offset;
    let size = size_param(p).map_err(GraphError)?;
    let refmods = crate::refmod::names_of(p).or_else(err)?;
    if pl.uses_refs {
        pl.refs.check()?;
        pl.refs.warn(&mut warnings);
        if pl.lora_mode == "live" && pl.refs.images.len() > 3 {
            warnings.push("動態桌布 LoRA 是用 1～3 張圖練的，再多可能不穩".into());
        }
        let miss = missing_refs(&prompt, pl.refs.images.len(), pl.refs.videos.len(), pl.refs.audio_count());
        if !miss.is_empty() {
            return err(format!("提示詞提到 {}，素材格子裡卻沒有：補上素材或改提示詞", miss.join("、")));
        }
    }
    // 時間點照成片算：動作接續的前段會裁掉，格號要往後推；補齊的尾格也不算「最後一格」
    let head = pl.motion.len() as i64;
    let at = |t: f64| -> R<i64> {
        if head == 0 {
            return pin_frame(t, length);
        }
        Ok(match pin_frame(t, output_frames)? {
            -1 => head + output_frames - 1,
            i => head + i,
        })
    };
    let pin_idx: Vec<(String, i64)> = pl.pins.iter().map(|(n, t)| Ok((n.clone(), at(*t)?))).collect::<R<_>>()?;
    let audio_idx: Vec<(String, i64)> = pl.audio_pins.iter().map(|(n, t)| Ok((n.clone(), at(*t)?))).collect::<R<_>>()?;

    // 畫布：首幀 → 第一張釘圖（第 0 秒的優先）→ 原影片尺寸（網頁量好帶 src_wh）→ 比例選項
    let pin0 = pl.pins.iter().find(|(_, t)| *t == 0.0).or(pl.pins.first()).map(|(n, _)| n.as_str());
    let from = if size.is_some() {
        None
    } else if let Some(first) = pl.motion.first() {
        Some(graphs::image_size(&input_dir.join(first))?)
    } else if !pl.first.is_empty() {
        Some(graphs::image_size(&input_dir.join(&pl.first))?)
    } else if let Some(n) = pin0 {
        Some(graphs::image_size(&input_dir.join(n))?)
    } else if !pl.last.is_empty() {
        Some(graphs::image_size(&input_dir.join(&pl.last))?)
    } else {
        p["src_wh"].as_array().and_then(|a| Some((a.first()?.as_i64()?, a.get(1)?.as_i64()?)))
    };
    let upscale = num(p, "upscale").unwrap_or(UPSCALE);
    if !(1.0..=8.0).contains(&upscale) {
        return err("二採的放大倍數（upscale）要在 1～8 之間");
    }
    let refine_steps = num(p, "refine_steps").map(|x| x as i64).filter(|x| *x > 0).unwrap_or(REFINE_STEPS);
    let (w, h, final_wh) = if two_pass {
        let (w, h) = match size {
            Some((w, h)) => {
                let down = |v: i64| ((v as f64 / upscale / 32.0).round() as i64).max(1) * 32;
                (down(w), down(h))
            }
            None => {
                let (fw, fh) = from.unwrap_or_else(|| aspect_wh(s(p, "aspect")));
                graphs::fit_pixels(fw, fh, target_pixels(p) / (upscale * upscale), 32)
            }
        };
        // 成品＝一采放大 upscale 倍（放大節點 align 32）
        let up = |v: i64| ((v as f64 * upscale / 32.0).round() as i64) * 32;
        if size.is_some_and(|z| z != (up(w), up(h))) {
            warnings.push(format!("二採從 {w}x{h} 放大 {upscale} 倍，成品是 {}x{}，跟指定的尺寸差一點", up(w), up(h)));
        }
        (w, h, (up(w), up(h)))
    } else if let Some((w, h)) = size {
        (w, h, (w, h))
    } else {
        let (w, h) = if !pl.motion.is_empty() && truthy(p.get("motion_native")) {
            let (w, h) = from.ok_or_else(|| GraphError("缺少接續畫面尺寸".into()))?;
            if w < 32 || h < 32 || w % 32 != 0 || h % 32 != 0 {
                return err(format!("原片尺寸 {w}x{h} 不是 32 的倍數，H3 不能照原尺寸拍。請取消沿用原片尺寸"));
            }
            if (w * h) as f64 > target_pixels(p) * 1.05 {
                warnings.push(format!("沿用原片尺寸 {w}x{h}，比所選畫質大，會更慢、更吃顯存"));
            }
            (w, h)
        } else {
            canvas_mp(s(p, "aspect"), s(p, "quality"), num(p, "megapixels"), from)
        };
        (w, h, (w, h))
    };

    let model_name = match s(p, "model") {
        "" => MODEL.to_string(),
        m => m.to_string(),
    };
    let mut loras = loras_of(p);
    let has = |loras: &[(String, f64)], f: &str| loras.iter().any(|(n, _)| basename(n) == f);
    if let Some((_, file, _)) = lora_trigger {
        if !has(&loras, file) {
            loras.insert(0, (file.to_string(), 1.0));
        }
    }
    let steps = num(p, "steps").map(|x| x as i64).filter(|x| *x >= 1).unwrap_or(8);
    if selflift && steps < 2 {
        return err("SelfLift 兩段取樣至少要 2 步（低解析度、原解析度各一步）");
    }
    if official_ref2va(&model_name) && steps <= 10 && !truthy(p.get("no_turbo")) && !has(&loras, TURBO_REF2VA) {
        loras.insert(0, (TURBO_REF2VA.to_string(), 1.0));
    }
    let chunks = num(p, "ff_chunks").map(|x| x as i64).or(low_vram_model(&model_name).then_some(8));
    let te = te_name(&p["te"]).map_err(GraphError)?.unwrap_or(TE).to_string();

    Ok(Prepared {
        mode: mode.to_string(),
        prompt,
        length,
        output_frames,
        pl,
        two_pass,
        selflift,
        seed,
        refmods,
        pin_idx,
        audio_idx,
        w,
        h,
        final_wh,
        model_name,
        loras,
        steps,
        chunks,
        te,
        vae: file_or(p, "vae", VAE).map_err(GraphError)?.to_string(),
        avae: file_or(p, "audio_vae", AVAE).map_err(GraphError)?.to_string(),
        upscaler: file_or(p, "upscaler", UPSCALER).map_err(GraphError)?.to_string(),
        upscale,
        refine_steps,
        cfg,
        negative,
        silent: truthy(p.get("silent")),
        continue_frames,
        patch,
        warnings,
    })
}

/// 主模型 → LoRA → 加速、位移、切塊（單鏡和長片共用）。每一顆都能個別開關：
/// speedup 一次開注意力後端＋稀疏注意力；attention_backend、sparse_attention 有填就照它自己的
pub(crate) fn model_chain(add: &mut dyn FnMut(&str, Value) -> Value, p: &Value, model_name: &str, loras: &[(String, f64)], chunks: Option<i64>) -> Value {
    // GGUF 量化版（顯存小的卡）走 ComfyUI-GGUF 的載入節點
    let mut model = if model_name.to_lowercase().ends_with(".gguf") {
        add("UnetLoaderGGUF", json!({"unet_name": model_name}))
    } else {
        add("UNETLoader", json!({"unet_name": model_name, "weight_dtype": "default"}))
    };
    for (name, st) in loras {
        model = add("LoraLoaderModelOnly", json!({"model": model, "lora_name": name, "strength_model": st}));
    }
    // 加速（照 YZ金鱼工作流的順序）：INT8 注意力＋稀疏注意力（sol-attn），都是 ComfyUI 內建節點；
    // token 少於 min_tokens（低解析度、短片）時稀疏注意力不會動作
    let speedup = truthy(p.get("speedup"));
    let backend = match p.get("attention_backend") {
        None | Some(Value::Null) => speedup.then_some("comfy kitchen attention"),
        Some(Value::String(name)) if !name.trim().is_empty() => Some(name.trim()),
        v => truthy(v).then_some("comfy kitchen attention"),
    };
    if let Some(name) = backend {
        model = add("ModelAttentionBackend", json!({"model": model, "attention": name}));
    }
    if p.get("sparse_attention").filter(|v| !v.is_null()).map_or(speedup, |v| truthy(Some(v))) {
        model = add(
            "BlockSparseAttention",
            json!({"model": model, "selection": "sol-attn", "selection.tau": 1.3, "start_percent": 0.2, "end_percent": 1.0, "dense_blocks": "",
                   "min_tokens": 12288, "extra_tokens": 256, "sink_conditioning": "exact_kv_and_rows", "verbose": false}),
        );
    }
    let (sv, sa) = (num(p, "shift_video"), num(p, "shift_audio"));
    if sv.is_some() || sa.is_some() {
        model = add("MiniMaxH3SigmaShift", json!({"model": model, "shift_video": sv.unwrap_or(12.0), "shift_audio": sa.unwrap_or(3.0)}));
    }
    // 顯存小的卡：feedforward 切塊算，峰值顯存變低、結果一樣（MiniMaxChunkFeedForward，節點在 ComfyUI-KJNodes，不是內建）。
    // GGUF、w4a8 本來就是給小顯存用的：沒指定就切 8（3070 8GB 實測過）；ff_chunks 1＝不切
    if let Some(c) = chunks.filter(|c| *c >= 2) {
        model = add("MiniMaxChunkFeedForward", json!({"model": model, "chunks": c, "seq_threshold": 4096}));
    }
    model
}

/// 文字編碼器的載入節點：GGUF 只有 ComfyUI-GGUF 的節點讀得到（內建的清單不列 .gguf）
pub(crate) fn clip_loader(te: &str) -> (&'static str, Value) {
    if te.to_lowercase().ends_with(".gguf") {
        ("CLIPLoaderGGUF", json!({"clip_name": te, "type": "minimax"}))
    } else {
        ("CLIPLoader", json!({"clip_name": te, "type": "minimax", "device": "default"}))
    }
}

fn add_model_chain(g: &mut G, p: &Value, prep: &Prepared) -> Value {
    model_chain(&mut |cls, inputs| g.add(cls, inputs), p, &prep.model_name, &prep.loras, prep.chunks)
}

fn add_control(g: &mut G, p: &Value, prep: &Prepared, mut model: Value, vae: &Value) -> Value {
    if !prep.pl.control.is_empty() {
        let patch = g.add("ModelPatchLoader", json!({"name": CONTROL_PATCH}));
        let src = g.add("LoadVideo", json!({"file": prep.pl.control}));
        let comp = g.add("GetVideoComponents", json!({"video": src}));
        // 截到要做的長度：前處理（SDPose）不用白跑整段
        let cut = g.named("控制影片裁切", "ImageFromBatch", json!({"image": G::out(&comp, 0), "batch_index": 0, "length": prep.length}));
        let ctl = control_video(g, s(p, "control_type"), cut);
        let strength = num(p, "control_strength").unwrap_or(1.0);
        model = g.named(
            "控制 1",
            "MiniMaxH3FunControlNetApply",
            json!({"model": model, "model_patch": patch.clone(), "vae": vae, "strength": strength, "start_percent": 0.0, "end_percent": 1.0, "control_video": ctl}),
        );
        // 第二支控制影片（動作控制：深度＋骨架），串在後面、共用同一個 patch
        let second = s(p, "control2");
        if !second.is_empty() {
            let src = g.add("LoadVideo", json!({"file": second}));
            let comp = g.add("GetVideoComponents", json!({"video": src}));
            let cut = g.named("控制影片裁切", "ImageFromBatch", json!({"image": G::out(&comp, 0), "batch_index": 0, "length": prep.length}));
            let kind = match s(p, "control2_type") { "" => "none", k => k };
            let ctl = control_video(g, kind, cut);
            let strength = num(p, "control2_strength").unwrap_or(0.7);
            model = g.named(
                "控制 2",
                "MiniMaxH3FunControlNetApply",
                json!({"model": model, "model_patch": patch.clone(), "vae": vae, "strength": strength, "start_percent": 0.0, "end_percent": 1.0, "control_video": ctl}),
            );
        }
    }
    model
}

struct TailInputs {
    model: Value,
    vae: Value,
    avae: Value,
    /// 正面條件；cfg 有負面提示詞時後面再跟一份負面的。引導、參考、RefMod 兩份都要接，差別只在文字
    conds: Vec<Value>,
    latent: Value,
    split_encode: bool,
}

/// 把同一張引導接到每一份條件上
fn add_guide(g: &mut G, conds: &mut [Value], title: &str, (latent, vae, avae): (&Value, &Value, &Value), image: Option<Value>, audio: Option<Value>, idx: i64) {
    for positive in conds {
        let mut inputs = json!({"positive": positive, "latent": latent, "vae": vae, "audio_vae": avae, "frame_idx": idx});
        if let Some(im) = &image {
            inputs["image"] = im.clone();
        }
        if let Some(a) = &audio {
            inputs["audio"] = a.clone();
        }
        *positive = g.named(title, "MiniMaxH3AddGuide", inputs);
    }
}

fn finish_graph(g: &mut G, p: &Value, prep: &Prepared, tail: TailInputs) -> Value {
    let TailInputs { model, vae, avae, mut conds, latent, split_encode } = tail;
    // AddGuide：釘住的圖、聲音、接續、原影片
    let link = (&latent, &vae, &avae);
    for (img, idx) in &prep.pin_idx {
        let li = g.add("LoadImage", json!({"image": img}));
        add_guide(g, &mut conds, &format!("釘圖 第 {idx} 格"), link, Some(li), None, *idx);
    }
    for (a, idx) in &prep.audio_idx {
        let la = g.add("LoadAudio", json!({"audio": a}));
        add_guide(g, &mut conds, &format!("釘聲音 第 {idx} 格"), link, None, Some(la), *idx);
    }
    if let Some((first, rest)) = prep.pl.motion.split_first() {
        let mut batch = g.add("LoadImage", json!({"image": first}));
        for name in rest {
            let image = g.add("LoadImage", json!({"image": name}));
            batch = g.add("ImageBatch", json!({"image1": batch, "image2": image}));
        }
        add_guide(g, &mut conds, "動作接續", link, Some(batch), None, 0);
        if let Some(end) = &prep.pl.motion_end {
            let image = g.add("LoadImage", json!({"image": end}));
            add_guide(g, &mut conds, "動作收尾", link, Some(image), None, prep.pl.motion.len() as i64 + prep.output_frames - 1);
        }
    }
    if !prep.pl.prev.is_empty() {
        let lv = g.add("LoadVideo", json!({"file": prep.pl.prev}));
        let comp = g.add("GetVideoComponents", json!({"video": lv}));
        let tail = g.named("上一支尾段", "ImageFromBatch", json!({"image": G::out(&comp, 0), "batch_index": -prep.continue_frames, "length": prep.continue_frames}));
        // 聲音只取上一段最後那幾格那一截，對齊 tail；整條貼上去會從 0 秒重播上一段（連念錯的台詞一起傳下去）
        let secs = prep.continue_frames as f64 / FPS as f64;
        let audio = prep.pl.continue_audio.then(|| g.add("TrimAudioDuration", json!({"audio": G::out(&comp, 1), "start_index": -secs, "duration": secs})));
        add_guide(g, &mut conds, "接著上一支", link, Some(tail), audio, 0);
    }
    if !prep.pl.source.is_empty() {
        let lv = g.add("LoadVideo", json!({"file": prep.pl.source}));
        let comp = g.add("GetVideoComponents", json!({"video": lv}));
        // 原影片當引導：先截到要做的格數（AddGuide 的引導比影片長會直接報錯）；聲音保留原片的（聲音 AddGuide 自己會截）
        let cut = g.named("原影片裁切", "ImageFromBatch", json!({"image": G::out(&comp, 0), "batch_index": 0, "length": prep.length}));
        let audio = prep.pl.keep_audio.then(|| G::out(&comp, 1));
        add_guide(g, &mut conds, "整段改造", link, Some(cut), audio, 0);
    }

    // SelfLift 只接受 Euler
    let sampler = match s(p, "sampler") {
        _ if prep.selflift => "euler",
        "" => "res_multistep",
        x => x,
    };
    let scheduler = match s(p, "scheduler") {
        "" => "simple",
        x => x,
    };
    // RefMod（角色卡正面特寫做的，refmod.rs）：接在所有 AddGuide 之後、guider 之前，一般取樣、二采、SelfLift 都吃同一份條件
    if !prep.refmods.is_empty() {
        let mods = g.add("MiniMaxH3RefModsLoader", crate::refmod::loader_inputs(&prep.refmods));
        for positive in &mut conds {
            *positive = G::out(&g.add("MiniMaxH3RefModApply", crate::refmod::apply_inputs(positive.clone(), G::out(&mods, 0))), 0);
        }
    }
    let mut conds = conds.into_iter();
    let positive = conds.next().unwrap_or_default();
    // 沒寫負面提示詞：把文字歸零，參考圖和引導留著（跟 SelfLift 一直以來的接法一樣）
    let zero = |g: &mut G| g.add("ConditioningZeroOut", json!({"conditioning": positive}));
    let noise = g.add("RandomNoise", json!({"noise_seed": prep.seed}));
    // SelfLift 自己吃 cfg 和正負條件，這顆 guider 留著不接
    let guider = match prep.cfg.filter(|_| !prep.selflift) {
        None => g.add("BasicGuider", json!({"model": model, "conditioning": positive})),
        Some(cfg) => {
            let neg = conds.next().unwrap_or_else(|| zero(g));
            g.add("CFGGuider", json!({"model": model, "positive": positive, "negative": neg, "cfg": cfg}))
        }
    };
    let ks = g.add("KSamplerSelect", json!({"sampler_name": sampler}));
    let total = if prep.two_pass { prep.steps + prep.refine_steps } else { prep.steps };
    let sched = g.add("BasicScheduler", json!({"model": model, "scheduler": scheduler, "steps": total, "denoise": 1.0}));
    let samples = if prep.two_pass {
        let split = g.add("SplitSigmas", json!({"sigmas": sched, "step": prep.steps}));
        let a = g.named("第一採", "SamplerCustomAdvanced", json!({"noise": noise, "guider": guider, "sampler": ks, "sigmas": G::out(&split, 0), "latent_image": latent}));
        let sep = g.add("LTXVSeparateAVLatent", json!({"av_latent": a}));
        let up = g.add(
            "MinimaxH3LatentUpscaler3D",
            // 這顆節點不同版本的欄位名不一樣（YZ 存的是 mode.scale／enable_chunking，新版 README 是 scale／enable_temporal_chunking）：
            // 兩種都填，ComfyUI 會略過不認得的欄位
            json!({"latent": G::out(&sep, 0), "model_name": prep.upscaler, "mode": "scale by multiplier", "mode.scale": prep.upscale, "scale": prep.upscale, "align": 32,
                   "device": "cuda", "precision": "fp16", "enable_chunking": false, "enable_temporal_chunking": true, "force_unload": false}),
        );
        let cat = g.add("LTXVConcatAVLatent", json!({"video_latent": up, "audio_latent": G::out(&sep, 1)}));
        g.named("第二採", "SamplerCustomAdvanced", json!({"noise": noise, "guider": guider, "sampler": ks, "sigmas": G::out(&split, 1), "latent_image": cat}))
    } else if prep.selflift {
        // SelfLiftH3Sampler（rogen84）：前半步數在 0.6 倍解析度算，放大後後半步數在原解析度收尾；值照 YZ金鱼工作流
        let neg = conds.next().unwrap_or_else(|| zero(g));
        let sl = g.add(
            "SelfLiftH3Sampler",
            json!({"model": model, "positive": positive, "negative": neg, "vae": vae, "latent_image": latent, "sampler": ks, "sigmas": sched,
                   "seed": prep.seed, "cfg": prep.cfg.unwrap_or(1.0), "transition_step": (prep.steps / 2).max(1), "lowres_scale": 0.6, "rho": 0.0, "w_min": 0.5, "w_max": 1.0,
                   "upscaler_model": prep.upscaler, "highres_tiling": false}),
        );
        G::out(&sl, 0)
    } else {
        g.add("SamplerCustomAdvanced", json!({"noise": noise, "guider": guider, "sampler": ks, "sigmas": sched, "latent_image": latent}))
    };
    let images = g.add("VAEDecode", json!({"samples": samples, "vae": vae}));
    let audio = (!prep.silent).then(|| g.add("VAEDecodeAudio", json!({"samples": samples, "vae": avae})));
    let (images, audio) = if prep.pl.motion.is_empty() {
        (images, audio)
    } else {
        let head = prep.pl.motion.len() as i64;
        let cut = g.named("成片裁切", "ImageFromBatch", json!({"image": images, "batch_index": head, "length": prep.output_frames}));
        let sound = audio.map(|a| g.named("成片裁切", "TrimAudioDuration", json!({"audio": a, "start_index": head as f64 / FPS as f64, "duration": prep.output_frames as f64 / FPS as f64})));
        (cut, sound)
    };
    let mut clip = json!({"images": images, "fps": FPS as f64});
    if let Some(a) = audio {
        clip["audio"] = a;
    }
    let video = g.add("CreateVideo", clip);
    g.add("SaveVideo", json!({"video": video, "filename_prefix": "AnimaWeb/video", "format": "auto", "format.codec": "auto"}));
    if let Some(poster) = p.get("poster").and_then(Value::as_str) {
        let one = g.named("封面", "ImageFromBatch", json!({"image": images, "batch_index": 0, "length": 1}));
        g.named("封面", "SaveImage", json!({"images": one, "filename_prefix": format!("AnimaWeb/_poster/{poster}")}));
        if truthy(p.get("save_last")) {
            let last = g.named("尾格", "ImageFromBatch", json!({"image": images, "batch_index": -1, "length": 1}));
            g.named("尾格", "SaveImage", json!({"images": last, "filename_prefix": format!("AnimaWeb/_poster/{poster}-last")}));
        }
    }
    let (fw, fh) = prep.final_wh;
    json!({"prompt": prep.prompt, "negative": "", "seed": prep.seed, "width": fw, "height": fh, "mode": "video", "family": "h3",
           "h3_mode": prep.mode, "frames": prep.output_frames, "fps": FPS, "preview": false, "two_pass": prep.two_pass, "selflift": prep.selflift,
           "split_encode": split_encode, "model": prep.model_name})
}

/// 套用節點覆寫，並讓紀錄跟實際送出的節點圖一致
fn finish_patch(prep: &Prepared, graphs: &mut [&mut G], info: &mut Value) -> R<()> {
    let mut hits = Hits::default();
    for g in graphs.iter_mut() {
        prep.patch.apply(&mut g.nodes, &g.titles, &mut hits).map_err(GraphError)?;
    }
    let mut warnings = prep.warnings.clone();
    warnings.extend(prep.patch.finish(&hits).map_err(GraphError)?);
    if !warnings.is_empty() {
        info["warnings"] = json!(warnings);
    }
    for n in graphs.iter().flat_map(|g| g.nodes.values()) {
        let input = &n["inputs"];
        match n["class_type"].as_str() {
            Some("CreateVideo") if input["fps"].as_f64() != Some(FPS as f64) => info["fps"] = input["fps"].clone(),
            Some("RandomNoise") if !prep.selflift => info["seed"] = input["noise_seed"].clone(),
            Some("SelfLiftH3Sampler") => info["seed"] = input["seed"].clone(),
            _ => {}
        }
    }
    Ok(())
}

/// 組好的節點圖（nodes, info），跟 graphs::build 一樣。p 的欄位見 design\H3影片台_實作計畫.md Task 1；素材板見 design\H3素材板_設計.md
pub fn build(p: &Value, input_dir: &Path, seed_offset: i64) -> R<(Map<String, Value>, Value)> {
    build_titled(p, input_dir, seed_offset).map(|b| (b.nodes, b.info))
}

/// 同 build，多帶每顆節點的名稱（預覽、覆寫用）
pub fn build_titled(p: &Value, input_dir: &Path, seed_offset: i64) -> R<Built> {
    let prep = prepare(p, input_dir, seed_offset)?;
    let mut g = G::new();
    let model = add_model_chain(&mut g, p, &prep);
    let (cls, inputs) = clip_loader(&prep.te);
    let clip = g.add(cls, inputs);
    let vae = g.named("影片 VAE", "VAELoader", json!({"vae_name": prep.vae}));
    let avae = g.named("聲音 VAE", "VAELoader", json!({"vae_name": prep.avae}));
    let model = add_control(&mut g, p, &prep, model, &vae);

    // 條件＋空白潛空間
    let mut conds: Vec<Value> = vec![];
    let latent = if prep.pl.uses_refs {
        let size = if prep.pl.max_size { "max" } else { "match" };
        let mut inputs = json!({"clip": clip, "vae": vae, "audio_vae": avae, "prompt": prep.prompt, "width": prep.w, "height": prep.h, "length": prep.length, "ref_image_size": size});
        for (i, img) in prep.pl.refs.images.iter().enumerate() {
            let li = g.add("LoadImage", json!({"image": img}));
            inputs[format!("ref_images.ref_image_{i}")] = li;
        }
        for (i, v) in prep.pl.refs.videos.iter().enumerate() {
            let lv = g.add("LoadVideo", json!({"file": v}));
            let comp = g.add("GetVideoComponents", json!({"video": lv}));
            inputs[format!("ref_videos.ref_video_{i}")] = G::out(&comp, 0);
            if prep.pl.refs.video_audio[i] {
                inputs[format!("ref_video_audios.ref_video_audio_{i}")] = G::out(&comp, 1);
            }
        }
        for (i, a) in prep.pl.refs.audios.iter().enumerate() {
            let la = g.add("LoadAudio", json!({"audio": a}));
            inputs[format!("ref_audios.ref_audio_{i}")] = la;
        }
        encode_both(&mut g, "MiniMaxH3ReferenceToVideo", inputs, &prep, &mut conds)
    } else {
        let mut inputs = json!({"clip": clip, "vae": vae, "prompt": prep.prompt, "width": prep.w, "height": prep.h, "length": prep.length});
        if !prep.pl.first.is_empty() {
            inputs["first_frame"] = g.add("LoadImage", json!({"image": prep.pl.first}));
        }
        if !prep.pl.last.is_empty() {
            inputs["last_frame"] = g.add("LoadImage", json!({"image": prep.pl.last}));
        }
        encode_both(&mut g, "MiniMaxH3ImageToVideo", inputs, &prep, &mut conds)
    };

    let mut info = finish_graph(&mut g, p, &prep, TailInputs { model, vae, avae, conds, latent, split_encode: false });
    finish_patch(&prep, &mut [&mut g], &mut info)?;
    Ok(Built { nodes: g.nodes, info, titles: g.titles })
}

/// 有沒有要另外編碼的負面提示詞（cfg 1 不看負面，不白編一次）
fn wants_negative(prep: &Prepared) -> bool {
    prep.cfg.is_some() && !prep.negative.is_empty()
}

/// 正面（和需要時的負面）條件，回空白潛空間。負面用同一批素材、只換文字，模型才是在比「同樣的畫面、不同的描述」
fn encode_both(g: &mut G, cls: &str, inputs: Value, prep: &Prepared, conds: &mut Vec<Value>) -> Value {
    let negative = wants_negative(prep).then(|| {
        let mut n = inputs.clone();
        n["prompt"] = json!(prep.negative);
        n
    });
    let c = g.named("正面", cls, inputs);
    conds.push(G::out(&c, 0));
    if let Some(inputs) = negative {
        let n = g.named("負面", cls, inputs);
        conds.push(G::out(&n, 0));
    }
    G::out(&c, 1)
}

/// 兩段式切開編碼／生片（本機 32GB RAM 救星）：
/// 第一段只載 CLIPLoader（15GB）編碼後 SaveConditioning，跑完由呼叫端 /free 清空記憶體；
/// 第二段不載 CLIPLoader，用 ConditioningLoader 讀回條件再載主模型取樣與解碼。
pub fn build_split(p: &Value, input_dir: &Path, seed_offset: i64, cond_tag: &str, has_add_ref_latents: bool) -> R<SplitBuild> {
    let prep = prepare(p, input_dir, seed_offset)?;
    if let Some(reason) = split_block_reason_plan(&prep.pl, has_add_ref_latents) {
        return err(reason);
    }
    let size = if prep.pl.max_size { "max" } else { "match" };

    // 第一段：純文字＋視覺編碼（不載入 UNET／VAE）
    let mut g1 = G::new();
    let (cls, inputs) = clip_loader(&prep.te);
    let clip = g1.add(cls, inputs);
    let mut enc_inputs = json!({"clip": clip, "prompt": prep.prompt, "width": prep.w, "height": prep.h, "length": prep.length, "ref_image_size": size});
    if prep.pl.uses_refs {
        for (i, img) in prep.pl.refs.images.iter().enumerate() {
            let li = g1.add("LoadImage", json!({"image": img}));
            enc_inputs[format!("ref_images.ref_image_{i}")] = li;
        }
    } else {
        let mut idx = 0usize;
        if !prep.pl.first.is_empty() {
            let li = g1.add("LoadImage", json!({"image": prep.pl.first}));
            enc_inputs[format!("ref_images.ref_image_{idx}")] = li;
            idx += 1;
        }
        if !prep.pl.last.is_empty() {
            let li = g1.add("LoadImage", json!({"image": prep.pl.last}));
            enc_inputs[format!("ref_images.ref_image_{idx}")] = li;
        }
    }
    let mut encoded: Vec<Value> = vec![];
    encode_both(&mut g1, "MiniMaxH3ReferenceToVideo", enc_inputs, &prep, &mut encoded);
    let tags: Vec<String> = [cond_tag.to_string(), format!("{cond_tag}_neg")].into_iter().take(encoded.len()).collect();
    for (cond, tag) in encoded.iter().zip(&tags) {
        g1.add("SaveConditioning", json!({"conditioning": cond, "filename_prefix": format!("conditioning/{tag}")}));
    }

    // 第二段：載回條件＋主模型取樣＋解碼（完全不載入 CLIPLoader）
    let files = |tag: &String| (format!("{tag}_00001_.safetensors"), format!("{tag}.safetensors"));
    let (cond_output_name, cond_emb_name) = files(&tags[0]);
    let negative = tags.get(1).map(files);
    let mut g2 = G::new();
    let mut conds: Vec<Value> = tags.iter().map(|t| g2.add("ConditioningLoader", json!({"conditioning_name": files(t).1}))).collect();
    let vae = g2.named("影片 VAE", "VAELoader", json!({"vae_name": prep.vae}));
    let avae = g2.named("聲音 VAE", "VAELoader", json!({"vae_name": prep.avae}));
    let latent = g2.add("EmptyMiniMaxH3LatentAV", json!({"width": prep.w, "height": prep.h, "length": prep.length}));
    if prep.pl.uses_refs {
        // 這顆節點把自己的圖排在已有的參考前面：從最後一組往前接，順序才跟 <Picture N> 一樣
        for group in prep.pl.refs.images.chunks(REF_NODE_IMAGES).rev() {
            let loads: Vec<Value> = group.iter().map(|img| g2.add("LoadImage", json!({"image": img}))).collect();
            for positive in &mut conds {
                let mut ref_in = json!({"positive": positive, "vae": vae, "latent": latent, "ref_image_size": size});
                for (i, li) in loads.iter().enumerate() {
                    ref_in[format!("image_{}", i + 1)] = li.clone();
                }
                *positive = g2.add("AnimaH3AddRefLatents", ref_in);
            }
        }
    } else {
        for (img, title, idx) in [(&prep.pl.first, "首幀", 0), (&prep.pl.last, "尾幀", -1)] {
            if !img.is_empty() {
                let li = g2.add("LoadImage", json!({"image": img}));
                add_split_guide(&mut g2, &mut conds, title, (&latent, &vae, &avae), li, idx);
            }
        }
    }
    let model = add_model_chain(&mut g2, p, &prep);
    let model = add_control(&mut g2, p, &prep, model, &vae);
    let mut info = finish_graph(&mut g2, p, &prep, TailInputs { model, vae, avae, conds, latent, split_encode: true });
    finish_patch(&prep, &mut [&mut g1, &mut g2], &mut info)?;

    Ok(SplitBuild {
        encode_nodes: g1.nodes,
        sample_nodes: g2.nodes,
        info,
        cond_output_name,
        cond_emb_name,
        negative,
        encode_titles: g1.titles,
        sample_titles: g2.titles,
    })
}

/// 兩段式的首尾幀：欄位順序（image 在 frame_idx 前）照原本的節點圖，存檔和快取比對才不會變
fn add_split_guide(g: &mut G, conds: &mut [Value], title: &str, (latent, vae, avae): (&Value, &Value, &Value), image: Value, idx: i64) {
    for positive in conds {
        *positive = g.named(title, "MiniMaxH3AddGuide", json!({"positive": positive, "latent": latent, "vae": vae, "audio_vae": avae, "image": image, "frame_idx": idx}));
    }
}

/// 動作控制的前處理：pose（SDPose＋RT-DETR，照官方 video_minimax_h3_fun_controlnet_union 範本）、canny（核心 Canny 節點）、
/// none（直接用，例如已經是骨架或深度影片）。欄位名照 comfy_extras 的 nodes_sdpose.py、nodes_rtdetr.py、nodes_canny.py
fn control_video(g: &mut G, kind: &str, frames: Value) -> Value {
    match kind {
        "canny" => g.add("Canny", json!({"image": frames, "low_threshold": 0.4, "high_threshold": 0.8})),
        "none" => frames,
        _ => {
            let pose = g.add("CheckpointLoaderSimple", json!({"ckpt_name": "sdpose_wholebody_fp16.safetensors"}));
            let det = g.add("UNETLoader", json!({"unet_name": "rt_detr_v4-x-hgnet_fp16.safetensors", "weight_dtype": "default"}));
            let boxes = g.add("RTDETR_detect", json!({"model": det, "image": frames, "threshold": 0.5, "class_name": "person", "max_detections": 2}));
            let kp = g.add(
                "SDPoseKeypointExtractor",
                json!({"model": G::out(&pose, 0), "vae": G::out(&pose, 2), "image": frames, "batch_size": 16, "bboxes": boxes}),
            );
            g.add(
                "SDPoseDrawKeypoints",
                json!({"keypoints": kp, "draw_body": true, "draw_hands": true, "draw_face": true, "draw_feet": true, "stick_width": 4,
                       "face_point_size": 2, "score_threshold": 0.5, "draw_head": true}),
            )
        }
    }
}

fn basename(n: &str) -> &str {
    n.rsplit(['/', '\\']).next().unwrap_or(n)
}

#[cfg(test)]
mod cloud_pick_tests {
    use super::*;

    #[test]
    fn encoder_priority_and_missing() {
        let names = ["unrelated", "qwen3vl_32b_minimax_h3_other", "qwen3vl_32b_minimax_h3_int8_convrot.safetensors",
            "sub/qwen3vl_32b_minimax_h3_bf16.safetensors", TE].map(String::from);
        assert_eq!(pick_cloud_te(&names[..1]), None);
        for end in 2..=names.len() {
            assert_eq!(pick_cloud_te(&names[..end]), Some(names[end - 1].as_str()));
        }
        assert!(te_name(&json!("../bad")).is_err());
    }

    #[test]
    fn model_priority_and_missing() {
        let names = ["other_bf16", "10Eros_other", OFFICIAL_REF2VA, "minimax_h3_ref2va_pruned_bf16.safetensors", MODEL].map(String::from);
        assert_eq!(pick_cloud_model(&names[..1]), None);
        for end in 2..=names.len() {
            assert_eq!(pick_cloud_model(&names[..end]), Some(names[end - 1].as_str()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by_class<'a>(n: &'a Map<String, Value>, c: &str) -> Vec<&'a Value> {
        n.values().filter(|v| v["class_type"] == c).collect()
    }
    /// 測試圖只準備一次：測試是平行跑的，各自「沒有就寫」會讀到別人寫到一半的檔
    fn dir() -> std::path::PathBuf {
        static D: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        D.get_or_init(|| {
            let d = std::env::temp_dir().join(format!("anima_h3_test_{}", std::process::id()));
            std::fs::create_dir_all(&d).unwrap();
            for (name, w, h) in [("a.png", 1344, 768), ("b.png", 1344, 768), ("tall.png", 1000, 1500), ("portrait.png", 704, 416)] {
                image::RgbImage::new(w, h).save(d.join(name)).unwrap();
            }
            d
        })
        .clone()
    }
    fn node<'a>(n: &'a Map<String, Value>, r: &Value) -> &'a Value {
        &n[r[0].as_str().unwrap()]
    }

    /// 舊請求（沒帶任何新欄位）的代表組合：每種玩法 × 會改到節點圖的開關
    fn legacy_cases() -> Vec<(String, Value)> {
        let motion: Vec<Value> = (0..22).map(|i| json!({"kind": "image", "use": "motion", "name": if i % 2 == 0 { "a.png" } else { "b.png" }})).collect();
        let with = |extra: Value| Value::Array(motion.iter().cloned().chain(extra.as_array().unwrap().iter().cloned()).collect());
        let bases = [
            ("t2v", json!({"prompt": "paper boat"})),
            ("i2v", json!({"h3_mode": "i2v", "prompt": "x", "first": "tall.png"})),
            ("fl2v", json!({"h3_mode": "fl2v", "prompt": "x", "first": "a.png", "last": "b.png"})),
            ("ref2v", json!({"h3_mode": "ref2v", "prompt": "<Picture 1> <Audio 2>", "refs": {"images": ["a.png", "b.png"], "videos": ["v.mp4"], "video_audio": [true], "audios": ["s.wav"]}})),
            ("ref2v_images", json!({"h3_mode": "ref2v", "prompt": "<Picture 2>", "refs": {"images": ["a.png", "b.png"]}, "ref_image_size": "max"})),
            ("keys", json!({"h3_mode": "keys", "prompt": "x", "keys": [{"image": "a.png", "secs": 0}, {"image": "b.png", "secs": 0.9}]})),
            ("continue", json!({"h3_mode": "continue", "prompt": "x", "prev": "p.mp4", "continue_audio": true})),
            ("swap", json!({"h3_mode": "swap", "prompt": "x", "source": "s.mp4", "keep_audio": true, "refs": {"images": ["a.png"]}, "src_wh": [720, 1280]})),
            ("vfx", json!({"h3_mode": "vfx", "prompt": "x", "source": "s.mp4"})),
            ("style", json!({"h3_mode": "style", "prompt": "style_transfer: x", "source": "s.mp4"})),
            ("live", json!({"h3_mode": "live", "prompt": "x", "refs": {"images": ["a.png"]}})),
            ("control", json!({"h3_mode": "control", "prompt": "x", "source": "d.mp4", "control_type": "pose"})),
            ("control2", json!({"h3_mode": "control", "prompt": "x", "first": "a.png", "source": "d.mp4", "control_type": "canny", "control_strength": 0.3, "control2": "e.mp4"})),
            ("board_text", json!({"h3_mode": "board", "prompt": "x", "items": []})),
            ("board_ends", json!({"h3_mode": "board", "prompt": "x", "items": [{"kind": "image", "name": "a.png", "use": "anchor", "secs": 0}, {"kind": "image", "name": "b.png", "use": "anchor", "secs": -1}]})),
            ("board_refs", json!({"h3_mode": "board", "prompt": "<Picture 3>", "items": [{"kind": "image", "name": "a.png", "use": "anchor", "secs": 0}, {"kind": "image", "name": "b.png", "use": "anchor", "secs": 0.5}, {"kind": "image", "name": "tall.png", "use": "ref"}]})),
            ("board_full", json!({"h3_mode": "board", "prompt": "x", "items": [{"kind": "image", "name": "a.png", "use": "ref"}, {"kind": "video", "name": "m.mp4", "use": "ref", "audio": true}, {"kind": "audio", "name": "v.wav", "use": "ref"}, {"kind": "audio", "name": "w.wav", "use": "anchor", "secs": 0.5}, {"kind": "video", "name": "p.mp4", "use": "continue", "audio": true}]})),
            ("board_guide", json!({"h3_mode": "board", "prompt": "x", "items": [{"kind": "image", "name": "a.png", "use": "ref"}, {"kind": "video", "name": "s.mp4", "use": "guide", "lora": "swap", "audio": true}]})),
            ("board_control", json!({"h3_mode": "board", "prompt": "x", "items": [{"kind": "video", "name": "d.mp4", "use": "control"}]})),
            ("motion", json!({"h3_mode": "board", "prompt": "x", "items": with(json!([]))})),
            ("motion_end", json!({"h3_mode": "board", "prompt": "x", "motion_native": true, "quality": "high", "items": with(json!([{"kind": "image", "name": "b.png", "use": "motion_end"}, {"kind": "image", "name": "tall.png", "use": "ref"}]))})),
        ];
        let mods = [
            ("plain", json!({})),
            ("film", json!({"seconds": 8, "aspect": "9:16", "quality": "fast", "steps": 12, "seed": 77, "sampler": "euler", "scheduler": "simple", "ff_chunks": 8, "selflift": true, "speedup": true,
                            "poster": "p1", "save_last": true, "film_ticket": "t", "split_encode": "on", "model": MODEL_W4A8, "loras": [{"name": "h3/a.safetensors", "strength": 0.45}, {"name": "b.safetensors", "strength": -1}]})),
            ("two_pass", json!({"seconds": 5, "aspect": "4:3", "quality": "standard", "two_pass": true, "sampler": "lcm", "scheduler": "beta", "shift_video": 7.5, "poster": "p2"})),
            ("official", json!({"seconds": 14, "quality": "high", "aspect": "21:9", "model": OFFICIAL_REF2VA, "te": "mine.safetensors", "shift_audio": 4, "ff_chunks": 1, "refmods": ["paintdeck/pd_char_7"]})),
            ("gguf", json!({"seconds": 11, "model": "x-Q3.gguf", "no_turbo": true, "steps": 30, "loras": [{"name": "c.safetensors"}]})),
        ];
        let mut out = vec![];
        for (base, p) in &bases {
            for (name, extra) in &mods {
                let mut q = p.clone();
                for (k, v) in extra.as_object().unwrap() {
                    q[k] = v.clone();
                }
                out.push((format!("{base}/{name}"), q));
            }
        }
        out
    }

    /// 放寬限制以後，沒帶新欄位的請求要組出跟放寬前逐字相同的節點圖。
    /// golden 是 2026-12-25 放寬前的程式產生的（ANIMA_UPDATE_GOLDEN=1 才重寫）
    #[test]
    fn legacy_requests_build_identical_graphs() {
        let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden").join("h3_graphs_v1.jsonl");
        let line = |name: &str, p: &Value| -> Option<String> {
            let (nodes, info) = build(p, &dir(), 3).ok()?;
            let split = build_split(p, &dir(), 3, "anima_h3_cond_g", true).ok().map(|s| json!([s.encode_nodes, s.sample_nodes, s.info, s.cond_output_name, s.cond_emb_name]));
            Some(json!([name, nodes, info, split]).to_string())
        };
        let now: Vec<String> = legacy_cases().iter().filter_map(|(name, p)| line(name, p)).collect();
        if std::env::var_os("ANIMA_UPDATE_GOLDEN").is_some() {
            std::fs::write(&golden, now.join("\n") + "\n").unwrap();
        }
        let old = std::fs::read_to_string(&golden).unwrap();
        assert!(old.lines().count() > 60);
        for want in old.lines() {
            let name = serde_json::from_str::<Value>(want).unwrap()[0].as_str().unwrap().to_string();
            assert!(now.iter().any(|got| got == want), "{name} 的節點圖變了");
        }
    }

    #[test]
    fn frames_grid() {
        assert_eq!(frames(5.0), 124);
        assert_eq!(frames(10.0), 243);
        assert_eq!(frames(15.0), 362);
        assert_eq!(frames(20.0), 362);
        assert_eq!(frames(0.1), 39);
        assert_eq!(frames(f64::NAN), 124);
        for s in 1..=15 {
            assert_eq!(frames(s as f64) % 17, 5, "{s} 秒");
            assert_eq!(length_of(s as f64), frames(s as f64), "15 秒以內跟以前一樣");
        }
        // 使用者指定的秒數：小數、短片、長片都只對齊格子
        assert_eq!((length_of(0.1), length_of(7.3), length_of(20.0), length_of(60.0)), (5, 175, 481, 1450));
        assert_eq!((length_of(0.0), length_of(f64::NAN), length_of(1e12) % 17), (39, 124, 5));
    }

    #[test]
    fn canvas_sizes() {
        assert_eq!(canvas("16:9", "high", None), (1344, 768));
        assert_eq!(canvas("16:9", "fast", None), (864, 480));
        assert_eq!(canvas("16:9", "std", None), (1056, 608));
        let (w, h) = canvas("16:9", "std", Some((1000, 1500)));
        assert!(h > w && ((w as f64 / h as f64) - 0.667).abs() < 0.03, "{w}x{h}");
        assert_eq!(w % 32 + h % 32, 0);
        let (w, h) = canvas("9:16", "high", None);
        assert_eq!((w, h), (768, 1344));
    }

    #[test]
    fn fl2v_graph() {
        let p = json!({"h3_mode": "fl2v", "prompt": "x", "first": "a.png", "last": "b.png", "seconds": 10, "quality": "high", "poster": "p1", "save_last": true});
        let (n, info) = build(&p, &dir(), 0).unwrap();
        let c = by_class(&n, "MiniMaxH3ImageToVideo");
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["inputs"]["length"], 243);
        assert_eq!((c[0]["inputs"]["width"].as_i64(), c[0]["inputs"]["height"].as_i64()), (Some(1344), Some(768)));
        assert_eq!(node(&n, &c[0]["inputs"]["first_frame"])["inputs"]["image"], "a.png");
        assert_eq!(node(&n, &c[0]["inputs"]["last_frame"])["inputs"]["image"], "b.png");
        assert_eq!(by_class(&n, "SaveVideo")[0]["inputs"]["filename_prefix"], "AnimaWeb/video");
        assert_eq!(by_class(&n, "SaveImage").len(), 2);
        assert_eq!(by_class(&n, "UNETLoader")[0]["inputs"]["unet_name"], MODEL);
        assert_eq!(by_class(&n, "CLIPLoader")[0]["inputs"]["clip_name"], TE);
        let (g, _) = build(&json!({"prompt": "x", "te": "custom.safetensors", "model": "10Eros-Max-Turbo-Beta5-Q3_K_M.gguf"}), &dir(), 0).unwrap();
        assert_eq!(by_class(&g, "CLIPLoader")[0]["inputs"]["clip_name"], "custom.safetensors");
        assert!(by_class(&g, "UNETLoader").is_empty());
        assert_eq!(by_class(&g, "UnetLoaderGGUF")[0]["inputs"]["unet_name"], "10Eros-Max-Turbo-Beta5-Q3_K_M.gguf");
        assert_eq!(by_class(&g, "MiniMaxChunkFeedForward")[0]["inputs"]["chunks"], 8, "GGUF 沒指定就切 8");
        let (g, _) = build(&json!({"prompt": "x", "model": "a.gguf", "ff_chunks": 1}), &dir(), 0).unwrap();
        assert!(by_class(&g, "MiniMaxChunkFeedForward").is_empty(), "指定 1＝不切");
        let (g, _) = build(&json!({"prompt": "x", "ff_chunks": 8}), &dir(), 0).unwrap();
        assert_eq!(by_class(&g, "MiniMaxChunkFeedForward")[0]["inputs"]["chunks"], 8);
        // w4a8 也是小顯存版：沒指定就切 8；預設 int8 不切
        let (g, _) = build(&json!({"prompt": "x", "model": MODEL_W4A8}), &dir(), 0).unwrap();
        assert_eq!(by_class(&g, "UNETLoader")[0]["inputs"]["unet_name"], MODEL_W4A8);
        assert_eq!(by_class(&g, "MiniMaxChunkFeedForward")[0]["inputs"]["chunks"], 8, "w4a8 沒指定就切 8");
        assert!(by_class(&n, "MiniMaxChunkFeedForward").is_empty(), "int8 預設不切");
        assert_eq!(info["h3_mode"], "fl2v");
        assert_eq!(info["family"], "h3");
        assert_eq!(info["frames"], 243);
        // 少尾幀 → 擋下
        assert!(build(&json!({"h3_mode": "fl2v", "prompt": "x", "first": "a.png"}), &dir(), 0).is_err());
        // t2v 不接圖
        let (n, _) = build(&json!({"prompt": "x"}), &dir(), 0).unwrap();
        assert!(by_class(&n, "MiniMaxH3ImageToVideo")[0]["inputs"].get("first_frame").is_none());
        assert!(by_class(&n, "LoadImage").is_empty());
    }

    #[test]
    fn refmods_feed_the_guider_after_add_guide() {
        let p = json!({"h3_mode": "ref2v", "prompt": "<Picture 1> waves", "refs": {"images": ["a.png"]}, "pins": [{"image": "b.png", "t": 0}],
                       "refmods": ["paintdeck/pd_char_7", "paintdeck/pd_char_9"]});
        let (n, _) = build(&p, &dir(), 0).unwrap();
        let guider = by_class(&n, "BasicGuider")[0];
        let apply = node(&n, &guider["inputs"]["conditioning"]);
        assert_eq!(apply["class_type"], "MiniMaxH3RefModApply");
        let loader = node(&n, &apply["inputs"]["mods"]);
        assert_eq!((loader["inputs"]["mod_1"].as_str(), loader["inputs"]["mod_2"].as_str(), loader["inputs"]["mod_3"].as_str()),
                   (Some("paintdeck/pd_char_7"), Some("paintdeck/pd_char_9"), Some("(none)")));
        let before = node(&n, &apply["inputs"]["conditioning"])["class_type"].as_str().unwrap();
        assert!(matches!(before, "MiniMaxH3AddGuide" | "MiniMaxH3ReferenceToVideo"), "{before}");
        // SelfLift 也吃同一份
        let mut q = p.clone();
        q["selflift"] = json!(true);
        let (n, _) = build(&q, &dir(), 0).unwrap();
        let sl = &by_class(&n, "SelfLiftH3Sampler")[0]["inputs"];
        assert_eq!(node(&n, &sl["positive"])["class_type"], "MiniMaxH3RefModApply");
        // 沒有 RefMod：圖跟以前一樣
        let (n, _) = build(&json!({"prompt": "x"}), &dir(), 0).unwrap();
        assert!(by_class(&n, "MiniMaxH3RefModApply").is_empty() && by_class(&n, "MiniMaxH3RefModsLoader").is_empty());
        assert!(build(&json!({"prompt": "x", "refmods": ["../evil"]}), &dir(), 0).is_err());
    }

    #[test]
    fn ref2v_graph() {
        let p = json!({"h3_mode": "ref2v", "prompt": "<Picture 1> and <Picture 2> dance to <Audio 2>, moving like <Video 1>",
                       "refs": {"images": ["a.png", "b.png"], "videos": ["v.mp4"], "video_audio": [true], "audios": ["s.wav"]}});
        let (n, _) = build(&p, &dir(), 0).unwrap();
        let c = by_class(&n, "MiniMaxH3ReferenceToVideo");
        assert_eq!(c.len(), 1);
        let i = &c[0]["inputs"];
        for k in ["ref_images.ref_image_0", "ref_images.ref_image_1", "ref_videos.ref_video_0", "ref_video_audios.ref_video_audio_0", "ref_audios.ref_audio_0"] {
            assert!(i.get(k).is_some(), "少了 {k}");
        }
        assert_eq!(i["ref_videos.ref_video_0"][1], 0);
        assert_eq!(i["ref_video_audios.ref_video_audio_0"][1], 1);
        assert_eq!(i["ref_image_size"], "match");
        assert!(i.get("ref_images.ref_image_2").is_none());
    }

    #[test]
    fn keys_graph() {
        let p = json!({"h3_mode": "keys", "prompt": "<Picture 1> then <Picture 3>", "seconds": 10,
                       "keys": [{"image": "a.png", "secs": 0}, {"image": "b.png", "secs": 3}, {"image": "tall.png", "secs": 5}]});
        let (n, _) = build(&p, &dir(), 0).unwrap();
        let g = by_class(&n, "MiniMaxH3AddGuide");
        let mut idx: Vec<i64> = g.iter().map(|x| x["inputs"]["frame_idx"].as_i64().unwrap()).collect();
        idx.sort();
        assert_eq!(idx, vec![0, 72, 120]);
        let r = &by_class(&n, "MiniMaxH3ReferenceToVideo")[0]["inputs"];
        assert!(r.get("ref_images.ref_image_2").is_some(), "關鍵幀也要進 ref_images");
        // 串接：guider 接最後一個 AddGuide
        let guider = by_class(&n, "BasicGuider")[0];
        assert_eq!(node(&n, &guider["inputs"]["conditioning"])["class_type"], "MiniMaxH3AddGuide");
        // 秒數超出影片長度
        let bad = json!({"h3_mode": "keys", "prompt": "x", "seconds": 5, "keys": [{"image": "a.png", "secs": 0}, {"image": "b.png", "secs": 9}]});
        assert!(build(&bad, &dir(), 0).is_err());
        // 四捨五入後剛好等於總格數也算超出（審查第 10 點：10 秒＝243 格，10.11 秒 → 第 243 格越界）
        let edge = json!({"h3_mode": "keys", "prompt": "x", "seconds": 10, "keys": [{"image": "a.png", "secs": 0}, {"image": "b.png", "secs": 10.11}]});
        assert!(build(&edge, &dir(), 0).is_err());
        // 同一張圖用兩次：不去重，跟網頁的 <Picture N> 編號一致（審查第 9 點：A→B→A 網頁顯示 <Picture 3>）
        let aba = json!({"h3_mode": "keys", "prompt": "<Picture 1> <Picture 3>", "seconds": 10,
                         "keys": [{"image": "a.png", "secs": 0}, {"image": "b.png", "secs": 3}, {"image": "a.png", "secs": 6}]});
        let (n, _) = build(&aba, &dir(), 0).expect("A→B→A 要能送出");
        assert!(by_class(&n, "MiniMaxH3ReferenceToVideo")[0]["inputs"].get("ref_images.ref_image_2").is_some());
    }

    #[test]
    fn source_cut_to_length() {
        // 原影片比要做的影片長：先截到同樣格數再當引導（AddGuide 引導比影片長會直接報錯；動作控制的前處理也不用白跑整段）
        for mode in ["swap", "vfx", "style"] {
            let p = json!({"h3_mode": mode, "prompt": "<Picture 1> walks", "source": "src.mp4", "refs": {"images": ["a.png"]}, "seconds": 5});
            let (n, info) = build(&p, &dir(), 0).unwrap();
            let g = by_class(&n, "MiniMaxH3AddGuide");
            let cut = node(&n, &g[0]["inputs"]["image"]);
            assert_eq!(cut["class_type"], "ImageFromBatch", "{mode}");
            assert_eq!((cut["inputs"]["batch_index"].as_i64(), cut["inputs"]["length"].as_i64()), (Some(0), info["frames"].as_i64()), "{mode}");
            assert_eq!(node(&n, &cut["inputs"]["image"])["class_type"], "GetVideoComponents");
        }
        let p = json!({"h3_mode": "control", "prompt": "a dancer", "source": "dance.mp4", "control_type": "pose", "seconds": 5});
        let (n, info) = build(&p, &dir(), 0).unwrap();
        let cut = node(&n, &by_class(&n, "RTDETR_detect")[0]["inputs"]["image"]);
        assert_eq!((cut["class_type"].as_str(), cut["inputs"]["length"].as_i64()), (Some("ImageFromBatch"), info["frames"].as_i64()));
    }

    #[test]
    fn continue_graph() {
        let p = json!({"h3_mode": "continue", "prompt": "x", "prev": "last.mp4", "continue_audio": true});
        let (n, _) = build(&p, &dir(), 0).unwrap();
        assert_eq!(by_class(&n, "LoadVideo")[0]["inputs"]["file"], "last.mp4");
        let tail = by_class(&n, "ImageFromBatch").into_iter().find(|x| x["inputs"]["length"] == CONTINUE_FRAMES).unwrap();
        assert_eq!(tail["inputs"]["batch_index"], -CONTINUE_FRAMES);
        let g = by_class(&n, "MiniMaxH3AddGuide");
        assert_eq!(g.len(), 1);
        assert_eq!(g[0]["inputs"]["frame_idx"], 0);
        // 聲音只取上一段最後 22 格那一截，不能整條從 0 秒貼上去
        let trim = node(&n, &g[0]["inputs"]["audio"]);
        assert_eq!(trim["class_type"], "TrimAudioDuration");
        let secs = CONTINUE_FRAMES as f64 / FPS as f64;
        assert_eq!(trim["inputs"]["start_index"].as_f64(), Some(-secs));
        assert_eq!(trim["inputs"]["duration"].as_f64(), Some(secs));
        assert_eq!(trim["inputs"]["audio"][1], 1);
    }

    #[test]
    fn two_pass_graph() {
        let p = json!({"h3_mode": "ref2v", "prompt": "<Picture 1>", "refs": {"images": ["a.png"]}, "two_pass": true, "quality": "high", "steps": 8});
        let (n, info) = build(&p, &dir(), 0).unwrap();
        assert_eq!(by_class(&n, "SplitSigmas")[0]["inputs"]["step"], 8);
        assert_eq!(by_class(&n, "BasicScheduler")[0]["inputs"]["steps"], 12);
        assert_eq!(by_class(&n, "SamplerCustomAdvanced").len(), 2);
        assert_eq!(by_class(&n, "MinimaxH3LatentUpscaler3D")[0]["inputs"]["mode.scale"], 1.5);
        // 一采在低解析度：放大 1.5 倍＝最後的尺寸
        let r = &by_class(&n, "MiniMaxH3ReferenceToVideo")[0]["inputs"];
        assert_eq!((r["width"].as_i64(), r["height"].as_i64()), (Some(896), Some(512)));
        assert_eq!((info["width"].as_i64(), info["height"].as_i64()), (Some(1344), Some(768)));
        let bad = json!({"h3_mode": "i2v", "prompt": "x", "first": "a.png", "two_pass": true});
        assert!(build(&bad, &dir(), 0).is_err());
        // 記錄的尺寸＝一采×1.5（雲端實測：標準畫質 16:9 一采 704×384，成品 1056×576，舊的記成 1056×608）
        let std = json!({"h3_mode": "t2v", "prompt": "x", "two_pass": true, "quality": "std", "aspect": "16:9"});
        let (n, info) = build(&std, &dir(), 0).unwrap();
        let c = &by_class(&n, "MiniMaxH3ImageToVideo")[0]["inputs"];
        assert_eq!((c["width"].as_i64(), c["height"].as_i64()), (Some(704), Some(384)));
        assert_eq!((info["width"].as_i64(), info["height"].as_i64()), (Some(1056), Some(576)));
    }

    fn board(items: Value) -> Value {
        json!({"h3_mode": "board", "prompt": "x", "seconds": 5, "items": items})
    }

    #[test]
    fn board_keyframe_path() {
        // 只有首尾幀：走 ImageToVideo（官方 FL2VA），沒有參考
        let p = board(json!([{"kind": "image", "name": "b.png", "use": "anchor", "secs": -1}, {"kind": "image", "name": "tall.png", "use": "anchor", "secs": 0}]));
        let (n, info) = build(&p, &dir(), 0).unwrap();
        let c = &by_class(&n, "MiniMaxH3ImageToVideo")[0]["inputs"];
        assert_eq!(node(&n, &c["first_frame"])["inputs"]["image"], "tall.png");
        assert_eq!(node(&n, &c["last_frame"])["inputs"]["image"], "b.png");
        assert!(by_class(&n, "MiniMaxH3ReferenceToVideo").is_empty() && by_class(&n, "MiniMaxH3AddGuide").is_empty());
        assert!(info["height"].as_i64() > info["width"].as_i64(), "畫布照首幀（直的）");
        // 什麼都沒放＝文生影片
        let (n, _) = build(&board(json!([])), &dir(), 0).unwrap();
        assert!(by_class(&n, "MiniMaxH3ImageToVideo")[0]["inputs"].get("first_frame").is_none());
    }

    #[test]
    fn board_everything_together() {
        // 參考圖＋首幀＋中間釘圖＋參考影片（含原聲）＋音色＋釘住的聲音＋接續：全部疊在同一支
        let p = board(json!([
            {"kind": "image", "name": "a.png", "use": "ref", "role": "character"},
            {"kind": "image", "name": "tall.png", "use": "anchor", "secs": 2.5},
            {"kind": "video", "name": "move.mp4", "use": "ref", "audio": true},
            {"kind": "audio", "name": "voice.wav", "use": "ref"},
            {"kind": "audio", "name": "song.wav", "use": "anchor", "secs": 1},
            {"kind": "video", "name": "last.mp4", "use": "continue", "audio": false},
        ]));
        let (n, _) = build(&p, &dir(), 0).unwrap();
        let r = &by_class(&n, "MiniMaxH3ReferenceToVideo")[0]["inputs"];
        // 圖照素材板順序：<Picture 1>＝a.png、<Picture 2>＝釘的 tall.png
        assert_eq!(node(&n, &r["ref_images.ref_image_0"])["inputs"]["image"], "a.png");
        assert_eq!(node(&n, &r["ref_images.ref_image_1"])["inputs"]["image"], "tall.png");
        assert_eq!(r["ref_video_audios.ref_video_audio_0"][1], 1);
        assert_eq!(node(&n, &r["ref_audios.ref_audio_0"])["inputs"]["audio"], "voice.wav");
        let g = by_class(&n, "MiniMaxH3AddGuide");
        assert_eq!(g.len(), 3, "釘圖、釘聲音、接續各一個");
        let idx: Vec<i64> = g.iter().map(|x| x["inputs"]["frame_idx"].as_i64().unwrap()).collect();
        assert!(idx.contains(&60) && idx.contains(&24) && idx.contains(&0), "{idx:?}");
        let la = by_class(&n, "LoadAudio").into_iter().find(|x| x["inputs"]["audio"] == "song.wav").unwrap();
        assert!(g.iter().any(|x| x["inputs"].get("audio").is_some_and(|a| node(&n, a) == la) && x["inputs"]["frame_idx"] == 24));
        // 提示詞提到不存在的素材照樣擋
        let mut bad = p.clone();
        bad["prompt"] = json!("<Picture 3>");
        assert!(build(&bad, &dir(), 0).unwrap_err().0.contains("<Picture 3>"));
    }

    #[test]
    fn board_guide_and_rules() {
        let swap = board(json!([{"kind": "image", "name": "a.png", "use": "ref"}, {"kind": "video", "name": "src.mp4", "use": "guide", "lora": "swap", "audio": true}]));
        let (n, info) = build(&swap, &dir(), 0).unwrap();
        assert!(info["prompt"].as_str().unwrap().starts_with("body_swap:"));
        assert_eq!(by_class(&n, "LoraLoaderModelOnly")[0]["inputs"]["lora_name"], MODE_LORAS[0].1);
        let g = by_class(&n, "MiniMaxH3AddGuide");
        assert_eq!((g.len(), g[0]["inputs"]["frame_idx"].as_i64()), (1, Some(0)));
        // 最後一幀釘在參考路：frame_idx -1
        let last = board(json!([{"kind": "image", "name": "a.png", "use": "ref"}, {"kind": "image", "name": "b.png", "use": "anchor", "secs": -1}]));
        let (n, _) = build(&last, &dir(), 0).unwrap();
        assert_eq!(by_class(&n, "MiniMaxH3AddGuide")[0]["inputs"]["frame_idx"], -1);
        // 骨架控制
        let ctl = board(json!([{"kind": "video", "name": "dance.mp4", "use": "control"}]));
        let (n, _) = build(&ctl, &dir(), 0).unwrap();
        assert_eq!(by_class(&n, "MiniMaxH3FunControlNetApply").len(), 1);
        // 擋下的組合
        let e = |items: Value| build(&board(items), &dir(), 0).unwrap_err().0;
        assert!(e(json!([{"kind": "video", "name": "a.mp4", "use": "continue"}, {"kind": "video", "name": "b.mp4", "use": "guide"}])).contains("只能放一段"));
        assert!(e(json!([{"kind": "video", "name": "a.mp4", "use": "continue"}, {"kind": "image", "name": "a.png", "use": "anchor", "secs": 0}])).contains("第 0 秒"));
        assert!(e(json!([{"kind": "image", "name": "a.png", "use": "anchor", "secs": 0}, {"kind": "image", "name": "b.png", "use": "anchor", "secs": 0}])).contains("同一個時間點"));
        // 中間的時間點也算；差不到一格（2.5 秒和 2.51 秒都是第 60 格）也算同一格
        assert!(e(json!([{"kind": "image", "name": "a.png", "use": "anchor", "secs": 2.5}, {"kind": "image", "name": "b.png", "use": "anchor", "secs": 2.51}])).contains("同一個時間點"));
        assert!(build(&board(json!([{"kind": "image", "name": "a.png", "use": "anchor", "secs": 2.5}, {"kind": "image", "name": "b.png", "use": "anchor", "secs": 3.0}])), &dir(), 0).is_ok());
        assert!(e(json!([{"kind": "video", "name": "src.mp4", "use": "guide", "lora": "swap"}])).contains("角色圖"));
        assert!(e(json!([{"kind": "image", "name": "a.png", "use": "anchor", "secs": 30}])).contains("超出"));
        let (_, info) = build(&board(json!([{"kind": "audio", "name": "a.wav", "use": "ref"}])), &dir(), 0).unwrap();
        assert!(info["warnings"][0].as_str().unwrap().contains("只有參考聲音"));
        assert!(e(json!([{"kind": "image", "name": "a.png", "use": "fly"}])).contains("看不懂"));
        // 二采只能用在純文生／純參考
        let mut two = board(json!([{"kind": "image", "name": "a.png", "use": "ref"}]));
        two["two_pass"] = json!(true);
        assert!(build(&two, &dir(), 0).is_ok());
        let mut two = last.clone();
        two["two_pass"] = json!(true);
        assert!(build(&two, &dir(), 0).is_err());
    }

    #[test]
    fn selflift_and_speedup_graph() {
        let p = json!({"h3_mode": "i2v", "prompt": "x", "first": "a.png", "selflift": true, "speedup": true, "steps": 12, "sampler": "res_multistep",
                       "loras": [{"name": "a.safetensors", "strength": 0.5}], "shift_video": 5});
        let (n, info) = build(&p, &dir(), 0).unwrap();
        assert_eq!(info["selflift"], true);
        let sl = &by_class(&n, "SelfLiftH3Sampler")[0]["inputs"];
        assert_eq!(sl["transition_step"], 6);
        assert_eq!(sl["upscaler_model"], UPSCALER);
        assert_eq!(node(&n, &sl["negative"])["class_type"], "ConditioningZeroOut");
        assert_eq!(node(&n, &sl["sampler"])["inputs"]["sampler_name"], "euler");
        assert_eq!(node(&n, &sl["sigmas"])["inputs"]["steps"], 12);
        // 成品從 SelfLift 出來，沒有 SamplerCustomAdvanced
        assert_eq!(node(&n, &by_class(&n, "VAEDecode")[0]["inputs"]["samples"])["class_type"], "SelfLiftH3Sampler");
        assert!(by_class(&n, "SamplerCustomAdvanced").is_empty());
        // 加速節點在 LoRA 後、SigmaShift 前
        let shift = by_class(&n, "MiniMaxH3SigmaShift")[0];
        let bsa = node(&n, &shift["inputs"]["model"]);
        assert_eq!(bsa["class_type"], "BlockSparseAttention");
        assert_eq!(bsa["inputs"]["selection"], "sol-attn");
        let mab = node(&n, &bsa["inputs"]["model"]);
        assert_eq!(mab["class_type"], "ModelAttentionBackend");
        assert_eq!(node(&n, &mab["inputs"]["model"])["class_type"], "LoraLoaderModelOnly");
        // 不能跟二采一起、步數太少擋下
        let both = json!({"prompt": "x", "selflift": true, "two_pass": true});
        assert!(build(&both, &dir(), 0).is_err());
        assert!(build(&json!({"prompt": "x", "selflift": true, "steps": 1}), &dir(), 0).is_err());
        let (n, _) = build(&json!({"prompt": "x", "selflift": true, "steps": 2}), &dir(), 0).unwrap();
        assert_eq!(by_class(&n, "SelfLiftH3Sampler")[0]["inputs"]["transition_step"], 1);
        // 沒開就沒有這些節點
        let (n, _) = build(&json!({"prompt": "x"}), &dir(), 0).unwrap();
        assert!(by_class(&n, "SelfLiftH3Sampler").is_empty() && by_class(&n, "BlockSparseAttention").is_empty());
    }

    #[test]
    fn missing_refs_checks() {
        assert_eq!(missing_refs("<Picture 1> <Picture 3>", 2, 0, 0), vec!["<Picture 3>"]);
        assert!(missing_refs("<Audio 1> sings", 0, 1, 1).is_empty());
        assert_eq!(missing_refs("<Video 2> <Video 2>", 0, 1, 0), vec!["<Video 2>"]);
        assert_eq!(missing_refs("<Picture 0>", 3, 0, 0), vec!["<Picture 0>"]);
        // 送出時擋下
        let p = json!({"h3_mode": "ref2v", "prompt": "<Picture 3>", "refs": {"images": ["a.png", "b.png"]}});
        assert!(build(&p, &dir(), 0).unwrap_err().0.contains("<Picture 3>"));
    }

    #[test]
    fn limits() {
        let imgs: Vec<String> = (0..10).map(|i| format!("{i}.png")).collect();
        assert!(build(&json!({"h3_mode": "ref2v", "prompt": "x", "refs": {"images": imgs}}), &dir(), 0).is_err());
        let imgs: Vec<String> = (0..9).map(|i| format!("{i}.png")).collect();
        let p = json!({"h3_mode": "ref2v", "prompt": "x", "refs": {"images": imgs, "videos": ["a", "b", "c"], "audios": ["d"]}});
        assert!(build(&p, &dir(), 0).unwrap().1["warnings"][0].as_str().unwrap().contains("12"), "總數只是官方建議");
        assert!(build(&json!({"h3_mode": "nope", "prompt": "x"}), &dir(), 0).is_err());
        assert!(build(&json!({"h3_mode": "t2v", "prompt": " "}), &dir(), 0).is_err());
    }

    #[test]
    fn free_size_replaces_quality_and_ratio() {
        let p = json!({"h3_mode": "i2v", "prompt": "x", "first": "tall.png", "quality": "high", "size": "960x544"});
        let (n, info) = build(&p, &dir(), 0).unwrap();
        assert_eq!((info["width"].as_i64(), info["height"].as_i64()), (Some(960), Some(544)));
        assert_eq!(by_class(&n, "MiniMaxH3ImageToVideo")[0]["inputs"]["width"], 960);
        for (size, near) in [(json!("950x544"), "960x544"), (json!([33, 20000]), "32x16384")] {
            assert!(build(&json!({"prompt": "x", "size": size}), &dir(), 0).unwrap_err().0.contains(near), "{size}");
        }
        assert!(build(&json!({"prompt": "x", "size": "大"}), &dir(), 0).is_err());
        // 二採：指定的是成品尺寸
        let (n, info) = build(&json!({"prompt": "x", "two_pass": true, "size": "1344x768", "upscale": 2, "refine_steps": 6, "steps": 10, "upscaler": "h3/up.safetensors"}), &dir(), 0).unwrap();
        assert_eq!((info["width"].as_i64(), info["height"].as_i64()), (Some(1344), Some(768)));
        assert_eq!(by_class(&n, "MiniMaxH3ImageToVideo")[0]["inputs"]["width"], 672);
        assert_eq!(by_class(&n, "BasicScheduler")[0]["inputs"]["steps"], 16);
        let up = &by_class(&n, "MinimaxH3LatentUpscaler3D")[0]["inputs"];
        assert_eq!((up["scale"].as_f64(), up["model_name"].as_str()), (Some(2.0), Some("h3/up.safetensors")));
        // 只換像素數：比例照首幀；比例可以是任何寬:高
        let (_, info) = build(&json!({"prompt": "x", "megapixels": 1.5, "aspect": "2:1"}), &dir(), 0).unwrap();
        let (w, h) = (info["width"].as_f64().unwrap(), info["height"].as_f64().unwrap());
        assert!((w / h - 2.0).abs() < 0.05 && (w * h / 1_048_576.0 - 1.5).abs() < 0.05, "{w}x{h}");
    }

    #[test]
    fn sampling_and_files_are_free() {
        let loras: Vec<Value> = (0..40).map(|i| json!({"name": format!("l{i}.safetensors"), "strength": -3.5})).collect();
        let p = json!({"prompt": "x", "steps": 150, "sampler": "my_new_sampler", "scheduler": "kl_optimal", "shift_video": 3, "te": "own.gguf", "vae": "h3\\v.safetensors", "audio_vae": "a.safetensors", "loras": loras, "silent": true});
        let (n, _) = build(&p, &dir(), 0).unwrap();
        assert_eq!(by_class(&n, "BasicScheduler")[0]["inputs"]["steps"], 150);
        assert_eq!(by_class(&n, "KSamplerSelect")[0]["inputs"]["sampler_name"], "my_new_sampler");
        assert_eq!(by_class(&n, "LoraLoaderModelOnly").len(), 40);
        assert_eq!(by_class(&n, "CLIPLoaderGGUF")[0]["inputs"]["clip_name"], "own.gguf");
        assert_eq!(node(&n, &by_class(&n, "VAEDecode")[0]["inputs"]["vae"])["inputs"]["vae_name"], "h3\\v.safetensors");
        // 無聲：不解碼聲音，成片沒有音軌
        assert!(by_class(&n, "VAEDecodeAudio").is_empty() && by_class(&n, "CreateVideo")[0]["inputs"].get("audio").is_none());
        for (k, v) in [("vae", "../x.safetensors"), ("audio_vae", "C:/x.safetensors"), ("te", "/etc/x")] {
            assert!(build(&json!({"prompt": "x", k: v}), &dir(), 0).is_err(), "{k}");
        }
    }

    #[test]
    fn cfg_uses_negative_in_every_path() {
        // cfg 1：跟以前一樣，負面只提醒
        let (n, info) = build(&json!({"prompt": "x", "cfg": 1, "negative": "blurry"}), &dir(), 0).unwrap();
        assert!(by_class(&n, "CFGGuider").is_empty() && info["warnings"].is_array());
        // 沒寫負面：文字歸零
        let (n, _) = build(&json!({"prompt": "x", "cfg": 3.5}), &dir(), 0).unwrap();
        let g = &by_class(&n, "CFGGuider")[0]["inputs"];
        assert_eq!((g["cfg"].as_f64(), node(&n, &g["negative"])["class_type"].as_str()), (Some(3.5), Some("ConditioningZeroOut")));
        // 寫了負面：參考和釘圖兩邊都接
        let mut p = board(json!([{"kind": "image", "name": "a.png", "use": "ref"}, {"kind": "image", "name": "b.png", "use": "anchor", "secs": 2}]));
        p["cfg"] = json!(4);
        p["negative"] = json!("blurry");
        let (n, _) = build(&p, &dir(), 0).unwrap();
        let g = &by_class(&n, "CFGGuider")[0]["inputs"];
        for (side, text) in [("positive", "x"), ("negative", "blurry")] {
            let guide = node(&n, &g[side]);
            assert_eq!((guide["class_type"].as_str(), guide["inputs"]["frame_idx"].as_i64()), (Some("MiniMaxH3AddGuide"), Some(48)));
            let cond = node(&n, &guide["inputs"]["positive"]);
            assert_eq!(cond["inputs"]["prompt"], text);
            assert!(cond["inputs"].get("ref_images.ref_image_1").is_some());
        }
        // 兩段式：負面另存一份條件檔
        let sp = build_split(&p, &dir(), 0, "t", true).unwrap();
        assert_eq!(sp.negative, Some(("t_neg_00001_.safetensors".into(), "t_neg.safetensors".into())));
        assert_eq!(by_class(&sp.encode_nodes, "SaveConditioning").len(), 2);
        assert_eq!(by_class(&sp.sample_nodes, "ConditioningLoader").len(), 2);
        assert_eq!(by_class(&sp.sample_nodes, "AnimaH3AddRefLatents").len(), 2);
        // SelfLift 自己吃 cfg
        p["selflift"] = json!(true);
        let (n, _) = build(&p, &dir(), 0).unwrap();
        let sl = &by_class(&n, "SelfLiftH3Sampler")[0]["inputs"];
        assert_eq!((sl["cfg"].as_f64(), node(&n, &sl["negative"])["class_type"].as_str()), (Some(4.0), Some("MiniMaxH3AddGuide")));
        assert!(build(&json!({"prompt": "x", "cfg": 101}), &dir(), 0).is_err());
    }

    #[test]
    fn pins_without_reference_and_many_refs() {
        // 只釘不參考：不佔 9 張的名額，<Picture N> 也不算它
        let mut items: Vec<Value> = (0..20).map(|i| json!({"kind": "image", "name": "a.png", "use": "anchor", "secs": i as f64 * 0.2, "as_ref": false})).collect();
        let (n, _) = build(&board(json!(items)), &dir(), 0).unwrap();
        assert_eq!(by_class(&n, "MiniMaxH3AddGuide").len(), 20);
        assert!(by_class(&n, "MiniMaxH3ReferenceToVideo")[0]["inputs"].get("ref_images.ref_image_0").is_none());
        // 9 張參考圖的兩段式：分兩顆接，最後生效的順序是 1～9
        items = (0..9).map(|i| json!({"kind": "image", "name": format!("r{i}.png"), "use": "ref"})).collect();
        let sp = build_split(&board(json!(items)), &dir(), 0, "t", true).unwrap();
        let last = &node(&sp.sample_nodes, &by_class(&sp.sample_nodes, "BasicGuider")[0]["inputs"]["conditioning"])["inputs"];
        assert_eq!(node(&sp.sample_nodes, &last["image_1"])["inputs"]["image"], "r0.png");
        let before = &node(&sp.sample_nodes, &last["positive"])["inputs"];
        assert_eq!(node(&sp.sample_nodes, &before["image_1"])["inputs"]["image"], "r8.png");
        // 接著拍可以再加控制影片
        assert!(build(&board(json!([{"kind": "video", "name": "a.mp4", "use": "continue"}, {"kind": "video", "name": "d.mp4", "use": "control"}])), &dir(), 0).is_ok());
    }

    #[test]
    fn motion_takes_pins_and_other_lengths() {
        let motion = |n: usize| (0..n).map(|_| json!({"kind": "image", "use": "motion", "name": "a.png"})).collect::<Vec<_>>();
        let mut items = motion(39);
        items.push(json!({"kind": "image", "use": "anchor", "name": "b.png", "secs": 2}));
        items.push(json!({"kind": "image", "use": "anchor", "name": "tall.png", "secs": -1}));
        let (n, info) = build(&board(json!(items)), &dir(), 0).unwrap();
        let mut idx: Vec<i64> = by_class(&n, "MiniMaxH3AddGuide").iter().map(|g| g["inputs"]["frame_idx"].as_i64().unwrap()).collect();
        idx.sort_unstable();
        // 時間點照成片算：第 2 秒＝前段 39 格之後的第 48 格，最後一格＝成片的最後一格
        assert_eq!((idx, info["frames"].as_i64()), (vec![0, 39 + 48, 39 + 119], Some(120)));
        assert!(build(&board(json!(motion(23))), &dir(), 0).unwrap_err().0.contains("22"));
        // 接著上一支：可以多拿幾格
        let (n, _) = build(&json!({"h3_mode": "continue", "prompt": "x", "prev": "p.mp4", "continue_frames": 39}), &dir(), 0).unwrap();
        assert_eq!(by_class(&n, "ImageFromBatch")[0]["inputs"]["batch_index"], -39);
        assert!(build(&json!({"h3_mode": "continue", "prompt": "x", "prev": "p.mp4", "continue_frames": 30}), &dir(), 0).is_err());
    }

    #[test]
    fn each_speedup_has_its_own_switch() {
        let has = |p: Value| {
            let (n, _) = build(&p, &dir(), 0).unwrap();
            (by_class(&n, "ModelAttentionBackend").first().map(|x| x["inputs"]["attention"].as_str().unwrap().to_string()), by_class(&n, "BlockSparseAttention").len())
        };
        assert_eq!(has(json!({"prompt": "x", "speedup": true})), (Some("comfy kitchen attention".into()), 1));
        assert_eq!(has(json!({"prompt": "x", "speedup": true, "sparse_attention": false})), (Some("comfy kitchen attention".into()), 0));
        assert_eq!(has(json!({"prompt": "x", "speedup": true, "attention_backend": false})), (None, 1));
        assert_eq!(has(json!({"prompt": "x", "attention_backend": "pytorch attention"})), (Some("pytorch attention".into()), 0));
        assert_eq!(has(json!({"prompt": "x", "sparse_attention": true})), (None, 1));
    }

    #[test]
    fn overrides_change_values_only() {
        let go = |extra: Value| {
            let mut p = json!({"prompt": "x", "poster": "p1", "seed": 5, "loras": [{"name": "h3/a.safetensors"}, {"name": "b.safetensors"}]});
            for (k, v) in extra.as_object().unwrap() {
                p[k] = v.clone();
            }
            build(&p, &dir(), 0)
        };
        let (n, info) = go(json!({"speedup": true, "overrides": [
            {"class": "BlockSparseAttention", "inputs": {"selection.tau": 0.9, "verbose": true}},
            {"class": "LoraLoaderModelOnly", "title": "b.safetensors", "inputs": {"strength_model": 0.2}},
            {"class": "VAELoader", "title": "影片 VAE", "inputs": {"vae_name": "sub/v.safetensors"}},
            {"class": "SaveVideo", "inputs": {"filename_prefix": "clips/%date:yyyy-MM-dd%/a", "format": "mp4"}},
            {"class": "CreateVideo", "inputs": {"fps": 12}}, {"class": "RandomNoise", "inputs": {"noise_seed": 99}}]})).unwrap();
        assert_eq!(by_class(&n, "BlockSparseAttention")[0]["inputs"]["selection.tau"], 0.9);
        let strength: Vec<f64> = by_class(&n, "LoraLoaderModelOnly").iter().map(|l| l["inputs"]["strength_model"].as_f64().unwrap()).collect();
        assert_eq!(strength, [1.0, 0.2]);
        let vaes: Vec<&str> = by_class(&n, "VAELoader").iter().map(|l| l["inputs"]["vae_name"].as_str().unwrap()).collect();
        assert_eq!(vaes, ["sub/v.safetensors", AVAE]);
        assert_eq!(by_class(&n, "SaveVideo")[0]["inputs"]["filename_prefix"], "clips/%date:yyyy-MM-dd%/a");
        assert_eq!((info["fps"].as_i64(), info["seed"].as_i64()), (Some(12), Some(99)), "紀錄跟送出的一致");
        // 擋下：連線、路徑逃逸、繪匣管理的檔名、對不到的節點、不分哪一顆的換檔
        let e = |o: Value| go(json!({"overrides": [o]})).unwrap_err().0;
        assert!(e(json!({"class": "KSamplerSelect", "inputs": {"sampler_name": ["1", 0]}})).contains("連線"));
        assert!(e(json!({"class": "VAEDecode", "inputs": {"vae": "x"}})).contains("別的節點"));
        for prefix in ["../x", "/abs/x", "C:/x", "a/../../x", "a\\..\\x", "a//x", "AnimaWeb/_poster/x", "%a/../b%", "a:b"] {
            assert!(e(json!({"class": "SaveVideo", "inputs": {"filename_prefix": prefix}})).contains("不能用"), "{prefix}");
        }
        assert!(e(json!({"class": "UNETLoader", "inputs": {"unet_name": "..\\..\\x.safetensors"}})).contains("不能用"));
        assert!(e(json!({"class": "SaveImage", "inputs": {"filename_prefix": "mine"}})).contains("封面"));
        assert!(e(json!({"class": "SaveConditioning", "inputs": {"filename_prefix": "x"}})).contains("繪匣管理"));
        assert!(e(json!({"class": "Nope", "inputs": {"a": 1}})).contains("現有節點"));
        assert!(e(json!({"class": "VAELoader", "inputs": {"vae_name": "v.safetensors"}})).contains("聲音 VAE"));
        assert!(e(json!({"class": "KSamplerSelect"})).contains("inputs"));
        // 素材載入：只收沒有路徑的檔名
        let li = |v: &str| build(&json!({"h3_mode": "i2v", "first": "a.png", "prompt": "x", "overrides": [{"class": "LoadImage", "inputs": {"image": v}}]}), &dir(), 0);
        assert!(li("h3_ab.png").is_ok() && li("sub/h3_ab.png").is_err() && li("../h3_ab.png").is_err());
    }

    /// 每條連線都要指到還在的節點
    fn links_ok(n: &Map<String, Value>) {
        for v in n.values().flat_map(|x| x["inputs"].as_object().unwrap().values()).filter_map(Value::as_array) {
            assert!(n.contains_key(v[0].as_str().unwrap()), "斷線：{v:?}");
        }
    }

    #[test]
    fn disable_passes_through_or_explains() {
        let p = json!({"h3_mode": "control", "prompt": "x", "first": "a.png", "source": "d.mp4", "control_type": "pose", "poster": "p1", "save_last": true, "speedup": true, "shift_video": 5, "ff_chunks": 4,
                       "loras": [{"name": "a.safetensors"}, {"name": "b.safetensors"}]});
        let go = |d: Value| {
            let mut q = p.clone();
            q["disable"] = d;
            build(&q, &dir(), 0)
        };
        let (n, info) = go(json!(["ModelAttentionBackend", {"class": "LoraLoaderModelOnly", "title": "a.safetensors"}, "MiniMaxH3FunControlNetApply", {"class": "SaveImage", "title": "封面"}, "MiniMaxH3RefModApply"])).unwrap();
        links_ok(&n);
        assert!(by_class(&n, "ModelAttentionBackend").is_empty() && by_class(&n, "MiniMaxH3FunControlNetApply").is_empty());
        assert_eq!(by_class(&n, "LoraLoaderModelOnly")[0]["inputs"]["lora_name"], "b.safetensors");
        // 只給控制用的載入、骨架節點一起拿掉；尾格那張還在
        assert!(by_class(&n, "ModelPatchLoader").is_empty() && by_class(&n, "SDPoseKeypointExtractor").is_empty() && by_class(&n, "LoadVideo").is_empty());
        assert_eq!(by_class(&n, "SaveImage").len(), 1);
        assert!(info["warnings"][0].as_str().unwrap().contains("MiniMaxH3RefModApply"), "本來就沒有：提醒");
        for (class, tip) in [("VAEDecode", "直通"), ("VAEDecodeAudio", "silent"), ("SaveVideo", "直通"), ("KSamplerSelect", "直通"), ("SamplerCustomAdvanced", "直通")] {
            assert!(go(json!([class])).unwrap_err().0.contains(tip), "{class}");
        }
        assert!(go(json!([{"class": "ImageFromBatch", "title": "封面"}])).unwrap_err().0.contains("SaveImage"));
        // 兩段式：覆寫和略過兩張圖都算，任一張對到就好
        let q = json!({"h3_mode": "fl2v", "prompt": "x", "first": "a.png", "last": "b.png", "overrides": [{"class": "CLIPLoader", "inputs": {"device": "cpu"}}, {"class": "KSamplerSelect", "inputs": {"sampler_name": "lcm"}}], "disable": [{"class": "MiniMaxH3AddGuide", "title": "尾幀"}]});
        let sp = build_split(&q, &dir(), 0, "t", true).unwrap();
        links_ok(&sp.sample_nodes);
        assert_eq!(by_class(&sp.encode_nodes, "CLIPLoader")[0]["inputs"]["device"], "cpu");
        assert_eq!(by_class(&sp.sample_nodes, "KSamplerSelect")[0]["inputs"]["sampler_name"], "lcm");
        assert_eq!(by_class(&sp.sample_nodes, "MiniMaxH3AddGuide").len(), 1);
        // 預覽列得出名稱和能不能略過
        let b = build_titled(&p, &dir(), 0).unwrap();
        let rows = patch::describe(&b.nodes, &b.titles);
        let row = |class: &str, title: &str| rows.as_object().unwrap().values().find(|r| r["class"] == class && r["title"] == title).unwrap()["can_disable"] == true;
        assert!(row("SaveImage", "封面") && !row("ImageFromBatch", "封面") && row("LoraLoaderModelOnly", "a.safetensors") && !row("VAELoader", "影片 VAE"));
    }

    #[test]
    fn loras_chain() {
        let p = json!({"prompt": "x", "loras": [{"name": "a.safetensors", "strength": 0.5}, {"name": "b.safetensors", "strength": 1}]});
        let (n, _) = build(&p, &dir(), 0).unwrap();
        let l = by_class(&n, "LoraLoaderModelOnly");
        assert_eq!(l.len(), 2);
        let guider = by_class(&n, "BasicGuider")[0];
        let last = node(&n, &guider["inputs"]["model"]);
        assert_eq!(last["inputs"]["lora_name"], "b.safetensors");
        assert_eq!(node(&n, &last["inputs"]["model"])["inputs"]["lora_name"], "a.safetensors");
        assert_eq!(node(&n, &l[0]["inputs"]["model"])["class_type"], "UNETLoader");
    }

    #[test]
    fn swap_graph() {
        let p = json!({"h3_mode": "swap", "prompt": "<Picture 1> walks", "source": "src.mp4", "refs": {"images": ["a.png"]}, "src_wh": [720, 1280]});
        let (n, info) = build(&p, &dir(), 0).unwrap();
        assert!(info["prompt"].as_str().unwrap().starts_with("body_swap:"));
        assert_eq!(by_class(&n, "LoraLoaderModelOnly")[0]["inputs"]["lora_name"], MODE_LORAS[0].1);
        let g = by_class(&n, "MiniMaxH3AddGuide");
        assert_eq!(g[0]["inputs"]["frame_idx"], 0);
        assert!(info["height"].as_i64() > info["width"].as_i64(), "比例跟原影片走");
        assert!(build(&json!({"h3_mode": "swap", "prompt": "x", "source": "src.mp4"}), &dir(), 0).is_err());
    }

    #[test]
    fn live_and_official_turbo() {
        let p = json!({"h3_mode": "live", "prompt": "Animate <Picture 1> with a locked-off camera", "refs": {"images": ["a.png"]}, "model": OFFICIAL_REF2VA});
        let (n, info) = build(&p, &dir(), 0).unwrap();
        assert!(info["prompt"].as_str().unwrap().starts_with("live_wallpaper:"));
        assert_eq!(by_class(&n, "MiniMaxH3ReferenceToVideo")[0]["inputs"]["ref_image_size"], "max");
        let names: Vec<&str> = by_class(&n, "LoraLoaderModelOnly").iter().map(|l| l["inputs"]["lora_name"].as_str().unwrap()).collect();
        assert!(names.contains(&TURBO_REF2VA) && names.contains(&MODE_LORAS[3].1), "{names:?}");
        // 10Eros 不補 Turbo
        let p = json!({"h3_mode": "live", "prompt": "x", "refs": {"images": ["a.png"]}});
        let (n, _) = build(&p, &dir(), 0).unwrap();
        assert!(!by_class(&n, "LoraLoaderModelOnly").iter().any(|l| l["inputs"]["lora_name"] == TURBO_REF2VA));
        // 官方 ref2va 的其他精度（下載中心抓得到的 bf16、子資料夾裡的）一樣補 Turbo；烤好 Turbo 的、10Eros 不補
        assert!(official_ref2va("minimax_h3_ref2va_bf16.safetensors") && official_ref2va("h3\\Minimax_H3_Ref2VA_pruned_w4a8.safetensors") && official_ref2va(OFFICIAL_REF2VA));
        assert!(!official_ref2va(TURBO_REF2VA) && !official_ref2va(MODEL) && !official_ref2va("minimax_h3_ref2va_turbo_int8.safetensors"));
        assert!(build(&json!({"h3_mode": "live", "prompt": "x"}), &dir(), 0).is_err());
    }

    #[test]
    fn control_graph() {
        let p = json!({"h3_mode": "control", "prompt": "a dancer", "source": "dance.mp4", "control_type": "pose"});
        let (n, _) = build(&p, &dir(), 0).unwrap();
        let c = by_class(&n, "MiniMaxH3FunControlNetApply");
        assert_eq!(c.len(), 1);
        assert_eq!(node(&n, &c[0]["inputs"]["control_video"])["class_type"], "SDPoseDrawKeypoints");
        let guider = by_class(&n, "BasicGuider")[0];
        assert_eq!(node(&n, &guider["inputs"]["model"])["class_type"], "MiniMaxH3FunControlNetApply");
        assert_eq!(by_class(&n, "ModelPatchLoader")[0]["inputs"]["name"], CONTROL_PATCH);
    }

    #[test]
    fn control_with_first_uses_i2v() {
        // 動作控制：首幀＋深度控制走圖生影片（2026-10-31 PB／PD 實測就是這樣接的）；沒首幀照舊走參考生影片
        let d = std::env::temp_dir().join(format!("h3_ctl_first_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        image::RgbImage::new(96, 64).save(d.join("h3_first.png")).unwrap();
        let p = json!({"h3_mode": "control", "prompt": "x", "first": "h3_first.png", "source": "d.mp4", "control_type": "none"});
        let (n, _) = build(&p, &d, 0).unwrap();
        let i2v = by_class(&n, "MiniMaxH3ImageToVideo");
        assert_eq!(i2v.len(), 1);
        assert_eq!(node(&n, &i2v[0]["inputs"]["first_frame"])["inputs"]["image"], "h3_first.png");
        assert!(by_class(&n, "MiniMaxH3ReferenceToVideo").is_empty());
        assert_eq!(by_class(&n, "MiniMaxH3FunControlNetApply").len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn control_chains_second_video() {
        // 動作控制：深度 0.3＋骨架 0.7 兩支控制影片串接，共用同一個 patch
        let p = json!({"h3_mode": "control", "prompt": "x", "source": "d.mp4", "control_type": "none", "control_strength": 0.3,
                       "control2": "p.mp4", "control2_strength": 0.7});
        let (n, _) = build(&p, &dir(), 0).unwrap();
        let c = by_class(&n, "MiniMaxH3FunControlNetApply");
        assert_eq!(c.len(), 2);
        assert_eq!(by_class(&n, "ModelPatchLoader").len(), 1);
        let (a, b) = if node(&n, &c[1]["inputs"]["model"])["class_type"] == "MiniMaxH3FunControlNetApply" { (c[0], c[1]) } else { (c[1], c[0]) };
        assert_eq!(a["inputs"]["strength"], 0.3);
        assert_eq!(b["inputs"]["strength"], 0.7);
        assert_eq!(node(&n, &b["inputs"]["model"]), a);
        assert_eq!(node(&n, &b["inputs"]["control_video"])["class_type"], "ImageFromBatch");
        let guider = by_class(&n, "BasicGuider")[0];
        assert_eq!(node(&n, &guider["inputs"]["model"]), b);
    }

    #[test]
    fn split_mode_parses_all_variants() {
        assert_eq!(split_mode(&json!({})), SplitMode::Auto);
        assert_eq!(split_mode(&json!({"split_encode": ""})), SplitMode::Auto);
        assert_eq!(split_mode(&json!({"split_encode": "auto"})), SplitMode::Auto);
        assert_eq!(split_mode(&json!({"split_encode": true})), SplitMode::On);
        assert_eq!(split_mode(&json!({"split_encode": "on"})), SplitMode::On);
        assert_eq!(split_mode(&json!({"split_encode": false})), SplitMode::Off);
        assert_eq!(split_mode(&json!({"split_encode": "off"})), SplitMode::Off);
    }

    #[test]
    fn build_split_separates_clip_and_unet_for_i2v_and_fl2v() {
        let p = json!({
            "h3_mode": "fl2v",
            "prompt": "spin",
            "first": "a.png",
            "last": "b.png",
            "model": MODEL_W4A8,
            "seconds": 5,
            "quality": "fast"
        });
        let sp = build_split(&p, &dir(), 0, "anima_h3_cond_test", true).unwrap();
        assert_eq!(sp.cond_output_name, "anima_h3_cond_test_00001_.safetensors");
        assert_eq!(sp.cond_emb_name, "anima_h3_cond_test.safetensors");
        assert_eq!(sp.info["split_encode"], true);
        // 第一段：只有 CLIPLoader＋ReferenceToVideo（不帶 VAE）＋SaveConditioning，絕對不載入 UNET／VAE
        assert_eq!(by_class(&sp.encode_nodes, "CLIPLoader").len(), 1);
        assert!(by_class(&sp.encode_nodes, "UNETLoader").is_empty());
        assert!(by_class(&sp.encode_nodes, "VAELoader").is_empty());
        let enc_ref = by_class(&sp.encode_nodes, "MiniMaxH3ReferenceToVideo")[0];
        assert!(enc_ref["inputs"].get("vae").is_none());
        assert_eq!(node(&sp.encode_nodes, &enc_ref["inputs"]["ref_images.ref_image_0"])["inputs"]["image"], "a.png");
        assert_eq!(node(&sp.encode_nodes, &enc_ref["inputs"]["ref_images.ref_image_1"])["inputs"]["image"], "b.png");
        assert_eq!(by_class(&sp.encode_nodes, "SaveConditioning")[0]["inputs"]["filename_prefix"], "conditioning/anima_h3_cond_test");
        // 第二段：沒有 CLIPLoader，有 ConditioningLoader＋EmptyMiniMaxH3LatentAV＋兩個 AddGuide(0/-1)＋UNET＋切塊
        assert!(by_class(&sp.sample_nodes, "CLIPLoader").is_empty());
        assert_eq!(by_class(&sp.sample_nodes, "ConditioningLoader")[0]["inputs"]["conditioning_name"], "anima_h3_cond_test.safetensors");
        assert_eq!(by_class(&sp.sample_nodes, "EmptyMiniMaxH3LatentAV").len(), 1);
        let guides = by_class(&sp.sample_nodes, "MiniMaxH3AddGuide");
        assert_eq!(guides.len(), 2);
        let mut idxs: Vec<i64> = guides.iter().map(|g| g["inputs"]["frame_idx"].as_i64().unwrap()).collect();
        idxs.sort_unstable();
        assert_eq!(idxs, vec![-1, 0]);
        assert_eq!(by_class(&sp.sample_nodes, "MiniMaxChunkFeedForward")[0]["inputs"]["chunks"], 8);
    }

    #[test]
    fn film_motion_trims_context_and_grid_padding() {
        let mut p = board(Value::Array((0..22).map(|i| json!({"kind":"image","use":"motion","name":if i == 0 {"a.png"} else {"b.png"}})).collect()));
        p["items"].as_array_mut().unwrap().push(json!({"kind":"image","use":"ref","name":"tall.png"}));
        let split = build_split(&p, &dir(), 0, "motion", true).unwrap();
        let (normal, info) = build(&p, &dir(), 0).unwrap();
        assert_eq!(split.info["frames"], 120);
        assert_eq!(info["frames"], 120);
        assert_eq!(by_class(&split.sample_nodes, "EmptyMiniMaxH3LatentAV")[0]["inputs"]["length"], 158);
        for graph in [&normal, &split.sample_nodes] {
            assert_eq!(by_class(graph, "ImageBatch").len(), 21);
            let guide = &by_class(graph, "MiniMaxH3AddGuide")[0]["inputs"];
            assert_eq!(node(graph, &guide["image"])["class_type"], "ImageBatch");
            let create = &by_class(graph, "CreateVideo")[0]["inputs"];
            let video = &node(graph, &create["images"])["inputs"];
            let audio = &node(graph, &create["audio"])["inputs"];
            assert_eq!(video["batch_index"], 22);
            assert_eq!(video["length"], 120);
            assert_eq!(audio["start_index"], 22.0 / 24.0);
            assert_eq!(audio["duration"], 5.0);
        }
        p["seconds"] = json!(14);
        assert_eq!(build(&p, &dir(), 0).unwrap().1["frames"], 336);
        // 小數秒、超過 15 秒都照拍，成片格數就是使用者要的
        for (secs, frames, warns) in [(2.5, 60, false), (15.0, 360, true), (30.0, 720, true)] {
            p["seconds"] = json!(secs);
            let (n, info) = build(&p, &dir(), 0).unwrap();
            assert_eq!(info["frames"], frames);
            assert_eq!(info["warnings"].is_array(), warns, "{secs} 秒");
            let cut = &node(&n, &by_class(&n, "CreateVideo")[0]["inputs"]["images"])["inputs"];
            assert_eq!((cut["batch_index"].as_i64(), cut["length"].as_i64()), (Some(22), Some(frames)));
        }
        p["seconds"] = json!(-3);
        assert!(build(&p, &dir(), 0).is_err());
        p["seconds"] = json!(5);
        p["items"][0]["use"] = json!("anchor");
        assert!(build(&p, &dir(), 0).is_err());
    }

    #[test]
    fn motion_native_preserves_compatible_canvas_only_when_requested() {
        let mut p = board(Value::Array((0..22).map(|_| json!({"kind":"image","use":"motion","name":"portrait.png"})).collect()));
        p["quality"] = json!("fast");
        let (_, info) = build(&p, &dir(), 0).unwrap();
        assert_eq!((info["width"].as_i64(), info["height"].as_i64()), (Some(832), Some(512)));
        p["motion_native"] = json!(true);
        let split = build_split(&p, &dir(), 0, "size", true).unwrap();
        for (nodes, kind) in [(&split.encode_nodes, "MiniMaxH3ReferenceToVideo"), (&split.sample_nodes, "EmptyMiniMaxH3LatentAV")] {
            let input = &by_class(nodes, kind)[0]["inputs"];
            assert_eq!(input["width"], 704);
            assert_eq!(input["height"], 416);
        }
        // 比所選畫質大：照原尺寸拍、提醒；不是 32 的倍數才拍不了
        p["items"][0]["name"] = json!("a.png");
        let (_, info) = build(&p, &dir(), 0).unwrap();
        assert_eq!((info["width"].as_i64(), info["warnings"].is_array()), (Some(1344), true));
        p["items"][0]["name"] = json!("tall.png");
        assert!(build(&p, &dir(), 0).unwrap_err().0.contains("32"));
    }

    #[test]
    fn motion_end_is_on_last_visible_frame() {
        let mut p = board(json!([{"kind":"image","use":"motion_end","name":"b.png"}]));
        assert!(build(&p, &dir(), 0).is_err());
        for _ in 0..22 {
            p["items"].as_array_mut().unwrap().push(json!({"kind":"image","use":"motion","name":"a.png"}));
        }
        for (secs, idx) in [(5, 141), (14, 357)] {
            p["seconds"] = json!(secs);
            let split = build_split(&p, &dir(), 0, "closing", true).unwrap();
            let (normal, _) = build(&p, &dir(), 0).unwrap();
            for n in [&normal, &split.sample_nodes] {
                let end = &node(n, &by_class(n, "BasicGuider")[0]["inputs"]["conditioning"])["inputs"];
                assert_eq!(end["frame_idx"], idx);
                assert_eq!(node(n, &end["image"])["inputs"]["image"], "b.png");
                assert_eq!(node(n, &end["positive"])["inputs"]["frame_idx"], 0);
                assert_eq!(by_class(n, "MiniMaxH3AddGuide").len(), 2);
            }
        }
        p["items"].as_array_mut().unwrap().push(json!({"kind":"image","use":"motion_end","name":"b.png"}));
        assert!(build(&p, &dir(), 0).is_err());
    }

    #[test]
    fn film_split_keeps_guides_and_reference_order() {
        let mut p = board(json!([
            {"kind":"image","name":"a.png","use":"anchor","secs":0},
            {"kind":"image","name":"b.png","use":"anchor","secs":-1},
            {"kind":"image","name":"tall.png","use":"ref"},
            {"kind":"image","name":"room.png","use":"ref"}
        ]));
        p["prompt"] = json!("<Picture 3> and <Picture 4>");
        p["seed"] = json!(778);
        let sp = build_split(&p, &dir(), 0, "film_refs", true).unwrap();
        let n = &sp.sample_nodes;
        let encoder = &by_class(&sp.encode_nodes, "MiniMaxH3ReferenceToVideo")[0]["inputs"];
        let refs = &by_class(n, "AnimaH3AddRefLatents")[0]["inputs"];
        for (i, name) in ["a.png", "b.png", "tall.png", "room.png"].iter().enumerate() {
            assert_eq!(node(&sp.encode_nodes, &encoder[format!("ref_images.ref_image_{i}")])["inputs"]["image"], *name);
            assert_eq!(node(n, &refs[format!("image_{}", i + 1)])["inputs"]["image"], *name);
        }
        let positive = &by_class(n, "BasicGuider")[0]["inputs"]["conditioning"];
        let last = &node(n, positive)["inputs"];
        let first = &node(n, &last["positive"])["inputs"];
        assert_eq!(last["frame_idx"], -1);
        assert_eq!(first["frame_idx"], 0);
        assert_eq!(node(n, &first["positive"])["class_type"], "AnimaH3AddRefLatents");
        assert_eq!(by_class(n, "RandomNoise")[0]["inputs"]["noise_seed"], 778);
        assert!(build_split(&p, &dir(), 0, "film_refs", false).is_err());
    }

    #[test]
    fn build_split_ref2v_attaches_ref_latents_and_blocks_video_refs() {
        let p_img = json!({"h3_mode": "ref2v", "prompt": "<Picture 1> walk", "refs": {"images": ["a.png"]}});
        let sp = build_split(&p_img, &dir(), 0, "anima_h3_cond_ref", true).unwrap();
        assert_eq!(by_class(&sp.sample_nodes, "AnimaH3AddRefLatents").len(), 1);
        assert!(split_block_reason(&p_img, false).unwrap().is_some());

        let p_vid = json!({"h3_mode": "ref2v", "prompt": "<Video 1> walk", "refs": {"videos": ["v.mp4"]}});
        assert!(split_block_reason(&p_vid, true).unwrap().is_some());
        assert!(build_split(&p_vid, &dir(), 0, "anima_h3_cond_vid", true).is_err());
    }
}
