//! 雲端畫圖、等待 ComfyUI 完成與 H3 影片雲端拍攝。

use super::*;

// ================================================================ 雲端畫圖
/// LoRA 傳到雲端（第一次用才傳），回傳雲端的檔名（攤平、只留安全字元）
pub(super) async fn ensure_lora(app: &Shared, pod: &Pod, name: &str) -> Result<String, String> {
    if let Some(r) = app.agent.cloud.st().loras.get(name).cloned() {
        return Ok(r);
    }
    let local = families::resolve(&app.paths.lora_roots(), name).ok_or_else(|| format!("找不到 LoRA 檔 {name}"))?;
    let remote: String = name
        .replace(['\\', '/'], "__")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect();
    // 傳完把原本的狀態文字（「已開機幾分鐘、約多少錢」那句）放回去：2026-11-10 以前傳過一次 LoRA 就永遠變成「雲端好了」
    let before = app.agent.cloud.st().msg.clone();
    app.agent.cloud.set(app, "ready", format!("上傳 LoRA {}…", crate::server::basename(name)));
    let d = format!("{}/ComfyUI/models/loras", pod.dir);
    let sent = app
        .agent
        .cloud
        .ssh(pod, &format!("cat > '{d}/{remote}.part' && mv '{d}/{remote}.part' '{d}/{remote}'"), Some(&local), Duration::from_secs(30 * 60))
        .await;
    app.agent.cloud.set(app, "ready", if before.is_empty() { "雲端好了".to_string() } else { before });
    sent?;
    app.agent.cloud.st().loras.insert(name.to_string(), remote.clone());
    Ok(remote)
}

/// 「用 RefMod 鎖臉」：角色的 RefMod 檔傳到雲端 models/refmods/<名字>.safetensors。
/// 每次都傳（一個一兩 MB），角色重做過也不會用到舊檔；網址模式沒辦法傳
pub async fn upload_refmods(app: &Shared, mods: &[(String, PathBuf)], on_status: &(dyn Fn(String) + Send + Sync)) -> Result<(), String> {
    if mods.is_empty() {
        return Ok(());
    }
    if remote_options(app, "MiniMaxH3RefModApply", "curve_direction").await.is_empty() {
        return Err("雲端沒有 RefMod 節點（開機時沒裝起來）：雲端關機再開一次，或把拍攝單的「用 RefMod 鎖臉」取消勾選".into());
    }
    let pod = app.agent.cloud.st().pod.clone().ok_or("網址模式的雲端不能上傳 RefMod：把拍攝單的「用 RefMod 鎖臉」取消勾選")?;
    for (name, local) in mods {
        if !crate::refmod::valid_name(name) {
            return Err(format!("RefMod 名字不對：{name}"));
        }
        let (sub, file) = name.rsplit_once('/').unwrap_or(("", name.as_str()));
        let d = format!("{}/ComfyUI/models/refmods/{sub}", pod.dir);
        on_status(format!("上傳 RefMod {file}…"));
        app.agent
            .cloud
            .ssh(&pod, &format!("mkdir -p '{d}' && cat > '{d}/{file}.part' && mv '{d}/{file}.part' '{d}/{file}.safetensors'"), Some(local), Duration::from_secs(10 * 60))
            .await?;
    }
    Ok(())
}

/// 雲端 ComfyUI 某個節點欄位的選項（例如 UNETLoader 的 unet_name）。雲端沒開、讀不到就是空清單
pub async fn remote_options(app: &Shared, node: &str, field: &str) -> Vec<String> {
    let cloud = &app.agent.cloud;
    let Some(ep) = cloud.endpoints() else {
        return vec![];
    };
    let r = cloud
        .req(reqwest::Method::GET, format!("{}/object_info/{node}", ep.comfy), ep.comfy_key.as_deref())
        .timeout(Duration::from_secs(20))
        .send()
        .await;
    let v: Value = match r {
        Ok(r) => r.json().await.unwrap_or(Value::Null),
        Err(_) => Value::Null,
    };
    combo(&v, node, field)
}

/// 雲端 ComfyUI 有沒有這個節點（INT 欄位的節點沒有選項清單，不能用 remote_options 判斷）
pub async fn remote_has_node(app: &Shared, node: &str) -> bool {
    let cloud = &app.agent.cloud;
    let Some(ep) = cloud.endpoints() else {
        return false;
    };
    let r = cloud
        .req(reqwest::Method::GET, format!("{}/object_info/{node}", ep.comfy), ep.comfy_key.as_deref())
        .timeout(Duration::from_secs(20))
        .send()
        .await;
    match r {
        Ok(r) => r.json::<Value>().await.is_ok_and(|v| v.get(node).is_some()),
        Err(_) => false,
    }
}

/// 網址模式：LoRA 沒辦法上傳，要遠端已經有（照原名、斜線方向、只看檔名依序找）
pub(super) async fn remote_lora(app: &Shared, ep: &Endpoints, name: &str) -> Result<String, String> {
    if let Some(r) = app.agent.cloud.st().loras.get(name).cloned() {
        return Ok(r);
    }
    let v: Value = app
        .agent
        .cloud
        .req(reqwest::Method::GET, format!("{}/object_info/LoraLoaderModelOnly", ep.comfy), ep.comfy_key.as_deref())
        .send()
        .await
        .map_err(|e| format!("讀遠端 LoRA 清單失敗：{e}"))?
        .json()
        .await
        .unwrap_or(Value::Null);
    let list = combo(&v, "LoraLoaderModelOnly", "lora_name");
    let base = crate::server::basename(name);
    let found = [name.to_string(), name.replace('\\', "/")]
        .into_iter()
        .find(|c| list.contains(c))
        .or_else(|| list.iter().find(|x| crate::server::basename(x) == base).cloned())
        .ok_or_else(|| format!("遠端 ComfyUI 沒有 LoRA {base}：網址模式不能自動上傳，請把它放進遠端的 models\\loras"))?;
    app.agent.cloud.st().loras.insert(name.to_string(), found.clone());
    Ok(found)
}

/// 雲端生圖：模型換成雲端有的 MOSS-Image、LoRA 先上傳；圖下載回 output\AnimaWeb\cloud\ 並登記進圖庫（job＝cloud-<編號>）
pub async fn render(app: &Shared, mut q: Map<String, Value>, count: i64, token: &CancellationToken) -> Result<(Vec<i64>, Vec<String>), String> {
    let ep = app.agent.cloud.endpoints().ok_or("雲端斷線了：到「雲端」那裡看狀態")?;
    let pod = app.agent.cloud.st().pod.clone();
    if families::family_of(&app.paths.unet_roots(), &tx(&q["model"])) != families::MOSS {
        return Err("雲端目前只裝 MOSS-Image：生成頁請換成 MOSS 模型再按「用生成頁目前的設定」".into());
    }
    q.insert("model".into(), json!(CLOUD_UNET));
    q.insert("turbo_lora".into(), json!(false));
    q.insert("family".into(), json!(families::MOSS));
    q.insert("cloud".into(), json!(true));
    let mut map: HashMap<String, String> = HashMap::new();
    for l in q.get("loras").and_then(Value::as_array).cloned().unwrap_or_default() {
        let n = tx(&l["name"]);
        if !n.is_empty() && !map.contains_key(&n) {
            let r = match &pod {
                Some(p) => ensure_lora(app, p, &n).await?,
                None => remote_lora(app, &ep, &n).await?,
            };
            map.insert(n.clone(), r);
        }
    }
    let ck = ep.comfy_key.as_deref();
    let cloud = &app.agent.cloud;
    let p = Value::Object(q);
    let mut jobs = vec![];
    let mut errors = vec![];
    for i in 0..count {
        let (pp, input) = (p.clone(), app.paths.input.clone());
        let (mut nodes, mut info) = blocking(move || graphs::build(&pp, &input, i)).await.map_err(|e| e.0)?;
        for n in nodes.values_mut() {
            if n["class_type"] == "LoraLoaderModelOnly" {
                if let Some(r) = map.get(&tx(&n["inputs"]["lora_name"])) {
                    n["inputs"]["lora_name"] = json!(r);
                }
            }
        }
        info["idea"] = p.get("idea").cloned().unwrap_or(json!(""));
        let mut params = p.clone();
        params["seed"] = info["seed"].clone();
        params["prompt_resolved"] = info["prompt"].clone();
        crate::diagnostics::remember_secret(&app.diagnostics,ck);
        crate::diagnostics::snapshot("cloud_workflow_api", &Value::Object(nodes.clone()));
        crate::diagnostics::snapshot("cloud_generation_parameters", &params);
        let r = cloud
            .req(reqwest::Method::POST, format!("{}/prompt", ep.comfy), ck)
            .json(&json!({"prompt": Value::Object(nodes), "client_id": "anima-agent"}))
            .send()
            .await
            .map_err(|e| format!("送不到雲端 ComfyUI：{e}"))?;
        let v: Value = r.json().await.unwrap_or(Value::Null);
        crate::diagnostics::event("cloud_prompt_response",v.clone());
        let pid = tx(&v["prompt_id"]);
        if pid.is_empty() {
            errors.push(format!("雲端 ComfyUI 不收：{}", v.to_string().chars().take(300).collect::<String>()));
            continue;
        }
        if let Some(run)=crate::diagnostics::current() {run.store.link_job(&run.id,&format!("cloud-{pid}"));}
        jobs.push((pid, params, info));
    }
    let mut ids = vec![];
    // 停止時連同這一輪還在排隊的一起刪（同一台可能還有 H3 的工作：不清整個佇列）
    let pids: Vec<String> = jobs.iter().map(|j| j.0.clone()).collect();
    // 連續幾張等不到（不是使用者按停止）：2026-11-10 以前第一張等不到就整輪丟掉，已經畫好進圖庫的也不回報、後面的沒人收
    let mut wait_fails = 0;
    for (k, (pid, params, info)) in jobs.into_iter().enumerate() {
        let result = wait_done(cloud, &ep, &pid, &pids[k + 1..], token, &|_| {}).await;
        if let Err(e)=&result {crate::diagnostics::failure(e);}
        let entry = match result {
            Ok(e) => e,
            // 按了停止：wait_done 已經把後面排隊的刪掉，照舊整輪收工
            Err(e) if token.is_cancelled() => return Err(e),
            Err(e) => {
                errors.push(e);
                wait_fails += 1;
                // 連兩張都等不到多半是整台掛了：不要每張再等 90 秒
                if wait_fails >= 2 {
                    break;
                }
                continue;
            }
        };
        wait_fails = 0;
        app.diagnostics.job_event(&format!("cloud-{pid}"),"history_snapshot",&entry);
        app.diagnostics.job_event(&format!("cloud-{pid}"),if entry["status"]["status_str"]=="success" {"execution_success"} else {"execution_error"},&entry["status"]);
        if entry["status"]["status_str"] != "success" {
            errors.push(format!("雲端生圖失敗：{}", entry["status"]["messages"].to_string().chars().rev().take(300).collect::<String>().chars().rev().collect::<String>()));
            continue;
        }
        let job = format!("cloud-{pid}");
        app.db.add_job(&job, &params, &info).map_err(|e| e.to_string())?;
        // 雲端那台實際畫了多久（history 的 execution_start → execution_success，毫秒）：記成開始時間，圖庫才算得出花費時間
        let stamp = |kind: &str| {
            entry["status"]["messages"].as_array().into_iter().flatten()
                .find(|m| m[0] == kind).and_then(|m| m[1]["timestamp"].as_f64())
        };
        if let (Some(a), Some(b)) = (stamp("execution_start"), stamp("execution_success")) {
            let _ = app.db.run("UPDATE jobs SET started=? WHERE id=?", rusqlite::params![now() - (b - a).max(0.0) / 1000.0, job]);
        }
        for out in entry["outputs"].as_object().into_iter().flat_map(|o| o.values()) {
            for im in out["images"].as_array().into_iter().flatten() {
                if im["type"] != "output" {
                    continue;
                }
                let bytes = cloud
                    .req(reqwest::Method::GET, format!("{}/view", ep.comfy), ck)
                    .query(&[("filename", tx(&im["filename"])), ("subfolder", tx(&im["subfolder"])), ("type", "output".to_string())])
                    .send()
                    .await
                    .map_err(|e| format!("下載雲端的圖失敗：{e}"))?
                    .bytes()
                    .await
                    .map_err(|e| format!("下載雲端的圖失敗：{e}"))?;
                let sub = "AnimaWeb/cloud";
                let dir = app.paths.output.join("AnimaWeb").join("cloud");
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
                let base = crate::server::basename(&tx(&im["filename"]));
                let mut fname = format!("{stamp}_{base}");
                let mut k = 1;
                while dir.join(&fname).exists() {
                    fname = format!("{stamp}_{k}_{base}");
                    k += 1;
                }
                std::fs::write(dir.join(&fname), &bytes).map_err(|e| format!("存圖失敗：{e}"))?;
                let iid = app.db.add_image(&fname, sub, "output", &info, &params, Some(&job)).map_err(|e| e.to_string())?;
                let image = app.db.image(iid).ok().flatten().map(|r| {
                    let mut rows = [r];
                    let _ = app.db.add_gen_seconds(&mut rows);
                    let [r] = rows;
                    Value::Object(r)
                }).unwrap_or(Value::Null);
                app.hub.send(json!({"type": "image", "job": job, "image": image}));
                ids.push(iid);
            }
        }
        let _ = app.db.set_job(&job, "done", None);
    }
    Ok((ids, errors))
}

// ================================================================ 等雲端 ComfyUI 跑完（助手的 render、H3 的 run_graph 共用）
/// 連續讀不到幾次就放棄（每 2 秒一次＝90 秒）
pub(super) const MAX_POLL_FAILS: u32 = 45;
/// 一個工作最多等多久（秒）：H3 高畫質 15 秒在 A6000 上也遠低於這個
pub(super) const MAX_WAIT_SECS: u64 = 90 * 60;

/// 要不要放棄等待：一直讀不到、工作不見了、或做太久。放棄＝回錯誤，機器才會照閒置時間自動關（一直等＝一直計費）
pub(super) fn wait_verdict(fails: u32, lost: bool, elapsed_secs: u64) -> Option<&'static str> {
    if lost {
        Some("雲端 ComfyUI 找不到這個工作了（可能當掉重開）：重新送一次")
    } else if fails >= MAX_POLL_FAILS {
        Some("雲端 ComfyUI 一直沒有回應（可能當掉了）：到「雲端」那裡看狀態，必要時關機再開")
    } else if elapsed_secs > MAX_WAIT_SECS {
        Some("雲端做太久了（超過 90 分鐘）：已經停掉這個工作，到「雲端」那裡看狀態")
    } else {
        None
    }
}

/// /queue 的回應裡有沒有這個工作（跑著或排隊中）
pub(super) fn in_queue(q: &Value, pid: &str) -> bool {
    ["queue_running", "queue_pending"].iter().any(|k| q[*k].as_array().into_iter().flatten().any(|it| it[1] == pid))
}

/// 讀雲端 ComfyUI 的 JSON；連不上、不是 JSON 都算讀不到
pub(super) async fn get_json(cloud: &Cloud, ep: &Endpoints, path: &str) -> Option<Value> {
    let r = cloud.req(reqwest::Method::GET, format!("{}{path}", ep.comfy), ep.comfy_key.as_deref()).timeout(Duration::from_secs(30)).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.json().await.ok()
}

/// 等 pid 跑完，回傳 history 那一筆。
/// 停止：刪掉 also（同一輪還在排隊的）並只中斷 pid：同一台可能還有助手或 H3 的別的工作，不能整台中斷、清佇列。
/// 只有讀得到 ComfyUI 才算「在用」（touch）；一直讀不到、工作不見了、或做太久就放棄
pub(super) async fn wait_done(cloud: &Cloud, ep: &Endpoints, pid: &str, also: &[String], token: &CancellationToken, on_tick: &(dyn Fn(u64) + Send + Sync)) -> Result<Value, String> {
    let ck = ep.comfy_key.as_deref();
    let interrupt = || cloud.req(reqwest::Method::POST, format!("{}/interrupt", ep.comfy), ck).json(&json!({"prompt_id": pid})).send();
    let t0 = std::time::Instant::now();
    let (mut fails, mut polls) = (0u32, 0u64);
    loop {
        if token.is_cancelled() {
            let del: Vec<&str> = std::iter::once(pid).chain(also.iter().map(String::as_str)).collect();
            let _ = cloud.req(reqwest::Method::POST, format!("{}/queue", ep.comfy), ck).json(&json!({"delete": del})).send().await;
            let _ = interrupt().await;
            return Err("已停止".into());
        }
        let mut lost = false;
        match get_json(cloud, ep, &format!("/history/{pid}")).await {
            Some(h) => {
                fails = 0;
                if h[pid]["status"]["completed"].is_boolean() {
                    cloud.touch();
                    return Ok(h[pid].clone());
                }
                cloud.touch();
                polls += 1;
                // 每 30 秒確認一次工作還在：ComfyUI 重開過的話 history 永遠不會有它
                if polls % 15 == 0 {
                    if let Some(q) = get_json(cloud, ep, "/queue").await {
                        if !in_queue(&q, pid) {
                            // 可能剛好跑完：再看一次 history
                            if let Some(h) = get_json(cloud, ep, &format!("/history/{pid}")).await {
                                if h[pid]["status"]["completed"].is_boolean() {
                                    return Ok(h[pid].clone());
                                }
                            }
                            lost = true;
                        }
                    }
                }
            }
            None => fails += 1,
        }
        if cloud.endpoints().is_none() {
            return Err("雲端斷線了（機器被關掉或通道斷了）：到「雲端」那裡看狀態".into());
        }
        if let Some(e) = wait_verdict(fails, lost, t0.elapsed().as_secs()) {
            let _ = interrupt().await;
            return Err(e.into());
        }
        on_tick(t0.elapsed().as_secs());
        tokio::time::sleep(Duration::from_millis(2000)).await;
    }
}

// ================================================================ H3 影片：素材上傳、送節點圖、收成品
/// 本機的檔用 ComfyUI 的 /upload/image 傳上雲端（fields＝表單的其他欄位：type、subfolder、overwrite）；回傳 ComfyUI 的回應
pub(super) async fn upload_form(app: &Shared, local: &Path, name: &str, fields: &[(&str, &str)]) -> Result<Value, String> {
    let cloud = &app.agent.cloud;
    let ep = cloud.endpoints().ok_or("雲端斷線了：到「雲端」那裡看狀態")?;
    let bytes = tokio::fs::read(local).await.map_err(|e| format!("讀 {name} 失敗：{e}"))?;
    let boundary = format!("----animaH3{:016x}", now().to_bits());
    let mut body: Vec<u8> = vec![];
    for (k, v) in fields {
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    }
    body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    body.extend(&bytes);
    body.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
    let r = cloud
        .req(reqwest::Method::POST, format!("{}/upload/image", ep.comfy), ep.comfy_key.as_deref())
        .header("Content-Type", format!("multipart/form-data; boundary={boundary}"))
        .body(body)
        .timeout(Duration::from_secs(900))
        .send()
        .await
        .map_err(|e| format!("{name} 傳不上雲端：{e}"))?;
    if !r.status().is_success() {
        return Err(format!("{name} 傳不上雲端：HTTP {}", r.status()));
    }
    cloud.touch();
    Ok(r.json().await.unwrap_or(Value::Null))
}

/// 本機 input 裡的素材（圖、影片、聲音）傳到雲端 ComfyUI 的 input，同一個檔名。這台已經傳過的就跳過
pub async fn upload_input(app: &Shared, local: &Path) -> Result<String, String> {
    let cloud = &app.agent.cloud;
    let name = local.file_name().and_then(|n| n.to_str()).filter(|n| safe_word(n, "._-")).ok_or("素材檔名只能有英數字、點、底線、減號")?.to_string();
    if cloud.st().inputs.contains(&name) {
        return Ok(name);
    }
    let v = upload_form(app, local, &name, &[("overwrite", "true"), ("type", "input")]).await.map_err(|e| format!("素材{e}"))?;
    let got = tx(&v["name"]);
    if !got.is_empty() && got != name {
        return Err(format!("雲端把素材 {name} 改名成 {got} 了"));
    }
    cloud.st().inputs.insert(name.clone());
    Ok(name)
}

/// 雲端 output 裡的這個檔，這台機器這次開機有沒有（自己生的或傳上去的，記在 inputs，key＝output:<子資料夾>/<檔名>）
pub fn has_output(app: &Shared, subfolder: &str, name: &str) -> bool {
    app.agent.cloud.st().inputs.contains(&format!("output:{subfolder}/{name}"))
}

pub fn invalidate_output(app: &Shared, subfolder: &str, name: &str) {
    app.agent.cloud.st().inputs.remove(&format!("output:{subfolder}/{name}"));
}

pub fn mark_output(app: &Shared, subfolder: &str, name: &str) {
    app.agent.cloud.st().inputs.insert(format!("output:{subfolder}/{name}"));
}

/// 本機的檔傳到雲端 ComfyUI 的 output/<subfolder>/（長片：上一段的 latent，雲端重開過就沒了）
pub async fn upload_output(app: &Shared, local: &Path, subfolder: &str) -> Result<(), String> {
    let name = local.file_name().and_then(|n| n.to_str()).filter(|n| safe_word(n, "._-")).ok_or("檔名只能有英數字、點、底線、減號")?.to_string();
    let v = upload_form(app, local, &name, &[("overwrite", "true"), ("type", "output"), ("subfolder", subfolder)]).await?;
    let got = tx(&v["name"]);
    if !got.is_empty() && got != name {
        return Err(format!("雲端把 {name} 改名成 {got} 了"));
    }
    mark_output(app, subfolder, &name);
    Ok(())
}

/// 雲端 ComfyUI output 裡的一個檔下載到 dest（先寫 .part 再改名，下載到一半斷掉不會留下壞檔）
pub async fn fetch_output(app: &Shared, subfolder: &str, filename: &str, dest: &Path) -> Result<(), String> {
    let cloud = &app.agent.cloud;
    let ep = cloud.endpoints().ok_or("雲端斷線了：到「雲端」那裡看狀態")?;
    let bytes = cloud
        .req(reqwest::Method::GET, format!("{}/view", ep.comfy), ep.comfy_key.as_deref())
        .query(&[("filename", filename), ("subfolder", subfolder), ("type", "output")])
        .timeout(Duration::from_secs(900))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("下載雲端的 {filename} 失敗：{e}"))?
        .bytes()
        .await
        .map_err(|e| format!("下載雲端的 {filename} 失敗：{e}"))?;
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("建立 {} 失敗：{e}", d.display()))?;
    }
    let part = dest.with_extension("part");
    std::fs::write(&part, &bytes).map_err(|e| format!("存 {filename} 失敗：{e}"))?;
    std::fs::rename(&part, dest).map_err(|e| format!("存 {filename} 失敗：{e}"))?;
    cloud.touch();
    Ok(())
}

/// 長片（H3 接續）用的社群節點解開到雲端 ComfyUI 的 custom_nodes（壓縮檔已經用 ssh 傳到 <dir>/h3_infinite.tgz）。
/// 先解到 .new 再換掉舊的；--no-same-owner：root 解別人打包的 tar 會因為擁有者對不上報錯
pub(super) fn chain_nodes_cmd(dir: &str) -> String {
    format!(
        "cd '{dir}' && N=ComfyUI/custom_nodes/HerrgottsH3Infinite && rm -rf \"$N.new\" && mkdir -p \"$N.new\" && \
         tar xzf '{dir}/h3_infinite.tgz' --no-same-owner -C \"$N.new\" --strip-components=1 && rm -rf \"$N\" && mv \"$N.new\" \"$N\" && echo ok"
    )
}

/// 雲端 ComfyUI 有沒有繪匣的參考圖節點（h3chain::REF_NODE）；沒有就照舊只把參考圖給文字編碼器
pub async fn chain_ref_node_ready(app: &Shared) -> bool {
    let cloud = &app.agent.cloud;
    let Some(ep) = cloud.endpoints() else {
        return false;
    };
    let n = crate::h3chain::REF_NODE;
    get_json(cloud, &ep, &format!("/object_info/{n}")).await.is_some_and(|v| v.get(n).is_some())
}

/// 雲端 ComfyUI 有沒有長片的節點
pub(super) async fn chain_nodes_ready(cloud: &Cloud) -> bool {
    let Some(ep) = cloud.endpoints() else {
        return false;
    };
    get_json(cloud, &ep, "/object_info/H3ContinuousStartV14").await.is_some_and(|v| v.get("H3ContinuousStartV14").is_some())
}

/// 長片要用的社群節點（resources\extras\h3_infinite.tar.gz，見同資料夾的 h3_infinite.txt）：雲端沒有就用 ssh 裝上去、重開 ComfyUI。
/// 網址模式（沒有 ssh）裝不了
pub async fn ensure_chain_nodes(app: &Shared, on_status: &(dyn Fn(String) + Send + Sync)) -> Result<(), String> {
    let cloud = &app.agent.cloud;
    cloud.endpoints().ok_or("雲端斷線了：到「雲端」那裡看狀態")?;
    let have_chain = chain_nodes_ready(cloud).await;
    let ref_node = app.paths.res.join("extras").join(crate::setup::H3_NODES).join("__init__.py");
    let need_ref = ref_node.is_file() && !chain_ref_node_ready(app).await;
    if have_chain && !need_ref {
        return Ok(());
    }
    let pod = match cloud.st().pod.clone() {
        Some(p) => p,
        // 接續節點已經有、只是少了參考圖節點：沒有 ssh 補不上去就算了，那一輪參考圖照舊只給文字編碼器
        None if have_chain => return Ok(()),
        None => return Err("雲端缺少長片接續節點。用 Colab 時，請重新執行筆記本第 2 格安裝節點，再重新啟動 ComfyUI 和通道；其他主機請安裝 HerrgottsH3Infinite".into()),
    };
    let tgz = app.paths.res.join("extras").join("h3_infinite.tar.gz");
    if !tgz.is_file() {
        return Err(format!("找不到 {}：重新安裝生圖站", tgz.display()));
    }
    let d = pod.dir.clone();
    if !have_chain {
        on_status("第一次拍長片：把接續用的節點裝到雲端…".into());
        cloud.ssh(&pod, &format!("cat > '{d}/h3_infinite.tgz'"), Some(&tgz), Duration::from_secs(120)).await?;
        cloud.ssh(&pod, &chain_nodes_cmd(&d), None, Duration::from_secs(60)).await?;
    }
    // 繪匣自己的參考圖節點（只有一個檔）；放不上去不擋拍片，那一輪參考圖照舊只給文字編碼器
    if need_ref {
        if have_chain {
            on_status("把參考圖節點裝到雲端…".into());
        }
        let n = format!("{d}/ComfyUI/custom_nodes/{}", crate::setup::H3_NODES);
        if let Err(e) = cloud.ssh(&pod, &format!("mkdir -p '{n}' && cat > '{n}/__init__.py'"), Some(&ref_node), Duration::from_secs(60)).await {
            eprintln!("[長片] 參考圖節點放不上雲端：{e}");
            if have_chain {
                return Ok(());
            }
        }
    }
    on_status("重新啟動雲端 ComfyUI（約 1 分鐘）…".into());
    cloud
        .ssh(&pod, &format!("cd '{d}' && (setsid nohup bash '{d}/run.sh' < /dev/null > run.log 2>&1 &) && echo started"), None, Duration::from_secs(60))
        .await?;
    // run.sh 先停舊的再開新的：等一下再問，免得問到還沒停掉的舊 ComfyUI
    tokio::time::sleep(Duration::from_secs(8)).await;
    for _ in 0..60 {
        cloud.touch();
        if cloud.healthy().await.1 && chain_nodes_ready(cloud).await {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    Err("雲端 ComfyUI 重開後沒有長片的節點：看雲端的 comfy.log，或關機再開一次".into())
}

/// ComfyUI history 裡的錯誤訊息（execution_error 那一筆）
pub(in crate::server) fn exec_error(entry: &Value) -> String {
    let msgs = entry["status"]["messages"].as_array().cloned().unwrap_or_default();
    if let Some(m) = msgs.iter().find(|m| m[0] == "execution_error") {
        let d = &m[1];
        let node = tx(&d["node_type"]);
        let msg = tx(&d["exception_message"]);
        return format!("{node}：{}", msg.trim());
    }
    entry["status"]["messages"].to_string().chars().rev().take(300).collect::<String>().chars().rev().collect()
}

/// 送一張節點圖到雲端 ComfyUI、等它跑完，回傳 (prompt_id, history 那一筆)；沒成功就回錯誤（不下載、不登記圖庫）
pub async fn run_raw(
    app: &Shared,
    nodes: Map<String, Value>,
    token: &CancellationToken,
    on_status: &(dyn Fn(String) + Send + Sync),
) -> Result<(String, Value), String> {
    let cloud = &app.agent.cloud;
    let ep = cloud.endpoints().ok_or("雲端斷線了：到「雲端」那裡看狀態")?;
    let ck = ep.comfy_key.as_deref();
    crate::diagnostics::remember_secret(&app.diagnostics, ck);
    crate::diagnostics::snapshot("cloud_workflow_api", &Value::Object(nodes.clone()));
    let r = cloud
        .req(reqwest::Method::POST, format!("{}/prompt", ep.comfy), ck)
        .json(&json!({"prompt": Value::Object(nodes), "client_id": "anima-h3"}))
        .send()
        .await
        .map_err(|e| format!("送不到雲端 ComfyUI：{e}"))?;
    let v: Value = r.json().await.unwrap_or(Value::Null);
    crate::diagnostics::event("cloud_prompt_response", v.clone());
    let pid = tx(&v["prompt_id"]);
    if !pid.is_empty() {if let Some(run)=crate::diagnostics::current() {run.store.link_job(&run.id,&format!("cloud-{pid}"));}}
    if pid.is_empty() {
        return Err(format!("雲端 ComfyUI 不收：{}", v.to_string().chars().take(600).collect::<String>()));
    }
    on_status("排隊中…".into());
    let said = std::sync::atomic::AtomicU64::new(u64::MAX);
    let tick = |secs: u64| {
        if said.swap(secs / 10, std::sync::atomic::Ordering::Relaxed) != secs / 10 {
            on_status(format!("雲端生成中…已 {secs} 秒"));
        }
    };
    let result = wait_done(cloud, &ep, &pid, &[], token, &tick).await;
    if let Err(e)=&result {
        crate::diagnostics::failure(e);
        app.diagnostics.job_event(&format!("cloud-{pid}"),"execution_interrupted",&json!({"reason":e,"outcome":"unknown"}));
    }
    let entry=result?;
    app.diagnostics.job_event(&format!("cloud-{pid}"),"history_snapshot",&entry);
    app.diagnostics.job_event(&format!("cloud-{pid}"),if entry["status"]["status_str"]=="success" {"execution_success"} else {"execution_error"},&entry["status"]);
    if entry["status"]["status_str"] != "success" {
        return Err(format!("雲端生成失敗：{}", exec_error(&entry)));
    }
    Ok((pid, entry))
}

/// 送一張已經組好的節點圖到雲端 ComfyUI，等它跑完，把成品下載回本機並登記進圖庫（job＝cloud-<編號>）。
/// AnimaWeb/_poster 開頭的（影片封面、最後一格）照原檔名存到本機 output\AnimaWeb\_poster\、不進圖庫（圖庫用 params.poster 找封面）。
/// on_status 收進度文字。回傳 (job, 圖庫編號)
pub async fn run_graph(
    app: &Shared,
    nodes: Map<String, Value>,
    params: &Value,
    info: &Value,
    token: &CancellationToken,
    on_status: &(dyn Fn(String) + Send + Sync),
) -> Result<(String, Vec<i64>), String> {
    let cloud = &app.agent.cloud;
    let ep = cloud.endpoints().ok_or("雲端斷線了：到「雲端」那裡看狀態")?;
    let ck = ep.comfy_key.as_deref();
    let (pid, entry) = run_raw(app, nodes, token, on_status).await?;
    on_status("下載成品…".into());
    let job = format!("cloud-{pid}");
    app.db.add_job(&job, params, info).map_err(|e| e.to_string())?;
    let stamp = |kind: &str| {
        entry["status"]["messages"].as_array().into_iter().flatten().find(|m| m[0] == kind).and_then(|m| m[1]["timestamp"].as_f64())
    };
    if let (Some(a), Some(b)) = (stamp("execution_start"), stamp("execution_success")) {
        let _ = app.db.run("UPDATE jobs SET started=? WHERE id=?", rusqlite::params![now() - (b - a).max(0.0) / 1000.0, job]);
    }
    // 下載、存檔失敗也要把工作記成失敗：2026-11-10 以前直接跳出，工作永遠停在「排隊中」
    let fetched = async {
    let mut ids = vec![];
    for out in entry["outputs"].as_object().into_iter().flat_map(|o| o.values()) {
        for im in ["images", "gifs"].into_iter().flat_map(|k| out[k].as_array().into_iter().flatten()) {
            if im["type"] != "output" {
                continue;
            }
            let sub = tx(&im["subfolder"]).replace('\\', "/");
            let base = crate::server::basename(&tx(&im["filename"]));
            let bytes = cloud
                .req(reqwest::Method::GET, format!("{}/view", ep.comfy), ck)
                .query(&[("filename", tx(&im["filename"])), ("subfolder", tx(&im["subfolder"])), ("type", "output".to_string())])
                .timeout(Duration::from_secs(900))
                .send()
                .await
                .map_err(|e| format!("下載雲端的成品失敗：{e}"))?
                .bytes()
                .await
                .map_err(|e| format!("下載雲端的成品失敗：{e}"))?;
            ids.extend(keep_output(app, &sub, &base, &bytes, params, info, &job)?);
        }
    }
    Ok::<Vec<i64>, String>(ids)
    }
    .await;
    let ids = match fetched {
        Ok(v) => v,
        Err(e) => {
            let _ = app.db.set_job(&job, "error", Some(&e));
            return Err(e);
        }
    };
    let _ = app.db.set_job(&job, "done", None);
    Ok((job, ids))
}

/// 雲端成品存回本機：封面（AnimaWeb/_poster）放回原位不進圖庫；其他存 AnimaWeb/cloud、進圖庫、通知網頁。回圖庫編號
pub(in crate::server) fn keep_output(app: &Shared, sub: &str, base: &str, bytes: &[u8], params: &Value, info: &Value, job: &str) -> Result<Option<i64>, String> {
    if sub.starts_with("AnimaWeb/_poster") {
        let dir = app.paths.output.join("AnimaWeb").join("_poster");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(base), bytes).map_err(|e| format!("存封面失敗：{e}"))?;
        return Ok(None);
    }
    let dir = app.paths.output.join("AnimaWeb").join("cloud");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let t = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
    let mut fname = format!("{t}_{base}");
    let mut k = 1;
    while dir.join(&fname).exists() {
        fname = format!("{t}_{k}_{base}");
        k += 1;
    }
    std::fs::write(dir.join(&fname), bytes).map_err(|e| format!("存成品失敗：{e}"))?;
    let iid = app.db.add_image(&fname, "AnimaWeb/cloud", "output", info, params, Some(job)).map_err(|e| e.to_string())?;
    let image = app.db.image(iid).ok().flatten().map(|r| {
        let mut rows = [r];
        let _ = app.db.add_gen_seconds(&mut rows);
        let [r] = rows;
        Value::Object(r)
    }).unwrap_or(Value::Null);
    app.hub.send(json!({"type": "image", "job": job, "image": image}));
    Ok(Some(iid))
}
