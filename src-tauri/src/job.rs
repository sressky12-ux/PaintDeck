//! 子程序跟著繪匣一起收：Windows Job Object（KILL_ON_JOB_CLOSE），加上找「沒人管的孤兒」要用的程序表。
//! 繪匣被 taskkill、當掉、更新程式直接 process::exit 時跑不到 RunEvent::Exit，只靠結束時 stop() 會留下孤兒
//! （實際發生過：ComfyUI 沒人管，一直占著 5 GB 顯存）。放進 Job 的程序，在 Job 的最後一個 handle 關掉
//! （＝繪匣這個程序消失）時，由系統連同它的子孫一起結束。
//! 非 Windows 平台全部是空殼（Linux 的 anima-server 靠自己的收尾，見 headless.rs）。
use std::process::Child;
use std::sync::OnceLock;

/// 程序表的一列（Windows 的 ToolHelp 快照）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcRow {
    pub pid: u32,
    pub ppid: u32,
    pub exe: String,
}

/// Python 的 venv 會先開一個同名的 python.exe 再由它開真正的；ZLUDA 版是 zluda.exe 包著 python.exe。
/// 往上找「同一串啟動器」時，只穿過這兩種父程序
fn same_launcher(parent: &str, child: &str) -> bool {
    parent.eq_ignore_ascii_case(child) || parent.eq_ignore_ascii_case("zluda.exe")
}

/// 從 owner（占著 port 的程序）往上找這一串啟動器的最上層，回傳 (owner 到最上層的 pid 串, 最上層的父程序是否已經不在)。
/// 父程序「不在」＝程序表裡找不到，或它的建立時間比子程序還晚（pid 被別的程序拿去重用了，真的父程序一定比較早出生）。
/// created(pid)＝程序建立時間（FILETIME），讀不到回 None（當作父程序還在，保守不認領）
pub fn chain_top(rows: &[ProcRow], owner: u32, created: &dyn Fn(u32) -> Option<u64>) -> Option<(Vec<u32>, bool)> {
    let mut cur = rows.iter().find(|r| r.pid == owner)?;
    let mut chain = vec![owner];
    for _ in 0..8 {
        let Some(parent) = rows.iter().find(|r| r.pid == cur.ppid && r.pid != cur.pid) else {
            return Some((chain, true));
        };
        if matches!((created(parent.pid), created(cur.pid)), (Some(p), Some(c)) if p > c) {
            return Some((chain, true));
        }
        if !same_launcher(&parent.exe, &cur.exe) {
            return Some((chain, false));
        }
        chain.push(parent.pid);
        cur = parent;
    }
    Some((chain, false))
}

/// root 底下所有的子孫（不含 root 自己）
pub fn descendants(rows: &[ProcRow], root: u32) -> Vec<u32> {
    let mut out: Vec<u32> = vec![];
    let mut todo = vec![root];
    while let Some(p) = todo.pop() {
        for r in rows.iter().filter(|r| r.ppid == p && r.pid != p) {
            if r.pid != root && !out.contains(&r.pid) {
                out.push(r.pid);
                todo.push(r.pid);
            }
        }
    }
    out
}

/// `netstat -ano -p TCP` 的輸出裡，在聽 port 的那個程序。
/// 不看「LISTENING」這個字（各語系的 Windows 寫法不一樣），改看對方位址是 :0（只有在聽的連線才這樣）
pub fn parse_listener(netstat: &str, port: u16) -> Option<u32> {
    let suffix = format!(":{port}");
    netstat.lines().find_map(|line| {
        let p: Vec<&str> = line.split_whitespace().collect();
        (p.len() >= 5 && p[0].eq_ignore_ascii_case("tcp") && p[1].ends_with(&suffix) && p[2].ends_with(":0"))
            .then(|| p[4].parse().ok())
            .flatten()
    })
}

/// 整個程式共用、活到程式結束的 Job：ComfyUI（主節點、別張卡）、助手的 llama-server、SSH 通道、訓練小幫手都放這裡
pub fn global() -> Option<&'static Job> {
    static G: OnceLock<Option<Job>> = OnceLock::new();
    G.get_or_init(Job::kill_on_close).as_ref()
}

/// 把這個程序（連同已經生出來的子孫）綁到整個程式共用的 Job。回傳有沒有綁成功。
/// 子孫也要綁：venv 的 python.exe 會再開一個真正的 python.exe，趁 spawn 回來的空檔它可能已經生出來了
pub fn bind_to_app(pid: u32) -> bool {
    global().is_some_and(|j| j.add_tree(pid) > 0)
}

#[cfg(windows)]
mod imp {
    use super::ProcRow;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
        PROCESS_TERMINATE,
    };

    /// 這個 Job 的最後一個 handle 關掉時（生圖站結束、當掉、被強制結束），裡面的程序全部被系統結束
    pub struct Job(HANDLE);
    // HANDLE 是指標；Job 只在建立、加程序、關閉時用，跨執行緒沒有問題
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn kill_on_close() -> Option<Job> {
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if h.is_null() {
                    return None;
                }
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if ok == 0 {
                    CloseHandle(h);
                    return None;
                }
                Some(Job(h))
            }
        }

        pub fn add(&self, child: &std::process::Child) -> bool {
            unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) != 0 }
        }

        /// 用 pid 加（tokio 的 Child、別人留下的孤兒）：要有 SET_QUOTA 和 TERMINATE 兩個權限
        pub fn add_pid(&self, pid: u32) -> bool {
            unsafe {
                let h = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
                if h.is_null() {
                    return false;
                }
                let ok = AssignProcessToJobObject(self.0, h) != 0;
                CloseHandle(h);
                ok
            }
        }

        /// 加 pid 和它現有的所有子孫，回傳加成功幾個
        pub fn add_tree(&self, pid: u32) -> usize {
            let rows = snapshot();
            std::iter::once(pid)
                .chain(super::descendants(&rows, pid))
                .filter(|p| self.add_pid(*p))
                .count()
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    /// 現在所有程序（pid、父 pid、執行檔名）
    pub fn snapshot() -> Vec<ProcRow> {
        let mut rows = vec![];
        unsafe {
            let h = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if h == INVALID_HANDLE_VALUE {
                return rows;
            }
            let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(h, &mut e);
            while ok != 0 {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                rows.push(ProcRow {
                    pid: e.th32ProcessID,
                    ppid: e.th32ParentProcessID,
                    exe: String::from_utf16_lossy(&e.szExeFile[..n]),
                });
                ok = Process32NextW(h, &mut e);
            }
            CloseHandle(h);
        }
        rows
    }

    /// 程序的建立時間（FILETIME，100 奈秒）。用來分辨「同一個 pid 是不是同一個程序」
    pub fn creation_time(pid: u32) -> Option<u64> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut c, mut x, mut k, mut u) = (z, z, z, z);
            let ok = GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u);
            CloseHandle(h);
            (ok != 0).then(|| (u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime))
        }
    }

    /// 誰在聽這個 port（問 netstat，跟 pe::win::port_owner 同一個作法；要幾百毫秒，只在 port 已經有 ComfyUI 時才問）
    pub fn listener_pid(port: u16) -> Option<u32> {
        let out = std::process::Command::new("netstat")
            .args(["-ano", "-p", "TCP"])
            .creation_flags(0x0800_0000)
            .output()
            .ok()?;
        super::parse_listener(&String::from_utf8_lossy(&out.stdout), port)
    }
}

#[cfg(not(windows))]
mod imp {
    use super::ProcRow;

    pub struct Job;
    impl Job {
        pub fn kill_on_close() -> Option<Job> {
            None
        }
        pub fn add(&self, _child: &std::process::Child) -> bool {
            false
        }
        pub fn add_pid(&self, _pid: u32) -> bool {
            false
        }
        pub fn add_tree(&self, _pid: u32) -> usize {
            0
        }
    }
    pub fn snapshot() -> Vec<ProcRow> {
        vec![]
    }
    pub fn creation_time(_pid: u32) -> Option<u64> {
        None
    }
    pub fn listener_pid(_port: u16) -> Option<u32> {
        None
    }
}

pub use imp::{creation_time, listener_pid, snapshot, Job};

/// 把 spawn 出來的 Child 綁到整個程式共用的 Job（tokio 的 Child 用 bind_to_app(child.id())）
pub fn bind_child(child: &Child) -> bool {
    bind_to_app(child.id())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: u32, ppid: u32, exe: &str) -> ProcRow {
        ProcRow { pid, ppid, exe: exe.into() }
    }

    #[test]
    fn chain_top_walks_venv_launcher_and_detects_dead_parent() {
        // venv 的 python.exe(200) → 真正的 python.exe(300)；200 的父程序（舊的繪匣，pid 100）已經不在
        let rows = [row(200, 100, "python.exe"), row(300, 200, "python.exe"), row(4, 0, "System")];
        let t = |_: u32| None;
        assert_eq!(chain_top(&rows, 300, &t), Some((vec![300, 200], true)));
        // 父程序還活著、而且不是 python（例如使用者自己的 cmd.exe 或啟動器）：停在這一層，父程序算還在
        let rows = [row(50, 4, "cmd.exe"), row(300, 50, "python.exe")];
        assert_eq!(chain_top(&rows, 300, &t), Some((vec![300], false)));
        // 找不到 owner
        assert_eq!(chain_top(&rows, 999, &t), None);
    }

    #[test]
    fn chain_top_treats_reused_parent_pid_as_gone() {
        // pid 100 現在是別的程式（建立時間比 ComfyUI 晚）：不是真的父程序
        let rows = [row(100, 4, "anima-app.exe"), row(300, 100, "python.exe")];
        let born = |p: u32| Some(if p == 100 { 5_000 } else { 1_000 });
        assert_eq!(chain_top(&rows, 300, &born), Some((vec![300], true)));
        // 真的父程序（比較早出生）還活著＝有人管
        let born = |p: u32| Some(if p == 100 { 500 } else { 1_000 });
        assert_eq!(chain_top(&rows, 300, &born), Some((vec![300], false)));
    }

    #[test]
    fn chain_top_goes_through_zluda_wrapper() {
        let rows = [row(10, 1, "zluda.exe"), row(11, 10, "python.exe")];
        assert_eq!(chain_top(&rows, 11, &|_| None), Some((vec![11, 10], true)));
    }

    #[test]
    fn descendants_collects_whole_tree_once() {
        let rows = [row(1, 0, "a"), row(2, 1, "b"), row(3, 2, "c"), row(4, 1, "d"), row(5, 9, "e"), row(6, 6, "loop")];
        let mut d = descendants(&rows, 1);
        d.sort();
        assert_eq!(d, vec![2, 3, 4]);
        assert!(descendants(&rows, 6).is_empty());
    }

    #[test]
    fn parse_listener_finds_listening_owner_in_any_locale() {
        let out = "\r\n使用中連線\r\n\r\n  協定  本機位址          外部位址            狀態           PID\r\n  TCP    0.0.0.0:135         0.0.0.0:0           LISTENING       1100\r\n  TCP    127.0.0.1:8188      0.0.0.0:0           LISTENING       4242\r\n  TCP    127.0.0.1:8188      127.0.0.1:50000     ESTABLISHED     4242\r\n  TCP    127.0.0.1:50000     127.0.0.1:8188      ESTABLISHED     777\r\n  TCP    127.0.0.1:18188     0.0.0.0:0           接聽            55\r\n";
        assert_eq!(parse_listener(out, 8188), Some(4242));
        assert_eq!(parse_listener(out, 135), Some(1100));
        assert_eq!(parse_listener(out, 18188), Some(55));
        assert_eq!(parse_listener(out, 9999), None);
        // 只有連線沒有在聽（別人連到 8188）不算
        assert_eq!(parse_listener("  TCP    127.0.0.1:50000     127.0.0.1:8188      ESTABLISHED     777\r\n", 8188), None);
    }

    /// 真的建一個 Job，放一個長駐的 ping 進去，Job 一關它就被收掉（含它的子孫）
    #[cfg(windows)]
    #[test]
    fn closing_job_kills_member_and_descendants() {
        use crate::pe::win;
        let job = Job::kill_on_close().expect("建 Job");
        // cmd 底下再開 ping：cmd 是子程序，ping 是孫程序（Job 靠繼承把孫程序也收進來）
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/c", "ping", "-t", "127.0.0.1"]).stdout(std::process::Stdio::null());
        win::no_window(&mut cmd);
        let mut child = cmd.spawn().expect("開 cmd");
        assert!(job.add(&child));
        std::thread::sleep(std::time::Duration::from_millis(800));
        let kids = descendants(&snapshot(), child.id());
        assert!(!kids.is_empty(), "ping 應該是 cmd 的子程序");
        assert!(win::pid_alive(i64::from(kids[0])));
        drop(job);
        for _ in 0..50 {
            if matches!(child.try_wait(), Ok(Some(_))) && !win::pid_alive(i64::from(kids[0])) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = child.kill();
        panic!("Job 關掉之後 cmd／ping 還活著");
    }

    /// 給下面那個測試開的「假繪匣」：建全域 Job、放一個 ping 進去、把 ping 的 pid 寫到檔案，然後睡著等著被強制結束
    #[cfg(windows)]
    #[test]
    #[ignore]
    #[allow(clippy::zombie_processes)] // 故意不 wait：這個假繪匣會被強制結束，ping 要靠 Job 收掉
    fn helper_fake_app() {
        let Some(file) = std::env::var_os("ANIMA_JOB_TEST_PIDFILE") else { return };
        let mut cmd = std::process::Command::new("ping");
        cmd.args(["-t", "127.0.0.1"]).stdout(std::process::Stdio::null());
        crate::pe::win::no_window(&mut cmd);
        let child = cmd.spawn().expect("開 ping");
        assert!(bind_child(&child), "綁進全域 Job 失敗");
        std::fs::write(&file, child.id().to_string()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(120));
    }

    /// 手動驗證的自動版：開一個假繪匣（另一個程序），用 taskkill /F（沒有 /T，跟更新程式直接結束一樣不跑任何收尾）
    /// 強制結束它，它放進全域 Job 的 ping 要跟著消失
    #[cfg(windows)]
    #[test]
    fn force_killed_parent_takes_global_job_members_with_it() {
        use crate::pe::win;
        let dir = std::env::temp_dir().join(format!("anima_job_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pidfile = dir.join("ping.pid");
        let mut parent = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["job::tests::helper_fake_app", "--exact", "--ignored", "--nocapture"])
            .env("ANIMA_JOB_TEST_PIDFILE", &pidfile)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("開假繪匣");
        let mut ping = 0i64;
        for _ in 0..100 {
            if let Some(p) = std::fs::read_to_string(&pidfile).ok().and_then(|s| s.trim().parse().ok()) {
                ping = p;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(ping > 0, "假繪匣沒有寫出 ping 的 pid");
        assert!(win::pid_alive(ping), "ping 應該還活著");
        let st = std::process::Command::new("taskkill").args(["/F", "/PID", &parent.id().to_string()]).output().unwrap();
        assert!(st.status.success(), "taskkill 失敗");
        let _ = parent.wait();
        let mut dead = false;
        for _ in 0..50 {
            if !win::pid_alive(ping) {
                dead = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if !dead {
            win::kill(ping);
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(dead, "假繪匣被強制結束後，ping 還活著＝Job 沒生效");
    }
}
