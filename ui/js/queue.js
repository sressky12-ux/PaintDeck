// 任務面板：每個任務的狀態、進度百分比、預估剩餘時間；單獨取消、重試、重用參數；畫好時跳通知、提示音；分頁標題顯示進度
import { $, el, api, toast, debounce, store, modeName, fmtSecs, galleryThumbUrl } from "./util.js";
import { app } from "./state.js";
import { play } from "./sfx.js";
import { downloadForJob } from "./diagnostics.js";
import { jobNodeLabel } from "./nodes.js";

// 任務卡上顯示的提示詞：MOSS 結構化描述是一整段 JSON，卡片上只放裡面的文字（2026-12-12）
export function promptLine(text) {
  const t = String(text || "").trim();
  if (!t.startsWith("{") && !t.startsWith("[")) return t;
  try {
    const out = [];
    const walk = (v) => { if (out.length > 40) return; if (typeof v === "string") { if (v.trim()) out.push(v.trim()); } else if (v && typeof v === "object") Object.values(v).forEach(walk); };
    walk(JSON.parse(t));
    return out.length ? out.join(", ") : t;
  } catch {
    // 被截斷的 JSON：從頭掃字串，後面接冒號的是鍵名、不要；最後一段沒收尾的也留
    const vals = [];
    for (let i = 0; i < t.length; i++) {
      if (t[i] !== '"') continue;
      let s = "", j = i + 1;
      for (; j < t.length && t[j] !== '"'; j++) s += t[j] === "\\" ? t[++j] ?? "" : t[j];
      let k = j + 1;
      while (k < t.length && /\s/.test(t[k])) k++;
      if (t[k] !== ":" && s.trim()) vals.push(s.trim());
      i = j;
    }
    return vals.length ? vals.join(", ") : t;
  }
}

const F = (id) => $("#" + id);
let jobs = [], running = null, avgFallback = null, queued = 0;
let nodesCache = [], nodesAt = 0;  // GET /api/nodes 的節點清單（refresh 時順便更新，任務列要標「送到哪台」）
const prog = new Map();     // job → { t0, v0, value, max, stage, t } 用來算這一段的速度
let batchDone = [];          // 這一批畫好的圖（全部畫完時一起通知）
const jobListeners = new Set();
let refreshSeq = 0;
export function onJobs(callback) {
  jobListeners.add(callback);
  refresh();
}
export const STATUS = { queued: "排隊中", running: "執行中", done: "完成", error: "失敗", cancelled: "已取消", lost: "遺失" };

export function init() {
  F("queueInfo").onclick = toggle;
  F("jobFilters").onclick = (e) => {
    const button = e.target.closest("[data-filter]");
    if (!button || filter === button.dataset.filter) return;
    filter = button.dataset.filter;
    F("jobsList").scrollTop = 0;
    render();
  };
  F("jobsClose").onclick = () => closeDrawer();
  setExpanded(false);
  F("jobsClear").onclick = async () => {
    if (!confirm("清除所有已結束的任務紀錄？包含篩選外的紀錄，清除後無法從這些紀錄重試。作品會保留。")) return;
    const button = F("jobsClear");
    button.disabled = true;
    try { await api("/api/jobs/clear", { json: {} }); }
    catch (e) { toast("清不掉：" + e.message, "err"); }
    finally { button.disabled = false; refresh(); }
  };
  F("clearBtn").onclick = F("jobsStopAll").onclick = async () => {
    if (!confirm("清空所有節點的佇列，並停止所有執行中的任務？")) return;
    const buttons = [F("clearBtn"), F("jobsStopAll")];
    for (const button of buttons) button.disabled = true;
    try {
      const { S, renderStrip } = await import("./gen.js");
      const before = new Set(S.pending.keys());
      await api("/api/clear_queue", { json: {} });
      for (const id of before) S.pending.delete(id);
      if (before.has(S.running)) { S.running = null; F("liveBadge").hidden = true; }
      renderStrip();
    } catch (e) { toast("全停失敗：" + e.message, "err"); }
    finally {
      for (const button of buttons) button.disabled = false;
      refresh();
    }
  };
  const s = store.get("notify", {});
  F("jobsNotify").checked = !!s.on && typeof Notification !== "undefined" && Notification.permission === "granted";
  F("jobsSound").checked = !!s.sound;
  F("jobsNotify").onchange = async () => {
    if (F("jobsNotify").checked) {
      if (typeof Notification === "undefined") { F("jobsNotify").checked = false; return toast("這個瀏覽器不支援通知", "err"); }
      const p = Notification.permission === "granted" ? "granted" : await Notification.requestPermission();
      if (p !== "granted") { F("jobsNotify").checked = false; toast("瀏覽器沒有允許通知：網址列左邊的圖示 → 通知 → 允許", "err"); }
    }
    saveNotify();
  };
  F("jobsSound").onchange = saveNotify;
  document.addEventListener("click", (e) => {
    const d = F("jobsDrawer");
    if (!d.hidden && !d.contains(e.target) && !F("queueInfo").contains(e.target) && !e.target.closest(".modal")) closeDrawer(false);
  });
  setInterval(() => { if (!F("jobsDrawer").hidden && !F("jobFilters").hidden && jobs.some(j => j.status === "running")) renderSummary(); tick(); }, 1000);
}

const saveNotify = () => store.set("notify", { on: F("jobsNotify").checked, sound: F("jobsSound").checked });

let drawerOpener = null;
function setExpanded(open) {
  for (const id of ["queueInfo", "qtxt", "stageJobs"]) {
    const button = F(id);
    button.setAttribute("aria-expanded", String(open));
    button.setAttribute("aria-controls", "jobsDrawer");
  }
}

export function closeDrawer(restore = true) {
  F("jobsDrawer").hidden = true;
  setExpanded(false);
  if (restore) {
    const target = drawerOpener?.getClientRects().length && drawerOpener !== document.body
      ? drawerOpener : F("queueInfo");
    target.focus({ preventScroll: true });
  }
  drawerOpener = null;
}

export function toggle() {
  const d = F("jobsDrawer");
  if (!d.hidden) return closeDrawer();
  drawerOpener = document.activeElement;
  d.hidden = false;
  setExpanded(true);
  F("jobsClose").focus({ preventScroll: true });
  filter = "all";
  F("jobsList").scrollTop = 0;
  F("jobFilters").hidden = true;
  F("jobsSummary").textContent = "讀取任務中…";
  F("jobsList").replaceChildren();
  refresh();
}

export const refresh = debounce(async () => {
  if (F("jobsDrawer").hidden && !jobListeners.size) return;
  const seq = ++refreshSeq;
  try {
    const r = await api("/api/jobs?limit=80");
    if (seq !== refreshSeq) return;
    jobs = r.jobs;
    running = r.running;
    if (r.progress && running) noteProgress(running, r.progress.value, r.progress.max);
    avgFallback = jobs.find((j) => j.avg_seconds)?.avg_seconds ?? null;
    for (const callback of jobListeners) callback(jobs);
    if (F("jobsDrawer").hidden) return;
    if (Date.now() - nodesAt > 10000) {  // 節點名稱不常變：最多 10 秒問一次
      nodesAt = Date.now();
      const requestedAt = nodesAt;
      api("/api/nodes").then((n) => {
        if (nodesAt !== requestedAt) return;
        nodesCache = n.nodes || [];
        if (seq === refreshSeq && !F("jobsDrawer").hidden) render();
      }).catch(() => { if (nodesAt === requestedAt) nodesAt = 0; });
    }
    render();
  } catch (e) {
    if (seq !== refreshSeq) return;
    F("jobFilters").hidden = true;
    F("jobsSummary").textContent = "任務狀態尚未更新";
    F("jobsList").replaceChildren(el("div", { class: "empty-state err", role: "alert" },
      el("p", {}, "讀不到任務：" + e.message),
      el("button", { class: "akey sm", type: "button", onclick: (event) => {
        event.currentTarget.disabled = true;
        event.currentTarget.textContent = "重新讀取中…";
        refresh();
      } }, "重新讀取")));
  }
}, 250);

// ---------------------------------------------------------------- websocket 事件（main.js 轉過來）
export function onStart(job) {
  running = job;
  prog.delete(job);
  const j = jobs.find((x) => x.id === job);
  if (j) { j.status = "running"; j.started = Date.now() / 1000; }
  refresh();
}

export function onProgress(m) {
  noteProgress(m.job, m.value, m.max);
  for (const card of document.querySelectorAll(`.job[data-job="${CSS.escape(m.job)}"]`)) paintProgress(card, m.job);
  tick();
}

export function onQueue(remaining) {
  queued = remaining || 0;
  F("qcnt").textContent = String(queued);
  F("qtxt").textContent = `佇列 ${queued}`;
  F("queueInfo").classList.toggle("busy", queued > 0);
  if (!remaining) { running = null; tick(); }
  refresh();  // 有新任務送進來或跑完：面板開著就更新
}

export function onImage(job, rec) {
  batchDone.push(rec);
  refresh();
}

export async function onFinish(m, pendingLeft, wasMine) {
  prog.delete(m.job);
  if (m.job === running) running = null;
  refresh();
  tick();
  if (!wasMine) return;
  if (m.status === "error") notify("生成失敗", (m.error || "").split("\n")[0], null, true);
  if (pendingLeft === 0 && batchDone.length) {
    const n = batchDone.length, last = batchDone[0];
    batchDone = [];
    notify(n > 1 ? `${n} 張都畫好了` : "畫好了", (last.idea || last.prompt || "").slice(0, 80), last.id);
  }
}

function notify(title, body, imgId, isErr = false) {
  if (F("jobsSound").checked) beep(isErr);
  if (!F("jobsNotify").checked || typeof Notification === "undefined" || Notification.permission !== "granted") return;
  if (!document.hidden && !isErr) return;  // 正在看網頁就不用跳
  try {
    const n = new Notification(title, { body, icon: imgId ? galleryThumbUrl(imgId) : undefined, tag: "anima-done" });
    n.onclick = () => { window.focus(); n.close(); };
  } catch { /* 部分瀏覽器要 service worker 才能跳 */ }
}

// 畫完的鐘聲／失敗的悶響（sfx.js）；跟著任務面板的「完成時發出聲音」，不受按鍵音開關影響
const beep = (isErr) => play(isErr ? "error" : "done");

// ---------------------------------------------------------------- 進度與預估
function noteProgress(job, value, max) {
  const now = performance.now();
  let p = prog.get(job);
  // 一張圖可能有好幾段取樣（高解析修復、精修）：數字變小＝進入下一段，重新計速
  if (!p || value < p.value || max !== p.max) p = { t0: now, v0: value, stage: (p?.stage || 0) + (p ? 1 : 0) };
  Object.assign(p, { value, max, t: now });
  prog.set(job, p);
}

export function readTransport() {
  const active = jobs.find(x=>x.id===running && x.status==="running") || jobs.find(x=>x.status==="running");
  if(!active)return null;
  const p=prog.get(active.id);
  return {id:active.id,value:p?.value,max:p?.max,remaining:etaOf(active)?.left,started:active.started,model:active.params?.model};
}

function etaOf(j) {
  const p = prog.get(j.id);
  if (p && p.value > p.v0) {
    const per = (p.t - p.t0) / (p.value - p.v0) / 1000;
    return { pct: p.value / p.max, left: (p.max - p.value) * per, stage: p.stage };
  }
  const avg = j.avg_seconds || avgFallback;
  if (avg && j.started) {
    const el2 = Date.now() / 1000 - j.started;
    return { pct: p ? p.value / p.max : Math.min(0.99, el2 / avg), left: Math.max(1, avg - el2), stage: p?.stage || 0 };
  }
  return p ? { pct: p.value / p.max, left: null, stage: p.stage } : null;
}

// 分頁標題顯示進度：切去別的分頁也看得到
function tick() {
  const p = running && prog.get(running);
  const n = queued;
  const name = document.documentElement.classList.contains("solo") ? "繪匣 助手" : "繪匣 PaintDeck"; // 助手獨立視窗（main.js）
  document.title = (p ? `(${Math.round((100 * p.value) / p.max)}%${n > 1 ? `・剩 ${n}` : ""}) ` : "") + name;
}

// ---------------------------------------------------------------- 畫面
function taskSummary(list) {
  const active = list.filter(j => j.status === "running");
  const waiting = list.filter(j => j.status === "queued");
  const byNode = new Map();
  for (const j of [...active, ...waiting]) {
    const node = j.params?._node || "main";
    const seconds = (j.status === "running" ? etaOf(j)?.left : null) ?? j.avg_seconds ?? avgFallback;
    byNode.set(node, (byNode.get(node) ?? 0) + (seconds ?? NaN));
  }
  const parts = [];
  if (active.length) parts.push("執行中 " + active.length);
  if (waiting.length) parts.push("排隊 " + waiting.length);
  const left = Math.max(0, ...byNode.values());
  if (left > 0) parts.push("全部畫完約 " + fmtSecs(left));
  return { active, text: parts.join("・") || "目前沒有在跑的任務。" };
}

function renderSummary() {
  const { active, text } = taskSummary(jobs);
  const summary = F("jobsSummary");
  if (summary.textContent !== text) summary.textContent = text;
  for (const j of active) {
    const c = F("jobsList").querySelector('[data-job="' + CSS.escape(j.id) + '"]');
    if (c) paintProgress(c, j.id);
  }
}

let filter = "all";
function filterJobs(list, mode) {
  if (mode === "active") return list.filter(j => ["running", "queued"].includes(j.status));
  if (mode === "failed") return list.filter(j => ["error", "lost"].includes(j.status));
  return list;
}

function render() {
  const box = F("jobsList");
  const filters = F("jobFilters");
  filters.hidden = !jobs.length;
  const labels = { all: "全部", active: "進行中", failed: "失敗與遺失" };
  for (const button of filters.querySelectorAll("[data-filter]")) {
    const mode = button.dataset.filter;
    button.setAttribute("aria-pressed", String(mode === filter));
    button.textContent = labels[mode] + " " + filterJobs(jobs, mode).length;
  }
  const visible = filterJobs(jobs, filter);
  const focused = box.contains(document.activeElement) ? document.activeElement : null;
  const jobId = focused?.closest("[data-job]")?.dataset.job;
  const expanded = new Map([...box.querySelectorAll("details[open]")].map(e =>
    [e.closest("[data-job]").dataset.job, e.lastElementChild.scrollTop]));
  const offset = box.scrollTop;
  box.innerHTML = "";
  if (!visible.length) box.append(el("div", { class: "empty-state" }, !jobs.length
    ? "還沒有任務。按「生成」之後會出現在這裡。"
    : filter === "active" ? "目前沒有排隊或執行中的任務。" : "最近的任務中沒有失敗或遺失的項目。"));
  let qpos = 0;
  // 排隊中的照送出順序排（先送的先跑）
  const order = [...visible].sort((a, b) => rank(a) - rank(b) || (a.status === "queued" ? a.created - b.created : b.created - a.created));
  let restore;
  for (const j of order) {
    const row = card(j, j.status === "queued" ? ++qpos : 0);
    if (expanded.has(j.id)) {
      const details = row.querySelector("details");
      if (details) details.open = true;
    }
    if (j.id === jobId) {
      restore = [...row.querySelectorAll("button, summary")].find(b =>
        b.tagName === focused.tagName && b.textContent === focused.textContent &&
        b.dataset.imageId === focused.dataset.imageId && !b.disabled);
    }
    box.append(row);
  }
  for (const details of box.querySelectorAll("details[open]")) {
    details.lastElementChild.scrollTop = expanded.get(details.closest("[data-job]").dataset.job);
  }
  box.scrollTop = offset;
  if (focused) (restore || (!filters.hidden && filters.querySelector('[aria-pressed="true"]')) || F("jobsClose")).focus({ preventScroll: true });
  renderSummary();
}
const rank = (j) => ({ running: 0, queued: 1 }[j.status] ?? 2);

const nodeTag = (j) => jobNodeLabel(j, nodesCache);

function card(j, qpos) {
  const s = j.summary || {};
  const thumbs = (j.images || []).filter((x) => !x.deleted);
  const c = el("div", { class: `job ${j.status}`, "data-job": j.id },
    el("div", { class: "job-head" },
      el("span", { class: `badge st-${j.status}` }, STATUS[j.status] + (qpos ? ` 第 ${qpos} 個` : "")),
      el("span", { class: "muted sm" }, `${modeName[s.mode] || s.mode || ""}・${(s.model || "").replace(/\.safetensors$/, "")}・${s.width || "?"}×${s.height || "?"}`),
      nodeTag(j) ? el("span", { class: "nodes-tag" }, nodeTag(j)) : null,
      el("span", { class: "grow" }),
      el("span", { class: "muted sm", title: new Date(j.created * 1000).toLocaleString(document.documentElement.lang) }, timeText(j))),
    el("div", { class: "job-prompt", title: s.prompt }, s.idea ? `💡 ${s.idea}` : promptLine(s.prompt) || "（沒有提示詞）"),
    j.status === "running" ? el("div", { class: "job-prog" }, el("div", { class: "bar" }, el("div")), el("span", { class: "sm muted job-eta" })) : null,
    j.error ? errorDetails(String(j.error)) : null,
    thumbs.length ? el("div", { class: "job-thumbs" }, thumbs.map((t, i) =>
      el("button", { type: "button", "aria-label": "查看作品 " + (i + 1), "data-image-id": t.id, onclick: () => openImg(t.id) },
        el("img", { src: galleryThumbUrl(t.id), alt: "", loading: "lazy" })))) : null,
    el("div", { class: "row gap wrap job-acts" },
      ["queued", "running"].includes(j.status)
        ? actionButton(j, "btn sm danger", "取消", () => cancel(j))
        : [
          actionButton(j, "btn sm", j.status === "done" ? "再跑一次" : "重試", () => retry(j, false), "同樣的參數、同一個種子再跑一次"),
          actionButton(j, "btn sm", "換種子再跑", () => retry(j, true), "同樣的參數，換一個隨機種子"),
        ],
      el("button", { class: "btn sm", onclick: () => reuse(j) }, "重用參數"),
      el("button", { class: "btn sm", onclick: () => downloadForJob(j.id) }, "診斷包")));
  if (j.status === "running") paintProgress(c, j.id);
  return c;
}

function errorDetails(message) {
  if (message.length <= 110 && !message.includes("\n")) return el("div", { class: "job-err" }, message);
  const first = message.trim().split("\n", 1)[0];
  return el("details", { class: "job-err" },
    el("summary", {}, "錯誤詳情 · " + first.slice(0, 70) + (first.length > 70 ? "…" : "")),
    el("div", {}, message));
}

function timeText(j) {
  if (j.status === "done" && j.started && j.finished) return `花了 ${fmtSecs(j.finished - j.started)}`;
  const d = new Date(j.created * 1000);
  return d.toDateString() === new Date().toDateString() ? d.toLocaleTimeString(document.documentElement.lang, { hour: "2-digit", minute: "2-digit" }) : d.toLocaleDateString(document.documentElement.lang);
}

export function paintProgress(c, id) {
  const j = jobs.find((x) => x.id === id) || { id };
  const e = etaOf(j);
  const bar = c.querySelector(".job-prog .bar > div"), t = c.querySelector(".job-eta");
  if (!bar) return;
  bar.style.width = e ? `${Math.round(e.pct * 100)}%` : "0";
  t.textContent = e ? `${Math.round(e.pct * 100)}%` + (e.stage ? `（第 ${e.stage + 1} 段）` : "") + (e.left != null ? `・約剩 ${fmtSecs(e.left)}` : "") : "載入模型中…";
}

const busyJobs = new Set();

export function actionButton(j, cls, label, onclick, title) {
  return el("button", { type: "button", class: cls, "data-job-action": j.id,
    disabled: busyJobs.has(j.id), onclick, title }, label);
}

async function runAction(id, action, prefix) {
  if (busyJobs.has(id)) return;
  const mark = (busy) => {
    for (const button of document.querySelectorAll("[data-job-action]")) {
      if (button.dataset.jobAction === id) button.disabled = busy;
    }
  };
  busyJobs.add(id);
  try {
    mark(true);
    await action();
  } catch (e) {
    toast(prefix + e.message, "err");
  } finally {
    busyJobs.delete(id);
    mark(false);
    refresh();
  }
}

export function cancel(j) {
  return runAction(j.id, async () => {
    const { status } = await api("/api/cancel", { json: { job: j.id } });
    if (status === "cancelled") toast("已取消", "ok");
    else if (status === "cancelling") toast("已送出停止要求，等待節點回報");
    else toast("任務狀態已更新：" + (STATUS[status] || "請查看任務面板"));
  }, "取消失敗：");
}

export function retry(j, newSeed) {
  return runAction(j.id, async () => {
    const r = await api("/api/jobs/retry", { json: { job: j.id, new_seed: newSeed } });
    const gen = await import("./gen.js");
    for (const x of r.jobs) gen.S.pending.set(x.job, { seed: x.seed });
    gen.renderStrip();
    toast(newSeed ? `已換種子重新送出（${r.jobs[0]?.seed}）` : "已重新送出", "ok");
  }, "無法重新送出：");
}

async function reuse(j) {
  const gen = await import("./gen.js");
  app.showPage("gen");
  gen.applyParams({ ...j.params, prompt: j.params.prompt });
  closeDrawer(false);
}

async function openImg(id) {
  try {
    const rec = await api(`/api/image/${id}`);
    (await import("./gallery.js")).openLightboxRecord(rec, [rec]);
  } catch (e) { toast(e.message, "err"); }
}
