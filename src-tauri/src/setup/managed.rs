//! 更新範例和節點前先比對本機版本。27.101.6 尚未寫入管理紀錄，
//! 過渡清單取自該版 Windows 套件的 extras，並非使用者資料夾。
use super::*;
use std::collections::BTreeMap;
use std::io::Write;

const RECORD: &str = ".paintdeck-components.json";
type Digests = BTreeMap<String, String>;

/// 覆蓋授權只適用於同一份預覽，重試時不沿用。別名、Git 與連結不接受授權。
#[derive(Default)]
pub(super) struct Consent {
    pub copy: bool,
    pub approved: Digests,
}

impl Consent {
    pub fn read(body: &Value) -> Result<Self, String> {
        if body["maintain"] != true {
            return Ok(Self::default());
        }
        match body["conflicts"].as_str() {
            None | Some("keep") => Ok(Self::default()),
            Some("copy") => Ok(Self {
                copy: true,
                ..Self::default()
            }),
            Some("update") => {
                let approved: Digests = serde_json::from_value(body["approved"].clone())
                    .map_err(|_| "請重新確認要更新的本機檔案")?;
                if approved.is_empty()
                    || approved.len() > 512
                    || approved
                        .values()
                        .any(|v| v.len() != 64 || !v.bytes().all(|c| c.is_ascii_hexdigit()))
                {
                    return Err("原檔比對資料不完整，請重新確認".into());
                }
                Ok(Self {
                    copy: false,
                    approved,
                })
            }
            _ => Err("無法辨識本機修改的處理方式".into()),
        }
    }
}
#[derive(Default)]
struct Compare {
    known: Digests,
    state: Digests,
}
impl Compare {
    fn new(base: &Path) -> Self {
        let state = std::fs::read(base.join(RECORD))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let known = serde_json::from_str(include_str!("bundled_27_101_6.json"))
            .expect("內建附檔清單必須有效");
        Self { known, state }
    }
    fn matches(&self, name: &str, hash: &str) -> bool {
        self.state
            .get(name)
            .or_else(|| self.known.get(name))
            .is_some_and(|h| h == hash)
    }
}
fn source_files(src: &Path) -> impl Iterator<Item = PathBuf> {
    files_under(src).into_iter().filter(|f| {
        f.extension().is_none_or(|x| x != "pyc")
            && !f.components().any(|x| x.as_os_str() == "__pycache__")
    })
}
fn id(src: &Path, sub: &Path) -> String {
    format!(
        "{}/{}",
        src.file_name().unwrap_or_default().to_string_lossy(),
        sub.to_string_lossy().replace('\\', "/")
    )
}
fn protected(p: &Path, base: &Path) -> bool {
    p.ancestors().take_while(|x| *x != base).any(|a| {
        if a.is_symlink() {
            return true;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if a.symlink_metadata()
                .is_ok_and(|m| m.file_attributes() & 0x400 != 0)
            {
                return true;
            }
        }
        false
    })
}
pub(super) fn preview(p: &Plan, res: &Path) -> Vec<Value> {
    let root = p.comfyui();
    let extras = res.join("extras");
    let known = Compare::new(&root);
    let mut result = vec![];
    for (key, folder, dir) in BUNDLED_NODES
        .iter()
        .map(|(k, _, f)| (*k, *f, root.join("custom_nodes").join(f)))
        .chain([
            (
                "workflows",
                "workflows",
                root.join("user/default/workflows"),
            ),
            ("loras", "loras", root.join("models/loras")),
        ])
    {
        let src = extras.join(folder);
        let owned = dir.join(".git").exists();
        for f in source_files(&src) {
            let Ok(sub) = f.strip_prefix(&src) else {
                continue;
            };
            let to = dir.join(sub);
            let name = id(&src, sub);
            let mut digest = None;
            let action = if owned || protected(&to, &root) {
                "protected"
            } else if !to.exists() {
                "add"
            } else if let (Ok(old), Ok(new)) = (sha256_file(&to), sha256_file(&f)) {
                if old == new {
                    continue;
                }
                if known.matches(&name, &old) {
                    "update"
                } else if key == "loras" {
                    "protected"
                } else {
                    digest = Some(old);
                    "local"
                }
            } else {
                "protected"
            };
            result.push(json!({"key":key,"id":name,"action":action,"digest":digest}));
        }
    }
    result
}

fn put_file(from: &Path, to: &Path, replace: bool) -> Result<(), String> {
    let parent = to.parent().ok_or("無效的檔案位置")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut f = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    let mut input = std::fs::File::open(from).map_err(|e| e.to_string())?;
    std::io::copy(&mut input, &mut f).map_err(|e| e.to_string())?;
    f.flush().map_err(|e| e.to_string())?;
    if replace {
        f.persist(to)
    } else {
        f.persist_noclobber(to)
    }
    .map_err(|e| format!("無法寫入 {}：{e}", to.display()))?;
    Ok(())
}

pub(super) fn sync(
    base: &Path,
    src: &Path,
    dst: &Path,
    bak: &Path,
    add: bool,
    choice: &Consent,
) -> Result<(usize, Vec<String>, usize), String> {
    if dst.join(".git").exists() {
        return Ok((0, vec![], 1));
    }
    let record = base.join(RECORD);
    let mut compare = Compare::new(base);
    let mut backed = vec![];
    let mut saved = Vec::new();
    let mut preserved = 0;
    let mut written = 0;
    let copy_to = base
        .join("繪匣新版附檔")
        .join(chrono::Local::now().format("%Y%m%d-%H%M%S-%f").to_string());

    for f in source_files(src) {
        let Ok(sub) = f.strip_prefix(src) else {
            continue;
        };
        let to = dst.join(sub);
        let name = id(src, sub);
        if protected(&to, base) {
            preserved += 1;
            continue;
        }
        if !to.exists() && !add {
            continue;
        }
        let digest = sha256_file(&f).map_err(|e| e.to_string())?;
        let exists = to.exists();
        if exists {
            let old = sha256_file(&to).map_err(|e| e.to_string())?;
            if old == digest {
                if add && compare.state.get(&name) != Some(&old) {
                    saved.push((name, old));
                }
                continue;
            }
            let approved =
                add && !name.starts_with("loras/") && choice.approved.get(&name) == Some(&old);
            if !approved && !compare.matches(&name, &old) {
                if add && choice.copy && !name.starts_with("loras/") {
                    let copy = copy_to.join(&name);
                    if protected(&copy, base) {
                        return Err("另存位置是連結，請先確認。".into());
                    }
                    put_file(&f, &copy, false)?;
                }
                preserved += 1;
                continue;
            }
            let backup = bak.join(sub);
            if protected(&backup, base) {
                return Err("備份位置是連結，已停止更新。".into());
            }
            put_file(&to, &backup, false)?;
            if sha256_file(&backup).ok().as_ref() != Some(&old)
                || sha256_file(&to).ok().as_ref() != Some(&old)
            {
                return Err(format!("備份中檔案有變動，未更新 {}", to.display()));
            }
            backed.push(sub.to_string_lossy().replace('\\', "/"));
        }
        put_file(&f, &to, exists)?;
        written += 1;
        saved.push((name, digest));
    }
    if !saved.is_empty() {
        compare.state.extend(saved);
        let mut tmp = tempfile::NamedTempFile::new_in(base).map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut tmp, &compare.state).map_err(|e| e.to_string())?;
        tmp.persist(&record)
            .map_err(|e| format!("無法儲存附檔版本：{e}"))?;
    }
    Ok((written, backed, preserved))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keep_copy_update_and_stale_consent() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let src = root.join("extras/workflows");
        let dst = root.join("user/default/workflows");
        let file = dst.join("old.json");
        let backup = root.join("backup");
        for d in [&src, &dst] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(&file, "local").unwrap();
        std::fs::write(src.join("old.json"), "new").unwrap();
        let run = |c: &Consent| sync(root, &src, &dst, &backup, true, c).unwrap();
        assert_eq!(run(&Consent::default()).2, 1);
        assert_eq!(std::fs::read(&file).unwrap(), b"local");
        let copy = Consent::read(&json!({"maintain":true,"conflicts":"copy"})).unwrap();
        run(&copy);
        assert_eq!(std::fs::read(&file).unwrap(), b"local");
        assert!(files_under(&root.join("繪匣新版附檔"))
            .iter()
            .any(|p| std::fs::read(p).unwrap() == b"new"));
        let authorize = || {
            Consent::read(&json!({"maintain":true,"conflicts":"update","approved":{"workflows/old.json":sha256_file(&file).unwrap()}})).unwrap()
        };
        let approved = authorize();
        std::fs::write(&file, "latest").unwrap();
        assert_eq!(run(&approved).2, 1);
        assert_eq!(std::fs::read(&file).unwrap(), b"latest");
        assert_eq!(run(&authorize()).0, 1);
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        assert_eq!(std::fs::read(backup.join("old.json")).unwrap(), b"latest");
        std::fs::create_dir(dst.join(".git")).unwrap();
        std::fs::write(src.join("old.json"), "ignored").unwrap();
        assert_eq!(run(&authorize()).2, 1);
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
    }
}
