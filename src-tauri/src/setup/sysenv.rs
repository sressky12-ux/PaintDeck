//! 系統元件（VC++ Redistributable）、記憶體偵測與防休眠守衛。

use super::*;

// ---------------------------------------------------------------- 電腦要有的元件
/// VC++ v14 執行階段（x64）：ComfyUI 的 PyTorch、反推的 onnxruntime.dll、AI 改寫的 ggml-cuda.dll 都要 msvcp140.dll，
/// 生圖站只附了 vcruntime140.dll。微軟的永久網址（2026-10-21 指到 VS 2026 版，約 18MB）
pub(super) const VCREDIST_URL: &str = "https://aka.ms/vc14/vc_redist.x64.exe";
/// 14.40 以前的 msvcp140 配新版 MSVC（VS 2022 17.10 以後）編的程式，std::mutex 會當掉
pub(super) const VCREDIST_MIN: (u32, u32) = (14, 40);
/// 裝了哪一版 VC++ v14 執行階段（微軟文件說的登錄檔 HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64），沒裝＝None
#[cfg(windows)]
pub fn vcredist_version() -> Option<(u32, u32, u32)> {
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY,
    };
    let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key = w(r"SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64");
    let get = |view: u32, name: &str| -> Option<u32> {
        let (mut v, mut n) = (0u32, 4u32);
        let name = w(name);
        let r = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD | view,
                std::ptr::null_mut(),
                (&mut v as *mut u32).cast(),
                &mut n,
            )
        };
        (r == 0).then_some(v)
    };
    [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY].into_iter().find_map(|view| {
        (get(view, "Installed")? == 1).then_some(())?;
        Some((get(view, "Major")?, get(view, "Minor")?, get(view, "Bld").unwrap_or(0)))
    })
}
#[cfg(not(windows))]
pub fn vcredist_version() -> Option<(u32, u32, u32)> {
    None
}

/// VC++ 執行階段夠新、而且 msvcp140.dll 真的在系統資料夾
pub fn vcredist_ok() -> bool {
    // VC++ 執行階段只有 Windows 要
    if !cfg!(windows) {
        return true;
    }
    let sys = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    vcredist_version().is_some_and(|(a, b, _)| (a, b) >= VCREDIST_MIN) && sys.join("System32").join("msvcp140.dll").is_file()
}

/// 等 VC++ 安裝程式超過這麼久還沒結果，就提醒使用者看一下工作列
pub(super) const VC_UAC_HINT_AFTER: Duration = Duration::from_secs(20);
pub(super) const VC_UAC_HINT: &str = "還在等：Windows 的權限確認視窗（問「要允許這個應用程式變更您的裝置嗎」）可能在背景跳出來了，請看一下工作列有沒有閃爍的圖示，點開按「是」。不想裝的話按「停止下載」";

/// vc_redist 的結束代碼 → 成功（要不要重開機）或給人看的原因
pub(crate) fn vcredist_result(code: u32) -> Result<bool, String> {
    match code {
        0 | 1638 => Ok(false), // 1638：已經有一樣或更新的版本
        3010 | 1641 => Ok(true), // 裝好了，重開機後才完全生效
        1602 | 1223 => Err("安裝被取消了（系統確認視窗按了「否」）".into()),
        c => Err(format!("安裝失敗（代碼 {c}）")),
    }
}

/// 用檔案總管的方式開程式（需要系統管理員權限的會跳 UAC 確認視窗），等它結束、回傳結束代碼。
/// std::process::Command 開不了要提升權限的程式（錯誤 740），所以用 ShellExecuteEx。
/// 等程式結束時每 0.5 秒看一次 abandon：變成 true 就不等了（回「已取消」；程式本身已經在跑的話不會被砍，裝完就裝完）。
/// 注意 ShellExecuteEx 本身會一直卡到使用者回答 UAC 視窗：呼叫端要放在另一條執行緒，才能在等的時候被「停止」打斷（install_vcredist）
#[cfg(windows)]
pub fn run_and_wait(exe: &Path, args: &str, abandon: &AtomicBool) -> Result<u32, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let w = |s: &std::ffi::OsStr| {
        use std::os::windows::ffi::OsStrExt;
        s.encode_wide().chain([0]).collect::<Vec<u16>>()
    };
    if !exe.is_file() {
        return Err(format!("找不到 {}", exe.display()));
    }
    let (file, params) = (w(exe.as_os_str()), w(std::ffi::OsStr::new(args)));
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    info.nShow = SW_SHOWNORMAL;
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let e = unsafe { GetLastError() };
        return if e == 1223 { Ok(1223) } else { Err(format!("開不了 {}（錯誤 {e}）", exe.display())) };
    }
    if info.hProcess.is_null() {
        return Err(format!("開不了 {}", exe.display()));
    }
    let mut code = 0u32;
    unsafe {
        while WaitForSingleObject(info.hProcess, 500) == WAIT_TIMEOUT {
            if abandon.load(Ordering::SeqCst) {
                CloseHandle(info.hProcess);
                return Err("已取消".into());
            }
        }
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
    }
    Ok(code)
}
#[cfg(not(windows))]
pub fn run_and_wait(_exe: &Path, _args: &str, _abandon: &AtomicBool) -> Result<u32, String> {
    Err("只有 Windows 能用".into())
}

// ---------------------------------------------------------------- 記憶體、安裝期間不讓電腦睡著
#[cfg(windows)]
#[repr(C)]
pub(super) struct MemoryStatusEx {
    pub(super) length: u32,
    pub(super) load: u32,
    pub(super) total_phys: u64,
    pub(super) avail_phys: u64,
    pub(super) total_page: u64,
    pub(super) avail_page: u64,
    pub(super) total_virt: u64,
    pub(super) avail_virt: u64,
    pub(super) avail_ext: u64,
}
#[cfg(windows)]
extern "system" {
    fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
    fn SetThreadExecutionState(flags: u32) -> u32;
}

pub(crate) fn ram_available() -> Option<u64> {
    #[cfg(windows)]
    {
        let mut m: MemoryStatusEx = unsafe { std::mem::zeroed() };
        m.length = std::mem::size_of::<MemoryStatusEx>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 { return Some(m.avail_phys); }
    }
    #[cfg(target_os = "linux")]
    if let Ok(info)=std::fs::read_to_string("/proc/meminfo") {
        return info.lines().find_map(|s|s.strip_prefix("MemAvailable:")?.split_whitespace().next()?.parse::<u64>().ok()?.checked_mul(1024));
    }
    None
}

/// 這台電腦的記憶體（RAM）總量，位元組。問不到＝None。
/// 測試用：環境變數 ANIMA_FAKE_RAM_GB＝假的記憶體大小（GB，可以有小數）
pub fn ram_total() -> Option<u64> {
    if let Some(g) = std::env::var("ANIMA_FAKE_RAM_GB").ok().and_then(|v| v.trim().parse::<f64>().ok()).filter(|g| *g > 0.0) {
        return Some((g * (1u64 << 30) as f64) as u64);
    }
    #[cfg(windows)]
    {
        let mut m: MemoryStatusEx = unsafe { std::mem::zeroed() };
        m.length = std::mem::size_of::<MemoryStatusEx>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 && m.total_phys > 0 {
            return Some(m.total_phys);
        }
    }
    None
}

/// 這台電腦夠不夠力（精靈第三頁決定預設要不要只裝動漫）：顯存 8GB 以下、記憶體 16GB 以下都算「低配」；
/// 記憶體不到 16GB（Windows 顯示的總量會比貼紙上的少一點：16GB 的電腦常顯示 15.x，有內顯分走的更少，這裡抓 15GB）另外提醒會很慢。
/// 顯存取所有顯示卡裡最大的（N 卡加內顯，看 N 卡）；不知道顯存（偵測失敗、沒有顯示卡）不算低。
pub(super) fn lite_view(gpus: &[Value], ram: Option<u64>) -> Value {
    const GIB: u64 = 1 << 30;
    let vram_mb = gpus.iter().filter_map(|g| g["vram_mb"].as_i64()).filter(|&m| m > 0).max();
    // 8GB 的卡回報 8188～8192，留一點空間
    let low_vram = vram_mb.is_some_and(|m| m <= 8704);
    let low_ram = ram.is_some_and(|r| r <= 17 * GIB);
    let tiny_ram = ram.is_some_and(|r| r < 15 * GIB);
    json!({"ram": ram, "vram_mb": vram_mb, "low_vram": low_vram, "low_ram": low_ram, "tiny_ram": tiny_ram, "lite": low_vram || low_ram})
}

/// 安裝期間不讓 Windows 睡著（下載動輒幾十 GB，睡著就斷線）。SetThreadExecutionState 只管「呼叫的那條執行緒」，
/// 所以另開一條專用執行緒設定、等放掉（或結束、取消、失敗、當掉：執行緒結束 Windows 也會自己恢復）再恢復
pub struct SleepGuard {
    pub(super) release: Option<std::sync::mpsc::Sender<()>>,
    pub(super) thread: Option<std::thread::JoinHandle<()>>,
}

/// 現在有幾個 SleepGuard 在擋睡眠（測試用）
pub(super) static AWAKE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl SleepGuard {
    pub fn start() -> SleepGuard {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let (ready_tx, ready) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("anima-keep-awake".into())
            .spawn(move || {
                #[cfg(windows)]
                unsafe {
                    // ES_CONTINUOUS | ES_SYSTEM_REQUIRED
                    SetThreadExecutionState(0x8000_0000 | 0x0000_0001);
                }
                AWAKE.fetch_add(1, Ordering::SeqCst);
                let _ = ready_tx.send(());
                let _ = wait.recv(); // 發送端放掉（或送了訊號）就往下
                #[cfg(windows)]
                unsafe {
                    SetThreadExecutionState(0x8000_0000); // ES_CONTINUOUS：清掉
                }
                AWAKE.fetch_sub(1, Ordering::SeqCst);
            })
            .ok();
        let _ = ready.recv_timeout(Duration::from_secs(2));
        SleepGuard { release: Some(release), thread }
    }
}

impl Drop for SleepGuard {
    fn drop(&mut self) {
        drop(self.release.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
