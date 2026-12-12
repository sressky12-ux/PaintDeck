import { PAGE_FAMS, identify, modelList, drawingModel } from "./comicmodels.js";
import { mountAssistant } from "./comicchat.js";
let comicChat;
import { ensureFeature } from "./feature-install.js";
// 漫畫台：選版型、每格寫景別／內容／台詞／狀聲詞 → 畫整頁。沒指定模型用 MOSS-Image 一次畫完整頁和字；
// 2026-12-12 起「用生成頁目前的設定」可換 Qwen 2.1、Krea 2、MiniMax H3 Image（一樣連字）或 Anima、SDXL（對話框留白，畫完按「Qwen 填字」）
// 後端在 src-tauri\src\comic.rs（版型、組提示詞）、server\api_comic.rs（背景工作）；websocket type=comic
// 實測與模板：design\漫畫頁提示詞設計.md（不用 AI 改寫模型）
import * as Board from "./comicboard.js";
import { api, uploadFile, el, toast, debounce, store, copyText, galleryThumbUrl } from "./util.js";
import { openLightbox } from "./gallery.js";
import * as gen from "./gen.js";
import * as drawer from "./assetdrawer.js";
import * as CL from "./comiclayout.js";
import * as loras from "./loras.js";
import { app } from "./state.js";

const F = (id) => document.getElementById(id);
let META = null;     // 版型、景別、對話框位置（後端給，跟組提示詞同一份）
let P = null;        // 目前的作品
let running = false;
let shown = false;
let SLOTS = [];      // 這一頁每一格的中文位置名（自訂版面由後端算，跟組提示詞同一份程式）

// 版型縮圖（30×42 的格子示意，閱讀順序右上先）
const R = (x, y, w, h) => `<rect x="${x}" y="${y}" width="${w}" height="${h}"/>`;
const THUMB = {
  L3: R(16, 1, 13, 40) + R(1, 1, 14, 19.5) + R(1, 21.5, 14, 19.5),
  L4: R(15.75, 1, 13.25, 11) + R(1, 1, 13.25, 11) + R(1, 13.5, 28, 27.5) + '<polygon points="18,30.5 29,28.5 29,41 19.5,41"/>',
  L4w: R(1, 1, 28, 10) + R(15.75, 12.5, 13.25, 12) + R(1, 12.5, 13.25, 12) + R(1, 26, 28, 15),
  L5: R(1, 1, 28, 12) + R(15.75, 14.5, 13.25, 12.5) + R(1, 14.5, 13.25, 12.5) + R(15.75, 28.5, 13.25, 12.5) + R(1, 28.5, 13.25, 12.5),
  L6: [1, 14.67, 28.33].map((y) => R(15.75, y, 13.25, 12.67) + R(1, y, 13.25, 12.67)).join(""),
  K4: [1, 11.25, 21.5, 31.75].map((y) => R(1, y, 28, 9.25)).join(""),
  CUSTOM: R(1, 1, 13.5, 13.5) + R(15.5, 1, 13.5, 13.5) + R(1, 16.5, 13.5, 24.5) + R(15.5, 16.5, 13.5, 24.5),
};
const SFX = ["ドキドキ", "ズキュン", "チュッ", "ギュッ", "ビクッ", "スリッ", "ズチュッ", "パンッ", "ズプッ", "ビュルッ", "ズバッ", "ドーン", "ゴゴゴ", "バンッ", "シーン"];

// 實測過的範例（design\漫畫頁提示詞設計.md）；套用時保留作品名、模型和觸發詞
const EXAMPLES = [
  { name: "奇幻戰鬥（全年齡）", layout: "L4w",
    cast: "The main character is a mature woman knight in plate armor and a flowing cape, with long grey hair in a ponytail and blue eyes, holding a sword. The dragon is huge and black.",
    light: "Orange firelight and drifting embers against a dark smoky sky.", mood: "epic fantasy battle",
    panels: [
      { shot: "a wide shot", what: "the grey-haired woman knight standing in burning castle ruins, raising her sword at a huge black dragon above her", line: "就是你吃了村裡的羊？", bubble: "top left", sfx: "" },
      { shot: "a close-up", what: "the dragon's huge face, smoke curling from its nostrils, glaring down", line: "區區人類……", bubble: "top right", sfx: "" },
      { shot: "a close-up", what: "the knight smirking confidently, her blue eyes shining", line: "我只是來收帳的。", bubble: "top left", sfx: "" },
      { shot: "a dynamic wide shot", what: "the knight leaping into the air and slashing at the dragon as it breathes a torrent of fire at her", line: "", bubble: "top", sfx: "ズバッ" }] },
  { name: "搞笑四格（全年齡）", layout: "K4",
    cast: "The main character is a young office worker in her twenties with messy black shoulder-length hair, wearing pastel pajamas, later a rumpled gray office suit.",
    light: "Bright morning sunlight, then flat office light.", mood: "light, silly slice-of-life comedy",
    panels: [
      { shot: "a medium shot", what: "the woman asleep in bed hugging a pillow, drooling, while a small alarm clock on the nightstand shows 8:50", line: "再五分鐘……", bubble: "top right", sfx: "" },
      { shot: "a close-up", what: "her eyes snapping open in shock as she stares at the alarm clock", line: "八點五十！？", bubble: "top left", sfx: "" },
      { shot: "a dynamic wide shot", what: "her sprinting down the street with toast in her mouth, her suit half buttoned and one shoe missing", line: "要遲到了啦！", bubble: "top right", sfx: "" },
      { shot: "a medium shot", what: "her collapsing at an empty office desk next to a wall calendar circled on Saturday, with a blank stare", line: "今天……星期六。", bubble: "top left", sfx: "" }] },
  { name: "成人：魅魔騎乘", layout: "L3",
    cast: "The succubus is an adult woman with long pink hair, yellow slit-pupil eyes, fangs, demon horns, demon wings and a tail, and a curvy nude body. The man is a young adult with short black hair.",
    light: "Flickering purple candlelight on sweaty skin in a dark bedroom.", mood: "steamy, erotic",
    panels: [
      { shot: "a full-body view", what: "the naked pink-haired succubus riding the man in the cowgirl position, sitting upright on his hips with her hands on his chest, wings spread wide, looking down at him with a hungry smile and flushed face", line: "你的精氣，我全都要～", bubble: "top left", sfx: "" },
      { shot: "a close-up", what: "the man lying on his back, sweating and gritting his teeth", line: "等、等一下……！", bubble: "top right", sfx: "" },
      { shot: "an extreme close-up", what: "his penis inside her pussy, dripping wet, her tail curling around his thigh", line: "", bubble: "top", sfx: "ズチュッ" }] },
  { name: "成人：辦公室挑逗", layout: "L4",
    cast: "The woman is an adult office worker with long black hair, red eyes and glasses, in a white shirt, a pencil skirt and black pantyhose. The man is a young adult in a suit with a loosened necktie.",
    light: "Cold blue moonlight through the office windows and the warm glow of a single desk lamp.", mood: "flirty, tense late-night office romance",
    panels: [
      { shot: "a wide shot", what: "the black-haired woman in glasses leaning over the man's desk in the dark empty office, smiling as he looks up from his laptop", line: "辛苦了，前輩♡", bubble: "top left", sfx: "" },
      { shot: "a close-up", what: "her fingers slowly unbuttoning her white shirt, showing her cleavage", line: "只剩我們了喔", bubble: "top right", sfx: "" },
      { shot: "a low-angle view", what: "her sitting on the desk with her legs crossed, pulling his necktie toward her with a seductive smile and half-closed eyes, seen from the man's point of view", line: "今晚……要不要加點別的班？", bubble: "top left", sfx: "" },
      { shot: "an extreme close-up", what: "her foot in black pantyhose pressing on the bulge in his trousers", line: "", bubble: "top", sfx: "スリッ" }] },
];

const blankPanel = () => ({ shot: "a medium shot", what: "", who: [], line: "", bubble: "top", sfx: "" });
const MAX_CHARS = 4;  // 跟後端 comic::MAX_CHARS 一樣
const layoutOf = (id) => META?.layouts.find((l) => l.id === id) || META?.layouts[0];

// ---------------------------------------------------------------- 自訂版面（排版工作台：comiclayout.js）
/** 自訂版面一定是工作台的格式：舊作品的列／格轉成樹（閱讀順序不變，寫好的格子不用搬） */
function freeCustom() {
  if (!CL.isFree(P.custom)) P.custom = Array.isArray(P.custom?.rows) && P.custom.rows.length ? CL.rowsToTree(P.custom.rows) : CL.blank();
  return P.custom;
}
/** 這一頁有幾格（自訂版面自己算，不靠後端） */
function layoutCount() {
  if (!P) return 0;
  if (P.layout === "custom") return CL.count(freeCustom());
  return layoutOf(P.layout)?.slots.length || 0;
}
const n = () => layoutCount();

/** 每一格的中文位置名：預設版型用後端附的清單；自訂版面問後端（跟組提示詞同一份程式）。晚回的舊結果不蓋新的 */
let slotSeq = 0;
async function refreshSlots() {
  if (!P) return;
  const seq = ++slotSeq;
  if (P.layout !== "custom") {
    SLOTS = layoutOf(P.layout)?.slots || [];
    return;
  }
  freeCustom();
  try {
    const r = await api("/api/comic/layout", { json: { project: payload() } });
    if (seq !== slotSeq) return;
    SLOTS = r.slots.map((s) => s.zh);
    if (F("cmWireInfo")) F("cmWireInfo").textContent = r.desc;
  } catch (e) {
    if (seq !== slotSeq) return;
    SLOTS = [];
    if (F("cmWireInfo")) F("cmWireInfo").textContent = e.message;
  }
  bench?.refresh();
}

// ---------------------------------------------------------------- 載入
export async function show() {
  shown = true;
  if (!META) {
    try { META = await api("/api/comic/meta"); } catch (e) { return toast("讀不到漫畫台設定：" + e.message, "err"); }
    fillStatic();
  }
  if (running) return reload();
  if (dirty && !await save()) return;
  await loadProjects(store.get("cmProject", null));
}

function fillStatic() {
  F("cmLayouts").replaceChildren(
    ...META.layouts.map((l) => el("button", { type: "button", class: "cm-lay", "data-id": l.id, title: l.name,
      onclick: () => setLayout(l.id) }, svgThumb(l.id), el("span", {}, l.id))),
    el("button", { type: "button", class: "cm-lay", "data-id": "custom", title: "自己排：切格、拉大小、疊小格、斜切、破格，也可以用說的請 AI 排",
      onclick: () => setLayout("custom") }, svgThumb("CUSTOM"), el("span", {}, "自訂")));
  F("cmExample").append(...EXAMPLES.map((x, i) => el("option", { value: String(i) }, x.name)));
  const dl = el("datalist", { id: "cmSfxList" }, ...SFX.map((s) => el("option", { value: s })));
  document.body.append(dl);
}

function svgThumb(id) {
  const s = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  s.setAttribute("viewBox", "0 0 30 42");
  s.setAttribute("aria-hidden", "true");
  s.innerHTML = THUMB[id] || "";
  return s;
}

async function loadProjects(want) {
  const r = await api("/api/comic/projects");
  let list = r.projects || [];
  if (!list.length) {
    const p = await api("/api/comic/project/new", { json: { title: "第一頁漫畫" } });
    list = [{ id: p.id, title: p.title }];
  }
  catalog = list;
  const sel = F("cmProj");
  sel.replaceChildren(...list.map((p) => el("option", { value: p.id }, p.title)));
  const id = list.some((p) => p.id === want) ? want : list[0].id;
  sel.value = id;
  await openProject(id);
}

// 換作品時晚回的舊回應不能蓋掉現在選的作品（重讀另外由 reloadSeq 擋）
let openSeq = 0;
async function openProject(id) {
  const seq = ++openSeq;
  ++reloadSeq;
  const p = await api(`/api/comic/project/${id}`);
  if (seq !== openSeq) return;
  if (P?.id !== id) {
    undoBoard = null;
    step = p.panels?.some(c=>c.what || c.pick) ? "board" : "story";
  }
  dirty = false;
  P = p;
  if(P.image) Object.assign(P.image,cmFamily()||{});
  F("cbSaved").textContent = "已儲存";
  refreshBook();
  store.set("cmProject", id);
  await fillForm();
  renderRuns();
  setRunning(!!P.running);
  go(step);
  if (running) schedulePoll();
}

// 事件一來就重讀；回應晚到的舊結果不要蓋掉新的（不然畫完了按鈕還是停用）
let reloadSeq = 0;
async function reload() {
  if (!P) return;
  const seq = ++reloadSeq;
  try {
    const p = await api("/api/comic/project/" + P.id);
    if (seq !== reloadSeq || p.id !== P.id) return;
    if (running && !p.running && !dirty) {
      undoBoard = null;
      return await openProject(P.id);
    }
    P.runs = p.runs;
    if (running && !dirty) {
      P.updated = p.updated;
      P.panels = p.panels;
      ensurePanels();
      renderPanels();
      if (step === "press") press.render();
    }
    renderRuns();
  } finally {
    if (running && seq === reloadSeq) schedulePoll();
  }
}
function schedulePoll() {
  clearTimeout(poll);
  poll = setTimeout(() => reload().catch(()=>status("重新連線中…","amb")), 3200);
}

// ---------------------------------------------------------------- 左邊：表單
async function fillForm() {
  F("cmTrigger").value = P.trigger || "";
  F("cmCast").value = P.cast || "";
  F("cmLight").value = P.light || "";
  F("cmMood").value = P.mood || "";
  F("cmScript").value = P.script || "";
  F("cmCount").value = String(Math.min(4, P.count || 4));
  sizeUi();
  layoutUi();
  await refreshSlots();
  ensurePanels();
  layoutUi();
  renderPanels();
  renderWire();
  renderChars();
  renderLoras();
  mapPage();
  if (step==="press") press.render();
  preview();
}

function layoutUi() {
  F("cmLayouts").querySelectorAll(".cm-lay").forEach((b) => b.classList.toggle("on", b.dataset.id === P.layout));
  F("cmLayoutName").textContent = P.layout === "custom" ? "自己排的版面" : layoutOf(P.layout)?.name || "";
  if (F("cmCustomBox")) F("cmCustomBox").hidden = P.layout !== "custom";
}

function ensurePanels() {
  const k = Math.max(n(), 1);
  P.panels = P.panels || [];
  while (P.panels.length < k) P.panels.push(blankPanel());
}

async function setLayout(id) {
  if (running || id === P.layout) return;
  checkpoint();
  // 第一次切到自訂：從剛剛的版型開始改（格子內容照順序對得上）；以前排過的自訂版面照舊留著
  if (id === "custom" && !CL.isFree(P.custom) && !P.custom?.rows?.length) P.custom = CL.presetCustom(P.layout) || CL.blank();
  P.layout = id;
  await refreshSlots();
  // 格數變了：留著前面寫好的，不夠的補空白；多出來的先藏起來（換回來還在）
  ensurePanels();
  layoutUi();
  renderPanels();
  renderWire();
  mapPage();
  if(step==="press")press.render();
  changed();
}

// ---------------------------------------------------------------- 自訂版面：示意圖＋排版工作台＋用說的排
let bench = null;   // 開著的排版工作台
function renderWire() {
  const box = F("cmWire");
  const ctl = F("cmWireCtl");
  if (!box || !ctl) return;
  if (!P || P.layout !== "custom") {
    box.replaceChildren();
    ctl.replaceChildren();
    return;
  }
  const custom = freeCustom();
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("role", "img");
  svg.setAttribute("aria-label", "這一頁的版面示意圖");
  const g = CL.draw(svg, custom);
  // 點一格跳到那一格的內容；點空白處打開工作台
  svg.addEventListener("click", (e) => {
    const id = e.target.closest?.("[data-id]")?.dataset.id;
    const i = id ? g.cells.findIndex((c) => c.id === id) : -1;
    if (i < 0) return openBench();
    go(step === "press" ? "press" : "board", i);
  });
  box.replaceChildren(svg);
  ctl.replaceChildren(
    el("div", { class: "row gap wrap" },
      el("button", { type: "button", class: "akey sm go", disabled: running, onclick: () => openBench() }, "打開排版工作台"),
      el("span", { class: "muted sm" }, `${g.cells.length}／${CL.MAX_PANELS} 格`)),
    CL.aiBox(benchHost(), (c) => commitCustom(c, { byOrder: true })));
  if (running) ctl.querySelectorAll("input, select, button").forEach((x) => (x.disabled = true));
}

/** 套上新版面。byOrder＝格子內容照順序（換版型、AI 排的）；不然照格子 id 搬（切、併、疊小格時寫好的內容跟著格子走） */
function commitCustom(next, { byOrder = false } = {}) {
  if (!P || running) return;
  checkpoint();
  if (!byOrder) {
    const old = CL.readingIds(freeCustom()), ids = CL.readingIds(next);
    const removed = old.flatMap((id,i)=>ids.includes(id)?[]:[P.panels[i]]).filter(Boolean);
    if (removed.some(c=>c.locked)) return toast("請先解除要移除的格子的鎖定","err");
    if (removed.some(c=>taken(c)||c.what||c.line||c.sfx) && !confirm("新版面會移除有內容的格子，確定繼續？")) return;
    P.panels = CL.remap(old, ids, P.panels, blankPanel);
  }
  P.custom = next;
  wireChanged();
}

function wireChanged() {
  ensurePanels();
  renderWire();
  renderPanels();
  changed();
  refreshSlots().then(() => { renderPanels(); renderWire(); mapPage(); if(step==="press")press.render(); });
}

function benchHost() {
  return {
    get: () => ({ custom: freeCustom(), panels: P.panels }),
    commit: commitCustom,
    restore: (s) => { if (!P || running) return; P.custom = s.custom; P.panels = s.panels; wireChanged(); },
    names: () => SLOTS,
    ai: async (ask, brain) => (await api("/api/comic/layout/ai", { json: { project: payload(), ask, brain }, timeout: 0 })).custom,
    locked: () => running,
    layouts: META?.layouts || [],
    onClose: () => { bench = null; },
  };
}

function openBench() {
  if (!P || P.layout !== "custom") return;
  bench = CL.openWorkbench(benchHost());
}

function renderPanels() {
  const box = F("cmPanels");
  box.innerHTML = "";
  const slots = SLOTS.length ? SLOTS : Array.from({ length: n() }, (_, i) => `第 ${i + 1} 格`);
  slots.forEach((slot, i) => {
    const c = P.panels[i] || (P.panels[i] = blankPanel());
    const sel = (opts, val, on) => {
      const s = el("select", {}, ...opts.map(([v, t]) => el("option", { value: v }, t)));
      s.value = val; s.disabled = running; s.onchange = () => { on(s.value); changed(); };
      return s;
    };
    const inp = (tag, val, attrs, on) => {
      const t = el(tag, { ...attrs, disabled: running });
      t.value = val || ""; t.oninput = () => { on(t.value); changed(); };
      return t;
    };
    box.append(el("article", { class: "cm-panel" },
      el("div", { class: "cm-panel-hd" }, el("span", { class: "vfd amb dir-no" }, String(i + 1).padStart(2, "0")), el("b", {}, slot),
        sel(META.shots, c.shot || "a medium shot", (v) => (c.shot = v))),
      inp("textarea", c.what, { rows: 3, spellcheck: "false", placeholder: "描述畫面、人物動作或提示詞…" }, (v) => (c.what = v)),
      whoRow(c),
      el("div", { class: "cm-line" },
        inp("input", c.line, { type: "text", placeholder: "台詞（中文，可空）" }, (v) => (c.line = v)),
        sel(META.bubbles.map(([en, zh]) => [en, `框在${zh}`]), c.bubble || "top", (v) => { c.bubble = v; delete c.letter?.x; delete c.letter?.y; }),
        inp("input", c.sfx, { type: "text", list: "cmSfxList", placeholder: "狀聲詞（可空）", class: "cm-sfx" }, (v) => (c.sfx = v)))));
    decorate(box.lastElementChild,c,i);
  });
  updateCounter();
}

/** 這格有誰：角色卡的名字一個一個勾（修角色照這個找參考圖；沒勾就看內容有沒有寫到名字） */
function whoRow(c) {
  const names = charNames();
  if (!names.length) return null;
  const canon = (w) => names.find((nm) => nm.toLowerCase() === String(w).trim().toLowerCase());
  c.who = [...new Set((c.who || []).map(canon).filter(Boolean))];
  return el("div", { class: "row wrap gap cm-who" }, el("span", { class: "muted sm" }, "這格有誰"),
    ...names.map((nm) => el("button", { type: "button", class: "chip" + (c.who.includes(nm) ? " on" : ""), disabled: running, "aria-pressed": String(c.who.includes(nm)),
      onclick: (e) => {
        c.who = c.who.includes(nm) ? c.who.filter((w) => w !== nm) : [...c.who, nm];
        e.currentTarget.classList.toggle("on", c.who.includes(nm));
        e.currentTarget.setAttribute("aria-pressed", String(c.who.includes(nm)));
        changed();
      } }, nm)));
}

// ---------------------------------------------------------------- 角色卡（資產抽屜點角色 → 一張卡；名字、外貌、參考圖、綁的 LoRA）
const charNames = () => (P?.chars || []).map((c) => (c.name || "").trim()).filter(Boolean);

function renderChars() {
  const box = F("cmChars");
  if (!box) return;
  P.chars = P.chars || [];
  if (!P.chars.length) {
    box.replaceChildren(el("div", { class: "muted sm" }, "打開下面的「資產」點角色，就會變成一張角色卡（外貌文字、參考圖、綁的 LoRA 一起帶過來）。畫好後可以按「照資產修角色」。"));
    return;
  }
  box.replaceChildren(...P.chars.map((ch, i) => {
    const name = el("input", { type: "text", value: ch.name || "", placeholder: "名字（英文最好，例：Lin）", disabled: running, "aria-label": "角色名字" });
    name.oninput = () => { const old = ch.name; ch.name = name.value; renameWho(old, ch.name); changed(); };
    name.onchange = () => renderPanels();
    const text = el("textarea", { rows: 2, spellcheck: "false", disabled: running, placeholder: "外貌（英文句子）", "aria-label": "角色外貌" });
    text.value = ch.text || "";
    text.oninput = () => { ch.text = text.value; changed(); };
    const info = [`參考圖 ${ch.refs?.length || 0} 張`, ch.loras?.length ? `LoRA：${ch.loras.map((l) => short(l.name)).join("、")}` : "", ch.trigger ? `觸發詞：${ch.trigger}` : ""].filter(Boolean).join("・");
    return el("div", { class: "cm-char" },
      ch.asset ? el("img", { src: `/api/lib/${ch.asset}/thumb`, alt: "", loading: "lazy" }) : el("span", { class: "adr-ph" }, "角色"),
      el("div", { class: "cm-char-bd" },
        el("div", { class: "row gap" }, name,
          el("button", { type: "button", class: "minikey", title: "拿掉這張角色卡（它帶來的 LoRA 留在下面的清單，要拿自己拿）", "aria-label": "拿掉角色卡", disabled: running,
            onclick: () => { P.chars.splice(i, 1); renderChars(); renderPanels(); changed(); } }, "✕")),
        text,
        el("div", { class: "muted sm" }, info)));
  }));
}

/** 角色改名：每一格勾的名字跟著換 */
function renameWho(old, now) {
  for (const c of P.panels || []) if (c.who?.includes(old)) c.who = c.who.map((w) => (w === old ? now : w));
}

/** 資產抽屜點了角色：做成角色卡，綁的 LoRA 掛進漫畫的 LoRA 清單。回 true＝抽屜不用再插字 */
function addChar(it, plan) {
  if (!P || running) return false;
  P.chars = P.chars || [];
  const triggers = (plan.loras || []).map((l) => (l.trigger || "").trim()).filter(Boolean);
  const card = { asset: it.id, name: it.name, text: plan.text || "", trigger: triggers.join(", "), refs: plan.images || [], loras: plan.loras || [] };
  const at = P.chars.findIndex((c) => c.asset === it.id);
  if (at >= 0) P.chars[at] = { ...card, name: P.chars[at].name || card.name };
  else if (P.chars.length >= MAX_CHARS) { toast(`一頁最多 ${MAX_CHARS} 個角色`, "err"); return true; }
  else P.chars.push(card);
  P.loras = P.loras || [];
  let added = 0;
  for (const l of card.loras) if (!P.loras.some((x) => x.name === l.name)) { P.loras.push({ name: l.name, strength: l.strength ?? 0.8, enabled: true }); added++; }
  renderChars();
  renderLoras();
  renderPanels();
  changed();
  toast(`角色卡：${it.name}${card.refs.length ? `（參考圖 ${card.refs.length} 張）` : "（這個資產沒有圖，修角色用不到它）"}${added ? `，掛上 ${added} 個 LoRA` : ""}`, "ok");
  return true;
}

// ---------------------------------------------------------------- 漫畫台自己的 LoRA（跟「用生成頁目前的設定」帶來的疊在一起；同一個以這裡為準）
const short = (n) => String(n || "").split(/[\\/]/).pop().replace(/\.safetensors$/, "");
const loraMeta = (name) => (app.state?.models?.loras || []).find((x) => x.name === name);

function renderLoras() {
  const box = F("cmLoras");
  if (!box) return;
  P.loras = P.loras || [];
  if (!P.loras.length) { box.replaceChildren(el("div", { class: "muted sm" }, "沒有掛 LoRA")); imgInfo(); return; }
  box.replaceChildren(...P.loras.map((l, i) => {
    const fam = loraMeta(l.name)?.family;
    const bad = !!fam && fam !== pageFam();
    const num = el("input", { type: "number", min: -2, max: 3, step: 0.05, value: l.strength ?? 0.8, disabled: running, "aria-label": "強度",
      onchange: (e) => { l.strength = Math.min(3, Math.max(-2, +e.target.value || 0)); e.target.value = l.strength; changed(); imgInfo(); } });
    const nm = loras.loraNames(loraMeta(l.name)?.title || short(l.name), l.name);   // 兩行卡：全名換行、檔名小字（固定舞台 A 案）
    return el("div", { class: "lora-item cm-lora two" + (l.enabled !== false && !bad ? "" : " off") + (bad ? " mismatch" : ""), title: l.name },
      el("input", { type: "checkbox", checked: l.enabled !== false, disabled: running, title: "暫時停用", onchange: (e) => { l.enabled = e.target.checked; renderLoras(); changed(); } }),
      el("div", { class: "nmw" }, el("b", { class: "nm" }, nm.name), nm.file ? el("small", { class: "fn" }, nm.file) : null),
      el("button", { type: "button", class: "icon lx", title: "移除", disabled: running, onclick: () => { P.loras.splice(i, 1); renderLoras(); changed(); } }, "✕"),
      num,
      bad ? el("div", { class: "lora-note" }, `不是 ${PAGE_FAMS[pageFam()]} 用的 LoRA（${fam}），畫整頁時會被略過`) : null);
  }));
  imgInfo();
}

function addLora(l, withTriggers) {
  if (!P || running) return;
  P.loras = P.loras || [];
  if (P.loras.some((x) => x.name === l.name)) return toast("這個 LoRA 已經在清單裡了");
  P.loras.push({ name: l.name, strength: 0.8, enabled: true });
  if (withTriggers && l.triggers?.length) {
    const cur = F("cmTrigger").value.trim();
    const add = l.triggers.map((t) => String(t).replace(/[,\s]+$/, "")).filter((t) => t && !cur.includes(t));
    if (add.length) { F("cmTrigger").value = [cur, ...add].filter(Boolean).join(", "); readForm(); }
  }
  renderLoras();
  changed();
}

// 漫畫台畫得了整頁的家族（後端 comic::page_family_ok）；前四個會把台詞畫進圖裡，Anima／SDXL 對話框留白、畫完用 Qwen 2.1 填字
const drawsText = (f) => ["moss", "qwen21", "krea2", "mmimage"].includes(f);
const cmFamily = () => identify(P?.image,app.state?.models);
const pageFam = () => cmFamily()?.family || "moss";
function fillModels() {
  const select=F("cmModel"), choices=modelList(app.state?.models);
  const found=cmFamily();
  const picked=found?.model||P.image?.model||"";
  const options=[new Option("自動選擇 MOSS-Image","")];
  for(const [family,label] of Object.entries(PAGE_FAMS)){
    const group=el("optgroup",{label});
    for(const m of choices.filter(m=>m.family===family)){
      const opt=new Option(m.name.replace(/\.safetensors$/i,""),m.name);
      opt.title=m.name;
      group.append(opt);
    }
    if(group.children.length)options.push(group);
  }
  if(picked&&!choices.some(m=>m.name===picked))options.push(new Option("待確認 · "+picked,picked));
  select.replaceChildren(...options);
  select.value=picked;
  select.title=picked||"未指定時，繪製前自動挑選本機 MOSS-Image";
  F("cmFamilyTag").textContent=P.image?(PAGE_FAMS[found?.family]||"待確認"):"自動";
  F("cmFamilyTag").classList.toggle("warn",!!picked&&!choices.some(m=>m.name===picked));
}
function imgInfo() {
  const im=P.image, found=cmFamily();
  fillModels();
  let t="自動選 MOSS · 25 步 · CFG 3";
  if(im){
    const available=modelList(app.state?.models).some(m=>m.name===found?.model);
    t=found ? [PAGE_FAMS[found.family],im.steps && im.steps+" 步",im.cfg!=null && "CFG "+im.cfg,im.loras?.length&&"沿用 "+im.loras.length+" 張 LoRA"].filter(Boolean).join(" · ") : "無法辨識此模型，請在上方重新選擇。";
    if(found&&!available)t+="。本機清單尚未找到檔案。";
    if(found&&!drawsText(found.family))t+="。整頁直出會留白對話框，可用 Qwen 填字。";
  }
  F("cmImgInfo").textContent=t;
}
function selectModel(name) {
  if(!P || running)return;
  const item=modelList(app.state?.models).find(m=>m.name===name);
  if(name&&!item){imgInfo();return toast("模型清單已變更，請重新選擇","err");}
  if(P.image?.loras?.length&&!confirm("更換底模會移除從生成頁帶來的 LoRA。漫畫台另外加入的卡片會保留。繼續嗎？")){
    imgInfo();return;
  }
  P.image=item?drawingModel(item.name,item.family):null;
  renderLoras();
  changed();
}

// ---------------------------------------------------------------- 頁面尺寸（作品的 size:[寬, 高]；沒給＝832×1248。後端 comic::page_size 會再檢查一次）
const DEFAULT_SIZE = [832, 1248];
const fit16 = (v) => Math.min(2048, Math.max(512, Math.round((+v || 0) / 16) * 16));

function sizeUi() {
  const [w, h] = Array.isArray(P?.size) && P.size.length === 2 ? P.size : DEFAULT_SIZE;
  const sel = F("cmSize");
  const preset = [...sel.options].some((o) => o.value === `${w}x${h}`);
  sel.value = preset ? `${w}x${h}` : "custom";
  F("cmSizeCustom").hidden = preset;
  F("cmW").value = w;
  F("cmH").value = h;
}

function readSize() {
  if (!P) return;
  const v = F("cmSize").value;
  const size = v === "custom" ? [fit16(F("cmW").value), fit16(F("cmH").value)] : v.split("x").map(Number);
  if (size[0] * size[1] > 2048 * 1536) return toast("太大了：寬×高的像素不能超過 2048×1536", "err");
  P.size = size;
  sizeUi();
  changed();
}

function readForm() {
  if (!P) return;
  Object.assign(P, { trigger: F("cmTrigger").value, cast: F("cmCast").value, light: F("cmLight").value, mood: F("cmMood").value, script: F("cmScript").value, count: +F("cmCount").value });
  changed();
}

const payload = () => ({ ...P, panels: (P.panels || []).slice(0, Math.max(n(), 1)) });

let dirty = false, timer, serial = 0;
function changed() {
  if (!P || running) return;
  dirty = true;
  serial++;
  F("cbSaved").textContent = "待儲存";
  updateCounter();
  if (step === "press") press.redraw();
  clearTimeout(timer);
  timer = setTimeout(() => save(), 600);
  previewSoon();
}

// 排隊寫入，每次採用上次存檔傳回的版本，避免自動存檔蓋掉新圖。
function save(force=false) {
  clearTimeout(timer);
  const doc = P;
  const task = async () => {
    if (!doc) return true;
    if (P !== doc || (running && !force)) return false;
    const stamp = serial;
    const body = { id: doc.id, revision: doc.updated };
    for (const k of ["book","title","layout","trigger","cast","light","mood","panels","custom","script","image","count","chars","loras","size"]) body[k] = doc[k];
    try {
      const res = await api("/api/comic/project", {json: body});
      doc.updated = res.updated;
      if (P !== doc || stamp !== serial) return false;
      dirty = false;
      F("cbSaved").textContent = "已儲存";
      const item = catalog.find(x=>x.id===doc.id);
      if(item) { item.book=doc.book; item.title=doc.title; }
      refreshBook();
      return true;
    } catch(e) {
      F("cbSaved").textContent = "儲存失敗";
      toast("作品存檔失敗：" + e.message,"err");
      return false;
    }
  };
  seqSave = seqSave.then(task,task);
  return seqSave;
}

const previewSoon = debounce(() => preview(), 400);
async function preview() {
  if (!P) return;
  try {
    const r = await api("/api/comic/prompts", { json: { project: payload() } });
    F("cmPrPage").value = r.page || "";
    F("cmPrPageLabel").textContent = `畫整頁（${PAGE_FAMS[r.family] || r.family} 文生圖）`;
    F("cmPrFill").value = r.fill || "";
    F("cmPrFill").hidden = F("cmPrFillLabel").hidden = !r.fill;
  } catch (e) { F("cmPrPage").value = e.message; }
}

// ---------------------------------------------------------------- 右邊：結果
function openRec(id) {
  api(`/api/image/${id}`).then((r) => openLightbox([r], 0)).catch((e) => toast(e.message, "err"));
}

function renderRuns() {
  const box = F("cmRuns");
  box.innerHTML = "";
  const runs = P?.runs || [];
  if (!runs.length) {
    box.append(el("div", { class: "empty-span muted pad" }, "尚無整頁作品。先到「分鏡」寫好每格，再按「直接畫整頁」。逐格出圖請到「繪製」。"));
    return;
  }
  for (const r of runs) {
    // r.flow "a"＝10 月以前舊版 Anima 畫完再填字的紀錄（page 是沒字的整頁、fill 是填好字的）；
    // r.family 是不會寫字的家族（Anima、SDXL）＝page 只有空白對話框，fill 是 Qwen 填好字的；其他＝一次畫完（字在整頁裡）
    const pic = (id, label) => el("button", { type: "button", class: "cm-pic", title: `${label}（點一下看大圖）`, onclick: () => openRec(id) },
      el("img", { src: galleryThumbUrl(id), alt: "", loading: "lazy", onerror: (e) => { e.target.replaceWith(el("span", { class: "cm-gone" }, "這張圖已不在圖庫（刪掉或在回收區）")); } }), el("span", { class: "cm-tag" }, label));
    const canFix = r.flow !== "a" && (P.chars || []).some((c) => c.refs?.length);
    const blank = r.flow !== "a" && !!r.family && !drawsText(r.family);
    box.append(el("article", { class: "cm-run" },
      el("div", { class: "cm-pics" }, pic(r.page, r.flow === "a" ? "整頁" : blank ? "整頁（對話框留白）" : "整頁（含字）"), r.fix ? pic(r.fix, "修好角色") : null, r.fill ? pic(r.fill, "填好字") : null),
      el("div", { class: "row gap wrap" },
        el("span", { class: "muted sm grow" }, r.seed != null ? `種子 ${r.seed}` : ""),
        r.flow !== "a" ? el("button", { type: "button", class: "akey sm", disabled: running || !canFix,
          title: canFix ? "照角色卡的參考圖把每一格的角色修得更像，再把表情改回原本的樣子（上方可選 Qwen 2.1 或 MiniMax H3 Image；找不齊格子就整頁一次修）。原圖留著，修好的另存一張"
            : "先在「這頁的角色」用資產抽屜加角色（資產要有正面特寫或多視圖）",
          onclick: () => fixRun(r.page) }, r.fix ? "再修一次" : "照資產修角色") : null,
        blank ? el("button", { type: "button", class: "akey sm", disabled: running,
          title: "用 Qwen 2.1 照每一格的台詞、狀聲詞把字寫進空白對話框（有修好角色的版本就填那張）。原圖留著，填好的另存一張",
          onclick: () => letterRun(r.page) }, r.fill ? "再填一次" : "Qwen 填字") : null,
        el("button", { type: "button", class: "minikey", title: "從這個清單拿掉（圖還在圖庫）", "aria-label": "從清單拿掉",
          onclick: () => removeRun(r.page) }, "✕"))));
  }
}

async function fixRun(page) {
  if (!P || running) return;
  if (!(await save())) return;  // 存檔失敗：後端會讀到上次存的角色／分格，不能照這份送出
  status("修角色…", "amb");
  try {
    const engine = F("cmFixEngine")?.value || store.get("editEngine", "qwen21");
    await api("/api/comic/fix", { json: { id: P.id, page, engine } });
    setRunning(true);
    reload();
  } catch (e) { status("待機"); toast(e.message, "err"); }
}

async function letterRun(page) {
  if (!P || running) return;
  if (!(await save())) return;  // 填字照存好的台詞：沒存成功就不送
  const work = P.id;
  if (!Object.values(app.state?.models?.unet_family || {}).includes("qwen21") && !(await ensureFeature("lite_qwen","Qwen 填字"))) return;
  if (P?.id !== work || running) return;
  status("Qwen 填字…", "amb");
  try {
    await api("/api/comic/letter", { json: { id: P.id, page } });
    setRunning(true);
    reload();
  } catch (e) { status("待機"); toast(e.message, "err"); }
}

async function removeRun(page) {
  if(!await save()) return;
  try { await api("/api/comic/run/remove", { json: { id: P.id, page } }); await openProject(P.id); } catch (e) { toast(e.message, "err"); }
}

// ---------------------------------------------------------------- 背景工作
function setRunning(on) {
  running = on;
  if (!on) { clearTimeout(poll); drawing=[]; }
  for (const id of ["cbNewPage","cbChapter","cbPage","cbLines","cbBatch","cbExport"]) F(id).disabled=on;
  F("cmStop").hidden = !on;
  F("cmModel").closest("label").title=on?"作業中，完成或停止後可換模型":"逐格繪製與整頁直出共用";
  for (const id of ["cmRun", "cmNew", "cmDel", "cmRename", "cmProj", "cmExample", "cmModel", "cmScriptBrain", "cmImgUse", "cmImgAuto", "cmLoraAdd"]) F(id).disabled = on;
  // 畫的時候改了也不會影響這一輪（提示詞已經組好送出），乾脆鎖住免得以為有生效
  for (const id of ["cmTrigger", "cmCast", "cmLight", "cmMood", "cmScript", "cmScriptGo", "cmCount", "cmSize", "cmW", "cmH"]) F(id).disabled = on;
  for (const box of ["cmPanels", "cmLayouts", "cmChars", "cmLoras"]) F(box).querySelectorAll("input, textarea, select, button").forEach((x) => (x.disabled = on));
  if (P?.layout === "custom") renderWire();
  bench?.refresh();
  renderPanels();
  comicChat?.refresh();
  if(step==="press")press.render();
  if (!on && F("cmStatus").classList.contains("amb")) status("待機");
  renderRuns();
}

function status(msg, cls = "g") {
  const s = F("cmStatus");
  s.textContent = msg;
  s.className = `vfd ${cls} dir-status`;
}

async function run() {
  if (!P) return;
  if (!(await save())) return;  // 存檔失敗就不送，草稿留在畫面上
  // 狀態先寫：後端的進度事件可能比這個請求的回應先到，寫在後面會把它蓋掉
  status("開始畫…", "amb");
  try {
    await api("/api/comic/run", { json: { id: P.id, count: +F("cmCount").value } });
    setRunning(true);
    reload(); // 萬一一開始就失敗、end 事件已經先到了，照後端的狀態解除
  } catch (e) { status("待機"); toast(e.message, "err"); }
}

/** websocket：main.js 收到 type=comic 轉給這裡 */
export function onEvent(m) {
  if (!P || m.id !== P.id) return;
  if (m.phase === "end") { status(m.msg || "完成", "g"); toast(`漫畫台：${m.msg || "完成"}`, "ok"); if (running) reload(); return; }
  if (m.phase === "error") { status("失敗", "r"); toast(`漫畫台：${m.msg}`, "err"); if (running) reload(); return; }
  status(m.msg || m.phase, "amb");
  if (m.phase === "panel" || m.phase === "msg") {
    const i = Number(m.msg?.match(/第 (\d+) 格/)?.[1])-1;
    if (drawing.includes(i)) { drawing = drawing.slice(drawing.indexOf(i)); renderPanels(); }
  }
  if (m.phase === "page" || m.phase === "panel") reload();
}

// ---------------------------------------------------------------- 初始化
export function init() {
  initBoard();
  const layout=()=>F("cbSettings").setAttribute("aria-expanded",String(!!F("cbSide").offsetWidth));
  new ResizeObserver(layout).observe(F("cbSide"));
  comicChat=mountAssistant({
    models:()=>app.state?.pe?.general_models,layout,
    project:()=>P?payload():null,busy:()=>running,
    sync:p=>{
      P.script=F("cmScript").value=p.script||"";
      renderPanels(); mapPage(); changed();
      if(step==="press")press.render();
    }
  });
  F("cmModel").onchange=e=>selectModel(e.target.value);
  const fixEng = F("cmFixEngine");
  if (fixEng) {
    fixEng.value = store.get("editEngine", "qwen21");
    fixEng.onchange = () => store.set("editEngine", fixEng.value);
  }
  // 漫畫：角色 → 角色卡（claim）；場景、道具、片段…的文字照舊接在外貌補充後面
  drawer.mount(F("cmAssets"), { family: () => "comic", insert: drawer.appendTo(F("cmCast")), claim: (it, p) => it.kind === "char" && addChar(it, p) });
  F("cmLoraAdd").onclick = () => loras.openPicker((l, trig) => addLora(l, trig), pageFam(), { multi: true, have: new Set((P?.loras || []).map((x) => x.name)) });
  F("cmProj").onchange = async () => {
    const to = F("cmProj").value;
    if (!(await save())) { if (P) F("cmProj").value = P.id; return; }  // 存檔失敗：留在原作品，草稿才不會丟
    openProject(to);
  };
  F("cmNew").onclick = async () => {
    const title = prompt("新作品的名字", "");
    if (title === null) return;
    if (!(await save())) return;
    const p = await api("/api/comic/project/new", { json: { title, copy_from: P?.id, fresh:true } });
    await loadProjects(p.id);
  };
  F("cmRename").onclick = async () => {
    const t = prompt("作品名字", P?.title || "");
    if (!t?.trim()) return;
    P.title = t.trim();
    if (!(await save())) return;
    await loadProjects(P.id);
  };
  F("cmDel").onclick = async () => {
    if (!P || !confirm(`把作品「${P.title}」移到待刪除？（畫好的圖還在圖庫）`)) return;
    try { await api("/api/comic/project/delete", { json: { id: P.id } }); await loadProjects(null); } catch (e) { toast(e.message, "err"); }
  };
  F("cmExample").onchange = async () => {
    const x = EXAMPLES[+F("cmExample").value];
    F("cmExample").value = "";
    if (!x || running) return;
    if (P.panels.some(c=>c.locked)) return toast("請先解除鎖定或新增下一頁","err");
    if (P.panels.some((c) => c.what?.trim() || taken(c)) && !confirm(`套用範例「${x.name}」會蓋掉現在寫的內容。繼續？`)) return;
    checkpoint();
    Object.assign(P, { layout: x.layout, cast: x.cast || "", light: x.light || "", mood: x.mood || "", panels: x.panels.map((c) => ({ ...c })) });
    await fillForm();
    changed(); go("board");
  };
  // cmScript（劇情）也要聽：2026-11-10 以前漏了，只打劇情不動別的欄位就不會存，重開作品劇情是空的
  for (const id of ["cmTrigger", "cmCast", "cmLight", "cmMood", "cmScript"]) F(id).addEventListener("input", readForm);
  F("cmCount").addEventListener("change", readForm);
  F("cmSize").addEventListener("change", () => {
    // 選「自訂…」先打開寬高欄，從目前的尺寸開始改
    if (F("cmSize").value === "custom") { F("cmSizeCustom").hidden = false; return; }
    readSize();
  });
  for (const id of ["cmW", "cmH"]) F(id).addEventListener("change", readSize);
  F("cmImgUse").onclick = () => {
    const b = gen.familyParams();
    if (!b.model) return toast("生成頁還沒選模型", "err");
    if (b.family === "custom") return toast("生圖工作流只能在生成頁用：先在生成頁換成一般模型", "err");
    if(!Object.hasOwn(PAGE_FAMS,b.family)) return toast("請在漫畫台上方選擇支援的模型","err");
    P.image = JSON.parse(JSON.stringify(b));  // 沒設的欄位（undefined）不存進作品
    // 觸發詞空著就帶生成頁掛的 LoRA 的觸發詞（jgdx 之類的畫風 LoRA 要有觸發詞才穩）
    if (!F("cmTrigger").value.trim()) { const t = gen.triggerWords(); if (t.length) F("cmTrigger").value = t.join(", "); }
    readForm();
    renderLoras();  // LoRA 合不合用要照新的家族重新標
    toast("畫整頁會用：" + b.model, "ok");
  };
  F("cmImgAuto").onclick = () => selectModel("");
  // AI 排分鏡：35B 照劇情把每格寫好（背景跑，回來走 type=comic 的 script／end 事件）
  F("cmScriptGo").onclick = async () => {
    if (!P || running) return;
    const story = F("cmScript").value.trim();
    if (!story) return toast("先在上面寫這段劇情（中文就好）", "err");
    const fillOnly = F("cmScriptFill").checked;
    const vis = (P.panels || []).slice(0, Math.max(n(), 1));
    if (fillOnly && !vis.some((c) => !c.what?.trim())) return toast("這一頁的格子都寫好了，沒有空白格可以填", "err");
    if (!fillOnly && vis.some((c) => c.what?.trim()) && !confirm("會蓋掉這一頁已經寫好的格子。繼續？")) return;
    P.script = F("cmScript").value;
    if (!(await save())) return;
    status("排分鏡中…", "amb");
    try {
      await api("/api/comic/script", { json: { id: P.id, story, mode: fillOnly ? "fill" : "all", brain: F("cmScriptBrain").value } });
      setRunning(true);
      go("board");
      reload(); // 跟 run() 一樣：一開始就失敗時 error 事件可能比這個回應先到，照後端的狀態解除，不然會一直卡在執行中
    } catch (e) { status("待機"); toast(e.message, "err"); }
  };
  F("cmCopyPage").onclick = () => copyText(F("cmPrPage").value).then(() => toast("已複製整頁提示詞", "ok"));
  F("cmRun").onclick = () => run();
  F("cmStop").onclick = async () => { await api("/api/comic/stop", { json: { id: P.id } }); status("停止中…", "amb"); };
}

export const isShown = () => shown;

// 每個舊作品都是一本書的起始頁，續頁各自存檔，不需要遷移。
let step = "story", press, catalog = [], undoBoard = null, drawing = [], poll, seqSave = Promise.resolve();
const visibleCards = () => P?.panels?.slice(0, n()) || [];
const bookId = p => p.book?.id || p.id;
const numPage = p => p.book?.page || 1;
const taken = c => !!(c?.pick || c?.takes?.length);
const btn = (label, onclick, title=label, cls="akey sm") => el("button", {type:"button",class:cls,title,onclick},label);
function refreshBook(){
  const list = catalog.filter(x=>bookId(x)===bookId(P)).sort((a,b)=>numPage(a)-numPage(b));
  if(!list.length)list.push(P);
  F("cbPage").replaceChildren(...list.map(x=>el("option",{value:x.id,selected:x.id===P.id},
    (x.book?.chapter ? x.book.chapter+" · " : "")+"第 "+numPage(x)+" 頁")));
  F("cbChapter").value=P.book?.chapter||"";
}
function updateCounter(){
  if (!P) return;
  const v=visibleCards(), count=v.filter(c=>c.what?.trim()).length, done=v.filter(c=>c.pick).length;
  F("cmCountInfo").textContent=count+" / "+v.length+" 格有內容";
  F("cbProgress").textContent=done+" 格有圖 · "+v.filter(c=>c.locked).length+" 格鎖定";
  F("cbSummary").textContent="第 "+numPage(P)+" 頁 · "+(P.layout==="custom"?"自訂 "+n()+" 格":layoutOf(P.layout)?.name);
  F("cbUndo").disabled=running||!undoBoard;
  F("cbAdd").disabled=running||n()>=CL.MAX_PANELS;
  F("cbMissing").disabled=running||!v.some(c=>!c.pick&&!c.locked&&c.what?.trim());
  F("cbAll").disabled=running||!v.some(c=>!c.locked&&c.what?.trim());
}
function mapPage(){
  if(!P)return;
  const svg=document.createElementNS("http://www.w3.org/2000/svg","svg");
  const custom=P.layout==="custom"?freeCustom():CL.presetCustom(P.layout);
  CL.draw(svg,custom || CL.blank());
  F("cbMap").replaceChildren(svg);
  updateCounter();
}
function go(to,index){
  if(!P)return;
  step=to;
  F("cbDesk").dataset.view=to;
  F("cbSteps").querySelectorAll("[data-step]").forEach(b=>b.setAttribute("aria-current",b.dataset.step===to?"step":"false"));
  F("cbMain").scrollTop=0;
  F("cbHint").textContent=to==="board"?"拖格號調整順序，或用前移、後移。每格可單獨出圖，也能直接放入現成圖片。":
    "逐格生成不含字。角色勾選會帶入外貌與觸發詞；台詞在拼版時疊上。鎖定的圖會跳過。";
  if(to==="press")press.render(index);
  else if(to==="story")mapPage();
  else if(to==="board"||to==="draw") {
    renderPanels();
    if(index!=null) F("cmPanels").children[index]?.scrollIntoView({block:"nearest"});
  }
  updateCounter();
}
function checkpoint(){
  undoBoard=structuredClone({layout:P.layout,panels:P.panels,custom:P.custom});
}
async function arrange(cards,reflow){
  if(!P||running||cards.length<1||cards.length>CL.MAX_PANELS)return;
  checkpoint();
  P.panels=[...cards,...P.panels.slice(n())];
  if(reflow){
    P.custom=Board.autoGrid(cards.length);
    P.layout="custom";
  }
  await fillForm();changed();
}
function moveCard(i,j){
  const v=visibleCards();
  if(i===j||!v[i]||!v[j]||running)return;
  v.splice(j,0,...v.splice(i,1));
  arrange(v,false);
}
async function drawCards(indexes,bulk=false){
  if(running||!P)return;
  const list=indexes.filter(i=>!P.panels[i]?.locked&&P.panels[i]?.what?.trim());
  if(!list.length)return toast("先填寫畫面，或解除這一格的鎖定","err");
  const count=step==="draw"?+F("cbBatch").value:1;
  if((bulk||count*list.length>1)&&!confirm("這次會畫 "+list.length+" 格，共 "+count*list.length+" 張。原有候選圖會保留。繼續？"))return;
  const project=P;
  drawing=list;
  setRunning(true);
  status("準備逐格繪製…","amb");
  try{
    if(!await save(true)||P!==project){setRunning(false);status("請確認儲存狀態","r");return;}
    undoBoard=null;
    await api("/api/comic/panels",{json:{id:P.id,indexes:list,ratios:Board.ratios(P),count,revision:P.updated}});
    if(P===project)reload();
  }catch(e){setRunning(false);status("送出失敗","r");toast(e.message,"err");}
}
function pickTake(c,id){
  if(running||c.locked)return;
  undoBoard=null;
  c.pick=id;delete c.crop;renderPanels();changed();
}
function decorate(card,c,i){
  const v=visibleCards(), header=card.firstElementChild, no=header.firstElementChild;
  no.draggable=!running;no.title="拖曳格號排序";
  no.ondragstart=e=>e.dataTransfer.setData("application/x-paintdeck-panel",String(i));
  card.ondragover=e=>{if(e.dataTransfer.types.includes("application/x-paintdeck-panel"))e.preventDefault();};
  card.ondrop=e=>{const from=e.dataTransfer.getData("application/x-paintdeck-panel");if(from!==""){e.preventDefault();moveCard(+from,i);}};
  const lock=btn(c.locked?"已鎖定":"鎖圖",()=>{undoBoard=null;c.locked=!c.locked;renderPanels();changed();},
    "保留候選和選圖，AI 拆分鏡與重畫會跳過；仍可調整文字","chip"+(c.locked?" on":""));
  lock.setAttribute("aria-pressed",String(!!c.locked));header.append(lock);
  const pic=el("div",{class:"cb-picture"});
  const upload=el("input",{type:"file",accept:"image/*",hidden:true,onchange:async()=>{
    const f=upload.files[0], doc=P;
    if(!f||running||c.locked)return;
    try{
      const r=await uploadFile(f);
      if(doc!==P||running||c.locked||!P.panels.includes(c))return;
      (c.takes??=[]).push({id:r.name});pickTake(c,r.name);
    }catch(e){toast(e.message,"err");}
  }});
  const add=btn("放入圖片",()=>upload.click(),"放入本機圖片，使用 ComfyUI input 保存");
  add.disabled=running||!!c.locked;
  if(c.pick) {
    pic.append(el("img",{src:typeof c.pick==="number"?galleryThumbUrl(c.pick):Board.artURL(c.pick),alt:"第 "+(i+1)+" 格",loading:"lazy",
      onclick:()=>go("press",i),onerror:e=>e.target.replaceWith(el("span",{},"圖檔不存在，請換候選圖"))}));
  }else {
    const mark=el("span",{class:"cb-mark"},String(i+1).padStart(2,"0"));
    pic.append(mark,el("span",{},c.what?.trim()?"已寫好畫面":"待填畫面"));
  }
  if(drawing.includes(i))pic.append(el("span",{class:"cb-state"},drawing[0]===i?"處理中":"等待中"));
  const bar=el("div",{class:"cb-takes"});
  for(const [j,t] of (c.takes||[]).entries()){
    const b=btn(String(j+1),()=>pickTake(c,t.id),"候選 "+(j+1)+(t.seed!=null?" · 種子 "+t.seed:""),"chip"+(t.id===c.pick?" on":""));
    b.setAttribute("aria-label",b.title);
    if(c.takes.length>1) {
      const thumbnail=el("img",{loading:"lazy",alt:"",src:typeof t.id==="number"?galleryThumbUrl(t.id):Board.artURL(t.id)});
      b.replaceChildren(thumbnail,el("span",{},String(j+1)));
    }
    b.disabled=running||!!c.locked;
    b.setAttribute("aria-pressed",String(t.id===c.pick));bar.append(b);
  }
  const draw=btn(c.pick?"重畫這格":"畫這格",()=>drawCards([i]),"只生成本格，保留其他格","akey sm go");
  draw.disabled=running||!!c.locked;
  const line=el("div",{class:"cb-tools"},upload,add,el("span",{class:"grow"}),draw);
  if(bar.childElementCount>1)header.after(pic,line,bar);
  else header.after(pic,line);
  const actions=el("div",{class:"cb-tools cb-edit"});
  const command=(label,fn,disabled)=>{const b=btn(label,fn,label,"chip");b.disabled=!!disabled;actions.append(b);};
  command("前移",()=>moveCard(i,i-1),!i);
  command("後移",()=>moveCard(i,i+1),i===v.length-1);
  command("插入",()=>{v.splice(i+1,0,blankPanel());arrange(v,true);},v.length>=CL.MAX_PANELS);
  command("拆格",()=>{
    const pos=card.querySelector("textarea").selectionStart;
    const what=c.what||"", k=pos>0&&pos<what.length?pos:Math.ceil(what.length/2);
    v.splice(i,1,{...c,what:what.slice(0,k)}, {...blankPanel(),who:[...(c.who||[])],what:what.slice(k)});
    arrange(v,true);
  },v.length>=CL.MAX_PANELS||c.locked);
  const next=v[i+1];
  command("併下格",()=>{
    v.splice(i,2,{...c,what:[c.what,next.what].filter(Boolean).join(" "),line:[c.line,next.line].filter(Boolean).join(" "),
      sfx:[c.sfx,next.sfx].filter(Boolean).join(" "),who:[...new Set([...(c.who||[]),...(next.who||[])])],
      takes:[...(c.takes||[]),...(next.takes||[])],pick:c.pick||next.pick});
    arrange(v,true);
  },!next||c.locked||next?.locked);
  command("移除",()=>{
    if((taken(c)||c.what||c.line||c.sfx)&&!confirm("移除第 "+(i+1)+" 格？不會刪圖檔。"))return;
    v.splice(i,1);arrange(v,true);
  },c.locked||v.length===1);
  card.append(actions);
  if(running)card.querySelectorAll("input,textarea,select,button").forEach(e=>e.disabled=true);
}
function initBoard(){
  press=Board.createPress({canvas:F("cbCanvas"),form:F("cbText"),note:F("cbNote"),project:()=>P,changed,busy:()=>running,choose:i=>go("board",i)});
  document.querySelectorAll("#cbSteps [data-step], #cbDesk [data-go]").forEach(b=>b.onclick=()=>go(b.dataset.step||b.dataset.go));
  F("cbSettings").onclick=()=>{
    if(innerWidth<1380&&!F("cmAssistant").hidden){
      comicChat.toggle(false);
      F("cbDesk").classList.toggle("cb-toggle",innerWidth<=1080);
    }else{
      F("cbDesk").classList.toggle("cb-toggle");
    }
    F("cbSettings").setAttribute("aria-expanded",String(!!F("cbSide").offsetWidth));
  };
  F("cbExport").onclick=async()=>{if(await save())await press.download();};
  F("cbChapter").oninput=e=>{P.book={id:bookId(P),page:numPage(P),chapter:e.target.value};changed();};
  F("cbPage").onchange=async e=>{
    const id=e.target.value;
    if(await save())await loadProjects(id);else refreshBook();
  };
  F("cbNewPage").onclick=async()=>{
    if(!P||running||!await save())return;
    const id=bookId(P), page=1+Math.max(1,...catalog.filter(p=>bookId(p)===id).map(numPage));
    const title=prompt("續頁名稱（沿用角色、畫風、模型和版型）",(catalog.find(p=>p.id===id)?.title||P.title)+" · "+page);
    if(!title?.trim())return;
    const doc=await api("/api/comic/project/new",{json:{copy_from:P.id,fresh:true,book:{id,page,chapter:P.book?.chapter||""},title:title.trim()}});
    await loadProjects(doc.id);go("story");
  };
  F("cbLines").onclick=async()=>{
    const lines=Board.storyLines(F("cmScript").value);
    if(!lines.length||lines.length>CL.MAX_PANELS)return toast("請輸入 1～8 行；長篇可用 AI 拆分鏡或新增下一頁","err");
    const v=visibleCards();
    if(v.some(c=>c.locked))return toast("先解除鎖定或另開下一頁，避免覆寫鎖定格","err");
    if(v.some(c=>c.what||c.line||c.sfx||taken(c))&&!confirm("重新拆格會替換本頁分鏡，圖庫原圖仍保留。繼續？"))return;
    await arrange(lines.map(l=>({...blankPanel(),...l})),lines.length!==n());go("board");
  };
  F("cbAdd").onclick=()=>arrange([...visibleCards(),blankPanel()],true);
  F("cbUndo").onclick=async()=>{if(undoBoard&&!running){Object.assign(P,undoBoard);undoBoard=null;await fillForm();changed();}};
  F("cbMissing").onclick=()=>drawCards(visibleCards().map((c,i)=>c.pick?-1:i).filter(i=>i>=0));
  F("cbAll").onclick=()=>drawCards(visibleCards().map((_,i)=>i),true);
}
