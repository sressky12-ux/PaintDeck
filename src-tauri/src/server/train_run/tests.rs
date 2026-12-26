use super::*;
use super::chat::{classify_error, find_resume, keep_pod, kohaku_versions, lora_rel, merge_unique, pack_dataset, plan_fresh_run, remote_kohaku, remote_kohaku_paths, same_run, sample_base, should_reattach};
use super::backends::{parse_ssh_kit, runpod_body, ssh_stop_script};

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

#[test]
fn install_error_message_detects_missing_gpu_without_proxy_hint() {
    let gpu_msg = super::trainer::install_error_message(
        "指令失敗（代碼 1）",
        &["[x] No supported GPU detected (NVIDIA CUDA, AMD ROCm, or Apple Silicon).".into()],
    );
    assert!(gpu_msg.contains("NVIDIA"));
    assert!(gpu_msg.contains("WSL2"));
    assert!(!gpu_msg.contains("TUN"));

    let net_msg = super::trainer::install_error_message("指令失敗（代碼 1）", &["ReadTimeoutError".into()]);
    assert!(net_msg.contains("TUN"));
}
