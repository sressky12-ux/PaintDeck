// 找出一個字的顏色（或字級）是哪條 CSS 決定的，含檔名、行號、用到的變數

/** 逗號切開（括號裡的不算） */
export function splitTop(s) {
  const out = [];
  let depth = 0, from = 0;
  for (let i = 0; i < s.length; i++) {
    if (s[i] === "(" || s[i] === "[") depth++;
    else if (s[i] === ")" || s[i] === "]") depth--;
    else if (s[i] === "," && !depth) { out.push(s.slice(from, i).trim()); from = i + 1; }
  }
  return [...out, s.slice(from).trim()].filter(Boolean);
}

/** 選擇器的權重 [id, class, 標籤]。:where 不算，:is／:not／:has 取裡面最重的 */
export function weigh(sel) {
  const w = [0, 0, 0];
  const add = (v) => v.forEach((n, i) => { w[i] += n; });
  let s = sel, m;
  while ((m = /:(where|is|not|has|nth-child|nth-last-child)\(/.exec(s))) {
    let end = m.index + m[0].length, depth = 1;
    for (; depth && end < s.length; end++) { if (s[end] === "(") depth++; else if (s[end] === ")") depth--; }
    const inside = s.slice(m.index + m[0].length, end - 1);
    if (m[1].startsWith("nth")) w[1]++;
    else if (m[1] !== "where") add(splitTop(inside).map(weigh).sort(heavier).at(-1) ?? [0, 0, 0]);
    s = s.slice(0, m.index) + " " + s.slice(end);
  }
  s = s.replace(/\[[^\]]*\]/g, () => (w[1]++, ""));
  s = s.replace(/::[\w-]+/g, () => (w[2]++, ""));
  s = s.replace(/#(?:\\.|[\w-])+/g, () => (w[0]++, ""));
  s = s.replace(/[.:](?:\\.|[\w-])+(?:\([^)]*\))?/g, () => (w[1]++, ""));
  w[2] += (s.match(/[a-z][\w-]*/gi) ?? []).length;
  return w;
}
export const heavier = (a, b) => a[0] - b[0] || a[1] - b[1] || a[2] - b[2];

let table = null;
const files = new Map();
export function forget() { table = null; files.clear(); }

function collect() {
  if (table) return table;
  table = [];
  const walk = (rules, sheet) => {
    for (const r of rules) {
      if (r instanceof CSSStyleRule) {
        const color = r.style.getPropertyValue("color") || r.style.getPropertyValue("-webkit-text-fill-color") || r.style.getPropertyValue("fill");
        const size = r.style.getPropertyValue("font-size") || (r.style.cssText.match(/\bfont:[^;]*/) ?? [""])[0];
        if (color || size) table.push({ r, sheet, color, size, n: table.length });
      } else if (r instanceof CSSMediaRule ? matchMedia(r.conditionText).matches : r.cssRules) walk(r.cssRules, sheet);
    }
  };
  for (const sheet of document.styleSheets) {
    if (sheet.ownerNode?.dataset?.repair) continue;
    try { walk(sheet.cssRules, sheet); } catch { /* 別的來源的樣式表讀不到 */ }
  }
  return table;
}

function winner(el, prop, pseudo) {
  let best = null;
  for (const row of collect()) {
    if (!row[prop]) continue;
    for (const part of splitTop(row.r.selectorText)) {
      const i = part.indexOf("::");
      if (pseudo ? !part.endsWith(pseudo) : i >= 0) continue;
      const plain = i >= 0 ? part.slice(0, i) || "*" : part;
      try { if (!el.matches(plain)) continue; } catch { continue; }
      const strong = /!important/.test(row.r.style.cssText.match(prop === "color" ? /(?:^|[; ])color:[^;]*/ : /font(?:-size)?:[^;]*/)?.[0] ?? "") ? 1 : 0;
      const w = [strong, ...weigh(part)];
      const cmp = best ? w[0] - best.w[0] || heavier(w.slice(1), best.w.slice(1)) : 1;
      if (cmp >= 0) best = { ...row, w, part };
    }
  }
  return best;
}

const squash = (s) => s.replace(/\s+/g, " ").replace(/\s*([>+~,(){}:])\s*/g, "$1").replace(/["']/g, "").trim();
async function lineOf(row, prop) {
  const href = row.sheet.href;
  if (!href) return null;
  if (!files.has(href)) files.set(href, fetch(href).then((r) => r.text()).then((t) => t.replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, " "))).catch(() => ""));
  const text = await files.get(href), want = squash(row.r.selectorText);
  let found = null;
  for (const m of text.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (squash(m[1]) !== want) continue;
    const from = m.index + m[1].length - m[1].trimStart().length;
    const line = text.slice(0, from).split("\n").length;
    if (prop === "color" ? /(^|[;\s])(color|fill|-webkit-text-fill-color)\s*:/.test(m[2]) : /font/.test(m[2])) return line;
    found ??= line;
  }
  return found;
}

/** 決定 el 字色（prop=color）或字級（prop=size）的規則；自己沒有就往上找是跟誰繼承的 */
export async function blame(el, prop = "color", pseudo = "") {
  for (let n = el; n; n = n.parentElement) {
    const css = prop === "color" ? "color" : "fontSize";
    if (n.style?.[css]) return { file: "寫在元素上（style）", line: null, selector: "", value: n.style[css], inherited: n !== el };
    const row = winner(n, prop, n === el ? pseudo : "") ?? (n === el && pseudo ? winner(n, prop, "") : null);
    if (!row || /inherit/.test(row[prop])) continue;
    return { file: row.sheet.href ? "ui" + new URL(row.sheet.href).pathname.replace(/^\/static[^/]*/, "") : "index.html <style>", line: await lineOf(row, prop),
      selector: row.r.selectorText, part: row.part, value: row[prop], inherited: n !== el };
  }
  return null;
}
