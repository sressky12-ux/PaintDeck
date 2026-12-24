//! 只補受管理的 Python；選配失敗不讓已完成的主模型變成「尚未安裝」。
use super::{ComfyLayout, PyOpt};
use std::process::{Command, Stdio};
const SCRIPT: &str = include_str!("../../../resources/extras/paintdeck_accel.py");

pub(super) fn ensure(layout: &ComfyLayout, cuda: bool) -> Result<Vec<String>, String> {
    ensure_options(layout,cuda,false)
}

pub(super) fn ensure_options(layout:&ComfyLayout,cuda:bool,matting:bool)->Result<Vec<String>,String> {
    let mut cmd = Command::new(&layout.python);
    if matting { cmd.env("PAINTDECK_ONNX","1"); } else { cmd.env_remove("PAINTDECK_ONNX"); }
    cmd.args(["-s", "-c", SCRIPT])
        .current_dir(&layout.cwd)
        .env("PYTHONUTF8", "1")
        .envs(crate::net::child_env())
        .stdin(Stdio::null());
    if cuda {
        cmd.arg("--cuda");
    }
    crate::pe::win::no_window(&mut cmd);
    let out = cmd.output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("無法檢查影像套件，請確認 ComfyUI 的 Python 能啟動".into());
    }
    serde_json::from_slice(&out.stdout).map_err(|_| "無法讀取影像套件檢查結果".into())
}

pub(super) fn target(dir: &std::path::Path) -> Option<ComfyLayout> {
    let prefs = PyOpt::prefs();
    if prefs.external || !prefs.python.is_empty() {
        return None;
    }
    let base = super::comfy_layout_with(dir, &prefs)?;
    if base.desktop
        || !(base.portable
            || base.python.starts_with(base.root.join(".venv"))
            || base.python.starts_with(base.root.join("venv")))
    {
        return None;
    }
    Some(super::versions::selected(&base).unwrap_or(base))
}
#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "在獨立免安裝版中實際檢查及安裝"]
    fn portable_packages() {
        let root = std::path::PathBuf::from(std::env::var_os("PD_ACCEL_TEST").unwrap())
            .canonicalize()
            .unwrap();
        assert!(
            root.ends_with("PD-port46-1223/ComfyUI_windows_portable/PaintDeck-versions/0.49.0")
                || root.ends_with("PD-port46-1223/ComfyUI_windows_portable")
        );
        let layout = crate::setup::comfy_layout_with(&root, &Default::default()).unwrap();
        let result = super::ensure(&layout, true).unwrap();
        println!("{result:?}");
        assert!(
            result[0].starts_with("OpenCV ") && result[1].starts_with("Triton "),
            "{result:?}"
        );
    }
}
