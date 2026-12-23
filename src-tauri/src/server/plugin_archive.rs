//! 不依賴 Git 的安裝路徑。版本、大小、摘要均來自出貨清單，不採用網頁送來的網址。
use serde::Deserialize;
use std::{fs, io::Read, path::Path, time::Duration};
#[derive(Deserialize)]
struct Pin {
    repo: String,
    commit: String,
    sha: String,
    size: u64,
    subdir: Option<String>,
}
fn lookup(repo: &str, commit: &str) -> Result<Pin, String> {
    let pins: Vec<Pin> =
        serde_json::from_str(include_str!("plugin-pins.json")).map_err(|e| e.to_string())?;
    pins.into_iter()
        .find(|p| p.repo == repo && p.commit == commit)
        .ok_or_else(|| "此版本沒有已驗證的免 Git 安裝包".to_string())
}
pub(super) fn version(dir: &Path) -> Option<String> {
    if !dir.join("__init__.py").is_file() {
        return None;
    }
    fs::read_to_string(dir.join(".paintdeck-version")).ok()
}
fn deploy(pin: &Pin, file: &Path, dest: &Path) -> Result<(), String> {
    if fs::metadata(file).map_err(|e| e.to_string())?.len() != pin.size
        || crate::setup::sha256_file(file).map_err(|e| e.to_string())? != pin.sha
    {
        return Err("外掛壓縮檔與繪匣核對的版本不符，沒有安裝".into());
    }
    let parent = dest.parent().ok_or("沒有外掛目錄")?;
    let stage = tempfile::Builder::new()
        .suffix(".disabled")
        .tempdir_in(parent)
        .map_err(|e| e.to_string())?;
    crate::setup::unpack_all(&[file.to_owned()], stage.path())?;
    let name = pin.repo.rsplit('/').next().ok_or("缺少套件名稱")?;
    let src = stage.path().join(format!("{name}-{}", pin.commit));
    let src = match pin.subdir.as_deref() {
        Some("vendor_selflift") => src.join("vendor_selflift"),
        None => src,
        _ => return Err("未知的外掛子目錄".into()),
    };
    if !src.join("__init__.py").is_file() {
        return Err("壓縮檔缺少外掛入口".into());
    }
    fs::write(src.join(".paintdeck-version"), &pin.commit).map_err(|e| e.to_string())?;
    if dest.exists() {
        return Err("已有同名外掛，未覆寫".into());
    }
    fs::rename(src, dest).map_err(|e| e.to_string())
}
pub(super) fn install(dest: &Path, repo: &str, commit: &str) -> Result<bool, String> {
    let pin = lookup(repo, commit)?;
    let slug = pin
        .repo
        .strip_prefix("https://github.com/")
        .ok_or("外掛來源不符")?;
    let address = format!("https://codeload.github.com/{slug}/zip/{commit}");
    let client = reqwest::blocking::Client::builder()
        .proxy(crate::net::proxy())
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(240))
        .build()
        .map_err(|e| e.to_string())?;
    let mut input = client
        .get(address)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .take(pin.size + 1);
    let mut file = tempfile::Builder::new()
        .suffix(".zip")
        .tempfile()
        .map_err(|e| e.to_string())?;
    std::io::copy(&mut input, file.as_file_mut()).map_err(|e| e.to_string())?;
    deploy(&pin, file.path(), dest)?;
    Ok(true)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_matches_plugins() {
        use super::super::{
            api_booru,
            api_plugins::{ARTIST_MIXER, GGUF, H3HQ, SELFLIFT, STEPPE},
            api_wardrobe,
        };
        for (repo, commit) in [
            (STEPPE.repo, STEPPE.commit),
            (GGUF.repo, GGUF.commit),
            (SELFLIFT.repo, SELFLIFT.commit),
            (H3HQ.repo, H3HQ.commit),
            (ARTIST_MIXER.repo, ARTIST_MIXER.commit),
            (api_booru::REPO, api_booru::COMMIT),
            (api_wardrobe::REPO, api_wardrobe::COMMIT),
            (crate::refmod::REPO, crate::refmod::COMMIT),
        ] {
            let p = lookup(repo, commit).unwrap();
            assert!(p.size > 0 && p.sha.len() == 64)
        }
        assert!(lookup(STEPPE.repo, "unlisted").is_err());
    }
    #[test]
    #[ignore = "需要已下載的八份原始 ZIP"]
    fn offline_archives() {
        let base = std::path::PathBuf::from(std::env::var_os("PD_TEST_ZIPS").unwrap());
        let root = tempfile::tempdir().unwrap();
        for p in serde_json::from_str::<Vec<Pin>>(include_str!("plugin-pins.json")).unwrap() {
            let file = base.join(format!("{}.zip", p.commit));
            let dest = root.path().join(&p.commit);
            deploy(&p, &file, &dest).unwrap();
            assert_eq!(version(&dest), Some(p.commit.clone()));
            assert!(deploy(&p, &file, &dest).is_err());
            let bad = root.path().join("broken.zip");
            fs::write(&bad, b"partial").unwrap();
            assert!(deploy(&p, &bad, &root.path().join("other")).is_err());
        }
    }
}
