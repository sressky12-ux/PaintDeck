// 維修空間的試調：存在這台電腦的瀏覽器，開繪匣時套回來。正式改進 CSS 之後就能拿掉
import { store } from "../util.js";
import { splitTop } from "./rules.js";

const KEY = "repairPatches";
export const list = () => store.get(KEY, []);
export function save(patches) { store.set(KEY, patches); apply(); }

/** 每個選擇器都限定在那個主題裡面；偽元素要留在最後 */
export function scoped(selector, theme) {
  return splitTop(selector).map((s) => {
    const at = s.indexOf("::"), end = at < 0 ? s.length : at;
    return `${s.slice(0, end)}:where(html[data-aw="${theme}"] *)${s.slice(end)}`;
  }).join(", ");
}

export function cssOf({ selector, theme, color, size }) {
  const body = [color && `color:${color}!important;-webkit-text-fill-color:${color}!important`, size && `font-size:${size}px!important`].filter(Boolean).join(";");
  return body ? `${scoped(selector, theme)}{${body}}` : "";
}

function sheet(id) {
  let s = document.getElementById(id);
  if (!s) { s = document.createElement("style"); s.id = id; s.dataset.repair = "1"; document.head.append(s); }
  return s;
}
export function apply() {
  const patches = list();
  if (patches.length || document.getElementById("rbPatches")) sheet("rbPatches").textContent = patches.map(cssOf).join("\n");
}
/** 還沒存的那一筆，拉滑桿時即時看 */
export function trial(patch) { sheet("rbTrial").textContent = patch ? cssOf(patch) : ""; }
