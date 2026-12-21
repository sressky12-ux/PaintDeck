//! 報價、啟動訓練與樣本驗收採用。

use super::*;
use super::trainer::{Deps, TRAINER_FILES, check_deps, inst, installed, revoke_installed, toolkit_dir, venv_python};
use super::chat::{Conn, NO_REMOTE_KOHAKU, Pending, drive, find_resume, finish, plan_fresh_run, register_epoch, remote_kohaku, resolve_pretrained_lora, same_run};
use super::backends::{checkpoint_path, civ_quote, civ_run, local_run, runpod_run, ssh_path, ssh_run};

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
pub(super) fn ready(app: &Shared, p: &Value) -> Result<(), ApiError> {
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
            return crate::server::train_ms::start(&app, &id, &p).await;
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

pub(super) fn epoch_file(p: &Value, n: u64) -> Option<String> {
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
        let jobs = crate::server::api_gen::submit_jobs(&app, q, 1).await?;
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
