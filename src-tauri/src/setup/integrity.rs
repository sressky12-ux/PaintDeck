//! 快速清點只讀 metadata；完整檢查及安裝複檢使用清單的 SHA-256。
//! 快取僅限本次程式，同一實體路徑、大小與修改時間。手動檢查一律重讀。
use super::download::Cancelled;
use super::*;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, io::Read, sync::LazyLock, time::SystemTime};

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    path: PathBuf,
    len: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
}

fn stamp(path: &Path) -> std::io::Result<Stamp> {
    let path = path.canonicalize()?;
    let m = path.metadata()?;
    Ok(Stamp {
        path,
        len: m.len(),
        modified: m.modified()?,
        created: m.created().ok(),
    })
}

static CACHE: LazyLock<Mutex<HashMap<PathBuf, (Stamp, String)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn cached(key: &Stamp) -> Option<String> {
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key.path)
        .filter(|(s, _)| s == key)
        .map(|(_, v)| v.clone())
}

fn save(s: Stamp, value: &str) {
    let mut map = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if map.len() >= 1024 {
        map.clear();
    }
    map.insert(s.path.clone(), (s, value.to_ascii_lowercase()));
}

pub(super) fn remember(path: &Path, sha: &str) {
    if let Ok(s) = stamp(path) {
        save(s, sha);
    }
}

pub(crate) fn candidate(path: &Path, size: u64, sha: Option<&str>) -> bool {
    if !path
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == size)
    {
        return false;
    }
    let Some(want) = sha else { return true };
    stamp(path)
        .ok()
        .and_then(|s| cached(&s))
        .is_none_or(|got| got.eq_ignore_ascii_case(want))
}

pub(crate) async fn check(
    path: &Path,
    expected: &str,
    cancel: &Arc<AtomicBool>,
    force: bool,
) -> Result<(), String> {
    let (p, stop) = (path.to_owned(), cancel.clone());
    let got = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let read_error = |e: std::io::Error| format!("無法讀取 {}：{e}", p.display());
        let before = stamp(&p).map_err(read_error)?;
        if let Some(hash) = (!force).then(|| cached(&before)).flatten() {
            return Ok(hash);
        }
        let mut file = std::fs::File::open(&p).map_err(read_error)?;
        let mut buf = vec![0; 2 * 1024 * 1024];
        let mut hash = Sha256::new();
        loop {
            if stop.load(Ordering::SeqCst) {
                return Err("已停止檢查".into());
            }
            let n = file.read(&mut buf).map_err(read_error)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
        }
        if stamp(&p).map_err(read_error)? != before {
            return Err("檢查途中檔案有變動，請重新檢查".into());
        }
        let got = format!("{:x}", hash.finalize());
        save(before, &got);
        Ok(got)
    })
    .await
    .map_err(|e| e.to_string())??;
    if !got.eq_ignore_ascii_case(expected) {
        return Err(format!(
            "內容與清單不同，已保留原檔。請先移開 {}，再補裝。SHA-256 預期 {expected}，實際 {got}",
            path.display()
        ));
    }
    Ok(())
}

impl Setup {
    /// 完整檢查只讀本機。安裝結束也驗一次選到的舊檔，不把檔名與檔案大小當成驗收。
    pub(super) async fn verify_installed(
        &self,
        plan: &Plan,
        selected: Option<&[String]>,
    ) -> Result<(), Cancelled> {
        let models = plan.models();
        let extra = crate::model_dirs::load(&plan.data_root.join("data"));
        let mut work = Vec::new();
        for (m, path) in detect::locate_models(&self.res, &models, "full", &extra) {
            if selected.is_some_and(|ids| !ids.iter().any(|id| in_pack(&m.rel, id))) {
                continue;
            }
            if let Some(p) = path {
                work.push((m.rel, p, m.size, m.sha256));
            }
        }
        if selected.is_none_or(|ids| ids.iter().any(|id| id == "tagger")) {
            for &(file, size, sha) in TAGGER_FILES {
                let p = plan.tagger().join(file);
                if p.is_file() {
                    work.push((format!("tagger/{file}"), p, size, Some(sha.to_string())));
                }
            }
        }
        let total = work.len();
        for (i, (rel, path, size, want)) in work.into_iter().enumerate() {
            self.check_cancel()?;
            let key = format!("verify/{rel}");
            self.add_item(&key, &rel, 0);
            self.set_status(&key, "run", None);
            self.with(|p| {
                p.phase = format!(
                    "核對內容 {}/{} · {}",
                    i + 1,
                    total,
                    path.file_name().unwrap_or_default().to_string_lossy()
                )
            });
            let result = match (path.metadata(), want) {
                (Err(e), _) => Err(format!("無法讀取 {}：{e}", path.display())),
                (Ok(m), _) if m.len() != size => Err(format!(
                    "大小不同，請先移開 {} 再補裝。原檔已保留。",
                    path.display()
                )),
                (_, Some(sha)) => check(&path, &sha, &self.cancel, selected.is_none()).await,
                _ => Err("清單沒有指紋，無法驗證".into()),
            };
            self.check_cancel()?;
            match result {
                Ok(()) => self.set_status(&key, "verified", None),
                Err(e) => {
                    self.set_status(&key, "error", Some(e.clone()));
                    self.item(&key, |it| {
                        it.insert("file".into(), json!(path));
                        it.insert("rel".into(), json!(rel));
                    });
                    if let Some(file) = Restore::prepare(&self.res, plan, &rel, &path) {
                        self.item(&key, |it| {
                            it.insert("restore_bytes".into(), json!(file.size));
                        });
                        self.with(|p| p.restore.push(file));
                    }
                    self.problem(format!("{rel}：{e}"));
                }
            }
        }
        Ok(())
    }
}

// 一次只修復使用者剛確認的本機清單檔。外接、別名、連結、版本已變的檔一律留給使用者處理。
#[derive(Clone)]
pub(super) struct Restore {
    pub rel: String,
    stamp: Stamp,
    url: String,
    sha: String,
    pub size: u64,
    dest: PathBuf,
}
impl Restore {
    fn target(plan: &Plan, rel: &str) -> PathBuf {
        if let Some(name) = rel.strip_prefix("tagger/") {
            plan.tagger().join(name)
        } else {
            detect::rel_path(&plan.models(), rel)
        }
    }
    fn prepare(res: &Path, plan: &Plan, rel: &str, path: &Path) -> Option<Self> {
        let dest = Self::target(plan, rel);
        if path != dest || path.ancestors().any(Path::is_symlink) {
            return None;
        }
        let (size, url, sha) = if let Some(name) = rel.strip_prefix("tagger/") {
            let &(_, n, h) = TAGGER_FILES.iter().find(|(f, _, _)| *f == name)?;
            (n, format!("{TAGGER}{name}"), h.to_owned())
        } else {
            let (n, url, sha) = listed_file(res, rel)?;
            (n, url, sha?)
        };
        let stamp = stamp(path).ok()?;
        if stamp.len == size && cached(&stamp).is_none_or(|got| got.eq_ignore_ascii_case(&sha)) {
            return None;
        }
        Some(Self {
            rel: rel.into(),
            stamp,
            url,
            sha,
            size,
            dest,
        })
    }
    pub(super) fn valid(&self, plan: &Plan) -> bool {
        self.dest == Self::target(plan, &self.rel)
            && !self.dest.ancestors().any(Path::is_symlink)
            && stamp(&self.dest).is_ok_and(|s| s == self.stamp)
    }
    async fn replace(&self, setup: &Setup, plan: &Plan, key: &str) -> Result<PathBuf, String> {
        let original = &self.dest;
        let side = |suffix: &str| {
            original.with_file_name(format!(
                "{}.{}",
                original.file_name().unwrap_or_default().to_string_lossy(),
                suffix
            ))
        };
        let stage = side("paintdeck-restore");
        if stage.is_symlink() || side("paintdeck-restore.part").is_symlink() {
            return Err("暫存位置是連結，原檔不變".into());
        }
        setup
            .fetch_checked(
                key,
                &self.url,
                &stage,
                Some(self.size),
                Some(&self.sha),
                &plan.data_root,
            )
            .await?;
        check(&stage, &self.sha, &setup.cancel, true).await?;
        if !self.valid(plan) || setup.cancel.load(Ordering::SeqCst) {
            return Err("檢查後檔案已有變動或修復被取消，原檔不變。請重新檢查。".into());
        }
        let backup = side(&format!(
            "{}.bak",
            chrono::Local::now().format("%Y%m%d-%H%M%S-%f")
        ));
        // 先為原檔建立不覆寫的同磁碟備份；不支援硬連結的磁碟寧可不換。
        std::fs::hard_link(original, &backup)
            .map_err(|e| format!("無法保留原檔，已停止替換：{e}。請手動移開原檔再補裝。"))?;
        crate::install_fs::publish(&stage, original)
            .await
            .map_err(|e| format!("替換未完成，原檔已保存在 {}：{e}", backup.display()))?;
        remember(original, &self.sha);
        Ok(backup)
    }
}

impl Setup {
    pub(super) async fn restore_one(&self, plan: &Plan, file: Restore) -> Result<(), Cancelled> {
        self.phase("正在下載並核對修復副本");
        let key = format!("model/{}", file.rel);
        self.add_item(&key, &file.rel, file.size);
        let result = file.replace(self, plan, &key).await;
        self.check_cancel()?;
        match result {
            Ok(backup) => {
                self.set_status(&key, "verified", None);
                self.item(&key, |item| {
                    item.insert("backup".to_string(), json!(backup));
                });
                self.say(format!(
                    "已修復 {}，原檔保留在 {}",
                    file.rel,
                    backup.display()
                ));
            }
            Err(e) => {
                self.set_status(&key, "error", Some(e.clone()));
                self.problem(e);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    #[tokio::test]
    async fn deep_check_is_read_only_and_never_accepts_same_length_damage() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("file");
        let stop = Arc::new(AtomicBool::new(false));
        std::fs::write(&p, b"bad").unwrap();
        remember(&p, ABC);
        assert!(check(&p, ABC, &stop, true)
            .await
            .unwrap_err()
            .contains("SHA-256"));
        assert!(!candidate(&p, 3, Some(ABC)));
        assert_eq!(std::fs::read(&p).unwrap(), b"bad");
        std::fs::write(&p, b"abc").unwrap();
        check(&p, ABC, &stop, true).await.unwrap();
        assert!(candidate(&p, 3, Some(ABC)));
        stop.store(true, Ordering::SeqCst);
        assert!(check(&p, ABC, &stop, true)
            .await
            .unwrap_err()
            .contains("停止"));
    }
}
