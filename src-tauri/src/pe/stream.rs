//! Service 串流與改寫管線（串流 llama-server、重試與解析）。

use super::*;
use super::request::general_kind;
use super::parse::{FENCE, THINK, api_effort, append_text, budget_payload, context_overflow, effort_word, fit_context, request_budget, rewrite_model_name, sha256_hex, via};
use super::proc::file_name;
use super::service::{Emitter, Waiting};
use super::chat::run_blocking;

impl Service {
    // ---------------------------------------------------------------- 串流到 llama-server
    /// 送出請求、邊收邊轉給網頁。zh＝中文摘要：內容改送 zh_delta、思考不送。回傳 (內容, 思考, timings)
    pub(super) async fn chat(
        &self,
        core: &Core,
        body: &Value,
        em: &Emitter,
        zh: bool,
    ) -> Result<(String, String, Value), Fail> {
        let Some(v) = via() else {
            return self.chat_at(&core.url(), None, body, em, zh).await;
        };
        let mut b = body.clone();
        if v.preset.is_some() {
            b["messages"] = crate::brains::apply(v.preset.as_ref(), &body["messages"], crate::brains::format_note("rewrite"));
        }
        let params = v.preset.as_ref().map(|p| p.params.clone()).unwrap_or_default();
        match &v.remote {
            Some(r) if r.api => {
                let t = b["temperature"].as_f64().unwrap_or(0.7);
                let mt = b["max_tokens"].as_i64().unwrap_or(4096);
                let budget = b["thinking_budget_tokens"].as_i64();
                let mut ab = api_body(&r.model, &b["messages"], t, mt, budget.is_some());
                crate::brains::apply_params(&mut ab, &params, true);
                api_effort(r, &mut ab, budget);
                let (text, think, t) = self.send_api(r, ab, em, zh).await?;
                Ok((crate::brains::with_prefill(v.preset.as_ref(), &text), think, t))
            }
            Some(r) => {
                crate::brains::apply_params(&mut b, &params, false);
                b["model"] = json!(r.model);
                if let Some(m) = b.as_object_mut().filter(|_| r.key.is_some() || r.model != "remote-a3b") {
                    for k in ["timings_per_token", "repeat_penalty", "thinking_budget_tokens", "logit_bias"] {
                        m.remove(k);
                    }
                }
                self.chat_at(&r.base, r.key.as_deref(), &b, em, zh).await
            }
            None => {
                crate::brains::apply_params(&mut b, &params, false);
                self.chat_at(&core.url(), None, &b, em, zh).await
            }
        }
    }

    /// 同 chat，送到指定的 OpenAI 相容網址（雲端助手：SSH 通道的 llama-server，或使用者填的網址＋金鑰）
    pub(super) async fn chat_at(
        &self,
        base: &str,
        key: Option<&str>,
        body: &Value,
        em: &Emitter,
        zh: bool,
    ) -> Result<(String, String, Value), Fail> {
        self.chat_via(&self.http, base, key, body, em, zh).await
    }

    /// 送一次；伺服器說超過上下文就照 fit_context 收小再送（最多幾次，收不動就把原本的錯誤交出去）
    pub(super) async fn chat_via(
        &self,
        http: &reqwest::Client,
        base: &str,
        key: Option<&str>,
        body: &Value,
        em: &Emitter,
        zh: bool,
    ) -> Result<(String, String, Value), Fail> {
        let mut smaller: Option<Value> = None;
        for _ in 0..12 {
            let b = smaller.as_ref().unwrap_or(body);
            match self.chat_once(http, base, key, b, em, zh).await {
                Err(Fail::Error(e)) => {
                    let mut nb = b.clone();
                    if !fit_context(&mut nb, &e) {
                        if context_overflow(&e) {
                            return Err(Fail::Error(format!("模型無法容納這次的完整內容。已保留對話和附圖，可換容量更大的模型，或另開對話。原始訊息｜{e}")));
                        }
                        return Err(Fail::Error(e));
                    }
                    em.emit("status", json!({"phase": "generating", "msg": "保留完整對話與附圖，縮短回答上限後重試…"})).await?;
                    smaller = Some(nb);
                }
                other => return other,
            }
        }
        self.chat_once(http, base, key, smaller.as_ref().unwrap_or(body), em, zh).await
    }

    pub(super) async fn chat_once(
        &self,
        http: &reqwest::Client,
        base: &str,
        key: Option<&str>,
        body: &Value,
        em: &Emitter,
        zh: bool,
    ) -> Result<(String, String, Value), Fail> {
        if let Some(run)=crate::diagnostics::current() {
            crate::diagnostics::remember_secret(&run.store,key);
            run.snapshot("llm_request",body);
        }
        let mut req = http.post(chat_url(base)).json(body);
        if let Some(k) = key.filter(|k| !k.is_empty()) {
            req = req.bearer_auth(k);
        }
        let r = req
            .send()
            .await
            .map_err(|e| Fail::Error(format!("連不到 llama-server：{}", e.without_url())))?;
        let status = r.status();
        if status.as_u16() >= 400 {
            let text = r.text().await.unwrap_or_default();
            return Err(Fail::Error(format!(
                "llama-server 回應 {}：{}",
                status.as_u16(),
                text.chars().take(300).collect::<String>()
            )));
        }
        let (mut content, mut reasoning, mut timings) = (String::new(), String::new(), json!({}));
        let mut stream = r.bytes_stream();
        let mut buf: Vec<u8> = vec![];
        let mut finished = false;
        let (mut refusal, mut finish_reason) = (String::new(), String::new());
        // 上次檢查鬼打牆時的長度：每多 256 個位元組看一次
        let mut seen = (0, 0);
        while !finished {
            let chunk = tokio::select! {
                _ = em.cancel.cancelled() => return Err(Fail::Cancelled),
                c = stream.next() => c,
            };
            let last = match chunk {
                Some(Ok(b)) => {
                    buf.extend_from_slice(&b);
                    false
                }
                Some(Err(e)) => return Err(Fail::Error(format!("llama-server 連線中斷：{}", e.without_url()))),
                None => true,
            };
            // 一行一行處理；最後一段沒有換行也要處理
            let mut lines: Vec<Vec<u8>> = vec![];
            while let Some(i) = buf.iter().position(|&c| c == b'\n') {
                lines.push(buf.drain(..=i).collect());
            }
            if last && !buf.is_empty() {
                lines.push(std::mem::take(&mut buf));
            }
            for raw in lines {
                em.check()?;
                let raw_s = String::from_utf8_lossy(&raw);
                let sline = strip(&raw_s);
                if let Some(data) = sline.strip_prefix("data:").map(strip).filter(|d| *d != "[DONE]") {
                    if let Ok(j) = serde_json::from_str::<Value>(data) {
                        if let Some(ch) = j.get("choices").and_then(Value::as_array).and_then(|a| a.first()) {
                            if let Some(r) = ch.get("delta").and_then(|d| d.get("refusal")).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                                refusal.push_str(r);
                            }
                            if let Some(fr) = ch.get("finish_reason").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                                finish_reason = fr.to_string();
                            }
                        }
                    }
                }
                match sse_delta(sline) {
                    Some(Delta::Content(t)) => {
                        content.push_str(&t);
                        em.emit(if zh { "zh_delta" } else { "content" }, json!({"text": t}))
                            .await?;
                    }
                    Some(Delta::Reasoning(t)) => {
                        reasoning.push_str(&t);
                        if !zh {
                            em.emit("reasoning", json!({"text": t})).await?;
                        }
                    }
                    Some(Delta::Refusal(_) | Delta::FinishReason(_)) => {}
                    Some(Delta::Timings(v)) => timings = v,
                    Some(Delta::Done) => {
                        finished = true;
                        break;
                    }
                    None => {}
                }
            }
            finished |= last;
            if !finished && (content.len() >= seen.0 + 256 || reasoning.len() >= seen.1 + 256) {
                seen = (content.len(), reasoning.len());
                if looping(&content) || looping(&reasoning) {
                    // 斷線 llama-server 就停；寫到一半的交給呼叫的人照常解析（第一份通常是完整的，壞了就照原本的規則重試）
                    eprintln!("模型一直重複同一段，提早停下（內容 {} 字、思考 {} 字）", content.chars().count(), reasoning.chars().count());
                    em.emit("status", json!({"phase": "loop", "msg": "模型開始一直重複同一段，先停下來"})).await?;
                    break;
                }
            }
        }
        crate::diagnostics::snapshot("llm_response", &json!({"content":content,"timings":timings,"finish_reason":finish_reason,"visible_reasoning_chars":reasoning.chars().count()}));
        if !refusal.trim().is_empty() || finish_reason == "content_filter" {
            return Err(Fail::Error(format!("模型拒絕回覆（{}）", if !refusal.trim().is_empty() { refusal.trim() } else { "content_filter" })));
        }
        Ok((content, reasoning, timings))
    }

    /// 排隊拿改寫鎖；排隊時每秒送一次心跳，網頁關掉或取消就放棄
    pub(super) async fn acquire(&self, em: &Emitter) -> Result<OwnedMutexGuard<()>, Fail> {
        if self.locked() {
            em.emit(
                "status",
                json!({"phase": "queued", "msg": "前面還有改寫在跑，排隊中…"}),
            )
            .await?;
        }
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let _w = Waiting(&self.waiting);
        loop {
            em.check()?;
            match tokio::time::timeout(Duration::from_secs(1), self.lock.clone().lock_owned()).await
            {
                Ok(g) => return Ok(g),
                Err(_) => em.emit("ping", json!({})).await?,
            }
        }
    }

    /// 確保 llama-server 跑著對的模型；GPU 模式先等生圖任務跑完（8GB 放不下兩邊）。回傳載入秒數
    pub(super) async fn ensure(
        &self,
        core: &Arc<Core>,
        kind: &str,
        ngl: i64,
        em: &Emitter,
    ) -> Result<f64, Fail> {
        if via().is_some_and(|v| v.remote.is_some()) { return Ok(0.0); }
        let (c, k) = (core.clone(), kind.to_string());
        let (model, mm) = run_blocking(move || c.model_files(&k, None)).await?;
        self.ensure_profiled(core, kind, (&model, mm.as_deref()), ngl, em).await.map(|(load, _)| load)
    }

    pub(super) async fn ensure_with_files(
        &self,
        core: &Arc<Core>,
        kind: &str,
        resolved: (&Path, Option<&Path>),
        ngl: i64,
        em: &Emitter,
        cfg: AgentCompute,
    ) -> Result<f64, Fail> {
        // 這次改寫走外接 API／雲端：不用載本機模型
        if via().is_some_and(|v| v.remote.is_some()) {
            return Ok(0.0);
        }
        if ngl > 0 {
            let mut notified = false;
            loop {
                let l = self.comfy.live();
                if l.running.is_none() && l.queue_remaining == 0 {
                    break;
                }
                if !notified {
                    em.emit("status", json!({"phase": "wait_gen", "msg": "生圖任務還在跑，等它跑完再改寫（8GB 顯卡放不下兩邊）…"})).await?;
                    notified = true;
                }
                em.check()?;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
        let (model_path, mmproj_path) = (resolved.0.to_path_buf(), resolved.1.map(Path::to_path_buf));
        let c = core.clone();
        let want_key = Core::compute_key(kind, ngl, &model_path, mmproj_path.as_deref(), cfg);
        let ready = run_blocking(move || {
            let st = c.read_state();
            !st.is_empty()
                && want_key
                    .as_object()
                    .into_iter()
                    .flatten()
                    .all(|(k, v)| st.get(k) == Some(v))
                && c.health(Duration::from_millis(1500))
        })
        .await;
        if !ready {
            let how = if ngl == 0 {
                "CPU".to_string()
            } else if ngl >= 99 {
                "GPU".to_string()
            } else {
                format!("GPU {ngl} 層")
            };
            em.emit(
                "status",
                json!({"phase": "loading", "msg": format!("載入改寫模型（{kind}，{how}）…")}),
            )
            .await?;
        }
        // 這顆模型大概要多少顯存：ComfyUI 放出這麼多就不用再等
        let need = {
            let (m, mm) = (model_path.clone(), mmproj_path.clone());
            run_blocking(move || {
                let size = |p: &Path| std::fs::metadata(p).map_or(0, |x| x.len());
                vram_need(size(&m), mm.as_deref().map_or(0, size), is_moe(&file_name(&m)), ngl)
            })
            .await
        };
        let (c, kind, comfy, rt, log) = (
            core.clone(),
            kind.to_string(),
            self.comfy.clone(),
            tokio::runtime::Handle::current(),
            core.clone(),
        );
        // 在 llama-server 啟動前（背景執行緒）叫 ComfyUI 卸載模型、釋放顯存。/free 只是設旗標就回 200，
        // 真的卸載在 ComfyUI 的背景執行緒，所以要看 /system_stats 等它放完（2026-10-26 A 卡朋友固定等 1 秒會爆顯存）
        let free_comfy = move |ngl: i64, attempt: u32| {
            if ngl == 0 {
                return;
            }
            let body = json!({"unload_models": true, "free_memory": true});
            match rt.block_on(tokio::time::timeout(
                Duration::from_secs(15),
                comfy.post("/free", &body),
            )) {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => return eprintln!("ComfyUI /free 失敗：{e}"),
                Err(_) => return eprintln!("ComfyUI /free 失敗：逾時"),
            }
            let (max, settle) = if attempt == 0 { (20, 4) } else { (45, 8) };
            let mut w = VramWait::new(need, Duration::from_secs(max), Duration::from_secs(settle));
            let t0 = Instant::now();
            let why = loop {
                let stats = rt.block_on(tokio::time::timeout(Duration::from_secs(3), comfy.get("/system_stats")));
                // 別的程式也能用的顯存＝vram_free 扣掉 PyTorch 自己快取著的那份
                let free = stats.ok().and_then(Result::ok).and_then(|s| {
                    let d = s["devices"].get(0)?;
                    Some(d["vram_free"].as_u64()?.saturating_sub(d["torch_vram_free"].as_u64().unwrap_or(0)))
                });
                let Some(free) = free else {
                    std::thread::sleep(Duration::from_secs(if attempt == 0 { 1 } else { 3 }));
                    break "no_stats";
                };
                if let Some(why) = w.push(t0.elapsed().as_secs_f64(), free) {
                    log.log_line(&format!("等 ComfyUI 讓出顯存：{why}，剩 {:.1}GB／要約 {:.1}GB，{:.1} 秒", free as f64 / 1e9, need as f64 / 1e9, t0.elapsed().as_secs_f64()));
                    break why;
                }
                std::thread::sleep(Duration::from_millis(500));
            };
            crate::diagnostics::event("comfy_vram_wait", json!({"attempt": attempt, "result": why, "need": need, "seconds": t0.elapsed().as_secs_f64()}));
        };
        let (started, load) = run_blocking(move || {
            c.ensure_resolved(
                &kind,
                &model_path,
                mmproj_path.as_deref(),
                ngl,
                cfg,
                free_comfy,
                Duration::from_secs(180),
            )
        })
        .await?;
        if started {
            self.push_status();
        }
        Ok(load)
    }

    /// （持有改寫鎖時呼叫）送出請求；JSON 壞掉就換種子重試一次。回傳 (原始輸出, 思考, timings, 解析結果)
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn generate(
        &self,
        core: &Core,
        msgs: &Value,
        task: &str,
        prev: &str,
        temperature: f64,
        seed: i64,
        think: Option<i64>,
        kind: &str,
        request: &str,
        em: &Emitter,
    ) -> Result<(String, String, Value, Option<Parsed>), Fail> {
        let (mut raw, mut reasoning, mut timings, mut parsed) =
            (String::new(), String::new(), json!({}), None);
        // 通用模型（Anima、Qwen 反推走這條）是 MoE 時要加 presence_penalty，跟聊天一樣
        let model_name = if matches!(kind, "adult" | "adult_vision") {
            rewrite_model_name(core, kind).unwrap_or_default()
        } else {
            String::new()
        };
        let mut msgs = msgs.clone();
        core.set_busy(1);
        let r: Result<(), Fail> = async {
            for attempt in 0..2 {
                if attempt > 0 {
                    em.emit(
                        "status",
                        json!({"phase": "retry", "msg": "輸出格式壞掉，換個種子重試一次…"}),
                    )
                    .await?;
                    em.emit("reset", json!({})).await?;
                }
                em.emit("status", json!({"phase": "generating", "msg": "改寫中…"}))
                    .await?;
                let (reply, spent) = format_attempt(attempt, self
                    .chat(
                        core,
                        &tune_for(
                            &model_name,
                            with_think_budget(
                                payload(
                                    &msgs,
                                    temperature,
                                    seed + attempt,
                                    think.is_some(),
                                    Some(official_max_tokens(kind)),
                                    true,
                                ),
                                think,
                            ),
                        ),
                        em,
                        false,
                    )).await;
                (raw, reasoning, timings) = reply?;
                parsed = parse_output(&raw, task, prev);
                if let Some(p) = &parsed {
                    let missing = missing_visible_text(&p.prompt, request);
                    if !missing.is_empty() {
                        if let Some(a) = msgs.as_array_mut() {
                            a.push(json!({"role":"assistant","content":raw}));
                            a.push(json!({"role":"user","content":format!("Your rewritten prompt omitted these exact strings to display in the image: {}. Include every string verbatim, in quotes, at its requested position. Return the complete corrected JSON.", dumps(&json!(missing)))}));
                        }
                        parsed = None;
                        if spent { break; }
                        continue;
                    }
                }
                // Anima 只給 tag、沒寫英文句子：換種子再寫一次，第二次還是沒有就用這份
                if task == "anima"
                    && attempt == 0
                    && !spent
                    && parsed.as_ref().is_some_and(|p| !anima_has_sentences(&p.prompt))
                {
                    eprintln!("Anima 改寫沒有英文句子，換種子重寫");
                    continue;
                }
                if parsed.is_some() || spent {
                    break;
                }
                eprintln!(
                    "改寫輸出無法解析：{:?}",
                    raw.chars().take(300).collect::<String>()
                );
            }
            Ok(())
        }
        .await;
        core.set_busy(0);
        r?;
        Ok((raw, reasoning, timings, parsed))
    }

    /// 一次改寫。回傳結果（給網頁的 result 事件）
    pub(super) async fn rewrite(&self, core: &Arc<Core>, body: &Value, em: &Emitter) -> Result<Value, Fail> {
        let s = |k: &str| match body.get(k) {
            Some(Value::String(v)) => strip(v).to_string(),
            Some(v) if truthy(Some(v)) => str_of(v),
            _ => String::new(),
        };
        let task = match body.get("task") {
            None => "t2i".to_string(),
            Some(v) => str_of(v),
        };
        if !TASKS.contains(&task.as_str()) {
            return Err(Fail::Error(format!("未知的改寫類型：{task}")));
        }
        let (mut idea, mut prev, mut instruction) = (s("idea"), s("prev"), s("instruction"));
        let last_version = prev.clone();
        // 微調＝「原本的想法＋調整指令」合成一句新想法，照原本的類型（base）重新改寫一次。
        // 改寫模型（Qwen-Image 2.1 PE）只學過「簡短想法 → 完整提示詞」和「改圖指令 → 精確指令」兩種工作；
        // 舊版叫它回逐段補丁，2026-10-09 實測會寫出「換成一字不改的原文、刪除欄位寫文字」這種補丁，
        // 新舊段落並存。官方範例和社群工具也都沒有多輪修改，所以新版不再用補丁（apply_patch 只留著跟 pe_core.py 對照）
        let mut refined: Option<String> = None;
        let task = if task == "refine" {
            let source = if idea.is_empty() {
                prev.clone()
            } else {
                idea.clone()
            };
            if source.is_empty() || instruction.is_empty() {
                return Err(Fail::Error(
                    "微調需要原本的想法（或上一版）和調整指令".into(),
                ));
            }
            idea = merge_request(&source, &instruction);
            (prev, instruction) = (String::new(), String::new());
            refined = Some(idea.clone());
            match body.get("base").map(str_of).as_deref() {
                Some(b @ ("t2i" | "anima" | "i2i" | "adult")) => b.to_string(),
                _ => "t2i".to_string(),
            }
        } else {
            task
        };
        let captioning = task == "caption" || task == "caption_qwen";
        if captioning {
            let tags: Vec<String> = body.get("tags").and_then(Value::as_array).into_iter().flatten().map(str_of).collect();
            (prev, instruction) = (String::new(), caption_hint(&tags));
        }
        if !captioning && idea.is_empty() {
            return Err(Fail::Error("請先輸入想法".into()));
        }
        if task == "adult" {
            return self.adult(core, body, &idea, refined, em).await;
        }
        let mut names: Vec<String> = body
            .get("images")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|n| truthy(Some(n)))
            .map(str_of)
            .take(10)
            .collect();
        if task == "i2i" && names.is_empty() {
            return Err(Fail::Error("圖生圖類的改寫需要參考圖".into()));
        }
        if captioning {
            if names.is_empty() {
                return Err(Fail::Error("寫說明需要一張圖".into()));
            }
            names.truncate(1);
        }
        let images = if names.is_empty() {
            vec![]
        } else {
            let dir = self.input_dir.clone();
            run_blocking(move || Service::load_images(&dir, &names)).await?
        };
        let temperature = match body.get("temperature") {
            None => py::float(&self.opt("pe_temperature")).unwrap_or(1.0),
            Some(v) => py::float(v).ok_or_else(|| Fail::Error("temperature 要是數字".into()))?,
        };
        let seed = match py::or(body.get("seed"), None) {
            None => 0,
            Some(v) => py::int(v).ok_or_else(|| Fail::Error("seed 要是整數".into()))?,
        };
        let think = if body.get("effort").is_none() && body.get("think").is_none() && truthy(Some(&self.opt("pe_think"))) {
            Some(PE_THINK_BUDGET)
        } else { request_budget(body) };
        let noct = truthy(body.get("noct_anime"));
        let ratio = py::or(body.get("ratio"), None)
            .map(str_of)
            .unwrap_or_default(); // 不去空白（跟舊版的快取鍵一致）
        let want_zh = truthy(Some(
            &body.get("zh").cloned().unwrap_or_else(|| self.opt("pe_zh")),
        ));
        let ngl = self.ngl();
        // 用哪顆模型：一律通用模型 9B／35B（2026-10-27 預設改通用、2026-10-30 官方 PE 整個拿掉，見 rewrite_kind）
        core.set_general(self.opt("pe_general").as_str().unwrap_or("auto"));
        let kind = rewrite_kind(&task, captioning, !images.is_empty()).to_string();
        let model_name = rewrite_model_name(core, &kind)?;
        let mut parts = vec![
            ("task", json!(task)),
            ("idea", json!(idea)),
            ("prev", json!(prev)),
            ("instruction", json!(instruction)),
            ("ratio", json!(ratio)),
            ("temperature", json!(py::round(temperature, 3))),
            ("seed", json!(seed)),
            ("think", json!(think.is_some())),
            ("effort", json!(effort_word(think))),
            ("noct_anime", json!(noct)),
            ("model", json!(model_name)),
        ];
        // 自訂了系統提示詞：快取要分開（沒自訂時鍵跟舊版 Python 一樣，兩邊共用快取）
        if let Some(t) = core.override_text(&task).or_else(|| core.default_differs_from_node(&task)) {
            parts.push(("system", json!(sha256_hex(t.as_bytes()))));
        }
        // Anima 版、文生圖版也照助手的做法查體位庫（網頁選「自動」永遠不會走「成人（體位）」；2026-10-28 實測 9B 不認得乳交，
        // 五種思考設定都寫成 nipple clamp、chest milking，畫出夾鍊子、兩根）：附 Term 那行，寫完照體位庫補正
        let pose_note = matches!(task.as_str(), "anima" | "t2i").then(|| self.poses.term_note(&idea)).flatten();
        if let Some(n) = &pose_note {
            parts.push(("pose", n["id"].clone()));
        }
        // 外掛寫法（2026-10-29）：這個家族的寫法接了使用者的 skill，照想法挑段接在使用者訊息後面（快取鍵帶挑到的內容）。
        // 裝了 Qwen3-Embedding 就照意思挑，沒有就照關鍵字（embed.rs）
        let skill = skill_guide(&task, &s("family"))
            .zip(self.settings_path.parent())
            .and_then(|(g, data)| crate::skills::for_guide(data, &self.settings_path, g));
        let skill_note = match &skill {
            Some(sk) => Some(self.embed.pick_block(sk, &format!("{idea} {instruction}"), crate::skills::PICK_WRITE).await),
            None => None,
        }
        .filter(|t| !t.is_empty());
        if let Some(t) = &skill_note {
            parts.push(("skill", json!(sha256_hex(t.as_bytes()))));
        }
        if let Some(v) = via() {
            parts.extend(v.cache_parts());
        }
        let key = core.cache_key(&parts, Some(&images));
        let use_cache = truthy(Some(&body.get("cache").cloned().unwrap_or(json!(true))));
        let t0 = Instant::now();
        let mut result = match use_cache.then(|| core.cache_get(&key)).flatten()
            .filter(|hit| missing_visible_text(hit.get("prompt").and_then(Value::as_str).unwrap_or(""), &idea).is_empty()) {
            Some(mut hit) => {
                // 舊快取可能是校正規則加入前存的（重複套用結果不變）
                if task == "anima" {
                    if let Some(p) = hit.get("prompt").and_then(Value::as_str) {
                        let fixed = fix_anima_tags(p);
                        hit.insert("prompt".into(), json!(fixed));
                    }
                }
                hit.insert("cached".into(), json!(true));
                hit.insert("seconds".into(), json!(0.0));
                hit.insert("load_seconds".into(), json!(0.0));
                em.emit("status", json!({"phase": "cached", "msg": "同樣的輸入改寫過了，直接用上次的結果（快取）"})).await?;
                hit
            }
            None => {
                let mut msgs =
                    core.build_messages(&task, &idea, &images, &prev, &instruction, noct, &ratio)?;
                if let (Some(t), Some(m)) = (&skill_note, msgs.get_mut(1)) {
                    append_text(m, t);
                }
                if let (Some(n), Some(Value::String(u))) = (&pose_note, msgs.get_mut(1).map(|m| &mut m["content"])) {
                    u.push_str("\n\n");
                    u.push_str(&crate::poses::Poses::term_line(n));
                }
                let (load, (raw, reasoning, timings, parsed)) = {
                    let _g = self.acquire(em).await?;
                    let load = self.ensure(core, &kind, ngl, em).await?;
                    (
                        load,
                        self.generate(
                            core,
                            &msgs,
                            &task,
                            &prev,
                            temperature,
                            seed,
                            think,
                            &kind,
                            &idea,
                            em,
                        )
                        .await?,
                    )
                };
                let tps = match timings.get("predicted_per_second").and_then(py::float) {
                    Some(x) if x != 0.0 => json!(py::round(x, 1)),
                    _ => json!(0), // Python：round(0, 1) 是整數 0
                };
                let mut r = Map::new();
                r.insert("reasoning".into(), json!(reasoning));
                r.insert(
                    "tokens".into(),
                    timings.get("predicted_n").cloned().unwrap_or(Value::Null),
                );
                r.insert("tps".into(), tps);
                r.insert("cached".into(), json!(false));
                r.insert("load_seconds".into(), json!(py::round(load, 2)));
                r.insert(
                    "seconds".into(),
                    json!(py::round(t0.elapsed().as_secs_f64(), 2)),
                );
                r.insert("model_kind".into(), json!(kind));
                match parsed {
                    None => {
                        // 讀不出來就退回原文：微調退回上一版
                        let back = if refined.is_some() && !last_version.is_empty() {
                            &last_version
                        } else {
                            &idea
                        };
                        let n = raw.chars().count();
                        r.insert("prompt".into(), json!(back));
                        r.insert("wh_ratio".into(), json!(""));
                        r.insert("ratio_follow".into(), json!(""));
                        r.insert("fallback".into(), json!(true));
                        r.insert("note".into(), json!("模型輸出的格式壞掉，重試後還是讀不出來，先退回原文。可以按「重新改寫」再試一次。"));
                        r.insert(
                            "raw".into(),
                            json!(raw.chars().skip(n.saturating_sub(1500)).collect::<String>()),
                        );
                    }
                    Some(p) => {
                        let pose = pose_note.as_ref().and_then(|n| n["id"].as_str()).and_then(|id| self.poses.get(id));
                        let (posed, pose_msg) = crate::agent::polish(pose, task == "anima", &p.prompt, &idea);
                        let prompt = if noct {
                            fix_noct_anime(&posed)
                        } else if task == "anima" {
                            fix_anima_tags(&posed)
                        } else {
                            posed
                        };
                        r.insert("prompt".into(), json!(prompt));
                        let ratio = if task == "caption_qwen" {
                            images.first().and_then(|b| image_ratio(b)).unwrap_or(p.wh_ratio.clone())
                        } else {
                            p.wh_ratio.clone()
                        };
                        r.insert("wh_ratio".into(), json!(ratio));
                        r.insert("ratio_follow".into(), json!(p.ratio_follow));
                        r.insert("fallback".into(), json!(false));
                        // 體位庫補正寫在說明裡，使用者看得到改了什麼
                        let note = [result_note(&p).to_string(), pose_msg.unwrap_or_default()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("；");
                        r.insert("note".into(), json!(note));
                        let keep: Map<String, Value> = [
                            "prompt",
                            "wh_ratio",
                            "ratio_follow",
                            "reasoning",
                            "fallback",
                            "note",
                            "tokens",
                        ]
                        .iter()
                        .map(|k| (k.to_string(), r[*k].clone()))
                        .collect();
                        core.cache_put(&key, &Value::Object(keep));
                    }
                }
                r
            }
        };
        if let Some(i) = &refined {
            result.insert("idea".into(), json!(i)); // 合成後的想法：下一次微調從這裡接著改
        }
        self.finish_rewrite(core, body, want_zh, em, result).await
    }

    async fn finish_rewrite(
        &self,
        core: &Arc<Core>,
        body: &Value,
        want_zh: bool,
        em: &Emitter,
        mut result: Map<String, Value>,
    ) -> Result<Value, Fail> {
        if want_zh && !truthy(result.get("fallback")) {
            let prompt = result.get("prompt").map(str_of).unwrap_or_default();
            let (zh, secs) = self
                .zh(
                    core,
                    &prompt,
                    em,
                    crate::agent::think_budget(body["zh_effort"].as_str().unwrap_or("off")),
                )
                .await?;
            result.insert("zh".into(), json!(zh));
            result.insert("zh_seconds".into(), json!(secs));
        }
        let mut last: Map<String, Value> = [
            "seconds",
            "load_seconds",
            "tokens",
            "tps",
            "cached",
            "model_kind",
        ]
        .iter()
        .map(|k| {
            (
                k.to_string(),
                result.get(*k).cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
        last.insert("at".into(), json!(now()));
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Value::Object(last);
        if truthy(Some(&self.opt("pe_close_after"))) && !self.locked() {
            let c = core.clone();
            if let Err(e) = run_blocking(move || c.stop("設定：改寫完立刻關閉")).await {
                eprintln!("改寫完關閉 llama-server 失敗：{e}");
            }
        } else {
            core.touch();
        }
        self.push_status();
        Ok(Value::Object(result))
    }

    /// 成人（體位）改寫：姿勢（選單 → 名稱／口語比對 → 模型從目錄挑）＋通用版去審查模型寫開頭和細節，
    /// 姿勢的幾何描述由程式原封不動插在中間（poses.rs 開頭有實測說明）。對不到姿勢就整段交給通用版改寫。
    pub(super) async fn adult(
        &self,
        core: &Arc<Core>,
        body: &Value,
        idea: &str,
        refined: Option<String>,
        em: &Emitter,
    ) -> Result<Value, Fail> {
        let poses = self.poses.clone();
        let temperature = body.get("temperature").and_then(py::float).unwrap_or(0.7);
        let seed = body.get("seed").and_then(py::int).unwrap_or(1);
        let use_control = truthy(body.get("pose_control"));
        let anime = truthy(body.get("noct_anime"))
            || [
                "動漫",
                "anime",
                "插畫",
                "二次元",
                "卡通",
                "illustration",
                "manga",
            ]
            .iter()
            .any(|k| idea.to_lowercase().contains(k));
        let want = body.get("pose").map(str_of).unwrap_or_default();
        // 目前的生圖模型是 Anima：寫成 Danbooru tag＋英文句子（姿勢 tag 由程式加）
        let anima = body.get("target").map(str_of).as_deref() == Some("anima");
        core.set_general(self.opt("pe_general").as_str().unwrap_or("auto"));
        let model_name = rewrite_model_name(core, "adult")?;
        // 系統提示詞：設定頁可以自訂（data\pe_prompts\adult_*.txt），沒有就用 poses.rs 的預設
        let sys_pose = if anima {
            core.override_text("adult_pose_anima")
                .unwrap_or_else(|| crate::poses::SYSTEM_POSE_ANIMA.into())
        } else {
            core.override_text("adult_pose")
                .unwrap_or_else(|| crate::poses::SYSTEM_POSE.into())
        };
        let sys_adult = if anima {
            core.override_text("adult_anima")
                .unwrap_or_else(|| crate::poses::SYSTEM_ADULT_ANIMA.into())
        } else {
            core.override_text("adult")
                .unwrap_or_else(|| crate::poses::SYSTEM_ADULT.into())
        };
        let sys_pick = core
            .override_text("adult_pick")
            .unwrap_or_else(|| crate::poses::SYSTEM_PICK.into());
        let want_zh = truthy(Some(
            &body.get("zh").cloned().unwrap_or_else(|| self.opt("pe_zh")),
        ));
        let mut parts = vec![
            ("task", json!("adult")),
            ("effort", json!(effort_word(request_budget(body)))),
            ("idea", json!(idea)),
            ("pose", json!(want)),
            ("pose_control", json!(use_control)),
            ("anime", json!(anime)),
            ("temperature", json!(py::round(temperature, 3))),
            ("seed", json!(seed)),
            ("model", json!(model_name)),
            ("poses", json!(poses.list.len())),
            (
                "system",
                json!(sha256_hex(
                    format!(
                        "{sys_pose}
{sys_adult}
{sys_pick}"
                    )
                    .as_bytes()
                )),
            ),
        ];
        if anima {
            parts.push(("target", json!("anima")));
        }
        if let Some(v) = via() {
            parts.extend(v.cache_parts());
        }
        let key = core.cache_key(&parts, None);
        let t0 = Instant::now();
        let ngl = self.ngl();
        let use_cache = truthy(Some(&body.get("cache").cloned().unwrap_or(json!(true))));
        let mut result = if let Some(mut hit) = use_cache.then(|| core.cache_get(&key)).flatten() {
            hit.insert("cached".into(), json!(true));
            hit.insert("seconds".into(), json!(0.0));
            hit.insert("load_seconds".into(), json!(0.0));
            em.emit(
                "status",
                json!({"phase": "cached", "msg": "同樣的輸入改寫過了，直接用上次的結果（快取）"}),
            )
            .await?;
            hit
        } else {
            let _g = self.acquire(em).await?;
            let load = self.ensure(core, "adult", ngl, em).await?;
            core.set_busy(1);
            let r: Result<Map<String, Value>, Fail> = async {
                // 1. 姿勢：選單指定 → 想法裡的名稱／口語 → 模型從目錄挑
                let mut how = String::new();
                let mut pose = match want.as_str() {
                    "" | "auto" => None,
                    "none" => {
                        how = "不用姿勢".into();
                        None
                    }
                    id => poses.get(id).inspect(|_| how = "選單".into()),
                };
                if pose.is_none() && how.is_empty() {
                    if let Some((p, name)) = poses.find(idea) {
                        how = format!("想法裡的「{name}」");
                        pose = Some(p);
                    }
                }
                // 護欄已拆：不再用 looks_sexual 擋，成人改寫模式沒對到體位就直接讓助手挑
                if pose.is_none() && how.is_empty() && !poses.list.is_empty() {
                    em.emit("status", json!({"phase": "pick", "msg": "從姿勢大彙整挑姿勢…"})).await?;
                    let msgs = json!([
                        {"role": "system", "content": format!("{sys_pick}{}", poses.catalog())},
                        {"role": "user", "content": idea},
                    ]);
                    let (raw, _, _) = self
                        .chat(core, &budget_payload(&msgs, 0.2, seed, 200, request_budget(body)), em, false)
                        .await?;
                    let id = json_obj(&raw)
                        .and_then(|o| o.get("id").map(str_of))
                        .unwrap_or_default();
                    if let Some(p) = poses.get(id.trim()) {
                        how = "模型挑選".into();
                        pose = Some(p);
                    }
                }
                em.emit("reset", json!({})).await?;
                em.emit("status", json!({"phase": "generating", "msg": "改寫中…"})).await?;
                let style = if anime { "anime illustration" } else { "realistic photograph" };
                let mut r = Map::new();
                let (prompt, ratio, timings, fallback) = match pose {
                    Some(p) => {
                        let (camera, orient) = p.camera(idea, use_control);
                        let act = if anima { p.english.first().cloned().unwrap_or_else(|| p.zh.clone()) } else { p.act_phrase() };
                        let sys = sys_pose
                            .replace("{orientation}", &orient)
                            .replace("{style}", style)
                            .replace("{act}", &act)
                            .replace("{camera}", &camera);
                        let msgs = json!([{"role": "system", "content": sys}, {"role": "user", "content": idea}]);
                        let mut out = None;
                        let mut timings = json!({});
                        for attempt in 0..2 {
                            let (reply, spent) = format_attempt(attempt, self
                                .chat(core, &tune_for(&model_name, budget_payload(&msgs, temperature, seed + attempt, 1500, request_budget(body))), em, false)).await;
                            let (raw, _, t) = reply?;
                            timings = t;
                            out = json_obj(&raw).and_then(|o| {
                                let de = o.get("details").map(str_of).unwrap_or_default();
                                if anima {
                                    // 模型有時把 tags 寫成陣列：接成逗號分隔
                                    let tags = match o.get("tags") {
                                        Some(Value::Array(a)) => a.iter().map(str_of).collect::<Vec<_>>().join(", "),
                                        v => v.map(str_of).unwrap_or_default(),
                                    };
                                    // 沒有逗號＝tag 黏成一串分不開：第一次重寫，第二次就只用程式加的 tag
                                    let tags = if tags.contains(',') { tags } else if !spent { return None } else { String::new() };
                                    return Some(p.assemble_anima(&tags, &de));
                                }
                                let op = o.get("opening").map(str_of).filter(|s| !s.trim().is_empty())?;
                                Some(p.assemble(&op, &de))
                            });
                            if out.is_some() || spent {
                                break;
                            }
                            em.emit("reset", json!({})).await?;
                        }
                        r.insert("pose".into(), json!({"id": p.id, "zh": p.zh, "how": how,
                            "control": p.control.as_ref().filter(|_| use_control).map(|c| json!({"depth": c.depth, "pose": c.pose}))}));
                        match out {
                            Some(prompt) => (prompt, crate::poses::wh_ratio(&orient).to_string(), timings, false),
                            None => (idea.to_string(), String::new(), timings, true),
                        }
                    }
                    None => {
                        let msgs = json!([
                            {"role": "system", "content": sys_adult},
                            {"role": "user", "content": idea},
                        ]);
                        let (raw, _, t) = self
                            .chat(core, &tune_for(&model_name, budget_payload(&msgs, temperature, seed, 1500, request_budget(body))), em, false)
                            .await?;
                        let text = THINK.replace_all(&raw, "");
                        let text = FENCE.replace_all(strip(&text), "");
                        let text = if anima { crate::poses::safe_anima(text.trim()) } else { crate::poses::adultify(text.trim()) };
                        r.insert("pose".into(), json!({"id": null, "how": if how.is_empty() { "沒對到姿勢".to_string() } else { how }}));
                        let empty = text.is_empty();
                        (if empty { idea.to_string() } else { text }, String::new(), t, empty)
                    }
                };
                let tps = match timings.get("predicted_per_second").and_then(py::float) {
                    Some(x) if x != 0.0 => json!(py::round(x, 1)),
                    _ => json!(0),
                };
                r.insert("prompt".into(), json!(prompt));
                r.insert("wh_ratio".into(), json!(ratio));
                r.insert("ratio_follow".into(), json!(""));
                r.insert("fallback".into(), json!(fallback));
                r.insert("note".into(), json!(if fallback { "模型輸出的格式壞掉，先退回原文。可以按「重新改寫」再試一次。" } else { "" }));
                r.insert("reasoning".into(), json!(""));
                r.insert("tokens".into(), timings.get("predicted_n").cloned().unwrap_or(Value::Null));
                r.insert("tps".into(), tps);
                Ok(r)
            }
            .await;
            core.set_busy(0);
            let mut r = r?;
            if !truthy(r.get("fallback")) {
                core.cache_put(&key, &Value::Object(r.clone()));
            }
            r.insert("cached".into(), json!(false));
            r.insert("load_seconds".into(), json!(py::round(load, 2)));
            r.insert(
                "seconds".into(),
                json!(py::round(t0.elapsed().as_secs_f64(), 2)),
            );
            r
        };
        result.insert("model_kind".into(), json!("adult"));
        if let Some(i) = &refined {
            result.insert("idea".into(), json!(i));
        }
        self.finish_rewrite(core, body, want_zh, em, result).await
    }

    /// 英文結果 → 繁體中文摘要（另一次請求，用目前已載入的模型）
    pub(super) async fn zh(
        &self,
        core: &Arc<Core>,
        prompt: &str,
        em: &Emitter,
        budget: Option<i64>,
    ) -> Result<(String, f64), Fail> {
        let mut parts = vec![("task", json!("zh")), ("idea", json!(prompt)), ("effort", json!(effort_word(budget)))];
        if let Some(v) = via() { parts.extend(v.cache_parts()); }
        if let Some(t) = core.override_text("zh") {
            parts.push(("system", json!(sha256_hex(t.as_bytes()))));
        }
        let key = core.cache_key(&parts, None);
        if let Some(hit) = core.cache_get(&key) {
            return Ok((hit.get("prompt").map(str_of).unwrap_or_default(), 0.0));
        }
        let t0 = Instant::now();
        em.emit("status", json!({"phase": "zh", "msg": "產生中文對照…"}))
            .await?;
        let raw = {
            let _g = self.acquire(em).await?;
            let st = core.read_state();
            let ngl = self.ngl();
            let kind = match st.get("kind") {
                Some(k) if !st.is_empty() && st.get("ngl").and_then(py::int) == Some(ngl) => {
                    general_kind(&str_of(k)).to_string()
                }
                _ => "adult".to_string(),
            };
            self.ensure(core, &kind, ngl, em).await?;
            let msgs = core.build_messages("zh", prompt, &[], "", "", false, "")?;
            core.set_busy(1);
            let r = self
                .chat(
                    core,
                    &budget_payload(&msgs, 0.7, 0, 1024, budget),
                    em,
                    true,
                )
                .await;
            core.set_busy(0);
            r?.0
        };
        let zh = parse_output(&raw, "zh", "")
            .map(|p| p.prompt)
            .unwrap_or_default();
        if !zh.is_empty() {
            core.cache_put(&key, &json!({"prompt": zh}));
        }
        Ok((zh, py::round(t0.elapsed().as_secs_f64(), 2)))
    }
}
