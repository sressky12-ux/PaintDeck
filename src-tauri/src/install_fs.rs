use std::{io, path::Path, time::Duration};

// Windows can still hold a just-probed executable or a newly closed download.
pub(crate) const DELAYS: [u64; 6] = [80, 150, 300, 600, 1200, 1800];

pub(crate) fn transient(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

pub(crate) fn rename(src: impl AsRef<Path>, dst: impl AsRef<Path>) -> io::Result<()> {
    for ms in DELAYS {
        match std::fs::rename(&src, &dst) {
            Err(e) if transient(&e) => std::thread::sleep(Duration::from_millis(ms)),
            other => return other,
        }
    }
    std::fs::rename(src, dst)
}

pub(crate) async fn publish(src: impl AsRef<Path>, dst: impl AsRef<Path>) -> io::Result<()> {
    for ms in DELAYS {
        match tokio::fs::rename(&src, &dst).await {
            Err(e) if transient(&e) => tokio::time::sleep(Duration::from_millis(ms)).await,
            other => return other,
        }
    }
    tokio::fs::rename(src, dst).await
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[tokio::test]
    async fn locked_download_and_probed_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let stage = tmp.path().join("stage");
        std::fs::create_dir(&stage).unwrap();
        let part = stage.join("file.part");
        std::fs::write(&part, b"ok").unwrap();
        let lock = |path: &Path| {
            let f = std::fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(180));
                drop(f);
            })
        };
        let exe = stage.join("probe.exe");
        let held = lock(&part);
        publish(&part, &exe).await.unwrap();
        held.join().unwrap();
        let held = lock(&exe);
        let bin = tmp.path().join("bin");
        rename(&stage, &bin).unwrap();
        held.join().unwrap();
        assert_eq!(std::fs::read(bin.join("probe.exe")).unwrap(), b"ok");
        assert!(!transient(&io::Error::from_raw_os_error(2)));
    }
}
