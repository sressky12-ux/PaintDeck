// 看不看得清的計算（WCAG 對比度）。顏色都是 [r,g,b,a]，rgb 0～255、a 0～1
const linear = (v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
export const luminance = ([r, g, b]) => 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);

/** 對比度 1～21，愈大愈清楚 */
export function ratio(a, b) {
  const x = luminance(a), y = luminance(b);
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

/** 把半透明的 top 疊到 under 上 */
export function over(top, under) {
  const a = top[3] + under[3] * (1 - top[3]);
  if (!a) return [0, 0, 0, 0];
  const mix = (i) => (top[i] * top[3] + under[i] * under[3] * (1 - top[3])) / a;
  return [mix(0), mix(1), mix(2), a];
}

export const hex = (c) => "#" + c.slice(0, 3).map((v) => Math.round(Math.min(255, Math.max(0, v))).toString(16).padStart(2, "0")).join("");
export function fromHex(s) {
  const n = parseInt(s.slice(1), 16);
  return [n >> 16, (n >> 8) & 255, n & 255, 1];
}

/** 往黑或往白調（t：-1 全黑～0 原色～1 全白），色調留著 */
export function shade(c, t) {
  const to = t < 0 ? 0 : 255, k = Math.abs(t);
  return [0, 1, 2].map((i) => c[i] + (to - c[i]) * k).concat(1);
}

/** 這種大小的字至少要多清楚：大字 3，一般 4.5 */
export const needed = (px, weight) => (px >= 24 || (px >= 18.66 && weight >= 700) ? 3 : 4.5);

/** 動最少就看得清的顏色：往黑、往白各找一個，挑離原色近的 */
export function suggest(fg, bg, target = 4.5) {
  if (ratio(fg, bg) >= target) return fg.slice(0, 3).concat(1);
  let best = null;
  for (const dir of [-1, 1]) {
    for (let k = 0.02; k <= 1.0001; k += 0.02) {
      const c = shade(fg, dir * Math.min(1, k));
      if (ratio(c, bg) >= target + 0.1) { if (!best || k < best.k) best = { k, c }; break; }
    }
  }
  return best?.c ?? (ratio([0, 0, 0], bg) > ratio([255, 255, 255], bg) ? [0, 0, 0, 1] : [255, 255, 255, 1]);
}
