// 零彈窗鍵盤挑片台＋膠捲縮圖條＋一鍵結算待刪
import { el, galleryImgUrl, galleryThumbUrl, isVideo, modeName } from "../util.js";

/**
 * 挑片台鍵盤處理（純函式，方便單元測試）。
 * 處理 ArrowLeft、ArrowRight、F、X、Space，全程零 confirm()。
 * @returns {boolean} 是否已處理該按鍵
 */
export function handleCullKey(e, state, handlers = {}) {
  const list = state?.items || [];
  if (!list.length) return false;
  if (e.ctrlKey || e.metaKey || e.altKey) return false;

  let idx = list.findIndex((x) => x.id === state.activeId);
  if (idx < 0) idx = 0;
  const cur = list[idx];
  const key = e.key || "";
  const lower = key.toLowerCase();

  if (key === "ArrowLeft") {
    e.preventDefault?.();
    handlers.onStep?.(-1);
    return true;
  }
  if (key === "ArrowRight") {
    e.preventDefault?.();
    handlers.onStep?.(1);
    return true;
  }
  if (lower === "f" && state.view !== "trash") {
    e.preventDefault?.();
    handlers.onToggleFav?.(cur);
    return true;
  }
  if (lower === "x" && state.view !== "trash") {
    e.preventDefault?.();
    if (cur.fav) {
      handlers.onLockedReject?.(cur);
    } else {
      handlers.onToggleReject?.(cur, { autoAdvance: !cur.flag });
    }
    return true;
  }
  if (key === " ") {
    e.preventDefault?.();
    handlers.onOpenLightbox?.(cur, idx);
    return true;
  }
  return false;
}

/**
 * 渲染零彈窗挑片台（居中大圖／影片＋狀態徽章＋操作條＋底部膠捲縮圖條）。
 */
export function renderCullView(container, state, handlers = {}) {
  if (!container) return;
  const list = state?.items || [];
  if (!list.length) {
    container.replaceChildren(el("div", { class: "empty-state" }, "目前這個篩選沒有可挑片的圖片。"));
    return;
  }

  let idx = list.findIndex((x) => x.id === state.activeId);
  if (idx < 0) idx = 0;
  const cur = list[idx];
  const inTrash = state.view === "trash";
  const rejCount = Number(state.rejectedTotal) || 0;
  const vid = isVideo(cur);

  const statusPill = inTrash
    ? el("span", { class: "cull-pill rej" }, "回收區")
    : cur.fav
      ? el("span", { class: "cull-pill star" }, "★ 收藏鎖定")
      : cur.flag
        ? el("span", { class: "cull-pill rej" }, "✕ 待刪標記")
        : el("span", { class: "cull-pill" }, "未標記");

  const posLabel =
    state.total && state.total > list.length
      ? `${idx + 1} / ${list.length}（第 ${state.page || 1} 頁，共 ${state.total} 張）`
      : `${idx + 1} / ${list.length}`;

  const media = vid
    ? el("video", {
        class: "cull-media",
        src: galleryImgUrl(cur.id),
        controls: true,
        loop: true,
        playsinline: true,
      })
    : el("img", {
        class: "cull-media" + (cur.mode === "rembg" ? " alpha" : ""),
        src: galleryImgUrl(cur.id),
        alt: `#${cur.id}`,
      });

  const mainBox = el(
    "div",
    { class: "cull-main" + (cur.flag ? " is-rej" : "") },
    el(
      "div",
      { class: "cull-status" },
      el("span", { class: "cull-pill" }, `${posLabel} · #${cur.id}`),
      statusPill,
      cur.mode ? el("span", { class: "cull-pill dim" }, modeName[cur.mode] || cur.mode) : null
    ),
    media,
    cur.idea || cur.prompt
      ? el("div", { class: "cull-cap", translate: "no" }, (cur.idea || cur.prompt || "").slice(0, 140))
      : null
  );

  const barButtons = [
    el("button", { type: "button", class: "akey sm", "data-cull": "prev", onclick: () => handlers.onStep?.(-1) }, "← 上一張"),
  ];

  if (!inTrash) {
    barButtons.push(
      el(
        "button",
        {
          type: "button",
          class: "akey sm" + (cur.fav ? " go" : ""),
          "data-cull": "fav",
          onclick: () => handlers.onToggleFav?.(cur),
        },
        cur.fav ? "F ★ 已鎖定留用" : "F 留用鎖定"
      ),
      el(
        "button",
        {
          type: "button",
          class: "akey sm" + (cur.flag ? " warn" : ""),
          "data-cull": "reject",
          disabled: !!cur.fav,
          title: cur.fav ? "★ 已收藏鎖定保護，請先按 F 取消收藏" : "零彈窗切換待刪標記（按 X）",
          onclick: () => {
            if (cur.fav) handlers.onLockedReject?.(cur);
            else handlers.onToggleReject?.(cur, { autoAdvance: !cur.flag });
          },
        },
        cur.flag ? "X 取消待刪" : "X 標待刪"
      )
    );
  }

  barButtons.push(
    el(
      "button",
      {
        type: "button",
        class: "akey sm",
        "data-cull": "lightbox",
        onclick: () => handlers.onOpenLightbox?.(cur, idx),
      },
      "Space 燈箱詳情"
    ),
    el("button", { type: "button", class: "akey sm", "data-cull": "next", onclick: () => handlers.onStep?.(1) }, "下一張 →")
  );

  if (!inTrash) {
    barButtons.push(
      el(
        "button",
        {
          type: "button",
          class: "akey sm warn",
          "data-cull": "settle",
          disabled: rejCount <= 0,
          onclick: () => handlers.onSettleRejected?.(),
        },
        `結算待刪進回收區 (${rejCount})`
      )
    );
  }

  const bar = el("div", { class: "cull-bar" }, ...barButtons);

  let activeThumb = null;
  const strip = el(
    "div",
    { class: "cull-strip", role: "listbox", "aria-label": "膠捲縮圖條" },
    ...list.map((it) => {
      const isCur = it.id === cur.id;
      const thumb = el(
        "button",
        {
          type: "button",
          class: "cull-thumb" + (isCur ? " on" : "") + (it.flag ? " rejected" : "") + (it.fav ? " fav" : ""),
          "data-id": it.id,
          "aria-selected": String(isCur),
          onclick: () => handlers.onSelect?.(it.id),
        },
        el("img", { src: galleryThumbUrl(it.id), loading: "lazy", alt: `#${it.id}` }),
        it.fav ? el("span", { class: "cull-mini-star", "aria-hidden": "true" }, "★") : null,
        it.flag ? el("span", { class: "cull-mini-rej", "aria-hidden": "true" }, "✕") : null
      );
      if (isCur) activeThumb = thumb;
      return thumb;
    })
  );

  container.replaceChildren(mainBox, bar, strip);
  activeThumb?.scrollIntoView?.({ block: "nearest", inline: "center" });
}
