import { copyText } from "../util.js";
import { enlargePanel } from "./enlarge.js";
import { grab } from "./frames.js";
import { fps, len } from "./project.js";
import { meter, findings, report, SIZE, UNSEEN } from "./quality.js";

const TINT = { cut: "#ff6b57", flash: "#ffd25e", freeze: "#5c8fd6", drift: "#c79bff", pin: "#77c9a2" };
const ROWS = 60;
const make = (tag, name, text) => {
  const el = document.createElement(tag);
  if (name) el.className = name;
  if (text != null) el.textContent = text;
  return el;
};
const button = (text, onclick) => {
  const el = make("button", "", text);
  el.type = "button";
  el.onclick = onclick;
  return el;
};
const breathe = () => new Promise((done) => setTimeout(done));

async function feed(m, rgb, signal) {
  for (let i = 0; i < rgb.length; i += SIZE * 240) {
    signal.throwIfAborted();
    m.push(rgb.subarray(i, i + SIZE * 240));
    await breathe();
  }
}

async function decode(blob, clip, signal, update) {
  const m = meter(),
    total = len(clip),
    // 每塊都要重送整個檔案；大檔用後端上限少送幾次，小檔切細一點讓進度會動。
    most = blob.size > 200 * 1048576 ? 7200 : 1440;
  update(0);
  while (m.frames < total) {
    const lap = m.frames ? 1 : 0,
      frames = Math.min(most, total - m.frames + lap),
      form = new FormData();
    form.append("file", blob, "source");
    const r = await fetch("/api/film/scan?start=" + (clip.in + m.frames - lap) + "&frames=" + frames, {
      method: "POST",
      body: form,
      signal,
    });
    if (!r.ok || r.headers.get("content-type") !== "application/octet-stream") throw Error("後端無法掃描");
    const rgb = new Uint8Array(await r.arrayBuffer());
    if (rgb.length !== frames * SIZE) throw Error("掃描結果不完整");
    // 重疊的那格必須一模一樣，否則尋位偏了，塊界會假裝有一刀。
    if (lap && m.last.some((v, i) => v !== rgb[i])) throw Error("分塊接不齊");
    await feed(m, rgb.subarray(lap * SIZE), signal);
    update(m.frames);
  }
  return m;
}

// 沒有後端、缺 FFmpeg 或時間戳對不齊時，用瀏覽器逐格取樣。
async function sample(url, clip, signal, update) {
  const m = meter(),
    total = len(clip),
    video = document.createElement("video"),
    canvas = document.createElement("canvas");
  canvas.width = 64;
  canvas.height = 36;
  video.muted = true;
  const pen = canvas.getContext("2d", { willReadFrequently: true });
  pen.imageSmoothingQuality = "high";
  const wait = (event, start) =>
    new Promise((resolve, reject) => {
      const finish = (error) => {
        clearTimeout(timer);
        signal.removeEventListener("abort", stop);
        video[event] = video.onerror = null;
        if (error) reject(error);
        else resolve();
      };
      const stop = () => finish(signal.reason),
        timer = setTimeout(() => finish(Error("讀取影片逾時")), 12000);
      video[event] = () => finish();
      video.onerror = () => finish(Error("素材無法解碼"));
      signal.addEventListener("abort", stop, { once: true });
      start();
    });
  try {
    await wait("onloadeddata", () => (video.src = url));
    const rgb = new Uint8Array(SIZE);
    for (let i = 0; i < total; i++) {
      signal.throwIfAborted();
      await wait("onseeked", () => (video.currentTime = (clip.in + i + 0.5) / fps));
      pen.drawImage(video, 0, 0, 64, 36);
      const rgba = pen.getImageData(0, 0, 64, 36).data;
      for (let a = 0, b = 0; a < rgba.length; a += 4) {
        rgb[b++] = rgba[a];
        rgb[b++] = rgba[a + 1];
        rgb[b++] = rgba[a + 2];
      }
      m.push(rgb);
      if (i % 12 === 0) update(i);
    }
    return m;
  } finally {
    video.removeAttribute("src");
    video.load();
  }
}

function plot(canvas, r, pins, chosen) {
  const ratio = devicePixelRatio || 1,
    width = Math.max(1, Math.round(canvas.clientWidth * ratio)),
    height = Math.max(1, Math.round(canvas.clientHeight * ratio)),
    pen = canvas.getContext("2d"),
    floor = height - 10 * ratio;
  canvas.width = width;
  canvas.height = height;
  let top = 12;
  for (const v of r.changes) top = Math.max(top, v);
  // 開根號後，平常的起伏與硬切的尖峰才能在同一張圖裡都看得到。
  const x = (f) => (f / Math.max(1, r.frames - 1)) * (width - 1),
    y = (v) => floor - Math.sqrt(v / top) * (floor - 6 * ratio),
    line = (f, from, to, tint) => {
      pen.fillStyle = tint;
      pen.fillRect(x(f) - ratio, from, 2 * ratio, to - from);
    };
  pen.fillStyle = TINT.freeze + "66";
  for (const f of r.freezes) pen.fillRect(x(f.start), 0, Math.max(3 * ratio, x(f.length)), floor);
  // 一個像素蓋住好幾格時取最大值，長片的單格尖峰才不會被略過。
  const peaks = new Float32Array(width).fill(-1);
  r.changes.forEach((v, i) => {
    const k = Math.round(x(i));
    peaks[k] = Math.max(peaks[k], v);
  });
  pen.strokeStyle = "#a5aab4";
  pen.lineWidth = ratio;
  pen.beginPath();
  peaks.forEach((v, k) => v >= 0 && pen.lineTo(k, y(v)));
  pen.stroke();
  for (const c of r.cuts) line(c.frame, y(c.score), floor, TINT.cut);
  for (const c of r.flashes) line(c.frame, y(c.score), floor, TINT.flash);
  if (r.drift.hit) line(r.drift.worst, 0, floor, TINT.drift);
  for (const p of pins) line(p, floor + 2 * ratio, height, TINT.pin);
  if (chosen !== null) line(chosen, 0, height, "#ffffff");
}

export function mountFilmCheck(ctx) {
  const id = typeof ctx.button === "string" ? ctx.button : ctx.button.id;
  let saved = null;
  ctx.action(id, () => {
    const project = ctx.project(),
      index = ctx.focus(),
      clip = project.clips[index],
      shot = clip && project.shots.find((s) => s.id === clip.id),
      url = shot && ctx.videos.get(shot.asset);
    if (!url) throw Error("選取已拍攝的片段後再驗收");
    const range = { in: clip.in, out: clip.out },
      total = len(range),
      pins = (shot.poses || [])
        .filter((p) => !p.off && Number.isInteger(p.at) && p.at >= range.in && p.at < range.out)
        .map((p) => p.at - range.in),
      key = JSON.stringify([project.id, shot.asset, url, range, pins]);
    open({ key, url, range, total, pins, title: shot.title || "第 " + (index + 1) + " 鏡", same, enlarge: (how) => ctx.enlarge(shot, how) });
    function same() {
      const now = ctx.project();
      return now.id === project.id && now.clips[ctx.focus()]?.clipId === clip.clipId;
    }
  });

  function open({ key, url, range, total, pins, title, same, enlarge }) {
    const dialog = make("dialog", "fc-dialog"),
      body = make("div", "fc-body"),
      head = make("div", "row"),
      heading = make("h3", "", "成片驗收 · " + title),
      status = make("p", "fc-status"),
      progress = make("progress", "fc-progress"),
      result = make("div", "fc-body"),
      foot = make("div", "row"),
      closing = new AbortController(),
      copy = button("複製報告", async () => {
        await copyText(report(saved.r, { title, fps }));
        copy.textContent = "已複製";
        setTimeout(() => (copy.textContent = "複製報告"), 1600);
      }),
      again = button("重新檢查", () => run()),
      stop = button("取消", () => dialog.close());
    let resize = null,
      thumbs = null;
    heading.id = "fcHeading";
    dialog.setAttribute("aria-labelledby", heading.id);
    status.setAttribute("role", "status");
    progress.max = total;
    progress.setAttribute("aria-label", "檢查進度");
    head.append(heading, make("div", "space"), button("關閉", () => dialog.close()));
    foot.append(stop, again, copy);
    const bigger = enlargePanel({ url, signal: closing.signal, send: async (how) => { if (!(await enlarge(how))) return false; dialog.close(); return true; } });
    body.append(head, status, progress, result, bigger, foot);
    dialog.append(body);
    document.body.append(dialog);
    // 專案可能被別的分頁同步或快捷鍵換掉；舊片的結果不能留在新專案上。
    const watch = setInterval(() => same() || dialog.close(), 400);
    dialog.onclose = () => {
      clearInterval(watch);
      closing.abort(new DOMException("已取消", "AbortError"));
      thumbs?.abort();
      resize?.disconnect();
      dialog.remove();
    };
    dialog.showModal();
    if (saved?.key === key) show(saved);
    else run();

    function busy(on) {
      progress.hidden = stop.hidden = !on;
      again.hidden = copy.hidden = on;
    }
    async function run() {
      const signal = closing.signal,
        update = (how) => (n) => {
          progress.value = n;
          status.textContent = how + "　" + n + " / " + total + " 格";
        };
      saved = null;
      thumbs?.abort();
      result.replaceChildren();
      busy(true);
      let how = "本機解碼";
      try {
        let m;
        try {
          m = await decode(await (await fetch(url, { signal })).blob(), range, signal, update(how));
        } catch (e) {
          signal.throwIfAborted();
          how = "瀏覽器逐格取樣";
          m = await sample(url, range, signal, update(how));
        }
        signal.throwIfAborted();
        saved = { key, how, r: m.finish({ fps, pins }) };
        show(saved);
      } catch (e) {
        if (signal.aborted) return;
        busy(false);
        copy.hidden = true;
        status.textContent = "沒有完成：" + e.message;
      }
    }
    function show({ r, how }) {
      busy(false);
      const rows = findings(r, fps);
      status.textContent =
        (rows.length ? "找到 " + rows.length + " 處可疑，請逐處看過再決定。" : "硬切、閃格、停格、色調漂移都沒有發現問題。") +
        (r.still ? "整段本來就近乎靜止，所以不判停格。" : "");
      const totals = make("div", "fc-totals");
      for (const [name, value, hit] of [
        ["硬切", r.cuts.length + " 處", r.cuts.length],
        ["閃格", r.flashes.length + " 處", r.flashes.length],
        ["停格", r.still ? "不判定" : r.freezes.length + " 段", r.freezes.length],
        ["色調漂移", r.drift.hit ? "色差 " + r.drift.score.toFixed(1) : "未發現", r.drift.hit],
      ]) {
        const box = make("div", "fc-total", name);
        box.dataset.hit = !!hit;
        box.append(make("b", "", value));
        totals.append(box);
      }
      const canvas = make("canvas", "fc-curve"),
        legend = make("div", "fc-legend"),
        spot = make("p", "fc-note", "點曲線可跳到那一格。" + how + "，" + r.frames + " 格，格號從 0 起算。"),
        list = make("div", "fc-list");
      canvas.setAttribute("role", "img");
      canvas.setAttribute("aria-label", "逐格變化曲線，可疑處也列在下方清單");
      for (const [name, tint] of [
        ["硬切", TINT.cut],
        ["閃格", TINT.flash],
        ["停格", TINT.freeze],
        ["漂移", TINT.drift],
        ...(pins.length ? [["姿勢釘格", TINT.pin]] : []),
      ]) {
        const item = make("span", "", name);
        item.style.setProperty("--fc-tint", tint);
        legend.append(item);
      }
      let chosen = null;
      canvas.onclick = (e) => {
        const box = canvas.getBoundingClientRect(),
          near = (6 / box.width) * r.frames,
          at = Math.max(0, Math.min(r.frames - 1, Math.round(((e.clientX - box.left) / box.width) * (r.frames - 1))));
        // 長片一個像素就是好幾格，點在標記附近就對準標記。
        const mark = rows.map((x) => x.frame).sort((a, b) => Math.abs(a - at) - Math.abs(b - at))[0];
        chosen = mark !== undefined && Math.abs(mark - at) <= near ? mark : at;
        ctx.seek(chosen);
        spot.textContent = "已跳到第 " + chosen + " 格（" + (chosen / fps).toFixed(2) + " 秒），變化 " + r.changes[chosen].toFixed(1) + "。關閉視窗就能看到。";
        plot(canvas, r, pins, chosen);
      };
      const pairs = [];
      for (const row of rows.slice(0, ROWS)) {
        const el = make("div", "fc-row"),
          words = make("div"),
          pair = make("div", "fc-pair");
        words.append(make("b", "", row.type), make("p", "", row.time + " · 第 " + row.frame + " 格"), make("p", "fc-note", row.detail));
        pair.setAttribute("aria-label", "第 " + row.pair.join(" 格與第 ") + " 格");
        el.append(
          words,
          pair,
          button("跳到這格", () => {
            dialog.close();
            ctx.seek(row.frame);
            ctx.notify(title + " · " + row.type + "，第 " + row.frame + " 格");
          }),
        );
        list.append(el);
        pairs.push([pair, row.pair]);
      }
      if (rows.length > ROWS) list.append(make("p", "fc-note", "先列前 " + ROWS + " 處，其餘 " + (rows.length - ROWS) + " 處在複製的報告裡。"));
      result.replaceChildren(totals, canvas, legend, spot, list, make("p", "fc-note", UNSEEN));
      resize?.disconnect();
      resize = new ResizeObserver(() => plot(canvas, r, pins, chosen));
      resize.observe(canvas);
      thumbs?.abort();
      thumbs = new AbortController();
      fill(pairs, thumbs.signal);
    }
    async function fill(pairs, signal) {
      for (const [host, frames] of pairs)
        for (const n of frames) {
          if (signal.aborted) return;
          const small = make("canvas");
          small.title = "第 " + n + " 格";
          try {
            const pic = await grab(url, range.in + n),
              scale = Math.min(1, 240 / Math.max(pic.width, pic.height));
            small.width = Math.max(1, Math.round(pic.width * scale));
            small.height = Math.max(1, Math.round(pic.height * scale));
            small.getContext("2d").drawImage(pic, 0, 0, small.width, small.height);
          } catch {
            small.title += "，縮圖讀取失敗";
          }
          if (!signal.aborted) host.append(small);
        }
    }
  }
}
