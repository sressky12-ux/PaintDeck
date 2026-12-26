//! 本機訓練器目錄檢查、安裝與移除。

use super::*;

// ================================================================ 本機訓練器

#[derive(Default)]
pub(super) struct Install {
    pub(super) busy: bool,
    pub(super) log: Vec<String>,
    pub(super) error: String,
}

static INSTALL: LazyLock<Mutex<Install>> = LazyLock::new(|| Mutex::new(Install::default()));
static TOOLKIT_OPERATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
// 讓訓練啟動時的環境檢查與 job_begin，和移除時的 training_id 檢查與刪檔互斥。
pub(super) static TRAINER_FILES: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

pub(super) fn inst() -> std::sync::MutexGuard<'static, Install> {
    INSTALL.lock().unwrap_or_else(|e| e.into_inner())
}

pub(in crate::server) fn trainer_dir(app: &Shared) -> PathBuf {
    app.paths.root.join("trainer")
}

pub(super) fn toolkit_dir(app: &Shared) -> PathBuf {
    trainer_dir(app).join("ai-toolkit")
}

/// 訓練器自己的 Python（ai-toolkit 的安裝管理器建在它資料夾裡的 .venv）
pub(super) fn venv_python(toolkit: &Path) -> Option<PathBuf> {
    [".venv", "venv"]
        .iter()
        .map(|v| if cfg!(windows) { toolkit.join(v).join("Scripts").join("python.exe") } else { toolkit.join(v).join("bin").join("python") })
        .find(|p| p.is_file())
}

pub(super) fn installed(app: &Shared) -> bool {
    trainer_dir(app).join("installed.json").is_file() && venv_python(&toolkit_dir(app)).is_some()
}

pub(in crate::server) fn trainer_view(app: &Shared) -> Value {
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

pub(super) fn dir_size(dir: &Path, toolkit_root: bool) -> u64 {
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

pub(in crate::server) fn quiet(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    cmd.stdin(Stdio::null()).env_remove("PYTHONPATH").env_remove("PYTHONHOME");
}

/// 找一顆能跑 ai-toolkit 安裝管理器的 Python（只用標準庫、3.8 以上就行；它會自己另外建環境，不會裝東西進這顆）
pub(super) async fn bootstrap_python(app: &Shared) -> Option<PathBuf> {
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

pub(super) fn say(app: &Shared, line: impl Into<String>) {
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
pub(super) async fn run_logged(app: &Shared, cmd: tokio::process::Command) -> Result<(), String> {
    run_logged_with_error(app, cmd, None).await
}

pub(super) async fn run_logged_with_error(app: &Shared, cmd: tokio::process::Command, exit_error: Option<(i32, &str)>) -> Result<(), String> {
    let st = run_logged_to(app, cmd, say, None).await?;
    if st.success() {
        Ok(())
    } else if let Some((_, msg)) = exit_error.filter(|(code, _)| st.code() == Some(*code)) {
        Err(msg.to_string())
    } else {
        Err(format!("指令失敗（代碼 {}），往上看最後幾行訊息", st.code().unwrap_or(-1)))
    }
}

pub(in crate::server) async fn forward_lines(app: &Shared, reader: impl tokio::io::AsyncRead + Unpin, sink: fn(&Shared, String)) {
    let mut lines = BufReader::new(reader).split(b'\n');
    while let Ok(Some(line)) = lines.next_segment().await {
        // 進度條用 \r 重畫同一行：只留最後一段
        if let Some(last) = String::from_utf8_lossy(&line).split('\r').map(str::trim).rfind(|s| !s.is_empty()) {
            sink(app, last.chars().take(300).collect());
        }
    }
}

pub(in crate::server) async fn run_logged_to(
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

pub(super) const SITE_FIX: &str = "import glob, locale, os, sys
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
pub(super) const DEPS_CHECK: &str = r#"import os, re, sys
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
pub(super) const NET_HINT: &str = "在中國大陸的話，先把代理工具切到 TUN（虛擬網卡）模式再按一次「安裝訓練器」：pip 和 git 不一定會走系統代理";

/// 辨識安裝失敗是不是「找不到支援的顯卡」，避免誤掛大陸代理提示。
pub(super) fn install_error_message(err: &str, logs: &[String]) -> String {
    let no_gpu = logs.iter().rev().take(20).any(|line| {
        let low = line.to_ascii_lowercase();
        low.contains("no supported gpu detected") || low.contains("torch.cuda.is_available() is false")
    });
    if no_gpu {
        "找不到支援的訓練顯卡（Windows 本機訓練器目前僅支援 NVIDIA 顯卡）。若使用 AMD 顯卡，可依下方教學改用 WSL2（Ubuntu）＋ ROCm 7.2 接繪匣訓練小幫手，或改選雲端顯卡／C 站／魔塔。".into()
    } else {
        format!("{err}。{NET_HINT}")
    }
}

/// 套件核對結果。Broken＝確定裝得不完整（該撤「裝好了」的標記、要重裝）；Unsure＝檢查本身沒跑成（逾時、開不起來），環境可能是好的
pub(super) enum Deps {
    Ok,
    Broken(String),
    Unsure(String),
}

/// 訓練器環境的套件有沒有齊
pub(super) async fn check_deps(kit: &Path, vpy: &Path) -> Deps {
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
pub(super) async fn env_usable(kit: &Path, vpy: &Path) -> Deps {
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
pub(super) fn revoke_installed(app: &Shared) -> Result<(), String> {
    let f = trainer_dir(app).join("installed.json");
    match std::fs::remove_file(&f) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("撤不掉訓練器的安裝標記 {}（{e}）", f.display())),
        _ => Ok(()),
    }
}

pub(super) async fn install_run(app: &Shared) -> Result<(), String> {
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
            let logs = inst().log.clone();
            return Err(install_error_message(&e, &logs));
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

pub(in crate::server) fn remove_toolkit_files(dir: &Path) -> std::io::Result<()> {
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
