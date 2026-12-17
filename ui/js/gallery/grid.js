// 圖庫 2.0：日期分組、等高橫向時間流寬高比、抽卡堆折疊、回收摘要格式化與滑鼠拉框多選

/**
 * 依本地日期回傳「今天」、「昨天」或「YYYY-MM-DD」。
 * @param {number} tsSec UNIX 秒數
 * @param {number} [nowMs] 基準時間（毫秒，預設 Date.now()）
 */
export function dateGroupLabel(tsSec, nowMs = Date.now()) {
  if (!Number.isFinite(tsSec) || tsSec <= 0) return "未知日期";
  const d = new Date(tsSec * 1000);
  const now = new Date(nowMs);
  const todayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const yestStart = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1).getTime();
  const targetStart = new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  if (targetStart === todayStart) return "今天";
  if (targetStart === yestStart) return "昨天";
  const yyyy = d.getFullYear();
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${yyyy}-${mm}-${dd}`;
}

/**
 * 依原圖寬高比計算橫向時間流卡片比例，限制在 [0.55, 2.1]；缺寬高時回 0.85。
 */
export function tileAspectRatio(rec) {
  const w = Number(rec?.width);
  const h = Number(rec?.height);
  if (!Number.isFinite(w) || !Number.isFinite(h) || w <= 0 || h <= 0) return 0.85;
  const r = w / h;
  return Math.max(0.55, Math.min(2.1, Math.round(r * 1000) / 1000));
}

/**
 * 依日期分組；開啟 stackOn 時，將同一天內相同 batch_id 且超過 1 張（且未展開）的項目合併為抽卡堆。
 * 跨天項目不會合併。
 */
export function groupItemsByDateAndBatch(items, { stackOn = true, expandedBatches = new Set(), nowMs = Date.now() } = {}) {
  const byDate = new Map();
  for (const rec of items || []) {
    const label = dateGroupLabel(rec.created, nowMs);
    if (!byDate.has(label)) byDate.set(label, []);
    byDate.get(label).push(rec);
  }
  const isExpanded = (bid) =>
    expandedBatches?.has ? expandedBatches.has(bid) : Array.isArray(expandedBatches) && expandedBatches.includes(bid);

  const groups = [];
  for (const [label, arr] of byDate) {
    const batchMap = new Map();
    if (stackOn) {
      for (const rec of arr) {
        const bid = typeof rec.batch_id === "string" ? rec.batch_id.trim() : "";
        if (!bid) continue;
        if (!batchMap.has(bid)) batchMap.set(bid, []);
        batchMap.get(bid).push(rec);
      }
    }
    const emitted = new Set();
    const entries = [];
    for (const rec of arr) {
      const bid = typeof rec.batch_id === "string" ? rec.batch_id.trim() : "";
      const mates = bid ? batchMap.get(bid) : null;
      if (stackOn && bid && mates && mates.length > 1 && !isExpanded(bid)) {
        if (emitted.has(bid)) continue;
        emitted.add(bid);
        entries.push({ kind: "stack", batchId: bid, cover: mates[0], members: mates });
      } else {
        entries.push({ kind: "item", rec });
      }
    }
    groups.push({ label, count: arr.length, entries });
  }
  return groups;
}

/**
 * 格式化批次移到回收區的結果提示與 toast 等級。
 * skipped > 0 且無 failed 時等級為 "ok"，而非 "err"。
 */
export function formatTrashSummary(res, label = "移到回收區") {
  const count = Number(res?.count) || 0;
  const skipped = Number(res?.skipped) || 0;
  const failedCount = Array.isArray(res?.failed) ? res.failed.length : Number(res?.failed) || 0;
  const err = res?.error ? String(res.error) : "";

  if (failedCount > 0) {
    const parts = [];
    if (count > 0) parts.push(`已${label} ${count} 張`);
    if (skipped > 0) parts.push(`自動跳過 ${skipped} 張 ★ 收藏保護`);
    parts.push(`${failedCount} 張無法${label}${err ? `：${err}` : ""}`);
    return { text: parts.join("；"), level: "err" };
  }
  if (count === 0 && skipped > 0) {
    return {
      text: `全部 ${skipped} 張皆為 ★ 收藏鎖定，已自動跳過（請先取消收藏再移到回收區）`,
      level: "ok",
    };
  }
  if (count > 0 && skipped > 0) {
    return {
      text: `已${label} ${count} 張；自動跳過 ${skipped} 張 ★ 收藏保護`,
      level: "ok",
    };
  }
  if (count > 0) {
    return { text: `已${label} ${count} 張`, level: "ok" };
  }
  return { text: `沒有可${label}的圖片`, level: "ok" };
}

/**
 * 在圖庫空白處按住左鍵拖曳繪製拉框，比對非折疊卡片 .g 的位置批次選取。
 */
export function attachMarquee(scrollEl, gridEl, callbacks = {}) {
  if (!scrollEl || !gridEl) return () => {};
  const mq = callbacks.marqueeEl || scrollEl.querySelector("#galMarquee");
  if (!mq) return () => {};

  let drag = null;

  const onDown = (e) => {
    if (e.button !== 0) return;
    if (callbacks.isEnabled && !callbacks.isEnabled()) return;
    if (e.target.closest(".g, button, a, input, select, .pager, .selbar, .cull-stage")) return;
    const r = scrollEl.getBoundingClientRect();
    drag = {
      x0: e.clientX - r.left + scrollEl.scrollLeft,
      y0: e.clientY - r.top + scrollEl.scrollTop,
      sx: e.clientX,
      sy: e.clientY,
      moved: false,
      additive: e.shiftKey || e.ctrlKey || e.metaKey,
    };
  };

  const onMove = (e) => {
    if (!drag) return;
    if (!drag.moved) {
      if (Math.hypot(e.clientX - drag.sx, e.clientY - drag.sy) < 5) return;
      drag.moved = true;
      mq.hidden = false;
      callbacks.onStart?.({ additive: drag.additive });
    }
    const r = scrollEl.getBoundingClientRect();
    const x1 = e.clientX - r.left + scrollEl.scrollLeft;
    const y1 = e.clientY - r.top + scrollEl.scrollTop;
    mq.style.left = Math.min(drag.x0, x1) + "px";
    mq.style.top = Math.min(drag.y0, y1) + "px";
    mq.style.width = Math.abs(x1 - drag.x0) + "px";
    mq.style.height = Math.abs(y1 - drag.y0) + "px";

    const mr = mq.getBoundingClientRect();
    const hitIds = [];
    for (const tile of gridEl.querySelectorAll(".g:not(.stack)")) {
      const tr = tile.getBoundingClientRect();
      const hit = !(tr.right < mr.left || tr.left > mr.right || tr.bottom < mr.top || tr.top > mr.bottom);
      if (hit) {
        const id = +tile.dataset.id;
        if (Number.isFinite(id)) hitIds.push(id);
      }
    }
    callbacks.onUpdate?.(hitIds, { additive: drag.additive || e.shiftKey });
  };

  const onUp = () => {
    if (!drag) return;
    const didDrag = drag.moved;
    drag = null;
    mq.hidden = true;
    mq.style.width = "0px";
    mq.style.height = "0px";
    callbacks.onEnd?.(didDrag);
  };

  scrollEl.addEventListener("pointerdown", onDown);
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
  window.addEventListener("pointercancel", onUp);

  return () => {
    scrollEl.removeEventListener("pointerdown", onDown);
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onUp);
    window.removeEventListener("pointercancel", onUp);
  };
}
