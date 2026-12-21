//! Velopack Windows CLI adapter. Only a signed, version-bound index may select packages.
//! Network requests follow PaintDeck's proxy. Never feed an unsigned URL to Update.exe.
use super::{newer, Service, CHANNEL};
use base64::{engine::general_purpose::STANDARD, Engine};
use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

type Result<T> = std::result::Result<T, String>;
const PKG: &str = "PaintDeck";
const CACHE: &str = "paintdeck-packages";
const INVALID: &str = "更新包簽章、頻道或版本不符，已停止更新";
const BAD: &str = "更新包內容不完整，已保留原版";
const DISK: &str = "無法寫入更新檔，請確認磁碟空間與資料夾權限";
const MAX: u64 = 512 * 1024 * 1024;
fn native(root: &Path) -> Command {
    let mut cmd = Command::new(root.join("Update.exe"));
    cmd.current_dir(root).creation_flags(0x08000000);
    cmd
}
fn app_root(exe: &Path) -> Option<&Path> {
    let dir = exe.parent()?;
    let root = dir.parent()?;
    (dir.file_name()? == "current"
        && dir.join("sq.version").is_file()
        && root.join(".paintdeck-managed").is_file())
    .then_some(root)
}
fn root() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| app_root(&p).map(Path::to_owned))
}
fn channel_id() -> &'static str {
    if CHANNEL == "public" {
        PKG
    } else {
        "PaintDeckPrivate"
    }
}
fn healthy(r: &Path) -> bool {
    r.join("Update.exe").is_file()
        && r.join("anima-app.exe").is_file()
        && r.join(".portable").is_file()
        && fs::read_to_string(r.join(".paintdeck-managed")).is_ok_and(|s| s.trim() == channel_id())
}
pub(super) fn describe(view: &mut Value) {
    let Some(r) = root() else { return };
    view["engine"] = json!("Velopack");
    view["install_dir"] = json!(r);
    if !healthy(&r) {
        view["update_blocked"] = json!(true);
        view["update_warning"] = json!("獨立更新器不完整，請用完整安裝檔修復。");
    } else if let Ok(v) = fs::read_to_string(r.join(CACHE).join("expected")) {
        if v.trim() != env!("CARGO_PKG_VERSION") {
            view["update_warning"] = json!(format!(
                "上次預期啟動 {}，目前版本不同。請檢查啟動位置或重試更新。",
                v.trim()
            ));
        }
    }
}

/// A successful desktop startup confirms the transaction. Keep only the active base for the next delta.
pub(super) fn cleanup() {
    if let Some(r) = root().filter(|r| healthy(r)) {
        legacy(&r);
        confirm(&r, env!("CARGO_PKG_VERSION"), channel_id());
    }
}
fn confirm(r: &Path, current: &str, id: &str) {
    let cache = r.join(CACHE);
    let pending = cache.join("expected");
    if fs::read_to_string(&pending).is_ok_and(|v| v.trim() != current) {
        return;
    }
    let _ = fs::remove_file(pending);
    if let Ok(list) = fs::read_dir(&cache) {
        for ent in list.flatten() {
            let name = ent.file_name();
            let Some(s) = name
                .to_str()
                .and_then(|s| s.strip_prefix(id))
                .and_then(|s| s.strip_prefix('-'))
            else {
                continue;
            };
            let Some(ver) = s.strip_suffix("-full.nupkg") else {
                continue;
            };
            if newer(ver, current) {
                let _ = fs::remove_file(ent.path());
            }
        }
    }
}
#[derive(Deserialize)]
struct FileInfo {
    size: u64,
    sha256: String,
}
#[derive(Deserialize)]
struct Delta {
    from: String,
    #[serde(flatten)]
    file: FileInfo,
}
#[derive(Deserialize)]
struct Index {
    version: String,
    id: String,
    full: FileInfo,
    tree: String,
    delta: Option<Delta>,
}
fn decode(s: &str) -> Result<String> {
    String::from_utf8(STANDARD.decode(s.trim()).map_err(|_| INVALID)?).map_err(|_| INVALID.into())
}
fn signed(v: &Value, version: &str, key: &str) -> Result<Index> {
    let text = v["index"].as_str().ok_or(INVALID)?;
    let sig = Signature::decode(&decode(v["signature"].as_str().ok_or(INVALID)?)?)
        .map_err(|_| INVALID)?;
    let pk = PublicKey::decode(&decode(key)?).map_err(|_| INVALID)?;
    pk.verify(text.as_bytes(), &sig, true)
        .map_err(|_| INVALID)?;
    let ix: Index = serde_json::from_str(text).map_err(|_| INVALID)?;
    if !sig
        .trusted_comment()
        .split('\t')
        .any(|t| t == format!("version:{version}"))
        || ix.version != version
        || ix.id != PKG
        || semver::Version::parse(version).is_err()
    {
        return Err(INVALID.into());
    }
    Ok(ix)
}
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn tree(path: &Path) -> Result<String> {
    // Velopack recompresses the patched ZIP. Bind names and uncompressed content, not ZIP timestamps.
    let f = fs::File::open(path).map_err(|_| BAD)?;
    let mut z = zip::ZipArchive::new(f).map_err(|_| BAD)?;
    let mut files = BTreeMap::new();
    let mut size = 0u64;
    for n in 0..z.len() {
        let mut entry = z.by_index(n).map_err(|_| BAD)?;
        let name = entry.name().map_err(|_| BAD)?.into_owned();
        if entry.enclosed_name().is_none()
            || name.contains(['\\', '\n', '\r', ':'])
            || entry.is_symlink()
        {
            return Err(BAD.into());
        }
        if entry.is_dir() {
            continue;
        }
        let mut h = Sha256::new();
        size += io::copy(&mut entry.by_ref().take(MAX - size + 1), &mut h).map_err(|_| BAD)?;
        if size > MAX || files.insert(name, format!("{:x}", h.finalize())).is_some() {
            return Err(BAD.into());
        }
    }
    let mut h = Sha256::new();
    for (name, hash) in files {
        h.update(format!("{hash}  {name}\n"));
    }
    Ok(format!("{:x}", h.finalize()))
}
fn asset(ver: &str, kind: &str) -> String {
    format!("{PKG}-{ver}-{kind}.nupkg")
}
fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("partial");
    let mut f = fs::File::create(&tmp).map_err(|_| DISK)?;
    f.write_all(bytes)
        .and_then(|_| f.sync_all())
        .map_err(|_| DISK)?;
    drop(f);
    crate::install_fs::rename(tmp, path).map_err(|_| DISK.into())
}
async fn fetch(s: &Service, version: &str, kind: &str, spec: &FileInfo) -> Result<Vec<u8>> {
    let err = "下載更新失敗，請稍後重試";
    if spec.size == 0 || spec.size > MAX {
        return Err(INVALID.into());
    }
    let url = format!(
        "https://github.com/sressky12-ux/PaintDeck/releases/download/v{version}/{}",
        asset(version, kind)
    );
    let c = reqwest::Client::builder()
        .no_proxy()
        .proxy(crate::net::proxy())
        .https_only(true)
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(90))
        .build()
        .map_err(|_| err)?;
    let mut res = c
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| err)?;
    {
        let mut st = s.status.lock().unwrap_or_else(|e| e.into_inner());
        st.done = 0;
        st.total = Some(spec.size);
    }
    let mut data = Vec::with_capacity(spec.size as usize);
    while let Some(chunk) = res.chunk().await.map_err(|_| err)? {
        if (data.len() + chunk.len()) as u64 > spec.size {
            return Err(BAD.into());
        }
        data.extend_from_slice(&chunk);
        s.status.lock().unwrap_or_else(|e| e.into_inner()).done = data.len() as u64;
    }
    if data.len() as u64 != spec.size || sha(&data) != spec.sha256 {
        return Err(BAD.into());
    }
    Ok(data)
}

/// Build the first delta base from installed files and the small ZIP metadata shipped by the bridge.
/// This avoids bundling a second complete copy of the app in the installer.
fn seed(r: &Path, base: &Path) -> Result<()> {
    if base.is_file() {
        return Ok(());
    }
    let meta = r.join(CACHE).join("seed.json");
    let list: BTreeMap<String, String> =
        serde_json::from_slice(&fs::read(meta).map_err(|_| BAD)?).map_err(|_| BAD)?;
    let tmp = base.with_extension("partial");
    let mut z = zip::ZipWriter::new(fs::File::create(&tmp).map_err(|_| DISK)?);
    for (name, value) in list {
        if name.contains(['\\', ':']) || name.split('/').any(|p| p == ".." || p.is_empty()) {
            return Err(BAD.into());
        }
        z.start_file(
            &name,
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .map_err(|_| DISK)?;
        if let Some(file) = name.strip_prefix("lib/app/") {
            let path = match file {
                "Squirrel.exe" => r.join("Update.exe"),
                "anima-app_ExecutionStub.exe" => r.join("anima-app.exe"),
                _ => r.join("current").join(file),
            };
            io::copy(&mut fs::File::open(path).map_err(|_| BAD)?, &mut z).map_err(|_| DISK)?;
        } else {
            z.write_all(&STANDARD.decode(value).map_err(|_| BAD)?)
                .map_err(|_| DISK)?;
        }
    }
    drop(z.finish().map_err(|_| DISK)?);
    crate::install_fs::rename(tmp, base).map_err(|_| DISK.into())
}
fn patch(r: &Path, from: &str, ix: &Index, delta: &[u8]) -> Result<()> {
    let dir = r.join(CACHE);
    let old = dir.join(asset(from, "full"));
    let file = dir.join(asset(&ix.version, "delta"));
    let target = dir.join(asset(&ix.version, "full"));
    let partial = target.with_extension("rebuild");
    let res = (|| {
        seed(r, &old)?;
        write_file(&file, delta)?;
        if !native(r)
            .arg("patch")
            .arg("--old")
            .arg(&old)
            .arg("--output")
            .arg(&partial)
            .arg("--delta")
            .arg(&file)
            .status()
            .map_err(|_| BAD)?
            .success()
            || tree(&partial)? != ix.tree
        {
            return Err(BAD.into());
        }
        crate::install_fs::rename(&partial, &target).map_err(|_| DISK)?;
        Ok(())
    })();
    let _ = fs::remove_file(file);
    let _ = fs::remove_file(partial);
    res
}

pub(super) struct Prepared {
    root: PathBuf,
    version: String,
}
impl Prepared {
    pub(super) fn apply(self) -> Result<()> {
        let cache = self.root.join(CACHE);
        let package = cache.join(asset(&self.version, "full"));
        let expected = cache.join("expected");
        write_file(&expected, self.version.as_bytes())?;
        native(&self.root)
            .arg("apply")
            .arg("--package")
            .arg(package)
            .arg("--waitPid")
            .arg(std::process::id().to_string())
            .arg("--root")
            .arg(&self.root)
            .arg("--packageDir")
            .arg(cache)
            .spawn()
            .map_err(|_| {
                let _ = fs::remove_file(expected);
                "無法啟動獨立更新器，請使用完整安裝檔修復".to_string()
            })?;
        Ok(())
    }
}
pub(super) async fn prepare(
    s: &Service,
    update: &tauri_plugin_updater::Update,
    paths: &crate::paths::Paths,
) -> Result<Option<Prepared>> {
    let Some(r) = root() else {
        if std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join("sq.version").exists()))
            .unwrap_or(false)
        {
            return Err("更新目錄不完整，請使用完整安裝檔修復".into());
        }
        return Ok(None);
    };
    if !healthy(&r) {
        return Err("獨立更新器不完整，請使用完整安裝檔修復".into());
    }
    let current = r.join("current").canonicalize().map_err(|_| DISK)?;
    if [&paths.root, &paths.data, &paths.comfy_root]
        .iter()
        .any(|d| d.canonicalize().is_ok_and(|p| p.starts_with(&current)))
    {
        return Err("模型或資料位於 current 內，請先移至獨立的資料夾再更新".into());
    }
    let key = serde_json::from_str::<Value>(include_str!("../../tauri.conf.json"))
        .map_err(|_| INVALID)?;
    let ix = signed(
        &update.raw_json["paintdeck"],
        &update.version,
        key["plugins"]["updater"]["pubkey"]
            .as_str()
            .ok_or(INVALID)?,
    )?;
    let from = env!("CARGO_PKG_VERSION");
    if !newer(from, &ix.version) {
        return Err(INVALID.into());
    }
    let dir = r.join(CACHE);
    fs::create_dir_all(&dir).map_err(|_| DISK)?;
    let file = dir.join(asset(&ix.version, "full"));
    let done = Prepared {
        root: r.clone(),
        version: ix.version.clone(),
    };
    if file.is_file() && tree(&file).is_ok_and(|t| t == ix.tree) {
        return Ok(Some(done));
    }
    if let Some(d) = ix
        .delta
        .as_ref()
        .filter(|d| d.from == from && d.file.size < ix.full.size)
    {
        if let Ok(bytes) = fetch(s, &ix.version, "delta", &d.file).await {
            let cloned = r.clone();

            let (ix, ok) = tokio::task::spawn_blocking(move || {
                let ok = patch(&cloned, from, &ix, &bytes).is_ok();
                (ix, ok)
            })
            .await
            .map_err(|_| BAD)?;
            if ok {
                return Ok(Some(done));
            }
            return full(s, ix, file, done).await;
        }
    }
    full(s, ix, file, done).await
}
async fn full(s: &Service, ix: Index, path: PathBuf, done: Prepared) -> Result<Option<Prepared>> {
    let bytes = fetch(s, &ix.version, "full", &ix.full).await?;
    write_file(&path, &bytes)?;
    Ok(Some(done))
}

/// One-time cleanup of known, byte-identical files of the previous NSIS payload.
/// A junction, a modified resource or an extra file is never followed/deleted.
fn legacy(r: &Path) {
    use std::os::windows::fs::MetadataExt;
    let p = r.join(CACHE).join("legacy.json");
    let Ok(bytes) = fs::read(&p) else { return };
    let Ok(list) = serde_json::from_slice::<BTreeMap<String, Vec<String>>>(&bytes) else {
        return;
    };
    let mut retry = false;
    for (name, hashes) in list {
        if !(name.starts_with("ui/")
            || name.starts_with("resources/")
            || matches!(
                name.as_str(),
                "anima-server.exe"
                    | "7zr.exe"
                    | "onnxruntime.dll"
                    | "LICENSE"
                    | "THIRD_PARTY_NOTICES.md"
            ))
        {
            continue;
        }
        let mut path = r.to_path_buf();
        let safe = name.split('/').all(|component| {
            if matches!(component, "." | ".." | "") || component.contains(['\\', ':']) {
                return false;
            }
            path.push(component);
            fs::symlink_metadata(&path).is_ok_and(|m| m.file_attributes() & 0x400 == 0)
        });
        if safe
            && fs::read(&path).is_ok_and(|b| hashes.contains(&sha(&b)))
            && fs::remove_file(&path).is_err()
        {
            retry = true;
        }
    }
    if !retry {
        let _ = fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_remove_known_legacy_payload_and_old_cache() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        let c = r.join(CACHE);
        fs::create_dir_all(&c).unwrap();
        fs::create_dir_all(r.join("ui")).unwrap();
        fs::write(r.join("ui/app.js"), "original").unwrap();
        fs::write(r.join("ui/mine.js"), "edited").unwrap();
        fs::write(r.join("mine.txt"), "original").unwrap();
        let h = sha(b"original");
        let map = json!({"ui/app.js":[h],"ui/mine.js":[h],"ui/../mine.txt":[h],"mine.txt":[h]});
        fs::write(c.join("legacy.json"), map.to_string()).unwrap();
        legacy(r);
        assert!(!r.join("ui/app.js").exists());
        assert!(r.join("ui/mine.js").exists() && r.join("mine.txt").exists());
        let old = c.join(asset("1.0.0", "full"));
        let new = c.join(asset("1.0.1", "full"));
        let other = c.join("Other-1.0.0-full.nupkg");
        for f in [&old, &new, &other] {
            fs::write(f, "mock").unwrap();
        }
        fs::write(c.join("expected"), "1.0.1").unwrap();
        confirm(r, "1.0.0", PKG);
        assert!(old.exists() && c.join("expected").exists());
        confirm(r, "1.0.1", PKG);
        assert!(!old.exists() && new.exists() && other.exists() && !c.join("expected").exists());
    }

    #[test]
    fn signed_release_rejects_substitution() {
        let key = include_str!("../../tests/fixtures/paintdeck/sample.pub");
        let text = include_str!("../../tests/fixtures/paintdeck/index.json");
        let mut m = json!({"index":text,"signature":include_str!("../../tests/fixtures/paintdeck/index.json.sig")});
        assert!(signed(&m, "1.0.1", key).is_ok());
        assert!(signed(&m, "1.0.2", key).is_err());
        m["index"] = json!(text.replace("PaintDeck", "Other"));
        assert!(signed(&m, "1.0.1", key).is_err());
        assert!(signed(&Value::Null, "1.0.1", key).is_err());
    }

    #[test]
    fn package_tree_binds_names_and_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let f = temp.path().join("test.zip");
        let make = |name: &str, content: &[u8]| {
            let mut z = zip::ZipWriter::new(fs::File::create(&f).unwrap());
            z.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(content).unwrap();
            z.finish().unwrap();
            tree(&f)
        };
        let first = make("ui/a.js", b"good").unwrap();
        assert_eq!(
            first,
            sha(format!("{}  ui/a.js\n", sha(b"good")).as_bytes())
        );
        assert_ne!(first, make("ui/b.js", b"good").unwrap());
        assert_ne!(first, make("ui/a.js", b"other").unwrap());
        assert!(make("../bad", b"foreign").is_err());
    }

    // Only run against the two throw-away programs created by tools/test_windows_update.py.
    #[test]
    #[ignore = "needs Windows, vpk and a disposable signed lab"]
    fn windows_delta_lab() {
        let lab = PathBuf::from(std::env::var_os("PAINTDECK_UPDATE_LAB").unwrap());
        let r = lab.join("舊版 程式");
        assert_eq!(
            fs::read_to_string(r.join("keep-me.txt")).unwrap().trim(),
            "user-data"
        );
        let key = fs::read_to_string(lab.join("test-key.pub")).unwrap();
        let m = json!({"index":fs::read_to_string(lab.join("1/index.json")).unwrap(),
            "signature":fs::read_to_string(lab.join("1/index.json.sig")).unwrap()});
        let ix = signed(&m, "1.0.1", &key).unwrap();
        let delta = fs::read(lab.join("1/vpk/PaintDeck-1.0.1-delta.nupkg")).unwrap();
        assert_eq!(sha(&delta), ix.delta.as_ref().unwrap().file.sha256);
        assert!(patch(&r, "1.0.0", &ix, b"corrupt delta").is_err());
        assert_eq!(
            fs::read_to_string(r.join("current/ui/file.txt")).unwrap(),
            "1.0.0"
        );
        patch(&r, "1.0.0", &ix, &delta).unwrap();
        assert_eq!(
            tree(&r.join(CACHE).join(asset("1.0.1", "full"))).unwrap(),
            ix.tree
        );
        Prepared {
            root: r,
            version: ix.version,
        }
        .apply()
        .unwrap();
    }
}
