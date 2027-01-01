//! Tela 高速影片引擎（sfumato-ai/tela，BUSL-1.1）：執行檔只從官方 GitHub 發行頁下載，不隨繪匣附帶。
//! 執行檔放 <資料>\data\tela\bin（或 PAINTDECK_TELA_ROOT\bin）；模型放 ComfyUI models\tela\（安裝精靈「Tela」包），
//! 影音 VAE 跟 H3 包共用 models\vae。手動擺的 <tela 根>\models\ 也認得。
//! 官方更新（2026-12-17 使用者「建議加裝自動跟隨官方更新版本」）：一天問一次 GitHub 最新版，閒置時換上，舊版留在 bin.prev；
//! 新版還沒拍成功過就失敗時退回舊版重拍一次，舊版成功＝新版跟模型不相容，記進 skip 以後不再自動裝。
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

#[path = "tela_catalog.rs"]
pub mod catalog;

pub const CHECKPOINT: &str = "eros-v1-int4.safetensors";
pub const TEXT: &str = "qwen3vl_32b_minimax_h3_int4.safetensors";
pub const VAES: [&str; 2] = ["minimax_h3_video_vae_int8_convrot.safetensors", "minimax_h3_audio_vae_fp32.safetensors"];
/// 安裝精靈固定基準版，保留舊版回退與使用者的更新偏好
pub const PIN_TAG: &str = "v0.6.3";
/// Keep working engines in place even when the fresh-install baseline advances.
pub const MIN_TAG: &str = "v0.5.25";
/// cu128 要 CUDA 12.8 以上的驅動；cu134 要 13.0 以上，舊驅動不能跑，保守預設用 cu128
pub const ASSET: &str = if cfg!(windows) { "tela-windows-x86_64-cu128.zip" } else { "tela-linux-x86_64-cu128.tar.gz" };
const PIN_SIZE: u64 = if cfg!(windows) { 612056240 } else { 639766208 };
const PIN_SHA: &str = if cfg!(windows) {
    "5b15704864bd5cca3443791d7c19a467caf5f11565f57cdd2bdcff25afde68ae"
} else {
    "d96497dcbb8c9d11392de5737e4914a652366796f8f5e2db6816a799f9eef363"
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
pub fn engine_for(gpus: &[serde_json::Value]) -> Release {
    let mut pin = pinned();
    if gpus
        .iter()
        .filter(|g| g["vendor"].as_str().is_none_or(|v| v == "nvidia"))
        .filter_map(|g| g["driver"].as_str()?.split('.').next()?.parse::<u32>().ok())
        .any(|major| major >= 580)
    {
        pin.url = pin.url.replace("cu128", "cu134");
        pin.size = if cfg!(windows) { 486208847 } else { 505277567 };
        pin.sha256 = if cfg!(windows) {
            "c66bb825d6725f7fbb15f4c2f16b22d0a1adbc18f2d5c96681eafb74e1dc0f89"
        } else {
            "a649931eaaf68bf9c1e70bc02c8d792a72a076d38955d011eb9cdcb58247ca76"
        }
        .into();
    }
    pin
}
pub fn recommended() -> Release {
    engine_for(&crate::gpu::detect(false).0)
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
    /// 使用者設的預設底模（檔名）；None＝自動挑
    pub checkpoint: Option<String>,
    /// 常駐服務閒置多久自動釋放顯存（秒）；None＝預設 300，0＝不自動
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_unload_seconds: Option<u32>,
}

pub const DEFAULT_IDLE_UNLOAD: u32 = 300;
pub fn idle_unload(s: &State) -> u32 {
    s.idle_unload_seconds.unwrap_or(DEFAULT_IDLE_UNLOAD)
}

impl Default for State {
    fn default() -> Self {
        Self { version: None, previous: None, verified: false, skip: vec![], checked: 0, latest: None, auto: true, checkpoint: None, idle_unload_seconds: None }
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

/// 同 find，另外認 ComfyUI 一般的 models\<種類>\：使用者可能把同一顆檔案放在那裡
pub fn locate(root: &Path, models: &Path, kind: &str, name: &str) -> Option<PathBuf> {
    if kind == "diffusion_models" { return catalog::path(root, models, name); }
    find(root, models, kind, name).or_else(|| Some(models.join(kind).join(name)).filter(|p| p.is_file()))
}

/// 模型檔名：只收單一檔名，不收路徑，也不能長得像旗標
pub fn model_name(n: &str) -> bool {
    n.len() <= 260
        && n.len() > ".safetensors".len()
        && n.trim() == n
        && n.ends_with(".safetensors")
        && !n.starts_with(['-', '.'])
        && !n.contains(['/', '\\', ':'])
        && !n.chars().any(char::is_control)
}

/// 兩個 Tela 模型根裡某一種模型的檔名（排序、不重複）
fn listed(root: &Path, models: &Path, kind: &str) -> Vec<String> {
    let mut names: Vec<String> = [models.join("tela").join(kind), root.join("models").join(kind)]
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|rd| rd.flatten())
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| model_name(n))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// 已安裝、可以拿來拍的底模（RelayVSR 放大器放在同一個資料夾，但不能當底模）
pub fn installed(root: &Path, models: &Path) -> Vec<String> {
    catalog::scan(root, models).installed()
}

pub fn text_encoders(root: &Path, models: &Path) -> Vec<String> {
    listed(root, models, "text_encoders")
}

/// 沒指定底模時用哪一顆：使用者設的 → 內建推薦 → 第一顆已安裝的；都沒有就回內建推薦（安裝用）
pub fn default_model(root: &Path, models: &Path) -> String {
    catalog::scan(root, models).default
}

/// 用這顆底模、這個文字編碼器拍，還缺什麼（給畫面看的名字）
pub fn lacking(root: &Path, models: &Path, base: &str, text: &str) -> Vec<String> {
    let mut out = vec![];
    if !exe(root).is_file() {
        out.push("Tela 執行檔".to_string());
    }
    let files = [("diffusion_models", base), ("text_encoders", text), ("vae", VAES[0]), ("vae", VAES[1])];
    for (kind,name) in files {
        if locate(root,models,kind,name).is_none() {
            out.push(name.to_owned());
        } else if kind=="diffusion_models" {
            if let Err(why)=catalog::verify(root,models,name){out.push(why)}
        }
    }
    out
}

/// 還缺什麼（預設設定）：任何一顆底模都算有
pub fn missing(root: &Path, models: &Path) -> Vec<String> {
    lacking(root, models, &default_model(root, models), TEXT)
}

/// 給 tela 的模型位置：TELA_MODELS＝主模型根，COMFYUI_MODELS＝ComfyUI models（VAE 從這裡讀）。
/// 底模和文字編碼器都給完整路徑，主模型根只影響 VAE：VAE 不在 ComfyUI 時要指到真的放 VAE 的那個根
pub fn model_env(root: &Path, models: &Path) -> [(&'static str, PathBuf); 2] {
    let up = |p: PathBuf| p.parent().and_then(Path::parent).map(Path::to_path_buf);
    let main = VAES
        .iter()
        .filter(|v| !models.join("vae").join(v).is_file())
        .find_map(|v| find(root, models, "vae", v))
        .or_else(|| find(root, models, "diffusion_models", &default_model(root, models)))
        .and_then(up)
        .unwrap_or_else(|| models.join("tela"));
    [("TELA_MODELS", main), ("COMFYUI_MODELS", models.to_path_buf())]
}

fn read_state(root: &Path) -> State {
    std::fs::read(root.join("state.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn load(root: &Path) -> State {
    let mut s = read_state(root);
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
    crate::install_fs::rename(&tmp, root.join("state.json")).map_err(|e| e.to_string())
}

/// 跑一次執行檔拿 stdout；跑不起來或 10 秒沒結束＝None。邊跑邊讀，說明文字比管線緩衝大，等結束才讀會卡死
fn ask(exe: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn().ok()?;
    let mut pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = std::io::Read::read_to_end(&mut pipe, &mut out);
        out
    });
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
    Some(String::from_utf8_lossy(&reader.join().ok()?).into_owned())
}

/// 「sfumato tela 0.5.21 (abi v5)」→ v0.5.21；跑不起來或 10 秒沒回應＝None
pub fn version_of(exe: &Path) -> Option<String> {
    parse_version(&ask(exe, &["--version"])?)
}

/// 說明文字裡 render 認得的旗標：同一份說明也列了 decode、serve、quantize 等子指令，那些不算
fn parse_flags(help: &str) -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    let mut other = false;
    for line in help.lines() {
        let l = line.trim_start().trim_start_matches("usage:").trim_start();
        if let Some(rest) = l.strip_prefix("tela ") {
            other = !rest.starts_with("render");
        } else if !line.starts_with(' ') {
            other = false;
        }
        if other {
            continue;
        }
        for (i, _) in line.match_indices("--") {
            if line[..i].ends_with(|c: char| c == '-' || c.is_ascii_alphanumeric()) {
                continue;
            }
            let name: String = line[i + 2..].chars().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-').collect();
            let name = name.trim_end_matches('-');
            // [--key value ...] 是官方說明的佔位寫法，不是真的旗標
            if name.len() > 1 && name != "key" && name.starts_with(|c: char| c.is_ascii_lowercase()) {
                out.insert(format!("--{name}"));
            }
        }
    }
    out.into_iter().collect()
}

/// 這個版本的 Tela 認得哪些 render 旗標；跑不起來回空陣列。會等子行程，只能在背景執行緒呼叫。
/// 執行檔沒換就用上次的結果；問失敗的隔一分鐘再問，免得每次開頁都等到逾時
pub fn flags(root: &Path) -> Vec<String> {
    type Seen = (PathBuf, SystemTime, u64, Instant, Vec<String>);
    static CACHE: Mutex<Option<Seen>> = Mutex::new(None);
    let exe = exe(root);
    let Ok(meta) = std::fs::metadata(&exe) else { return vec![] };
    let (time, size) = (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((p, t, n, at, found)) = cache.as_ref() {
        if (p, *t, *n) == (&exe, time, size) && (!found.is_empty() || at.elapsed() < Duration::from_secs(60)) {
            return found.clone();
        }
    }
    let found = ask(&exe, &["render", "--help"]).map(|h| parse_flags(&h)).unwrap_or_default();
    *cache = Some((exe, time, size, Instant::now(), found.clone()));
    found
}

/// 常駐服務 `tela serve` 支援的能力；依執行檔路徑＋修改時間＋大小快取。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ServeCaps {
    pub preview: bool,
    pub idle_unload: bool,
}

pub fn serve_caps(root: &Path) -> ServeCaps {
    type Seen = (PathBuf, SystemTime, u64, Instant, ServeCaps);
    static CACHE: Mutex<Option<Seen>> = Mutex::new(None);
    let exe = exe(root);
    let Ok(meta) = std::fs::metadata(&exe) else { return ServeCaps::default() };
    let (time, size) = (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((p, t, n, at, found)) = cache.as_ref() {
        if (p, *t, *n) == (&exe, time, size) && ((found.preview || found.idle_unload) || at.elapsed() < Duration::from_secs(60)) {
            return *found;
        }
    }
    let help = ask(&exe, &["serve", "--help"]).unwrap_or_default();
    let caps = ServeCaps {
        preview: help.contains("--preview") || flags(root).iter().any(|f| f == "--preview"),
        idle_unload: help.contains("--idle-unload-seconds"),
    };
    *cache = Some((exe, time, size, Instant::now(), caps));
    caps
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
    let list = v["assets"].as_array().ok_or("沒有可下載的 Tela 發行檔")?;
    let name=if list.iter().any(|a|a["name"]==ASSET.replace("cu128","cu134")) && recommended().url.contains("cu134"){
        ASSET.replace("cu128","cu134")
    }else{ASSET.to_owned()};
    let a = list.iter().find(|a| a["name"]==name).ok_or_else(||format!("官方 {tag} 沒有 {name}"))?;
    let sha = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).filter(|h| h.len() == 64 && h.bytes().all(|c|c.is_ascii_hexdigit())).ok_or("官方發行檔沒有附 SHA256")?;
    let url = a["browser_download_url"].as_str().filter(|u| *u == format!("https://github.com/sfumato-ai/tela/releases/download/{tag}/{name}")).ok_or("官方發行檔的網址不對")?;
    Ok(Release { tag: tag.into(), url: url.into(), size: a["size"].as_u64().ok_or("官方發行檔沒有大小")?, sha256: sha.to_ascii_lowercase() })
}

/// 該自動換新版嗎：有裝、開著自動更新、官方比較新、沒被記成不相容
pub fn should_update(s: &State, installed: bool) -> Option<Release> {
    let l = s.latest.clone()?;
    let cur = s.version.as_deref()?;
    (installed && s.auto && newer(&l.tag, cur) && !s.skip.contains(&l.tag)).then_some(l)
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
    let had_bin = bin.exists();
    let old = if had_bin { s.version.clone() } else { None };
    if bin.exists() {
        if prev.exists() {
            std::fs::remove_dir_all(&prev).map_err(|e| format!("刪掉舊的 bin.prev 失敗：{e}"))?;
        }
        crate::install_fs::rename(&bin, &prev).map_err(|e| format!("Tela 可能正在使用中，換版失敗：{e}"))?;
    }
    if let Err(e) = crate::install_fs::rename(&new, &bin) {
        if had_bin {
            crate::install_fs::rename(&prev, &bin)
                .map_err(|restore| format!("換版失敗：{e}，還原失敗：{restore}，備份在 {}", prev.display()))?;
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
        crate::install_fs::rename(&bin, &gone).map_err(|e| format!("Tela 可能正在使用中，退回失敗：{e}"))?;
    }
    if let Err(e) = crate::install_fs::rename(&prev, &bin) {
        if gone.exists() {
            crate::install_fs::rename(&gone, &bin)
                .map_err(|restore| format!("退回失敗：{e}，還原失敗：{restore}，備份在 {}", gone.display()))?;
        }
        return Err(format!("退回失敗：{e}"));
    }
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
        assert_eq!(pinned().url, format!("https://github.com/sfumato-ai/tela/releases/download/v0.6.3/{ASSET}"));
        assert_eq!(engine_for(&[json!({"driver":"579.0"})]),pinned());
        assert_eq!(engine_for(&[json!({"driver":"610.0","vendor":"amd"})]),pinned());
        let fast=engine_for(&[json!({"driver":"580.1","vendor":"nvidia"})]);
        assert!(fast.url.contains("cu134")&&fast.size>400_000_000);
        assert_ne!(fast.sha256,pinned().sha256);
        assert!(newer(PIN_TAG, MIN_TAG));
    }

    #[test]
    fn finds_models_in_comfy_and_legacy_root() {
        let base = std::env::temp_dir().join(format!("anima_tela_find_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, models) = (base.join("tela"), base.join("models"));
        let put = |p: PathBuf| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            catalog::fixture(&p, "BF16");
        };
        assert_eq!(missing(&root, &models).len(), 5);
        put(models.join("tela/diffusion_models").join(CHECKPOINT));
        put(root.join("models/text_encoders").join(TEXT));
        put(models.join("vae").join(VAES[0]));
        put(root.join("models/vae").join(VAES[1]));
        assert_eq!(missing(&root, &models), vec!["Tela 執行檔".to_string()]);
        let env = model_env(&root, &models);
        assert_eq!(env[0].1, root.join("models"), "音訊 VAE 只在另一個根，TELA_MODELS 要指過去");
        assert_eq!(env[1].1, models);
        put(models.join("vae").join(VAES[1]));
        assert_eq!(model_env(&root, &models)[0].1, models.join("tela"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn default_model_order_and_any_base_is_enough() {
        let base = tempfile::tempdir().unwrap();
        let (root, models) = (base.path().join("tela"), base.path().join("models"));
        let put = |p: PathBuf| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            catalog::fixture(&p, "BF16");
        };
        let set = |n: Option<&str>| save(&root, &State { checkpoint: n.map(Into::into), ..State::default() }).unwrap();
        assert_eq!(default_model(&root, &models), CHECKPOINT);
        assert!(missing(&root, &models).contains(&CHECKPOINT.to_string()));
        // A real upscaler is not an H3 checkpoint. Exercise content detection rather
        // than fabricating H3 tensors underneath an unrelated filename.
        let relay=models.join("tela/diffusion_models/relayvsr_x2_lightx2v_int8_convrot.safetensors");
        std::fs::create_dir_all(relay.parent().unwrap()).unwrap();
        let header=br#"{"__metadata__":{"format":"relayvsr"},"conv.weight":{"shape":[1],"dtype":"I8","data_offsets":[0,1]}}"#;
        std::fs::write(&relay,[(header.len() as u64).to_le_bytes().as_slice(),header,&[1]].concat()).unwrap();
        put(models.join("tela/diffusion_models/readme.txt"));
        assert!(installed(&root, &models).is_empty(), "放大器和雜檔不算底模");
        put(root.join("models/diffusion_models/b-int8.safetensors"));
        put(models.join("tela/diffusion_models/c.safetensors"));
        assert_eq!(installed(&root, &models), ["b-int8.safetensors", "c.safetensors"]);
        assert_eq!(default_model(&root, &models), "b-int8.safetensors", "只裝別顆也要能拍");
        assert_eq!(missing(&root, &models).len(), 4, "缺的只剩執行檔、文字編碼器、兩個 VAE");
        put(models.join("tela/diffusion_models").join(CHECKPOINT));
        assert_eq!(default_model(&root, &models), CHECKPOINT);
        set(Some("c.safetensors"));
        assert_eq!(default_model(&root, &models), "c.safetensors");
        set(Some("gone.safetensors"));
        assert_eq!(default_model(&root, &models), CHECKPOINT, "設定的檔案不在了就退回自動");
        put(models.join("diffusion_models/plain.safetensors"));
        set(Some("plain.safetensors"));
        assert_eq!(default_model(&root, &models), "plain.safetensors");
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "local, hash-verified release archives; engine startup only"]
    fn real_tela_archive_activation() {
        let dir=PathBuf::from(std::env::var_os("PAINTDECK_TEST_ARCHIVES").unwrap());
        let tmp=tempfile::tempdir().unwrap();
        let root=tmp.path().join("全新安裝 含空格");
        for driver in ["570","580"] {
            let release=engine_for(&[json!({"driver":driver})]);
            let zip=dir.join(release.url.rsplit('/').next().unwrap());
            assert_eq!(zip.metadata().unwrap().len(),release.size);
            assert_eq!(crate::setup::sha256_file(&zip).unwrap(),release.sha256);
            let state=install(&root,&zip,PIN_TAG).unwrap();
            assert!(state.verified);
            assert_eq!(version_of(&exe(&root)).as_deref(),Some(PIN_TAG));
            let render=flags(&root);
            assert!(render.iter().any(|arg|arg=="--prompt") && render.iter().any(|arg|arg=="--quant"));
            assert!(ask(&exe(&root), &["serve","--help"]).unwrap().contains("--checkpoint"));
            assert!(serve_caps(&root).idle_unload);
        }
        assert!(root.join("bin.prev").is_dir());
        rollback(&root,false).unwrap();
        assert_eq!(version_of(&exe(&root)).as_deref(),Some(PIN_TAG));
    }
    #[test]
    fn old_state_json_still_loads() {
        let s: State = serde_json::from_value(json!({"version":"v0.5.26","previous":null,"verified":false,"skip":[],"checked":1,"latest":null,"auto":false})).unwrap();
        assert!(s.checkpoint.is_none() && !s.auto && s.version.as_deref() == Some("v0.5.26"));
    }

    #[test]
    fn help_flags_only_from_render() {
        let help = "sfumato tela 0.5.26 (abi v5)\nusage: tela render [-i|--input <path>] [--prompt-neg <text>]\n                   [--size <WxH> | --width <w>]\n       tela render --request r.safetensors [--key value ...]\n       tela serve [--listen 127.0.0.1:8765]\n         [--start-free]\n       tela pull --list\nvram:  --vram-budget <auto> [--qkv-chunk <N>]\n       [--window-frames <0|n>]\nspeed: --spark [on|off]\n";
        assert_eq!(parse_flags(help), ["--input", "--prompt-neg", "--qkv-chunk", "--request", "--size", "--spark", "--vram-budget", "--width", "--window-frames"]);
        assert!(flags(Path::new("沒有這個資料夾")).is_empty());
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
