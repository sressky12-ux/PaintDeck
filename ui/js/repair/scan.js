// 掃描目前畫面：看不清、太小、被切掉、疊在一起、跑出畫面。只看不改。
import "./layout.js";
import { ratio, over, needed } from "./color.js";
import { splitTop } from "./rules.js";

const probe = Object.assign(document.createElement("canvas"), { width: 1, height: 1 }).getContext("2d", { willReadFrequently: true });
const cache = new Map();
/** 任何 CSS 顏色寫法 → [r,g,b,a]（color-mix、oklab 也行，讓瀏覽器自己算） */
export function rgba(css) {
  let c = cache.get(css);
  if (c) return c;
  probe.clearRect(0, 0, 1, 1);
  probe.fillStyle = "#000";
  probe.fillStyle = css;
  probe.fillRect(0, 0, 1, 1);
  const d = probe.getImageData(0, 0, 1, 1).data;
  c = [d[0], d[1], d[2], d[3] / 255];
  cache.set(css, c);
  return c;
}

const visible = (el) => el.checkVisibility({ opacityProperty: true, visibilityProperty: true });
const chainOpacity = (el) => { let o = 1; for (; el; el = el.parentElement) o *= Number(getComputedStyle(el).opacity); return o; };

/** 漸層取各段平均；材質圖上面還有別層時不管它，只剩圖就回 null（底是什麼顏色說不準） */
function paintOf(style) {
  let color = rgba(style.backgroundColor);
  if (style.backgroundImage === "none") return color;
  const sizes = splitTop(style.backgroundSize), repeats = splitTop(style.backgroundRepeat);
  // 不重複又有自己尺寸的漸層是畫小圖案用的（選單箭頭、刻度線），不算底色
  const layers = splitTop(style.backgroundImage).filter((_, i) => !(repeats[i % repeats.length] === "no-repeat" && !/^(auto|cover|100%( 100%)?)$/.test(sizes[i % sizes.length]))).reverse();
  if (!layers.length) return color;
  // 停點寫死像素的是刻線、斜紋，也不算
  const known = layers.filter((l) => l.includes("gradient(") && !/\d(\.\d+)?px/.test(l));
  if (!known.length && layers.every((l) => l.includes("gradient("))) return color;
  if (!known.length && color[3] < 1) return null;
  for (const layer of known) {
    const stops = splitTop(layer.slice(layer.indexOf("(") + 1, -1)).map((s) => s.match(/(?:rgba?|color|oklab|oklch|lab|lch|hsla?)\([^)]*\)|#[0-9a-f]+/i)?.[0]).filter(Boolean).map(rgba);
    if (!stops.length) continue;
    const a = stops.reduce((n, c) => n + c[3], 0) / stops.length;
    if (!a) continue;
    // 由透明漸到深的是墊在圖上襯字用的，字落在深的那頭
    const deep = stops.reduce((x, c) => (c[3] > x[3] ? c : x));
    if (deep[3] - Math.min(...stops.map((c) => c[3])) > 0.5) { color = over(deep, color); continue; }
    const mean = [0, 1, 2].map((i) => stops.reduce((n, c) => n + c[i] * c[3], 0) / (a * stops.length));
    color = over([...mean, a], color);
  }
  return color;
}

/** el 在 (x,y) 後面的底色；null＝壓在圖片上 */
function backdrop(el, x, y, asleep) {
  let stack = [];
  if (!asleep && x >= 0 && y >= 0 && x < innerWidth && y < innerHeight) {
    const hit = document.elementsFromPoint(x, y), at = hit.indexOf(el);
    if (at < 0) return undefined;   // 這一點看不到它：被捲走或被別的東西蓋住
    stack = hit.slice(at);
  } else for (let n = el; n; n = n.parentElement) stack.push(n);
  let color = [0, 0, 0, 0];
  for (const n of stack) {
    const media = n !== el && n.matches("img, video, canvas, picture");
    const paint = media ? null : paintOf(getComputedStyle(n));
    if (!paint) return null;
    if (!paint[3]) continue;
    color = over(color, [paint[0], paint[1], paint[2], paint[3] * (asleep ? 1 : chainOpacity(n))]);
    if (color[3] > 0.985) break;
  }
  return over(color, [255, 255, 255, 1]);
}

export function selectorOf(el) {
  const parts = [];
  for (let n = el; n && parts.length < 3; n = n.parentElement) {
    if (n.id) { parts.unshift("#" + CSS.escape(n.id)); break; }
    parts.unshift(n.localName + [...n.classList].filter((c) => !/^(on|active|sel|selected|open|hover|show|tr-\w+)$/.test(c)).slice(0, 2).map((c) => "." + CSS.escape(c)).join(""));
  }
  return parts.join(" ");
}

function ownText(el) {
  if (el.matches("select")) return el.selectedOptions[0]?.text.trim() || "";
  if (el.matches("textarea, input:not([type=checkbox], [type=radio], [type=range], [type=color], [type=file], [type=hidden])")) return (el.value || el.placeholder || "").trim();
  return [...el.childNodes].filter((n) => n.nodeType === 3).map((n) => n.data).join(" ").replace(/\s+/g, " ").trim();
}

/** 字真正落在哪：文字節點的框，不是整個元素的框 */
function textRect(el) {
  const range = document.createRange();
  for (const n of el.childNodes) {
    if (n.nodeType !== 3 || !n.data.trim()) continue;
    range.selectNodeContents(n);
    const r = [...range.getClientRects()].find((r) => r.width > 1 && r.height > 1);
    if (r) return r;
  }
  return el.getBoundingClientRect();
}

/** 量一個元素：字色、底色、清楚度、字級。沒有字或看不到就回 null；
 *  asleep＝收起來的抽屜、彈窗也量（只能照外層的底色推，量不到版面） */
export function measure(el, asleep = false) {
  const text = ownText(el), shown = visible(el);
  if (!text || (!shown && !asleep)) return null;
  const box = textRect(el);
  if (shown && (box.width < 2 || box.height < 2)) return null;
  const s = getComputedStyle(el), input = el.matches("input, textarea"), empty = input && !el.value;
  const paint = empty ? getComputedStyle(el, "::placeholder") : s;
  const raw = rgba(el instanceof SVGElement ? s.fill : paint.webkitTextFillColor || paint.color);
  if (!raw[3] || s.backgroundClip === "text") return null;
  let bg;
  for (const k of [0.5, 0.2, 0.8]) {
    bg = backdrop(el, box.left + (input ? Math.min(20, box.width / 2) : box.width * k), box.top + box.height / 2, !shown);
    if (bg !== undefined) break;
  }
  if (bg === undefined) return null;
  const px = parseFloat(paint.fontSize), weight = Number(paint.fontWeight);
  const out = { el, text: [...text].slice(0, 40).join(""), px, weight, bg, raw, off: !!el.closest(":disabled, [aria-disabled=true]"), placeholder: empty, box, asleep: !shown };
  if (bg) {
    out.fg = over([raw[0], raw[1], raw[2], raw[3] * (shown ? chainOpacity(el) : Number(s.opacity) || 1) * (empty ? Number(paint.opacity) : 1)], bg);
    out.ratio = ratio(out.fg, bg);
  }
  // 灰掉的按鈕本來就要淡一點；純符號（✦ ▾）是點綴
  out.need = !/[\p{L}\p{N}]/u.test(text) ? 1.6 : out.off ? 2 : empty ? 3 : needed(px, weight);
  return out;
}

export const KINDS = { contrast: "看不清", tiny: "字太小", clip: "被切掉", overlap: "疊在一起", overflow: "跑出畫面" };
export const MIN_PX = 11;

const pause = () => new Promise((r) => setTimeout(r));
/** 掃 root 裡面看得到的東西，skip 是要跳過的容器（維修面板自己） */
export async function scan({ root = document.body, skip = "#repairBay, .rb-mark", asleep = false, alive = () => true } = {}) {
  const issues = [];
  const through = document.head.appendChild(document.createElement("style"));
  // 不收滑鼠的浮層也要算進底色；換主題的漸變、進場動畫先走完，不然量到的是中途的顏色
  through.textContent = "*,*::before,*::after{pointer-events:auto!important;transition:none!important}";
  for (const a of document.getAnimations()) if (Number.isFinite(a.effect?.getComputedTiming().endTime)) a.finish();
  try {
    let t = performance.now();
    for (const el of root.querySelectorAll("*")) {
      if (performance.now() - t > 24) { await pause(); if (!alive()) return issues; t = performance.now(); }
      if (el.closest(skip) || el.matches("script, style, option, optgroup, noscript")) continue;
      const m = measure(el, asleep);
      if (!m) continue;
      if (m.bg && m.ratio < m.need) issues.push({ ...m, kind: "contrast", selector: selectorOf(el) });
      if (m.px < MIN_PX - 0.6) issues.push({ ...m, kind: "tiny", selector: selectorOf(el) });
    }
  } finally { through.remove(); }
  for (const d of globalThis.__uiAuditDetect(root)) {
    // 下拉選單裡的模型名、檔名本來就長，點開看得到全名
    if (d.el.closest(skip) || (d.kind === "clip" && d.el.matches("select"))) continue;
    issues.push({ ...d, el: d.el, selector: selectorOf(d.el), box: d.el.getBoundingClientRect() });
  }
  return issues;
}
