// 維修空間：掃出看不清、太小、切掉、重疊的字，點了跳過去，當場調到看得清，再把清單交給 AI 改進程式
import { app } from "../state.js";
import { el, toast, copyText } from "../util.js";
import { scan, measure, selectorOf, KINDS } from "./scan.js";
import { blame, forget } from "./rules.js";
import { ratio, hex, fromHex, shade, suggest, over } from "./color.js";
import * as patches from "./patches.js";

const root = document.documentElement;
const THEME = { graphite: "深色", silver: "淺色" };
const LIMIT = 200;
let bay = null, groups = [], filter = "all", picked = null, run = 0, mark = null, aim = null, frame = 0;

const $ = (sel) => bay.querySelector(sel);
const theme = () => root.dataset.aw;
const pageName = (p) => document.querySelector(`#tabs [data-page="${p}"] .sn-name`)?.textContent.trim() || p || "共用外框";
const where = (g) => `${g.page ? pageName(g.page) : "共用外框"}・${THEME[g.theme]}`;
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

function setTheme(aw) {
  const want = aw === "graphite" ? "dark" : "light";
  if (theme() !== aw) root.setAttribute("data-theme", want);
  // aw-theme.js 用 MutationObserver 換 data-aw，晚一拍；這裡先換好，馬上量才準
  root.dataset.aw = aw;
}

// ---------------------------------------------------------------- 掃描
async function group(issues, page) {
  for (const it of issues) {
    const prop = it.kind === "contrast" ? "color" : it.kind === "tiny" ? "size" : null;
    const rule = prop ? await blame(it.el, prop, it.placeholder ? "::placeholder" : "") : null;
    const key = [it.kind, theme(), rule ? `${rule.file}|${rule.line}|${rule.part}` : it.selector].join("|");
    const g = groups.find((x) => x.key === key);
    if (!g) groups.push({ ...it, key, page, theme: theme(), rule, count: 1 });
    else {
      g.count++;
      if ((it.asleep ? 100 : 0) + (it.ratio ?? 0) < (g.asleep ? 100 : 0) + (g.ratio ?? 0)) Object.assign(g, it, { page });   // 留看得到、最不清楚的那個當代表
    }
  }
}

const badness = (g) => (g.asleep ? 50 : 0) + ({ contrast: 0, overlap: 10, clip: 12, overflow: 14, tiny: 20 }[g.kind]) + (g.ratio ?? 0);
const pageRoot = () => document.getElementById("page-" + app.page);

async function scanPage(id) {
  const alive = () => id === run;
  await group(await scan({ root: pageRoot(), asleep: true, alive }), app.page);
}
async function scanShell(id) {
  await group((await scan({ asleep: true, skip: "#repairBay, .rb-mark, main.page", alive: () => id === run })), "");
}

async function start(all) {
  const id = ++run, from = { page: app.page, attr: root.getAttribute("data-theme"), aw: theme() };
  choose(null); stopAim(); forget();
  groups = [];
  const pages = all ? [...document.querySelectorAll("#tabs button[data-page]:not(:disabled):not([hidden])")].map((b) => b.dataset.page) : [app.page];
  const themes = all ? [from.aw, from.aw === "graphite" ? "silver" : "graphite"] : [from.aw];
  busy(true);
  try {
    let n = 0;
    for (const t of themes) {
      setTheme(t);
      await wait(60);
      if (id !== run) return;
      await scanShell(id);
      for (const p of pages) {
        if (id !== run) return;
        progress(`${THEME[t]}・${pageName(p)}`, n++ / (pages.length * themes.length));
        if (all) { app.showPage(p); await wait(700); }   // 等那一頁的清單、圖片長出來
        await scanPage(id);
        render();
      }
    }
    progress(groups.length ? `掃完，${groups.length} 種問題` : "掃完，沒有問題", 1);
  } catch (e) {
    console.error("維修空間掃描中斷", e);
    toast("掃描中斷：" + e.message, true);
  } finally {
    if (all) {
      if (from.attr === null) root.removeAttribute("data-theme"); else root.setAttribute("data-theme", from.attr);
      root.dataset.aw = from.aw;
      if (app.page !== from.page) app.showPage(from.page);
    }
    if (id === run) { busy(false); render(); }
  }
}

function busy(on) {
  $("#rbStop").hidden = !on;
  for (const b of bay.querySelectorAll("#rbPage, #rbAll, #rbAim")) b.disabled = on;
}
function progress(text, k) {
  $("#rbState").textContent = text;
  $("#rbBar").style.setProperty("--k", k);
}

// ---------------------------------------------------------------- 清單
const label = (g) => g.kind === "contrast" ? `清楚度 ${g.ratio.toFixed(1)}` : g.kind === "tiny" ? `${+g.px.toFixed(1)} px` : KINDS[g.kind];

function render() {
  const n = (k) => groups.filter((g) => k === "all" || g.kind === k).length;
  $("#rbTabs").replaceChildren(...["all", ...Object.keys(KINDS)].filter((k) => k === "all" || n(k)).map((k) =>
    el("button", { type: "button", "aria-pressed": String(filter === k), onclick: () => { filter = k; render(); } }, `${k === "all" ? "全部" : KINDS[k]} ${n(k)}`)));
  $("#rbTabs").hidden = !groups.length;
  const rows = groups.filter((g) => filter === "all" || g.kind === filter).sort((a, b) => badness(a) - badness(b)).slice(0, LIMIT);
  $("#rbList").replaceChildren(...rows.map((g) => {
    const chip = el("span", { class: "rb-chip" }, [...g.text].slice(0, 4).join("") || "—");
    if (g.fg) { chip.style.color = hex(g.fg); chip.style.background = hex(g.bg); }
    return el("button", { type: "button", class: "rb-row", "aria-current": String(picked?.key === g.key), onclick: () => visit(g) },
      chip, el("span", { class: "rb-what" }, el("b", {}, g.text || g.selector), el("small", {}, `${where(g)}${g.count > 1 ? `・${g.count} 處` : ""}${g.asleep ? "・收著" : ""}`)),
      el("span", { class: "rb-num", "data-bad": String(g.kind !== "contrast" || g.ratio < 3) }, label(g)));
  }));
  renderSlip();
}

/** 收著的字沒辦法直接跳過去：講出它在哪個抽屜或彈窗裡 */
function drawerOf(node) {
  let found = "";
  for (let n = node; n && n !== document.body; n = n.parentElement) {
    if (getComputedStyle(n).display !== "none") continue;
    const id = n.id, opener = id && document.querySelector(`[aria-controls="${CSS.escape(id)}"]`);
    found = opener?.textContent.trim() || n.querySelector("h1,h2,h3,h4,summary,.dock-title,.lbl,strong")?.textContent.trim() || id || found;
  }
  return found.replace(/\s+/g, " ").slice(0, 24);
}

async function visit(g) {
  stopAim();
  if (g.page && app.page !== g.page) { app.showPage(g.page); await wait(250); }
  setTheme(g.theme);
  if (!g.el.isConnected) g.el = document.querySelector(g.selector) ?? g.el;   // 清單重畫過，換成同一種的新的那個
  choose(g);
  if (!g.el.checkVisibility()) return;
  g.el.scrollIntoView({ block: "center", inline: "nearest" });
  follow(g.el);
}

// ---------------------------------------------------------------- 框住
function follow(node) {
  cancelAnimationFrame(frame);
  if (!mark) document.body.append(mark = el("div", { class: "rb-mark" }));
  mark.hidden = false;
  const tick = () => {
    if (!node.isConnected || !node.checkVisibility()) { mark.hidden = true; return; }
    const r = node.getBoundingClientRect();
    mark.style.cssText = `left:${r.x - 5}px;top:${r.y - 5}px;width:${r.width + 10}px;height:${r.height + 10}px`;
    frame = requestAnimationFrame(tick);
  };
  tick();
}
function unmark() { cancelAnimationFrame(frame); if (mark) mark.hidden = true; }

// ---------------------------------------------------------------- 指給它看
function under(x, y) {
  aim.style.pointerEvents = "none";
  const n = document.elementFromPoint(x, y);
  aim.style.pointerEvents = "";
  return !n || n.closest("#repairBay") ? null : n;
}
/** 指到的是外框時，往裡面找最近的那段字 */
function nearestText(n, x, y) {
  if (!n || measure(n)) return n;
  let best = null;
  for (const c of [...n.querySelectorAll("*")].slice(0, 300)) {
    const r = c.getBoundingClientRect();
    if (x < r.left - 12 || x > r.right + 12 || y < r.top - 12 || y > r.bottom + 12 || !measure(c)) continue;
    const d = Math.hypot(x - (r.left + r.right) / 2, y - (r.top + r.bottom) / 2);
    if (!best || d < best.d) best = { d, c };
  }
  return best?.c ?? n;
}
function startAim() {
  if (aim) return stopAim();
  choose(null);
  $("#rbAim").setAttribute("aria-pressed", "true");
  progress("移到你覺得怪的地方按一下，Esc 取消", 0);
  aim = el("div", { class: "rb-aim" });
  let now = null;
  aim.addEventListener("pointermove", (e) => { now = nearestText(under(e.clientX, e.clientY), e.clientX, e.clientY); if (now) follow(now); else unmark(); });
  aim.addEventListener("wheel", (e) => {
    for (let n = under(e.clientX, e.clientY); n; n = n.parentElement) {
      if (n.scrollHeight > n.clientHeight + 1 && /auto|scroll/.test(getComputedStyle(n).overflowY)) { n.scrollTop += e.deltaY; break; }
    }
  }, { passive: true });
  aim.addEventListener("click", async (e) => {
    const n = now ?? nearestText(under(e.clientX, e.clientY), e.clientX, e.clientY);
    if (!n) return;
    stopAim();
    const m = measure(n), page = n.closest("main.page")?.id.slice(5) ?? "", rule = m && await blame(n, "color", m.placeholder ? "::placeholder" : "");
    const g = { ...m, el: n, text: m?.text || n.textContent.trim().slice(0, 40), selector: selectorOf(n), kind: "contrast", key: "aim|" + theme() + "|" + selectorOf(n), aimed: true, page, theme: theme(), rule, count: 1 };
    progress("這是你指的地方", 0);
    choose(g);
    follow(n);
  });
  document.body.append(aim);
}
function stopAim() {
  if (!aim) return;
  aim.remove(); aim = null;
  $("#rbAim").setAttribute("aria-pressed", "false");
  progress("", 0);
  unmark();
}

// ---------------------------------------------------------------- 調整
const mine = (g) => patches.list().find((p) => p.key === g.key);
/** 影響範圍：只改這種（自己的選擇器）或同一條規則管到的全部 */
function targetOf(g, wide) {
  if (wide && g.rule?.part) return g.rule.part;
  return g.selector + (g.placeholder ? "::placeholder" : "");
}

function choose(g) {
  patches.trial(null);
  unmark();
  picked = g;
  const box = $("#rbFix");
  box.hidden = !g;
  for (const r of bay.querySelectorAll(".rb-row")) r.setAttribute("aria-current", "false");
  if (!g) return box.replaceChildren();
  render();
  const old = mine(g), base = g.raw ? over(g.raw, g.bg ?? [255, 255, 255, 1]) : null;
  const now = { color: old?.color ?? "", size: old?.size ?? 0, wide: old?.wide ?? false, note: old?.note ?? "" };
  let hue = now.color ? fromHex(now.color) : base;

  const sample = el("div", { class: "rb-sample" }), verdict = el("output", { class: "rb-verdict" });
  const light = el("input", { type: "range", min: "-100", max: "100", value: "0", "aria-label": "字色深淺" });
  const color = el("input", { type: "color", value: now.color || (base ? hex(base) : "#000000"), "aria-label": "字色" });
  const size = el("input", { type: "range", min: "9", max: "24", step: "0.5", value: String(now.size || g.px || 12), "aria-label": "字級" }), sizeOut = el("output", {}, (now.size || +(g.px ?? 12).toFixed(1)) + " px");
  const note = el("textarea", { rows: "2", placeholder: "想跟 AI 說的，例如：這裡字太擠", "aria-label": "備註" });
  note.value = now.note;
  const patch = () => ({ key: g.key, theme: g.theme, page: g.page, text: g.text, selector: targetOf(g, now.wide), wide: now.wide, color: now.color, size: now.size, note: note.value.trim() });

  function show() {
    const c = now.color ? fromHex(now.color) : g.fg;
    if (g.bg && c) {
      const r = ratio(c, g.bg);
      sample.style.background = hex(g.bg);
      sample.replaceChildren(el("span", { style: `color:${hex(g.fg)};font-size:${g.px}px` }, g.text), el("i", {}, "→"), el("span", { style: `color:${hex(c)};font-size:${now.size || g.px}px` }, g.text));
      verdict.textContent = `清楚度 ${r.toFixed(1)}，${r >= g.need ? "看得清" : r >= 3 ? "偏淡" : "看不清"}（要 ${g.need}）`;
      verdict.dataset.ok = String(r >= g.need);
    } else {
      sample.replaceChildren(g.text || g.selector);
      verdict.textContent = g.raw ? "壓在圖片上，清楚度算不準，用眼睛看" : KINDS[g.kind];
    }
    if (now.color) color.value = now.color;
    sizeOut.value = (now.size || +(g.px ?? 12).toFixed(1)) + " px";
    patches.trial(now.color || now.size ? patch() : null);
  }
  light.oninput = () => { now.color = hex(shade(hue, light.value / 100)); show(); };
  color.oninput = () => { hue = fromHex(color.value); light.value = "0"; now.color = color.value; show(); };
  size.oninput = () => { now.size = +size.value; show(); };
  const auto = el("button", { type: "button", class: "akey sm", onclick: () => {
    if (g.bg && ratio(g.fg, g.bg) < g.need) { now.color = hex(suggest(over(g.raw, g.bg), g.bg, g.need)); hue = fromHex(now.color); light.value = "0"; }
    if (g.px < 11) { now.size = 11; size.value = "11"; }
    show();
  } }, "調到看得清");
  const scope = el("div", { class: "rb-scope", role: "radiogroup", "aria-label": "影響範圍" }, ...[[false, "只改這種"], [true, "同一條規則全部"]].map(([wide, text]) =>
    el("button", { type: "button", role: "radio", "aria-checked": String(now.wide === wide), onclick: (e) => {
      now.wide = wide;
      for (const b of scope.children) b.setAttribute("aria-checked", String(b === e.currentTarget));
      show();
    } }, text)));
  scope.children[1].disabled = !g.rule?.part;
  const keep = el("button", { type: "button", class: "akey sm go", onclick: () => {
    if (!now.color && !now.size && !note.value.trim()) return toast("還沒調，也沒寫備註");
    patches.save([...patches.list().filter((p) => p.key !== g.key), { ...patch(), source: g.rule ? `${g.rule.file}${g.rule.line ? ":" + g.rule.line : ""} ${g.rule.selector}` : "", was: g.fg ? `${hex(g.fg)} 壓在 ${hex(g.bg)}，清楚度 ${g.ratio.toFixed(1)}` : "" }]);
    patches.trial(null);
    toast("記下了，畫面會一直維持這樣");
    renderSlip();
  } }, "就這樣");
  const drop = el("button", { type: "button", class: "akey sm", onclick: () => { patches.save(patches.list().filter((p) => p.key !== g.key)); choose(g); } }, "還原");
  const drawer = g.asleep ? drawerOf(g.el) : "";

  box.replaceChildren(...[
    el("div", { class: "rb-fix-head" }, el("b", {}, where(g)), el("button", { type: "button", class: "minikey", "aria-label": "收起", onclick: () => choose(null) }, "×")),
    g.asleep ? el("p", { class: "rb-tip" }, drawer ? `它現在收著，打開「${drawer}」才看得到` : "它現在收著，要用到那個功能才會出現") : null,
    sample, verdict,
    ...(g.raw ? [el("label", {}, el("span", {}, "深淺"), light, color), el("label", {}, el("span", {}, "字級"), size, sizeOut), scope] : []),
    note,
    el("div", { class: "rb-acts" }, ...(g.raw ? [auto] : []), keep, drop),
    el("p", { class: "rb-src" }, g.rule ? `${g.rule.file}${g.rule.line ? ":" + g.rule.line : ""}　${g.rule.part || ""}　${g.rule.value}` : g.selector),
  ].filter(Boolean));
  show();
  box.scrollIntoView({ block: "nearest" });
}

// ---------------------------------------------------------------- 維修單
function slip() {
  const saved = patches.list(), done = new Set(saved.map((p) => p.key));
  const line = (g, i) => `${i + 1}. 【${KINDS[g.kind]}】${where(g)}「${g.text}」${g.count > 1 ? `等 ${g.count} 處` : ""}\n   ` +
    [g.kind === "contrast" && `${hex(g.fg)} 壓在 ${hex(g.bg)}，清楚度 ${g.ratio.toFixed(2)}，要 ${g.need}`, g.kind === "tiny" && `${+g.px.toFixed(1)} px`, `元素 ${g.selector}`, g.rule && `來源 ${g.rule.file}:${g.rule.line ?? "?"} ${g.rule.selector} { ${g.rule.value} }`].filter(Boolean).join("\n   ");
  const rest = groups.filter((g) => !done.has(g.key)).sort((a, b) => badness(a) - badness(b));
  return [`# 繪匣維修單　v${app.state?.version ?? "?"}・畫面 ${innerWidth}×${innerHeight}`,
    saved.length && `\n## 我調過、請改進程式的\n` + saved.map((p, i) => `${i + 1}. ${where(p)}「${p.text}」\n   ` +
      [p.was && `原本 ${p.was}`, p.color && `字色改成 ${p.color}`, p.size && `字級改成 ${p.size}px`, `套在 ${p.selector}${p.wide ? "（同一條規則全部）" : ""}`, p.source && `來源 ${p.source}`, p.note && `備註：${p.note}`].filter(Boolean).join("\n   ")).join("\n"),
    rest.length && `\n## 掃到還沒處理的\n` + rest.map(line).join("\n")].filter(Boolean).join("\n");
}
function renderSlip() {
  const n = patches.list().length;
  $("#rbCount").textContent = n ? `已調 ${n} 處` : "還沒調過";
  $("#rbDrop").hidden = !n;
  $("#rbCopy").disabled = !n && !groups.length;
}

// ---------------------------------------------------------------- 開關
function build() {
  bay = el("aside", { id: "repairBay", "aria-label": "維修空間" },
    el("header", {}, el("b", {}, "維修空間"), el("span", { class: "grow" }),
      el("button", { type: "button", class: "minikey txt", id: "rbTheme", title: "換另一個主題看", onclick: () => { setTheme(theme() === "graphite" ? "silver" : "graphite"); choose(null); } }, "換主題"),
      el("button", { type: "button", class: "minikey txt", title: "擋到畫面就換邊", onclick: () => bay.classList.toggle("left") }, "換邊"),
      el("button", { type: "button", class: "minikey", "aria-label": "關閉", onclick: close }, "×")),
    el("div", { class: "rb-go" },
      el("button", { type: "button", class: "akey sm", id: "rbPage", onclick: () => start(false) }, "掃這一頁"),
      el("button", { type: "button", class: "akey sm", id: "rbAll", onclick: () => start(true) }, "掃全站"),
      el("button", { type: "button", class: "akey sm", id: "rbAim", "aria-pressed": "false", onclick: startAim }, "指給它看"),
      el("button", { type: "button", class: "akey sm", id: "rbStop", hidden: true, onclick: () => { run++; busy(false); progress("停了", 0); } }, "停")),
    el("div", { id: "rbBar" }), el("div", { id: "rbState", role: "status" }),
    el("section", { id: "rbFix", hidden: true }),
    el("div", { id: "rbTabs", hidden: true }),
    el("div", { id: "rbList" }),
    el("footer", {}, el("span", { id: "rbCount", class: "grow" }),
      el("button", { type: "button", class: "akey sm", id: "rbDrop", onclick: () => { if (confirm("把調過的全部拿掉，回到原本的樣子？")) { patches.save([]); choose(null); render(); } } }, "全部還原"),
      el("button", { type: "button", class: "akey sm go", id: "rbCopy", onclick: async () => { await copyText(slip()); toast("維修單複製好了，貼給 AI 就能改"); } }, "複製維修單")));
  document.body.append(bay);
}

function onKey(e) {
  if (e.key !== "Escape") return;
  if (aim) stopAim(); else if (picked && bay.contains(document.activeElement)) choose(null); else return;
  e.preventDefault(); e.stopPropagation();
}

export async function open() {
  if (!document.getElementById("rbCss")) {
    const css = el("link", { rel: "stylesheet", id: "rbCss", href: new URL("../../css/repair.css", import.meta.url).href });
    await new Promise((done) => { css.onload = css.onerror = done; document.head.append(css); });
  }
  if (!bay) build();
  bay.hidden = false;
  document.addEventListener("keydown", onKey, true);
  render();
  if (!groups.length) start(false);
}
export function close() {
  run++; stopAim(); choose(null); busy(false);
  bay.hidden = true;
  document.removeEventListener("keydown", onKey, true);
}
