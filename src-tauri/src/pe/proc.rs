//! Core 程序管理：llama-server 啟動、健康檢查、顯存等待與鎖。

use super::*;
use super::parse::effort_word;

impl Core {
    // ---------------------------------------------------------------- 程序與狀態
    pub fn read_state(&self) -> State {
        let Ok(text) = std::fs::read_to_string(&self.state) else {
            return State::new();
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(s)) if s.get("pid").and_then(py::int).is_some_and(win::pid_alive) => s,
            _ => State::new(),
        }
    }

    pub(super) fn write_state(&self, s: &State) {
        let tmp = self.state.with_extension("json.tmp");
        let r = std::fs::write(&tmp, dumps(&Value::Object(s.clone())))
            .and_then(|_| std::fs::rename(&tmp, &self.state));
        if let Err(e) = r {
            self.log_line(&format!("寫狀態檔失敗：{e}"));
        }
    }

    /// 記錄最後使用時間（閒置自動關閉用）
    pub fn touch(&self) {
        let mut s = self.read_state();
        if !s.is_empty() {
            s.insert("last_used".into(), json!(now()));
            self.write_state(&s);
        }
    }

    pub fn set_busy(&self, n: i64) {
        let mut s = self.read_state();
        if !s.is_empty() {
            s.insert("busy".into(), json!(n.max(0)));
            s.insert("last_used".into(), json!(now()));
            self.write_state(&s);
        }
    }

    pub fn health(&self, timeout: Duration) -> bool {
        health(timeout)
    }

    pub(super) fn log_line(&self, msg: &str) {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.log) {
            let _ = writeln!(
                f,
                "[anima-pe {}] {msg}",
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
            );
        }
    }

    /// log 最後 n 行（llama-server 的輸出也在裡面）
    pub fn log_tail(&self, n: usize) -> String {
        let Ok(mut f) = File::open(&self.log) else {
            return String::new();
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let _ = f.seek(SeekFrom::Start(len.saturating_sub(64 * 1024)));
        let mut buf = vec![];
        if f.read_to_end(&mut buf).is_err() {
            return String::new();
        }
        let text = String::from_utf8_lossy(&buf);
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        lines[lines.len().saturating_sub(n)..].concat()
    }

    /// 關掉 llama-server（不管是誰開的）。回傳是否真的有關到東西
    pub fn stop(&self, reason: &str) -> Result<bool, PeError> {
        let _g = win::FileLock::acquire(&self.lock, Duration::from_secs(180))?;
        Ok(self.stop_locked(reason))
    }

    pub(super) fn stop_locked(&self, reason: &str) -> bool {
        let s = self.read_state();
        crate::diagnostics::event("llm_stop_requested", json!({"reason":reason,"state":s}));
        let mut pids: Vec<i64> = s.get("pid").and_then(py::int).into_iter().collect();
        if let Some(orphan) = win::port_owner(PORT).filter(|o| !pids.contains(o)) {
            pids.push(orphan);
        }
        for &pid in &pids {
            if pid != 0 {
                win::kill(pid);
            }
        }
        let _ = std::fs::remove_file(&self.state);
        if !pids.is_empty() {
            self.log_line(&format!("stop pid={} {reason}", py::repr(&json!(pids))));
        }
        !pids.is_empty()
    }

    /// 產生 llama-server 重用比對鍵：納入完整模型路徑與 mmproj 路徑，確保換目錄同名 GGUF 或補上新 mmproj 一定重啟生效
    pub fn ensure_key(kind: &str, ngl: i64, model: &Path, mmproj: Option<&Path>) -> Value {
        let ctx = if kind == "joy" { 4096 } else if kind.starts_with("adult_vision@") || kind.starts_with("adult@") {
            AGENT_CTX
        } else {
            CTX
        };
        let norm = |p: &Path| {
            std::fs::canonicalize(p)
                .unwrap_or_else(|_| p.to_path_buf())
                .to_string_lossy()
                .into_owned()
        };
        json!({
            "kind": kind,
            "ngl": ngl,
            "model": file_name(model),
            "model_path": norm(model),
            "mmproj_path": mmproj.map(norm).unwrap_or_default(),
            "ctx": ctx,
        })
    }

    pub(super) fn compute_key(kind: &str, ngl: i64, model: &Path, mmproj: Option<&Path>, cfg: AgentCompute) -> Value {
        let mut key = Self::ensure_key(kind, ngl, model, mmproj);
        if matches!(kind, "adult@35b" | "adult_vision@35b") {
            let mut effective = cfg;
            if ngl < 99 || !is_moe(&file_name(model)) {
                effective.cpu_moe = None;
                effective.fit_mib = None;
            }
            if ngl < 99 || is_moe(&file_name(model)) { effective.gpu_layers = None; }
            if ngl == 0 { effective.kv = None; effective.flash = None; }
            if let Some(ctx) = effective.ctx { key["ctx"] = json!(ctx); }
            key["agent_compute"] = json!(effective);
        }
        key
    }

    /// 確保 llama-server 跑著對的模型（kind＝t2i／i2i）和對的 GPU 層數。已經在跑就直接用；不對就重開。
    /// before_start(ngl, 第幾次)：真的要啟動前呼叫（生圖站用來叫 ComfyUI 釋放顯存、等它放完）。
    /// 第一次因為顯存不夠失敗，會用「第 1 次」再叫一次（等久一點）重試一次。回傳 (是否新啟動, 載入秒數)
    pub fn ensure(
        &self,
        kind: &str,
        ngl: i64,
        before_start: impl Fn(i64, u32),
        timeout: Duration,
    ) -> Result<(bool, f64), PeError> {
        let (model, mmproj) = self.model_files(kind, None)?;
        self.ensure_resolved(kind, &model, mmproj.as_deref(), ngl, AgentCompute::default(), before_start, timeout)
    }

    /// 以已鎖定的 (model, mmproj) 路徑啟動或重用 llama-server，避免跨步驟重讀設定造成競態
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure_resolved(
        &self,
        kind: &str,
        model: &Path,
        mmproj: Option<&Path>,
        ngl: i64,
        cfg: AgentCompute,
        before_start: impl Fn(i64, u32),
        timeout: Duration,
    ) -> Result<(bool, f64), PeError> {
        let model_name = file_name(model);
        crate::diagnostics::snapshot("llm_model_requested", &json!({"kind":kind,"gpu_layers_requested":ngl,"model":model,"mmproj":mmproj,"loaded_confirmed":false}));
        let want = Self::compute_key(kind, ngl, model, mmproj, cfg);
        let ctx = want["ctx"].as_i64().unwrap_or(CTX);
        let _g = win::FileLock::acquire(&self.lock, Duration::from_secs(180))?;
        let mut s = self.read_state();
        let same = !s.is_empty()
            && want
                .as_object()
                .into_iter()
                .flatten()
                .all(|(k, v)| s.get(k) == Some(v));
        if same && health(Duration::from_millis(1500)) {
            s.insert("last_used".into(), json!(now()));
            self.write_state(&s);
            crate::diagnostics::event("llm_loaded_confirmed", json!({"reused":true,"state":s}));
            return Ok((false, 0.0));
        }
        let was = if s.is_empty() {
            "沒在跑".to_string()
        } else {
            py::repr(&Value::Object(s.clone()))
        };
        self.stop_locked(&format!("重開：要 {}，原本 {was}", py::repr(&want)));
        before_start(ngl, 0);
        let mut args: Vec<String> = vec![
            "-m".into(),
            model.to_string_lossy().into(),
            "--host".into(),
            HOST.into(),
            "--port".into(),
            PORT.to_string(),
            "-c".into(),
            ctx.to_string(),
            "-ngl".into(),
            ngl.to_string(),
            "--jinja".into(),
            "--no-webui".into(),
            "-np".into(),
            "1".into(),
            "--reasoning-format".into(),
            "deepseek".into(),
        ];
        if let Some(mm) = &mmproj {
            args.extend(["--mmproj".into(), mm.to_string_lossy().into()]);
            if ngl == 0 {
                args.push("--no-mmproj-offload".into());
            }
        }
        apply_compute_args(&mut args, &model_name, ngl, &want);
        let shown: Vec<String> = std::iter::once(file_name(&self.bin))
            .chain(args.iter().map(|a| {
                if Path::new(a).is_absolute() {
                    file_name(Path::new(a))
                } else {
                    a.clone()
                }
            }))
            .collect();
        if !self.bin.exists() {
            self.log_line(&format!("start {}", shown.join(" ")));
            return err(format!(
                "找不到 llama-server.exe（{}）：到「安裝與修復」勾「AI 改寫、生圖助手」安裝",
                self.bin.display()
            ));
        }
        // 顯存不夠（通常是 ComfyUI 還沒放完）：再叫一次釋放、等久一點，重試一次
        let (pid, load) = match self.launch(&args, &shown, kind, timeout) {
            Err(e) if ngl > 0 && vram_short(&self.log_tail(200)) => {
                self.log_line("顯存不夠，再叫 ComfyUI 釋放一次、等久一點重試");
                crate::diagnostics::event("llm_vram_retry", json!({"kind":kind,"model":model_name,"first_error":e.0}));
                before_start(ngl, 1);
                self.launch(&args, &shown, kind, timeout).map_err(|e| {
                    if vram_short(&self.log_tail(200)) {
                        PeError(format!(
                            "顯示卡記憶體不夠，載不下 {model_name}（已經叫 ComfyUI 釋放顯存、等過兩次）。\
                             可以到「設定 → AI 改寫提示詞 → 執行方式」改成「部分放顯卡」或「CPU」，或關掉其他吃顯卡的程式再試。\n{}",
                            e.0
                        ))
                    } else {
                        e
                    }
                })?
            }
            r => r?,
        };
        let mut st = want.as_object().cloned().unwrap_or_default();
        st.insert("pid".into(), json!(pid));
        st.insert("started".into(), json!(now()));
        st.insert("last_used".into(), json!(now()));
        st.insert("busy".into(), json!(0));
        st.insert("load_seconds".into(), json!(py::round(load, 2)));
        self.write_state(&st);
        self.log_line(&format!("ready pid={pid} load={load:.1}s"));
        crate::diagnostics::event("llm_loaded_confirmed", json!({"pid":pid,"model":model_name,"kind":kind,"load_seconds":load}));
        Ok((true, load))
    }

    /// 開一次 llama-server、等到 /health 通。回傳 (pid, 載入秒數)；中途結束或逾時是錯誤（log 最後幾行附在訊息裡）
    pub(super) fn launch(&self, args: &[String], shown: &[String], kind: &str, timeout: Duration) -> Result<(i64, f64), PeError> {
        self.log_line(&format!("start {}", shown.join(" ")));
        crate::diagnostics::snapshot("llm_launch_attempt", &json!({"binary":self.bin,"arguments":args,"kind":kind,"loaded_confirmed":false}));
        let logf = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)
            .map_err(|e| PeError(format!("開不了 log 檔：{e}")))?;
        let logf2 = logf
            .try_clone()
            .map_err(|e| PeError(format!("開不了 log 檔：{e}")))?;
        let t0 = Instant::now();
        let mut cmd = std::process::Command::new(&self.bin);
        cmd.args(args)
            .stdout(logf)
            .stderr(logf2)
            .stdin(std::process::Stdio::null())
            .current_dir(self.bin.parent().unwrap_or(&self.dir));
        win::no_window(&mut cmd);
        // Linux 官方編好的 llama.cpp：libllama、libggml-*、CUDA 執行檔都放在 llama-server 旁邊，要讓它找得到（同雲端那支 LD_LIBRARY_PATH=$PWD）
        if !cfg!(windows) {
            if let Some(dir) = self.bin.parent() {
                let mut v = dir.as_os_str().to_os_string();
                if let Some(old) = std::env::var_os("LD_LIBRARY_PATH").filter(|o| !o.is_empty()) {
                    v.push(":");
                    v.push(old);
                }
                cmd.env("LD_LIBRARY_PATH", v);
            }
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| PeError(format!("llama-server 啟動失敗：{e}")))?;
        let pid = child.id() as i64;
        crate::diagnostics::event("llm_process_started", json!({"pid":pid}));
        // 綁進整個程式共用的 Job：生圖站被強制結束時 llama-server（占顯存）不會變孤兒（閒置自動關靠的是生圖站自己的執行緒）
        crate::job::bind_child(&child);
        if !win::no_throttle(pid) {
            self.log_line("關閉節能限速失敗");
        }
        loop {
            if let Ok(Some(code)) = child.try_wait() {
                crate::diagnostics::event("llm_process_exited", json!({"pid":pid,"exit_code":code.code(),"loaded_confirmed":false}));
                crate::diagnostics::snapshot("llm_startup_error_log", &json!({"scope":"last 64 KiB of shared llama log; may include earlier attempts","text":self.log_tail(2000)}));
                let code = code
                    .code()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "?".into());
                if llama_too_old(&self.log_tail(200)) {
                    return err(format!(
                        "這顆模型要新版 llama.cpp 才讀得動（Qwen4 要 b12969 以後）：到「安裝與修復」重跑一次「AI 改寫、生圖助手」，會自動更新 llama.cpp。log 最後幾行：\n{}",
                        self.log_tail(15)
                    ));
                }
                return err(format!(
                    "llama-server 啟動失敗（結束碼 {code}）。log 最後幾行：\n{}",
                    self.log_tail(15)
                ));
            }
            if health(Duration::from_secs(1)) {
                break;
            }
            if t0.elapsed() > timeout {
                win::kill(pid);
                crate::diagnostics::snapshot("llm_startup_timeout_log", &json!({"scope":"last 64 KiB of shared llama log","text":self.log_tail(2000)}));
                return err(format!(
                    "llama-server {} 秒內沒有載入完成，已關閉。log 最後幾行：\n{}",
                    timeout.as_secs(),
                    self.log_tail(15)
                ));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        Ok((pid, t0.elapsed().as_secs_f64()))
    }
}

/// 檔名看起來是 MoE：有「A3B」「A22B」這種「啟用參數量」的字（Qwen4-35B-A3B、Qwen3.6-35B-A3B 只有約 3B 參數在算）
pub fn is_moe(name: &str) -> bool {
    name.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| w.len() > 2 && w.starts_with('a') && w.ends_with('b') && w[1..w.len() - 1].bytes().all(|c| c.is_ascii_digit()))
}

/// 檔名裡的 Qwen 系列：「Qwen4-35B-A3B…」→ qwen4、「Qwen3.6-35B…」→ qwen3.6；沒寫版本號或不是 Qwen＝None。
/// 2026-12-12 使用者：「不規定要哪個版本的，只要是 qwen4 35b 的那個就能支援，包含其他模型也是同樣標準」——認系列和大小，不認作者、量化、檔名後綴
pub(super) fn qwen_family(name: &str) -> Option<String> {
    let n = name.to_lowercase();
    let i = n.find("qwen")? + 4;
    let v: String = n[i..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let v = v.trim_end_matches('.');
    (!v.is_empty()).then(|| format!("qwen{v}"))
}

/// Qwen 版本（主版號, 小版號），挑模型時新版優先；不是 Qwen＝(0, 0)
pub(super) fn qwen_version(name: &str) -> (u32, u32) {
    let Some(f) = qwen_family(name) else { return (0, 0) };
    let mut it = f[4..].split('.').map(|x| x.parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// 分檔編號：「…-00002-of-00003.gguf」→ (2, 3)
pub(super) fn split_part(name: &str) -> Option<(u32, u32)> {
    let n = name.to_lowercase();
    let stem = n.strip_suffix(".gguf").unwrap_or(&n);
    let (head, total) = stem.rsplit_once("-of-")?;
    Some((head.rsplit('-').next()?.parse().ok()?, total.parse().ok()?))
}

/// 不是拿來對話的附屬 .gguf：分檔的第 2 片以後（llama.cpp 指第 1 片會自己接著讀；Qwen4 的第 2 片是 n-gram 查詢表）、
/// MTP／DFlash 草稿頭、imatrix、LoRA 轉接檔（AtomicChat、unsloth、ggml-org 的 Qwen4 repo 都附這些）
pub(super) fn is_aux_gguf(name: &str) -> bool {
    let n = name.to_lowercase();
    split_part(&n).is_some_and(|(k, _)| k != 1)
        || n.starts_with("mtp-")
        || n.starts_with("dflash-")
        || n.contains("imatrix")
        || name_words(&n).contains("lora")
}

/// 35B 那一類裡挑一顆：Qwen 新版優先（Qwen4 → Qwen3.6 → …），同版 MoE 優先，再來別家的 MoE／30B 以上
pub(super) fn pick_big(files: &[PathBuf]) -> Option<PathBuf> {
    files
        .iter()
        .filter(|p| is_big_brain(&file_name(p)))
        .min_by_key(|p| {
            let n = file_name(p);
            (std::cmp::Reverse(qwen_version(&n)), !is_moe(&n), (*p).clone())
        })
        .cloned()
}

/// 9B 那一類：2026-10-29 擂台贏的 DavidAU Defiant Fable 有就優先，再來 Huihui abliterated、任何一顆 Qwen3.5，
/// 最後任何一顆小的 Qwen（新版優先）
pub(super) fn pick_small(files: &[PathBuf]) -> Option<PathBuf> {
    let pick = |want: &dyn Fn(&str) -> bool| files.iter().find(|p| want(&file_name(p).to_lowercase())).cloned();
    pick(&|n| n.contains("qwen3.5") && n.contains("defiant-fable"))
        .or_else(|| pick(&|n| n.contains("qwen3.5") && n.contains("abliterated")))
        .or_else(|| pick(&|n| n.contains("qwen3.5") && !is_big_brain(n)))
        .or_else(|| {
            files
                .iter()
                .filter(|p| !is_big_brain(&file_name(p)) && qwen_family(&file_name(p)).is_some())
                .min_by_key(|p| (std::cmp::Reverse(qwen_version(&file_name(p))), (*p).clone()))
                .cloned()
        })
}

/// 沿用同一份啟動比對資料，確保改參數後不會誤用先前的程序。
pub(super) fn apply_compute_args(args: &mut Vec<String>, model_name: &str, ngl: i64, want: &Value) {
    if ngl == 0 {
        args.extend(["--device".into(), "none".into()]); // 真正的 CPU 模式：連提示詞處理都不碰顯卡
    } else if is_moe(model_name) {
        // -ncmoe 指定前 N 層的專家權重留在 CPU，其餘由 llama.cpp 分配。
        let i = args.iter().position(|a| a == "-ngl").expect("-ngl") + 1;
        if let Some(margin) = want["agent_compute"]["fit_mib"].as_u64() {
            // --fit 只會調整未指定的參數。保留固定上下文，移除 -ngl，略過 -ncmoe。
            args.drain(i - 1..=i);
            let reserve = margin + if args.iter().any(|s| s == "--mmproj") { 1024 } else { 0 };
            args.extend(["--fit".into(), "on".into(), "--fit-target".into(), reserve.to_string()]);
        } else {
            args[i] = "99".into();
            let cpu_layers = want["agent_compute"]["cpu_moe"].as_i64().unwrap_or_else(|| moe_cpu_layers(model_name, ngl));
            args.extend(["-ncmoe".into(), cpu_layers.to_string()]);
        }
    } else if let Some(layers) = want["agent_compute"]["gpu_layers"].as_u64() {
        if let Some(i) = args.iter().position(|s| s == "-ngl") { args[i+1] = layers.to_string(); }
        if layers == 0 && args.iter().any(|s| s == "--mmproj") { args.push("--no-mmproj-offload".into()); }
    }
    let cfg = &want["agent_compute"];
    if ngl > 0 && (is_moe(model_name) || cfg["kv"].is_number() || cfg["flash"].is_boolean()) {
        let cache = match cfg["kv"].as_u64() { Some(4) => "q4_0", Some(16) => "f16", _ => "q8_0" };
        let fa = if cfg["flash"] == false { "off" } else { "on" };
        args.extend(["-ctk", cache, "-ctv", cache, "-fa", fa].map(String::from));
    }
    for (opt, flag) in [("threads", "-t"), ("batch_threads", "-tb")] {
        if let Some(n) = want["agent_compute"][opt].as_u64() {
            args.extend([flag.to_owned(), n.to_string()]);
        }
    }
}

/// Qwen4 35B 預設保守配置。8GB 卡純文字短測 37 可跑，看圖另測。
pub(super) fn moe_cpu_layers(model_name: &str, ngl: i64) -> i64 {
    if ngl < 99 || qwen_version(model_name).0 >= 4 {
        99
    } else {
        MOE_CPU_LAYERS
    }
}

/// llama-server 這次啟動是不是因為 llama.cpp 太舊、不認得模型才失敗（Qwen4 要 b12969 以後；舊的 b11505 報 unknown pre-tokenizer type: 'qwen4'）
pub fn llama_too_old(log: &str) -> bool {
    let last = log.rfind("] start ").map_or(log, |i| &log[i..]).to_lowercase();
    ["unknown pre-tokenizer type", "unknown model architecture"].iter().any(|k| last.contains(k))
}

/// 算「35B 那一類」的大腦（助手選 35B 時用）：MoE，或檔名寫了 30B 以上
pub(super) fn is_big_brain(name: &str) -> bool {
    let n = name.to_lowercase();
    is_moe(&n) || n.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w.strip_suffix('b').and_then(|d| d.parse::<u32>().ok()).is_some_and(|b| b >= 30))
}

/// 看圖檔要跟模型同一個系列：Qwen 照版本（qwen4／qwen3.6／qwen3.5…），別家用檔名第一個像名字的字（gemma、llama、mistral…）
pub(super) fn mmproj_family(model: &Path) -> String {
    let n = file_name(model).to_lowercase();
    if let Some(f) = qwen_family(&n) {
        return f;
    }
    n.split(|c: char| !c.is_ascii_alphanumeric())
        .find(|w| w.len() >= 3 && w.chars().next().is_some_and(|c| c.is_ascii_alphabetic()))
        .unwrap_or("mmproj")
        .to_string()
}

/// 模型配哪個看圖檔：同系列裡挑檔名跟模型最像的（同系列有好幾個不同人做的看圖檔時，免得照字母排序配到別人的）
pub(super) fn pair_mmproj(model: &Path, mmprojs: &[PathBuf], roots: &[PathBuf]) -> Option<PathBuf> {
    let fam = mmproj_family(model);
    let words = name_words(&file_name(model));
    let qwen = qwen_family(&file_name(model)).is_some();
    // Qwen 要版本一模一樣（qwen4 的看圖檔不能配 qwen4.5）；別家照舊看檔名有沒有那個字
    let same = |p: &PathBuf| {
        let n = file_name(p).to_lowercase();
        if qwen { qwen_family(&n).as_deref() == Some(fam.as_str()) } else { n.contains(&fam) }
    };
    let mut mm: Vec<&PathBuf> = mmprojs.iter().filter(|p| same(p)).collect();
    if mm.is_empty() {
        // 沒寫系列的看圖檔（unsloth、SC117 的 Qwen4 repo 都叫 mmproj-F16.gguf）：放在模型自己的資料夾或上一層（整個 repo 下載下來的樣子），
        // 而且那個資料夾名字有這個系列，才算這顆的；直接丟在 LLM 根目錄（roots）的不知道是誰的，不配
        let dir_of = |p: &Path| p.parent().map(Path::to_path_buf);
        let near: Vec<PathBuf> = [dir_of(model), dir_of(model).and_then(|d| dir_of(&d))].into_iter().flatten().collect();
        mm = mmprojs
            .iter()
            .filter(|p| {
                let n = file_name(p).to_lowercase();
                let unnamed = if qwen { qwen_family(&n).is_none() } else { !n.contains(&fam) };
                let dir = p.parent().map(Path::to_path_buf);
                unnamed && dir.as_ref().is_some_and(|d| near.contains(d) && !roots.contains(d) && file_name(d).to_lowercase().contains(&fam))
            })
            .collect();
    }
    mm.sort_by_key(|p| (std::cmp::Reverse(name_words(&file_name(p)).intersection(&words).count()), (*p).clone()));
    mm.first().map(|p| (*p).clone())
}

/// 讀系統提示詞檔：換行統一成 \n（跟 Python 文字模式讀檔一樣）：git 在 Windows checkout 可能把 .txt 換成 CRLF
pub(super) fn read_prompt(p: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(p).map(|s| strip(&s).replace("\r\n", "\n"))
}

/// 檔名拆成小寫的字（配看圖檔用）：「Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf」→ huihui、qwen3、5、9b、abliterated…
pub(super) fn name_words(name: &str) -> std::collections::HashSet<String> {
    name.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty() && *w != "gguf" && *w != "mmproj").map(str::to_string).collect()
}

/// 意思座標模型（不是拿來對話的 LLM）
pub fn is_embedding(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("embedding") && !n.contains("mmproj")
}

/// llama-server 這次啟動（log 裡最後一個「] start 」之後）是不是顯存不夠才失敗的。
/// Vulkan（A 卡、Intel）是 ErrorOutOfDeviceMemory／unable to allocate，CUDA 是 cudaMalloc failed: out of memory
pub fn vram_short(log: &str) -> bool {
    let last = log.rfind("] start ").map_or(log, |i| &log[i..]).to_lowercase();
    ["erroroutofdevicememory", "out of memory", "unable to allocate", "failed to allocate"]
        .iter()
        .any(|k| last.contains(k))
}

/// 載入這顆模型大概要多少顯存（等 ComfyUI 讓位時「夠了就走」用；估多估少都只影響等多久）
pub fn vram_need(model_bytes: u64, mmproj_bytes: u64, moe: bool, ngl: i64) -> u64 {
    const G: u64 = 1 << 30;
    match (moe, ngl >= 99) {
        (true, true) => 8 * G,
        (true, false) => 3 * G + G / 2,
        (false, _) => model_bytes + mmproj_bytes + G + G / 2,
    }
}

/// POST /free 之後等顯存真的放出來。ComfyUI 的 /free 只是設旗標就回 200，卸載在它的背景執行緒做，
/// 所以要一直看剩下的顯存：夠了（enough）、一段時間都沒再增加（stable：放完了，再等也沒用）、到上限（timeout）就走
pub struct VramWait {
    pub(super) need: u64,
    pub(super) max: Duration,
    pub(super) settle: Duration,
    /// (秒, 剩下的顯存)
    pub(super) seen: Vec<(f64, u64)>,
}

impl VramWait {
    pub fn new(need: u64, max: Duration, settle: Duration) -> VramWait {
        VramWait { need, max, settle, seen: vec![] }
    }

    pub fn push(&mut self, t: f64, free: u64) -> Option<&'static str> {
        self.seen.push((t, free));
        if free >= self.need {
            return Some("enough");
        }
        if t >= self.max.as_secs_f64() {
            return Some("timeout");
        }
        // 最後一次「明顯增加」（多 64MB 以上）之後過了 settle 秒都沒再增加
        const STEP: u64 = 64 << 20;
        let mut since = self.seen[0].0;
        for w in self.seen.windows(2) {
            if w[1].1 > w[0].1 + STEP {
                since = w[1].0;
            }
        }
        (t - since >= self.settle.as_secs_f64()).then_some("stable")
    }
}

/// 助手選了 35B，實際找到的卻是別顆（機器上沒有 35B 就會用 9B）
pub fn brain_fell_back(brain: &str, model: &str) -> bool {
    brain == "35b" && !is_moe(model)
}

/// MoE（35B-A3B）照模型卡「不思考」的建議加 presence_penalty 1.5：不加的話偶爾會一直重複同樣的句子寫到上限
/// （2026-10-10 實測 16 次：不加最長 1097 token，加了 204～450）
pub fn tune_for(model: &str, mut p: Value) -> Value {
    if model.to_ascii_lowercase().contains("qwen4") && p["chat_template_kwargs"].is_object() {
        let budget = p["thinking_budget_tokens"].as_i64();
        if budget.is_some() || p["chat_template_kwargs"]["enable_thinking"] == false {
            p["chat_template_kwargs"]["reasoning_effort"] = json!(effort_word(budget));
        }
    }
    if is_moe(model) {
        p["presence_penalty"] = json!(1.5);
    }
    p
}

pub(super) fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// GET /health 回 200＝模型載入完成（載入中是 503）。用最陽春的 HTTP，不需要 async
pub(super) fn health(timeout: Duration) -> bool {
    use std::net::{SocketAddr, TcpStream};
    let addr: SocketAddr = ([127, 0, 0, 1], PORT).into();
    let Ok(mut s) = TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    if s.write_all(
        format!("GET /health HTTP/1.1\r\nHost: {HOST}:{PORT}\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    )
    .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 64];
    let mut n = 0;
    while n < 12 {
        match s.read(&mut buf[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    let line = String::from_utf8_lossy(&buf[..n]);
    line.split_whitespace().nth(1) == Some("200")
}
