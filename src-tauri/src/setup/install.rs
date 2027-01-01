//! 完整安裝／修復／功能包背景流程實作。

use super::*;
use super::comfy::{comfy_code, comfy_ok, install_gfx103, upgrade_backup};
use super::sysenv::{VCREDIST_URL, VC_UAC_HINT, VC_UAC_HINT_AFTER};
use super::detect::{model_label, rel_path, remember_alias, same_lora_elsewhere};
use super::download::{Cancelled, InstallJob, Progress};

impl Setup {
    // ------------------------------------------------------------ 安裝流程
    pub(super) fn begin(&self) -> bool {
        self.with(|p| {
            if p.running {
                return false;
            }
            self.cancel.store(false, Ordering::SeqCst);
            *p = Progress {
                running: true,
                ..Default::default()
            };
            true
        })
    }

    /// packs＝要裝的功能包；None＝只補影音工作台的工具（剪輯台的「下載剪輯工具」）
    pub(super) async fn run(self: Arc<Self>, plan: Plan, job: InstallJob) {
        // 安裝期間不讓電腦睡著；這個函式怎麼結束（完成、取消、失敗）guard 都會放掉
        let _awake = SleepGuard::start();
        // 放在另一個工作裡跑：裡面就算出錯當掉，這裡也一定會把「安裝中」清掉，不會卡住
        let me = self.clone();
        let r = match tokio::spawn(async move { match job {
                InstallJob::Restore(file)=>me.restore_one(&plan,*file).await,
                InstallJob::Verify => me.verify_installed(&plan, None).await,
                InstallJob::Studio => me.run_steps(&plan, None, Default::default()).await,
                InstallJob::Packs(packs, options) => me.run_steps(&plan, Some(&packs), options).await,
                InstallJob::Engine => {
                    let variant = gpu::current_plan().variant;
                    if plan.llama_ok(variant) { return Ok(()); }
                    me.queue_engine(variant);
                    me.install_engine(&plan, variant).await
                }
            } }).await {
            Ok(r) => r,
            Err(e) => {
                self.problem(format!("安裝程式內部錯誤：{e}"));
                Ok(())
            }
        };
        let verify = self.with(|p| p.request.as_ref().is_some_and(|v| v["only"]=="verify"));
        let stopped = r.is_err();
        if stopped {
            self.say(if verify {"已停止檢查，沒有更動檔案"} else {"已取消；已經下載的部分留著，下次會接著下載"});
            self.with(|p| {
                p.cancelled = true;
                // 停在一半的項目不要還顯示「進行中」
                for it in p.items.iter_mut().filter(|i| i["status"] == "run") {
                    it.insert("status".into(), json!("stop"));
                }
                if !verify { p.problems
                    .push("安裝被停止了，還沒裝完的項目再安裝一次會接著做（已經下載的部分不會重抓）".into()); }
            });
        }
        let saved = self.config().is_some_and(|c| c.problem().is_none());
        self.with(|p| {
            p.can_enter = saved;
            p.running = false;
            p.finished = true;
            p.phase = if p.cancelled {
                "已停止".into()
            } else if p.problems.is_empty() {
                if p.checked_packs.iter().any(|i|i["state"]=="pending") { "檔案已備齊，等待引擎確認".into() } else { "完成".into() }
            } else {
                "安裝還沒完成，有幾件事要處理".into()
            };
            if verify && !p.cancelled {
                p.phase = if p.problems.is_empty() {"檢查結束"} else {"有檔案需要確認"}.into();
            }
            if !saved && !verify && !p.request.as_ref().is_some_and(|v| v["only"]=="restore") {
                p.problems
                    .insert(0, "資料夾或 ComfyUI 還沒準備好，暫時不能開始使用".into());
            }
        });
    }

    pub(super) fn phase(&self, s: &str) {
        self.with(|p| p.phase = s.to_string());
        self.say(s);
    }

    pub(super) fn problem(&self, s: String) {
        self.say(format!("問題：{s}"));
        self.with(|p| p.problems.push(s));
    }

    pub(super) fn check_cancel(&self) -> Result<(), Cancelled> {
        if self.cancel.load(Ordering::SeqCst) {
            Err(Cancelled)
        } else {
            Ok(())
        }
    }

    pub(super) fn queue_engine(&self, variant: &str) {
        let llama = llama_files(variant);
        for (u, n) in llama {
            self.add_item(basename(u), &format!("下載 {}", basename(u)), *n);
        }
        self.add_item("llama.unpack", "解壓縮 llama.cpp", 0);
    }

    pub(super) async fn install_engine(&self, p: &Plan, variant: &str) -> Result<(), Cancelled> {
        let llama = llama_files(variant);
        self.phase(if variant == "nvidia" { "下載 llama.cpp（AI 改寫用）" } else { "下載 llama.cpp Vulkan 版（AI 改寫用）" });
        let mut zips = vec![];
        for (u, n) in llama {
            self.check_cancel()?;
            let z = p.dl().join(basename(u));
            match self.fetch(basename(u), u, &z, Some(*n), &p.data_root).await {
                Ok(()) => zips.push(z),
                Err(e) => {
                    self.check_cancel()?;
                    self.set_status(basename(u), "error", Some(e.clone()));
                    self.problem(format!("llama.cpp 下載失敗：{e}"));
                }
            }
        }
        if zips.len() == llama.len() {
            self.set_status("llama.unpack", "run", None);
            let bin = p.node().join("bin");
            let zs = zips.clone();
            self.phase("驗證 SHA-256 並測試引擎啟動");
            let cancel = self.cancel.clone();
            match tokio::task::spawn_blocking(move || health::activate(&zs, &bin, &cancel))
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
            {
                Ok(()) => {

                    self.set_status("llama.unpack", "done", None);
                    self.stash(&zips, &p.data_root);
                    let _ = std::fs::remove_dir(p.dl()); // 空了才會刪得掉
                }
                Err(e) => {
                    self.set_status("llama.unpack", "error", Some(e.clone()));
                    self.problem(format!("llama.cpp 安裝失敗：{e}"));
                }
            }
        }
        self.check_cancel()
    }

    pub(super) async fn run_steps(&self, p: &Plan, packs: Option<&[String]>, options: choices::Options) -> Result<(), Cancelled> {
        // 只補影音工作台的工具（剪輯台頁面的「下載剪輯工具」按鈕）
        let Some(packs) = packs else {
            for t in studio_tools(p).iter().filter(|t| !t.4) {
                self.add_item(t.0, &format!("下載 {}", t.3), t.1 .1);
            }
            self.install_tools(p).await?;
            for issue in choices::studio_issues(p).await { self.problem(issue); }
            return Ok(());
        };
        let has = |id: &str| packs.iter().any(|x| x == id);
        let need_comfy = !comfy_ok(&p.comfy_dir);
        let external = p.opt.external || !p.opt.python.is_empty() || comfy_layout(&p.comfy_dir).is_some_and(|l|l.desktop);
        let maintain = need_comfy || (options.maintain && !external);
        let triton = options.triton;
        let want_node = |key:&str, folder:&str| maintain || (!external && packs.iter().any(|id|choices::required(key,id))
            && !p.comfyui().join("custom_nodes").join(folder).join("__init__.py").is_file());
        let nodes:Vec<_>=BUNDLED_NODES.iter().copied().filter(|(k,_,f)|want_node(k,f)).collect();
        // 先列出所有項目，網頁才看得到整張清單
        self.add_item("data", "資料夾", 0);
        let need_vc = maintain && !vcredist_ok();
        if need_vc {
            self.add_item("vcredist", "下載並安裝 VC++ 執行階段（會跳出系統確認視窗）", 0);
        }
        // 顯示卡：照第二頁的選擇（api_run 已經存到 comfy.json）和偵測結果。N 卡照舊；
        // A 卡、Intel 下載各自的 ComfyUI 版本（實驗性），N 卡以外的 llama.cpp 用 Vulkan 版；沒有能用的顯示卡用 NVIDIA 版＋CPU
        let g = gpu::current_plan();
        let variant = g.variant;
        if need_comfy && !g.own && variant != "unknown" && !cfg!(windows) {
            // Linux：可攜式 Python＋原始碼＋pip 裝 PyTorch（install_comfy_linux）
            self.add_item("comfy.python", "下載可攜式 Python 3.12", LINUX_PYTHON.1);
            self.add_item("comfy.src", &format!("下載 ComfyUI {COMFY_VERSION} 原始碼"), 0);
            self.add_item("comfy.unpack", "解壓縮", 0);
            self.add_item("comfy.torch", "安裝 PyTorch", 0);
            self.add_item("comfy.req", "安裝 ComfyUI 要的 Python 套件", 0);
        } else if need_comfy && !g.own && variant != "unknown" {
            let (_, bytes, _) = comfy_package(variant, g.legacy);
            let label = match variant {
                "amd" => "（AMD 版，實驗性）",
                "intel" => "（Intel 版，實驗性）",
                "nvidia" if g.legacy => "（NVIDIA 舊卡版）",
                _ => "",
            };
            self.add_item("comfy.7z", &format!("下載 ComfyUI {COMFY_VERSION}{label}"), bytes);
            self.add_item("comfy.unpack", "解壓縮 ComfyUI", 100);
            self.item("comfy.unpack", |it| {
                it.insert("unit".into(), json!("%")); // 進度是百分比，不是位元組
            });
        }
        // 已經有的官方免安裝版比 COMFY_VERSION 舊：升級（git 換版本＋補 Python 套件），換掉的檔備份到 待刪除
        let upgrade = maintain && !need_comfy && comfy_upgradable(&p.comfy_dir);
        if upgrade {
            self.add_item("comfy_upgrade", &format!("把 ComfyUI 升級到 {COMFY_VERSION}"), 0);
        }
        // 免安裝版沒有這張 A 卡的架構（RX 5000／6000、780M…）：裝完再換成 ROCm 10 PyTorch
        // Linux 的 A 卡直接裝 PyTorch 官方的 ROCm 版（install_comfy_linux），不走 Windows 那套 ROCm 10 換裝
        let rocm10 = maintain && cfg!(windows)
            && match comfy_layout(&p.comfy_dir) {
                Some(l) => gpu::rocm10_needed(&l, &g),
                None => need_comfy && variant == "amd" && !g.own && !g.rocm10.is_empty(),
            };
        if rocm10 {
            self.add_item("rocm10", "下載支援這張 A 卡的 PyTorch（ROCm 10，實驗性）", gpu::rocm10_bytes(&g.rocm10));
            self.add_item("rocm10.install", "換上新的 PyTorch", 0);
        }
        let image_tools = triton || has("moss_cut") || (maintain && super::capability::image_tools(packs));
        if image_tools {
            self.add_item("image_tools","檢查所選影像工具",0);
        }
        for (k,l,_) in &nodes { self.add_item(k,l,0); }
        if maintain {
        self.add_item("workflows","ComfyUI 工作流程",0);
        // 程式附帶的畫風 LoRA：公開版沒附（資料夾是空的），就不要在進度頁列一個根本沒東西的項目
        if !files_under(&self.res.join("extras").join("loras")).is_empty() {
            self.add_item("loras", "程式附帶的畫風 LoRA（jgdxstyle）", 0);
        }
        self.add_item("comfy_moss", "ComfyUI 的 MOSS-Image 支援", 0);
        }
        // 工具跟著功能包：AI 改寫要 llama.cpp、影音工作台要 Node.js／ffmpeg
        let extras = has("studio");
        let need_llama = (has("pe") || has("pe_35b") || has("joy")) && !p.llama_ok(variant);
        if need_llama {
            self.queue_engine(variant);
        }
        if extras {
            for t in studio_tools(p).iter().filter(|t| !t.4) {
                self.add_item(t.0, &format!("下載 {}", t.3), t.1 .1);
            }
        }
        let tela_root = crate::tela::root(&p.data_root.join("data"));
        let need_tela = has("tela") && !crate::tela::exe(&tela_root).is_file();
        if need_tela {
            self.add_item("tela.bin", &format!("下載 Tela 引擎 {}（官方 GitHub）", crate::tela::PIN_TAG), crate::tela::recommended().size);
        }
        for (f, n, _) in TAGGER_FILES.iter().filter(|_| has("tagger")) {
            self.add_item(&format!("tagger/{f}"), &format!("反推模型 {f}"), *n);
        }
        if maintain { self.add_item("lora_meta", "LoRA 說明與觸發詞", 0); }
        let missing = || {
            let mut files = missing_in(&self.res, &p.models(), packs, &crate::model_dirs::load(&p.data_root.join("data")));
            if options.use_tela.is_some() { files.retain(|m|!choices::standard_tela(&m.rel)); }
            files
        };
        let miss = missing();
        for m in &miss {
            self.add_item(&format!("model/{}", m.rel), &model_label(m), m.size);
        }

        // 1. 資料夾
        self.phase("建立資料夾");
        match std::fs::create_dir_all(p.data_root.join("data")) {
            Ok(()) => self.set_status("data", "done", None),
            Err(e) => {
                self.set_status("data", "error", Some(e.to_string()));
                self.problem(format!(
                    "建立 {} 失敗：{e}",
                    p.data_root.join("data").display()
                ));
                return Ok(());
            }
        }

        // 1b. VC++ 執行階段：裝不起來不擋住其他項目，列在「要處理的事」
        if need_vc {
            self.check_cancel()?;
            self.phase("安裝 VC++ 執行階段（請在系統確認視窗按「是」）");
            if let Err(e) = self.install_vcredist(p).await {
                self.check_cancel()?;
                self.set_status("vcredist", "error", Some(e.clone()));
                self.problem(format!(
                    "VC++ 執行階段：{e}。沒有它 ComfyUI 會開不起來；可以重按一次安裝，或自己到 {VCREDIST_URL} 下載安裝"
                ));
            }
        }

        // 2. ComfyUI
        if need_comfy {
            self.check_cancel()?;
            if g.own {
                self.problem("選了「用我自己已經能跑的 ComfyUI」，但這個位置找不到 ComfyUI：回第二頁選 ComfyUI 所在的資料夾".into());
                return Ok(());
            }
            if variant == "unknown" {
                self.problem("偵測不到這台電腦的顯示卡，不知道該下載哪一版 ComfyUI：回第二頁在「ComfyUI 版本」選一個".into());
                return Ok(());
            }
            let r = if cfg!(windows) {
                self.install_comfy(p, variant, g.legacy).await
            } else {
                self.install_comfy_linux(p, variant, g.legacy).await
            };
            if let Err(e) = r {
                self.check_cancel()?;
                self.problem(format!("ComfyUI：{e}"));
                return Ok(());
            }
            if let Err(e)=std::fs::write(p.comfy_dir.join(".paintdeck-managed"), b"PaintDeck\n") {
                self.say(format!("無法記錄引擎管理狀態，將保留本機版本：{e}"));
            }
        }
        let cfg = Config {
            data_root: p.data_root.clone(),
            comfy_dir: p.comfy_dir.clone(),
        };
        if !self.config().is_some_and(|c|c.data_root==cfg.data_root && c.comfy_dir==cfg.comfy_dir) {
        match cfg.save(&self.config_path) {
            Ok(()) => self.say(format!(
                "位置已記住：資料 {}、ComfyUI {}",
                cfg.data_root.display(),
                cfg.comfy_dir.display()
            )),
            Err(e) => self.problem(format!("存設定檔 {} 失敗：{e}", self.config_path.display())),
        }

        }

        // 2a. 升級舊的免安裝版。失敗不擋其他項目：舊版照樣能開（只是新功能用不到），檔案有備份
        if upgrade {
            self.check_cancel()?;
            if let Err(e) = self.upgrade_comfy(p).await {
                self.check_cancel()?;
                self.problem(format!("ComfyUI 升級：{e}"));
            }
        }

        // 2b. A 卡：換成支援這張卡的 PyTorch（ROCm 10）。失敗不擋其他項目，ComfyUI 照樣能開（只是用不到這張卡）
        if rocm10 {
            self.check_cancel()?;
            match comfy_layout(&p.comfy_dir).filter(|l| gpu::rocm10_needed(l, &g)) {
                Some(l) => {
                    if let Err(e) = self.install_rocm10(p, &l.python, &g.rocm10).await {
                        self.check_cancel()?;
                        self.problem(format!("A 卡的 PyTorch：{e}"));
                    }
                }
                None => {
                    self.set_status("rocm10", "skip", None);
                    self.set_status("rocm10.install", "skip", None);
                }
            }
        }

        self.check_cancel()?;
        let mut python_issue=None;
        if !image_tools {
            self.say("未選影像功能，略過影像選配套件".to_owned());
        } else if let Some(layout)=super::acceleration::target(&p.comfy_dir).filter(|_|!external) {
            self.phase("檢查所選影像工具");
            self.set_status("image_tools","run",None);
            let cuda=triton && variant=="nvidia" && !g.legacy;
            let matting=has("moss_cut");
            let report=tokio::task::spawn_blocking(move||super::acceleration::ensure_options(&layout,cuda,matting)).await
                .map_err(|e|e.to_string()).and_then(|r|r).map(|r|r.join(" · ")).unwrap_or_else(|e|format!("影像工具未就緒：{e}"));
            if report.contains("未就緒") || report.is_empty() || (matting && !report.contains("onnxruntime ")) {
                let why=format!("影像工具未就緒：{report}。可重試或到「環境健檢」處理。");
                self.set_status("image_tools","error",Some(why.clone()));
                self.problem(why.clone());
                python_issue=Some(why);
            } else {
                self.say(report.clone());
                self.item("image_tools",|it|{it.insert("label".into(),json!(report));});
                self.set_status("image_tools","done",None);
            }
        }else{
            let why=if has("moss_cut") {"外部 Python 保持原樣。請在該環境確認 onnxruntime，再到環境健檢檢查去背。"}
                else {"外部 Python 保持原樣。請在該環境確認影像工具，再執行環境健檢。"};
            self.set_status("image_tools","manual",Some(why.into()));
            self.problem(why.into());
            python_issue=Some(why.to_string());
        }
        // 3. 節點、工作流程、LoRA（從程式附帶的檔案複製，已經有的不覆蓋）
        if !nodes.is_empty() { self.phase("準備所選功能的節點"); }
        let bak = p.comfyui().join("待刪除").join(format!("繪匣更新備份_{}", chrono::Local::now().format("%Y%m%d_%H%M%S")));
        for &(key,label,folder) in &nodes {
            let src=self.res.join("extras").join(folder);
            let dst=p.comfyui().join("custom_nodes").join(folder);
            if !src.join("__init__.py").is_file() {
                let reason=format!("安裝包缺少{label}（{folder}），請修復繪匣程式檔，不必重抓模型。");
                self.set_status(key,"error",Some(reason.clone()));
                self.problem(reason);
                continue;
            }
            self.sync_into(&options.consent,&p.comfyui(),key,&src,&dst,&bak.join("custom_nodes").join(folder));
            if !dst.join("__init__.py").is_file(){
                self.problem(format!("{label}未放入 ComfyUI，請確認 custom_nodes 的寫入權限"));
            }
        }
        if maintain {
        crate::setup::retire_nodes(&p.comfyui().join("custom_nodes"), &bak);
        self.sync_into(
            &options.consent,&p.comfyui(), "workflows",
            &self.res.join("extras").join("workflows"),
            &p.comfyui().join("user").join("default").join("workflows"),
            &bak.join("user").join("default").join("workflows"),
        );
        self.sync_into(&options.consent,&p.comfyui(), "loras", &self.res.join("extras").join("loras"), &p.models().join("loras"), &bak.join("models").join("loras"));
        // 剛下載的 ComfyUI（need_comfy）核心檔是官方原版，不用備份
        self.patch_moss(p, need_comfy);
        }

        // 4. llama.cpp（勾了 AI 改寫才裝）
        if need_llama {
            self.install_engine(p, variant).await?;
        }

        // 5. 影音工作台的工具（勾了影音工作台才裝）
        if extras {
            self.install_tools(p).await?;
        }
        // 5b. Tela 引擎（勾了 Tela 包、還沒裝）
        if need_tela {
            self.check_cancel()?;
            self.install_tela(&tela_root, p).await?;
        }

        // 6. 反推模型
        if has("tagger") { self.phase("下載反推模型"); }
        for (f, n, sha) in TAGGER_FILES.iter().filter(|_| has("tagger")) {
            self.check_cancel()?;
            let key = format!("tagger/{f}");
            if let Err(e) = self
                .fetch_checked(
                    &key,
                    &format!("{TAGGER}{f}"),
                    &p.tagger().join(f),
                    Some(*n), Some(sha),
                    &p.data_root,
                )
                .await
            {
                self.check_cancel()?;
                self.set_status(&key, "error", Some(e.clone()));
                self.problem(format!("反推模型 {f}：{e}"));
            }
        }

        // 7. LoRA 說明（資料庫裡還沒有任何 LoRA 說明時，匯入程式附的 lora設定.json）
        if maintain { self.import_lora_meta(p); }

        // 8. 生圖模型（同時下載 3 個）。LoRA 在別的資料夾已經有同一顆（大小、SHA256 都對）就不下載
        let miss: Vec<ModelFile> = {
            let lora_miss = miss.iter().any(|m| m.rel.starts_with("loras/") && m.sha256.is_some());
            let index = if lora_miss { crate::model_dirs::size_index(&p.models(), &crate::model_dirs::load(&p.data_root.join("data")), "loras") } else { vec![] };
            let mut cache = Default::default();
            let mut left = vec![];
            for m in miss {
                let found = if m.rel.starts_with("loras/") { same_lora_elsewhere(&index, &mut cache, &m) } else { None };
                match found {
                    Some(f) if remember_alias(&p.models(), &m.rel, &f).is_ok() => {
                        self.set_status(&format!("model/{}", m.rel), "existing", Some(format!("已經有同一顆：{}", f.display())));
                    }
                    _ => left.push(m),
                }
            }
            left
        };
        if !miss.is_empty() {
            self.phase(&format!("下載生圖模型（{} 個檔）", miss.len()));
            let jobs: Vec<(ModelFile, String)> = miss
                .iter()
                .filter_map(|m| m.url.clone().map(|u| (m.clone(), u)))
                .collect();
            let results: Vec<(String, Result<(), String>)> = futures_util::stream::iter(jobs)
                .map(|(m, u)| async move {
                    let key = format!("model/{}", m.rel);
                    let r = self
                        .fetch_checked(
                            &key,
                            &u,
                            &rel_path(&p.models(), &m.rel),
                            Some(m.size),
                            m.sha256.as_deref(),
                            &p.data_root,
                        )
                        .await;
                    if let Err(e) = &r {
                        self.set_status(&key, "error", Some(e.clone()));
                    }
                    (m.rel, r)
                })
                .buffer_unordered(3)
                .collect()
                .await;
            self.check_cancel()?;
            for m in miss.iter().filter(|m| m.url.is_none()) {
                self.set_status(
                    &format!("model/{}", m.rel),
                    "error",
                    Some("沒有下載來源".into()),
                );
            }
            let bad: Vec<&(String, Result<(), String>)> =
                results.iter().filter(|r| r.1.is_err()).collect();
            if !bad.is_empty() {
                let login = bad
                    .iter()
                    .filter(|r| r.1.as_ref().err().is_some_and(|e| e.contains("登入")))
                    .count();
                let mut s = format!("還有 {} 個模型沒下載成功", bad.len());
                if login > 0 {
                    s += &format!("（其中 {login} 個是 Civitai 要登入：先到「設定」填 Civitai API key，再回來按「重試」）");
                }
                self.problem(s);
            }
            let nosrc = miss.iter().filter(|m| m.url.is_none()).count();
            if nosrc > 0 {
                self.problem(format!(
                    "{nosrc} 個模型沒有下載來源（進度頁裡標紅色的那幾項），要自己下載好，放進 ComfyUI 的 models 資料夾裡對應的子資料夾"
                ));
            }
        }
        self.check_cancel()?;
        self.verify_installed(p, Some(packs)).await?;
        self.phase("重新檢查所選功能和引擎");
        let remaining = missing();
        self.outcomes(p,packs,&remaining,&options,python_issue).await;
        if !remaining.is_empty() {
            self.problem(format!("複檢仍缺 {} 個檔案：{}", remaining.len(),
                remaining.iter().take(3).map(|m| m.rel.as_str()).collect::<Vec<_>>().join("、")));
        }
        Ok(())
    }

    /// Node.js、ffmpeg：下載 zip → 解到 tools\<名稱>\ → zip 搬到待刪除。已經有的略過；失敗只記問題、不中斷其他項目
    pub(super) async fn install_tools(&self, p: &Plan) -> Result<(), Cancelled> {
        let todo: Vec<_> = studio_tools(p).into_iter().filter(|t| !t.4).collect();
        if todo.is_empty() {
            return Ok(());
        }
        self.phase("下載缺少的影音工具");
        let mut used = vec![];
        for (key, (u, n), sub, label, _) in todo {
            self.check_cancel()?;
            if !cfg!(windows) && sub == "ffmpeg" {
                self.set_status(key, "error", Some("要用系統的套件管理員裝".into()));
                self.problem("Linux 版用系統的 ffmpeg：請先用套件管理員裝（Ubuntu／Debian：sudo apt install ffmpeg；Fedora：sudo dnf install ffmpeg；Arch：sudo pacman -S ffmpeg），裝好再按一次安裝".into());
                continue;
            }
            let z = p.dl().join(basename(u));
            let digest = match sub {
                "node" if cfg!(windows) => "158f7685b44de51f6c0df1d153526cbcd3e1bc739a8dfc607721cef75de9e541",
                "node" => "fd8e59d5a511510f6a298afb548f18c7d2b1be404d8b4a27d94fbe49f56cb2d6",
                "ffmpeg" => "60f467265b1e312373dbcd92200c2618a74850f98d3d078e94296bb3fa2047ba",
                _ => { self.problem(format!("找不到 {label} 的檔案指紋")); continue; }
            };
            if let Err(e) = self.fetch_checked(key, u, &z, Some(n), Some(digest), &p.data_root).await {
                self.check_cancel()?;
                self.set_status(key, "error", Some(e.clone()));
                self.problem(format!("{label} 下載失敗：{e}"));
                continue;
            }
            self.set_status(key, "run", None);
            self.say(format!("解壓縮 {}", basename(u)));
            let (zs, dir) = (vec![z.clone()], p.tools().join(sub));
            match tokio::task::spawn_blocking(move || unpack_all(&zs, &dir))
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
            {
                Ok(()) => {
                    self.set_status(key, "done", None);
                    used.push(z);
                }
                Err(e) => {
                    // A destination write error says nothing about the downloaded archive.
                    if z.extension().is_some_and(|ext| ext == "zip") {
                        let archive = z.clone();
                        let _ = tokio::task::spawn_blocking(move || discard_broken_zip(&archive)).await;
                    }
                    self.set_status(key, "error", Some(e.clone()));
                    self.problem(format!("{label} 解壓縮失敗：{e}"));
                }
            }
        }
        if !used.is_empty() {
            self.stash(&used, &p.data_root);
        }
        let _ = std::fs::remove_dir(p.dl()); // 空了才會刪得掉
        Ok(())
    }

    /// Tela 官方執行檔：下載固定版本（10Eros INT4 是用它轉的）、核對 SHA256、解開換上（tela::install）。之後的官方更新在導演台自動跟
    pub(super) async fn install_tela(&self, root: &Path, p: &Plan) -> Result<(), Cancelled> {
        self.phase("下載 Tela 引擎（官方 GitHub，約 0.6GB）");
        let r = crate::tela::recommended();
        let z = p.dl().join(crate::tela::ASSET);
        if let Err(e) = self.fetch_checked("tela.bin", &r.url, &z, Some(r.size), Some(&r.sha256), &p.data_root).await {
            self.check_cancel()?;
            self.set_status("tela.bin", "error", Some(e.clone()));
            self.problem(format!("Tela 引擎下載失敗：{e}"));
            return Ok(());
        }
        self.set_status("tela.bin", "run", None);
        self.say(format!("解開 Tela {}", r.tag));
        let (dir, zip, tag) = (root.to_path_buf(), z.clone(), r.tag.clone());
        match tokio::task::spawn_blocking(move || {
            if sha256_file(&zip).map_err(|e| e.to_string())? != r.sha256 {
                std::fs::remove_file(&zip).map_err(|e| format!("無法移除損壞的 Tela 快取：{e}"))?;
                return Err("Tela 壓縮檔驗證失敗，請重新下載".into());
            }
            crate::tela::install(&dir, &zip, &tag)
        }).await.unwrap_or_else(|e| Err(e.to_string())) {
            Ok(_) => {
                self.set_status("tela.bin", "done", None);
                self.stash(&[z], &p.data_root);
            }
            Err(e) => {
                self.set_status("tela.bin", "error", Some(e.clone()));
                self.problem(format!("Tela 引擎安裝失敗：{e}"));
            }
        }
        let _ = std::fs::remove_dir(p.dl()); // 空了才會刪得掉
        Ok(())
    }

    /// 下載微軟的 vc_redist.x64.exe，用安靜模式裝（會跳 UAC 確認視窗），裝完再檢查一次。安裝檔搬去「待刪除」
    pub(super) async fn install_vcredist(&self, p: &Plan) -> Result<(), String> {
        let exe = p.dl().join("vc_redist.x64.exe");
        self.fetch("vcredist", VCREDIST_URL, &exe, None, &p.data_root).await?;
        self.set_status("vcredist", "run", None);
        // ShellExecuteEx 會一直卡到使用者回答 UAC 視窗：放在另一條執行緒，這裡每 0.5 秒看一次有沒有按「停止」；
        // 等超過 20 秒還沒有結果，畫面提示「權限確認視窗可能躲在後面」
        let (tx, rx) = std::sync::mpsc::channel();
        let abandon = Arc::new(AtomicBool::new(false));
        let (e, ab) = (exe.clone(), abandon.clone());
        std::thread::spawn(move || {
            let _ = tx.send(run_and_wait(&e, "/install /passive /norestart", &ab));
        });
        let t0 = Instant::now();
        let mut warned = false;
        let code = loop {
            match rx.try_recv() {
                Ok(r) => break r?,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return Err("安裝程式沒有回應就結束了".into()),
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            if self.cancel.load(Ordering::SeqCst) {
                abandon.store(true, Ordering::SeqCst);
                return Err("已取消".into());
            }
            if !warned && t0.elapsed() > VC_UAC_HINT_AFTER {
                warned = true;
                self.say(VC_UAC_HINT.to_string());
                self.item("vcredist", |it| {
                    it.insert("hint".into(), json!(VC_UAC_HINT));
                });
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        self.item("vcredist", |it| {
            it.remove("hint");
        });
        let reboot = vcredist_result(code)?;
        self.stash(&[exe], &p.data_root);
        if !vcredist_ok() {
            return Err(format!("安裝程式結束了（代碼 {code}），但系統裡還是找不到新版的 msvcp140.dll"));
        }
        self.set_status("vcredist", "done", None);
        self.say(if reboot {
            "VC++ 執行階段裝好了（Windows 說重開機後才完全生效：畫圖有問題的話重開一次機）".to_string()
        } else {
            "VC++ 執行階段裝好了".to_string()
        });
        Ok(())
    }

    /// A 卡：用免安裝版自己的 Python 跑 pip，把 PyTorch 換成 AMD 官方的 ROCm 10 多架構版（只裝這張卡的架構）。
    /// 先 pip download 到 <資料>\data\_dl\rocm10\（斷掉再按一次會接著下載，已經下載完的檔不重抓），再從那裡離線安裝；
    /// 裝好把下載的檔搬到「待刪除」。2026-10-21 在這台實測 gfx1031：下載 1.1GB 約 76 秒、安裝約 77 秒
    pub(super) async fn install_rocm10(&self, p: &Plan, python: &Path, devices: &[String]) -> Result<(), String> {
        if gpu::gfx103_family(devices) {
            return self.install_gfx103(p, python, devices).await;
        }
        let dl = p.dl().join("rocm10");
        std::fs::create_dir_all(&dl).map_err(|e| format!("建立 {} 失敗：{e}", dl.display()))?;
        let specs = gpu::rocm10_specs(devices);
        let pip = |cmd: &str, extra: &[&str]| -> Vec<String> {
            let mut a: Vec<String> = ["-s", "-m", "pip", cmd, "--disable-pip-version-check", "--no-input"].map(String::from).to_vec();
            a.extend(extra.iter().map(|x| x.to_string()));
            a.extend(specs.iter().cloned());
            a
        };
        let dls = dl.to_string_lossy().to_string();
        self.phase("下載支援這張 A 卡的 PyTorch（ROCm 10，約 1.1～1.5GB）");
        self.set_status("rocm10", "run", None);
        let args = pip("download", &["--no-cache-dir", "--progress-bar", "raw", "--index-url", gpu::ROCM10_INDEX, "-d", &dls]);
        if let Err(e) = self.pip_blocking(python, args, Some(self.prog_handle("rocm10")), true).await {
            self.set_status("rocm10", "error", Some(e.clone()));
            return Err(e);
        }
        self.set_status("rocm10", "done", None);
        // 換 PyTorch 時 ComfyUI 不能開著（Windows 不讓刪正在用的 DLL）：生圖站開的先關掉，裝完再開
        self.phase("換上新的 PyTorch（約 1～3 分鐘）");
        if self.cancel.load(Ordering::SeqCst) {
            return Err("已取消".into());
        }
        self.comfy_hook(false);
        self.set_status("rocm10.install", "run", None);
        // 這一步不能中途停：pip 先移掉舊的 torch 再解開新的，砍在中間 ComfyUI 就沒有 PyTorch 了（取消要等它裝完才生效）
        let args = pip("install", &["--no-index", "--no-warn-script-location", "--find-links", &dls]);
        let mut r = self.pip_blocking(python, args, None, false).await;
        // 之前裝過、檔案卻不完整（dist-info 在、kpack 不見）時 pip 會當作已經裝好跳過：只把這幾個架構的 device 套件從剛下載的檔強制重裝
        let broken: Vec<String> = devices.iter().filter(|d| !gpu::rocm10_devices(python).contains(d)).cloned().collect();
        if r.is_ok() && !broken.is_empty() {
            if let Some(specs) = gpu::rocm10_device_specs(python, &broken) {
                let mut a: Vec<String> = ["-s", "-m", "pip", "install", "--disable-pip-version-check", "--no-input", "--no-warn-script-location", "--no-index", "--find-links", &dls, "--force-reinstall", "--no-deps"]
                    .map(String::from)
                    .to_vec();
                a.extend(specs);
                r = self.pip_blocking(python, a, None, false).await;
            }
        }
        let have = gpu::rocm10_devices(python);
        let r = r.and_then(|()| {
            devices.iter().all(|d| have.contains(d)).then_some(()).ok_or_else(|| "pip 說裝好了，但找不到這張卡的架構套件".to_string())
        });
        self.comfy_hook(true);
        if let Err(e) = r {
            self.set_status("rocm10.install", "error", Some(e.clone()));
            return Err(e);
        }
        self.set_status("rocm10.install", "done", None);
        self.say(format!("PyTorch 換成 ROCm 10 版了（架構：{}）", devices.join("、")));
        let files = files_under(&dl);
        self.stash(&files, &p.data_root);
        let _ = std::fs::remove_dir(&dl);
        let _ = std::fs::remove_dir(p.dl()); // 空了才會刪得掉
        Ok(())
    }

    /// RX 6000（gfx103x）：換成 gfx103X 專用 PyTorch（見 gpu::GFX103_INDEX）。跟 install_rocm10 一樣先下載到 <資料>\data\_dl\gfx103\ 再離線裝
    pub(super) async fn install_gfx103(&self, p: &Plan, python: &Path, devices: &[String]) -> Result<(), String> {
        let dl = p.dl().join("gfx103");
        std::fs::create_dir_all(&dl).map_err(|e| format!("建立 {} 失敗：{e}", dl.display()))?;
        let dls = dl.to_string_lossy().to_string();
        self.phase("下載 RX 6000 專用的 PyTorch（gfx103X，約 1.1GB）");
        self.set_status("rocm10", "run", None);
        let mut args: Vec<String> = ["-s", "-m", "pip", "download", "--disable-pip-version-check", "--no-input", "--no-cache-dir", "--no-deps", "--progress-bar", "raw", "--index-url", gpu::GFX103_INDEX, "-d", &dls]
            .map(String::from)
            .to_vec();
        args.extend(gpu::gfx103_specs());
        // rocm 是 sdist，離線安裝時要建置用的 setuptools（它的 pyproject 要 >=70.2.0）；--no-deps 不會順便抓，所以一起下載
        args.push("setuptools>=70.2.0".into());
        if let Err(e) = self.pip_blocking(python, args, Some(self.prog_handle("rocm10")), true).await {
            self.set_status("rocm10", "error", Some(e.clone()));
            return Err(e);
        }
        self.set_status("rocm10", "done", None);
        self.phase("換上新的 PyTorch（約 1～3 分鐘）");
        if self.cancel.load(Ordering::SeqCst) {
            return Err("已取消".into());
        }
        self.comfy_hook(false);
        self.set_status("rocm10.install", "run", None);
        // 不能中途停（同 install_rocm10）
        let (py, d) = (python.to_path_buf(), dls.clone());
        let r = tokio::task::spawn_blocking(move || install_gfx103(&py, &["--no-index", "--find-links", &d])).await.unwrap_or_else(|e| Err(e.to_string()));
        let r = r.and_then(|()| gpu::gfx103_installed(python).then_some(()).ok_or_else(|| "pip 說裝好了，但找不到 RX 6000 專用版的套件".to_string()));
        self.comfy_hook(true);
        if let Err(e) = r {
            self.set_status("rocm10.install", "error", Some(e.clone()));
            return Err(e);
        }
        self.set_status("rocm10.install", "done", None);
        self.say(format!("PyTorch 換成 RX 6000 專用版了（gfx103X，這張卡：{}）", devices.join("、")));
        let files = files_under(&dl);
        self.stash(&files, &p.data_root);
        let _ = std::fs::remove_dir(&dl);
        let _ = std::fs::remove_dir(p.dl());
        Ok(())
    }

    /// run_pip 放到背景執行緒跑（cancellable＝使用者按取消會關掉 pip）
    pub(super) async fn pip_blocking(&self, python: &Path, args: Vec<String>, prog: Option<ItemProgress>, cancellable: bool) -> Result<(), String> {
        let (py, stop) = (python.to_path_buf(), self.cancel.clone());
        tokio::task::spawn_blocking(move || run_pip(&py, &args, prog, || cancellable && stop.load(Ordering::SeqCst)))
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
    }

    /// 升級官方免安裝版到 COMFY_VERSION：先關掉生圖站開的 ComfyUI → resources\extras\comfy_upgrade.py（pygit2 換版本，
    /// models、input、output、user、custom_nodes 不動；自己改過、會被蓋掉的檔先備份）→ pip 補新版要的套件 → 再開 ComfyUI
    pub(super) async fn upgrade_comfy(&self, p: &Plan) -> Result<(), String> {
        let l = comfy_layout(&p.comfy_dir).ok_or("找不到 ComfyUI")?;
        let code = comfy_code(&p.comfy_dir);
        let backup = upgrade_backup(&code);
        self.phase(&format!("把 ComfyUI 升級到 {COMFY_VERSION}（約 1～3 分鐘）"));
        self.set_status("comfy_upgrade", "run", None);
        // 這一步不能中途停：換到一半的 ComfyUI 開不起來（取消要等它做完才生效）
        self.comfy_hook(false);
        let (py, res, bak) = (l.python.clone(), self.res.clone(), backup.clone());
        let r = tokio::task::spawn_blocking(move || upgrade_comfy_code(&py, &code, &res, &bak)).await.unwrap_or_else(|e| Err(e.to_string()));
        self.comfy_hook(true);
        match r {
            Ok(()) => {
                self.set_status("comfy_upgrade", "done", None);
                self.say(format!("ComfyUI 升級到 {COMFY_VERSION} 了；換掉的舊檔（以前的 MOSS 補丁、自己改過的檔）在 {}", backup.display()));
                Ok(())
            }
            Err(e) => {
                self.set_status("comfy_upgrade", "error", Some(e.clone()));
                Err(e)
            }
        }
    }

    /// variant＝gpu::GpuPlan 的 variant："amd"、"intel" 下載各自的免安裝包（資料夾結構、啟動方式跟 NVIDIA 版一樣）
    /// Linux 版的「下載 ComfyUI」：可攜式 Python＋ComfyUI 原始碼，在旁邊的暫存資料夾組好（pip 裝 PyTorch、ComfyUI 要的套件），
    /// 全部成功才搬到選的位置（失敗留下的半成品不會擋住下次安裝）。擺法跟秋葉整合包一樣（外層 python、ComfyUI 資料夾），comfy_layout 認得
    pub(super) async fn install_comfy_linux(&self, p: &Plan, variant: &str, legacy: bool) -> Result<(), String> {
        if p.comfy_dir.exists()
            && (!p.comfy_dir.is_dir() || std::fs::read_dir(&p.comfy_dir).map(|mut d| d.next().is_some()).unwrap_or(true))
        {
            return Err(format!("{} 已經有東西但不是完整的 ComfyUI；請換一個位置，或先把它移走", p.comfy_dir.display()));
        }
        let parent = p.comfy_dir.parent().ok_or("ComfyUI 位置不對")?.to_path_buf();
        let dl = parent.join("_anima_dl");
        let (py_url, py_size, py_sha) = LINUX_PYTHON;
        let py_tar = dl.join("cpython-3.12-linux-x64.tar.gz");
        let src_tar = dl.join("ComfyUI-src.tar.gz");
        self.phase("下載可攜式 Python 3.12（約 70MB）");
        self.fetch_checked("comfy.python", py_url, &py_tar, Some(py_size), Some(py_sha), &p.data_root)
            .await
            .inspect_err(|e| self.set_status("comfy.python", "error", Some(e.clone())))?;
        self.phase(&format!("下載 ComfyUI {COMFY_VERSION} 原始碼"));
        self.fetch("comfy.src", COMFY_SRC_URL, &src_tar, None, &p.data_root)
            .await
            .inspect_err(|e| self.set_status("comfy.src", "error", Some(e.clone())))?;
        self.check_cancel().map_err(|_| "已停止".to_string())?;
        self.set_status("comfy.unpack", "run", None);
        let workspace=unpack_dir_in(None,&dl).map_err(|e|format!("無法建立獨立安裝目錄：{e}"))?;
        let build=workspace.path().join("comfy_build");
        let (pt, st, b) = (py_tar.clone(), src_tar.clone(), build.clone());
        let r = tokio::task::spawn_blocking(move || -> Result<(), String> {
            untar(&pt, &b, 0)?; // 裡面是 python/…
            untar(&st, &b.join("ComfyUI"), 1)?; // 裡面是 ComfyUI-<版本>/…
            Ok(())
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        let python = build.join("python").join("bin").join("python3");
        if let Err(e) = r.and_then(|_| {
            if !python.is_file() || !build.join("ComfyUI").join("main.py").is_file() {
                return Err("解開了，但裡面找不到 python 或 ComfyUI 的 main.py".into());
            }
            Ok(())
        }) {
            let _ = std::fs::remove_file(&src_tar); // 原始碼壓縮檔是現場打包的，壞了就丟掉重抓
            self.set_status("comfy.unpack", "error", Some(e.clone()));
            return Err(format!("解壓縮失敗：{e}"));
        }
        self.set_status("comfy.unpack", "done", None);
        let pip = |extra: &[&str]| -> Vec<String> {
            ["-s", "-m", "pip", "install", "--disable-pip-version-check", "--no-input", "--no-warn-script-location"]
                .iter()
                .chain(extra)
                .map(|s| s.to_string())
                .collect()
        };
        let index = linux_torch_index(variant, legacy);
        self.phase(&format!("安裝 PyTorch（從 {index}，約 1～4GB，要一段時間）"));
        self.set_status("comfy.torch", "run", None);
        if let Err(e) = self.pip_blocking(&python, pip(&["torch", "torchvision", "torchaudio", "--index-url", &index]), None, true).await {
            self.set_status("comfy.torch", "error", Some(e.clone()));
            return Err(format!("裝 PyTorch 失敗：{e}"));
        }
        self.set_status("comfy.torch", "done", None);
        self.phase("安裝 ComfyUI 要的 Python 套件");
        self.set_status("comfy.req", "run", None);
        let req = build.join("ComfyUI").join("requirements.txt").to_string_lossy().to_string();
        if let Err(e) = self.pip_blocking(&python, pip(&["-r", &req]), None, true).await {
            self.set_status("comfy.req", "error", Some(e.clone()));
            return Err(format!("裝 ComfyUI 的套件失敗：{e}"));
        }
        self.set_status("comfy.req", "done", None);
        if p.comfy_dir.exists() {
            let _ = std::fs::remove_dir(&p.comfy_dir); // 只會是空資料夾（上面檢查過）
        }
        maint::move_path(&build, &p.comfy_dir).map_err(|e| format!("搬到 {} 失敗：{e}", p.comfy_dir.display()))?;
        drop(workspace);
        self.stash(&[py_tar, src_tar], &p.data_root);
        let _ = std::fs::remove_dir(&dl);
        Ok(())
    }

    pub(super) async fn install_comfy(&self, p: &Plan, variant: &str, legacy: bool) -> Result<(), String> {
        if p.comfy_dir.exists()
            && (!p.comfy_dir.is_dir()
                || std::fs::read_dir(&p.comfy_dir)
                    .map(|mut d| d.next().is_some())
                    .unwrap_or(true))
        {
            return Err(format!(
                "{} 已經有東西但不是完整的 ComfyUI；請換一個位置，或先把它移走",
                p.comfy_dir.display()
            ));
        }
        let parent = p
            .comfy_dir
            .parent()
            .ok_or("ComfyUI 位置不對")?
            .to_path_buf();
        let dl = parent.join("_anima_dl"); // 跟 ComfyUI 放同一顆硬碟，解完直接改名、不用搬
        let (url, size, sha) = comfy_package(variant, legacy);
        let archive = dl.join(COMFY_VERSION).join(basename(url));
        self.phase(match variant {
            "amd" => "下載 ComfyUI AMD 版",
            "intel" => "下載 ComfyUI Intel 版",
            "nvidia" if legacy => "下載 ComfyUI NVIDIA 舊卡版",
            _ => "下載 ComfyUI",
        });
        self.fetch_checked("comfy.7z", url, &archive, Some(size), Some(sha), &p.data_root)
        .await
        .inspect_err(|e| self.set_status("comfy.7z", "error", Some(e.clone())))?;
        self.phase("解壓縮 ComfyUI（約 3～5 分鐘）");
        self.set_status("comfy.unpack", "run", None);
        let workspace = unpack_dir(&p.comfy_dir, &parent)?;
        let out = workspace.path();
        let (a, o) = (archive.clone(), out.to_path_buf());
        let (me, stop) = (self.prog_handle("comfy.unpack"), self.cancel.clone());
        let r = tokio::task::spawn_blocking(move || {
            un7z(&a, &o, |n| me.set(n), || stop.load(Ordering::SeqCst))
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        if let Err(e) = r {
            self.set_status("comfy.unpack", "error", Some(e.clone()));
            return Err(format!("解壓縮失敗：{e}"));
        }
        // 壓縮檔裡是一個 ComfyUI_windows_portable 資料夾
        let inner = std::fs::read_dir(out)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .find(|d| comfy_layout_with(d, &PyOpt::default()).is_some())
            .ok_or("壓縮檔裡找不到 ComfyUI")?;
        if p.comfy_dir.exists() {
            let _ = std::fs::remove_dir(&p.comfy_dir); // 只會是空資料夾（上面檢查過）
        }
        maint::move_path(&inner, &p.comfy_dir)
            .map_err(|e| format!("搬到 {} 失敗：{e}", p.comfy_dir.display()))?;
        self.set_status("comfy.unpack", "done", None);
        self.stash(&[archive], &p.data_root);
        drop(workspace);
        let _ = std::fs::remove_dir(&dl);
        Ok(())
    }

    /// 裝完的壓縮檔不刪：搬到 <資料>\待刪除\安裝用的壓縮檔_<時間>\
    pub(super) fn stash(&self, files: &[PathBuf], data_root: &Path) {
        let dst = data_root.join("待刪除").join(format!(
            "安裝用的壓縮檔_{}",
            chrono::Local::now().format("%Y%m%d_%H%M%S")
        ));
        for f in files {
            if let Some(n) = f.file_name() {
                if let Err(e) = maint::move_path(f, &dst.join(n)) {
                    self.say(format!("搬 {} 到待刪除失敗：{e}", f.display()));
                }
            }
        }
    }

    /// src 底下的每個檔案，dst 沒有的才複製（保留子資料夾）
    /// 補缺件；自行編輯的檔案和 Git 管理的節點不可覆蓋。
    pub(super) fn sync_into(&self, choice:&managed::Consent, base:&Path, key: &str, src: &Path, dst: &Path, bak: &Path) {
        match managed::sync(base,src,dst,bak,true,choice) {
            Ok((n, backed, protected)) => {
                if protected>0 {
                    let hint=format!("已保留 {protected} 個本機修改或自行管理的項目：{}。{}",dst.display(),
                        if choice.copy {"可另存的新版放在 ComfyUI 的「繪匣新版附檔」。"}else{""});
                    self.set_status(key,"preserved",Some(hint.clone()));
                    self.say(hint);
                } else {
                    self.set_status(key, if n > 0 { "done" } else { "existing" }, None);
                }
                if !backed.is_empty() {
                    self.say(format!("換成新版的 {} 個檔，舊的搬到 {}", backed.len(), bak.display()));
                }
            }
            Err(e) => {
                self.set_status(key, "error", Some(e.clone()));
                self.problem(format!("放入 {} 失敗：{e}", dst.display()));
            }
        }
    }

    /// ComfyUI 0.38.0 還沒有 MOSS-Image：把程式附的官方 commit e087d8f 那 9 個檔蓋進 ComfyUI（extras\comfy_moss\說明.txt）。
    /// 已經有 MOSS（nodes.py 認得 moss_image，見 moss_support）就不動；桌面版、不是 0.38.0 也不動（那 6 個改過的檔是 0.38 的版本，
    /// 蓋到別版會壞），狀態標「要手動處理」並講解法（以前標 skip，進度頁顯示成「已經有了」，2026-10-30 有人因此一直以為裝好了）。
    /// 要蓋的檔跟補丁內容一樣就跳過；原本就有、而且不一樣的（官方原版，或使用者自己改過的）先搬到 ComfyUI 旁邊的
    /// 待刪除\ComfyUI核心檔備份_<時間>\ 再蓋，安裝結果裡會講。fresh＝這次剛下載的 ComfyUI（核心檔一定是官方原版），不備份
    pub(super) fn patch_moss(&self, p: &Plan, fresh: bool) {
        let key = "comfy_moss";
        let src = self.res.join("extras").join("comfy_moss");
        let root = comfy_code(&p.comfy_dir);
        // ComfyUI 不見了（正常流程下載失敗會更早停下，走到這裡多半是資料夾被防毒搬走、網路磁碟斷線）：標失敗並列進要處理的事
        if comfy_layout_with(&p.comfy_dir, &p.opt).is_none() {
            let e = "找不到 ComfyUI，沒辦法放入 MOSS-Image 支援".to_string();
            self.set_status(key, "error", Some(e.clone()));
            self.problem(e);
            return;
        }
        let support = moss_support(&p.comfy_dir);
        if support == MossSupport::Ready {
            self.set_status(key, "skip", None);
            return;
        }
        if let Some(why) = support.problem() {
            self.set_status(key, "warn", Some(why.clone()));
            self.say(why);
            return;
        }
        let backup = root
            .parent()
            .unwrap_or(&root)
            .join("待刪除")
            .join(format!("ComfyUI核心檔備份_{}", chrono::Local::now().format("%Y%m%d_%H%M%S")));
        match moss_apply(&src, &root, &backup, !fresh) {
            Ok((written, backed)) => {
                self.set_status(key, if written == 0 { "skip" } else { "done" }, None);
                if !backed.is_empty() {
                    self.say(format!(
                        "MOSS-Image 支援換掉了 ComfyUI 的 {} 個核心檔（{}）：原本的檔（官方原版，或你自己改過的）已搬到 {}；要還原就搬回去",
                        backed.len(),
                        backed.join("、"),
                        backup.display()
                    ));
                }
            }
            Err(e) => {
                self.set_status(key, "error", Some(e.clone()));
                self.problem(format!("放入 MOSS 支援失敗：{e}"));
            }
        }
    }

    pub(super) fn import_lora_meta(&self, p: &Plan) {
        let src = self.res.join("share").join("lora設定.json");
        let r = (|| -> Result<usize, String> {
            let db =
                Db::open(&p.data_root.join("data").join("anima.db")).map_err(|e| e.to_string())?;
            if !db.lora_meta().map_err(|e| e.to_string())?.is_empty() {
                return Ok(0);
            }
            let v: Value = serde_json::from_slice(&std::fs::read(&src).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            let mut n = 0;
            for (name, m) in v["lora_meta"].as_object().into_iter().flatten() {
                if m.is_object() {
                    db.set_lora_meta(name, m).map_err(|e| e.to_string())?;
                    n += 1;
                }
            }
            Ok(n)
        })();
        match r {
            Ok(0) => self.set_status("lora_meta", "skip", None),
            Ok(n) => {
                self.set_status("lora_meta", "done", None);
                self.say(format!("匯入 {n} 個 LoRA 的說明與觸發詞"));
            }
            Err(e) => {
                self.set_status("lora_meta", "error", Some(e.clone()));
                self.problem(format!("匯入 LoRA 說明失敗：{e}"));
            }
        }
    }
}

pub(super) struct ItemProgress {
    pub(super) prog: Arc<Mutex<Progress>>,
    pub(super) key: String,
}

impl ItemProgress {
    pub(super) fn set(&self, done: u64) {
        let mut p = self.prog.lock().unwrap_or_else(|e| e.into_inner());
        let mut added = 0;
        if let Some(it) = p.items.iter_mut().find(|i| i["key"] == self.key.as_str()) {
            if it.get("unit").is_none_or(|u| u != "%") {
                added = done.saturating_sub(it["done"].as_u64().unwrap_or(0)); // 解壓縮的百分比不是下載量
            }
            it.insert("done".into(), json!(done));
        }
        p.recv += added;
    }
}

pub(super) enum FetchErr {
    Retry(String),
    Fatal(String),
    /// 連不上這個來源（還沒收到回應）：有別的來源就換，沒有就照 Retry 重試
    Down(String),
    /// 這個來源回應了但不給檔（要登入、404、大小不對）：有別的來源就換，沒有就照 Fatal
    NoFile(String),
}

/// 跑 pip（python -s -m pip …）：代理照 net.rs（跟 ComfyUI 一樣），輸出用 UTF-8。
/// prog＝pip download 的進度：--progress-bar raw 每個檔各自印「Progress 目前 of 總共」（從 0 算起），加起來就是整體進度。
/// stop()＝使用者按了取消：關掉 pip。失敗回傳白話原因（看輸出的最後幾行）
pub(super) fn run_pip(python: &Path, args: &[String], prog: Option<ItemProgress>, stop: impl Fn() -> bool) -> Result<(), String> {
    use std::io::BufRead;
    let mut cmd = std::process::Command::new(python);
    cmd.args(args)
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .envs(crate::net::child_env())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    win::no_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("開不了 Python（{}）：{e}", python.display()))?;
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let outs: Vec<Box<dyn std::io::Read + Send>> = [
        child.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>),
        child.stderr.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    for r in outs {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for l in std::io::BufReader::new(r).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let mut tail: std::collections::VecDeque<String> = Default::default();
    let (mut done, mut cur, mut total) = (0u64, 0u64, 0u64);
    loop {
        match rx.recv_timeout(Duration::from_millis(300)) {
            Ok(l) => {
                let n = l.trim().strip_prefix("Progress ").and_then(|r| r.split_once(" of "));
                if let Some((Ok(a), Ok(b))) = n.map(|(a, b)| (a.trim().parse::<u64>(), b.trim().parse::<u64>())) {
                    if a < cur {
                        done += total; // 下一個檔從 0 開始
                    }
                    (cur, total) = (a, b);
                    if let Some(p) = &prog {
                        p.set(done + cur);
                    }
                    continue;
                }
                tail.push_back(l);
                if tail.len() > 40 {
                    tail.pop_front();
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if stop() {
            win::kill(child.id() as i64);
            let _ = child.wait();
            return Err("已取消".into());
        }
    }
    let st = child.wait().map_err(|e| e.to_string())?;
    if st.success() {
        return Ok(());
    }
    Err(pip_error(&tail.into_iter().collect::<Vec<_>>().join("\n")))
}

/// pip 失敗的輸出 → 白話原因＋最後一行錯誤
pub(super) fn pip_error(out: &str) -> String {
    let low = out.to_lowercase();
    let has = |ks: &[&str]| ks.iter().any(|k| low.contains(k));
    let lines: Vec<&str> = out.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    // 連不上時 pip 先重試幾次（WARNING: Retrying … connection broken by …），最後才印「No matching distribution」：
    // 網路要比「找不到套件」先判斷，最後的訊息也改給連線那行，不然會誤導成「AMD 沒有這個版本」
    let network = has(&[
        "connection broken", "connection aborted", "connection refused", "newconnectionerror", "connecttimeout", "readtimeout", "timed out",
        "proxyerror", "cannot connect to proxy", "sslerror", "ssl:", "max retries", "getaddrinfo", "name resolution", "10054", "10060", "10061",
        "remote end closed", "incompleteread",
    ]);
    let find = |p: fn(&str) -> bool| lines.iter().rev().find(|l| p(l)).copied();
    let last: String = network
        .then(|| find(|l| l.to_lowercase().contains("connection") || l.contains("Error")))
        .flatten()
        .or_else(|| find(|l| l.starts_with("ERROR:")))
        .or(lines.last().copied())
        .unwrap_or("")
        .chars()
        .take(300)
        .collect();
    let why = if has(&["no space left", "errno 28", "not enough space"]) {
        "硬碟空間不夠：清出空間再按「重試」"
    } else if has(&["winerror 5]", "winerror 32]", "access is denied", "permission denied", "being used by another process"]) {
        "檔案被占用：先關掉正在跑的 ComfyUI（工作管理員裡 ComfyUI 的 python.exe）再按「重試」"
    } else if network {
        "連不到 AMD 的套件庫（stable.repo.amd.com）：檢查網路或代理設定（設定 → 網路 可以測試連線）；已經下載完的檔留著，再按「重試」會接著下載"
    } else if has(&["do not match the hashes", "hash mismatch"]) {
        "下載的檔案壞掉了：再按「重試」重新下載"
    } else if has(&["no matching distribution", "could not find a version"]) {
        "AMD 的套件庫上找不到這張卡要的 PyTorch（可能 AMD 改了版本）：ComfyUI 先照原本的 PyTorch 用，或改用「雲端顯卡」"
    } else {
        "pip 執行失敗"
    };
    if last.is_empty() {
        why.to_string()
    } else {
        format!("{why}。最後的訊息：{last}")
    }
}

/// 優先在短的目標同層解壓，太長時才退到同磁碟的根目錄。
/// 每次原子建立全新短目錄，絕不接管或清空同名舊目錄；正常返回、失敗或取消都由 TempDir 回收。
pub(super) fn unpack_dir(comfy_dir:&Path,parent:&Path)->Result<tempfile::TempDir,String>{
    let root = comfy_dir.ancestors().last().filter(|r|is_drive_root(r)&&parent.as_os_str().len()>20);
    unpack_dir_in(root,parent).map_err(|e|format!("無法建立獨立解壓資料夾：{e}"))
}

pub(super) fn unpack_dir_in(root: Option<&Path>, parent:&Path)->std::io::Result<tempfile::TempDir>{
    let create=|dir:&Path|tempfile::Builder::new().prefix("_pd").rand_bytes(6).tempdir_in(dir);
    if let Some(path)=root.and_then(|d|create(d).ok()){return Ok(path);}
    create(parent)
}

pub(super) fn is_drive_root(p: &Path) -> bool {
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

pub(super) fn basename(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or(url)
}

/// 解 zip 到 dir（zip 裡的路徑會擋掉 ..\）
fn discard_broken_zip(path: &Path) {
    let Ok(file) = std::fs::File::open(path) else { return };
    let broken = match zip::ZipArchive::new(std::io::BufReader::new(file)) {
        Err(zip::result::ZipError::InvalidArchive(_)) => true,
        Ok(mut zip) => (0..zip.len()).any(|i| {
            zip.by_index(i).is_ok_and(|mut entry| {
                std::io::copy(&mut entry, &mut std::io::sink()).is_err_and(|e|
                    matches!(e.kind(), std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof))
            })
        }),
        _ => false,
    };
    if broken {
        if let Err(e) = std::fs::remove_file(path) {
            eprintln!("無法清除損壞的工具快取：{e}");
        }
    }
}

pub(super) fn unzip_all(zips: &[PathBuf], dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    for z in zips {
        // A scanner may hold the archive or the first freshly extracted DLL. Reopen
        // the same verified archive, retry only sharing violations, never retry bad ZIPs.
        let extract=|| -> zip::result::ZipResult<()> {
            let f=std::fs::File::open(z)?;
            let mut archive=zip::ZipArchive::new(std::io::BufReader::new(f))?;
            archive.extract(dir)
        };
        for delay in crate::install_fs::DELAYS.into_iter().chain([0]) {
            match extract() {
                Ok(())=>break,
                Err(zip::result::ZipError::Io(ref e)) if delay>0 && crate::install_fs::transient(e)=>{
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                }
                Err(e)=>return Err(format!("{}：{e}",z.display())),
            }
        }
    }
    Ok(())
}

/// 7-Zip 的解壓程式：程式附帶的 7zr.exe（官方免安裝版）→ 電腦裝的 7-Zip。
/// 不用 Rust 的 7z 套件：ComfyUI 的壓縮檔是 LZMA2（768MB 字典）＋BCJ2 單一區塊，sevenz-rust2 0.23 解到 4GB 會溢位當掉、吃 7.6GB 記憶體；
/// 7zr.exe 實測 79 秒、記憶體高峰 0.8GB（2026-10-10）
pub(super) fn seven_zip() -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = vec![];
    if let Some(p) = std::env::var_os("ANIMA_7ZR").filter(|p| !p.is_empty()) {
        c.push(p.into());
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        c.push(dir.join("7zr.exe"));
    }
    if cfg!(debug_assertions) {
        c.push(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("vendor")
                .join("7zip")
                .join("7zr.exe"),
        );
    }
    for v in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
        if let Some(pf) = std::env::var_os(v) {
            c.push(PathBuf::from(pf).join("7-Zip").join("7z.exe"));
        }
    }
    c.into_iter().find(|p| p.is_file())
}

/// 只解到這次建立的空資料夾；progress(百分比)；stop() 回傳 true 就中止
pub(super) fn un7z(
    archive: &Path,
    dir: &Path,
    progress: impl Fn(u64),
    stop: impl Fn() -> bool,
) -> Result<(), String> {
    use std::io::Read;
    let exe = seven_zip().ok_or("找不到 7-Zip 的解壓程式（7zr.exe），請重新安裝 繪匣 PaintDeck")?;
    if dir.is_symlink() || std::fs::read_dir(dir).map_err(|e|e.to_string())?.next().is_some() {
        return Err("解壓位置不是獨立空資料夾，已保留現有檔案。".into());
    }
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("x")
        .arg(archive)
        .arg(format!("-o{}", dir.display()))
        // -sccUTF-8：錯誤訊息用 UTF-8（不然簡中、繁中 Windows 會印成 GBK／Big5，讀出來是空的）
        .args(["-y", "-bso0", "-bse2", "-bsp1", "-sccUTF-8"]);
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .stdin(std::process::Stdio::null());
    win::no_window(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("執行 {} 失敗：{e}", exe.display()))?;
    let mut err_pipe = child.stderr.take();
    let err_text = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(e) = err_pipe.as_mut() {
            let _ = e.read_to_end(&mut b);
        }
        String::from_utf8_lossy(&b).into_owned()
    });
    // 進度：-bsp1 會在標準輸出一直印「 37% 1234 - 檔名」，抓最後一個百分比。
    // 標準輸出由另一條執行緒讀（7-Zip 卡住不印東西時，讀取會一直等），這裡只等「取消」和「子程序結束」
    let mut out = child.stdout.take().ok_or("讀不到 7-Zip 的輸出")?;
    let (tx, rx) = std::sync::mpsc::channel::<u64>();
    let reader = std::thread::spawn(move || {
        let pct = regex::Regex::new(r"(\d{1,3})%").expect("regex");
        let mut buf = [0u8; 4096];
        loop {
            match out.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let s = String::from_utf8_lossy(&buf[..n]);
                    if let Some(m) = pct.captures_iter(&s).last() {
                        let _ = tx.send(m[1].parse().unwrap_or(0));
                    }
                }
            }
        }
    });
    let st = loop {
        if stop() {
            // 終止並回收；兩條讀取執行緒在管線關掉後自己結束
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            let _ = err_text.join();
            return Err("已取消".into());
        }
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        match rx.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(p) => progress(p),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            // 讀取執行緒結束了（輸出關掉）：子程序也快結束，別忙等
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    };
    let _ = reader.join();
    if !st.success() {
        let e = err_text.join().unwrap_or_default();
        return Err(format!(
            "7-Zip 解壓失敗（代碼 {}）：{}",
            st.code().unwrap_or(-1),
            e.trim().chars().take(300).collect::<String>()
        ));
    }
    progress(100);
    Ok(())
}

