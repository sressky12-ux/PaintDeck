use super::*;
use std::fs;

fn digest(name: &str) -> Option<&'static str> {
    match name {
        "llama-b13171-bin-win-cuda-12.4-x64.zip" => {
            Some("eeb76673d161f9711eccc069628d922ed2e21447f9204908a8b51c48bf07207b")
        }
        "cudart-llama-bin-win-cuda-12.4-x64.zip" => {
            Some("8c79a9b226de4b3cacfd1f83d24f962d0773be79f1e7b75c6af4ded7e32ae1d6")
        }
        "llama-b13171-bin-win-vulkan-x64.zip" => {
            Some("71436f810fce3195ce5f90603184cc14da31f5401c60d1624ef8c723ff74a0cd")
        }
        "llama-b13171-bin-ubuntu-cuda-12.8-x64.tar.gz" => {
            Some("cf3216ad10c759152cefae78fd99ed06c3463a0fbe0ca90d03acf237cf666742")
        }
        "cudart-llama-b13171-bin-ubuntu-cuda-12.8-x64.tar.gz" => {
            Some("ae71fc04fd352174d58f64280ffec8fef0b082e78abab54cf32b711581878699")
        }
        "llama-b13171-bin-ubuntu-vulkan-x64.tar.gz" => {
            Some("40233e459624654c2d05cc4e43df51c3072be4ac255e3d83e69380fe1a2708b0")
        }
        _ => None,
    }
}

pub(super) fn check_binary(dir: &Path) -> Result<(), String> {
    let build = probe_build(dir)?;
    if build < LLAMA_MIN_BUILD {
        return Err(format!(
            "引擎未通過啟動測試（b{build}，至少需要 b{LLAMA_MIN_BUILD}）"
        ));
    }
    Ok(())
}

// 同一磁碟先驗收再換資料夾。保留舊檔，包括使用者自行加裝的 DLL。
fn exchange(
    bin: &Path,
    stage: &Path,
    backup: &Path,
    verify: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let old = bin.try_exists().map_err(|e| e.to_string())?;
    if old {
        crate::install_fs::rename(bin, backup).map_err(|e| format!("請先停止使用本機 AI。舊引擎仍在原處：{e}"))?;
    }
    let rollback = |reason: String| {
        if old {
            if let Err(e) = crate::install_fs::rename(backup, bin) {
                return format!("{reason}。回復失敗：{e}，原檔保留在 {}", backup.display());
            }
        }
        reason
    };
    crate::install_fs::rename(stage, bin).map_err(|e| rollback(e.to_string()))?;
    if let Err(e) = verify(bin) {
        crate::install_fs::rename(bin, stage)
            .map_err(|err| format!("{e}。無法移開新版：{err}，備份位置 {}", backup.display()))?;
        return Err(rollback(e));
    }
    Ok(())
}

pub(super) fn activate(files: &[PathBuf], bin: &Path, cancel: &AtomicBool) -> Result<(), String> {
    for file in files {
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let expected = digest(name).ok_or_else(|| format!("引擎清單缺少 {name} 的 SHA-256"))?;
        if sha256_file(file).map_err(|e| e.to_string())? != expected {
            fs::remove_file(file).map_err(|e| format!("{name} 驗證失敗，無法清除損壞的快取：{e}"))?;
            return Err(format!("{name} 驗證失敗，下次只補下載損壞的檔案，未變更原引擎"));
        }
    }
    let id = rand::random::<u64>();
    let stage = bin.with_file_name(format!("bin-staging-{id}"));
    let backup = bin.with_file_name(format!("bin-backup-{id}"));
    fs::create_dir_all(bin.parent().ok_or("引擎路徑無效")?).map_err(|e| e.to_string())?;
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let r = (|| {
        unpack_all(files, &stage)?;
        check_binary(&stage)?;
        if cancel.load(Ordering::SeqCst) {
            return Err("已取消更新".into());
        }
        exchange(bin, &stage, &backup, check_binary)
    })();
    if r.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    r
}

pub(super) async fn report(State(s): S) -> Response {
    let Some(c) = s.config().filter(|c| c.problem().is_none()) else {
        return bad("請先完成初次安裝");
    };
    let result = tokio::task::spawn_blocking(move || {
        let p = Plan { data_root: c.data_root, comfy_dir: c.comfy_dir, opt: PyOpt::prefs() };
        let variant = gpu::current_plan().variant;
        let extra = crate::model_dirs::load(&p.data_root.join("data"));
        let packs = pack_view(&s.res, &p, &extra, variant);
        let bin = p.node().join("bin");
        let build = if bin.join(crate::paths::exe("llama-server")).is_file() { llama_build(&bin) } else { 0 };
        let download: u64 = llama_files(variant).iter().map(|v| v.1).sum();
        let version = comfy_version(&p.comfy_dir);
        json!({"packs":packs,"llama":p.llama_ok(variant),"build":build,"minimum":LLAMA_MIN_BUILD,
            "download":download,"variant":variant,"comfy":version,"old":comfy_too_old(version.as_deref()),
            "tagger":tagger_ok(&p.tagger()),"external":gpu::prefs().external})
    }).await;
    match result {
        Ok(v) => reply(v),
        Err(_) => bad("無法完成環境檢查"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires an installed PaintDeck and resource directory"]
    async fn check_installed_health_report() {
        let config = PathBuf::from(std::env::var_os("PAINTDECK_TEST_CONFIG").unwrap());
        let resources = PathBuf::from(std::env::var_os("PAINTDECK_TEST_RES").unwrap());
        let service = Setup::new(&config, &resources);
        let response = report(State(service)).await;
        assert!(response.status().is_success());
        let body = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
            .await
            .unwrap();
        let r: Value = serde_json::from_slice(&body).unwrap();
        assert!(r["packs"].as_array().is_some_and(|v| !v.is_empty()));
        assert!(r["minimum"] == LLAMA_MIN_BUILD);
        if let Some(path) = std::env::var_os("PAINTDECK_TEST_REPORT") {
            fs::write(path, body).unwrap();
        }
    }
    #[test]
    fn probe_retries_only_transient_failures() {
        let deadline=Instant::now()+std::time::Duration::from_secs(4);
        let mut calls=0;
        let got=probe_retries(||{
            calls+=1;
            if calls==1 { Err(ProbeError::Busy("sharing violation".into())) } else { Ok(13171) }
        },deadline);
        assert_eq!(got,Ok(13171));
        assert_eq!(calls,2);
        let fail=probe_retries(||{calls+=1;Err(ProbeError::Stop("DLL".into()))},deadline);
        assert_eq!(fail.unwrap_err(),"DLL");
        assert_eq!(calls,3);
    }
    #[test]
    fn stale_cache_cannot_resurrect_missing_executable(){
        let tmp=tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(LLAMA_BUILD_FILE),"13171").unwrap();
        assert_eq!(llama_build(tmp.path()),0);
        assert!(check_binary(tmp.path()).unwrap_err().contains("找不到"));
    }
    #[test]
    fn all_bundles_have_pinned_hashes() {
        for (url, _) in LLAMA
            .iter()
            .chain(LLAMA_VULKAN)
            .chain(LLAMA_LINUX)
            .chain(LLAMA_LINUX_VULKAN)
        {
            assert_eq!(digest(basename(url)).unwrap().len(), 64);
        }
    }
    #[test]
    #[cfg(windows)]
    #[ignore = "requires local CUDA release archives in PAINTDECK_TEST_ARCHIVES"]
    fn verify_real_archive() {
        let source = PathBuf::from(std::env::var_os("PAINTDECK_TEST_ARCHIVES").unwrap());
        let bin = std::env::temp_dir()
            .join(format!("paintdeck-test-{}", rand::random::<u64>()))
            .join("bin");
        let files = LLAMA
            .iter()
            .map(|(url, _)| source.join(basename(url)))
            .collect::<Vec<_>>();
        activate(&files, &bin, &AtomicBool::new(false)).unwrap();
        assert_eq!(probe_llama(&bin), LLAMA_BUILD);
        fs::write(bin.join(LLAMA_BUILD_FILE),"0").unwrap();
        assert_eq!(llama_build(&bin), LLAMA_BUILD);
        for _ in 0..2 {
            activate(&files,&bin,&AtomicBool::new(false)).unwrap();
            assert_eq!(probe_llama(&bin),LLAMA_BUILD);
        }
        fs::remove_dir_all(bin.parent().unwrap()).unwrap();
    }
    #[test]
    #[cfg(windows)]
    #[ignore = "requires hash-verified Vulkan package"]
    fn real_vulkan_and_busy_archive() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir=PathBuf::from(std::env::var_os("PAINTDECK_TEST_ARCHIVES").unwrap());
        let temp=tempfile::tempdir().unwrap();
        let file=dir.join(basename(LLAMA_VULKAN[0].0));
        let package=temp.path().join(file.file_name().unwrap());
        std::fs::copy(file,&package).unwrap();
        let bin=temp.path().join("本機助手 with space/bin");
        activate(std::slice::from_ref(&package),&bin,&AtomicBool::new(false)).unwrap();
        assert_eq!(probe_llama(&bin),LLAMA_BUILD);
        let held=fs::OpenOptions::new().read(true).share_mode(0).open(&package).unwrap();
        let release=std::thread::spawn(move||{
            std::thread::sleep(std::time::Duration::from_millis(320));drop(held);
        });
        let recovered=temp.path().join("retry");
        unpack_all(&[package],&recovered).unwrap();
        release.join().unwrap();
        assert_eq!(probe_llama(&recovered),LLAMA_BUILD);
    }
    #[test]
    fn bad_hash_only_discards_the_bad_archive() {
        let root = tempfile::tempdir().unwrap();
        let bad = root.path().join("llama-b13171-bin-win-cuda-12.4-x64.zip");
        let other = root.path().join("cudart-llama-bin-win-cuda-12.4-x64.zip");
        fs::write(&bad, b"broken").unwrap();
        fs::write(&other, b"unrelated").unwrap();
        assert!(activate(&[bad.clone(), other.clone()], &root.path().join("bin"), &AtomicBool::new(false)).is_err());
        assert!(!bad.exists());
        assert!(other.is_file());
    }

    #[test]
    fn activation_restores_old_binary_on_failure() {
        let root = std::env::temp_dir().join(format!("paintdeck-swap-{}", rand::random::<u64>()));
        let (bin, stage, backup) = (root.join("bin"), root.join("stage"), root.join("old"));
        for dir in [&bin, &stage] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(bin.join("old"), "before").unwrap();
        fs::write(stage.join("new"), "after").unwrap();
        assert!(exchange(&bin, &stage, &backup, |_| Err("failure".into())).is_err());
        assert!(bin.join("old").exists() && stage.join("new").exists());
        exchange(&bin, &stage, &backup, |_| Ok(())).unwrap();
        assert!(bin.join("new").exists() && backup.join("old").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
