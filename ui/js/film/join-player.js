import { fps } from "./project.js";

// 保留剪點兩側各半秒。短片不補格，避免製造假的停頓。
export function joinWindow(left, right) {
  const rows = [];
  for (let frame = Math.max(left.in, left.out - fps / 2); frame < left.out; frame++)
    rows.push({ side: 0, frame });
  const cut = rows.length;
  for (let frame = right.in; frame < Math.min(right.out, right.in + fps / 2); frame++)
    rows.push({ side: 1, frame });
  return { cut, rows };
}

export function joinPlayer(dialog, left, right, grab) {
  const el = (id) => dialog.querySelector("#join" + id);
  const { cut, rows } = joinWindow(left, right);
  const view = el("View"), play = el("Play"), scrub = el("Scrub"), panel = el("Panel");
  const ctx = view.getContext("2d");
  const frames = [];
  let closed = false, timer, pos = cut;
  const events = new AbortController();
  const on = (node, type, fn) => node.addEventListener(type, fn, { signal: events.signal });
  function pause() {
    clearInterval(timer);
    timer = null;
    play.textContent = "播放";
  }
  function show(index) {
    pos = index;
    scrub.value = pos;
    ctx.drawImage(frames[pos], 0, 0);
    const row = rows[pos];
    el("Now").textContent = (row.side ? "本段" : "前段") + " · 第 " + (row.frame + 1) + " 幀" +
      (pos === cut ? "（接點）" : "");
    view.classList.toggle("joined", pos === cut);
  }
  function start() {
    pause();
    play.textContent = "暫停";
    timer = setInterval(() => show((pos + 1) % frames.length), 1000 / fps / Number(el("Rate").value));
  }
  panel.hidden = true;
  const open = el("Loop");
  function toggle(loop) {
    panel.hidden = !loop;
    el("Grid").hidden = el("Stats").hidden = dialog.querySelector("small").hidden = loop;
    open.disabled = false;
    open.textContent = loop ? "返回逐格比較" : "慢放前後半秒";
  }
  toggle(false);
  on(open, "click", async () => {
    if (!panel.hidden) {
      pause();
      toggle(false);
      return;
    }
    open.disabled = true;
    try {
      for (const row of rows.slice(frames.length)) {
        open.textContent = "讀取 " + (frames.length + 1) + " / " + rows.length;
        const src = await grab(row.side, row.frame);
        if (closed) return;
        const canvas = view.cloneNode(false);
        canvas.removeAttribute("id");
        const g = canvas.getContext("2d");
        const scale = Math.min(canvas.width / src.width, canvas.height / src.height);
        const w = src.width * scale, h = src.height * scale;
        g.fillStyle = "#171810";
        g.fillRect(0, 0, canvas.width, canvas.height);
        g.drawImage(src, (canvas.width - w) / 2, (canvas.height - h) / 2, w, h);
        frames.push(canvas);
      }
      toggle(true);
      scrub.max = rows.length - 1;
      show(0);
      start();
      panel.scrollIntoView({ block: "nearest" });
    } catch (error) {
      if (closed) return;
      open.disabled = false;
      open.textContent = error.message + " · 重試";
    }
  });
  on(play, "click", () => timer ? pause() : start());
  on(el("Rate"), "change", () => { if (timer) start(); });
  on(scrub, "input", () => { pause(); show(+scrub.value); });
  for (const [id, delta] of [["Back", -1], ["Next", 1], ["Cut", 0]]) {
    on(el(id), "click", () => {
      pause();
      show(delta ? Math.max(0, Math.min(pos + delta, rows.length - 1)) : cut);
    });
  }
  on(dialog, "close", () => {
    closed = true;
    pause();
    events.abort();
    frames.length = 0;
    toggle(false);
    ctx.clearRect(0, 0, view.width, view.height);
  });
}
