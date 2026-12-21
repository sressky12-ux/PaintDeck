//! 本機、RunPod 與 C 站訓練執行後端。

use super::*;
use super::trainer::{toolkit_dir, venv_python};
use super::chat::{Conn, Pending, drive, keep_pod, lora_rel, protect_adopted, register_epoch, set_run};

// ================================================================ 本機

/// 使用者選的 SDXL 整包模型 → 絕對路徑
pub(super) fn checkpoint_path(app: &Shared, name: &str) -> Option<PathBuf> {
    if name.contains("..") {
        return None;
    }
    app.paths.unet_roots().into_iter().map(|r| r.join(name)).find(|p| p.is_file())
}

pub(super) async fn wait_queue(app: &Shared, id: &str, cancel: &CancellationToken) -> bool {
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

pub(super) async fn local_run(app: &Shared, id: &str, model: String, kohaku: bool, wait: bool, cancel: &CancellationToken) -> Result<&'static str, String> {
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
pub(super) fn seal(s: &str) -> Option<String> {
    crate::settings::protect(s).ok()
}
#[cfg(not(windows))]
pub(super) fn seal(s: &str) -> Option<String> {
    Some(s.to_string())
}
#[cfg(windows)]
pub(super) fn unseal(s: &str) -> Option<String> {
    crate::settings::unprotect(s).ok()
}
#[cfg(not(windows))]
pub(super) fn unseal(s: &str) -> Option<String> {
    Some(s.to_string())
}

pub(super) fn runpod_body(gpu_ids: &[String], token: &str, agent_py: &[u8]) -> Value {
    json!({
        "name": RUNPOD_POD, "imageName": train::TOOLKIT_IMAGE, "gpuTypeIds": gpu_ids, "gpuCount": 1, "cloudType": "SECURE",
        "allowedCudaVersions": ["13.0", "13.1", "13.2", "13.4", "13.5"], "containerDiskInGb": 80, "volumeInGb": 0, "ports": [format!("{RUNPOD_PORT}/http")],
        "env": {"TRAIN_TOKEN": token, "TRAIN_AGENT_B64": base64::engine::general_purpose::STANDARD.encode(agent_py)},
        "dockerStartCmd": ["bash", "-c", train::image_boot_script(RUNPOD_PORT)],
    })
}

/// 刪機。使用者先在 RunPod 網站刪掉了（回 404）也算關好，不然專案會一直卡在「關不掉」
pub(super) async fn runpod_delete(app: &Shared, pod: &str) -> Result<(), String> {
    match app.agent.cloud.rp(reqwest::Method::DELETE, &format!("/pods/{pod}"), None).await {
        Ok(_) => Ok(()),
        Err(e) if crate::server::api_cloud::runpod_gone(&e) => Ok(()),
        Err(e) => Err(e),
    }
}

pub(super) const SSH_PORT: u16 = 38200;
pub(super) const SSH_REMINDER: &str = "機器還開著：開關機和計費在那家網站，用完記得去關機";
static SSH_TRAIN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 同時核對工作階段和程序的啟動時間，舊 pid 被別人用走時不會誤關。
pub(super) const SSH_PID_CHECK: &str = r#"owned_pid() {
    read -r pid born < boot.pid 2>/dev/null && [[ $pid =~ ^[1-9][0-9]*$ ]] &&
    [[ $(awk '{print $6, $22}' "/proc/$pid/stat" 2>/dev/null) == "$pid $born" ]]
}"#;

pub(super) fn safe_train_path(path: &str) -> bool {
    path.starts_with('/') && crate::server::api_cloud::safe_word(path, "/._-~")
}

pub(super) fn ssh_path<'a>(body: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    match body.get(key) {
        None => Ok(""),
        Some(Value::String(s)) if s.is_empty() || safe_train_path(s) => Ok(s),
        _ => Err(bad("主機路徑要以 / 開頭，只能用英數字、斜線、點、底線、波浪號和減號")),
    }
}

pub(super) struct SshKit<'a> {
    pub(super) dir: &'a str,
    pub(super) python: &'a str,
    pub(super) version: &'a str,
    pub(super) warn: bool,
}

pub(super) fn version_parts(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.');
    let numbers = [parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?];
    parts.next().is_none().then_some(numbers)
}

pub(super) fn parse_ssh_kit<'a>(output: &'a str, preferred: &str) -> Result<Option<SshKit<'a>>, String> {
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

pub(super) async fn ssh_run(app: &Shared, id: &str, model: &str, fam: &Fam, preferred: &str, mirror: &str, cancel: &CancellationToken) -> Result<&'static str, String> {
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
        train::TOOLKIT_VERSION, include_str!("../../../../resources/train/ssh_probe.sh").replace("\r\n", "\n"));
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

pub(super) async fn runpod_run(app: &Shared, id: &str, gpu: &str, cancel: &CancellationToken) -> Result<&'static str, String> {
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
pub(in crate::server) async fn stop_remote(app: &Shared, id: &str) -> ApiResult {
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
pub(super) fn ssh_stop_script(dir: &str, id: &str) -> String {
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

pub(super) fn civitai_key(app: &Shared) -> Result<String, String> {
    std::env::var("CIVITAI_TOKEN")
        .ok()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .or_else(|| Some(app.civitai.key()).filter(|k| !k.is_empty()))
        .ok_or_else(|| "找不到 Civitai 金鑰：到「設定」填入你的 Civitai API key".to_string())
}

pub(super) async fn civ(app: &Shared, method: reqwest::Method, path: &str, json_body: Option<&Value>, raw: Option<(Vec<u8>, &str)>) -> Result<Value, String> {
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
pub(super) async fn civ_upload(app: &Shared, id: &str, cancel: &CancellationToken) -> Result<Vec<(String, String)>, String> {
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

pub(super) async fn civ_quote(app: &Shared, id: &str, cancel: &CancellationToken) -> Result<(f64, Vec<(String, String)>), String> {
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

pub(super) async fn civ_run(app: &Shared, id: &str, max_cost: f64, cancel: &CancellationToken) -> Result<&'static str, String> {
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
