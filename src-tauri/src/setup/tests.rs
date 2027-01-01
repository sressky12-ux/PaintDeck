use super::*;
#[cfg(windows)]
use super::comfy::{desktop_apps, desktop_main_in, inner_install, layout_with, nested_installs};
use super::sysenv::{AWAKE, lite_view};
use super::detect::{LEGACY_NOTES, aliases, call_with_timeout, each_until, model_label, rel_path, remember_alias, same_lora_elsewhere};
#[cfg(windows)]
use super::detect::{WALKING, find_installs_in};
use super::download::{bytes_overall, changed_msg, human_bytes, manual_hint, sha_mismatch_msg, speed_push, wrong_size_msg};
use super::install::pip_error;
#[cfg(windows)]
use super::install::{is_drive_root, unpack_dir_in};
use super::api::{cpu_after, plan_from};

/// Linux 的擺法（2026-11-07）：精靈自己組的（外層 python/bin/python3＋ComfyUI）、git clone＋venv、
/// site-packages 在 lib/python3.X、Python 檔名、反斜線的名字
#[cfg(not(windows))]
#[test]
fn linux_layouts() {
    let d = std::env::temp_dir().join(format!("anima_linux_layouts_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let touch = |p: PathBuf| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    };
    // 精靈組的：<位置>/python/bin/python3、<位置>/ComfyUI
    let ours = d.join("AnimaStudio").join("ComfyUI");
    touch(ours.join("python").join("bin").join("python3"));
    touch(ours.join("ComfyUI").join("main.py"));
    touch(ours.join("ComfyUI").join("nodes.py"));
    let l = comfy_layout_with(&ours, &PyOpt::default()).expect("精靈組的認得");
    assert_eq!((l.root.clone(), l.python.clone(), l.portable), (ours.join("ComfyUI"), ours.join("python").join("bin").join("python3"), false));
    assert!(comfy_install(&ours), "掃硬碟算一份安裝");
    assert_eq!(comfyui_dir(&ours), ours.join("ComfyUI"));
    // git clone＋venv
    let git = d.join("ComfyUI");
    touch(git.join("main.py"));
    touch(git.join("nodes.py"));
    touch(git.join("venv").join("bin").join("python"));
    let l = comfy_layout_with(&git, &PyOpt::default()).expect("clone 的認得");
    assert_eq!((l.root.clone(), l.python.clone()), (git.clone(), git.join("venv").join("bin").join("python")));
    // site-packages：好幾個 python3.X 時挑有 torch 的
    let venv = git.join("venv");
    std::fs::create_dir_all(venv.join("lib").join("python3.13").join("site-packages")).unwrap();
    std::fs::create_dir_all(venv.join("lib").join("python3.12").join("site-packages").join("torch")).unwrap();
    std::fs::create_dir_all(venv.join("lib").join("python3.12").join("site-packages").join("torch-2.9.1+cu128.dist-info")).unwrap();
    assert_eq!(gpu::site_packages(&l.python), Some(venv.join("lib").join("python3.12").join("site-packages")));
    assert_eq!(gpu::torch_build(&l.python).as_deref(), Some("cu128"));
    assert_eq!(gpu::torch_kind(&l.python), Some("cuda"));
    // 手動指定的 Python
    assert!(gpu::check_python("/nope/python.exe").unwrap_err().contains("python3"));
    assert!(gpu::check_python("/nope/python3").unwrap_err().contains("找不到"));
    assert!(gpu::check_python(&l.python.to_string_lossy()).is_ok());
    assert!(crate::paths::is_python_name("python3.12") && crate::paths::is_python_name("python") && !crate::paths::is_python_name("python3.x"));
    assert_eq!(crate::paths::exe("llama-server"), "llama-server");
    assert_eq!(crate::server::basename("..\\a.png"), "a.png");
    // 路徑要從 / 開始
    assert!(plan_from(&json!({"data_root": "/a", "comfy_dir": "/b"})).is_ok());
    assert!(plan_from(&json!({"data_root": "D:\\a", "comfy_dir": "/b"})).err().unwrap().contains("從 / 開始"));
    // tar.gz 解開（拿掉最上面一層）
    let src = d.join("src").join("top");
    touch(src.join("bin").join("x"));
    let tgz = d.join("t.tar.gz");
    assert!(std::process::Command::new("tar").arg("-czf").arg(&tgz).arg("-C").arg(d.join("src")).arg("top").status().unwrap().success());
    unpack_all(std::slice::from_ref(&tgz), &d.join("out")).unwrap();
    assert!(d.join("out").join("bin").join("x").is_file());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn install_key_is_encrypted_blank_preserves_and_invalid_input_never_echoes() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../待刪除")
        .join(format!("setup-key-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let file = root.join("data/settings.json");
    super::save_install_key(&root, &serde_json::json!({"civitai_key":"  TEST-ONLY-INSTALL-KEY  "})).unwrap();
    let mut current = crate::settings::load(&file);
    assert_eq!(crate::settings::civitai_key(&current), "TEST-ONLY-INSTALL-KEY");
    current.insert("negative".into(), serde_json::json!("keep my setting"));
    crate::settings::save(&file, &current).unwrap();
    let before = std::fs::read(&file).unwrap();
    super::save_install_key(&root, &serde_json::json!({"civitai_key":"  "})).unwrap();
    super::save_install_key(&root, &serde_json::json!({})).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), before);
    #[cfg(windows)] assert!(!String::from_utf8_lossy(&before).contains("TEST-ONLY-INSTALL-KEY"));
    let view = crate::settings::public_view(&crate::settings::load(&file));
    assert_eq!(view["has_civitai_key"], true);
    assert!(!view.to_string().contains("TEST-ONLY-INSTALL-KEY"));
    assert_eq!(view["negative"], "keep my setting");
    assert!(super::install_key(&serde_json::json!({"civitai_key":12})).is_err());
    let error = super::install_key(&serde_json::json!({"civitai_key":"TEST-ONLY\nKEY"})).unwrap_err();
    assert!(!error.contains("TEST-ONLY"));
}

#[test]
fn skip_backup_and_system_dirs() {
    for n in [
        "待刪除",
        "anima_ui_snapshots",
        "$Recycle.Bin",
        "Windows",
        "Program Files",
        "Anima生圖站_備份_20261009",
    ] {
        assert!(skip_dir(n), "{n}");
    }
    for n in ["AI", "anima_ui", "ComfyUI_windows_portable", "Games"] {
        assert!(!skip_dir(n), "{n}");
    }
}

/// 免安裝版、自己 clone 的（venv）、選到免安裝版裡面那層、只有 main.py 沒有 Python、隨便一個有 main.py 的專案
#[cfg(windows)] // 測的是 Windows 的擺法（python.exe、Scripts、Lib\site-packages）；Linux 的在 linux_layouts
#[test]
fn comfy_layouts() {
    let d = std::env::temp_dir().join(format!("anima_layout_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let touch = |p: PathBuf| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"").unwrap();
    };
    // 官方免安裝版
    let port = d.join("ComfyUI_windows_portable");
    touch(port.join("python_embeded").join("python.exe"));
    touch(port.join("ComfyUI").join("main.py"));
    touch(port.join("ComfyUI").join("nodes.py"));
    let l = comfy_layout(&port).unwrap();
    assert!(l.portable);
    assert_eq!(l.root, port.join("ComfyUI"));
    assert!(comfy_install(&port));
    // 選到裡面那層也認得
    let inner = comfy_layout(&port.join("ComfyUI")).unwrap();
    assert!(inner.portable && inner.root == port.join("ComfyUI"));
    // 自己 clone 的：D:\ComfyUI\main.py＋venv
    let git = d.join("ComfyUI");
    touch(git.join("main.py"));
    touch(git.join("nodes.py"));
    assert!(comfy_layout(&git).is_none());
    assert!(comfy_problem(&git).unwrap().contains("Python"));
    touch(git.join("venv").join("Scripts").join("python.exe"));
    let l = comfy_layout(&git).unwrap();
    assert!(!l.portable);
    assert_eq!(l.root, git);
    assert_eq!(l.python, git.join("venv").join("Scripts").join("python.exe"));
    let cfg = Config { data_root: d.join("data"), comfy_dir: git.clone() };
    assert_eq!(cfg.paths(&d).comfy_root, git);
    assert!(comfy_install(&git));
    // 上一層（d 裡面有個 ComfyUI）可以手動選，但掃硬碟時不算一份安裝（要繼續往下找）
    assert!(comfy_layout(&d).is_some());
    assert!(!comfy_install(&d));
    // 有 main.py、venv 但沒有 nodes.py：不是 ComfyUI
    let other = d.join("some_project");
    touch(other.join("main.py"));
    touch(other.join(".venv").join("Scripts").join("python.exe"));
    assert!(comfy_layout(&other).is_none());
    assert!(comfy_problem(&other).unwrap().contains("main.py"));
    let _ = std::fs::remove_dir_all(&d);
}

/// 2026-10-31 使用者：「不管更新了什麼，能上的就直接上」。開站時把程式附帶、已經裝進 ComfyUI 的東西換成新版：
/// AI 改寫節點、工作流程、附帶 LoRA、MOSS 補丁；不一樣的舊檔先搬到 待刪除\繪匣更新備份_<時間>\，沒裝過的不主動裝
#[test]
fn sync_bundled_updates_installed_parts() {
    let d = std::env::temp_dir().join(format!("anima_sync_bundled_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let write = |p: PathBuf, s: &str| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    };
    let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    let port = d.join("ComfyUI_windows_portable");
    let code = port.join("ComfyUI");
    write(crate::paths::python_paths(&port.join("python_embeded"), false).swap_remove(0), "");
    write(code.join("main.py"), "");
    write(code.join("comfyui_version.py"), "__version__ = \"0.38.0\"\n");
    write(code.join("nodes.py"), r#""type": (["stable_diffusion", "moss_image"], ),"#);
    write(code.join("comfy_extras").join("nodes_moss_image.py"), "# old patch\n");
    let node = code.join("custom_nodes").join(NODE);
    write(node.join("pe_core.py"), "# old node\n");
    write(node.join("bin").join("llama-server.exe"), "exe");
    let wf = code.join("user").join("default").join("workflows");
    write(wf.join("a.json"), "{\"old\":1}");
    let res = d.join("res").join("extras");
    write(res.join(NODE).join("pe_core.py"), "# new node\n");
    write(res.join(NODE).join("__init__.py"), "# init\n");
    write(res.join(NODE).join("__pycache__").join("pe_core.cpython-313.pyc"), "x");
    write(res.join("workflows").join("a.json"), "{\"new\":1}");
    write(res.join("workflows").join("b.json"), "{\"b\":1}");
    write(res.join("loras").join("l.safetensors"), "lora");
    write(res.join(MOSS_NODES).join("__init__.py"), "# moss nodes
");
    write(res.join("comfy_moss").join("comfy_extras").join("nodes_moss_image.py"), "class TextEncodeMOSSImageEdit(io.ComfyNode):");
    write(res.join("comfy_moss").join("說明.txt"), "readme");
    write(res.join(COMIC_NODES).join("__init__.py"), "# comic nodes
");
    // 舊站自訂內容、未安裝的節點/LoRA/工作流、Comfy 核心不得在開站被更動。
    assert!(sync_bundled(&port, &d.join("res")).is_empty());
    assert_eq!(read(node.join("pe_core.py")), "# old node\n");
    assert_eq!(read(wf.join("a.json")), "{\"old\":1}");
    assert!(!wf.join("b.json").exists());
    assert!(!code.join("custom_nodes").join(COMIC_NODES).exists());
    assert!(!code.join("custom_nodes").join(MOSS_NODES).exists());
    assert!(!code.join("models/loras/l.safetensors").exists());
    assert_eq!(moss_support(&port),MossSupport::Patchable);
    let backup=port.join("backup");
    let (_,_,protected)=managed::sync(&code,&res.join(NODE),&node,&backup,true,&Default::default()).unwrap();
    assert_eq!(protected,1);
    assert_eq!(read(node.join("pe_core.py")), "# old node\n");
    assert_eq!(read(node.join("__init__.py")), "# init\n");
    assert_eq!(read(node.join("bin").join("llama-server.exe")), "exe");
    assert!(!node.join("__pycache__").exists());
    // 更新經過確認的原版檔，保留修改檔；已備份舊版。
    write(res.join(NODE).join("__init__.py"), "# new init\n");
    assert_eq!(sync_bundled(&port, &d.join("res")),["AI 改寫節點"]);
    assert_eq!(read(node.join("__init__.py")), "# new init\n");
    assert_eq!(read(node.join("pe_core.py")), "# old node\n");
    assert!(files_under(&port.join("待刪除")).iter().any(|p|p.ends_with("__init__.py")));
    write(node.join("__init__.py"), "# local\n");
    assert!(sync_bundled(&port,&d.join("res")).is_empty());
    assert_eq!(read(node.join("__init__.py")), "# local\n");
    // 再開一次站：都一樣了，什麼都不做
    assert!(sync_bundled(&port, &d.join("res")).is_empty());
    // 沒裝過 AI 改寫節點：不主動裝
    std::fs::remove_dir_all(&node).unwrap();
    assert!(sync_bundled(&port, &d.join("res")).is_empty());
    assert!(!node.exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn comfy_release_matches_all_packages() {
    for (variant, legacy) in [("nvidia",false),("nvidia",true),("amd",false),("intel",false)] {
        let (url,size,hash)=comfy_package(variant,legacy);
        assert!(url.contains(&format!("/v{COMFY_VERSION}/")));
        assert!(size>1_000_000_000 && hash.len()==64 && hash.bytes().all(|b|b.is_ascii_hexdigit()));
    }
    assert!(COMFY_SRC_URL.ends_with(&format!("/v{COMFY_VERSION}.tar.gz")));
}

/// 只有官方免安裝版（python_embeded＋git）、版本比 COMFY_VERSION 舊的才由精靈升級
#[cfg(windows)] // 測的是 Windows 的擺法（python.exe、Scripts、Lib\site-packages）；Linux 的在 linux_layouts
#[test]
fn comfy_upgradable_only_old_portable_git() {
    let d = std::env::temp_dir().join(format!("anima_comfy_upgradable_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let write = |p: PathBuf, s: &str| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    };
    let port = d.join("ComfyUI_windows_portable");
    let code = port.join("ComfyUI");
    write(port.join("python_embeded").join("python.exe"), "");
    write(code.join("main.py"), "");
    write(code.join("comfyui_version.py"), "__version__ = \"0.38.0\"\n");
    assert!(!comfy_upgradable(&port), "沒有 .git 不能升級");
    std::fs::create_dir_all(code.join(".git")).unwrap();
    assert!(comfy_upgradable(&port));
    write(code.join("comfyui_version.py"), &format!("__version__ = \"{COMFY_VERSION}\"\n"));
    assert!(!comfy_upgradable(&port));
    write(code.join("comfyui_version.py"), "__version__ = \"0.43.0\"\n");
    assert!(comfy_upgradable(&port), "舊安裝缺 H3 圖片支援");
    write(code.join("comfyui_version.py"), "__version__ = \"0.46.2\"\n");
    assert!(comfy_upgradable(&port), "原本 0.46 系列可由精靈更新");
    write(code.join("comfyui_version.py"), "__version__ = \"99.0.0\"\n");
    assert!(!comfy_upgradable(&port), "比較新的不降版");
    let _ = std::fs::remove_dir_all(&d);
}

/// 2026-10-31 使用者：「如果檢測到同樣的個別lora則不重覆安裝那個各別的lora」。清單裡的 LoRA 在別的資料夾、別的檔名已經有
/// 一模一樣的（大小＋SHA256 都對）就不下載，記在模型資料夾的 anima_model_aliases.json，之後檢查也算有
#[test]
fn same_lora_elsewhere_counts_as_installed() {
    let d = std::env::temp_dir().join(format!("anima_lora_alias_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let models = d.join("ComfyUI").join("models");
    let write = |p: PathBuf, s: &str| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    };
    write(models.join("loras").join("civitai").join("my_style.safetensors"), "lora-a");
    write(models.join("loras").join("decoy.safetensors"), "lora-b"); // 一樣大、內容不同
    let sha = sha256_file(&models.join("loras").join("civitai").join("my_style.safetensors")).unwrap();
    let rel = "loras/moss/Excellent-Loras/风格/style.safetensors";
    let res = d.join("res");
    write(res.join("share").join("models_full.json"), &json!([{"path": rel, "size": 6, "sha256": sha, "url": "https://example.invalid/x"}]).to_string());
    assert_eq!(missing_models(&res, &models, "full", &[]).len(), 1);
    let index = crate::model_dirs::size_index(&models, &[], "loras");
    let mut cache = Default::default();
    let m = manifest(&res, "full").remove(0);
    let found = same_lora_elsewhere(&index, &mut cache, &m).expect("要找到改過名字的同一顆");
    assert!(found.ends_with("my_style.safetensors"), "{found:?}");
    remember_alias(&models, rel, &found).unwrap();
    assert!(missing_models(&res, &models, "full", &[]).is_empty());
    // 那顆被刪掉：又算缺
    std::fs::remove_file(&found).unwrap();
    assert_eq!(missing_models(&res, &models, "full", &[]).len(), 1);
    // 沒有 SHA256 的不猜
    let mut m2 = m.clone();
    m2.sha256 = None;
    assert!(same_lora_elsewhere(&index, &mut cache, &m2).is_none());
    let _ = std::fs::remove_dir_all(&d);
}

/// 2026-10-31 使用者：「要確保他們升級後都能很直接地簡單的，能享受到跟我一樣」。開站自動把 0.38 升到 COMFY_VERSION：
/// 先裝新版套件、成功才換程式。要真的 ComfyUI 程式複本（git）和它的 python，平常略過：
/// ANIMA_UPG_CODE=<0.38 的 ComfyUI 程式複本> ANIMA_UPG_PY=<python_embeded\python.exe> cargo test upgrade_comfy_code_real -- --ignored
#[test]
#[ignore]
fn upgrade_comfy_code_real() {
    let code = PathBuf::from(std::env::var("ANIMA_UPG_CODE").expect("ANIMA_UPG_CODE"));
    let py = PathBuf::from(std::env::var("ANIMA_UPG_PY").expect("ANIMA_UPG_PY"));
    let ver = |c: &Path| std::fs::read_to_string(c.join("comfyui_version.py")).unwrap_or_default();
    assert!(ver(&code).contains("0.38"), "要拿 0.38 的複本測");
    let backup = code.parent().unwrap().join("upg_backup");
    upgrade_comfy_code(&py, &code, &crate::paths::default_res(), &backup).unwrap();
    assert!(ver(&code).contains(COMFY_VERSION), "{}", ver(&code));
    assert!(std::fs::read_to_string(code.join("comfy_extras").join("nodes_moss_image.py")).unwrap().contains("MOSSImageControl"));
}

/// 生成頁缺 LoRA 一鍵下載（fetch_listed）也一樣：別的資料夾有同一顆就不下載，回那顆的位置，記成別名
#[test]
fn lora_elsewhere_for_fetch_listed() {
    let d = std::env::temp_dir().join(format!("anima_lora_elsewhere_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let models = d.join("models");
    let f = models.join("loras").join("my").join("deband_copy.safetensors");
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(&f, "deband").unwrap();
    let sha = sha256_file(&f).unwrap();
    let res = d.join("res");
    std::fs::create_dir_all(res.join("share")).unwrap();
    let rel = "loras/moss/Excellent-Loras/SFT伪影修复/fix.safetensors";
    std::fs::write(res.join("share").join("models_full.json"), json!([{"path": rel, "size": 6, "sha256": sha, "url": "https://example.invalid/x"},
        {"path": "text_encoders/t.safetensors", "size": 6, "sha256": sha, "url": "https://example.invalid/y"}]).to_string()).unwrap();
    assert_eq!(lora_elsewhere(&res, &models, &[], rel), Some(f.clone()));
    assert_eq!(aliases(&models).get(rel), Some(&f));
    // 只管 LoRA；清單沒有的不管
    assert!(lora_elsewhere(&res, &models, &[], "text_encoders/t.safetensors").is_none());
    assert!(lora_elsewhere(&res, &models, &[], "loras/none.safetensors").is_none());
    let _ = std::fs::remove_dir_all(&d);
}

/// 2026-10-31 使用者：「把每個LoRa都分別寫個備註…讓助手和各別的user一看就知道那個lora是幹啥用的」。
/// 開站時把程式附的 LoRA 備註併進資料庫：沒有的補上（使用者改過的不蓋）；同一顆放在別的資料夾，照檔名對上實際的名稱也補一份
#[test]
fn merge_lora_notes_fills_missing_only() {
    let d = std::env::temp_dir().join(format!("anima_lora_notes_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let write = |p: PathBuf, s: &str| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    };
    let res = d.join("res");
    write(res.join("share").join("lora設定.json"), &json!({"lora_meta": {
        "moss\\Excellent-Loras\\风格\\ink.safetensors": {"note": "【畫風】水墨", "triggers": ["ink"]},
        "mine.safetensors": {"note": "內建的說明"},
    }}).to_string());
    let loras = d.join("loras");
    write(loras.join("Excellent-Loras-for-MossImage").join("风格").join("ink.safetensors"), "x"); // 照 README 放在別的資料夾
    let db = Db::open(&d.join("anima.db")).unwrap();
    db.set_lora_meta("mine.safetensors", &json!({"note": "我自己改的"})).unwrap();
    let n = merge_lora_notes(&db, &res, std::slice::from_ref(&loras));
    let meta = db.lora_meta().unwrap();
    assert_eq!(n, 2, "{meta:?}");
    assert_eq!(meta["mine.safetensors"]["note"], "我自己改的");
    assert_eq!(meta["moss\\Excellent-Loras\\风格\\ink.safetensors"]["note"], "【畫風】水墨");
    assert_eq!(meta["Excellent-Loras-for-MossImage\\风格\\ink.safetensors"]["triggers"][0], "ink");
    assert_eq!(merge_lora_notes(&db, &res, std::slice::from_ref(&loras)), 0);
    // 程式附的備註改版了：使用者沒動過的跟著更新（AI 認識過加的欄位留著），使用者改過的不蓋
    let ink = "moss\\Excellent-Loras\\风格\\ink.safetensors";
    let mut m = db.lora_meta().unwrap()[ink].clone();
    m["agent"] = json!({"desc": "AI 寫的"});
    db.set_lora_meta(ink, &m).unwrap();
    write(res.join("share").join("lora設定.json"), &json!({"lora_meta": {
        ink: {"note": "【畫風】水墨（實測過）", "triggers": ["ink"]},
        "mine.safetensors": {"note": "內建的說明 v2"},
    }}).to_string());
    assert_eq!(merge_lora_notes(&db, &res, std::slice::from_ref(&loras)), 2, "ink 兩個名字都更新");
    let meta = db.lora_meta().unwrap();
    assert_eq!(meta[ink]["note"], "【畫風】水墨（實測過）");
    assert_eq!(meta[ink]["agent"]["desc"], "AI 寫的");
    assert_eq!(meta["Excellent-Loras-for-MossImage\\风格\\ink.safetensors"]["note"], "【畫風】水墨（實測過）");
    assert_eq!(meta["mine.safetensors"]["note"], "我自己改的");
    let mut m = meta[ink].clone();
    m["note"] = json!("使用者改的");
    db.set_lora_meta(ink, &m).unwrap();
    write(res.join("share").join("lora設定.json"), &json!({"lora_meta": {ink: {"note": "v3"}}}).to_string());
    merge_lora_notes(&db, &res, std::slice::from_ref(&loras));
    assert_eq!(db.lora_meta().unwrap()[ink]["note"], "使用者改的");
    // 26.1031.2 補進去的還沒有 bundle_sig：備註還是當時附的原文（LEGACY_NOTES）就當沒改過，照樣更新
    let old = "moss\\Excellent-Loras\\EDIT\\x.safetensors";
    db.set_lora_meta(old, &json!({"note": LEGACY_NOTES[0], "title": "舊"})).unwrap();
    write(res.join("share").join("lora設定.json"), &json!({"lora_meta": {old: {"note": "實測過的新備註", "title": "新"}}}).to_string());
    assert_eq!(merge_lora_notes(&db, &res, &[]), 1);
    assert_eq!(db.lora_meta().unwrap()[old]["note"], "實測過的新備註");
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
}

/// 生成頁缺 MOSS 加速／編輯 LoRA 時一鍵下載：只認安裝清單裡的檔（不收網頁給的網址）
#[test]
fn listed_file_only_knows_the_manifest() {
    let res = crate::paths::default_res();
    let (size, url, sha) = listed_file(&res, "loras/moss/moss_speed_dmd_lodestones.safetensors").unwrap();
    assert_eq!(size, 1189176800);
    assert!(url.starts_with("https://huggingface.co/") && sha.is_some());
    assert!(listed_file(&res, "loras/moss/moss_edit_chinoll.safetensors").is_some());
    assert!(listed_file(&res, "../evil.safetensors").is_none());
    assert!(listed_file(&res, "loras/nope.safetensors").is_none());
}

/// 2026-10-30 有人回報 MOSS 報「'moss_image' not in (list of length 29)」，精靈卻說已經有了：補丁蓋過之後 ComfyUI 更新
/// 把 nodes.py 換回官方版，沒被追蹤的 nodes_moss_image.py 還留著，以前看到它就當成有 MOSS。要看 nodes.py 的 CLIPLoader 有沒有 moss_image
#[test]
fn moss_support_reads_nodes_py() {
    let d = std::env::temp_dir().join(format!("anima_moss_support_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let write = |p: PathBuf, s: &str| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    };
    let port = d.join("ComfyUI_windows_portable");
    let code = port.join("ComfyUI");
    write(port.join("python_embeded").join("python.exe"), "");
    write(code.join("main.py"), "");
    write(code.join("comfyui_version.py"), "__version__ = \"0.38.0\"\n");
    let official = r#""type": (["stable_diffusion", "flux2", "yue2"], ),"#;
    write(code.join("nodes.py"), official);
    write(code.join("comfy_extras").join("nodes_moss_image.py"), "");
    assert_eq!(moss_support(&port), MossSupport::Patchable);
    write(code.join("nodes.py"), r#""type": (["stable_diffusion", "yue2", "flux3", "moss_image"], ),"#);
    // 2026-10-30 補丁加了 MOSS 編輯（TextEncodeMOSSImageEdit）：0.38 上舊版補丁要再蓋一次
    assert_eq!(moss_support(&port), MossSupport::Patchable);
    write(code.join("comfy_extras").join("nodes_moss_image.py"), "class TextEncodeMOSSImageEdit(io.ComfyNode):");
    assert_eq!(moss_support(&port), MossSupport::Ready);
    // 新版 ComfyUI 自己就有 MOSS（0.42 起）：不蓋補丁
    write(code.join("comfy_extras").join("nodes_moss_image.py"), "");
    write(code.join("comfyui_version.py"), "__version__ = \"0.42.1\"\n");
    assert_eq!(moss_support(&port), MossSupport::Ready);
    write(code.join("comfyui_version.py"), "__version__ = \"0.38.0\"\n");
    // 官方正式版到 0.40.0 都沒有 MOSS；補丁是 0.38.0 的，別版不能蓋
    write(code.join("nodes.py"), official);
    write(code.join("comfyui_version.py"), "__version__ = \"0.40.0\"\n");
    assert_eq!(moss_support(&port), MossSupport::Unsupported(Some("0.40.0".into())));
    let msg = moss_support(&port).problem().unwrap();
    assert!(msg.contains("0.40.0") && msg.contains("0.43.0") && msg.contains("安裝與修復"), "{msg}");
    assert!(MossSupport::Ready.problem().is_none() && MossSupport::Patchable.problem().is_none());
    let _ = std::fs::remove_dir_all(&d);
}

/// 2026-10-30 有人回報精靈第一步一直「超過 240 秒沒有回應」：找舊安裝要有時間上限，時間到就回傳找到的，沒掃完的硬碟另外列
#[cfg(windows)] // 測的是 Windows 的擺法（python.exe、Scripts、Lib\site-packages）；Linux 的在 linux_layouts
#[test]
fn find_installs_has_a_time_limit() {
    let d = std::env::temp_dir().join(format!("anima_find_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let touch = |p: PathBuf| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"").unwrap();
    };
    let (a, b) = (d.join("A"), d.join("B"));
    let port = a.join("AI").join("ComfyUI_windows_portable");
    touch(port.join("python_embeded").join("python.exe"));
    touch(port.join("ComfyUI").join("main.py"));
    touch(port.join("ComfyUI").join("nodes.py"));
    touch(b.join("x").join("anima_data").join("data").join("anima.db"));
    let roots = vec![a.clone(), b.clone()];
    let f = find_installs_in(&roots, Duration::from_secs(30));
    assert_eq!(f.comfy, vec![port]);
    assert_eq!(f.data, vec![b.join("x").join("anima_data")]);
    assert!(f.unfinished.is_empty());
    let t = Instant::now();
    let f = find_installs_in(&roots, Duration::ZERO);
    assert!(t.elapsed() < Duration::from_secs(5));
    assert_eq!(f.unfinished, roots);
    // 上一次放棄、執行緒還卡在那顆硬碟上：不再開新的執行緒，直接算沒掃完
    WALKING.lock().unwrap().push(b.clone());
    let f = find_installs_in(&roots, Duration::from_secs(30));
    WALKING.lock().unwrap().retain(|x| x != &b);
    assert_eq!(f.unfinished, vec![b.clone()]);
    assert!(f.data.is_empty() && f.comfy.len() == 1);
    let _ = std::fs::remove_dir_all(&d);
}

/// 時間到還沒回來的項目是 None，其他照順序回來
#[test]
fn each_until_drops_late_items() {
    let r = each_until(&[0u64, 3000], |ms| {
        std::thread::sleep(Duration::from_millis(ms));
        ms
    }, Instant::now() + Duration::from_millis(300));
    assert_eq!(r, vec![Some(0), None]);
}

/// 各家整合包、啟動器的擺法（照 2026-10-21 查到的資料夾結構做假的）：
/// （名字, 要建的檔, 使用者選的資料夾, main.py 那層, Python, 工作資料夾, 免安裝版?, 掃硬碟時算一份安裝?）
#[cfg(windows)] // 測的是 Windows 的擺法（python.exe、Scripts、Lib\site-packages）；Linux 的在 linux_layouts
#[test]
fn distro_layouts() {
    let d = std::env::temp_dir().join(format!("anima_distro_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let src = ["main.py", "nodes.py"];
    type Case<'a> = (&'a str, Vec<String>, &'a str, &'a str, &'a str, &'a str, bool, bool);
    let with = |pre: &str, py: &str| -> Vec<String> {
        let mut v: Vec<String> = src.iter().map(|f| format!("{pre}{f}")).collect();
        v.push(py.to_string());
        v
    };
    let cases: Vec<Case> = vec![
        ("秋葉 v1.6 以後", with("aki16/ComfyUI/", "aki16/python/python.exe"), "aki16", "aki16/ComfyUI", "aki16/python/python.exe", "aki16", false, true),
        ("秋葉 v1.5 以前（平的）", with("aki15/", "aki15/python/python.exe"), "aki15", "aki15", "aki15/python/python.exe", "aki15", false, true),
        ("Easy-Install", with("easy/ComfyUI/", "easy/python_embeded/python.exe"), "easy", "easy/ComfyUI", "easy/python_embeded/python.exe", "easy", true, true),
        ("Comfy Desktop 2.0", with("cd2/ComfyUI/", "cd2/standalone-env/python.exe"), "cd2", "cd2/ComfyUI", "cd2/standalone-env/python.exe", "cd2", false, true),
        ("StabilityMatrix", with("sm/Data/Packages/ComfyUI/", "sm/Data/Packages/ComfyUI/venv/Scripts/python.exe"), "sm/Data/Packages/ComfyUI", "sm/Data/Packages/ComfyUI", "sm/Data/Packages/ComfyUI/venv/Scripts/python.exe", "sm/Data/Packages/ComfyUI", false, true),
        ("Pinokio", with("pk/api/comfy.git/app/", "pk/api/comfy.git/app/env/Scripts/python.exe"), "pk/api/comfy.git/app", "pk/api/comfy.git/app", "pk/api/comfy.git/app/env/Scripts/python.exe", "pk/api/comfy.git/app", false, true),
        ("SwarmUI", with("sw/dlbackend/comfy/ComfyUI/", "sw/dlbackend/comfy/python_embeded/python.exe"), "sw/dlbackend/comfy", "sw/dlbackend/comfy/ComfyUI", "sw/dlbackend/comfy/python_embeded/python.exe", "sw/dlbackend/comfy", true, true),
        ("clone＋外層 venv", with("ov/ComfyUI/", "ov/.venv/Scripts/python.exe"), "ov", "ov/ComfyUI", "ov/.venv/Scripts/python.exe", "ov/ComfyUI", false, true),
    ];
    let p = |s: &str| d.join(s.replace('/', "\\"));
    for (name, files, pick, root, py, cwd, portable, install) in &cases {
        for f in files {
            std::fs::create_dir_all(p(f).parent().unwrap()).unwrap();
            std::fs::write(p(f), b"").unwrap();
        }
        let l = comfy_layout(&p(pick)).unwrap_or_else(|| panic!("{name}：認不出來"));
        assert_eq!(l.root, p(root), "{name}");
        assert_eq!(l.main, p(root).join("main.py"), "{name}");
        assert_eq!(l.python, p(py), "{name}");
        assert_eq!(l.cwd, p(cwd), "{name}");
        assert_eq!((l.portable, l.desktop), (*portable, false), "{name}");
        assert_eq!(comfy_install(&p(pick)), *install, "{name}");
    }
    // 掃硬碟時順便看的深處位置
    assert_eq!(inner_install(&p("pk")), Some(p("pk/api/comfy.git/app")));
    assert_eq!(inner_install(&p("sm")), Some(p("sm/Data/Packages/ComfyUI")));
    assert_eq!(inner_install(&p("sw")), Some(p("sw/dlbackend/comfy")));
    assert_eq!(inner_install(&p("aki16/python")), None);
    let nested = nested_installs(&p("pk"));
    assert!(nested.contains(&p("pk/api/comfy.git/app")));
    assert!(nested_installs(&p("sm")).contains(&p("sm/Data/Packages/ComfyUI")));
    assert!(nested_installs(&p("sw")).contains(&p("sw/dlbackend/comfy")));
    // 官方桌面版（舊版）：選的資料夾只有 .venv、models、custom_nodes，程式在 %LOCALAPPDATA%\Programs\ComfyUI
    let base = p("Documents/ComfyUI");
    std::fs::create_dir_all(base.join(".venv").join("Scripts")).unwrap();
    std::fs::write(base.join(".venv").join("Scripts").join("python.exe"), b"").unwrap();
    std::fs::create_dir_all(base.join("models")).unwrap();
    let local = p("Local");
    let main = local.join("Programs").join("ComfyUI").join("resources").join("ComfyUI").join("main.py");
    assert!(layout_with(&base, || desktop_main_in(&desktop_apps(&[local.join("Programs")])), &PyOpt::default()).is_none()); // 程式還沒裝
    std::fs::create_dir_all(main.parent().unwrap()).unwrap();
    std::fs::write(&main, b"").unwrap();
    let l = layout_with(&base, || desktop_main_in(&desktop_apps(&[local.join("Programs")])), &PyOpt::default()).unwrap();
    assert!(l.desktop && !l.portable);
    assert_eq!((l.root.clone(), l.main.clone(), l.cwd.clone()), (base.clone(), main, base.clone()));
    assert_eq!(comfyui_dir(&base), base);
    let _ = std::fs::remove_dir_all(&d);
}

/// 2026-10-30 LTX 退場：精靈找出以前「影片」包下載的三個 LTX 檔（ComfyUI 的 models＋外部模型資料夾），使用者按了才刪；
/// 名字不一樣的（使用者自己放的其他 LTX 檔）不碰
#[test]
fn ltx_leftovers_found_and_removed() {
    let root = std::env::temp_dir().join(format!("anima_ltx_left_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let models = root.join("models");
    let ext = root.join("ext_ckpt");
    for (dir, name) in [(models.join("text_encoders"), "gemma-3-12b-it-ablit-norms-biproj-fp8mixed.safetensors"),
                        (models.join("latent_upscale_models"), "ltx-2.3-spatial-upscaler-x2-1.1.safetensors"),
                        (ext.clone(), "10Eros_v1.5_DMD_INT8_checkpoint.safetensors"),
                        (models.join("checkpoints"), "ltx-2.3-my-own.safetensors")] {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), b"1234").unwrap();
    }
    let extra = vec![crate::model_dirs::Dir { kind: "checkpoints".into(), path: ext.clone(), source: "manual".into(), added: String::new() }];
    let mut found: Vec<String> = ltx_leftovers(&models, &extra).into_iter().map(|f| f.0.file_name().unwrap().to_string_lossy().to_string()).collect();
    found.sort();
    assert_eq!(found, ["10Eros_v1.5_DMD_INT8_checkpoint.safetensors", "gemma-3-12b-it-ablit-norms-biproj-fp8mixed.safetensors", "ltx-2.3-spatial-upscaler-x2-1.1.safetensors"]);
    let (freed, fails) = remove_ltx(&ltx_leftovers(&models, &extra));
    assert_eq!((freed, fails.len()), (12, 0));
    assert!(ltx_leftovers(&models, &extra).is_empty());
    assert!(models.join("checkpoints").join("ltx-2.3-my-own.safetensors").is_file(), "使用者自己的檔不能刪");
    // 2026-12-12 舊 9B：LLM 資料夾＋外部 LLM 資料夾，只認清單上的名字，Qwen4／Embedding 不碰
    let llm = models.join("LLM");
    let ext_llm = root.join("ext_llm");
    for (dir, name) in [(llm.clone(), "Qwen3.5-9B-The-Defiant-Fable-Uncnr-Heretic-NEO-MAX-IQ3_M.gguf"),
                        (ext_llm.clone(), "Qwen3.5-9B-Defiant-Fable-mmproj-F16.gguf"),
                        (llm.clone(), "Qwen4-35B-A3B-abliterated-UD-IQ4_XS-00001-of-00002.gguf"),
                        (llm.clone(), "Qwen3-Embedding-0.6B-Q8_0.gguf")] {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), b"12").unwrap();
    }
    let extra = vec![crate::model_dirs::Dir { kind: "LLM".into(), path: ext_llm, source: "manual".into(), added: String::new() }];
    let nine = leftovers(NINE_B_LEFTOVERS, &models, &extra);
    assert_eq!(nine.len(), 2, "{nine:?}");
    assert_eq!(remove_ltx(&nine), (4, vec![]));
    assert!(llm.join("Qwen4-35B-A3B-abliterated-UD-IQ4_XS-00001-of-00002.gguf").is_file() && llm.join("Qwen3-Embedding-0.6B-Q8_0.gguf").is_file());
    std::fs::remove_dir_all(&root).unwrap();
}

/// 功能包：完整版每個檔都有歸包；models_basic.json 跟 BASIC_PACKS 一致；舊的 models 參數照樣能用
/// Codex 4070 版的兩個舊節點：新的 paintdeck_tela 放好才搬，搬到備份（不刪），沒有就不動
#[test]
fn retired_tela_nodes_move_aside(){
    let tmp=tempfile::tempdir().unwrap();
    let nodes=tmp.path().join("custom_nodes");
    let bak=tmp.path().join("bak");
    for n in RETIRED_NODES{ std::fs::create_dir_all(nodes.join(n)).unwrap(); std::fs::write(nodes.join(n).join("__init__.py"),"x").unwrap(); }
    assert!(retire_nodes(&nodes,&bak).is_empty(),"新的還沒放好不能搬");
    assert!(nodes.join(RETIRED_NODES[0]).is_dir());
    std::fs::create_dir_all(nodes.join(TELA_PAINTDECK)).unwrap();
    std::fs::write(nodes.join(TELA_PAINTDECK).join("__init__.py"),"x").unwrap();
    assert_eq!(retire_nodes(&nodes,&bak),RETIRED_NODES.to_vec());
    for n in RETIRED_NODES{
        assert!(!nodes.join(n).exists());
        assert_eq!(std::fs::read_to_string(bak.join("custom_nodes").join(n).join("__init__.py")).unwrap(),"x");
    }
    assert!(retire_nodes(&nodes,&bak).is_empty());
}
#[test]
fn bundled_nodes_install_in_empty_root(){
    let tmp=tempfile::tempdir().unwrap();
    let res=Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources/extras");
    for &(_,_,folder) in BUNDLED_NODES{
        let target=tmp.path().join("custom_nodes").join(folder);
        let src=res.join(folder);
        assert!(src.join("__init__.py").is_file(),"{folder}");
        let copy=||overlay(&src,&target,&tmp.path().join("backup"),true,|f|f.extension().is_some_and(|e|e=="py")).unwrap();
        assert!(copy().0>0);
        assert!(target.join("__init__.py").is_file());
        assert_eq!(copy().0,0);
    }
}
#[test]
fn starter_manifests() {
    let res = Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources");
    let files = manifest(&res, "full");
    for (id, count) in [("lite_anima",11), ("lite_krea",3), ("lite_qwen",4), ("lite_moss4",8), ("lite_moss9",7), ("moss_4b",2), ("moss_v4",4), ("moss_cut",1), ("h3_hq",1), ("lite_h3",4), ("lite_h3image",3), ("joy",2)] {
        assert_eq!(packs_from(&json!({"packs":[id]})).unwrap(), [id]);
        let picked: Vec<_> = files.iter().filter(|m| in_pack(&m.rel,id)).collect();
        assert_eq!(picked.len(), count, "{id}");
        assert!(picked.iter().all(|m| m.url.is_some() && m.sha256.is_some()), "{id}");
    }
    for pack in ["moss","lite_moss4","lite_moss9"] {
        assert!(in_pack("geometry_estimation/depth_anything_3_mono_large.safetensors",pack));
        assert!(!in_pack("snapref_moss/snapref_moss_v4_fp8.safetensors",pack));
        assert!(!in_pack("snapref_moss/snapref_moss_v1_pre1_fp8.safetensors",pack));
    }
    for rel in ["snapref_moss/snapref_moss_v4_fp8.safetensors","diffusion_models/moss_image_base_int8_convrot.safetensors","vae/flux2-vae.safetensors","text_encoders/qwen3.5_9b_w4a8_gptq.safetensors"] {
        assert!(in_pack(rel,"moss_v4"));
    }
    assert!(!in_pack("text_encoders/qwen3.5_9b_w4a8_gptq.safetensors","lite_moss4"));
}


/// 清單：Civitai 網址一定指定 fileId（同一個版本可能有好幾個檔，不指定會拿到「預設」那個，作者換預設就對不上大小，
/// 2026-10-22 ZodaPlus 出過事）；有下載來源的都附 SHA256；AI 改寫的 9B 有讀圖用的 mmproj（生圖助手、導演台看圖要）
#[test]
fn manifest_pins_and_hashes() {
    let res = crate::paths::default_res();
    let civ = regex::Regex::new(r"^https://civitai\.com/api/download/models/\d+\?fileId=\d+$").unwrap();
    for which in ["basic", "full"] {
        for m in manifest(&res, which) {
            let Some(u) = m.url.as_deref() else { continue };
            if u.contains("civitai.com") {
                assert!(civ.is_match(u), "沒指定 fileId：{u}");
            }
            assert!(m.sha256.is_some(), "沒有 SHA256：{}", m.rel);
        }
    }
    // 2026-12-12 起預設改 Qwen4 35B（9B 退場、清單沒有它的看圖檔了）；Qwen4 的看圖檔在 HF 上叫 mmproj-F16.gguf，存檔時用清單裡的名字
    assert!(mmproj_source(&res, "qwen3.5").is_none());
    let (name, size, url, sha) = mmproj_source(&res, "qwen4").expect("Qwen4 的 mmproj");
    assert_eq!(name, "mmproj-Qwen4-35B-A3B-F16.gguf");
    assert!(size > 500_000_000 && url.contains("/resolve/") && url.ends_with("/mmproj-F16.gguf") && sha.is_some());
    assert_eq!(pack_of(&format!("LLM/{name}")), "pe");
    // 2026-10-29 起 35B 是選配包，它的看圖檔也在清單裡：有 35B 主檔、缺 mmproj 時可以自動補
    let (name, _, url, sha) = mmproj_source(&res, "qwen3.6").expect("35B 的 mmproj");
    assert!(name.starts_with("mmproj-Qwen3.6-35B") && url.ends_with(&name) && sha.is_some());
    assert_eq!(pack_of(&format!("LLM/{name}")), "pe_35b");
    let d = std::env::temp_dir().join("anima_sha_test.bin");
    std::fs::write(&d, b"abc").unwrap();
    assert_eq!(sha256_file(&d).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    let _ = std::fs::remove_file(&d);
    let m = changed_msg(Path::new("D:/m/loras/zodaplus_v2_anima.safetensors.part"), 34798680, 34803536);
    assert!(m.contains("「zodaplus_v2_anima.safetensors」") && m.contains("34798680") && m.contains("重試"), "{m}");
    assert!(sha_mismatch_msg(Path::new(r"D:\m\x.gguf"), "https://huggingface.co/x").contains("huggingface.co"));
}

/// 升級前曾接受過的新大小不能代替新清單的指紋。
#[test]
fn old_adoption_record_cannot_bypass_manifest() {
    let res = crate::paths::default_res();
    // 拿清單裡最小的檔來測（測試要寫一個差不多大的假檔）；公開版沒有收藏 LoRA，不能指定 ZodaPlus
    let zoda = manifest(&res, "full").into_iter().filter(|m| m.size > 10_000).min_by_key(|m| m.size).expect("清單有檔");
    let models = std::env::temp_dir().join(format!("anima_adopt_test_{}", std::process::id()));
    let f = rel_path(&models, &zoda.rel);
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    let newer = zoda.size - 4856;
    std::fs::write(&f, vec![0u8; newer as usize]).unwrap();
    let missing = |m: &Path| missing_models(&res, m, "full", &[]).iter().any(|x| x.rel == zoda.rel);
    assert!(missing(&models), "大小跟清單不同、又沒記過新版：缺");
    std::fs::write(models.join("anima_model_versions.json"),
        json!({(&zoda.rel):{"size":newer}}).to_string()).unwrap();
    assert!(missing(&models), "舊紀錄不能放行不同大小的模型");
    std::fs::write(&f, vec![0u8; 10]).unwrap();
    assert!(missing(&models), "兩個大小都不對：缺");
    let _ = std::fs::remove_dir_all(&models);
}

/// 「用 CPU 跑」：沒有能用的顯示卡才加；沿用老手的 ZLUDA／DirectML 版不自動加（以前留下的也清掉），自己選的照選；
/// N 卡、A 卡不加，設定頁自己勾的不偷改
#[test]
fn cpu_flag() {
    let auto_cpu = gpu::auto_plan(&[], true);
    let manual_cpu = gpu::plan_for("cpu", "", &[], true);
    let nv = vec![json!({"vendor": "nvidia", "name": "NVIDIA GeForce RTX 3070", "vram_mb": 8192})];
    let nv_auto = gpu::auto_plan(&nv, true);
    // 這次要下載 ComfyUI：照版本
    assert!(cpu_after(false, &auto_cpu, None, true));
    assert!(!cpu_after(true, &nv_auto, None, true));
    assert!(!cpu_after(false, &gpu::plan_for("amd", "gfx1031", &[], false), None, true));
    // 沿用現成的、沒有能用的顯示卡
    assert!(cpu_after(false, &auto_cpu, Some("cuda"), false));
    assert!(!cpu_after(false, &auto_cpu, Some("zluda"), false) && !cpu_after(true, &auto_cpu, Some("directml"), false));
    assert!(cpu_after(false, &manual_cpu, Some("zluda"), false));
    // 「用我自己的 ComfyUI」（RX 580 這類）選了 ZLUDA 版：以前裝 CPU 版留下的 --cpu 清掉
    let own_old = gpu::plan_for("own", "", &[], true);
    assert!(!cpu_after(true, &own_old, Some("zluda"), false));
    // N 卡沿用現成的：設定頁勾了就照勾，沒勾就不加
    assert!(cpu_after(true, &nv_auto, Some("cuda"), false));
    assert!(!cpu_after(false, &nv_auto, Some("cuda"), false));
    // 偵測失敗：不動
    assert!(cpu_after(true, &gpu::auto_plan(&[], false), Some("cuda"), false));
}

/// pip 失敗的白話原因（照 2026-10-21 實際跑出來的輸出）：連不上時最後也會印「No matching distribution」，不能說成 AMD 沒有這個版本
#[test]
fn pip_errors() {
    let net = "Looking in indexes: https://stable.repo.amd.com/rocm/whl-next/\n\
        WARNING: Retrying (Retry(total=0, connect=None, read=None, redirect=None, status=None)) after connection broken by 'NewConnectionError(\"HTTPSConnection(host='127.0.0.1', port=9): Failed to establish a new connection: [WinError 10061] 無法連線，因為目標電腦拒絕連線。\")': /rocm/whl-next/torch/\n\
        ERROR: Could not find a version that satisfies the requirement torch==2.13.0+rocm10.0.0 (from versions: none)\n\
        ERROR: No matching distribution found for torch==2.13.0+rocm10.0.0";
    let e = pip_error(net);
    assert!(e.starts_with("連不到 AMD 的套件庫") && e.contains("WinError 10061"), "{e}");
    let gone = "Looking in indexes: https://stable.repo.amd.com/rocm/whl-next/\n\
        ERROR: Could not find a version that satisfies the requirement torch==2.13.0+rocm10.0.0 (from versions: 2.13.0+rocm10.1.0, 2.14.0+rocm10.1.0)\n\
        ERROR: No matching distribution found for torch==2.13.0+rocm10.0.0";
    let e = pip_error(gone);
    assert!(e.starts_with("AMD 的套件庫上找不到") && e.ends_with("No matching distribution found for torch==2.13.0+rocm10.0.0"), "{e}");
    assert!(pip_error("ERROR: Could not install packages due to an OSError: [WinError 32] 程序無法存取檔案").starts_with("檔案被占用"));
    assert!(pip_error("ERROR: Could not install packages due to an OSError: [Errno 28] No space left on device").starts_with("硬碟空間不夠"));
    assert_eq!(pip_error(""), "pip 執行失敗");
}

/// 這台電腦（開發機）裝了 VC++；結束代碼的解讀
#[test]
fn vcredist_codes() {
    assert_eq!(vcredist_result(0), Ok(false));
    assert_eq!(vcredist_result(1638), Ok(false));
    assert_eq!(vcredist_result(3010), Ok(true));
    assert!(vcredist_result(1602).unwrap_err().contains("取消"));
    assert!(vcredist_result(1223).unwrap_err().contains("取消"));
    assert!(vcredist_result(1603).unwrap_err().contains("1603"));
    if let Some(v) = vcredist_version() {
        assert!(v.0 == 14, "{v:?}");
    }
}

#[cfg(windows)] // 用 D:\ 這種 Windows 路徑（Linux 不算絕對路徑、沒有磁碟根目錄）
#[test]
fn plan_needs_absolute_paths() {
    assert!(plan_from(&json!({"data_root": "anima", "comfy_dir": "C:\\x"})).is_err());
    assert!(plan_from(&json!({"data_root": "", "comfy_dir": "C:\\x"})).is_err());
    assert!(plan_from(&json!({"data_root": "D:\\a", "comfy_dir": "D:\\b"})).is_ok());
}

#[cfg(windows)] // 用 D:\ 這種 Windows 路徑（Linux 不算絕對路徑、沒有磁碟根目錄）
#[test]
fn config_roundtrip() {
    let dir = std::env::temp_dir().join(format!("anima_cfg_test_{}", std::process::id()));
    let p = dir.join("config.json");
    let c = Config {
        data_root: "D:\\資料\\anima".into(),
        comfy_dir: "D:\\ComfyUI_windows_portable".into(),
    };
    c.save(&p).unwrap();
    assert_eq!(Config::load(&p), Some(c));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 路徑填錯的訊息講白話（不露出 data_root、comfy_dir 欄位名）
#[cfg(windows)] // 用 D:\ 這種 Windows 路徑（Linux 不算絕對路徑、沒有磁碟根目錄）
#[test]
fn plan_error_is_plain() {
    let e = plan_from(&json!({"data_root": "anima", "comfy_dir": "C:\\x"})).err().unwrap();
    assert!(e.contains("資料資料夾") && !e.contains("data_root"), "{e}");
    let e = plan_from(&json!({"data_root": "D:\\a", "comfy_dir": "rel"})).err().unwrap();
    assert!(e.contains("ComfyUI 資料夾") && !e.contains("comfy_dir"), "{e}");
}

fn item(status: &str, done: u64, total: u64, unit: Option<&str>) -> Map<String, Value> {
    let mut m = json!({"key": "k", "label": "l", "status": status, "done": done, "total": total}).as_object().cloned().unwrap();
    if let Some(u) = unit {
        m.insert("unit".into(), json!(u));
    }
    m
}

/// 總進度：完成的算滿、進行中照目前、已經有了的和解壓縮（%）不算、超過總大小的壓回總大小
#[test]
fn overall_bytes() {
    let items = vec![
        item("done", 5, 100, None),
        item("run", 30, 200, None),
        item("wait", 0, 50, None),
        item("skip", 0, 999, None),
        item("run", 40, 100, Some("%")),
        item("run", 5, 0, None),
        item("error", 500, 100, None),
    ];
    assert_eq!(bytes_overall(&items), (450, 100 + 30 + 100));
    assert_eq!(bytes_overall(&[]), (0, 0));
}

/// 速度：看最近 20 秒；不到 1 秒的紀錄不算；舊的紀錄會被丟掉
#[test]
fn speed_window() {
    let t0 = Instant::now();
    let mut s = std::collections::VecDeque::new();
    assert_eq!(speed_push(&mut s, t0, 0), 0.0);
    assert_eq!(speed_push(&mut s, t0 + Duration::from_millis(500), 1000), 0.0);
    let v = speed_push(&mut s, t0 + Duration::from_secs(10), 10_000_000);
    assert!((v - 1_000_000.0).abs() < 1.0, "{v}");
    // 30 秒後：10 秒以前的紀錄被丟掉，只看最近的區間
    let v = speed_push(&mut s, t0 + Duration::from_secs(30), 30_000_000);
    assert!((v - 1_000_000.0).abs() < 1.0, "{v}");
    // 沒有新資料：速度 0
    assert_eq!(speed_push(&mut s, t0 + Duration::from_secs(60), 30_000_000), 0.0);
}

/// 進度頁的模型名字：不露出資料夾路徑；LoRA 用清單裡的名字；全部清單的檔都有名字
#[test]
fn model_labels() {
    let mf = |rel: &str, note: Option<&str>| ModelFile { rel: rel.into(), size: 1, url: None, note: note.map(str::to_string), sha256: None };
    assert_eq!(model_label(&mf("diffusion_models/anima-aesthetic-v1.1.safetensors", None)), "Anima 動漫・主模型：anima-aesthetic-v1.1.safetensors");
    assert!(model_label(&mf("text_encoders/qwen3vl_8b_w4a8.safetensors", None)).starts_with("Qwen 2.1 編輯・文字編碼器："));
    assert_eq!(
        model_label(&mf("loras/anima-base-1-flat-color-v3.safetensors", Some("Flat Color - Style"))),
        "Anima 常用 LoRA・LoRA：Flat Color - Style （anima-base-1-flat-color-v3.safetensors）"
    );
    assert!(model_label(&mf("loras/qwen21/x.safetensors", None)).ends_with("：x.safetensors"));
    let res = crate::paths::default_res();
    for m in manifest(&res, "full") {
        let l = model_label(&m);
        let dir = m.rel.rsplit_once('/').map(|x| x.0).unwrap_or("");
        assert!(!l.contains(&format!("{dir}/")) && !l.contains("_models") && !l.starts_with("其他"), "{l}");
    }
}

/// 清單裡 Hugging Face 的網址都固定在 commit（40 位十六進位），不用會跟著上游換的 main；鏡像換網址後 sha 還在
#[test]
fn manifest_urls_pinned() {
    let res = crate::paths::default_res();
    let re = regex::Regex::new(r"^https://huggingface\.co/[^/]+/[^/]+/resolve/[0-9a-f]{40}/.+").unwrap();
    let mut n = 0;
    for which in ["basic", "full"] {
        for m in manifest(&res, which) {
            if let Some(u) = m.url.as_deref().filter(|u| u.contains("huggingface.co")) {
                assert!(re.is_match(u), "沒固定 commit：{u}");
                n += 1;
            }
        }
    }
    assert!(n > 20);
    assert!(TAGGER.contains("/resolve/") && !TAGGER.contains("/resolve/main"));
    let c = crate::net::candidates(&format!("{TAGGER}model.onnx"));
    assert_eq!(c[0], format!("{TAGGER}model.onnx"));
    assert_eq!(c[1], format!("{TAGGER}model.onnx").replacen("huggingface.co", "hf-mirror.com", 1));
}

/// 檔案大小不對、GitHub 失敗的說明：講清楚是哪個檔、放哪裡
#[test]
fn download_messages() {
    let dest = PathBuf::from(r"D:\AnimaStudio\_anima_dl\ComfyUI_windows_portable_nvidia.7z");
    let gh = "https://github.com/Comfy-Org/ComfyUI/releases/download/v0.38.0/ComfyUI_windows_portable_nvidia.7z";
    let h = manual_hint(gh, &dest, Some(1_994_326_521)).unwrap();
    assert!(h.contains(r"D:\AnimaStudio\_anima_dl") && h.contains("ComfyUI_windows_portable_nvidia.7z") && h.contains("1994326521") && h.contains("重試"), "{h}");
    assert!(manual_hint("https://huggingface.co/a/b/resolve/main/x", &dest, None).is_none());
    assert!(manual_hint("https://civitai.com/api/download/models/1", &dest, None).is_none());
    let w = wrong_size_msg(&dest, 100, 1_994_326_521);
    assert!(w.contains("ComfyUI_windows_portable_nvidia.7z") && w.contains(r"D:\AnimaStudio\_anima_dl") && w.contains("刪掉") && w.contains("重試") && !w.contains("移走"), "{w}");
    assert_eq!(human_bytes(512), "512 位元組");
    assert_eq!(human_bytes(1_994_326_521), "1.9 GB");
}

/// 低配判斷：顯存 8GB 以下或記憶體 16GB 以下；記憶體不到 15GB 另外提醒；不知道就不算低
#[test]
fn lite_spec() {
    const G: u64 = 1 << 30;
    let gpu = |mb: i64| vec![json!({"vendor": "nvidia", "vram_mb": mb})];
    let v = lite_view(&gpu(8192), Some(32 * G));
    assert_eq!((v["low_vram"].as_bool(), v["low_ram"].as_bool(), v["lite"].as_bool()), (Some(true), Some(false), Some(true)));
    let v = lite_view(&gpu(12288), Some(16 * G));
    assert_eq!((v["low_vram"].as_bool(), v["low_ram"].as_bool(), v["tiny_ram"].as_bool()), (Some(false), Some(true), Some(false)));
    let v = lite_view(&gpu(24576), Some(32 * G));
    assert_eq!(v["lite"].as_bool(), Some(false));
    let v = lite_view(&gpu(12288), Some(8 * G));
    assert_eq!(v["tiny_ram"].as_bool(), Some(true));
    // N 卡加內顯：看最大的
    let both = vec![json!({"vram_mb": 512}), json!({"vram_mb": 16384})];
    assert_eq!(lite_view(&both, Some(32 * G))["lite"].as_bool(), Some(false));
    // 不知道：不算低
    let v = lite_view(&[], None);
    assert_eq!(v["lite"].as_bool(), Some(false));
}

#[cfg(windows)]
#[test]
fn ram_is_readable() {
    assert!(ram_total().is_some_and(|r| r > (1 << 30)));
}

/// 解壓暫存：磁碟根目錄底下的短名字（比最後位置短）；沒有根目錄可用就放在旁邊；別人的同名資料夾不去動
#[cfg(windows)] // 用 D:\ 這種 Windows 路徑（Linux 不算絕對路徑、沒有磁碟根目錄）
#[test]
fn unpack_dir_is_short() {
    assert!(is_drive_root(Path::new(r"D:\")) && is_drive_root(Path::new("c:/")));
    assert!(!is_drive_root(Path::new(r"D:\a")) && !is_drive_root(Path::new(r"\\srv\share\")));
    assert_eq!(Path::new(r"D:\AnimaStudio\ComfyUI_windows_portable").ancestors().last(), Some(Path::new(r"D:\")));
    let base = tempfile::tempdir().unwrap();
    let (root, parent) = (base.path().join("root"), base.path().join("很長很長的資料夾名字").join("再一層"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&parent).unwrap();
    // 兩種位置都有舊版同名結構，而且內含別人的檔案。
    for outer in [&root,&parent]{
        let old=outer.join("_anima_u/ComfyUI_windows_portable");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("原檔.txt"),"keep").unwrap();
    }
    let first=unpack_dir_in(Some(&root),&parent).unwrap();
    let second=unpack_dir_in(Some(&root),&parent).unwrap();
    assert_ne!(first.path(),second.path());
    assert!(first.path().starts_with(&root));
    assert!(first.path().to_string_lossy().len() < parent.join("ComfyUI_windows_portable").to_string_lossy().len());
    let path=first.path().to_owned();
    std::fs::write(path.join("partial"),"temp").unwrap();
    drop(first);
    assert!(!path.exists());
    assert!(second.path().is_dir());
    let next=unpack_dir_in(None,&parent).unwrap();
    assert!(next.path().starts_with(&parent));
    for outer in [&root,&parent]{
        assert_eq!(std::fs::read(outer.join("_anima_u/ComfyUI_windows_portable/原檔.txt")).unwrap(),b"keep");
    }
}

/// 安裝期間擋睡眠：開始就在擋、放掉就恢復（SetThreadExecutionState 只管呼叫的執行緒，所以是專用執行緒）
#[test]
fn sleep_guard_releases() {
    let before = AWAKE.load(Ordering::SeqCst);
    let g = SleepGuard::start();
    assert_eq!(AWAKE.load(Ordering::SeqCst), before + 1);
    drop(g);
    assert_eq!(AWAKE.load(Ordering::SeqCst), before);
}

#[test]
fn timeout_helper() {
    assert_eq!(call_with_timeout(|| 7, Duration::from_secs(5)), Some(7));
    assert_eq!(call_with_timeout(|| { std::thread::sleep(Duration::from_millis(600)); 1 }, Duration::from_millis(50)), None);
}

/// 可以被「停止」打斷的等待（不是真的跑安裝程式：abandon 一開始就是 true，開一個不存在的程式只會得到錯誤）
#[cfg(windows)]
#[test]
fn run_and_wait_missing_exe() {
    let r = run_and_wait(Path::new(r"C:\anima_no_such_dir\nope.exe"), "", &AtomicBool::new(true));
    assert!(r.is_err());
}

#[test]
fn cleanup_needs_exact_confirmation_and_unchanged_selection() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path();
    let target = |n: usize| root.join(LTX_LEFTOVERS[n].0).join(LTX_LEFTOVERS[n].1);
    let (a, b) = (target(0), target(1));
    for f in [&a, &b] { std::fs::create_dir_all(f.parent().unwrap()).unwrap(); }
    std::fs::write(&a, b"one").unwrap();
    let snap = || leftovers_view("ltx", &ltx_leftovers(root, &[]))["snapshot"].clone();
    let run = |q: Value| confirmed_cleanup(&q, root, &[]);
    let mut yes = json!({"which":"ltx","snapshot":snap()});
    assert!(run(yes.clone()).is_err());
    assert!(run(json!({"which":"other","confirmed":true,"snapshot":snap()})).is_err());
    yes["confirmed"] = json!(true);
    std::fs::write(&b, b"two").unwrap();
    assert!(run(yes.clone()).is_err());
    assert!(a.exists() && b.exists());
    yes["snapshot"] = snap();
    std::fs::write(&b, b"updated").unwrap();
    assert!(run(yes.clone()).is_err());
    assert!(a.exists() && b.exists());
    yes["snapshot"] = snap();
    assert_eq!(run(yes.clone()).unwrap(), (10, vec![]));
    assert!(!a.exists() && !b.exists());
    assert!(run(yes).is_err());
}
