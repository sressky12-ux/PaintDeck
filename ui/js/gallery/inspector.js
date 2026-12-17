// 圖庫 2.0 Phase 3：右欄常駐檢查器、三組動作按鈕與衍生進化譜系
import { el, galleryImgUrl, galleryThumbUrl, isVideo, modeName } from "../util.js";

/**
 * 給定 lineage.chain，回傳所有「非最後一筆（非終版）且 deleted === 0 且 !fav 且 !flag」的節點 id 陣列。
 * 供「留終版、草稿標待刪」使用與單元測試。
 * @param {Array<object>} chain
 * @returns {number[]}
 */
export function draftIdsForTrim(chain) {
  if (!Array.isArray(chain) || chain.length <= 1) return [];
  const out = [];
  for (let i = 0; i < chain.length - 1; i++) {
    const node = chain[i];
    if (!node) continue;
    if (Number(node.deleted || 0) !== 0) continue;
    if (node.fav) continue;
    if (node.flag) continue;
    const id = Number(node.id);
    if (Number.isInteger(id) && id > 0) out.push(id);
  }
  return out;
}

function shortModel(name) {
  return String(name || "").replace(/\.safetensors$/i, "").replace(/^.*[\\/]/, "");
}

function kvRow(label, value, raw = false) {
  if (value === undefined || value === null || value === "") return null;
  return el(
    "div",
    { class: "ins-kv-row" },
    el("div", { class: "k" }, label),
    el("div", { class: "v", translate: raw ? "no" : undefined }, String(value))
  );
}

/**
 * 渲染右欄常駐檢查器。
 */
export function renderInspector(container, state = {}, handlers = {}) {
  if (!container) return;
  const { rec, full, lineage, loading, inTrash } = state;
  if (!rec) {
    container.replaceChildren(
      el(
        "div",
        { class: "ins-empty" },
        "點選任一張圖片即可在這裡查看參數、進化譜系與快捷操作；雙擊開全螢幕大圖。"
      )
    );
    return;
  }

  const vid = isVideo(rec);
  const badge = inTrash
    ? el("span", { class: "ins-badge rej" }, "回收區")
    : rec.fav
      ? el("span", { class: "ins-badge locked" }, "★ 已鎖定防誤刪")
      : rec.flag
        ? el("span", { class: "ins-badge rej" }, "✕ 待刪")
        : el("span", { class: "ins-badge free" }, "未標記");

  const head = el(
    "div",
    { class: "ins-head" },
    el("span", { class: "ins-id" }, `#${rec.id} · ${modeName[rec.mode] || rec.mode || "圖片"}`),
    badge
  );

  const previewMedia = vid
    ? el("video", {
        src: galleryImgUrl(rec.id),
        poster: galleryThumbUrl(rec.id),
        muted: true,
        loop: true,
        playsinline: true,
      })
    : el("img", {
        src: galleryThumbUrl(rec.id),
        alt: `#${rec.id}`,
        class: rec.mode === "rembg" ? "alpha" : "",
      });

  const preview = el(
    "button",
    {
      type: "button",
      class: "ins-preview",
      title: "點一下開全螢幕大圖",
      onclick: () => handlers.onOpenLightbox?.(rec),
    },
    previewMedia
  );

  const src = full || rec;
  const p = src.params || {};
  const lorasTxt = Array.isArray(p.loras) && p.loras.length
    ? p.loras.map((l) => `${shortModel(l.name)}（${l.strength}）`).join("、")
    : null;
  const dimTxt = src.width && src.height ? `${src.width}×${src.height}` : null;
  const timeTxt = src.created
    ? new Date(src.created * 1000).toLocaleString(document.documentElement?.lang || "zh-TW")
    : null;

  const kvBox = el(
    "div",
    { class: "ins-kv" },
    ...(loading && !full
      ? [el("div", { class: "muted sm" }, "載入詳細參數中…")]
      : [
          kvRow("提示詞", src.prompt, true),
          kvRow("原始想法", p.idea || src.idea, true),
          kvRow("模型", p.model ? shortModel(p.model) : null),
          kvRow("LoRA", lorasTxt),
          kvRow("種子", src.seed),
          kvRow("尺寸", dimTxt),
          kvRow("建立時間", timeTxt),
        ].filter(Boolean))
  );

  let lineageBox = null;
  const chain = Array.isArray(lineage?.chain) ? lineage.chain : [];
  if (chain.length > 1) {
    const trimIds = draftIdsForTrim(chain);
    lineageBox = el(
      "div",
      { class: "ins-lineage" },
      el(
        "div",
        { class: "ins-lineage-head" },
        el("span", {}, `衍生進化譜系（${chain.length} 步）`),
        el("span", { class: "muted sm" }, `源頭 #${lineage.root_id ?? chain[0].id}`)
      ),
      ...chain.map((step, i) => {
        const isCur = step.id === rec.id;
        const st = step.deleted ? "已回收" : step.fav ? "★" : step.flag ? "✕" : "";
        return el(
          "button",
          {
            type: "button",
            class: "lin-step" + (isCur ? " cur" : "") + (step.deleted ? " is-del" : ""),
            onclick: () => handlers.onJumpImage?.(step.id),
          },
          el("span", {}, `${i + 1}. #${step.id} ${modeName[step.mode] || step.mode || ""}`),
          st ? el("span", { class: "lin-st" }, st) : null
        );
      }),
      !inTrash && trimIds.length > 0
        ? el(
            "button",
            {
              type: "button",
              class: "akey sm warn",
              title: "把譜系中非終版且未收藏的草稿一次標記為 ✕ 待刪",
              onclick: () => handlers.onTrimDrafts?.(trimIds),
            },
            `留終版、草稿標待刪 (${trimIds.length})`
          )
        : null
    );
  }

  const mkBtn = (label, act, opts = {}) =>
    el(
      "button",
      {
        type: "button",
        class: "akey sm" + (opts.cls ? ` ${opts.cls}` : ""),
        "data-ins-act": act,
        disabled: !!opts.disabled,
        title: opts.title,
        onclick: (e) => {
          if (opts.onclick) opts.onclick(e.currentTarget);
          else handlers.onAction?.(act, rec, e.currentTarget);
        },
      },
      label
    );

  const mkGroup = (title, buttons) =>
    el(
      "div",
      { class: "ins-group" },
      el("div", { class: "ins-group-title" }, title),
      el("div", { class: "ins-group-row" }, ...buttons.filter(Boolean))
    );

  const dlLink = el(
    "a",
    {
      class: "akey sm",
      href: galleryImgUrl(rec.id),
      download: rec.filename || `image_${rec.id}`,
    },
    "下載"
  );

  const groups = inTrash
    ? [
        mkGroup("回收區操作", [
          mkBtn("還原", "restore", { cls: "go" }),
          mkBtn("複製提示詞", "copy"),
          dlLink,
          mkBtn("永久刪除", "purge", { cls: "warn" }),
        ]),
      ]
    : [
        mkGroup("繼續創作", [
          mkBtn("重用參數", "reuse"),
          !vid ? mkBtn("圖生圖", "img2img") : null,
          !vid ? mkBtn("局部重繪", "inpaint") : null,
          !vid ? mkBtn("放大", "upscale") : null,
          !vid ? mkBtn("動起來", "video", { cls: "go" }) : mkBtn("拆幀修片", "frames", { cls: "go" }),
          mkBtn("更多…", "more", {
            title: "開燈箱查看全部進階玩法",
            onclick: () => handlers.onOpenLightbox?.(rec),
          }),
        ]),
        mkGroup("歸檔與資產", [
          mkBtn("加入相簿", "album", { onclick: () => handlers.onPickAlbum?.(rec) }),
          mkBtn("存提示詞庫", "lib"),
          mkBtn("存成資產", "asset"),
          mkBtn("存 LoRA 組合", "loragroup"),
          !vid ? mkBtn("設 LoRA 預覽", "lorapreview") : null,
        ]),
        mkGroup("保護與輸出", [
          mkBtn(rec.fav ? "★ 取消收藏" : "☆ 收藏", "fav", {
            cls: rec.fav ? "go" : "",
            onclick: () => handlers.onToggleFav?.(rec),
          }),
          mkBtn(rec.flag ? "✕ 取消待刪" : "✕ 標待刪", "reject", {
            cls: rec.flag ? "warn" : "",
            disabled: !!rec.fav,
            title: rec.fav ? "★ 已收藏鎖定保護，請先取消收藏才能標記待刪" : "零彈窗切換待刪標記",
            onclick: () => handlers.onToggleReject?.(rec),
          }),
          mkBtn("複製提示詞", "copy"),
          mkBtn("複製全參", "copyall"),
          dlLink,
          mkBtn("移到回收區", "delete", {
            cls: "warn",
            disabled: !!rec.fav,
            title: rec.fav ? "★ 已收藏鎖定保護，請先取消收藏才能移到回收區" : "移到回收區（15 秒內可撤銷）",
          }),
        ]),
      ];

  container.replaceChildren(...[head, preview, kvBox, lineageBox, ...groups].filter(Boolean));
}
