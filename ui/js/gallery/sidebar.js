// 圖庫 2.0 Phase 3：左欄相簿快速樹（支援 HTML5 拖曳歸檔）與一鍵清倉精靈
import { $, el, api, toast, debounce, openModal, closeModal } from "../util.js";

const VALID_CLEAN_SCOPES = new Set([
  "all_unfav",
  "older_than_days",
  "unclassified_unfav",
  "rejected",
]);

/**
 * 組裝 POST /api/gallery/clean 的請求 payload，驗證 scope 與天數範圍 [1, 3650]。
 * @param {string} scope 清理範圍
 * @param {number|string} [days=7] 天數（僅 older_than_days 使用）
 * @param {boolean} [dryRun=true] 預設先預覽不刪檔
 */
export function buildCleanPayload(scope, days = 7, dryRun = true) {
  const s = VALID_CLEAN_SCOPES.has(scope) ? scope : "all_unfav";
  const payload = { scope: s, dry_run: dryRun !== false };
  if (s === "older_than_days") {
    const empty = days === "" || days === null || days === undefined;
    const raw = empty ? 7 : Number(days);
    const clamped = Number.isFinite(raw) ? Math.max(1, Math.min(3650, Math.round(raw))) : 7;
    payload.days = clamped;
  }
  return payload;
}

/**
 * 從 DragEvent 解析拖曳中的圖庫圖片 ID 陣列。
 */
function parseDroppedIds(dt) {
  if (!dt) return [];
  const rawJson = dt.getData?.("application/x-anima-ids");
  if (rawJson) {
    try {
      const parsed = JSON.parse(rawJson);
      if (Array.isArray(parsed)) {
        return [...new Set(parsed.map(Number).filter((n) => Number.isInteger(n) && n > 0))];
      }
    } catch { /* fallback to text/plain */ }
  }
  const rawText = dt.getData?.("text/plain") || "";
  return [...new Set(rawText.split(/[,\s]+/).map(Number).filter((n) => Number.isInteger(n) && n > 0))];
}

/**
 * 渲染左欄相簿快速樹並綁定拖放歸檔（dragover / dragleave / drop）。
 */
export function renderSideAlbums(container, albums, { activeAlbumId = null, onOpenAlbum, onDropIds } = {}) {
  if (!container) return;
  const list = Array.isArray(albums) ? albums : [];
  if (!list.length) {
    container.replaceChildren(el("div", { class: "gal-side-empty" }, "還沒有相簿；可按上方「＋ 新相簿」建立。"));
    return;
  }
  const nodes = list.map((a) => {
    const btn = el(
      "button",
      {
        type: "button",
        class: "nav-item" + (activeAlbumId === a.id ? " on" : ""),
        "data-album-id": a.id,
        title: `${a.name}${a.note ? ` — ${a.note}` : ""}（可把右側圖片直接拖到這裡加入相簿）`,
        onclick: () => onOpenAlbum?.(a),
      },
      el("span", { translate: "no" }, a.name),
      el("span", { class: "cnt" }, String(a.count ?? 0))
    );

    btn.addEventListener("dragover", (e) => {
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
      btn.classList.add("drop-over");
    });
    btn.addEventListener("dragleave", () => {
      btn.classList.remove("drop-over");
    });
    btn.addEventListener("drop", async (e) => {
      e.preventDefault();
      btn.classList.remove("drop-over");
      const ids = parseDroppedIds(e.dataTransfer);
      if (ids.length) await onDropIds?.(a, ids);
    });
    return btn;
  });
  container.replaceChildren(...nodes);
}

/**
 * 綁定一鍵清倉精靈（#galCleanOpen / #galCleanModal / #galCleanScope / #galCleanDays / #galCleanRun）。
 * 開窗與變更條件即時打 dry_run: true 預覽張數，確認執行才打 dry_run: false。
 */
export function initCleanWizard({ onAfterClean } = {}) {
  const openBtn = $("#galCleanOpen");
  const modal = $("#galCleanModal");
  const scopeEl = $("#galCleanScope");
  const daysWrap = $("#galCleanDaysWrap");
  const daysEl = $("#galCleanDays");
  const previewEl = $("#galCleanPreview");
  const runBtn = $("#galCleanRun");
  if (!openBtn || !modal || !scopeEl || !previewEl || !runBtn) return;

  let previewSeq = 0;
  let running = false;

  const syncDays = () => {
    if (daysWrap) daysWrap.hidden = scopeEl.value !== "older_than_days";
  };

  const refreshPreview = async () => {
    const my = ++previewSeq;
    syncDays();
    runBtn.disabled = true;
    previewEl.textContent = "計算符合張數中…";
    try {
      const payload = buildCleanPayload(scopeEl.value, daysEl?.value, true);
      const r = await api("/api/gallery/clean", { json: payload });
      if (my !== previewSeq) return;
      const count = Number(r?.count) || 0;
      if (count > 0) {
        previewEl.textContent = `符合條件共 ${count} 張，將移到回收區（★ 收藏圖片永遠自動跳過保護）。`;
        runBtn.disabled = running;
      } else {
        previewEl.textContent = "目前沒有符合條件的圖片可清理（★ 收藏圖片永遠自動跳過保護）。";
        runBtn.disabled = true;
      }
    } catch (e) {
      if (my !== previewSeq) return;
      previewEl.textContent = `預覽失敗：${e.message}`;
      runBtn.disabled = true;
    }
  };

  const debouncedPreview = debounce(refreshPreview, 260);

  openBtn.onclick = () => {
    syncDays();
    openModal("#galCleanModal");
    refreshPreview();
  };
  scopeEl.addEventListener("change", refreshPreview);
  if (daysEl) {
    daysEl.addEventListener("input", debouncedPreview);
    daysEl.addEventListener("change", refreshPreview);
  }

  runBtn.onclick = async () => {
    if (running) return;
    running = true;
    runBtn.disabled = true;
    try {
      const payload = buildCleanPayload(scopeEl.value, daysEl?.value, false);
      const r = await api("/api/gallery/clean", { json: payload });
      closeModal("#galCleanModal");
      const movedIds = Array.isArray(r?.moved_ids) ? r.moved_ids : [];
      const failedCount = Array.isArray(r?.failed) ? r.failed.length : Number(r?.failed) || 0;
      if (failedCount > 0) {
        toast(`已清倉 ${movedIds.length} 張；另有 ${failedCount} 張移不進回收區${r?.error ? `：${r.error}` : ""}`, "err");
      } else if (movedIds.length > 0) {
        toast(`已清倉 ${movedIds.length} 張移到回收區（★ 收藏圖片已自動保護）`, "ok");
      } else {
        toast("沒有符合條件的圖片可清理", "ok");
      }
      await onAfterClean?.(movedIds, r);
    } catch (e) {
      toast(`清倉失敗：${e.message}`, "err");
      refreshPreview();
    } finally {
      running = false;
    }
  };
}
