//! 訓練台的「在哪煉」這一半：本機訓練器的安裝、跟訓練小幫手（resources\train\agent.py）講話、RunPod 訓練機、C 站訓練 API、驗收。
//! 專案／訓練圖／描述在 api_train.rs；純邏輯在 crate::train。
//!
//! - GET  /api/train/trainer[?size=1]、POST /api/train/trainer/install、POST /api/train/trainer/remove {confirm}
//! - POST /api/train/{id}/quote {target, gpu?, upload_ok?}：報價（雲端＝估計；C 站＝試算，會先上傳訓練圖）
//! - POST /api/train/{id}/start {target, confirm?, model?, url?, token?, gpu?, max_cost?}
//! - GET  /api/train/{id}/sample/{file}
//! - POST /api/train/{id}/compare {params, strengths?, epochs?}：對照表（每一版 × 每個強度，同種子）
//! - POST /api/train/{id}/adopt {epoch, strength}：就用這版（寫 LoRA 資訊）
use super::api_train::{emit, engine_of, kohaku_defaults, kohaku_gpu, fam_of, job_begin, job_end, job_kind, live, load, pdir, read_caption, training_id, update, vram_gb};
use super::{bad, blocking, file_response, internal, not_found, ok, train_kohaku, ApiError, ApiResult, Body, Shared};
use crate::director::tx;
use crate::train::{self, Fam};
use axum::extract::{Path as UrlPath, Query, State};
use base64::Engine;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_util::sync::CancellationToken;

const CIVITAI_API: &str = "https://orchestration.civitai.com/v2/consumer";
const CIVITAI_DONE: [&str; 4] = ["succeeded", "failed", "expired", "canceled"];
const RUNPOD_POD: &str = "anima-train";
const RUNPOD_PORT: u16 = 8000;
/// 花錢的地方：開始前一定要 confirm
const PAID: [&str; 3] = ["runpod", "civitai", "modelscope"];

// ================================================================ 本機訓練器

#[derive(Default)]
struct Install {
    busy: bool,
    log: Vec<String>,
    error: String,
}

static INSTALL: LazyLock<Mutex<Install>> = LazyLock::new(|| Mutex::new(Install::default()));
static TOOLKIT_OPERATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
// 讓訓練啟動時的環境檢查與 job_begin，和移除時的 training_id 檢查與刪檔互斥。
static TRAINER_FILES: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

fn inst() -> std::sync::MutexGuard<'static, Install> {
    INSTALL.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn trainer_dir(app: &Shared) -> PathBuf {
    app.paths.root.join("trainer")
}

fn toolkit_dir(app: &Shared) -> PathBuf {
    trainer_dir(app).join("ai-toolkit")
}

/// 訓練器自己的 Python（ai-toolkit 的安裝管理器建在它資料夾裡的 .venv）
fn venv_python(toolkit: &Path) -> Option<PathBuf> {
    [".venv", "venv"]
        .iter()
        .map(|v| if cfg!(windows) { toolkit.join(v).join("Scripts").join("python.exe") } else { toolkit.join(v).join("bin").join("python") })
        .find(|p| p.is_file())
}

fn installed(app: &Shared) -> bool {
    trainer_dir(app).join("installed.json").is_file() && venv_python(&toolkit_dir(app)).is_some()
}

pub(super) fn trainer_view(app: &Shared) -> Value {
    let i = inst();
    let toolkit = json!({
        "installed": installed(app), "busy": i.busy, "error": i.error, "log": i.log.iter().rev().take(15).rev().collect::<Vec<_>>(),
        "commit": train::TOOLKIT_COMMIT, "dir": trainer_dir(app).to_string_lossy(), "download_gb": 8,
    });
    drop(i);
    let mut v = toolkit.clone();
    v["engines"] = json!({"toolkit": toolkit, "kohakumoss": train_kohaku::kohaku_view(app)});
    v
}

fn dir_size(dir: &Path, toolkit_root: bool) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !toolkit_root || !e.file_name().eq_ignore_ascii_case("kohakumoss"))
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path(), false),
            Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

pub async fn trainer(State(app): State<Shared>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let mut v = trainer_view(&app);
    if q.contains_key("size") {
        let d = trainer_dir(&app);
        let size = (blocking(move || dir_size(&d, true)).await as f64 / 1e9 * 10.0).round() / 10.0;
        v["size_gb"] = json!(size);
        v["engines"]["toolkit"]["size_gb"] = json!(size);
    }
    ok(v)
}

pub(super) fn quiet(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    cmd.stdin(Stdio::null()).env_remove("PYTHONPATH").env_remove("PYTHONHOME");
}

/// 找一顆能跑 ai-toolkit 安裝管理器的 Python（只用標準庫、3.8 以上就行；它會自己另外建環境，不會裝東西進這顆）
async fn bootstrap_python(app: &Shared) -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("ANIMA_TRAIN_PYTHON") {
        cands.push(p.into());
    }
    let pref = crate::gpu::prefs().python;
    if !pref.trim().is_empty() {
        cands.push(pref.trim().into());
    }
    if let Some(up) = app.paths.comfy_root.parent() {
        cands.push(up.join("python_embeded").join(crate::paths::exe("python")));
    }
    cands.push(app.paths.comfy_root.join(".venv").join(if cfg!(windows) { "Scripts" } else { "bin" }).join(crate::paths::exe("python")));
    cands.extend(["python3", "python", "py"].map(PathBuf::from));
    for c in cands {
        let mut cmd = tokio::process::Command::new(&c);
        cmd.args(["-c", "import sys; sys.exit(0 if sys.version_info >= (3, 8) else 1)"]).stdout(Stdio::null()).stderr(Stdio::null());
        quiet(&mut cmd);
        if matches!(tokio::time::timeout(Duration::from_secs(20), cmd.status()).await, Ok(Ok(s)) if s.success()) {
            return Some(c);
        }
    }
    None
}

fn say(app: &Shared, line: impl Into<String>) {
    let line = line.into();
    {
        let mut i = inst();
        i.log.push(line.clone());
        let n = i.log.len();
        if n > 400 {
            i.log.drain(..n - 400);
        }
    }
    app.hub.send(json!({"type": "train", "id": "", "phase": "install", "state": "running", "msg": line}));
}

/// 跑一個指令，把它印的每一行轉給網頁
async fn run_logged(app: &Shared, cmd: tokio::process::Command) -> Result<(), String> {
    run_logged_with_error(app, cmd, None).await
}

async fn run_logged_with_error(app: &Shared, cmd: tokio::process::Command, exit_error: Option<(i32, &str)>) -> Result<(), String> {
    let st = run_logged_to(app, cmd, say, None).await?;
    if st.success() {
        Ok(())
    } else if let Some((_, msg)) = exit_error.filter(|(code, _)| st.code() == Some(*code)) {
        Err(msg.to_string())
    } else {
        Err(format!("指令失敗（代碼 {}），往上看最後幾行訊息", st.code().unwrap_or(-1)))
    }
}

pub(super) async fn forward_lines(app: &Shared, reader: impl tokio::io::AsyncRead + Unpin, sink: fn(&Shared, String)) {
    let mut lines = BufReader::new(reader).split(b'\n');
    while let Ok(Some(line)) = lines.next_segment().await {
        // 進度條用 \r 重畫同一行：只留最後一段
        if let Some(last) = String::from_utf8_lossy(&line).split('\r').map(str::trim).rfind(|s| !s.is_empty()) {
            sink(app, last.chars().take(300).collect());
        }
    }
}

pub(super) async fn run_logged_to(
    app: &Shared, mut cmd: tokio::process::Command, sink: fn(&Shared, String), cancel: Option<&CancellationToken>,
) -> Result<std::process::ExitStatus, String> {
    quiet(&mut cmd);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    if let Some(cancel) = cancel {
        return train_kohaku::run_windows_stage(app, cmd, sink, cancel).await.map_err(|e| format!("執行安裝指令失敗：{e}"));
    }
    let mut child = cmd.spawn().map_err(|e| format!("開不了：{e}"))?;
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let (status, (), ()) = tokio::join!(child.wait(), forward_lines(app, out, sink), forward_lines(app, err, sink));
    #[cfg(not(windows))]
    let _ = cancel; // KohakuMoss 安裝路由只在 Windows 啟動工作。
    status.map_err(|e| e.to_string())
}

const SITE_FIX: &str = "import glob, locale, os, sys
for pat in ('Lib/site-packages/sitecustomize.py', 'lib/python*/site-packages/sitecustomize.py'):
    for p in glob.glob(os.path.join(sys.argv[1], pat)):
        b = open(p, 'rb').read()
        try:
            b.decode('utf-8')
        except UnicodeDecodeError:
            open(p, 'w', encoding='utf-8', newline='').write(b.decode(locale.getpreferredencoding(False)))
            print('sitecustomize.py -> UTF-8')
";

/// 照 ai-toolkit 的 requirements.txt（含 -r 引的檔）逐一核對套件有沒有真的裝進 .venv。
/// 只看「有沒有裝」不 import（快、不載 torch），也不比版本（manager 自己會覆寫部分釘選）。
/// 有平台條件（;）或認不出套件名的行略過，寧可少驗也不誤擋；缺套件＝exit 4，引用的檔不見＝exit 5，
/// 一個都認不出＝exit 6（不確定，不當成壞掉）。
const DEPS_CHECK: &str = r#"import os, re, sys
from importlib import metadata
from urllib.parse import urlsplit
try:
    from packaging.requirements import Requirement
    from packaging.utils import parse_sdist_filename, parse_wheel_filename
except ImportError:
    try:
        from pip._vendor.packaging.requirements import Requirement
        from pip._vendor.packaging.utils import parse_sdist_filename, parse_wheel_filename
    except ImportError:
        Requirement = parse_sdist_filename = parse_wheel_filename = None

VCS = ('git+', 'hg+', 'svn+', 'bzr+')
ARCHIVES = ('.whl', '.tar.gz', '.zip', '.tar.bz2', '.tgz')
NAMED_URL = re.compile(r'^([A-Za-z0-9][A-Za-z0-9._-]*)\s*(?:\[[^\]]*\])?\s*@')

def file_name(last):
    # 從 wheel／sdist 檔名取套件名；認不出就回空字串（略過，不猜）
    try:
        if last.endswith('.whl'):
            if parse_wheel_filename:
                return str(parse_wheel_filename(last)[0])
            return last.split('-', 1)[0]
        if last.endswith(ARCHIVES):
            if parse_sdist_filename:
                try:
                    return str(parse_sdist_filename(last)[0])
                except Exception:
                    pass
            m = re.match(r'([A-Za-z0-9][A-Za-z0-9_.-]*?)-\d', last)
            return m.group(1) if m else ''
    except Exception:
        return ''
    return ''

def url_name(line):
    m = re.search(r'[#&]egg=([A-Za-z0-9_.-]+)', line)
    if m:
        return m.group(1)
    spec = line.split('#', 1)[0]
    if spec.startswith(VCS):
        # 版本庫網址：@ 之後是分支或 commit（可能含斜線），取 @ 之前的最後一段
        path = urlsplit(spec.split('+', 1)[1]).path
        repo = path.split('@', 1)[0].rstrip('/')
        name = repo.rsplit('/', 1)[-1]
        return name[:-4] if name.endswith('.git') else name
    path = urlsplit(spec).path if '://' in spec else spec
    last = re.split(r'[\\/]', path.rstrip('/' + chr(92)))[-1]
    return file_name(last)

def looks_like_path(line):
    return (line.startswith(VCS) or '://' in line or '/' in line or chr(92) in line
            or re.match(r'^[A-Za-z]:', line) is not None or line.lower().endswith(ARCHIVES))

def parse(line):
    m = NAMED_URL.match(line)
    if m and not line.startswith(VCS):
        if Requirement is not None:
            try:
                return Requirement(line).name
            except Exception:
                pass
        return m.group(1)
    if looks_like_path(line):
        return url_name(line)
    if Requirement is not None:
        try:
            return Requirement(line).name
        except Exception:
            pass
    m = re.match(r'([A-Za-z0-9][A-Za-z0-9_.-]*)', line)
    return m.group(1) if m else ''

def names(path, seen, out, skipped):
    path = os.path.abspath(path)
    if path in seen:
        return
    seen.add(path)
    if not os.path.isfile(path):
        print('找不到 ' + os.path.basename(path))
        sys.exit(5)
    for raw in open(path, encoding='utf-8'):
        line = re.split(r'(?:^|\s)#', raw.strip(), maxsplit=1)[0].strip()
        if not line:
            continue
        m = re.match(r'^(?:-r|--requirement)\s*=?\s*(\S.*)$', line)
        if m:
            names(os.path.join(os.path.dirname(path), m.group(1).strip()), seen, out, skipped)
            continue
        if line.startswith('-'):
            continue
        if ';' in line:
            skipped.append(line)
            continue
        name = parse(line)
        if name:
            out.append(name)
        else:
            skipped.append(line)

def present(name):
    try:
        metadata.distribution(name)
        return True
    except metadata.PackageNotFoundError:
        return False

want, skipped = [], []
names(sys.argv[1], set(), want, skipped)
if not want:
    # 檔案在、但一個都認不出（全是條件行或沒支援的寫法）：沒辦法判斷，交給呼叫端當「不確定」
    print('requirements 裡沒有能核對的套件（略過 %d 行）' % len(skipped))
    sys.exit(6)
missing = [n for n in dict.fromkeys(want) if not present(n)]
if missing:
    print('缺少套件：' + '、'.join(missing))
    sys.exit(4)
print('套件齊全（%d 個，略過 %d 行）' % (len(want), len(skipped)))"#;

/// 大陸網路：pip／git 拉 GitHub、PyPI 常超時，系統代理模式不一定管得到子程序
const NET_HINT: &str = "在中國大陸的話，先把代理工具切到 TUN（虛擬網卡）模式再按一次「安裝訓練器」：pip 和 git 不一定會走系統代理";

/// 套件核對結果。Broken＝確定裝得不完整（該撤「裝好了」的標記、要重裝）；Unsure＝檢查本身沒跑成（逾時、開不起來），環境可能是好的
enum Deps {
    Ok,
    Broken(String),
    Unsure(String),
}

/// 訓練器環境的套件有沒有齊
async fn check_deps(kit: &Path, vpy: &Path) -> Deps {
    let mut cmd = tokio::process::Command::new(vpy);
    // -I 會連 PYTHONUTF8／PYTHONIOENCODING 一起忽略，UTF-8 輸出要靠 -X utf8
    cmd.args(["-I", "-X", "utf8", "-c", DEPS_CHECK]).arg(kit.join("requirements.txt")).current_dir(kit).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    quiet(&mut cmd);
    let out = match tokio::time::timeout(Duration::from_secs(30), cmd.output()).await {
        Err(_) => return Deps::Unsure("檢查訓練器套件超過 30 秒沒有回應（可能被防毒軟體卡住），等一下再按一次".into()),
        Ok(Err(e)) => return Deps::Unsure(format!("檢查訓練器套件開不起來：{e}")),
        Ok(Ok(out)) => out,
    };
    if out.status.success() {
        return Deps::Ok;
    }
    let msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let msg = if msg.is_empty() { String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("").trim().to_string() } else { msg };
    match out.status.code() {
        Some(4) => Deps::Broken(format!("訓練器環境沒裝完整（{msg}），多半是下載途中超時或斷線。{NET_HINT}")),
        Some(5) => Deps::Broken(format!("ai-toolkit 的檔案不完整（{msg}）：先移除訓練器再重新安裝")),
        _ => Deps::Unsure(format!("檢查訓練器套件失敗：{msg}")),
    }
}

/// 重裝失敗後判斷原本的環境還能不能用：入口檔、requirements 之外 torch 也要驗（torch 由 manager 另外裝，不在 requirements 裡）
async fn env_usable(kit: &Path, vpy: &Path) -> Deps {
    if !kit.join("run.py").is_file() {
        return Deps::Broken("ai-toolkit 的 run.py 不見了".into());
    }
    match check_deps(kit, vpy).await {
        Deps::Ok => {}
        other => return other,
    }
    let mut cmd = tokio::process::Command::new(vpy);
    cmd.args(["-I", "-X", "utf8", "-c", "import sys, torch; sys.exit(0 if torch.cuda.is_available() else 3)"]).current_dir(kit).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    quiet(&mut cmd);
    match tokio::time::timeout(Duration::from_secs(120), cmd.status()).await {
        Ok(Ok(st)) if st.success() => Deps::Ok,
        Ok(Ok(st)) if st.code() == Some(3) => Deps::Broken("PyTorch 看不到 NVIDIA 顯卡".into()),
        Ok(Ok(_)) => Deps::Broken("訓練器的 PyTorch 載入失敗".into()),
        Ok(Err(e)) => Deps::Unsure(format!("檢查 PyTorch 開不起來：{e}")),
        Err(_) => Deps::Unsure("檢查 PyTorch 超過 120 秒沒有回應".into()),
    }
}

/// 撤掉「訓練器裝好了」的標記。刪不掉（被鎖、沒權限）要講，不然頁面會一直以為裝好了
fn revoke_installed(app: &Shared) -> Result<(), String> {
    let f = trainer_dir(app).join("installed.json");
    match std::fs::remove_file(&f) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("撤不掉訓練器的安裝標記 {}（{e}）", f.display())),
        _ => Ok(()),
    }
}

async fn install_run(app: &Shared) -> Result<(), String> {
    let dir = trainer_dir(app);
    let kit = toolkit_dir(app);
    std::fs::create_dir_all(&dir).map_err(|e| format!("建不了訓練器資料夾：{e}"))?;
    let py = bootstrap_python(app).await.ok_or("找不到可以用的 Python（3.8 以上）。繪匣裝好 ComfyUI 就會有；或設環境變數 ANIMA_TRAIN_PYTHON 指到 python.exe")?;
    if !kit.join("run.py").is_file() {
        say(app, "下載 ai-toolkit（約 36MB）…");
        let url = format!("https://codeload.github.com/ostris/ai-toolkit/zip/{}", train::TOOLKIT_COMMIT);
        let http = reqwest::Client::builder().proxy(crate::net::proxy()).build().map_err(|e| e.to_string())?;
        let bytes = http
            .get(&url)
            .timeout(Duration::from_secs(900))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| format!("下載 ai-toolkit 失敗：{}", crate::net::explain(&e, &url)))?
            .bytes()
            .await
            .map_err(|e| format!("下載 ai-toolkit 中斷：{}", e.without_url()))?;
        say(app, "解壓縮…");
        let (d, k) = (dir.clone(), kit.clone());
        blocking(move || -> Result<(), String> {
            let tmp = d.join("_unpack");
            let _ = std::fs::remove_dir_all(&tmp);
            zip::ZipArchive::new(std::io::Cursor::new(bytes)).and_then(|mut z| z.extract(&tmp)).map_err(|e| format!("解壓縮失敗：{e}"))?;
            let inner = tmp.join(format!("ai-toolkit-{}", train::TOOLKIT_COMMIT));
            let _ = std::fs::remove_dir_all(&k);
            std::fs::rename(&inner, &k).map_err(|e| format!("搬不動 ai-toolkit：{e}"))?;
            let _ = std::fs::remove_dir_all(&tmp);
            Ok(())
        })
        .await?;
    }
    let spec = kit.join("manager").join("spec.py");
    if let Ok(src) = std::fs::read_to_string(&spec) {
        if src.contains(train::CUDA_GATE.0) {
            std::fs::write(&spec, src.replace(train::CUDA_GATE.0, train::CUDA_GATE.1)).map_err(|e| format!("改不了 ai-toolkit 的驅動檢查：{e}"))?;
        }
    }
    say(app, "安裝訓練環境（PyTorch 和相依套件，約 6～8GB，要十幾分鐘到半小時）…");
    let mut cmd = tokio::process::Command::new(&py);
    // 不用 `-m manager`：ComfyUI 附的 python_embeded 有 ._pth 檔，sys.path 不含目前資料夾，-m 會找不到 manager
    // （2026-11-20 實際踩到）。直接跑 manager/__main__.py，它自己會把 ai-toolkit 根目錄插進 sys.path
    cmd.arg(kit.join("manager").join("__main__.py")).arg("install").current_dir(&kit).env("PYTHONUNBUFFERED", "1").env("PYTHONIOENCODING", "utf-8").env("PYTHONUTF8", "1");
    // manager 只比 requirements 的 hash，hash 沒變就跳過；環境其實缺套件時要 --force 才會真的補裝。
    // 平常不加：--force 會重拉 git 釘選的 diffusers，大陸網路又要過一次 GitHub
    if let Some(vpy) = venv_python(&kit) {
        if let Deps::Broken(why) = check_deps(&kit, &vpy).await {
            say(app, format!("{why}：這次強制重裝相依套件"));
            cmd.arg("--force");
        }
    }
    if let Err(e) = run_logged(app, cmd).await {
        // 安裝管理器失敗，但環境之前已經裝好（或使用者自己裝的）：先不擋，交給下面的 torch.cuda 檢查決定能不能用
        if venv_python(&kit).is_none() {
            return Err(format!("{e}。{NET_HINT}"));
        }
        say(app, format!("ai-toolkit 安裝管理器沒跑完（{e}），改用已經裝好的環境，下面檢查它能不能用…"));
    }
    let vpy = venv_python(&kit).ok_or("安裝跑完了，但找不到訓練器的 Python（.venv）")?;
    // 安裝管理器會在環境裡寫一支 sitecustomize.py（掛 ffmpeg 的路徑）。安裝路徑有中文時它用系統編碼寫，
    // Python 當 UTF-8 讀不了：每次啟動都噴錯、ffmpeg 也沒掛上。轉成 UTF-8（-S＝先不要載入它）
    let mut cmd = tokio::process::Command::new(&vpy);
    cmd.args(["-I", "-S", "-c", SITE_FIX]).arg(vpy.parent().and_then(Path::parent).unwrap_or(&kit));
    run_logged(app, cmd).await?;
    say(app, "檢查 PyTorch 看不看得到顯卡…");
    let mut cmd = tokio::process::Command::new(&vpy);
    cmd.args(["-c", "import sys, torch; cuda = torch.cuda.is_available(); print('torch', torch.__version__, 'cuda', cuda); sys.exit(0 if cuda else 3)"]).current_dir(&kit);
    run_logged_with_error(app, cmd, Some((3, "PyTorch 看不到 NVIDIA 顯卡（torch.cuda.is_available() 是 False）：先更新 NVIDIA 驅動，再按一次「安裝訓練器」"))).await?;
    say(app, "核對訓練需要的套件有沒有都裝上…");
    match check_deps(&kit, &vpy).await {
        Deps::Ok => {}
        Deps::Broken(e) | Deps::Unsure(e) => return Err(e),
    }
    crate::director::write_atomic(&dir.join("installed.json"), &json!({"commit": train::TOOLKIT_COMMIT, "at": chrono::Utc::now().timestamp()})).map_err(|e| e.to_string())?;
    say(app, "訓練器裝好了");
    Ok(())
}

pub async fn trainer_install(State(app): State<Shared>) -> ApiResult {
    let operation = TOOLKIT_OPERATION.try_lock().map_err(|_| bad("訓練器正在安裝或移除"))?;
    // 鎖順序同 trainer_remove：TOOLKIT_OPERATION → TRAINER_FILES。start() 在 TRAINER_FILES 裡看 busy，
    // 所以「設 busy」和「開練（job_begin）」互斥：要嘛開練先登記、這裡擋下，要嘛這裡先設 busy、開練擋下
    {
        let _files = TRAINER_FILES.write().await;
        if training_id().is_some() {
            return Err(bad("訓練中不能重裝訓練器，先等它結束或按停止"));
        }
        let mut i = inst();
        if i.busy {
            return Err(bad("訓練器正在安裝"));
        }
        *i = Install { busy: true, ..Install::default() };
    }
    let app2 = app.clone();
    tokio::spawn(async move {
        let _operation = operation;
        let mut r = install_run(&app2).await;
        if r.is_err() {
            // 重裝失敗：原本的環境確定不能用（缺入口檔、缺套件、torch 壞或看不到顯卡）就撤標記；
            // 檢查不成（逾時等）或環境仍完整就維持原狀
            let kit = toolkit_dir(&app2);
            let state = match venv_python(&kit) {
                Some(vpy) => env_usable(&kit, &vpy).await,
                None => Deps::Broken("找不到訓練器的 Python".into()),
            };
            if let Deps::Broken(_) = state {
                if let Err(e) = revoke_installed(&app2) {
                    r = r.map_err(|msg| format!("{msg}；{e}"));
                }
            }
        }
        let mut i = inst();
        i.busy = false;
        let (state, msg) = match r {
            Ok(()) => ("done", String::new()),
            Err(e) => {
                i.error.clone_from(&e);
                ("error", e)
            }
        };
        drop(i);
        app2.hub.send(json!({"type": "train", "id": "", "phase": "install", "state": state, "msg": msg}));
    });
    ok(json!({"ok": true}))
}

pub(super) fn remove_toolkit_files(dir: &Path) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_name().eq_ignore_ascii_case("kohakumoss") {
            continue;
        }
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

pub async fn trainer_remove(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    if b["confirm"].as_bool() != Some(true) {
        return Err(bad("移除訓練器要帶 confirm: true（會刪掉訓練器和它下載的底模，之後要用得重裝；煉好的 LoRA 和訓練專案不會動）"));
    }
    let (dir, lock, kohaku) = match b.get("engine").map(Value::as_str) {
        None | Some(Some("toolkit")) => (trainer_dir(&app), &TOOLKIT_OPERATION, false),
        Some(Some("kohakumoss")) => (train_kohaku::kohaku_dir(&app), &train_kohaku::OPERATION, true),
        _ => return Err(bad("不認得這個訓練引擎")),
    };
    let operation = lock.try_lock().map_err(|_| bad("訓練器正在安裝或移除，先等它結束"))?;
    let files = TRAINER_FILES.write().await;
    if training_id().is_some() {
        return Err(bad("訓練中，先等它結束"));
    }
    blocking(move || {
        let _operation = operation;
        let _files = files;
        if kohaku {
            match std::fs::remove_dir_all(dir) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        } else {
            remove_toolkit_files(&dir)
        }
    }).await.map_err(|e| internal(format!("刪不掉：{e}")))?;
    ok(json!({"ok": true}))
}

// ================================================================ 跟小幫手講話

struct Conn {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl Conn {
    fn new(base: &str, token: &str, local: bool) -> Result<Conn, String> {
        let b = reqwest::Client::builder().connect_timeout(Duration::from_secs(15));
        let b = if local { b.no_proxy() } else { b.proxy(crate::net::proxy()) };
        Ok(Conn { base: base.trim_end_matches('/').to_string(), token: token.to_string(), http: b.build().map_err(|e| e.to_string())? })
    }

    async fn send(&self, rb: reqwest::RequestBuilder, secs: u64) -> Result<reqwest::Response, String> {
        let r = rb.header("X-Train-Token", &self.token).timeout(Duration::from_secs(secs)).send().await.map_err(|e| format!("連不到訓練機：{}", e.without_url()))?;
        if r.status().is_success() {
            return Ok(r);
        }
        let code = r.status().as_u16();
        let body: Value = r.json().await.unwrap_or(Value::Null);
        Err(match (code, body["error"].as_str()) {
            (401, _) => "訓練機說口令不對".to_string(),
            (_, Some(e)) => format!("訓練機回應 {code}：{e}"),
            _ => format!("訓練機回應 {code}"),
        })
    }

    async fn status(&self) -> Result<Value, String> {
        self.send(self.http.get(format!("{}/status", self.base)), 30).await?.json().await.map_err(|e| e.without_url().to_string())
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.send(self.http.post(format!("{}{path}", self.base)).json(body), 60).await?.json().await.map_err(|e| e.without_url().to_string())
    }

    async fn download(&self, name: &str, dest: &Path) -> Result<(), String> {
        let mut r = self.send(self.http.get(format!("{}/file", self.base)).query(&[("name", name)]), 3600).await?;
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let part = dest.with_extension("part");
        let mut f = tokio::fs::File::create(&part).await.map_err(|e| format!("寫不了 {}：{e}", dest.display()))?;
        while let Some(chunk) = r.chunk().await.map_err(|e| format!("下載中斷：{}", e.without_url()))? {
            tokio::io::AsyncWriteExt::write_all(&mut f, &chunk).await.map_err(|e| e.to_string())?;
        }
        tokio::io::AsyncWriteExt::flush(&mut f).await.map_err(|e| e.to_string())?;
        drop(f);
        std::fs::rename(&part, dest).map_err(|e| format!("存不了 {}：{e}", dest.display()))
    }
}

/// 把訓練圖和描述包成 zip，依設定帶上多格式描述和遮罩。
fn pack_dataset(dir: &Path, p: &Value, dest: &Path) -> Result<usize, String> {
    use std::io::Write;
    let f = std::fs::File::create(dest).map_err(|e| format!("建不了壓縮檔：{e}"))?;
    let mut z = zip::ZipWriter::new(f);
    let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let kohaku = p["run"]["engine"] == "kohakumoss";
    let params = &p["kohaku_params"];
    let images = dir.join("images");
    let mut n = 0;
    for file in live(p).iter().filter_map(|i| i["file"].as_str()) {
        let data = std::fs::read(images.join(file)).map_err(|e| format!("讀不到訓練圖 {file}：{e}"))?;
        z.start_file(file, opt).map_err(|e| e.to_string())?;
        z.write_all(&data).map_err(|e| e.to_string())?;
        z.start_file(Path::new(file).with_extension("txt").to_string_lossy(), opt).map_err(|e| e.to_string())?;
        z.write_all(read_caption(dir, file).as_bytes()).map_err(|e| e.to_string())?;
        for (extension, label, enabled) in [
            ("mask.png", "遮罩", params["loss_mask"] == true),
            ("json", "多格式描述", params["caption_mix"] == true),
        ] {
            if !kohaku || !enabled {
                continue;
            }
            let sidecar = Path::new(file).with_extension(extension);
            match std::fs::File::open(images.join(&sidecar)) {
                Ok(mut source) => {
                    z.start_file(sidecar.to_string_lossy(), opt).map_err(|e| e.to_string())?;
                    std::io::copy(&mut source, &mut z).map_err(|e| format!("讀不到{label} {}：{e}", sidecar.display()))?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("讀不到{label} {}：{e}", sidecar.display())),
            }
        }
        n += 1;
    }
    z.finish().map_err(|e| e.to_string())?;
    Ok(n)
}

/// 改專案檔裡的 run。寫不進去（磁碟滿、權限）要讓呼叫端知道：計費機器的編號、收尾狀態沒存下來不能當沒事
async fn set_run(app: &Shared, id: &str, f: impl FnOnce(&mut Map<String, Value>)) -> Result<(), String> {
    update(app, id, |p| {
        if !p["run"].is_object() {
            p["run"] = json!({});
        }
        if let Some(r) = p["run"].as_object_mut() {
            f(r);
        }
        Ok(())
    })
    .await
    .map(|_| ())
    .map_err(|e| format!("專案檔存不了：{}", e.1))
}

/// 遠端樣張的檔名：只取最後一段、套檔名白名單（遠端回報的路徑不可信，不能寫到 out\samples 外面）
fn sample_base(src: &str) -> Option<&str> {
    let base = src.rsplit(['/', '\\']).next()?;
    crate::h3_takes::safe_file(base).then_some(base)
}

/// 把新抓到的版本／樣張併進舊清單，已經有的不重複（接回去時會再看到同一批檔）
fn merge_unique(all: &mut Vec<Value>, new: Vec<Value>, key: &str) {
    for v in new {
        if !all.iter().any(|o| o[key] == v[key]) {
            all.push(v);
        }
    }
}

fn lora_rel(fam: &Fam, name: &str, n: u32) -> String {
    let file = format!("{name}_e{n}.safetensors");
    if fam.lora_sub.is_empty() {
        format!("{name}\\{file}")
    } else {
        format!("{}\\{name}\\{file}", fam.lora_sub)
    }
}

/// 收回來的版本直接登記進 LoRA 庫（標題＝專案名＋第幾輪第幾版、觸發詞、底模、來自哪個訓練專案），不用等對照表或採用。
/// 已經有備註的（使用者自己改過）不動
fn register_epoch(app: &Shared, id: &str, p: &Value, fam: &Fam, file: &str, n: u64) {
    if app.db.lora_meta().is_ok_and(|m| m.contains_key(file)) {
        return;
    }
    let data = json!({"title": train::epoch_title(p, n), "triggers": [p["trigger"]], "base_model": crate::modelhub::meta_base(Some(fam.id)), "source": "train", "train_project": id});
    if let Err(e) = app.db.set_lora_meta(file, &data) {
        eprintln!("訓練成品登記不進 LoRA 庫：{file}：{e:?}");
    }
}

fn protect_adopted(app: &Shared, id: &str, p: &Value, rel: String) -> String {
    if p["adopted"]["file"].as_str().is_some_and(|f| f.eq_ignore_ascii_case(&rel)) {
        let dest = rel.replace(".safetensors", "_dup.safetensors");
        let msg = format!("保留已採用的 LoRA，這版另存為 {dest}");
        eprintln!("{msg}");
        emit(app, id, "train", "running", json!({"msg":msg}));
        dest
    } else {
        rel
    }
}

/// 解析並確認追加訓練要載入的本機 LoRA 權重路徑（絕對路徑或相對於 loras/ 的路徑）
fn resolve_pretrained_lora(app: &Shared, raw: &str) -> Result<String, String> {
    let p = Path::new(raw);
    if p.is_absolute() && p.is_file() {
        return Ok(p.to_string_lossy().into_owned());
    }
    if let Some(found) = crate::families::resolve(&app.paths.lora_roots(), raw).filter(|f| f.is_file()) {
        return Ok(found.to_string_lossy().into_owned());
    }
    let direct = app.paths.loras.join(raw);
    if direct.is_file() {
        return Ok(direct.to_string_lossy().into_owned());
    }
    Err(format!("找不到要接著煉的 LoRA 檔：{raw}"))
}

/// 按開始時要沿用上一輪（接回／接著煉，輪次不變、已收的版本保留）還是開新的一輪（ai-toolkit 與 C 站；KohakuMoss 另由 resume 決定）。
/// ai-toolkit：同一個地方上一輪沒好好結束（出錯、停止、程式中途關掉）才沿用，遠端接得回、本機從同一資料夾的存檔接著煉；
/// 指定了 pretrained_lora_path（拿指定版本接著煉）一律開新輪，免得舊資料夾自動接回舊 checkpoint。
/// C 站：還記著任務編號（C 站還在跑、或結束了還沒收完）才沿用；civ_run 收完會清掉編號
fn same_run(p: &Value, target: &str) -> bool {
    let run = &p["run"];
    if run["target"].as_str() != Some(target) || run["engine"] == "kohakumoss" {
        return false;
    }
    if target == "civitai" {
        return run["remote"]["workflow"].is_string();
    }
    let pretrained = p["params"]["pretrained_lora_path"].as_str().is_some_and(|s| !s.trim().is_empty());
    !pretrained && !matches!(run["state"].as_str(), None | Some("done"))
}

fn plan_fresh_run(p: &Value) -> (u32, Value) {
    let run = &p["run"];
    let mut history = p["runs_history"].as_array().cloned().unwrap_or_default();
    let previous = history.iter().filter_map(|r| r["run_no"].as_u64()).max().unwrap_or(0);
    let mut number = run["run_no"].as_u64().unwrap_or(previous);
    if run["epochs"].as_array().is_some_and(|v| !v.is_empty()) || run["run_no"].is_u64() {
        if run["run_no"].is_null() {
            number = previous + 1;
        }
        let mut entry = json!({
            "run_no": number,
            "epochs": run["epochs"].as_array().cloned().unwrap_or_default(),
            "ended": run["ended"],
        });
        if let Some(snap) = run.get("snapshot").and_then(Value::as_object) {
            for k in ["engine", "level", "params", "kohaku_params"] {
                if let Some(v) = snap.get(k).filter(|v| !v.is_null()) {
                    entry[k] = v.clone();
                }
            }
        }
        if let Some(lh) = run.get("loss_history").and_then(Value::as_array).filter(|a| !a.is_empty()) {
            entry["loss_history"] = json!(lh);
        }
        // 樣張檔留在 out/samples（檔名帶時間不會撞）；清單跟著進紀錄，開了新一輪還看得到
        if let Some(s) = run.get("samples").and_then(Value::as_array).filter(|a| !a.is_empty()) {
            entry["samples"] = json!(s);
        }
        history.push(entry);
    }
    (number.max(previous) as u32 + 1, json!(history))
}

fn find_resume(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let step = name.to_str()?.strip_prefix("step_")?;
            if step.len() != 8 || !step.bytes().all(|c| c.is_ascii_digit()) || !entry.file_type().ok()?.is_dir() {
                return None;
            }
            let path = entry.path();
            (path.join("state.json").is_file() && path.join("trainable.safetensors").is_file()).then_some(path)
        })
        .max()
}

fn classify_error(msg: &str) -> &'static str {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("out of memory") || lower.contains("outofmemoryerror") {
        "oom"
    } else if lower.contains("no space left") || lower.contains("磁碟空間不足") || lower.contains("disk full") {
        "disk"
    } else if lower.contains("torch.cuda.is_available") || lower.contains("no cuda gpu") || lower.contains("nvidia driver") {
        "driver"
    } else if (lower.contains("no such file") || lower.contains("filenotfounderror") || lower.contains("not found") || lower.contains("file in"))
        && [".safetensors", ".ckpt", ".bin", ".pt", "weights", "transformer", "text_encoder", "vae"].iter().any(|word| lower.contains(word))
    {
        "missing_model"
    } else {
        "other"
    }
}

fn kohaku_versions(files: &[String], run: &str) -> Vec<(u32, u64, String)> {
    let prefix = format!("{run}/");
    train::kohaku_epoch_names(&files.iter().filter(|f| f.starts_with(&prefix)).cloned().collect::<Vec<_>>())
}

fn kohaku_cache(dir: &Path, number: u32, resume: bool) -> Result<PathBuf, String> {
    let cache = dir.join("cache");
    let current = cache.join(format!("r{number}"));
    std::fs::create_dir_all(&current).map_err(|e| format!("建立快取失敗：{e}"))?;
    if !resume {
        for entry in std::fs::read_dir(&cache).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let numbered = entry.file_name().to_str().and_then(|s| s.strip_prefix('r')?.parse::<u32>().ok()).is_some();
            if numbered && entry.path() != current && entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                std::fs::remove_dir_all(entry.path()).map_err(|e| format!("清除舊輪次快取失敗：{e}"))?;
            }
        }
    }
    Ok(current)
}

/// 遠端小幫手 /status 的 kohaku：{repo, kogine, weights}（筆記本勾 KOHAKUMOSS 才有）
fn remote_kohaku(st: &Value) -> Option<(String, String, String)> {
    let get = |key: &str| st["kohaku"][key].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    Some((get("repo")?, get("kogine")?, get("weights")?))
}

const NO_REMOTE_KOHAKU: &str = "這台 Colab 沒裝 KohakuMoss：筆記本勾 KOHAKUMOSS 重跑（若已勾，可能是小幫手版本太舊）";

/// 遠端 kohaku 的路徑：引擎、權重用小幫手回報的；快取放 data_dir 同層的 kohaku_cache/<run_name>（每輪新資料夾）。
/// 回路徑和 kogine。遠端不支援續訓，resume 一律空
fn remote_kohaku_paths(st: &Value, data_dir: &str, out_dir: &str, run_name: &str, vram_gb: f64) -> Result<(train::KohakuPaths, String), String> {
    let (repo, kogine, weights_root) = remote_kohaku(st).ok_or(NO_REMOTE_KOHAKU)?;
    let parent = data_dir.trim_end_matches('/').rsplit_once('/').map_or("", |(a, _)| a);
    let paths = train::KohakuPaths {
        repo,
        weights_root,
        data_dir: data_dir.into(),
        cache_dir: format!("{parent}/kohaku_cache/{run_name}"),
        out_dir: out_dir.into(),
        run_name: run_name.into(),
        resume: String::new(),
        vram_gb,
    };
    Ok((paths, kogine))
}

/// 把遠端的檔案抓回來：LoRA 各版進 loras\<家族>\<名字>\，樣張進專案的 out\samples\。回這次有沒有新東西
#[allow(clippy::too_many_arguments)]
async fn collect(app: &Shared, id: &str, conn: &Conn, st: &Value, fam: &Fam, p: &Value, seen: &mut HashMap<String, u64>, got: &mut HashSet<String>, finished: bool) -> Result<bool, String> {
    let files: Vec<(String, u64, String)> = st["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| Some((f["name"].as_str()?.to_string(), f["size"].as_u64()?, f["kind"].as_str()?.to_string())))
        .collect();
    // 還在寫的檔不抓：大小要跟上一輪一樣（或訓練已經結束）
    let stable = |n: &str, size: u64, seen: &HashMap<String, u64>| finished || seen.get(n) == Some(&size);
    let loras: Vec<String> = files.iter().filter(|f| f.2 == "lora").map(|f| f.0.clone()).collect();
    let kohaku = p["run"]["engine"] == "kohakumoss";
    let run_no = p["run"]["run_no"].as_u64().unwrap_or(1) as u32;
    // 訓練機上這一輪的資料夾（專案代號＋輪次）；本機檔名另外帶觸發詞＋專案短碼＋輪次，不跟別的專案互蓋
    let run_name = train::job_name(p);
    let lora_name = train::saved_lora_name(p, run_no);
    let versions = if kohaku {
        kohaku_versions(&loras, &run_name)
    } else {
        train::epoch_names(&loras, &run_name).into_iter().map(|(n,src)| (n,0,src)).collect()
    };
    let mut changed = false;
    let mut new_epochs = Vec::new();
    for (n, step, src) in versions {
        let size = files.iter().find(|f| f.0 == src).map_or(0, |f| f.1);
        if got.contains(&src) || size == 0 || !stable(&src, size, seen) {
            continue;
        }
        let rel = protect_adopted(app, id, p, lora_rel(fam, &lora_name, n));
        conn.download(&src, &app.paths.loras.join(&rel)).await?;
        register_epoch(app, id, p, fam, &rel, u64::from(n));
        got.insert(src.clone());
        let mut epoch = json!({"n": n, "file": rel, "src": src});
        if kohaku { epoch["step"] = json!(step); }
        new_epochs.push(epoch);
        changed = true;
    }
    let mut new_samples = Vec::new();
    for (src, size, _) in files.iter().filter(|f| f.2 == "sample" && f.0.split_once('/').is_some_and(|(dir,_)| dir == run_name)) {
        if got.contains(src) || *size == 0 || !stable(src, *size, seen) {
            continue;
        }
        let Some(base) = sample_base(src).map(str::to_string) else {
            // 檔名不對（含路徑、怪字元）就不抓，也不再看它
            got.insert(src.clone());
            continue;
        };
        conn.download(src, &pdir(app, id).join("out").join("samples").join(&base)).await?;
        got.insert(src.clone());
        let (step, idx) = train::sample_step(src).unwrap_or((0, 0));
        new_samples.push(json!({"file": base, "step": step, "idx": idx}));
        changed = true;
    }
    for (n, size, _) in &files {
        seen.insert(n.clone(), *size);
    }
    if changed {
        set_run(app, id, |r| {
            for (key, new, unique) in [("epochs", new_epochs, "src"), ("samples", new_samples, "file")] {
                let mut all = r.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
                merge_unique(&mut all, new, unique);
                r.insert(key.into(), json!(all));
            }
        })
        .await?;
    }
    Ok(changed)
}

/// 這台機器上還有沒有「已經開跑、成品還沒收齊」的訓練。drive 開跑（或接回）時設成 true，
/// 小幫手回報結束、最後一批也抓完（或使用者按停止）才設回 false。RunPod 收尾靠它決定能不能刪機，不看錯誤字串
#[derive(Default)]
struct Pending(std::sync::atomic::AtomicBool);

impl Pending {
    fn set(&self, v: bool) {
        self.0.store(v, std::sync::atomic::Ordering::SeqCst);
    }
    fn get(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// RunPod 收尾要不要保留機器：出錯而且機器上還有開跑後沒收齊的成品才留（下載中斷、本機寫不了檔、連不上…都一樣），
/// 其他情況關機停止計費
fn keep_pod(r: &Result<&'static str, String>, pending: bool) -> bool {
    r.is_err() && pending
}

/// drive 一開始決定要不要接回原本的訓練（不重傳、不重開、不清已抓的版本）。
/// sent＝上一次開跑後成品還沒收齊（專案檔裡的 run.sent）；own＝小幫手上有這個專案名稱的檔
fn should_reattach(target: Option<&str>, state: &str, sent: bool, own: bool) -> bool {
    let finished = matches!(state, "done" | "error" | "stopped");
    match target {
        // SSH 每次都由同一專案的鎖接上同一個小幫手；RunPod 保留下來的機器只會是這個專案租的（新租的小幫手是 idle）。
        // 已結束的只在上一輪送出後還沒收齊（sent）時接回；收齊或按過停止再按開始＝煉新的一輪，不然會直接回報完成、不重煉
        Some("ssh" | "runpod") => state == "running" || (finished && sent),
        // 自己的訓練機沒有專案鎖：檔名要是這個專案的；已結束的要是上次開跑還沒收齊的那一輪，不然是要煉新的一輪
        Some("remote") => own && (state == "running" || (finished && sent)),
        _ => state == "running",
    }
}

/// 小幫手已經連得上之後的整段：傳資料集 → 開始 → 追進度、把每一版抓回來。回最後的狀態（done／error／stopped）
#[allow(clippy::too_many_arguments)]
async fn drive(app: &Shared, id: &str, conn: &Conn, cancel: &CancellationToken, model: &str, vram: f64, pending: &Pending) -> Result<&'static str, String> {
    let p = load(app, id).map_err(|e| e.1)?;
    let fam = fam_of(&p).map_err(|e| e.1)?;
    let name = train::job_name(&p);
    let first = conn.status().await?;
    // SSH 斷線、Colab 換通道網址、RunPod 下載中斷期間可能已經煉完；從仍在的同一個小幫手取回結果。
    // remote 沒有專案鎖：小幫手上的檔要是這個專案的 LoRA 名稱才接回，免得抓到同一台機器上別的專案
    let own_files = first["files"].as_array().into_iter().flatten().any(|f| f["name"].as_str().is_some_and(|n| n.starts_with(&format!("{name}/"))));
    let resumed = should_reattach(p["run"]["target"].as_str(), first["state"].as_str().unwrap_or(""), p["run"]["sent"] == true, own_files);
    let kohaku = p["run"]["engine"] == "kohakumoss";
    let resume_checkpoint = kohaku && p["run"]["resume"] == true;
    if resumed {
        pending.set(true);
    } else {
        emit(app, id, "train", "running", json!({"msg": "打包訓練圖…", "step": 0, "total": 0}));
        let zip_path = pdir(app, id).join("dataset.zip");
        let (dir, p2, zp) = (pdir(app, id), p.clone(), zip_path.clone());
        // 打包和上傳（最長一小時，雲端機器照樣計費）都要能按停止
        let upload = async {
            let n = blocking(move || pack_dataset(&dir, &p2, &zp)).await?;
            emit(app, id, "train", "running", json!({"msg": format!("上傳 {n} 筆訓練資料…"), "step": 0, "total": 0}));
            let bytes = tokio::fs::read(&zip_path).await.map_err(|e| e.to_string())?;
            let _ = std::fs::remove_file(&zip_path);
            conn.send(conn.http.post(format!("{}/dataset", conn.base)).body(bytes), 3600).await.map(|_| ())
        };
        tokio::select! {
            r = upload => r?,
            () = cancel.cancelled() => {
                let _ = std::fs::remove_file(pdir(app, id).join("dataset.zip"));
                return Ok("stopped");
            }
        }
        let data_dir = first["data_dir"].as_str().ok_or("訓練機沒有回報資料夾位置（小幫手版本太舊？）")?;
        let out_dir = first["out_dir"].as_str().unwrap_or("");
        // 兩條路線送 /start 之前都再看一次停止：送出去就開始燒顯卡
        if cancel.is_cancelled() {
            return Ok("stopped");
        }
        if kohaku {
            if out_dir.is_empty() {
                return Err("小幫手沒有回報輸出資料夾".into());
            }
            let number = p["run"]["run_no"].as_u64().ok_or("缺少訓練輪次")? as u32;
            let dir = pdir(app, id);
            let run_name = format!("{id}_r{number}");
            let (paths, kogine) = if p["run"]["target"] == "remote" {
                // Colab 等遠端：引擎、權重、快取都用小幫手回報的遠端路徑，不是本機路徑
                remote_kohaku_paths(&first, data_dir, out_dir, &run_name, vram)?
            } else {
                let kogine = train_kohaku::kohaku_kogine(app).ok_or("找不到 KohakuMoss 引擎")?;
                let paths = train::KohakuPaths {
                    repo: train_kohaku::kohaku_dir(app).join("repo").to_string_lossy().into_owned(),
                    weights_root: super::api_models::models_root(app).to_string_lossy().into_owned(),
                    data_dir: data_dir.into(),
                    cache_dir: kohaku_cache(&dir, number, resume_checkpoint)?.to_string_lossy().into_owned(),
                    out_dir: out_dir.into(),
                    run_name,
                    resume: if resume_checkpoint { "latest".into() } else { String::new() },
                    vram_gb: vram,
                };
                (paths, kogine.to_string_lossy().into_owned())
            };
            let (data, cfg) = train::kohaku_configs(&p, &paths);
            let out = dir.join("out");
            std::fs::create_dir_all(&out)
                .and_then(|()| std::fs::write(out.join("data.py"), &data))
                .and_then(|()| std::fs::write(out.join("train.py"), &cfg))
                .map_err(|e| format!("無法儲存訓練設定：{e}"))?;
            conn.post(
                "/start",
                &json!({"engine":"kohakumoss","name":paths.run_name,
                "kohaku":{"repo":paths.repo,"kogine":kogine,"data_config":data,"train_config":cfg,"cache_dir":paths.cache_dir}}),
            )
            .await?;
        } else {
            let mut p_cfg = p.clone();
            if let Some(prev) = p.get("params").and_then(|x| x.get("pretrained_lora_path")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                let resolved = resolve_pretrained_lora(app, prev)?;
                p_cfg["params"]["pretrained_lora_path"] = json!(resolved);
            }
            let cfg = train::toolkit_config(&p_cfg, fam, data_dir, out_dir, model, vram);
            let _ = std::fs::create_dir_all(pdir(app, id).join("out"));
            let _ = std::fs::write(pdir(app, id).join("out").join("config.yaml"), &cfg);
            conn.post("/start", &json!({"config": cfg, "name": name})).await?;
        }
        // 送出去了：從這裡起機器上有這一輪的成品要收
        pending.set(true);
        set_run(app, id, |r| {
            if !resume_checkpoint {
                r.insert("epochs".into(), json!([]));
                r.insert("samples".into(), json!([]));
            }
            r.insert("sent".into(), json!(true));
        })
        .await?;
    }
    set_run(app, id, |r| {
        r.insert("state".into(), json!("running"));
        r.insert("error".into(), json!(""));
    })
    .await?;
    let (mut seen, mut got) = (HashMap::new(), HashSet::new());
    if resumed || resume_checkpoint {
        // 接回去：已經抓過的版本不要再抓一次
        got.extend(p["run"]["epochs"].as_array().into_iter().flatten().filter_map(|e| e["src"].as_str()).map(str::to_string));
    }
    let mut fails = 0u32;
    let mut last_step = u64::MAX;
    loop {
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(3)) => {}
            () = cancel.cancelled() => {
                let _ = conn.post("/stop", &json!({})).await;
                if kohaku {
                    let st = conn.status().await?;
                    collect(app,id,conn,&st,fam,&p,&mut seen,&mut got,true).await?;
                }
                // 使用者按停止＝不要了（RunPod 照舊關機停止計費）；下次按開始是煉新的一輪，不是接回
                pending.set(false);
                set_run(app, id, |r| {
                    r.remove("sent");
                })
                .await?;
                return Ok("stopped");
            }
        }
        let st = match conn.status().await {
            Ok(s) => {
                fails = 0;
                s
            }
            Err(e) => {
                fails += 1;
                if fails >= 40 {
                    return Err(format!("訓練機連續兩分鐘沒有回應：{e}"));
                }
                continue;
            }
        };
        let state = st["state"].as_str().unwrap_or("");
        let finished = matches!(state, "done" | "error" | "stopped");
        let changed = collect(app, id, conn, &st, fam, &p, &mut seen, &mut got, finished).await?;
        let step = st["step"].as_u64().unwrap_or(0);
        let mut progress = json!({
            "step": step,
            "total": st["total"],
            "loss": st["loss"],
            "log": st["log"],
            "new": changed,
            "sample_error": st["sample_error"],
            "slow_warn": st["slow_warn"],
        });
        if kohaku {
            for key in ["engine", "phase", "phase_index", "sec_per_step", "vram"] {
                progress[key] = st[key].clone();
            }
            progress["target"] = p["run"]["target"].clone();
        }
        if kohaku || changed || step != last_step || finished {
            last_step = step;
            set_run(app, id, |r| {
                r.insert("step".into(), json!(step));
                r.insert("total".into(), st["total"].clone());
                r.insert("loss".into(), st["loss"].clone());
                if let Some(se) = st["sample_error"].as_str().filter(|s| !s.is_empty()) {
                    r.insert("sample_error".into(), json!(se));
                }
                if let Some(sw) = st["slow_warn"].as_str().filter(|s| !s.is_empty()) {
                    r.insert("slow_warn".into(), json!(sw));
                }
                if let Some(loss_val) = st["loss"].as_f64().filter(|v| v.is_finite() && step > 0) {
                    let hist = r.entry("loss_history").or_insert_with(|| json!([]));
                    if let Some(arr) = hist.as_array_mut() {
                        let last_recorded = arr.last().and_then(|pt| pt[0].as_u64()).unwrap_or(0);
                        if step > last_recorded {
                            arr.push(json!([step, (loss_val * 10000.0).round() / 10000.0]));
                            if arr.len() > 200 {
                                let keep: Vec<Value> = arr.iter().enumerate().filter(|(i, _)| i % 2 == 0 || *i + 1 == arr.len()).map(|(_, v)| v.clone()).collect();
                                *arr = keep;
                            }
                        }
                    }
                }
                if kohaku {
                    for key in ["phase", "phase_index", "sec_per_step", "vram", "log"] {
                        r.insert(key.into(), st[key].clone());
                    }
                }
            })
            .await?;
        }
        emit(app, id, "train", "running", progress);
        if finished || state == "idle" {
            // 小幫手結束了、最後一批也抓完並記下：機器上沒有要收的東西了
            set_run(app, id, |r| {
                r.remove("sent");
            })
            .await?;
            pending.set(false);
        }
        match state {
            "done" => return Ok("done"),
            "stopped" => return Ok("stopped"),
            "error" => return Err(st["error"].as_str().unwrap_or("訓練失敗").to_string()),
            "idle" => return Err("訓練機重開過，訓練已經不在了".into()),
            _ => {}
        }
    }
}

/// 訓練收尾：寫回專案檔、通知網頁
async fn finish(app: &Shared, id: &str, target: &str, r: Result<&'static str, String>) {
    let (state, error) = match r {
        Ok(s) => (s, String::new()),
        Err(e) => ("error", e),
    };
    if let Ok(p) = load(app, id) {
        let run = &p["run"];
        // 速度表記的是本機顯卡，遠端（Colab）煉的不記
        if run["engine"] == "kohakumoss" && run["target"] == "local" && state == "done" {
            if let Some(speed) = run["sec_per_step"].as_f64().filter(|v| *v > 0.0) {
                let path = train_kohaku::kohaku_dir(app).join("speed.json");
                let (gpu, gb) = blocking(kohaku_gpu).await;
                let layer = p["kohaku_params"]["vram"].as_str().filter(|v| *v != "auto").unwrap_or_else(|| train::kohaku_vram_layer(gb));
                let mut speeds = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Map<String, Value>>(&b).ok()).unwrap_or_default();
                // 舊紀錄以 GRAD_ACC=1 寫入。新紀錄也換算成單一微批次的秒數供估時。
                let grad_acc = train::kohaku_grad_acc(&p["kohaku_params"]);
                speeds.insert(format!("{gpu}|{layer}"), json!(speed / grad_acc as f64));
                if let Err(e) = crate::director::write_atomic(&path, &json!(speeds)) {
                    emit(app, id, "train", "running", json!({"msg":format!("無法記住這次的速度：{e}")}));
                }
            }
        }
    }
    let mut msg = match (target, error.is_empty()) {
        ("ssh", true) => SSH_REMINDER.to_string(),
        ("ssh", false) => format!("{error}。{SSH_REMINDER}"),
        _ => error.clone(),
    };
    if state == "stopped" && target == "local" {
        if let Ok(p) = load(app, id) {
            let note = if p["run"]["engine"] == "kohakumoss" {
                let run_no = p["run"]["run_no"].as_u64().unwrap_or(0);
                let ckpt = find_resume(&trainer_dir(app).join("work/out").join(format!("{id}_r{run_no}")).join("checkpoints"));
                match ckpt.and_then(|c| c.file_name().and_then(|n| n.to_str()).and_then(|s| s.strip_prefix("step_")).and_then(|s| s.parse::<u64>().ok())) {
                    Some(step_n) => format!("已停止：有第 {step_n} 步存檔，下次可接著煉"),
                    None => "已停止：還沒存過檔，下次接著煉會從頭開始".to_string(),
                }
            } else {
                let job = train::job_name(&p);
                let out_dir = trainer_dir(app).join("work/out").join(&job);
                let has_save = std::fs::read_dir(&out_dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .any(|e| e.path().extension().and_then(|x| x.to_str()) == Some("safetensors"));
                if has_save {
                    format!("已停止：已有階段存檔（目前第 {} 步），下次可接著煉", p["run"]["step"].as_u64().unwrap_or(0))
                } else {
                    "已停止：還沒存過檔，下次接著煉會從頭開始".to_string()
                }
            };
            msg = if msg.is_empty() { note } else { format!("{msg}；{note}") };
        }
    }
    let saved = set_run(app, id, |run| {
        if target == "ssh" { run.insert("msg".into(), json!(msg)); }
        if state == "error" && run.get("engine").is_some_and(|v| v == "kohakumoss") {
            run.insert("error_kind".into(), json!(classify_error(&error)));
        }
        run.insert("state".into(), json!(state));
        run.insert("error".into(), json!(error));
        run.insert("ended".into(), json!(chrono::Utc::now().timestamp()));
    })
    .await;
    job_end(id);
    // 收尾狀態寫不進專案檔：至少讓畫面上看得到（重開程式後顯示的狀態可能不對）
    let msg = match saved {
        Ok(()) => msg,
        Err(e) if msg.is_empty() => format!("{e}（重開程式後顯示的狀態可能不對）"),
        Err(e) => format!("{msg}。{e}（重開程式後顯示的狀態可能不對）"),
    };
    emit(app, id, "train", state, json!({"msg": msg}));
}

// ================================================================ 本機

/// 使用者選的 SDXL 整包模型 → 絕對路徑
fn checkpoint_path(app: &Shared, name: &str) -> Option<PathBuf> {
    if name.contains("..") {
        return None;
    }
    app.paths.unet_roots().into_iter().map(|r| r.join(name)).find(|p| p.is_file())
}

async fn wait_queue(app: &Shared, id: &str, cancel: &CancellationToken) -> bool {
    loop {
        let queue = tokio::select! {
            biased;
            () = cancel.cancelled() => return false,
            result = app.comfy.get("/queue") => match result { Ok(q) => q, Err(_) => return true },
        };
        let n: usize = ["queue_running", "queue_pending"].iter().filter_map(|key| queue[key].as_array()).map(Vec::len).sum();
        if n == 0 {
            return true;
        }
        let msg = format!("等 ComfyUI 畫完（還有 {n} 張）…");
        // 只是顯示用的排隊數：寫不進去下一輪再寫
        if let Err(e) = set_run(app, id, |r| {
            r.insert("state".into(), json!("waiting"));
            r.insert("queue".into(), json!(n));
        })
        .await
        {
            eprintln!("訓練排隊狀態沒存到：{e}");
        }
        emit(app, id, "train", "waiting", json!({"queue":n,"msg":msg,"target":"local"}));
        tokio::select! {
            () = cancel.cancelled() => return false,
            () = tokio::time::sleep(Duration::from_secs(3)) => {}
        }
    }
}

async fn local_run(app: &Shared, id: &str, model: String, kohaku: bool, wait: bool, cancel: &CancellationToken) -> Result<&'static str, String> {
    let (kit, vpy) = if kohaku {
        if wait && !wait_queue(app, id, cancel).await {
            return Ok("stopped");
        }
        let kogine = train_kohaku::kohaku_kogine(app).ok_or("找不到 KohakuMoss 引擎")?;
        (train_kohaku::kohaku_dir(app).join("repo"), kogine.with_file_name("python.exe"))
    } else {
        let kit = toolkit_dir(app);
        let vpy = venv_python(&kit).ok_or("訓練器還沒裝好")?;
        (kit, vpy)
    };
    // 把顯存讓出來：ComfyUI 卸模型、語言模型關掉
    let _ = app.comfy.post("/free", &json!({"unload_models": true, "free_memory": true})).await;
    let _ = app.pe.stop("訓練 LoRA 要用顯存").await;
    let token = format!("{}{}", train::new_id(), train::new_id());
    let mut cmd = tokio::process::Command::new(&vpy);
    cmd.arg(app.paths.res.join("train").join("agent.py"))
        .args(["--host", "127.0.0.1", "--port", "0", "--token", &token, "--watchdog", "180"])
        .arg("--work")
        .arg(trainer_dir(app).join("work"))
        .arg("--toolkit")
        .arg(&kit)
        .arg("--python")
        .arg(&vpy)
        .env("HF_HOME", trainer_dir(app).join("hf"))
        // 中文 Windows 預設 cp936／cp950：torch 2.13 讀內建 .jinja 模板沒指定編碼，不開 UTF-8 模式會在載入擴充時崩
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    quiet(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("訓練小幫手開不起來：{e}"))?;
    // 綁進整個程式共用的 Job：繪匣被強制結束時，小幫手和它開的訓練行程（占顯存）立刻跟著收，不用等 --watchdog 的 180 秒
    if let Some(pid) = child.id() {
        crate::job::bind_to_app(pid);
    }
    let mut lines = BufReader::new(child.stdout.take().ok_or("拿不到小幫手的輸出")?).lines();
    let first = tokio::time::timeout(Duration::from_secs(30), lines.next_line())
        .await
        .map_err(|_| "訓練小幫手 30 秒沒有回應".to_string())?
        .ok()
        .flatten()
        .unwrap_or_default();
    let port = first.split("port=").nth(1).and_then(|p| p.trim().parse::<u16>().ok()).ok_or_else(|| format!("訓練小幫手沒有報 port：{first}"))?;
    let conn = Conn::new(&format!("http://127.0.0.1:{port}"), &token, true)?;
    let r = drive(app, id, &conn, cancel, &model, vram_gb(), &Pending::default()).await;
    // 不管怎麼結束都叫它停（已經結束就沒事），再關掉小幫手；不然訓練行程會變孤兒繼續占顯卡
    let _ = conn.post("/stop", &json!({})).await;
    let _ = child.kill().await;
    r
}

// ================================================================ RunPod

#[cfg(windows)]
fn seal(s: &str) -> Option<String> {
    crate::settings::protect(s).ok()
}
#[cfg(not(windows))]
fn seal(s: &str) -> Option<String> {
    Some(s.to_string())
}
#[cfg(windows)]
fn unseal(s: &str) -> Option<String> {
    crate::settings::unprotect(s).ok()
}
#[cfg(not(windows))]
fn unseal(s: &str) -> Option<String> {
    Some(s.to_string())
}

fn runpod_body(gpu_ids: &[String], token: &str, agent_py: &[u8]) -> Value {
    json!({
        "name": RUNPOD_POD, "imageName": train::TOOLKIT_IMAGE, "gpuTypeIds": gpu_ids, "gpuCount": 1, "cloudType": "SECURE",
        "allowedCudaVersions": ["13.0", "13.1", "13.2", "13.4", "13.5"], "containerDiskInGb": 80, "volumeInGb": 0, "ports": [format!("{RUNPOD_PORT}/http")],
        "env": {"TRAIN_TOKEN": token, "TRAIN_AGENT_B64": base64::engine::general_purpose::STANDARD.encode(agent_py)},
        "dockerStartCmd": ["bash", "-c", train::image_boot_script(RUNPOD_PORT)],
    })
}

/// 刪機。使用者先在 RunPod 網站刪掉了（回 404）也算關好，不然專案會一直卡在「關不掉」
async fn runpod_delete(app: &Shared, pod: &str) -> Result<(), String> {
    match app.agent.cloud.rp(reqwest::Method::DELETE, &format!("/pods/{pod}"), None).await {
        Ok(_) => Ok(()),
        Err(e) if super::api_cloud::runpod_gone(&e) => Ok(()),
        Err(e) => Err(e),
    }
}

const SSH_PORT: u16 = 38200;
const SSH_REMINDER: &str = "機器還開著：開關機和計費在那家網站，用完記得去關機";
static SSH_TRAIN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 同時核對工作階段和程序的啟動時間，舊 pid 被別人用走時不會誤關。
const SSH_PID_CHECK: &str = r#"owned_pid() {
    read -r pid born < boot.pid 2>/dev/null && [[ $pid =~ ^[1-9][0-9]*$ ]] &&
    [[ $(awk '{print $6, $22}' "/proc/$pid/stat" 2>/dev/null) == "$pid $born" ]]
}"#;

fn safe_train_path(path: &str) -> bool {
    path.starts_with('/') && super::api_cloud::safe_word(path, "/._-~")
}

fn ssh_path<'a>(body: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    match body.get(key) {
        None => Ok(""),
        Some(Value::String(s)) if s.is_empty() || safe_train_path(s) => Ok(s),
        _ => Err(bad("主機路徑要以 / 開頭，只能用英數字、斜線、點、底線、波浪號和減號")),
    }
}

struct SshKit<'a> {
    dir: &'a str,
    python: &'a str,
    version: &'a str,
    warn: bool,
}

fn version_parts(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.');
    let numbers = [parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?];
    parts.next().is_none().then_some(numbers)
}

fn parse_ssh_kit<'a>(output: &'a str, preferred: &str) -> Result<Option<SshKit<'a>>, String> {
    let mut records = output.lines().filter(|line| *line == "PAINTDECK_NONE" || line.starts_with("PAINTDECK_KIT\t"));
    let record = records.next();
    if records.next().is_none() {
        if let Some("PAINTDECK_NONE") = record { return Ok(None); }
        if let Some(["PAINTDECK_KIT", dir, python, version]) = record.map(|s| s.split('\t').collect::<Vec<_>>()).as_deref() {
            let warn = version_parts(version) < version_parts(train::TOOLKIT_VERSION);
            if safe_train_path(dir) && safe_train_path(python) && (*version == "unknown" || version_parts(version).is_some()) && (!warn || *dir == preferred) {
                return Ok(Some(SshKit { dir, python, version, warn }));
            }
        }
    }
    Err("讀不到主機上的訓練器資料，請再試一次".into())
}

async fn ssh_run(app: &Shared, id: &str, model: &str, fam: &Fam, preferred: &str, mirror: &str, cancel: &CancellationToken) -> Result<&'static str, String> {
    let _guard = SSH_TRAIN.try_lock().map_err(|_| "這台雲端主機已經有專案在訓練")?;
    let cloud = &app.agent.cloud;
    let mut pod = cloud.ssh_pod();
    // 沒指定自己的私鑰時要用生圖站那把；還沒有就先做出來（已經有就只是讀一下）
    cloud.ensure_key().await?;
    let (info, vram) = cloud.ssh_probe(&mut pod).await?;
    emit(app, id, "train", "running", json!({"msg":info}));
    if let Some(gb) = vram.filter(|gb| gb + 0.5 < fam.min_vram_gb) {
        return Err(format!("雲端主機的顯存 {gb:.0}GB 不夠煉 {}（至少要 {:.0}GB）", fam.label, fam.min_vram_gb));
    }
    if cancel.is_cancelled() { return Ok("stopped"); }
    pod.dir.push_str("/train");
    let dir = &pod.dir;
    let lease = train::new_id();
    let probe = format!("{SSH_PID_CHECK}\nroot='{dir}'\npreferred='{preferred}'\nminimum={}\nif (cd \"$root\" 2>/dev/null && [ -s boot.pid ] && owned_pid); then echo PAINTDECK_NONE; exit 0; fi\n{}",
        train::TOOLKIT_VERSION, include_str!("../../../resources/train/ssh_probe.sh").replace("\r\n", "\n"));
    emit(app, id, "train", "running", json!({"msg":"尋找主機上可用的訓練器…"}));
    let output = tokio::select! {
        result = cloud.train_script_timeout(&pod, &probe, Duration::from_secs(300)) => result?,
        () = cancel.cancelled() => return Ok("stopped"),
    };
    let kit = parse_ssh_kit(&output, preferred)?;
    if let Some(k) = &kit {
        let version = if k.version == "unknown" { "版本不明" } else { k.version };
        let msg = if k.warn {
            format!("用機器上現成的 ai-toolkit：{}（{version}）。指定的版本較舊或不明，訓練可能不相容", k.dir)
        } else {
            format!("用機器上現成的 ai-toolkit：{}（{version}）", k.dir)
        };
        emit(app, id, "train", "running", json!({"msg":msg}));
    }
    let boot = train::boot_script(SSH_PORT, dir, &lease, mirror, kit.map(|k| (k.dir, k.python)));
    let agent = std::fs::read_to_string(app.paths.res.join("train/agent.py")).map_err(|e| format!("讀不到訓練小幫手：{e}"))?.replace("\r\n", "\n");
    let token = format!("{}{}", train::new_id(), train::new_id());
    let local = std::net::TcpListener::bind(("127.0.0.1", 0)).and_then(|s| s.local_addr()).map_err(|e| e.to_string())?.port();
    // 鎖住檢查、寫檔、啟動這一段。另一個專案不能接走本次訓練資料。
    let no_pid = "沒有讀到訓練小幫手的程序編號";
    let busy = "這台主機已有別的訓練在跑";
    let port_busy = "訓練用的連接埠已被占用";
    let launch = format!(r#"set -eu
umask 077
mkdir -p '{dir}'
cd '{dir}'
exec 9>setup.lock
flock -w 10 9
{SSH_PID_CHECK}
if [ -f boot.pid ] && owned_pid; then
    [[ $(cat project) == '{id}' && -s token ]] || {{ echo '{busy}' >&2; exit 1; }}
else
    if (echo > /dev/tcp/127.0.0.1/{SSH_PORT}) 2>/dev/null; then echo '{port_busy}' >&2; exit 1; fi
    echo '{lease}' > lease
    rm -f boot.exit boot.pid
    printf '%s' '{token}' > token
    chmod 600 token
    echo '{id}' > project
    cat > agent.py <<'PAINTDECK_AGENT'
{agent}
PAINTDECK_AGENT
    cat > boot.sh <<'PAINTDECK_BOOT'
{boot}
PAINTDECK_BOOT
    (setsid nohup bash -c 'set -- $(cat /proc/$$/stat); echo "$$ ${{22}}" > boot.pid; bash boot.sh > boot.log 2>&1; echo $? > boot.exit' 9>&- < /dev/null > /dev/null 2>&1 &)
    for i in {{1..50}}; do [ -s boot.pid ] && break; sleep 0.1; done
    [ -s boot.pid ] || {{ echo '{no_pid}' >&2; exit 1; }}
fi
echo '{lease}' > lease
cat token
"#);
    let mut still_installing = false;
    let run = async {
        let secret = cloud.train_script(&pod, &launch).await?;
        let conn = Conn::new(&format!("http://127.0.0.1:{local}"), secret.trim(), false)?;
        let mut tunnel = cloud.train_tunnel(&pod, local, SSH_PORT)?;
        let training = async {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(45 * 60);
            loop {
                if conn.status().await.is_ok() { break; }
                let log = cloud.train_script(&pod, &format!(
                    "cd '{dir}' || exit 1\nif [ -f boot.exit ]; then echo EXIT; tail -n 20 boot.log; elif [ -f boot.log ]; then tail -n 1 boot.log; fi"
                )).await.unwrap_or_else(|e| format!("等 SSH 重新連線：{e}"));
                if let Some(tail) = log.strip_prefix("EXIT\n") {
                    return Err(format!("訓練小幫手沒開起來：\n{tail}"));
                }
                if !log.trim().is_empty() { emit(app, id, "train", "running", json!({"msg":log.trim()})); }
                if tokio::time::Instant::now() >= deadline {
                    still_installing = true;
                    return Err("等了 45 分鐘，主機仍在準備環境。再按「開始」會接著等，裝好就繼續訓練".into());
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
            drive(app, id, &conn, cancel, model, vram.unwrap_or(24.0), &Pending::default()).await
        };
        tokio::pin!(training);
        // 包含下載成品的時間，保持同一個本機埠，斷線時原地重開通道。
        loop {
            tokio::select! {
                result = &mut training => break result,
                () = cancel.cancelled() => {
                    let _ = conn.post("/stop", &json!({})).await;
                    break Ok("stopped");
                }
                _ = tunnel.wait() => {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    tunnel = cloud.train_tunnel(&pod, local, SSH_PORT)?;
                }
            }
        }
    }.await;
    if still_installing && !cancel.is_cancelled() { return run; }
    let cleanup = format!(r#"cd '{dir}' || exit 0
exec 9>setup.lock
flock -w 10 9 || exit 1
{SSH_PID_CHECK}
if [[ $(cat lease 2>/dev/null) == '{lease}' ]] && owned_pid; then
    kill -TERM -- "-$pid" || exit 1
fi"#);
    if let Err(e) = cloud.train_script(&pod, &cleanup).await {
        return Err(format!("{}訓練小幫手可能還在跑：{e}", run.err().map_or(String::new(), |s| format!("{s}。"))));
    }
    run
}

async fn runpod_run(app: &Shared, id: &str, gpu: &str, cancel: &CancellationToken) -> Result<&'static str, String> {
    let p = load(app, id).map_err(|e| e.1)?;
    let remote = &p["run"]["remote"];
    // 上次開的訓練機還在就接回去，不重開
    let (pod, token) = match remote["pod"].as_str().filter(|x| !x.is_empty()) {
        Some(pod) => {
            // 解不開口令（換了 Windows 帳號、DPAPI 出錯）也不能另租一台把舊機的編號蓋掉：舊機會沒人管、一直計費
            let token = remote["token"].as_str().and_then(unseal).ok_or_else(|| {
                format!("上次的訓練機（RunPod 編號 {pod}）還開著，但解不開它的口令，沒辦法接回去。沒有另外開新機：按「停止」把它關掉（或到 RunPod 網站刪除），再重新開始")
            })?;
            (pod.to_string(), token)
        }
        None => {
            let cloud = &app.agent.cloud;
            cloud.refresh_gpus(false).await?;
            let opt = cloud.choices().into_iter().find(|c| c.key == gpu).ok_or("顯卡清單裡找不到選的那張卡，重新整理再選一次")?;
            let agent_py = std::fs::read(app.paths.res.join("train").join("agent.py")).map_err(|e| format!("讀不到訓練小幫手：{e}"))?;
            let token = format!("{}{}", train::new_id(), train::new_id());
            emit(app, id, "train", "running", json!({"msg": format!("租 {}…", opt.name)}));
            let r = cloud.rp(reqwest::Method::POST, "/pods", Some(&runpod_body(&opt.ids, &token, &agent_py))).await?;
            let pod = tx(&r["id"]);
            if pod.is_empty() {
                return Err("RunPod 沒有回機器編號".into());
            }
            // 從這裡起機器在計費：口令加密不了、編號寫不進專案檔，就先把它刪掉再回報（不然重開程式後沒人知道它）
            let remember = async {
                let sealed = seal(&token).ok_or("口令加密失敗")?;
                let pod2 = pod.clone();
                set_run(app, id, |r| {
                    r.insert("remote".into(), json!({"pod": pod2, "token": sealed, "gpu": opt.name, "usd_per_hour": opt.price_hi}));
                })
                .await
            };
            if let Err(e) = remember.await {
                return Err(match runpod_delete(app, &pod).await {
                    Ok(()) => format!("{e}：剛租的訓練機（RunPod 編號 {pod}）記不下來，已經把它關掉（不再計費）"),
                    Err(d) => format!("{e}：剛租的訓練機（RunPod 編號 {pod}）記不下來，而且關不掉（還在計費！到 RunPod 網站手動刪除 {pod}）：{d}"),
                });
            }
            (pod, token)
        }
    };
    let conn = Conn::new(&format!("https://{pod}-{RUNPOD_PORT}.proxy.runpod.net"), &token, false)?;
    emit(app, id, "train", "running", json!({"msg": "正在下載官方訓練映像（約 6GB，通常 5～10 分鐘，這段也會計費）…"}));
    let mut waited = 0u64;
    loop {
        if conn.status().await.is_ok() {
            break;
        }
        waited += 10;
        if waited > 45 * 60 {
            runpod_delete(app, &pod).await.map_err(|e| format!("訓練機關不掉（還在計費！到 RunPod 網站手動刪除 {RUNPOD_POD}）：{e}"))?;
            set_run(app, id, |r| { r.remove("remote"); }).await?;
            return Err("訓練機 45 分鐘還沒準備好，已經把它關掉（不再計費）".into());
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(10)) => {}
            () = cancel.cancelled() => {
                runpod_delete(app, &pod).await.map_err(|e| format!("停止了，但訓練機關不掉（還在計費！到 RunPod 網站手動刪除 {RUNPOD_POD}）：{e}"))?;
                set_run(app, id, |r| { r.remove("remote"); }).await?;
                return Ok("stopped");
            }
        }
    }
    let pending = Pending::default();
    let r = drive(app, id, &conn, cancel, fam_of(&p).map_err(|e| e.1)?.base_hint, 48.0, &pending).await;
    // 已經開跑、成品還沒收齊就出錯（下載中斷、連不上、本機寫不了檔…）：不關機（關了就沒了）。
    // 不看錯誤字串，看 drive 記的狀態；其他情況（煉完收齊、小幫手自己報錯、按停止、還沒開跑）一律關機停止計費
    if keep_pod(&r, pending.get()) {
        return r.map_err(|e| format!("{e}。訓練機（RunPod 編號 {pod}）還開著、還在計費，成品還沒收齊：按「開始」會接回去繼續抓，或按「停止」把它關掉（沒抓回來的版本會一起刪掉）"));
    }
    runpod_delete(app, &pod).await.map_err(|e| format!("訓練機關不掉（還在計費！到 RunPod 網站手動刪除 {RUNPOD_POD}）：{e}"))?;
    set_run(app, id, |r| { r.remove("remote"); }).await?;
    r
}

/// 沒有背景工作在跑的時候按停止：把還開著的雲端訓練機關掉
pub(super) async fn stop_remote(app: &Shared, id: &str) -> ApiResult {
    let p = load(app, id)?;
    if let Some(pod) = p["run"]["remote"]["pod"].as_str().filter(|x| !x.is_empty()) {
        runpod_delete(app, pod).await.map_err(|e| bad(format!("訓練機關不掉：{e}")))?;
        set_run(app, id, |r| {
            r.remove("remote");
            r.insert("state".into(), json!("stopped"));
        })
        .await
        .map_err(|e| internal(format!("訓練機已經關掉，但{e}")))?;
        return ok(json!({"ok": true, "msg": "訓練機已經關掉"}));
    }
    if p["run"]["remote"]["workflow"].is_string() {
        return ok(json!({"ok": true, "msg": "繪匣不再追蹤了；C 站那邊的訓練要到 C 站網站取消"}));
    }
    // SSH：小幫手是 setsid nohup 起的，繪匣關掉、斷線它都還在跑（占顯卡、主機照樣計費）。
    // 重開程式後按停止，照訓練收尾那段同樣的鎖與程序核對把它停掉；只停這個專案起的那一個
    if p["run"]["target"] == "ssh" && matches!(p["run"]["state"].as_str(), Some("starting" | "running" | "waiting" | "error")) {
        let cloud = &app.agent.cloud;
        let mut pod = cloud.ssh_pod();
        if pod.ip.is_empty() {
            return Err(bad("雲端主機設定已經清掉，沒辦法連過去停：請到那台主機自己停掉訓練"));
        }
        pod.dir.push_str("/train");
        let script = ssh_stop_script(&pod.dir, id);
        let out = cloud.train_script(&pod, &script).await.map_err(|e| bad(format!("連不上雲端主機，沒辦法確認訓練停了：{e}")))?;
        set_run(app, id, |r| {
            r.insert("state".into(), json!("stopped"));
        })
        .await
        .map_err(internal)?;
        let msg = if out.contains("PAINTDECK_STOPPED") { "已經停掉主機上的訓練小幫手。" } else { "主機上沒有這個專案還在跑的訓練。" };
        return ok(json!({"ok": true, "msg": format!("{msg}{SSH_REMINDER}")}));
    }
    ok(json!({"ok": true}))
}

/// 重開程式後停 SSH 主機上的訓練：沒有當初的 lease，改核對 project 檔是這個專案、pid 還是當初那個程序
fn ssh_stop_script(dir: &str, id: &str) -> String {
    format!(r#"cd '{dir}' || exit 0
exec 9>setup.lock
flock -w 10 9 || exit 1
{SSH_PID_CHECK}
if [[ $(cat project 2>/dev/null) == '{id}' ]] && owned_pid; then
    kill -TERM -- "-$pid" || exit 1
    echo PAINTDECK_STOPPED
fi"#)
}

// ================================================================ C 站

fn civitai_key(app: &Shared) -> Result<String, String> {
    std::env::var("CIVITAI_TOKEN")
        .ok()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .or_else(|| Some(app.civitai.key()).filter(|k| !k.is_empty()))
        .ok_or_else(|| "找不到 Civitai 金鑰：到「設定」填入你的 Civitai API key".to_string())
}

async fn civ(app: &Shared, method: reqwest::Method, path: &str, json_body: Option<&Value>, raw: Option<(Vec<u8>, &str)>) -> Result<Value, String> {
    let key = civitai_key(app)?;
    let http = reqwest::Client::builder().proxy(crate::net::proxy()).build().map_err(|e| e.to_string())?;
    let url = format!("{CIVITAI_API}{path}");
    let mut last = String::new();
    for attempt in 0..3u64 {
        let mut rb = http.request(method.clone(), &url).bearer_auth(&key).header("User-Agent", "paintdeck").timeout(Duration::from_secs(300));
        if let Some(b) = json_body {
            rb = rb.json(b);
        }
        if let Some((bytes, ctype)) = &raw {
            rb = rb.header("Content-Type", *ctype).body(bytes.clone());
        }
        match rb.send().await {
            Ok(r) => {
                let code = r.status().as_u16();
                let text = r.text().await.unwrap_or_default();
                if (200..300).contains(&code) {
                    return Ok(serde_json::from_str(&text).unwrap_or(Value::Null));
                }
                last = format!("C 站回應 {code}：{}", text.chars().take(400).collect::<String>());
                if code < 500 {
                    return Err(last);
                }
            }
            Err(e) => last = format!("連不到 C 站：{}", e.without_url()),
        }
        tokio::time::sleep(Duration::from_secs(5 * (attempt + 1))).await;
    }
    Err(last)
}

/// 把訓練圖傳上 C 站（傳過的不重傳），回 [(blob 編號, 描述)]
async fn civ_upload(app: &Shared, id: &str, cancel: &CancellationToken) -> Result<Vec<(String, String)>, String> {
    let p = load(app, id).map_err(|e| e.1)?;
    let dir = pdir(app, id);
    let mut blobs: Map<String, Value> = p["civitai"]["blobs"].as_object().cloned().unwrap_or_default();
    let files: Vec<String> = live(&p).iter().filter_map(|i| i["file"].as_str()).map(str::to_string).collect();
    let mut items = Vec::new();
    for (n, file) in files.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err("已停止".into());
        }
        if !blobs.contains_key(file) {
            emit(app, id, "train", "running", json!({"msg": format!("上傳到 C 站 {}/{}…", n + 1, files.len())}));
            let ctype = match Path::new(file).extension().and_then(|e| e.to_str()).unwrap_or("") {
                "png" => "image/png",
                "webp" => "image/webp",
                "mp4" => "video/mp4",
                "webm" => "video/webm",
                "mov" => "video/quicktime",
                _ => "image/jpeg",
            };
            let bytes = tokio::fs::read(dir.join("images").join(file)).await.map_err(|e| format!("讀不到 {file}：{e}"))?;
            let r = civ(app, reqwest::Method::POST, "/blobs", None, Some((bytes, ctype))).await?;
            let air = r["id"].as_str().ok_or("C 站沒有回 blob 編號")?.to_string();
            blobs.insert(file.clone(), json!(air));
            let snapshot = blobs.clone();
            let _ = update(app, id, |p| {
                p["civitai"]["blobs"] = Value::Object(snapshot);
                Ok(())
            })
            .await;
        }
        items.push((blobs[file].as_str().unwrap_or("").to_string(), read_caption(&dir, file)));
    }
    Ok(items)
}

async fn civ_quote(app: &Shared, id: &str, cancel: &CancellationToken) -> Result<(f64, Vec<(String, String)>), String> {
    let items = civ_upload(app, id, cancel).await?;
    let p = load(app, id).map_err(|e| e.1)?;
    let est = civ(app, reqwest::Method::POST, "/workflows?whatif=true", Some(&train::civitai_body(&p, fam_of(&p).map_err(|e| e.1)?, &items)), None).await?;
    let cost = est["cost"]["total"].as_f64().ok_or("C 站沒有回價格")?;
    let _ = update(app, id, |p| {
        p["civitai"]["quote"] = json!({"cost": cost, "steps": p["params"]["steps"], "epochs": p["params"]["epochs"], "images": items.len(), "at": chrono::Utc::now().timestamp()});
        Ok(())
    })
    .await;
    Ok((cost, items))
}

async fn civ_run(app: &Shared, id: &str, max_cost: f64, cancel: &CancellationToken) -> Result<&'static str, String> {
    let p = load(app, id).map_err(|e| e.1)?;
    let fam = fam_of(&p).map_err(|e| e.1)?;
    let name = train::saved_lora_name(&p, p["run"]["run_no"].as_u64().unwrap_or(1) as u32);
    let wf_id = match p["run"]["remote"]["workflow"].as_str() {
        Some(w) => w.to_string(),
        None => {
            let (cost, items) = civ_quote(app, id, cancel).await?;
            if cost > max_cost {
                return Err(format!("試算要 {cost} Buzz，超過你同意的上限 {max_cost}，沒有送出"));
            }
            let p = load(app, id).map_err(|e| e.1)?;
            let wf = civ(app, reqwest::Method::POST, "/workflows?wait=0", Some(&train::civitai_body(&p, fam, &items)), None).await?;
            let w = wf["id"].as_str().ok_or("C 站沒有回任務編號")?.to_string();
            let w2 = w.clone();
            set_run(app, id, |r| {
                r.insert("remote".into(), json!({"workflow": w2, "cost": wf["cost"]["total"]}));
                r.insert("state".into(), json!("running"));
                r.insert("epochs".into(), json!([]));
            })
            .await
            .map_err(|e| format!("{e}：C 站已經收下訓練（任務編號 {w}），繪匣記不住它，請到 C 站網站查看或取消"))?;
            w
        }
    };
    loop {
        let wf = civ(app, reqwest::Method::GET, &format!("/workflows/{wf_id}"), None, None).await?;
        let status = wf["status"].as_str().unwrap_or("").to_string();
        let step = &wf["steps"][0];
        let have: HashSet<u64> = load(app, id).map_err(|e| e.1)?["run"]["epochs"].as_array().into_iter().flatten().filter_map(|e| e["n"].as_u64()).collect();
        let mut new = Vec::new();
        for ep in step["output"]["epochs"].as_array().into_iter().flatten() {
            let (Some(n), Some(url)) = (ep["epochNumber"].as_u64(), ep["model"]["url"].as_str()) else { continue };
            if have.contains(&n) || ep["model"]["available"].as_bool() != Some(true) {
                continue;
            }
            let rel = protect_adopted(app, id, &p, lora_rel(fam, &name, n as u32));
            let dest = app.paths.loras.join(&rel);
            let http = reqwest::Client::builder().proxy(crate::net::proxy()).build().map_err(|e| e.to_string())?;
            let bytes = http.get(url).header("User-Agent", "paintdeck").timeout(Duration::from_secs(1800)).send().await.and_then(reqwest::Response::error_for_status).map_err(|e| format!("下載第 {n} 版失敗：{}", e.without_url()))?.bytes().await.map_err(|e| e.without_url().to_string())?;
            if let Some(d) = dest.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            tokio::fs::write(&dest, &bytes).await.map_err(|e| format!("存不了第 {n} 版：{e}"))?;
            register_epoch(app, id, &p, fam, &rel, n);
            new.push(json!({"n": n, "file": rel}));
        }
        let rate = step["estimatedProgressRate"].as_f64();
        let fresh = !new.is_empty();
        set_run(app, id, |r| {
            let mut all = r.get("epochs").and_then(Value::as_array).cloned().unwrap_or_default();
            all.extend(new);
            r.insert("epochs".into(), json!(all));
            if let Some(x) = rate {
                r.insert("step".into(), json!((x * 100.0).round()));
                r.insert("total".into(), json!(100));
            }
        })
        .await?;
        emit(app, id, "train", "running", json!({"msg": format!("C 站：{status}"), "step": rate.map(|x| (x * 100.0).round()), "total": 100, "new": fresh}));
        if CIVITAI_DONE.contains(&status.as_str()) {
            // C 站那邊結束了、能抓的版本也抓完：忘掉任務編號，下次按開始才會送新的一輪（不然會接回這個舊任務、直接收工）。
            // 花了多少 Buzz 留著給畫面看
            set_run(app, id, |r| {
                if let Some(cost) = r.get("remote").map(|x| x["cost"].clone()) {
                    r.insert("cost".into(), cost);
                }
                r.remove("remote");
            })
            .await?;
            return if status == "succeeded" { Ok("done") } else { Err(format!("C 站的訓練結束了：{status}")) };
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(60)) => {}
            () = cancel.cancelled() => return Ok("stopped"),
        }
    }
}

// ================================================================ 報價、開始

pub async fn quote(State(app): State<Shared>, UrlPath(id): UrlPath<String>, Body(b): Body) -> ApiResult {
    let p = load(&app, &id)?;
    let fam = fam_of(&p)?;
    let steps = p["params"]["steps"].as_u64().unwrap_or(1000);
    match b["target"].as_str().unwrap_or("") {
        "runpod" => {
            let cloud = &app.agent.cloud;
            cloud.refresh_gpus(false).await.map_err(bad)?;
            let gpus: Vec<Value> = cloud
                .choices()
                .iter()
                .map(|c| {
                    let (hours, usd) = train::estimate(fam, steps, c.price_hi);
                    json!({"key": c.key, "name": c.name, "vram": c.vram, "usd_per_hour": c.price_hi, "stock": c.stock,
                           "hours": (hours * 10.0).round() / 10.0, "usd": (usd * 100.0).round() / 100.0})
                })
                .collect();
            ok(json!({"target": "runpod", "gpus": gpus, "note": "估計值：實際看顯卡和排隊，開機裝環境那十幾分鐘也算錢"}))
        }
        "civitai" => {
            if fam.civitai.is_none() {
                return Err(bad("C 站還不能煉這個家族"));
            }
            if b["upload_ok"].as_bool() != Some(true) {
                return Err(bad("試算要先把訓練圖和描述上傳到 Civitai（放在你的帳號底下）。同意的話帶 upload_ok: true"));
            }
            ready(&app, &p)?;
            let cancel = job_begin(&id, "train")?;
            let r = civ_quote(&app, &id, &cancel).await;
            job_end(&id);
            let (cost, items) = r.map_err(bad)?;
            ok(json!({"target": "civitai", "buzz": cost, "images": items.len(), "steps": steps, "note": "試算不扣點；按開始才會扣"}))
        }
        _ => Err(bad("這個地方不用報價")),
    }
}

/// 能不能開始：有圖、每張都有描述
fn ready(app: &Shared, p: &Value) -> Result<(), ApiError> {
    let id = p["id"].as_str().unwrap_or("");
    let files: Vec<&str> = live(p).iter().filter_map(|i| i["file"].as_str()).collect();
    if files.is_empty() {
        return Err(bad("還沒有訓練圖，先到「訓練圖」放圖"));
    }
    let dir = pdir(app, id);
    let empty = files.iter().filter(|f| read_caption(&dir, f).is_empty()).count();
    if empty > 0 {
        return Err(bad(format!("還有 {empty} 張沒有描述，先到「描述」補齊（或把那幾張勾掉）")));
    }
    Ok(())
}

pub async fn start(State(app): State<Shared>, UrlPath(id): UrlPath<String>, Body(b): Body) -> ApiResult {
    let p = load(&app, &id)?;
    let fam = fam_of(&p)?;
    let target = b["target"].as_str().unwrap_or("").to_string();
    if !["local", "remote", "ssh", "runpod", "civitai", "modelscope"].contains(&target.as_str()) {
        return Err(bad("target 要是 local、remote、ssh、runpod、civitai、modelscope 其中一個"));
    }
    if PAID.contains(&target.as_str()) && b["confirm"].as_bool() != Some(true) {
        return Err(bad("這個地方要花錢（或用掉額度），要先確認：看過報價後帶 confirm: true"));
    }
    if target == "ssh" && app.agent.cloud.ssh_pod().ip.is_empty() {
        return Err(bad("先到助手頁「雲端設定」選「任何雲端主機」填好主機，按「保存並測試連線」"));
    }
    ready(&app, &p)?;
    // 參數還沒存過就用自動算的
    // MOSS＋KohakuMoss：本機照舊；Colab（remote）要小幫手回報有裝才走（見下面 remote 分支），其他雲端仍用 ai-toolkit
    let kohaku_local = target == "local" && engine_of(&p) == "kohakumoss";
    let kohaku = kohaku_local || (target == "remote" && engine_of(&p) == "kohakumoss");
    if !kohaku && (!p["params"].is_object() || !p["samples"].as_array().is_some_and(|s| !s.is_empty())) {
        update(&app, &id, |p| {
            let kind = p["kind"].as_str().unwrap_or("style").to_string();
            if !p["params"].is_object() {
                p["params"] = train::auto_params(fam, &kind, live(p).len(), p["level"].as_str().unwrap_or("std"));
            }
            if !p["samples"].as_array().is_some_and(|s| !s.is_empty()) {
                p["samples"] = json!(train::sample_prompts(fam, &kind, p["trigger"].as_str().unwrap_or("")));
            }
            Ok(())
        })
        .await?;
    }
    let mut model = fam.base_hint.to_string();
    let files = TRAINER_FILES.write().await;
    match target.as_str() {
        "local" => {
            // 先擋「已經有別的在煉」和「這個專案已經有工作」：下面的檢查可能要好幾秒，又握著 TRAINER_FILES
            if job_kind(&id).is_some() {
                return Err(bad("這個專案已經在訓練或打標，等它結束或先按停止"));
            }
            if let Some(other) = training_id().filter(|o| o != &id) {
                return Err(bad(format!("已經有另一個專案在訓練（{other}），本機一次只能煉一顆")));
            }
            if kohaku {
                let app = app.clone();
                let base = p["kohaku_params"]["base"].as_str().unwrap_or(train::HEAL_FILE).to_owned();
                let checks = blocking(move || {
                    let free = crate::maint::disk_usage(&app.paths.data).map(|(free, _)| free);
                    train_kohaku::checklist(&app, &base, &crate::gpu::detect(false).0, train_kohaku::buildtools_installed(), free)
                })
                .await;
                if checks["ok_to_start"] != true {
                    let bad_rows = checks["rows"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|r| r["state"] == "bad")
                        .filter_map(|r| r["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("；");
                    return Err(bad(bad_rows));
                }
            } else if inst().busy {
                return Err(bad("訓練器還在安裝，裝好再開始訓練"));
            } else if !installed(&app) {
                return Err(bad("本機訓練器還沒裝：先按「安裝訓練器」"));
            } else {
                // 舊版門禁曾放過裝一半的環境（requirements 超時仍寫了 installed.json）：開練前再核對一次，
                // 確定缺套件才撤掉「裝好了」的標記，讓頁面重新出現「安裝訓練器」可以補裝（前端開練失敗會重抓狀態）
                let kit = toolkit_dir(&app);
                let vpy = venv_python(&kit).ok_or_else(|| bad("找不到訓練器的 Python（.venv）：按「安裝訓練器」重裝"))?;
                match check_deps(&kit, &vpy).await {
                    Deps::Ok => {}
                    Deps::Unsure(e) => return Err(bad(e)),
                    Deps::Broken(e) => {
                        revoke_installed(&app).map_err(bad)?;
                        inst().error.clone_from(&e);
                        return Err(bad(e));
                    }
                }
            }
            if !kohaku {
                let vram = blocking(vram_gb).await;
                if vram + 0.5 < fam.min_vram_gb && b["force"].as_bool() != Some(true) {
                    return Err(bad(format!("這台的顯存 {vram:.0}GB 不夠煉 {}（至少要 {:.0}GB）：改用雲端顯卡或 C 站", fam.label, fam.min_vram_gb)));
                }
                if let Some(m) = b["model"].as_str().filter(|m| !m.is_empty()) {
                    model = checkpoint_path(&app, m).ok_or_else(|| bad(format!("找不到底模 {m}")))?.to_string_lossy().into_owned();
                }
            }
        }
        "ssh" => {
            ssh_path(&b, "toolkit")?;
            let base = ssh_path(&b, "base_path")?;
            if !base.is_empty() { model = base.to_owned(); }
            if !matches!(b.get("mirror").map(Value::as_str), None | Some(Some("auto" | "cn" | "off"))) {
                return Err(bad("請重新選擇網路加速方式"));
            }
        }
        "remote" => {
            if !tx(&b["url"]).starts_with("http") || tx(&b["token"]).len() < 8 {
                return Err(bad("自己的訓練機要填網址（http 開頭）和口令（至少 8 個字）"));
            }
            if kohaku {
                let conn = Conn::new(&tx(&b["url"]), &tx(&b["token"]), false).map_err(bad)?;
                if remote_kohaku(&conn.status().await.map_err(bad)?).is_none() {
                    return Err(bad(NO_REMOTE_KOHAKU));
                }
            }
        }
        "runpod" => {
            if tx(&b["gpu"]).is_empty() && !p["run"]["remote"]["pod"].is_string() {
                return Err(bad("要選一張雲端顯卡"));
            }
        }
        "civitai" => {
            if fam.civitai.is_none() {
                return Err(bad("C 站還不能煉這個家族"));
            }
        }
        _ => {
            drop(files);
            return super::train_ms::start(&app, &id, &p).await;
        }
    }
    if !kohaku {
        if let Some(prev) = p.get("params").and_then(|x| x.get("pretrained_lora_path")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            if target != "local" {
                return Err(bad("追加訓練（拿這版接著煉）目前僅支援本機訓練，遠端或 C 站訓練上沒有本機 LoRA 檔"));
            }
            resolve_pretrained_lora(&app, prev).map_err(bad)?;
        }
    }
    let cancel = job_begin(&id, "train")?;
    drop(files);
    let updated = update(&app, &id, |p| {
        let keep_remote = p["run"]["target"].as_str() == Some(target.as_str()) && p["run"]["engine"] != "kohakumoss";
        let previous = p["run"]["run_no"].as_u64().unwrap_or(0) as u32;
        let resume = kohaku_local
            && b["resume"] == true
            && p["run"]["engine"] == "kohakumoss"
            && previous > 0
            && find_resume(&trainer_dir(&app).join("work/out").join(format!("{id}_r{previous}")).join("checkpoints")).is_some();
        let same_run = !kohaku && same_run(p, &target);
        let mut number = previous;
        if !resume && !same_run {
            let (next, history) = plan_fresh_run(p);
            number = next;
            p["runs_history"] = history;
        }
        if kohaku {
            let mut defaults = kohaku_defaults(p, p["level"].as_str().unwrap_or("std"));
            if let Some(saved) = p["kohaku_params"].as_object() {
                defaults.as_object_mut().unwrap().extend(saved.clone());
            }
            p["kohaku_params"] = defaults;
        }
        if !p["run"].is_object() {
            p["run"] = json!({});
        }
        let run_snapshot = json!({
            "engine": if kohaku { "kohakumoss" } else { "toolkit" },
            "level": p["level"],
            "params": p["params"],
            "kohaku_params": p["kohaku_params"],
        });
        let r = p["run"].as_object_mut().unwrap();
        let remote = r.get("remote").cloned().filter(|_| keep_remote);
        // 上一輪送出去、成品還沒收齊的記號：同一個地方再按開始才算接回（drive 的 should_reattach）
        let sent = r.get("sent").cloned().filter(|_| keep_remote);
        let keep_got = resume || same_run;
        let (epochs, samples) = (r.get("epochs").cloned().filter(|_| keep_got), r.get("samples").cloned().filter(|_| keep_got));
        let prev_snapshot = r.get("snapshot").cloned().filter(|_| keep_got);
        let prev_loss = r.get("loss_history").cloned().filter(|_| keep_got);
        r.clear();
        if kohaku {
            r.insert("engine".into(), json!("kohakumoss"));
            r.insert("resume".into(), json!(resume));
        }
        // 舊專案接回升級前沒有輪次的那一輪時 number 是 0：不寫，工作名稱沿用觸發詞
        if number > 0 {
            r.insert("run_no".into(), json!(number));
        }
        r.insert("target".into(), json!(target));
        r.insert("state".into(), json!("starting"));
        r.insert("started".into(), json!(chrono::Utc::now().timestamp()));
        r.insert("snapshot".into(), prev_snapshot.unwrap_or(run_snapshot));
        for (k, v) in [("remote", remote), ("sent", sent), ("epochs", epochs), ("samples", samples), ("loss_history", prev_loss)] {
            if let Some(v) = v {
                r.insert(k.into(), v);
            }
        }
        Ok(())
    })
    .await;
    if let Err(e) = updated {
        job_end(&id);
        return Err(e);
    }
    emit(&app, &id, "train", "running", json!({"msg": "準備中…","target":target}));
    let (app2, id2) = (app.clone(), id.clone());
    tokio::spawn(async move {
        let (app, id) = (app2, id2);
        let r = match target.as_str() {
            "local" => local_run(&app, &id, model, kohaku_local, b["wait_queue"].as_bool().unwrap_or(true), &cancel).await,
            "remote" => match Conn::new(&tx(&b["url"]), &tx(&b["token"]), false) {
                Ok(conn) => drive(&app, &id, &conn, &cancel, &model, b["vram_gb"].as_f64().unwrap_or(24.0), &Pending::default()).await,
                Err(e) => Err(e),
            },
            "ssh" => ssh_run(&app, &id, &model, fam, b["toolkit"].as_str().unwrap_or(""), b["mirror"].as_str().unwrap_or("auto"), &cancel).await,
            "runpod" => runpod_run(&app, &id, &tx(&b["gpu"]), &cancel).await,
            _ => civ_run(&app, &id, b["max_cost"].as_f64().unwrap_or(0.0), &cancel).await,
        };
        finish(&app, &id, &target, r).await;
    });
    ok(json!({"ok": true}))
}

// ================================================================ 驗收

pub async fn sample(State(app): State<Shared>, UrlPath((id, file)): UrlPath<(String, String)>) -> ApiResult {
    let p = load(&app, &id)?;
    // 這一輪或過往紀錄裡登記過的樣張才給看（檔名白名單，不讓人隨便讀資料夾）
    let lists = std::iter::once(&p["run"]["samples"]).chain(p["runs_history"].as_array().into_iter().flatten().map(|h| &h["samples"]));
    if !lists.flat_map(|l| l.as_array().into_iter().flatten()).any(|s| s["file"].as_str() == Some(file.as_str())) {
        return Err(not_found("找不到這張樣張"));
    }
    file_response(pdir(&app, &id).join("out").join("samples").join(file), None).await
}

fn epoch_file(p: &Value, n: u64) -> Option<String> {
    p["run"]["epochs"].as_array()?.iter().find(|e| e["n"].as_u64() == Some(n))?["file"].as_str().map(str::to_string)
}

pub async fn compare(State(app): State<Shared>, UrlPath(id): UrlPath<String>, Body(b): Body) -> ApiResult {
    let p = load(&app, &id)?;
    if job_kind(&id) == Some("train") {
        return Err(bad("還在訓練，顯卡讓不出來；等它煉完再出對照表"));
    }
    let Some(Value::Object(base)) = b.get("params").cloned() else { return Err(bad("要帶 params（生成頁現在的設定）")) };
    let all: Vec<u32> = p["run"]["epochs"].as_array().into_iter().flatten().filter_map(|e| e["n"].as_u64()).map(|n| n as u32).collect();
    let mut epochs: Vec<u32> = b["epochs"].as_array().map_or_else(|| all.clone(), |a| a.iter().filter_map(Value::as_u64).map(|n| n as u32).filter(|n| all.contains(n)).collect());
    epochs.sort_unstable();
    epochs.dedup();
    let strengths: Vec<f64> = b["strengths"].as_array().map_or_else(|| vec![0.6, 0.8, 1.0], |a| a.iter().filter_map(Value::as_f64).filter(|s| (0.05..=2.0).contains(s)).take(5).collect());
    if epochs.is_empty() || strengths.is_empty() {
        return Err(bad("還沒有煉好的版本可以比"));
    }
    let baseline = b["baseline"].as_bool().unwrap_or(true);
    if epochs.len() * strengths.len() + usize::from(baseline) > 60 {
        return Err(bad("格子太多（超過 60 張），少選幾版或幾個強度"));
    }
    // 家族對不上的 LoRA 會被生圖流程默默略過：先擋，並替還沒登記的檔補上底模（檔頭認不出來時靠它）
    let fam = fam_of(&p)?;
    let model = base.get("model").and_then(Value::as_str).unwrap_or("");
    let workflow_set = model.starts_with(crate::image_wf::PREFIX);
    let model_fam = crate::families::family_of(&app.paths.unet_roots(), model);
    let lora_roots = app.paths.lora_roots();
    for n in &epochs {
        let Some(file) = epoch_file(&p, u64::from(*n)) else { continue };
        register_epoch(&app, &id, &p, fam, &file, u64::from(*n));
        let meta = app.db.lora_meta().unwrap_or_default();
        let lora_fam = crate::families::lora_family(&lora_roots, &file, meta.get(&file));
        if let Some(why) = train::compare_block(fam, model_fam, lora_fam, workflow_set) {
            return Err(bad(why));
        }
    }
    let seed = base.get("seed").and_then(crate::py::int).filter(|s| *s >= 0).unwrap_or(20_261_110);
    let mut cells = Vec::new();
    for (n, strength, seed) in train::compare_jobs(&epochs, &strengths, seed, baseline) {
        let loras = if n == 0 {
            json!([])
        } else {
            let Some(file) = epoch_file(&p, u64::from(n)) else { continue };
            json!([{"name":file, "strength":strength, "enabled":true}])
        };
        let mut q = base.clone();
        q.insert("seed".into(), json!(seed));
        q.insert("loras".into(), loras);
        let jobs = super::api_gen::submit_jobs(&app, q, 1).await?;
        cells.push(json!({"epoch": n, "strength": strength, "seed": seed, "job": jobs.first().map(|j| j["job"].clone())}));
    }
    ok(json!({"cells": cells, "epochs": epochs, "strengths": strengths}))
}

pub async fn adopt(State(app): State<Shared>, UrlPath(id): UrlPath<String>, Body(b): Body) -> ApiResult {
    let p = load(&app, &id)?;
    let fam = fam_of(&p)?;
    let n = b["epoch"].as_u64().ok_or_else(|| bad("要給 epoch（第幾版）"))?;
    let file = epoch_file(&p, n).ok_or_else(|| bad("沒有這一版"))?;
    let strength = b["strength"].as_f64().filter(|s| (0.05..=2.0).contains(s)).unwrap_or(1.0);
    let trigger = p["trigger"].as_str().unwrap_or("");
    app.db.set_lora_meta(&file, &json!({
        "title": train::epoch_title(&p, n),
        "triggers": [trigger],
        "strength": strength,
        "base_model": crate::modelhub::meta_base(Some(fam.id)),
        "source": "train",
        "train_project": id,
    }))?;
    let p = update(&app, &id, |p| {
        p["adopted"] = json!({"epoch": n, "file": file, "strength": strength});
        Ok(())
    })
    .await?;
    ok(json!({"ok": true, "project": p}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_dataset_includes_only_enabled_kohaku_masks() {
        let dir = std::env::temp_dir().join(train::new_id());
        let images = dir.join("images");
        std::fs::create_dir_all(&images).unwrap();
        for file in ["0001.png", "0001.mask.png", "0002.png", "0003.mask.png"] {
            std::fs::write(images.join(file), file).unwrap();
        }
        let zip = dir.join("dataset.zip");
        for (engine, enabled, has_mask) in [("kohakumoss", true, true), ("kohakumoss", false, false), ("toolkit", true, false)] {
            let p = json!({
                "run": {"engine": engine},
                "kohaku_params": {"loss_mask": enabled},
                "images": [{"file":"0001.png"}, {"file":"0002.png"}, {"file":"0003.png","off":true}],
            });
            assert_eq!(pack_dataset(&dir, &p, &zip).unwrap(), 2);
            let mut z = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
            assert_eq!(z.by_name("0001.mask.png").is_ok(), has_mask);
            assert_eq!(z.len(), if has_mask { 5 } else { 4 });
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pack_dataset_includes_caption_mix_sidecars_for_live_kohaku_images() {
        use std::io::Read;

        let dir = std::env::temp_dir().join(train::new_id());
        let images = dir.join("images");
        std::fs::create_dir_all(&images).unwrap();
        let caption = r#"{"captions":[{"text":"柔和色彩","weight":1}]}"#;
        for file in ["0001.png", "0001.json", "0002.png", "0003.json"] {
            std::fs::write(images.join(file), caption).unwrap();
        }
        let zip = dir.join("dataset.zip");
        for (engine, enabled, included) in [
            ("kohakumoss", true, true),
            ("kohakumoss", false, false),
            ("toolkit", true, false),
        ] {
            let p = json!({
                "run": {"engine": engine},
                "kohaku_params": {"caption_mix": enabled},
                "images": [{"file":"0001.png"}, {"file":"0002.png"}, {"file":"0003.png","off":true}],
            });
            assert_eq!(pack_dataset(&dir, &p, &zip).unwrap(), 2);
            let mut z = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
            assert!(z.by_name("0001.txt").is_ok());
            assert!(z.by_name("0002.json").is_err());
            assert!(z.by_name("0003.json").is_err());
            if included {
                let mut text = String::new();
                z.by_name("0001.json").unwrap().read_to_string(&mut text).unwrap();
                assert_eq!(text, caption);
            } else {
                assert!(z.by_name("0001.json").is_err());
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn remote_kohaku_missing_is_clear_error() {
        let st = json!({"state": "idle", "kohaku": null});
        assert!(remote_kohaku(&st).is_none());
        let e = remote_kohaku_paths(&st, "/content/train_work/data", "/content/train_work/out", "a_r1", 15.0).err().unwrap();
        assert!(e.contains("KOHAKUMOSS"), "{e}");
    }

    #[test]
    fn remote_kohaku_train_py_uses_remote_paths() {
        let st = json!({"kohaku": {"repo": "/content/KohakuMossTrainer", "kogine": "/content/km-venv/bin/kogine", "weights": "/content/moss_weights"}});
        let (paths, kogine) = remote_kohaku_paths(&st, "/content/train_work/data", "/content/train_work/out", "abc_r2", 15.0).unwrap();
        assert_eq!(kogine, "/content/km-venv/bin/kogine");
        let p = json!({"kind": "style", "kohaku_params": {"steps": 1200, "grad_acc": 2, "saves": 6}});
        let (data, train) = train::kohaku_configs(&p, &paths);
        for line in [
            r#"use_config("/content/KohakuMossTrainer/configs/moss/_base/base_lora.py")"#,
            r#"use_config("/content/KohakuMossTrainer/configs/moss/vram/vram_16g.py")"#,
            r#"WEIGHTS = "/content/moss_weights""#,
            r#"CACHE_DIR = "/content/train_work/kohaku_cache/abc_r2""#,
            r#"OUTPUT_DIR = "/content/train_work/out""#,
            r#"RUN_NAME = "abc_r2""#,
            "STEPS = 1200",
            "GRAD_ACC = 2",
            "SAVE_EVERY = 200",
        ] {
            assert!(train.lines().any(|l| l == line), "找不到 {line}");
        }
        assert!(data.contains(r#""path": "/content/moss_weights""#));
        assert!(!train.contains("RESUME") && !train.contains("F:\\\\"));
    }

    #[test]
    fn fresh_run_never_touches_adopted() {
        let p = json!({"run":{"run_no":1,"epochs":[{"n":2}],"ended":123},"adopted":{"file":r"moss\xk\xk_e2.safetensors"}});
        let (n, history) = plan_fresh_run(&p);
        assert_eq!(n, 2);
        assert_eq!(history, json!([{"run_no":1,"epochs":[{"n":2}],"ended":123}]));
        let next = json!({"id": "t97e4fa0ef399", "trigger": "xk", "run": {"run_no": n}});
        let path = lora_rel(train::fam("moss").unwrap(), &train::saved_lora_name(&next, n), 1);
        assert_eq!(path, r"moss\xk_97e4fa_r2\xk_97e4fa_r2_e1.safetensors");
        assert_ne!(p["adopted"]["file"], path);
        // 舊一輪的樣張清單跟著進紀錄（開新一輪後畫面上還看得到）
        let s = json!([{"file": "1700000000__000000200_0.jpg", "step": 200, "idx": 0}]);
        let (_, history) = plan_fresh_run(&json!({"run": {"run_no": 1, "samples": s}}));
        assert_eq!(history[0]["samples"], s);
    }

    #[test]
    fn resume_without_checkpoint_starts_fresh() {
        let dir = std::env::temp_dir().join(train::new_id());
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(find_resume(&dir), None);
        for name in ["step_00000400", "step_00000200"] {
            let checkpoint = dir.join(name);
            std::fs::create_dir(&checkpoint).unwrap();
            for file in ["state.json", "trainable.safetensors"] {
                std::fs::write(checkpoint.join(file), b"").unwrap();
            }
        }
        std::fs::create_dir(dir.join("step_00000800")).unwrap();
        assert_eq!(find_resume(&dir), Some(dir.join("step_00000400")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn classify_error_kinds() {
        for (msg, kind) in [("CUDA out of memory","oom"), ("OutOfMemoryError","oom"),
            ("No such file: x.safetensors","missing_model"), ("torch.cuda.is_available","driver"),
            ("no CUDA GPUs","driver"), ("No space left","disk"), ("磁碟空間不足","disk"), ("unknown","other")] {
            assert_eq!(classify_error(msg), kind);
        }
    }

    fn export(run: &str, step: u32) -> String {
        format!("{run}/checkpoints/step_{step:08}/export/x-comfy.safetensors")
    }

    #[test]
    fn kohaku_collect_maps_step_to_version() {
        let files = vec![export("a_r1",400), export("a_r1",200)];
        assert_eq!(kohaku_versions(&files,"a_r1"), vec![(1,200,files[1].clone()), (2,400,files[0].clone())]);
    }

    #[test]
    fn kohaku_collect_ignores_other_runs() {
        let files = vec![export("a_r10",200), export("a_r1",400), export("b_r1",200)];
        assert_eq!(kohaku_versions(&files,"a_r1"), vec![(1,400,files[1].clone())]);
    }

    #[test]
    fn lora_paths_follow_family_folder() {
        assert_eq!(lora_rel(train::fam("anima").unwrap(), "xk", 3), "xk\\xk_e3.safetensors");
        assert_eq!(lora_rel(train::fam("qwen21").unwrap(), "xk", 10), "qwen21\\xk\\xk_e10.safetensors");
    }

    #[test]
    fn ssh_probe_records_check_paths_and_versions() {
        let record = "banner\r\nPAINTDECK_KIT\t/app/kit\t/usr/bin/python3\t";
        for (version, preferred, warn) in [("0.13.41", "", false), ("0.14.0", "", false), ("0.9.99", "/app/kit", true), ("unknown", "/app/kit", true)] {
            let output = format!("{record}{version}\r\n");
            let kit = parse_ssh_kit(&output, preferred).unwrap().unwrap();
            assert_eq!((kit.dir, kit.python, kit.version, kit.warn), ("/app/kit", "/usr/bin/python3", version, warn));
        }
        assert!(parse_ssh_kit("banner\nPAINTDECK_NONE\n", "").unwrap().is_none());
        for bad in [format!("{record}unknown"), format!("{record}0.9.99"), format!("{record}1.0.0\nPAINTDECK_NONE"), format!("{record}1.0.0\textra"),
            record.replace("/app/kit", "relative") + "1.0.0", record.replace("python3", "py;bad") + "1.0.0", String::new()] {
            assert!(parse_ssh_kit(&bad, "").is_err());
        }
    }

    #[test]
    fn runpod_body_keeps_secrets_out_of_command() {
        let b = runpod_body(&["NVIDIA A40".to_string()], "secret-token-xyz", b"print('agent')");
        let cmd = b["dockerStartCmd"][2].as_str().unwrap();
        assert!(!cmd.contains("secret-token-xyz"), "口令不能寫在開機指令裡");
        assert!(cmd.contains("--toolkit /app/ai-toolkit") && cmd.contains("--port 8000") && !cmd.contains("install"));
        assert_eq!(b["imageName"], format!("ostris/aitoolkit:{}", train::TOOLKIT_VERSION));
        assert_eq!(b["allowedCudaVersions"], json!(["13.0","13.1","13.2","13.4","13.5"]));
        assert_eq!(b["env"]["TRAIN_TOKEN"], "secret-token-xyz");
        assert_eq!(b["ports"], json!(["8000/http"]));
        assert_eq!(b["name"], "anima-train");
        let agent = base64::engine::general_purpose::STANDARD.decode(b["env"]["TRAIN_AGENT_B64"].as_str().unwrap()).unwrap();
        assert_eq!(agent, b"print('agent')");
    }

    #[test]
    fn same_run_or_fresh() {
        let p = |run: Value, params: Value| json!({"run": run, "params": params});
        // C 站：記著任務編號才接回；收完（編號已清）再按開始＝新的一輪，不會接回舊任務直接收工
        assert!(same_run(&p(json!({"target": "civitai", "state": "stopped", "remote": {"workflow": "w1"}}), json!({})), "civitai"));
        assert!(same_run(&p(json!({"target": "civitai", "state": "error", "remote": {"workflow": "w1"}}), json!({})), "civitai"));
        assert!(!same_run(&p(json!({"target": "civitai", "state": "done", "cost": 500}), json!({})), "civitai"));
        assert!(!same_run(&p(json!({"target": "civitai", "state": "error"}), json!({})), "civitai"));
        // ai-toolkit：上一輪沒好好結束才沿用；煉完、換地方、指定續煉檔都開新輪
        assert!(same_run(&p(json!({"target": "local", "state": "stopped"}), json!({})), "local"));
        assert!(!same_run(&p(json!({"target": "local", "state": "done"}), json!({})), "local"));
        assert!(!same_run(&p(json!({"target": "ssh", "state": "error"}), json!({})), "local"));
        assert!(!same_run(&p(json!({"target": "local", "state": "stopped"}), json!({"pretrained_lora_path": "a.safetensors"})), "local"));
        assert!(!same_run(&p(json!({}), json!({})), "local"));
        // 上一輪是 KohakuMoss：不沿用（由 resume 決定）
        assert!(!same_run(&p(json!({"target": "local", "state": "stopped", "engine": "kohakumoss"}), json!({})), "local"));
    }

    #[test]
    fn reattach_rules() {
        // RunPod 保留下來的機器：小幫手已經煉完（下載中斷後按開始）要接回、只補抓，不重傳重煉
        for st in ["done", "error", "stopped", "running"] {
            assert!(should_reattach(Some("runpod"), st, true, false), "{st}");
        }
        // 新租的機器小幫手是 idle：照常上傳開跑
        assert!(!should_reattach(Some("runpod"), "idle", true, false));
        // 上一輪已經收齊（sent 已清）再按開始＝煉新的一輪，不能接回舊的 done 直接收工
        for t in ["runpod", "ssh"] {
            assert!(!should_reattach(Some(t), "done", false, false), "{t}");
            assert!(should_reattach(Some(t), "running", false, false), "{t}");
        }
        assert!(should_reattach(Some("ssh"), "done", true, false));
        assert!(!should_reattach(Some("ssh"), "idle", true, false));
        // 自己的訓練機：上一輪沒收齊（sent）才接回；上一輪已經收齊（同一個小幫手煉第二輪）要重新開跑
        assert!(should_reattach(Some("remote"), "done", true, true));
        assert!(!should_reattach(Some("remote"), "done", false, true));
        // 別的專案在同一台機器上跑：不是自己的檔就不接
        assert!(!should_reattach(Some("remote"), "running", true, false));
        assert!(should_reattach(Some("remote"), "running", false, true));
        assert!(!should_reattach(Some("local"), "done", true, true));
    }

    #[test]
    fn collect_errors_keep_the_pod() {
        // 開跑後出任何錯（不論錯誤字串）都保留機器
        for e in ["連不到訓練機：timeout", "寫不了 x：拒絕存取", "存不了 x：磁碟已滿", "專案檔存不了：x", "下載中斷：x"] {
            assert!(keep_pod(&Err(e.to_string()), true), "{e}");
        }
        // 還沒開跑、或已經收齊／按了停止：關機
        assert!(!keep_pod(&Err("訓練機回應 500".into()), false));
        assert!(!keep_pod(&Ok("done"), false));
        assert!(!keep_pod(&Ok("stopped"), true));
    }

    #[test]
    fn runpod_404_counts_as_deleted() {
        assert!(super::super::api_cloud::runpod_gone("RunPod 回應 404：{\"error\":\"pod not found\"}"));
        assert!(!super::super::api_cloud::runpod_gone("RunPod 回應 500：internal"));
        assert!(!super::super::api_cloud::runpod_gone("連不到 RunPod：timeout"));
    }

    #[test]
    fn sample_names_are_whitelisted() {
        assert_eq!(sample_base("lora/samples/1700000000__000000250_0.jpg"), Some("1700000000__000000250_0.jpg"));
        assert_eq!(sample_base("p1_r2/samples/s_00100_0.png"), Some("s_00100_0.png"));
        // 反斜線也當分隔：只留最後一段檔名，寫不到 samples 外面
        assert_eq!(sample_base(r"lora/samples/..\..\evil.jpg"), Some("evil.jpg"));
        assert_eq!(sample_base(r"C:\Windows\x.png"), Some("x.png"));
        for bad in ["lora/samples/..", r"lora/samples/..\..", "lora/samples/C:", "lora/samples/.hidden.jpg", "lora/samples/a b.jpg", ""] {
            assert_eq!(sample_base(bad), None, "{bad}");
        }
    }

    #[test]
    fn merged_versions_do_not_repeat() {
        let mut all = vec![json!({"file": "a.jpg"}), json!({"file": "b.jpg"})];
        merge_unique(&mut all, vec![json!({"file": "b.jpg"}), json!({"file": "c.jpg"})], "file");
        assert_eq!(all, vec![json!({"file": "a.jpg"}), json!({"file": "b.jpg"}), json!({"file": "c.jpg"})]);
    }

    #[test]
    fn ssh_stop_checks_project_and_pid() {
        let s = ssh_stop_script("/home/u/train", "p123");
        assert!(s.contains("cd '/home/u/train'"));
        assert!(s.contains("$(cat project 2>/dev/null) == 'p123'") && s.contains("owned_pid") && s.contains("flock"));
        assert!(s.contains("kill -TERM -- \"-$pid\""));
    }
}
