//! Service 對話與 SSE 入口（joycaption／general_chat／agent_chat／rewrite_sse）。

use super::*;
use super::request::{agent_payload, general_kind};
use super::parse::{VIA, api_400_fallback, api_effort, budget_payload, claim_refusal_retry, take_rewrite_flag};
use super::proc::file_name;
use super::service::Emitter;

impl Service {
    /// 反推固定走本機，獨立於改寫的遠端 API、預設與提示詞。
    pub async fn joycaption(self: &Arc<Self>, rid: &str, name: String, prompt: &str) -> Result<String, String> {
        let core = self.core.clone().ok_or_else(|| self.error.clone().unwrap_or_default())?;
        let session = core.clone();
        self.hub_chat(Some(&session), rid, "joycaption", |em| async move {
            let dir = self.input_dir.clone();
            let images = run_blocking(move || Service::load_images(&dir, &[name])).await?;
            let img = images.first().ok_or_else(|| PeError("請先選一張圖片".into()))?;
            let messages = json!([
                {"role":"system","content":"You are a helpful image captioner."},
                {"role":"user","content":[image_part(img),{"type":"text","text":prompt}]}
            ]);
            let _guard = self.acquire(&em).await?;
            self.ensure(&core, "joy", self.ngl(), &em).await?;
            let mut body = payload(&messages, 0.6, 1, false, Some(512), true);
            body["top_p"] = json!(0.9);
            core.set_busy(1);
            let result = self.chat(&core, &body, &em, false).await;
            core.set_busy(0);
            let (raw, _, _) = result?;
            Ok(raw.trim().to_owned())
        }).await
    }

    /// 導演台用：交給通用版去審查模型（35B／9B，有 mmproj 可以看圖）一次對話，回傳去掉思考和 ``` 的文字。
    /// images＝ComfyUI input 裡的檔名。進度（載入中、寫了幾個字）用 hub 送 {"type":"director_llm", rid, msg}；
    /// 網頁按取消走 /api/pe/cancel（同一個 rid）。
    pub async fn general_chat(
        self: &Arc<Self>,
        rid: &str,
        system: &str,
        user: &str,
        images: &[String],
        max_tokens: i64,
        temperature: f64,
    ) -> Result<String, String> {
        self.general_chat_as(rid, system, user, images, max_tokens, temperature, None).await
    }

    /// 同上，但可以指定通用模型：None＝照設定頁的 pe_general（auto 會優先 35B），
    /// "35b"／"9b" 強制那一顆（漫畫台排分鏡預設就用 35B）。
    #[allow(clippy::too_many_arguments)]
    pub async fn general_chat_as(
        self: &Arc<Self>,
        rid: &str,
        system: &str,
        user: &str,
        images: &[String],
        max_tokens: i64,
        temperature: f64,
        model: Option<&str>,
    ) -> Result<String, String> {
        self.general_chat_local(rid, system, user, Self::input_paths(&self.input_dir, images), max_tokens, temperature, model, None, None, None).await
    }

    /// 本機那條，可以套指令預設（API 頁）
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn general_chat_local(
        self: &Arc<Self>,
        rid: &str,
        system: &str,
        user: &str,
        images: Vec<PathBuf>,
        max_tokens: i64,
        temperature: f64,
        model: Option<&str>,
        preset: Option<&crate::brains::Preset>,
        format_note: Option<&str>,
        budget: Option<i64>,
    ) -> Result<String, String> {
        let core = self
            .core
            .clone()
            .ok_or_else(|| self.error.clone().unwrap_or_default())?;
        let c = core.clone();
        let wanted = model.map(str::to_owned);
        self.hub_chat(Some(&core), rid, "director_llm", |em| async move {
            let core = c;
            let imgs = if images.is_empty() {
                vec![]
            } else {
                run_blocking(move || Service::load_paths(&images)).await?
            };
            let explicit = wanted.as_deref().is_some_and(|n| n.to_ascii_lowercase().ends_with(".gguf"));
            let choice = wanted.unwrap_or_else(|| self.opt("pe_general").as_str().unwrap_or("auto").to_string());
            // 本次選擇與權重設定綁在同一份檔案，不寫回全站偏好，也不受 /api/state 更新影響。
            let kind = if imgs.is_empty() { "adult" } else { "adult_vision" };
            let c = core.clone();
            let (model, mmproj) = run_blocking(move || {
                let files = c.model_files_for(kind, Some(&choice))?;
                if explicit && !file_name(&files.0).eq_ignore_ascii_case(&choice) {
                    return err("指定的本機語言模型已不在清單裡，請重新選擇");
                }
                Ok(files)
            }).await?;
            let model_name = file_name(&model);
            let content = if imgs.is_empty() {
                json!(user)
            } else {
                let mut parts: Vec<Value> = imgs.iter().map(|b| image_part(b)).collect();
                parts.push(json!({"type": "text", "text": user}));
                Value::Array(parts)
            };
            let msgs = crate::brains::apply(preset, &json!([{"role": "system", "content": system}, {"role": "user", "content": content}]), format_note);
            crate::diagnostics::snapshot("general_chat_request",&json!({"rid":rid,"messages":msgs,"max_tokens":max_tokens,"temperature":temperature,"kind":kind,"model":model_name}));
            let _g = self.acquire(&em).await?;
            let (_, loaded) = self.ensure_profiled(&core, kind, (&model, mmproj.as_deref()), self.ngl(), &em).await?;
            em.emit("status", json!({"phase": "generating", "msg": "撰寫中…"})).await?;
            core.set_busy(1);
            let seed = (now() * 1000.0) as i64;
            let mut b = tune_for(&model_name, budget_payload(&msgs, temperature, seed, max_tokens, budget));
            if let Some(p) = preset {
                crate::brains::apply_params(&mut b, &p.params, false);
            }
            let out = self.chat(&core, &b, &em, false).await;
            core.set_busy(0);
            let (raw, _, _) = out?;
            self.remember_compute(loaded);
            Ok(clean_reply(&raw))
        })
        .await
    }

    /// 照 API 頁的總機選好的腦袋做一次對話（翻譯、導演台…）。brain＝brains::resolve 的結果；
    /// Cloud 時 cloud＝呼叫端解好的雲端 Remote。Local("")＝照設定頁的 pe_general
    #[allow(clippy::too_many_arguments)]
    pub async fn general_chat_with(
        self: &Arc<Self>,
        rid: &str,
        system: &str,
        user: &str,
        images: &[String],
        max_tokens: i64,
        temperature: f64,
        brain: &crate::brains::Brain,
        cloud: Option<&Remote>,
        preset: Option<&crate::brains::Preset>,
        format_note: Option<&str>,
        budget: Option<i64>,
    ) -> Result<String, String> {
        self.general_chat_paths(rid, system, user, Self::input_paths(&self.input_dir, images),
            max_tokens, temperature, brain, cloud, preset, format_note, budget).await
    }

    /// Only for paths already resolved and checked by the server (gallery, assets or input).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn general_chat_paths(
        self: &Arc<Self>,
        rid: &str,
        system: &str,
        user: &str,
        images: Vec<PathBuf>,
        max_tokens: i64,
        temperature: f64,
        brain: &crate::brains::Brain,
        cloud: Option<&Remote>,
        preset: Option<&crate::brains::Preset>,
        format_note: Option<&str>,
        budget: Option<i64>,
    ) -> Result<String, String> {
        use crate::brains::Brain;
        let (remote, api) = match brain {
            Brain::Local(m) => {
                let m = Some(m.as_str()).filter(|m| !m.is_empty() && *m != "auto" && *m != "page");
                return self.general_chat_local(rid, system, user, images, max_tokens, temperature, m, preset, format_note, budget).await;
            }
            Brain::Cloud => (cloud.ok_or("雲端斷線了：到「雲端」那裡看狀態")?, false),
            Brain::Api { remote, .. } => (remote, true),
        };
        // 看不到圖的 API 模型不送圖（呼叫端要自己給文字說明）
        let send_images = !matches!(brain, Brain::Api { vision: Some(false), .. });
        self.hub_chat(None, rid, "director_llm", |em| async move {
            let imgs = if images.is_empty() || !send_images {
                vec![]
            } else {
                run_blocking(move || Service::load_paths(&images)).await?
            };
            let content = if imgs.is_empty() {
                json!(user)
            } else {
                let mut parts: Vec<Value> = imgs.iter().map(|b| image_part(b)).collect();
                parts.push(json!({"type": "text", "text": user}));
                Value::Array(parts)
            };
            let msgs = crate::brains::apply(preset, &json!([{"role": "system", "content": system}, {"role": "user", "content": content}]), format_note);
            crate::diagnostics::snapshot("general_chat_request", &json!({"rid": rid, "messages": msgs, "max_tokens": max_tokens, "temperature": temperature, "api": api, "model": remote.model}));
            em.check()?;
            em.emit("status", json!({"phase": "generating", "msg": "撰寫中…"})).await?;
            let out = if api {
                let mut b = api_body(&remote.model, &msgs, temperature, max_tokens + budget.unwrap_or(0), budget.is_some());
                if let Some(p) = preset {
                    crate::brains::apply_params(&mut b, &p.params, true);
                }
                api_effort(remote, &mut b, budget);
                self.send_api(remote, b, &em, false).await.map(|(text, think, t)| (crate::brains::with_prefill(preset, &text), think, t))
            } else {
                let seed = (now() * 1000.0) as i64;
                let mut b = budget_payload(&msgs, temperature, seed, max_tokens, budget);
                if let Some(p) = preset {
                    crate::brains::apply_params(&mut b, &p.params, false);
                }
                b["model"] = json!(remote.model);
                if let Some(m) = b.as_object_mut().filter(|_| remote.key.is_some() || remote.model != "remote-a3b") {
                    for k in ["timings_per_token", "repeat_penalty", "thinking_budget_tokens", "logit_bias"] {
                        m.remove(k);
                    }
                }
                self.chat_at(&remote.base, remote.key.as_deref(), &b, &em, false).await
            };
            let (raw, _, _) = out?;
            Ok(clean_reply(&raw))
        })
        .await
    }

    /// 一次只測一組草稿，不寫設定。共用助手鎖和取消通道，避免搶走進行中的模型。
    pub async fn compute_bench(&self, id: &str, vision: bool, profile: &str, cfg: AgentCompute) -> Result<Value, String> {
        let plan = self.resolve_local_agent("35b", vision)?;
        let name = file_name(&plan.model);
        if format!("{}:{name}",plan.kind) != profile || vision != plan.mmproj.is_some() {
            return Err("模型已切換或缺少看圖檔，請重開效能設定".into());
        }
        let core = self.core().ok_or("本機引擎尚未就緒")?;
        let _guard = self.lock.clone().try_lock_owned().map_err(|_|"助手忙碌中，請稍後再測")?;
        let live = self.comfy.live();
        if live.running.is_some() || live.queue_remaining > 0 || truthy(core.read_state().get("busy")) {
            return Err("請等目前工作完成再測".into());
        }
        let ngl = self.ngl();
        if ngl < 99 { return Err("請先在設定頁選 GPU 執行方式".into()); }
        let content = if vision {
            let mut png = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(512,512).write_to(&mut png,image::ImageFormat::Png).map_err(|e|e.to_string())?;
            json!([image_part(png.get_ref()),{"type":"text","text":"Describe the colors and composition in detail."}])
        } else { json!("用繁體中文詳細介紹台灣山區的氣候與地形。".repeat(8)) };
        let c = core.clone();
        let result = self.hub_chat(None,id,"compute_bench",|em| async move {
            let load = self.ensure_with_files(&c, &plan.kind, (&plan.model,plan.mmproj.as_deref()),ngl,&em,cfg).await?;
            em.check()?;
            c.set_busy(1);
            let mut scores = Vec::new();
            for (j, count) in [32,96,96].into_iter().enumerate() {
                em.check()?;
                let b = json!({"messages":[{"role":"user","content":content}],"seed":42,"temperature":0,
                    "stream":true,"max_tokens":count,"ignore_eos":true,"cache_prompt":false,"timings_per_token":true});
                let (_,_,t) = tokio::time::timeout(Duration::from_secs(150),self.chat_at(&c.url(),None,&b,&em,false))
                    .await.map_err(|_|Fail::Error("效能測試逾時".into()))??;
                if j > 0 {
                    let speed = t["predicted_per_second"].as_f64().filter(|v|*v > 0.0)
                        .ok_or_else(||Fail::Error("引擎未回報有效產字速度".into()))?;
                    scores.push(speed);
                }
            }
            Ok(json!({"speed":(scores[0]+scores[1])/2.0,"low":scores[0].min(scores[1]),"runs":scores,"load":load}))
        }).await;
        core.set_busy(0);
        if !core.read_state().is_empty() {
            run_blocking(move || core.stop("結束效能測試")).await.map_err(|e|e.0)?;
        }
        self.push_status();
        result
    }

    pub fn compute_target(&self, vision: bool) -> Result<Value, String> {
        let p = self.resolve_local_agent("35b", vision)?;
        if vision && p.mmproj.is_none() { return Err("這顆模型缺少看圖投影檔".into()); }
        let name = file_name(&p.model);
        Ok(json!({"name":name, "moe":is_moe(&name), "key":format!("{}:{name}",p.kind)}))
    }

    // 同檔案、同用途共用已儲存的配置。沒有逐檔設定就維持各入口原預設，不套別顆的舊全域設定。
    pub(super) fn shared_profile<'a>(settings: &Value, kind: &'a str, name: &str) -> (&'a str, AgentCompute) {
        let profile = match general_kind(kind) {
            "adult" | "adult@35b" | "adult@9b" => "adult@35b",
            "adult_vision" | "adult_vision@35b" | "adult_vision@9b" => "adult_vision@35b",
            _ => return (kind, AgentCompute::default()),
        };
        let key = format!("{profile}:{name}");
        if let Some(cfg) = settings.get("agent_profiles").and_then(|v| v.get(&key)).and_then(AgentCompute::parse) {
            return (profile, cfg);
        }
        let legacy = if kind == profile { settings.get("agent_compute").and_then(AgentCompute::parse) } else { None };
        (kind, legacy.unwrap_or_default())
    }

    pub(super) async fn ensure_profiled(
        &self, core: &Arc<Core>, kind: &str, files: (&Path, Option<&Path>), ngl: i64, em: &Emitter,
    ) -> Result<(f64, Option<(String, AgentCompute)>), Fail> {
        let name = file_name(files.0);
        let (kind, cfg) = Self::shared_profile(&Value::Object(settings::load(&self.settings_path)), kind, &name);
        let key = format!("{kind}:{name}");
        let (seconds, used) = match self.ensure_with_files(core, kind, files, ngl, em, cfg).await {
            Ok(load) => (load, cfg),
            Err(Fail::Error(reason)) if cfg != AgentCompute::default() => {
                em.check()?;
                let old = self.working_compute.lock().unwrap_or_else(|e| e.into_inner()).get(&key)
                    .copied().filter(|old| *old != cfg).unwrap_or_default();
                em.emit("status", json!({"phase":"loading","msg":"載入失敗，暫時退回可用設定…"})).await?;
                crate::diagnostics::event("agent_compute_fallback", json!({"reason":reason,"profile":key}));
                (self.ensure_with_files(core, kind, files, ngl, em, old).await?, old)
            }
            Err(e) => return Err(e),
        };
        Ok((seconds, matches!(kind, "adult@35b" | "adult_vision@35b").then_some((key, used))))
    }

    pub(super) fn remember_compute(&self, loaded: Option<(String, AgentCompute)>) {
        if let Some((key, used)) = loaded {
            self.working_compute.lock().unwrap_or_else(|e| e.into_inner()).insert(key, used);
        }
    }

    /// 共用對話入口（H3／拍攝單／預演等使用）：維持原 9b／35b 挑選規則，不受生圖助手自訂 GGUF 覆蓋牽連
    #[allow(clippy::too_many_arguments)]
    pub async fn agent_chat(
        self: &Arc<Self>,
        rid: &str,
        messages: &Value,
        max_tokens: i64,
        temperature: f64,
        think: Option<i64>,
        brain: &str,
        remote: Option<&Remote>,
        preset: Option<&crate::brains::Preset>,
        format_note: Option<&str>,
    ) -> Result<(String, String), String> {
        self.agent_chat_with_plan(rid, messages, max_tokens, temperature, think, brain, remote, preset, format_note, None).await
    }

    /// 生圖助手／認識 LoRA 專用：本機模式傳入該輪鎖定的 `LocalAgentPlan`，整輪沿用同一組 (kind, model, mmproj) 零競態
    #[allow(clippy::too_many_arguments)]
    pub async fn agent_chat_with_plan(
        self: &Arc<Self>,
        rid: &str,
        messages: &Value,
        max_tokens: i64,
        temperature: f64,
        think: Option<i64>,
        brain: &str,
        remote: Option<&Remote>,
        preset: Option<&crate::brains::Preset>,
        format_note: Option<&str>,
        plan: Option<&LocalAgentPlan>,
    ) -> Result<(String, String), String> {
        // 指令預設（API 頁）：第一則 system 當內建指令，前後照預設加段、格式提醒、最後加預填；取樣參數有填的蓋過去
        let assembled = crate::brains::apply(preset, messages, format_note);
        let messages = &assembled;
        let tune = |b: &mut Value, api: bool| {
            if let Some(p) = preset {
                crate::brains::apply_params(b, &p.params, api);
            }
        };
        crate::diagnostics::snapshot("assistant_request", &json!({"rid":rid,"messages":messages,"max_tokens":max_tokens,"temperature":temperature,"think":think,"brain":brain,"remote":remote.is_some()}));
        let local = if remote.is_none() { self.core.as_ref() } else { None };
        self.hub_chat(local, rid, "agent_llm", |em| async move {
            let seed = (now() * 1000.0) as i64;
            let body = |model: &str| agent_payload(model, messages, temperature, seed, max_tokens, think);
            let busy = if think.is_some() { "思考中…" } else { "撰寫中…" };
            let out = match remote {
                Some(r) if r.api => {
                    em.emit("status", json!({"phase": "generating", "msg": busy})).await?;
                    let mut b = api_body(&r.model, messages, temperature, max_tokens, think.is_some());
                    tune(&mut b, true);
                    api_effort(r, &mut b, think);
                    // 外接 API 只回預填後面的部分：接回去，跟本機一樣
                    self.send_api(r, b, &em, false).await.map(|(text, think, t)| (crate::brains::with_prefill(preset, &text), think, t))
                }
                Some(r) => {
                    em.emit("status", json!({"phase": "generating", "msg": busy})).await?;
                    // 自己架的雲端一律是 35B-A3B（MoE，模型名稱 remote-a3b）；網址模式用使用者填的名稱
                    let mut b = body(&r.model);
                    tune(&mut b, false);
                    b["model"] = json!(r.model);
                    if r.key.is_some() || r.model != "remote-a3b" {
                        // 別家伺服器（vLLM、OpenRouter…）不一定認得 llama.cpp 專用的欄位
                        if let Some(m) = b.as_object_mut() {
                            m.remove("timings_per_token");
                            m.remove("repeat_penalty");
                            m.remove("thinking_budget_tokens");
                            m.remove("logit_bias"); // OpenAI 那種要 token id，字串版只有 llama.cpp 認得
                        }
                    }
                    self.chat_at(&r.base, r.key.as_deref(), &b, &em, false).await
                }
                None => {
                    let core = local.cloned().ok_or_else(|| Fail::Error(self.error.clone().unwrap_or_default()))?;
                    let (kind, model_path, mmproj_path) = match plan {
                        Some(p) => (p.kind.clone(), p.model.clone(), p.mmproj.clone()),
                        None => {
                            let k = agent_kind(brain);
                            let (m, mm) = core.model_files(&k, None)?;
                            (k, m, mm)
                        }
                    };
                    let model_name = file_name(&model_path);
                    let _g = self.acquire(&em).await?;
                    let files = (model_path.as_path(), mmproj_path.as_deref());
                    let (_, loaded) = self.ensure_profiled(&core, &kind, files, self.ngl(), &em).await?;
                    em.emit("status", json!({"phase": "generating", "msg": busy})).await?;
                    core.set_busy(1);
                    let mut b = body(&model_name);
                    tune(&mut b, false);
                    let out = self.chat(&core, &b, &em, false).await;
                    core.set_busy(0);
                    if out.is_ok() { self.remember_compute(loaded); }
                    out
                }
            };
            let (raw, reasoning, _) = out?;
            Ok((clean_reply(&raw), reasoning))
        })
        .await
    }

    /// 外接 API 送一次（走使用者代理的 ext client）。有的模型不准關思考（GLM 5.3）或不認得 thinking 欄位：400 時拿掉再送一次
    pub(super) async fn send_api(&self, r: &Remote, mut b: Value, em: &Emitter, zh: bool) -> Result<(String, String, Value), Fail> {
        // 本機模型（Strata 等）：先讓 ComfyUI 讓出顯存，需要時由繪匣開服務（localsvc.rs）
        if crate::localsvc::lookup(&r.base).is_some() {
            em.emit("status", json!({"phase": "loading", "msg": "讓 ComfyUI 讓出顯存、等本機模型…"})).await?;
        }
        let _local = crate::localsvc::prepare(&r.base, &self.comfy, &self.http).await.map_err(Fail::Error)?;
        // 400 分階段撤回不相容的欄位；空回／拒答的重送跟外層格式檢查共用額度。
        let rewrite = take_rewrite_flag(&mut b);
        let mut added_safety = rewrite && crate::brains::add_gemini_settings(&mut b, &r.base, &r.provider);
        let mut can_resend = rewrite;
        let out = loop {
            em.check()?;
            let reply = self.chat_via(&self.ext, &r.base, r.key.as_deref(), &b, em, zh).await;
            match reply {
                Err(Fail::Error(e)) if e.starts_with("llama-server 回應 400：") && api_400_fallback(&mut b, &mut added_safety) => continue,
                Ok((ref text, _, _)) if can_resend && crate::brains::looks_refused(text) && claim_refusal_retry() => {
                    can_resend = false;
                    em.emit("status", json!({"phase": "generating", "msg": "回覆是空的或被拒絕，重送一次…"})).await?;
                    em.emit("reset", json!({})).await?;
                    em.wait_to_resend().await?;
                }
                Ok((text, think, t)) if rewrite => break Ok((crate::brains::unarmor(&text), think, t)),
                other => break other,
            }
        };
        out.map_err(|f| match f {
            Fail::Error(e) => Fail::Error(e.replace("llama-server", "外接 API")),
            other => other,
        })
    }

    /// 背景對話共用：登記取消、把 SSE 事件轉成 hub 訊息 {"type": event, rid, msg}（狀態原文照送，思考／內容只報字數，一秒最多一次），
    /// 跑完收尾（local＝用了本機 llama-server：重設閒置計時，或照設定立刻關閉）
    pub(super) async fn hub_chat<T, Fut>(
        &self,
        local_core: Option<&Arc<Core>>,
        rid: &str,
        event: &'static str,
        work: impl FnOnce(Emitter) -> Fut,
    ) -> Result<T, String>
    where
        Fut: std::future::Future<Output = Result<T, Fail>>,
    {
        let cancel = CancellationToken::new();
        self.cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(rid.to_string(), cancel.clone());
        let (tx, mut rx) = mpsc::channel::<Bytes>(64);
        let (hub, rid2) = (self.hub.clone(), rid.to_string());
        let drain = tokio::spawn(async move {
            let (mut chars, mut thought, mut last) = (0usize, 0usize, Instant::now());
            while let Some(b) = rx.recv().await {
                let text = String::from_utf8_lossy(&b);
                let mut ev = "";
                for line in text.lines() {
                    if let Some(e) = line.strip_prefix("event: ") {
                        ev = match e {
                            "status" => "status",
                            "content" => "content",
                            "reasoning" => "reasoning",
                            _ => "",
                        };
                    } else if let Some(d) = line.strip_prefix("data: ") {
                        let v: Value = serde_json::from_str(d).unwrap_or(Value::Null);
                        let n = v.get("text").and_then(Value::as_str).map(|t| t.chars().count()).unwrap_or(0);
                        let msg = match ev {
                            "status" => {
                                hub.send(json!({"type": event, "rid": rid2, "msg": v.get("msg").cloned().unwrap_or(Value::Null)}));
                                continue;
                            }
                            "content" => {
                                chars += n;
                                format!("撰寫中…（{chars} 字）")
                            }
                            "reasoning" => {
                                thought += n;
                                format!("思考中…（{thought} 字）")
                            }
                            _ => continue,
                        };
                        if last.elapsed() > Duration::from_secs(1) {
                            last = Instant::now();
                            hub.send(json!({"type": event, "rid": rid2, "msg": msg}));
                        }
                    }
                }
            }
        });
        let r = work(Emitter { tx, cancel }).await;
        let _ = drain.await;
        self.cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(rid);
        if let Some(core) = local_core {
            if truthy(Some(&self.opt("pe_close_after"))) && !self.locked() {
                let c = core.clone();
                if let Err(e) = run_blocking(move || c.stop("設定：改寫完立刻關閉")).await {
                    eprintln!("改寫完關閉 llama-server 失敗：{e}");
                }
            } else {
                core.touch();
            }
            self.push_status();
        }
        match r {
            Ok(t) => Ok(t),
            Err(Fail::Cancelled) => Err("已取消".into()),
            Err(Fail::Error(e)) => Err(e),
        }
    }

    /// POST /api/pe/rewrite：SSE 串流 status／reasoning／content／zh_delta／result／error／cancelled 事件
    pub fn rewrite_sse(self: &Arc<Self>, body: Value) -> axum::response::Response {
        self.rewrite_sse_with(body, Via::default())
    }

    /// 同上，via＝API 頁總機選的腦袋與指令預設（預設值＝本機、不套預設，跟以前一模一樣）
    pub fn rewrite_sse_with(self: &Arc<Self>, body: Value, via: Via) -> axum::response::Response {
        use axum::http::header;
        use axum::response::IntoResponse;
        let rid = str_of(py::or(body.get("rid"), None).unwrap_or(&json!(now())));
        let cancel = CancellationToken::new();
        self.cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(rid.clone(), cancel.clone());
        let (tx, rx) = mpsc::channel::<Bytes>(64);
        let me = self.clone();
        crate::diagnostics::spawn(async move {
            let em = Emitter { tx, cancel };
            let r = match &me.core {
                None => Err(Fail::Error(me.error.clone().unwrap_or_default())),
                Some(core) if via.is_default() => me.rewrite(core, &body, &em).await,
                Some(core) => VIA.scope(std::sync::Arc::new(via), me.rewrite(core, &body, &em)).await,
            };
            let r = match r {
                Ok(res) => em.emit("result", res).await,
                Err(e) => Err(e),
            };
            match r {
                Ok(()) => {}
                Err(Fail::Cancelled) => {
                    eprintln!("改寫已取消（{rid}）");
                    let _ = em.emit("cancelled", json!({})).await;
                }
                Err(Fail::Error(msg)) => {
                    eprintln!("改寫失敗：{msg}");
                    let _ = em.emit("error", json!({"message": msg})).await;
                }
            }
            me.cancels
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&rid);
            if let Some(core) = &me.core {
                core.set_busy(0);
            }
        });
        let stream = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|b| (Ok::<_, std::io::Error>(b), rx))
        });
        (
            [
                (header::CONTENT_TYPE, "text/event-stream; charset=utf-8"),
                (header::CACHE_CONTROL, "no-cache"),
                (header::HeaderName::from_static("x-accel-buffering"), "no"),
            ],
            axum::body::Body::from_stream(stream),
        )
            .into_response()
    }
}

/// 在背景執行緒跑會卡住的工作（檔案鎖、等 llama-server 載入、關程序）
pub(super) async fn run_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    crate::diagnostics::blocking(f).await
}
