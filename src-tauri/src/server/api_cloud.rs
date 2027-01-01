//! 生圖助手的雲端模式：三種連法（data\agent\cloud\cloud.json 的 provider）
//!   runpod：一鍵租 RunPod 的卡（RTX A6000 48GB 起）→ 裝 llama.cpp＋35B（跟本機同一份無審查版）和 ComfyUI（master，含 MOSS）＋MOSS-Image，
//!           用完刪機。（2.0.19 前是 Qwen 2.1 Turbo，隨 Qwen 淘汰換掉）
//!   ssh：   自己在任何一家雲端（Vast.ai、AutoDL、Lambda、TensorDock、Paperspace…或自己的主機）租好 Linux＋NVIDIA 48GB 的機器、
//!           把生圖站的公鑰加進去 → 生圖站用 SSH 連進去跑同一份安裝腳本。開關機、計費在那家的網站（生圖站只能停服務、可選送關機指令）。
//!   url：   已經在跑的 ComfyUI（要有 MOSS 三個檔）＋OpenAI 相容的 LLM 網址（llama-server、vLLM…），直接連，不安裝。
//! runpod／ssh 開 SSH 通道（本機 127.0.0.1:18199 → 雲端 llama-server、18188 → 雲端 ComfyUI）→ 助手的「想」和「畫」都在雲端跑，
//! 圖下載回本機 output\AnimaWeb\cloud\ 進圖庫。閒置太久自動關（runpod 刪機；ssh 要使用者勾「順便關主機」）；
//! 程式重開時看到上次沒關的機器會提醒（不會自己花錢）。
//!
//! 金鑰：設定視窗填的存在 cloud.json（Windows 用 DPAPI 加密成 <名稱>_dpapi）；RunPod 沒填就讀環境變數 RUNPOD_API_KEY。
//! 金鑰只放在請求標頭，不印、不寫 log、不送網頁（網頁只看得到「有沒有填」）。
//! 只動自己開的那一台（pod.json 記的編號），帳號裡其他機器一律不碰。
//! RunPod 開機前網頁一定先顯示每小時價格、使用者按確認才送 {"confirm": true}。
use super::{bad, blocking, ok, ApiResult, Body, Shared};
use crate::director::tx;
use crate::families;
use crate::graphs;
use crate::py::{now, truthy};
use axum::extract::State;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

/// 可以選的顯卡：48GB 以上才放得下 35B 腦袋＋MOSS 生圖（35B 約 17GB、MOSS 三個檔約 13GB）。ids 依序試（第一張租不到就租同等級的下一張）。
/// 價格是開機前顯示用的（RunPod Secure Cloud 2026-10-13 牌價）；開機後一律改用 API 回的 cost
pub struct GpuOpt {
    pub key: &'static str,
    pub ids: &'static [&'static str],
    pub name: &'static str,
    pub price_lo: f64,
    pub price_hi: f64,
    pub note: &'static str,
    /// 顯存（GB）：助手＋H3 同一台要 80GB 以上
    pub vram: u32,
}

pub const GPUS: &[GpuOpt] = &[
    GpuOpt {
        key: "a6000",
        ids: &["NVIDIA RTX A6000", "NVIDIA A40"],
        name: "RTX A6000 48GB",
        price_lo: 0.59,
        price_hi: 0.59,
        note: "最划算；實測一輪約 20 秒。租不到會改租同價的 A40",
        vram: 48,
    },
    GpuOpt {
        key: "l40s",
        ids: &["NVIDIA L40S", "NVIDIA RTX 6000 Ada Generation"],
        name: "L40S 48GB",
        price_lo: 0.99,
        price_hi: 1.09,
        note: "生圖估計快 1.5 倍，腦袋差不多（還沒實測）。租不到會改租 RTX 6000 Ada",
        vram: 48,
    },
    GpuOpt {
        key: "pro6000",
        ids: &["NVIDIA RTX PRO 6000 Blackwell Server Edition", "NVIDIA RTX PRO 6000 Blackwell Workstation Edition"],
        name: "RTX PRO 6000 96GB",
        price_lo: 2.49,
        price_hi: 2.59,
        note: "最快：生圖估計 2～3 倍、腦袋約 2 倍（還沒實測）",
        vram: 96,
    },
];

/// RunPod 的顯卡目錄：公開的 GraphQL，不用金鑰。拿來自動更新價格、有沒有貨，和上面三張以外「其他卡」的選項
const CATALOG: &str = "https://api.runpod.io/graphql";
const CATALOG_Q: &str = "query { gpuTypes { id displayName memoryInGb secureCloud securePrice lowestPrice(input: {gpuCount: 1, secureCloud: true}) { stockStatus } } }";
/// 目錄放多久就重抓（秒）：有沒有貨變得很快；抓失敗隔一分鐘再試
const CATALOG_TTL: f64 = 600.0;
const CATALOG_RETRY: f64 = 60.0;
/// 「其他卡」最少要的顯存：助手（35B 腦袋＋MOSS）、H3 都要 48GB 以上
const MIN_VRAM: u32 = 48;

/// 目錄裡的一張卡（只留 Secure Cloud 租得到的）
#[derive(Clone, Debug, PartialEq)]
pub struct LiveGpu {
    pub id: String,
    pub name: String,
    pub vram: u32,
    pub price: f64,
    /// High／Medium／Low；空字串＝現在租光
    pub stock: String,
}

fn parse_catalog(v: &Value) -> Vec<LiveGpu> {
    if let Some(gpus) = v["gpus"].as_array() {
        return gpus.iter().filter(|g|g["secure"]==true).filter_map(|g| {
            let id=g["id"].as_str()?.to_owned();
            let price=g["price"]["secure"].as_f64()?;
            let vram=u32::try_from(g["memory"].as_u64()?).ok()?;
            let stock=match g["availability"].as_str(){
                Some("HIGH")=>"High", Some("MEDIUM")=>"Medium", Some("LOW")=>"Low", _=>"",
            };
            (!id.is_empty() && price>0.).then(||LiveGpu{id,name:tx(&g["name"]),price,vram,stock:stock.to_owned()})
        }).collect();
    }
    // Previous on-disk catalog and anonymous public listing (no API key).

    let Some(a) = v["data"]["gpuTypes"].as_array() else { return Vec::new() };
    a.iter()
        .filter(|g| g["secureCloud"].as_bool() == Some(true))
        .filter_map(|g| {
            let (id, price) = (tx(&g["id"]), g["securePrice"].as_f64().unwrap_or(0.0));
            (!id.is_empty() && price > 0.0).then(|| LiveGpu {
                name: tx(&g["displayName"]),
                vram: g["memoryInGb"].as_u64().unwrap_or(0) as u32,
                price,
                stock: tx(&g["lowestPrice"]["stockStatus"]),
                id,
            })
        })
        .collect()
}

/// 網頁上能選的一張卡。key：推薦的是 GPUS 的 key，其他卡是 RunPod 的 id
#[derive(Clone, Debug)]
pub struct GpuChoice {
    pub key: String,
    pub ids: Vec<String>,
    pub name: String,
    pub price_lo: f64,
    pub price_hi: f64,
    pub note: String,
    pub vram: u32,
    /// 目錄說的貨量（ids 裡最好的那張）：High／Medium／Low／""＝租光；None＝目錄裡沒這張（或還沒抓到目錄）
    pub stock: Option<String>,
    /// 上面 GPUS 那三張（推薦）
    pub preset: bool,
}

fn stock_rank(s: &str) -> u8 {
    match s {
        "High" => 3,
        "Medium" => 2,
        "Low" => 1,
        _ => 0,
    }
}

/// 推薦三張在前（價格、貨量照目錄更新），其他 48GB 以上的 NVIDIA 卡照價格排在後面（不含切出來的 MIG）
fn gpu_choices(live: &[LiveGpu]) -> Vec<GpuChoice> {
    let mut out: Vec<GpuChoice> = GPUS
        .iter()
        .map(|g| {
            let mut hits: Vec<&LiveGpu> = live.iter().filter(|l| g.ids.contains(&l.id.as_str())).collect();
            // v2 takes exactly one GPU id. Choose among the displayed group before creating.
            hits.sort_by(|a,b|stock_rank(&b.stock).cmp(&stock_rank(&a.stock)).then_with(||a.price.total_cmp(&b.price)));
            let (lo, hi) = match hits.is_empty() {
                true => (g.price_lo, g.price_hi),
                false => hits.iter().fold((f64::MAX, 0.0_f64), |(lo, hi), l| (lo.min(l.price), hi.max(l.price))),
            };
            GpuChoice {
                key: g.key.into(),
                ids: if hits.is_empty() {g.ids.iter().map(|s| s.to_string()).collect()}
                    else {hits.iter().map(|l|l.id.clone()).collect()},
                name: g.name.into(),
                price_lo: lo,
                price_hi: hi,
                note: g.note.into(),
                vram: g.vram,
                stock: hits.iter().map(|l| l.stock.clone()).max_by_key(|s| stock_rank(s)),
                preset: true,
            }
        })
        .collect();
    let mut more: Vec<&LiveGpu> = live
        .iter()
        .filter(|l| l.id.starts_with("NVIDIA ") && !l.id.contains(" MIG ") && l.vram >= MIN_VRAM)
        .filter(|l| !GPUS.iter().any(|g| g.ids.contains(&l.id.as_str())))
        .collect();
    more.sort_by(|a, b| a.price.total_cmp(&b.price).then(a.vram.cmp(&b.vram)));
    out.extend(more.into_iter().map(|l| GpuChoice {
        key: l.id.clone(),
        ids: vec![l.id.clone()],
        name: format!("{} {}GB", l.name, l.vram),
        price_lo: l.price,
        price_hi: l.price,
        note: "RunPod 目錄自動抓到的卡，還沒實測；裝不起來會自動關機刪除（開機那幾分鐘照算錢）".into(),
        vram: l.vram,
        stock: Some(l.stock.clone()),
        preset: false,
    }));
    out
}

/// 顯卡目錄的快取（`<雲端資料夾>\gpus.json` 存 RunPod 原始回應，重開程式也有上次的清單）
#[derive(Default)]
struct Catalog {
    at: f64,
    tried: f64,
    busy: bool,
    live: Vec<LiveGpu>,
}

/// 開機前、讀不到實際價格時用的價格（預設那張卡）
pub const PRICE_HINT: f64 = 0.59;
pub(super) const IMAGE: &str = "runpod/pytorch:1.0.2-cu1281-torch280-ubuntu2404";
mod runpod;
const POD_NAME: &str = "anima-agent";
const LLM_LOCAL: u16 = 18199;
const COMFY_LOCAL: u16 = 18188;
/// 雲端只裝 MOSS-Image（跟本機生圖站同一組檔案：int8 主模型、w4a8 文字編碼器、FLUX.2 VAE；Comfy-Org/MOSS-Image）
pub const CLOUD_UNET: &str = "moss_image_sft_int8_convrot.safetensors";
const CLOUD_REPO: &str = "Comfy-Org/MOSS-Image";
/// 閒置幾分鐘自動關機（預設）
const IDLE_MIN: i64 = 20;
/// 開機＋安裝最久等多久（超過就刪機，免得卡著一直計費）
const START_LIMIT: Duration = Duration::from_secs(50 * 60);

/// 三種連法
pub const PROVIDERS: [&str; 3] = ["runpod", "ssh", "url"];
/// cloud.json 裡的金鑰欄位（存檔時加密成 <名稱>_dpapi）
const SECRETS: [&str; 4] = ["runpod_key", "comfy_key", "llm_key", "api_key"];
/// RunPod 機器上的工作資料夾與埠（新的乾淨機器）
const RUNPOD_DIR: &str = "/workspace/agent";
/// 自己租的主機上用的埠：避開 8188、8080 這些雲端範本常已經占用的
const SSH_LLM_PORT: u16 = 38199;
const SSH_COMFY_PORT: u16 = 38188;

/// 雲端要裝哪些東西（cloud.json 的 packs）：
/// agent＝生圖助手（35B 腦袋＋MOSS 生圖）；h3＝H3 影片（10Eros、文字編碼器、VAE、二采放大、10 個特效 embedding）；
/// h3x＝H3 進階玩法（官方 ref2va＋DMD Turbo、換角色／特效／換畫風／動態桌布／銳化 LoRA、Fun ControlNet、SDPose、YZ 工作流的 Turbo LoRA）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packs {
    pub agent: bool,
    pub h3: bool,
    pub h3x: bool,
}

impl Default for Packs {
    fn default() -> Self {
        Packs { agent: true, h3: false, h3x: false }
    }
}

impl Packs {
    /// 設定裡的 {"agent", "h3", "h3x"}；沒設定＝只有助手（舊版行為）。h3x 一定連 h3；什麼都沒勾就當助手
    pub fn from_value(v: Option<&Value>) -> Packs {
        let Some(o) = v.and_then(Value::as_object) else { return Packs::default() };
        let b = |k: &str| o.get(k).is_some_and(|x| truthy(Some(x)));
        let h3x = b("h3x");
        let h3 = b("h3") || h3x;
        Packs { agent: b("agent") || !h3, h3, h3x }
    }
    pub fn to_value(self) -> Value {
        json!({"agent": self.agent, "h3": self.h3, "h3x": self.h3x})
    }
    /// pod.json、雲端 $A/packs 用的寫法：agent,h3,h3x
    pub fn tag(self) -> String {
        [(self.agent, "agent"), (self.h3, "h3"), (self.h3x, "h3x")].iter().filter(|(b, _)| *b).map(|(_, n)| *n).collect::<Vec<_>>().join(",")
    }
    pub fn from_tag(t: &str) -> Packs {
        let has = |n: &str| t.split(',').any(|x| x.trim() == n);
        Packs { agent: has("agent"), h3: has("h3") || has("h3x"), h3x: has("h3x") }
    }
    /// self 有的包 other 都有
    pub fn within(self, other: Packs) -> bool {
        (!self.agent || other.agent) && (!self.h3 || other.h3) && (!self.h3x || other.h3x)
    }
    /// 模型大約多大（開機進度顯示用，GB）
    pub fn download_gb(self) -> f64 {
        32.0 * self.agent as u8 as f64 + 42.0 * self.h3 as u8 as f64 + 32.0 * self.h3x as u8 as f64
    }
    /// 硬碟至少要多少（GB；ComfyUI＋torch 約 20GB）
    pub fn disk_gb(self) -> i64 {
        20 + 40 * self.agent as i64 + 50 * self.h3 as i64 + 40 * self.h3x as i64
    }
    /// RunPod 的容器硬碟（GB）
    pub fn container_gb(self) -> i64 {
        (self.disk_gb() + 40).max(120)
    }
    /// 顯存至少多少（MB）：一個包 48GB 等級；助手的 35B 常駐＋H3 要 96GB 等級
    pub fn vram_mb(self) -> i64 {
        if self.agent && self.h3 { 90000 } else { 44000 }
    }
}

/// H3 影片包下載的檔：(HF 倉庫, 檔案, 放到 ComfyUI/models 的哪個資料夾)
pub const H3_FILES: &[(&str, &str, &str)] = &[
    ("TenStrip/10Eros-Max", "10Eros_Max_h3_TURBO-hybrid_beta5_int8.safetensors", "diffusion_models"),
    ("Comfy-Org/MiniMax-H3", "text_encoders/qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors", "text_encoders"),
    ("Comfy-Org/MiniMax-H3", "vae/minimax_h3_video_vae_int8_convrot.safetensors", "vae"),
    ("Comfy-Org/MiniMax-H3", "vae/minimax_h3_audio_vae_fp32.safetensors", "vae"),
    ("LBH-123-AI/Minimax_h3_latent_Upscaler", "minimax_h3_latent_upscaler_3d_conv_v1/minimax_h3_latent_upscaler_3d_conv_v1_fp16.safetensors", "latent_upscale_models"),
    ("Comfy-Org/MiniMax-H3", "embeddings/minimaxh3_art_is_explosion.safetensors", "embeddings"),
    ("Comfy-Org/MiniMax-H3", "embeddings/minimaxh3_blooming_flowers.safetensors", "embeddings"),
    ("Comfy-Org/MiniMax-H3", "embeddings/minimaxh3_bullet_time.safetensors", "embeddings"),
    ("Comfy-Org/MiniMax-H3", "embeddings/minimaxh3_dark_magic.safetensors", "embeddings"),
    ("Comfy-Org/MiniMax-H3", "embeddings/minimaxh3_fire_breath.safetensors", "embeddings"),
    ("Comfy-Org/MiniMax-H3", "embeddings/minimaxh3_four_seasons.safetensors", "embeddings"),
    ("Comfy-Org/MiniMax-H3", "embeddings/minimaxh3_kiss_camera.safetensors", "embeddings"),
    ("Comfy-Org/MiniMax-H3", "embeddings/minimaxh3_spiral_ascent.safetensors", "embeddings"),
    ("Comfy-Org/MiniMax-H3", "embeddings/minimaxh3_storm_magic.safetensors", "embeddings"),
    ("Comfy-Org/MiniMax-H3", "embeddings/minimaxh3_truman_show.safetensors", "embeddings"),
];
/// H3 進階包（第二批玩法）
pub const H3X_FILES: &[(&str, &str, &str)] = &[
    ("Comfy-Org/MiniMax-H3", "diffusion_models/minimax_h3_ref2va_pruned_int8_convrot.safetensors", "diffusion_models"),
    ("drbaph/MiniMax-H3-Turbo-Lora-ComfyUI", "experimental/minimax_h3_dmd_ref2va_8step_turbo_pruned.safetensors", "loras"),
    ("drbaph/MiniMax-H3-Turbo-Lora-ComfyUI", "minimax_h3_turbo_v4_step600_ema_pruned_comfyui.safetensors", "loras"),
    ("Alissonerdx/Minimax-H3-ComfyUI", "loras/minimax_h3_character_swap_v1.1_ref2va_fro.safetensors", "loras"),
    ("Alissonerdx/Minimax-H3-ComfyUI", "loras/minimax_h3_vfx_edit_v1.0_r128.safetensors", "loras"),
    ("Alissonerdx/Minimax-H3-ComfyUI", "loras/minimax_h3_style_transfer_v1.0_r64.safetensors", "loras"),
    ("Alissonerdx/Minimax-H3-ComfyUI", "loras/minimax_h3_live_wallpaper_v1.0_ref2va_r64.safetensors", "loras"),
    ("Alissonerdx/Minimax-H3-ComfyUI", "loras/minimax_h3_lms_v1.0_r64.safetensors", "loras"),
    ("Comfy-Org/MiniMax-H3", "model_patches/minimax_h3_fun_controlnet_union_pruned_int8_convrot.safetensors", "model_patches"),
    ("Comfy-Org/SDPose", "checkpoints/sdpose_wholebody_fp16.safetensors", "checkpoints"),
    ("Comfy-Org/SDPose", "diffusion_models/rt_detr_v4-x-hgnet_fp16.safetensors", "diffusion_models"),
];
/// 二采的 3D 潛空間放大節點（只用 torch、einops、safetensors，沒有網路呼叫；2026-10-22 審過這個 commit）
const UPSCALER_NODE: &str = "https://github.com/LBH-123-AI/Comfyui_Minimax_h3_latent_Upscaler.git";
const UPSCALER_COMMIT: &str = "40316cf008b2fd8663263270669eb4da23f89d2c";
/// 原始庫已失效，僅取固定版的 vendor_selflift 子目錄，與本機一致。
const SELFLIFT_NODE: &str = "https://github.com/estebencalcina/ComfyUI-H3-SelfLift-Unified-v4.git";
const SELFLIFT_COMMIT: &str = "4fef64edcb0d4766b4f6fc1b229e90a38492abb9";

/// 雲端機器上跑的安裝腳本（@...@ 會被換掉）。步驟寫進 step 檔，程式每 10 秒看一次；裝完接著跑 run.sh
const BOOT: &str = r#"#!/bin/bash
set -e
A=@DIR@
mkdir -p $A && cd $A
step() { echo "$1" > $A/step; }
die() { echo "$1" >&2; step error; exit 1; }
trap 'step error' ERR
step check
for c in curl git python3 tar nvidia-smi; do command -v $c > /dev/null || die "這台主機缺少指令 $c（要 Ubuntu 22.04 以上、有 NVIDIA 驅動的映像檔）"; done
python3 -c "import venv, ensurepip" 2> /dev/null || die "python3 沒有 venv（Ubuntu 要先裝 python3-venv：apt install python3-venv）"
CV=$(nvidia-smi | grep -o "CUDA Version: [0-9.]*" | grep -o "[0-9.]*$" || echo 0)
CVN=$(echo "$CV" | awk -F. '{print $1 * 100 + $2}')
[ "${CVN:-0}" -ge 1208 ] || die "顯卡驅動太舊（CUDA $CV），要 12.8 以上：換一台，或選新一點的映像檔"
VR=$(nvidia-smi --query-gpu=memory.total --format=csv,noheader,nounits | head -1 | tr -dc 0-9)
[ "${VR:-0}" -ge @VRAM_MB@ ] || die "顯存不夠：@VRAM_NEED@（這台第一張卡 ${VR:-0} MB）"
FREE=$(df -Pm $A | awk 'NR==2 {print $4}')
USED=$(du -sm $A 2> /dev/null | cut -f1)
[ $(( ${FREE:-0} + ${USED:-0} )) -ge @DISK_MB@ ] || die "硬碟空間不夠：要 @DISK_GB@GB 以上（剩 ${FREE:-0} MB）"
@LLAMA_GET@step venv
python3 -m venv $A/cvenv
$A/cvenv/bin/pip install -q --upgrade pip
$A/cvenv/bin/pip install -q huggingface_hub hf_transfer
export HF_HUB_ENABLE_HF_TRANSFER=1
@AGENT_DL@@FILES_DL@step comfy
if [ ! -f $A/.comfy_ok ]; then
rm -rf $A/ComfyUI
git clone -q --depth 1 https://github.com/comfyanonymous/ComfyUI.git $A/ComfyUI
IDX=cu128
if [ "${CVN:-0}" -ge 1300 ]; then IDX=cu130; fi
$A/cvenv/bin/pip install -q torch torchvision torchaudio --index-url https://download.pytorch.org/whl/$IDX
$A/cvenv/bin/pip install -q -r $A/ComfyUI/requirements.txt
touch $A/.comfy_ok
fi
@NODES@step models
@WAITS@for sub in diffusion_models text_encoders vae; do if [ -d $A/cm/$sub ]; then mkdir -p $A/ComfyUI/models/$sub; ln -sf $A/cm/$sub/* $A/ComfyUI/models/$sub/; fi; done
if [ -f $A/links.txt ]; then while IFS=$'\t' read -r t f; do [ -n "$f" ] || continue; mkdir -p "$A/ComfyUI/models/$t"; ln -sf "$f" "$A/ComfyUI/models/$t/"; done < $A/links.txt; fi
mkdir -p $A/ComfyUI/models/loras
echo "@PACKS@" > $A/packs
step installed
bash $A/run.sh
"#;

/// 助手包：llama.cpp
const LLAMA_GET: &str = r#"step llama
B=@LLAMA@
curl -fsSL -o llama.tgz https://github.com/ggml-org/llama.cpp/releases/download/$B/llama-$B-bin-ubuntu-cuda-12.8-x64.tar.gz
curl -fsSL -o cudart.tgz https://github.com/ggml-org/llama.cpp/releases/download/$B/cudart-llama-$B-bin-ubuntu-cuda-12.8-x64.tar.gz
mkdir -p llama && tar xzf llama.tgz -C llama && tar xzf cudart.tgz -C llama
"#;

/// 助手包：35B 腦袋＋MOSS 三個檔（背景下載）
const AGENT_DL: &str = r#"$A/cvenv/bin/python - > $A/dl_llm.log 2>&1 <<'PY' &
from huggingface_hub import hf_hub_download as d
d("@LLM_REPO@", "@LLM_FILE@", local_dir="@DIR@/models")
d("@LLM_REPO@", "@MMPROJ@", local_dir="@DIR@/models")
PY
P1=$!
$A/cvenv/bin/python - > $A/dl_img.log 2>&1 <<'PY' &
from huggingface_hub import hf_hub_download as d
for f in ["diffusion_models/@UNET@", "text_encoders/@TE@", "vae/@VAE@"]:
    d("@REPO@", f, local_dir="@DIR@/cm")
PY
P2=$!
"#;

/// H3 包：各倉庫的檔下載到 $A/hf/<倉庫>，清單寫進 links.txt（等 ComfyUI 裝好再連進 models）
const FILES_DL: &str = r#"$A/cvenv/bin/python - > $A/dl_h3.log 2>&1 <<'PY' &
from huggingface_hub import hf_hub_download as d
rows = []
for repo, f, sub in @FILES@:
    rows.append(sub + "\t" + d(repo, f, local_dir="@DIR@/hf/" + repo.replace("/", "__")))
open("@DIR@/links.txt", "w").write("\n".join(rows) + "\n")
PY
P3=$!
"#;

/// H3 包：二采放大節點（固定 commit）
const NODES: &str = r#"N=$A/ComfyUI/custom_nodes/Comfyui_Minimax_h3_latent_Upscaler
if [ ! -d $N ]; then git clone -q @UPNODE@ $N || { rm -rf $N; die "下載 H3 放大節點失敗（GitHub 連不上？）：關機再開一次"; }; git -C $N checkout -q @UPCOMMIT@ || { rm -rf $N; die "H3 放大節點切換版本失敗：關機再開一次"; }; fi
N=$A/ComfyUI/custom_nodes/SelfLiftH3Sampler
if [ ! -d "$N" ]; then
  ( set -e; T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
    git clone -q --no-checkout @SLNODE@ "$T/repo" && git -C "$T/repo" checkout -q @SLCOMMIT@ -- vendor_selflift && test -f "$T/repo/vendor_selflift/__init__.py" && mv -T "$T/repo/vendor_selflift" "$N"
  ) || echo "SelfLift 節點沒裝起來（只是少「SelfLift 兩段取樣」）"
fi
N=$A/ComfyUI/custom_nodes/@RMDIR@
if [ ! -d $N ]; then { git clone -q @RMNODE@ $N && git -C $N checkout -q @RMCOMMIT@; } || { rm -rf $N; echo "RefMod 節點沒裝起來（只是少「用 RefMod 鎖臉」）"; }; fi
"#;

/// 啟動（或重新啟動）腦袋和 ComfyUI；只聽 127.0.0.1，外面要走 SSH 通道
const RUN: &str = r#"#!/bin/bash
A=@DIR@
cd $A
@STOP@
echo start > $A/step
@LLAMA_RUN@cd $A
setsid nohup $A/cvenv/bin/python $A/ComfyUI/main.py --listen 127.0.0.1 --port @COMFY_PORT@ < /dev/null > $A/comfy.log 2>&1 &
echo $! > $A/comfy.pid
echo ready > $A/step
"#;

/// 助手包：啟動 llama-server
const LLAMA_RUN: &str = r#"LS=$(find $A/llama -name llama-server -type f | head -1)
cd "$(dirname "$LS")"
LD_LIBRARY_PATH=$PWD:$LD_LIBRARY_PATH setsid nohup ./llama-server -m $A/models/@LLM_FILE@ --mmproj $A/models/@MMPROJ@ --host 127.0.0.1 --port @LLM_PORT@ -c 32768 --jinja --no-webui -np 1 --reasoning-format deepseek -ngl 99 -ctk q8_0 -ctv q8_0 -fa on -b 2048 -ub 2048 -t 6 -tb 7 < /dev/null > $A/llm.log 2>&1 &
echo $! > $A/llm.pid
"#;

/// 停掉這個資料夾開的腦袋和 ComfyUI（只認自己的 pid 檔與路徑，別的程式不碰）
const STOP: &str = r#"for f in $A/llm.pid $A/comfy.pid; do if [ -f $f ]; then kill $(cat $f) 2> /dev/null || true; rm -f $f; fi; done
if command -v pkill > /dev/null; then pkill -f "$A/ComfyUI/main.py" || true; pkill -f "llama-server -m $A/models" || true; fi
sleep 2"#;

/// 跟本機同一份 35B（SC117 量化的 llmfan46 heretic APEX I-Compact，檔案大小 17,016,624,544 位元組一致）
const LLM_REPO: &str = "SC117/Qwen3.6-35B-A3B-uncensored-heretic-Native-MTP-Preserved-APEX-GGUF";
const LLM_FILE: &str = "Qwen3.6-35B-A3B-uncensored-heretic-Native-MTP-Preserved-APEX-I-Compact.gguf";
const MMPROJ: &str = "mmproj-Qwen3.6-35B-A3B-uncensored-heretic-Native-MTP-Preserved-APEX-F16.gguf";
const LLAMA: &str = "b11574";

/// 這組包要下載的檔（Python list 寫法，給 FILES_DL）
fn files_py(packs: Packs) -> String {
    let mut rows: Vec<String> = vec![];
    for (on, list) in [(packs.h3, H3_FILES), (packs.h3x, H3X_FILES)] {
        if on {
            rows.extend(list.iter().map(|(r, f, sub)| format!("(\"{r}\", \"{f}\", \"{sub}\")")));
        }
    }
    format!("[{}]", rows.join(", "))
}

fn fill(s: &str, dir: &str, llm_port: u16, comfy_port: u16, packs: Packs) -> String {
    let pick = |on: bool, t: &str| if on { t.to_string() } else { String::new() };
    let mut waits = String::new();
    if packs.agent {
        waits.push_str("wait $P1\nwait $P2\n");
    }
    if packs.h3 {
        waits.push_str("wait $P3\n");
    }
    let need = if packs.agent && packs.h3 { "助手和 H3 一起用要 96GB 等級的卡（RTX PRO 6000），或在雲端設定只勾一個" } else { "要 48GB 等級的卡" };
    s.replace("@LLAMA_GET@", &pick(packs.agent, LLAMA_GET))
        .replace("@AGENT_DL@", &pick(packs.agent, AGENT_DL))
        .replace("@FILES_DL@", &pick(packs.h3, FILES_DL))
        .replace("@NODES@", &pick(packs.h3, NODES))
        .replace("@LLAMA_RUN@", &pick(packs.agent, LLAMA_RUN))
        .replace("@WAITS@", &waits)
        .replace("@FILES@", &files_py(packs))
        .replace("@UPNODE@", UPSCALER_NODE)
        .replace("@UPCOMMIT@", UPSCALER_COMMIT)
        .replace("@SLNODE@", SELFLIFT_NODE)
        .replace("@SLCOMMIT@", SELFLIFT_COMMIT)
        .replace("@RMDIR@", crate::refmod::DIR)
        .replace("@RMNODE@", crate::refmod::REPO)
        .replace("@RMCOMMIT@", crate::refmod::COMMIT)
        .replace("@VRAM_MB@", &packs.vram_mb().to_string())
        .replace("@VRAM_NEED@", need)
        .replace("@DISK_MB@", &(packs.disk_gb() * 1000).to_string())
        .replace("@DISK_GB@", &packs.disk_gb().to_string())
        .replace("@PACKS@", &packs.tag())
        .replace("@STOP@", STOP)
        .replace("@DIR@", dir)
        .replace("@LLAMA@", LLAMA)
        .replace("@LLM_REPO@", LLM_REPO)
        .replace("@LLM_FILE@", LLM_FILE)
        .replace("@MMPROJ@", MMPROJ)
        .replace("@REPO@", CLOUD_REPO)
        .replace("@UNET@", CLOUD_UNET)
        .replace("@TE@", graphs::MOSS_TE)
        .replace("@VAE@", graphs::MOSS_VAE)
        .replace("@LLM_PORT@", &llm_port.to_string())
        .replace("@COMFY_PORT@", &comfy_port.to_string())
}

/// 舊的只有助手包的版本（測試用）
#[cfg(test)]
pub fn boot_script(dir: &str) -> String {
    boot_script_for(dir, Packs::default())
}

#[cfg(test)]
pub fn run_script(dir: &str, llm_port: u16, comfy_port: u16) -> String {
    run_script_for(dir, llm_port, comfy_port, Packs::default())
}

pub fn boot_script_for(dir: &str, packs: Packs) -> String {
    fill(BOOT, dir, 0, 0, packs)
}

pub fn run_script_for(dir: &str, llm_port: u16, comfy_port: u16, packs: Packs) -> String {
    fill(RUN, dir, llm_port, comfy_port, packs)
}

/// 安裝步驟 → 中文
fn step_zh(step: &str) -> &'static str {
    match step {
        "check" => "檢查主機（驅動、顯存、硬碟）",
        "llama" => "下載 llama.cpp",
        "venv" => "準備 Python",
        "comfy" => "安裝 ComfyUI（模型同時在下載）",
        "models" => "等模型下載完",
        "installed" | "start" => "啟動腦袋和 ComfyUI",
        "ready" => "載入模型中",
        "error" => "安裝失敗",
        _ => "開機中",
    }
}

/// 遠端資料夾、主機、帳號只收安全字元（會放進 ssh 參數和 shell 指令；開頭不能是 -，免得被當成 ssh 選項）
pub(super) fn safe_word(s: &str, extra: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

/// LLM 網址：去掉結尾的 / 和 /v1（程式自己會接 /v1/chat/completions）
pub fn norm_url(u: &str) -> String {
    let mut u = u.trim().trim_end_matches('/').to_string();
    if u.ends_with("/v1") {
        u.truncate(u.len() - 3);
    }
    u.trim_end_matches('/').to_string()
}

/// 網址模式缺哪個網址：ComfyUI 一定要；腦袋只有勾了助手才要
fn url_missing(comfy: &str, llm: &str, packs: Packs) -> Result<(), &'static str> {
    if comfy.trim().is_empty() {
        return Err("還沒填 ComfyUI 的網址：按「雲端設定」填好再連");
    }
    if packs.agent && llm.trim().is_empty() {
        return Err("勾了生圖助手要填腦袋的網址：按「雲端設定」填好再連（不用助手就把它取消勾選）");
    }
    Ok(())
}

/// 看圖測試的回答（左紅右藍）裡兩個顏色都有才算看得到：沒看到圖的模型頂多猜中一個
fn vision_answer(body: &str) -> bool {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let a = tx(&v["choices"][0]["message"]["content"]).to_lowercase();
    (a.contains("red") || a.contains('红') || a.contains('紅')) && (a.contains("blue") || a.contains('蓝') || a.contains('藍'))
}

/// 外接 API 回錯時給人看的話（金鑰、餘額最常見；其他附對方原文）
fn api_failure(status: u16, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let said = [&v["error"]["message"], &v["message"], &v["msg"]].iter().map(|x| tx(x)).find(|s| !s.is_empty()).unwrap_or_else(|| body.chars().take(200).collect());
    match status {
        401 | 403 => format!("金鑰不對或沒有權限（{status}）：{said}"),
        402 => format!("帳戶餘額不足（402）：{said}"),
        429 => format!("額度用完或太頻繁（429）：{said}"),
        404 => format!("網址或模型名稱不對（404）：{said}"),
        _ => format!("外接 API 回應 {status}：{said}"),
    }
}

/// /object_info/MiniMaxH3ReferenceToVideo 的回應裡有這個節點
fn h3_node_ok(v: &Value) -> bool {
    v.get("MiniMaxH3ReferenceToVideo").is_some()
}

/// ComfyUI object_info 裡某欄位的選項（舊格式 [[...]]、新格式 ["COMBO", {options}] 都讀）
fn combo(info: &Value, node: &str, field: &str) -> Vec<String> {
    let spec = &info[node]["input"]["required"][field];
    spec[0].as_array().or_else(|| spec[1]["options"].as_array()).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

pub struct Endpoints {
    pub llm: String,
    pub comfy: String,
    pub llm_key: Option<String>,
    pub comfy_key: Option<String>,
    pub model: String,
}

impl Endpoints {
    pub fn remote(&self) -> crate::pe::Remote {
        crate::pe::Remote { base: self.llm.clone(), key: self.llm_key.clone(), model: self.model.clone(), api: false, provider: String::new() }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Pod {
    /// runpod（我們租的，關機＝刪機）／ssh（使用者自己的主機，關機＝停服務）
    kind: String,
    id: String,
    price: f64,
    created: f64,
    pub(crate) ip: String,
    port: u16,
    /// 實際的卡（顯示用）
    gpu: String,
    user: String,
    /// 雲端上的工作資料夾（絕對路徑；ssh 第一次連上才決定）
    pub(crate) dir: String,
    /// 使用者自己指定的私鑰（空＝生圖站自己的 id_ed25519）
    key: String,
    llm_port: u16,
    comfy_port: u16,
    /// 這台裝了哪些功能包（Packs::tag）
    packs: String,
}

impl Pod {
    fn to_value(&self) -> Value {
        json!({"kind": self.kind, "id": self.id, "price": self.price, "created": self.created, "ip": self.ip, "port": self.port, "gpu": self.gpu,
               "user": self.user, "dir": self.dir, "key": self.key, "llm_port": self.llm_port, "comfy_port": self.comfy_port, "packs": self.packs})
    }
    /// 舊版 pod.json 只有 RunPod 的欄位：缺的照 RunPod 補
    fn from_value(v: &Value) -> Option<Pod> {
        let id = tx(&v["id"]);
        let s = |k: &str, d: &str| Some(tx(&v[k])).filter(|x| !x.is_empty()).unwrap_or_else(|| d.to_string());
        let port = |k: &str, d: u16| v[k].as_u64().map(|p| p as u16).filter(|p| *p > 0).unwrap_or(d);
        (!id.is_empty()).then(|| Pod {
            kind: s("kind", "runpod"),
            id,
            price: v["price"].as_f64().unwrap_or(PRICE_HINT),
            created: v["created"].as_f64().unwrap_or_else(now),
            ip: tx(&v["ip"]),
            port: v["port"].as_u64().unwrap_or(0) as u16,
            gpu: tx(&v["gpu"]),
            user: s("user", "root"),
            dir: s("dir", RUNPOD_DIR),
            key: tx(&v["key"]),
            llm_port: port("llm_port", 8199),
            comfy_port: port("comfy_port", 8188),
            packs: s("packs", "agent"),
        })
    }
}

/// RunPod 回的機器資料裡的顯卡名稱（欄位名稱不確定，幾個常見的都看）
fn gpu_name_of(r: &Value) -> Option<String> {
    [&r["gpu"]["id"], &r["gpu"]["displayName"], &r["machine"]["gpuDisplayName"], &r["machine"]["gpuTypeId"]]
        .into_iter()
        .map(tx)
        .find(|s| !s.trim().is_empty())
        .map(|s| s.trim_start_matches("NVIDIA ").to_string())
}

struct St {
    /// off／starting／ready／stopping／error／left（上次程式關掉時沒關的機器）
    phase: &'static str,
    msg: String,
    pod: Option<Pod>,
    last_used: f64,
    idle_min: i64,
    /// 本機 LoRA 名稱 → 雲端 loras 資料夾裡的檔名（已經傳上去的）
    loras: HashMap<String, String>,
    /// 下次開機要租的卡（GpuChoice 的 key）
    gpu: String,
    /// 已經傳上雲端 input 的素材（H3 影片）
    inputs: std::collections::HashSet<String>,
}

pub struct Cloud {
    dir: PathBuf,
    st: Mutex<St>,
    /// cloud.json（金鑰已解密，只留在記憶體）
    cfg: Mutex<Map<String, Value>>,
    tunnel: Mutex<Option<std::process::Child>>,
    /// 開機中的工作（按「關機」時中止）
    job: Mutex<Option<CancellationToken>>,
    http: reqwest::Client,
    catalog: Mutex<Catalog>,
}

fn no_window(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Windows 內建的 OpenSSH（ssh.exe／ssh-keygen.exe）
fn ssh_bin(name: &str) -> PathBuf {
    let sys = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let p = sys.join("System32").join("OpenSSH").join(format!("{name}.exe"));
    if p.exists() {
        p
    } else {
        PathBuf::from(name)
    }
}

/// RunPod 金鑰的備用來源：環境變數，或使用者環境變數（setx 設的，不用重開程式）
fn env_key() -> Option<String> {
    if let Some(k) = std::env::var("RUNPOD_API_KEY").ok().map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
        return Some(k);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("reg")
            .args(["query", r"HKCU\Environment", "/v", "RUNPOD_API_KEY"])
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 3 && parts[0] == "RUNPOD_API_KEY" && parts[1].starts_with("REG_") {
                return Some(parts[2].to_string());
            }
        }
    }
    None
}

#[cfg(windows)]
fn seal(s: &str) -> Result<String, String> {
    crate::settings::protect(s).map_err(|e| format!("加密金鑰失敗：{e}"))
}
#[cfg(not(windows))]
fn seal(s: &str) -> Result<String, String> {
    Ok(s.to_string())
}
#[cfg(windows)]
fn unseal(s: &str) -> Option<String> {
    crate::settings::unprotect(s).ok()
}
#[cfg(not(windows))]
fn unseal(s: &str) -> Option<String> {
    Some(s.to_string())
}

/// cloud.json → 設定（金鑰解密）
fn load_catalog(dir: &Path) -> Catalog {
    let v = std::fs::read(dir.join("gpus.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or(Value::Null);
    Catalog { at: v["at"].as_f64().unwrap_or(0.0), live: parse_catalog(&v["raw"]), ..Default::default() }
}

fn load_cfg(dir: &Path) -> Map<String, Value> {
    let mut m = std::fs::read(dir.join("cloud.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    for k in SECRETS {
        if let Some(blob) = m.remove(&format!("{k}_dpapi")).and_then(|v| v.as_str().map(str::to_owned)) {
            if let Some(plain) = unseal(&blob) {
                m.insert(k.into(), json!(plain));
            }
        }
    }
    m
}

/// 設定 → 磁碟上的樣子（金鑰加密、明文欄位拿掉）
fn sealed(m: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let mut disk = m.clone();
    for k in SECRETS {
        let v = disk.remove(k).and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
        if !v.is_empty() {
            disk.insert(format!("{k}_dpapi"), json!(seal(&v)?));
        }
    }
    Ok(disk)
}

impl Cloud {
    pub fn preparing(&self) -> bool {
        matches!(self.st().phase, "starting" | "stopping")
    }
    pub fn new(dir: &Path) -> Cloud {
        let pod = std::fs::read(dir.join("pod.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| Pod::from_value(&v));
        let left = pod.as_ref().map(|p| p.kind.clone());
        // 上次選的顯卡、閒置幾分鐘自動關（prefs.json）：2026-11-10 以前只在記憶體，重開繪匣就回預設（長片設 240 分鐘會默默變回 20）
        let prefs = std::fs::read(dir.join("prefs.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or(Value::Null);
        Cloud {
            dir: dir.to_path_buf(),
            st: Mutex::new(St {
                phase: if left.is_some() { "left" } else { "off" },
                msg: match left.as_deref() {
                    Some("ssh") => "上次連的主機可能還開著：按「接回來」繼續用，或按「停止」停掉上面的服務".into(),
                    Some(_) => "上次的雲端機器可能還開著（還在計費）：按「接回來」繼續用，或按「關機」刪掉".into(),
                    None => String::new(),
                },
                pod,
                last_used: now(),
                idle_min: prefs["idle_min"].as_i64().map_or(IDLE_MIN, |m| m.clamp(5, 240)),
                loras: HashMap::new(),
                gpu: prefs["gpu"].as_str().filter(|g| !g.is_empty()).unwrap_or(GPUS[0].key).to_string(),
                inputs: Default::default(),
            }),
            cfg: Mutex::new(load_cfg(dir)),
            tunnel: Mutex::new(None),
            job: Mutex::new(None),
            http: reqwest::Client::builder()
                .proxy(crate::net::proxy())
                .connect_timeout(Duration::from_secs(15))
                .read_timeout(Duration::from_secs(180))
                .build()
                .expect("建立 HTTP client"),
            catalog: Mutex::new(load_catalog(dir)),
        }
    }

    fn catalog(&self) -> std::sync::MutexGuard<'_, Catalog> {
        self.catalog.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn choices(&self) -> Vec<GpuChoice> {
        gpu_choices(&self.catalog().live)
    }

    fn choice(&self, key: &str) -> Option<GpuChoice> {
        self.choices().into_iter().find(|g| g.key == key)
    }

    /// 顯卡目錄太舊就重抓（force＝不管多舊都抓）；同一時間只抓一次
    pub async fn refresh_gpus(&self, force: bool) -> Result<(), String> {
        {
            let mut c = self.catalog();
            let t = now();
            if c.busy || (!force && (t - c.at < CATALOG_TTL || t - c.tried < CATALOG_RETRY)) {
                return Ok(());
            }
            c.busy = true;
            c.tried = t;
        }
        let r = self.fetch_catalog().await;
        let mut c = self.catalog();
        c.busy = false;
        let raw = r?;
        let live = parse_catalog(&raw);
        if live.is_empty() {
            return Err("RunPod 的顯卡目錄是空的".into());
        }
        c.at = now();
        c.live = live;
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(self.dir.join("gpus.json"), json!({"at": c.at, "raw": raw}).to_string());
        Ok(())
    }

    async fn fetch_catalog(&self) -> Result<Value, String> {
        if self.api_key().is_some() {
            return self.api(reqwest::Method::GET,runpod::GPU_PATH,None).await;
        }
        let resp = self
            .http
            .post(CATALOG)
            .json(&json!({"query": CATALOG_Q}))
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| format!("連不到 RunPod：{}", crate::net::explain(&e, CATALOG)))?;
        if !resp.status().is_success() {
            return Err(format!("RunPod 顯卡目錄回應 {}", resp.status().as_u16()));
        }
        resp.json::<Value>().await.map_err(|e| format!("RunPod 顯卡目錄讀不懂：{e}"))
    }

    fn st(&self) -> std::sync::MutexGuard<'_, St> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 把選的顯卡、閒置分鐘寫進 prefs.json（寫不進去不擋事，下次開站回預設而已）
    fn save_prefs(&self) {
        let v = {
            let s = self.st();
            json!({"gpu": s.gpu, "idle_min": s.idle_min})
        };
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = crate::director::write_atomic(&self.dir.join("prefs.json"), &v);
    }

    fn cfg(&self) -> Map<String, Value> {
        self.cfg.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// 設定裡的一個字串（沒有就空字串）
    fn c(&self, k: &str) -> String {
        self.cfg.lock().unwrap_or_else(|e| e.into_inner()).get(k).map(tx).unwrap_or_default().trim().to_string()
    }

    /// 查詢自備網址的模型時，比對與取值要讀同一份設定，且不將金鑰傳給前端。
    pub(super) fn model_list_credentials(&self) -> (String, Option<String>) {
        let cfg = self.cfg.lock().unwrap_or_else(|e| e.into_inner());
        let value = |key: &str| cfg.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string();
        let secret = value("llm_key");
        (value("llm_url"), (!secret.is_empty()).then_some(secret))
    }

    /// 設定裡勾的功能包（下次開機要裝的）
    pub fn packs(&self) -> Packs {
        Packs::from_value(self.cfg().get("packs"))
    }

    /// 現在這台雲端裝了哪些包：自己開的機器看 pod.json；網址模式照設定（使用者自己負責那台有沒有裝）
    pub fn live_packs(&self) -> Option<Packs> {
        let s = self.st();
        if s.phase != "ready" {
            return None;
        }
        match &s.pod {
            Some(p) => Some(Packs::from_tag(&p.packs)),
            None => Some(Packs::from_value(self.cfg.lock().unwrap_or_else(|e| e.into_inner()).get("packs"))),
        }
    }

    pub fn provider(&self) -> &'static str {
        let p = self.c("provider");
        PROVIDERS.iter().find(|x| **x == p).copied().unwrap_or("runpod")
    }

    fn api_key(&self) -> Option<String> {
        Some(self.c("runpod_key")).filter(|k| !k.is_empty()).or_else(env_key)
    }

    /// 目前的連法缺什麼（網頁顯示用；沒缺回 Ok）
    fn missing(&self) -> Result<(), String> {
        match self.provider() {
            "ssh" if self.c("ssh_host").is_empty() => Err("還沒填主機位址：按「雲端設定」填好再連".into()),
            "url" => url_missing(&self.c("comfy_url"), &self.c("llm_url"), self.packs()).map_err(String::from),
            "runpod" if self.api_key().is_none() => Err("還沒填 RunPod 金鑰：按「雲端設定」貼上（RunPod 網站 Settings → API Keys）".into()),
            _ => Ok(()),
        }
    }

    fn set(&self, app: &Shared, phase: &'static str, msg: impl Into<String>) {
        {
            let mut s = self.st();
            s.phase = phase;
            s.msg = msg.into();
        }
        app.hub.send(json!({"type": "agent_cloud", "status": self.status()}));
    }

    /// 把機器記進 pod.json。寫不進去要回錯（RunPod 已經在計費：記不住編號，重開程式就接不回、關不掉）
    fn save_pod(&self, pod: &Pod) -> Result<(), String> {
        let f = self.dir.join("pod.json");
        let _ = std::fs::create_dir_all(&self.dir);
        crate::director::write_atomic(&f, &pod.to_value()).map_err(|e| format!("記不住雲端機器（編號 {}）：{e}", pod.id))
    }

    /// 機器已經關掉／斷線：清掉 pod.json
    fn forget_pod(&self) {
        let _ = std::fs::remove_file(self.dir.join("pod.json"));
    }

    /// 給網頁看的設定（金鑰只說有沒有填）
    fn cfg_view(&self) -> Value {
        let m = self.cfg();
        let mut v = Map::new();
        for k in ["ssh_host", "ssh_port", "ssh_user", "ssh_dir", "ssh_key", "ssh_price", "ssh_shutdown", "comfy_url", "llm_url", "llm_model"] {
            if let Some(x) = m.get(k) {
                v.insert(k.into(), x.clone());
            }
        }
        let has = |k: &str| m.get(k).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
        v.insert("provider".into(), json!(self.provider()));
        v.insert("packs".into(), self.packs().to_value());
        v.insert("has_runpod_key".into(), json!(has("runpod_key")));
        v.insert("runpod_env".into(), json!(env_key().is_some()));
        v.insert("has_comfy_key".into(), json!(has("comfy_key")));
        v.insert("has_llm_key".into(), json!(has("llm_key")));
        Value::Object(v)
    }

    // ---------------------------------------------------------------- 外接 API（DeepSeek、GLM…當助手的腦袋，生圖照樣走本機）
    /// 2026-11-02 起外接 API 的連線存在 brains.rs（llm_profiles.json，可以多組）；
    /// cloud.json 裡舊的 api_* 只在第一次開站時搬過去，之後不再讀寫（留著給降版用）。給 brains 搬家用
    pub fn cfg_snapshot(&self) -> Map<String, Value> {
        self.cfg()
    }

    /// 送一張左紅右藍的小圖問顏色。回得出兩個顏色才算看得到（有的服務收了圖卻默默丟掉，只看有沒有報錯不準）。
    /// 只回結果，記不記下來由呼叫端（brains 的 set_vision）決定
    pub async fn api_detect(&self, r: &crate::pe::Remote) -> Result<bool, String> {
        let mut im = image::RgbImage::new(64, 64);
        for (x, _, p) in im.enumerate_pixels_mut() {
            *p = if x < 32 { image::Rgb([220, 20, 20]) } else { image::Rgb([20, 20, 220]) };
        }
        let mut png = std::io::Cursor::new(Vec::new());
        im.write_to(&mut png, image::ImageFormat::Png).map_err(|e| format!("做測試圖失敗：{e}"))?;
        let part = crate::pe::image_part(png.get_ref());
        let ask = json!([part, {"type": "text", "text": "What two colors are in this image? Answer with the two color names only."}]);
        let (status, body) = self.api_ask(r, ask).await?;
        let vision = match status {
            200 => vision_answer(&body),
            // 400 可能是不收圖，也可能是模型名稱打錯：用純文字再問一次分開
            400 | 415 | 422 => {
                let (s2, b2) = self.api_ask(r, json!("Reply with OK.")).await?;
                if s2 != 200 {
                    return Err(api_failure(s2, &b2));
                }
                false
            }
            _ => return Err(api_failure(status, &body)),
        };
        Ok(vision)
    }

    async fn api_ask(&self, r: &crate::pe::Remote, content: Value) -> Result<(u16, String), String> {
        let body = json!({"model": r.model, "messages": [{"role": "user", "content": content}], "stream": false, "max_tokens": 1024});
        let mut req = self.http.post(crate::pe::chat_url(&r.base)).timeout(Duration::from_secs(120)).json(&body);
        if let Some(k) = &r.key {
            req = req.bearer_auth(k);
        }
        let resp = req.send().await.map_err(|e| format!("連不到外接 API：{}", e.without_url()))?;
        let status = resp.status().as_u16();
        Ok((status, resp.text().await.unwrap_or_default()))
    }

    /// 閒置自動關有沒有作用：RunPod 一定有；自己的主機要勾「順便關主機」；網址模式沒有
    fn idle_applies(&self, pod: Option<&Pod>) -> bool {
        match pod {
            Some(p) if p.kind == "runpod" => true,
            Some(_) => truthy(self.cfg().get("ssh_shutdown")),
            None => false,
        }
    }

    /// 網頁用（不含金鑰、不含 IP）
    pub fn status(&self) -> Value {
        let choices = self.choices();
        let gpus_at = self.catalog().at;
        let s = self.st();
        let opt = choices.iter().find(|g| g.key == s.gpu).unwrap_or(&choices[0]);
        let (price, mins, cost) = match &s.pod {
            Some(p) => {
                let mins = ((now() - p.created) / 60.0).max(0.0);
                (p.price, mins.round(), (p.price * mins / 60.0 * 100.0).round() / 100.0)
            }
            None => (opt.price_hi, 0.0, 0.0),
        };
        // 自己的主機還沒讀到顯卡名稱時不要冒出 RunPod 選項的卡名
        let gpu = match &s.pod {
            Some(p) if !p.gpu.is_empty() => p.gpu.clone(),
            Some(p) if p.kind == "ssh" => "自己的主機".to_string(),
            _ => opt.name.to_string(),
        };
        let gpus: Vec<Value> = choices
            .iter()
            .map(|g| json!({"key": g.key, "name": g.name, "price_lo": g.price_lo, "price_hi": g.price_hi, "note": g.note, "vram": g.vram,
                            "stock": g.stock, "preset": g.preset}))
            .collect();
        let idle_on = self.idle_applies(s.pod.as_ref());
        let idle_left = (s.phase == "ready" && idle_on).then(|| ((s.idle_min as f64 * 60.0 - (now() - s.last_used)) / 60.0).max(0.0).ceil());
        let pubkey = std::fs::read_to_string(self.key_file().with_extension("pub")).ok().map(|k| k.trim().to_string());
        let missing = self.missing().err();
        json!({"phase": s.phase, "msg": s.msg, "pod": s.pod.as_ref().map(|p| p.id.clone()), "kind": s.pod.as_ref().map(|p| p.kind.clone()),
               "gpu": gpu, "gpu_key": opt.key, "gpus": gpus, "gpus_at": gpus_at, "price": price, "minutes": mins, "cost": cost,
               "idle_min": s.idle_min, "idle_left": idle_left, "idle_on": idle_on, "has_key": missing.is_none(), "missing": missing,
               "provider": self.provider(), "cfg": self.cfg_view(), "pubkey": pubkey, "model": CLOUD_UNET,
               "packs": Packs::from_value(self.cfg.lock().unwrap_or_else(|e| e.into_inner()).get("packs")).to_value(),
               "pod_packs": s.pod.as_ref().map(|p| Packs::from_tag(&p.packs).to_value())})
    }

    /// 雲端可以用的時候才有：llama-server 和 ComfyUI 的網址。SSH 通道斷了會自己重開
    pub fn endpoints(&self) -> Option<Endpoints> {
        let pod = {
            let s = self.st();
            if s.phase != "ready" {
                return None;
            }
            s.pod.clone()
        };
        let Some(pod) = pod else {
            // 網址模式：連線時已經檢查過
            if self.provider() != "url" {
                return None;
            }
            let key = |k: &str| Some(self.c(k)).filter(|s| !s.is_empty());
            let model = self.c("llm_model");
            return Some(Endpoints {
                llm: norm_url(&self.c("llm_url")),
                comfy: self.c("comfy_url").trim_end_matches('/').to_string(),
                llm_key: key("llm_key"),
                comfy_key: key("comfy_key"),
                model: if model.is_empty() { "remote".into() } else { model },
            });
        };
        let alive = {
            let mut t = self.tunnel.lock().unwrap_or_else(|e| e.into_inner());
            match t.as_mut() {
                Some(c) => matches!(c.try_wait(), Ok(None)),
                None => false,
            }
        };
        if !alive {
            if let Err(e) = self.open_tunnel(&pod) {
                eprintln!("雲端通道重開失敗：{e}");
                return None;
            }
        }
        // 自己架的一律是 35B-A3B（MoE）
        Some(Endpoints {
            llm: format!("http://127.0.0.1:{LLM_LOCAL}"),
            comfy: format!("http://127.0.0.1:{COMFY_LOCAL}"),
            llm_key: None,
            comfy_key: None,
            model: "remote-a3b".into(),
        })
    }

    pub fn touch(&self) {
        self.st().last_used = now();
    }

    fn key_file(&self) -> PathBuf {
        self.dir.join("id_ed25519")
    }

    fn ssh_args(&self, pod: &Pod) -> Vec<String> {
        let key = if pod.key.is_empty() { self.key_file() } else { PathBuf::from(&pod.key) };
        vec![
            "-i".into(),
            key.to_string_lossy().into(),
            "-o".into(),
            "IdentitiesOnly=yes".into(),
            "-o".into(),
            "StrictHostKeyChecking=no".into(),
            "-o".into(),
            format!("UserKnownHostsFile={}", self.dir.join(format!("known_hosts_{}", pod.id)).to_string_lossy()),
            "-o".into(),
            "BatchMode=yes".into(),
            "-o".into(),
            "ConnectTimeout=20".into(),
            "-o".into(),
            "LogLevel=ERROR".into(),
            "-o".into(),
            "ServerAliveInterval=30".into(),
            "-p".into(),
            pod.port.to_string(),
        ]
    }

    fn ssh_command(&self, pod: &Pod, cmd: &str, input: bool) -> tokio::process::Command {
        let mut c = tokio::process::Command::new(ssh_bin("ssh"));
        c.args(self.ssh_args(pod))
            .arg(format!("{}@{}", pod.user, pod.ip))
            .arg(cmd)
            .stdin(if input { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        no_window(&mut c);
        c
    }

    /// 腳本走標準輸入，裡面的口令不會出現在 ssh 或遠端 bash 的指令列。
    pub(crate) async fn train_script(&self, pod: &Pod, script: &str) -> Result<String, String> {
        self.train_script_timeout(pod, script, Duration::from_secs(60)).await
    }

    pub(super) async fn train_script_timeout(&self, pod: &Pod, script: &str, timeout: Duration) -> Result<String, String> {
        let mut child = self.ssh_command(pod, "bash -s", true).spawn().map_err(|e| format!("開 SSH 失敗：{e}"))?;
        tokio::time::timeout(timeout, async {
            let mut input = child.stdin.take().ok_or("SSH 沒有標準輸入")?;
            input.write_all(script.as_bytes()).await.map_err(|e| e.to_string())?;
            drop(input);
            let out = child.wait_with_output().await.map_err(|e| e.to_string())?;
            if !out.status.success() {
                return Err(format!("雲端指令失敗：{}", String::from_utf8_lossy(&out.stderr).trim()));
            }
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        }).await.map_err(|_| "連雲端逾時".to_string())?
    }

    /// 訓練自己持有這條通道，收掉時不影響助手或 H3。
    pub(crate) fn train_tunnel(&self, pod: &Pod, local: u16, remote: u16) -> Result<tokio::process::Child, String> {
        let mut c = tokio::process::Command::new(ssh_bin("ssh"));
        c.args(self.ssh_args(pod))
            .args(["-N", "-o", "ExitOnForwardFailure=yes", "-L", &format!("127.0.0.1:{local}:127.0.0.1:{remote}")])
            .arg(format!("{}@{}", pod.user, pod.ip))
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
        no_window(&mut c);
        let child = c.spawn().map_err(|e| format!("開訓練通道失敗：{e}"))?;
        // 綁進整個程式共用的 Job：繪匣被強制結束時 ssh 不會留著占本機的 port
        if let Some(pid) = child.id() {
            crate::job::bind_to_app(pid);
        }
        Ok(child)
    }

    /// 在雲端跑一個指令（stdin 可以餵資料，例如上傳檔案）；回傳標準輸出
    async fn ssh(&self, pod: &Pod, cmd: &str, stdin: Option<&Path>, timeout: Duration) -> Result<String, String> {
        let mut c = self.ssh_command(pod, cmd, stdin.is_some());
        let mut child = c.spawn().map_err(|e| format!("執行 ssh 失敗：{e}"))?;
        if let Some(src) = stdin {
            let mut inp = child.stdin.take().ok_or("ssh stdin")?;
            let mut f = tokio::fs::File::open(src).await.map_err(|e| format!("讀 {} 失敗：{e}", src.display()))?;
            tokio::io::copy(&mut f, &mut inp).await.map_err(|e| format!("上傳失敗：{e}"))?;
            inp.shutdown().await.ok();
            drop(inp);
        }
        let out = tokio::time::timeout(timeout, child.wait_with_output())
            .await
            .map_err(|_| "連雲端逾時".to_string())?
            .map_err(|e| format!("ssh 失敗：{e}"))?;
        if !out.status.success() {
            return Err(format!("雲端指令失敗：{}", String::from_utf8_lossy(&out.stderr).chars().take(300).collect::<String>()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }

    /// 寫一個腳本到雲端的工作資料夾
    async fn upload_text(&self, pod: &Pod, name: &str, text: &str) -> Result<(), String> {
        let f = self.dir.join(name);
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("建立 {} 失敗：{e}", self.dir.display()))?;
        std::fs::write(&f, text.replace("\r\n", "\n")).map_err(|e| format!("寫 {name} 失敗：{e}"))?;
        self.ssh(pod, &format!("mkdir -p '{d}' && cat > '{d}/{name}'", d = pod.dir), Some(&f), Duration::from_secs(60)).await?;
        Ok(())
    }

    fn open_tunnel(&self, pod: &Pod) -> Result<(), String> {
        let mut t = self.tunnel.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut old) = t.take() {
            let _ = old.kill();
            let _ = old.wait();
        }
        let mut c = std::process::Command::new(ssh_bin("ssh"));
        c.args(self.ssh_args(pod))
            .args([
                "-N",
                "-o",
                "ExitOnForwardFailure=yes",
                "-L",
                &format!("127.0.0.1:{LLM_LOCAL}:127.0.0.1:{}", pod.llm_port),
                "-L",
                &format!("127.0.0.1:{COMFY_LOCAL}:127.0.0.1:{}", pod.comfy_port),
            ])
            .arg(format!("{}@{}", pod.user, pod.ip))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        let child = c.spawn().map_err(|e| format!("開 SSH 通道失敗：{e}"))?;
        // 綁進整個程式共用的 Job：繪匣被強制結束時 ssh 不會變孤兒、一直占著本機的 LLM_LOCAL／COMFY_LOCAL（下次開通道會因 port 被占而失敗）
        crate::job::bind_child(&child);
        *t = Some(child);
        Ok(())
    }

    fn close_tunnel(&self) {
        if let Some(mut c) = self.tunnel.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn tunnel_dead(&self) -> bool {
        self.tunnel.lock().unwrap_or_else(|e| e.into_inner()).as_mut().is_none_or(|c| !matches!(c.try_wait(), Ok(None)))
    }

    /// 通道那頭的腦袋和 ComfyUI 是不是都好了
    async fn healthy(&self) -> (bool, bool) {
        let agent = self.st().pod.as_ref().is_none_or(|p| Packs::from_tag(&p.packs).agent);
        let get = |u: String| self.http.get(u).timeout(Duration::from_secs(5)).send();
        let llm = !agent || get(format!("http://127.0.0.1:{LLM_LOCAL}/health")).await.is_ok_and(|r| r.status().is_success());
        let comfy = get(format!("http://127.0.0.1:{COMFY_LOCAL}/system_stats")).await.is_ok_and(|r| r.status().is_success());
        (llm, comfy)
    }

    /// 訓練台開「訓練機」用：同一把 RunPod 金鑰的 REST 請求
    pub(super) async fn rp(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, String> {
        self.api(method, path, body).await
    }

    async fn api(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let key = self.api_key().ok_or("找不到 RunPod 金鑰：按「雲端設定」貼上（RunPod 網站 Settings → API Keys）")?;
        runpod::request(&self.http,runpod::ROOT,&key,method,path,body).await
    }

    /// A v2 404 alone does not prove a machine has been deleted. Only detach after
    /// the operator has checked the console, typed the exact saved id and the
    /// current credential still cannot find that id. Never send another DELETE.
    pub(super) async fn confirm_absent(&self, expected:&str, b:&Value)->Result<(),String>{
        if !runpod::confirmed(expected,b){return Err("請先到 RunPod 確認已刪除，再輸入相符的機器編號。".into())}
        match self.api(reqwest::Method::GET,&format!("/pods/{expected}"),None).await {
            Err(e) if e.starts_with("RunPod 回應 404：")=>Ok(()),
            Err(e)=>Err(e),
            Ok(_)=>Err("仍能查到這台機器。請先處理雲端機器，已保留連線紀錄。".into()),
        }
    }

    /// 網址模式的 HTTP 請求（有 token 就帶上）
    fn req(&self, method: reqwest::Method, url: String, key: Option<&str>) -> reqwest::RequestBuilder {
        let r = self.http.request(method, url);
        match key {
            Some(k) if !k.is_empty() => r.bearer_auth(k),
            _ => r,
        }
    }

    /// 沒有 SSH 金鑰就用 Windows 內建的 ssh-keygen 做一把，權限收緊到只有自己（OpenSSH 會拒絕別人讀得到的私鑰）
    pub(crate) async fn ensure_key(&self) -> Result<String, String> {
        let k = self.key_file();
        if !k.exists() {
            std::fs::create_dir_all(&self.dir).map_err(|e| format!("建立 {} 失敗：{e}", self.dir.display()))?;
            let mut c = tokio::process::Command::new(ssh_bin("ssh-keygen"));
            c.args(["-q", "-t", "ed25519", "-N", "", "-C", "anima-agent", "-f"]).arg(&k).stdin(Stdio::null());
            no_window(&mut c);
            let st = c.status().await.map_err(|e| format!("執行 ssh-keygen 失敗：{e}（Windows 設定 → 選用功能 → OpenSSH 用戶端）"))?;
            if !st.success() {
                return Err("ssh-keygen 失敗".into());
            }
        }
        #[cfg(windows)]
        if let Ok(user) = std::env::var("USERNAME") {
            let mut c = tokio::process::Command::new("icacls");
            c.arg(&k).args(["/inheritance:r", "/grant:r", &format!("{user}:F")]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            no_window(&mut c);
            let _ = c.status().await;
        }
        let pubk = std::fs::read_to_string(k.with_extension("pub")).map_err(|e| format!("讀公鑰失敗：{e}"))?;
        Ok(pubk.trim().to_string())
    }

    /// 設定裡的自己主機 → Pod（還沒決定資料夾）
    pub(crate) fn ssh_pod(&self) -> Pod {
        let m = self.cfg();
        let host = self.c("ssh_host");
        let port = m.get("ssh_port").and_then(Value::as_u64).filter(|p| (1..=65535).contains(p)).unwrap_or(22) as u16;
        let user = Some(self.c("ssh_user")).filter(|u| !u.is_empty()).unwrap_or_else(|| "root".into());
        let id: String = format!("ssh-{host}-{port}").chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        Pod {
            kind: "ssh".into(),
            id,
            price: m.get("ssh_price").and_then(Value::as_f64).unwrap_or(0.0),
            created: now(),
            ip: host,
            port,
            gpu: String::new(),
            user,
            dir: self.c("ssh_dir"),
            key: self.c("ssh_key"),
            llm_port: SSH_LLM_PORT,
            comfy_port: SSH_COMFY_PORT,
            packs: self.packs().tag(),
        }
    }

    /// 自己的主機：決定工作資料夾（設定沒填就用 /workspace/anima_agent，不能寫就用家目錄）、讀顯卡名稱
    pub(crate) async fn ssh_probe(&self, pod: &mut Pod) -> Result<(String, Option<f64>), String> {
        let want = pod.dir.clone();
        let cmd = format!(
            "D='{want}'; case \"$D\" in '') if [ -d /workspace ] && [ -w /workspace ]; then D=/workspace/anima_agent; else D=$HOME/anima_agent; fi;; '~/'*) D=$HOME/${{D#'~/'}};; esac; \
             mkdir -p \"$D\" && echo \"$D\"; nvidia-smi --query-gpu=name,memory.total --format=csv,noheader 2>/dev/null | head -1; \
             df -Pm \"$D\" | awk 'NR==2 {{print $4}}'"
        );
        let out = self.ssh(pod, &cmd, None, Duration::from_secs(40)).await?;
        let mut lines = out.lines().map(str::trim);
        let dir = lines.next().unwrap_or("").to_string();
        if !dir.starts_with('/') || !safe_word(&dir, "/._-~") {
            return Err(format!("主機上的資料夾不能用：{dir}"));
        }
        pod.dir = dir;
        let gpu = lines.next().unwrap_or("").to_string();
        let free: f64 = lines.next().and_then(|l| l.parse().ok()).unwrap_or(0.0);
        pod.gpu = gpu.split(',').next().unwrap_or("").trim().trim_start_matches("NVIDIA ").to_string();
        let vram = gpu.rsplit_once(',').and_then(|(_, m)| m.split_whitespace().next()?.parse::<f64>().ok()).map(|m| m / 1024.0);
        Ok((format!(
            "{}；硬碟剩 {:.0} GB；資料夾 {}",
            if gpu.is_empty() { "找不到 NVIDIA 顯卡（nvidia-smi 不能用）".to_string() } else { gpu.replace(", ", "、") },
            free / 1024.0,
            pod.dir
        ), vram))
    }

    /// 網址模式：照勾的功能包檢查（助手：MOSS 三個檔＋腦袋；H3：有 H3 節點）
    async fn check_url(&self) -> Result<String, String> {
        let packs = self.packs();
        url_missing(&self.c("comfy_url"), &self.c("llm_url"), packs)?;
        let comfy = self.c("comfy_url").trim_end_matches('/').to_string();
        let llm = norm_url(&self.c("llm_url"));
        let urls = if packs.agent { vec![&comfy, &llm] } else { vec![&comfy] };
        for u in urls {
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                return Err(format!("網址要用 http:// 或 https:// 開頭：{u}"));
            }
        }
        let (ck, lk) = (self.c("comfy_key"), self.c("llm_key"));
        let get = |u: String, k: &str| self.req(reqwest::Method::GET, u, Some(k)).timeout(Duration::from_secs(20)).send();
        let r = get(format!("{comfy}/system_stats"), &ck).await.map_err(|e| format!("連不到 ComfyUI（{comfy}）：{e}"))?;
        if !r.status().is_success() {
            return Err(format!("ComfyUI 回應 {}（網址或 token 不對？）", r.status().as_u16()));
        }
        let stats: Value = r.json().await.unwrap_or(Value::Null);
        let gpu = tx(&stats["devices"][0]["name"]);
        let gpu = if gpu.is_empty() { "讀不到顯卡名稱".to_string() } else { gpu };
        if packs.h3 {
            let v: Value = get(format!("{comfy}/object_info/MiniMaxH3ReferenceToVideo"), &ck)
                .await
                .map_err(|e| format!("讀 ComfyUI 節點清單失敗：{e}"))?
                .json()
                .await
                .unwrap_or(Value::Null);
            if !h3_node_ok(&v) {
                return Err("遠端 ComfyUI 沒有 MiniMax H3 節點：更新 ComfyUI 到有 H3 的版本（不用 H3 影片台就在雲端設定取消勾選）".into());
            }
        }
        if !packs.agent {
            return Ok(format!("ComfyUI 好了（{gpu}）"));
        }
        let mut info = Map::new();
        for node in ["UNETLoader", "CLIPLoader", "VAELoader"] {
            let v: Value = get(format!("{comfy}/object_info/{node}"), &ck).await.map_err(|e| format!("讀 ComfyUI 模型清單失敗：{e}"))?.json().await.unwrap_or(Value::Null);
            if let Some(x) = v.get(node) {
                info.insert(node.into(), x.clone());
            }
        }
        let info = Value::Object(info);
        if !combo(&info, "CLIPLoader", "type").iter().any(|t| t == "moss_image") {
            return Err("遠端 ComfyUI 太舊，還沒有 MOSS-Image 支援：更新到最新版（2026-10 之後的 master）".into());
        }
        let miss: Vec<&str> = [("UNETLoader", "unet_name", CLOUD_UNET), ("CLIPLoader", "clip_name", graphs::MOSS_TE), ("VAELoader", "vae_name", graphs::MOSS_VAE)]
            .into_iter()
            .filter(|t| !combo(&info, t.0, t.1).iter().any(|x| x == t.2))
            .map(|t| t.2)
            .collect();
        if !miss.is_empty() {
            return Err(format!(
                "遠端 ComfyUI 缺少 MOSS-Image 的檔案：{}（Hugging Face 的 {CLOUD_REPO}，分別放進 models 的 diffusion_models、text_encoders、vae）",
                miss.join("、")
            ));
        }
        let r = get(format!("{llm}/v1/models"), &lk).await.map_err(|e| format!("連不到腦袋（{llm}）：{e}"))?;
        if !r.status().is_success() {
            return Err(format!("腦袋回應 {}（網址或金鑰不對？要 OpenAI 相容的網址，例如 llama-server、vLLM）", r.status().as_u16()));
        }
        let models: Value = r.json().await.unwrap_or(Value::Null);
        let first = tx(&models["data"][0]["id"]);
        Ok(format!("ComfyUI 好了（{gpu}）；腦袋好了（{}）", if first.is_empty() { "模型名稱讀不到".into() } else { first }))
    }
}

mod boot;
pub use boot::{ack_removed, config, gpus, idle, spawn_idle_watch, ssh_check, start, status, stop, test};
mod render;
pub use render::{chain_ref_node_ready, ensure_chain_nodes, fetch_output, has_output, invalidate_output, mark_output, remote_has_node, remote_options, render, run_graph, run_raw, upload_input, upload_output, upload_refmods};
pub(super) use render::{exec_error, keep_output};

#[cfg(test)]
mod tests;
