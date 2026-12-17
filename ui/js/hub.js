// 下載中心（2026-10-29，設計見 design\下載中心_設計.md；後端 server\api_hub.rs、modelhub.rs）：
// 來源（C 站／魔塔／RunningHub）→ 種類（LoRA、主模型、VAE、工作流）→ 關鍵字、底模（站內的家族）、排序 → 卡片。
// 下載進度：C 站的 LoRA 走 civitai.rs（ws 的 download 事件，key＝版本編號），其他走 /api/models/downloads（輪詢）。
// 下載清單（#hubDl，2026-12-08 網友：「下載一旦開始無法取消」「下載多個如果連結斷了也不好找」）：兩邊合在一起列，取消／重試／清除走 /api/downloads/*。
// 工作流：匯入生圖站（/api/hub/workflow 拿檔 → 設定頁的工作流匯入）；RunningHub 的還可以「在 RunningHub 跑」（花錢，先試算再問）。
import { $, $$, el, api, toast, fmtN, fmtBytes, store, openModal, makeDrop, pickFile, uploadFile } from "./util.js";
import { app } from "./state.js";
import * as models from "./models.js";
import { previewVideo } from "./loras.js";

const KIND_NAME = { lora: "LoRA", model: "主模型", vae: "VAE", workflow: "工作流" };
const SRC_SHORT = { civitai: "C 站", modelscope: "魔塔", runninghub: "RunningHub" };
const SORTS = {
  civitai: [["downloads", "下載最多"], ["rating", "評價最高"], ["newest", "最新"]],
  modelscope: [["popular", "熱門"], ["newest", "最新"], ["recommend", "推薦"], ["stars", "收藏最多"]],
  runninghub: [],
};
const MACHINE = { default: "24GB", plus: "48GB", ultra: "84GB" };

let SRC = [], FAMS = [];
let cur = { source: store.get("hubSrc", "civitai"), kind: store.get("hubKind", "lora") };
let next = null, loaded = false, srcLoaded = null, seq = 0;
const shown = new Set(); // 這次搜尋已經畫過的 id：魔塔「推薦」「收藏最多」翻頁會重複送同一筆（2026-10-30 實測），不再畫第二張
let TAGS = null, tag = ""; // 魔塔的分類標籤（網頁版上面那排「寫實攝影、二次元…」），tag＝現在選的（空＝全部）
const civKeys = new Map(); // C 站 LoRA 下載：版本編號 → 卡片
const dlIds = new Map();   // /api/models/downloads 的 id → 卡片
let dlTimer = null;

export function init() {
  $("#hubSrc").addEventListener("click", (e) => { const b = e.target.closest("button[data-src]"); if (b && !b.disabled) pickSource(b.dataset.src); });
  $("#hubKind").addEventListener("click", (e) => { const b = e.target.closest("button[data-kind]"); if (b && !b.disabled) pickKind(b.dataset.kind); });
  $("#hubGo").onclick = () => search(false);
  $("#hubQ").onkeydown = (e) => { if (e.key === "Enter") search(false); };
  $("#hubAll").onchange = () => { fillFams(); search(false); };
  for (const id of ["#hubFam", "#hubSort", "#hubNsfw", "#hubNoPaid"]) $(id).onchange = () => search(false);
  $("#hubMore").onclick = () => search(true);
  $("#hubDlClear").onclick = async (e) => {
    e.preventDefault();
    try { await api("/api/downloads/clear", { json: {} }); } catch (err) { toast(err.message, "err"); }
    refreshDl();
  };
  initRun();
  // 設定頁匯入工作流後，缺的模型「到下載中心找」
  app.hubFind = find;
}

async function loadSources() {
  if (!srcLoaded) srcLoaded = api("/api/hub/sources").then((r) => { SRC = r.sources; FAMS = r.families; }).catch((e) => { srcLoaded = null; throw e; });
  return srcLoaded;
}

export async function show() {
  try { await loadSources(); } catch (e) { $("#hubNote").textContent = "讀不到下載中心的來源：" + e.message; return; }
  if (!SRC.some((s) => s.id === cur.source)) cur.source = "civitai";
  paintBar();
  if (!loaded) search(false);
  refreshDl();
}

const srcOf = (id) => SRC.find((s) => s.id === id);

function pickSource(id) {
  if (cur.source === id) return;
  cur.source = id;
  store.set("hubSrc", id);
  paintBar();
  search(false);
}

function pickKind(k) {
  if (cur.kind === k) return;
  cur.kind = k;
  store.set("hubKind", k);
  paintBar();
  search(false);
}

/** 上面兩排鋼琴鍵、底模、排序、成人內容：照現在的來源和種類 */
function paintBar() {
  const s = srcOf(cur.source);
  if (!s) return;
  if (!s.kinds.includes(cur.kind)) cur.kind = s.kinds[0];
  for (const b of $$("#hubSrc button")) { const on = b.dataset.src === cur.source; b.classList.toggle("on", on); b.setAttribute("aria-selected", String(on)); }
  for (const b of $$("#hubKind button")) {
    const k = b.dataset.kind, has = s.kinds.includes(k), on = k === cur.kind;
    b.disabled = !has;
    b.title = has ? "" : `${SRC_SHORT[s.id]}沒有${KIND_NAME[k]}可以搜`;
    b.classList.toggle("on", on);
    b.setAttribute("aria-selected", String(on));
  }
  const famOn = cur.kind !== "workflow";
  $("#hubFamBox").hidden = !famOn;
  fillFams();
  const sorts = SORTS[cur.source] || [];
  const keep = $("#hubSort").value;
  $("#hubSort").replaceChildren(...sorts.map(([v, t]) => el("option", { value: v }, t)));
  if (sorts.some(([v]) => v === keep)) $("#hubSort").value = keep;
  $("#hubSort").hidden = !sorts.length;
  $("#hubNsfwBox").hidden = cur.source !== "civitai";
  $("#hubNoPaidBox").hidden = cur.source !== "civitai" || cur.kind === "workflow";
  paintTags();
  $("#hubQ").placeholder = cur.source === "runninghub" ? "搜尋 RunningHub 的工作流（中文關鍵字就可以）"
    : cur.source === "modelscope" ? `搜尋魔塔的${KIND_NAME[cur.kind]}（中英文都可以）` : `搜尋 C 站的${KIND_NAME[cur.kind]}（英文關鍵字較準）`;
}

/** 魔塔的分類標籤：第一次切到魔塔才去讀清單；按一下篩、再按一下取消 */
async function paintTags() {
  const box = $("#hubTags"), on = cur.source === "modelscope" && cur.kind !== "workflow";
  box.hidden = true;
  if (!on) return;
  if (!TAGS) {
    try { TAGS = (await api("/api/hub/tags?source=modelscope")).tags || []; } catch { TAGS = []; }
    if (cur.source !== "modelscope" || cur.kind === "workflow") return;
  }
  const chip = (t, label) => el("button", { class: "chip" + (tag === t ? " on" : ""), type: "button", "aria-pressed": String(tag === t),
    onclick: () => { tag = t && tag !== t ? t : ""; paintTags(); search(false); } }, label);
  box.replaceChildren(chip("", "全部分類"), ...TAGS.map((t) => chip(t.tag, t.label)));
  box.hidden = !TAGS.length;
}

/** 底模選單：預設只列生圖站內建畫得了的；勾「也顯示生圖站用不了的」才有其他家族和「不限」 */
function fillFams() {
  const sel = $("#hubFam"), all = $("#hubAll").checked;
  const keep = sel.options.length ? sel.value : "anima"; // 空字串＝不限底模
  const list = FAMS.filter((f) => all || f.usable);
  sel.replaceChildren(...(all ? [el("option", { value: "" }, "不限底模")] : []),
    ...list.map((f) => el("option", { value: f.id }, f.usable ? f.label : `${f.label}（生圖站用不了）`)));
  sel.value = list.some((f) => f.id === keep) || (all && keep === "") ? keep : (list.find((f) => f.id === "anima") || list[0])?.id || "";
}

function note() {
  const s = srcOf(cur.source), fam = FAMS.find((f) => f.id === $("#hubFam").value);
  const parts = [];
  if (cur.source === "civitai") parts.push(cur.kind === "workflow" ? "C 站的工作流：按「匯入生圖站」會下載工作流檔、交給設定頁的工作流匯入。" : "下載後照底模分開存放，LoRA 的觸發詞、預覽圖也會一起存好。");
  if (cur.source === "modelscope") parts.push("魔塔在中國大陸不用梯子就能下載。按「選檔案」看這個模型有哪些檔，最大的通常是主檔。");
  if (cur.source === "modelscope" && ["recommend", "stars"].includes($("#hubSort").value)) parts.push("魔塔的「推薦」「收藏最多」排序翻頁時會重複、跳過一些（網站本身也一樣），要一筆不漏看完請選「熱門」或「最新」。");
  if (cur.source === "modelscope" && cur.kind !== "workflow" && fam?.id === "anima") parts.push("魔塔沒有 Anima 這個底模，作者什麼都標：這裡列的是名字或說明有 anima 的，名字明寫別的底模的不算。兩邊都沒寫 anima 的，勾「也顯示生圖站用不了的」、底模選「不限底模」再用關鍵字找。");
  if (cur.source === "runninghub") parts.push("RunningHub 只有工作流（模型在它們的雲端機器上）：可以匯進生圖站，或直接送到 RunningHub 跑（照秒扣 RH 幣）。");
  if (cur.kind !== "workflow" && fam && !fam.usable) parts.push(`${fam.label}生圖站內建的流程畫不了，下載後要配匯入的工作流才用得到（影片的到「設定 → 影片模型」匯入）。`);
  if (cur.kind !== "workflow" && fam?.id === "h3") parts.push("H3 的主模型、LoRA 下載後到 H3 影片台的進階設定選；生成頁「動起來」的影片模型也選得到主模型。");
  if (cur.source === "civitai" && !s?.has_key) parts.push("有些模型要登入才能下載：到設定頁填 Civitai API key。");
  if (cur.source === "runninghub" && !s?.has_key) parts.push("要先填 RunningHub 的 API Key（H3 影片台「在哪跑 → RunningHub」）才能匯入或跑。");
  $("#hubNote").textContent = parts.join("");
}

async function search(append) {
  loaded = true;
  const my = ++seq;
  if (!append) { $("#hubGrid").replaceChildren(); next = null; shown.clear(); $("#hubGrid").closest(".lib-scroll").scrollTop = 0; }
  note();
  const qs = new URLSearchParams({ source: cur.source, kind: cur.kind, q: $("#hubQ").value.trim() });
  if (cur.kind !== "workflow" && $("#hubFam").value) qs.set("family", $("#hubFam").value);
  if (!$("#hubSort").hidden && $("#hubSort").value) qs.set("sort", $("#hubSort").value);
  if (cur.source === "civitai") qs.set("nsfw", $("#hubNsfw").checked ? 1 : 0);
  if (cur.source === "modelscope" && cur.kind !== "workflow" && tag) qs.set("tag", tag);
  if (append && next != null) qs.set(cur.source === "civitai" ? "cursor" : "page", next);
  $("#hubMore").hidden = true;
  const loading = el("div", { class: "muted pad" }, "搜尋中…");
  $("#hubGrid").append(loading);
  try {
    const r = await api("/api/hub/search?" + qs, { timeout: 90000 });
    if (my !== seq) return; // 切了來源或種類：舊的結果不要了
    loading.remove();
    next = r.next ?? null;
    // 一張卡片畫壞（來源的資料長得不一樣）只影響那一張，不要讓後面的全部不見
    for (const it of r.items) {
      if (shown.has(it.id)) continue;
      if (hidePaid(it)) continue;
      shown.add(it.id);
      try { $("#hubGrid").append(card(it)); }
      catch (e) { console.error("下載中心：卡片畫不出來", it, e); $("#hubGrid").append(el("div", { class: "card muted pad" }, `這一筆顯示不出來：${e.message}`)); }
    }
    if (!append && r.items.length && r.items.every(hidePaid)) $("#hubGrid").append(el("div", { class: "muted pad" }, "這一頁都是付費版本（勾著「不顯示付費」）：按「載入更多」看下一頁，或取消勾選。"));
    if (!r.items.length && !append) $("#hubGrid").append(el("div", { class: "muted pad" }, qs.has("tag")
      ? "這個分類下沒有找到：魔塔只有一小部分模型有標分類，換「全部分類」或別的底模試試。" : "沒有找到，換個關鍵字或底模試試。"));
    $("#hubMore").hidden = next == null;
  } catch (e) {
    if (my !== seq) return;
    if (loading.parentNode) loading.replaceChildren(el("span", {}, e.message), " ", el("button", {type:"button", class:"akey sm", onclick:()=>{ loading.remove(); search(append); }}, "重試"));
    else $("#hubGrid").append(el("div", { class: "muted pad" }, e.message));
  }
}

// ---------------------------------------------------------------- 卡片
// C 站付費版本（後端 modelhub::civitai_paid）：{permanent: true}＝一直要付費；{permanent: false, ends}＝早鳥付費，ends 之後免費。API 沒有價錢
const paidDate = (p) => { const d = new Date(p.ends); return isNaN(d) ? "" : `${d.getMonth() + 1}/${d.getDate()}`; };
const paidLabel = (p) => (p.permanent ? "付費" : `早鳥付費・${paidDate(p)} 後免費`);
const paidTip = (p) => (p.permanent
  ? "C 站的付費版本：要先在網站上用 Buzz 買下才下載得到（價錢在 C 站模型頁）"
  : `C 站的早鳥（Early Access）版本：${paidDate(p)} 以前要先在網站上用 Buzz 買下才下載得到，之後免費（價錢在 C 站模型頁）`);
/** 「不顯示付費」勾著：全部版本都付費的不列 */
const hidePaid = (it) => $("#hubNoPaid").checked && it.source === "civitai" && it.versions?.length && it.versions.every((v) => v.paid);

function badges(it) {
  const out = [el("span", { class: "badge src" }, SRC_SHORT[it.source] || it.source)];
  if (it.kind !== "workflow") {
    if (it.family_guess) out.push(el("span", { class: "badge ok", title: `魔塔沒有 Anima 這個底模標籤，作者標的是「${it.base}」；看名字或說明猜是 Anima，下載後生圖站會看檔頭再確認` }, `${it.family_label}？`));
    else if (it.family_label) out.push(el("span", { class: "badge " + (it.usable ? "ok" : "no"), title: it.usable ? "生圖站內建的流程畫得了" : "生圖站內建的流程畫不了，要配匯入的工作流" }, it.usable ? it.family_label : `${it.family_label}・生圖站用不了`));
    else if (it.base) out.push(el("span", { class: "badge no", title: "生圖站不認得這個底模" }, `${it.base}・生圖站用不了`));
  } else if (it.base && it.source === "runninghub") out.push(el("span", { class: "badge" }, it.base));
  if (it.nsfw) out.push(el("span", { class: "badge nsfw" }, "成人"));
  return el("div", { class: "hub-badges" }, ...out);
}

const isClip = i => i.type==="video" || /\.(mp4|webm)(?:[?#]|$)/i.test(i.url);
function samples(it) {
  const images = (it.images || []).filter(i=>i?.url);
  if (it.cover && !images.some(i=>i.url===it.cover)) images.unshift({url:it.cover,nsfw:it.cover_nsfw || 1});
  return images;
}

// 卡片按封面優先，放大時仍照作者順序。壞掉的縮圖換下一張，不連帶影響模型下載。
function paintCover(c) {
  const v = c.ver;
  const it = v?.images ? {...c.it, images:v.images, cover:v.cover, cover_nsfw:v.cover_nsfw,
    base:v.base || c.it.base, triggers:v.triggers || c.it.triggers} : c.it;
  const box = c.cover;
  const all = samples(it);
  const ordered = all.slice().sort((a,b) => Number(b.url===it.cover)-Number(a.url===it.cover));
  function show(index) {
    const item = ordered[index];
    box.className = item ? "ph zoom" : "ph none";
    box.title = item ? "看樣張大圖" : "";
    box.onclick = item ? () => view(it) : null;
    if (!item) { box.replaceChildren("沒有預覽圖"); return; }
    box.classList.toggle("blur", !!app.state?.settings?.blur_nsfw && (item.nsfw || 1) > 1);
    box.classList.toggle("has-clip", isClip(item));
    const preview = isClip(item) ? previewVideo(item.url)
      : el("img",{class:"ph-img",loading:"lazy",alt:"",src:item.url});
    preview.onerror = () => { if (box.firstElementChild===preview) show(index+1); };
    box.replaceChildren(preview);
  }
  show(0);
}

function card(it) {
  const c = { it, cover:el("div"), ft: el("div", { class: "ft" }), trig: el("div", { class: "trig" }), sel: null };
  const stat = [it.author, it.downloads ? (it.source === "runninghub" ? `跑過 ${fmtN(it.downloads)} 次` : `下載 ${fmtN(it.downloads)}`) : "", it.gens ? `生圖 ${fmtN(it.gens)}` : "",
    it.likes ? `👍 ${fmtN(it.likes)}` : "", it.size ? fmtBytes(it.size) : ""].filter(Boolean).join("・");
  const body = el("div", { class: "bd" },
    el("div", { class: "t" }, it.name || it.id),
    el("div", { class: "st" }, stat),
    badges(it));
  if (it.source === "civitai" && it.kind !== "workflow") civitaiPart(c, body);
  else if (it.source === "modelscope") msPart(c, body);
  else flowPart(c);
  if (it.description) body.append(el("div", { class: "st hub-desc", title: it.description }, it.description));
  body.append(c.trig, c.ft);
  paintCover(c);
  return el("div", { class:"card" }, c.cover, body);
}

/** 點封面：樣張大圖（C 站、魔塔最多 6 張）、觸發詞、說明，跟在網站上點進模型頁差不多 */
function view(it) {
  const imgs = samples(it);
  const blur = app.state?.settings?.blur_nsfw;
  const big = (u) => String(u).replace("/width=450/", "/width=1024/").replace("resize,w_500", "resize,w_1200");
  $("#hubViewTitle").textContent = it.name || it.id;
  $("#hubViewMeta").textContent = [SRC_SHORT[it.source], it.author, it.base, it.gens ? `生圖 ${fmtN(it.gens)}` : "", it.downloads ? `下載 ${fmtN(it.downloads)}` : ""].filter(Boolean).join("・");
  $("#hubViewImgs").replaceChildren(...imgs.map(i=>{
    const hidden = blur && (i.nsfw || 1)>1;
    const attrs = {class:hidden ? "blur" : "", title:hidden ? "點一下取消模糊" : null,
      onclick:e=>e.currentTarget.classList.remove("blur")};
    if (isClip(i)) {
      const video = previewVideo(i.url,attrs,true);
      video.onerror = () => video.replaceWith(el("div",{class:"muted sm"},"無法播放這段預覽"));
      return video;
    }
    const img = el("img", {src:big(i.url), loading:"lazy", alt:"", ...attrs});
    img.onerror = () => {
      if (img.getAttribute("src")!==i.url) img.src=i.url;
      else img.replaceWith(el("div",{class:"muted sm"},"這張樣圖無法載入"));
    };
    return img;
  }));
  const tw = it.triggers?.length ? "觸發詞：" + it.triggers.join(", ") : "";
  $("#hubViewText").replaceChildren(...[tw, it.description].filter(Boolean).map((t) => el("p", {}, t)), link(it));
  openModal("#hubView");
}

const link = (it) => el("a", { class: "icon", href: it.url, target: "_blank", rel: "noopener", title: `在${SRC_SHORT[it.source]}開啟` }, "↗");

/** C 站 LoRA／主模型／VAE：版本選單（同一個模型有好幾個版本）、檔案選單（一個版本有好幾個模型檔，例如 fp16／fp32） */
function civitaiPart(c, body) {
  const it = c.it, vs = it.versions || [];
  // 「不顯示付費」勾著、而且有免費版本：預設選免費的
  c.ver = ($("#hubNoPaid").checked && vs.find((v) => !v.paid)) || vs[0];
  const chooseFile = () => {
    const fs = (c.ver?.files || []).filter((f) => /\.(safetensors|ckpt|pt|pth|bin|gguf|sft)$/i.test(f.name || ""));
    c.files = fs.length ? fs : c.ver?.files || [];
    c.file = c.files.find((f) => f.primary) || c.files[0];
    c.fileSel?.remove();
    c.fileSel = c.files.length > 1
      ? el("select", { class: "sm", title: "選要下載的檔", onchange: (e) => { c.file = c.files[+e.target.value]; paint(); } },
        ...c.files.map((f, i) => el("option", { value: i, selected: f === c.file }, `${f.name}${f.size ? "（" + fmtBytes(f.size) + "）" : ""}`)))
      : null;
    // 第一次是在 card() 把觸發詞那行接上去之前呼叫的：那時先接在最後（card() 之後才接的觸發詞會排在它後面）
    if (c.fileSel) body.insertBefore(c.fileSel, c.trig.parentNode === body ? c.trig : null);
  };
  const paint = () => {
    // 付費標籤跟著目前選的版本走（同一個模型常是新版早鳥付費、舊版免費）
    c.paidB?.remove();
    c.paidB = null;
    const hb = body.querySelector(".hub-badges");
    if (c.ver?.paid && hb) {
      c.paidB = el("span", { class: "badge paid", title: paidTip(c.ver.paid) }, paidLabel(c.ver.paid));
      hb.insertBefore(c.paidB, hb.querySelector(".badge.nsfw"));
    }
    c.ft.replaceChildren();
    if (c.ver?.installed) c.ft.append(el("span", { class: "badge ok" }, "已安裝"));
    else if (c.file) c.ft.append(el("button", { class: "btn sm primary", type: "button", title: c.ver?.paid ? paidTip(c.ver.paid) : "", onclick: () => download(c, c.ver, c.file) },
      `${c.ver?.paid ? "付費版・" : ""}下載（${c.file.size ? fmtBytes(c.file.size) : "?"}）`));
    else c.ft.append(el("span", { class: "muted sm" }, "這個版本沒有檔案"));
    c.ft.append(link(it));
    const tw = c.ver?.triggers || [];
    c.trig.textContent = tw.length ? "觸發詞：" + tw.slice(0, 6).join(", ") : "";
  };
  c.paint = paint;
  if (vs.length > 1) {
    body.append(el("select", { class: "sm", title: "選擇版本", onchange: (e) => { c.ver = vs.find((v) => String(v.id) === e.target.value); chooseFile(); paint(); paintCover(c); } },
      ...vs.map((v) => el("option", { value: v.id, selected: v === c.ver }, `${v.name}${v.published ? "（" + v.published + "）" : ""}${v.base ? "・" + v.base : ""}${v.paid ? "・" + paidLabel(v.paid) : ""}${v.installed ? " ✓" : ""}`))));
  }
  chooseFile();
  for (const v of vs) civKeys.set(String(v.id), c);
  paint();
}

/** 魔塔：檔案清單要另外查（按「選檔案」） */
function msPart(c) {
  const it = c.it;
  c.trig.textContent = it.triggers?.length ? "觸發詞：" + it.triggers.slice(0, 6).join(", ") : "";
  c.paint = () => {
    c.ft.replaceChildren();
    if (c.done) c.ft.append(el("span", { class: "badge ok" }, "已安裝"));
    else if (!c.files) c.ft.append(el("button", { class: "btn sm primary", type: "button", onclick: () => msFiles(c) }, it.installed ? "選檔案（這台有其中一個）" : "選檔案"));
    else if (!c.files.length) c.ft.append(el("span", { class: "muted sm" }, "這個模型沒有模型檔"));
    else {
      const sel = el("select", { class: "sm", title: "選要下載的檔" },
        ...c.files.map((f, i) => el("option", { value: i, selected: f.primary }, `${f.installed ? "✓ " : ""}${f.name}（${fmtBytes(f.size)}）`)));
      const go = el("button", { class: "btn sm primary", type: "button" }, "下載");
      go.onclick = () => { const f = c.files[+sel.value]; if (f.installed && !confirm(`這台電腦已經有「${f.name}」了，還要再下載一次嗎？`)) return; download(c, null, f); };
      c.ft.append(sel, go);
    }
    c.ft.append(link(it));
  };
  c.paint();
}

async function msFiles(c) {
  c.ft.replaceChildren(el("span", { class: "muted sm" }, "讀檔案清單…"));
  try {
    c.files = (await api("/api/hub/files?" + new URLSearchParams({ source: "modelscope", id: c.it.id }), { timeout: 60000 })).files;
    c.files.sort((a, b) => (b.primary - a.primary) || (b.size || 0) - (a.size || 0));
  } catch (e) { toast(e.message, "err"); c.files = null; }
  c.paint();
}

/** 工作流卡片：匯入生圖站；RunningHub 的多「在 RunningHub 跑」 */
function flowPart(c) {
  const it = c.it;
  c.ft.append(el("button", { class: "btn sm primary", type: "button", onclick: (e) => importFlow(it, e.target) }, "匯入生圖站"));
  if (it.source === "runninghub") c.ft.append(el("button", { class: "btn sm", type: "button", title: "直接送到 RunningHub 的雲端機器跑，照秒扣 RH 幣；成品進圖庫", onclick: () => openRun(it) }, "在 RunningHub 跑"));
  c.ft.append(link(it));
}

// ---------------------------------------------------------------- 下載
function setBar(c, frac, text) {
  let bar = c.ft.querySelector(".bar > div"), lab = c.ft.querySelector(".sub");
  if (!bar) {
    c.ft.replaceChildren(el("div", { class: "bar", style: "flex:1" }, el("div")), el("span", { class: "sub" }, ""),
      el("button", { class: "btn sm", type: "button", title: "停止下載（已經下載的部分會刪掉）", onclick: () => c.dl && cancelDl(c.dl.source, c.dl.id) }, "取消"), link(c.it));
    bar = c.ft.querySelector(".bar > div"); lab = c.ft.querySelector(".sub");
  }
  bar.style.width = `${Math.round(100 * frac)}%`;
  lab.textContent = text;
}

async function download(c, ver, f) {
  const it = c.it;
  const fam = ver?.family || it.family, usable = ver ? ver.usable : it.usable;
  if (!usable && !confirm(`「${it.name}」的底模（${ver?.base || it.base || "不明"}）生圖站內建的流程畫不了，下載後只能配匯入的工作流用。還是要下載嗎？`)) return;
  // 付費版本：生圖站不會幫你花 Buzz；沒在 C 站買過就會下載失敗
  if (ver?.paid && !confirm(`「${it.name}」的「${ver.name}」是 C 站的${ver.paid.permanent ? "付費版本" : `早鳥版本（${paidDate(ver.paid)} 以前要付費，之後免費）`}。\n要先在 C 站模型頁用 Buzz 買下，生圖站才下載得到；沒買會下載失敗。生圖站不會幫你花 Buzz。\n\n已經買過了，要下載嗎？`)) return;
  const body = { source: it.source, id: it.id, kind: it.kind, family: fam || "", base: ver?.base || it.base || "", version: ver?.id ?? null, title: it.name,
    images: it.source==="modelscope" && it.kind==="lora" ? it.images : undefined,
    triggers: ver?.triggers || it.triggers || [], file: { name: f.name, path: f.path, size: f.size, sha256: f.sha256, url: f.url } };
  try {
    const r = await api("/api/hub/download", { json: body });
    c.dl = r.via === "civitai" ? { source: "civitai", id: String(r.key) } : { source: "models", id: r.id };
    setBar(c, 0, "準備中");
    if (r.via === "civitai") civKeys.set(String(r.key), c);
    else { dlIds.set(r.id, c); pollDl(); }
    refreshDl();
  } catch (e) { toast(e.message, "err"); }
}

/** 下載好之後去哪裡用：H3 在影片台選；內建流程用不到的（別的影片模型、SD 1.5、Flux…）要匯入工作流，不然使用者以為裝了沒用 */
function doneTip(c) {
  const fam = c.ver?.family || c.it.family, usable = c.ver ? c.ver.usable : c.it.usable, lora = c.it.kind === "lora";
  if (fam === "h3") return lora ? "：到 H3 影片台的進階設定加 LoRA" : "：到 H3 影片台的進階設定、或生成頁「動起來」的影片模型選它";
  if (!usable) return "。內建流程用不到它：要匯入用它的工作流（生圖在「設定 → 模型與工作流」，影片在「設定 → 影片模型」）";
  return lora ? "，LoRA 清單裡可以用了" : "";
}

function finish(c, ok, msg) {
  if (msg === "已取消") { toast(`已取消下載「${c.it.name}」`); c.paint?.(); return; }
  if (ok) {
    if (c.ver) c.ver.installed = true;
    c.done = true;
    toast(`「${c.it.name}」下載好了${doneTip(c)}`, "ok");
    app.refreshState();
  } else toast(`下載失敗：${msg}`, "err");
  c.paint?.();
}

async function pollDl() {
  clearTimeout(dlTimer);
  let list;
  try { list = (await api("/api/models/downloads")).downloads; } catch { dlTimer = setTimeout(pollDl, 2000); return; }
  for (const [id, c] of dlIds) {
    const d = list.find((x) => x.id === id);
    if (!d) continue;
    if (d.status === "run") { setBar(c, d.total ? d.done / d.total : 0, d.total ? `${fmtBytes(d.done)} / ${fmtBytes(d.total)}` : fmtBytes(d.done)); continue; }
    dlIds.delete(id);
    if (d.status === "cancelled") finish(c, false, "已取消");
    else if (d.status === "done") finish(c, true);
    else if (d.status === "need_kind") finish(c, false, "看不出是哪一種模型：到設定頁「模型與工作流」手動指定分類再放");
    else finish(c, false, d.error || "失敗");
  }
  if (dlIds.size) dlTimer = setTimeout(pollDl, 1000);
}

// ---------------------------------------------------------------- 下載清單
const SRC_DL = { civitai: "C 站 LoRA", models: "模型檔" };
const STATUS_ZH = { starting: "準備中", downloading: "下載中", run: "下載中", done: "完成", error: "失敗", cancelled: "已取消", need_kind: "要指定分類" };
let dlListTimer = null;

async function cancelDl(source, id) {
  if (!confirm("停止這個下載？已經下載的部分會刪掉。")) return;
  try { await api("/api/downloads/cancel", { json: { source, id } }); toast("已送出取消"); } catch (e) { toast(e.message, "err"); }
  refreshDl();
}

async function retryDl(source, id) {
  try {
    const r = await api("/api/downloads/retry", { json: { source, id } });
    // 重試的新編號：卡片還在畫面上的話接著顯示進度
    if (source === "models" && dlIds.has(id)) { const c = dlIds.get(id); dlIds.delete(id); dlIds.set(r.id, c); c.dl = { source, id: r.id }; pollDl(); }
    else if (source === "models") { /* 卡片不在了：清單照樣看得到進度 */ }
    toast("重新下載中（之前下載的部分會接著用）", "ok");
  } catch (e) { toast(e.message, "err"); }
  refreshDl();
}

/** 兩份清單合起來畫；有下載中的就每秒更新 */
let dlSeq = 0;
export async function refreshDl() {
  const mine = ++dlSeq;
  clearTimeout(dlListTimer);
  let civ = [], mod = [];
  try { [civ, mod] = await Promise.all([api("/api/downloads"), api("/api/models/downloads").then((r) => r.downloads || [])]); }
  catch { if (mine === dlSeq) dlListTimer = setTimeout(refreshDl, 3000); return; }
  if (mine !== dlSeq) return;
  const rows = [
    ...civ.map((d) => ({ source: "civitai", id: String(d.key), name: d.name || d.file || `版本 ${d.key}`, file: d.file, status: d.status, done: d.done, total: d.total, error: d.error, started: d.started || 0 })),
    ...mod.map((d) => ({ source: "models", id: d.id, route:d.source, hosts:d.sources, pending:d.switch_to, rate:d.rate, routeNote:d.source_note, name: d.name || d.url, file: null, status: d.status, done: d.done, total: d.total, error: d.error, started: d.started || 0 })),
  ].sort((a, b) => b.started - a.started);
  paintDl(rows);
  if (rows.some((r) => ["starting", "downloading", "run"].includes(r.status))) dlListTimer = setTimeout(refreshDl, 1000);
}

function paintDl(rows) {
  const box = $("#hubDl");
  box.hidden = !rows.length;
  const running = rows.filter((r) => ["starting", "downloading", "run"].includes(r.status)).length;
  const failed = rows.filter((r) => r.status === "error").length;
  $("#hubDlSum").textContent = [running && `下載中 ${running}`, failed && `失敗 ${failed}`, `共 ${rows.length} 筆`].filter(Boolean).join("・");
  if (failed && !box.open) box.open = true;
  $("#hubDlList").replaceChildren(...rows.map((r) => {
    const live = ["starting", "downloading", "run"].includes(r.status);
    const frac = r.total ? Math.min(1, (r.done || 0) / r.total) : 0;
    const size = r.total ? `${fmtBytes(r.done || 0)} / ${fmtBytes(r.total)}` : r.done ? fmtBytes(r.done) : "";
    const rate=r.rate>0?(r.rate<1024?Math.ceil(r.rate)+" B/s":r.rate<1048576?Math.round(r.rate/1024)+" KB/s":(r.rate/1048576).toFixed(1)+" MB/s"):"";
    const st = live ? [r.routeNote||STATUS_ZH[r.status], size,r.route,rate].filter(Boolean).join("　") : r.status === "error" ? `失敗：${r.error || ""}` : STATUS_ZH[r.status] || r.status;
    const act = live
      ? el("button", { class: "btn sm", type: "button", onclick: () => cancelDl(r.source, r.id) }, "取消")
      : ["error", "cancelled"].includes(r.status) ? el("button", { class: "btn sm primary", type: "button", title: "之前下載的部分還在的話會接著下載", onclick: () => retryDl(r.source, r.id) }, "重試") : el("span");
    return el("div", { class: "hub-dl-row" + (r.status === "error" ? " err" : r.status === "done" ? " ok" : "") },
      el("div", { class: "nm", title: r.file || r.name }, el("span", { class: "muted sm" }, SRC_DL[r.source] + "　"), r.name),
      el("div", {}, live ? el("div", { class: "bar" }, el("div", { style: `width:${Math.round(100 * frac)}%` })) : null, el("div", { class: "st", title: st }, st)),
      live && r.hosts?.length>1 ? el("div",{class:"row gap wrap"},el("button",{
        class:"btn sm",type:"button",title:"手動選擇續傳來源",disabled:!!r.pending,
        onclick:async()=>{
          const choices=r.hosts.filter(x=>x!==r.route);
          const box=document.createElement("dialog");
          box.className="dl-switch";
          const close=()=>box.close();
          box.append(el("b",{},"選擇續傳來源"),el("div",{class:"muted sm"},r.name));
          for(const host of choices)box.append(el("button",{class:"akey",type:"button",onclick:async()=>{
            close();
            try{await api("/api/downloads/source",{json:{id:r.id,host}});toast("準備改用 "+host);}
            catch(e){toast(e.message,"err");}
          }},host==="www.modelscope.cn"?"魔搭 · "+host:host));
          box.append(el("button",{class:"akey sm",type:"button",onclick:close},"返回"));
          box.onclose=()=>box.remove();
          document.body.append(box);box.showModal();
        }
      },r.pending?"切換中":"換來源"),act):act);
  }));
}

/** ws 的 download（civitai.rs：C 站 LoRA） */
export function onDownload(m) {
  const c = civKeys.get(String(m.key));
  if (m.status !== "downloading") refreshDl(); // 進度交給清單自己每秒更新
  if (m.status === "cancelled") { if (c) finish(c, false, "已取消"); return; }
  if (m.status === "done") { if (c) { c.ver = c.it.versions?.find((v) => String(v.id) === String(m.key)) || c.ver; finish(c, true); } else { toast(`「${m.name}」下載完成`, "ok"); app.refreshState(); } }
  else if (m.status === "error") { if (c) finish(c, false, m.error); else toast(`下載失敗：${m.error}`, "err"); }
  else if (c && m.total) setBar(c, m.done / m.total, `${Math.round((100 * m.done) / m.total)}%`);
}

// ---------------------------------------------------------------- 工作流匯入
async function importFlow(it, btn) {
  btn.disabled = true;
  try {
    const r = await api("/api/hub/workflow", { json: { source: it.source, id: it.id, version: it.versions?.[0]?.id ?? null }, timeout: 180000 });
    app.showPage("settings");
    await models.importData(r.file_name, r.data_b64, String(it.name || r.file_name).replace(/[\\/:*?"<>|]/g, " ").trim().slice(0, 60));
  } catch (e) { toast(e.message, "err"); }
  finally { btn.disabled = false; }
}

/** 設定頁／讀圖片參數「到下載中心找」：用檔名去 C 站或魔塔搜（不限底模） */
export async function find(name, kind, source = "civitai") {
  try { await loadSources(); } catch { /* show() 會講 */ }
  cur.source = ["civitai", "modelscope", "runninghub"].includes(source) ? source : "civitai";
  cur.kind = ["lora", "model", "vae"].includes(kind) ? kind : "model";
  $("#hubAll").checked = true;
  $("#hubQ").value = String(name).replace(/\.[^.]+$/, "").replace(/[_]+/g, " ").trim();
  loaded = true; // show() 不要再自己搜一次
  app.showPage("civitai");
  paintBar();
  $("#hubFam").value = "";
  search(false);
}

// ---------------------------------------------------------------- 在 RunningHub 跑
let run = null; // {it, dry, image, task}

function initRun() {
  makeDrop($("#hubRunDrop"), setRunImage);
  $("#hubRunPick").onclick = async () => { const f = await pickFile("image/*"); if (f) setRunImage(f); };
  $("#hubRunGo").onclick = sendRun;
  $("#hubRunStop").onclick = async () => {
    if (!run?.task) return;
    try { await api("/api/hub/rh_stop", { json: { task: run.task } }); } catch (e) { toast(e.message, "err"); }
  };
}

async function setRunImage(f) {
  if (!run) return;
  try {
    const r = await uploadFile(f);
    run.image = r.name;
    $("#hubRunImg").src = `/input/${encodeURIComponent(r.name)}`;
    $("#hubRunDrop").classList.add("has");
  } catch (e) { toast(e.message, "err"); }
}

async function openRun(it) {
  if (run?.task) { openModal("#hubRunModal"); return toast("上一個還在跑：等它跑完或按停止", "err"); }
  run = { it, dry: null, image: null, task: null };
  $("#hubRunTitle").textContent = `在 RunningHub 跑：${it.name}`;
  $("#hubRunInfo").textContent = "讀這個工作流…";
  $("#hubRunPromptBox").hidden = $("#hubRunDrop").hidden = true;
  $("#hubRunPrompt").value = "";
  $("#hubRunDrop").classList.remove("has");
  $("#hubRunMsg").textContent = "";
  $("#hubRunGo").disabled = true;
  $("#hubRunStop").hidden = true;
  openModal("#hubRunModal");
  try {
    const d = await api("/api/hub/rh_run", { json: { id: it.id, dry: true }, timeout: 90000 });
    if (run?.it !== it) return;
    run.dry = d;
    const where = `會用 RunningHub 的 ${MACHINE[d.instance] || d.instance} 機器跑，每秒約 ${d.coins_per_sec} RH 幣，跑多久扣多久（失敗不扣）；成品放進圖庫。機器大小在 H3 影片台「在哪跑 → RunningHub」改。`;
    const lines = d.understood
      ? [d.has_prompt ? "生圖站看得懂這個工作流：下面寫的提示詞會換掉它原本的（留空＝照它原本的）。" : "這個工作流沒有寫提示詞的地方。", d.needs_image ? "它要一張輸入圖。" : "", where]
      : [`生圖站看不懂這個工作流（${d.why}）：只能照原樣跑（用作者原本的提示詞和圖），或到 RunningHub 網頁上跑。`, where];
    $("#hubRunInfo").textContent = lines.filter(Boolean).join("");
    $("#hubRunPromptBox").hidden = !(d.understood && d.has_prompt);
    $("#hubRunDrop").hidden = !(d.understood && d.needs_image);
    $("#hubRunGo").disabled = false;
  } catch (e) {
    if (run?.it === it) $("#hubRunInfo").textContent = e.message;
  }
}

async function sendRun() {
  const d = run?.dry;
  if (!d) return;
  if (d.understood && d.needs_image && !run.image) return toast("先放一張輸入圖", "err");
  if (!confirm(`送到 RunningHub 跑「${run.it.name}」？\n${MACHINE[d.instance] || d.instance} 機器、每秒約 ${d.coins_per_sec} RH 幣，跑多久扣多久。`)) return;
  const prompt = d.understood && d.has_prompt ? $("#hubRunPrompt").value.trim() : "";
  $("#hubRunGo").disabled = true;
  try {
    const r = await api("/api/hub/rh_run", { json: { id: run.it.id, name: run.it.name, prompt, image: d.understood && d.needs_image ? run.image : "" }, timeout: 120000 });
    run.task = r.task;
    $("#hubRunStop").hidden = false;
    $("#hubRunMsg").textContent = "送出了，等 RunningHub…（可以關掉這個視窗，跑完會在圖庫）";
  } catch (e) {
    $("#hubRunGo").disabled = false;
    $("#hubRunMsg").textContent = e.message;
  }
}

/** ws 的 hubrun（api_hub::rh_run 的進度） */
export function onRun(m) {
  if (!run || m.task !== run.task) {
    if (m.state === "done") toast(`RunningHub 跑完了：成品在圖庫`, "ok");
    else if (m.state === "error") toast(`RunningHub：${m.msg}`, "err");
    return;
  }
  $("#hubRunMsg").textContent = m.msg;
  if (["done", "error", "stopped"].includes(m.state)) {
    run.task = null;
    $("#hubRunStop").hidden = true;
    $("#hubRunGo").disabled = false;
    if (m.state === "done") toast("RunningHub 跑完了：成品在圖庫", "ok");
    else if (m.state === "error") toast(`RunningHub：${m.msg}`, "err");
  }
}
