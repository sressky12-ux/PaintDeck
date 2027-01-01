// 圖庫 2.0：橫向等高時間流、日期分段、抽卡堆與並排挑贏家、零彈窗挑片台、方案 B 收藏即防誤刪鎖定、15 秒撤銷、相簿、A/B 比較與燈箱
import { $, $$, el, api, toast, debounce, openModal, closeModal, modeName, store, copyText, typing, isVideo, IMAGE_ONLY_ACTS, VIDEO_ONLY_ACTS, fmtSecs, galleryImgUrl, galleryThumbUrl } from "./util.js";
import { app } from "./state.js";
import { initGalleryImport } from "./gallery-import.js";
import { tileAspectRatio, groupItemsByDateAndBatch, formatTrashSummary, attachMarquee } from "./gallery/grid.js";
import { renderCullView, handleCullKey } from "./gallery/cull.js";
import { openSurvey } from "./gallery/survey.js";
import { renderSideAlbums, initCleanWizard } from "./gallery/sidebar.js";
import { renderInspector } from "./gallery/inspector.js";

let items = [], total = 0, loaded = false, reqSeq = 0, facetSeq = 0;
let page = 1;                     // 目前第幾頁（從 1 開始）；每頁幾張看 #galPer
let view = "all";                 // all／fav／unfav／unclassified／rejected／albums／trash
let viewMode = "grid";            // grid（橫向時間流）／cull（零彈窗挑片台）
let stackOn = true;               // 抽卡堆折疊開關
let sideOpen = true;              // 左欄導覽樹展開狀態
let insOpen = true;               // 右欄常駐檢查器展開狀態
let album = null;                 // view＝albums 時打開的那本相簿；null＝看全部相簿
let sideAlbums = [];              // 左欄相簿快取
let lb = { list: [], i: 0, gal: false };
const sel = new Set();            // 選取的圖庫編號（換頁也留著）
const expandedBatches = new Set();
let selMode = false, lastClicked = null;
let viewSeq = 0;                  // 選取範圍版號：換篩選／清掉選取就加 1
let selBusy = false;              // 「全選全部」抓編號中
let cullActiveId = null;
let activeId = null;              // 右欄檢查器目前選中的圖片 ID
let activeExtRec = null;          // 從譜系跳轉到非本頁圖片時的暫存紀錄
let insSeq = 0;
let insFull = null;
let insLineage = null;
let insLoading = false;
let rejectedTotal = 0;
let undoState = null;             // { ids: number[], label: string, timer: number }
let marqueeBase = null;           // 拉框拖曳起始時的選取快照

const LOCK_MSG = "這張圖已加入 ★ 收藏（鎖定保護），請先取消收藏再移到回收區";
const LOCK_REJ_MSG = "這張圖已加入 ★ 收藏（鎖定保護），請先取消收藏才能標記待刪";
const F = (id) => $("#" + id);
const FILTER_IDS = ["galMode", "galFamily", "galModel", "galLora", "galDate", "galFrom", "galTo", "galSort", "galSize", "galPer"];
const per = () => +F("galPer").value || 50;
const pages = () => Math.max(1, Math.ceil(total / per()));

export function init() {
  F("galFilter").onclick = (e) => {
    const b = e.target.closest("button"); if (!b) return;
    view = b.dataset.f;
    album = null;
    syncNavActive();
    clearSel();
    reload();
  };
  if (F("galSideToggle")) {
    F("galSideToggle").onclick = () => {
      sideOpen = !sideOpen;
      store.set("galSideOpen", sideOpen);
      syncDeskLayout();
    };
  }
  if (F("galInsToggle")) {
    F("galInsToggle").onclick = () => {
      insOpen = !insOpen;
      store.set("galInsOpen", insOpen);
      syncDeskLayout();
      if (insOpen) {
        if (viewMode === "cull" && cullActiveId) selectActive(cullActiveId, { skipGridSync: true });
        else if (activeId) selectActive(activeId, { force: true });
        else renderIns();
      }
    };
  }
  if (F("galSideAlbumNew")) {
    F("galSideAlbumNew").onclick = () => F("albumNew")?.click();
  }
  initCleanWizard({
    onAfterClean: async (movedIds) => {
      if (movedIds?.length) {
        (await import("./gen.js")).forget(movedIds);
        showUndo(movedIds, "清倉");
      }
      if (movedIds?.includes(activeId)) {
        activeId = null;
        activeExtRec = null;
        insFull = null;
        insLineage = null;
      }
      reload();
    },
  });
  F("galQ").oninput = debounce(reload, 300);
  F("galFiltToggle").onclick = () => {
    F("galFilters").hidden = !F("galFilters").hidden;
    F("galFiltToggle").setAttribute("aria-expanded", String(!F("galFilters").hidden));
    saveFilters();
  };
  for (const id of FILTER_IDS) F(id).addEventListener("change", () => {
    if (id === "galDate") F("galDateCustom").hidden = F("galDate").value !== "custom";
    if (id === "galSize") applySize();
    saveFilters();
    if (id === "galPer") goPage(1);
    else if (id !== "galSize") reload();
  });
  F("galClearF").onclick = () => {
    for (const id of ["galMode", "galFamily", "galModel", "galLora", "galDate", "galFrom", "galTo"]) F(id).value = "";
    F("galSort").value = "new"; F("galDateCustom").hidden = true; F("galQ").value = "";
    saveFilters(); reload();
  };

  // 圖庫 2.0：檢視切換（時間流／挑片台）＋抽卡堆開關＋待刪列＋15 秒撤銷條
  F("galViewMode").onclick = (e) => {
    const b = e.target.closest("[data-vm]");
    if (b) setViewMode(b.dataset.vm);
  };
  F("galStackToggle").onclick = () => {
    stackOn = !stackOn;
    store.set("galStackOn", stackOn);
    syncViewButtons();
    if (loaded && viewMode === "grid" && !(view === "albums" && !album)) renderItems(true);
  };
  F("galSettleRej").onclick = settleAllRejected;
  F("galClearRej").onclick = clearAllRejected;
  F("galUndoBtn").onclick = runUndo;
  F("galUndoClose").onclick = hideUndo;

  F("galRepair").onclick = async () => {
    if (!confirm("生圖站找不到檔案的圖，直接跟 ComfyUI 要回來？\n（圖還在 ComfyUI 手上就救得回來；ComfyUI 要開著）")) return;
    const r = await api("/api/gallery/repair_missing", { json: {} });
    if (!r.missing) return toast("圖庫的檔案都在，不用修", "ok");
    if (r.repaired) {
      toast(r.still ? `救回 ${r.repaired} 張；還有 ${r.still} 張 ComfyUI 手上也沒有` : `救回 ${r.repaired} 張`, r.still ? "err" : "ok");
    } else {
      toast(`救不回來：${r.error || "ComfyUI 手上沒有這些圖"}`, "err");
    }
    reload();
  };
  F("galPrune").onclick = async () => {
    if (!confirm("把「檔案已經不在硬碟上」的圖從圖庫拿掉？\n（只清圖庫紀錄，不會動任何檔案）")) return;
    const r = await api("/api/gallery/prune_missing", { json: {} });
    toast(r.count ? `已清掉 ${r.count} 筆遺失的紀錄` : "沒有遺失的紀錄", "ok");
    if (r.errors) toast(`另有 ${r.errors} 張讀不到（權限或磁碟錯誤），先留著沒清：${r.error || ""}`, "err");
    reload();
  };
  F("galEmpty").onclick = emptyTrash;
  initAlbums();
  F("galPrev").onclick = () => goPage(page - 1);
  F("galNext").onclick = () => goPage(page + 1);

  // 多選＋拉框多選
  F("galSelMode").onclick = () => setSelMode(!selMode);
  F("selAll").onclick = () => selectAll();
  F("selAllPages").onclick = () => selectAll(true);
  F("selInvert").onclick = invertSel;
  F("selNone").onclick = clearSel;
  F("selBar").addEventListener("click", (e) => { const b = e.target.closest("[data-sel]"); if (b) batch(b.dataset.sel); });

  const scrollEl = F("galGrid")?.closest(".lib-scroll");
  attachMarquee(scrollEl, F("galGrid"), {
    marqueeEl: F("galMarquee"),
    isEnabled: () => viewMode === "grid" && !(view === "albums" && !album),
    onStart: ({ additive }) => {
      marqueeBase = additive ? new Set(sel) : new Set();
    },
    onUpdate: (hitIds, { additive }) => {
      sel.clear();
      if (additive && marqueeBase) marqueeBase.forEach((id) => sel.add(id));
      hitIds.forEach((id) => sel.add(id));
      if (sel.size) selMode = true;
      renderSel();
    },
    onEnd: (didDrag) => {
      marqueeBase = null;
      if (didDrag) renderSel();
    },
  });

  // 燈箱
  F("lbPrev").onclick = () => step(-1);
  F("lbNext").onclick = () => step(1);
  document.addEventListener("keydown", onKey);
  for (const box of ["#lbActions", "#lbTrashActions"]) $(box).addEventListener("click", lbAction);

  restoreFilters();
  initCompare();
  initGalleryImport(reload);
}

// ---------------------------------------------------------------- 篩選與模式
function syncDeskLayout() {
  const desk = F("galDesk");
  if (desk) {
    desk.classList.toggle("no-side", !sideOpen);
    desk.classList.toggle("no-ins", !insOpen);
  }
  const sb = F("galSideToggle");
  if (sb) {
    sb.classList.toggle("on", sideOpen);
    sb.setAttribute("aria-pressed", String(sideOpen));
  }
  const ib = F("galInsToggle");
  if (ib) {
    ib.classList.toggle("on", insOpen);
    ib.setAttribute("aria-pressed", String(insOpen));
  }
}

function syncNavActive() {
  $$("#galFilter button").forEach((x) => x.classList.toggle("on", !album && x.dataset.f === view));
  renderSideAlbums(F("galSideAlbums"), sideAlbums, {
    activeAlbumId: view === "albums" && album ? album.id : null,
    onOpenAlbum: (a) => openAlbum(a),
    onDropIds: dropIdsToAlbum,
  });
}

function syncViewButtons() {
  $$("#galViewMode [data-vm]").forEach((b) => b.classList.toggle("on", b.dataset.vm === viewMode));
  const st = F("galStackToggle");
  if (st) {
    st.classList.toggle("on", stackOn);
    st.setAttribute("aria-pressed", String(stackOn));
  }
}

function setViewMode(mode) {
  if (mode !== "grid" && mode !== "cull") return;
  viewMode = mode;
  store.set("galViewMode", viewMode);
  syncViewButtons();
  if (viewMode === "cull") clearSel();
  if (loaded && !(view === "albums" && !album)) renderItems(true);
}

function saveFilters() {
  const f = { open: !F("galFilters").hidden };
  for (const id of FILTER_IDS) f[id] = F(id).value;
  store.set("galFilters", f);
}

function restoreFilters() {
  const f = store.get("galFilters", {});
  F("galFilters").hidden = !f.open;
  F("galFiltToggle").setAttribute("aria-expanded", String(!!f.open));
  for (const id of FILTER_IDS) if (f[id] !== undefined && id !== "galModel" && id !== "galLora" && id !== "galSize") F(id).value = f[id];
  for (const id of ["galModel", "galLora"]) {
    if (!f[id]) continue;
    F(id).append(el("option", { value: f[id] }, f[id]));
    F(id).value = f[id];
  }
  const sizeMap = { "150": "140", "220": "200", "320": "280", "140": "140", "200": "200", "280": "280" };
  F("galSize").value = sizeMap[String(f.galSize)] || "200";
  F("galPer").value = ["10", "30", "50", "100"].includes(f.galPer) ? f.galPer : "50";
  F("galDateCustom").hidden = F("galDate").value !== "custom";
  const savedMode = store.get("galViewMode", "grid");
  viewMode = savedMode === "cull" ? "cull" : "grid";
  stackOn = store.get("galStackOn", true) !== false;
  const winW = typeof window !== "undefined" ? window.innerWidth : 1440;
  const savedSide = store.get("galSideOpen", null);
  sideOpen = winW < 860 ? false : (savedSide !== null ? !!savedSide : true);
  const savedIns = store.get("galInsOpen", null);
  insOpen = winW < 1180 ? false : (savedIns !== null ? !!savedIns : true);
  syncDeskLayout();
  syncViewButtons();
  applySize();
  renderIns();
}

function applySize() { F("galGrid").style.setProperty("--tile", F("galSize").value + "px"); }

function dayStart(d) { const x = new Date(d); x.setHours(0, 0, 0, 0); return x.getTime() / 1000; }
function dateRange() {
  const v = F("galDate").value;
  if (v === "today") return [dayStart(Date.now()), null];
  if (v === "7" || v === "30") return [dayStart(Date.now() - (+v - 1) * 864e5), null];
  if (v === "custom") {
    const a = F("galFrom").value, b = F("galTo").value;
    return [a ? dayStart(a + "T00:00") : null, b ? dayStart(b + "T00:00") + 86400 : null];
  }
  return [null, null];
}

function query(offset, limit, overrideView = null) {
  const v = overrideView || view;
  const [from, to] = dateRange();
  const qs = new URLSearchParams({ offset, limit, q: F("galQ").value.trim(), sort: F("galSort").value });
  if (v === "fav") qs.set("fav", 1);
  if (v === "unfav") qs.set("fav", 0);
  if (v === "unclassified") qs.set("unclassified", 1);
  if (v === "rejected") qs.set("flag", 1);
  if (v === "trash") qs.set("trash", 1);
  if (v === "albums" && album && !overrideView) qs.set("album", album.id);
  for (const [k, id] of [["mode", "galMode"], ["family", "galFamily"], ["model", "galModel"], ["lora", "galLora"]]) if (F(id).value) qs.set(k, F(id).value);
  if (from) qs.set("from", from);
  if (to) qs.set("to", to);
  return qs;
}

function activeFilters() {
  return ["galMode", "galFamily", "galModel", "galLora", "galDate"].filter((id) => F(id).value).length + (F("galSort").value !== "new" ? 1 : 0);
}

async function loadFacets() {
  const my = ++facetSeq;
  try {
    const f = await api("/api/gallery/facets");
    if (my !== facetSeq) return;
    const fill = (id, list, label, fmt) => {
      const s = F(id), want = s.value;
      s.innerHTML = "";
      s.append(el("option", { value: "" }, label));
      for (const x of list) s.append(el("option", { value: x }, fmt(x)));
      if (want && !list.includes(want)) s.append(el("option", { value: want }, fmt(want) + "（目前無結果）"));
      s.value = want;
    };
    const short = (x) => x.replace(/\.safetensors$/, "").replace(/^.*[\\/]/, "");
    fill("galModel", f.models, "所有模型", short);
    fill("galLora", f.loras, "所有 LoRA", (x) => (app.state?.models?.loras || []).find((l) => l.name === x)?.title || short(x));
    rejectedTotal = Number(f.rejected) || 0;
    const cnt = (n) => (n ? ` ${n}` : "");
    if (F("galAllN")) F("galAllN").textContent = cnt(f.alive);
    if (F("galFavN")) F("galFavN").textContent = cnt(f.fav);
    if (F("galUnfavN")) F("galUnfavN").textContent = cnt(f.unfav);
    if (F("galUnclsN")) F("galUnclsN").textContent = cnt(f.unclassified);
    if (F("galRejN")) F("galRejN").textContent = cnt(f.rejected);
    F("galTrashN").textContent = cnt(f.trash);
    refreshSideAlbums();
    if (viewMode === "cull" && items.length && !(view === "albums" && !album)) renderCull();
  } catch { /* 伺服器重開中 */ }
}

async function refreshSideAlbums() {
  const box = F("galSideAlbums");
  if (!box) return;
  try {
    const { albums } = await api("/api/albums");
    sideAlbums = Array.isArray(albums) ? albums : [];
    renderSideAlbums(box, sideAlbums, {
      activeAlbumId: view === "albums" && album ? album.id : null,
      onOpenAlbum: (a) => openAlbum(a),
      onDropIds: dropIdsToAlbum,
    });
  } catch { /* ignore transient */ }
}

async function dropIdsToAlbum(targetAlbum, ids) {
  if (!targetAlbum || !ids?.length) return;
  try {
    const r = await api(`/api/albums/${targetAlbum.id}`, { json: { add: ids } });
    const dup = ids.length - r.added;
    toast(`已加入「${targetAlbum.name}」${r.added} 張` + (dup ? `（${dup} 張本來就在裡面）` : ""), "ok");
    if (view === "unclassified" && r.added > 0) removeTiles(ids);
    loadFacets();
  } catch (e) {
    toast(`加入相簿失敗：${e.message}`, "err");
  }
}

// ---------------------------------------------------------------- 15 秒撤銷條
function showUndo(ids, label = "移到回收區") {
  if (!ids?.length) return;
  if (undoState?.timer) clearTimeout(undoState.timer);
  F("galUndoText").textContent = `已${label} ${ids.length} 張圖，15 秒內可一鍵撤銷`;
  F("galUndoBar").hidden = false;
  undoState = {
    ids: [...ids],
    label,
    timer: setTimeout(hideUndo, 15000),
  };
}

function hideUndo() {
  if (undoState?.timer) clearTimeout(undoState.timer);
  undoState = null;
  if (F("galUndoBar")) F("galUndoBar").hidden = true;
}

async function runUndo() {
  if (!undoState?.ids?.length) return;
  const ids = [...undoState.ids];
  hideUndo();
  try {
    const r = await api("/api/images/batch", { json: { ids, action: "restore" } });
    toast(`已撤銷！救回 ${r.count} 張圖`, "ok");
    loadFacets();
    loadPage(page, true);
  } catch (e) {
    toast(`撤銷失敗：${e.message}`, "err");
  }
}

// ---------------------------------------------------------------- 載入
export function show() { if (!loaded) reload(); else loadFacets(); }
export function invalidate() { loaded = false; ++reqSeq; ++facetSeq; clearSel(); hideUndo(); }

export function onNewImage(rec) {
  if (!loaded || (view !== "all" && view !== "unfav" && view !== "unclassified") || F("galQ").value || activeFilters()) return;
  total++;
  if (page === 1) {
    items = [rec, ...items];
    if (items.length > per()) items = items.slice(0, per());
    renderItems(true);
  }
  renderPager();
  loadFacets();
}

async function reload() {
  loaded = true;
  clearSel();
  F("galTrashBar").hidden = view !== "trash";
  F("galRejBar").hidden = view !== "rejected";
  F("galAlbumsBar").hidden = !(view === "albums" && !album);
  F("galAlbumBar").hidden = !(view === "albums" && album);
  F("selUnalbum").hidden = !(view === "albums" && album);
  F("selNormal").hidden = view === "trash";
  F("selTrash").hidden = view !== "trash";
  F("galFiltN").textContent = activeFilters() ? ` ${activeFilters()}` : "";
  loadFacets();
  if (view === "albums" && !album) return renderAlbums();
  F("galGrid").classList.add("gallery");
  F("galGrid").classList.remove("album-grid");
  await loadPage(1);
}

/** 換到第 p 頁（超出範圍的自動拉回第 1 頁／最後一頁） */
export function goPage(p) { return loadPage(Math.min(Math.max(1, p), pages())); }

async function loadPage(p, keep = false) {
  const my = ++reqSeq;
  const grid = F("galGrid");
  const cullEl = F("galCullStage");
  if (!keep) {
    grid.hidden = false;
    cullEl.hidden = true;
    grid.innerHTML = "";
    grid.append(el("div", { class: "empty-state", id: "galLoading" }, el("span", { class: "spinner" }), "載入中…"));
  }
  try {
    const r = await api("/api/gallery?" + query((p - 1) * per(), per()));
    if (my !== reqSeq) return;
    total = r.total;
    if (p > pages() && !r.items.length) return loadPage(pages(), keep);
    page = p;
    items = r.items;
    if (!items.some((x) => x.id === cullActiveId)) cullActiveId = items[0]?.id ?? null;
    if (activeId && !activeExtRec && !items.some((x) => x.id === activeId)) {
      activeId = null;
      insFull = null;
      insLineage = null;
    }
    renderItems(keep);
    if (insOpen) {
      if (viewMode === "cull" && cullActiveId) selectActive(cullActiveId, { skipGridSync: true });
      else renderIns();
    }
    if (!keep) grid.closest(".lib-scroll").scrollTop = 0;
    renderPager();
    renderSel();
  } catch (e) {
    if (my !== reqSeq) return;
    grid.hidden = false;
    cullEl.hidden = true;
    grid.replaceChildren(el("div", { class: "empty-state err" }, "圖庫載入失敗：" + e.message, el("button", { class: "btn sm", onclick: () => loadPage(p) }, "重試")));
  }
}

function renderItems(keep = false) {
  const grid = F("galGrid");
  const cullEl = F("galCullStage");
  if (viewMode === "cull") {
    grid.hidden = true;
    cullEl.hidden = false;
    F("selBar").hidden = true;
    renderCull();
    return;
  }
  grid.hidden = false;
  cullEl.hidden = true;
  if (!items.length) {
    grid.replaceChildren(emptyState());
    return;
  }
  const groups = groupItemsByDateAndBatch(items, {
    stackOn: stackOn && view !== "trash",
    expandedBatches,
  });
  const frag = document.createDocumentFragment();
  let animIdx = 0;
  for (const g of groups) {
    frag.append(el("div", { class: "gal-day" }, el("span", {}, g.label), el("span", { class: "n" }, `${g.count} 張`)));
    const row = el("div", { class: "gal-row" });
    for (const entry of g.entries) {
      const node = entry.kind === "stack" ? stackTile(entry) : tile(entry.rec);
      if (!keep) node.style.setProperty("--i", Math.min(animIdx, 24));
      animIdx++;
      row.append(node);
    }
    frag.append(row);
  }
  grid.replaceChildren(frag);
  renderSel();
}

function renderCull() {
  if (insOpen && cullActiveId && cullActiveId !== activeId) {
    selectActive(cullActiveId, { skipGridSync: true });
  }
  renderCullView(
    F("galCullStage"),
    { items, activeId: cullActiveId, view, page, total, rejectedTotal },
    {
      onStep: stepCull,
      onSelect: (id) => { cullActiveId = id; renderCull(); },
      onToggleFav: async (rec) => { await toggleFav(rec); renderCull(); },
      onToggleReject: async (rec, { autoAdvance } = {}) => {
        const curIdx = items.findIndex((x) => x.id === rec.id);
        const ok = await toggleReject(rec);
        if (ok && autoAdvance && view !== "rejected" && curIdx >= 0 && curIdx + 1 < items.length) {
          cullActiveId = items[curIdx + 1].id;
        }
        renderCull();
      },
      onLockedReject: () => toast(LOCK_REJ_MSG, "err"),
      onOpenLightbox: (_rec, idx) => openLightbox(items, idx, true),
      onSettleRejected: settleAllRejected,
    }
  );
}

async function stepCull(delta) {
  if (!items.length) return;
  let idx = items.findIndex((x) => x.id === cullActiveId);
  if (idx < 0) idx = 0;
  const ni = idx + delta;
  if (ni < 0) {
    if (page > 1) {
      await loadPage(page - 1);
      cullActiveId = items[items.length - 1]?.id ?? null;
      renderCull();
    } else {
      cullActiveId = items[items.length - 1].id;
      renderCull();
    }
    return;
  }
  if (ni >= items.length) {
    if (page < pages()) {
      await loadPage(page + 1);
      cullActiveId = items[0]?.id ?? null;
      renderCull();
    } else {
      cullActiveId = items[0].id;
      renderCull();
    }
    return;
  }
  cullActiveId = items[ni].id;
  renderCull();
}

function renderPager() {
  const n = pages();
  const totalTxt = view === "trash" ? `回收區 ${total} 張`
    : view === "fav" ? `收藏 ${total} 張`
      : view === "unfav" ? `未收藏 ${total} 張`
        : view === "unclassified" ? `未分類 ${total} 張`
          : view === "rejected" ? `待刪 ${total} 張`
            : album ? `相簿 ${total} 張` : `共 ${total} 張`;
  F("galTotal").textContent = totalTxt;
  if (album) F("albumCount").textContent = `${total} 張`;
  F("galPageInfo").textContent = `${page} / ${n} 頁`;
  F("galPageMini").hidden = n <= 1;
  F("galPrev").disabled = page <= 1;
  F("galNext").disabled = page >= n;
  const box = F("galPager");
  box.innerHTML = "";
  box.hidden = n <= 1;
  if (n <= 1) return;
  const btn = (p, label = String(p), title) => el("button", {
    class: "akey sm pg" + (p === page ? " on" : ""), type: "button", title,
    disabled: p < 1 || p > n || p === page, "aria-current": p === page ? "page" : null, onclick: () => goPage(p),
  }, label);
  box.append(btn(page - 1, "‹ 上一頁", "上一頁（←）"));
  const want = new Set([1, n, page - 2, page - 1, page, page + 1, page + 2].filter((x) => x >= 1 && x <= n));
  let last = 0;
  for (const p of [...want].sort((a, b) => a - b)) {
    if (p - last > 1) box.append(el("span", { class: "pg-gap" }, "…"));
    box.append(btn(p));
    last = p;
  }
  box.append(btn(page + 1, "下一頁 ›", "下一頁（→）"));
  const jump = el("input", {
    type: "number", min: 1, max: n, class: "pg-jump", "aria-label": "跳到第幾頁", placeholder: String(page),
    onkeydown: (e) => { if (e.key === "Enter" && e.target.value) goPage(+e.target.value); },
  });
  box.append(el("label", { class: "row pg-go" }, "跳到第", jump, "頁"));
}

function emptyState() {
  if (view === "trash") return el("div", { class: "empty-state" }, "回收區是空的。");
  if (view === "rejected") return el("div", { class: "empty-state" }, "目前沒有待刪標記的圖。切到「挑片台」按 X 可以零彈窗快速標記淘汰圖。");
  if (view === "unclassified" && !(F("galQ").value || activeFilters())) return el("div", { class: "empty-state" }, "目前所有圖片都已經歸進相簿了。");
  if (view === "unfav" && !(F("galQ").value || activeFilters())) return el("div", { class: "empty-state" }, "目前全部的圖都已加入 ★ 收藏保護。");
  if (album && !(F("galQ").value || activeFilters())) return el("div", { class: "empty-state" }, "這本相簿還沒有圖。到「全部」多選圖片，按「加入相簿…」。");
  if (F("galQ").value || activeFilters()) return el("div", { class: "empty-state" }, "沒有符合條件的圖。", el("button", { class: "btn sm", onclick: () => F("galClearF").click() }, "清除篩選"));
  if (view === "fav") return el("div", { class: "empty-state" }, "還沒有收藏的圖。滑鼠移到圖上，點右上角的 ☆；或打開大圖／挑片台按 F（收藏即自動鎖定防誤刪）。");
  return el("div", { class: "empty-state" }, "還沒有圖片。到「生成」分頁畫第一張吧。", el("button", { class: "btn sm primary", onclick: () => app.showPage("gen") }, "去生成"));
}

function stackTile(entry) {
  const { batchId, cover, members } = entry;
  const favCount = members.filter((x) => x.fav).length;
  const t = el(
    "div",
    {
      class: "g stack" + (cover.missing ? " missing" : "") + (isVideo(cover) ? " vid" : ""),
      "data-id": cover.id,
      "data-batch": batchId,
      tabindex: 0,
      role: "button",
      "aria-label": `抽卡堆共 ${members.length} 張，點一下展開`,
    },
    el("img", {
      src: galleryThumbUrl(cover.id), loading: "lazy", alt: "", width: cover.width, height: cover.height,
      onerror: (e) => { e.target.closest(".g").classList.add("missing"); e.target.removeAttribute("src"); },
    }),
    el(
      "span",
      { class: "stack-tag" },
      `抽卡堆 ×${members.length}` + (favCount ? ` · ★${favCount}` : ""),
      el("button", {
        type: "button",
        class: "stack-survey",
        onclick: (e) => {
          e.stopPropagation();
          openSurvey(members, {
            onPickWinner: pickBatchWinner,
            onExpand: () => { expandedBatches.add(batchId); renderItems(true); },
          });
        },
        onkeydown: (e) => e.stopPropagation(),
      }, "並排挑贏家")
    ),
    el("span", { class: "miss-tag" }, "檔案不見了"),
    el("div", { class: "cap", translate: "no" }, cover.idea || cover.prompt || `同批 ${members.length} 張`)
  );
  t.style.setProperty("--ratio", String(tileAspectRatio(cover)));
  const expand = () => { expandedBatches.add(batchId); renderItems(true); };
  t.addEventListener("click", expand);
  t.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); expand(); } });
  return t;
}

async function pickBatchWinner(winner, members) {
  try {
    await api("/api/images/batch", { json: { ids: [winner.id], action: "fav" } });
    winner.fav = 1;
    winner.flag = 0;
    const loserIds = members.filter((x) => x.id !== winner.id && !x.fav).map((x) => x.id);
    if (loserIds.length) {
      await api("/api/images/batch", { json: { ids: loserIds, action: "reject" } });
      for (const m of members) if (loserIds.includes(m.id)) m.flag = 1;
    }
    if (winner.batch_id) expandedBatches.add(winner.batch_id);
    toast(loserIds.length ? `已留用 #${winner.id}（★ 鎖定），同批其餘 ${loserIds.length} 張已標待刪` : `已留用 #${winner.id}（★ 鎖定）`, "ok");
    loadFacets();
    renderItems(true);
  } catch (e) {
    toast(`挑贏家失敗：${e.message}`, "err");
  }
}

function tile(rec) {
  const t = el(
    "div",
    {
      class: "g" + (sel.has(rec.id) ? " selected" : "") + (activeId === rec.id ? " active" : "") + (rec.missing ? " missing" : "") + (rec.flag ? " rejected" : "") + (isVideo(rec) ? " vid" : ""),
      "data-id": rec.id, tabindex: 0, role: "button", draggable: "true",
      "aria-label": (rec.idea || rec.prompt || "圖片").slice(0, 80),
      "data-i18n-keep": rec.idea || rec.prompt ? "aria-label" : undefined,
    },
    el("img", {
      src: galleryThumbUrl(rec.id), loading: "lazy", alt: "", width: rec.width, height: rec.height,
      onerror: (e) => { e.target.closest(".g").classList.add("missing"); e.target.removeAttribute("src"); },
    }),
    el("span", { class: "check", "aria-hidden": "true" }, "✓"),
    rec.flag && view !== "trash" ? el("span", { class: "rej-tag" }, "✕ 待刪") : null,
    rec.has_lineage ? el("span", { class: "lin-tag", title: "此圖有衍生進化譜系" }, "譜系") : null,
    view === "trash" ? null : el("button", {
      type: "button", class: "fav",
      onclick: (e) => { e.stopPropagation(); toggleFav(rec); },
      onkeydown: (e) => e.stopPropagation(),
    }),
    el("span", { class: "miss-tag" }, "檔案不見了"),
    rec.gen_seconds != null ? el("span", { class: "dur", title: "從開始畫到存進圖庫（排隊不算）" }, fmtSecs(rec.gen_seconds)) : null,
    el("div", { class: "cap", translate: "no" }, rec.idea || rec.prompt || "")
  );
  t.style.setProperty("--ratio", String(tileAspectRatio(rec)));
  paintFav(t, rec.fav);
  t.addEventListener("click", (e) => onTileClick(e, rec));
  t.addEventListener("dblclick", (e) => {
    if (e.target.closest("button")) return;
    const idx = items.findIndex((x) => x.id === rec.id);
    if (idx >= 0) openLightbox(items, idx, true);
  });
  t.addEventListener("dragstart", (e) => {
    const ids = sel.has(rec.id) && sel.size > 0 ? [...sel] : [rec.id];
    e.dataTransfer?.setData("application/x-anima-ids", JSON.stringify(ids));
    e.dataTransfer?.setData("text/plain", ids.join(","));
    if (e.dataTransfer) e.dataTransfer.effectAllowed = "copy";
  });
  t.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onTileClick(e, rec); } });
  return t;
}

function paintFav(t, on) {
  const b = t?.querySelector(".fav");
  if (!b) return;
  b.classList.toggle("on", !!on);
  b.textContent = on ? "★" : "☆";
  b.title = on ? "★ 已收藏並鎖定防誤刪（點擊取消收藏）" : "加入收藏並鎖定防誤刪";
  b.setAttribute("aria-label", b.title);
  b.setAttribute("aria-pressed", String(!!on));
}

function syncTileFlag(rec) {
  const t = $(`#galGrid [data-id="${rec.id}"]:not(.stack)`);
  if (!t) return;
  t.classList.toggle("rejected", !!rec.flag);
  const existing = t.querySelector(".rej-tag");
  if (rec.flag && view !== "trash") {
    if (!existing) t.append(el("span", { class: "rej-tag" }, "✕ 待刪"));
  } else {
    existing?.remove();
  }
}

async function toggleFav(rec) {
  const act = rec.fav ? "unfav" : "fav";
  try {
    await api("/api/images/batch", { json: { ids: [rec.id], action: act } });
  } catch (e) { return toast(`改收藏失敗：${e.message}`, "err"); }
  rec.fav = act === "fav" ? 1 : 0;
  if (rec.fav) rec.flag = 0;
  paintFav($(`#galGrid [data-id="${rec.id}"]:not(.stack)`), rec.fav);
  syncTileFlag(rec);
  if ((view === "fav" && !rec.fav) || (view === "unfav" && rec.fav) || (view === "rejected" && rec.fav)) {
    removeTiles([rec.id]);
  }
  if (rec.id === activeId) renderIns();
  loadFacets();
}

async function toggleReject(rec) {
  if (rec.fav) {
    toast(LOCK_REJ_MSG, "err");
    return false;
  }
  const next = rec.flag ? 0 : 1;
  try {
    await api(`/api/image/${rec.id}`, { json: { flag: next } });
  } catch (e) {
    toast(e.message, "err");
    return false;
  }
  rec.flag = next;
  syncTileFlag(rec);
  if (view === "rejected" && !rec.flag) removeTiles([rec.id]);
  if (rec.id === activeId) renderIns();
  loadFacets();
  return true;
}

// ---------------------------------------------------------------- 多選
function setSelMode(on) {
  selMode = on;
  F("galSelMode").classList.toggle("on", on);
  F("galGrid").classList.toggle("selecting", on || sel.size > 0);
  if (!on && !sel.size) F("selBar").hidden = true;
  renderSel();
}

function onTileClick(e, rec) {
  const idx = items.findIndex((x) => x.id === rec.id);
  const a = lastClicked == null ? -1 : items.findIndex((x) => x.id === lastClicked);
  if (e.shiftKey && a >= 0) {
    const [lo, hi] = [Math.min(a, idx), Math.max(a, idx)];
    for (let i = lo; i <= hi; i++) sel.add(items[i].id);
    selMode = true;
  } else if (selMode || e.ctrlKey || e.metaKey || sel.size) {
    sel.has(rec.id) ? sel.delete(rec.id) : sel.add(rec.id);
    if (e.ctrlKey || e.metaKey) selMode = true;
  } else {
    cullActiveId = rec.id;
    if (insOpen) {
      selectActive(rec.id);
    } else {
      openLightbox(items, idx, true);
    }
    return;
  }
  lastClicked = rec.id;
  renderSel();
}

function renderSel() {
  $$("#galGrid .g:not(.stack)").forEach((t) => t.classList.toggle("selected", sel.has(+t.dataset.id)));
  F("galGrid").classList.toggle("selecting", selMode || sel.size > 0);
  F("galSelMode").classList.toggle("on", selMode);
  F("selBar").hidden = viewMode === "cull" || !(selMode || sel.size);
  F("selCount").textContent = sel.size ? `已選 ${sel.size} 張` : "點圖片選取（可拉框、Shift 連選）";
  F("selAllPages").hidden = pages() <= 1;
  F("selAllPages").textContent = `全選全部 ${total} 張`;
  $$("#selBar [data-sel]").forEach((b) => (b.disabled = selBusy || !sel.size || (b.dataset.sel === "compare" && sel.size !== 2)));
}

function clearSel() { viewSeq++; selBusy = false; sel.clear(); lastClicked = null; selMode = false; renderSel(); }

function invertSel() {
  if (selBusy || !items.length) return;
  for (const x of items) {
    if (sel.has(x.id)) sel.delete(x.id);
    else sel.add(x.id);
  }
  selMode = sel.size > 0;
  renderSel();
}

async function fetchAllIds(overrideView = null) {
  const out = [];
  const base = query(0, 500, overrideView);
  for (let off = 0; ; off += 500) {
    const qs = new URLSearchParams(base);
    qs.set("offset", off);
    const r = await api("/api/gallery?" + qs);
    for (const x of r.items) out.push(x.id);
    if (r.items.length < 500 || out.length >= r.total) break;
  }
  return out;
}

async function selectAll(allPages = false) {
  if (selBusy) return;
  items.forEach((x) => sel.add(x.id));
  if (allPages && total > items.length) {
    const seq = viewSeq, base = query(0, 500), want = total, got = new Set();
    selBusy = true;
    renderSel();
    F("selCount").textContent = "選取全部中…";
    try {
      for (let off = 0; off < want; off += 500) {
        const qs = new URLSearchParams(base);
        qs.set("offset", off);
        const r = await api("/api/gallery?" + qs);
        if (seq !== viewSeq) return;
        r.items.forEach((x) => got.add(x.id));
        if (r.items.length < 500) break;
      }
      got.forEach((id) => sel.add(id));
    } catch (e) {
      if (seq !== viewSeq) return;
      toast("沒辦法選取全部：" + e.message, "err");
    } finally {
      if (seq === viewSeq) selBusy = false;
    }
  }
  selMode = true;
  renderSel();
}

async function settleAllRejected() {
  try {
    const ids = await fetchAllIds("rejected");
    if (!ids.length) return toast("目前沒有待刪標記的圖片", "ok");
    const r = await api("/api/images/batch", { json: { ids, action: "trash" } });
    const bad = new Set(r.failed || []);
    const skipped = new Set(r.skipped_ids || []);
    const done = ids.filter((id) => !bad.has(id) && !skipped.has(id));
    const sum = formatTrashSummary(r, "結算待刪並移到回收區");
    toast(sum.text, sum.level);
    if (done.length) {
      (await import("./gen.js")).forget(done);
      showUndo(done, "結算待刪");
      removeTiles(done);
    }
    clearSel();
    loadFacets();
  } catch (e) {
    toast(`結算待刪失敗：${e.message}`, "err");
  }
}

async function clearAllRejected() {
  try {
    const ids = await fetchAllIds("rejected");
    if (!ids.length) return toast("目前沒有待刪標記的圖片", "ok");
    const r = await api("/api/images/batch", { json: { ids, action: "unreject" } });
    toast(`已取消 ${r.count} 張的待刪標記`, "ok");
    for (const x of items) if (ids.includes(x.id)) x.flag = 0;
    if (view === "rejected") removeTiles(ids);
    else renderItems(true);
    loadFacets();
  } catch (e) {
    toast(`取消待刪失敗：${e.message}`, "err");
  }
}

async function batch(act) {
  if (selBusy) return toast("還在選取全部，請稍候", "err");
  const ids = [...sel];
  if (!ids.length) return;
  if (act === "compare") return openCompare(ids);
  if (act === "album") return pickAlbum(ids);
  if (act === "unalbum") {
    if (!album) return;
    try {
      const r = await api(`/api/albums/${album.id}`, { json: { remove: ids } });
      toast(`已從「${album.name}」拿出 ${r.removed} 張（圖還在圖庫）`, "ok");
      removeTiles(ids);
      clearSel();
    } catch (e) { toast(`移出相簿失敗：${e.message}`, "err"); }
    return;
  }
  if (act === "zip") return exportZip(ids);
  if (act === "multiref") {
    const [gen, refs] = await Promise.all([import("./gen.js"), import("./refs.js")]);
    const cap = Math.max(1, refs.maxRefs());
    for (const id of ids.slice(0, cap)) await gen.imageAction("multiref", { id }, null, true);
    toast(ids.length > cap ? `目前模型參考圖最多 ${cap} 張，只加了前 ${cap} 張` : `已加入 ${ids.length} 張到圖生圖／改圖參考`, ids.length > cap ? "err" : "ok");
    app.showPage("gen");
    return;
  }
  const label = {
    trash: "移到回收區", restore: "還原", purge: "永久刪除（丟進 Windows 資源回收筒）",
    fav: "收藏", unfav: "取消收藏", reject: "標記待刪", unreject: "取消待刪",
  }[act];
  if (act === "trash" && !confirm(`把選取的 ${ids.length} 張移到回收區？\n（已加入 ★ 收藏的圖片會自動跳過保護；移走後 15 秒內可 Ctrl+Z 撤銷）`)) return;
  if (act === "purge" && !confirm(`${label} ${ids.length} 張圖？\n（還能從 Windows 資源回收筒救回）`)) return;
  try {
    const r = await api("/api/images/batch", { json: { ids, action: act } });
    const bad = new Set(r.failed || []);
    const skipped = new Set(r.skipped_ids || []);
    const done = ids.filter((id) => !bad.has(id) && !skipped.has(id));

    if (act === "trash") {
      const sum = formatTrashSummary(r, "移到回收區");
      toast(sum.text, sum.level);
      if (done.length) {
        removeTiles(done);
        (await import("./gen.js")).forget(done);
        showUndo(done, "移到回收區");
      }
    } else if (act === "reject" || act === "unreject") {
      const nextFlag = act === "reject" ? 1 : 0;
      for (const x of items) if (done.includes(x.id)) { x.flag = nextFlag; syncTileFlag(x); }
      const msg = r.skipped
        ? (r.count ? `已${label} ${r.count} 張；自動跳過 ${r.skipped} 張 ★ 收藏保護` : `全部 ${r.skipped} 張皆為 ★ 收藏鎖定，已自動跳過`)
        : `已${label} ${r.count} 張`;
      toast(msg, "ok");
      if (view === "rejected" && act === "unreject") removeTiles(done);
    } else if (act === "fav" || act === "unfav") {
      toast(`已${label} ${r.count} 張`, "ok");
      for (const x of items) if (sel.has(x.id)) {
        x.fav = act === "fav" ? 1 : 0;
        if (x.fav) x.flag = 0;
        syncTileFlag(x);
      }
      $$("#galGrid .g:not(.stack)").forEach((t) => { if (sel.has(+t.dataset.id)) paintFav(t, act === "fav"); });
      if ((view === "fav" && act === "unfav") || (view === "unfav" && act === "fav") || (view === "rejected" && act === "fav")) {
        removeTiles(ids);
      }
    } else {
      toast(`已${label} ${r.count} 張` + (bad.size ? `；${bad.size} 張沒辦法${label}：${r.error || ""}` : ""), bad.size ? "err" : "ok");
      removeTiles(done);
    }
    clearSel();
    loadFacets();
  } catch (e) { toast(`${label}失敗：${e.message}`, "err"); }
}

// ---------------------------------------------------------------- 相簿
function initAlbums() {
  F("albumNew").onclick = async () => {
    const name = prompt("新相簿的名字：")?.trim();
    if (!name) return;
    try {
      const r = await api("/api/albums", { json: { name } });
      toast(r.existed ? `已經有「${name}」這本了` : `已建立相簿「${name}」`, "ok");
      refreshSideAlbums();
      if (view === "albums" && !album) renderAlbums();
    } catch (e) { toast(`建立相簿失敗：${e.message}`, "err"); }
  };
  F("albumBack").onclick = () => { album = null; syncNavActive(); reload(); };
  F("albumRename").onclick = async () => {
    if (!album) return;
    const name = prompt("相簿改名：", album.name)?.trim();
    if (!name || name === album.name) return;
    try {
      const r = await api(`/api/albums/${album.id}`, { json: { name } });
      album = r.album;
      F("albumName").textContent = album.name;
      refreshSideAlbums();
      toast("已改名", "ok");
    } catch (e) { toast(`改名失敗：${e.message}`, "err"); }
  };
  F("albumNoteBtn").onclick = async () => {
    if (!album) return;
    const raw = prompt("相簿備註（留空可清除）：", album.note || "");
    if (raw === null) return;
    const note = raw.trim();
    if (note === (album.note || "")) return;
    try {
      const r = await api(`/api/albums/${album.id}`, { json: { note } });
      album = r.album;
      paintAlbumNote(album);
      refreshSideAlbums();
      toast(note ? "已更新備註" : "已清除備註", "ok");
    } catch (e) { toast(`更新備註失敗：${e.message}`, "err"); }
  };
  F("albumUnlink").onclick = () => deleteAlbum(false);
  F("albumNuke").onclick = () => deleteAlbum(true);
  F("albumPickCreate").onclick = () => {
    const name = F("albumPickNew").value.trim();
    if (!name) return F("albumPickNew").focus();
    addToAlbum({ name });
  };
  F("albumPickNew").addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); F("albumPickCreate").click(); } });
}

function paintAlbumNote(a) {
  const n = F("albumNote");
  if (!n) return;
  const text = a?.note || "";
  n.textContent = text;
  n.title = text;
  n.hidden = !text;
}

function openAlbum(a) {
  view = "albums";
  album = a;
  F("albumName").textContent = a.name;
  F("albumCount").textContent = `${a.count} 張`;
  paintAlbumNote(a);
  syncNavActive();
  clearSel();
  reload();
}

async function renderAlbums() {
  const my = ++reqSeq;
  const grid = F("galGrid");
  grid.hidden = false;
  F("galCullStage").hidden = true;
  grid.classList.remove("gallery");
  grid.classList.add("album-grid");
  items = []; total = 0; page = 1;
  F("galPager").hidden = true;
  F("galPageMini").hidden = true;
  grid.replaceChildren(el("div", { class: "empty-state" }, el("span", { class: "spinner" }), "載入中…"));
  try {
    const { albums } = await api("/api/albums");
    if (my !== reqSeq) return;
    F("galTotal").textContent = `相簿 ${albums.length} 本`;
    if (!albums.length) {
      grid.replaceChildren(el("div", { class: "empty-state" }, "還沒有相簿。按上面的「＋ 新相簿」，或多選圖片按「加入相簿…」。"));
      return;
    }
    grid.replaceChildren(...albums.map((a) => el("button", { class: "album-card", type: "button", "data-album": a.id, title: a.note ? `${a.name} — ${a.note}` : a.name, onclick: () => openAlbum(a) },
      a.cover ? el("img", { class: "cover", src: galleryThumbUrl(a.cover), loading: "lazy", alt: "" }) : el("span", { class: "cover none" }, "空的"),
      el("b", { translate: "no", title: a.name }, a.name),
      el("span", { class: "n" }, `${a.count} 張`),
      a.note ? el("span", { class: "muted sm", translate: "no", style: "overflow:hidden;text-overflow:ellipsis;white-space:nowrap" }, a.note) : null)));
  } catch (e) {
    if (my !== reqSeq) return;
    grid.replaceChildren(el("div", { class: "empty-state err" }, "相簿載入失敗：" + e.message, el("button", { class: "btn sm", onclick: renderAlbums }, "重試")));
  }
}

async function deleteAlbum(withImages) {
  if (!album) return;
  const a = album;
  const msg = withImages
    ? `一鍵刪除相簿「${a.name}」？\n裡面未收藏的圖會移到回收區（已加入 ★ 收藏的圖片會自動跳過保護並保留相簿）。`
    : `刪除相簿「${a.name}」？\n只拆掉這個分組，圖都留在圖庫。`;
  if (!confirm(msg)) return;
  try {
    const ids = withImages ? (await api(`/api/albums/${a.id}`)).ids : [];
    const r = await api(`/api/albums/${a.id}?images=${withImages ? "trash" : "keep"}`, { method: "DELETE" });
    if (withImages && r.trashed) {
      const bad = new Set(r.failed || []);
      const skipped = new Set(r.skipped_ids || []);
      const moved = ids.filter((id) => !bad.has(id) && !skipped.has(id));
      if (moved.length) {
        (await import("./gen.js")).forget(moved);
        showUndo(moved, "移到回收區");
      }
    }
    if (!r.album_deleted) {
      if (r.skipped > 0 && !(r.failed?.length)) {
        toast(`已移到回收區 ${r.trashed} 張；另有 ${r.skipped} 張 ★ 收藏受保護，相簿「${a.name}」已為你保留`, "ok");
      } else {
        toast(`有 ${r.failed?.length || 0} 張移不進回收區，相簿先留著：${r.error || ""}`, "err");
      }
      return reload();
    }
    toast(withImages ? `已刪除相簿「${a.name}」，${r.trashed} 張移到回收區` : `已刪除相簿「${a.name}」（圖留在圖庫）`, "ok");
    album = null;
    reload();
  } catch (e) { toast(`刪除相簿失敗：${e.message}`, "err"); }
}

let pickIds = [];
async function pickAlbum(ids) {
  pickIds = ids;
  F("albumPickTitle").textContent = `把 ${ids.length} 張加入相簿`;
  F("albumPickNew").value = "";
  const list = F("albumPickList");
  list.replaceChildren(el("div", { class: "muted sm" }, "載入中…"));
  openModal("#albumPickModal");
  try {
    const { albums } = await api("/api/albums");
    list.replaceChildren(...(albums.length
      ? albums.map((a) => el("button", { class: "akey sm", type: "button", onclick: () => addToAlbum({ id: a.id }) },
        el("span", { translate: "no" }, a.name), el("span", { class: "muted" }, `${a.count} 張`)))
      : [el("div", { class: "muted sm" }, "還沒有相簿：在下面輸入名字開一本新的。")]));
    (albums.length ? list.querySelector("button") : F("albumPickNew")).focus();
  } catch (e) { list.replaceChildren(el("div", { class: "err sm" }, "相簿載入失敗：" + e.message)); }
}

async function addToAlbum({ id, name }) {
  const ids = pickIds;
  try {
    const r = id
      ? await api(`/api/albums/${id}`, { json: { add: ids } })
      : await api("/api/albums", { json: { name, ids } });
    closeModal("#albumPickModal");
    const dup = ids.length - r.added;
    toast(`已加入「${r.album.name}」${r.added} 張` + (dup ? `（${dup} 張本來就在裡面）` : ""), "ok");
    clearSel();
    loadFacets();
  } catch (e) { toast(`加入相簿失敗：${e.message}`, "err"); }
}

// ---------------------------------------------------------------- 右欄常駐檢查器與衍生進化譜系
function currentActiveRec() {
  if (!activeId) return null;
  return items.find((x) => x.id === activeId) || (activeExtRec?.id === activeId ? activeExtRec : null);
}

function renderIns() {
  const box = F("galInspector");
  if (!box) return;
  const rec = currentActiveRec();
  renderInspector(
    box,
    {
      rec,
      full: insFull && rec && insFull.id === rec.id ? insFull : null,
      lineage: insLineage && rec ? insLineage : null,
      loading: insLoading,
      inTrash: view === "trash" || Number(rec?.deleted || 0) !== 0,
    },
    {
      onOpenLightbox: (r) => {
        const idx = items.findIndex((x) => x.id === r.id);
        if (idx >= 0) openLightbox(items, idx, true);
        else openLightboxRecord(r, [r]);
      },
      onPickAlbum: (r) => pickAlbum([r.id]),
      onToggleFav: async (r) => {
        await toggleFav(r);
        if (viewMode === "cull") renderCull();
      },
      onToggleReject: async (r) => {
        await toggleReject(r);
        if (viewMode === "cull") renderCull();
      },
      onJumpImage: jumpToLineageImage,
      onTrimDrafts: trimLineageDrafts,
      onAction: onInspectorAction,
    }
  );
}

async function selectActive(id, { force = false, skipGridSync = false } = {}) {
  if (!id) {
    activeId = null;
    activeExtRec = null;
    insFull = null;
    insLineage = null;
    insLoading = false;
    if (!skipGridSync) $$("#galGrid .g.active").forEach((n) => n.classList.remove("active"));
    renderIns();
    return;
  }
  const same = activeId === id && !force && insFull?.id === id;
  activeId = id;
  const inPage = items.find((x) => x.id === id);
  if (inPage) activeExtRec = null;
  if (!skipGridSync) {
    $$("#galGrid .g:not(.stack)").forEach((n) => n.classList.toggle("active", +n.dataset.id === id));
  }
  if (same) {
    renderIns();
    return;
  }
  const my = ++insSeq;
  insLoading = true;
  insFull = null;
  insLineage = null;
  renderIns();
  try {
    const [fullRes, linRes] = await Promise.all([
      api(`/api/image/${id}`),
      api(`/api/image/${id}/lineage`).catch(() => null),
    ]);
    if (my !== insSeq) return;
    insFull = fullRes;
    if (!inPage) activeExtRec = fullRes;
    insLineage = linRes;
    insLoading = false;
    renderIns();
  } catch {
    if (my !== insSeq) return;
    insLoading = false;
    renderIns();
  }
}

async function jumpToLineageImage(targetId) {
  const inPage = items.find((x) => x.id === targetId);
  if (inPage) {
    cullActiveId = targetId;
    await selectActive(targetId);
    if (viewMode === "cull") renderCull();
    else $(`#galGrid [data-id="${targetId}"]:not(.stack)`)?.scrollIntoView?.({ block: "nearest" });
    return;
  }
  await selectActive(targetId, { force: true });
}

async function trimLineageDrafts(draftIds) {
  if (!draftIds?.length) return;
  try {
    const r = await api("/api/images/batch", { json: { ids: draftIds, action: "reject" } });
    const bad = new Set(r.failed || []);
    const skipped = new Set(r.skipped_ids || []);
    const done = draftIds.filter((id) => !bad.has(id) && !skipped.has(id));
    for (const x of items) {
      if (done.includes(x.id)) {
        x.flag = 1;
        syncTileFlag(x);
      }
    }
    toast(`已將 ${r.count} 張草稿標記為 ✕ 待刪（保留終版）`, "ok");
    loadFacets();
    if (activeId) selectActive(activeId, { force: true });
    if (viewMode === "cull") renderCull();
  } catch (e) {
    toast(`標記草稿待刪失敗：${e.message}`, "err");
  }
}

async function onInspectorAction(act, rec, btn) {
  if (act === "copy" || act === "copyall") return copyMeta(rec, act === "copyall");
  if (act === "restore" || act === "purge") {
    if (act === "purge" && !confirm("永久刪除這張？（丟進 Windows 資源回收筒）")) return;
    try {
      await api("/api/images/batch", { json: { ids: [rec.id], action: act } });
    } catch (err) {
      return toast(err.message, "err");
    }
    toast(act === "restore" ? "已還原" : "已丟進資源回收筒", "ok");
    if (items.some((x) => x.id === rec.id)) removeTiles([rec.id]);
    if (activeId === rec.id) selectActive(null);
    loadFacets();
    return;
  }
  const { imageAction } = await import("./gen.js");
  const r = await imageAction(act, rec, btn);
  if (r === "deleted") {
    showUndo([rec.id], "移到回收區");
    if (items.some((x) => x.id === rec.id)) removeTiles([rec.id]);
    if (activeId === rec.id) selectActive(null);
    loadFacets();
  } else if (act === "fav") {
    if (rec.fav) rec.flag = 0;
    paintFav($(`#galGrid [data-id="${rec.id}"]:not(.stack)`), rec.fav);
    syncTileFlag(rec);
    renderIns();
    loadFacets();
    if (viewMode === "cull") renderCull();
  }
}

function removeTiles(ids) {
  const s = new Set(ids);
  items = items.filter((x) => !s.has(x.id));
  ids.forEach((id) => $(`#galGrid [data-id="${id}"]:not(.stack)`)?.remove());
  loadPage(page, true);
}

async function exportZip(ids) {
  toast(`打包 ${ids.length} 張中…`);
  try {
    const r = await fetch("/api/export", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ ids }) });
    if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || `HTTP ${r.status}`);
    const name = /filename=([^;]+)/.exec(r.headers.get("Content-Disposition") || "")?.[1] || "anima.zip";
    const url = URL.createObjectURL(await r.blob());
    el("a", { href: url, download: name }).click();
    setTimeout(() => URL.revokeObjectURL(url), 60000);
    toast(`已匯出 ${name}`, "ok");
  } catch (e) { toast("匯出失敗：" + e.message, "err"); }
}

async function emptyTrash() {
  if (!confirm("把回收區全部丟進 Windows 資源回收筒？\n（圖庫裡就看不到了；需要的話還能從 Windows 資源回收筒救回）")) return;
  try {
    const r = await api("/api/trash/empty", { json: {} });
    toast(`已清空回收區（${r.count} 張丟進資源回收筒）`, "ok");
    reload();
  } catch (e) { toast("清空失敗：" + e.message, "err"); }
}

// ---------------------------------------------------------------- 鍵盤
function onKey(e) {
  if (!F("lightbox").hidden) {
    if (e.defaultPrevented || typing(e) || $$(".modal:not([hidden])").length > 1) return;
    const k = e.key.toLowerCase();
    const rec = lb.list[lb.i];
    if (e.key === "ArrowLeft") step(-1);
    else if (e.key === "ArrowRight") step(1);
    else if (e.key === "Escape") closeModal("#lightbox");
    else if (k === "f" && view !== "trash") lbAct("fav");
    else if (k === "c" && !e.ctrlKey) lbAct("copy");
    else if (k === "r" && view !== "trash") lbAct("reuse");
    else if (e.key === "Delete") {
      if (view !== "trash" && rec?.fav) {
        toast(LOCK_MSG, "err");
      } else {
        lbAct(view === "trash" ? "purge" : "delete");
      }
    } else return;
    e.preventDefault();
    return;
  }
  if (app.page !== "gallery" || typing(e) || $(".modal:not([hidden]), #galImportDialog[open]")) return;
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z" && undoState) {
    e.preventDefault();
    return runUndo();
  }
  if (e.key === "/") { e.preventDefault(); F("galQ").focus(); return; }
  if (viewMode === "cull" && !(view === "albums" && !album)) {
    const handled = handleCullKey(e, { items, activeId: cullActiveId, view }, {
      onStep: stepCull,
      onToggleFav: async (rec) => { await toggleFav(rec); renderCull(); },
      onToggleReject: async (rec, { autoAdvance } = {}) => {
        const curIdx = items.findIndex((x) => x.id === rec.id);
        const ok = await toggleReject(rec);
        if (ok && autoAdvance && view !== "rejected" && curIdx >= 0 && curIdx + 1 < items.length) {
          cullActiveId = items[curIdx + 1].id;
        }
        renderCull();
      },
      onLockedReject: () => toast(LOCK_REJ_MSG, "err"),
      onOpenLightbox: (_rec, idx) => openLightbox(items, idx, true),
    });
    if (handled) return;
  }
  if ((e.key === "ArrowLeft" || e.key === "PageUp") && !e.ctrlKey && !e.altKey && page > 1) { e.preventDefault(); goPage(page - 1); }
  else if ((e.key === "ArrowRight" || e.key === "PageDown") && !e.ctrlKey && !e.altKey && page < pages()) { e.preventDefault(); goPage(page + 1); }
  else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a") { e.preventDefault(); selectAll(); }
  else if (e.key === "Escape" && (sel.size || selMode)) clearSel();
  else if (e.key === "Delete" && sel.size) batch(view === "trash" ? "purge" : "trash");
}

// ---------------------------------------------------------------- 燈箱
export function openLightbox(list, i, gal = false) { lb = { list, i, gal }; renderLb(); openModal("#lightbox"); }
export function openLightboxRecord(rec, list) { const l = list?.length ? list : [rec]; openLightbox(l, Math.max(0, l.findIndex((x) => x.id === rec.id))); }

async function step(d) {
  if (!lb.list.length) return;
  if (lb.gal && lb.list !== items) {
    const j = items.findIndex((x) => x.id === lb.list[lb.i]?.id);
    if (j >= 0) { lb.list = items; lb.i = j; }
  }
  const ni = lb.i + d;
  if (lb.gal && lb.list === items && pages() > 1 && (ni < 0 || ni >= lb.list.length)) {
    const np = ni < 0 ? (page > 1 ? page - 1 : pages()) : page < pages() ? page + 1 : 1;
    const before = items;
    await loadPage(np);
    if (items === before || !items.length) return;
    lb.list = items;
    lb.i = ni < 0 ? items.length - 1 : 0;
    return renderLb();
  }
  lb.i = (ni + lb.list.length) % lb.list.length;
  renderLb();
}

const inTrash = () => view === "trash" && app.page === "gallery";

function lbAct(act) { const b = $(`#${inTrash() ? "lbTrashActions" : "lbActions"} [data-act="${act}"]`); if (b && !b.hidden && !b.disabled) b.click(); }

function syncLbLock(rec) {
  const delBtn = $("#lbActions [data-act=delete]");
  if (!delBtn) return;
  delBtn.disabled = !!rec.fav;
  delBtn.title = rec.fav ? "★ 已收藏鎖定保護，請先取消收藏才能移到回收區" : "移到回收區（Delete）";
}

async function lbAction(e) {
  const b = e.target.closest("[data-act]");
  if (!b || b.dataset.act === "download") return;
  const rec = lb.list[lb.i];
  const act = b.dataset.act;
  if (act === "copy" || act === "copyall") return copyMeta(rec, act === "copyall");
  if (act === "restore" || act === "purge") {
    if (act === "purge" && !confirm("永久刪除這張？（丟進 Windows 資源回收筒）")) return;
    try { await api("/api/images/batch", { json: { ids: [rec.id], action: act } }); } catch (err) { return toast(err.message, "err"); }
    toast(act === "restore" ? "已還原" : "已丟進資源回收筒", "ok");
    return dropFromLb(rec);
  }
  const { imageAction } = await import("./gen.js");
  if (["reuse", "img2img", "inpaint", "upscale", "multiref", "strip", "sheet", "charsheet", "frames"].includes(act)) closeModal("#lightbox");
  if (act === "video" || act === "frames") F("lbVid").pause();
  const r = await imageAction(act, rec, b);
  if (r === "deleted") {
    showUndo([rec.id], "移到回收區");
    dropFromLb(rec);
  }
  if (act === "fav") {
    if (rec.fav) rec.flag = 0;
    paintFav($(`#galGrid [data-id="${rec.id}"]:not(.stack)`), rec.fav);
    syncTileFlag(rec);
    syncLbLock(rec);
    loadFacets();
    if (viewMode === "cull") renderCull();
  }
}

function dropFromLb(rec) {
  const own = lb.list === items;
  if (items.some((x) => x.id === rec.id)) removeTiles([rec.id]);
  lb.list = (own ? items : lb.list).filter((x) => x.id !== rec.id);
  if (own) lb.gal = false;
  loadFacets();
  if (!lb.list.length) closeModal("#lightbox"); else { lb.i = Math.min(lb.i, lb.list.length - 1); renderLb(); }
}

async function copyMeta(rec, all) {
  try {
    const full = await api(`/api/image/${rec.id}`);
    const p = full.params || {};
    const text = all ? JSON.stringify({
      prompt: full.prompt, negative: full.negative, seed: full.seed, idea: p.idea || full.idea || undefined,
      model: p.model, steps: p.steps, cfg: p.cfg, sampler: p.sampler, scheduler: p.scheduler, width: full.width, height: full.height,
      loras: p.loras, mode: full.mode, denoise: p.denoise,
    }, null, 1) : full.prompt || "";
    await copyText(text);
    toast(all ? "已複製全部參數（JSON）" : "已複製提示詞", "ok");
  } catch (e) { toast("複製失敗：" + e.message, "err"); }
}

async function renderLb() {
  const rec = lb.list[lb.i];
  const trash = inTrash();
  F("lbActions").hidden = trash;
  F("lbTrashActions").hidden = !trash;
  const vid = isVideo(rec);
  F("lbImg").hidden = vid;
  F("lbVid").hidden = !vid;
  if (vid) { F("lbImg").removeAttribute("src"); F("lbVid").src = galleryImgUrl(rec.id); F("lbVid").play().catch(() => {}); }
  else { F("lbVid").pause(); F("lbVid").removeAttribute("src"); F("lbImg").src = galleryImgUrl(rec.id); }
  F("lbImg").classList.toggle("alpha", rec.mode === "rembg");
  for (const a of IMAGE_ONLY_ACTS) $$(`#lbActions [data-act="${a}"]`).forEach((b) => (b.hidden = vid));
  for (const a of VIDEO_ONLY_ACTS) $$(`#lbActions [data-act="${a}"]`).forEach((b) => (b.hidden = !vid));
  const pos = lb.gal && lb.list === items ? `　${(page - 1) * per() + lb.i + 1} / ${total}` : lb.list.length > 1 ? `　${lb.i + 1} / ${lb.list.length}` : "";
  F("lbTitle").textContent = `${modeName[rec.mode] || rec.mode || ""}・${rec.width}×${rec.height}` + pos;
  $$("#lightbox [data-act=download]").forEach((dl) => { dl.href = galleryImgUrl(rec.id); dl.download = rec.filename; });
  $("#lbActions [data-act=fav]").textContent = rec.fav ? "★ 已收藏" : "☆ 收藏";
  syncLbLock(rec);
  const m = F("lbMeta");
  m.innerHTML = "載入中…";
  let full;
  try { full = await api(`/api/image/${rec.id}`); } catch { m.textContent = "讀不到參數"; return; }
  if (lb.list[lb.i] !== rec) return;
  const p = full.params || {};
  const kv = (k, v, raw) => (v === undefined || v === null || v === "" ? null : [el("div", { class: "k" }, k), el("div", { class: "v", translate: raw ? "no" : undefined }, String(v))]);
  m.innerHTML = "";
  m.append(...[
    kv("原始想法（AI 改寫前）", p.idea || full.idea, true),
    kv(p.pe_prompt && p.pe_prompt.trim() !== (p.prompt || "").trim() ? "提示詞（實際使用，改寫後有手動修改）" : "提示詞", full.prompt, true),
    kv("AI 改寫結果", p.pe_prompt && p.pe_prompt.trim() !== (p.prompt || "").trim() ? p.pe_prompt : null, true),
    kv("負面提示詞", full.negative, true), kv("種子", full.seed),
    kv("模型", p.model ? p.model.replace(/\.safetensors$/, "") + (p.turbo_lora ? " + " + (p.turbo_lora === true ? "Turbo LoRA" : String(p.turbo_lora).replace(/\.safetensors$/, "")) : "") : null),
    kv("取樣", p.steps ? `${p.steps} 步・CFG ${p.cfg}・${p.sampler || ""} / ${p.scheduler || ""}` : null),
    kv("進階", [p.shift && `Shift ${p.shift}`, p.vae && `VAE ${String(p.vae).replace(/\.safetensors$/, "")}`].filter(Boolean).join("・") || null),
    kv("LoRA", (p.loras || []).map((l) => `${l.name.replace(/\.safetensors$/, "")}（${l.strength}）`).join("\n")),
    kv("重繪幅度", p.denoise), kv("高解析修復", p.hires?.enabled ? `×${p.hires.scale}・幅度 ${p.hires.denoise}` : null),
    kv("構圖控制", [p.control].flat().filter(c=>c?.enabled).map(c=>`${c.type}・強度 ${c.strength}`).join(" ＋ ") || null),
    kv("花費時間", full.gen_seconds != null ? `${fmtSecs(full.gen_seconds)}（從開始畫到存進圖庫，排隊不算）` : null),
    kv("建立時間", new Date(full.created * 1000).toLocaleString(document.documentElement.lang)),
    kv("移到回收區的時間", full.trashed ? new Date(full.trashed * 1000).toLocaleString(document.documentElement.lang) : null),
    kv("檔案", `${full.subfolder ? full.subfolder + "/" : ""}${full.filename}`),
  ].filter(Boolean).flat());
}

// ---------------------------------------------------------------- A／B 比較
let cmp = { a: null, b: null, x: 50 };

function initCompare() {
  const stage = F("cmpStage");
  const setX = (clientX) => {
    const r = F("cmpA").getBoundingClientRect();
    cmp.x = Math.max(0, Math.min(100, ((clientX - r.left) / r.width) * 100));
    drawCmp();
  };
  let drag = false;
  stage.addEventListener("pointerdown", (e) => { drag = true; stage.setPointerCapture(e.pointerId); setX(e.clientX); });
  stage.addEventListener("pointermove", (e) => { if (drag || e.pointerType === "mouse") setX(e.clientX); });
  stage.addEventListener("pointerup", () => { drag = false; });
  F("cmpMode").onclick = (e) => {
    const b = e.target.closest("button"); if (!b) return;
    $$("#cmpMode button").forEach((x) => x.classList.toggle("on", x === b));
    stage.classList.toggle("side", b.dataset.m === "side");
    drawCmp();
  };
  F("cmpSwap").onclick = () => { [cmp.a, cmp.b] = [cmp.b, cmp.a]; loadCmp(); };
  document.addEventListener("keydown", (e) => {
    if (F("cmpModal").hidden) return;
    if (e.key === "ArrowLeft") cmp.x = Math.max(0, cmp.x - 2);
    else if (e.key === "ArrowRight") cmp.x = Math.min(100, cmp.x + 2);
    else if (e.key === "Escape") return closeModal("#cmpModal");
    else return;
    e.preventDefault(); drawCmp();
  });
}

export function openCompare(ids) {
  if (ids.length !== 2) return toast("比較要剛好選兩張", "err");
  cmp = { a: ids[0], b: ids[1], x: 50 };
  openModal("#cmpModal");
  loadCmp();
}

async function loadCmp() {
  F("cmpA").onload = drawCmp;
  F("cmpA").src = galleryImgUrl(cmp.a);
  F("cmpB").src = galleryImgUrl(cmp.b);
  drawCmp();
  const box = F("cmpDiff");
  box.textContent = "比對參數中…";
  try {
    const [a, b] = await Promise.all([api(`/api/image/${cmp.a}`), api(`/api/image/${cmp.b}`)]);
    const pick = (r) => ({
      提示詞: r.prompt, 負面提示詞: r.negative, 種子: r.seed, 模型: r.params?.model?.replace(/\.safetensors$/, ""),
      步數: r.params?.steps, CFG: r.params?.cfg, 取樣器: r.params?.sampler, 排程: r.params?.scheduler, 尺寸: `${r.width}×${r.height}`,
      LoRA: (r.params?.loras || []).map((l) => `${l.name.replace(/\.safetensors$/, "")} ${l.strength}`).join("、") || "（沒用）", 重繪幅度: r.params?.denoise,
    });
    const A = pick(a), B = pick(b);
    const rows = Object.keys(A).filter((k) => String(A[k] ?? "") !== String(B[k] ?? ""));
    box.innerHTML = "";
    if (!rows.length) { box.textContent = "兩張的參數完全一樣。"; return; }
    box.append(el("div", { class: "muted sm" }, `不一樣的地方（${rows.length} 項）：`));
    const t = el("div", { class: "cmp-table" });
    t.append(el("div", { class: "k" }), el("div", { class: "h" }, "A"), el("div", { class: "h" }, "B"));
    for (const k of rows) t.append(el("div", { class: "k" }, k), el("div", {}, String(A[k] ?? "—")), el("div", {}, String(B[k] ?? "—")));
    box.append(t);
  } catch (e) { box.textContent = "讀不到參數：" + e.message; }
}

function drawCmp() {
  const side = F("cmpStage").classList.contains("side");
  F("cmpBWrap").style.clipPath = side ? "" : `inset(0 0 0 ${cmp.x}%)`;
  F("cmpHandle").style.left = side ? "" : `calc(${handleLeft()}px)`;
}
function handleLeft() {
  const s = F("cmpStage").getBoundingClientRect(), r = F("cmpA").getBoundingClientRect();
  return r.left - s.left + (r.width * cmp.x) / 100;
}

// ---------------------------------------------------------------- 從圖庫挑一張／多選（給輸入圖與訓練圖用）
export async function pickFromGallery(cb, { video = false, title = "", multi = false } = {}) {
  const g = F("gpGrid");
  const bar = F("gpMultiBar");
  const countEl = F("gpMultiCount");
  const okBtn = F("gpMultiOk");
  const cancelBtn = F("gpMultiCancel");
  const picked = new Map();
  const syncMulti = () => {
    if (!bar) return;
    bar.hidden = !multi;
    if (!multi) return;
    countEl.textContent = `已選 ${picked.size} 張`;
    okBtn.disabled = picked.size === 0;
  };
  if (bar) {
    okBtn.onclick = () => {
      if (!picked.size) return;
      const list = [...picked.values()];
      closeModal("#galPicker");
      cb(list);
    };
    cancelBtn.onclick = () => closeModal("#galPicker");
  }
  syncMulti();
  g.innerHTML = "載入中…";
  F("gpTitle").textContent = title || (video === "only" ? "從圖庫選一支影片" : multi ? "從圖庫選多張" : "從圖庫選一張");
  openModal("#galPicker");
  const r = await api(`/api/gallery?limit=120${video === "only" ? "&mode=video" : ""}`);
  g.innerHTML = "";
  let n = 0;
  for (const rec of r.items) {
    const vid = isVideo(rec);
    if (vid ? !video : video === "only") continue;
    n++;
    let tile;
    const pick = () => {
      if (rec.missing) return toast("這張的檔案不見了", "err");
      if (!multi) { closeModal("#galPicker"); cb(rec); return; }
      if (picked.has(rec.id)) picked.delete(rec.id);
      else picked.set(rec.id, rec);
      const on = picked.has(rec.id);
      tile.classList.toggle("selected", on);
      tile.setAttribute("aria-pressed", String(on));
      syncMulti();
    };
    tile = el("div", {
      class: "g" + (rec.missing ? " missing" : "") + (vid ? " vid" : ""),
      tabindex: 0,
      role: "button",
      ...(multi ? { "aria-pressed": "false" } : {}),
      "aria-label": (rec.idea || rec.prompt || (vid ? "影片" : "圖片")).slice(0, 80),
      onclick: pick,
      onkeydown: (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); pick(); } },
    },
      el("img", { src: galleryThumbUrl(rec.id), loading: "lazy", alt: "" }),
      multi ? el("span", { class: "check", "aria-hidden": "true" }) : null,
      el("span", { class: "miss-tag" }, "檔案不見了"));
    g.append(tile);
  }
  if (!n) g.textContent = video === "only" ? "圖庫裡還沒有影片" : "圖庫是空的";
}
