//! 安裝設定檔、ComfyUI 目錄偵測、自動升級與相容性檢查。

use super::*;
use super::install::run_pip;

// ---------------------------------------------------------------- 設定檔
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub data_root: PathBuf,
    /// 使用者選的 ComfyUI 位置：官方免安裝版 ComfyUI_windows_portable（裡面有 python_embeded、ComfyUI），
    /// 或自己 git clone 的 ComfyUI（main.py 就在裡面，Python 在 venv／.venv）。見 comfy_layout
    pub comfy_dir: PathBuf,
}

impl Config {
    pub fn load(path: &Path) -> Option<Config> {
        let v: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let c = Config {
            data_root: v["data_root"].as_str()?.into(),
            comfy_dir: v["comfy_dir"].as_str()?.into(),
        };
        (c.data_root.is_absolute() && c.comfy_dir.is_absolute()).then_some(c)
    }

    /// 先寫暫存檔再改名（寫到一半當掉不會留下壞掉的設定檔）
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let v = json!({"data_root": self.data_root.to_string_lossy(), "comfy_dir": self.comfy_dir.to_string_lossy()});
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, settings::to_text(&v))?;
        crate::install_fs::rename(&tmp, path)
    }

    pub fn paths(&self, web: &Path) -> Paths {
        Paths::new(&self.data_root, web, Some(comfyui_dir(&self.comfy_dir)))
    }

    /// 能不能直接開始用（資料夾在、ComfyUI 在）。不行的話回傳原因
    pub fn problem(&self) -> Option<String> {
        if !self.data_root.join("data").is_dir() {
            return Some(format!(
                "找不到資料夾 {}",
                self.data_root.join("data").display()
            ));
        }
        comfy_problem(&self.comfy_dir)
    }
}

/// 認得的 ComfyUI 擺法（官方免安裝版、秋葉整合包、StabilityMatrix、Pinokio、SwarmUI、官方桌面版、自己 clone 的）
#[derive(Debug, Clone, PartialEq)]
pub struct ComfyLayout {
    /// models、custom_nodes、input、output 所在的資料夾（官方桌面版是它的資料夾，其他就是 main.py 那層）
    pub root: PathBuf,
    /// ComfyUI 的 main.py
    pub main: PathBuf,
    /// 用來開 ComfyUI 的 python.exe
    pub python: PathBuf,
    /// 官方免安裝版（python_embeded 在外層）：啟動時照官方 bat 加 --windows-standalone-build
    pub portable: bool,
    /// 官方桌面版（舊版 Electron）：程式在安裝資料夾，資料在 root，啟動時加 --base-directory
    pub desktop: bool,
    /// 啟動時的工作資料夾（跟各家啟動器一樣：Python 放外層的在外層開，venv 在 ComfyUI 裡的在 ComfyUI 開）
    pub cwd: PathBuf,
}

/// 是不是 ComfyUI 的程式資料夾：有 main.py，自己 clone 的再多看 nodes.py（只有 main.py 的 Python 專案很多）
pub(super) fn comfy_src(dir: &Path, strict: bool) -> bool {
    dir.join("main.py").is_file() && (!strict || dir.join("nodes.py").is_file())
}

/// 官方桌面版（舊版 Electron）選的資料夾：有 .venv、models，沒有 main.py（程式裝在別處）
pub(super) fn desktop_base(dir: &Path) -> bool {
    crate::paths::venv_python(&dir.join(".venv")).is_file()
        && dir.join("models").is_dir()
        && !comfy_src(dir, false)
        && !comfy_src(&dir.join("ComfyUI"), false)
}

/// 官方桌面版的 ComfyUI 程式（<安裝資料夾>\resources\ComfyUI\main.py）。桌面版是 Electron（NSIS）安裝程式：
/// 預設裝在目前使用者的 %LOCALAPPDATA%\Programs\ComfyUI；選「所有使用者」就在 %ProgramFiles%\ComfyUI（一般是 C:\Program Files\ComfyUI）；
/// 也可能裝在別的資料夾，所以最後再看解除安裝登錄檔（HKCU、HKLM 的 Uninstall，只讀）裡名字有 ComfyUI 的那幾筆記的安裝位置
pub(super) fn desktop_main() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut parents: Vec<PathBuf> = env("LOCALAPPDATA").map(|l| l.join("Programs")).into_iter().collect();
    parents.extend(["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"].iter().filter_map(|k| env(k)));
    parents.push(PathBuf::from(r"C:\Program Files"));
    let mut apps = desktop_apps(&parents);
    apps.extend(uninstall_locations("comfyui"));
    desktop_main_in(&apps)
}

/// 桌面版可能的安裝資料夾：parents 底下的 ComfyUI、@comfyorgcomfyui-electron
pub(super) fn desktop_apps(parents: &[PathBuf]) -> Vec<PathBuf> {
    parents.iter().flat_map(|d| ["ComfyUI", "@comfyorgcomfyui-electron"].map(|app| d.join(app))).collect()
}

/// apps（桌面版的安裝資料夾）裡第一個有 resources\ComfyUI\main.py 的
pub(super) fn desktop_main_in(apps: &[PathBuf]) -> Option<PathBuf> {
    apps.iter().map(|a| a.join("resources").join("ComfyUI").join("main.py")).find(|p| p.is_file())
}

/// 解除安裝登錄檔（HKCU、HKLM、HKLM 的 32 位元那份）裡，顯示名稱含 name（小寫）的程式安裝在哪：InstallLocation，沒有就看 DisplayIcon 的資料夾。
/// 只讀登錄檔
#[cfg(windows)]
pub(super) fn uninstall_locations(name: &str) -> Vec<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ,
        KEY_WOW64_32KEY, KEY_WOW64_64KEY, RRF_RT_REG_SZ,
    };
    let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let text = |h: HKEY, sub: &[u16], val: &str| -> Option<String> {
        let (val, mut buf, mut n) = (w(val), vec![0u16; 1024], 2048u32);
        let r = unsafe { RegGetValueW(h, sub.as_ptr(), val.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut n) };
        if r != 0 {
            return None;
        }
        let s = String::from_utf16_lossy(&buf).trim_end_matches('\0').trim().to_string();
        (!s.is_empty()).then_some(s)
    };
    let key = w(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall");
    let mut out = vec![];
    for (hive, view) in [(HKEY_CURRENT_USER, 0), (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY), (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY)] {
        let mut h: HKEY = std::ptr::null_mut();
        if unsafe { RegOpenKeyExW(hive, key.as_ptr(), 0, KEY_READ | view, &mut h) } != 0 {
            continue;
        }
        for i in 0..2000u32 {
            let (mut buf, mut n) = (vec![0u16; 256], 256u32);
            let r = unsafe { RegEnumKeyExW(h, i, buf.as_mut_ptr(), &mut n, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
            if r != 0 {
                break;
            }
            let mut sub = buf[..n as usize].to_vec();
            sub.push(0);
            if !text(h, &sub, "DisplayName").is_some_and(|d| d.to_lowercase().contains(name)) {
                continue;
            }
            let loc = text(h, &sub, "InstallLocation").map(|s| PathBuf::from(s.trim_matches('"'))).or_else(|| {
                let icon = text(h, &sub, "DisplayIcon")?;
                let exe = icon.trim_start_matches('"').split(['"', ',']).next()?.to_string();
                Path::new(&exe).parent().map(Path::to_path_buf)
            });
            out.extend(loc);
        }
        unsafe { RegCloseKey(h) };
    }
    out
}
#[cfg(not(windows))]
pub(super) fn uninstall_locations(_name: &str) -> Vec<PathBuf> {
    vec![]
}

/// ComfyUI 的資料夾（models、custom_nodes 在這裡）：dir\ComfyUI（免安裝版、秋葉 v1.6 以後）或 dir 自己（clone 的、
/// 秋葉 v1.5 以前、桌面版的資料夾）；都不是就當免安裝版（新下載的會放在 dir\ComfyUI）
pub fn comfyui_dir(dir: &Path) -> PathBuf {
    if !comfy_src(&dir.join("ComfyUI"), false) && (comfy_src(dir, true) || desktop_base(dir)) {
        dir.to_path_buf()
    } else {
        dir.join("ComfyUI")
    }
}

/// 找 Python：d\name\python.exe 或 venv 的 d\name\Scripts\python.exe（Linux 都是 d/name/bin/python，見 paths::python_paths）
pub(super) fn python_in(d: &Path, names: &[&str], venv: bool) -> Option<PathBuf> {
    names
        .iter()
        .flat_map(|n| crate::paths::python_paths(&d.join(n), venv))
        .find(|p| p.is_file())
}

/// 找 ComfyUI 和它的 Python。Python 依序找（dir 是使用者選的資料夾，root 是 main.py 那層，outer 是 root 的上一層）：
/// - outer\python_embeded：官方免安裝版、ComfyUI-Easy-Install、SwarmUI（dlbackend\comfy）
/// - outer\python、root\python：秋葉整合包（v1.6 以後 main.py 在 ComfyUI\，以前直接在外層）
/// - outer\standalone-env：Comfy Desktop 2.0
/// - root、outer 的 venv、.venv、env、.env：自己 clone 的、StabilityMatrix（venv）、Pinokio（env）
/// - 官方桌面版（舊版）：選的資料夾有 .venv、models，程式在 %LOCALAPPDATA%\Programs
///
/// 另外照 comfy.json：手動指定了 python.exe 就優先用它（conda、放在 ComfyUI 外面的 venv、系統 Python 這類自動找不到的）；
/// 設成「我自己開 ComfyUI」時，只要 main.py 在就算找到（python 是空的，生圖站不會去開它）
pub fn comfy_layout(dir: &Path) -> Option<ComfyLayout> {
    comfy_layout_with(dir, &PyOpt::prefs())
}

/// 同上，Python 的選項由呼叫的人給（精靈第二頁的選擇還沒存進 comfy.json）
pub fn comfy_layout_with(dir: &Path, opt: &PyOpt) -> Option<ComfyLayout> {
    layout_with(dir, desktop_main, opt)
}

/// 找 ComfyUI 的 Python 的選項（comfy.json 的 python、external）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PyOpt {
    /// 手動指定的 python.exe（空＝自動找）
    pub python: String,
    /// 「我自己開 ComfyUI」：不用找得到 Python
    pub external: bool,
}

impl PyOpt {
    pub fn prefs() -> PyOpt {
        let p = gpu::prefs();
        PyOpt { python: p.python, external: p.external }
    }
}

/// desktop＝找官方桌面版程式的方法（測試時換成假的位置）
pub(super) fn layout_with(dir: &Path, desktop: impl Fn() -> Option<PathBuf>, opt: &PyOpt) -> Option<ComfyLayout> {
    let root = comfyui_dir(dir);
    if desktop_base(&root) {
        return Some(ComfyLayout {
            main: desktop()?,
            python: crate::paths::venv_python(&root.join(".venv")),
            cwd: root.clone(),
            root,
            portable: false,
            desktop: true,
        });
    }
    if !comfy_src(&root, false) {
        return None;
    }
    let main = root.join("main.py");
    let outer = root.parent().unwrap_or(&root).to_path_buf();
    let found = |python: PathBuf, cwd: &Path, portable: bool| ComfyLayout {
        root: root.clone(),
        main: main.clone(),
        python,
        portable,
        desktop: false,
        cwd: cwd.to_path_buf(),
    };
    let auto = (|| {
        if let Some(p) = python_in(&outer, &["python_embeded"], false) {
            return Some(found(p, &outer, true));
        }
        for (d, names) in [(&outer, &["python", "standalone-env"][..]), (&root, &["python", "python_embeded"][..])] {
            if let Some(p) = python_in(d, names, false) {
                return Some(found(p, d, false));
            }
        }
        const VENVS: [&str; 4] = ["venv", ".venv", "env", ".env"];
        for d in [&root, &outer] {
            if let Some(p) = python_in(d, &VENVS, true) {
                return Some(found(p, &root, false));
            }
        }
        // conda 環境：python.exe 直接在環境資料夾根目錄（沒有 Scripts）
        for d in [&root, &outer] {
            if let Some(p) = python_in(d, &VENVS, false) {
                return Some(found(p, &root, false));
            }
        }
        None
    })();
    // 手動指定的 python.exe（檔案不見了、或不是 python.exe 就當沒指定）
    let manual = Some(opt.python.trim()).filter(|s| !s.is_empty() && gpu::check_python(s).is_ok()).map(PathBuf::from);
    if let Some(py) = manual {
        return Some(match auto {
            Some(a) if a.python == py => a,
            _ => found(py, &root, false),
        });
    }
    // 「我自己開」：生圖站不開 ComfyUI，不用 Python
    auto.or_else(|| opt.external.then(|| found(PathBuf::new(), &root, false)))
}

pub(super) fn comfy_ok(dir: &Path) -> bool {
    comfy_layout(dir).is_some()
}

/// 掃硬碟找 ComfyUI 用：dir 本身就是一份安裝（Python 放外層的整包，或 clone 的 ComfyUI 資料夾）。
/// 只是「裡面有一個 ComfyUI」的上層資料夾（例如 D:\AI\ComfyUI 的 D:\AI）不算，要繼續往下找
pub(super) fn comfy_install(dir: &Path) -> bool {
    // 手動指定的 python 只對現在設定的那份有效，掃別的資料夾不能套用
    comfy_layout_with(dir, &PyOpt::default()).is_some_and(|l| {
        l.root == dir || (l.root == dir.join("ComfyUI") && l.python.starts_with(dir) && !l.python.starts_with(&l.root))
    })
}

/// 不能用的原因（能用＝None）
pub fn comfy_problem(dir: &Path) -> Option<String> {
    comfy_problem_with(dir, &PyOpt::prefs())
}

pub(super) fn comfy_problem_with(dir: &Path, opt: &PyOpt) -> Option<String> {
    if comfy_layout_with(dir, opt).is_some() {
        return None;
    }
    let root = comfyui_dir(dir);
    Some(if desktop_base(&root) {
        format!(
            "{} 看起來是 ComfyUI 桌面版的資料夾，但找不到桌面版的程式（%LOCALAPPDATA%\\Programs\\ComfyUI）",
            dir.display()
        )
    } else if comfy_src(&root, false) {
        let bad = Some(opt.python.trim()).filter(|s| !s.is_empty()).and_then(|s| gpu::check_python(s).err());
        format!(
            "{} 有 ComfyUI，但找不到它的 Python（python_embeded、python、venv、.venv、env 都沒有）{}。ComfyUI 的 Python 放在別的地方（conda 環境、外面的 venv、系統 Python）的話，可以到「ComfyUI 啟動方式」（精靈第二頁「自己指定」底下也有）指定 python.exe，或選「我自己開」（生圖站只連過去，不用 Python）",
            dir.display(),
            bad.map(|e| format!("；你指定的 python.exe 也不能用（{e}）")).unwrap_or_default()
        )
    } else {
        format!("{} 裡找不到 ComfyUI（main.py）", dir.display())
    })
}

/// 掃三層找不到的固定位置：官方桌面版記的資料夾、Comfy Desktop 2.0、StabilityMatrix 的預設位置
pub(super) fn known_installs() -> Vec<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut out = vec![];
    if let Some(appdata) = env("APPDATA") {
        let cfg = appdata.join("ComfyUI").join("config.json");
        if let Some(base) = std::fs::read(&cfg)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v["basePath"].as_str().map(PathBuf::from))
        {
            out.push(base);
        }
        out.extend(children(&appdata.join("StabilityMatrix").join("Data").join("Packages")));
    }
    if let Some(local) = env("LOCALAPPDATA") {
        out.extend(children(&local.join("Comfy-Desktop").join("ComfyUI-Installs")));
    }
    out
}

pub(super) fn children(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect()
}

/// 各家啟動器放在深處的 ComfyUI（掃到 x 的時候順便看）：Pinokio、StabilityMatrix 免安裝模式、SwarmUI
pub(super) fn nested_installs(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![dir.join("api").join("comfy.git").join("app"), dir.join("dlbackend").join("comfy")];
    out.extend(children(&dir.join("Data").join("Packages")));
    out
}

/// 使用者選了整包的最外層、ComfyUI 其實在裡面（StabilityMatrix、Pinokio、SwarmUI、多包一層的整合包）：找出來給精靈換掉
pub(super) fn inner_install(dir: &Path) -> Option<PathBuf> {
    nested_installs(dir).into_iter().chain(children(dir)).find(|d| comfy_install(d))
}

/// ComfyUI 的程式資料夾（main.py 那層；官方桌面版跟資料分開放）
pub(super) fn comfy_code(dir: &Path) -> PathBuf {
    comfy_layout(dir)
        .and_then(|l| l.main.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| comfyui_dir(dir))
}

/// 只查引擎能力時跟啟動器使用相同選擇；原版位置仍是模型、外掛和回退的基準。
pub(super) fn effective_layout(dir: &Path, opt: &PyOpt) -> Option<ComfyLayout> {
    let base = comfy_layout_with(dir, opt)?;
    if opt.external || !opt.python.is_empty() {
        return Some(base);
    }
    Some(super::versions::selected(&base).unwrap_or(base))
}

pub(super) fn version_in(code: &Path) -> Option<String> {
    let s = std::fs::read_to_string(code.join("comfyui_version.py")).ok()?;
    let line = s
        .lines()
        .find(|l| l.trim_start().starts_with("__version__"))?;
    Some(line.split(['"', '\'']).nth(1)?.to_string())
}

pub(super) fn comfy_version(dir: &Path) -> Option<String> {
    let layout = effective_layout(dir, &PyOpt::prefs());
    let code = layout.as_ref().and_then(|l| l.main.parent());
    version_in(code.unwrap_or(&comfyui_dir(dir)))
}

/// "0.38.0"、"v0.4.1"、"0.38.0.dev1" → (0, 38, 0)；看不懂＝None
pub(super) fn version_parts(v: &str) -> Option<(u32, u32, u32)> {
    let mut it = v.trim().trim_start_matches('v').split('.').map(|x| x.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().ok());
    Some((it.next()??, it.next()??, it.next().flatten().unwrap_or(0)))
}

/// 這個 ComfyUI 版本比生圖站要的（COMFY_MIN_VERSION）舊嗎？版本讀不到＝不知道，不算舊（不亂提醒）
pub fn comfy_too_old(version: Option<&str>) -> bool {
    version_parts(COMFY_MIN_VERSION).zip(version.and_then(version_parts)).is_some_and(|(min, v)| v < min)
}

/// 這份 ComfyUI 要不要（能不能）由精靈升級到 COMFY_VERSION：官方免安裝版（python_embeded＋git 資料夾）、不是桌面版、
/// 版本讀得到而且比 COMFY_VERSION 舊。自己 clone 的、桌面版、秋葉這類不動（升級方式各不同，亂動會壞）
pub fn comfy_upgradable(comfy_dir: &Path) -> bool {
    let Some(l) = comfy_layout(comfy_dir) else { return false };
    let code = comfy_code(comfy_dir);
    l.portable
        && !super::versions::pinned(&l)
        && !l.desktop
        && code.join(".git").is_dir()
        && version_parts(COMFY_VERSION).zip(comfy_version(comfy_dir).as_deref().and_then(version_parts)).is_some_and(|(want, v)| v < want)
}

/// 把官方免安裝版的 ComfyUI 程式（code＝ComfyUI 資料夾）升級到 COMFY_VERSION，開站自動升級和安裝精靈共用：
/// ① comfy_upgrade.py --req-only 讀出新版要的套件 → ② pip 先裝好 → ③ 都成功才換程式（自己改過、會被蓋掉的檔先備份到 backup）。
/// ①② 失敗時程式還是舊版，照樣開得起來（沒網路的人不會被升級弄壞）
pub fn upgrade_comfy_code(python: &Path, code: &Path, res: &Path, backup: &Path) -> Result<(), String> {
    let script = res.join("extras").join("comfy_upgrade.py");
    let s = |x: &Path| x.to_string_lossy().to_string();
    let tag = format!("v{COMFY_VERSION}");
    let req = std::env::temp_dir().join(format!("anima_comfy_req_{}.txt", std::process::id()));
    let never = || false;
    run_pip(python, &["-s".into(), s(&script), s(code), tag.clone(), s(backup), "--req-only".into(), s(&req)], None, never)
        .map_err(|e| format!("讀不到新版要的套件（ComfyUI 沒動）：{e}"))?;
    let r = run_pip(python, &["-s".into(), "-m".into(), "pip".into(), "install".into(), "--no-warn-script-location".into(), "-r".into(), s(&req)], None, never);
    let _ = std::fs::remove_file(&req);
    r.map_err(|e| format!("新版要的套件裝不起來（ComfyUI 還是舊版）：{e}"))?;
    run_pip(python, &["-s".into(), s(&script), s(code), tag, s(backup)], None, never).map_err(|e| format!("換新版程式失敗：{e}"))
}

/// 升級時換掉的舊檔放哪：ComfyUI 程式資料夾旁邊的 待刪除\ComfyUI升級備份_<時間>
pub(super) fn upgrade_backup(code: &Path) -> PathBuf {
    code.parent().unwrap_or(code).join("待刪除").join(format!("ComfyUI升級備份_{}", chrono::Local::now().format("%Y%m%d_%H%M%S")))
}

/// 保留使用者自行選定的引擎；0.43 以上可明選維護或並存，不在啟動時升級。
pub fn auto_upgrade_needed(comfy_dir: &Path) -> bool {
    let opt = PyOpt::prefs();
    !opt.external && opt.python.is_empty()
        && comfy_version(comfy_dir).as_deref().and_then(version_parts).is_some_and(|v| v < (0, 43, 0))
        && comfy_upgradable(comfy_dir)
}

/// 開站前升級舊環境；不適用＝None，失敗仍保留舊程式。
pub fn auto_upgrade_comfy(comfy_dir: &Path, res: &Path) -> Option<Result<(), String>> {
    if !auto_upgrade_needed(comfy_dir) {
        return None;
    }
    let l = comfy_layout(comfy_dir)?;
    let code = comfy_code(comfy_dir);
    Some(upgrade_comfy_code(&l.python, &code, res, &upgrade_backup(&code)))
}

/// 開站時檢查 A 卡的 ROCm 10 PyTorch 有沒有這張卡的架構（main.rs 在開 ComfyUI 之前呼叫；ComfyUI 已經開著、「我自己開 ComfyUI」的不要叫）。
/// 2026-11-05 回報：RX 6750 GRE（gfx1031）每次生圖都 hipErrorInvalidImage／invalid kernel file，精靈的架構可能選錯、或 kpack 不完整。
/// 精靈手動選錯的改回偵測到的；PyTorch 已經是 ROCm 10 版就只補這幾個架構的 device 套件（約 100MB，--force-reinstall --no-deps）。
/// pip 說裝好、檔案卻還是不齊的那一組（torch 版本＋架構）記下來不再重抓；網路斷掉、連不上這類失敗下次開站會再試。
/// 不用修＝None；修了＝Some(結果說明)
pub fn auto_fix_rocm10(comfy_dir: &Path) -> Option<Result<String, String>> {
    let prefs = gpu::prefs();
    if prefs.external || prefs.cpu || prefs.gpu == "own" {
        return None;
    }
    let l = comfy_layout(comfy_dir).filter(|l| l.portable && l.cwd.join("run_amd_gpu.bat").is_file())?;
    let (gpus, ok) = gpu::detect(false);
    // RX 6000 這一族只認 gfx103X 專用套件（多架構 ROCm 10 的 gfx103x device 套件就算在，也當作沒有：2026-11-05 回報它跑不動）
    let mut have: Vec<String> = gpu::rocm10_devices(&l.python).into_iter().filter(|g| !gpu::is_gfx103(g)).collect();
    if gpu::gfx103_installed(&l.python) {
        have.extend(gpu::ROCM10_GFX.iter().filter(|g| gpu::is_gfx103(g)).map(|g| g.to_string()));
    }
    let (missing, fix) = gpu::rocm10_repair(&gpus, ok, &prefs, &have);
    let mut said = vec![];
    if let Some(g) = &fix {
        let p = gpu::Prefs { amd_gfx: g.clone(), ..prefs.clone() };
        if gpu::save_prefs(&p).is_ok() {
            said.push(format!("精靈選的 A 卡架構（{}）跟偵測到的顯示卡對不上，改成{}", prefs.amd_gfx, if g.is_empty() { "自動偵測".to_string() } else { g.clone() }));
        }
    }
    // PyTorch 整個不見（換到一半被打斷、自己 pip uninstall）：rocm10_needed 和精靈都說「要補」，這裡以前拿到空字串就靜靜跳過，
    // ComfyUI 每次都開不起來又沒人講原因。整包重裝約 1.1GB，交給「安裝與修復」，這裡只把話講清楚
    let Some(build) = gpu::torch_build(&l.python) else {
        if missing.is_empty() {
            return (!said.is_empty()).then(|| Ok(said.join("；")));
        }
        said.push("這份 ComfyUI 的 PyTorch 不見了（可能上次安裝到一半被打斷）：請到「設定 → 安裝與修復…」按安裝，會把它裝回來".into());
        return Some(Err(said.join("；")));
    };
    // 免安裝版原本的 ROCm 7.2 本身就有的架構（RX 7000／9000…）不用補；老手自己換的別種 ROCm 版不碰（跟 rocm10_needed 一樣）
    let missing: Vec<String> = match &build {
        b if b.starts_with("rocm10") || *b == format!("rocm{}", gpu::GFX103_ROCM) => missing,
        b if b.starts_with("rocm7.2") => missing.into_iter().filter(|g| !gpu::PORTABLE_GFX.contains(&g.as_str())).collect(),
        _ => vec![],
    };
    if missing.is_empty() {
        return (!said.is_empty()).then(|| Ok(said.join("；")));
    }
    let key = format!("{build} {}", missing.join(","));
    let mark = gpu::prefs_sibling("rocm10_fix.txt");
    if mark.as_ref().and_then(|m| std::fs::read_to_string(m).ok()).is_some_and(|s| s.trim() == key) {
        return (!said.is_empty()).then(|| Ok(said.join("；")));
    }
    if gpu::gfx103_family(&missing) {
        // RX 6000：整組換成 gfx103X 專用套件（約 1.1GB，不用 HIP SDK、不用系統管理員）
        crate::launcher::set_note(Some(format!("正在把 PyTorch 換成 RX 6000 專用版（{}，約 1.1GB，只要換一次），好了會自己開 ComfyUI", missing.join("、"))));
        let r = install_gfx103(&l.python, &["--index-url", gpu::GFX103_INDEX]);
        crate::launcher::set_note(None);
        return Some(match r {
            Ok(()) if gpu::gfx103_installed(&l.python) => {
                said.push("PyTorch 換成 RX 6000 專用版（gfx103X）了".into());
                Ok(said.join("；"))
            }
            Ok(()) => {
                if let Some(m) = &mark {
                    let _ = std::fs::write(m, &key);
                }
                said.push("pip 說裝好了，但還是找不到 RX 6000 專用版的套件".into());
                Err(said.join("；"))
            }
            Err(e) => {
                said.push(format!("換 RX 6000 專用版 PyTorch 失敗（下次開繪匣會再試）：{e}"));
                Err(said.join("；"))
            }
        });
    }
    let Some(specs) = gpu::rocm10_device_specs(&l.python, &missing) else {
        // 還是免安裝版原本的 ROCm 7.2（沒有這張卡）：要整包換 ROCm 10（約 1.1GB），交給「安裝與修復」
        said.push(format!("這份 ComfyUI 的 PyTorch（{build}）沒有這張卡的架構（{}）：請到「設定 → 安裝與修復…」按安裝，會換成支援這張卡的版本", missing.join("、")));
        return Some(Err(said.join("；")));
    };
    crate::launcher::set_note(Some(format!("正在補裝這張 A 卡（{}）的 PyTorch 套件（約 100MB），好了會自己開 ComfyUI", missing.join("、"))));
    let mut args: Vec<String> = ["-s", "-m", "pip", "install", "--disable-pip-version-check", "--no-input", "--no-warn-script-location", "--index-url", gpu::ROCM10_INDEX, "--force-reinstall", "--no-deps"]
        .map(String::from)
        .to_vec();
    args.extend(specs);
    let r = run_pip(&l.python, &args, None, || false);
    crate::launcher::set_note(None);
    let now = gpu::rocm10_devices(&l.python);
    match r {
        Ok(()) if missing.iter().all(|g| now.contains(g)) => {
            said.push(format!("補裝好 A 卡架構 {} 的 PyTorch 套件", missing.join("、")));
            Some(Ok(said.join("；")))
        }
        Ok(()) => {
            // 重抓也不會比較好：記下來，下次開站不再每次抓 100MB
            if let Some(m) = &mark {
                let _ = std::fs::write(m, &key);
            }
            said.push(format!("pip 說裝好了，但還是找不到架構 {} 的套件", missing.join("、")));
            Some(Err(said.join("；")))
        }
        Err(e) => {
            // 多半是網路（大陸連 AMD 套件庫不穩）：不記，下次開站再試
            said.push(format!("補裝 A 卡架構 {} 的 PyTorch 套件失敗（下次開繪匣會再試）：{e}", missing.join("、")));
            Some(Err(said.join("；")))
        }
    }
}

/// 裝 RX 6000 專用（gfx103X）PyTorch：source＝["--index-url", 網址]（線上）或 ["--no-index", "--find-links", 資料夾]（精靈先下載好的）。
/// 全部 --force-reinstall --no-deps，裝好再移掉多架構 ROCm 10／ROCm 7.2 留下的函式庫套件（兩套 ROCm 互搶）
pub(super) fn install_gfx103(python: &Path, source: &[&str]) -> Result<(), String> {
    let mut args: Vec<String> = ["-s", "-m", "pip", "install", "--disable-pip-version-check", "--no-input", "--no-warn-script-location", "--force-reinstall", "--no-deps"]
        .map(String::from)
        .to_vec();
    args.extend(source.iter().map(|s| s.to_string()));
    args.extend(gpu::gfx103_specs());
    run_pip(python, &args, None, || false)?;
    let old = gpu::rocm10_leftovers(python);
    if old.is_empty() {
        return Ok(());
    }
    let mut un: Vec<String> = ["-s", "-m", "pip", "uninstall", "-y", "--disable-pip-version-check"].map(String::from).to_vec();
    un.extend(old);
    run_pip(python, &un, None, || false).map_err(|e| format!("移掉舊的 ROCm 套件失敗：{e}"))
}

/// 這份 ComfyUI 能不能跑 MOSS-Image。官方正式版到 0.40.0 都還沒有（2026-10-30 查），只有 2026-10-16 之後的 master 有
#[derive(Debug, PartialEq)]
pub enum MossSupport {
    /// nodes.py 的 CLIPLoader 認得 moss_image（官方 master，或補丁蓋好了）
    Ready,
    /// 0.38.0：安裝時會把程式附的補丁蓋進去
    Patchable,
    /// 官方桌面版（讀不到版本＝None）：程式在它自己的安裝資料夾，桌面版更新時會整個換掉，不去改
    Desktop(Option<String>),
    /// 別的版本（讀不到版本＝None）：補丁是 0.38.0 的，蓋到別版會壞
    Unsupported(Option<String>),
}

impl MossSupport {
    /// 不能用的原因和解法（能用、或安裝時會補好＝None）
    pub fn problem(&self) -> Option<String> {
        match self {
            MossSupport::Ready | MossSupport::Patchable => None,
            MossSupport::Desktop(v) => Some(format!(
                "ComfyUI 桌面版（{}）還沒有 MOSS-Image 支援，生圖站也不去改桌面版的程式：要用 MOSS 請等桌面版更新到含 MOSS 的版本，或在安裝精靈第二頁選「自動下載 ComfyUI」另外裝一份；模型檔不用重新下載",
                version_label(v)
            )),
            MossSupport::Unsupported(v) => Some(format!(
                "這份 ComfyUI（{}）的程式還沒有 MOSS-Image 支援（官方正式版 0.43.0 起內建）。解法：官方免安裝版在「安裝與修復」勾「維護繪圖環境」升級；自己 clone 的切到 v0.43.0 以後（git checkout v0.43.0）再裝 requirements.txt；別的整合包用它自己的更新器更新到 0.43 以後；或在安裝精靈第二頁選「自動下載 ComfyUI」另外裝一份。模型檔不用重新下載",
                version_label(v)
            )),
        }
    }
}

/// 「版本 0.40.0」；讀不到＝「讀不到版本」
pub(super) fn version_label(v: &Option<String>) -> String {
    v.as_deref().map(|v| format!("版本 {v}")).unwrap_or_else(|| "讀不到版本".into())
}

/// 看 nodes.py 的 CLIPLoader 有沒有 moss_image。只看 nodes_moss_image.py 在不在不準：ComfyUI 更新會把改過的 nodes.py 換回官方版，
/// 沒被 git 追蹤的 nodes_moss_image.py 卻留著（2026-10-30 有人這樣中招）
pub fn moss_support(comfy_dir: &Path) -> MossSupport {
    let layout = effective_layout(comfy_dir, &PyOpt::prefs());
    let code = layout.as_ref().and_then(|l| l.main.parent());
    moss_support_in(code.unwrap_or(&comfyui_dir(comfy_dir)), layout.as_ref().is_some_and(|l| l.desktop))
}

pub(super) fn moss_support_in(code: &Path, desktop: bool) -> MossSupport {
    let version = version_in(code);
    if std::fs::read_to_string(code.join("nodes.py")).is_ok_and(|s| s.contains("\"moss_image\"")) {
        // 0.38 上的舊版補丁（2026-10-30 以前）沒有 MOSS 編輯節點：再蓋一次新補丁
        let edit = std::fs::read_to_string(code.join("comfy_extras").join("nodes_moss_image.py")).is_ok_and(|s| s.contains("TextEncodeMOSSImageEdit"));
        let old_patch = version.as_deref() == Some("0.38.0") && !desktop;
        return if edit || !old_patch { MossSupport::Ready } else { MossSupport::Patchable };
    }
    if desktop {
        return MossSupport::Desktop(version);
    }
    match version {
        Some(v) if v == "0.38.0" => MossSupport::Patchable,
        v => MossSupport::Unsupported(v),
    }
}

