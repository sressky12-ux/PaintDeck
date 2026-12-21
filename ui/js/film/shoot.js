import { api, fileB64 } from "../util.js";
import {
  motionCount,
  checkMotionSize,
  motionRange,
  sampleTail,
  sampleChanges,
  roles,
  enabledRefs,
} from "./continuity.js";
import { localRequest, filmJob, startShot } from "./local.js";
import { fps, id, clipFor, fromLegacy, draft } from "./project.js";
import { graphPanel } from "./workspace.js";
import * as db from "./storage.js";
import { grab, reference } from "./frames.js";
import { settings, snapshotRecipe, telaLength, telaPlan } from "./recipe.js";
import { showTela } from "./tela-setup.js";
import { convertCut } from "./legacy.js";
import { editBeats } from "./beats.js";
import { retakes } from "./retakes.js";

const $ = (elId) => document.getElementById(elId);

const configFields = {
  engine: "engine",
  nativeSize: "size",
  genQuality: "quality",
  sampleSteps: "steps",
  vram: "budget",
  spark: "spark",
  sampler: "sampler",
  selflift: "selflift",
  speedup: "speedup",
};

const loraKey = (n) => String(n || "").replace(/\\/g, "/");
const loraBase = (n) => String(n || "").split(/[\\/]/).pop().replace(/\.(safetensors|sft|pt)$/i, "");

export function createFilmShoot(ctx) {
  const {
    action,
    addMedia,
    advisor,
    change,
    clips,
    current,
    endpoint,
    flushPrompt,
    key,
    load,
    notify,
    poster,
    save,
    shot,
    source,
    stop,
    videos,
  } = ctx;

  let loraCatalog = null,
    catalogRevision = 0;
  $("filmLoraSearch").oninput = paintLoraPick;

  function paintLoraPick() {
    const sel = $("loraPick");
    if (!sel) return;
    const prev = sel.value;
    sel.replaceChildren(new Option("選擇 H3 影片 LoRA…", ""));
    if (!loraCatalog) return;
    const search = $("filmLoraSearch").value.toLowerCase().trim();
    let left = 120;
    const addGroup = (label, list) => {
      const g = document.createElement("optgroup");
      g.label = label;
      for (const name of list) {
        if (!left) break;
        if (search && !name.toLowerCase().includes(search)) continue;
        g.append(new Option(loraBase(name), name));
        left--;
      }
      if (g.childElementCount) sel.append(g);
    };
    addGroup("H3 影片 LoRA", loraCatalog.h3);
    addGroup("其他本機 LoRA", loraCatalog.other);
    if ([...sel.options].some((o) => o.value === prev)) sel.value = prev;
    $("loraHint").textContent = loraCatalog.h3.length
      ? `找到 ${loraCatalog.h3.length} 顆 H3 影片 LoRA（共 ${loraCatalog.all.length} 顆本機 LoRA）；ComfyUI H3 與 Tela 都支援。`
      : loraCatalog.all.length
        ? `尚未偵測到 H3 家族 LoRA（其他本機 LoRA 共 ${loraCatalog.all.length} 顆）；請把 H3 LoRA 放進 ComfyUI\\models\\loras 後按重新整理。`
        : "目前沒有掃到本機 LoRA；放進 ComfyUI\\models\\loras 後按重新整理就會出現。";
  }

  async function loadLoras(force = false) {
    const tela = settings(shot()).engine === "tela";
    if (loraCatalog?.tela === tela && !force) return;
    if (loraCatalog?.tela !== tela) {
      loraCatalog = null;
      paintLoraPick();
    }
    const all = new Map(),
      h3 = new Set();
    const add = (n, isH3) => {
      const k = loraKey(n);
      if (!k) return;
      if (!all.has(k)) all.set(k, n);
      if (isH3) h3.add(k);
    };
    const revision = ++catalogRevision;
    const telaInfo = tela ? await api(endpoint + "/catalog").catch(() => null) : null;
    const h3Info = tela ? null : await api("/api/h3/info").catch(() => null);
    if (revision !== catalogRevision) return;
    for (const n of h3Info?.local?.h3_loras || []) add(n, true);
    for (const n of h3Info?.local?.loras || []) add(n, false);
    for (const n of telaInfo?.h3_loras || []) add(n, true);
    for (const n of telaInfo?.loras || []) add(n, false);
    const sortVal = (keys) => keys.map((k) => all.get(k)).sort((a, b) => a.localeCompare(b));
    if (!(tela ? telaInfo : h3Info?.local?.online)) {
      loraCatalog = null;
      paintLoraPick();
      $("loraHint").textContent = tela ? "讀取 Tela 清單失敗，請重新整理" : "ComfyUI 未連線，啟動後請重新整理影片 LoRA";
      return;
    }
    const names = sortVal([...all.keys()]);
    loraCatalog = { tela, h3: sortVal([...h3]), all: names, other: names.filter((n) => !h3.has(n)) };
    paintLoraPick();
  }

  function paintLoraList(s, list) {
    const box = $("loraList");
    if (!box) return;
    box.replaceChildren(
      ...list.map((item, idx) => {
        const row = document.createElement("div");
        row.className = "lora-row";
        const label = document.createElement("span");
        label.textContent = loraBase(item.name);
        label.title = item.name;
        const strength = document.createElement("input");
        strength.type = "number";
        strength.min = "-2";
        strength.max = "2";
        strength.step = "0.05";
        strength.value = String(item.strength);
        strength.ariaLabel = label.textContent + " 強度";
        strength.onchange = () => {
          const v = Math.max(-2, Math.min(2, Number(strength.value) || 0));
          change(() => {
            const next = settings(s).loras.map((x, i) => (i === idx ? { ...x, strength: v } : x));
            setSetup(s, "loras", next);
          });
        };
        const del = document.createElement("button");
        del.type = "button";
        del.textContent = "✕";
        del.title = "移除這顆 LoRA";
        del.onclick = () => change(() => setSetup(s, "loras", settings(s).loras.filter((_, i) => i !== idx)));
        row.append(label, strength, del);
        return row;
      }),
    );
  }

  function showSettings(s) {
    const cfg = settings(s),
      tela = cfg.engine === "tela";
    $("labSummary").textContent =
      tela && cfg.accel
        ? { fast: "極速", balanced: "均衡", refine: "精修" }[cfg.accel.mode] +
          " · " +
          cfg.size +
          " · " +
          (cfg.accel.checkpoint || "10Eros INT4")
        : (!tela && cfg.h3Model) || "";
    for (const [name, k] of Object.entries(configFields)) {
      const el = $(name);
      if (el.type === "checkbox") el.checked = cfg[k];
      else el.value = cfg[k];
    }
    $("cues").textContent = "分時提示 · " + (s.beats?.length || 0);
    const loraTag = cfg.loras.length ? " · " + cfg.loras.length + " LoRA" : "";
    $("recipeLabel").textContent =
      (tela ? "Tela · " + cfg.size : "H3 · " + { fast: "快速", standard: "標準", high: "細緻" }[cfg.quality]) +
      loraTag;
    paintLoraList(s, cfg.loras);
    $("runChain").hidden = !s.job?.chainLocal;
    $("telaFields").hidden = !tela;
    $("comfyFields").hidden = tela;
    $("seconds").hidden = $("accelerate").parentElement.hidden = $("seconds").labels[0].hidden = tela;
    $("accelerate").checked = s.setup?.accelerate ?? true;
    $("sampler").disabled = cfg.selflift && $("accelerate").checked;
    $("motionSizeLabel").hidden = tela || !s.motion;
    $("motionNote").hidden = tela || !s.motion;
    $("totalFrames").value = s.length + (s.motion ? motionCount : 0);
    $("netFrames").textContent =
      (s.motion ? "扣除 22 格動作，" : "") + "成片 " + s.length + " 格 · " + (s.length / fps).toFixed(3) + " 秒";
    $("totalFrames").disabled = !!s.asset || !!s.retakeWindow;
    $("reuseRecipe").disabled = !s.assets?.find((a) => a.id === s.asset)?.recipe;
    if ($("recipe").open && loraCatalog?.tela !== tela) void loadLoras();
    if (tela && !$("telaStatus").textContent) showTela($("telaStatus"), $("telaEngine"));
  }

  function resizeShot(s, n) {
    const ranges = clips().filter((c) => c.id === s.id);
    if (ranges.length !== 1 || current().in || current().out !== s.length || s.asset || s.retakeWindow)
      throw Error("請在未裁切的待拍鏡頭設定格數");
    current().out = s.length = n;
  }

  function setSetup(s, k, v) {
    const old = settings(s);
    s.setup = { ...old, [k]: v };
    const cfg = settings(s);
    if (k === "engine" && cfg.engine !== old.engine && !s.asset) {
      if (cfg.engine === "tela") {
        const raw = s.length + (s.motion ? motionCount : 0);
        resizeShot(s, telaLength(Math.min(362, Math.max(39, 5 + 17 * Math.round((raw - 5) / 17))), s.motion));
      } else resizeShot(s, Math.min(s.motion ? 14 : 15, Math.max(5, Math.round(s.length / fps))) * fps);
    }
  }

  for (let n = 39; n <= 362; n += 17) $("totalFrames").add(new Option(n + " 格", n));
  $("totalFrames").onchange = (e) => change(() => resizeShot(shot(), telaLength(+e.target.value, shot().motion)));
  for (const [name, k] of Object.entries(configFields))
    $(name).onchange = () => {
      const el = $(name);
      const val = el.type === "checkbox" ? el.checked : el.type === "number" ? Number(el.value) : el.value;
      if (k === "engine") $("telaStatus").textContent = "";
      change(() => setSetup(shot(), k, val));
    };
  $("accelerate").onchange = () => change(() => setSetup(shot(), "accelerate", $("accelerate").checked));
  $("recipe").addEventListener("toggle", () => {
    if ($("recipe").open) void loadLoras(false);
  });
  $("loraPick").addEventListener("focus", () => void loadLoras(false));
  $("loraRefresh").onclick = () => void loadLoras(true);
  $("loraAdd").onclick = () => {
    const name = $("loraPick").value;
    if (!name) return notify("請先選一顆影片 LoRA");
    const cur = settings(shot()).loras;
    if (cur.some((x) => loraKey(x.name) === loraKey(name))) return notify("這顆 LoRA 已經加入了");
    if (cur.length >= 8) return notify("單鏡最多掛 8 顆 LoRA");
    change(() => setSetup(shot(), "loras", [...cur, { name, strength: 1 }]));
  };

  function previousFor(s) {
    if (!s.link) return null;
    const prev = clips()[ctx.getFocusIndex() - 1];
    if (!prev || key(prev) !== s.link || !source(prev).asset) throw Error("請先採用上一鏡影片並確認接續");
    return prev;
  }

  const telaPath = (ref) => endpoint + "/" + encodeURIComponent(ref.ticket);
  let watchTimer, watching;

  function watchTela(s) {
    const ref = s.job,
      el = $("telaProgress");
    if (watching !== ref) $("draftActions").hidden = true;
    const pending = ref?.tela && !s.assets?.some((a) => a.recipe?.request?.ticket === ref.ticket);
    if (!pending) {
      clearTimeout(watchTimer);
      watching = null;
      el.hidden = true;
      $("draftActions").hidden = true;
      return;
    }
    el.hidden = false;
    if (watching === ref) return;
    clearTimeout(watchTimer);
    watching = ref;
    const poll = async () => {
      if (watching !== ref) return;
      try {
        if (ref.enhanced) {
          const url = "/api/film/jobs/" + encodeURIComponent(ref.ticket);
          const r = await api(url, { cache: "no-store" });
          if (watching !== ref) return;
          el.textContent = r.error || r.phase;
          $("stopShoot").hidden = !r.running;
          $("draftActions").hidden = !r.draft && !r.error;
          $("draftWatch").hidden = !r.draft;
          $("resumeJob").hidden = !r.error;
          $("resumeJob").textContent = r.draft ? "只重試放大" : "重新拍攝";
          $("draftWatch").onclick = () => {
            $("draftPlayer").src = $("draftDownload").href = url + "/draft";
            $("draftModal").showModal();
          };
          $("resumeJob").onclick = async () => {
            try {
              await api(url + "/resume", { json: {} });
              watching = null;
              watchTela(shot());
            } catch (e) {
              notify(e.message);
            }
          };
          if (!r.running) {
            if (r.done) advisor.record(ref, r);
            if (r.done)
              el.textContent = "已可取回成片" + (r.total_ms ? " · " + (+r.total_ms / 1000).toFixed(1) + " 秒" : "");
            return;
          }
          watchTimer = setTimeout(poll, 500);
          return;
        }
        const response = await fetch(telaPath(ref), { method: "HEAD", cache: "no-store" });
        if (watching !== ref) return;
        if (response.status === 202) {
          const elapsed = Math.max(0, Math.floor((Date.now() - (ref.started || Date.now())) / 1000));
          el.textContent = "Tela 拍攝中 · " + elapsed + " 秒";
        } else if (response.ok) {
          el.textContent = "拍攝完成，請取回成品";
          $("stopShoot").hidden = true;
          return;
        } else if (Date.now() - (ref.started || 0) > 10000) {
          const failure = await fetch(telaPath(ref), { cache: "no-store" });
          if (failure.ok) {
            await failure.body?.cancel();
            if (watching === ref) watchTimer = setTimeout(poll, 500);
            return;
          }
          const detail = await failure.json().catch(() => null);
          if (watching !== ref) return;
          el.textContent = detail?.error || "拍攝未完成，請按取回成品查看原因";
          $("stopShoot").hidden = true;
          return;
        }
      } catch {
        if (watching === ref) el.textContent = "正在重新連線…";
      }
      if (watching === ref) watchTimer = setTimeout(poll, 3000);
    };
    el.textContent = "準備拍攝…";
    watchTimer = setTimeout(poll, 1500);
  }

  async function shootTela(s) {
    const rev = ctx.getGeneration(),
      c = current(),
      prev = previousFor(s);
    const check = () => {
      if (shot() !== s || current() !== c || ctx.getGeneration() !== rev) throw Error("鏡頭已變動，請重新檢查");
    };
    if (c.in || c.out !== s.length || s.asset) throw Error("請選未裁切的待拍鏡頭");
    const cfg = settings(s);
    if (cfg.accel) {
      if (s.link || s.motion || s.first || s.last || enabledRefs(s).length)
        throw Error("請改用原版 Tela 處理接續或參考圖");
      if (s.job?.tela) {
        const prevState = await fetch(telaPath(s.job), { method: "HEAD", cache: "no-store" });
        if (prevState.ok) throw Error("上一鏡仍在拍攝或尚未取回");
        if (s.job.enhanced && (await api("/api/film/jobs/" + s.job.ticket)).draft)
          throw Error("已有初稿，請先取回或繼續放大");
      }
      check();
      const ticket = id(),
        seed = s.seed ?? crypto.getRandomValues(new Uint32Array(1))[0];
      const request = telaPlan(s, ticket, seed, null, []);
      if (request.loras) request.loras = request.loras.filter((l) => l.strength !== 0);
      const order = advisor.order(request, cfg.accel);
      if (!order) return;
      const recipe = snapshotRecipe(s, request, prev);
      recipe.model = order.checkpoint || "eros-v1-int4.safetensors";
      const task = {
        local: true,
        tela: true,
        enhanced: true,
        ticket,
        recipe,
        metric: advisor.key(cfg.accel, request),
        started: Date.now(),
      };
      change(() => (s.job = task));
      notify("正在送出拍攝單…");
      await ctx.getQueue();
      if (ctx.getDirty() || s.job !== task || !ctx.getProject().shots.includes(s)) throw Error("拍攝單未存妥");
      try {
        await api("/api/film/jobs", { json: order });
      } catch (e) {
        if (!(await api("/api/film/jobs/" + ticket).catch(() => null))) {
          if (s.job === task) change(() => { delete s.job; });
          throw e;
        }
      }
      if (shot() === s) {
        watching = null;
        watchTela(s);
        notify("任務已受理，可繼續編輯。");
      }
      return;
    }
    const info = await api(endpoint);
    check();
    if (!info.available) throw Error("缺少 " + info.missing.join("、") + "。可切回 ComfyUI。");
    if (info.busy) throw Error("另一鏡正在拍攝");
    if (s.job?.tela && (await fetch(telaPath(s.job), { method: "HEAD", cache: "no-store" })).ok)
      throw Error("這一鏡已有任務，請先取回或停止。");
    check();
    const seed = s.seed ?? (crypto.getRandomValues(new Uint32Array(1))[0] >>> 1);
    const limit = +$("retryLimit").value;
    const extra = limit ? "若片尾疑似停格，將自動更換種子，含首次最多拍 " + (limit + 1) + " 版。" : "";
    let first = s.first,
      motion = [];
    if (
      !confirm(
        "使用本機 Tela · " + settings(s).size + " · " + s.length + " 格，種子 " + seed + "。成品保存在本機工作目錄。" + extra,
      )
    )
      return;
    if (prev) {
      const url = videos.get(source(prev).asset);
      if (s.motion) {
        if (prev.out - prev.in < motionCount) throw Error("上一段可見畫面不足 22 幀");
        for (let n = prev.out - motionCount; n < prev.out; n++) {
          check();
          notify("擷取接續畫面 " + (motion.length + 1) + " / 22");
          motion.push(await reference(await grab(url, n)));
        }
      } else first = await reference(await grab(url, prev.out - 1));
    }
    check();
    const ticket = id(),
      request = telaPlan(s, ticket, seed, first, motion);
    if (limit) return runRetakes(s, request, prev, info.model, limit);
    const recipe = snapshotRecipe(s, request, prev);
    recipe.model = info.model;
    change(() => (s.job = { local: true, tela: true, ticket, recipe, started: Date.now() }));
    await ctx.getQueue();
    if (ctx.getDirty() || s !== shot() || s.job?.ticket !== ticket) throw Error("拍攝單未存妥");
    await api(endpoint, { json: request, timeout: 60000 });
    if (shot() === s) notify("Tela 已開拍，完成後請取回成品。可切換鏡頭。");
  }

  action("inspectRecipe", async () => {
    const s = shot(),
      cfg = settings(s),
      stored = s.assets?.find((a) => a.id === s.asset)?.recipe || s.job?.recipe;
    let data = stored;
    if (!stored || (!s.asset && !s.job)) {
      const prev = previousFor(s);
      const first = s.first || (!s.motion && prev ? "上一鏡可見尾格" : null);
      const motion = s.motion ? Array.from({ length: 22 }, (_, i) => "h3_" + i + ".png") : [];
      if (s.motion && (!prev || prev.out - prev.in < 22)) throw Error("請確認上一鏡有 22 格");
      if (cfg.engine === "tela") {
        const info = await api(endpoint);
        data = { ...info, request: telaPlan(s, "預覽", s.seed ?? "隨機", first, motion) };
      } else {
        const caps = (await api("/api/h3/info")).local;
        const chain = draft(ctx.getProject(), ctx.getFocusIndex(), true);
        chain.first = first;
        data = {
          online: caps.online,
          ref_latents: caps.ref_latents,
          request: localRequest(chain, caps, "預覽", $("accelerate").checked, s, motion).params,
        };
      }
      if (motion.length) data.context = "前段格號 " + (prev.out - 22) + "～" + (prev.out - 1) + "，預覽檔名為示意";
    }
    if (shot() !== s) return;
    const q = data.request || {},
      state = stored?.shot || s;
    const nodes = [
      ["參考素材", enabledRefs(state).length + " 張", "continuity"],
      ["分時提示", (state.beats || []).filter((b) => b.enabled).length + " 段", "cues"],
      ["接續方式", state.motion ? "22 格動作" : state.link ? "尾格" : state.first ? "首幀" : "獨立", "link"],
      ["引擎", q.size ? "Tela · " + q.size : "ComfyUI · " + (q.quality || "fast"), "recipeLabel"],
      ["取樣", q.steps + " 步 · " + (q.size ? "LCM" : q.selflift ? "SelfLift" : q.sampler), "sampleSteps"],
      ["LoRA", q.loras?.length || 0 ? q.loras.length + " 顆" : "無", "loraPick"],
      ["時間軸", state.length + " 格", "seconds"],
    ];
    $("flowNodes").replaceChildren(
      ...nodes.map(([name, label, field]) => {
        const button = document.createElement("button");
        button.textContent = name + " · " + label;
        button.disabled = !!stored;
        button.onclick = () => {
          $("planDialog").close();
          const el = $(field);
          if (el.closest("details")) el.closest("details").open = true;
          if (field === "cues") el.click();
          else if (field === "seconds" && cfg.engine === "tela") $("totalFrames").focus();
          else {
            el.scrollIntoView({ block: "nearest" });
            el.focus();
          }
        };
        return button;
      }),
    );
    $("planText").textContent = (stored ? "此版送出紀錄" : "拍攝預覽") + "\n" + JSON.stringify(data, null, 2);
    graphPanel(data, api);
    $("planDialog").showModal();
  });

  action("reuseRecipe", () => {
    const s = shot(),
      r = s.assets?.find((a) => a.id === s.asset)?.recipe;
    if (!r) return;
    const next = { ...structuredClone(r.shot), id: ctx.nextUid(), title: s.title + " · 重拍", take: 0 };
    if (Number.isInteger(r.request.seed) && r.request.seed >= 0) next.seed = r.request.seed;
    change(() => {
      ctx.getProject().shots.push(next);
      clips().splice(ctx.getFocusIndex(), 0, clipFor(next));
      ctx.resetView();
    });
  });

  action("shoot", async () => {
    flushPrompt();
    if (settings(shot()).engine === "tela") return shootTela(shot());
    const s = shot(),
      chain = draft(ctx.getProject(), ctx.getFocusIndex(), true);
    chain.where = "local";
    const revisionAtStart = ctx.getGeneration(),
      clip = current(),
      accelerate = $("accelerate").checked;
    const check = () => {
      if (s !== shot() || clip !== current() || ctx.getGeneration() !== revisionAtStart || accelerate !== $("accelerate").checked)
        throw Error("鏡頭或拍攝設定已變更，請重新開拍");
    };
    const caps = (await api("/api/h3/info")).local;
    check();
    if (!caps.online) throw Error("本機 ComfyUI 沒有連線");
    if (s.motion && caps.split_encode && caps.ref_latents === false && enabledRefs(s).length)
      throw Error("多圖參考缺少 AnimaH3AddRefLatents，請先安裝或關閉參考");
    if (!caps.split_encode && !confirm("缺少兩階段節點，繼續可能會用完記憶體。仍要開拍？")) return;
    const motion = [],
      secs = chain.segments[0].secs;
    const description =
      "使用本機顯卡拍攝 " +
      secs +
      " 秒，參考圖 " +
      enabledRefs(s).length +
      " 張，種子 " +
      (s.seed ?? "隨機") +
      "。完成後會保留在本機圖庫。";
    if (s.link && !s.first) {
      const prev = clips()[ctx.getFocusIndex() - 1];
      if (!prev || key(prev) !== s.link || !source(prev).asset)
        throw Error("請先採用上一鏡影片並確認接續，或改用獨立起拍");
      const url = videos.get(source(prev).asset);
      if (s.motion) {
        const frames = motionRange(s, prev, caps);
        const ending =
          (s.motionNative ? "沿用原片尺寸。" : "") +
          (s.last ? "指定尾幀會引導構圖回到選定畫面，姿勢差異大可能跳動。" : "");
        if (!confirm("取上一段原片末 22 幀，生成後會裁掉重疊影音。" + ending + description)) return;
        for (const n of frames) {
          check();
          notify("擷取接續畫面 " + (motion.length + 1) + " / " + frames.length);
          const image = await grab(url, n);
          check();
          if (s.motionNative && !motion.length) checkMotionSize(image, settings(s).quality);
          motion.push(await reference(image));
        }
      } else {
        if (!confirm("取上一段可見尾幀。" + description)) return;
        chain.first = await reference(await grab(url, prev.out - 1));
      }
    } else if (!confirm(description)) return;
    check();
    const ticket = id(),
      body = localRequest(chain, caps, ticket, accelerate, s, motion);
    change(() => (s.job = { local: true, ticket, recipe: snapshotRecipe(s, body.params, clips()[ctx.getFocusIndex() - 1]) }));
    await ctx.getQueue();
    if (ctx.getDirty() || s !== shot() || s.job?.ticket !== ticket) throw Error("專案未存妥或鏡頭已變更，未開拍");
    const r = await startShot(api, body, (update) => {
      const owner = ctx.getProject().shots.find((x) => x.job?.ticket === ticket);
      if (!owner) return;
      if (update.job) owner.job.job = update.job;
      if (update.gallery) {
        owner.job.gallery = update.gallery;
        save();
      }
      if (owner === shot()) $("warn").textContent = update.message;
    });
    if (s.job?.ticket === ticket && ctx.getProject().shots.includes(s)) {
      s.job.task = r.task;
      await save();
      if (!ctx.getDirty()) notify("已送本機單鏡拍攝，完成後點「取回成品」。");
    }
  });

  action("stopShoot", async () => {
    const job = shot().job;
    if (!job?.local || (!job.enhanced && !confirm("停止這一鏡的本機拍攝？"))) return;
    if (job.enhanced) await api("/api/film/jobs/" + job.ticket, { method: "DELETE" });
    else if (job.tela) await api(telaPath(job), { method: "DELETE" });
    else if (job.ticket) {
      const row = await filmJob(api, job);
      if (row && ["queued", "running"].includes(row.status)) await api("/api/cancel", { json: { job: row.id } });
      else if (!row && job.task) await api("/api/h3/stop", { json: { task: job.task } });
      else throw Error("目前沒有可停止的拍攝");
    } else await api("/api/h3/chain/stop", { json: { id: job.id } });
    notify("已送出停止請求");
  });

  action("cutImport", () => $("cutFiles").click());
  $("cutFiles").onchange = async (e) => {
    const files = Array.from(e.target.files);
    e.target.value = "";
    if (!files.length) return;
    const docs = files.filter((f) => /\.json$/i.test(f.name));
    if (docs.length !== 1) return notify("請一起選取一份 project.json 與用到的影片");
    document.body.inert = true;
    try {
      await ctx.getQueue();
      if (ctx.getDirty()) throw Error("請先另存目前作品");
      const data = await convertCut(JSON.parse(await docs[0].text()), files, async (file) => {
        const url = URL.createObjectURL(file),
          v = document.createElement("video");
        try {
          await new Promise((resolve, reject) => {
            v.onloadedmetadata = resolve;
            v.onerror = () => reject(Error("無法解碼 " + file.name));
            v.src = url;
          });
          return Math.floor(v.duration * fps + 0.0001);
        } finally {
          URL.revokeObjectURL(url);
        }
      });
      if (!confirm("建立「" + data.project.title + "」？\n" + data.notes.join("\n"))) return;
      const rev = await db.write(data.project, 0, data.blobs);
      await load(data.project, rev);
    } catch (err) {
      notify(err.message);
    } finally {
      document.body.inert = false;
    }
  };

  async function watchStory(job) {
    const status = $("aiStatus"),
      dlg = $("reviewStory");
    $("ai").disabled = true;
    status.hidden = false;
    status.textContent = "AI 拆鏡中，可繼續剪輯。";
    try {
      let p;
      do {
        await new Promise((r) => setTimeout(r, 2500));
        p = await api("/api/director/project/" + encodeURIComponent(job));
        status.textContent =
          "影片提示詞已寫好 " + p.segments.filter((s) => s.video?.trim()).length + "／" + p.segments.length + " 鏡";
      } while (p.running);
      if (!p.segments.length) throw Error("沒有產生分鏡，請在劇情分鏡查看任務");
      const button = document.createElement("button");
      button.textContent = "預覽 " + p.segments.length + " 鏡";
      button.onclick = () => {
        $("storyShots").replaceChildren(
          ...p.segments.map((s, i) => {
            const box = document.createElement("p");
            box.textContent = i + 1 + "　" + (s.title || "") + "　" + (s.video || s.summary || "尚未寫詞");
            return box;
          }),
        );
        dlg.showModal();
      };
      status.append("　", button);
      dlg.onclose = () => {
        status.hidden = true;
        $("ai").disabled = false;
      };
      $("later").onclick = () => dlg.close();
      action("useStory", async () => {
        dlg.close();
        await load(fromLegacy(p, false));
      });
    } catch (e) {
      status.textContent = e.message + "。草稿可由舊案轉入。";
      $("ai").disabled = false;
    }
  }

  window.importFilmVideo = async (galleryId) => {
    if (!Number.isSafeInteger(galleryId) || galleryId < 1 || document.body.inert)
      throw Error("工作台尚未就緒或影片編號無效");
    const owner = ctx.getProject();
    const r = await fetch("/img/" + galleryId);
    if (!r.ok) throw Error("讀取影片失敗");
    const media = await r.blob();
    if (ctx.getProject() !== owner) throw Error("已切換專案");
    await addMedia(media, "影片-" + galleryId + ".mp4", false);
  };

  if (parent !== window && typeof parent.openFilmTool === "function") {
    document.body.classList.add("embedded");
    if (parent.document.querySelector('#dirTabs [data-ic="cam"]')) {
      const tool = parent.document.querySelector('#dirTabs [data-ic="cam"]');
      $("filmTools").add(new Option(tool.textContent, tool.dataset.t));
    }
    $("filmTools").hidden = false;
    $("filmTools").onchange = (e) => {
      const value = e.target.value;
      e.target.value = "";
      stop();
      parent.openFilmTool(value);
    };
  }

  action("cues", () => {
    flushPrompt();
    const s = shot();
    editBeats($("cueDialog"), s, (rows) => {
      if (s === shot()) change(() => (s.beats = rows));
    });
  });

  action("library", async () => {
    const s = shot(),
      items = await api("/api/lib");
    if (s !== shot()) return;
    const list = $("assetList");
    list.replaceChildren();
    for (const it of items)
      for (const im of it.data?.images || []) {
        if (!im.file) continue;
        const b = document.createElement("button"),
          pic = new Image();
        pic.loading = "lazy";
        pic.src = "/api/assets/file/" + encodeURIComponent(im.file);
        b.append(pic, document.createTextNode(it.name || im.role || "參考圖"));
        b.onclick = async () => {
          const role = $("assetRole").value;
          try {
            $("assetDialog").close();
            const res = await fetch(pic.src);
            if (!res.ok) throw Error("資產圖讀取失敗");
            const blob = await res.blob();
            const r = await api("/api/h3/media", { json: { file_name: im.file, data_b64: await fileB64(blob) } });
            if (shot() !== s || r.kind !== "image") throw Error("鏡頭已切換或素材無效");
            poster(r.name);
            change(() => {
              s[role] = r.name;
              if (role === "first") {
                s.link = null;
                s.motion = false;
              }
              if (Object.hasOwn(roles, role)) s[role + "Off"] = false;
            });
          } catch (e) {
            notify(e.message);
          }
        };
        list.append(b);
      }
    if (!list.children.length) list.textContent = "資產庫沒有圖片，可直接從本機選取。";
    $("assetDialog").showModal();
  });

  async function runRetakes(s, request, prev, model, limit) {
    const d = $("retakeDialog"),
      status = $("retakeStatus"),
      controller = new AbortController(),
      signal = controller.signal;
    const original = snapshotRecipe(s, request, prev);
    let active, recipe;
    const cancel = () => {
      if (signal.aborted) return;
      controller.abort();
      if (active) api(telaPath(active), { method: "DELETE" }).catch(() => notify("已停止自動重拍，請檢查當前任務狀態"));
    };
    d.oncancel = (e) => {
      e.preventDefault();
      cancel();
    };
    $("retakeStop").onclick = cancel;
    d.showModal();
    try {
      const result = await retakes({
        request,
        signal,
        limit,
        async submit(next, pass) {
          if (shot() !== s) throw Error("已切換鏡頭");
          status.textContent = "第 " + (pass + 1) + " / " + (limit + 1) + " 版 · 種子 " + next.seed;
          recipe = { ...structuredClone(original), model, request: next };
          change(() => (s.job = { local: true, tela: true, ticket: next.ticket, recipe, started: Date.now() }));
          await ctx.getQueue();
          signal.throwIfAborted();
          if (ctx.getDirty() || s !== shot() || s.job?.ticket !== next.ticket) throw Error("拍攝單未存妥");
          await api(endpoint, { json: next, timeout: 60000 });
          active = next;
          if (signal.aborted) await api(telaPath(next), { method: "DELETE" });
        },
        async receive(next) {
          while (true) {
            const r = await fetch(telaPath(next), { signal, cache: "no-store" });
            if (r.status !== 202) {
              if (!r.ok) throw Error((await r.json()).error || "無法取回本次成品");
              const blob = await r.blob();
              active = null;
              return blob;
            }
            await new Promise((resolve) => setTimeout(resolve, 2500));
          }
        },
        async measure(file) {
          status.textContent = "比對最後 10 格…";
          const url = URL.createObjectURL(file);
          try {
            const rows = await sampleTail({ in: 0, out: original.shot.length }, (n) => grab(url, n));
            return sampleChanges(rows);
          } finally {
            URL.revokeObjectURL(url);
          }
        },
        async keep(next, blob, report) {
          if (s !== shot() || s.job?.ticket !== next.ticket) throw Error("鏡頭已切換，請手動取回");
          recipe.tail = report;
          await addMedia(blob, "Tela " + next.seed + (report.still ? " · 疑似停格" : " · 有動作"), true, false, null, recipe);
          await ctx.getQueue();
          if (ctx.getDirty() || !s.assets?.some((a) => a.recipe?.request?.ticket === next.ticket))
            throw Error("本版未存妥，停止重拍");
        },
      });
      notify(
        "已保留 " +
          result.length +
          " 版，" +
          (result.at(-1).still ? "最後一版仍疑似停格。" : "片尾有變化。") +
          "請從拍攝版本挑選。",
      );
    } catch (e) {
      if (!signal.aborted) throw e;
      notify("已停止自動重拍，已保存版本仍可使用。");
    } finally {
      $("retryLimit").value = "0";
      d.close();
    }
  }

  return { showSettings, resizeShot, setSetup, telaPath, watchTela, watchStory };
}
