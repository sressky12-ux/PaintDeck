import { draft, len, split } from "./project.js";
import { settings, telaPlan } from "./recipe.js";
import { motionCount, motionRange, enabledRefs } from "./continuity.js";
import { localRequest } from "./local.js";

export function reviewShots(p, caps, tela) {
  const shots = new Map(p.shots.map((s) => [s.id, s]));
  let at = 0;
  return p.clips.map((c, i) => {
    const s = shots.get(c.id),
      prev = p.clips[i - 1],
      last = prev && shots.get(prev.id),
      cfg = settings(s);
    const row = { at, name: s.title, engine: cfg.engine, frames: len(c), note: "已採用", ready: false };
    at += len(c);
    if (s.asset) return row;
    try {
      if (s.job) {
        row.note = "已有拍攝紀錄，請查任務或取回";
        return row;
      }
      if (!s.prompt.trim()) throw Error("尚缺提示詞");
      if (s.link && (!last?.asset || s.link !== [prev.id, last.asset, prev.out].join(":")))
        throw Error("請先完成前鏡並確認接續");
      if (s.motion && (!s.link || s.first || !prev || len(prev) < motionCount)) throw Error("需要前鏡 22 格動作");
      const motion = s.motion ? Array.from({ length: motionCount }, (_, n) => "h3_" + n + ".png") : [];
      const first = s.first || (!s.motion && s.link ? "h3_0.png" : null);
      if (cfg.engine === "tela") {
        if (c.in || c.out !== s.length) throw Error("請選未裁切的待拍鏡頭");
        telaPlan(s, "預覽", s.seed ?? 0, first, motion);
        if (!tela?.available) throw Error("Tela 未就緒 " + (tela?.missing || []).join("、"));
        if (tela.busy) throw Error("Tela 忙碌中");
      } else {
        const chain = draft(p, i, true);
        if (!caps?.online) throw Error("ComfyUI 尚未連線");
        if (s.motion) motionRange(s, prev, caps);
        localRequest({ ...chain, first }, caps, "預覽", true, s, motion);
      }
      row.note =
        (s.motion ? "接動作" : s.link ? "接尾格" : "獨立") +
        " · " +
        enabledRefs(s).length +
        " 張參考 · " +
        (s.poses?.length ? s.poses.filter((x) => !x.off).length + " 張姿勢 · " : "") +
        cfg.steps +
        " 步";
      row.ready = true;
    } catch (e) {
      row.error = true;
      row.note = e.message;
    }
    return row;
  });
}

// 將相鄰兩畫面的 RGB 直方圖與縮圖差異混合，降低平移被誤認成換景的機率。
export function fingerprint(data, stride = 4) {
  const hist = new Float32Array(48);
  for (let i = 0; i < data.length; i += stride) for (let k = 0; k < 3; k++) hist[k * 16 + (data[i + k] >> 4)]++;
  return { hist, data, stride };
}
export function difference(a, b) {
  let shift = 0,
    pixels = 0;
  for (let i = 0; i < a.hist.length; i++) shift += Math.abs(a.hist[i] - b.hist[i]);
  for (let i = 0; i < a.data.length; i += a.stride)
    for (let k = 0; k < 3; k++) pixels += Math.abs(a.data[i + k] - b.data[i + k]);
  const count = (a.data.length * 3) / a.stride;
  return (0.35 * shift + (0.3 * pixels) / 255) / count;
}
export function cutPoints(scores, threshold, gap) {
  const points = [];
  for (let i = gap; i <= scores.length - gap; i++) {
    if (scores[i] < threshold || scores[i] < scores[i - 1] || scores[i] <= scores[i + 1]) continue;
    const last = points.at(-1);
    if (last != null && i - last < gap) {
      if (scores[last] < scores[i]) points[points.length - 1] = i;
    } else points.push(i);
  }
  return points;
}
async function scan(url, c, signal, update) {
  const form = new FormData();
  form.append("file", await (await fetch(url, { signal })).blob(), "source");
  const r = await fetch("/api/film/scan?start=" + c.in + "&frames=" + len(c), { method: "POST", body: form, signal });
  if (r.ok && r.headers.get("content-type") === "application/octet-stream") {
    const data = new Uint8Array(await r.arrayBuffer()),
      size = 64 * 36 * 3;
    if (data.length !== size * len(c)) throw Error("掃描結果不完整");
    const scores = [];
    let prev;
    for (let i = 0; i < data.length; i += size) {
      const next = fingerprint(data.subarray(i, i + size), 3);
      scores.push(prev ? difference(prev, next) : 0);
      prev = next;
    }
    return scores;
  }
  // 舊伺服器、缺 FFmpeg 或素材的時間戳無法對齊，改用瀏覽器依格取樣。
  const video = document.createElement("video"),
    canvas = document.createElement("canvas");
  canvas.width = 64;
  canvas.height = 36;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  const wait = (event) =>
    new Promise((resolve, reject) => {
      const abort = () => finish(Error("已停止"));
      const timer = setTimeout(() => finish(Error("讀取影片逾時")), 12000);
      function finish(error) {
        clearTimeout(timer);
        signal.removeEventListener("abort", abort);
        video[event] = video.onerror = null;
        if (error) reject(error);
        else resolve();
      }
      video[event] = () => finish();
      video.onerror = () => finish(Error("素材無法解碼"));
      signal.addEventListener("abort", abort, { once: true });
    });
  try {
    const ready = wait("onloadedmetadata");
    video.src = url;
    await ready;
    const scores = [];
    let prev;
    for (let i = 0; i < len(c); i++) {
      signal.throwIfAborted();
      const done = wait("onseeked");
      video.currentTime = (c.in + i + 0.5) / 24;
      await done;
      ctx.drawImage(video, 0, 0, 64, 36);
      const next = fingerprint(ctx.getImageData(0, 0, 64, 36).data);
      scores.push(prev ? difference(prev, next) : 0);
      prev = next;
      if (i % 12 === 0) update(i);
    }
    return scores;
  } finally {
    video.removeAttribute("src");
    video.load();
  }
}
export function directing({ project, focus, select, change, api, endpoint, action, videos, grab, flushPrompt }) {
  const $ = (k) => document.getElementById(k);
  action("shotPlan", async () => {
    flushPrompt();
    const p = project(),
      d = $("runList"),
      host = $("runRows");
    d.showModal();
    host.textContent = "正在檢查本機拍攝環境…";
    const need = new Set(p.shots.filter((s) => !s.asset).map((s) => settings(s).engine));
    const [caps, tela] = await Promise.all([
      need.has("comfy") ? api("/api/h3/info").catch(() => null) : null,
      need.has("tela") ? api(endpoint).catch(() => null) : null,
    ]);
    if (!d.open || project() !== p) return;
    const rows = reviewShots(p, caps?.local, tela);
    host.replaceChildren(
      ...rows.map((r, i) => {
        const el = document.createElement("article"),
          b = document.createElement("button");
        el.dataset.error = !!r.error;
        for (const label of [
          i + 1 + "　" + r.name,
          (r.engine === "tela" ? "Tela" : "H3") + " · " + r.frames + " 格",
          r.note,
        ]) {
          const item = document.createElement("span");
          item.textContent = label;
          el.append(item);
        }
        b.textContent = r.ready ? "前往開拍" : "前往鏡頭";
        b.onclick = () => {
          d.close();
          select(i);
          $("direct").click();
        };
        el.append(b);
        return el;
      }),
    );
    $("runSummary").textContent =
      rows.length +
      " 鏡 · " +
      rows.filter((r) => r.ready).length +
      " 鏡可試拍 · " +
      rows.filter((r) => r.error).length +
      " 鏡需處理";
  });
  $("runClose").onclick = () => $("runList").close();
  action("sceneCut", async () => {
    const p = project(),
      i = focus(),
      c = p.clips[i],
      url = videos.get(p.shots.find((s) => s.id === c.id).asset);
    if (!url) throw Error("選取已拍攝的片段後再掃描");
    if (len(c) > 7200) throw Error("一次最多掃描 5 分鐘，請先分段");
    const d = $("sceneDialog"),
      status = $("sceneStatus"),
      list = $("sceneList"),
      apply = $("sceneApply");
    const controller = new AbortController();
    d.onclose = () => controller.abort();
    $("sceneClose").onclick = () => d.close();
    $("cutLevel").onchange = null;
    apply.disabled = true;
    list.replaceChildren();
    d.showModal();
    status.textContent = "本機解碼中…";
    try {
      const scores = await scan(
        url,
        c,
        controller.signal,
        (n) => (status.textContent = "讀取第 " + (n + 1) + " / " + len(c) + " 格"),
      );
      let seq = 0;
      async function candidates() {
        const ticket = ++seq,
          points = cutPoints(scores, +$("cutLevel").value / 100, 12);
        list.replaceChildren();
        apply.disabled = true;
        status.textContent =
          points.length > 96 ? "候選超過 96 處，請提高門檻" : points.length + " 處候選 · 取消勾選可保留原鏡";
        for (const n of points.slice(0, 96)) {
          const el = document.createElement("label"),
            box = document.createElement("input");
          box.type = "checkbox";
          box.checked = true;
          box.value = n;
          el.append(box, "第 " + (n + 1) + " 格 · 差異 " + Math.round(scores[n] * 100) + "%");
          list.append(el);
          for (const f of [n - 1, n]) {
            if (ticket !== seq || controller.signal.aborted) return;
            const pic = await grab(url, c.in + f),
              small = document.createElement("canvas");
            small.width = 160;
            small.height = 90;
            small.getContext("2d").drawImage(pic, 0, 0, 160, 90);
            el.append(small);
          }
        }
        if (ticket === seq) apply.disabled = !points.length || points.length > 96;
      }
      $("cutLevel").onchange = () => candidates().catch((e) => (status.textContent = e.message));
      apply.onclick = () => {
        const cuts = [...list.querySelectorAll("input:checked")].map((el) => +el.value).reverse();
        if (!cuts.length || p !== project() || p.clips[i] !== c) return;
        d.close();
        change(() => {
          for (const f of cuts) split(p, i, f);
          select(i);
        });
      };
      await candidates();
    } catch (e) {
      if (d.open) status.textContent = e.message;
    }
  });
}
