// Ctrl+K 跨頁導覽。只在選定目的地後切頁，搜尋或取消不重設目前工作。
import { app } from "./state.js";
import { $, $$, el } from "./util.js";

/** 一筆的分數：完全相符 > 開頭相符 > 包含 > 只有「在哪」對得上；0＝沒中。不分大小寫 */
export function score(label, q, where = "") {
  const fold = (v) => v.normalize("NFKC").toLowerCase();
  const k = fold(q.trim()), t = fold(label), context = fold(where);
  if (!k) return 1;
  if (t === k) return 100;
  if (t.startsWith(k)) return 60;
  if (t.includes(k)) return 30;
  const terms = k.split(/\s+/);
  if (!terms.every((word) => t.includes(word) || context.includes(word))) return 0;
  return terms.some((word) => t.includes(word)) ? 20 : 5;
}

/** 照分數排，同分照原本（畫面上）的順序；沒中的拿掉 */
export function rank(items, q) {
  return items.map((it, i) => ({ it, i, s: score(it.label, q, [it.where, it.keywords].filter(Boolean).join(" ")) }))
    .filter((x) => x.s > 0)
    .sort((a, b) => b.s - a.s || a.i - b.i)
    .map((x) => x.it);
}

// ================================================================ DOM
const ZONE = { left: "左欄", right: "右欄", bottom: "", top: "上面" };
const MAX_ROWS = 60;
let dock = null, items = [], shown = [], sel = 0;

const clean = (s) => (s || "").replace(/\s+/g, " ").trim();
const short = (s) => (s.length > 34 ? s.slice(0, 33) + "…" : s);

/** 這個元素現在用不用得到：自己或上面（到面板殼為止）有 hidden 就是被模式、模型藏起來了。膠囊面板的殼本來就藏著，不算 */
function usable(e) {
  for (let n = e; n && n.id !== "page-gen"; n = n.parentElement) {
    if (n.classList?.contains("dock-panel")) return true;
    if (n.hidden && n.id !== "viewMoreMenu") return false;
  }
  return true;
}

/** 在哪：「左欄・模型與輸入」「膠囊・LoRA 卡匣」「提示詞卡」「觀景窗」 */
function whereOf(e) {
  const panel = e.closest(".dock-panel");
  if (!panel) return { where: e.closest(".monitor") ? "觀景窗" : "模式列", panel: null };
  const title = clean(panel.querySelector(".dock-title")?.textContent);
  const zone = panel.closest("[data-zone]")?.dataset.zone;
  return { where: zone ? [ZONE[zone], title].filter(Boolean).join("・") : `膠囊・${title}`, panel: panel.dataset.id };
}

function labelOf(e) {
  if (e.matches(".lbl")) return clean([...e.childNodes].filter((n) => n.nodeType === 3 || n.matches?.("label")).map((n) => n.textContent).join(""));
  if (e.matches("select, input, textarea")) return clean(e.getAttribute("aria-label")) || clean(e.labels?.[0]?.textContent);
  return clean(e.textContent) || clean(e.title) || clean(e.getAttribute("aria-label"));
}

/** 生成頁現在找得到的東西 */
function collect() {
  const out = [], seen = new Set();
  const add = (it) => {
    const key = it.label + "|" + it.where;
    if (!it.label || seen.has(key)) return;
    seen.add(key);
    out.push(it);
  };
  const aliases = {
    gen: "生圖 畫圖 文生圖", taglib: "詞庫 抽詞", director: "影片 分鏡 長片",
    comic: "漫畫台 拆格 氣泡 上色", agent: "生圖助手 對話", gallery: "相簿 收藏 回收區",
    assets: "配方 整套設定 角色 素材 資產庫 男角 女角 角色卡工坊 角色性別 參考圖", posewear: "姿勢 穿搭", booru: "找圖",
    loras: "卡匣", civitai: "Civitai 模型下載", train: "煉 LoRA 訓練台",
    api: "外接 串接", settings: "偏好 設置",
  };
  // 放最前面：設定頁也有同名的一段，同分時要直接打開，不是跳去設定
  add({ label: "維修空間", where: "掃描畫面", kind: "run", run: () => $("[data-repair-open]").click(), keywords: "看不清 字色 對比 太小 切掉 重疊 主題 修畫面 檢查" });
  // 不把私人資產名稱放進全域索引，只在選定後開啟相應篩選。
  for(const [label,feature,keywords] of [
    ["搜尋資產庫","","角色 場景 圖片 標籤 資料夾 角色卡"],
    ["找性別未指定的角色","unassigned","男角 女角 性別 選角 角色卡工坊"],
    ["找缺少圖片的資產","missing","無圖 補圖 圖片"],
  ]) add({label,where:"資產庫",keywords,kind:"run",run:async()=>{
    const {focusAssets}=await import("./assets.js");
    app.showPage("assets");
    focusAssets(feature);
  }});
  for (const b of $$("#tabs button[data-page]:not(:disabled):not([hidden])")) {
    const page = b.dataset.page;
    const label = clean(b.getAttribute("aria-label") || b.querySelector(".sn-name")?.textContent);
    add({ label, where: page === app.page ? "目前頁面" : "前往頁面", kind: "page", page, el: b, keywords: aliases[page] });
    for (const sec of $$("#page-" + page + " .settings > section.toc-sec:not([hidden])")) {
      const title = clean(sec.querySelector(":scope > label, :scope > .row > label, :scope > summary, :scope > h3")?.textContent);
      add({ label: title, where: label, page, el: sec, kind: "section" });
    }
  }
  for (const b of $$("#modeSeg [data-mode]")) add({ label: clean(b.textContent), where: "切換模式", kind: "mode", el: b });
  for (const c of $$("#capRow .cap-chip:not([hidden])")) {
    const title = clean($(`.dock-panel[data-id="${c.dataset.cap}"] .dock-title`)?.textContent) || clean(c.textContent);
    add({ label: title, where: "膠囊", kind: "cap", el: c, panel: c.dataset.cap });
  }
  const skip = ".dock-head, .dock-zbar, .dock-rail, .cap-chip, #modeSeg, #viewMore";
  // 滑桿、數字框、文字框只收有名字的（main.js labelControls 會幫沒名字的補 aria-label）；勾選框收外面那個 label.check
  for (const e of $$(":is(#page-gen, #tlBorrowCompose) :is(button, a.akey, label.check, select, .lbl, input[type=range], input[type=number], input[type=text], textarea)")) {
    if (e.closest(skip) || e.disabled || !usable(e) || (e.closest("#viewMoreMenu") && $("#viewMore").disabled)) continue;
    const label = short(labelOf(e)), at = whereOf(e);
    if (e.matches(".lbl") && at.where.endsWith(label)) continue;   // 區塊標題跟面板同名（LoRA 卡匣）：膠囊那筆就夠了
    add({ label, ...at, kind: "el", el: e, keywords: "生成 " + labelOf(e) });
  }
  return out;
}

let previousFocus, scope = "all";
function selectRow(index) {
  const list = $("#finderList");
  const old = list.querySelector(".on");
  old?.classList.remove("on");
  old?.setAttribute("aria-selected", "false");
  sel = index;
  const row = list.children[index];
  if (!shown.length || !row) return $("#finderIn").removeAttribute("aria-activedescendant");
  row.classList.add("on");
  row.setAttribute("aria-selected", "true");
  $("#finderIn").setAttribute("aria-activedescendant", row.id);
  row.scrollIntoView({ block: "nearest" });
}

function filter() {
  const list = $("#finderList");
  const eligible = items.filter(it => scope === "all" || (scope === "pages" ? it.kind === "page" :
    scope === "sections" ? it.kind === "section" : !it.page));
  shown = rank(eligible, $("#finderIn").value);
  const rows = shown.slice(0, MAX_ROWS);
  $("#finderCount").textContent = shown.length > MAX_ROWS ? "前 " + MAX_ROWS + " / " + shown.length : shown.length + " 項";
  list.replaceChildren(...rows.map((it, i) =>
    el("li", { role: "option", id: "find-row-" + i, "aria-selected": "false", onclick: () => choose(it) },
      el("b", {}, it.label), el("small", {}, it.where))));
  if (!rows.length) list.append(el("li", { class: "none" }, scope === "all" ? "找不到相符功能。生成工具會依目前模型和模式調整。" : "這個分類找不到，試試「全部」。"));
  list.scrollTop = 0;
  selectRow(0);
}

function setScope(value) {
  scope = value;
  for (const b of $$("#finder [data-scope]")) b.setAttribute("aria-pressed", String(b.dataset.scope === scope));
  filter();
  $("#finderIn").focus();
}

export function open() {
  previousFocus = document.activeElement;
  items = collect();
  $("#finder").hidden = false;
  $("#finderIn").value = "";
  setScope("all");
}

function close(restore = true) {
  $("#finder").hidden = true;
  if (restore && previousFocus?.isConnected) previousFocus.focus({ preventScroll: true });
}

function choose(it) {
  close(false);
  if (it.kind === "run") return it.run();
  const page = it.page || "gen";
  if (page !== app.page) app.showPage(page);
  if (it.kind === "page") { it.el.focus({ preventScroll: true }); return; }
  if (it.kind === "section") {
    it.el.tabIndex = -1;
    it.el.focus({ preventScroll: true });
    it.el.scrollIntoView({ block: "start" });
    it.el.classList.add("find-flash");
    setTimeout(() => it.el.classList.remove("find-flash"), 1600);
    return;
  }
  dock?.closeCaps();
  $("#page-gen.studio-focus #studioFocus")?.click();
  if (it.el.closest("#studioToolRow")) $("#page-gen.stage-split #studioTools[aria-expanded=false]")?.click();
  const details = it.el.closest("details");
  if (details) details.open = true;
  if (it.kind === "mode") { it.el.click(); it.el.focus(); return; }
  const zone = it.el.closest("[data-zone]");
  if (zone?.hidden && zone.getAttribute("role") === "tabpanel") {
    document.getElementById(zone.getAttribute("aria-labelledby"))?.click();
  }
  if (it.panel) dock?.openCap(it.panel);   // 膠囊 → 彈出來；左右區、提示詞卡 → 打開那一區、展開那塊
  if (it.kind === "cap") return;
  setTimeout(() => {
    const e = it.el;
    if (e.closest("#viewMoreMenu")?.hidden) $("#viewMore").click();
    const pane = e.closest(".prompt-scr [role=tabpanel]");
    if (pane) document.getElementById(pane.getAttribute("aria-labelledby")).click();
    e.scrollIntoView({ block: "center", behavior: "smooth" });
    e.classList.add("find-flash");
    setTimeout(() => e.classList.remove("find-flash"), 1600);
    const f = e.matches("label") ? e.querySelector("input, select") : e.matches(".lbl") ? null : e;
    f?.focus({ preventScroll: true });
  }, 80);   // 等膠囊彈出、區打開排好
}

export function init(api) {
  dock = api;
  $("#findBtn").onclick = open;
  $("#finder").addEventListener("click", (e) => { if (e.target.id === "finder") close(); });
  $("#finderIn").addEventListener("input", filter);
  for (const b of $$("#finder [data-scope]")) b.onclick = () => setScope(b.dataset.scope);
  $("#finderClose").onclick = () => close();
  $("#finder").addEventListener("keydown", (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); close(); return; }
    if (e.key === "Tab") {
      const controls = $$("#finder input, #finder button");
      if (e.shiftKey && e.target === controls[0]) { e.preventDefault(); controls.at(-1).focus(); }
      else if (!e.shiftKey && e.target === controls.at(-1)) { e.preventDefault(); controls[0].focus(); }
      return;
    }
    if (e.target.id !== "finderIn") return;
    const n = Math.min(shown.length, MAX_ROWS);
    if (e.key === "ArrowDown" && n) { e.preventDefault(); selectRow((sel + 1) % n); }
    else if (e.key === "ArrowUp" && n) { e.preventDefault(); selectRow((sel - 1 + n) % n); }
    else if (e.key === "Enter" && shown[sel]) { e.preventDefault(); choose(shown[sel]); }

  });
  // 頂列找功能的快捷鍵，獨立助手和已開啟的對話框保留自己的鍵盤操作。
  document.addEventListener("keydown", (e) => {
    if (e.isComposing || !(e.ctrlKey || e.metaKey) || e.shiftKey || e.altKey || e.key.toLowerCase() !== "k") return;
    if (document.documentElement.classList.contains("solo") || document.querySelector("dialog[open],.modal:not([hidden]):not(#finder)")) return;
    e.preventDefault();
    if ($("#finder").hidden) open(); else close();
  });
}
