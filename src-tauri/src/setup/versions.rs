//! 官方 Windows 免安裝版：版本槽只放執行環境。原來的模型、輸出、設定與節點仍由 base-directory 提供。
use super::{comfy_layout_with, comfy_package, ComfyLayout, PyOpt, COMFY_VERSION};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
type Result<T> = std::result::Result<T, String>;
pub(crate) const LATEST: &str = "https://api.github.com/repos/Comfy-Org/ComfyUI/releases/latest";

fn valid(s: &str) -> bool {
    s.len() <= 30
        && s.split('.').count() == 3
        && s.split('.')
            .all(|p| p.parse::<u32>().is_ok() && p.bytes().all(|b| b.is_ascii_digit()))
}
fn slots(l: &ComfyLayout) -> PathBuf {
    l.cwd.join("PaintDeck-versions")
}
fn version(l: &ComfyLayout) -> String {
    l.main.parent().and_then(super::comfy::version_in).unwrap_or_default()
}
pub(crate) fn pinned(l: &ComfyLayout) -> bool {
    l.portable && slots(l).join("selection.json").is_file()
}
fn state(l: &ComfyLayout) -> Value {
    fs::read(slots(l).join("selection.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({}))
}
fn slot(l: &ComfyLayout, id: &str) -> Option<ComfyLayout> {
    if !valid(id) {
        return None;
    }
    let path = slots(l).join(id);
    let x = comfy_layout_with(&path, &PyOpt::default())?;
    (x.portable && x.cwd == path && version(&x) == id && x.python.starts_with(&path)).then_some(x)
}
pub(crate) fn selected(l: &ComfyLayout) -> Option<ComfyLayout> {
    if !pinned(l) {
        return None;
    }
    let mut x = slot(l, state(l)["selected"].as_str()?)?;
    x.root = l.root.clone();
    Some(x)
}
fn variant(l: &ComfyLayout) -> Result<(&'static str, bool)> {
    match crate::gpu::comfy_backend(l) {
        Some("cuda") => Ok((
            "nvidia",
            crate::gpu::torch_build(&l.python).is_some_and(|s| s.starts_with("cu126")),
        )),
        Some("rocm") => Ok(("amd", false)),
        Some("xpu") => Ok(("intel", false)),
        _ => Err("無法辨識官方免安裝包的顯示卡種類，請使用原安裝工具。".into()),
    }
}
#[derive(Debug, Clone)]
pub(crate) struct Release {
    pub version: String,
    pub url: String,
    pub bytes: u64,
    pub sha: String,
}
impl Release {
    pub fn stable(l: &ComfyLayout) -> Result<Self> {
        let (v, old) = variant(l)?;
        let (url, bytes, sha) = comfy_package(v, old);
        Ok(Self {
            version: COMFY_VERSION.into(),
            url: url.into(),
            bytes,
            sha: sha.into(),
        })
    }
    pub fn latest(&self, j: &Value) -> Result<Self> {
        if j["draft"] == true || j["prerelease"] == true {
            return Err("只接受官方正式發行的 ComfyUI 版本。".into());
        }
        let v = j["tag_name"]
            .as_str()
            .and_then(|x| x.strip_prefix('v'))
            .filter(|x| valid(x))
            .ok_or("官方版本格式無法辨識")?;
        let name = self.url.rsplit('/').next().unwrap();
        let a = j["assets"]
            .as_array()
            .and_then(|list| list.iter().find(|a| a["name"] == name))
            .ok_or("官方新版尚未提供這種顯示卡的免安裝版")?;
        let url = format!("https://github.com/Comfy-Org/ComfyUI/releases/download/v{v}/{name}");
        let sha = a["digest"]
            .as_str()
            .and_then(|x| x.strip_prefix("sha256:"))
            .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or("官方尚未提供檔案核對碼")?;
        if a["browser_download_url"] != url {
            return Err("非預期的官方下載位置".into());
        }
        let bytes = a["size"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("官方沒有回報檔案大小")?;
        Ok(Self {
            version: v.into(),
            url,
            bytes,
            sha: sha.into(),
        })
    }
    pub fn archive(&self, l: &ComfyLayout) -> PathBuf {
        slots(l).join(format!("{}-{}.7z", self.version, &self.sha[..12]))
    }
}
pub(crate) fn status(l: &ComfyLayout) -> Value {
    let mut ids: Vec<String> = fs::read_dir(slots(l))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|id| slot(l, id).is_some())
        .collect();
    ids.sort_by_key(|v| super::comfy::version_parts(v));
    let s = state(l);
    let next = selected(l)
        .map(|x| version(&x))
        .unwrap_or_else(|| "base".into());
    let prev = s["previous"]
        .as_str()
        .filter(|id| *id != next && (*id == "base" || ids.iter().any(|s| s == id)));
    json!({"base":version(l),"selected":next,"previous":prev,"installed":ids,"recommended":COMFY_VERSION,"bytes":Release::stable(l).ok().map(|x|x.bytes)})
}
pub(crate) fn select(l: &ComfyLayout, id: &str) -> Result<()> {
    if id != "base" && slot(l, id).is_none() {
        return Err("此版本尚未安裝完成".into());
    }
    let old = status(l)["selected"].as_str().unwrap_or("base").to_owned();
    if old == id && pinned(l) {
        return Ok(());
    }
    let dir = slots(l);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut f = tempfile::NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
    write!(f, "{}", json!({"selected":id,"previous":old})).map_err(|e| e.to_string())?;
    f.as_file().sync_all().map_err(|e| e.to_string())?;
    f.persist(dir.join("selection.json"))
        .map_err(|e| e.to_string())?;
    Ok(())
}
pub(crate) fn install(l: &ComfyLayout, r: &Release, archive: &Path) -> Result<()> {
    if !valid(&r.version) {
        return Err("版本格式錯誤".into());
    }
    let dir = slots(l);
    let dst = dir.join(&r.version);
    if dst.exists() {
        return Err("版本資料夾已存在，沒有覆寫".into());
    }
    if fs::metadata(archive).map_err(|e| e.to_string())?.len() != r.bytes
        || !super::sha256_file(archive)
            .map_err(|e| e.to_string())?
            .eq_ignore_ascii_case(&r.sha)
    {
        return Err("下載檔案核對失敗，仍使用原版".into());
    }
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stage = tempfile::tempdir_in(&dir).map_err(|e| e.to_string())?;
    // un7z 只接受已建立的獨立空目錄；直接使用本次的暫存目錄，不要求解壓器另建子目錄。
    super::install::un7z(archive, stage.path(), |_| {}, || false)?;
    let x = fs::read_dir(stage.path())
        .map_err(|e| e.to_string())?
        .flatten()
        .find_map(|e| {
            comfy_layout_with(&e.path(), &PyOpt::default())
                .filter(|x| x.portable && version(x) == r.version)
        })
        .ok_or("解壓後的版本或結構不符，仍使用原版")?;
    if variant(l)? != variant(&x)? {
        return Err("新版的顯示卡支援不符，未切換".into());
    }
    if l.root
        .join("custom_nodes/ComfyUI-GGUF/__init__.py")
        .is_file()
    {
        super::ensure_gguf_packages(&x.python)?;
    }
    // 每個並存版本有各自的 Python，不沿用原版的套件。
    let result=super::acceleration::ensure(&x,false);
    eprintln!("[版本影像套件] {result:?}");
    super::install::run_pip(
        &x.python,
        &[
            "-s".into(),
            x.main.to_string_lossy().to_string(),
            "--help".into(),
        ],
        None,
        || false,
    )?;
    crate::install_fs::rename(&x.cwd, &dst).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_source() {
        let r = Release {
            version: COMFY_VERSION.into(),
            url: super::super::COMFY_URL.into(),
            bytes: 1,
            sha: "a".repeat(64),
        };
        let mut j = json!({"tag_name":"v99.1.0","assets":[{"name":"ComfyUI_windows_portable_nvidia.7z","size":33,"browser_download_url":r.url.replace(COMFY_VERSION,"99.1.0"),"digest":format!("sha256:{}","1".repeat(64))}]});
        assert_eq!(r.latest(&j).unwrap().version, "99.1.0");
        for flag in ["draft", "prerelease"] {
            j[flag] = json!(true);
            assert!(r.latest(&j).is_err());
            j[flag] = json!(false);
        }
        j["assets"][0]["browser_download_url"] = json!("https://example.com/fake");
        assert!(r.latest(&j).is_err());
        for id in ["../something", "0.4", "0.4.1/test", "1.2.3.exe"] {
            assert!(!valid(id))
        }
    }

    #[test]
    #[cfg(windows)]
    fn wizard_checks_selected_engine_without_replacing_shared_root() {
        let tmp = tempfile::tempdir().unwrap();
        let make = |dir:&Path, id:&str| {
            let code = dir.join("ComfyUI");
            fs::create_dir_all(code.join(".git")).unwrap();
            fs::create_dir_all(dir.join("python_embeded")).unwrap();
            fs::write(dir.join("python_embeded/python.exe"), "").unwrap();
            fs::write(code.join("main.py"), "").unwrap();
            fs::write(code.join("nodes.py"), "").unwrap();
            fs::write(code.join("comfyui_version.py"), format!("__version__ = \"{id}\"\n")).unwrap();
        };
        let port = tmp.path().join("ComfyUI_windows_portable");
        make(&port, "0.46.0");
        let managed = PyOpt::default();
        let base = comfy_layout_with(&port, &managed).unwrap();
        let slot_dir = slots(&base).join(COMFY_VERSION);
        make(&slot_dir, COMFY_VERSION);
        fs::write(slot_dir.join("ComfyUI/nodes.py"), "types = [\"moss_image\"]").unwrap();
        let comfy = super::super::comfy::effective_layout;
        select(&base, COMFY_VERSION).unwrap();
        let selected = comfy(&port, &managed).unwrap();
        assert_eq!(version(&selected), COMFY_VERSION);
        assert_eq!(selected.root,base.root);
        assert!(selected.python.starts_with(&slot_dir));
        assert_eq!(version(&base), "0.46.0");
        assert_eq!(super::super::comfy_version(&port).as_deref(),Some(COMFY_VERSION));
        assert_eq!(super::super::moss_support(&port), super::super::MossSupport::Ready);
        assert!(!super::super::comfy_upgradable(&port));
        let external = PyOpt {external:true, python:String::new()};
        assert_eq!(version(&comfy(&port, &external).unwrap()), "0.46.0");
        select(&base,"base").unwrap();
        assert_eq!(version(&comfy(&port,&managed).unwrap()),"0.46.0");
        assert!(!super::super::comfy_upgradable(&port), "rollback is pinned");
        fs::write(slots(&base).join("selection.json"), r#"{"selected":"../invalid"}"#).unwrap();
        assert_eq!(version(&comfy(&port,&managed).unwrap()), "0.46.0");
    }
    #[test]
    #[ignore = "限隔離的官方免安裝版驗收環境"]
    fn side_by_side() {
        let dir = PathBuf::from(std::env::var_os("PD_PORTABLE_TEST").unwrap());
        assert!(dir.canonicalize().unwrap().ends_with("PD-port46-1223"));
        let base =
            comfy_layout_with(&dir.join("ComfyUI_windows_portable"), &PyOpt::default()).unwrap();
        let j: Value = serde_json::from_slice(&fs::read(dir.join("latest.json")).unwrap()).unwrap();
        let r = Release::stable(&base).unwrap().latest(&j).unwrap();
        assert_eq!(version(&base), "0.46.0");
        assert_ne!(r.version, version(&base));
        let keep = base.root.join("user/pd-test.keep");
        fs::create_dir_all(keep.parent().unwrap()).unwrap();
        if !keep.exists() {
            fs::write(&keep, "preserved").unwrap();
        }
        if slot(&base, &r.version).is_none() {
            assert!(install(&base, &r, &keep).is_err());
            install(&base, &r, &dir.join("latest.7z")).unwrap();
        }
        select(&base, "base").unwrap();
        select(&base, &r.version).unwrap();
        let test = selected(&base).unwrap();
        assert_ne!(test.python, base.python);
        assert_eq!(test.root, base.root);
        assert!(select(&base, "../bad").is_err());
        assert_eq!(status(&base)["previous"], "base");
        select(&base, "base").unwrap();
        assert!(selected(&base).is_none());
        assert!(pinned(&base));
        assert_eq!(status(&base)["previous"], r.version);
        assert_eq!(fs::read_to_string(&keep).unwrap(), "preserved");
    }
}
