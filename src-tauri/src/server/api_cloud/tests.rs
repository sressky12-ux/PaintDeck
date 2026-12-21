use super::*;
use super::boot::{INSTALLED, parse_install};
use super::render::{MAX_POLL_FAILS, MAX_WAIT_SECS, chain_nodes_cmd, in_queue, wait_verdict};

/// 長片的社群節點：用生圖站帶的壓縮檔解開（不從 GitHub 抓），解壓不保留原擁有者（root 解 tar 會報錯）
#[test]
fn chain_nodes_cmd_safe() {
    let c = chain_nodes_cmd("/workspace/agent");
    assert!(c.contains("--no-same-owner") && c.contains("custom_nodes/HerrgottsH3Infinite") && c.contains("/workspace/agent/h3_infinite.tgz"), "{c}");
    assert!(!c.contains("git clone"));
    let tgz = include_bytes!("../../../../resources/extras/h3_infinite.tar.gz");
    assert_eq!(tgz[..2], [0x1f, 0x8b]);
}

#[test]
fn boot_script_filled() {
    let s = boot_script("/workspace/agent");
    assert!(!s.contains('@'), "還有沒換掉的佔位符");
    assert!(s.contains("qwen3.5_9b_w4a8_gptq.safetensors") && s.contains("flux2-vae.safetensors") && s.contains("Comfy-Org/MOSS-Image"));
    assert!(s.contains("APEX-I-Compact.gguf") && s.contains("b11574") && !s.contains("Qwen-Image-2.1"));
    assert!(s.contains("local_dir=\"/workspace/agent/models\"") && s.contains("A=/workspace/agent"));
    assert!(!s.contains('\r'));
    // 先檢查主機，裝完才跑 run.sh；run.sh 最後才寫 ready
    assert!(s.contains("step check") && s.contains("1208") && s.contains("44000"));
    assert!(s.trim_end().ends_with("bash $A/run.sh"));
    let r = run_script("/home/u/anima_agent", SSH_LLM_PORT, SSH_COMFY_PORT);
    assert!(!r.contains('@'));
    assert!(r.contains("--port 38199") && r.contains("--port 38188") && r.contains("A=/home/u/anima_agent"));
    assert!(r.contains("llm.pid") && r.trim_end().ends_with("echo ready > $A/step"));
}

#[test]
fn install_state_parsed() {
    // step 檔本身就有換行：不能靠「第二行」找 packs（審查第 1 點：舊寫法讀到空行，每次都重裝）
    assert_eq!(parse_install("S:installed\n\nP:agent,h3\n"), ("installed".to_string(), Packs { agent: true, h3: true, h3x: false }));
    // 舊版裝的機器沒有 packs 檔：當成只有助手（舊版只會裝它）
    assert_eq!(parse_install("S:ready\n\nP:\n"), ("ready".to_string(), Packs::default()));
    assert_eq!(parse_install("S:\nP:\n").0, "");
    let (step, have) = parse_install("S:installed\n\nP:agent\n");
    assert!(INSTALLED.contains(&step.as_str()) && Packs::default().within(have));
}

#[test]
fn url_mode_follows_packs() {
    // 網址模式只裝 H3 的 ComfyUI：不用填腦袋網址（審查第 5 點）
    let h3 = Packs { agent: false, h3: true, h3x: false };
    assert!(url_missing("http://c", "", h3).is_ok());
    assert!(url_missing("", "http://l", h3).is_err());
    assert!(url_missing("http://c", "", Packs::default()).is_err_and(|e| e.contains("腦袋")));
    assert!(url_missing("http://c", "http://l", Packs::default()).is_ok());
    // 勾了 H3 就要查得到 H3 節點
    assert!(h3_node_ok(&json!({"MiniMaxH3ReferenceToVideo": {"input": {}}})));
    assert!(!h3_node_ok(&json!({})) && !h3_node_ok(&Value::Null));
}

#[test]
fn wait_gives_up() {
    // 雲端 ComfyUI 當掉或把工作弄丟：不能一直等（一直等＝機器一直計費）
    assert_eq!(wait_verdict(0, false, 10), None);
    assert!(wait_verdict(MAX_POLL_FAILS, false, 10).is_some_and(|e| e.contains("沒有回應")));
    assert!(wait_verdict(0, true, 10).is_some_and(|e| e.contains("找不到這個工作")));
    assert!(wait_verdict(0, false, MAX_WAIT_SECS + 1).is_some());
    let q = json!({"queue_running": [[1, "a", {}, {}, []]], "queue_pending": [[2, "b", {}, {}, []]]});
    assert!(in_queue(&q, "a") && in_queue(&q, "b") && !in_queue(&q, "c"));
}

#[test]
fn boot_script_packs() {
    let h3 = Packs::from_value(Some(&json!({"h3": true})));
    assert_eq!(h3, Packs { agent: false, h3: true, h3x: false });
    let s = boot_script_for("/workspace/agent", h3);
    assert!(!s.contains('@'), "還有沒換掉的佔位符");
    assert!(!s.contains("llama") && !s.contains("APEX"), "沒勾助手就不裝腦袋");
    assert!(s.contains("10Eros_Max_h3_TURBO-hybrid_beta5_int8.safetensors") && s.contains("qwen3vl_32b_minimax_h3_nvfp4_awq"));
    assert!(s.contains(UPSCALER_COMMIT) && s.contains("latent_upscale_models") && s.contains("wait $P3"));
    assert!(!s.contains("wait $P1") && !s.contains("Comfy-Org/SDPose"), "h3x 沒勾就不下載進階包");
    // 放大節點下載或切版本失敗要停下來說原因（審查第 16 點：&& 串起來的 clone 失敗不會觸發 set -e）
    let clone = s.lines().find(|l| l.contains(UPSCALER_COMMIT)).unwrap_or("");
    assert!(clone.matches("|| { rm -rf $N; die").count() == 2 && !clone.contains("&& git -C"), "{clone}");
    assert!(s.contains("echo \"h3\" > $A/packs") && s.contains("-ge 44000") && s.contains(&format!("-ge {}", h3.disk_gb() * 1000)));
    assert!(s.trim_end().ends_with("bash $A/run.sh"));
    let r = run_script_for("/workspace/agent", 8199, 8188, h3);
    assert!(!r.contains("--mmproj") && r.contains("ComfyUI/main.py") && !r.contains('@'));

    let all = Packs::from_value(Some(&json!({"agent": true, "h3x": true})));
    assert_eq!(all, Packs { agent: true, h3: true, h3x: true });
    let s = boot_script_for("/workspace/agent", all);
    assert!(s.contains("APEX-I-Compact.gguf") && s.contains("Comfy-Org/SDPose") && s.contains("wait $P1") && s.contains("wait $P3"));
    assert!(s.contains("-ge 90000"), "助手＋H3 要 96GB 等級");
    assert!(run_script_for("/workspace/agent", 8199, 8188, all).contains("--mmproj"));
    // 沒設定＝舊版（只有助手）；什麼都沒勾也當助手
    assert_eq!(Packs::from_value(None), Packs::default());
    assert_eq!(Packs::from_value(Some(&json!({}))), Packs::default());
    assert_eq!(Packs::from_tag(&all.tag()), all);
    assert!(h3.within(all) && !all.within(h3));
    assert!(all.container_gb() >= all.disk_gb() && Packs::default().container_gb() == 120);
}

#[test]
fn pod_roundtrip() {
    let p = Pod { kind: "runpod".into(), id: "abc".into(), price: 0.59, created: 1.0, ip: "1.2.3.4".into(), port: 22084, gpu: "RTX A6000".into(),
                  user: "root".into(), dir: RUNPOD_DIR.into(), key: String::new(), llm_port: 8199, comfy_port: 8188, packs: "h3,h3x".into() };
    let q = Pod::from_value(&p.to_value()).unwrap();
    assert_eq!(Packs::from_tag(&q.packs), Packs { agent: false, h3: true, h3x: true });
    assert_eq!((q.id, q.port, q.ip, q.gpu), ("abc".to_string(), 22084, "1.2.3.4".to_string(), "RTX A6000".to_string()));
    // 舊版 pod.json（只有 RunPod 的欄位）照 RunPod 補
    let old = Pod::from_value(&json!({"id": "x", "price": 0.59, "created": 1.0, "ip": "1.2.3.4", "port": 22, "gpu": "A40"})).unwrap();
    assert_eq!((old.kind.as_str(), old.user.as_str(), old.dir.as_str(), old.llm_port, old.comfy_port), ("runpod", "root", RUNPOD_DIR, 8199, 8188));
    assert!(Pod::from_value(&json!({})).is_none());
    assert_eq!(gpu_name_of(&json!({"machine": {"gpuDisplayName": "RTX A6000"}})).as_deref(), Some("RTX A6000"));
    assert_eq!(gpu_name_of(&json!({"gpu": {"id": "NVIDIA A40"}})).as_deref(), Some("A40"));
    assert!(gpu_name_of(&json!({})).is_none());
    // 每個選項都是 48GB 以上、價格有填、key 不重複
    assert_eq!(gpu_choices(&[])[0].key, "a6000");
    assert!(GPUS.iter().all(|g| !g.ids.is_empty() && g.price_lo > 0.0 && g.price_hi >= g.price_lo));
}

#[test]
fn gpu_catalog_fills_choices() {
    let raw = json!({"data": {"gpuTypes": [
        {"id": "NVIDIA A40", "displayName": "A40", "memoryInGb": 48, "secureCloud": true, "securePrice": 0.6, "lowestPrice": {"stockStatus": "Low"}},
        {"id": "NVIDIA RTX A6000", "displayName": "RTX A6000", "memoryInGb": 48, "secureCloud": true, "securePrice": 0.59, "lowestPrice": {"stockStatus": null}},
        {"id": "NVIDIA H100 80GB HBM3", "displayName": "H100 SXM", "memoryInGb": 80, "secureCloud": true, "securePrice": 3.99, "lowestPrice": {"stockStatus": "Medium"}},
        {"id": "NVIDIA A100 80GB PCIe", "displayName": "A100 PCIe", "memoryInGb": 80, "secureCloud": true, "securePrice": 1.79, "lowestPrice": {"stockStatus": "High"}},
        {"id": "NVIDIA GeForce RTX 4090", "displayName": "RTX 4090", "memoryInGb": 24, "secureCloud": true, "securePrice": 0.89, "lowestPrice": null},
        {"id": "NVIDIA RTX PRO 6000 Blackwell Server Edition MIG 2g.48gb", "displayName": "PRO 6000 MIG 48GB", "memoryInGb": 48, "secureCloud": true, "securePrice": 1.29},
        {"id": "AMD Instinct MI300X OAM", "displayName": "MI300X", "memoryInGb": 192, "secureCloud": true, "securePrice": 2.39},
        {"id": "NVIDIA A100-SXM4-40GB", "displayName": "A100 SXM 40GB", "memoryInGb": 80, "secureCloud": false, "securePrice": 0}
    ]}});
    let live = parse_catalog(&raw);
    assert_eq!(live.len(), 7);
    let c = gpu_choices(&live);
    // 推薦的 A6000：價格照目錄（A6000 0.59、A40 0.6），A6000 租光但 A40 有貨
    assert_eq!((c[0].key.as_str(), c[0].price_lo, c[0].price_hi, c[0].stock.as_deref()), ("a6000", 0.59, 0.6, Some("Low")));
    // 目錄裡沒有的推薦卡：價格用寫死的、貨量未知
    assert!(c[1].preset && c[1].stock.is_none() && c[1].price_lo == GPUS[1].price_lo);
    // 其他卡：只留 48GB 以上、NVIDIA、不是 MIG，照價格排
    let more: Vec<&str> = c.iter().filter(|g| !g.preset).map(|g| g.key.as_str()).collect();
    assert_eq!(more, ["NVIDIA A100 80GB PCIe", "NVIDIA H100 80GB HBM3"]);
    assert_eq!(c[3].name, "A100 PCIe 80GB");
    assert_eq!(c[3].ids, ["NVIDIA A100 80GB PCIe"]);
    assert!(parse_catalog(&json!({"errors": []})).is_empty());
}

#[test]
fn inputs_are_checked() {
    assert!(safe_word("123.45.67.89", ".-_:") && safe_word("ssh.vast.ai", ".-_:"));
    assert!(!safe_word("-oProxyCommand=calc", ".-_:"), "開頭是 - 會被 ssh 當成選項");
    assert!(!safe_word("a b", ".-_:") && !safe_word("a;rm", ".-_:") && !safe_word("", "."));
    assert!(safe_word("/workspace/anima_agent", "/._-~") && !safe_word("/tmp/x'y", "/._-~") && !safe_word("/tmp/$(id)", "/._-~"));
    assert_eq!(norm_url("http://1.2.3.4:8080/v1/"), "http://1.2.3.4:8080");
    assert_eq!(norm_url(" https://x.example.com/ "), "https://x.example.com");
    let info = json!({"N": {"input": {"required": {"a": [["x", "y"]], "b": ["COMBO", {"options": ["z"]}]}}}});
    assert_eq!(combo(&info, "N", "a"), vec!["x", "y"]);
    assert_eq!(combo(&info, "N", "b"), vec!["z"]);
    assert!(combo(&info, "N", "c").is_empty());
}

#[test]
fn vision_needs_both_colors() {
    let say = |t: &str| json!({"choices": [{"message": {"content": t}}]}).to_string();
    assert!(vision_answer(&say("Red and blue.")));
    assert!(vision_answer(&say("红色和蓝色")));
    assert!(!vision_answer(&say("I can't see any image, maybe red?")));
    assert!(!vision_answer(""));
    assert!(api_failure(401, r#"{"error":{"message":"bad key"}}"#).contains("bad key"));
    assert!(api_failure(402, "").contains("餘額"));
}

#[test]
fn secrets_are_sealed_on_disk() {
    let mut m = Map::new();
    m.insert("provider".into(), json!("url"));
    m.insert("llm_key".into(), json!("SECRET-TEST-VALUE"));
    m.insert("api_key".into(), json!("SECRET-TEST-VALUE"));
    let disk = sealed(&m).unwrap();
    assert!(disk.get("llm_key").is_none());
    assert!(disk.get("api_key").is_none());
    let text = Value::Object(disk.clone()).to_string();
    #[cfg(windows)]
    assert!(!text.contains("SECRET-TEST-VALUE"), "Windows 上金鑰要加密");
    let dir = std::env::temp_dir().join(format!("anima_cloud_cfg_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("cloud.json"), text).unwrap();
    let back = load_cfg(&dir);
    assert_eq!(back["llm_key"], "SECRET-TEST-VALUE");
    assert_eq!(back["provider"], "url");
    let _ = std::fs::remove_dir_all(&dir);
}
