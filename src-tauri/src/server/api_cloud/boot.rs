//! 雲端主機開機、RunPod／SSH 初始化與遠端啟動。

use super::*;

// ================================================================ 開機
/// 這些 step 代表 boot.sh 已經跑完（ComfyUI、模型都裝好了）
pub(super) const INSTALLED: &[&str] = &["installed", "start", "ready"];

/// 讀「裝到哪、裝了哪些包」的指令：每一段前面加記號（step 檔本身就有換行，不能靠第幾行）
pub(super) fn install_probe(d: &str) -> String {
    format!("printf 'S:'; cat '{d}/step' 2>/dev/null; echo; printf 'P:'; cat '{d}/packs' 2>/dev/null; echo")
}

/// install_probe 的輸出 → (step, 已經裝的包)。舊版裝的機器沒有 packs 檔：當成只有助手（舊版只會裝它）
pub(super) fn parse_install(out: &str) -> (String, Packs) {
    let (mut step, mut have) = (String::new(), None);
    for l in out.lines() {
        if let Some(x) = l.strip_prefix("S:") {
            step = x.trim().to_string();
        } else if let Some(x) = l.strip_prefix("P:").map(str::trim).filter(|x| !x.is_empty()) {
            have = Some(Packs::from_tag(x));
        }
    }
    (step, have.unwrap_or_default())
}

pub(super) async fn start_run(app: &Shared, token: &CancellationToken) -> Result<(), String> {
    let cloud = &app.agent.cloud;
    let existing = cloud.st().pod.clone();
    if existing.is_none() && cloud.provider() == "url" {
        cloud.set(app, "starting", "連線中…");
        let msg = cloud.check_url().await?;
        {
            let mut s = cloud.st();
            s.loras.clear();
            s.inputs.clear();
        }
        cloud.touch();
        cloud.set(app, "ready", msg);
        return Ok(());
    }
    let mut pod = match existing {
        Some(p) => p,
        None if cloud.provider() == "ssh" => {
            cloud.set(app, "starting", "準備 SSH 金鑰…");
            cloud.ensure_key().await?;
            let p = cloud.ssh_pod();
            cloud.save_pod(&p)?;
            cloud.st().pod = Some(p.clone());
            p
        }
        None => {
            cloud.set(app, "starting", "準備 SSH 金鑰…");
            let pubk = cloud.ensure_key().await?;
            let key = cloud.st().gpu.clone();
            let opt = cloud.choice(&key).ok_or_else(|| format!("顯卡清單裡找不到選的那張卡（{key}）：按顯卡清單旁的 ↻ 再選一次"))?;
            cloud.set(app, "starting", format!("租 {}…", opt.name));
            let gpu = opt.ids.first().ok_or("請重新整理 RunPod 顯卡清單")?;
            let body = runpod::boot_body(gpu,cloud.packs().container_gb(),pubk);
            let r = cloud.api(reqwest::Method::POST,"/pods",Some(&body)).await?;
            let id=tx(&r["id"]);
            let p = Pod {
                kind: "runpod".into(),
                id,
                price: r["cost"].as_f64().unwrap_or(opt.price_hi),
                created: now(),
                gpu: gpu_name_of(&r).unwrap_or_else(|| opt.name.to_string()),
                user: "root".into(),
                dir: RUNPOD_DIR.into(),
                llm_port: 8199,
                comfy_port: 8188,
                packs: cloud.packs().tag(),
                ..Default::default()
            };
            // 先放進記憶體再寫檔：寫檔失敗時開機失敗的清理才看得到這台、把它刪掉（錯誤訊息帶機器編號）
            cloud.st().pod = Some(p.clone());
            cloud.save_pod(&p)?;
            p
        }
    };
    // RunPod：等它拿到 IP 和 SSH port
    let t0 = std::time::Instant::now();
    while pod.kind == "runpod" && (pod.ip.is_empty() || pod.port == 0) {
        if token.is_cancelled() {
            return Err("已取消".into());
        }
        if t0.elapsed() > Duration::from_secs(15 * 60) {
            return Err("機器 15 分鐘還沒開好".into());
        }
        cloud.set(app, "starting", "等機器開機…");
        let r = cloud.api(reqwest::Method::GET, &format!("/pods/{}", pod.id), None).await?;
        if let Some(p) = r["cost"].as_f64() {
            pod.price = p;
        }
        if let Some(g) = gpu_name_of(&r) {
            pod.gpu = g;
        }
        if let Some((ip,port))=runpod::ssh(&r)? {
            pod.ip = ip;
            pod.port = port;
            cloud.st().pod = Some(pod.clone());
            cloud.save_pod(&pod)?;
            break;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    // 等 SSH 能連（自己的主機本來就開著：連不上多半是位址、帳號或公鑰沒加，不用等那麼久）
    let max_tries = if pod.kind == "ssh" { 3 } else { 30 };
    let mut tries = 0;
    loop {
        if token.is_cancelled() {
            return Err("已取消".into());
        }
        match cloud.ssh(&pod, "echo ok", None, Duration::from_secs(40)).await {
            Ok(_) => break,
            Err(e) if tries >= max_tries => {
                return Err(if pod.kind == "ssh" {
                    format!("SSH 連不上：{e}。檢查主機位址、埠、帳號，以及生圖站的公鑰有沒有加進那台主機（雲端設定裡可以複製）")
                } else {
                    format!("SSH 一直連不上：{e}")
                })
            }
            Err(_) => {}
        }
        tries += 1;
        cloud.set(app, "starting", "等 SSH 連得上…");
        tokio::time::sleep(Duration::from_secs(6)).await;
    }
    if pod.kind == "ssh" && !pod.dir.starts_with('/') {
        cloud.set(app, "starting", "檢查主機…");
        cloud.ssh_probe(&mut pod).await?;
        cloud.st().pod = Some(pod.clone());
        cloud.save_pod(&pod)?;
    }
    let d = pod.dir.clone();
    // 安裝（已經裝過就跳過：接回來的機器、裝過的主機）
    let (step, have) = parse_install(&cloud.ssh(&pod, &install_probe(&d), None, Duration::from_secs(40)).await?);
    let packs = Packs::from_tag(&pod.packs);
    let done_before = INSTALLED.contains(&step.as_str());
    // 裝過、而且這次要的包都裝了才跳過安裝（多勾了包就再跑一次 boot：已經下載的檔會跳過、ComfyUI 不重裝）
    let installed = done_before && packs.within(have);
    cloud.upload_text(&pod, "run.sh", &run_script_for(&d, pod.llm_port, pod.comfy_port, packs)).await?;
    if !installed {
        cloud.upload_text(&pod, "boot.sh", &boot_script_for(&d, packs)).await?;
        // 裝過的機器（舊版裝的沒有 .comfy_ok）：ComfyUI 是好的，補裝功能包時不要整個刪掉重灌
        let keep = if done_before { "touch .comfy_ok && " } else { "" };
        cloud
            .ssh(&pod, &format!("cd '{d}' && {keep}rm -f step && (setsid nohup bash '{d}/boot.sh' < /dev/null > boot.log 2>&1 &) && echo started"), None, Duration::from_secs(60))
            .await?;
    } else {
        // 裝過了：服務還活著就直接用，不然重新啟動
        cloud.open_tunnel(&pod)?;
        tokio::time::sleep(Duration::from_secs(3)).await;
        if cloud.healthy().await != (true, true) {
            cloud.set(app, "starting", "啟動腦袋和 ComfyUI…");
            cloud
                .ssh(&pod, &format!("cd '{d}' && (setsid nohup bash '{d}/run.sh' < /dev/null > run.log 2>&1 &) && echo started"), None, Duration::from_secs(60))
                .await?;
        }
    }
    let t1 = std::time::Instant::now();
    loop {
        if token.is_cancelled() {
            return Err("已取消".into());
        }
        if t1.elapsed() > START_LIMIT {
            return Err("安裝超過 50 分鐘還沒好".into());
        }
        let out = cloud
            .ssh(
                &pod,
                &format!("cat '{d}/step' 2>/dev/null; du -smL '{d}/models' '{d}/cm' '{d}/hf' 2>/dev/null | awk '{{s+=$1}} END {{print s+0}}'; tail -c 400 '{d}/boot.log' 2>/dev/null"),
                None,
                Duration::from_secs(40),
            )
            .await
            .unwrap_or_default();
        let mut lines = out.lines();
        let step = lines.next().unwrap_or("").trim().to_string();
        let mb: f64 = lines.next().and_then(|l| l.trim().parse().ok()).unwrap_or(0.0);
        if step == "error" {
            let tail: String = lines.collect::<Vec<_>>().join("\n");
            return Err(format!("雲端安裝失敗：{}", tail.chars().rev().take(300).collect::<String>().chars().rev().collect::<String>()));
        }
        if step == "ready" {
            break;
        }
        cloud.set(app, "starting", format!("{}…（模型已下載 {:.1} / 約 {:.0} GB）", step_zh(&step), mb / 1024.0, packs.download_gb()));
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
    // 通道＋等兩邊載入完成
    if cloud.tunnel_dead() {
        cloud.open_tunnel(&pod)?;
    }
    let t2 = std::time::Instant::now();
    loop {
        if token.is_cancelled() {
            return Err("已取消".into());
        }
        let (llm, comfy) = cloud.healthy().await;
        if llm && comfy {
            break;
        }
        if t2.elapsed() > Duration::from_secs(10 * 60) {
            return Err(format!("雲端的{}一直沒有回應", if llm { " ComfyUI" } else { "腦袋" }));
        }
        cloud.set(app, "starting", format!("載入模型中…（腦袋{}、ComfyUI{}）", if llm { "好了" } else { "載入中" }, if comfy { "好了" } else { "啟動中" }));
        // 通道掉了就重開
        if cloud.tunnel_dead() {
            cloud.open_tunnel(&pod)?;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    let idle = {
        let mut s = cloud.st();
        s.loras.clear();
        s.inputs.clear();
        s.idle_min
    };
    cloud.touch();
    let price = if pod.price > 0.0 { format!("每小時 {:.2} 美元；", pod.price) } else { String::new() };
    let tail = if cloud.idle_applies(Some(&pod)) {
        format!("閒置 {idle} 分鐘自動關機")
    } else {
        "主機的開關機和計費在雲端服務的網站".to_string()
    };
    let gpu = if pod.gpu.is_empty() { "雲端".to_string() } else { pod.gpu.clone() };
    cloud.set(app, "ready", format!("雲端好了（{gpu}，{price}{tail}）"));
    Ok(())
}

/// 關掉：RunPod 刪機（連硬碟一起，不再計費）；自己的主機停服務（可選送關機指令）；網址模式只是斷線
pub(super) async fn terminate(app: &Shared) -> Result<(), String> {
    let cloud = &app.agent.cloud;
    cloud.close_tunnel();
    let pod = cloud.st().pod.clone();
    let mut done = "已斷線".to_string();
    if let Some(p) = pod {
        if p.kind == "ssh" {
            cloud.set(app, "stopping", "停止雲端的腦袋和 ComfyUI…");
            done = "已停止雲端的腦袋和 ComfyUI 並斷線。主機本身還開著：要停止計費，請到雲端服務的網站關機".into();
            if p.dir.starts_with('/') {
                // [b]：pkill 比對的是整行指令，這樣才不會連這個 ssh 指令自己（字面上有 boot.sh）一起砍掉
                let stop = format!("A='{}'\n{STOP}\npkill -f \"$A/[b]oot.sh\" || true", p.dir);
                if let Err(e) = cloud.ssh(&p, &stop, None, Duration::from_secs(40)).await {
                    done = format!("已斷線，但停止雲端服務失敗（{e}）。主機本身還開著：要停止計費，請到雲端服務的網站關機");
                }
            }
            if truthy(cloud.cfg().get("ssh_shutdown")) {
                // 主機關機時連線會被切斷，回傳失敗是正常的
                let _ = cloud.ssh(&p, "sudo -n shutdown -h now 2>/dev/null || shutdown -h now", None, Duration::from_secs(20)).await;
                done = "已停止服務並送出關機指令。有些雲端關機後還會收硬碟費，請到網站確認".into();
            }
        } else {
            cloud.set(app, "stopping", "關機中…");
            match cloud.api(reqwest::Method::DELETE, &format!("/pods/{}", p.id), None).await {
                Ok(_) => {}
                Err(e) => {
                    cloud.set(app, "error", format!("關機失敗：{e}。請到 RunPod 網站確認機器 {} 已刪除", p.id));
                    return Err(e);
                }
            }
            let _ = std::fs::remove_file(cloud.dir.join(format!("known_hosts_{}", p.id)));
            done = "已關機刪除，不再計費".into();
        }
    }
    cloud.forget_pod();
    {
        let mut s = cloud.st();
        s.pod = None;
        s.loras.clear();
        s.inputs.clear();
    }
    cloud.set(app, "off", done);
    Ok(())
}

pub async fn status(State(app): State<Shared>) -> ApiResult {
    // RunPod 模式：顯卡目錄太舊就在背景重抓（價格、有沒有貨、新卡），這次先回手上的
    if app.agent.cloud.provider() == "runpod" {
        let a = app.clone();
        tokio::spawn(async move {
            let _ = a.agent.cloud.refresh_gpus(false).await;
        });
    }
    ok(app.agent.cloud.status())
}

/// 馬上重抓 RunPod 顯卡目錄（網頁的 ↻）：回 {ok, gpus_at}，清單照舊看 /api/agent/cloud
pub async fn gpus(State(app): State<Shared>) -> ApiResult {
    app.agent.cloud.refresh_gpus(true).await.map_err(bad)?;
    ok(json!({"ok": true, "gpus_at": app.agent.cloud.catalog().at, "count": app.agent.cloud.choices().len()}))
}

/// 存雲端設定：{provider, runpod_key?, ssh_host, ssh_port, ssh_user, ssh_dir, ssh_key, ssh_price, ssh_shutdown,
///              comfy_url, comfy_key?, llm_url, llm_key?, llm_model}。金鑰欄位沒帶＝不動，空字串＝清掉
pub async fn config(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let cloud = &app.agent.cloud;
    {
        let s = cloud.st();
        if s.pod.is_some() || matches!(s.phase, "starting" | "ready" | "stopping") {
            return Err(bad("雲端開著的時候不能改設定：先按「關機」或「停止／斷線」"));
        }
    }
    let mut m = cloud.cfg();
    let s = |k: &str| b.get(k).map(tx).unwrap_or_default().trim().to_string();
    if let Some(p) = b.get("provider").and_then(Value::as_str) {
        if !PROVIDERS.contains(&p) {
            return Err(bad("沒有這種連法"));
        }
        m.insert("provider".into(), json!(p));
    }
    if b.get("ssh_host").is_some() {
        let host = s("ssh_host");
        if !host.is_empty() && !safe_word(&host, ".-_:") {
            return Err(bad("主機位址只能有英數字、點、減號（例如 123.45.67.89 或 ssh.example.com；不要加 ssh 或帳號）"));
        }
        m.insert("ssh_host".into(), json!(host));
    }
    if b.get("ssh_user").is_some() {
        let user = s("ssh_user");
        if !user.is_empty() && !safe_word(&user, "._-") {
            return Err(bad("帳號只能有英數字、點、底線、減號"));
        }
        m.insert("ssh_user".into(), json!(user));
    }
    if let Some(v) = b.get("ssh_port") {
        let port = crate::py::int(v).filter(|p| (1..=65535).contains(p)).ok_or_else(|| bad("埠要是 1～65535"))?;
        m.insert("ssh_port".into(), json!(port));
    }
    if b.get("ssh_dir").is_some() {
        let dir = s("ssh_dir");
        if !dir.is_empty() && (!(dir.starts_with('/') || dir.starts_with("~/")) || !safe_word(&dir, "/._-~")) {
            return Err(bad("資料夾要寫完整路徑（/ 或 ~/ 開頭），只能有英數字、/、點、底線、減號；不填就自動決定"));
        }
        m.insert("ssh_dir".into(), json!(dir));
    }
    if b.get("ssh_key").is_some() {
        let key = s("ssh_key").trim_matches('"').to_string();
        if !key.is_empty() && !Path::new(&key).is_file() {
            return Err(bad(format!("找不到私鑰檔：{key}")));
        }
        m.insert("ssh_key".into(), json!(key));
    }
    if let Some(v) = b.get("ssh_price") {
        let p = crate::py::float(v).unwrap_or(0.0);
        if !(0.0..=100.0).contains(&p) {
            return Err(bad("每小時價格要在 0～100 美元之間（不知道就填 0）"));
        }
        m.insert("ssh_price".into(), json!(p));
    }
    if let Some(v) = b.get("ssh_shutdown") {
        m.insert("ssh_shutdown".into(), json!(truthy(Some(v))));
    }
    for k in ["comfy_url", "llm_url"] {
        if b.get(k).is_some() {
            let u = s(k).trim_end_matches('/').to_string();
            if !u.is_empty() && !(u.starts_with("http://") || u.starts_with("https://")) {
                return Err(bad("網址要用 http:// 或 https:// 開頭"));
            }
            m.insert(k.into(), json!(if k == "llm_url" { norm_url(&u) } else { u }));
        }
    }
    if let Some(v) = b.get("packs") {
        m.insert("packs".into(), Packs::from_value(Some(v)).to_value());
    }
    if b.get("llm_model").is_some() {
        m.insert("llm_model".into(), json!(s("llm_model").chars().take(200).collect::<String>()));
    }
    for k in SECRETS {
        if b.get(k).is_some() {
            let v = s(k);
            if v.chars().any(char::is_whitespace) {
                return Err(bad("金鑰裡不能有空白：重新複製一次"));
            }
            if v.is_empty() {
                m.remove(k);
            } else {
                m.insert(k.into(), json!(v));
            }
        }
    }
    let disk = sealed(&m).map_err(bad)?;
    std::fs::create_dir_all(&cloud.dir).map_err(|e| bad(format!("建立 {} 失敗：{e}", cloud.dir.display())))?;
    crate::director::write_atomic(&cloud.dir.join("cloud.json"), &Value::Object(disk)).map_err(|e| bad(format!("存雲端設定失敗：{e}")))?;
    *cloud.cfg.lock().unwrap_or_else(|e| e.into_inner()) = m;
    if cloud.provider() == "ssh" {
        // 公鑰要先有，網頁才能讓使用者複製去貼
        cloud.ensure_key().await.map_err(bad)?;
    }
    let st = cloud.status();
    app.hub.send(json!({"type": "agent_cloud", "status": st}));
    ok(st)
}

/// 測試目前的設定（不開機、不花錢）：RunPod 看金鑰能不能用；自己的主機連進去看顯卡和硬碟；網址模式看兩邊有沒有回應
pub async fn test(State(app): State<Shared>) -> ApiResult {
    let cloud = &app.agent.cloud;
    cloud.missing().map_err(bad)?;
    let msg = match cloud.provider() {
        "url" => cloud.check_url().await.map_err(bad)?,
        "ssh" => {
            cloud.ensure_key().await.map_err(bad)?;
            let mut pod = cloud.ssh_pod();
            cloud
                .ssh(&pod, "echo ok", None, Duration::from_secs(30))
                .await
                .map_err(|e| bad(format!("SSH 連不上：{e}。檢查主機位址、埠、帳號，以及生圖站的公鑰有沒有加進那台主機")))?;
            let (info, _) = cloud.ssh_probe(&mut pod).await.map_err(bad)?;
            format!("連上了：{info}")
        }
        _ => {
            cloud.api(reqwest::Method::GET, "/pods", None).await.map_err(bad)?;
            "RunPod 金鑰可以用".to_string()
        }
    };
    ok(json!({"ok": true, "msg": msg}))
}

/// 訓練台用，不管助手選哪種連法：產生（或讀出）生圖站的 SSH 公鑰；{connect: true} 再連進設定裡那台主機看顯卡和硬碟
pub async fn ssh_check(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let cloud = &app.agent.cloud;
    let pubkey = cloud.ensure_key().await.map_err(bad)?;
    if !truthy(b.get("connect")) {
        return ok(json!({"ok": true, "pubkey": pubkey}));
    }
    let mut pod = cloud.ssh_pod();
    if pod.ip.is_empty() {
        return Err(bad("還沒貼 SSH 登入指令"));
    }
    cloud
        .ssh(&pod, "echo ok", None, Duration::from_secs(30))
        .await
        .map_err(|e| {
            // Windows 的 ssh 在 LogLevel=ERROR 下連不上時常常什麼都不印
            let why = e.trim_start_matches("雲端指令失敗：").trim();
            let why = if why.is_empty() { "那台機器沒有回原因".to_string() } else { why.to_string() };
            bad(format!("SSH 連不上（{why}）。看一下：機器開機了嗎、登入指令有沒有貼對、第 2 步那行有沒有在那台機器上跑過"))
        })?;
    let (info, _) = cloud.ssh_probe(&mut pod).await.map_err(bad)?;
    ok(json!({"ok": true, "pubkey": pubkey, "msg": format!("連上了：{info}")}))
}

/// {confirm: true, gpu?: GpuChoice 的 key}：RunPod 要網頁已經讓使用者看過那張卡的每小時價格並按了確認
pub async fn start(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let cloud = &app.agent.cloud;
    let is_runpod=cloud.provider()=="runpod";
    let renting = cloud.st().pod.is_none() && is_runpod;
    // 網頁選單選不到東西時會送空字串：當成沒送，用上次選的
    let key = match b.get("gpu").and_then(Value::as_str).filter(|k| !k.is_empty()) {
        Some(k) => k.to_string(),
        None => cloud.st().gpu.clone(),
    };
    let opt = cloud.choice(&key).ok_or_else(|| bad("沒有這張卡的選項：按顯卡清單旁的 ↻ 再選一次"))?;
    let packs = cloud.packs();
    if renting && packs.agent && packs.h3 && opt.vram < 80 {
        return Err(bad(format!("{} 放不下助手＋H3：同時要用請選 RTX PRO 6000 96GB，或在雲端設定只勾一個", opt.name)));
    }
    if renting && !truthy(b.get("confirm")) {
        return Err(bad(format!("開機會開始計費（{} 每小時約 {:.2} 美元），請在畫面上確認", opt.name, opt.price_hi)));
    }
    // 接回上次的機器：RunPod 的要金鑰，自己的主機不用看設定
    let kind = cloud.st().pod.as_ref().map(|p| p.kind.clone());
    match kind.as_deref() {
        Some("ssh") => {}
        Some(_) if cloud.api_key().is_none() => return Err(bad("找不到 RunPod 金鑰：按「雲端設定」貼上")),
        Some(_) => {}
        None => cloud.missing().map_err(bad)?,
    }
    let token = {
        {
            let mut s = cloud.st();
            if matches!(s.phase, "starting" | "ready" | "stopping") {
                return Err(bad("雲端已經在開或開好了"));
            }
            if s.pod.is_none() && !renting && is_runpod {
                return Err(bad("連線紀錄剛變更。沒有另外租機，請重新確認。"));
            }
            // 上次留下的機器（接回來）就用它原本那張卡
            if s.pod.is_none() {
                s.gpu = opt.key.clone();
            }
        }
        cloud.save_prefs();
        let mut j = cloud.job.lock().unwrap_or_else(|e| e.into_inner());
        let t = CancellationToken::new();
        *j = Some(t.clone());
        t
    };
    let a = app.clone();
    tokio::spawn(async move {
        let r = start_run(&a, &token).await;
        *a.agent.cloud.job.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Err(e) = r {
            let kind = a.agent.cloud.st().pod.as_ref().map(|p| p.kind.clone());
            // RunPod 開不起來（或開到一半按了關機）就刪機，免得一直計費。v2 的 404 也可能是無權查閱，不再當作已刪除
            // 自己的主機：只斷線（裝到一半的檔案留著，下次接著裝）
            let tail = match kind.as_deref() {
                Some("runpod") => {
                    if terminate(&a).await.is_ok() {
                        "（機器已刪除，不會再計費）"
                    } else {
                        "（刪機也失敗了：請到 RunPod 網站確認）"
                    }
                }
                Some(_) => {
                    let c = &a.agent.cloud;
                    c.close_tunnel();
                    c.forget_pod();
                    c.st().pod = None;
                    "（主機還開著，計費照那家雲端的規定）"
                }
                None => "",
            };
            if !token.is_cancelled() {
                eprintln!("雲端開機失敗：{e}");
                let what = if kind.is_some() || a.agent.cloud.provider() == "runpod" { "開機失敗" } else { "連線失敗" };
                a.agent.cloud.set(&a, "error", format!("{what}：{e}{tail}"));
            }
        }
    });
    ok(json!({"ok": true}))
}

/// 關機：中止開機中的工作、關通道、刪機（自己的主機是停服務，網址模式是斷線）
pub async fn stop(State(app): State<Shared>) -> ApiResult {
    if let Some(t) = app.agent.cloud.job.lock().unwrap_or_else(|e| e.into_inner()).take() {
        t.cancel();
    }
    terminate(&app).await.map_err(bad)?;
    ok(app.agent.cloud.status())
}

pub async fn ack_removed(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let cloud = &app.agent.cloud;
    let saved = || {
        let s = cloud.st();
        s.pod
            .as_ref()
            .filter(|p| p.kind == "runpod" && s.phase == "error")
            .map(|p| p.id.clone())
    };
    let id = saved().ok_or_else(|| bad("沒有要核對的 RunPod 關機失敗紀錄。"))?;
    cloud.confirm_absent(&id, &b).await.map_err(bad)?;
    {
        let mut s = cloud.st();
        if s.phase != "error" || !s.pod.as_ref().is_some_and(|p| p.kind == "runpod" && p.id == id) {
            return Err(bad("機器狀態已改變，未解除紀錄。"));
        }
        match std::fs::remove_file(cloud.dir.join("pod.json")) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(bad(format!("無法解除本機紀錄：{e}"))),
        }
        s.pod = None;
        s.loras.clear();
        s.inputs.clear();
        s.phase = "off";
        s.msg = "已依確認解除本機紀錄。雲端計費狀態以 RunPod 控制台為準。".into();
    }
    app.hub.send(json!({"type":"agent_cloud","status":cloud.status()}));
    ok(cloud.status())
}

/// {minutes}：閒置幾分鐘自動關機（5～240）
pub async fn idle(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let m = b.get("minutes").and_then(crate::py::int).ok_or_else(|| bad("minutes 要是整數"))?.clamp(5, 240);
    app.agent.cloud.st().idle_min = m;
    app.agent.cloud.save_prefs();
    app.agent.cloud.touch();
    ok(app.agent.cloud.status())
}

/// 背景：閒置太久自動關（助手、H3 影片台都沒在跑、超過設定的分鐘數；只有 RunPod 和勾了「順便關主機」的自己主機）
pub fn spawn_idle_watch(app: &Shared) {
    let a = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let (ready, last, idle, pod) = {
                let s = a.agent.cloud.st();
                (s.phase == "ready", s.last_used, s.idle_min, s.pod.clone())
            };
            if a.agent.any_running() || a.h3.any_running() {
                a.agent.cloud.touch();
                continue;
            }
            if ready && a.agent.cloud.idle_applies(pod.as_ref()) && now() - last > idle as f64 * 60.0 {
                eprintln!("雲端閒置 {idle} 分鐘，自動關機");
                if terminate(&a).await.is_ok() {
                    let what = if pod.is_some_and(|p| p.kind == "ssh") { "已停止服務並送出關機指令" } else { "已自動關機刪除" };
                    a.agent.cloud.set(&a, "off", format!("閒置 {idle} 分鐘，{what}"));
                }
            }
        }
    });
}
