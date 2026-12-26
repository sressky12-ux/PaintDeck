// 單鏡直接走影片台的 board 引擎，保留兩段式省記憶體；長片才需要 AV latent 交棒。
import { activeLoras, settings } from "./recipe.js";
import { checkRefs, referencePrompt, motionCount } from "./continuity.js";
// Persisted shots may come from Tela or another OS. Keep the exact name
// advertised by the target ComfyUI, including directory separators.
function localLoras(loras, caps) {
  const names = new Set([...(caps.loras || []), ...(caps.h3_loras || [])]);
  const key = name => name.replace(/\\/g, "/");
  const byPath = new Map();
  for (const name of names) {
    const k = key(name);
    byPath.set(k, byPath.has(k) ? null : name);
  }
  const seen = new Set();
  return loras.flatMap(({ name, strength }) => {
    const actual = names.has(name) ? name : byPath.get(key(name)) || name;
    if (seen.has(actual)) return [];
    seen.add(actual);
    return [{ name: actual, strength }];
  });
}
export function localRequest(chain, capabilities, ticket, accelerate, shot = null, motion = []) {
  const s = chain.segments[0];
  const items = [];
  if (chain.first) items.push({ kind: "image", name: chain.first, use: "anchor", secs: 0 });
  if (s.last && !shot?.motion) items.push({ kind: "image", name: s.last, use: "anchor", secs: -1 });
  if (shot) checkRefs(shot);
  const prompt = shot ? referencePrompt({ ...shot, prompt: s.text }, items) : s.text;
  if (!shot) for (const name of s.refs || []) items.push({ kind: "image", name, use: "ref" });
  if (capabilities.split_encode && capabilities.ref_latents === false && items.some((x) => x.use === "ref"))
    throw Error("多圖參考缺少 AnimaH3AddRefLatents，請先安裝或關閉參考");
  if (shot?.motion || motion.length) {
    if (!shot?.motion || motion.length !== motionCount || chain.first || !(s.secs > 0) ||
        capabilities.motion_frames !== motionCount || motion.some((name) => !/^h3_[a-f0-9]+\.png$/i.test(name)))
      throw Error("動作接續需要 22 張連續畫面、不能指定首幀");
    if (s.last) {
      if (!capabilities.motion_end) throw Error("目前後端未支援動作收尾，請先更新繪匣或移除尾幀");
      items.push({ kind: "image", name: s.last, use: "motion_end" });
    }
    for (const name of motion) items.push({ kind: "image", name, use: "motion" });
  }
  const cfg = settings(shot || {});
  const params = {
    h3_mode: "board",
    items,
    prompt,
    seconds: s.secs,
    aspect: chain.aspect || "16:9",
    quality: cfg.quality,
    steps: cfg.steps,
    seed: shot?.seed ?? -1,
    sampler: cfg.sampler,
    scheduler: cfg.h3.scheduler,
    film_ticket: ticket,
  };
  if (shot?.motion && shot.motionNative) {
    if (!capabilities.motion_native) throw Error("目前後端未支援沿用原片尺寸");
    params.motion_native = true;
  }
  const loras = activeLoras(cfg.loras);
  if (loras.length) params.loras = localLoras(loras, capabilities);
  if (cfg.h3Model) params.model=cfg.h3Model;
  else if (capabilities.pick) params.model = capabilities.pick;
  if (capabilities.chunk) params.ff_chunks = 8;
  if (capabilities.split_encode) params.split_encode = "on";
  if (cfg.two_pass) {
    if (cfg.selflift) throw Error("二次取樣與 SelfLift 只能選一種");
    if (items.some(x=>x.use!=="ref") || shot?.motion) throw Error("二次取樣只適用文生影片或一般參考，請取消首尾幀、接續及釘圖");
    if (!capabilities.two_pass) throw Error("請先從環境健檢補裝 H3 高畫質二次取樣節點與放大權重，重開 ComfyUI");
    params.two_pass=true;
  }
  const h = cfg.h3;
  if (h.size) params.size = h.size;
  if (h.cfg !== 1) params.cfg = h.cfg;
  for (const k of ["negative", "shift_video", "shift_audio"]) if (h[k]) params[k] = h[k];
  for (const k of ["disable", "overrides"]) if (h[k].length) params[k] = h[k];
  if (cfg.silent) params.silent = true;
  if (accelerate) {
    if (capabilities.selflift && cfg.selflift) params.selflift = true;
    if (cfg.speedup) params.speedup = true;
  }
  return { where: "local", count: 1, params };
}
export async function filmJob(api, ref) {
  const r = await api("/api/jobs?limit=300");
  return r.jobs.find((j) => j.params?.film_ticket === ref.ticket);
}

/** 只接自己這一筆的訊息。先連線再送出，避免第一段編碼失敗時沒有任務可查。 */
export async function startShot(api, body, progress) {
  const ws = new WebSocket((location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/ws");
  let task, job;
  const early = [];
  const handle = (m) => {
    if (m.type === "h3" && m.task === task) {
      if (m.state === "queued_local") job = m.jobs?.[0];
      progress({ message: m.msg, job });
      if (["stopped", "error", "done"].includes(m.state)) ws.close();
    } else if (job && m.job === job) {
      if (m.type === "progress") progress({ message: "本機取樣 " + m.value + " / " + m.max });
      if (m.type === "image") {
        progress({ message: "拍攝完成，可取回成品", gallery: m.image.id });
        ws.close();
      }
    }
  };
  ws.onmessage = (event) => {
    if (typeof event.data !== "string") return;
    const m = JSON.parse(event.data);
    if (!task) {
      if (m.type === "h3") early.push(m);
      return;
    }
    handle(m);
  };
  const timeout = setTimeout(() => ws.close(), 3600000);
  ws.onclose = () => clearTimeout(timeout);
  try {
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(Error("拍攝進度連線逾時，未開拍")), 10000);
      ws.onopen = () => {
        clearTimeout(timer);
        resolve();
      };
      ws.onerror = () => {
        clearTimeout(timer);
        reject(Error("拍攝進度連線失敗，未開拍"));
      };
    });
    const result = await api("/api/h3/generate", { json: body, timeout: 900000 });
    task = result.task;
    for (const m of early) handle(m);
    return result;
  } catch (e) {
    ws.close();
    throw e;
  }
}
