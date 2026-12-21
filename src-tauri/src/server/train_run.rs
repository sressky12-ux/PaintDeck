//! 訓練台的「在哪煉」這一半：本機訓練器的安裝、跟訓練小幫手（resources\train\agent.py）講話、RunPod 訓練機、C 站訓練 API、驗收。
//! 專案／訓練圖／描述在 api_train.rs；純邏輯在 crate::train。
//!
//! - GET  /api/train/trainer[?size=1]、POST /api/train/trainer/install、POST /api/train/trainer/remove {confirm}
//! - POST /api/train/{id}/quote {target, gpu?, upload_ok?}：報價（雲端＝估計；C 站＝試算，會先上傳訓練圖）
//! - POST /api/train/{id}/start {target, confirm?, model?, url?, token?, gpu?, max_cost?}
//! - GET  /api/train/{id}/sample/{file}
//! - POST /api/train/{id}/compare {params, strengths?, epochs?}：對照表（每一版 × 每個強度，同種子）
//! - POST /api/train/{id}/adopt {epoch, strength}：就用這版（寫 LoRA 資訊）
use super::api_train::{emit, engine_of, kohaku_defaults, kohaku_gpu, fam_of, job_begin, job_end, job_kind, live, load, pdir, read_caption, training_id, update, vram_gb};
use super::{bad, blocking, file_response, internal, not_found, ok, train_kohaku, ApiError, ApiResult, Body, Shared};
use crate::director::tx;
use crate::train::{self, Fam};
use axum::extract::{Path as UrlPath, Query, State};
use base64::Engine;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_util::sync::CancellationToken;

const CIVITAI_API: &str = "https://orchestration.civitai.com/v2/consumer";
const CIVITAI_DONE: [&str; 4] = ["succeeded", "failed", "expired", "canceled"];
const RUNPOD_POD: &str = "anima-train";
const RUNPOD_PORT: u16 = 8000;
/// 花錢的地方：開始前一定要 confirm
const PAID: [&str; 3] = ["runpod", "civitai", "modelscope"];

mod trainer;
pub use trainer::{trainer, trainer_install, trainer_remove};
pub(super) use trainer::{forward_lines, quiet, run_logged_to, trainer_dir, trainer_view};
#[cfg(test)]
pub(super) use trainer::remove_toolkit_files;
mod chat;
mod backends;
pub(super) use backends::stop_remote;
mod lifecycle;
pub use lifecycle::{adopt, compare, quote, sample, start};

#[cfg(test)]
mod tests;
