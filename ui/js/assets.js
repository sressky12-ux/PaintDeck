import { manualGender, genderLabel, characterGender, inferredGender } from "./asset-meta.js";
import { isGroup } from "./loragroups.js";
// 資產庫頁：角色、場景、道具…全站共用（後端 server\api_assets.rs；資料跟提示詞庫同一張 prompt_lib 表）。
// 整套設定、提示詞片段也列在這裡，點下去沿用提示詞庫原本的編輯窗（library.js）
import { $, $$, api, el, toast, pickFile, uploadFile, openModal, closeModal } from "./util.js";
import { pickFromGallery } from "./gallery.js";
import * as recipes from "./recipes.js";
import * as library from "./library.js";
import * as loras from "./loras.js";

const F = (id) => document.getElementById(id);

/** 分類：鍵、中文名（照設計文件 4.2） */
export const KINDS = [
  ["char", "角色"], ["scene", "場景"], ["frame", "首幀／姿勢"], ["outfit", "服裝"], ["prop", "道具"],
  ["fx", "特效"], ["sound", "聲音"], ["snippet", "提示詞片段"], ["set", "整套設定"], ["shot", "拍攝單範本"],
];
export const KIND_NAME = Object.fromEntries(KINDS);
const MEDIA = new Set(["char", "scene", "frame", "outfit", "prop", "fx", "sound", "shot"]);
/** 圖片用途：鍵、中文名（順序就是拿去用時的排序） */
export const ROLES = [
  ["src", "原圖"], ["portrait", "正面特寫"], ["sheet", "多視圖（穿衣）"], ["face", "臉部特寫表"], ["sheet_nude", "多視圖（裸體）"], ["detail", "細節"],
  ["pose", "姿勢"], ["outfit", "服裝"], ["other", "其他"],
];
const LAYOUT = [["top", "上方"], ["bottom", "下方"], ["left", "左邊"], ["right", "右邊"], ["fg", "前景"], ["mid", "中景"], ["bg", "遠景"], ["light", "光線"]];
const TEXT_KINDS = new Set(["frame", "outfit", "prop", "fx", "sound"]);

let items = [];        // /api/lib 的全部（含整套設定、片段）
let kind = "all";      // 目前的分類晶片
let cur = null;        // 編輯中的那一筆（新的還沒存：id 是 null）
let loaded = false, loadSeq = 0, fetching;
function notifyAssets() {
  document.dispatchEvent?.(new Event("assets-updated"));
}
let busy = false;

// 檔案操作也會先存表單；同一段操作完成前固定編輯對象和欄位。
async function editAction(action) {
  if (busy || !cur) return null;
  const initial = cur;
  busy = true;
  const controls = [...F("asForm").querySelectorAll("input, select, textarea, button"), F("asNew"), F("asSave"), F("asBack")];
  const disabled = controls.map((e) => e.disabled);
  controls.forEach((e) => { e.disabled = true; });
  try { return await action(); }
  catch (e) { toast(e.message, "err"); return null; }
  finally {
    // 存表單成功、後續上傳失敗時，也要保留已取得的 id 與伺服器清理後的內容。
    if (cur !== initial) {
      ++loadSeq;
      fill();
      notifyAssets();
      if (cur) showUnverified(cur.unverified || []);
    }
    controls.forEach((e, i) => { e.disabled = disabled[i]; });
    busy = false;
  }
}

export const fileUrl = (f) => `/api/assets/file/${encodeURIComponent(f)}`;
const thumbUrl = (it) => (it.has_thumb ? `/api/lib/${it.id}/thumb?v=${Math.round(it.updated || 0)}` : "");
export const favFirst=(a,b)=>Number(!!b.fav)-Number(!!a.fav)||(b.updated||0)-(a.updated||0);
const splitList = (s) => s.split(/[,，、\n]/).map((t) => t.trim()).filter(Boolean);

export async function load() {
  const seq = ++loadSeq;
  try { const data = await api("/api/lib"); if (seq !== loadSeq) return; items = data.filter(x=>!isGroup(x)); loaded = true; } catch (e) { return toast("讀不到資產庫：" + e.message, "err"); }
  paint();
  notifyAssets();
}

/** 給其他頁用（抽屜）：只要資產，不要整套設定 */
export async function list() {
  if (!loaded) {
    fetching ||= load().finally(()=>{ fetching = null; });
    await fetching;
  }
  return items;
}

export function show() { load(); }

// ---------------------------------------------------------------- 左邊：分類、搜尋、卡片
let editSection="basic", shownLimit=72, gridMode="grid";
function setEditSection(next) {
  if (next==="character" && F("asKind").value!=="char") next="basic";
  editSection=next;
  for (const key of ["basic","text","character"]) {
    const panel=F({basic:"asBasic",text:"asDescription",character:"asCharBox"}[key]);
    panel.hidden=next!==key;
  }
  for(const b of $$("#asForm [data-section]")) {
    const on=b.dataset.section===next;
    b.classList.toggle("on",on);
    b.setAttribute("aria-pressed",String(on));
  }
  F("asEdit").scrollTop=0;
}
function genderInfo() {
  const row=F("asGenderInfo");
  row.textContent="";
  if (F("asKind").value!=="char") return;
  const sex=F("asCastGender").value;
  const hint=inferredGender({spec:cur?.data?.spec,tags_anima:splitList(F("asAnima").value)});
  if (!sex) row.textContent=hint?"自動判斷："+genderLabel(hint):"性別未指定";
  else if(hint&&hint!==sex) row.textContent=cur?.data?.spec?.locked?"已手選。鎖定的設定表仍保留原文。":"手選優先，請核對設定表與標籤。";
  else row.textContent="工坊與選角共用";
}
function byFeature(it, filter) {
  if(!filter)return true;
  const d=it.data || {};
  if(filter==="images")return !!d.images?.length;
  if(filter==="missing")return MEDIA.has(it.kind)&&!["shot","sound"].includes(it.kind)&&!d.images?.length;
  if(filter==="audio")return !!d.audio?.file;
  if(it.kind!=="char")return false;
  if(filter==="locked")return !!d.spec?.locked;
  return (characterGender(d)||"unassigned")===filter;
}
function resetList() {
  shownLimit=72;
  F("asScroll").scrollTop=0;
  paint();
}
function clearFilters(){
  kind="all";onlyFav=false;
  F("asOnlyFav").setAttribute("aria-pressed","false");
  F("asOnlyFav").textContent="☆ 置頂";
  F("asQ").value=F("asFolderFilter").value=F("asFilter").value="";
  resetList();
}
export function focusAssets(feature="") {
  if (!F("asQ").getClientRects().length && cur) {
    F("asBack").click();
    if (cur) return;
  }
  if (feature) {
    clearFilters();
    F("asFilter").value=feature;
    resetList();
  }
  F("asQ").focus();
  F("asQ").select();
}
function displayList(mode) {
  gridMode=mode==="list"?"list":"grid";
  F("asRows").setAttribute("aria-pressed",String(gridMode==="list"));
  F("asTiles").setAttribute("aria-pressed",String(gridMode==="grid"));
  F("asGrid").classList.toggle("as-list",gridMode==="list");
  try{localStorage.setItem("paintdeck.asset-view",gridMode)}catch{}
}
export function coverUrl(it) {
  const pics=it.data?.images||[];
  const portrait=it.kind==="char" && pics.find(p=>p.role==="portrait");
  const cover=portrait || pics.find(p=>p.role==="src") || pics[0];
  return portrait?.file ? fileUrl(portrait.file) : thumbUrl(it) || (cover?.file?fileUrl(cover.file):"");
}
function assetTile(it){
  const d=it.data||{}, pics=d.images||[], char=it.kind==="char", desc=d.look_zh||d.look_en||d.text||d.prompt||it.note||"";
  const url=coverUrl(it);
  const kindLabel=KIND_NAME[it.kind]||it.kind, gender=char?characterGender(d):"";
  const meta=[kindLabel, gender?genderLabel(gender):"",pics.length?pics.length+" 張":"",d.audio?.file?"音檔":"",d.spec?.locked?"已鎖定":""].filter(Boolean);
  const button=el("div", { class:"card pick as-card"+(cur?.id===it.id?" on":""), tabindex:"0", role:"button",
    "aria-label":[it.name,...meta].join(" · "), "aria-pressed":String(cur?.id===it.id),title:[it.folder,it.name,desc].filter(Boolean).join(" · ").slice(0,220),
    onkeydown:e=>{if(e.target===e.currentTarget&&(e.key==="Enter"||e.key===" ")){e.preventDefault();open(it)}},onclick:()=>open(it)});
  const face=url?el("img",{loading:"lazy",decoding:"async",alt:"",src:url,onerror:e=>e.target.replaceWith(el("span",{class:"as-missing"},"圖片無法讀取"))}):null;
  const fallback=it.kind==="set"?el("div",{class:"rc-cover"},el("strong",{},d.recipe?"配方 #"+it.id:"整套 #"+it.id),el("span",{},(d.model||it.family||"通用").split(/[\\/]/).pop().replace(/\.safetensors$/i,"")),el("span",{},(d.width||"—")+" × "+(d.height||"—")))
    :el("div",{class:"as-type-cover"},el("b",{},kindLabel),el("span",{},desc||it.name));
  button.append(el("div",{class:"ph"},face||fallback,it.fav?el("span",{class:"as-pin",title:"已置頂"},"★"):null),
    el("div",{class:"bd"},el("div",{class:"t"},it.name),el("div",{class:"as-meta"},meta.join(" · ")),
      el("div",{class:"as-location"},[it.folder,...(it.tags||[]).slice(0,3).map(t=>"#"+t)].filter(Boolean).join("  ")),
      el("div",{class:"as-brief"},desc),
      it.kind==="set"?el("button",{class:"akey sm rc-use",type:"button",onclick:e=>{e.stopPropagation();recipes.fromAI(it.id)}},"到生成頁套用"):null
    ));
  return button;
}
function updateSectionFor(kind) {
  const isChar=kind==="char";
  F("asGenderRow").hidden=F("asCharTab").hidden=!isChar;
  F("asSheetGo").hidden=!isChar || !cur?.id;
  F("asUseText").hidden=!cur?.id || kind==="shot";
  genderInfo();
  setEditSection(editSection);
}
async function readyForUse() {
  if (busy || !cur) return null;
  if (updateDirty()) {
    if(!confirm("先儲存目前的修改再繼續？取消會留在編輯器。")) return null;
    return save(true);
  }
  return cur;
}
async function sendToCanvas(file) {
  const it=await readyForUse();
  if (!it || !it.id || cur!==it) return;
  try {
    const gen=await import("./gen.js");
    if (cur===it) await gen.receiveAsset(it,file);
  } catch (e) { toast(e.message,"err"); }
}

function paintKinds(subset) {
  const box = F("asKinds");
  const count = (k) => subset.filter((x) => k === "all" || x.kind === k).length;
  box.replaceChildren(...[["all", "全部"], ...KINDS].map(([k, name]) =>
    el("button", { class: "chip" + (kind === k ? " on" : ""), type: "button", role: "tab", "aria-selected": String(kind === k),
      onclick: () => { kind = k; resetList(); } }, name, ` ${count(k)}`)));
}

const hay = (it) => [it.name, it.folder, ...(it.tags || []), it.note, it.data?.look_zh, it.data?.look_en, it.data?.text, it.data?.prompt,
  ...(it.data?.tags_anima || []),it.kind==="char"?genderLabel(characterGender(it.data)):"", KIND_NAME[it.kind], it.data?.spec?.block_zh, it.data?.spec?.block_en].join("\n").toLowerCase();

let onlyFav = false, snapshot = "", folderKey = "";
function updateDirty() {
  const dirty = !!cur && JSON.stringify(collect()) !== snapshot;
  F("asDirty").textContent = dirty ? "未儲存" : "";
  return dirty;
}
function leaveEditor() {
  return !busy && (!updateDirty() || confirm("還有未儲存的修改。要放棄修改並離開嗎？"));
}
export function matches(it, term) {
  if (!term) return true;
  const words=hay(it);
  return term.trim().toLowerCase().split(/\s+/).every(k=>words.includes(k));
}

function paint() {
  const folders = [...new Set(items.map(it=>it.folder || ""))].sort((a,b)=>a.localeCompare(b,"zh-TW"));
  const folder = F("asFolderFilter");
  const key = JSON.stringify(folders);
  if (key !== folderKey) {
    const old = folder.value;
    folderKey = key;
    F("asFolders").replaceChildren(...folders.filter(Boolean).map(name=>el("option",{value:name})));
    folder.replaceChildren(el("option",{value:""},"全部資料夾"),
      ...folders.map(name=>el("option",{value:"/"+name},name || "未分類")));
    folder.value = folders.some(name=>"/"+name === old) ? old : "";
  }
  const q = F("asQ").value.trim().toLowerCase();
  const feature=F("asFilter").value;
  const subset = items.filter(x=>byFeature(x,feature) && (!onlyFav || x.fav) && (!folder.value || folder.value === "/"+(x.folder || "")) && matches(x,q));
  paintKinds(subset);
  const sort = F("asSort").value;
  const shown = subset.filter(x=>kind==="all" || x.kind===kind).sort((a,b)=>
    sort==="name" ? a.name.localeCompare(b.name,"zh-TW",{numeric:true}) :
    (sort==="fav" && Number(!!b.fav)-Number(!!a.fav)) || (b.updated||0)-(a.updated||0));
  F("asTotal").textContent = shown.length + " / " + items.length;
  const g = F("asGrid");
  g.replaceChildren(...shown.slice(0,shownLimit).map(assetTile));
  const more=F("asMore");
  more.hidden=shown.length<=shownLimit;
  if (!more.hidden) more.textContent="再顯示 "+Math.min(72,shown.length-shownLimit)+" 筆 · 還有 "+(shown.length-shownLimit)+" 筆";
  if (!shown.length) g.append(el("div",{class:"empty-span as-first"},
    el("strong",{},items.length?"找不到符合條件的資產":"建立第一筆資產"),
    el("span",{},items.length?"換個關鍵字，或清除目前的篩選。":"選擇角色、場景或道具，存好圖片與描述後，就能在各工作台取用。"),
    el("button",{class:"akey sm",type:"button",onclick:items.length?clearFilters:newOne},items.length?"清除篩選":"＋ 新增資產")));
}

// 右邊：編輯區
function open(it) {
  if (busy) return;
  if (!MEDIA.has(it.kind)) return library.edit(it);  // 整套設定、片段：沿用提示詞庫的編輯窗
  if (!leaveEditor()) return;
  F("asEdit").scrollTop = 0;
  editSection="basic";
  cur = structuredClone(it);
  fill();
}

function newOne() {
  if (busy) return;
  if (kind === "set" || kind === "snippet") return library.saveDialog({ kind });
  if (!leaveEditor()) return;
  F("asEdit").scrollTop = 0;
  editSection="basic";
  cur = { id: null, kind: MEDIA.has(kind) ? kind : "char", name: "", folder: "", tags: [], fav: 0, note: "", data: {} };
  fill();
  F("asName").focus();
}

function fill() {
  F("asEditBar").hidden = !cur;
  F("asEdit").closest?.(".as-wrap")?.classList.toggle("editing",!!cur);
  F("asForm").hidden = !cur;
  if (!cur) return paint();
  const d = cur.data || {};
  F("asName").value = cur.name || "";
  F("asKind").value = cur.kind;
  F("asFolder").value = cur.folder || "";
  F("asLabels").value = (cur.tags || []).join(", ");
  F("asFav").checked = !!cur.fav;
  F("asLookZh").value = d.look_zh || "";
  F("asLookEn").value = d.look_en || "";
  F("asCastGender").value = manualGender(d);
  F("asAnima").value = (d.tags_anima || []).join(", ");
  F("asVoice").value = d.voice || "";
  F("asLang").value = d.lang || "";
  F("asText").value = d.text || "";
  F("asNote").value = cur.note || "";
  for (const [k] of LAYOUT) F("asL_" + k).value = d.layout?.[k] || "";
  F("asUnver").hidden = true;
  F("asDel").hidden = !cur.id;
  paintImgs();
  paintAudio();
  paintLoras();
  paintCard();
  byKind();
  snapshot = JSON.stringify(collect());
  updateDirty();
  F("asEditing").textContent = cur.name || "新增資產";
  paint();
}

/** 角色卡綁的 LoRA（漫畫台加角色時自動掛上）：名字、強度、觸發詞；存檔時跟著 data 送 */
function paintLoras() {
  const box = F("asLoras");
  if (!box || !cur) return;
  const list = cur.data?.loras || [];
  if (!list.length) return box.replaceChildren(el("div", { class: "muted sm" }, "沒有綁 LoRA"));
  box.replaceChildren(...list.map((l, i) => el("div", { class: "lora-item as-lora", title: l.name },
    el("span", { class: "nm" }, String(l.name).split(/[\\/]/).pop().replace(/\.safetensors$/, "")),
    el("input", { type: "number", min: -2, max: 3, step: 0.05, value: l.strength ?? 0.8, "aria-label": "強度",
      onchange: (e) => { l.strength = Math.min(3, Math.max(-2, +e.target.value || 0)); e.target.value = l.strength; } }),
    el("input", { type: "text", value: l.trigger || "", placeholder: "觸發詞（可空）", "aria-label": "觸發詞", oninput: (e) => { l.trigger = e.target.value; } }),
    el("button", { type: "button", class: "icon", title: "解除綁定", onclick: () => { list.splice(i, 1); paintLoras(); updateDirty(); } }, "✕"))));
}

function bindLora(l) {
  if (!cur) return;
  cur.data = cur.data || {};
  const list = (cur.data.loras = cur.data.loras || []);
  if (list.some((x) => x.name === l.name)) return toast("這個 LoRA 已經綁了");
  if (list.length >= 4) return toast("一個角色最多綁 4 個 LoRA", "err");
  list.push({ name: l.name, strength: 0.8, trigger: (l.triggers || []).map((t) => String(t).replace(/[,\s]+$/, "")).filter(Boolean).join(", ") });
  paintLoras(); updateDirty();
  toast("綁好了，記得按「存檔」", "ok");
}

/** 分類不同，顯示的欄位不同 */
function byKind() {
  const k = F("asKind").value;
  F("asCharBox").hidden = k !== "char";
  updateSectionFor(k);
  F("asSceneBox").hidden = k !== "scene";
  F("asTextBox").hidden = !TEXT_KINDS.has(k);
  F("asShotNote").hidden = k !== "shot";
}

function previewAsset(im) {
  const dlg=el("dialog",{class:"asset-preview","aria-label":"預覽資產圖片"});
  dlg.append(el("img",{src:fileUrl(im.file),alt:cur.name}),
    el("button",{type:"button",class:"akey",onclick:()=>dlg.close()},"關閉"));
  dlg.onclose=()=>dlg.remove();
  dlg.onclick=e=>{if(e.target===dlg) dlg.close();};
  document.body.append(dlg);
  dlg.showModal();
}

function paintImgs() {
  const box = F("asImgs");
  const imgs = cur.data?.images || [];
  F("asImageCount").textContent = imgs.length + " 張";
  box.replaceChildren(...imgs.map((im) => el("div", { class: "as-img" },
    el("button",{class:"as-preview",type:"button",title:"放大檢視 · "+roleLabel(im.role),onclick:()=>previewAsset(im)},
      el("img", { src: fileUrl(im.file), alt: "", loading: "lazy" })),
    el("select", { "aria-label": "用途", onchange: (e) => { im.role = e.target.value; } },
      ...ROLES.map(([r, name]) => el("option", { value: r, selected: im.role === r }, name))),
    el("button",{class:"akey sm",type:"button",onclick:()=>sendToCanvas(im.file),title:"只帶這張圖，不覆寫提示詞或原有參考圖"},"用作參考"),
    el("button", { class: "akey sm", type: "button", title: "拿掉這張（搬到待刪除）", onclick: () => removeFile(im.file) }, "拿掉"))));
  if (!imgs.length) box.append(el("div", { class: "muted sm" }, "還沒有圖片"));
}

/** 角色卡狀態：四樣東西有沒有；設定表鎖住時顯示固定文字（唯讀，要改去工坊解鎖） */
export function cardState(d) {
  const has = (role) => (d?.images || []).some((im) => im.role === role);
  const sp = d?.spec;
  return [
    ["多視圖", has("sheet")], ["正面特寫", has("portrait")],
    ["設定表", sp?.locked ? "locked" : sp && Object.values(sp.fields || {}).some((f) => f?.zh || f?.en) ? "open" : false],
    ["RefMod", !!d?.refmod?.file],
  ];
}

function paintCard() {
  const d = cur.data || {};
  const word = (v) => (v === "locked" ? "🔒 已鎖定" : v === "open" ? "寫了還沒鎖" : v ? "✓ 有" : "— 還沒有");
  const sp = d.spec;
  const canMod = cur.kind === "char" && (d.images || []).length;
  F("asCard").replaceChildren(
    el("div", { class: "row wrap gap as-card-state" }, ...cardState(d).map(([name, v]) => el("span", { class: "chip" + (v ? " on" : "") }, `${name}：${word(v)}`))),
    sp?.locked ? el("div", { class: "cs-spec-block" }, el("div", {}, sp.block_zh), el("div", {}, sp.block_en), el("div", { class: "muted" }, sp.block_tags)) : "",
    canMod ? el("div", { class: "row wrap gap" },
      el("button", { class: "akey sm", type: "button", onclick: makeRefmod,
        title: "用本機 ComfyUI 把正面特寫編成 H3 的 RefMod（只用 H3 影片 VAE，幾十秒）；拍攝單勾「用 RefMod 鎖臉」時，H3 拍片會接上它" },
        d.refmod?.file ? "重做 RefMod" : "做 RefMod"),
      el("span", { class: "muted sm" }, d.refmod?.file ? `已做：${d.refmod.name}` : "RefMod（實驗）：正面特寫編成 H3 的固定參考，拍片鎖臉用")) : "");
}

/** 做 RefMod：本機沒有外掛就問要不要裝（裝完要重開 ComfyUI），有了就做 */
async function makeRefmod() {
  if (!cur?.id) return toast("先存這個角色", "err");
  let st;
  try { st = await api("/api/refmod/status"); } catch (e) { return toast(e.message, "err"); }
  if (!st.online) return toast("本機的 ComfyUI 沒有連線", "err");
  if (!st.loaded) {
    if (!st.installed) {
      if (!confirm(`做 RefMod 要先在本機 ComfyUI 裝外掛 ComfyUI-MiniMaxH3Mod（繪匣審過的版本 ${st.commit.slice(0, 7)}，只用 torch／numpy／Pillow，不連網）。\n要裝嗎？裝完要重開 ComfyUI。`)) return;
      try { await api("/api/refmod/install", { json: {}, timeout: 10 * 60 * 1000 }); } catch (e) { return toast(e.message, "err"); }
    }
    if (!confirm("RefMod 外掛裝好了，要重開 ComfyUI 才會載入。現在重開嗎？（正在跑的工作會中斷）")) return toast("之後重開 ComfyUI，再按一次「做 RefMod」", "ok");
    try { await api("/api/models/restart_comfy", { json: {} }); } catch (e) { return toast(e.message, "err"); }
    return toast("ComfyUI 重開中：等狀態列變綠，再按一次「做 RefMod」", "ok");
  }
  return editAction(async () => {
    const it = await saveCurrent(true);
    if (!it) return;
    toast("做 RefMod 中…（本機 ComfyUI，第一次要載入 H3 影片 VAE）", "ok");
    cur = await api(`/api/assets/${it.id}/refmod`, { json: {}, timeout: 16 * 60 * 1000 });
    const i = items.findIndex((x) => x.id === cur.id);
    if (i >= 0) items[i] = cur;
    toast(`RefMod 做好了：${cur.data?.refmod?.name || ""}`, "ok");
  });
}

function paintAudio() {
  const a = cur.data?.audio?.file;
  F("asAudio").replaceChildren(a ? el("audio", { src: fileUrl(a), controls: true, preload: "none" }) : el("span", { class: "muted sm" }, "沒有音檔"));
  F("asAudioDel").hidden = !a;
}

/** 表單 → 送出的內容（圖片、音檔沿用 cur 裡的，用途可能剛改過） */
function collect() {
  const k = F("asKind").value;
  const d = { ...(cur.data || {}) };
  Object.assign(d, { look_zh: F("asLookZh").value, look_en: F("asLookEn").value, tags_anima: splitList(F("asAnima").value) });
  if (k === "char") {
    d.cast_gender = F("asCastGender").value;
  }
  if (k === "char") Object.assign(d, { voice: F("asVoice").value, lang: F("asLang").value, loras: cur.data?.loras || [] });
  if (k === "scene") d.layout = Object.fromEntries(LAYOUT.map(([key]) => [key, F("asL_" + key).value]));
  if (TEXT_KINDS.has(k)) d.text = F("asText").value;
  return { id: cur.id || undefined, kind: k, name: F("asName").value.trim(), folder: F("asFolder").value.trim(),
    tags: splitList(F("asLabels").value), fav: F("asFav").checked, note: F("asNote").value.trim(), data: d };
}

/** 存檔；quiet＝加檔之前順手存（不跳成功提示）。回傳存好的那筆，失敗回 null */
async function save(quiet = false) {
  return editAction(() => saveCurrent(quiet));
}

async function saveCurrent(quiet = false) {
  const body = collect();
  if (!body.name) { setEditSection("basic"); F("asName").focus(); toast("資產要有名字", "err"); return null; }
  try {
    const r = await api("/api/lib", { json: body });
    cur = r;
    const i = items.findIndex((x) => x.id === r.id);
    if (i >= 0) items[i] = r; else items.unshift(r);
    // 寫入時表單仍是同一筆，不重建控制項，避免解除操作中的停用狀態。
    F("asDel").hidden = false;
    paint();
    if (!quiet) toast(`已存好：${r.name}`, "ok");
    return r;
  } catch (e) { toast(e.message, "err"); return null; }
}

function showUnverified(list) {
  const box = F("asUnver");
  box.hidden = !list.length;
  box.replaceChildren(el("span", {}, "這些 tag 在 tag 表裡找不到（照樣存了，確定要用再留）："),
    ...list.map((t) => el("span", { class: "as-bad" }, t)));
}

/** 加一個檔（圖片或音檔）：先存表單（新的才有 id），再請後端複製進資產資料夾 */
async function attach(it, body) {
  const r = await api(`/api/assets/${it.id}/file`, { json: body });
  cur = r;
  const i = items.findIndex((x) => x.id === r.id);
  if (i >= 0) items[i] = r;
}

async function addFile(body, target = cur) {
  if (cur !== target) return;
  return editAction(async () => {
    const it = await saveCurrent(true);
    if (it) await attach(it, body);
  });
}

async function removeFile(file) {
  if (!cur?.id) return;
  return editAction(async () => {
    const it = await saveCurrent(true);
    if (!it) return;
    cur = await api(`/api/assets/${it.id}/file/remove`, { json: { file } });
    const i = items.findIndex((x) => x.id === cur.id);
    if (i >= 0) items[i] = cur;
  });
}

const fileB64 = (file) => new Promise((ok, no) => {
  const fr = new FileReader();
  fr.onload = () => ok(String(fr.result).split(",")[1] || "");
  fr.onerror = () => no(new Error("讀不到這個檔案"));
  fr.readAsDataURL(file);
});

/** 音檔：走 H3 影片台的上傳（會轉成 wav 放進 ComfyUI input），再加進資產 */
function pickAudio() {
  if (busy || !cur) return;
  const target = cur;
  const inp = el("input", { type: "file", accept: "audio/*,.mp3,.wav,.flac,.ogg,.m4a", hidden: true });
  inp.onchange = async () => {
    const f = inp.files[0];
    inp.remove();
    if (!f || cur !== target) return;
    await editAction(async () => {
      const it = await saveCurrent(true);
      if (!it) return;
      const r = await api("/api/h3/media", { json: { file_name: f.name, data_b64: await fileB64(f) }, timeout: 10 * 60 * 1000 });
      if (r.kind !== "audio") throw new Error("這個檔案不是聲音");
      await attach(it, { input: r.name, role: "audio" });
    });
  };
  inp.oncancel = () => inp.remove();
  document.body.append(inp);
  inp.click();
}

async function del() {
  if (busy) return;
  if (!cur?.id || !confirm(`把「${cur.name}」移到待刪除？\n圖片、音檔和資料會搬到資料夾的 待刪除\\資產庫，不會真的刪掉。`)) return;
  return editAction(async () => {
    await api(`/api/lib/${cur.id}`, { method: "DELETE" });
    items = items.filter((x) => x.id !== cur.id);
    cur = null;
    toast("已移到待刪除", "ok");
  });
}

export function init() {
  F("asKind").replaceChildren(...KINDS.filter(([k]) => MEDIA.has(k)).map(([k, name]) => el("option", { value: k }, name)));
  F("asRole").replaceChildren(...ROLES.map(([r, name]) => el("option", { value: r }, "新圖片用途：", name)));
  F("asLayout").replaceChildren(...LAYOUT.map(([k, name]) => el("label", {}, el("span", { class: "sub" }, name), el("input", { type: "text", id: "asL_" + k }))));
  F("asKind").onchange = byKind;
  F("asQ").oninput=resetList;
  F("asFolderFilter").onchange=F("asSort").onchange=F("asFilter").onchange=resetList;
  F("asRows").onclick=()=>displayList("list");
  F("asTiles").onclick=()=>displayList("grid");
  try{displayList(localStorage.getItem("paintdeck.asset-view"))}catch{}
  F("asCastGender").onchange=F("asAnima").oninput=genderInfo;
  F("asMore").onclick=()=>{
    const at=shownLimit;
    shownLimit+=72;
    paint();
    F("asGrid").children[at]?.focus({preventScroll:true});
  };
  for(const b of $$("#asForm [data-section]")) b.onclick=()=>setEditSection(b.dataset.section);
  F("asUseText").onclick=()=>sendToCanvas();
  document.addEventListener("keydown",e=>{
    if (!F("page-assets").classList.contains("on") || e.isComposing || e.defaultPrevented || document.querySelector("#finder:not([hidden]),.modal:not([hidden]),dialog[open]")) return;
    if((e.ctrlKey || e.metaKey) && e.key.toLowerCase()==="s" && cur) { e.preventDefault(); if(!busy&&!e.repeat) save(); }
    if (e.key==="Escape" && cur && F("asEdit").contains(e.target) && !busy) { e.preventDefault(); F("asBack").click(); }
  });
  F("asOnlyFav").onclick = () => {
    onlyFav = !onlyFav;
    F("asOnlyFav").setAttribute("aria-pressed",String(onlyFav));
    F("asOnlyFav").textContent = onlyFav ? "★ 置頂" : "☆ 置頂";
    resetList();
  };
  F("asBack").onclick = () => { if (leaveEditor()) { cur = null; fill(); F("asQ").focus(); } };
  F("asForm").addEventListener("input",updateDirty);
  F("asForm").addEventListener("change",updateDirty);
  F("asNew").onclick = newOne;
  F("asSave").onclick = () => save();
  F("asDel").onclick = del;
  F("asLoraAdd").onclick = () => { if (cur) loras.openPicker((l) => bindLora(l), null); };
  F("asImgUp").onclick = async () => {
    if (busy || !cur) return;
    const target = cur, role = F("asRole").value, replace = !!F("asReplace")?.checked;
    if (replace && hasRoleImage(cur, role) && !confirm(`要用新圖片取代「${roleLabel(role)}」的第一張？\n原本那張會移到 待刪除\\資產庫，不會真的刪掉。`)) return;
    const picked = await pickFile("image/*", !replace);
    const list = picked ? (Array.isArray(picked) ? picked : [picked]) : [];
    if (!list.length || cur !== target) return;
    await editAction(async () => {
      const it = await saveCurrent(true);
      if (!it) return;
      let ok = 0;
      const failed = [];
      for (const f of replace ? list.slice(0, 1) : list) {
        try {
          const r = await uploadFile(f);
          await attach(it, replace ? { input: r.name, role, replace: true } : { input: r.name, role });
          ok++;
        } catch (e) { failed.push(f.name + " " + e.message); }
      }
      toast(replace
        ? (ok ? `已取代「${roleLabel(role)}」的第一張` : `取代失敗：${failed.join("、")}`)
        : "已加入 " + ok + " / " + list.length + " 張" + (failed.length ? "，失敗：" + failed.join("、") : ""), failed.length ? "err" : "ok");
    });
  };
  // 角色設定圖工坊：做完存回這個角色，再重讀這一筆
  F("asSheetGo").onclick = async () => {
    const it=await readyForUse();
    if (!it?.id || it!==cur || it.kind!=="char") return;
    const workshop=await import("./charsheet.js");
    if (it!==cur) return;
    await workshop.open({ asset:it, onSaved:async(id)=>{
      await load();
      const updated=items.find(x=>x.id===id);
      if(cur===it && updated && !updateDirty()) open(updated);
    } });
  };
  F("asImgGal").onclick = () => {
    if (busy || !cur) return;
    const target = cur, role = F("asRole").value, replace = !!F("asReplace")?.checked;
    pickFromGallery((rec) => {
      if (replace && hasRoleImage(target, role) && !confirm(`要用圖庫這張取代「${roleLabel(role)}」的第一張？\n原本那張會移到 待刪除\\資產庫，不會真的刪掉。`)) return;
      return addFile(replace ? { gallery_id: rec.id, role, replace: true } : { gallery_id: rec.id, role }, target);
    });
  };
  F("asReplace")?.addEventListener("change", () => {
    if (F("asImgUp")) F("asImgUp").textContent = F("asReplace").checked ? "↻ 取代上傳" : "＋ 上傳多張";
  });
  let voiceLibPanel = null;
  F("asVoiceLibBox")?.addEventListener("toggle", async () => {
    if (!F("asVoiceLibBox").open) return;
    if (!voiceLibPanel) {
      const { mountVoicesPanel } = await import("./film/voices.js");
      voiceLibPanel = mountVoicesPanel(F("asVoiceLib"), {
        apiFn: api,
        notify: toast,
        pickLabel: "設為此角色音檔",
        defaultDesc: () => F("asVoice")?.value?.trim() || "",
        onPick: async (v) => {
          if (busy || !cur) throw new Error("請先選擇一個角色資產");
          const resp = await fetch(`/api/voices/${encodeURIComponent(v.id)}/file`);
          if (!resp.ok) throw new Error(`讀不到聲音檔（HTTP ${resp.status}）`);
          const blob = await resp.blob();
          const b64 = await fileB64(blob);
          const fileName = v.file || `${v.id}.wav`;
          await editAction(async () => {
            if (v.desc && !F("asVoice").value.trim()) F("asVoice").value = v.desc;
            const it = await saveCurrent(true);
            if (!it) return;
            const r = await api("/api/h3/media", { json: { file_name: fileName, data_b64: b64 }, timeout: 10 * 60 * 1000 });
            if (r.kind !== "audio") throw new Error("這個聲音庫項目不是音檔");
            await attach(it, { input: r.name, role: "audio" });
          });
        },
      });
    } else {
      voiceLibPanel.refresh();
    }
  });
  F("asAudioUp").onclick = pickAudio;
  // 「存成資產」小視窗
  F("asSaveKind").replaceChildren(...KINDS.filter(([k]) => MEDIA.has(k) && k !== "shot").map(([k, name]) => el("option", { value: k }, name)));
  F("asSaveRole").replaceChildren(...ROLES.map(([r, name]) => el("option", { value: r }, name)));
  $$("input[name=asSaveTo]").forEach((r) => (r.onchange = syncSaveTo));
  F("asAudioDel").onclick = () => { const a = cur?.data?.audio?.file; if (a) removeFile(a); };
  // 提示詞庫的編輯窗存好、刪掉之後（lib-updated），或設定匯入之後（lib-changed），這邊跟著重讀
  for (const ev of ["lib-updated", "lib-changed"]) document.addEventListener(ev, () => { if (loaded) load(); });
}

/** 圖庫、燈箱、生成結果的「存成資產」：小視窗二選一（新資產／加到現有資產），圖由後端從圖庫複製（只收使用者自己選的這張） */
export async function saveFromGallery(rec) {
  if (F("asSaveGo").disabled) return;
  await list();
  const media = items.filter((x) => MEDIA.has(x.kind) && x.kind !== "shot");
  const search = F("asSaveSearch"), target = F("asSaveTarget");
  search.value = "";
  search.oninput = () => {
    const old = target.value;
    const filtered = media.filter(it=>matches(it,search.value.trim().toLowerCase()));
    target.replaceChildren(...filtered.map(x=>el("option",{value:x.id},KIND_NAME[x.kind]," · ",x.folder ? x.folder+" / " : "",x.name)));
    if (filtered.some(x=>String(x.id)===old)) target.value = old;
    if (!filtered.length) target.append(el("option",{value:"",disabled:true},"沒有符合的資產"));
  };
  search.oninput();
  F("asSaveName").value = "";
  const old = $("input[name=asSaveTo][value=old]");
  old.disabled = !media.length;
  $(`input[name=asSaveTo][value=new]`).checked = true;
  syncSaveTo();
  openModal("#asSaveModal");
  F("asSaveName").focus();
  F("asSaveGo").onclick = async () => {
    if (busy || F("asSaveGo").disabled) return;
    const toOld = old.checked;
    if (toOld && !target.value) return toast("請先選擇要加入的資產", "err");
    const role = F("asSaveRole").value;
    const name = F("asSaveName").value.trim();
    if (!toOld && !name) { F("asSaveName").focus(); return toast("新資產要有名字", "err"); }
    F("asSaveGo").disabled = true;
    try {
      let id = +target.value;
      if (!toOld) {
        const created = await api("/api/lib", { json: { kind: F("asSaveKind").value, name, data: {} } });
        id = created.id;
        // 複製圖片失敗後重試，沿用已建立的資產。
        media.unshift(created);
        search.value = "";
        search.oninput();
        target.value = String(id);
        old.disabled = false;
        old.checked = true;
        syncSaveTo();
        if (!items.some(x=>x.id===id)) items.unshift(created);
        paint();
        notifyAssets();
      }
      const useReplace = !!(toOld && F("asSaveReplace")?.checked);
      if (useReplace) {
        const picked = media.find((x) => String(x.id) === String(id));
        if (hasRoleImage(picked, role) && !confirm(`要用這張圖取代「${picked?.name || "這個資產"}」中「${roleLabel(role)}」的第一張？\n原本那張會移到 待刪除\\資產庫，不會真的刪掉。`)) return;
      }
      const r = await api(`/api/assets/${id}/file`, { json: useReplace ? { gallery_id: rec.id, role, replace: true } : { gallery_id: rec.id, role } });
      closeModal("#asSaveModal");
      await load();
      // 這個小視窗也可能從別頁開啟；只同步檔案，不蓋掉編輯區未儲存的文字／用途。
      if (!busy && cur?.id === r.id) {
        const dirty = updateDirty();
        const roles = new Map((cur.data.images || []).map((im) => [im.file, im.role]));
        cur.data.images = (r.data.images || []).map((im) => ({ ...im, role: roles.get(im.file) || im.role }));
        cur.data.audio = r.data.audio;
        paintImgs(); paintAudio();
        if (!dirty) snapshot = JSON.stringify(collect());
        updateDirty();
      }
      toast(`已存進資產庫：${KIND_NAME[r.kind]}「${r.name}」（${r.data.images?.length || 0} 張圖）`, "ok");
    } catch (e) { toast(e.message, "err"); } finally { F("asSaveGo").disabled = false; }
  };
}

const roleLabel = (role) => ROLES.find(([k]) => k === role)?.[1] || role;
const hasRoleImage = (it, role) => (it?.data?.images || []).some((im) => im.role === role);

function syncSaveTo() {
  const toOld = $("input[name=asSaveTo][value=old]").checked;
  F("asSaveNew").hidden = toOld;
  F("asSaveOld").hidden = !toOld;
  if (F("asSaveReplaceWrap")) F("asSaveReplaceWrap").hidden = !toOld;
  if (!toOld && F("asSaveReplace")) F("asSaveReplace").checked = false;
}

// 只挑圖，依點選順序回傳。套用整份設定由 assetdrawer.js 負責。
export async function pickReferenceAssets(limit, replace = false) {
  if (limit < 1) return [];
  const roleNames = Object.fromEntries(ROLES);
  const all = (await list()).slice().sort(favFirst).flatMap(it => (it.data?.images || []).filter(im => im.file)
    .map(im => ({ it, file: im.file, role: roleNames[im.role] || "圖片" })));
  const selected = new Set();
  const q = el("input", {type:"search", placeholder:"搜尋名稱、標籤或圖片用途", "aria-label":"搜尋圖片", autofocus:true});
  const kind = el("select", {"aria-label":"資產分類"}, el("option",{value:""},"所有分類"),
    ...KINDS.filter(([k])=>all.some(x=>x.it.kind===k)).map(([k,name])=>el("option",{value:k},name)));
  const role=el("select",{"aria-label":"圖片用途"},el("option",{value:""},"所有用途"),
    ...[...new Set(all.map(x=>x.role))].map(name=>el("option",{value:name},name)));
  const tray=el("div",{class:"ap-order","aria-label":"已選圖片，依點選順序加入"});
  const grid = el("div",{class:"ap-grid"});
  const accept = el("button",{type:"button",class:"akey go"});
  const count = el("span",{"aria-live":"polite"});
  const clear = el("button",{type:"button",onclick:()=>{selected.clear();refresh();}},"清除選取");
  const dialog = el("dialog",{class:"asset-picker","aria-label":"從資產庫挑圖"},
    el("header",{},el("strong",{},"從資產庫挑圖"),el("button",{type:"button","aria-label":"關閉",onclick:()=>dialog.close()},"×")),
    el("div",{class:"ap-filter"},q,kind,role),tray,grid,
    el("footer",{},count,clear,accept));
  let buttons = [];
  function refresh() {
    const order = [...selected];
    tray.hidden=!order.length;
    tray.replaceChildren(...order.map((x,i)=>el("button",{type:"button",title:"移出選取 · "+x.it.name+" · "+x.role,
      "aria-label":"移除第 "+(i+1)+" 張 "+x.it.name,onclick:()=>{selected.delete(x);refresh()}},(i+1)+" · "+x.it.name+" ×")));
    for (const [x,b,mark] of buttons) {
      const i = order.indexOf(x);
      b.setAttribute("aria-pressed",String(i >= 0));
      mark.textContent = i >= 0 ? String(i+1) : "";
      b.disabled = limit > 1 && i < 0 && order.length >= limit;
    }
    count.textContent = "已選 " + selected.size + " / " + limit;
    accept.textContent = replace ? "換圖" : "只加入圖片";
    accept.disabled = clear.disabled = !selected.size;
  }
  function filter() {
    const term = q.value.trim().toLowerCase();
    buttons = [];
    grid.replaceChildren();
    const terms=term.split(/\s+/);
    for (const x of all) {
      if (kind.value && x.it.kind!==kind.value || role.value && x.role!==role.value) continue;
      const words=hay(x.it)+"\n"+x.role;
      if (!terms.every(t=>words.includes(t))) continue;
      const mark = el("span",{class:"ap-index"});
      const b = el("button",{type:"button",title:x.it.name+" · "+x.role,onclick:()=>{
        if (selected.has(x)) selected.delete(x);
        else { if (limit === 1) selected.clear(); selected.add(x); }
        refresh();
      }},el("img",{loading:"lazy",src:fileUrl(x.file),alt:""}),mark,
        el("strong",{},x.it.name),el("small",{},(KIND_NAME[x.it.kind] || "")+" · "+x.role));
      grid.append(b);
      buttons.push([x,b,mark]);
    }
    if (!buttons.length) grid.append(el("p",{},all.length ? "找不到符合的圖片" : "資產庫還沒有圖片"));
    grid.scrollTop = 0;
    refresh();
  }
  q.oninput = kind.onchange = role.onchange = filter;
  filter();
  return new Promise(resolve=>{
    accept.onclick = () => dialog.close("pick");
    dialog.onclose = () => {
      dialog.remove();
      resolve(dialog.returnValue === "pick" ? [...selected].map(x=>({id:x.it.id,file:x.file})) : []);
    };
    document.body.append(dialog);
    dialog.showModal();
  });
}
