//! SSH 共用底層：產生／沿用繪匣共用 ed25519 公鑰、防參數注入檢查、執行遠端短指令與建立本機埠轉發通道（ssh -N -L）。
//! 與 `server::api_cloud` 共用 `<data>\agent\cloud\id_ed25519`，讓同一台遠端機器授權一次後，
//! 訓練台、雲端顯卡與遠端 ComfyUI 工作節點全部通用。

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshSpec {
    pub id: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key: String,
}

/// 遠端主機、帳號、資料夾只收安全字元（開頭禁止 '-' 避免 OpenSSH 選項注入）
pub fn safe_word(s: &str, extra: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

/// 私鑰路徑欄位驗證：允許空字串（代表用繪匣內建金鑰），禁止控制字元與換行
pub fn safe_key_path(s: &str) -> bool {
    !s.chars().any(|c| c == '\r' || c == '\n' || c == '\0')
}

/// Windows 內建 OpenSSH（System32\OpenSSH\ssh.exe）；其他平台走 PATH
pub fn ssh_bin(name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        let sys = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let p = sys.join("System32").join("OpenSSH").join(format!("{name}.exe"));
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from(name)
}

#[cfg(windows)]
pub fn no_window(c: &mut tokio::process::Command) {
    c.creation_flags(0x0800_0000);
}
#[cfg(not(windows))]
pub fn no_window(_: &mut tokio::process::Command) {}

#[cfg(windows)]
pub fn no_window_std(c: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    c.creation_flags(0x0800_0000);
}
#[cfg(not(windows))]
pub fn no_window_std(_: &mut std::process::Command) {}

pub fn key_file(dir: &Path) -> PathBuf {
    dir.join("id_ed25519")
}

/// 沒有 SSH 金鑰就建立一把 ed25519（並收緊權限）；回傳公鑰字串
pub async fn ensure_key(dir: &Path) -> Result<String, String> {
    let k = key_file(dir);
    if !k.exists() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("建立 {} 失敗：{e}", dir.display()))?;
        let mut c = tokio::process::Command::new(ssh_bin("ssh-keygen"));
        c.args(["-q", "-t", "ed25519", "-N", "", "-C", "anima-agent", "-f"])
            .arg(&k)
            .stdin(Stdio::null());
        no_window(&mut c);
        let st = c.status().await.map_err(|e| {
            format!("執行 ssh-keygen 失敗：{e}（Windows 設定 → 選用功能 → OpenSSH 用戶端）")
        })?;
        if !st.success() {
            return Err("ssh-keygen 失敗".into());
        }
    }
    #[cfg(windows)]
    if let Ok(user) = std::env::var("USERNAME") {
        let mut c = tokio::process::Command::new("icacls");
        c.arg(&k)
            .args(["/inheritance:r", "/grant:r", &format!("{user}:F")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        no_window(&mut c);
        let _ = c.status().await;
    }
    let pubk = std::fs::read_to_string(k.with_extension("pub"))
        .map_err(|e| format!("讀公鑰失敗：{e}"))?;
    Ok(pubk.trim().to_string())
}

pub fn ssh_args(dir: &Path, spec: &SshSpec) -> Vec<String> {
    let key = if spec.key.trim().is_empty() {
        key_file(dir)
    } else {
        PathBuf::from(spec.key.trim())
    };
    let kh_tag: String = spec
        .id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    vec![
        "-i".into(),
        key.to_string_lossy().into(),
        "-o".into(),
        "IdentitiesOnly=yes".into(),
        "-o".into(),
        "StrictHostKeyChecking=no".into(),
        "-o".into(),
        format!(
            "UserKnownHostsFile={}",
            dir.join(format!("known_hosts_{kh_tag}")).to_string_lossy()
        ),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ConnectTimeout=15".into(),
        "-o".into(),
        "LogLevel=ERROR".into(),
        "-o".into(),
        "ServerAliveInterval=15".into(),
        "-o".into(),
        "ServerAliveCountMax=3".into(),
        "-p".into(),
        spec.port.to_string(),
    ]
}

/// 在 127.0.0.1 挑一個沒被佔用、且不在 used 清單裡的本機埠（優先 28200..28299 方便除錯，滿了退回 OS 隨機埠）
pub fn pick_local_port(used: &[u16]) -> Result<u16, String> {
    for p in 28200..28300u16 {
        if used.contains(&p) {
            continue;
        }
        if let Ok(l) = TcpListener::bind(("127.0.0.1", p)) {
            drop(l);
            return Ok(p);
        }
    }
    let l = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("找不到可用的本機轉發埠：{e}"))?;
    let p = l
        .local_addr()
        .map_err(|e| format!("讀取本機埠失敗：{e}"))?
        .port();
    Ok(p)
}

/// 啟動前景不執行指令的純本機埠轉發通道（127.0.0.1:local_port → 遠端 127.0.0.1:remote_port）。
/// 進程會綁入 App 共用的 OS Job，確保繪匣結束時不殘留孤兒 ssh。
pub fn spawn_forward_tunnel(
    dir: &Path,
    spec: &SshSpec,
    local_port: u16,
    remote_port: u16,
) -> Result<std::process::Child, String> {
    let _ = std::fs::create_dir_all(dir);
    let mut c = std::process::Command::new(ssh_bin("ssh"));
    c.args(ssh_args(dir, spec))
        .args([
            "-N",
            "-o",
            "ExitOnForwardFailure=yes",
            "-L",
            &format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}"),
        ])
        .arg(format!("{}@{}", spec.user, spec.host))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    no_window_std(&mut c);
    let child = c
        .spawn()
        .map_err(|e| format!("開 SSH 通道失敗：{e}（請確認系統有安裝 OpenSSH 用戶端）"))?;
    crate::job::bind_child(&child);
    Ok(child)
}

/// 透過 SSH 在遠端執行短指令（測試連線、探測顯卡用）
pub async fn run_ssh_cmd(
    dir: &Path,
    spec: &SshSpec,
    cmd: &str,
    timeout: Duration,
) -> Result<String, String> {
    let _ = std::fs::create_dir_all(dir);
    let mut c = tokio::process::Command::new(ssh_bin("ssh"));
    c.args(ssh_args(dir, spec))
        .arg(format!("{}@{}", spec.user, spec.host))
        .arg(cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    no_window(&mut c);
    let child = c.spawn().map_err(|e| format!("執行 ssh 失敗：{e}"))?;
    let out = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| "SSH 連線逾時".to_string())?
        .map_err(|e| format!("ssh 失敗：{e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let why = if err.is_empty() {
            "那台機器沒有回原因".to_string()
        } else {
            err.chars().take(260).collect()
        };
        return Err(why);
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_word_blocks_option_injection() {
        assert!(safe_word("i-2.gpushare.com", "._-"));
        assert!(safe_word("123.45.67.89", "._-"));
        assert!(safe_word("root", "._-"));
        assert!(!safe_word("", "._-"));
        assert!(!safe_word("-oProxyCommand=calc", "._-"));
        assert!(!safe_word("host;rm -rf /", "._-"));
        assert!(!safe_word("user name", "._-"));
    }

    #[test]
    fn pick_local_port_avoids_used_list() {
        let p1 = pick_local_port(&[]).unwrap();
        assert!((28200..28300).contains(&p1) || p1 > 0);
        let p2 = pick_local_port(&[p1]).unwrap();
        assert_ne!(p1, p2);
    }
}
