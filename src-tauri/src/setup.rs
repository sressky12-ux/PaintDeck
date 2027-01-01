//! 第一次啟動精靈（之後也當「安裝與修復」用）：決定資料位置和 ComfyUI 位置，裝齊 AI 改寫節點、llama.cpp、反推模型、生圖模型。
//! 對照舊版 tools\install_share.py＋fetch.py＋restore_models.py。每一步都可以重跑：已經有的略過，下載斷掉從 .part 接著下載。
//!
//! 設定檔 config.json（桌面版放在 %APPDATA%\local.anima.studio\）：{"data_root": 資料根目錄, "comfy_dir": ComfyUI_windows_portable}
//! res：程式附帶的檔案（extras\anima_prompt_enhancer、extras\workflows、extras\loras、extras\comfy_moss、share\models_*.json、share\lora設定.json）
//! 測試：環境變數 ANIMA_DL_MIRROR＝本機網址時，所有下載改從「那個網址/檔名」抓；
//!       ANIMA_FAKE_GPUS＝跟 WMI 偵測一樣格式的 JSON（{"vc": [...], "reg": [...]}，見 gpu.rs gpus_from_wmi）時，不問 nvidia-smi、改用這張假清單
//!       （在 N 卡電腦上測 A 卡、Intel、沒有顯示卡的流程）；"fail"＝模擬偵測失敗
//!
//!   GET  /api/setup/scan      找電腦裡現有的生圖站資料、ComfyUI，顯示卡、硬碟空間、建議的位置
//!   POST /api/setup/check     {data_root, comfy_dir, gpu?, amd_gfx?} → 每一項裝了沒、缺多少模型（gpu、amd_gfx＝第二頁還沒存的顯示卡選擇）
//!   POST /api/setup/run       {data_root, comfy_dir, packs: [功能包…]（或舊的 models: basic|full|none）, gpu?, amd_gfx?} → 背景開始安裝（顯示卡選擇存到 comfy.json）；
//!                             {only: "tools"}＝只補影音工作台的 Node.js、ffmpeg
//!   GET  /api/setup/status    安裝進度（網頁每秒問一次）
//!   POST /api/setup/cancel    停止下載（已經下載的部分留著，下次接著下載）
//!   POST /api/setup/finish    完成：設定檔要已經有效；桌面版會切到正式畫面
//!   POST /api/setup/model_scan {roots?}    掃描這台電腦已經有的模型（背景跑；roots＝只掃這些資料夾，沒給＝每顆硬碟）；…/status {data_root, comfy_dir} 看結果、…/cancel 停止
//!   POST /api/setup/model_dirs  {data_root, comfy_dir, dirs: [{kind, path}]} → 加進外部模型資料夾（原地使用、不搬檔，見 model_dirs.rs）
//!   POST /api/setup/pick_folder {title?, start?} → 跳出 Windows 的選資料夾視窗，{path | null}（設定頁加模型資料夾也用這個）
//!   GET  /api/setup/net         代理、下載來源的設定和偵測結果（net.rs）；POST {proxy, proxy_url, hf} 存設定
//!   POST /api/setup/net/test    每個下載來源（Hugging Face、鏡像、GitHub、Civitai、Node.js）連不連得到
//!   GET  /api/setup/comfy_opts  ComfyUI 啟動方式（gpu.rs 的 comfy.json：額外參數、我自己開 ComfyUI、用 CPU 跑）和現在這份 ComfyUI 認出來的種類；
//!                               POST {extra_args?, external?, cpu?, gpu?, amd_gfx?} 存設定（下次開 ComfyUI 生效）
use crate::db::Db;
use crate::gpu;
use crate::maint;
use crate::paths::Paths;
use crate::pe::win;
use crate::settings;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

/// 0.43 缺 H3 Image。2027-01-01 核對官方 v0.50.0 的 Windows 發行檔固定大小和摘要。
pub const COMFY_VERSION: &str = "0.50.0";
pub const COMFY_URL: &str = "https://github.com/Comfy-Org/ComfyUI/releases/download/v0.50.0/ComfyUI_windows_portable_nvidia.7z";
pub const COMFY_SIZE: u64 = 1_970_315_900;
const COMFY_SHA: &str = "ee186ed7678eba4ce4afde6c1d4c0ff8eff708043fa7bf926c2bdb28e7b59f1d";
pub const COMFY_AMD_URL: &str = "https://github.com/Comfy-Org/ComfyUI/releases/download/v0.50.0/ComfyUI_windows_portable_amd.7z";
pub const COMFY_AMD_SIZE: u64 = 1_587_621_825;
const COMFY_AMD_SHA: &str = "e225d57f159956f0625d7118ce92f6a370e01d71751b7440c55cb3ed8baf7563";
pub const COMFY_INTEL_URL: &str = "https://github.com/Comfy-Org/ComfyUI/releases/download/v0.50.0/ComfyUI_windows_portable_intel.7z";
pub const COMFY_INTEL_SIZE: u64 = 1_403_003_776;
const COMFY_INTEL_SHA: &str = "85404bb9242ed73f56c0eef7eb67f766433632744ecd93bfbb4789f6a146bbc7";
pub const COMFY_CU126_URL: &str = "https://github.com/Comfy-Org/ComfyUI/releases/download/v0.50.0/ComfyUI_windows_portable_nvidia_cu126.7z";
pub const COMFY_CU126_SIZE: u64 = 1_861_634_192;
const COMFY_CU126_SHA: &str = "13708eed38230bd4da56f689d46dea0e9308dcf487381baff997553f46b5d309";
/// 生圖站是對這一版測的：掃到比它舊的 ComfyUI 會提醒（缺的功能要到畫圖時才出錯）
pub const COMFY_MIN_VERSION: &str = "0.38.0";
/// 精靈裝的 llama.cpp 版本（2026-12-12 從 b11505 升上來：Qwen4 要 b12969 以後，舊版報 unknown pre-tokenizer type: 'qwen4'）。
/// 解開後在 bin 裡寫 llama-build.txt；裝著的比 LLAMA_MIN_BUILD 舊，「安裝與修復」就當成要重裝
pub const LLAMA_BUILD: u32 = 13171;
pub const LLAMA_MIN_BUILD: u32 = 12969;
const LLAMA_BUILD_FILE: &str = "llama-build.txt";
/// llama.cpp b13171（CUDA 12.4）：AI 改寫用的 llama-server 和 CUDA 執行檔
/// （網址, 大小）；大小是 2026-12-12 用 GitHub API 查的，下載完會核對。CUDA 執行檔跟 b11505 那包一模一樣（同大小）
const LLAMA: &[(&str, u64)] = &[
    ("https://github.com/ggml-org/llama.cpp/releases/download/b13171/llama-b13171-bin-win-cuda-12.4-x64.zip", 377_856_069),
    ("https://github.com/ggml-org/llama.cpp/releases/download/b13171/cudart-llama-bin-win-cuda-12.4-x64.zip", 391_443_627),
];
/// 同一版的 Vulkan 版（A 卡、Intel、沒有顯示卡的電腦用：Vulkan 由顯示卡驅動提供，不用 CUDA 執行檔，沒有能用的顯示卡就用 CPU；解開約 95MB）。
/// 大小是 2026-12-12 查的。
/// pe.rs 用的 -ngl、--device none、-ncmoe、-ctk/-ctv q8_0、-fa on、--no-mmproj-offload b13171 的 --help 都還在（b11505 時在 RTX 3070 上走 Vulkan 實跑過；b13171 只跑過 CUDA 版）
const LLAMA_VULKAN: &[(&str, u64)] =
    &[("https://github.com/ggml-org/llama.cpp/releases/download/b13171/llama-b13171-bin-win-vulkan-x64.zip", 39_010_051)];

/// 要下載的 ComfyUI 免安裝版：（網址, 大小）。variant＝gpu::GpuPlan 的 variant；沒有能用的顯示卡（cpu）也用 NVIDIA 版（啟動時加 --cpu）。
/// legacy＝GpuPlan 的 legacy（N 卡是 GTX 10 系列以前的舊卡：cu126 版）
fn comfy_package(variant: &str, legacy: bool) -> (&'static str, u64, &'static str) {
    match variant {
        "amd" => (COMFY_AMD_URL, COMFY_AMD_SIZE, COMFY_AMD_SHA),
        "intel" => (COMFY_INTEL_URL, COMFY_INTEL_SIZE, COMFY_INTEL_SHA),
        "nvidia" if legacy => (COMFY_CU126_URL, COMFY_CU126_SIZE, COMFY_CU126_SHA),
        _ => (COMFY_URL, COMFY_SIZE, COMFY_SHA),
    }
}

/// Linux 版的 llama.cpp（同一版 b13171）：N 卡 CUDA 12.8（要驅動 570 以上）＋CUDA 執行檔，其他 Vulkan。
/// 都是 .tar.gz、裡面一層資料夾（解開時拿掉那一層）。大小是 2026-12-12 用 GitHub API 查的
const LLAMA_LINUX: &[(&str, u64)] = &[
    ("https://github.com/ggml-org/llama.cpp/releases/download/b13171/llama-b13171-bin-ubuntu-cuda-12.8-x64.tar.gz", 231_041_958),
    ("https://github.com/ggml-org/llama.cpp/releases/download/b13171/cudart-llama-b13171-bin-ubuntu-cuda-12.8-x64.tar.gz", 594_373_580),
];
const LLAMA_LINUX_VULKAN: &[(&str, u64)] =
    &[("https://github.com/ggml-org/llama.cpp/releases/download/b13171/llama-b13171-bin-ubuntu-vulkan-x64.tar.gz", 36_947_787)];

/// Linux 沒有 ComfyUI 免安裝版：精靈自己組一份同樣擺法的（<位置>/python 是可攜式 Python、<位置>/ComfyUI 是原始碼），
/// comfy_layout 照「秋葉整合包」那條（外層 python）就認得，不用另外的偵測。
/// 可攜式 Python：astral-sh/python-build-standalone 的 install_only 版（官方 CPython 編好的，含 pip）。SHA256 照它的 SHA256SUMS（2026-11-07）
const LINUX_PYTHON: (&str, u64, &str) = (
    "https://github.com/astral-sh/python-build-standalone/releases/download/20261026/cpython-3.12.16%2B20261026-x86_64-unknown-linux-gnu-install_only.tar.gz",
    67_921_566,
    "6a79e922e50006b601f29e688407659da1c2b86ebcd4e9c7254cf234be8b89de",
);
/// ComfyUI 原始碼（跟 Windows 免安裝版同一版）。GitHub 的 tag 壓縮檔是現場打包的，大小不固定：解開後看 main.py 在不在
const COMFY_SRC_URL: &str = "https://github.com/Comfy-Org/ComfyUI/archive/refs/tags/v0.50.0.tar.gz";

/// Linux 版 ComfyUI 要裝的 PyTorch（PyTorch 官方的 pip 套件庫）：N 卡照雲端那支一樣看驅動支援的 CUDA 版本（13.0 以上用 cu130，不然 cu128），
/// 舊卡（GTX 10 以前）cu126；A 卡 ROCm、Intel XPU、沒有顯示卡用 CPU 版
fn linux_torch_index(variant: &str, legacy: bool) -> String {
    let idx = match variant {
        "nvidia" if legacy => "cu126",
        "nvidia" => {
            let cuda = std::process::Command::new("nvidia-smi")
                .output()
                .ok()
                .and_then(|o| {
                    let s = String::from_utf8_lossy(&o.stdout).to_string();
                    let v = s.split("CUDA Version:").nth(1)?.split_whitespace().next()?.to_string();
                    let (a, b) = v.split_once('.')?;
                    Some(a.parse::<u32>().ok()? * 100 + b.parse::<u32>().ok()?)
                })
                .unwrap_or(0);
            if cuda >= 1300 { "cu130" } else { "cu128" }
        }
        "amd" => "rocm6.4",
        "intel" => "xpu",
        _ => "cpu",
    };
    format!("https://download.pytorch.org/whl/{idx}")
}

/// 解開 .tar.gz／.tar.xz（Linux 版的 llama.cpp、Python、ComfyUI 原始碼、Node.js）：用系統的 tar（每個 Linux 都有，認得符號連結和執行權限）。
/// strip＝拿掉最上面幾層資料夾
fn untar(archive: &Path, dir: &Path, strip: u32) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let out = std::process::Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(dir)
        .arg(format!("--strip-components={strip}"))
        .output()
        .map_err(|e| format!("開不了 tar：{e}"))?;
    if !out.status.success() {
        return Err(format!("{}：{}", archive.display(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

/// 解開一串壓縮檔到同一個資料夾：.zip 用 zip 套件（Windows 的檔），.tar.* 用 untar（Linux 的檔，拿掉最上面一層）
pub(crate) fn unpack_all(files: &[PathBuf], dir: &Path) -> Result<(), String> {
    for f in files {
        let name = f.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if name.ends_with(".zip") {
            unzip_all(std::slice::from_ref(f), dir)?;
        } else {
            untar(f, dir, 1)?;
        }
    }
    Ok(())
}

/// Tela 官方發行檔：Windows 是 zip、Linux 是沒有外層資料夾的 .tar.gz（解開就是 bin/tela），解到 dir
pub(crate) fn unpack_tela(archive: &Path, dir: &Path) -> Result<(), String> {
    let name = archive.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name.ends_with(".zip") {
        unzip_all(&[archive.to_path_buf()], dir)
    } else {
        untar(archive, dir, 0)
    }
}

/// 讀取精靈寫入的版本號。檔案變更、讀不到或版本太舊時重新啟動檢查。
/// Only trust a positive cache written after the executable. Old/b0 caches must
/// not permanently turn a transient startup failure into a reinstall loop.
fn llama_build(bin: &Path) -> u32 {
    let exe = bin.join(crate::paths::exe("llama-server"));
    let cache = bin.join(LLAMA_BUILD_FILE);
    let modified = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
    if let (Some(stamp), Some(binary)) = (modified(&cache), modified(&exe)) {
        if stamp >= binary {
            if let Some(build) = std::fs::read_to_string(&cache)
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .filter(|&b| b >= LLAMA_MIN_BUILD)
            {
                return build;
            }
        }
    }
    probe_llama(bin)
}

fn probe_llama(bin: &Path) -> u32 {
    probe_build(bin).unwrap_or(0)
}

fn probe_build(bin: &Path) -> Result<u32, String> {
    let exe = bin.join(crate::paths::exe("llama-server"));
    if !exe.is_file() {
        return Err("找不到 llama-server，請檢查防毒隔離區，或重新執行安裝與修復。".into());
    }
    let end = Instant::now() + std::time::Duration::from_secs(12);
    let build = probe_retries(|| probe_once(&exe, end), end)?;
    if build >= LLAMA_MIN_BUILD {
        let _ = std::fs::write(bin.join(LLAMA_BUILD_FILE), build.to_string());
    }
    Ok(build)
}
enum ProbeError {
    Busy(String),
    Stop(String),
}
fn probe_retries(mut attempt: impl FnMut() -> Result<u32, ProbeError>, end: Instant) -> Result<u32, String> {
    for wait in [120, 360, 900, 0] {
        let delay = std::time::Duration::from_millis(wait);
        match attempt() {
            Ok(n) => return Ok(n),
            Err(ProbeError::Stop(msg)) => return Err(msg),
            Err(ProbeError::Busy(why)) if wait == 0 || Instant::now() + delay >= end => {
                return Err(format!(
                    "llama-server 無法通過啟動檢查：{why}。請關閉正在使用的助手、檢查防毒隔離區，再按重試。已驗證的安裝包可重用。"
                ))
            }
            Err(ProbeError::Busy(_)) => std::thread::sleep(delay),
        }
    }
    unreachable!()
}
fn probe_once(exe: &Path, deadline: Instant) -> Result<u32, ProbeError> {
    use std::process::Stdio;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(parent) = exe.parent() {
        cmd.current_dir(parent);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| {
        let why = format!("無法執行（{e}）");
        if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33)) {
            ProbeError::Busy(why)
        } else {
            ProbeError::Stop(format!("llama-server {why}，請確認檔案權限及相依元件。"))
        }
    })?;
    // Drain both pipes before waiting. GPU diagnostics can exceed the Windows pipe buffer.
    fn reader(mut stream: impl std::io::Read + Send + 'static) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = Vec::new();
            let _ = stream.by_ref().take(1024 * 1024).read_to_end(&mut buf);
            let _ = std::io::copy(&mut stream, &mut std::io::sink());
            String::from_utf8_lossy(&buf).into_owned()
        })
    }
    let out = reader(child.stdout.take().unwrap());
    let err = reader(child.stderr.take().unwrap());
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let text = format!("{}\n{}", out.join().unwrap_or_default(), err.join().unwrap_or_default());
    let status = status.ok_or_else(|| ProbeError::Stop("llama-server 啟動逾時。請關閉正在使用的助手，再執行安裝與修復。".into()))?;
    if !status.success() {
        return Err(match status.code().map(|n| n as u32) {
            Some(0xc0000135 | 0xc000007b | 0xc0000139) => {
                ProbeError::Stop("llama-server 載入相依 DLL 失敗。請檢查 Visual C++ 執行階段與顯示卡驅動，再執行安裝與修復。".into())
            }
            _ => ProbeError::Busy(format!("程序提早結束（{status}）")),
        });
    }
    match parse_llama_build(&text) {
        0 => Err(ProbeError::Busy("無法辨識版本".into())),
        n => Ok(n),
    }
}

/// 「version: 1.1.1-dev (build 13171, commit 88405c1af)」→ 13171；認不出來＝0
fn parse_llama_build(text: &str) -> u32 {
    text.split("(build ").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()).and_then(|d| d.parse().ok()).unwrap_or(0)
}

/// 要下載的 llama.cpp：N 卡照舊 CUDA 版，其他用 Vulkan 版
fn llama_files(variant: &str) -> &'static [(&'static str, u64)] {
    if !cfg!(windows) {
        return if variant == "nvidia" { LLAMA_LINUX } else { LLAMA_LINUX_VULKAN };
    }
    if variant == "nvidia" {
        LLAMA
    } else {
        LLAMA_VULKAN
    }
}
/// 固定在 2026-10-21 查過大小的 commit（resolve/main 會跟著上游換檔，換了就大小對不上）
const TAGGER: &str = "https://huggingface.co/SmilingWolf/wd-eva02-large-tagger-v3/resolve/b25b82a03f7282e41aa2f257a52c7583b710bd1c/";
const TAGGER_FILES: &[(&str, u64, &str)] = &[
    ("model.onnx", 1_260_435_999, "9e768793060c7939b277ccb382783e8670e8a042d29d77aa736be0c8cc898bfc"),
    ("selected_tags.csv", 308_468, "298633d94d0031d2081c0893f29c82eab7f0df00b08483ba8f29d1e979441217"),
];

fn tagger_ok(dir: &Path) -> bool {
    TAGGER_FILES.iter().all(|(f, n, sha)| integrity::candidate(&dir.join(f), *n, Some(sha)))
}
/// 影音工作台的工具（剪輯台 FableCut 要 Node.js；拆幀、接回影片、FableCut 快速匯出要 ffmpeg）。
/// 大小是 2026-10-19 用 HEAD 查到的；解壓到 <資料>\data\tools\node、tools\ffmpeg（studio::find_node_in／find_ffmpeg_in 會找）
const NODEJS: (&str, u64) = if cfg!(windows) {
    ("https://nodejs.org/dist/v24.21.0/node-v24.21.0-win-x64.zip", 37_618_919)
} else {
    // Linux：同一版，.tar.xz（解到 tools/node，拿掉最上面那層 → tools/node/bin/node）。大小 2026-11-07 用 HEAD 查的
    ("https://nodejs.org/dist/v24.21.0/node-v24.21.0-linux-x64.tar.xz", 31_890_184)
};
pub(crate) const FFMPEG: (&str, u64) = (
    "https://github.com/GyanD/codexffmpeg/releases/download/9.0.2/ffmpeg-9.0.2-essentials_build.zip",
    114_768_076,
);
const UA: &str = "Mozilla/5.0 (anima-app setup)";
const NODE: &str = "anima_prompt_enhancer";
const MOSS_NODES: &str = "anima_moss_nodes";
/// 社群節點 SnapRef-Moss（Apache-2.0，0ppxnhximxr/SnapRef-Moss-PRE1 的 comfyui/ComfyUI-SnapRef-Moss）：MOSS 多圖參考用
const SNAPREF_MOSS_NODES: &str = "ComfyUI-SnapRef-Moss";
const BUNDLED_NODES: &[(&str,&str,&str)] = &[
    ("node","AI 改寫節點",NODE),
    ("moss_nodes","MOSS 4B 文字編碼節點",MOSS_NODES),
    ("h3_nodes","H3 參考圖節點",H3_NODES),
    ("comic_nodes","漫畫角色修整節點",COMIC_NODES),
    ("snap_nodes","Anima 角色與畫風參考", "snapref"),
    ("snap_moss_nodes","MOSS 多圖參考",SNAPREF_MOSS_NODES),
    ("tela_nodes","Tela 影片節點",TELA_NODES),
    ("tela_paintdeck","Tela 繪匣轉接節點",TELA_PAINTDECK),
];
/// Tela 官方 ComfyUI 節點（原封不動，BSL 1.1，見 resources\extras\tela-comfyui.txt）
pub const TELA_NODES: &str = "tela-comfyui";
/// 繪匣的 Tela 轉接節點（本機服務、選格、動作 LoRA）：resources\extras\paintdeck_tela
pub const TELA_PAINTDECK: &str = "paintdeck_tela";
/// 合併進 paintdeck_tela 的舊節點（Codex 4070 版，代號一樣，留著會重複登記）：新的放好後舊的搬到 待刪除
pub const RETIRED_NODES: &[&str] = &["paintdeck_tela4070", "paintdeck_keyframes"];
/// 新的 paintdeck_tela 已經在 custom_nodes 才搬舊的（搬到 backup\custom_nodes\<名字>，不刪）；回傳搬了哪些
pub(crate) fn retire_nodes(custom_nodes: &Path, backup: &Path) -> Vec<String> {
    if !custom_nodes.join(TELA_PAINTDECK).join("__init__.py").is_file() {
        return vec![];
    }
    let mut out = vec![];
    for name in RETIRED_NODES {
        let old = custom_nodes.join(name);
        if !old.is_dir() {
            continue;
        }
        let dst = backup.join("custom_nodes").join(name);
        let moved = dst.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::rename(&old, &dst));
        match moved {
            Ok(()) => out.push(name.to_string()),
            Err(e) => eprintln!("[更新元件] 舊節點 {name} 搬不走（{e}），跟新的 paintdeck_tela 代號重複，請自己移開"),
        }
    }
    out
}
/// 繪匣附帶的 H3 小節點（參考圖送進 DiT，長片接續段用）：resources\extras\anima_h3_nodes
pub const H3_NODES: &str = "anima_h3_nodes";
/// 繪匣附帶的漫畫小節點（照資產修角色：裁頭、貼回）：resources\extras\anima_comic_nodes
pub const COMIC_NODES: &str = "anima_comic_nodes";

mod reuse;
mod health;
#[path = "setup_sources.rs"]
pub(crate) mod setup_sources;

// ---------------------------------------------------------------- 功能包（安裝精靈第三頁打勾自選）
/// （代號, 名字, 說明, 要先有哪一包）。模型檔照路徑歸包（pack_of）；基本版＝BASIC_PACKS，完整版＝全部
pub const PACKS: &[(&str, &str, &str, &str)] = &[
    ("anima", "Anima 動漫", "動漫生圖、圖生圖、局部重繪、構圖控制、放大，含 SnapRef v3 FP8 雙角色與畫風參考", ""),
    ("qwen", "Qwen 2.1 編輯", "改圖、多圖參考、一鍵脫衣、四視圖，也能畫寫實照片（官方 Qwen Image 2.1 Turbo）", ""),
    ("qwen_pose", "Qwen 2.1 姿勢參考", "照人偶的姿勢畫（Fun ControlNet）", "qwen"),
    ("moss", "MOSS 改圖與排版 · SFT", "含 9B 編碼器、改圖、加速與構圖工具。需要指定多個人物或畫風請選「多人參考」。", ""),
    // 2026-11-06 使用者：「把模型默認支援 krea2」。ComfyUI 0.43 內建；VAE 跟 Anima 共用 qwen_image_vae
    ("krea2", "Krea 2 文生圖", "Krea 2 Turbo：寫實照片、插畫、各種畫風，8 步出圖，提示詞用完整句子（主模型 13.5GB＋文字編碼器 4.9GB，約 18.4GB；8GB 顯卡能跑）", ""),
    ("face", "修臉／修手", "生成後自動找出臉和手再重畫（SAM3.1）", ""),
    ("bg", "一鍵去背", "BiRefNet 去背模型", ""),
    // 2026-12-12 使用者：Qwen3.5 9B「長期有不少負反饋」拿掉，預設改 Qwen4 35B（使用者 12-07 實測過的 SC117 去審查版 UD-IQ4_XS）。
    // 別的 Qwen4 35B GGUF 放進 LLM 資料夾一樣認得（pe.rs 的 pick_big）
    ("joy", "JoyCaption Beta One 圖片反推", "本機產生英文描述、提示詞或標籤。Q4_K_M 與看圖檔約 5.8 GB，共用 llama.cpp", ""),
    ("pe", "AI 改寫、生圖助手", "通用語言模型 Qwen4-35B-A3B 去審查版（兩個分檔＋看圖檔，約 32.9GB；第二個分檔是查詢表，平常留在硬碟上隨用隨讀）＋挑段用的 Qwen3-Embedding-0.6B＋llama.cpp：AI 改寫提示詞、生圖助手、漫畫台、導演台。要 32GB 記憶體以上，8GB 顯卡也能跑（專家層放 CPU）；記憶體不夠可以不勾，改在 API 頁接外部模型或用雲端。其他人做的 Qwen4 35B GGUF 放進 LLM 資料夾也認得", ""),
    // 2026-10-29 使用者：「把35b做成選配」。原本只能手動下載；17GB、要 32GB 記憶體，所以「完整版」也不勾
    ("pe_35b", "Qwen3.6 35B 大腦（選配）", "上一代的通用語言模型 Qwen3.6-35B-A3B Heretic（含看圖檔，約 17.9GB）：檔案比 Qwen4 小一半。有 Qwen4 時用不到（35B 先挑 Qwen4）。要 32GB 記憶體以上；8GB 顯卡也能跑（一部分放 CPU）", ""),
    ("studio", "影音工作台、剪輯台工具", "Node.js、ffmpeg（約 150MB）。影片模型在下面的「H3 影片」包", ""),
    // 2026-10-30 LTX-2.3 退場：原本的「影片」包（10Eros v1.5、gemma、LTX 放大，約 43GB）拿掉，內建影片改用下面的 H3
    // 2026-10-30 使用者選「安裝精靈加 w4a8 包」：3070 8GB 實測 512×768 5 秒約 200 秒（第一百八十五筆）
    ("h3", "H3 影片（本機，選配）", "MiniMax H3＋10Eros-Max w4a8：在自己電腦做有聲影片（H3 影片台；生成頁「動起來」、導演台也用它）。主模型 14GB＋文字編碼器 15.7GB＋VAE 3.4GB，約 33GB；要 32GB 記憶體以上，8GB 顯卡能跑。8～12GB 顯卡建議另外裝 ComfyUI-KJNodes（低顯存切塊）", ""),
    // 2026-12-17 使用者：「安裝精靈加入 Tela 高速影片引擎。一鍵下載引擎、INT4 模型、文字編碼器及 VAE」。
    // 執行檔從官方 GitHub 下載（tela.rs）；模型放 models/tela/（ComfyUI 不會掃到），VAE 跟 H3 包共用（in_pack）
    ("tela", "Tela 高速影片引擎（選配）", "導演台「Tela · 本機 INT4」用：官方 Tela 引擎約 0.6GB＋10Eros v1 INT4 主模型 11.8GB＋INT4 文字編碼器 14.7GB＋VAE 3.4GB（裝過 H3 影片就共用），約 30GB；要 32GB 記憶體以上，8GB 顯卡能跑。下載即表示同意 MiniMax H3 社群授權與使用限制；Tela 是 BUSL-1.1，個人或年營收 100 萬美元以下免費", "studio"),
    // 2026-10-31 使用者：「把那幾個 LoRa 就我們剛剛下載的那個組合包…加進去新的安裝包裡面 讓人們可以用」
    ("moss_v4", "多人與畫風參考 · MOSS v4", "MOSS Base INT8 ＋ SnapRef v4 FP8，最多 4 人、8 張參考卡。共用 9B 編碼器與 VAE。", ""),
    ("tagger", "圖片轉標籤 · WD", "離線辨識圖片的英文標籤。與一般繪圖、多人參考無關。", ""),
    ("moss_cut", "MOSS 自動去背景", "isnetis 176 MB；受管 Python 補 onnxruntime，外部環境請自行安裝。透明圖不依賴自動去背。", ""),
    ("h3_hq", "H3 二次取樣放大權重", "與 SelfLift 共用約 691 MB；節點請在環境健檢的影片選配補裝。", ""),
    ("moss_4b", "MOSS 省記憶體文字編碼器（選配）", "Qwen3.5-4B＋投影轉接器（約 4.8GB）：生成頁「MOSS 文字編碼器」切 4B，比 9B 省記憶體，畫面會有點不一樣", ""),
    ("moss_loras", "MOSS LoRA 合集（選配）", "gordonz 整理的 MOSS-Image LoRA 合集（約 14GB）：畫風、照片風、臉模、滑桿、加速、去色帶、動漫轉寫實。每顆在 LoRA 選單都有中文備註", "moss"),
    ("anima_loras", "Anima 常用 LoRA", "畫風、細節、光影、身材滑桿…（部分檔案需 Civitai 登入或授權，沒有魔搭備援；可稍後再裝）", "anima"),
    ("qwen_turbo_lora", "Qwen 2.1 加速 LoRA", "單獨安裝 Turbo LoRA，不需要 Civitai。", "qwen"),
    ("qwen_loras", "Qwen 2.1 常用 LoRA", "寫實風、加速、滑桿…（部分檔案需 Civitai 登入或授權，沒有魔搭備援；可稍後再裝）", "qwen"),
    // 2026-11-22 MiniMax H3 Image：文字編碼器跟 H3 影片共用同一個檔（in_pack 也算進這包），裝過 H3 就只要再下約 13.7GB
    ("mmimage", "MiniMax H3 Image 圖片（選配）", "MiniMax H3 Image w4a8：文生圖、最多 16 張參考圖改圖，4～20 百萬畫素。主模型 12.5GB＋VAE 1.2GB＋文字編碼器 15.7GB（跟 H3 影片共用），約 29GB；要 32GB 記憶體以上，8GB 顯卡能跑", ""),
    ("mmimage_hq", "MiniMax H3 Image 高精度（選配）", "大顯卡用的 int8／bf16 主模型、int8 文字編碼器、官方 27B 提示詞擴寫器（約 106GB）。8GB 顯卡不用裝：生成頁選到哪個缺的檔會再問要不要單獨下載", "mmimage"),
];
/// 「完整版」也不會自動勾的選配包（要自己勾）
pub const OPTIONAL_PACKS: &[&str] = &["tagger", "anima_loras", "qwen_loras", "qwen_turbo_lora", "moss_cut", "h3_hq", "pe_35b", "h3", "tela", "moss_4b", "moss_loras", "mmimage", "mmimage_hq", "joy"];
/// 基本版：三種畫風的生圖功能都能用（models_basic.json 要跟這個一致，測試會檢查）
pub const BASIC_PACKS: &[&str] = &["anima", "qwen", "qwen_pose", "moss", "moss_v4", "face", "bg"];

/// 模型檔（清單裡的相對路徑）屬於哪一包
pub fn pack_of(rel: &str) -> &'static str {
    let r = rel.to_lowercase();
    let (kind, name) = r.split_once('/').unwrap_or(("", r.as_str()));
    match kind {
        "tela" => "tela", // Tela 專用格式（ComfyUI 讀不了）：models/tela/<種類>/
        "llm" if name.contains("joycaption") => "joy",
        "llm" if name.contains("35b") && !name.contains("qwen4") => "pe_35b",
        "llm" => "pe",
        "loras" if name == "snapref_v3_fp8.safetensors" => "anima",
        "loras" if name == "qwen21/qwen_image_2.1_turbo_lora_avg_rank_178_bf16.safetensors" => "qwen_turbo_lora",
        "loras" if name.starts_with("qwen21/") => "qwen_loras",
        "loras" if name.starts_with("anima-turbo-lora") => "anima", // Anima 的官方加速 LoRA：Turbo 選單要用
        "loras" if name.starts_with("moss/moss_speed_dmd") => "moss", // MOSS 快速（gen.js MOSS_FAST）要的加速 LoRA
        "loras" if name.starts_with("moss/moss_edit_chinoll") => "moss", // MOSS 照指令改圖預設的編輯 LoRA
        "snapref_moss" if name.contains("snapref_moss_v4") => "moss_v4",
        "diffusion_models" if name.starts_with("moss_image_base_") => "moss_v4",
        "onnx" if name == "isnetis.onnx" => "moss_cut",
        "latent_upscale_models" if name == crate::h3::UPSCALER => "h3_hq",
        "loras" if name.starts_with("moss/moss-color-depth-control") => "moss", // MOSS 構圖控制（graphs.rs MOSS_CONTROL_LORA）
        "loras" if name.starts_with("moss/excellent-loras/") => "moss_loras",
        "moss_encoder_adapters" => "moss_4b",
        "text_encoders" if name.starts_with("qwen3.5-4b") => "moss_4b",
        "loras" => "anima_loras",
        "checkpoints" if name == crate::graphs::SDPOSE_CKPT => "anima",
        "checkpoints" if name.starts_with("sam3") => "face",
        // MiniMax H3 Image 要排在 H3 影片前面（vae 都叫 minimax_h3…）；w4a8 和 VAE 是基本的，其他精度和 27B 擴寫器是高精度選配
        "diffusion_models" if name.starts_with("minimax_h3_image_pruned_w4a8") => "mmimage",
        "diffusion_models" if name.starts_with("minimax_h3_image") => "mmimage_hq",
        "vae" if name.starts_with("minimax_h3_image") => "mmimage",
        "text_encoders" if name.starts_with("qwen3.8_27b_minimax_h3_image") => "mmimage_hq",
        "text_encoders" if name.starts_with("qwen3vl_32b_minimax_h3_int8") => "mmimage_hq",
        // H3 要排在 qwen3vl（Qwen 2.1）前面：它的文字編碼器也叫 qwen3vl_32b_minimax_h3…
        "diffusion_models" if name.starts_with("10eros_max_h3") => "h3",
        "text_encoders" if name.starts_with("qwen3vl_32b_minimax_h3") => "h3",
        "vae" if name.starts_with("minimax_h3") => "h3",
        "background_removal" => "bg",
        "geometry_estimation" | "upscale_models" => "anima",
        "model_patches" if name.starts_with("qwen_image") => "qwen_pose",
        "model_patches" if name.starts_with("minimax_h3") => "h3",
        "model_patches" => "anima",
        "diffusion_models" if name.starts_with("qwen_image") => "qwen",
        "diffusion_models" if name.starts_with("moss") => "moss",
        "diffusion_models" if name.starts_with("krea2") => "krea2",
        "text_encoders" if name.starts_with("qwen3vl_4b") => "krea2", // 要排在 qwen3vl（Qwen 2.1 的 8B）前面
        "diffusion_models" if name.starts_with("anima") => "anima",
        "text_encoders" if name.starts_with("qwen3vl") => "qwen",
        "text_encoders" if name.starts_with("qwen3.5") => "moss",
        "text_encoders" if name.starts_with("qwen_3_06b") => "anima",
        "vae" if name.starts_with("qwen_image_2.1") => "qwen",
        "vae" if name.starts_with("flux2") => "moss",
        "vae" if name.starts_with("qwen_image_vae") => "anima",
        _ => "other", // 以後清單加了新種類的檔：只有完整版會裝
    }
}

// 精簡方案只引用現有清單，下載仍走 missing_in 的檔案去重、校驗和續傳。
const STARTERS: &[(&str, &str, &str, &str)] = &[
    ("lite_anima", "動漫插畫", "Anima Turbo · 角色、插畫與同人創作", ""),
    ("lite_krea", "寫實攝影", "Krea 2 Turbo · 人像、商品與風景", ""),
    ("lite_qwen", "改圖與多圖參考", "Qwen Image 2.1 Turbo · 依照指令編輯圖片", ""),
    ("lite_moss4", "MOSS 改圖與排版 · SFT 4B", "依指令修改圖片、排入中英文，含加速與構圖工具", ""),
    ("lite_moss9", "MOSS 改圖與排版 · SFT 9B", "依指令修改圖片、排入中英文，含加速與構圖工具", ""),
    ("lite_h3", "有聲短片", "H3 影片 · 含聲音，不含姿勢控制", ""),
    ("lite_h3image", "高解析度改圖", "H3 Image · 多圖合成與大尺寸圖片", ""),
];

fn starter_file(rel: &str, pack: &str) -> bool {
    let owner = pack_of(rel);
    let vae = rel == "vae/qwen_image_vae.safetensors";
    match pack {
        "lite_anima" => vae || rel.starts_with("model_patches/anima-lllite-")
            || matches!(rel, "diffusion_models/anima-turbo-v1.1.safetensors" | "text_encoders/qwen_3_06b_base.safetensors"
                | "loras/anima-turbo-lora-v0.2.safetensors" | "loras/snapref_v3_fp8.safetensors"),
        "krea2" => vae || owner == "krea2",
        "lite_qwen" => matches!(owner,"qwen"|"qwen_pose"),
        "lite_moss4" => owner == "moss_4b" || (owner == "moss" && !rel.starts_with("text_encoders/")),
        "lite_h3" => owner == "h3" && !rel.starts_with("model_patches/"),
        _ => false,
    }
}

/// 這個檔算不算這一包：pack_of 之外，跟別包共用的檔也算（MiniMax H3 Image 用的 nvfp4 文字編碼器歸 H3 影片包）
pub fn in_pack(rel: &str, pack: &str) -> bool {
    if let Some(route) = capability::recipe(pack) { return route.files.iter().any(|p|p==rel); }
    // 相同檔案集合只維護一份；保留輕鬆模式 ID 的啟動設定與續傳語意。
    let pack = match pack {
        "lite_h3image" => "mmimage",
        "lite_moss9" => "moss",
        "lite_krea" => "krea2",
        _ => pack,
    };
    // 由照片抽骨架才需 SAM3，同一份檔案由 missing_in 去重。
    if pack == "anima" && rel.strip_prefix("checkpoints/")==Some(crate::graphs::SAM3_CKPT) {return true;}
    if matches!(pack,"moss"|"lite_moss4") && rel.strip_prefix("geometry_estimation/")==Some(crate::graphs::DEPTH_MODEL) { return true; }
    if pack=="moss_v4" && matches!(rel,"text_encoders/qwen3.5_9b_w4a8_gptq.safetensors"|"vae/flux2-vae.safetensors") { return true; }
    starter_file(rel, pack) || pack_of(rel) == pack || (pack == "mmimage" && rel.to_lowercase().ends_with(&format!("/{}", crate::h3::TE.to_lowercase())))
        || (pack == "tela" && crate::tela::VAES.iter().any(|v| rel.eq_ignore_ascii_case(&format!("vae/{v}"))))
}

/// 2026-10-30 LTX-2.3 退場：以前「影片」包下載的檔（分類, 檔名）。只認這幾個名字，使用者自己放的其他 LTX 檔不碰
pub const LTX_LEFTOVERS: &[(&str, &str)] = &[
    ("checkpoints", "10Eros_v1.5_DMD_INT8_checkpoint.safetensors"),
    ("text_encoders", "gemma-3-12b-it-ablit-norms-biproj-fp8mixed.safetensors"),
    ("latent_upscale_models", "ltx-2.3-spatial-upscaler-x2-1.1.safetensors"),
];

/// 2026-12-12 Qwen3.5 9B 退場（使用者：「長期有不少負反饋」，建議使用者直接刪）：繪匣以前下載的 9B 和它的看圖檔。只認這幾個名字
pub const NINE_B_LEFTOVERS: &[(&str, &str)] = &[
    ("LLM", "Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-IQ3_M.gguf"),
    ("LLM", "Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf"),
    ("LLM", "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf"),
    ("LLM", "Qwen3.5-9B.mmproj-bf16.gguf"),
];

/// 找得到的舊 LTX 檔（路徑, 大小）：ComfyUI 的 models\<分類>＋同分類的外部模型資料夾（checkpoints 也看主模型資料夾）；
/// junction 指到同一個檔只算一次
fn ltx_leftovers(models: &Path, extra: &[crate::model_dirs::Dir]) -> Vec<(PathBuf, u64)> {
    leftovers(LTX_LEFTOVERS, models, extra)
}

/// 清單裡的舊檔實際在哪（ltx_leftovers、9B 共用）
fn leftovers(list: &[(&str, &str)], models: &Path, extra: &[crate::model_dirs::Dir]) -> Vec<(PathBuf, u64)> {
    let mut out: Vec<(PathBuf, u64)> = vec![];
    let mut seen: Vec<PathBuf> = vec![];
    for (kind, name) in list {
        let dirs = std::iter::once(models.join(kind))
            .chain(extra.iter().filter(|d| d.kind == *kind || (*kind == "checkpoints" && d.kind == "diffusion_models")).map(|d| d.path.clone()));
        for d in dirs {
            let f = d.join(name);
            let Ok(meta) = std::fs::metadata(&f) else { continue };
            let real = std::fs::canonicalize(&f).unwrap_or_else(|_| f.clone());
            if meta.is_file() && !seen.contains(&real) {
                seen.push(real);
                out.push((f, meta.len()));
            }
        }
    }
    out
}

/// 確認畫面與執行時都從已知舊檔清單建立同一份摘要；沿用連結的模型庫也核對實際位置。
fn leftovers_view(which: &str, files: &[(PathBuf, u64)]) -> Value {
    use sha2::{Digest, Sha256};
    let snapshot = (|| -> Option<String> {
        if files.is_empty() {
            return None;
        }
        let mut h = Sha256::new();
        h.update(which);
        for (f, size) in files {
            let meta = std::fs::symlink_metadata(f).ok()?;
            if !meta.is_file() || meta.len() != *size {
                return None;
            }
            for path in [f, &std::fs::canonicalize(f).ok()?] {
                let raw = path.as_os_str().as_encoded_bytes();
                h.update((raw.len() as u64).to_le_bytes());
                h.update(raw);
            }
            h.update(size.to_le_bytes());
            h.update(meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos().to_le_bytes());
        }
        Some(format!("{:x}", h.finalize()))
    })();
    json!({
        "files": files.iter().map(|f| f.0.to_string_lossy().to_string()).collect::<Vec<_>>(),
        "bytes": files.iter().map(|f| f.1).sum::<u64>(),
        "snapshot": snapshot,
    })
}

fn confirmed_cleanup(body: &Value, models: &Path, extra: &[crate::model_dirs::Dir]) -> Result<(u64, Vec<String>), String> {
    let which = body["which"].as_str().unwrap_or_default();
    let files = match which {
        "9b" => leftovers(NINE_B_LEFTOVERS, models, extra),
        "ltx" => ltx_leftovers(models, extra),
        _ => return Err("請先選擇要清理的舊版檔案。".into()),
    };
    let current = leftovers_view(which, &files);
    if body["confirmed"] != true || !current["snapshot"].is_string() || current["snapshot"] != body["snapshot"] {
        return Err("檔案清單已變更或尚未確認，未刪除任何檔案。請重新檢查。".into());
    }
    Ok(remove_ltx(&files))
}

/// 使用者已確認的舊 LTX 或 9B 檔案 → (空出幾 bytes, 刪不掉的說明)
fn remove_ltx(files: &[(PathBuf, u64)]) -> (u64, Vec<String>) {
    let (mut freed, mut fails) = (0, vec![]);
    for (f, size) in files {
        match std::fs::remove_file(f) {
            Ok(()) => freed += size,
            Err(e) => fails.push(format!("{}：{e}", f.display())),
        }
    }
    (freed, fails)
}

/// 要裝哪幾包：{packs: [...]}，或舊的 {models: basic|full|none}。會自動補上「要先有」的那一包
pub fn packs_from(body: &Value) -> Result<Vec<String>, String> {
    let mut v: Vec<String> = match (&body["packs"], body["models"].as_str()) {
        (Value::Array(a), _) => {
            let mut out = vec![];
            for x in a {
                let id = x.as_str().unwrap_or("");
                // 2026-10-30 拿掉的官方 PE 包、LTX 影片包：舊網頁、舊 MCP 還可能送來，安靜略過
                if id == "pe_official" || id == "video" {
                    continue;
                }
                if capability::recipe(id).is_none() && !PACKS.iter().chain(STARTERS).any(|p| p.0 == id) {
                    return Err(format!("不認得的功能包：{id}"));
                }
                out.push(id.to_string());
            }
            out
        }
        (_, Some("basic")) => BASIC_PACKS.iter().map(|s| s.to_string()).collect(),
        (_, Some("full")) => PACKS.iter().map(|p| p.0).filter(|p| !OPTIONAL_PACKS.contains(p)).map(str::to_string).chain(["other".to_string()]).collect(),
        (_, Some("none")) | (_, None) => vec![],
        (_, Some(m)) => return Err(format!("models 只能是 basic、full、none（收到 {m}）")),
    };
    // 要先有的那一包
    for _ in 0..2 {
        let need: Vec<String> = PACKS
            .iter()
            .filter(|p| v.iter().any(|x| x == p.0) && !p.3.is_empty() && !v.iter().any(|x| x == p.3))
            .map(|p| p.3.to_string())
            .collect();
        v.extend(need);
    }
    let mut seen: Vec<String> = vec![];
    v.retain(|x| !seen.contains(x) && { seen.push(x.clone()); true });
    capability::validate(&v)?;
    Ok(v)
}

/// 完整版清單裡、屬於這幾包、還沒有的模型
pub(crate) fn dependency_elsewhere(models:&Path,data:&Path,rel:&str,size:u64)->bool {
    let Some((kind,sub))=rel.split_once('/') else{return false};
    let mut dirs=crate::model_dirs::load(data);
    if let Some(root)=models.parent(){
        dirs.extend(crate::model_dirs::comfy_extra(root).into_iter().map(|d|crate::model_dirs::Dir{kind:d.kind,path:d.path,source:"comfy_yaml".into(),added:String::new()}));
    }
    detect::aliases(models).get(rel).is_some_and(|p|integrity::candidate(p, size, None)) ||
        crate::model_dirs::find(&dirs,kind,sub,Some(size)).is_some()
}
pub(crate) fn startup_files(res:&Path,pack:&str)->Vec<String>{
    manifest(res,"full").into_iter().filter(|m|in_pack(&m.rel,pack)).map(|m|m.rel).collect()
}
fn missing_in(res: &Path, models: &Path, packs: &[String], extra: &[crate::model_dirs::Dir]) -> Vec<ModelFile> {
    missing_models(res, models, "full", extra)
        .into_iter()
        .filter(|m| packs.iter().any(|p| in_pack(&m.rel, p)))
        .collect()
}

pub(crate) fn feature_missing(res: &Path, models: &Path, data: &Path, id: &str) -> Option<Value> {
    if capability::recipe(id).is_none() && !PACKS.iter().chain(STARTERS).any(|p| p.0 == id) { return None; }
    let miss = missing_in(res, models, &[id.to_owned()], &crate::model_dirs::load(data));
    Some(json!({"files":miss.iter().map(|m| json!({"rel":m.rel,"size":m.size})).collect::<Vec<_>>() }))
}

/// 精靈第三頁：每一包的大小、還缺多少、工具裝了沒（variant＝gpu::GpuPlan 的 variant：N 卡以外的 llama.cpp 是小很多的 Vulkan 版）
fn pack_view(res: &Path, p: &Plan, extra: &[crate::model_dirs::Dir], variant: &str) -> Vec<Value> {
    let all = manifest(res, "full");
    let miss = missing_models(res, &p.models(), "full", extra);
    let llama_ok = p.llama_ok(variant);
    let alternative = choices::tela_default(p);
    PACKS
        .iter().chain(STARTERS)
        .map(|(id, label, desc, req)| {
            let mine: Vec<&ModelFile> = all.iter().filter(|m| in_pack(&m.rel, id)).collect();
            let gone: Vec<ModelFile> = miss.iter().filter(|m| in_pack(&m.rel, id)).cloned().collect();
            let tools = choices::tools(p,variant,llama_ok,id);
            let tool_total = |only_missing:bool| tools.iter().filter(|t|!only_missing||t["ready"]!=true)
                .filter_map(|t|t["bytes"].as_u64()).sum::<u64>();
            let mut s = model_summary(&gone);
            s["parts"] = json!(gone.iter().filter(|m| m.url.is_some()).map(|m| (&m.rel, m.size)).collect::<Vec<_>>());
            s["tool_bytes"] = json!(tool_total(true));
            s["bytes"] = json!(s["bytes"].as_u64().unwrap_or(0) + tool_total(true));
            let nodes:Vec<_> = BUNDLED_NODES.iter().filter(|(key,_,_)|choices::required(key,id))
                .filter(|(_,_,folder)|!p.comfyui().join("custom_nodes").join(folder).join("__init__.py").is_file())
                .map(|(_,name,_)|name).collect();
            let mut row = json!({"id": id, "label": label, "desc": desc, "requires": req, "files": mine.len(),
                   "assets":mine.iter().map(|m|(&m.rel,m.size)).collect::<Vec<_>>(),"nodes":nodes,
                   "total": mine.iter().map(|m| m.size).sum::<u64>() + tool_total(false),
                   "tool":tool_total(true)==0,"tools":tools,"optional": OPTIONAL_PACKS.contains(id), "missing": s});
            if *id == "tela" {
                if let Some(file)=gone.iter().find(|m| choices::standard_tela(&m.rel)) {
                    row["alternative"]=json!(alternative.as_ref().map(|name|json!({"name":name,"rel":file.rel,"bytes":file.size})));
                }
            }
            if *id == "mmimage" { row["recipes"] = json!(capability::choices(&all, &miss)); }
            row
        })
        .collect()
}

fn model_summary(miss: &[ModelFile]) -> Value {
    let nosrc: Vec<&str> = miss
        .iter()
        .filter(|m| m.url.is_none())
        .map(|m| m.rel.as_str())
        .collect();
    let civ = miss
        .iter()
        .filter(|m| m.url.as_deref().is_some_and(|u| u.contains("civitai.com")))
        .count();
    json!({"missing": miss.len(), "bytes": miss.iter().filter(|m| m.url.is_some()).map(|m| m.size).sum::<u64>(), "civitai": civ, "no_source": nosrc})
}

pub(crate) fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(files_under(&p))
            } else {
                out.push(p)
            }
        }
    }
    out
}

/// g＝這台電腦的 ComfyUI 該怎麼裝（gpu::plan_for：第二頁的選擇＋偵測到的顯示卡）
fn check(res: &Path, p: &Plan, g: &gpu::GpuPlan) -> Value {
    let data_info = reuse::data_info(&p.data_root);
    let data_ok = data_info["valid"] == true;
    let extra = crate::model_dirs::load(&p.data_root.join("data"));
    let ltx_left = ltx_leftovers(&p.models(), &extra);
    let nine_left = leftovers(NINE_B_LEFTOVERS, &p.models(), &extra);
    let layout = comfy::effective_layout(&p.comfy_dir, &p.opt);
    let comfy = layout.is_some();
    let wf_src = res.join("extras").join("workflows");
    let wf_dst = p.comfyui().join("user").join("default").join("workflows");
    let wf_missing = files_under(&wf_src)
        .iter()
        .filter(|f| !wf_dst.join(f.file_name().unwrap_or_default()).exists())
        .count();
    // 程式附帶的 LoRA（私人版有 jgdxstyle；公開版沒附，精靈就不顯示這一列）
    let lora_src = res.join("extras").join("loras");
    let lora_bundled = files_under(&lora_src).len();
    let lora_missing = files_under(&lora_src)
        .iter()
        .filter(|f| {
            f.strip_prefix(&lora_src)
                .map(|r| !p.models().join("loras").join(r).exists())
                .unwrap_or(false)
        })
        .count();
    let free = maint::disk_usage(
        p.data_root
            .ancestors()
            .find(|a| a.exists())
            .unwrap_or(&p.data_root),
    )
    .map(|d| d.0);
    let free_comfy = maint::disk_usage(
        p.comfy_dir
            .ancestors()
            .find(|a| a.exists())
            .unwrap_or(&p.comfy_dir),
    )
    .map(|d| d.0);
    let variant = g.variant;
    let code = layout.as_ref().and_then(|l| l.main.parent());
    let version = code.and_then(comfy::version_in);
    let moss = code.map(|dir| comfy::moss_support_in(dir, layout.as_ref().is_some_and(|l| l.desktop)));
    let can_upgrade = !p.opt.external && p.opt.python.is_empty() && comfy_upgradable(&p.comfy_dir);
    let has_python = layout.as_ref().is_some_and(|l| !l.python.as_os_str().is_empty());
    // PyTorch 的版本（cu130、cu126、rocm7.2.1…）。N 卡舊卡（GTX 10 系列以前）配到 CUDA 13 的 PyTorch：這份 ComfyUI 不支援這張卡
    let torch_build = layout.as_ref().and_then(|l| gpu::torch_build(&l.python));
    let legacy_conflict = variant == "nvidia" && g.legacy && !g.own && torch_build.as_deref().is_some_and(|b| b.starts_with("cu13"));
    // 官方 AMD 免安裝版、這張 A 卡要的架構還沒裝：要換成 ROCm 10 PyTorch（裝完 ComfyUI 之後做；還沒裝 ComfyUI、會下載 AMD 版的也算）
    let rocm10_need = match &layout {
        Some(l) => gpu::rocm10_needed(l, g),
        None => !comfy && variant == "amd" && !g.own && !g.rocm10.is_empty(),
    };
    json!({
        "data": {"path": p.data_root.to_string_lossy(), "ok": data_ok, "valid": data_info["valid"], "problem": data_info["problem"], "images": data_info["images"],
                 "has_key": p.data_root.join("data").is_dir() && !settings::civitai_key(&settings::load(&p.data_root.join("data").join("settings.json"))).is_empty(),
                 "free": free},
        "comfy": {"path": p.comfy_dir.to_string_lossy(), "ok": comfy, "version": version,
                  "old": comfy_too_old(version.as_deref()), "min_version": COMFY_MIN_VERSION,
                  "has_python": has_python, "external": p.opt.external, "legacy_conflict": legacy_conflict,
                  "desktop":layout.as_ref().is_some_and(|l|l.desktop), "portable": layout.as_ref().map(|l| l.portable), "problem": comfy_problem_with(&p.comfy_dir, &p.opt),
                  "torch": layout.as_ref().and_then(|l| gpu::torch_kind(&l.python)),
                  "backend": layout.as_ref().and_then(gpu::comfy_backend),
                  "zluda_exe": layout.as_ref().and_then(gpu::zluda_exe).is_some(),
                  "rocm10_have": layout.as_ref().map(|l| gpu::rocm10_devices(&l.python)).unwrap_or_default(),
                  "inner": (!comfy).then(|| inner_install(&p.comfy_dir)).flatten().map(|d| d.to_string_lossy().to_string()),
                  // 這份 ComfyUI 跑不了 MOSS 的原因（能跑、安裝時會補好、或會下載推薦版＝null）：精靈的 MOSS 卡照這個警告
                  "moss_problem": moss.as_ref().and_then(MossSupport::problem),
                  "moss_patch": moss == Some(MossSupport::Patchable),
                  // 官方免安裝版比 COMFY_VERSION 舊：明選維護環境才升級（精靈 ComfyUI 卡顯示）
                  "upgrade_to": can_upgrade.then_some(COMFY_VERSION),
                  "exists": p.comfy_dir.exists(), "free": free_comfy,
                  "download_size": if cfg!(windows) { comfy_package(variant, g.legacy).1 } else { LINUX_PYTHON.1 + 3_500_000_000 }},
        "variant": variant,
        "tela_root": crate::tela::root(&p.data_root.join("data")),
        "tela_free": crate::tela::root(&p.data_root.join("data")).ancestors().find(|a|a.exists()).and_then(maint::disk_usage).map(|d|d.0),
        "gpu": g.view(),
        "rocm10": {"need": rocm10_need, "devices": g.rocm10, "bytes": if g.rocm10.is_empty() { 0 } else { gpu::rocm10_bytes(&g.rocm10) }},
        "node": p.node().join("__init__.py").is_file(),
        "llama": p.llama_ok(variant),
        "tagger": tagger_ok(&p.tagger()),
        "studio_tools": studio_tools(p).iter().all(|t| t.4),
        "vcredist": vcredist_ok(),
        "workflows_missing": wf_missing,
        "components": managed::preview(p, res),
        "loras_bundled": lora_bundled,
        "loras_missing": lora_missing,
        "models": {"basic": model_summary(&missing_models(res, &p.models(), "basic", &extra)),
                   "full": model_summary(&missing_models(res, &p.models(), "full", &extra))},
        "model_dirs": extra.len(),
        // 以前影片包留下的 LTX-2.3 檔：精靈提醒、使用者按了才刪（/api/setup/ltx_remove）
        "ltx_leftovers": leftovers_view("ltx", &ltx_left),
        "nine_b_leftovers": leftovers_view("9b", &nine_left),
        "packs": pack_view(res, p, &extra, variant),
        "basic_packs": BASIC_PACKS,
    })
}

/// 把 src 底下的 .py 補丁蓋進 root。內容一樣的跳過；root 裡本來就有、不一樣的，backup_old＝true 就先搬到 backup（保留相對路徑）再蓋，
/// 搬不動就整個停下來、不蓋。回傳（寫了幾個檔, 被搬走的檔的相對路徑）
fn moss_apply(src: &Path, root: &Path, backup: &Path, backup_old: bool) -> Result<(usize, Vec<String>), String> {
    overlay(src, root, backup, backup_old, |f| f.extension().is_some_and(|x| x == "py")) // 說明.txt 不放進去
}

/// moss_apply 的本體：src 底下 keep 認可的檔蓋進 root（規則同 moss_apply）
fn overlay(src: &Path, root: &Path, backup: &Path, backup_old: bool, keep: impl Fn(&Path) -> bool) -> Result<(usize, Vec<String>), String> {
    let (mut written, mut backed) = (0, vec![]);
    for f in files_under(src) {
        if !keep(&f) {
            continue;
        }
        let Ok(rel) = f.strip_prefix(src) else {
            continue;
        };
        let to = root.join(rel);
        let new = std::fs::read(&f).map_err(|e| format!("讀 {} 失敗：{e}", f.display()))?;
        if to.is_file() {
            if std::fs::read(&to).is_ok_and(|old| old == new) {
                continue;
            }
            if backup_old {
                maint::move_path(&to, &backup.join(rel)).map_err(|e| format!("備份 {} 失敗（沒有蓋掉它）：{e}", rel.display()))?;
                backed.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
        to.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| std::fs::write(&to, &new)).map_err(|e| format!("放入 {} 失敗：{e}", rel.display()))?;
        written += 1;
    }
    Ok((written, backed))
}

mod comfy;
pub(crate) mod versions;
pub use comfy::{ComfyLayout, Config, MossSupport, PyOpt, auto_fix_rocm10, auto_upgrade_comfy, auto_upgrade_needed, comfy_layout, comfy_layout_with, comfy_problem, comfy_too_old, comfy_upgradable, comfyui_dir, moss_support, upgrade_comfy_code};
use comfy::{comfy_install, comfy_problem_with, comfy_version, inner_install, uninstall_locations};
mod sysenv;
pub use sysenv::{SleepGuard, ram_total, run_and_wait, vcredist_ok, vcredist_version};
pub(crate) use sysenv::{ram_available, vcredist_result};
mod detect;
pub use detect::{merge_lora_notes, scan, set_updated, sync_bundled, updated};
pub(crate) use detect::{fixed_drives, listed_file, lora_elsewhere, manifest_wants, missing_report, mmproj_source, sha256_file, skip_dir};
use detect::{ModelFile, Plan, image_count, manifest, missing_models, studio_tools};
mod download;
pub(crate) mod integrity;
mod choices;
mod managed;
pub(crate) mod repair;
pub use download::Setup;
mod install;
mod acceleration;
pub(crate) mod capability;

/// 僅裝在使用者指定的 ComfyUI 環境，不使用系統的 pip。
pub(crate) fn ensure_gguf_packages(python: &std::path::Path) -> Result<(),String> {
    let args = ["-s","-m","pip","install","--disable-pip-version-check","--no-input","--timeout","45","gguf>=0.13.0","sentencepiece","protobuf"];
    install::run_pip(python,&args.iter().map(|x|x.to_string()).collect::<Vec<_>>(),None,||false)?;
    install::run_pip(python,&["-s".into(),"-c".into(),"import gguf, sentencepiece, google.protobuf".into()],None,||false)
}
use install::unzip_all;
#[cfg(test)]
use install::{FetchErr, basename};
mod api;
pub use api::{pick_folder, router, save_json_dialog, setup_page};
use api::{S, bad, reply};
#[cfg(test)]
use api::{api_source, install_key, save_install_key};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod export_anchor_tests {
    use super::*;
    #[test]
    fn packs_cover_manifests() {
        let res = crate::paths::default_res();
        let full = manifest(&res, "full");
        assert!(full.len() > 25); // 公開版拿掉收藏 LoRA 後約 33 個，私人版 80 多個
        let other: Vec<&str> = full.iter().map(|m| m.rel.as_str()).filter(|r| pack_of(r) == "other").collect();
        assert!(other.is_empty(), "沒歸包的檔：{other:?}");
        assert!(!full.iter().any(|m| m.rel.starts_with("snapref_moss/") && m.rel.contains("pre1")));
        assert!(packs_from(&json!({"packs":["moss_legacy"]})).is_err());
        let mut basic: Vec<String> = manifest(&res, "basic").into_iter().map(|m| m.rel).collect();
        let mut from_packs: Vec<String> = full.iter().filter(|m| BASIC_PACKS.contains(&pack_of(&m.rel))).map(|m| m.rel.clone()).collect();
        basic.sort();
        from_packs.sort();
        assert_eq!(basic, from_packs);
        assert_eq!(packs_from(&json!({"models": "basic"})).unwrap(), BASIC_PACKS);
        assert!(packs_from(&json!({"models": "none"})).unwrap().is_empty());
        let full_packs = packs_from(&json!({"models": "full"})).unwrap();
        for preset in [BASIC_PACKS.to_vec(),full_packs.iter().map(String::as_str).collect()] {
            assert!(preset.contains(&"moss_v4"));
            assert!(["moss_legacy","tagger","anima_loras","qwen_loras"].iter().all(|id|!preset.contains(id)));
        }
        assert!(full_packs.len() == PACKS.len() - OPTIONAL_PACKS.len() + 1 && !full_packs.iter().any(|p| OPTIONAL_PACKS.contains(&p.as_str())));
        // 2026-10-30 有人回報「點 moss 快速提示找不到 MOSS 加速 LoRA」：MOSS 包（基本版也有）要帶 gen.js MOSS_FAST 找的那顆
        let speed = "loras/moss/moss_speed_dmd_lodestones.safetensors";
        let m = full.iter().find(|m| m.rel == speed).expect("清單沒有 MOSS 加速 LoRA");
        assert_eq!(pack_of(speed), "moss");
        assert!(m.sha256.is_some() && m.url.as_deref().is_some_and(|u| u.contains("/resolve/f95df83b")), "{:?}", m.url);
        assert!(manifest(&res, "basic").iter().any(|m| m.rel == speed));
        // MOSS 照指令改圖（2026-10-30）：預設的編輯 LoRA（chinoll/Moss-Image-Edit）也在 MOSS 包
        let edit = "loras/moss/moss_edit_chinoll.safetensors";
        let m = full.iter().find(|m| m.rel == edit).expect("清單沒有 MOSS 編輯 LoRA");
        assert_eq!(pack_of(edit), "moss");
        assert!(m.sha256.is_some() && m.url.as_deref().is_some_and(|u| u.contains("/resolve/3be9c400")), "{:?}", m.url);
        // 2026-10-31 MOSS 色彩／深度控制：生成頁構圖控制直接用，放 MOSS 包（基本版也有），路徑跟 graphs.rs MOSS_CONTROL_LORA 一致
        let ctrl = format!("loras/{}", crate::graphs::MOSS_CONTROL_LORA.replace('\\', "/"));
        assert_eq!(pack_of(&ctrl), "moss");
        assert!(manifest(&res, "basic").iter().any(|m| m.rel == ctrl), "基本版沒有 {ctrl}");
        // 4B 文字編碼器＋轉接器：選配包 moss_4b，檔名跟 graphs.rs 一致；9B 照舊在 MOSS 包
        for rel in [format!("text_encoders/{}", crate::graphs::MOSS_TE_4B), format!("moss_encoder_adapters/{}", crate::graphs::MOSS_4B_ADAPTER)] {
            let m = full.iter().find(|m| m.rel == rel).unwrap_or_else(|| panic!("清單沒有 {rel}"));
            assert_eq!(pack_of(&rel), "moss_4b");
            assert!(m.sha256.is_some(), "{rel}");
        }
        assert_eq!(pack_of("text_encoders/qwen3.5_9b_w4a8_gptq.safetensors"), "moss");
        // MOSS LoRA 合集（gordonz/Excellent-Loras-for-MossImage）：選配包；不收真人肖像；清單裡不能有兩個一模一樣的檔
        let bundle: Vec<&ModelFile> = full.iter().filter(|m| m.rel.starts_with("loras/moss/Excellent-Loras/")).collect();
        assert!(bundle.len() >= 75 && bundle.iter().all(|m| pack_of(&m.rel) == "moss_loras" && m.sha256.is_some() && m.url.as_deref().is_some_and(|u| u.contains("modelscope.cn"))));
        assert!(!full.iter().any(|m| m.rel.contains("Gracie_Phoenix")));
        let mut shas: Vec<&str> = full.iter().filter_map(|m| m.sha256.as_deref()).collect();
        let n = shas.len();
        shas.sort();
        shas.dedup();
        assert_eq!(shas.len(), n, "清單裡有 SHA256 一樣的檔");
        // 去色帶在合集包，生成頁 gen.js MOSS_DEBAND 用的就是這個路徑
        assert!(bundle.iter().any(|m| m.rel == "loras/moss/Excellent-Loras/SFT伪影修复/moss_image_sft_banding_fix_L37-41_bf16.safetensors"));
        // 2026-10-30 LTX 退場：影片包（10Eros v1.5、gemma、LTX 放大）整個拿掉，舊網頁送來的 video 安靜略過
        assert_eq!(pack_of("loras/snapref_v3_fp8.safetensors"), "anima");
        assert_eq!(OPTIONAL_PACKS, ["tagger","anima_loras","qwen_loras","qwen_turbo_lora","moss_cut","h3_hq","pe_35b", "h3", "tela", "moss_4b", "moss_loras", "mmimage", "mmimage_hq", "joy"]);
        // MiniMax H3 Image：w4a8＋VAE 在基本包，共用的 nvfp4 文字編碼器兩包都算；H3 影片的檔不能被搶走
        let mm: Vec<&str> = full.iter().map(|m| m.rel.as_str()).filter(|r| in_pack(r, "mmimage")).collect();
        assert_eq!(mm.len(), 3, "{mm:?}");
        assert!(in_pack(&format!("text_encoders/{}", crate::h3::TE), "h3") && in_pack(&format!("text_encoders/{}", crate::h3::TE), "mmimage"));
        assert_eq!(full.iter().filter(|m| pack_of(&m.rel) == "mmimage_hq").count(), 4);
        assert_eq!(pack_of("vae/minimax_h3_video_vae_int8_convrot.safetensors"), "h3");
        assert!(full.iter().filter(|m| m.rel.contains("minimax_h3_image")).all(|m| m.sha256.is_some() && m.url.as_deref().is_some_and(|u| u.contains("89c635085f539d03ad35485ed542c5a286e3c6d6"))));
        assert_eq!(pack_of("model_patches/minimax_h3_fun_controlnet_union_pruned_int8_convrot.safetensors"), "h3", "H3 動作控制檔跟 H3 包");
        assert!(!PACKS.iter().any(|p| p.0 == "video"));
        assert_eq!(packs_from(&json!({"packs": ["video", "anima"]})).unwrap(), vec!["anima"]);
        for gone in ["10eros_v1.5", "gemma-3-12b", "ltx-2.3"] {
            assert!(!full.iter().any(|m| m.rel.to_lowercase().contains(gone)), "清單還有 {gone}");
        }
        // 本機 H3 包（2026-10-30）：h3.rs 寫死的四個檔都在「h3」包，網址鎖 commit、有 SHA256；Qwen 2.1 的 qwen3vl 不能被搶走
        for name in [crate::h3::MODEL_W4A8, crate::h3::TE, crate::h3::VAE, crate::h3::AVAE] {
            let m = full.iter().find(|m| m.rel.ends_with(&format!("/{name}"))).unwrap_or_else(|| panic!("清單沒有 {name}"));
            assert_eq!(pack_of(&m.rel), "h3", "{name}");
            assert!(m.sha256.is_some() && m.url.as_deref().is_some_and(|u| u.contains("/resolve/") && u.ends_with(name)), "{name}");
        }
        assert_eq!(pack_of("text_encoders/qwen3vl_8b_w4a8.safetensors"), "qwen");
        // 2026-10-30 官方 PE 整個拿掉：清單裡不能再有，舊網頁／舊 MCP 送來的 pe_official 安靜略過；9B 跟它的看圖檔在 AI 改寫包
        assert!(!full.iter().any(|m| m.rel.to_lowercase().contains("/pe_")), "清單還有官方 PE");
        assert!(!PACKS.iter().any(|p| p.0 == "pe_official"));
        assert_eq!(packs_from(&json!({"packs": ["pe_official", "anima"]})).unwrap(), vec!["anima"]);
        assert_eq!(pack_of("LLM/Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf"), "pe");
        assert_eq!(pack_of("LLM/Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-Q4_K_M.gguf"), "pe");
        assert_eq!(pack_of("LLM/Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf"), "pe");
        // 35B 是選配，要先有 AI 改寫包（llama.cpp）
        assert_eq!(pack_of("LLM/Qwen3.6-35B-A3B-uncensored-heretic-Native-MTP-Preserved-APEX-I-Compact.gguf"), "pe_35b");
        assert_eq!(pack_of("LLM/mmproj-Qwen3.6-35B-A3B-uncensored-heretic-Native-MTP-Preserved-APEX-F16.gguf"), "pe_35b");
        assert_eq!(packs_from(&json!({"packs": ["pe_35b"]})).unwrap(), vec!["pe_35b"]);
        // 2026-12-12 起 AI 改寫包＝Qwen4 35B 兩個分檔＋看圖檔＋Embedding（不能被「名字有 35b」搶進 Qwen3.6 那包），網址鎖 commit、有 SHA256；9B 拿掉了
        let pe: Vec<&ModelFile> = full.iter().filter(|m| in_pack(&m.rel, "pe")).collect();
        assert_eq!(pe.iter().filter(|m| m.rel.contains("Qwen4")).count(), 3);
        assert!(pe.iter().all(|m| m.sha256.is_some() && m.url.as_deref().is_some_and(|u| u.contains("/resolve/") && !u.contains("/resolve/main/"))));
        assert!(!full.iter().any(|m| m.rel.contains("Qwen3.5-9B")), "9B 還在安裝清單");
        assert_eq!(pack_of("LLM/Qwen4-35B-A3B-abliterated-UD-IQ4_XS-00002-of-00002.gguf"), "pe");
        assert_eq!(parse_llama_build("version: 1.1.1-dev (build 13171, commit 88405c1af)\nbuilt with Clang"), 13171);
        assert_eq!(parse_llama_build("version: 0.6.0-dev (build 11505, commit ff5888f99)"), 11505);
        assert_eq!(parse_llama_build("garbage"), 0);
        assert!(LLAMA_BUILD >= LLAMA_MIN_BUILD && LLAMA.iter().chain(LLAMA_VULKAN).chain(LLAMA_LINUX).chain(LLAMA_LINUX_VULKAN).all(|(u, _)| u.contains(&format!("/b{LLAMA_BUILD}/"))));
        // 要先有的那一包會自動補上
        let v = packs_from(&json!({"packs": ["qwen_loras", "qwen_pose"]})).unwrap();
        assert_eq!(v, vec!["qwen_loras", "qwen_pose", "qwen"]);
        // 安裝精靈只留官方 Qwen Image 2.1 Turbo（2026-10-22 使用者要求拿掉 Noct Q 這些社群微調）
        assert!(full.iter().filter(|m| m.rel.starts_with("diffusion_models/")).all(|m| !m.rel.to_lowercase().starts_with("diffusion_models/noctq")));
        assert!(packs_from(&json!({"packs": ["xyz"]})).is_err());
        assert!(packs_from(&json!({"models": "huge"})).is_err());
    }
}
