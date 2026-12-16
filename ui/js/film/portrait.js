// 同景別的局部對照。只依灰階紋理尋找位置，不判定人物身分。
import { detail } from "./continuity.js";

export function portraitSamples(clips, index, assetOf) {
  const rows = [];
  let count = 0;
  for (let i = index; i >= 0 && count < 3; i--) {
    const clip = clips[i], asset = assetOf(clip);
    if (!asset) {
      if (i === index) continue;
      break;
    }
    count++;
    const last = clip.out - 1;
    for (const n of new Set([last, Math.floor((clip.in + last) / 2), clip.in])) {
      rows.unshift({ index: i, asset, frame: n });
    }
  }
  return rows;
}

export function square(w, h, x, y, ratio) {
  const size = Math.max(1, Math.round(Math.min(w, h) * Math.min(1, Math.max(0.1, ratio))));
  return {
    x: Math.min(w - size, Math.max(0, Math.round(x * w - size / 2))),
    y: Math.min(h - size, Math.max(0, Math.round(y * h - size / 2))),
    size,
  };
}

function patch(image, rect, n) {
  const out = new Uint8Array(n * n);
  for (let y = 0; y < n; y++) {
    const offset = (rect.y + Math.floor((y + 0.5) * rect.size / n)) * image.w + rect.x;
    for (let x = 0; x < n; x++) out[y * n + x] = image.gray[offset + Math.floor((x + 0.5) * rect.size / n)];
  }
  return out;
}

export function matchRegion(base, target, point, ratio) {
  const n = 16;
  const ref = patch(base, square(base.w, base.h, point.x, point.y, ratio), n);
  if (detail(ref, n) < 2) return { ...point, uncertain: true };
  let best = { ...point, loss: Infinity };
  for (let dy = -6; dy <= 6; dy++) {
    for (let dx = -8; dx <= 8; dx++) {
      const x = point.x + dx / 40, y = point.y + dy / 40;
      if (x < 0 || x > 1 || y < 0 || y > 1) continue;
      const next = patch(target, square(target.w, target.h, x, y, ratio), n);
      let diff = 0;
      for (let i = 0; i < next.length; i++) diff += Math.abs(next[i] - ref[i]);
      const loss = diff / next.length + (dx * dx + dy * dy) * 0.05;
      if (loss < best.loss) best = { x, y, loss };
    }
  }
  return { x: best.x, y: best.y, uncertain: best.loss > 35 };
}

export function snapshot(source) {
  const canvas = document.createElement("canvas");
  const scale = Math.min(1, 640 / Math.max(source.width, source.height));
  const w = canvas.width = Math.max(1, Math.round(source.width * scale));
  const h = canvas.height = Math.max(1, Math.round(source.height * scale));
  const ctx = canvas.getContext("2d");
  ctx.drawImage(source, 0, 0, w, h);
  const pixels = ctx.getImageData(0, 0, w, h).data;
  const gray = new Uint8Array(w * h);
  for (let j = 0; j < gray.length; j++) {
    const i = j * 4;
    gray[j] = (77 * pixels[i] + 150 * pixels[i + 1] + 29 * pixels[i + 2]) >> 8;
  }
  return { canvas, gray, w, h };
}

export function cropPortrait(source, point, ratio) {
  const { x, y, size } = square(source.width, source.height, point.x, point.y, ratio);
  const crop = document.createElement("canvas");
  crop.width = crop.height = size;
  crop.getContext("2d").drawImage(source, x, y, size, size, 0, 0, size, size);
  return crop;
}
// 只留縮圖。按套用後才按原始尺寸重取所選幀。
export function portraitPicker(rows, apply, allowEnd = false) {
  const el = (key) => document.getElementById("portrait" + key);
  const dialog = el("Dialog"), grid = el("Grid"), size = el("Size");
  let selected = 0, busy = false;
  const ratio = () => +size.value / 100;
  const label = (r) => r.label || "第 " + (r.index + 1) + " 段 · " + (r.frame + 1) + " 幀";
  function draw() {
    el("End").disabled = !rows[selected].asset || el("Crop").checked;
    el("Ratio").value = size.value + "%";
    const uncertain = rows.filter((r) => r.point.uncertain).length;
    el("Info").textContent = "已選 " + label(rows[selected]) + "。左邊為原圖，右邊為局部。" +
      (uncertain ? "有 " + uncertain + " 格差異較大，請確認框的位置。" : "");
    rows.forEach((r, i) => {
      const { x, y, size: side } = square(r.w, r.h, r.point.x, r.point.y, ratio());
      const ctx = r.view.getContext("2d");
      ctx.drawImage(r.canvas, 0, 0);
      ctx.lineWidth = Math.max(2, r.w / 60);
      ctx.strokeStyle = r.point.uncertain ? "#ff8a3d" : "#73f2c4";
      ctx.strokeRect(x, y, side, side);
      r.zoom.getContext("2d").drawImage(r.canvas, x, y, side, side, 0, 0, 240, 240);
      r.card.dataset.pick = String(selected === i);
      r.btn.setAttribute("aria-pressed", String(selected === i));
      r.btn.textContent = (r.point.uncertain ? "核對 · " : "") + label(r);
    });
  }
  function align() {
    for (const r of rows.slice(1)) r.point = matchRegion(rows[0], r, rows[0].point, ratio());
    draw();
  }
  grid.replaceChildren(...rows.map((r, i) => {
    r.point = { x: 0.5, y: 0.44 };
    r.view = r.canvas.cloneNode(false);
    r.zoom = document.createElement("canvas");
    r.zoom.width = r.zoom.height = 240;
    r.btn = document.createElement("button");
    r.card = document.createElement("div");
    r.card.className = "portraitCard";
    r.card.append(r.view, r.zoom, r.btn);
    r.view.onclick = (event) => {
      if (busy) return;
      const box = r.view.getBoundingClientRect();
      r.point = { x: (event.clientX - box.left) / box.width, y: (event.clientY - box.top) / box.height };
      selected = i;
      if (!i) align();
      else draw();
    };
    r.btn.onclick = r.zoom.onclick = () => {
      if (busy) return;
      selected = i;
      draw();
    };
    return r.card;
  }));
  el("Crop").checked = false;
  size.oninput = draw;
  el("Align").onclick = align;
  el("Close").onclick = () => dialog.close();
  dialog.oncancel = (e) => { if (busy) e.preventDefault(); };
  el("End").hidden = !allowEnd;
  el("Crop").onchange = draw;
  el("End").onclick = () => submit(true);
  el("Apply").onclick = () => submit(false);
  async function submit(end) {
    if (busy) return;
    busy = dialog.inert = true;
    const row = rows[selected];
    try {
      await apply(row, !end && el("Crop").checked ? ratio() : null, end);
      dialog.close();
    } catch (e) {
      el("Info").textContent = e.message;
    } finally {
      busy = dialog.inert = false;
    }
  }
  dialog.onclose = () => {
    grid.replaceChildren();
    el("Crop").onchange = el("End").onclick = size.oninput = el("Apply").onclick = el("Align").onclick = null;
    dialog.onclose = dialog.oncancel = null;
  };
  align();
  dialog.showModal();
  grid.scrollTop = 0;
}
