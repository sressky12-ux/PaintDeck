//! Windows 子程序、作業物件與檔案鎖工具。

use super::*;

// ================================================================ Windows：程序、檔案鎖
#[cfg(windows)]
pub mod win {
    use super::PeError;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, UnlockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, ProcessPowerThrottling, SetPriorityClass,
        SetProcessInformation, ABOVE_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW,
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
    };

    const STILL_ACTIVE: u32 = 259;

    pub fn no_window(cmd: &mut std::process::Command) {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    /// 檔案總管打開資料夾
    pub fn open_folder(dir: &Path) -> std::io::Result<()> {
        std::process::Command::new("explorer.exe").arg(dir).spawn().map(|_| ())
    }

    /// 檔案總管打開檔案所在的資料夾、選取它。路徑有空白時 /select, 後面要整段加引號，不能交給 Command 自己加（explorer 認不得）
    pub fn reveal(file: &Path) -> std::io::Result<()> {
        std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", file.display()))
            .spawn()
            .map(|_| ())
    }

    pub fn pid_alive(pid: i64) -> bool {
        let Ok(pid) = u32::try_from(pid) else {
            return false;
        };
        if pid == 0 {
            return false;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code);
            CloseHandle(h);
            ok != 0 && code == STILL_ACTIVE
        }
    }

    /// 關掉 Windows 對這個程序的節能限速（EcoQoS／Power Throttling）。
    /// 從背景程序（沒有視窗的伺服器、ComfyUI）啟動的 llama-server 會被當成背景工作降速，實測 57 → 26 token／秒
    pub fn no_throttle(pid: i64) -> bool {
        let Ok(pid) = u32::try_from(pid) else {
            return false;
        };
        unsafe {
            let h = OpenProcess(
                PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            );
            if h.is_null() {
                return false;
            }
            let set = |mask: u32| {
                // ControlMask＝這幾項由我們控制，StateMask=0＝不限速
                let st = PROCESS_POWER_THROTTLING_STATE {
                    Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                    ControlMask: mask,
                    StateMask: 0,
                };
                SetProcessInformation(
                    h,
                    ProcessPowerThrottling,
                    &st as *const _ as *const _,
                    size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
                ) != 0
            };
            // Windows 10 不認得 IGNORE_TIMER_RESOLUTION（錯誤 87，參數不正確），整個設定都不生效：失敗就只關執行速度限制。
            // 舊版 pe_core.py 只試第一種，在 Windows 10 上其實一直沒關成功（2026-10-09 實測 GetLastError=87）
            let ok = set(PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION)
                || set(PROCESS_POWER_THROTTLING_EXECUTION_SPEED);
            SetPriorityClass(h, ABOVE_NORMAL_PRIORITY_CLASS); // 背景執行時也不被搶走 CPU
            CloseHandle(h);
            ok
        }
    }

    fn run(prog: &str, args: &[&str]) -> Option<String> {
        let mut c = std::process::Command::new(prog);
        c.args(args).creation_flags(CREATE_NO_WINDOW);
        c.output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
    }

    /// port 被誰占用（沒有狀態檔的孤兒程序）。只回傳 llama-server.exe 的 pid
    pub fn port_owner(port: u16) -> Option<i64> {
        let out = run("netstat", &["-ano", "-p", "TCP"])?;
        for line in out.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 5
                && parts[1].ends_with(&format!(":{port}"))
                && parts[3] == "LISTENING"
            {
                let pid: i64 = parts[4].parse().ok()?;
                let img = run(
                    "tasklist",
                    &["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"],
                )?;
                return img.to_lowercase().contains("llama-server").then_some(pid);
            }
        }
        None
    }

    pub fn kill(pid: i64) {
        let _ = run("taskkill", &["/PID", &pid.to_string(), "/T", "/F"]);
        for _ in 0..50 {
            if !pid_alive(pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// 跨程序互斥（ComfyUI 的 Python 和生圖站各自是不同程序）：鎖檔案第 0 個位元組，跟 msvcrt.locking 同一個範圍
    pub struct FileLock(std::fs::File);

    impl FileLock {
        pub fn acquire(path: &Path, timeout: Duration) -> Result<FileLock, PeError> {
            let f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .read(true)
                .open(path)
                .map_err(|e| PeError(format!("開不了 {}：{e}", path.display())))?;
            let t0 = Instant::now();
            loop {
                let mut ov = unsafe { std::mem::zeroed() };
                let ok = unsafe {
                    LockFileEx(
                        f.as_raw_handle() as HANDLE,
                        LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                        0,
                        1,
                        0,
                        &mut ov,
                    )
                };
                if ok != 0 {
                    return Ok(FileLock(f));
                }
                if t0.elapsed() > timeout {
                    return Err(PeError(
                        "等 llama-server 啟動／關閉逾時（另一邊卡住了？）".into(),
                    ));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    impl Drop for FileLock {
        fn drop(&mut self) {
            let mut ov = unsafe { std::mem::zeroed() };
            unsafe { UnlockFileEx(self.0.as_raw_handle() as HANDLE, 0, 1, 0, &mut ov) };
        }
    }
}

/// Linux（和其他 Unix）：同一組函式用 /proc 和 POSIX 訊號做。跟 ComfyUI 那邊的 pe_core.py 同一套作法（flock、/proc/net/tcp）
#[cfg(not(windows))]
pub mod win {
    use super::PeError;
    use std::os::unix::io::AsRawFd;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    pub fn no_window(_cmd: &mut std::process::Command) {}

    /// 用桌面環境的預設程式開（資料夾＝檔案管理員、網址＝瀏覽器）：xdg-open
    pub fn xdg_open(target: &std::ffi::OsStr) -> std::io::Result<()> {
        std::process::Command::new("xdg-open")
            .arg(target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
    }

    /// 檔案管理員打開資料夾
    pub fn open_folder(dir: &Path) -> std::io::Result<()> {
        xdg_open(dir.as_os_str())
    }

    /// 桌面的對話框：GNOME／Xfce 有 zenity、KDE 有 kdialog（用外部程式，不在別的執行緒碰 Tauri 正在用的 GTK）。
    /// 回傳 (結束代碼是 0, 標準輸出)；兩個都沒有＝None
    fn dialog(zenity: &[&str], kdialog: &[&str]) -> Option<(bool, String)> {
        for (prog, args) in [("zenity", zenity), ("kdialog", kdialog)] {
            if let Ok(o) = std::process::Command::new(prog).args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output() {
                return Some((o.status.success(), String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string()));
            }
        }
        None
    }

    /// 選資料夾（取消、沒有對話框程式＝None）
    pub fn pick_folder(title: &str, start: Option<&Path>) -> Option<PathBuf> {
        let start = start.and_then(|s| s.ancestors().find(|a| a.is_dir())).map(|s| format!("{}/", s.display())).unwrap_or_default();
        let (ok, out) = dialog(
            &["--file-selection", "--directory", "--title", title, "--filename", &start],
            &["--getexistingdirectory", if start.is_empty() { "." } else { &start }, "--title", title],
        )?;
        (ok && !out.is_empty()).then(|| PathBuf::from(out))
    }

    /// 另存新檔（JSON）
    pub fn save_file(title: &str, name: &str, start: Option<&Path>) -> Option<PathBuf> {
        let initial = start.filter(|s| s.is_dir()).map(|s| s.join(name)).unwrap_or_else(|| PathBuf::from(name));
        let initial = initial.display().to_string();
        let (ok, out) = dialog(
            &["--file-selection", "--save", "--confirm-overwrite", "--title", title, "--filename", &initial, "--file-filter", "JSON | *.json"],
            &["--getsavefilename", &initial, "*.json", "--title", title],
        )?;
        (ok && !out.is_empty()).then(|| PathBuf::from(out))
    }

    /// 是／否。沒有對話框程式＝None（呼叫的人決定預設）
    pub fn ask_yes_no(title: &str, msg: &str) -> Option<bool> {
        dialog(
            &["--question", "--no-markup", "--title", title, "--text", msg, "--default-cancel"],
            &["--yesno", msg, "--title", title],
        )
        .map(|(ok, _)| ok)
    }

    /// 錯誤訊息（沒有對話框程式就算了，訊息已經印在終端機）
    pub fn show_error(title: &str, msg: &str) {
        let _ = dialog(&["--error", "--no-markup", "--title", title, "--text", msg], &["--error", msg, "--title", title]);
    }

    /// 檔案管理員打開檔案所在的資料夾並選取它：先問 freedesktop 的 FileManager1（Nautilus、Dolphin、Nemo 都有），不行就只開資料夾
    pub fn reveal(file: &Path) -> std::io::Result<()> {
        let uri = format!("file://{}", file.display().to_string().replace('%', "%25").replace(' ', "%20").replace('#', "%23"));
        let shown = std::process::Command::new("dbus-send")
            .args(["--session", "--print-reply", "--dest=org.freedesktop.FileManager1", "/org/freedesktop/FileManager1",
                   "org.freedesktop.FileManager1.ShowItems"])
            .arg(format!("array:string:{uri}"))
            .arg("string:")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if shown {
            return Ok(());
        }
        open_folder(file.parent().unwrap_or(file))
    }

    /// /proc/<pid>/stat 的狀態欄（第三欄；程式名在括號裡、可能有空白，從最後一個「)」後面算）
    fn state(pid: i64) -> Option<char> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        s.rsplit_once(')')?.1.split_whitespace().next()?.chars().next()
    }

    /// 父程序 pid（/proc/<pid>/stat 第四欄）
    fn ppid(pid: i64) -> Option<i64> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        s.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
    }

    pub fn pid_alive(pid: i64) -> bool {
        // 殭屍（Z）、已結束（X）不算活著
        pid > 0 && state(pid).is_some_and(|c| c != 'Z' && c != 'X')
    }

    /// Linux 沒有 Windows 那種背景節能限速
    pub fn no_throttle(_pid: i64) -> bool {
        true
    }

    fn procs() -> Vec<i64> {
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .collect()
    }

    /// port 被誰占用：/proc/net/tcp(6) 找 LISTEN（0A）在這個 port 的 socket inode，再找開著它的程序。只回傳 llama-server 的 pid
    pub fn port_owner(port: u16) -> Option<i64> {
        let mut inodes = vec![];
        for f in ["/proc/net/tcp", "/proc/net/tcp6"] {
            let Ok(text) = std::fs::read_to_string(f) else { continue };
            for line in text.lines().skip(1) {
                let p: Vec<&str> = line.split_whitespace().collect();
                let local = p.get(1).and_then(|a| a.rsplit_once(':')).and_then(|(_, h)| u16::from_str_radix(h, 16).ok());
                if p.len() > 9 && p[3] == "0A" && local == Some(port) {
                    inodes.push(format!("socket:[{}]", p[9]));
                }
            }
        }
        if inodes.is_empty() {
            return None;
        }
        for pid in procs() {
            let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
            let owns = fds.flatten().any(|fd| {
                std::fs::read_link(fd.path()).is_ok_and(|l| inodes.iter().any(|i| l.as_os_str() == i.as_str()))
            });
            if owns {
                let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
                return comm.contains("llama-server").then_some(pid);
            }
        }
        None
    }

    fn signal(pid: i64, sig: i32) {
        if let Ok(p) = i32::try_from(pid) {
            if p > 0 {
                unsafe { libc::kill(p, sig) };
            }
        }
    }

    /// 連子程序一起關（同 Windows 的 taskkill /T /F）：先 SIGTERM，等一下還在的再 SIGKILL
    pub fn kill(pid: i64) {
        if pid <= 0 {
            return;
        }
        let mut tree = vec![pid];
        let all = procs();
        let mut i = 0;
        while i < tree.len() {
            let parent = tree[i];
            let kids: Vec<i64> = all.iter().copied().filter(|&c| ppid(c) == Some(parent) && !tree.contains(&c)).collect();
            tree.extend(kids);
            i += 1;
        }
        for &p in tree.iter().rev() {
            signal(p, libc::SIGTERM);
        }
        let t0 = Instant::now();
        while tree.iter().any(|&p| pid_alive(p)) && t0.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(100));
        }
        for &p in tree.iter().filter(|&&p| pid_alive(p)) {
            signal(p, libc::SIGKILL);
        }
        for _ in 0..20 {
            if !pid_alive(pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// 跨程序互斥：flock（pe_core.py 在 Linux 也用 fcntl.flock，兩邊鎖同一個檔才會互斥）
    pub struct FileLock(std::fs::File);

    impl FileLock {
        pub fn acquire(path: &Path, timeout: Duration) -> Result<FileLock, PeError> {
            let f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .read(true)
                .open(path)
                .map_err(|e| PeError(format!("開不了 {}：{e}", path.display())))?;
            let t0 = Instant::now();
            loop {
                if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                    return Ok(FileLock(f));
                }
                if t0.elapsed() > timeout {
                    return Err(PeError("等 llama-server 啟動／關閉逾時（另一邊卡住了？）".into()));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    impl Drop for FileLock {
        fn drop(&mut self) {
            unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
        }
    }
}
