// 共用小工具
export const $ = (s, root = document) => root.querySelector(s);
export const $$ = (s, root = document) => [...root.querySelectorAll(s)];

export function el(tag, attrs = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === "class") e.className = v;
    else if (k === "html") e.innerHTML = v;
    else if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else if (v !== undefined && v !== null && v !== false) e.setAttribute(k, v === true ? "" : v);
  }
  for (const k of kids.flat()) if (k !== null && k !== undefined) e.append(k.nodeType ? k : document.createTextNode(k));
  return e;
}

// 伺服器卡住時請求不能永遠掛著（按鈕會一直停用）：預設 5 分鐘沒回應就報錯；
// 正常就會比較久的呼叫自己帶 timeout（毫秒，0＝不限）
const API_TIMEOUT = 5 * 60 * 1000;

export async function api(path, opts = {}) {
  const { timeout = API_TIMEOUT, ...o } = opts;
  if (o.json !== undefined) {
    o.method = o.method || "POST";
    o.headers = { ...(o.headers || {}), "Content-Type": "application/json" };
    o.body = JSON.stringify(o.json);
    delete o.json;
  }
  const ac = timeout > 0 && !o.signal ? new AbortController() : null;
  if (ac) o.signal = ac.signal;
  const timer = ac && setTimeout(() => ac.abort(), timeout);
  try {
    const r = await fetch(path, o);
    const diagnosticId = r.headers?.get?.("x-anima-diagnostic-id");
    const unavailable = r.headers?.get?.("x-anima-diagnostic") === "unavailable";
    if ((diagnosticId || unavailable) && typeof CustomEvent !== "undefined") document.dispatchEvent(new CustomEvent("anima-diagnostic",{detail:{id:diagnosticId,failed:!r.ok,unavailable}}));
    let data = null;
    try { data = await r.json(); } catch { /* 非 JSON */ }
    if (ac?.signal.aborted) throw new Error("timeout");
    if (!r.ok) throw Object.assign(new Error((data && data.error) || `HTTP ${r.status}`), { data, status:r.status });
    return data;
  } catch (e) {
    if (ac?.signal.aborted) throw new Error(`伺服器超過 ${Math.ceil(timeout / 1000)} 秒沒有回應`);
    throw e;
  } finally {
    clearTimeout(timer);
  }
}

const noticeTimers=new WeakMap();
export function toast(msg, kind = "") {
  const rack=$("#toasts");
  if(!rack) return;
  // 同一事件在多個元件回報時只延長一次提示，不要把整列操作鍵蓋住。
  const same=Array.from(rack.children).find(x=>x.className==="toast "+kind && x.firstChild?.textContent===String(msg));
  const t=same || el("div",{class:"toast "+kind},el("span",{},msg));
  if(same) clearTimeout(noticeTimers.get(t));
  else {
    if(kind==="err") t.append(el("button",{class:"notice-close",type:"button","aria-label":"關閉通知",onclick:()=>t.remove()},"×"));
    rack.append(t);
    const routine=rack.querySelectorAll(".toast:not(.err)");
    for(const item of Array.from(routine).slice(0,-2)) item.remove();
  }
  noticeTimers.set(t,setTimeout(()=>{
    t.classList.add("out");
    t.addEventListener("animationend",()=>t.remove(),{once:true});
    setTimeout(()=>t.remove(),300);
  },kind==="err"?9000:3500));
}

export const debounce = (fn, ms) => { let t; return (...a) => { clearTimeout(t); t = setTimeout(() => fn(...a), ms); }; };

const modalStack = [];
const modalObservers = typeof WeakMap === "function" ? new WeakMap() : null;
const FOCUSABLE_SEL = 'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"]), summary';

function isVisibleEl(node, stopAt = null) {
  if (!node || node.hidden || node.disabled) return false;
  for (let cur = node; cur && cur !== stopAt; cur = cur.parentElement) {
    if (cur.hidden) return false;
  }
  if (typeof getComputedStyle === "function" && node.nodeType === 1) {
    try {
      const cs = getComputedStyle(node);
      if (cs && (cs.display === "none" || cs.visibility === "hidden")) return false;
    } catch { /* mock DOM */ }
  }
  return true;
}

function getFocusables(m) {
  const list = m?.querySelectorAll ? [...m.querySelectorAll(FOCUSABLE_SEL)] : [];
  return list.filter((node) => node.getAttribute?.("tabindex") !== "-1" && isVisibleEl(node, m));
}

function syncModalA11y(m) {
  if (!m) return;
  if (m.tagName !== "DIALOG" && !m.getAttribute?.("role")) m.setAttribute?.("role", "dialog");
  if (!m.getAttribute?.("aria-modal")) m.setAttribute?.("aria-modal", "true");
  if (m.getAttribute?.("aria-labelledby") || m.getAttribute?.("aria-label")) return;
  const titleEl = [...(m.querySelectorAll?.("h1, h2, h3, .dialog > .row b, .mask-bar > b, .lb-side > .row b, b") || [])]
    .find((node) => !node.hidden && !node.closest?.("[hidden]") && node.textContent?.trim());
  if (!titleEl) return;
  if (titleEl.id) m.setAttribute?.("aria-labelledby", titleEl.id);
  else m.setAttribute?.("aria-label", titleEl.textContent.trim());
}

function pruneModalStack() {
  for (let i = modalStack.length - 1; i >= 0; i--) {
    const modal = modalStack[i].modal;
    if (!modal || modal.hidden || modal.isConnected === false) modalStack.splice(i, 1);
  }
}

function restoreModalFocus(m, entry, wasTop) {
  const active = typeof document !== "undefined" ? document.activeElement : null;
  const shouldRestore = wasTop && (!active || active === document.body || m.contains?.(active));
  if (!shouldRestore) return;
  const opener = entry?.opener;
  if (opener && typeof opener.focus === "function" && opener.isConnected !== false && isVisibleEl(opener)) {
    opener.focus({ preventScroll: true });
    return;
  }
  const top = modalStack[modalStack.length - 1]?.modal;
  if (top && !top.hidden) {
    const next = getFocusables(top)[0] || top;
    next.focus?.({ preventScroll: true });
  }
}

function onModalHidden(m) {
  if (!m) return;
  m.querySelectorAll?.("video").forEach((v) => v.pause());
  const idx = modalStack.findIndex((x) => x.modal === m);
  if (idx === -1) return;
  const wasTop = idx === modalStack.length - 1;
  const [entry] = modalStack.splice(idx, 1);
  pruneModalStack();
  restoreModalFocus(m, entry, wasTop);
}

function observeModal(m) {
  if (typeof MutationObserver !== "function" || !modalObservers || modalObservers.has(m)) return;
  const ob = new MutationObserver(() => { if (m.hidden) onModalHidden(m); });
  ob.observe(m, { attributes: true, attributeFilter: ["hidden"] });
  modalObservers.set(m, ob);
}

function onModalKeyDown(e) {
  if (e.key !== "Tab" || e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return;
  pruneModalStack();
  const top = modalStack[modalStack.length - 1]?.modal;
  if (!top || top.hidden) return;
  const focusables = getFocusables(top);
  if (!focusables.length) {
    e.preventDefault();
    if (!top.hasAttribute?.("tabindex")) top.setAttribute?.("tabindex", "-1");
    top.focus?.({ preventScroll: true });
    return;
  }
  const first = focusables[0], last = focusables[focusables.length - 1];
  const active = document.activeElement;
  if (e.shiftKey) {
    if (active === first || !top.contains?.(active)) {
      e.preventDefault();
      last.focus?.({ preventScroll: true });
    }
  } else if (active === last || !top.contains?.(active)) {
    e.preventDefault();
    first.focus?.({ preventScroll: true });
  }
}

export function openModal(id) {
  const m = typeof id === "string" ? $(id) : id;
  if (!m) return;
  pruneModalStack();
  const idx = modalStack.findIndex((x) => x.modal === m);
  const opener = idx >= 0 ? modalStack[idx].opener : (typeof document !== "undefined" ? document.activeElement : null);
  if (idx >= 0) modalStack.splice(idx, 1);
  m.hidden = false;
  modalStack.push({ modal: m, opener });
  observeModal(m);
  syncModalA11y(m);
  if (!m.contains?.(typeof document !== "undefined" ? document.activeElement : null)) {
    const focusables = getFocusables(m);
    const target = focusables.find((x) => x.hasAttribute?.("autofocus")) || focusables[0] || m;
    if (target === m && !m.hasAttribute?.("tabindex")) m.setAttribute?.("tabindex", "-1");
    target.focus?.({ preventScroll: true });
  }
}
// 關掉浮層時，裡面的影片也停掉（不然聲音會繼續播）
const hideModal = (m) => { if (!m) return; m.hidden = true; onModalHidden(m); };
export function closeModal(id) { hideModal(typeof id === "string" ? $(id) : id); }
if (typeof document !== "undefined") document.addEventListener?.("keydown", onModalKeyDown);
if (typeof document !== "undefined") document.addEventListener?.("click", (e) => {
  const c = e.target?.closest?.("[data-close]");
  if (c) hideModal(c.closest(".modal"));
  else if (e.target?.classList?.contains?.("modal")) hideModal(e.target);
});

/** 檔案 → Base64（不含 data: 前綴）。讀失敗回「讀不到這個檔案」；rawError：改丟 FileReader 原本的錯誤（訓練台要原始訊息） */
export const fileB64 = (file, { rawError = false } = {}) => new Promise((ok, no) => {
  const fr = new FileReader();
  fr.onload = () => ok(String(fr.result).split(",")[1] || "");
  fr.onerror = () => no(rawError ? fr.error : new Error("讀不到這個檔案"));
  fr.readAsDataURL(file);
});

export async function uploadFile(file, kind = "image") {
  const fd = new FormData();
  fd.append("image", file, file.name || `${kind}.png`);
  const endpoint = kind === "video" || kind === "audio" ? "/api/video/media/upload" : "/api/upload";
  return api(`${endpoint}?kind=${encodeURIComponent(kind)}`, { method: "POST", body: fd });
}

export function pickFile(accept = "image/*", multiple = false) {
  return new Promise((res) => {
    const inp = $("#filePick");
    inp.value = "";
    inp.accept = accept;
    inp.multiple = multiple;
    inp.oncancel = () => res(null);
    inp.onchange = () => res(multiple ? Array.from(inp.files) : inp.files[0] || null);
    inp.click();
  });
}

// 拖放、選檔共用：on(file) 收到圖片檔
export function makeDrop(zone, on) {
  zone.addEventListener("dragover", (e) => { e.preventDefault(); zone.classList.add("over"); });
  zone.addEventListener("dragleave", () => zone.classList.remove("over"));
  zone.addEventListener("drop", (e) => {
    e.preventDefault(); zone.classList.remove("over");
    const files = [...e.dataTransfer.files].filter((x) => x.type.startsWith("image/"));
    if (files.length) on(files[0], files);
  });
}

export const store = {
  get(k, d) { try { const v = localStorage.getItem("aw_" + k); return v === null ? d : JSON.parse(v); } catch { return d; } },
  set(k, v) { try { localStorage.setItem("aw_" + k, JSON.stringify(v)); } catch { /* 無痕模式等 */ } },
};

// 複製文字（127.0.0.1 算安全來源，可以用 clipboard API；失敗就退回舊方法）
export async function copyText(text) {
  try { await navigator.clipboard.writeText(text); return; } catch { /* 退回舊方法 */ }
  const ta = el("textarea", { style: "position:fixed;opacity:0" });
  ta.value = text;
  document.body.append(ta);
  ta.select();
  document.execCommand("copy");
  ta.remove();
}

// 鍵盤事件是不是發生在輸入框裡（快捷鍵要避開）
export const typing = (e) => {
  const t = e.target;
  return t && (t.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(t.tagName));
};

// 跟 Windows 檔案總管一樣用 1024 進位（8GB 顯卡才會顯示 8.0 GB，不是 8.6）
export const GB = 2 ** 30;
export const fmtBytes = (n) => (n == null ? "—" : n >= 2 ** 40 ? (n / 2 ** 40).toFixed(2) + " TB" : n >= GB ? (n / GB).toFixed(1) + " GB" : (n / 2 ** 20).toFixed(0) + " MB");
export const fmtSecs = (s) => (s == null || !isFinite(s) ? "—" : s < 60 ? `${Math.max(1, Math.round(s))} 秒` : `${Math.floor(s / 60)} 分 ${Math.round(s % 60)} 秒`);

export const escTag =(t) => t.replace(/\\?\(/g, "\\(").replace(/\\?\)/g, "\\)");
export const fmtN = (n) => (n >= 10000 ? (n / 1000).toFixed(0) + "k" : n >= 1000 ? (n / 1000).toFixed(1) + "k" : String(n || 0));
export const modeName = { txt2img: "文生圖", img2img: "圖生圖／改圖", inpaint: "局部重繪", multiref: "圖生圖／改圖", upscale: "放大", strip: "改圖", sheet: "多視圖編輯", import: "匯入", imported: "ComfyUI", video: "影片",
  outpaint: "擴圖", diff: "差分", detail: "修細節", rembg: "去背", xy: "對照表" };
/** 圖庫紀錄是影片（mp4）：大圖要用 <video>，圖片才有的功能（圖生圖、局部重繪…）要藏起來 */
export const isVideo = (rec) => /\.(mp4|webm|mkv)$/i.test(rec?.filename || "");
/** 挑種子用的低解析度預覽影片（graphs::build_video 的 video_preview 存成 video_preview_*.mp4） */
/** 只對圖片有用的動作 */
// 只有影片才有的動作（拆幀台）
export const VIDEO_ONLY_ACTS = ["frames"];
export const IMAGE_ONLY_ACTS = ["reuse", "img2img", "inpaint", "multiref", "upscale", "strip", "sheet", "charsheet", "tagger", "video", "lib", "loragroup", "asset", "lorapreview", "play"];

/** 資料庫世代碼（由後端注進 <meta name="anima-db-epoch">）：重裝或重建資料庫後自動換網址，避免 WebView2 命中舊安裝殘留快取 */
export const dbEpoch = () => (typeof document !== "undefined" && document.querySelector?.('meta[name="anima-db-epoch"]')?.content) || "";
export const galleryImgUrl = (id) => { const e = dbEpoch(); return e ? `/img/${id}?v=${encodeURIComponent(e)}` : `/img/${id}`; };
export const galleryThumbUrl = (id) => { const e = dbEpoch(); return e ? `/thumb/${id}?v=${encodeURIComponent(e)}` : `/thumb/${id}`; };
