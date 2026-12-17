// 抽卡堆並排挑贏家浮層（留 1 張 ★ 鎖定、同批其餘未收藏圖標 ✕ 待刪）
import { $, el, openModal, closeModal, galleryImgUrl, galleryThumbUrl, isVideo } from "../util.js";

/**
 * 開啟 #galSurveyModal 並排呈現同批抽卡成員。
 * @param {Array<object>} members 同批圖片紀錄
 * @param {{ onPickWinner?: Function, onExpand?: Function }} handlers
 */
export function openSurvey(members, { onPickWinner, onExpand } = {}) {
  const modal = $("#galSurveyModal");
  const grid = $("#galSurveyGrid");
  const title = $("#galSurveyTitle");
  const expandBtn = $("#galSurveyExpand");
  if (!modal || !grid || !members?.length) return;

  if (title) title.textContent = `抽卡堆並排挑贏家（同批 ${members.length} 張）`;
  grid.className = "survey-grid " + (members.length <= 4 ? "cols-2" : "cols-3");

  if (expandBtn) {
    expandBtn.onclick = () => {
      closeModal("#galSurveyModal");
      onExpand?.(members);
    };
  }

  const cards = members.map((m) => {
    const vid = isVideo(m);
    const othersCount = members.filter((x) => x.id !== m.id && !x.fav).length;
    const statusText = m.fav ? "★ 已收藏鎖定" : m.flag ? "✕ 待刪標記" : "未標記";
    const statusCls = m.fav ? "cull-pill star" : m.flag ? "cull-pill rej" : "cull-pill";
    const media = vid
      ? el("video", { src: galleryImgUrl(m.id), poster: galleryThumbUrl(m.id), muted: true, loop: true, playsinline: true, controls: true })
      : el("img", { src: galleryImgUrl(m.id), alt: `#${m.id}`, loading: "eager" });

    const pickLabel = othersCount
      ? `★ 就留這張（其餘 ${othersCount} 張標待刪）`
      : "★ 就留這張（加星鎖定）";

    return el(
      "div",
      { class: "survey-card" + (m.fav ? " is-fav" : "") + (m.flag ? " is-rej" : "") },
      el("div", { class: "survey-media" }, media),
      el(
        "div",
        { class: "survey-meta" },
        el("span", { class: "survey-id" }, `#${m.id} · 種子 ${m.seed ?? "—"}`),
        el("span", { class: statusCls }, statusText)
      ),
      el(
        "button",
        {
          type: "button",
          class: "akey sm go survey-pick",
          onclick: async () => {
            closeModal("#galSurveyModal");
            await onPickWinner?.(m, members);
          },
        },
        pickLabel
      )
    );
  });

  grid.replaceChildren(...cards);
  openModal("#galSurveyModal");
}
