import { api, fileB64 } from "../util.js";
import {
  motionCount,
  checkMotionSize,
  motionRange,
  sampleTail,
  sampleChanges,
  roles,
  roleImages,
  setRoleImages,
  enabledRefs,
} from "./continuity.js";
import { localRequest, filmJobs, startShot } from "./local.js";
import { boardItems, castSheet, checkCast } from "./h3-board.js";
import { fps, id, clipFor, comfyMax, fromLegacy, draft } from "./project.js";
import { graphPanel } from "./workspace.js";
import * as db from "./storage.js";
import { grab, reference } from "./frames.js";
import { settings, snapshotRecipe, spectralBlock, storedSetup, telaFrames, telaLayout, telaPlan } from "./recipe.js";
import { fitPoses, spreadPoses } from "./poses.js";
import { mountPoseDesk } from "./pose-desk.js";
import { mountH3Options } from "./h3-options.js";
import { comfyShot } from "./tela-comfy.js";
import { mountShotTools, receipt } from "./tela-workflow.js";
import { castWithSound } from "./tela-media.js";
import { mountTelaMedia } from "./tela-media-ui.js";
import { mountTelaOptions } from "./tela-options.js";
import { showTela } from "./tela-setup.js";
import { convertCut } from "./legacy.js";
import { editBeats } from "./beats.js";
import { retakes } from "./retakes.js";

const $ = (elId) => document.getElementById(elId);

const configFields = {
  engine: "engine",
  genQuality: "quality",
  sampleSteps: "steps",
  vram: "budget",
  spark: "spark",
  sampler: "sampler",
  speedup: "speedup",
  telaSilent: "silent",
  telaWarm: "warm",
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

  function paintLoraList(s, list, tela) {
    const box = $("loraList");
    if (!box) return;
    const edit = (idx, patch) => change(() => setSetup(s, "loras", settings(s).loras.map((x, i) => (i === idx ? { ...x, ...patch } : x))));
    box.replaceChildren(
      ...list.map((item, idx) => {
        const row = document.createElement("div");
        row.className = "lora-row";
        const on = Object.assign(document.createElement("input"), { type: "checkbox", checked: !item.off, title: "暫時關閉也會保留設定" });
        on.ariaLabel = "啟用 " + loraBase(item.name);
        on.onchange = () => edit(idx, { off: !on.checked });
        const label = document.createElement("span");
        label.textContent = loraBase(item.name);
        label.title = item.name;
        const strength = Object.assign(document.createElement("input"), { type: "number", min: -10, max: 10, step: 0.05, value: item.strength });
        strength.ariaLabel = label.textContent + " 強度";
        strength.onchange = () => edit(idx, { strength: Math.max(-10, Math.min(10, Number(strength.value) || 0)) });
        const mode = document.createElement("select");
        mode.append(new Option("自動", ""), new Option("旁掛", "branch"), new Option("合併", "fold"), new Option("參考", "ref"));
        mode.value = item.mode || "";
        mode.hidden = !tela;
        mode.title = "旁掛：INT4、INT8 都能用。合併：只適合 INT8 或 BF16。參考：只作用在參考圖。";
        mode.ariaLabel = label.textContent + " 掛載方式";
        mode.onchange = () => edit(idx, { mode: mode.value });
        const del = Object.assign(document.createElement("button"), { type: "button", textContent: "✕", title: "移除這顆 LoRA" });
        del.onclick = () => change(() => setSetup(s, "loras", settings(s).loras.filter((_, i) => i !== idx)));
        row.append(on, label, strength, mode, del);
        return row;
      }),
    );
  }

  function showSettings(s) {
    const cfg = settings(s),
      tela = cfg.engine === "tela";
    $("labSummary").textContent = (!tela && cfg.h3Model) || "";
    $("genShotModel").onclick = () => $("openLab").click();
    if(!tela){
      $("genModelName").textContent=cfg.h3Model||"自動選擇 H3";
      $("genModelState").textContent="ComfyUI · 變更底模";
      $("genShotModel").dataset.alert="false";
    }
    for (const [name, k] of Object.entries(configFields)) {
      const el = $(name);
      if (el.type === "checkbox") el.checked = cfg[k];
      else el.value = k === "budget" && !cfg[k] ? "" : cfg[k];
    }
    $("cues").textContent = "分時提示 · " + (s.beats?.length || 0);
    const mounted = cfg.loras.filter((l) => !l.off).length;
    const loraTag = mounted ? " · " + mounted + " LoRA" : "";
    $("recipeLabel").textContent =
      (tela ? "Tela · " + cfg.size + " · " + cfg.tune.sampler : "H3 · " + { fast: "快速", standard: "標準", high: "細緻" }[cfg.quality]) +
      loraTag;
    paintLoraList(s, cfg.loras, tela);
    $("runChain").hidden = !s.job?.chainLocal;
    $("telaFields").hidden = !tela;
    $("comfyFields").hidden = tela;
    $("seconds").hidden = $("seconds").labels[0].hidden = tela;
    $("samplePath").value = cfg.two_pass ? "hq" : cfg.selflift ? "lift" : "direct";
    $("sampler").title = cfg.selflift ? "SelfLift 缺件時使用的取樣器" : "";
    $("motionSizeLabel").hidden = tela || !s.motion;
    $("motionNote").hidden = tela || !s.motion;
    mediaDesk.paint(s);
    shotTools.paint(s);
    if (tela) options.paint(s, cfg);
    else {options.hide();h3Options.paint(cfg);}
    options.paintPresets();
    const poses = s.poses?.length || 0;
    $("poseOpen").textContent = "姿勢時間軸 · " + (poses ? poses + " 張" : "未使用");
    if (poses) opened.add(s.id);
    poseDesk.paint(s, tela && opened.has(s.id));
    $("reuseRecipe").disabled = !s.assets?.find((a) => a.id === s.asset)?.recipe;
    if ($("recipe").open && loraCatalog?.tela !== tela) void loadLoras();
    if (tela && !$("telaStatus").textContent) showTela($("telaStatus"), $("telaEngine"));
  }

  const locked = (s) => !!s.asset || !!s.retakeWindow;

  /** change() 之後會接著顯示「儲存中」與「已存」，改動時的說明要等存完再出現才看得到。 */
  const tell = (text) => setTimeout(() => void ctx.getQueue().finally(() => notify(text)));

  function resizeShot(s, n) {
    const ranges = clips().filter((c) => c.id === s.id);
    if (ranges.length !== 1 || current().in || current().out !== s.length || locked(s))
      throw Error("請在未裁切的待拍鏡頭設定格數");
    const before = s.length;
    current().out = s.length = n;
    if (!s.poses?.length) return;
    // 還是「平均分配」的樣子就跟著新片長重排；手調過的一張都不動。
    const even = spreadPoses(s.poses, before);
    if (even.every((p, i) => p.at === s.poses[i].at)) {
      s.poses = spreadPoses(s.poses, n);
      return;
    }
    const fit = fitPoses(s.poses, n);
    s.poses = fit.poses;
    if (n > before) tell("片長變長了。姿勢圖位置沒動，想重新排開請按「平均分配」");
    if (fit.moved) tell("片長變短，" + fit.moved + " 張超出的姿勢圖已移到片尾附近，其他位置沒動");
  }

  function setSetup(s, k, v) {
    const old = settings(s);
    if (k === "silent" && old.engine === "tela" && !locked(s)) s.prompt = castWithSound(s, v);
    s.setup = storedSetup({ ...old, [k]: v });
    const cfg = settings(s);
    if (k !== "engine" || cfg.engine === old.engine || s.asset) return;
    if (cfg.engine === "tela") {
      // 切去 ComfyUI 時收起來的姿勢放回原位；中途改過片長才需要挪。
      if (s.parked?.poses) s.poses = fitPoses(s.parked.poses, s.length).poses;
      delete s.parked;
      return;
    }
    const notes = [];
    if (s.poses) {
      s.parked = { poses: s.poses };
      delete s.poses;
      notes.push("姿勢圖只有 Tela 會用，已先收起來，切回 Tela 就會放回原位");
    }
    if (s.length > comfyMax) {
      resizeShot(s, comfyMax);
      notes.push("ComfyUI 節點最長 149 秒，已縮短");
    } else if (s.length > 15 * fps) notes.push("這一鏡 " + +(s.length / fps).toFixed(2) + " 秒。ComfyUI 一次算完整段，15 秒以上很吃顯存，拍不動再縮短");
    if (notes.length) tell(notes.join("；"));
  }

  const options = mountTelaOptions({
    shot, change, notify: tell, setSetup, locked, assets:()=>mediaDesk.assets(),
    resize: (n) => change(() => { telaFrames(n, shot().motion); resizeShot(shot(), n); }),
  });

  const h3Options = mountH3Options({ shot, change, setSetup });
  const mediaDesk = mountTelaMedia({shot,change,notify,locked,resizeShot});

  async function uploadPoses(files) {
    const names = [];
      for (const f of files) {
        notify("上傳姿勢圖 " + (names.length + 1) + " / " + files.length);
        const r = await api("/api/h3/media", { json: { file_name: f.name, data_b64: await fileB64(f) }, timeout: 300000 });
        if (r.kind !== "image" || !r.name) throw Error("未取得姿勢圖");
        names.push(r.name);
      }
      return names;
    }
  const shotTools=mountShotTools({shot,change,resizeShot,notify,locked,upload:uploadPoses,assets:mediaDesk.assets});
  const opened = new Set();
  const poseDesk = mountPoseDesk($("poseDesk"), {
    fps, shot, change, notify, locked,
    // 時間軸畫的是成片，接續鏡頭實拍前 22 格是上一鏡的重疊，要先扣掉。
    plan(s) {
      const p = telaLayout(s), lead = s.motion ? motionCount : 0;
      const shift = (n) => Math.max(0, Math.min(s.length, n - lead));
      return { ...p, windows: p.windows.map((w) => ({ start: shift(w.start), end: shift(w.end) })) };
    },
    upload: uploadPoses,
    clear: () => change(() => { delete shot().poses; }),
  });
  $("poseOpen").onclick = () => {
    const s = shot();
    opened.add(s.id);
    poseDesk.paint(s, true);
    $("poseDesk").scrollIntoView({ block: "nearest" });
  };
  for (const [name, k] of Object.entries(configFields))
    $(name).onchange = () => {
      const el = $(name);
      const val = el.type === "checkbox" ? el.checked : el.type === "number" ? Number(el.value) : el.value;
      if (k === "engine") $("telaStatus").textContent = "";
      change(() => setSetup(shot(), k, val));
    };
  $("samplePath").onchange = () => change(() => {
    const s=shot(), route=$("samplePath").value;
    s.setup=storedSetup({...settings(s),selflift:route==="lift",two_pass:route==="hq"});
  });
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
    if (cur.length >= 32) return notify("單鏡最多掛 32 顆 LoRA");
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
  const collected = new Set();
  let typed = -Infinity, composing = false;
  document.addEventListener("compositionstart", () => { composing = true; }, true);
  document.addEventListener("compositionend", () => { composing = false; typed = performance.now(); }, true);
  document.addEventListener("input", () => { typed = performance.now(); }, true);
  /** 人還停在這一鏡就直接收片，切走了或正在編輯別的就留給「取回成品」。 */
  function collect(s, ref) {
    // 自動重拍自己會收每一版，這裡再收一次就存成兩份。
    if (shot() !== s || s.job !== ref || collected.has(ref.ticket) || $("retakeDialog").open) return;
    // 正在打字或調參數時先等一下，收片會重畫面板。
    if (composing || performance.now() - typed < 3000) return void setTimeout(() => collect(s, ref), 2000);
    collected.add(ref.ticket);
    flushPrompt();
    $("fetchTake").click();
  }

  function watchTela(s) {
    const ref = s.job,
      el = $("telaProgress"),
      pv = $("telaPreview");
    if (watching !== ref) $("draftActions").hidden = true;
    const pending = ref?.tela && !s.assets?.some((a) => a.recipe?.request?.ticket === ref.ticket);
    if (!pending) {
      clearTimeout(watchTimer);
      watching = null;
      el.hidden = true;
      if (pv) pv.hidden = true;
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
          el.textContent = r.error || r.phase + (r.preview && r.preview_steps ? ` · 預覽 ${r.preview_step ?? 0}/${r.preview_steps}` : "");
          if (pv) {
            if (r.running && r.preview) {
              const nextSrc = url + "/preview?s=" + encodeURIComponent(r.preview_seq ?? Date.now());
              if (pv.dataset.src !== nextSrc) {
                pv.dataset.src = nextSrc;
                pv.src = nextSrc;
              }
              pv.hidden = false;
            } else {
              pv.hidden = true;
              delete pv.dataset.src;
            }
          }
          $("stopShoot").hidden = !r.running;
          $("draftActions").hidden = !r.draft && !r.error;
          $("draftWatch").hidden = !r.draft || !!ref.recipe?.upscale;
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
            if (pv) pv.hidden = true;
            if (r.done) {
              if(ref.recipe && r.done && !ref.recipe.upscale)ref.recipe.timing={...r.timing,ms:Number(r.total_ms)||null};
              advisor.record(ref, r);
              collect(s, ref);
            }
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
          collect(s, ref);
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

  /** 這張拍攝單的成品已經收進版本列，不必再擋下一次開拍。 */
  const taken = (s) => !!s.assets?.some((a) => a.recipe?.request?.ticket === s.job.ticket);

  /** 放大這一鏡目前採用的版本。成功受理回傳 true，使用者取消回傳 false。 */
  async function enlarge(s, { scale, detail }) {
    const from = s.assets?.find((a) => a.id === s.asset),
      url = from && videos.get(from.id);
    if (!url) throw Error("這一鏡還沒有採用的影片");
    const prior = s.job;
    if (prior?.tela && !taken(s)) {
      if ((await fetch(telaPath(prior), { method: "HEAD", cache: "no-store" })).ok)
        throw Error("這一鏡還有工作沒收回，請先取回或停止");
      if (prior.enhanced && (await api("/api/film/jobs/" + encodeURIComponent(prior.ticket))).draft)
        throw Error("已有初稿，請先取回或繼續放大");
    }
    const policy = localStorage.getItem("film.install") || "ask",
      cap = await api("/api/film/capabilities"),
      lack = cap.upscale;
    if (lack?.error) throw Error(lack.error);
    const bytes = lack.reduce((n, x) => n + x.size, cap.engine_size || 0);
    if (bytes && policy === "offline") throw Error("缺少放大模型，拍攝單目前設為只用本機檔案");
    if (bytes && policy === "ask" && !confirm("放大需要先下載約 " + (bytes / 1e9).toFixed(2) + " GB。同意 Tela 與 RelayVSR 授權並下載？")) return false;
    const response = await fetch(url);
    if (!response.ok) throw Error("讀不到原片，請重新載入");
    const film = await response.blob();
    if (shot() !== s || s.asset !== from.id || s.job !== prior) throw Error("鏡頭或版本已切換，請重新放大");
    const ticket = id(),
      recipe = structuredClone(from.recipe || snapshotRecipe(s, {}, null)),
      cfg = settings(s);
    recipe.request.ticket = ticket;
    delete recipe.timing;
    recipe.upscale = { from: from.id, scale, ...(detail === null ? {} : { detail }) };
    const task = { local: true, tela: true, enhanced: true, ticket, recipe, started: Date.now() };
    change(() => (s.job = task));
    await ctx.getQueue();
    if (ctx.getDirty() || s.job !== task || !ctx.getProject().shots.includes(s)) throw Error("放大單未存妥");
    const query = new URLSearchParams({ ticket, scale, budget: cfg.budget || 0, install: policy !== "offline" });
    if (detail !== null) query.set("detail", detail);
    if (cfg.device !== null) query.set("device", cfg.device);
    try {
      await api("/api/film/upscale?" + query, { method: "POST", body: film, timeout: 0 });
    } catch (e) {
      if (!(await api("/api/film/jobs/" + ticket).catch(() => null))) {
        if (s.job === task) change(() => { delete s.job; });
        throw e;
      }
    }
    if (shot() === s) {
      watching = null;
      watchTela(s);
    }
    notify("開始放大，可以繼續編輯。完成後會自動換上，原片保留。");
    return true;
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
    if (s.job?.tela && !taken(s)) {
      if ((await fetch(telaPath(s.job), { method: "HEAD", cache: "no-store" })).ok) throw Error("這一鏡已有任務，請先取回或停止。");
      // 舊版均衡留下的初稿還能續放大，別被新的拍攝蓋掉。
      if (s.job.enhanced && (await api("/api/film/jobs/" + s.job.ticket).catch(() => null))?.draft) throw Error("已有初稿，請先取回或繼續放大");
    }
    check();
    const seed = s.seed ?? (crypto.getRandomValues(new Uint32Array(1))[0] >>> 1);
    const limit = +$("retryLimit").value;
    if (limit && !confirm("若片尾疑似停格會自動換種子重拍，含首次最多拍 " + (limit + 1) + " 版。開始？")) return;
    let first = s.first;
    const motion = [];
    if (prev) {
      const url = videos.get(source(prev).asset);
      if (s.motion) {
        if (prev.out - prev.in < motionCount) throw Error("上一段可見畫面不足 22 幀");
        for (let n = prev.out - motionCount; n < prev.out; n++) {
          check();
          notify("擷取接續畫面 " + (motion.length + 1) + " / 22");
          motion.push(await reference(await grab(url, n)));
        }
      } else first ||= await reference(await grab(url, prev.out - 1));
    }
    check();
    const ticket = id(),
      request = telaPlan(s, ticket, seed, first, motion, $("telaModel").dataset.stationModel,$("telaModel").dataset.precision);
    if (request.loras) request.loras = request.loras.filter((l) => l.strength !== 0);
    const order = await advisor.order(request, cfg);
    if (!order) return;
    check();
    const recipe = snapshotRecipe(s, request, prev);
    recipe.model = request.checkpoint || advisor.main();
    if (limit) return runRetakes(s, order, recipe, limit);
    const task = { local: true, tela: true, enhanced: true, ticket, recipe, metric: advisor.key(request, cfg.device), started: Date.now() };
    change(() => (s.job = task));
    const why = spectralBlock(s);
    notify(why ? "這一鏡有" + why + "，不開加速。正在送出…" : "正在送出拍攝單…");
    await ctx.getQueue();
    if (ctx.getDirty() || s.job !== task || !ctx.getProject().shots.includes(s)) throw Error("拍攝單未存妥");
    try {
      await api("/api/film/jobs", { json: order });
    } catch (e) {
      // 沒送成就把紀錄收回，否則稍後會被「任務不存在」蓋掉真正原因。逾時但已受理的要留著。
      if (!(await api("/api/film/jobs/" + ticket).catch(() => null))) {
        if (s.job === task) change(() => { delete s.job; });
        throw e;
      }
    }
    if (shot() === s) {
      watching = null;
      watchTela(s);
      notify("已開拍，完成後會自動收片。可以繼續編輯或接著拍下一鏡。");
    }
  }

  action("inspectRecipe", async () => {
    const s = shot(),
      cfg = settings(s),
      stored = s.assets?.find((a) => a.id === s.asset)?.recipe || s.job?.recipe;
    // 還沒採用成品的鏡頭一律看目前設定。送拍失敗的人正需要在這裡改。
    const live = !s.asset;
    let data = stored, prepare;
    if (live) {
      const prev = previousFor(s);
      const first = s.first || (!s.motion && prev ? "上一鏡可見尾格" : null);
      const motion = s.motion ? Array.from({ length: 22 }, (_, i) => "h3_" + i + ".png") : [];
      if (s.motion && (!prev || prev.out - prev.in < 22)) throw Error("請確認上一鏡有 22 格");
      if (cfg.engine === "tela") {
        const info = await api(endpoint);
        data = { ...info, request: telaPlan(s, "預覽", s.seed ?? "隨機", first, motion, info.default) };
      } else {
        const caps = (await api("/api/h3/info")).local;
        const chain = draft(ctx.getProject(), ctx.getFocusIndex(), true);
        chain.first = first;
        data = {
          online: caps.online,
          ref_latents: caps.ref_latents,
          request: localRequest(chain, caps, "預覽", true, s, motion).params,
        };
        // 節點圖要讀實際圖片尺寸，按下組合節點時才擷取上一鏡畫面。
        if (prev && !s.first) prepare = async () => {
          const url = videos.get(source(prev).asset), real = [];
          if (s.motion) for (let n = prev.out - motionCount; n < prev.out; n++) real.push(await reference(await grab(url, n)));
          else chain.first = await reference(await grab(url, prev.out - 1));
          return localRequest(chain, caps, "預覽", true, s, real).params;
        };
      }
      if (motion.length) data.context = "前段格號 " + (prev.out - 22) + "～" + (prev.out - 1) + "，預覽檔名為示意";
    }
    if (shot() !== s) return;
    const q = data.request || {},
      state = live ? s : stored?.shot || s;
    const poses = q.pins?.filter((n) => n != null).length || 0;
    const bigger = !live && data.upscale;
    // 匯入的影片放大後沒有拍攝參數可列，只列放大這一項。
    const nodes = bigger && !q.steps ? [["放大", bigger.scale + " 倍", "filmCheck"]] : [
      ...(bigger ? [["放大", bigger.scale + " 倍", "filmCheck"]] : []),
      poses ? ["姿勢圖", poses + " 張 · 釘格", "poseOpen"] : ["參考素材", enabledRefs(state).length + " 張", "continuity"],
      ["分時提示", (state.beats || []).filter((b) => b.enabled).length + " 段", "cues"],
      ["接續方式", poses ? "姿勢長鏡" : state.motion ? "22 格動作" : state.link ? "尾格" : state.first ? "首幀" : "獨立", "link"],
      ...(q.media ? [["影音素材", q.media.items.map(i=>i.role).join("、")+" · "+q.media.sound, "telaBoard"]] : []),
      ["引擎", !q.h3_mode ? "Tela · " + q.size + (q.tune?.quant ? " · "+q.tune.quant.toUpperCase() : /int8/i.test(q.checkpoint || "") ? " · INT8" : "") + (q.silent ? " · 無聲" : "") : "ComfyUI · " + (q.size || q.quality || "fast"), "recipeLabel"],
      ["取樣", q.two_pass ? "首段 " + q.steps + " 步 ＋ 高畫質二次取樣" : q.steps + " 步 · " + (!q.h3_mode ? (q.tune?.sampler || "lcm").toUpperCase() : q.selflift ? "SelfLift" : q.sampler), "sampleSteps"],
      ["LoRA", q.loras?.length || 0 ? q.loras.length + " 顆" : "無", "loraPick"],
      ["時間軸", state.length + " 格", "seconds"],
    ];
    $("flowNodes").replaceChildren(
      ...nodes.map(([name, label, field]) => {
        const button = document.createElement("button");
        button.textContent = name + " · " + label;
        button.disabled = !live;
        button.onclick = () => {
          $("planDialog").close();
          const generating = document.body.classList.contains("generating");
          const el = $(generating && field === "continuity" ? "genRoles" : generating && field === "recipeLabel" ? "engine" : field);
          if (generating) {
            const pane = el.closest("#genOptions > div");
            if (pane) document.querySelector('#genTabs [data-page="' + pane.id + '"]').click();
          }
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
    const timing=receipt(stored?.timing);
    $("telaReceipt").hidden=!timing;
    $("telaReceipt").textContent=(live?"上次實拍":"本版實拍")+" · "+timing;
    $("planText").textContent = (live ? "拍攝預覽" : "此版送出紀錄") + "\n" + JSON.stringify(data, null, 2) +
      (live && stored ? "\n\n上次送出紀錄\n" + JSON.stringify(stored, null, 2) : "");
    graphPanel(data, api, live && cfg.engine === "comfy" ? {
      prepare,
      disable: cfg.h3.disable,
      overrides: cfg.h3.overrides,
      save: (patch) => change(() => setSetup(s, "h3", { ...settings(s).h3, ...patch })),
    } : null);
    const exportBox=$("telaGraphBox"),exportButton=$("telaGraphSave"),note=$("telaGraphNote");
    exportBox.hidden=!(live && cfg.engine==="tela");
    exportButton.onclick=null;
    exportButton.disabled=true;
    if(!exportBox.hidden){
      try{
        if(cfg.device!=null)throw Error("指定顯卡無法寫進工作流，請使用系統預設");
        const inventory={...data,loraNames:loraCatalog?.tela?loraCatalog.all:null};
        const graph=comfyShot(data.request,inventory);
        note.textContent="使用繪匣本機啟動節點和 Tela 官方拍攝節點。把 JSON 拖入同機 ComfyUI，確認欄位後執行。檔案含提示詞與素材檔名，不含素材和權重；換電腦需另備。影片需新版繪匣節點、單檔至多 64 MiB。由 SaveVideo 再編碼，檔案不會逐位元相同。";
        exportButton.disabled=false;
        exportButton.onclick=()=>{
          const output=$("releaseNode").checked ? comfyShot(data.request,inventory,true) : graph;
          const file=new Blob([JSON.stringify(output,null,2)],{type:"application/json"});
          const a=document.createElement("a");
          a.href=URL.createObjectURL(file);
          a.download="PaintDeck-Tela-"+data.request.seed+".json";
          a.click();setTimeout(()=>URL.revokeObjectURL(a.href),60000);
        };
      }catch(e){note.textContent=e.message}
    }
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
      clip = current();
    const check = () => {
      if (s !== shot() || clip !== current() || ctx.getGeneration() !== revisionAtStart)
        throw Error("鏡頭或拍攝設定已變更，請重新開拍");
    };
    const caps = (await api("/api/h3/info")).local;
    const sheet = castSheet(s);
    if (sheet?.refmod) {
      const [status, assets] = await Promise.all([api("/api/refmod/status"), api("/api/lib")]);
      checkCast(s, status, assets);
    }
    check();
    if (!caps.online) throw Error("本機 ComfyUI 沒有連線");
    const h = settings(s).h3;
    if (!caps.split_encode && h.split_encode !== "off" && !confirm("缺少兩階段節點，繼續可能會用完記憶體。仍要開拍？")) return;
    const motion = [],
      secs = chain.segments[0].secs;
    const description =
      "使用本機顯卡拍攝 " +
      (h.count > 1 ? h.count + " 支，每支 " : "") +
      secs +
      " 秒，參考圖 " +
      enabledRefs(s).length +
      " 張，種子 " +
      (s.seed ?? "隨機") +
      "。" + (boardItems(s).length ? "素材板 " + boardItems(s).length + " 件。" : "") +
      (sheet ? "固定角色：" + sheet.cast.map(c => c.name + (sheet.refmod && c.refmod ? "（鎖臉）" : "")).join("、") + "。" : "") +
      "完成後會保留在本機圖庫。";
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
          if (s.motionNative && !motion.length) checkMotionSize(image);
          motion.push(await reference(image));
        }
      } else {
        if (!confirm("取上一段可見尾幀。" + description)) return;
        chain.first = await reference(await grab(url, prev.out - 1));
      }
    } else if (!confirm(description)) return;
    check();
    const ticket = id(),
      body = localRequest(chain, caps, ticket, true, s, motion);
    change(() => (s.job = { local: true, ticket, ...(body.count > 1 ? { count: body.count } : {}), recipe: snapshotRecipe(s, body.params, clips()[ctx.getFocusIndex() - 1]) }));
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
      const rows = await filmJobs(api, job);
      const active = rows.filter(row => ["queued", "running"].includes(row.status));
      if (active.length) {
        for (const row of active) await api("/api/cancel", { json: { job: row.id } });
      } else if (!rows.length && job.task) await api("/api/h3/stop", { json: { task: job.task } });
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
              if (Object.hasOwn(roles, role)) setRoleImages(s, role, [r.name, ...roleImages(s, role).slice(1)]);
              else s[role] = r.name;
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

  async function runRetakes(s, order, original, limit) {
    const d = $("retakeDialog"),
      status = $("retakeStatus"),
      controller = new AbortController(),
      signal = controller.signal;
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
        request: original.request,
        signal,
        limit,
        async submit(next, pass) {
          if (shot() !== s) throw Error("已切換鏡頭");
          status.textContent = "第 " + (pass + 1) + " / " + (limit + 1) + " 版 · 種子 " + next.seed;
          recipe = { ...structuredClone(original), request: next };
          change(() => (s.job = { local: true, tela: true, enhanced: true, ticket: next.ticket, recipe, started: Date.now() }));
          await ctx.getQueue();
          signal.throwIfAborted();
          if (ctx.getDirty() || s !== shot() || s.job?.ticket !== next.ticket) throw Error("拍攝單未存妥");
          await api("/api/film/jobs", { json: { ...order, shot: { ...order.shot, ticket: next.ticket, seed: next.seed } } });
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

  return { enlarge, showSettings, resizeShot, setSetup, telaPath, watchTela, watchStory, starter: options.starter, presetsReady: options.ready };
}
