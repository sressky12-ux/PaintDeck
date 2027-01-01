// 導演台「Tela · 本機」：引擎狀態、一鍵安裝（官方執行檔＋安裝清單的 Tela 模型）、官方更新與退回。
// 模型走 /api/models/fetch_listed（跟 feature-install.js 同一套：續傳、核對 SHA256，設定的下載清單看得到進度）。
import { api } from "../util.js";
import { downloadListed } from "../feature-install.js";

const endpoint = "/api/film/tela";
const LICENSE = "https://huggingface.co/MiniMaxAI/MiniMax-H3/blob/main/LICENSE";
const ENGINE_BYTES = 0.6e9;
const wait = ms => new Promise(r => setTimeout(r, ms));
const gb = n => (n / 1e9).toFixed(1) + " GB";
let installing = false, polling = false, nvidia;

function button(label, onclick) {
  const b = document.createElement("button");
  b.type = "button";
  b.textContent = label;
  b.onclick = () => run(b, onclick);
  return b;
}

async function run(b, fn) {
  b.disabled = true;
  let error;
  try { await fn(); } catch (e) { error = e; }
  try { await refresh(); } catch (e) { error ||= e; }
  if (error) setStatus("Tela：" + error.message);
  b.disabled = false;
}

let statusEl, boxEl;
const setStatus = text => { if (statusEl) statusEl.textContent = text; };

function describe(r) {
  const e = r.engine || {};
  if (r.available) return `引擎就緒 · Tela ${e.version || ""}`.trim();
  if (e.installed) return "Tela "+(e.version||"")+" · 全站預設尚缺："+r.missing.join("、");
  return "Tela 未安裝，還缺 " + r.missing.join("、");
}

function draw(r) {
  const e = r.engine || {};
  setStatus(installing ? "正在安裝 Tela，下載進度可在設定的下載清單查看" : describe(r));
  boxEl.replaceChildren();
  const add = el => boxEl.append(el);
  if (e.task) add(Object.assign(document.createElement("small"), { textContent: "正在：" + e.task }));
  if (e.note) add(Object.assign(document.createElement("small"), { textContent: e.note }));
  const models = r.missing.filter(m => m !== "FFmpeg");
  if (r.missing.includes("FFmpeg"))
    add(Object.assign(document.createElement("small"), { textContent: "還缺 FFmpeg：到設定 → 安裝與修復，補裝「影音工作台、剪輯台工具」" }));
  if (r.managed_int4 && !installing && !e.task && !r.busy) {
    add(button("移除 INT4 主模型", async () => {
      if (!confirm('移除 ' + r.builtin + '？\n只會移到 models/待刪除，仍占用磁碟空間。保留文字編碼器、VAE 和 LoRA。移除後可按「一鍵安裝 Tela」重新下載。')) return;
      await api(endpoint + "/engine", { json: { action: "remove_int4", confirm: r.builtin } });
    }));
  }
  if (models.length && !installing && !e.task) add(button(r.catalog?"補齊全站預設套件":"一鍵安裝 Tela", () => install(r)));
  if (nvidia === false) add(Object.assign(document.createElement("small"), { textContent: "沒有偵測到 NVIDIA 顯示卡。Tela 只支援 NVIDIA，這台請用 ComfyUI · H3。" }));
  if (e.installed && e.update && !e.task) add(button("更新到 " + e.update, () => api(endpoint + "/engine", { json: { action: "update" } })));
  if (e.previous && !e.task && !r.busy) add(button("退回 " + e.previous, () => {
    if (confirm(`退回 Tela ${e.previous}？目前的 ${e.version} 會移除。`)) return api(endpoint + "/engine", { json: { action: "rollback" } });
  }));
  if (e.installed) {
    const label = document.createElement("label");
    const box = Object.assign(document.createElement("input"), { type: "checkbox", checked: !!e.auto });
    box.onchange = () => run(box, () => api(endpoint + "/engine", { json: { action: "auto", auto: box.checked } }));
    label.append(box, "自動跟隨官方更新（拍壞會自動退回上一版）");
    add(label);
    const idleRow = document.createElement("label");
    const idleSel = document.createElement("select");
    idleSel.ariaLabel = "閒置自動釋放顯存";
    for (const [v, t] of [["0", "不自動"], ["90", "90 秒"], ["300", "5 分鐘"], ["600", "10 分鐘"], ["1800", "30 分鐘"], ["3600", "1 小時"]])
      idleSel.add(new Option(t, v));
    idleSel.value = String(r.idle_unload_seconds ?? 300);
    if (![...idleSel.options].some(o => o.value === idleSel.value)) idleSel.add(new Option(idleSel.value + " 秒", idleSel.value));
    idleSel.onchange = () => run(idleSel, () => api(endpoint + "/engine", { json: { action: "idle", seconds: +idleSel.value } }));
    idleRow.append("閒置釋放顯存 ", idleSel);
    add(idleRow);
    const w = r.warm || {};
    if (w.active) {
      const n = (w.loras || []).length;
      add(Object.assign(document.createElement("small"), { textContent: `常駐中：${w.model || ""}${n ? `（${n} 顆 LoRA）` : ""}` }));
      if (!r.shooting) add(button("立即釋放顯存", () => api(endpoint + "/unload", { json: {} })));
    }
  }
  if ((e.task || installing) && !polling) poll();
}

async function poll() {
  polling = true;
  while (boxEl?.isConnected) {
    await wait(2500);
    const r = await api(endpoint).catch(() => null);
    if (!r) break;
    draw(r);
    if (!r.engine?.task && !installing) break;
  }
  polling = false;
}

async function install(r) {
  if (nvidia === false && !confirm("沒有偵測到 NVIDIA 顯示卡，Tela 裝好後很可能不能拍。仍要下載？")) return;
  // 只補 Tela 真的找不到的檔（手動擺在 <tela 根>\models 的也算有）
  const listed = (await api("/api/models/fetch_listed", { json: { check_pack: "tela" } })).files;
  const files = listed.filter(f => r.missing.includes(f.rel.split("/").pop()));
  const engine = !r.engine?.installed;
  if(!files.length&&!engine)throw Error("沒有可直接補裝的檔案。請到安裝與修復檢查原有檔案。");
  const engineBytes=r.engine?.download_bytes||ENGINE_BYTES;
  const total = files.reduce((n, f) => n + f.size, 0) + (engine ? engineBytes : 0);
  const lines = [
    ...(engine ? [`・Tela 官方執行檔 ${r.engine?.pin || ""}（GitHub，約 ${gb(engineBytes)}）`] : []),
    ...files.map(f => `・${f.rel.split("/").pop()}　${gb(f.size)}`),
  ];
  if (!confirm(`安裝 Tela 高速影片引擎，共約 ${gb(total)}：\n${lines.join("\n")}\n\n` +
    `10Eros INT4 衍生自 MiniMax H3：下載即表示同意 MiniMax H3 社群授權與其中的使用限制（${LICENSE}）。` +
    `Tela 引擎採 BUSL-1.1，個人或年營收 100 萬美元以下免費。\n\n現在下載嗎？`)) return;
  installing = true;
  try {
    if (engine) await api(endpoint + "/engine", { json: { action: "install" } });
    poll();
    for (const { rel } of files) await downloadListed(rel);
    for (;;) {
      const s = await api(endpoint);
      if (!s.engine?.task) {
        if (!s.engine?.installed) throw Error(s.engine?.note || "Tela 執行檔沒有裝好");
        break;
      }
      await wait(2000);
    }
  } finally {
    installing = false;
  }
}

async function refresh() {
  const r = await api(endpoint);
  // 缺件時才查顯卡，免得沒有 NVIDIA 的人先下載 30 GB 才發現不能用。
  if (!r.available && nvidia === undefined)
    nvidia = await api("/api/film/capabilities").then((c) => c.vram.length > 0, () => undefined);
  draw(r);
  return r;
}

/// 切到 Tela 引擎時呼叫：status＝原本的狀態小字，box＝放按鈕的容器
export function showTela(status, box) {
  statusEl = status;
  boxEl = box;
  setStatus("正在偵測本機…");
  return refresh().catch(() => setStatus("此後端未提供 Tela"));
}
