//! 生圖工作流組（2026-10-21）：使用者在 ComfyUI 做好的生圖工作流，匯入後出現在生成頁模型選單（「⚙ 名字」，值是 wf:<代號>），
//! 也可以拿來「取代內建功能」（settings 的 feature_flows）。生成頁的提示詞、負面、種子、寬高、輸入圖、遮罩、LoRA 都套進去，其他照工作流原樣。
//!
//! 存在 data\image_workflows\<代號>.json：
//! `{"name", "added", "graphs": {"<模式>": API 格式的節點圖}, "options": {"page_sampler": bool}, "family": "sdxl", "source": "import"|"builtin"}`
//! 一個名字（組）底下可以放好幾個模式：txt2img、img2img、inpaint、upscale、multiref。
//! 舊格式 `{"name", "added", "graph"}` 讀的時候當成 graphs.txt2img（不用搬檔，下次存檔才變新格式）。
//! 代號規則跟影片工作流一樣（video_wf::id_of）。
//!
//! 生圖站只改這些地方（優先看標記，沒標記才自動找；規則寫在 design\萬用工作流與匯入匯出.md）：
//! - 提示詞：文字欄位裡的 {{prompt}}；都沒寫就從取樣器的 positive 往回找唯一的文字框，整格換掉（放大模式不需要提示詞）
//! - 負面提示詞：{{negative}}；沒寫就從 negative 往回找唯一的文字框（找不到或有好幾個就不動）
//! - 輸入圖：標題含 {{image}} 的 Load Image；沒標且只有一個 Load Image 就是它
//! - 遮罩：標題含 {{mask}} 的 Load Image／Load Image (as Mask)；沒標時，輸入圖那個 Load Image 的 MASK 輸出有被接去用也行
//! - 參考圖：Load Image／Load Image (as Mask) 標題 {{ref1}}、{{ref2}}…，或 SnapRefSimple 標題 {{snapref}}（兩種標記不能混用）。
//!   SnapRef 容量由連續存在的 reference、reference_2…reference_8 決定；每次回填檔名與強度，尾格清成 none／1。
//!   舊匯出圖同時有 {{mode:multiref}}、{{family:anima}}，且只有一顆 SnapRefSimple、沒有 {{refN}} 時也會自動管理。
//! - 種子：所有 seed／noise_seed 數字欄位（每張 +1）
//! - 寬高：同時有數字 width、height、batch_size 的節點（文生圖照生成頁；batch_size 一律改 1，張數由生成頁決定）
//! - 主模型：標題含 {{model}} 的載入節點；沒標就從取樣器的 model 輸入一路往上游找到第一個載入節點
//! - 取樣參數：標題含 {{sampler}} 的節點，或「用生成頁的步數、CFG…」打開時所有 KSampler 類（有數字 steps 和 cfg）的節點
//! - LoRA：生成頁選的 LoRA 接在主模型載入節點後面（LoraLoader 鏈）；工作流原本的 LoRA 節點保留
//! - 存檔：Save Image 的檔名前綴改 AnimaWeb/<模式>（圖庫才收得到）
//! - 參數面板（params.wf_overrides）：`{"<節點編號>.<欄位>": 值}` 最後套上，比上面的自動槽位優先
//!
//! 生成頁「拿去 ComfyUI 改」匯出的內建流程，Save Image 的標題帶 {{mode:<模式>}}：匯入時模式選「自動判斷」就照它（mode_mark）；
//! 還有 {{family:<家族>}}：找不到主模型檔（放大沒有主模型）時拿它當家族（family_mark）
use crate::graphs::{self, GraphError};
use crate::py::{self, now, truthy};
use crate::pyrandom::PyRandom;
use crate::video_wf::{class, input, is_link, label, nodes, set, sorted_ids, text_candidates, title, walk_text, Cand, Slots};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

const NEGATIVE: &str = "{{negative}}";
const IMAGE: &str = "{{image}}";
const MASK: &str = "{{mask}}";
const MODEL: &str = "{{model}}";
const SAMPLER: &str = "{{sampler}}";
const PROMPT: &str = "{{prompt}}";
const SNAPREF: &str = "{{snapref}}";
const SNAPREF_CLASS: &str = "SnapRefSimple";
const SNAPREF_MAX_SLOTS: usize = 8;
/// 匯出內建流程時還沒放圖用的佔位圖（ComfyUI 的 input 裡）
const EXPORT_PLACEHOLDER: &str = "anima_export_placeholder.png";
/// 生成頁模型選單的值：wf:<代號>
pub const PREFIX: &str = "wf:";
/// 工作流組支援的模式（順序＝顯示順序）
pub const MODES: [&str; 5] = ["txt2img", "img2img", "inpaint", "upscale", "multiref"];
/// 主模型載入節點上放檔名的欄位（model_path：Nunchaku 這類）
const MODEL_KEYS: [&str; 4] = ["ckpt_name", "unet_name", "model_name", "model_path"];
/// 沿著 model 往上找主模型時要跳過的節點：class 名含這些字的（AnimateDiff 的 Loader 有 model_name，但放的是動態模型，不是主模型）
const NOT_MAIN_LOADERS: [&str; 4] = ["animatediff", "motion", "adapter", "upscale"];
/// 第 1 個輸出是 CLIP 的標準 Checkpoint 載入節點：LoRA 的 CLIP 才接得上去（其他載入節點的輸出順序不一定一樣，只接 model）
const CLIP_LOADERS: [&str; 7] = [
    "CheckpointLoaderSimple",
    "CheckpointLoader",
    "unCLIPCheckpointLoader",
    "CheckpointLoaderNF4",
    "CheckpointLoader|pysssss",
    "Checkpoint Loader (Simple)",
    "CheckpointLoaderSimpleShared //Inspire",
];
/// SaveImage 以外常見的存圖節點（WAS 的 Image Save、Image Saver 系列…）：出圖時換成 SaveImage，圖庫才收得到。
/// 清單以外 class 名含 Save、又有 images 輸入的也算（但不含動畫、影片、Latent、音訊、3D 這些）
const OTHER_SAVERS: [&str; 9] = [
    "Image Save",
    "Image Saver",
    "Image Saver Simple",
    "ImageSaver",
    "ImageSaverSimple",
    "SaveImageExtended",
    "Save Image Extended",
    "SaveImageWithMetaData",
    "easy imageSave",
];
/// 只預覽、不存檔的輸出節點：工作流裡沒有其他存圖節點時才算輸出
const PREVIEWERS: [&str; 2] = ["PreviewImage", "SaveImageWebsocket"];
const NOT_IMAGE_SAVERS: [&str; 9] = ["anim", "video", "webm", "latent", "audio", "mesh", "glb", "3d", "gif"];
/// 取樣參數面板上算「常用」的欄位
const SAMPLER_FIELDS: [&str; 6] = ["steps", "cfg", "sampler_name", "scheduler", "denoise", "guidance"];
const IMAGE_LOADERS: [&str; 2] = ["LoadImage", "LoadImageMask"];
const SAMPLER_CLASSES: [&str; 4] = ["KSampler", "KSamplerAdvanced", "SamplerCustom", "SamplerCustomAdvanced"];

type R<T> = Result<T, String>;
type Nodes = Map<String, Value>;

pub fn mode_name(mode: &str) -> &'static str {
    match mode {
        "txt2img" => "文生圖",
        "img2img" => "圖生圖",
        "inpaint" => "局部重繪",
        "upscale" => "放大",
        "multiref" => "多圖參考",
        _ => "未知的模式",
    }
}

mod analyze;
pub use analyze::{Analysis, ModelSlot, SamplerSlot, SnapRefSlot, SnapRefSlots, analyze};
mod params;
pub use params::{fields, graph_params};
pub(crate) use params::field_rows;
mod build;
pub use build::build;
pub(crate) use build::apply_overrides;
mod convert;
pub use convert::{api_to_ui, export_placeholders, family_mark, mark_for_export, mode_mark};
mod store;
pub use store::{Meta, dir, flow_key_ok, graph_model_file, has_mode, has_multiref_snapref, is_set_file, list, load, model_file, modes_of, normalize, pick_flow, remove, save, set_options, set_options_all};

#[cfg(test)]
mod tests;
