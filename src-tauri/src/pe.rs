//! AI 改寫提示詞（llama-server 跑通用模型：Qwen3.5 Defiant Fable 9B／Qwen3.6 35B；官方 PE 2026-10-30 起拿掉）。
//!
//! 前半（Core 和純函式）對照 ComfyUI 自訂節點的 pe_core.py；後半（Service）對照舊站的 app\pe.py。
//! ComfyUI 的「Anima Prompt Enhance」節點繼續用 Python 的 pe_core.py，兩邊共存：
//!   - 同一個 port（127.0.0.1:8199），同一時間只會有一個 llama-server
//!   - 狀態寫在同一個 server_state.json（pid、哪個模型、GPU 層數、最後使用時間），誰啟動的都看得到、都能關
//!   - 啟動／關閉用同一個 server.lock 互斥：Python 用 msvcrt.locking 鎖第 0 個位元組，這裡用 LockFileEx 鎖同一個範圍
//!   - 同一個 cache.sqlite，cache_key 算法一樣，兩邊的快取互通（有圖的請求除外：縮圖後的 PNG 位元組跟 PIL 不同）
use crate::comfy::Comfy;
use crate::hub::Hub;
use crate::py::{self, dumps, now, squash, str_of, strip, truthy};
use crate::settings::{self, AgentCompute};
use base64::Engine;
use bytes::Bytes;
use futures_util::StreamExt;
use regex::Regex;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, OwnedMutexGuard};
use tokio_util::sync::CancellationToken;

pub const HOST: &str = "127.0.0.1";
pub const PORT: u16 = 8199;
pub const CTX: i64 = 16384;
/// 生圖助手（adult_vision@9b／35b）的上下文：工作說明＋LoRA 目錄＋工具就要 5～9K，再加每輪的圖和思考，16K 第二輪就滿。
/// Qwen3.5／3.6 是混合注意力（只有約四分之一層有 KV），32K 多出來的顯存只有幾百 MB；雲端助手也是 32768
pub const AGENT_CTX: i64 = 32768;
/// MoE 模型 GPU 模式放 CPU 的專家層數（-ncmoe）
pub const MOE_CPU_LAYERS: i64 = 30;
pub const CAPTION_ASK: &str = "Write the caption for this image.";
pub const NOCT_ANIME_HEAD: &str = "An anime illustration of";
/// 缺讀圖用 mmproj 時錯誤訊息裡的按鈕名字（網頁 ui\js\pe.js 認這幾個字附上按鈕）
pub const MMPROJ_BUTTON: &str = "下載讀圖檔";
/// 「下載讀圖檔」要抓的檔：（存到哪, 網址, 大小, sha256）
pub type MmprojGet = (PathBuf, String, u64, Option<String>);

/// 任務 → (系統提示詞檔, 用哪個模型)。改寫、微調、中文摘要都可以用目前已載入的模型，只有讀圖一定要 i2i
pub fn task_info(task: &str) -> Option<(&'static str, &'static str)> {
    Some(match task {
        "t2i" => ("t2i_official.txt", "t2i"), // 文生圖（Qwen-Image 官方 JSON 版，MOSS 用）
        "i2i" => ("i2i_official.txt", "i2i"), // 圖生圖、局部重繪、多圖參考（官方 JSON 版，要讀圖）
        "anima" => ("anima.txt", "t2i"),      // Anima 動漫：tag＋英文句子
        "refine" => ("refine.txt", "t2i"),    // 微調：上一版＋調整指令，只改提到的部分
        "zh" => ("zh_summary.txt", "t2i"),    // 英文結果 → 繁體中文摘要
        "caption" => ("caption.txt", "i2i"),  // 看圖寫英文說明（含畫風）
        "caption_qwen" => ("caption_qwen.txt", "i2i"), // 看圖寫 Qwen-Image 官方格式的長段落（JSON，MOSS 用）
        "adult" => ("", "adult"), // 成人（體位）：通用版去審查模型＋姿勢大彙整，系統提示詞在 poses.rs
        _ => return None,
    })
}

#[derive(Debug, Clone)]
pub struct PeError(pub String);
impl std::fmt::Display for PeError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for PeError {}

fn err<T>(msg: impl Into<String>) -> Result<T, PeError> {
    Err(PeError(msg.into()))
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("內建的正規表示式")
}

mod request;
pub use request::{Delta, PE_THINK_BUDGET, RetirePlan, Seg, SegKind, apply_patch, image_part, is_tags, join_segments, looping, missing_visible_text, official_max_tokens, payload, rewrite_kind, split_segments, sse_delta, strip_ratio, with_think_budget};
mod parse;
pub use parse::{LocalAgentPlan, Parsed, Remote, Via, agent_kind, agent_kind_for, anima_has_sentences, api_body, caption_hint, chat_url, clean_reply, fix_anima_tags, fix_noct_anime, image_ratio, image_url_jpeg, json_obj, merge_request, parse_output, result_note, skill_guide};
pub(crate) use parse::{anima_split, comma_parts, format_attempt};
mod core;
pub use core::{Core, State};
mod proc;
pub use proc::{VramWait, brain_fell_back, is_embedding, is_moe, llama_too_old, tune_for, vram_need, vram_short};
mod win_proc;
pub use win_proc::win;
pub use win_proc::win::FileLock;
mod service;
pub use service::{Fail, Service, TASKS, modes};
mod stream;
mod chat;

#[cfg(test)]
mod tests;
