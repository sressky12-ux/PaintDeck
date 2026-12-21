//! 訓練台小幫手對話、看圖與參數建議。

use super::*;
use super::backends::SSH_REMINDER;

// ================================================================ 跟小幫手講話

pub(super) struct Conn {
    pub(super) base: String,
    pub(super) token: String,
    pub(super) http: reqwest::Client,
}

impl Conn {
    pub(super) fn new(base: &str, token: &str, local: bool) -> Result<Conn, String> {
        let b = reqwest::Client::builder().connect_timeout(Duration::from_secs(15));
        let b = if local { b.no_proxy() } else { b.proxy(crate::net::proxy()) };
        Ok(Conn { base: base.trim_end_matches('/').to_string(), token: token.to_string(), http: b.build().map_err(|e| e.to_string())? })
    }

    pub(super) async fn send(&self, rb: reqwest::RequestBuilder, secs: u64) -> Result<reqwest::Response, String> {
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

    pub(super) async fn status(&self) -> Result<Value, String> {
        self.send(self.http.get(format!("{}/status", self.base)), 30).await?.json().await.map_err(|e| e.without_url().to_string())
    }

    pub(super) async fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.send(self.http.post(format!("{}{path}", self.base)).json(body), 60).await?.json().await.map_err(|e| e.without_url().to_string())
    }

    pub(super) async fn download(&self, name: &str, dest: &Path) -> Result<(), String> {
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
pub(super) fn pack_dataset(dir: &Path, p: &Value, dest: &Path) -> Result<usize, String> {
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
pub(super) async fn set_run(app: &Shared, id: &str, f: impl FnOnce(&mut Map<String, Value>)) -> Result<(), String> {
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
pub(super) fn sample_base(src: &str) -> Option<&str> {
    let base = src.rsplit(['/', '\\']).next()?;
    crate::h3_takes::safe_file(base).then_some(base)
}

/// 把新抓到的版本／樣張併進舊清單，已經有的不重複（接回去時會再看到同一批檔）
pub(super) fn merge_unique(all: &mut Vec<Value>, new: Vec<Value>, key: &str) {
    for v in new {
        if !all.iter().any(|o| o[key] == v[key]) {
            all.push(v);
        }
    }
}

pub(super) fn lora_rel(fam: &Fam, name: &str, n: u32) -> String {
    let file = format!("{name}_e{n}.safetensors");
    if fam.lora_sub.is_empty() {
        format!("{name}\\{file}")
    } else {
        format!("{}\\{name}\\{file}", fam.lora_sub)
    }
}

/// 收回來的版本直接登記進 LoRA 庫（標題＝專案名＋第幾輪第幾版、觸發詞、底模、來自哪個訓練專案），不用等對照表或採用。
/// 已經有備註的（使用者自己改過）不動
pub(super) fn register_epoch(app: &Shared, id: &str, p: &Value, fam: &Fam, file: &str, n: u64) {
    if app.db.lora_meta().is_ok_and(|m| m.contains_key(file)) {
        return;
    }
    let data = json!({"title": train::epoch_title(p, n), "triggers": [p["trigger"]], "base_model": crate::modelhub::meta_base(Some(fam.id)), "source": "train", "train_project": id});
    if let Err(e) = app.db.set_lora_meta(file, &data) {
        eprintln!("訓練成品登記不進 LoRA 庫：{file}：{e:?}");
    }
}

pub(super) fn protect_adopted(app: &Shared, id: &str, p: &Value, rel: String) -> String {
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
pub(super) fn resolve_pretrained_lora(app: &Shared, raw: &str) -> Result<String, String> {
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
pub(super) fn same_run(p: &Value, target: &str) -> bool {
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

pub(super) fn plan_fresh_run(p: &Value) -> (u32, Value) {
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

pub(super) fn find_resume(dir: &Path) -> Option<PathBuf> {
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

pub(super) fn classify_error(msg: &str) -> &'static str {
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

pub(super) fn kohaku_versions(files: &[String], run: &str) -> Vec<(u32, u64, String)> {
    let prefix = format!("{run}/");
    train::kohaku_epoch_names(&files.iter().filter(|f| f.starts_with(&prefix)).cloned().collect::<Vec<_>>())
}

pub(super) fn kohaku_cache(dir: &Path, number: u32, resume: bool) -> Result<PathBuf, String> {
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
pub(super) fn remote_kohaku(st: &Value) -> Option<(String, String, String)> {
    let get = |key: &str| st["kohaku"][key].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    Some((get("repo")?, get("kogine")?, get("weights")?))
}

pub(super) const NO_REMOTE_KOHAKU: &str = "這台 Colab 沒裝 KohakuMoss：筆記本勾 KOHAKUMOSS 重跑（若已勾，可能是小幫手版本太舊）";

/// 遠端 kohaku 的路徑：引擎、權重用小幫手回報的；快取放 data_dir 同層的 kohaku_cache/<run_name>（每輪新資料夾）。
/// 回路徑和 kogine。遠端不支援續訓，resume 一律空
pub(super) fn remote_kohaku_paths(st: &Value, data_dir: &str, out_dir: &str, run_name: &str, vram_gb: f64) -> Result<(train::KohakuPaths, String), String> {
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
pub(super) async fn collect(app: &Shared, id: &str, conn: &Conn, st: &Value, fam: &Fam, p: &Value, seen: &mut HashMap<String, u64>, got: &mut HashSet<String>, finished: bool) -> Result<bool, String> {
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
pub(super) struct Pending(pub(super) std::sync::atomic::AtomicBool);

impl Pending {
    pub(super) fn set(&self, v: bool) {
        self.0.store(v, std::sync::atomic::Ordering::SeqCst);
    }
    pub(super) fn get(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// RunPod 收尾要不要保留機器：出錯而且機器上還有開跑後沒收齊的成品才留（下載中斷、本機寫不了檔、連不上…都一樣），
/// 其他情況關機停止計費
pub(super) fn keep_pod(r: &Result<&'static str, String>, pending: bool) -> bool {
    r.is_err() && pending
}

/// drive 一開始決定要不要接回原本的訓練（不重傳、不重開、不清已抓的版本）。
/// sent＝上一次開跑後成品還沒收齊（專案檔裡的 run.sent）；own＝小幫手上有這個專案名稱的檔
pub(super) fn should_reattach(target: Option<&str>, state: &str, sent: bool, own: bool) -> bool {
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
pub(super) async fn drive(app: &Shared, id: &str, conn: &Conn, cancel: &CancellationToken, model: &str, vram: f64, pending: &Pending) -> Result<&'static str, String> {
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
                    weights_root: crate::server::api_models::models_root(app).to_string_lossy().into_owned(),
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
pub(super) async fn finish(app: &Shared, id: &str, target: &str, r: Result<&'static str, String>) {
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
