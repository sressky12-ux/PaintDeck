use super::*;
use super::request::{agent_payload, split_sentences};
use super::parse::{VIA, api_400_fallback, api_effort, append_text, claim_refusal_retry, fit_context, rewrite_model_name, take_rewrite_flag, via};
use super::proc::{apply_compute_args, file_name, is_aux_gguf, is_big_brain, moe_cpu_layers, qwen_family, qwen_version, split_part};
use super::service::Emitter;

#[test]
fn saved_compute_follows_the_selected_file_across_local_calls() {
    let settings = json!({"agent_compute":{"cpu_moe":37},"agent_profiles":{
        "adult@35b:Qwen4-35B-A3B.gguf":{"fit_mib":1280},
        "adult_vision@35b:Qwen4-35B-A3B.gguf":{"fit_mib":2048}
    }});
    let name = "Qwen4-35B-A3B.gguf";
    for entry in ["adult", "t2i", "adult@35b", "adult@9b"] {
        let (kind, cfg) = Service::shared_profile(&settings, entry, name);
        assert_eq!(kind, "adult@35b");
        let want = Core::compute_key(kind, 99, Path::new(name), None, cfg);
        let mut args = vec!["-ngl".to_owned(), "99".to_owned()];
        apply_compute_args(&mut args, name, 99, &want);
        assert_eq!(args.join(" "), "--fit on --fit-target 1280 -ctk q8_0 -ctv q8_0 -fa on");
        assert_eq!(want["ctx"], AGENT_CTX);
    }
    for kind in ["adult_vision", "i2i", "adult_vision@35b"] {
        assert_eq!(Service::shared_profile(&settings, kind, name).1.fit_mib, Some(2048));
    }
    assert_eq!(Service::shared_profile(&settings,"joy",name).1, AgentCompute::default());
    assert_eq!(Service::shared_profile(&settings,"adult","other.gguf"), ("adult", AgentCompute::default()));
    assert_eq!(Service::shared_profile(&settings,"adult@35b","other.gguf").1.cpu_moe, Some(37));
}

#[test]
fn agent_compute_scope_and_limits() {
    for invalid in [json!({"threads":0}), json!({"batch_threads":129}), json!({"cpu_moe":100}),
                    json!({"threads":"8"}), json!({"cpu_moe":-1}), json!({"cpu_moe":1.5}), json!({"args":"-m"})] {
        assert!(AgentCompute::parse(&invalid).is_none());
    }
    let cfg = AgentCompute::parse(&json!({"cpu_moe":37,"threads":6,"batch_threads":8})).unwrap();
    let key = |kind, ngl, cfg| Core::compute_key(kind, ngl, Path::new("Qwen4-35B-A3B.gguf"), None, cfg);
    let args_for = |cfg| {
        let mut args = vec!["-ngl".to_owned(), "99".to_owned()];
        apply_compute_args(&mut args, "Qwen4-35B-A3B.gguf", 99, &key("adult@35b", 99, cfg));
        args.join(" ")
    };
    let base = AgentCompute::default();
    assert!(AgentCompute::parse(&json!({"fit_mib":513})).is_none());
    assert!(AgentCompute::parse(&json!({"ctx":99999})).is_none());
    assert!(AgentCompute::parse(&json!({"flash":false,"kv":4})).is_none());
    let custom = AgentCompute::parse(&json!({"ctx":16384,"kv":16,"flash":false,"fit_mib":1536})).unwrap();
    assert_eq!(key("adult@35b",99,custom)["ctx"],16384);
    assert_eq!(args_for(custom),"--fit on --fit-target 1536 -ctk f16 -ctv f16 -fa off");
    let auto = AgentCompute::parse(&json!({"fit_mib":1280})).unwrap();
    assert!(AgentCompute::parse(&json!({"fit_mib":1280,"cpu_moe":37})).is_none());
    assert!(AgentCompute::parse(&json!({"fit_mib":0})).is_none());
    assert_eq!(args_for(auto), "--fit on --fit-target 1280 -ctk q8_0 -ctv q8_0 -fa on");
    let mut vision = vec!["-ngl".to_owned(), "99".to_owned(), "--mmproj".to_owned(), "v.gguf".to_owned()];
    apply_compute_args(&mut vision, "Qwen4-35B-A3B.gguf", 99, &key("adult_vision@35b", 99, auto));
    assert_eq!(vision.join(" "), "--mmproj v.gguf --fit on --fit-target 2304 -ctk q8_0 -ctv q8_0 -fa on");
    assert!(key("adult@35b", 16, auto)["agent_compute"].get("fit_mib").is_none());
    assert_eq!(args_for(base), "-ngl 99 -ncmoe 99 -ctk q8_0 -ctv q8_0 -fa on");
    assert_eq!(args_for(cfg), "-ngl 99 -ncmoe 37 -ctk q8_0 -ctv q8_0 -fa on -t 6 -tb 8");
    assert!(args_for(AgentCompute { cpu_moe: Some(0), ..base }).contains("-ncmoe 0 "));
    for k in ["adult@35b", "adult_vision@35b"] {
        assert_eq!(key(k,99,cfg)["agent_compute"]["cpu_moe"], 37);
        assert_ne!(key(k,99,cfg), key(k,99,AgentCompute::default()));
        for ngl in [0, 16] {
            assert!(key(k,ngl,cfg)["agent_compute"]["cpu_moe"].is_null());
            assert_eq!(key(k,ngl,cfg)["agent_compute"]["threads"],6);
        }
    }
    for k in ["adult", "adult@9b", "joy"] {
        assert!(key(k,99,cfg).get("agent_compute").is_none());
    }
    assert!(Core::compute_key("adult@35b",99,Path::new("dense.gguf"),None,cfg)["agent_compute"]["cpu_moe"].is_null());
}

/// 2026-10-26 朋友（AMD 9070 16GB）回報的 log：只認這次啟動之後的顯存不足，舊的那次不算
#[test]
fn vram_short_reads_only_the_latest_start() {
    let amd = "[anima-pe 2026-10-26 10:00:00] start llama-server.exe -m Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf\n\
        ggml_vulkan: Device memory allocation of size 1053204992 failed.\n\
        ggml_vulkan: vk::Device::allocateMemory: ErrorOutOfDeviceMemory\n\
        0.03.835.605 E llama_model_load: error loading model: unable to allocate Vulkan0 buffer\n";
    assert!(vram_short(amd));
    assert!(vram_short("[anima-pe x] start a\nggml_backend_cuda_buffer_type_alloc_buffer: allocating 5000.00 MiB on device 0: cudaMalloc failed: out of memory\n"));
    // 上一次爆、這一次是別的錯：不算
    let later = format!("{amd}[anima-pe 2026-10-26 10:01:00] start llama-server.exe -m x.gguf\nerror: invalid argument: -ncmoe\n");
    assert!(!vram_short(&later));
    assert!(!vram_short("[anima-pe x] start a\nerror loading model: file not found\n"));
}

/// 顯存要多少：一般模型＝檔案＋mmproj＋1.5GB；MoE 照實測（GPU 約 7.6GB、部分約 3GB）
#[test]
fn vram_need_by_model_kind() {
    const G: u64 = 1 << 30;
    assert_eq!(vram_need(5 * G, G, false, 99), 7 * G + G / 2);
    assert_eq!(vram_need(20 * G, G, true, 99), 8 * G);
    assert_eq!(vram_need(20 * G, G, true, 16), 3 * G + G / 2);
}

/// /free 之後等顯存：夠了就走、到上限就走、一陣子都沒再增加（ComfyUI 放完了）也走；不能一開始還沒動就走
#[test]
fn vram_wait_stops_when_enough_stable_or_timeout() {
    const G: u64 = 1 << 30;
    let mut w = VramWait::new(8 * G, Duration::from_secs(20), Duration::from_secs(4));
    assert_eq!(w.push(0.0, 2 * G), None);
    assert_eq!(w.push(1.0, 2 * G), None, "ComfyUI 可能還沒開始卸載");
    assert_eq!(w.push(2.0, 5 * G), None);
    assert_eq!(w.push(2.5, 9 * G), Some("enough"));

    let mut w = VramWait::new(8 * G, Duration::from_secs(20), Duration::from_secs(4));
    for t in [0.0, 1.0, 2.0] {
        assert_eq!(w.push(t, 3 * G), None);
    }
    assert_eq!(w.push(3.0, 6 * G), None);
    assert_eq!(w.push(5.0, 6 * G), None, "增加後還沒穩定滿 4 秒");
    assert_eq!(w.push(7.5, 6 * G), Some("stable"));

    let mut w = VramWait::new(8 * G, Duration::from_secs(3), Duration::from_secs(10));
    let mut t = 0.0;
    let mut got = None;
    while got.is_none() && t < 10.0 {
        got = w.push(t, t as u64 * G / 4);
        t += 0.5;
    }
    assert_eq!(got, Some("timeout"));
}

/// 助手選 35B、機器上只有 9B：要講出來，不能默默換掉
#[test]
fn brain_fallback_is_reported() {
    assert!(brain_fell_back("35b", "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf"));
    assert!(!brain_fell_back("35b", "Qwen3.6-35B-A3B-heretic.Q4_K_M.gguf"));
    assert!(!brain_fell_back("9b", "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf"));
    assert!(!brain_fell_back("cloud", "whatever.gguf"));
}

#[test]
fn setup_qwen_checks_siblings_and_projection() {
    let tmp = std::env::temp_dir().join(format!("anima_setup_scan_{}_{}", std::process::id(), rand::random::<u64>()));
    let base = tmp.join("Qwen4-35B");
    let group = base.join("quant");
    std::fs::create_dir_all(&group).unwrap();
    let wanted = [("LLM/Qwen4-35B-00001-of-00002.gguf",5),("LLM/Qwen4-35B-00002-of-00002.gguf",4),("LLM/mmproj-Qwen4-35B.gguf",6)];
    let scan = || Core::installed_qwen(&tmp, vec![tmp.clone()], &wanted);
    std::fs::write(group.join("Qwen4-35B-00001-of-00002.gguf"), b"GGUF1").unwrap();
    std::fs::write(base.join("mmproj-F16.gguf"), b"GGUF12").unwrap();
    assert!(scan().is_empty());
    std::fs::write(group.join("Qwen4-35B-00002-of-00002.gguf"), b"1234").unwrap();
    assert!(scan().is_empty());
    std::fs::write(group.join("Qwen4-35B-00002-of-00002.gguf"), b"GGUF").unwrap();
    assert_eq!(scan().len(), 3);
    std::fs::write(base.join("mmproj-F16.gguf"), b"x").unwrap();
    assert_eq!(scan().len(), 2);
    let _ = std::fs::remove_dir_all(tmp);
}

#[test]
fn model_names_are_read_by_family_and_size() {
    assert!(is_moe("Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf") && is_moe("Qwen3-235B-A22B-Q2_K.gguf"));
    assert!(!is_moe("Qwen3.5-9B-abliterated.Q4_K_M.gguf") && !is_moe("alpaca-70b.gguf"));
    assert_eq!(qwen_family("Qwen4-35B-A3B.gguf").as_deref(), Some("qwen4"));
    assert_eq!(qwen_family("Huihui-Qwen3.5-9B-abliterated.gguf").as_deref(), Some("qwen3.5"));
    assert_eq!(qwen_family("mmproj-F16.gguf"), None);
    assert!(qwen_version("Qwen4-35B-A3B.gguf") > qwen_version("Qwen3.6-35B-A3B.gguf") && qwen_version("Qwen3.6-35B") == (3, 6));
    assert_eq!(split_part("Qwen4-35B-A3B-Q4_K_M-00002-of-00003.gguf"), Some((2, 3)));
    assert!(is_aux_gguf("Qwen4-35B-A3B-UD-IQ4_XS-00002-of-00002.gguf") && !is_aux_gguf("Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf"));
    assert!(is_aux_gguf("Qwen4-35B-A3B-Uncensored-LoRA.gguf") && is_aux_gguf("mtp-Qwen4-35B-A3B-Q8_0.gguf") && is_aux_gguf("dflash-Qwen4-35B-A3B-Q4_K_M.gguf"));
    assert!(!is_aux_gguf("Qwen3.6-35B-A3B-heretic-APEX-I-Compact.gguf") && !is_aux_gguf("Explorer-Qwen3.5-9B.gguf"));
    // Qwen4 預設全部專家放 CPU；Qwen3.6 照舊留 30 層；部分模式一律全放
    assert_eq!((moe_cpu_layers("Qwen4-35B-A3B.gguf", 99), moe_cpu_layers("Qwen3.6-35B-A3B.gguf", 99), moe_cpu_layers("Qwen3.6-35B-A3B.gguf", 20)), (99, MOE_CPU_LAYERS, 99));
    // 舊 llama.cpp（b11505）讀 Qwen4 的錯誤；只看最後一次啟動
    let old = "[1] start llama-server -m Qwen4.gguf\nE llama_model_load: error loading model: error loading model vocabulary: unknown pre-tokenizer type: 'qwen4'\n";
    assert!(llama_too_old(old));
    assert!(!llama_too_old(&format!("{old}[2] start llama-server -m Qwen3.5.gguf\ncudaMalloc failed: out of memory\n")));
}

/// 2026-12-12 使用者：「不規定要哪個版本的，只要是 qwen4 35b 的那個就能支援，包含其他模型也是同樣標準」
#[test]
fn any_qwen4_35b_is_found_and_preferred_as_the_35b() {
    let base = std::env::temp_dir().join(format!("anima_pe_qwen4_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let core = Core::with_dirs(&base, &base, &base);
    let put = |rel: &str| {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"test").unwrap();
    };
    for n in ["Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-IQ3_M.gguf", "Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf",
              "Qwen3.6-35B-A3B-heretic-APEX-I-Compact.gguf", "Qwen3.6-35B-A3B-heretic-APEX.mmproj-f16.gguf"] {
        put(n);
    }
    // 整個 repo 下載下來的樣子（SC117／unsloth）：分檔在子資料夾、看圖檔沒寫系列、旁邊還有 MTP 草稿頭
    let repo = "Qwen4-35B-A3B-abliterated-UD-GGUF";
    put(&format!("{repo}/UD-IQ4_XS/Qwen4-35B-A3B-abliterated-UD-IQ4_XS-00001-of-00002.gguf"));
    put(&format!("{repo}/UD-IQ4_XS/Qwen4-35B-A3B-abliterated-UD-IQ4_XS-00002-of-00002.gguf"));
    put(&format!("{repo}/mmproj-F16.gguf"));
    put(&format!("{repo}/MTP/mtp-Qwen4-35B-A3B-Q8_0.gguf"));
    let (m, mm) = core.model_files("adult_vision@35b", None).unwrap();
    assert_eq!(file_name(&m), "Qwen4-35B-A3B-abliterated-UD-IQ4_XS-00001-of-00002.gguf", "Qwen4 比 Qwen3.6 新，35B 先挑它");
    assert_eq!(mm.map(|p| file_name(&p)).as_deref(), Some("mmproj-F16.gguf"));
    assert_eq!(file_name(&core.model_files("adult@9b", None).unwrap().0), "Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-IQ3_M.gguf");
    let names: Vec<String> = core.general_choices().iter().map(|v| v["name"].as_str().unwrap_or_default().to_string()).collect();
    assert!(names.iter().all(|n| !n.contains("00002-of") && !n.starts_with("mtp-")), "分檔第 2 片、MTP 不能出現在設定頁選單：{names:?}");
    let plan = core.resolve_local_agent("35b", "35b", true).unwrap();
    assert!(file_name(&plan.model).starts_with("Qwen4-") && plan.mmproj.is_some() && !plan.blind);
    // 別人做的 Qwen4（AtomicChat：檔名不同、附 LoRA 轉接檔、看圖檔寫了系列）丟在根目錄也一樣認得，看圖檔不會配到 Qwen3.6 的
    std::fs::remove_dir_all(base.join(repo)).unwrap();
    for n in ["Qwen4-35B-A3B-Uncensored-AD-IQ4_XS-00001-of-00002.gguf", "Qwen4-35B-A3B-Uncensored-AD-IQ4_XS-00002-of-00002.gguf",
              "Qwen4-35B-A3B-Uncensored-LoRA.gguf", "mmproj-Qwen4-35B-A3B-F16.gguf"] {
        put(n);
    }
    let (m, mm) = core.model_files("adult_vision@35b", None).unwrap();
    assert_eq!(file_name(&m), "Qwen4-35B-A3B-Uncensored-AD-IQ4_XS-00001-of-00002.gguf");
    assert_eq!(mm.map(|p| file_name(&p)).as_deref(), Some("mmproj-Qwen4-35B-A3B-F16.gguf"));
    // 根目錄裡沒寫系列的看圖檔不知道是誰的：不配（Qwen4 的看圖檔拿掉後，35B 看圖要報缺）
    std::fs::remove_file(base.join("mmproj-Qwen4-35B-A3B-F16.gguf")).unwrap();
    put("mmproj-F16.gguf");
    assert!(core.model_files("adult_vision@35b", None).is_err());
    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn clearing_rewrite_cache_compacts_and_next_request_can_cache_again() {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../待刪除").join(format!("pe-cache-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&base).unwrap();
    let core = Core::with_dirs(&base, &base, &base);
    core.cache_put("fixture", &json!({"prompt":"x".repeat(100_000)}));
    assert!(core.cache_get("fixture").is_some());
    assert!(core.clear_cache().unwrap() > 0);
    assert!(core.cache_get("fixture").is_none());
    core.cache_put("again", &json!({"prompt":"works"}));
    assert_eq!(core.cache_get("again").unwrap()["prompt"], "works");
}
#[test]
fn bundled_prompts_beat_the_old_node_copy() {
    // 已安裝的節點資料夾留著舊版 anima.txt：程式附帶的新版優先，快取鍵要分開
    let base = std::env::temp_dir().join(format!("anima_pe_bundled_{}", std::process::id()));
    let (node, res) = (base.join("node"), base.join("res"));
    std::fs::create_dir_all(&node).unwrap();
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(node.join("anima.txt"), "OLD rules\r\n").unwrap();
    std::fs::write(res.join("anima.txt"), "NEW rules\n").unwrap();
    std::fs::write(node.join("zh_summary.txt"), "same\n").unwrap();
    std::fs::write(res.join("zh_summary.txt"), "same\r\n").unwrap();
    let mut core = Core::with_dirs(&node, &node, &base);
    assert_eq!(core.default_prompt("anima").unwrap(), "OLD rules");
    assert_eq!(core.default_differs_from_node("anima"), None);
    core.bundled = Some(res.clone());
    assert_eq!(core.default_prompt("anima").unwrap(), "NEW rules");
    assert_eq!(core.default_differs_from_node("anima").as_deref(), Some("NEW rules"));
    assert_eq!(core.default_differs_from_node("zh"), None, "內容一樣（只差換行）就跟節點共用快取");
    // 程式沒附帶的檔照舊讀節點
    std::fs::write(node.join("refine.txt"), "node only\n").unwrap();
    assert_eq!(core.default_prompt("refine").unwrap(), "node only");
    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn embedding_model_is_found_but_never_used_as_the_brain() {
    let base = std::env::temp_dir().join(format!("anima_pe_embed_{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let core = Core::with_dirs(&base, &base, &base);
    std::fs::write(base.join("Qwen3-Embedding-0.6B-Q8_0.gguf"), b"test").unwrap();
    assert_eq!(core.embedding_model().map(|p| file_name(&p)).as_deref(), Some("Qwen3-Embedding-0.6B-Q8_0.gguf"));
    assert!(core.model_files("adult", None).is_err(), "只有意思座標模型時不能拿它當腦袋");
    std::fs::write(base.join("Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf"), b"test").unwrap();
    assert_eq!(file_name(&core.model_files("adult", None).unwrap().0), "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf");
    assert!(is_embedding("Qwen3-Embedding-0.6B-Q8_0.gguf") && !is_embedding("mmproj-embedding.gguf") && !is_embedding("Qwen3.5-9B.gguf"));
    // 兩組 Qwen3.5 看圖檔：配跟模型檔名最像的（照字母排會配到 Aria 那個）
    std::fs::write(base.join("Aria-Qwen3.5-9B-mmproj-F16.gguf"), b"test").unwrap();
    std::fs::write(base.join("Huihui-Qwen3.5-9B-abliterated.mmproj-f16.gguf"), b"test").unwrap();
    let (_, mm) = core.model_files("adult_vision", None).unwrap();
    assert_eq!(file_name(&mm.unwrap()), "Huihui-Qwen3.5-9B-abliterated.mmproj-f16.gguf");
    // 擂台贏的 Defiant Fable 放進來：它優先，看圖檔也配它自己的
    std::fs::write(base.join("Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-Q4_K_M.gguf"), b"test").unwrap();
    std::fs::write(base.join("Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf"), b"test").unwrap();
    let (m, mm) = core.model_files("adult_vision", None).unwrap();
    assert_eq!(file_name(&m), "Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-Q4_K_M.gguf");
    assert_eq!(file_name(&mm.unwrap()), "Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf");
    std::fs::remove_dir_all(&base).ok();
}

/// 2026-10-29 使用者：「讓別人自己決定要用什麼模型，但同時又要確保通用性」
#[test]
fn users_pick_their_own_general_model() {
    let base = std::env::temp_dir().join(format!("anima_pe_pick_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let core = Core::with_dirs(&base, &base, &base);
    let put = |n: &str| std::fs::write(base.join(n), b"test").unwrap();
    // 別人做的 Qwen3.5 9B（不是 Fable、也不是 Huihui）自動模式也認得
    put("Qwen3.5-9B-heretic-v2-Q4_K_M.gguf");
    put("mmproj-Qwen3.5-9b-heretic-v2-F16.gguf");
    assert_eq!(file_name(&core.model_files("adult", None).unwrap().0), "Qwen3.5-9B-heretic-v2-Q4_K_M.gguf");
    // 官方 PE、挑段模型不會出現在選單上
    put("pe_t2i_heretic-Q4_K_M.gguf");
    put("Qwen3-Embedding-0.6B-Q8_0.gguf");
    put("gemma-3-12b-it-abliterated-Q4_K_M.gguf");
    put("Qwen3.6-35B-A3B-heretic.gguf");
    let names: Vec<String> = core.general_choices().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names, ["Qwen3.5-9B-heretic-v2-Q4_K_M.gguf", "Qwen3.6-35B-A3B-heretic.gguf", "gemma-3-12b-it-abliterated-Q4_K_M.gguf"]);
    let gemma = core.general_choices().into_iter().find(|c| c["name"] == "gemma-3-12b-it-abliterated-Q4_K_M.gguf").unwrap();
    assert!(gemma["qwen"] == false && gemma["vision"] == false && gemma["big"] == false);
    // 自動：有 35B 用 35B
    assert_eq!(file_name(&core.model_files("adult", None).unwrap().0), "Qwen3.6-35B-A3B-heretic.gguf");
    // 指定別家的檔：照用；看圖檔配同系列的（gemma），沒有就講清楚要放什麼，不給 Qwen 的下載
    core.set_general("gemma-3-12b-it-abliterated-Q4_K_M.gguf");
    assert_eq!(file_name(&core.model_files("adult", None).unwrap().0), "gemma-3-12b-it-abliterated-Q4_K_M.gguf");
    let e = core.model_files("adult_vision", None).unwrap_err().0;
    assert!(e.contains("gemma") && e.contains("mmproj"), "{e}");
    put("mmproj-gemma-3-12b-it-f16.gguf");
    assert_eq!(file_name(&core.model_files("adult_vision", None).unwrap().1.unwrap()), "mmproj-gemma-3-12b-it-f16.gguf");
    // 共用 model_files 帶 @brain（給 H3／拍攝單／預演等）仍依大小分類挑選，不被設定頁純文字自製檔誤傷
    assert_eq!(file_name(&core.model_files("adult@35b", None).unwrap().0), "Qwen3.6-35B-A3B-heretic.gguf");
    assert_eq!(file_name(&core.model_files("adult@9b", None).unwrap().0), "gemma-3-12b-it-abliterated-Q4_K_M.gguf");
    // 指定的檔不見了：照自動／助手腦袋挑內建，不會整個壞掉
    core.set_general("deleted-model.gguf");
    assert_eq!(file_name(&core.model_files("adult", None).unwrap().0), "Qwen3.6-35B-A3B-heretic.gguf");
    assert_eq!(file_name(&core.model_files("adult@9b", None).unwrap().0), "Qwen3.5-9B-heretic-v2-Q4_K_M.gguf");
    assert_eq!(file_name(&core.model_files("adult@35b", None).unwrap().0), "Qwen3.6-35B-A3B-heretic.gguf");
    assert!(is_big_brain("Llama-3.3-70B-Q4.gguf") && is_big_brain("Qwen3-30B-A3B.gguf") && !is_big_brain("Qwen3.5-9B-Q4.gguf"));
    std::fs::remove_dir_all(&base).ok();
}

/// 生圖助手原子本機模型解析（resolve_local_agent）與共用入口隔離、重用鍵驗證：
/// 1. 32B/A3B 自製檔在 brain="9b" 一樣命中（有對應 mmproj → 不是 blind）
/// 2. 無參數標記的自製純文字檔在 brain="35b" 一樣命中：want_vision=true 降級 blind=true + adult@35b；want_vision=false 不觸發 blind
/// 3. 共用 model_files("adult_vision@35b") 給 H3／拍攝單／預演用時，不被純文字自製檔牽連報缺 mmproj
/// 4. 指定不存在檔名或 auto／9b／35b 退回內建：want_vision=true 缺 mmproj 必報錯；want_vision=false（只寫詞無圖）可用純文字
/// 5. ensure_key 比對完整模型路徑與 mmproj 路徑（換目錄同名檔或補新 mmproj 都會觸發重啟）
#[test]
fn custom_general_overrides_agent_brain_and_blind_fallback() {
    let base = std::env::temp_dir().join(format!("anima_pe_custom_agent_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let core = Core::with_dirs(&base, &base, &base);
    let put = |n: &str| std::fs::write(base.join(n), b"test").unwrap();
    put("Qwen3.5-9B-The-Defiant-Fable-Q4_K_M.gguf");
    put("Qwen3.6-35B-A3B-heretic.gguf");
    put("mmproj-Qwen3.6-35B-A3B-F16.gguf");
    put("MyPrompt-32B-A3B-Q4_K_M.gguf");
    put("mmproj-MyPrompt-32B-F16.gguf");
    put("custom-writer.gguf");

    // 1. 指定 32B/A3B 自製檔：生圖助手 brain="9b" 一樣命中（有對應 mmproj → blind=false）
    let p1 = core.resolve_local_agent("MyPrompt-32B-A3B-Q4_K_M.gguf", "9b", true).unwrap();
    assert_eq!(p1.model_name(), "MyPrompt-32B-A3B-Q4_K_M.gguf");
    assert_eq!(file_name(p1.mmproj.as_ref().unwrap()), "mmproj-MyPrompt-32B-F16.gguf");
    assert_eq!((p1.kind.as_str(), p1.custom, p1.blind), ("adult_vision@9b", true, false));

    // 2. 指定無參數標記的自製純文字檔：brain="35b" 一樣命中
    let p2v = core.resolve_local_agent("custom-writer.gguf", "35b", true).unwrap();
    assert_eq!(p2v.model_name(), "custom-writer.gguf");
    assert_eq!(p2v.mmproj, None);
    assert_eq!((p2v.kind.as_str(), p2v.custom, p2v.blind), ("adult@35b", true, true));
    // 只寫詞且無附圖（want_vision=false）：一樣用自製純文字檔，但不算降級（blind=false）
    let p2t = core.resolve_local_agent("custom-writer.gguf", "35b", false).unwrap();
    assert_eq!(p2t.model_name(), "custom-writer.gguf");
    assert_eq!((p2t.kind.as_str(), p2t.custom, p2t.blind), ("adult@35b", true, false));

    // 3. 共用入口隔離：設定頁選純文字自製檔時，H3／拍攝單／預演明選 35B 仍走內建 35B＋mmproj，不報缺 mmproj
    core.set_general("custom-writer.gguf");
    let (shared_m, shared_mm) = core.model_files("adult_vision@35b", None).unwrap();
    assert_eq!(file_name(&shared_m), "Qwen3.6-35B-A3B-heretic.gguf");
    assert_eq!(file_name(&shared_mm.unwrap()), "mmproj-Qwen3.6-35B-A3B-F16.gguf");

    // 4. 指定不存在檔名或 auto／9b／35b 退回內建：9B 缺 mmproj 時 want_vision=true 必報錯，want_vision=false 可純文字
    for pref in ["not-found-custom.gguf", "auto", "9b", "35b"] {
        assert!(core.resolve_local_agent(pref, "9b", true).is_err(), "內建 9B 缺 mmproj 不可靜默降級（pref={pref}）");
        let t9 = core.resolve_local_agent(pref, "9b", false).unwrap();
        assert_eq!(t9.model_name(), "Qwen3.5-9B-The-Defiant-Fable-Q4_K_M.gguf");
        assert_eq!((t9.kind.as_str(), t9.custom, t9.blind), ("adult@9b", false, false));
        let v35 = core.resolve_local_agent(pref, "35b", true).unwrap();
        assert_eq!(v35.model_name(), "Qwen3.6-35B-A3B-heretic.gguf");
        assert_eq!((v35.custom, v35.blind), (false, false));
    }

    // 5. ensure_key 比對完整路徑與 mmproj，以及 ctx（adult=16K, adult@*=32K, adult_vision@*=32K）
    let k_rewrite = Core::ensure_key("adult", 99, &base.join("custom-writer.gguf"), None);
    let k_agent_t = Core::ensure_key("adult@9b", 99, &base.join("custom-writer.gguf"), None);
    let k_agent_v1 = Core::ensure_key("adult_vision@9b", 99, &base.join("MyPrompt-32B-A3B-Q4_K_M.gguf"), Some(&base.join("mmproj-MyPrompt-32B-F16.gguf")));
    let k_agent_v2 = Core::ensure_key("adult_vision@9b", 99, &base.join("MyPrompt-32B-A3B-Q4_K_M.gguf"), Some(&base.join("mmproj-Qwen3.6-35B-A3B-F16.gguf")));
    assert_eq!(k_rewrite["ctx"], CTX);
    assert_eq!(k_agent_t["ctx"], AGENT_CTX);
    assert_eq!(k_agent_v1["ctx"], AGENT_CTX);
    assert_ne!(k_rewrite, k_agent_t);
    assert_ne!(k_agent_v1, k_agent_v2, "更換 mmproj 必須讓重用鍵不同以觸發重啟");
    let dir2 = base.join("alt");
    std::fs::create_dir_all(&dir2).unwrap();
    std::fs::write(dir2.join("custom-writer.gguf"), b"test2").unwrap();
    assert_ne!(
        Core::ensure_key("adult@9b", 99, &base.join("custom-writer.gguf"), None),
        Core::ensure_key("adult@9b", 99, &dir2.join("custom-writer.gguf"), None),
        "不同資料夾同名模型必須讓重用鍵不同"
    );
    std::fs::remove_dir_all(&base).ok();
}

/// 只剩官方 PE 的舊安裝：當成沒有改寫模型（講清楚去下載通用模型），PE 檔永遠不會被載入；
/// 通用模型放在外部模型資料夾的子資料夾也找得到；舊的 kind 名稱（server_state 可能留著 t2i／i2i）照通用模型處理
#[test]
fn general_models_search_every_llm_root_and_never_pick_pe() {
    let base = std::env::temp_dir().join(format!("anima_pe_roots_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let own = base.join("own");
    let extra = base.join("extra").join("LLM9B");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(&extra).unwrap();
    std::fs::write(own.join("pe_t2i_heretic-Q4_K_M.gguf"), b"test").unwrap();
    std::fs::write(own.join("pe_i2i_heretic-Q4_K_M.gguf"), b"test").unwrap();
    std::fs::write(own.join("pe_i2i_heretic.mmproj-bf16.gguf"), b"test").unwrap();
    let mut c = Core::with_dirs(&base, &base, &own);
    let e = c.model_files("adult", None).unwrap_err().0;
    assert!(e.contains("安裝與修復") && e.contains("AI 改寫、生圖助手"), "{e}");
    assert!(c.model_files("t2i", None).is_err() && c.model_files("i2i", None).is_err());
    let fable = extra.join("Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-IQ3_M.gguf");
    std::fs::write(&fable, b"test").unwrap();
    std::fs::write(extra.join("Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf"), b"test").unwrap();
    c.model_dirs.push(base.join("extra"));
    assert_eq!(c.model_files("adult", None).unwrap().0, fable);
    assert_eq!(c.model_files("t2i", None).unwrap(), (fable.clone(), None));
    let (m, mm) = c.model_files("i2i", None).unwrap();
    assert_eq!(m, fable);
    assert_eq!(mm.unwrap(), extra.join("Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf"));
    assert!(c.available().get("t2i").is_none() && c.available()["adult"].is_string());
    std::fs::remove_dir_all(base).unwrap();
}

/// 2026-10-30 使用者：「把PE版的改寫模型在下一個版本直接砍掉…讓下一個更新的人，自動把舊模型真刪除，換新的上去。」
/// 要刪的：站找得到的官方 PE（不分大小寫、各種量化、看圖檔）；換好新 9B 才刪的：程式以前發的 Huihui 9B（模型＋看圖檔）。
/// 使用者自己放的別家模型、35B 不動
#[test]
fn retire_plan_finds_pe_and_old_huihui() {
    let base = std::env::temp_dir().join(format!("anima_pe_retire_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let own = base.join("own");
    let extra = base.join("extra").join("sub");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(&extra).unwrap();
    let put = |d: &Path, n: &str| std::fs::write(d.join(n), b"test").unwrap();
    let names = |v: &[PathBuf]| v.iter().map(|p| file_name(p)).collect::<Vec<_>>();
    let mut c = Core::with_dirs(&base, &base, &own);
    let p = c.retire_plan();
    assert!(p.pe.is_empty() && p.old.is_empty() && !p.has_fable && !p.had_llm);
    put(&own, "pe_t2i_heretic-Q4_K_M.gguf");
    put(&own, "pe_i2i_heretic.mmproj-bf16.gguf");
    put(&extra, "PE_I2I_HERETIC-Q6_K.gguf");
    put(&own, "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf");
    put(&own, "Huihui-Qwen3.5-9B-abliterated.mmproj-f16.gguf");
    put(&own, "Qwen3.6-35B-A3B-heretic.gguf");
    put(&own, "Qwen3.5-9B.mmproj-bf16.gguf");
    // 下載到一半的暫存檔（api_models 的 <檔名>.verify／.verify.part）也一起刪，不留幾 GB 的殘檔
    put(&own, "pe_t2i_heretic-Q4_K_M.gguf.verify");
    put(&extra, "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf.verify.part");
    c.model_dirs.push(base.join("extra"));
    let mut p = c.retire_plan();
    p.pe.sort_by_key(|x| file_name(x).to_lowercase());
    p.old.sort_by_key(|x| file_name(x).to_lowercase());
    assert_eq!(
        names(&p.pe),
        ["PE_I2I_HERETIC-Q6_K.gguf", "pe_i2i_heretic.mmproj-bf16.gguf", "pe_t2i_heretic-Q4_K_M.gguf", "pe_t2i_heretic-Q4_K_M.gguf.verify"]
    );
    assert_eq!(
        names(&p.old),
        [
            "Huihui-Qwen3.5-9B-abliterated.mmproj-f16.gguf",
            "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf",
            "Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf.verify.part"
        ]
    );
    assert!(!p.has_fable && p.had_llm);
    // 新 9B 下載到一半不算有
    put(&own, "Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-IQ3_M.gguf.verify.part");
    assert!(!c.retire_plan().has_fable);
    put(&own, "Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-IQ3_M.gguf");
    assert!(c.retire_plan().has_fable);
    // 只有 PE、沒有任何通用模型：也算用過改寫（要換上新的）
    let only = base.join("only");
    std::fs::create_dir_all(&only).unwrap();
    put(&only, "pe_t2i_heretic-Q4_K_M.gguf");
    let p = Core::with_dirs(&base, &base, &only).retire_plan();
    assert!(p.had_llm && !p.has_fable && p.old.is_empty());
    std::fs::remove_dir_all(base).unwrap();
}

/// 提示詞檔是 CRLF（git 在 Windows checkout）也讀成 \n，跟 Python 版一致（GitHub CI 抓到的）
#[test]
fn default_prompt_normalizes_crlf() {
    let base = std::env::temp_dir().join(format!("anima_pe_crlf_{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let (file, _) = task_info("caption").unwrap();
    std::fs::write(base.join(file), "line one\r\n\r\nline two\r\n").unwrap();
    let c = Core::with_dirs(&base, &base, &base);
    assert_eq!(c.default_prompt("caption").unwrap(), "line one\n\nline two");
    let _ = std::fs::remove_dir_all(&base);
}

/// 缺讀圖用的 mmproj：訊息要有下載網址、整理過的資料夾（沒有 ..）、按鈕名字；有了就不算缺。
/// 2026-12-12 起 9B 退場、安裝清單沒有它的看圖檔：只教放哪裡、不給按鈕；Qwen4、Qwen3.6 的 35B 有
#[test]
fn mmproj_missing_tells_where() {
    let base = std::env::temp_dir().join("anima_mmproj_test");
    let _ = std::fs::remove_dir_all(&base);
    let llm = base.join("models").join("LLM");
    std::fs::create_dir_all(&llm).unwrap();
    std::fs::create_dir_all(base.join("node").join("x")).unwrap();
    let q4 = "Qwen4-35B-A3B-abliterated-UD-IQ4_XS-00001-of-00002.gguf";
    std::fs::write(llm.join(q4), b"").unwrap();
    let models = base.join("node").join("x").join("..").join("..").join("models").join("LLM");
    let mut c = Core::with_dirs(&base.join("node"), &base.join("node"), &models);
    c.res = Some(crate::paths::default_res());
    let e = c.model_files("adult_vision@35b", None).unwrap_err().0;
    assert!(e.contains(MMPROJ_BUTTON) && e.contains("mmproj-Qwen4-35B-A3B-F16.gguf") && !e.contains(".."), "{e}");
    let (dest, url, size, sha) = c.mmproj_download(Some("35b")).unwrap().unwrap();
    assert_eq!(dest, models.join("mmproj-Qwen4-35B-A3B-F16.gguf"));
    assert!(url.ends_with("/mmproj-F16.gguf") && size > 500_000_000 && sha.is_some());
    // 放好以後就不缺了
    std::fs::write(llm.join("mmproj-Qwen4-35B-A3B-F16.gguf"), b"").unwrap();
    assert!(c.model_files("adult_vision@35b", None).unwrap().1.is_some());
    assert!(c.mmproj_download(Some("35b")).unwrap().is_none());
    // 舊 9B 缺看圖檔：清單沒有來源了，不給按鈕
    std::fs::write(llm.join("Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-Q4_K_M.gguf"), b"").unwrap();
    let e = c.model_files("adult_vision@9b", None).unwrap_err().0;
    assert!(!e.contains(MMPROJ_BUTTON) && !e.contains(".."), "{e}");
    // 只有 Qwen3.6 35B（選配包）：缺看圖檔時也給下載按鈕，存到 35B 主檔旁邊
    for n in [q4, "mmproj-Qwen4-35B-A3B-F16.gguf"] {
        std::fs::remove_file(llm.join(n)).unwrap();
    }
    std::fs::write(llm.join("Qwen3.6-35B-A3B-heretic.gguf"), b"").unwrap();
    let e = c.model_files("adult_vision@35b", None).unwrap_err().0;
    assert!(e.contains(MMPROJ_BUTTON) && e.contains("mmproj-Qwen3.6-35B"), "{e}");
    let (dest, url, _, sha) = c.mmproj_download(Some("35b")).unwrap().unwrap();
    assert!(dest.ends_with("mmproj-Qwen3.6-35B-A3B-uncensored-heretic-Native-MTP-Preserved-APEX-F16.gguf"), "{dest:?}");
    assert!(url.contains("SC117/") && sha.is_some(), "{url}");
    let _ = std::fs::remove_dir_all(&base);
}


#[test]
fn nested_json_unwrapped() {
    let raw = r#"{"rewritten_prompt": "{\"rewritten_prompt\": \"The image is a photo.\", \"wh_ratio\": \"2:3\"}", "wh_ratio": "2:3"}"#;
    assert_eq!(parse_output(raw, "t2i", "").unwrap().prompt, "The image is a photo.");
}

#[test]
fn anima_tags_cleanup() {
    // 2026-10-11 實測的幾種矛盾
    let p = "masterpiece, best quality, score_7, sensitive, 2girls, solo, 1girl, kissing, nipples, nipples, cowboy shot, full body, from side, from front, Two women kiss on a sofa.";
    assert_eq!(
        fix_anima_tags(p),
        "masterpiece, best quality, score_7, nsfw, 2girls, kissing, nipples, cowboy shot, from side, Two women kiss on a sofa."
    );
    let p = "masterpiece, score_7, nsfw, 1girl, 1boy, hetero, solo, sex, missionary, on back, on stomach, She lies on her back, sweating.";
    assert_eq!(
        fix_anima_tags(p),
        "masterpiece, score_7, explicit, 1girl, 1boy, hetero, sex, missionary, on back, She lies on her back, sweating."
    );
    // 沒問題的保持原樣（solo 只有一人時保留）
    let p = "masterpiece, best quality, score_7, safe, 1girl, solo, long hair, smile, upper body, She smiles, and the wind blows.";
    assert_eq!(fix_anima_tags(p), p);
    assert!(anima_has_sentences(p));
    let p = "masterpiece, score_8, sensitive, 3girls, heterochromia (if applicable, or distinct eye colors), ganyu (genshin impact), 跪姿, bikini, Three girls splash water.";
    assert_eq!(
        fix_anima_tags(p),
        "masterpiece, score_7, sensitive, 3girls, ganyu (genshin impact), bikini, Three girls splash water."
    );
    assert!(!anima_has_sentences("masterpiece, score_7, safe, 1girl, solo, beach, blue sky"));
}

#[test]
fn sentences_split_only_before_capitals() {
    assert_eq!(split_sentences("A b. C d. e f."), vec!["A b.", "C d. e f."]);
    assert_eq!(split_sentences(""), vec![""]);
}

#[test]
fn via_cache_parts_empty_by_default() {
    assert!(Via::default().cache_parts().is_empty(), "本機不套預設：快取鍵跟以前一樣");
    assert!(Via::default().is_default());
    let r = Remote { base: "https://api.deepseek.com/v1".into(), key: Some("k".into()), model: "m".into(), api: true, provider: "deepseek".into() };
    let v = Via { remote: Some(r), preset: Some(crate::brains::Preset::new_default("p")) };
    let parts = v.cache_parts();
    assert_eq!(parts[0], ("brain", json!("https://api.deepseek.com/v1|m")));
    assert_eq!(parts[1].0, "preset");
    assert!(!serde_json::to_string(&json!(parts.iter().map(|p| p.1.clone()).collect::<Vec<_>>())).unwrap().contains("\"k\""), "金鑰不進快取鍵");
    let mut p2 = crate::brains::Preset::new_default("p");
    p2.prefill = "x".into();
    let v2 = Via { remote: None, preset: Some(p2) };
    assert_ne!(v2.cache_parts()[0].1, parts[1].1, "預設內容不同，鍵不同");
}

#[test]
fn editable_has_translate_and_describe() {
    for id in ["translate", "director_describe"] {
        assert!(Service::EDITABLE.iter().any(|e| e.0 == id), "{id} 要能在設定頁改");
    }
    assert_eq!(crate::agent::default_text("translate"), Some(crate::agent::TRANSLATE_SYSTEM.trim()));
    assert!(crate::agent::TRANSLATE_SYSTEM.contains("formatted `N. translation`"));
}

#[test]
fn chat_url_keeps_vendor_versions() {
    assert_eq!(chat_url("http://127.0.0.1:8199"), "http://127.0.0.1:8199/v1/chat/completions");
    assert_eq!(chat_url("https://api.deepseek.com/v1/"), "https://api.deepseek.com/v1/chat/completions");
    assert_eq!(chat_url("https://open.bigmodel.cn/api/paas/v4"), "https://open.bigmodel.cn/api/paas/v4/chat/completions");
    assert_eq!(chat_url("https://x.ai/api/chat/completions"), "https://x.ai/api/chat/completions");
    assert_eq!(chat_url("https://vendor.com/api"), "https://vendor.com/api/v1/chat/completions");
    assert_eq!(chat_url("https://vendor.com/video"), "https://vendor.com/video/v1/chat/completions");
    // Gemini 的 OpenAI 相容接口：版本號在中間（/v1beta/openai），不能再補 /v1
    assert_eq!(chat_url("https://generativelanguage.googleapis.com/v1beta/openai"), "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions");
    assert_eq!(chat_url("https://dashscope.aliyuncs.com/compatible-mode/v1"), "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions");
}

#[tokio::test]
async fn remote_caption_needs_no_local_models() {
    let dir = Path::new("missing-model-directory");
    let core = Core::with_dirs(dir, dir, dir);
    assert!(rewrite_model_name(&core, "adult_vision").is_err());
    let remote = Remote { base: "https://example.invalid".into(), model: "vision".into(), key: None, api: true, provider: String::new() };
    VIA.scope(Arc::new(Via { remote: Some(remote), preset: None }), async {
        assert_eq!(rewrite_model_name(&core, "adult_vision").unwrap(), "");
        assert_eq!(via().unwrap().cache_parts()[0].1, "https://example.invalid|vision");
    }).await;
}

#[test]
fn rewrite_fallback_preserves_provider_options() {
    let host = "https://generativelanguage.googleapis.com/v1beta/openai";
    let mut b = json!({"model":"alias", "thinking":{}, "extra_body":{"google":{"custom":1},"other":2}});
    assert!(!crate::brains::add_gemini_settings(&mut b, "https://proxy.example/generativelanguage.googleapis.com", "custom"));
    assert!(crate::brains::add_gemini_settings(&mut b.clone(), "https://proxy.example", "gemini"));
    let mut added = crate::brains::add_gemini_settings(&mut b, host, "custom");
    assert!(added);
    assert!(api_400_fallback(&mut b, &mut added));
    assert!(b.get("thinking").is_none() && b.pointer("/extra_body/google/safety_settings").is_some());
    assert!(api_400_fallback(&mut b, &mut added));
    assert_eq!(b["extra_body"], json!({"google":{"custom":1},"other":2}));
    assert!(!api_400_fallback(&mut b, &mut added));
    b["extra_body"]["google"]["safety_settings"] = json!([]);
    let mut added = crate::brains::add_gemini_settings(&mut b, host, "custom");
    assert!(!api_400_fallback(&mut b, &mut added));
    assert_eq!(b["extra_body"]["google"]["safety_settings"], json!([]));
    let mut bare = json!({"model":"alias"});
    let mut added = crate::brains::add_gemini_settings(&mut bare, host, "custom");
    assert!(api_400_fallback(&mut bare, &mut added));
    assert!(bare.get("extra_body").is_none());
}

#[test]
fn rewrite_flag_requires_true() {
    for (flag, want) in [(json!(false), false), (json!("true"), false), (Value::Null, false), (json!(true), true)] {
        let mut b = json!({(crate::brains::REWRITE_FLAG):flag});
        assert_eq!(take_rewrite_flag(&mut b), want);
        assert_eq!(b, json!({}));
    }
}

#[tokio::test]
async fn refusal_backoff_stops_on_cancel() {
    let (tx, _rx) = mpsc::channel(1);
    let em = Emitter { tx, cancel: CancellationToken::new() };
    let wait = async { tokio::join!(em.wait_to_resend(), async { tokio::task::yield_now().await; em.cancel.cancel(); }).0 };
    assert!(matches!(tokio::time::timeout(Duration::from_secs(1), wait).await, Ok(Err(Fail::Cancelled))));
}

#[tokio::test]
async fn format_and_refusal_share_one_retry() {
    let mut sends = 0;
    for attempt in 0..2 {
        let (_, spent) = format_attempt(attempt, async {
            sends += 1;
            if claim_refusal_retry() { sends += 1; }
        }).await;
        if spent { break; }
    }
    assert_eq!(sends, 2);
    let (can_resend, _) = format_attempt(1, async { claim_refusal_retry() }).await;
    assert!(!can_resend);
}

#[test]
fn strata_effort_distinguishes_all_levels() {
    let mut r = Remote { base:"http://127.0.0.1:39141/v1".into(), model:"qwen4-35b-a3b".into(), provider:"custom".into(), key:None, api:true };
    for (level, budget) in [("off",None),("low",Some(1024)),("high",Some(3072))] {
        let mut b = api_body(&r.model, &json!([]), 0.7, 300, budget.is_some());
        api_effort(&r, &mut b, budget);
        assert_eq!(b["reasoning_effort"], level);
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], budget.is_some());
        assert_eq!(b["thinking_budget_tokens"], json!(budget));
        assert!(b.get("thinking").is_none());
    }
    r.base = "https://example.org/v1".into();
    let mut b = json!({});
    api_effort(&r, &mut b, Some(1024));
    assert_eq!(b, json!({}));
}

#[test]
fn api_body_only_standard_fields() {
    let b = api_body("m", &json!([]), 1.5, 2048, false);
    for k in ["seed", "top_k", "min_p", "logit_bias", "repeat_penalty", "chat_template_kwargs", "timings_per_token"] {
        assert!(b.get(k).is_none(), "{k}");
    }
    assert_eq!(b["temperature"], json!(1.0));
    assert_eq!(b["max_tokens"], json!(8192));
    assert_eq!(b["thinking"]["type"], "disabled");
    assert_eq!(api_body("m", &json!([]), 0.7, 2048, true)["thinking"]["type"], "enabled");
}

#[test]
fn caption_hint_unescapes_and_empty() {
    assert_eq!(caption_hint(&[]), "");
    let h = caption_hint(&["nipples".into(), " ".into(), r"hu tao \(genshin impact\)".into()]);
    assert!(h.ends_with("Tags: nipples, hu tao (genshin impact)"), "{h}");
}

#[test]
fn payload_seed_wraps_like_python() {
    // Python：-3 % 2**31 == 2147483645
    assert_eq!(
        payload(&json!([]), 1.0, -3, false, None, true)["seed"],
        json!(2147483645i64)
    );
}

/// 2026-10-30 官方 PE 拿掉了：文字一律通用模型，有圖或看圖寫說明一律通用讀圖模型，沒有退路
#[test]
fn rewrite_always_uses_the_general_model() {
    assert_eq!(rewrite_kind("t2i", false, false), "adult");
    assert_eq!(rewrite_kind("zh", false, false), "adult");
    assert_eq!(rewrite_kind("anima", false, false), "adult");
    assert_eq!(rewrite_kind("i2i", false, false), "adult_vision");
    assert_eq!(rewrite_kind("t2i", false, true), "adult_vision");
    assert_eq!(rewrite_kind("caption", true, true), "adult_vision");
}

#[test]
fn payload_sets_thinking_budget() {
    let b = with_think_budget(payload(&json!([]), 0.7, 1, true, Some(2000), true), Some(256));
    assert_eq!((b["thinking_budget_tokens"].clone(), b["chat_template_kwargs"]["enable_thinking"].clone()), (json!(256), json!(true)));
    let unlimited = with_think_budget(payload(&json!([]), 0.7, 1, true, Some(2000), true), Some(-1));
    assert!(unlimited.get("thinking_budget_tokens").is_none());
    let off = with_think_budget(payload(&json!([]), 0.7, 1, false, Some(2000), true), None);
    assert!(off.get("thinking_budget_tokens").is_none() && off["chat_template_kwargs"]["enable_thinking"] == json!(false));
}

#[test]
fn skill_rules_go_after_the_users_words() {
    assert_eq!((skill_guide("t2i", "moss"), skill_guide("t2i", "qwen21"), skill_guide("t2i", ""), skill_guide("anima", "")), (Some("moss"), Some("qwen"), None, Some("anima")));
    let mut m = json!({"role": "user", "content": "海邊"});
    append_text(&mut m, "RULES");
    assert_eq!(m["content"], "海邊\n\nRULES");
    let mut m = json!({"role": "user", "content": [{"type": "image_url"}, {"type": "text", "text": "改背景"}]});
    append_text(&mut m, "RULES");
    assert_eq!(m["content"][1]["text"], "改背景\n\nRULES");
    let mut m = json!({"role": "user", "content": [{"type": "image_url"}]});
    append_text(&mut m, "RULES");
    assert_eq!(m["content"][1], json!({"type": "text", "text": "RULES"}));
}

#[test]
fn looping_catches_a_model_copying_itself() {
    // 2026-10-28 擂台 9B 把整份提示詞一直重抄（節錄同樣的句型）
    let block = "1girl, 1boy, hetero, long hair, red hair, large breasts, kneeling, on knees, upright torso, hands on breasts, holding breasts, thighs, bed, center, left pillow, upper right, downlooking, sunlight, warm colors, ";
    let start = "{\"action\":\"generate\",\"prompt\":\"masterpiece, best quality, ";
    assert!(!looping(&format!("{start}{block}")));
    assert!(!looping(&format!("{start}{block}{block}")), "重複一次還不算");
    assert!(looping(&format!("{start}{block}{block}{block}")));
    // 短句一直循環、中文（多位元組）也抓得到，切點不會落在字中間
    assert!(looping(&"好的，我再想一下。".repeat(40)));
    assert!(looping(&format!("{}{}", "思考：", "等等，讓我重新確認構圖。".repeat(30))));
    // 正常的長提示詞：用詞會重複，但不會整段一樣
    let normal = (1..=40).map(|i| format!("detail number {i} of the scene, with its own lighting and color note")).collect::<Vec<_>>().join(", ");
    assert!(!looping(&normal));
    assert!(!looping(""));
}

/// 假的 llama-server 一直串流同一段：生圖站要自己斷線，不能等它寫到 max_tokens
#[tokio::test]
async fn chat_hangs_up_on_a_looping_model() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut req = vec![0u8; 65536];
        let _ = s.read(&mut req).await;
        s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n").await.unwrap();
        let line = format!("data: {}\n\n", json!({"choices": [{"delta": {"content": "1girl, 1boy, kneeling, paizuri, red hair, large breasts, bed, sunlight, "}}]}));
        let mut sent = 0;
        for _ in 0..3000 {
            if s.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            sent += 1;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        sent
    });
    let dir = std::env::temp_dir().join(format!("anima_pe_loop_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let hub = crate::hub::Hub::new();
    let db = Arc::new(crate::db::Db::open(&dir.join("t.db")).unwrap());
    let svc = Service::new(&dir, &dir, crate::comfy::Comfy::new("http://127.0.0.1:1", db, hub.clone()), &dir.join("settings.json"), hub, &dir);
    let (tx, mut rx) = mpsc::channel(8192);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let em = Emitter { tx, cancel: CancellationToken::new() };
    let Ok((content, _, _)) = svc.chat_at(&base, None, &json!({}), &em, false).await else { panic!("chat_at 失敗") };
    assert!(looping(&content), "停下來的時候已經在重複");
    assert!(content.len() < 2000, "最多多看一輪就要停：收了 {} 位元組", content.len());
    let sent = server.await.unwrap();
    assert!(sent < 3000, "斷線後假伺服器就寫不進去：寫了 {sent} 段");
}

#[test]
fn agent_payload_does_not_bias_tokens() {
    let messages = json!([{"role":"user", "content":"intimate, sensual, suggestive, implied"}]);
    for model in ["Qwen4-35B-A3B-UD-IQ4_XS.gguf", "remote-a3b", "custom"] {
        for think in [None, Some(256)] {
            let b = agent_payload(model, &messages, 0.7, 1, 2000, think);
            assert!(b.get("logit_bias").is_none(), "{model} {think:?}");
            assert_eq!(b["messages"], messages);
            assert_eq!(b["chat_template_kwargs"]["enable_thinking"], think.is_some());
        }
    }
}

#[test]
fn visible_text_keeps_exact_strings_without_enforcing_style_quotes() {
    let ask = "黑板上面清楚寫「今日特調」，下面寫「拿鐵 120」";
    assert_eq!(missing_visible_text("Chalk lettering reads \"今日特調\".", ask), vec!["拿鐵 120"]);
    assert!(missing_visible_text("Chalk lettering reads \"今日特調\" and \"拿鐵 120\".", ask).is_empty());
    assert_eq!(missing_visible_text("Today's special, latte 120", ask), vec!["今日特調", "拿鐵 120"]);
    assert!(missing_visible_text("A red dress.", "穿「紅色洋裝」的成年女性").is_empty());
    assert_eq!(missing_visible_text("Autumn books", "海報大標題「秋日書市」，下面「10月27日」"), vec!["秋日書市", "10月27日"]);
    assert_eq!(missing_visible_text("A sign", "The sign reads \"OPEN\""), vec!["OPEN"]);
}
#[cfg(test)]
mod fit_context_tests {
use super::fit_context;
use serde_json::json;

#[test]
fn vllm_max_tokens_shrinks_to_what_fits() {
    let mut b = json!({"max_tokens": 8192, "messages": [{"role": "user", "content": "hi"}]});
    let e = "llama-server 回應 400：{\"object\":\"error\",\"message\":\"This model's maximum context length is 16384 tokens. However, you requested 17000 tokens (8808 in the messages, 8192 in the completion).\"}";
    assert!(fit_context(&mut b, e));
    assert_eq!(b["max_tokens"], json!(16384 - 8808 - 64));
}

#[test]
fn preset_or_rejection_never_replaces_the_request_on_overflow() {
    for suffix in ["Rejected: invalid JSON", "開始輸出"] {
        let mut b = json!({"max_tokens": 512, "messages":[
            {"role":"system","content":"sys"}, {"role":"user","content":"The user says: 畫海港"},
            {"role":"assistant","content":"bad response"}, {"role":"user","content":suffix}
        ]});
        let original = b.clone();
        assert!(!fit_context(&mut b, "llama-server 回應 400：exceed_context_size"));
        assert_eq!(b, original);
    }
}

#[test]
fn context_error_keeps_every_message_and_image() {
    let img = json!({"type": "image_url", "image_url": {"url": "data:image/jpeg;base64,AA"}});
    let mut b = json!({"max_tokens": 4096, "messages": [
        {"role": "system", "content": "sys"},
        {"role": "user", "content": [{"type": "text", "text": "a"}, img.clone()]},
        {"role": "assistant", "content": "{}"},
        {"role": "user", "content": [{"type": "text", "text": "b"}, img.clone()]},
    ]});
    let e = "llama-server 回應 400：{\"error\":{\"code\":400,\"message\":\"the request exceeds the available context size, try increasing it\",\"type\":\"exceed_context_size_error\"}}";
    let original = b.clone();
    assert!(!fit_context(&mut b, e));
    assert_eq!(b, original);
}

#[test]
fn other_errors_are_left_alone() {
    let mut b = json!({"max_tokens": 8192, "messages": [{"role": "user", "content": "hi"}]});
    assert!(!fit_context(&mut b, "llama-server 回應 401：invalid api key"));
    assert!(!fit_context(&mut b, "llama-server 回應 500：context length exceeded"));
    assert!(!fit_context(&mut b, "連不到 llama-server：timeout"));
    assert_eq!(b["max_tokens"], json!(8192));
}
}
