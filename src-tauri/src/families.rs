//! 判斷模型與 LoRA 屬於哪個家族，只讀檔頭，不載入權重。
//! 檔名不可靠（社群微調常取 Noct Q、REDQW21 之類的名字），所以看權重名稱（再用 metadata 補）：
//!   Anima（Cosmos predict2）  blocks.N.*、lora_unet_blocks_N_*、llm_adapter.*
//!   Qwen-Image 2.1（MMDiT）   transformer_blocks.N.*、txt_in.text_norm
//!   MOSS-Image（5B DiT）      shared_block_modulation、layers.N.proj.ffn_up_gate（跟 ComfyUI model_detection 一樣；
//!                              它的文字端也有 .blocks.，所以要比 Anima 先判斷）
//!   SDXL（含 Pony、Illustrious、NoobAI、Animagine，架構都一樣）
//!                             conditioner.embedders.*、label_emb、add_embedding、UNet 的 transformer_blocks.1 以後、
//!                              input_blocks 只到 8、up_blocks.0.attentions；LoRA 有 lora_te2_ / lora_te1_
//!   SD 1.5（含 2.x）          cond_stage_model.*、input_blocks 到 11、down_blocks.3、down_blocks.0.attentions；LoRA 有 lora_te_text_model_
//!   Flux.1                    double_blocks.N.*、single_blocks.N.*（lora_unet_double_blocks_*、diffusion_model.double_blocks.*）、
//!                              diffusers 格式的 single_transformer_blocks.*
//!   SD3／3.5                  joint_blocks.N.*（lora_unet_joint_blocks_*）
//!   Krea 2（單流 DiT）        txtfusion.*、blocks.N.attn.wq／wk／wv／wo（跟 ComfyUI model_detection 一樣看 txtfusion）；
//!                              diffusers 格式的 LoRA 是 text_fusion.*、transformer_blocks.N.attn.to_gate、ff.gate／up／down
//!
//! 判斷順序（Anima、Qwen、MOSS 的規則一字不改，只在前面插入新家族的「結構證據」）：
//!   MiniMax H3 Image（有影像與條件投影、無音訊投影）→ MOSS → Krea 2 → Qwen 的 txt_in.text_norm → Flux／SD3 → SDXL／SD1.5 → （有 UNet 命名卻分不出 SD1.5／SDXL：metadata，否則 other）
//!   → Qwen 的 transformer_blocks → Anima → metadata → other。
//!   SD 的 UNet 與 Flux／SD3 的 diffusers 格式也有 transformer_blocks，所以一定要比舊的 Qwen 規則先判斷。
//!   SD1.5 與 SDXL 之間，結構證據（區塊編號、transformer 深度）比 label_emb、文字編碼器名稱可靠。
//!   metadata（modelspec.architecture、kohya 的 ss_base_model_version…）只在權重名稱看不出家族時才用，
//!   而且只會得到 sdxl／sd15／flux／sd3，不會蓋掉 anima／qwen21／moss。
//!
//! 檔案：.safetensors、.sft 讀 safetensors 檔頭；.gguf 讀 GGUF 的架構與張量名稱，不能只看檔名或通用的 blocks；
//! .ckpt／.pt 是 pickle，讀不了，一律 other。
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

pub const ANIMA: &str = "anima";
pub const QWEN21: &str = "qwen21";
pub const MOSS: &str = "moss";
pub const KREA2: &str = "krea2";
pub const MMIMG: &str = "mmimage";
pub const SD15: &str = "sd15";
pub const SDXL: &str = "sdxl";
pub const FLUX: &str = "flux";
pub const SD3: &str = "sd3";
pub const OTHER: &str = "other";
/// 顯示名稱（順序就是生成頁模型選單的順序：內建的在前面，順序跟 BUILTIN 一樣）
pub const FAMILY_NAMES: [(&str, &str); 9] = [
    (ANIMA, "Anima（動漫）"),
    (QWEN21, "Qwen 2.1（編輯）"),
    (MOSS, "MOSS-Image（文生圖繪圖）"),
    (KREA2, "Krea 2（寫實／插畫）"),
    (MMIMG, "MiniMax H3 Image（文生圖、多圖改圖）"),
    (SDXL, "SDXL（含 Pony、Illustrious、NoobAI）"),
    (SD15, "SD 1.5"),
    (FLUX, "Flux"),
    (SD3, "SD3"),
];
/// 生圖站內建流程（graphs.rs）真的會畫的家族；其他家族只能走匯入的工作流
pub const BUILTIN: [&str; 6] = [ANIMA, QWEN21, MOSS, KREA2, MMIMG, SDXL];

pub fn is_builtin(family: &str) -> bool {
    BUILTIN.contains(&family)
}

/// 家族代號 → 顯示名稱；不認得的回「其他」
pub fn label(family: &str) -> &'static str {
    FAMILY_NAMES
        .iter()
        .find(|(k, _)| *k == family)
        .map(|(_, l)| *l)
        .unwrap_or("其他")
}

/// 檔案判斷結果：家族＋（SDXL 才有的）子標籤
#[derive(Clone, Copy)]
struct Info {
    family: &'static str,
    sub: Option<&'static str>,
    /// LTX 影片模型／LoRA（family 是 other）
    ltx: bool,
    /// MiniMax H3 影片模型／LoRA（family 是 other）
    h3: bool,
}

const NO_INFO: Info = Info {
    family: OTHER,
    sub: None,
    ltx: false,
    h3: false,
};

static CACHE: Mutex<Option<HashMap<(PathBuf, SystemTime), Info>>> = Mutex::new(None);

fn cache() -> MutexGuard<'static, Option<HashMap<(PathBuf, SystemTime), Info>>> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

mod header;
pub use header::{is_gguf, supports_image_gguf};
mod classify;
pub use classify::{detect, detect_keys, family_from_name, family_of, family_of_remote, from_base_model, is_h3, is_h3_keys, is_h3_of, is_ltx_keys, is_ltx_of, is_video_file, is_video_keys, lora_family, lora_family_remote, missing_model, resolve, sublabel, sublabel_of};

#[cfg(test)]
mod tests;
