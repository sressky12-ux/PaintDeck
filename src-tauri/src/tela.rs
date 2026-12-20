//! Tela 高速影片引擎（sfumato-ai/tela，BUSL-1.1）：執行檔只從官方 GitHub 發行頁下載，不隨繪匣附帶。
//! 執行檔放 <資料>\data\tela\bin（或 PAINTDECK_TELA_ROOT\bin）；模型放 ComfyUI models\tela\（安裝精靈「Tela」包），
//! 影音 VAE 跟 H3 包共用 models\vae。手動擺的 <tela 根>\models\ 也認得。
//! 官方更新（2026-12-17 使用者「建議加裝自動跟隨官方更新版本」）：一天問一次 GitHub 最新版，閒置時換上，舊版留在 bin.prev；
//! 新版還沒拍成功過就失敗時退回舊版重拍一次，舊版成功＝新版跟模型不相容，記進 skip 以後不再自動裝。
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CHECKPOINT: &str = "eros-v1-int4.safetensors";
pub const TEXT: &str = "qwen3vl_32b_minimax_h3_int4.safetensors";
pub const VAES: [&str; 2] = ["minimax_h3_video_vae_int8_convrot.safetensors", "minimax_h3_audio_vae_fp32.safetensors"];
/// 安裝精靈固定基準版，保留舊版回退與使用者的更新偏好
pub const PIN_TAG: &str = "v0.5.25";
/// cu128 要 CUDA 12.8 以上的驅動；cu134 要 13.0 以上，舊驅動不能跑，所以固定用 cu128
pub const ASSET: &str = if cfg!(windows) { "tela-windows-x86_64-cu128.zip" } else { "tela-linux-x86_64-cu128.tar.gz" };
const PIN_SIZE: u64 = if cfg!(windows) { 607_675_862 } else { 635_193_260 };
const PIN_SHA: &str = if cfg!(windows) {
    "d3484530f6e35c2ceb823e038dd98d5b43aadb5c77b068a321f90b4afaf5d292"
} else {
    "5a637c0274550dbd05b4815f882a1ee868700a0629ec0570342f71ca720c411b"
};
pub const LATEST_API: &str = "https://api.github.com/repos/sfumato-ai/tela/releases/latest";
/// 多久問一次官方最新版
pub const CHECK_EVERY: u64 = 24 * 3600;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub tag: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

pub fn pinned() -> Release {
    Release {
        tag: PIN_TAG.into(),
        url: format!("https://github.com/sfumato-ai/tela/releases/download/{PIN_TAG}/{ASSET}"),
        size: PIN_SIZE,
        sha256: PIN_SHA.into(),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// 目前 bin 裡的版本（v0.5.21）
    pub version: Option<String>,
    /// bin.prev 裡的版本（可以退回）
    pub previous: Option<String>,
    /// 目前版本拍成功過（或是 PIN_TAG）
    pub verified: bool,
    /// 拍失敗、退回舊版後確定不相容的版本：自動更新不再裝
    pub skip: Vec<String>,
    /// 上次問官方最新版的時間（Unix 秒）
    pub checked: u64,
    pub latest: Option<Release>,
    pub auto: bool,
}

impl Default for State {
    fn default() -> Self {
        Self { version: None, previous: None, verified: false, skip: vec![], checked: 0, latest: None, auto: true }
    }
}

pub fn root(data: &Path) -> PathBuf {
    std::env::var_os("PAINTDECK_TELA_ROOT").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| data.join("tela"))
}

pub fn exe_in(bin: &Path) -> PathBuf {
    bin.join("bin").join(crate::paths::exe("tela"))
}

pub fn exe(root: &Path) -> PathBuf {
    exe_in(&root.join("bin"))
}

/// 模型在哪：ComfyUI models\tela\<種類>\ → <tela 根>\models\<種類>\；VAE 另外找 ComfyUI models\vae\
pub fn find(root: &Path, models: &Path, kind: &str, name: &str) -> Option<PathBuf> {
    let mut dirs = vec![models.join("tela").join(kind), root.join("models").join(kind)];
    if kind == "vae" {
        dirs.push(models.join("vae"));
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

/// 還缺什麼（給畫面看的名字）
pub fn missing(root: &Path, models: &Path) -> Vec<String> {
    let mut out = vec![];
    if !exe(root).is_file() {
        out.push("Tela 執行檔".to_string());
    }
    let files = [("diffusion_models", CHECKPOINT), ("text_encoders", TEXT), ("vae", VAES[0]), ("vae", VAES[1])];
    out.extend(files.into_iter().filter(|(k, n)| find(root, models, k, n).is_none()).map(|(_, n)| n.to_string()));
    out
}

/// 給 tela 的模型位置：TELA_MODELS＝主模型所在的資料夾（沒有就 ComfyUI models\tela），COMFYUI_MODELS＝ComfyUI models（VAE 從這裡讀）
pub fn model_env(root: &Path, models: &Path) -> [(&'static str, PathBuf); 2] {
    let main = find(root, models, "diffusion_models", CHECKPOINT)
        .and_then(|p| p.parent().and_then(Path::parent).map(Path::to_path_buf))
        .unwrap_or_else(|| models.join("tela"));
    [("TELA_MODELS", main), ("COMFYUI_MODELS", models.to_path_buf())]
}

pub fn load(root: &Path) -> State {
    let mut s: State = std::fs::read(root.join("state.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    // 手動擺的執行檔沒有紀錄：問一次版本
    if s.version.is_none() && exe(root).is_file() {
        s.version = version_of(&exe(root));
        s.verified = s.version.as_deref() == Some(PIN_TAG);
    }
    s
}

pub fn save(root: &Path, s: &State) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let tmp = root.join("state.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, root.join("state.json")).map_err(|e| e.to_string())
}

/// 「sfumato tela 0.5.21 (abi v5)」→ v0.5.21；跑不起來或 10 秒沒回應＝None
pub fn version_of(exe: &Path) -> Option<String> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let mut cmd = Command::new(exe);
    cmd.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    parse_version(&String::from_utf8_lossy(&out.stdout))
}

fn parse_version(text: &str) -> Option<String> {
    let w = text.split_whitespace().skip_while(|w| *w != "tela").nth(1)?;
    semver(w).map(|_| format!("v{}", w.trim_start_matches('v')))
}

fn semver(tag: &str) -> Option<(u32, u32, u32)> {
    let mut it = tag.trim_start_matches('v').split('.').map(|p| p.parse::<u32>().ok());
    let v = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(v)
}

/// a 比 b 新（認不得的版本號一律不算新）
pub fn newer(a: &str, b: &str) -> bool {
    matches!((semver(a), semver(b)), (Some(x), Some(y)) if x > y)
}

/// GitHub releases/latest 的回應 → 這台要下載的檔（名字、大小、SHA256）
pub fn parse_latest(v: &serde_json::Value) -> Result<Release, String> {
    let tag = v["tag_name"].as_str().filter(|t| semver(t).is_some()).ok_or("官方最新版的版本號認不得")?;
    let a = v["assets"].as_array().and_then(|a| a.iter().find(|a| a["name"] == ASSET)).ok_or_else(|| format!("官方 {tag} 沒有 {ASSET}"))?;
    let sha = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).filter(|h| h.len() == 64).ok_or("官方發行檔沒有附 SHA256")?;
    let url = a["browser_download_url"].as_str().filter(|u| u.starts_with("https://github.com/sfumato-ai/tela/releases/download/")).ok_or("官方發行檔的網址不對")?;
    Ok(Release { tag: tag.into(), url: url.into(), size: a["size"].as_u64().ok_or("官方發行檔沒有大小")?, sha256: sha.to_ascii_lowercase() })
}

/// 該自動換新版嗎：有裝、開著自動更新、官方比較新、沒被記成不相容
pub fn should_update(s: &State, installed: bool) -> Option<Release> {
    let l = s.latest.clone()?;
    let cur = s.version.as_deref()?;
    (installed && s.auto && newer(&l.tag, cur) && !s.skip.contains(&l.tag)).then_some(l)
}

// Windows may briefly retain the just-probed executable. Retry only transient sharing violations.
fn swap_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    for delay in [80, 150, 300, 600, 1200, 1800] {
        match std::fs::rename(src, dst) {
            Err(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33)) =>
                std::thread::sleep(std::time::Duration::from_millis(delay)),
            other => return other,
        }
    }
    std::fs::rename(src, dst)
}

/// 解開下載好的官方壓縮檔換上：先解到 bin.new、確認跑得起來，目前的 bin 搬去 bin.prev（舊的 bin.prev 刪掉）
pub fn install(root: &Path, archive: &Path, tag: &str) -> Result<State, String> {
    let (bin, new, prev) = (root.join("bin"), root.join("bin.new"), root.join("bin.prev"));
    if new.exists() {
        std::fs::remove_dir_all(&new).map_err(|e| format!("清掉上次沒換完的 bin.new 失敗：{e}"))?;
    }
    crate::setup::unpack_tela(archive, &new)?;
    let got = version_of(&exe_in(&new));
    if got.as_deref() != Some(tag) {
        let _ = std::fs::remove_dir_all(&new);
        return Err(format!("解開的 Tela 執行不起來或版本不對（要 {tag}，拿到 {}）", got.as_deref().unwrap_or("沒有回應")));
    }
    let mut s = load(root);
    let old = if bin.exists() { s.version.clone() } else { None };
    if bin.exists() {
        if prev.exists() {
            std::fs::remove_dir_all(&prev).map_err(|e| format!("刪掉舊的 bin.prev 失敗：{e}"))?;
        }
        swap_dir(&bin, &prev).map_err(|e| format!("Tela 可能正在使用中，換版失敗：{e}"))?;
    }
    if let Err(e) = swap_dir(&new, &bin) {
        if old.is_some() {
            let _ = swap_dir(&prev, &bin);
        }
        return Err(format!("換上新版失敗：{e}"));
    }
    s.previous = old.or(s.previous.take().filter(|_| prev.exists()));
    s.version = Some(tag.into());
    s.verified = tag == PIN_TAG;
    s.skip.retain(|t| t != tag);
    save(root, &s)?;
    Ok(s)
}

/// 退回 bin.prev 的版本；bad＝目前版本確定不相容（記進 skip）。回傳退回後的狀態
pub fn rollback(root: &Path, bad: bool) -> Result<State, String> {
    let (bin, prev, gone) = (root.join("bin"), root.join("bin.prev"), root.join("bin.bad"));
    if !exe_in(&prev).is_file() {
        return Err("沒有可以退回的舊版".into());
    }
    let mut s = load(root);
    if gone.exists() {
        std::fs::remove_dir_all(&gone).map_err(|e| e.to_string())?;
    }
    if bin.exists() {
        std::fs::rename(&bin, &gone).map_err(|e| format!("Tela 可能正在使用中，退回失敗：{e}"))?;
    }
    swap_dir(&prev, &bin).map_err(|e| format!("退回失敗：{e}"))?;
    let _ = std::fs::remove_dir_all(&gone);
    if let Some(v) = s.version.take().filter(|_| bad) {
        if !s.skip.contains(&v) {
            s.skip.push(v);
        }
    }
    s.version = s.previous.take().or_else(|| version_of(&exe(root)));
    s.verified = true;
    save(root, &s)?;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn versions_and_latest() {
        assert_eq!(parse_version("sfumato tela 0.5.21 (abi v5)\n").as_deref(), Some("v0.5.21"));
        assert_eq!(parse_version("something else"), None);
        assert!(newer("v0.5.23", "v0.5.21") && newer("v1.0.0", "v0.9.99") && !newer("v0.5.21", "v0.5.21") && !newer("vX", "v0.1.0"));
        let gh = json!({"tag_name":"v0.5.23","assets":[
            {"name":"other.zip","size":1,"digest":"sha256:00","browser_download_url":"https://github.com/sfumato-ai/tela/releases/download/v0.5.23/other.zip"},
            {"name":ASSET,"size":605096708,"digest":format!("sha256:{}", "D".repeat(64)),"browser_download_url":format!("https://github.com/sfumato-ai/tela/releases/download/v0.5.23/{ASSET}")}]});
        let r = parse_latest(&gh).unwrap();
        assert_eq!((r.tag.as_str(), r.size, r.sha256.as_str()), ("v0.5.23", 605096708, "d".repeat(64).as_str()));
        let mut bad = gh.clone();
        bad["assets"][1]["browser_download_url"] = json!("https://evil.example/tela.zip");
        assert!(parse_latest(&bad).is_err(), "只收官方發行頁的網址");
        let mut s = State { version: Some("v0.5.21".into()), latest: Some(r.clone()), ..State::default() };
        assert_eq!(should_update(&s, true), Some(r.clone()));
        assert_eq!(should_update(&s, false), None, "沒裝的不自動裝");
        s.skip.push("v0.5.23".into());
        assert_eq!(should_update(&s, true), None, "不相容的版本不再裝");
        s.skip.clear();
        s.auto = false;
        assert_eq!(should_update(&s, true), None);
        assert_eq!(pinned().url, format!("https://github.com/sfumato-ai/tela/releases/download/v0.5.25/{ASSET}"));
    }

    #[test]
    fn finds_models_in_comfy_and_legacy_root() {
        let base = std::env::temp_dir().join(format!("anima_tela_find_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, models) = (base.join("tela"), base.join("models"));
        let put = |p: PathBuf| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        };
        assert_eq!(missing(&root, &models).len(), 5);
        put(models.join("tela/diffusion_models").join(CHECKPOINT));
        put(root.join("models/text_encoders").join(TEXT));
        put(models.join("vae").join(VAES[0]));
        put(root.join("models/vae").join(VAES[1]));
        assert_eq!(missing(&root, &models), vec!["Tela 執行檔".to_string()]);
        let env = model_env(&root, &models);
        assert_eq!(env[0].1, models.join("tela"));
        assert_eq!(env[1].1, models);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn state_defaults_and_rollback_without_previous() {
        let base = std::env::temp_dir().join(format!("anima_tela_state_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let s = load(&base);
        assert!(s.auto && s.version.is_none() && s.skip.is_empty());
        assert!(rollback(&base, true).is_err());
        save(&base, &State { checked: 7, ..State::default() }).unwrap();
        assert_eq!(load(&base).checked, 7);
        let _ = std::fs::remove_dir_all(&base);
    }
}
