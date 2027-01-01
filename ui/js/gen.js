import { installedChecks, describe, inspectModels, repairModels, featureRequest } from "./model-check.js";
import { ensureFeature, ensureMmimage } from "./feature-install.js";
// 生成頁：表單、模式切換、送出任務、即時預覽、結果列與圖片動作
import { mountGroups } from "./loragroups.js";
let loraGroups;
import { $, $$, el, api, toast, debounce, store, uploadFile, pickFile, makeDrop, openModal, closeModal, modeName, isVideo, IMAGE_ONLY_ACTS, VIDEO_ONLY_ACTS, fmtSecs, galleryImgUrl, galleryThumbUrl } from "./util.js";
import { mediaSlotsControl } from "./video-slots.js";
import { app } from "./state.js";
import { attachAutocomplete, punctFixOn } from "./autocomplete.js";
import * as mask from "./mask.js";
import * as loras from "./loras.js";
import * as tagger from "./tagger.js";
import * as refs from "./refs.js";
import * as portrait from "./portrait.js";
import * as kref from "./krea-reference.js";
import {selectRegion} from "./krea-region.js";
import * as pe from "./pe.js";
import * as viewsrc from "./viewsrc.js";
import * as prompttabs from "./prompttabs.js";
import { stripOn } from "./feature.js";
import * as promptx from "./promptx.js";
import * as promptsec from "./promptsec.js";
import * as taglib from "./taglib.js";
import * as speedup from "./turbo.js";
import * as wardrobe from "./wardrobe.js";
import * as library from "./library.js";
import { pickFromGallery, openLightboxRecord, openCompare } from "./gallery.js";
import * as deck from "./deck.js";
import { layoutEditor } from "./layout.js";
import * as play from "./play.js";
import * as recipes from "./recipes.js";
import * as wfpanel from "./wfpanel.js";
import * as models from "./models.js";
import * as drawer from "./assetdrawer.js";
import * as posewear from "./posewear.js";
import * as booru from "./booru.js";
import * as lk from "./lockedchips.js";
import * as imgmeta from "./imgmeta.js";
import { refreshGenNode, lastNodes } from "./nodes.js";

const SIZES = [
  ["直 1024×1536", 1024, 1536], ["直 832×1216", 832, 1216], ["直 896×1152", 896, 1152], ["方 1024×1024", 1024, 1024],
  ["橫 1216×832", 1216, 832], ["橫 1536×1024", 1536, 1024], ["寬 1344×768", 1344, 768],
];
const SNIPPETS = {
  "品質與評級": ["masterpiece, best quality", "safe", "sensitive", "nsfw", "explicit"],
  "光影": ["backlighting", "sunlight", "light rays", "volumetric lighting", "cinematic lighting", "lens flare", "rim lighting", "soft lighting", "dramatic lighting", "night, moonlight", "golden hour"],
  "鏡頭與構圖": ["close-up", "upper body", "cowboy shot", "full body", "wide shot", "from above", "from below", "from side", "from behind", "dutch angle", "depth of field", "looking at viewer"],
  "畫風": ["flat color", "watercolor (medium)", "sketch", "anime screencap", "official art", "chromatic aberration", "film grain"],
  "背景": ["simple background, white background", "detailed background", "outdoors", "indoors", "bedroom", "classroom", "city street", "forest", "beach", "night sky, stars"],
};
const MODE_HINT = {
  img2img: "0.3～0.5 保留構圖改細節；0.6～0.8 大幅重畫",
  inpaint: "LLLite 重繪用 1.0；一般遮罩重繪約 0.6～0.8",
};
// 四視圖「常用要求」：簡體跟工作流原文一致；全裸那句是 2026-10-18 實測過的版本＋陰部描述
export const SHEET_PRESETS = {
  cloth: "将图1角色身上的整套服装换成图2中的服装，保留图1的发型和发饰。",
  // 「上衣」太模糊（外套底下還有襯衫時兩個種子都沒改），點名「红色西装外套」才改得到
  color: "将图1中角色的红色西装外套改成黑色，保留原有款式，其他内容不变。",
  nude: "把图1中角色身上的衣服全部脱掉，变成全裸，连靴子也脱掉、光着脚。她是成年女性，胸部大小依原本衣服的轮廓延续；"
    + "原本被衣服盖住的地方画成皮肤，肤色和光影跟露出的皮肤一致；乳头和阴部依各视角自然露出，背面视角只露出背部和臀部。"
    + "看得到阴部的视角，外阴完整画出来：阴阜微微隆起，大阴唇闭合成一条清楚的缝，缝的两侧有柔和的阴影，颜色比周围皮肤略带粉红。",
  under: "把图1中角色的外衣全部脱掉，只留下胸罩和内裤，内衣的颜色和款式跟原本服装协调；原本被衣服盖住的地方画成皮肤，肤色和光影跟露出的皮肤一致。",
};
const SIZE_AUTO_TEXT = { img2img: "依主圖（第 1 張）比例自動決定", multiref: "依主圖（第 1 張）比例自動決定" };
// MiniMax H3 Image 自動尺寸的像素預算（畫面文字和送出的參數都看這裡；graphs.rs 照收到的 pixels 算）：
// 單張圖＝送 pixels 上限；兩張以上走官方多圖節點鏈，後端固定約 4MP（graphs.rs mmimage multiref 沒帶 mm_max_pixels 的那條）
const MM_AUTO_PIXELS = { single: 1024 * 1024, multi: 4 * 1024 * 1024 };
const mpOf = (px) => Math.round(px / (1024 * 1024) * 10) / 10;
const mmAutoText = (multi) => multi
  ? ` 跟主圖一樣比例（自動約 ${mpOf(MM_AUTO_PIXELS.multi)}MP，參考圖模式走官方流程）`
  : ` 跟主圖一樣比例（自動上限約 ${mpOf(MM_AUTO_PIXELS.single)}MP）`;
const MODE_HINT_Q = {
  img2img: "1.0＝把輸入圖當參考、整張重畫（轉真人用這個）；0.6～0.9 從原圖像素出發，保留更多原樣",
  inpaint: "遮罩區重畫：約 0.8～1.0",
};
const MODE_HINT_MM = {
  img2img: "1.0＝MiniMax 官方 6 步參考改圖（最穩）；低於 1.0 走 6 步 PDD 切步重繪",
  inpaint: "1.0＝6 步完整重繪遮罩區；低於 1.0 走 6 步 PDD 切步",
};
// MOSS 圖生圖（2026-10-17 實測 E:\AI\moss_test\exp_replace.py）：0.7 構圖、姿勢幾乎不變但畫風改不動；0.85 整張重畫、構圖也換掉
const MODE_HINT_M = {
  img2img: "0.5～0.7 保留構圖和姿勢、改細節和光線；0.8 以上幾乎整張重畫（構圖會跑掉）",
};
// Noct Q 作者附的負面提示詞（只有 CFG > 1 才有作用）
const QWEN_NEG = "artifacts, gpt-image, washed-out colors, low quality, low resolution, AI slop, deviantart, sloppy lines, rough sketch, blurry, indistinct, missing fingers, badly drawn hands, wrong number of fingers";
// Noct Q Anime 作者附的負面詞：多了 photograph、photorealistic，免得畫成照片
const QWEN_ANIME_NEG = "low quality, low resolution, blurry, jpeg artifacts, washed-out colors, sloppy lines, messy line art, extra fingers, missing fingers, badly drawn hands, deformed anatomy, 3d render, photograph, photorealistic";

export const S = {
  mode: "txt2img", init: null, mask: null, ctrl: null, ctrlLayers: [],
  loras: [], openNotes: new Set(), results: [], current: null, lastSeed: null, pending: new Map(), running: null, previewUrl: null,
  locked: [],  // 鎖定角色標籤（lockedchips.js）：送出時接在提示詞最前面
  remoteNode: null, remoteModels: null,  // 手動選遠端節點時的動態模型／LoRA 清單（P2）
};

let snapEnabled = false;
// Keep the single-reference choice separate from automatic multi-image routing.
let singleRefModel = "";
function nativeChoice() {
  const f = fam();
  if (f === "custom") {
    const modes = wfSet()?.modes || [];
    return modes.includes("img2img") && modes.includes("multiref");
  }
  return f === "mmimage" || f === "qwen21";
}
let snapSettings = { mode: "cs", fidelity: 1 };
let snapCaps = null;
let snapVisible = false, snapFamily = "", snapRequest = 0;
let snapOnline = false;
let samplerSpecified = {};
let beforeSnap = null;
function snapSamplerDefaults() {
  const turbo = isTurboModel();
  if (!samplerSpecified.steps) F("steps").value = turbo ? 10 : 20;
  if (!samplerSpecified.cfg) F("cfg").value = turbo ? 1 : 4.5;
}
const SNAP_FAMS = ["anima", "moss"]; // Anima＝SnapRefSimple；MOSS＝SnapRef-Moss（PRE1 最多 4 張，v4 最多 8 張）
const snapActive = () => SNAP_FAMS.includes(fam()) && S.mode === "img2img" && effectiveMode() === "multiref";

const MOSS_V4 = /snapref_moss_v4/i;
// 沒指定權重時用哪一個。MOSS 選 Base 且 v4 可用就用 v4，規則和後端 resolve_moss_snapref 相同。
function autoAdapter() {
  const list = snapCaps?.adapters || [];
  if (fam() !== "moss") return list[0] || "";
  if (/moss_image_base/i.test(F("model").value)) return list.find(a=>MOSS_V4.test(a)) || "";
  return list.find(a=>/_pre1/i.test(a)) || "";
}
function mossV4() {
  return fam() === "moss" && MOSS_V4.test(snapSettings.adapter || autoAdapter());
}
function drawSnapControls() {
  let reason = !snapCaps ? "正在讀取 SnapRef 模式…" : snapCaps.error ||
    (!snapCaps.installed ? "沒有安裝 SnapRef 節點" : !snapCaps.adapters.length ? "沒有安裝 SnapRef 權重" : "");
  const moss = fam() === "moss";
  const adapters = snapCaps?.adapters || [];
  if (!reason && snapSettings.adapter && !adapters.includes(snapSettings.adapter)) reason = "原權重未安裝，請到進階設定選取可用權重。";
  let install = "";
  if (moss && snapCaps && !snapCaps.error && !snapSettings.adapter && !autoAdapter()) {
    const base = /moss_image_base/i.test(F("model").value);
    reason = base ? "MOSS Base 需要 SnapRef v4。" : "請切換到 MOSS Base ＋ v4。SFT 適合改圖與文字排版。";
    if (!adapters.some(x=>MOSS_V4.test(x)) || !Array.from(F("model").options||[]).some(o=>/moss_image_base/i.test(o.value))) install="moss_v4";
  }
  const select = F("snapAdapter");
  select.replaceChildren(el("option", { value:"" }, autoAdapter() ? "自動 · " + autoAdapter() : "自動 · 缺少相符權重"),
    ...adapters.map(a=>el("option",{value:a},a)));
  if (snapSettings.adapter && !adapters.includes(snapSettings.adapter))
    select.append(el("option",{value:snapSettings.adapter},"未安裝 · " + snapSettings.adapter));
  select.value = snapSettings.adapter || "";
  const v4 = mossV4(), ready = v4 && !!snapCaps?.moss_v4;
  if (v4 && snapCaps && !ready && !reason) reason="v4 需要 SnapRef Moss 4.1.0 節點，請更新並重開 ComfyUI。";
  const duo = snapSettings.mode !== "style" && (moss ? ready : snapCaps?.duo_adapters?.includes(select.value || autoAdapter()));
  if (F("mossBranch")) {
    F("mossBranch").hidden = !ready || !["cs","mix"].includes(snapSettings.mode);
    for (const [id,key] of [["mossCharacter","character_strength"],["mossStyle","style_strength"]]) {
      F(id).value=F(id+"Out").textContent=snapSettings[key]??1;
    }
    F("snapDuoLabel").textContent=moss?"分開角色 · 每人一張角色圖":"雙角色 · 每人一張角色圖";
  }
  F("snapDuoRow").hidden = !duo;
  F("snapDuo").checked = !!snapSettings.two_characters;
  F("snapMossRow").hidden = !moss;
  F("snapMossStrength").value = F("snapMossOut").textContent = snapSettings.strength ?? 1;
  if (!reason && (!moss || ready) && snapSettings.two_characters) {
    const usable = refs.get().filter((r,i) => (r.strength ?? 1) > 0 &&
      (snapSettings.mode !== "mix" || (r.snap_role || (i ? "style" : "char")) !== "style"));
    if (!duo) delete snapSettings.two_characters;
    else if (moss && usable.length < 2) reason = "分開角色需至少兩張有效角色圖。";
    else if (!moss && usable.length !== 2) reason = "雙角色模式需要兩張強度大於 0 的角色圖，畫風圖不計。";
  }
  if (moss && !reason) {
    const notes=[];
    if (v4 && !/moss_image_base/i.test(F("model").value)) notes.push("v4 建議選 MOSS Base；目前底模不是已辨識的 Base。");
    if (!v4 && adapters.some(x=>MOSS_V4.test(x))) notes.push(snapSettings.adapter
      ? "目前指定舊版權重；進階設定改回「自動」或選 v4 即可換新版。" : "目前用舊版；底模改選 MOSS Base 會自動換成 v4。");
    if (!adapters.some(x=>MOSS_V4.test(x))) {
      notes.push("有新版 SnapRef v4：角色與畫風可分開調強度，最多放 8 張參考圖。");
      install = "moss_v4";
    }
    const m=snapCaps?.matting;
    if (m && (!m.model || !m.onnxruntime)) notes.push("自動去背缺少 "+[!m.onnxruntime?"onnxruntime":"",!m.model?"isnetis.onnx":""].filter(Boolean).join("、")+"，參考圖的背景會一起被參考。");
    if (m && !install && (!m.model || !m.onnxruntime)) install = "moss_cut";
    F("snapRetry").hidden = true;
    reason=notes.join(" ");
  } else F("snapRetry").hidden = !snapCaps || !reason;
  const baseChoice=moss&&snapCaps?.moss_v4&&adapters.some(x=>MOSS_V4.test(x))&&
    Array.from(F("model").options||[]).find(o=>/moss_image_base/i.test(o.value));
  F("snapUseBase").hidden=!baseChoice || (baseChoice.value===F("model").value && v4);
  F("snapUseBase").onclick=()=>{
    if(!baseChoice)return;
    F("model").value=baseChoice.value;
    delete snapSettings.adapter;
    F("model").dispatchEvent(new Event("change",{bubbles:true}));
    drawSnapControls();save();
  };
  F("snapInstall").hidden = !install;
  F("snapInstall").href = "/setup#models/" + install;
  F("snapInstall").textContent = install === "moss_cut" ? "去安裝自動去背" : "去安裝 v4";
  F("snapStatus").textContent = reason;
  F("snapStatus").hidden = !reason;
  for (const b of $$("[data-snap]")) {
    b.hidden = moss && !ready;
    const incompatible = ["style","mix"].includes(b.dataset.snap) && snapSettings.adapter &&
      !snapCaps?.style_adapters?.includes(snapSettings.adapter);
    b.disabled = incompatible || !snapCaps?.modes?.includes(b.dataset.snap) || !adapters.length;
    b.title = b.disabled ? reason || (incompatible ? "畫風與混合需要 v2s 或 v3" : "節點不支援此模式") : "";
    b.classList.toggle("on", b.dataset.snap === snapSettings.mode);
  }
  F("snapFidelity").value = snapSettings.fidelity;
  F("snapFidelityOut").textContent = snapSettings.fidelity;
}

// 只重讀節點，保留取樣設定和進入 SnapRef 前的快照。
async function loadSnapCaps(retry = true) {
  const seq = ++snapRequest;
  snapCaps = null;
  drawSnapControls();
  try {
    const caps = await api("/api/snapref?family=" + snapFamily);
    if (seq !== snapRequest) return;
    snapCaps = caps;
  } catch (e) {
    if (seq !== snapRequest) return;
    snapCaps = { error: e.message };
    // 上線通知可能比舊請求的錯誤更早到。已連線時補試一次，避免持續輪詢。
    if (retry && snapOnline) setTimeout(() => {
      if (seq === snapRequest && snapOnline) loadSnapCaps(false);
    }, 1500);
  }
  drawSnapControls();
}

export function onSnapConnection(online) {
  const recovered = online && !snapOnline;
  snapOnline = online;
  if (recovered && snapVisible && snapCaps?.error) loadSnapCaps(false);
}

// 同一份草稿共用圖片順序，但兩套 SnapRef 的權重與單張用途要各自保留。
let snapOwner = "", snapProfiles = {};
function selectSnapProfile(family) {
  if (!SNAP_FAMS.includes(family) || family === snapOwner) return;
  if (snapOwner) {
    snapProfiles[snapOwner] = { enabled:snapEnabled, settings:{ ...snapSettings } };
    const profile = snapProfiles[family];
    snapEnabled = !!profile?.enabled;
    snapSettings = { mode:"cs", fidelity:1, ...profile?.settings };
  }
  snapOwner = family;
}

let portraitOpen=false,referenceOpen=false,portraitRun=null;
const kDefault={...portrait.defaults,mode:"redraw",power:1,scene:1,clothes:1,px:512,blend:"auto"};
let kSettings={...kDefault};
function kRestore(x){
  kSettings={...kDefault};
  if(!x||!Object.hasOwn(kref.modes,x.mode))return;
  Object.assign(kSettings,portrait.config(x));
  kSettings.mode=x.mode;
  if(x.region?.file)kSettings.region=x.region;
  for(const k of ["power","scene","clothes"])if([0.5,0.6,1,1.5,2,2.5,3].includes(x[k]))kSettings[k]=x[k];
  if([384,512,768,1024].includes(x.px))kSettings.px=x.px;
  if(["auto","identity","general","mix"].includes(x.blend))kSettings.blend=x.blend;
}
const kActive=()=>fam()==="krea2"&&S.mode==="img2img"&&kSettings.mode!=="redraw";
function kSlots(){
 const {mode}=kSettings;
 if(mode==="angles")return ["正面","側面","另一角度（選填）"];
 return mode==="compose"?["人物","場景","服裝","物件 1","物件 2","物件 3"]:mode==="sheet"?["人物","服裝（選填）"]:kref.modes[mode][1];
}
function drawKref(){
 let panel=F("krefPanel");
 if(!panel){
   panel=el("div",{id:"krefPanel"});
   F("refModeHint").before(panel);
 }
 F("page-gen").classList.toggle("aw-krea",fam()==="krea2");
 panel.hidden=fam()!=="krea2"||S.mode!=="img2img";
 if(panel.hidden)return;
 const {mode}=kSettings;
 const select=(key,label,values)=>el("label",{style:"display:inline-flex;white-space:nowrap;align-items:center;gap:6px;margin:3px 10px 4px 0"},label,
    el("select",{"data-krea-key":key,style:"width:auto;max-width:100%", "aria-label":label,onchange:e=>{
      kSettings[key]=["power","scene","clothes","px"].includes(key)?Number(e.target.value):e.target.value;
      refs.render();save();
    }},...Object.entries(values).map(([v,t])=>el("option",{value:v,selected:String(kSettings[key])===v},t))));
 const row=el("div",{style:"display:flex;flex-wrap:wrap;align-items:center;gap:4px;padding:6px 0"},select("mode","圖片用途",Object.fromEntries(Object.entries(kref.modes).map(([k,v])=>[k,v[0]]))));
 const presets=el("div",{class:"kr-presets"});
 for(const [v,label] of [["redraw","重繪"],["identity","角色"],["scene","場景"],["outfit","服裝"],["compose","三圖合成"]]){
   presets.append(el("button",{type:"button",class:"mx-key","aria-pressed":String(mode===v),title:kref.modes[v][0],onclick:()=>{
     const picker=row.querySelector("select");picker.value=v;picker.dispatchEvent(new Event("change",{bubbles:true}));
   }},label));
 }
 row.className="kr-use";
 panel.replaceChildren(presets,row);
 const tools=portrait.controls({
    model:F("model").value,settings:kSettings,refs:refs.get,open:portraitOpen,
    setOpen:v=>portraitOpen=v,change:()=>{drawKref();save()},
    restore:(images,prefs,id)=>{
      images[0].portraitId=id;
      if(fam()!=="krea2")return;
      const others=["outfit","scene","compose","sheet"].includes(kSettings.mode)?refs.get().slice(1):[];
      if(others.length){
        kRestore({...kSettings,...prefs,region:null});
        refs.set([images[0],...others]);
      }else{
        kRestore({...kSettings,...prefs,mode:images.length>1?"angles":"identity",region:null});
        refs.set(images);
      }
      save();
    },
    arrange:pair=>{kSettings.mode=pair.mode;refs.set(pair.items);save()}
 });
 if(!kActive()){panel.append(tools);return}
 const advanced=el("details",{open:referenceOpen},el("summary",{style:"cursor:pointer"},"參考強度與配方"));
 advanced.ontoggle=()=>{if(advanced.isConnected)referenceOpen=advanced.open};
 const knobs=el("div",{style:"display:flex;align-items:center;gap:5px;flex-wrap:wrap"});
 advanced.append(knobs);
 if(mode!=="sheet"){
  if(mode!=="edit")knobs.append(select("power","人物強度",{"0.5":"0.5","0.6":"0.6","1":"1.0","1.5":"1.5","2":"2.0","2.5":"2.5","3":"3.0"}));
  if(["scene","compose","edit"].includes(mode))knobs.append(select("scene","原圖強度",{"0.5":"0.5","1":"1.0","1.5":"1.5","2":"2.0"}));
  if(["outfit","compose"].includes(mode))knobs.append(select("clothes","服裝強度",{"0.5":"0.5","1":"1.0","1.5":"1.5","2":"2.0"}));
  knobs.append(select("px","讀圖解析度",{384:"384",512:"512",768:"768",1024:"1024"}));
 }
 knobs.append(select("blend","配方",{auto:"自動",identity:"人物優先",general:"改圖優先",mix:"各半"}));
 const notes=el("details",{},el("summary",{style:"cursor:pointer"},"安裝說明與使用條件"),
   el("p",{},"需本機 GG Krea2 與 Krea 2 Edit V2 R64 權重。首次使用會在繪匣建立對應工作流。作者限個人非商業用途，商業用途請另洽作者。"),
   el("a",{href:"/static/krea-reference.html",target:"_blank",rel:"noopener"},"查看安裝、參考圖順序及疑難排解"));
 const hints={
  angles:"請放同一人的正面和側面，第三張選填。正面維持身分，其他角度作為視覺參考。",
  identity:"建議正臉、自然表情。若領口或舊衣跟著出現，請框選頭臉並寫清新衣的領口。",
  scene:"場景會跟著重畫，物件位置可能移動。請寫出人物在場景中的位置。",
  outfit:"平鋪服裝照最容易辨認。提示詞請寫出衣物顏色、款式與希望露出的範圍。",
  compose:"背景、衣服和物件都會重新繪製。請在提示詞描述它們與人物的關係。",
  edit:"用簡短指令說明改動，例如換衣服、修改背景。想換構圖請選角色重構。",
  sheet:"建議正臉、自然表情。可另加服裝圖；輸出由節點決定比例，請檢查背面和側面。"
 };
 if(mode!=="edit"){
  const first=refs.get()[0],selected=first&&first.name===kSettings.region?.file;
  const crop=el("button",{type:"button",class:"akey sm",disabled:!first,title:"先放入人物圖，再框住頭髮、臉和少量肩膀",onclick:()=>{
    selectRegion(first,kSettings.region,rect=>{kSettings.region=rect;drawKref();save()});
  }},selected?"已框選 · 調整":"框選人物");
  row.append(crop);
 }
 const assist=el("details",{style:"margin:6px 0"},
   el("summary",{style:"cursor:pointer;color:var(--a-warn)"},"提示詞補強 · 點選後加入正向提示詞"));
 const chips=el("div",{style:"display:flex;gap:5px;flex-wrap:wrap;margin:8px 0"});
 const undo=el("button",{type:"button",class:"akey sm",disabled:true},"撤回加入");
 const stack=[];
 function update(text){
   const field=F("prompt");field.value=text;
   field.dispatchEvent(new Event("input",{bubbles:true}));save();
 }
 for(const [label,fragment] of Object.entries(kref.cues)){
   chips.append(el("button",{type:"button",class:"akey sm",title:fragment,onclick:()=>{
     const before=F("prompt").value,after=kref.insertCue(before,label);
     if(before===after)return toast("這句已在提示詞中");
     stack.push({before,after});undo.disabled=false;update(after);
   }},label));
 }
 undo.onclick=()=>{
   const last=stack.at(-1);
   if(!last||F("prompt").value!==last.after)return toast("提示詞已手動改過，保留目前內容");
   stack.pop();undo.disabled=!stack.length;update(last.before);
 };
 chips.append(undo);assist.append(chips);
 const status=el("span",{role:"status"});
 const check=el("button",{type:"button",class:"akey sm",onclick:async()=>{
   check.disabled=true;status.textContent="檢查中…";
   try{
     const opts={...kSettings,region:null},size=kref.modes[mode][1].length;
     const sample=Array.from({length:size},()=>({name:"probe.png"}));
     await kref.prepare(api,{model:F("model").value,width:640,height:640},opts,sample);
     status.textContent="目前配方的節點與模型檔已就緒";
   }catch(e){status.textContent=e.message}
   finally{check.disabled=false}
 }},"檢查配方");
 panel.append(tools,advanced,el("div",{class:"muted sm",style:"line-height:1.6;margin:4px 0"},hints[mode]),assist,
   el("div",{style:"display:flex;align-items:center;gap:8px;flex-wrap:wrap;margin:6px 0"},check,status,notes));
 if(portraitRun)portrait.scores(panel,portraitRun,rec=>{portraitRun.manual=true;viewsrc.select(rec)});
 F("refEngine").textContent="GG Krea2";
 F("refModeHint").textContent="依序放入 "+kref.modes[mode][1].join(" → ")+(mode==="sheet"?"，可再加服裝圖。尺寸依總像素調整。":mode==="compose"?"，還可加 3 張物件圖。":mode==="angles"?"，第三張選填。":"。")+"拖曳可調順序。";
 F("refAdvanced").hidden=true;
}
function syncSnapPanel() {
  selectSnapProfile(fam());
  const active = snapActive();
  const snap = SNAP_FAMS.includes(fam()), n = refs.get().length;
  const native = !snap && refs.isMultiFamily(fam());
  const method = F("refMethod"), choose = snap || nativeChoice();
  method.hidden = method.previousElementSibling.hidden = !choose || n > 1;
  if (method.options) method.options[1].textContent = snap ? "參考特徵（SnapRef）" : "參考圖模式（multiref）";
  F("refEngine").hidden = snap && !active;
  method.value = (snap ? snapEnabled : singleRefModel === F("model").value) ? "snap" : "auto";
  F("refEngine").textContent = active ? "SnapRef" : native && effectiveMode() === "multiref" ? "多圖參考" : "重繪原圖";
  F("refModeHint").textContent = snap
    ? active ? (fam() === "moss" && !mossV4() ? "請放同一角色的不同角度。" : "每張可調強度，切到分圖混合可分別指定用途。")
      : "加入第二張會自動切換到 SnapRef。"
    : native ? "點圖片編號插入提示詞，拖曳可排序。" : "只使用第一張，其餘圖片保留。";
  if (snap && n <= 1) F("refModeHint").textContent = active
    ? "已啟用 SnapRef，單張即可參考角色。可在進階設定調整權重。"
    : "保留原構圖請用重繪；想換場景、保留角色，選「參考特徵（SnapRef）」。";
  if (active && fam() === "moss" && S.loras?.some(l => l.enabled && l.autoMossEdit))
    F("refModeHint").textContent += " 已暫停自動加入的編輯 LoRA。";
  if (!snap && choose && n <= 1) F("refModeHint").textContent = effectiveMode() === "multiref"
    ? (fam() === "mmimage" ? "單張走多圖參考流程，主圖約 4 MP。" : "單張參考已開啟，不套用重繪幅度。")
    : "單張也可選參考圖模式，兩張以上自動切換。";
  if (fam()==="custom") {
    const w=wfSet();
    if(!w?.modes?.includes("multiref")) F("refModeHint").textContent="目前工作流只接受單張輸入，不會使用第二張圖。";
    else if(effectiveMode()==="multiref" && w.ref_slots && !w.managed_refs) {
      const kept=w.ref_slots.filter(i=>i>n);
      if(kept.length) F("refModeHint").textContent="未提供新圖，以下槽位將沿用範本原圖："+kept.map(i=>"ref"+i).join("、");
    }
  }
  F("refAdvanced").hidden = !active && !native;
  F("refQuickTools").hidden = !n;
  drawKref();
  F("snapPanel").hidden = !active;
  if (!active) {
    F("snapStatus").hidden = true;
    F("snapRetry").hidden = true;
    F("snapInstall").hidden = true;
    F("snapUseBase").hidden=true;
    if (snapVisible) ++snapRequest;
  }
  if (active && (!snapVisible || snapFamily !== fam())) {
    snapFamily = fam();
    beforeSnap = { model: F("model").value, steps: F("steps").value, cfg: F("cfg").value };
    if (fam() === "anima") snapSamplerDefaults();
    loadSnapCaps();
  } else if (active) {
    drawSnapControls();
  }
  if (!active && snapVisible && beforeSnap?.model === F("model").value) {
    if (isTurboModel() && beforeSnap.steps === "20" && beforeSnap.cfg === "4.5") modelDefaults();
    else for (const k of ["steps", "cfg"]) if (!samplerSpecified[k]) F(k).value = beforeSnap[k];
  }
  snapVisible = active;
  F("refTray").hidden = S.mode !== "img2img";
  refs.syncView();
}

const F = (id) => $("#" + id);
// 生成頁或它的分身「詞庫」頁（借了生成頁的面板）：貼圖、Ctrl+Enter 在這兩頁都算
const onGenPage = () => app.page === "gen" || app.page === "taglib";
const num = (id) => parseFloat(F(id).value);
// 模型家族由伺服器看檔頭判斷（anima／qwen21／moss）；LoRA 只能用在同家族的模型上
// 目前生效的模型清單：手動選了遠端節點時讀該遠端 ComfyUI 的清單（P2），否則讀主節點
const activeModels = () => S.remoteModels || app.state?.models || {};
// 內建畫得出來的模型家族（families.rs 的 BUILTIN）；SDXL、Flux、SD1.5 這些靠匯入的工作流組
const BUILTIN_FAMS = ["anima", "qwen21", "moss", "krea2", "mmimage", "sdxl"];
// 設定頁匯入的生圖工作流組（值是 wf:<id>）算 custom：模型照工作流，步數、CFG 預設也照工作流（可勾「用生成頁的」）
const fam = (name = F("model").value) => (name || "").startsWith("wf:") ? "custom" : activeModels().unet_family?.[name] || "anima";
/** 只會送到這台電腦：看的不是遠端清單，也沒有多台節點可以分派（那時主機缺檔不代表畫不了） */
const localOnly = () => !S.remoteModels && F("genNodeWrap")?.hidden !== false;
/** 等補裝檢查時先鎖住生成鈕，連按兩下才不會送兩次 */
async function hold(check) {
  const btn = F("genBtn");
  btn.disabled = true;
  try { return await check(); } finally { btn.disabled = false; }
}
/** 這台電腦（或選定遠端節點）上某個家族要用哪顆模型：Qwen 2.1 先官方 Turbo、再其他 Turbo（turboOnly 時到此為止）、再任何一顆；MiniMax 先 w4a8（8GB 能跑） */
function familyModel(f, turboOnly = false) {
  const ms = Object.entries(activeModels().unet_family || {}).filter(([, x]) => x === f).map(([n]) => n);
  if (f === "qwen21") {
    const turbo = ms.filter((n) => /turbo/i.test(n));
    return turbo.find((n) => OFFICIAL_TURBO.test(n)) || turbo[0] || (turboOnly ? undefined : ms[0]);
  }
  return ms.find((n) => /w4a8/i.test(n)) || ms[0];
}
// 選到的工作流組（/api/state 的 models.image_workflows 其中一筆：{id, name, modes, family, options}）；不是工作流或找不到就是 null
const wfSet = (name = F("model").value) => ((name || "").startsWith("wf:") ? (activeModels().image_workflows || []).find((w) => w.id === name) || null : null);
// 工作流組的模型家族（看檔頭；認不出來＝null：LoRA 就都不篩）
const wfFam = () => { const f = wfSet()?.family; return f && f !== "other" ? f : null; };
const famLabel = (f) => activeModels().family_names?.[f] || f;
const famShort = (f) => famLabel(f).replace(/（.*?）/g, "").trim();  // 「SDXL（含 Pony…）」→「SDXL」
const loraFam = (l) => (activeModels().loras || []).find((x) => x.name === l.name)?.family;
// LoRA 不能用在目前的模型上：內建模型要同家族；遠端節點上認不出家族的 LoRA（other）照樣放行
const mismatch = (l) => {
  const lf = loraFam(l);
  if (!lf) return false;
  if (fam() !== "custom") return lf !== fam() && !(S.remoteModels && lf === "other");
  const sf = wfFam();
  return !!sf && lf !== "other" && lf !== sf;
};
// 選 LoRA 的視窗只列能用的（工作流組認不出家族＝全列）；loras.js 的 openPicker 收家族名或判斷函式
const pickerFam = () => (fam() !== "custom" ? fam() : wfFam() ? (l) => !l.family || l.family === "other" || l.family === wfFam() : null);

// ---------------------------------------------------------------- 初始化
let assetDrawer = null;  // 提示詞上面的資產抽屜（assetdrawer.js）

export function init() {
  viewsrc.init(show, enableActions);
  prompttabs.init(defaultNeg);
  document.querySelector("#page-gen .dock-main")?.prepend(el("div",{id:"genTrainingNotice",class:"tr-warn",role:"status",hidden:true}));
  initialTraining = refreshTraining();
  // 資產：Anima 的圖可以當底圖或構圖控制；Qwen 2.1／MiniMax 的圖放進參考圖（自動切到圖生圖／改圖模式）
  assetDrawer = drawer.mount(F("genAssets"), {
    family: () => fam(), insert: appendPrompt,
    images: {
      base: (r) => useInput("img2img", r),
      control: (r) => setCtrl(r),
      ref: { add: (r) => { if (S.mode !== "img2img") setMode("img2img"); return refs.add(r); }, count: () => refs.get().length, get max() { return refs.maxRefs(); },
        has: (name) => refs.get().some((x) => x.name === name) },
    },
    lock: (chip) => { S.locked = lk.addChip(S.locked, chip); renderLocked(); save(); },
  });
  lay = layoutEditor({ whole: true, onChange: () => { layCount(); save(); } });
  F("layMount").append(lay.el);
  $("#modeSeg").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) setMode(b.dataset.mode); });

  // 尺寸
  for (const id of ["mmRatio", "mmMp"]) F(id).onchange = () => { mmDimensions(); save(); };
  F("mmPreset8g").onclick = () => {
    F("mmMp").value = "4"; F("mmPe").value = ""; F("mmTiled").value = "512";
    mmDimensions(); save();
  };
  const chips = F("sizeChips");
  for (const [label, w, h] of SIZES) chips.append(el("button", { class: "chip", "data-w": w, "data-h": h, onclick: () => { F("width").value = w; F("height").value = h; syncSize(); save(); } }, label));
  F("swapWH").onclick = () => { [F("width").value, F("height").value] = [F("height").value, F("width").value]; syncSize(); save(); };
  ["width", "height"].forEach((id) => F(id).addEventListener("input", syncSize));
  F("autoSize").onchange = () => { syncSize(); syncBudget(); save(); };
  F("refPixels").onchange = () => { F("qRefPixels").value = ""; syncBudget(); save(); };
  F("qRefPixels").oninput = syncBudget;
  F("genAlbum").oninput = albumState;
  F("genAlbum").onfocus = async () => {
    try {
      const { albums } = await api("/api/albums");
      F("genAlbumList").replaceChildren(...albums.map(a => el("option", { value: /^\d+$/.test(a.name) ? a.id : a.name, label: a.name+" · #"+a.id })));
      F("genAlbumHint").textContent = "輸入新名稱，送出生成時會建立相簿。清空便不再加入。";
    } catch (e) { F("genAlbumHint").textContent = "無法讀取相簿，請重新點選欄位再試：" + e.message; }
  };

  // 片段（內建＋我的片段）
  const sel = F("snippetSel");
  fillSnippets();
  sel.onchange = () => {
    const v = sel.value;
    sel.value = "";
    if (v === "__save") library.saveSnippetFromSelection();
    else if (v === "__manage") library.open("snippet");
    else if (v.startsWith("lib:")) library.useById(+v.slice(4));
    else if (v) appendPrompt(v);
  };
  F("promptLib").onclick = () => library.open();
  F("promptClear").onclick = () => {
    const field = F("prompt").closest(".prompt-scr").dataset.tab === "neg" ? F("negative") : F("prompt");
    field.value = "";
    save();
    field.focus();
  };
  attachAutocomplete(F("prompt"), F("acPrompt"));
  attachAutocomplete(F("negative"), F("acNeg"));
  promptx.init({ prompt: F("prompt"), negative: F("negative"), family: () => fam(), save: () => save() });
  watchPromptValue(F("prompt"), debounce(renderTrig, 150));
  promptsec.init({ prompt: F("prompt"), wrap: F("prompt").parentElement, mount: F("promptSecs"), toggle: F("promptSecBtn"), save: () => save() });
  // 全形標點自動換半形（autocomplete.js 的 fixPunct）：開關
  const pf = F("punctFixBtn");
  const pfShow = () => { pf.classList.toggle("on", punctFixOn()); pf.setAttribute("aria-pressed", String(punctFixOn())); };
  pf.onclick = () => { store.set("punctFix", !punctFixOn()); pfShow(); toast(punctFixOn() ? "英文 tag 後面的全形標點會自動換成半形" : "全形標點不再自動換"); };
  pfShow();
  taglib.init({ box: F("tagLib"), btn: F("tagLibBtn"), main: F("prompt"), watch: [F("promptSecs"), F("negative").parentElement], sheet: { anchor: F("promptBox") } });
  // 衣姿抽屜（posewear.js）：姿勢的深度圖進構圖控制（MOSS 只照深度、不照色塊）；服裝／姿勢進多圖參考時角色自動設好
  initQPose();
  posewear.init({
    btn: F("pwBtn"), family: () => fam(),
    control: (r) => {
      if (fam() === "moss") { F("ctrlMossDepth").checked = true; F("ctrlMossColor").checked = false; if (S.mode !== "txt2img") setMode("txt2img"); }
      setCtrl(r, { type: "depth", preprocess: "none", invert: false });
    },
    ref: (r, role) => { if (S.mode !== "img2img") setMode("img2img"); return refs.add(r, true, role); },
    // 衣姿整頁試穿工作台「交給繪匣」的整套（posewear.js onBundle）
    handoff: {
      hasFamily: (f) => !!familyModel(f),
      refsNow: () => refs.get().length,
      prepare: (f) => {
        if (fam() !== f) { const m = familyModel(f); if (!m) return false; F("model").value = m; modelDefaults(); familySwitch(); }
        if (S.mode !== "img2img") setMode("img2img");
        refs.set([]); save();
        return true;
      },
      add: (r, role) => refs.add(r, false, role),
      done: () => { refs.render(); save(); },
      setPrompt: (t) => { F("prompt").value = t; F("prompt").dispatchEvent(new Event("input", { bubbles: true })); save(); },
    },
  });

  // 滑桿數值顯示
  const outs = [["denoise", "denoiseOut"], ["ipGrow", "ipGrowOut"], ["ipBlur", "ipBlurOut"], ["ipPad", "ipPadOut"], ["upDenoise", "upDenoiseOut"],
    ["hiresScale", "hiresScaleOut"], ["hiresDenoise", "hiresDenoiseOut"], ["ctrlStr", "ctrlStrOut"], ["ctrlStart", "ctrlStartOut"], ["ctrlEnd", "ctrlEndOut"], ["stripDenoise", "stripDenoiseOut"],
    ["opFeather", "opFeatherOut"], ["detailDenoise", "detailDenoiseOut"],
    ["upHff", "upHffOut"], ["steppeHff", "steppeHffOut"], ["amStrength", "amStrengthOut"]];
  for (const [i, o] of outs) F(i).addEventListener("input", () => (F(o).textContent = F(i).value));

  // 擴圖：四邊像素、快捷比例、示意圖；生圖玩法的按鈕（play.js）
  for (const id of OP_SIDES) F(id).addEventListener("input", opPreview);
  F("opQuick").addEventListener("click", (e) => { const b = e.target.closest("[data-op]"); if (b) opQuick(b.dataset.op); });
  F("xyOpen").onclick = () => play.openXY();
  for (const id of ["sketchOpen", "initSketch", "ctrlSketch"]) F(id).onclick = () => play.openSketch();

  // 畫廊頁（booru.js）：booru 的圖送圖生圖／改圖、加進參考圖；原圖的 tag 換掉或接在提示詞後面
  booru.init({
    toInit: (r) => { if (!["img2img", "inpaint", "outpaint"].includes(S.mode)) setMode("img2img"); setInit(r, S.mode === "img2img"); },
    toRef: (r) => {
      if (!["anima", "qwen21", "mmimage"].includes(fam())) {
        const f = familyModel("qwen21") ? "qwen21" : familyModel("mmimage") ? "mmimage" : null;
        if (!f) { toast("多張參考要 Qwen 2.1 或 MiniMax H3 Image 模型：到下載中心或安裝精靈裝「Qwen 2.1 編輯」", "err"); return null; }
        F("model").value = familyModel(f); modelDefaults(); familySwitch();
      }
      if (S.mode !== "img2img") setMode("img2img");
      return refs.add(r, true);
    },
    setPrompt: (t, how) => {
      if (how === "append") appendPrompt(t);
      else { F("prompt").value = t; save(); }
      F("prompt").dispatchEvent(new Event("input", { bubbles: true }));
    },
  });

  for (const k of ["steps", "cfg"]) F(k).addEventListener("input", () => { samplerSpecified[k] = true; });
  F("ggufInstall").onclick = () => installPlugin("gguf",F("ggufInstall"));
  F("ggufRefresh").onclick = async () => {
    const button = F("ggufRefresh");
    button.disabled = true;
    try {
      await refreshModelChoices();
    } catch (e) { toast(e.message, "err"); }
    finally { button.disabled = false; }
  };
  F("model").onchange = () => { modelDefaults(); familySwitch(); save(); swapCart(); assetDrawer?.refresh(); };
  // 工作流參數面板（選了「⚙ 生圖工作流」才出現）、把內建功能匯出成 ComfyUI 工作流
  wfpanel.init({ adopt: adoptSampler });
  F("exportGraph").onclick = exportBuiltin;
  // 讀圖片參數：套用時照圖的模式（ComfyUI、WebUI 的圖是文生圖）；匯入工作流到設定頁的匯入欄
  imgmeta.init({ apply: (p) => applyParams(p, true), importWf: (f) => { app.showPage("settings"); models.importImageFile(f); } });
  F("readMeta").onclick = () => imgmeta.open();
  F("expSave").onclick = exportSave;
  F("expOpen").onclick = () => wfpanel.reveal(F("expOpen").dataset.path);
  F("expGoImport").onclick = goImport;
  F("otherModelsGo").onclick = () => { app.showPage("settings"); models.focusImport(); };
  F("hidePending").onclick=()=>{F("pendingSetup").hidden=true};
  api("/api/setup/status",{headers:{"X-Anima-Setup":"1"}}).then(s=>{
    F("pendingSetup").hidden=!(s?.pending||s?.request&&(s.running||s.cancelled||s.problems?.length));
  }).catch(()=>{F("pendingSetup").hidden=!store.get("installPending",null)});
  F("basicMissingHide").onclick = () => { F("basicMissing").hidden = true; };
  F("dirsPendingGo").onclick = restartForDirs;
  F("comfyUpdatedGo").onclick = restartForUpdate;
  F("dirsPendingHide").onclick = () => { store.set("dirsPendingHide", dirsPendingSig(app.state?.models?.dirs_pending)); F("dirsPending").hidden = true; };
  F("turboLora").onchange = () => { modelDefaults(); save(); };
  F("mossFast").onchange = (e) => setMossFast(e.target.checked);
  F("mossDeband").onchange = (e) => setMossDeband(e.target.checked);
  F("mossEdit").onchange = (e) => setMossEdit(e.target.checked);
  F("ipMethod").onchange = () => { F("denoise").value = F("ipMethod").value === "lllite" ? 1 : 0.75; F("denoiseOut").textContent = F("denoise").value; save(); };
  F("ipArea").onchange = () => { F("ipPadRow").hidden = F("ipArea").value !== "masked"; save(); };
  F("upModel").onchange = () => { syncUpscaleUi(); save(); };
  F("upRefine").onchange = () => { F("upRefineRow").hidden = !F("upRefine").checked; save(); };
  for (const id of encoderIds) F(id).addEventListener("change", () => { advHint(); rememberEncoders(); });
  F("encoderReset").onclick = () => { selectEncoders({}); advHint(); rememberEncoders(); save(); };
  for (const id of ["ctrlStart", "ctrlEnd"]) F(id).addEventListener("input", () => {
    if (+F("ctrlStart").value >= +F("ctrlEnd").value) {
      const adjust = id === "ctrlStart" ? "ctrlEnd" : "ctrlStart";
      F(adjust).value = (+F(id).value + (id === "ctrlStart" ? 0.05 : -0.05)).toFixed(2);
      F(adjust+"Out").textContent = F(adjust).value;
    }
  });
  F("hiresOn").addEventListener("change", () => { if (F("hiresOn").checked && F("steppeOn")) { F("steppeOn").checked = false; save(); } });
  F("steppeOn")?.addEventListener("change", () => { if (F("steppeOn").checked) { F("hiresOn").checked = false; save(); } });
  for (const [btnId, kind] of [["steppeInstallBtn", "steppe"], ["upSteppeInstallBtn", "steppe"], ["amInstallBtn", "artist_mixer"]]) {
    const b = F(btnId);
    if (b) b.onclick = () => installPlugin(kind, b);
  }
  refreshPlugins();
  F("stripRefine").onchange = () => { F("stripRefineRow").hidden = !F("stripRefine").checked; save(); };
  for (const id of ["stripEngine", "sheetEngine"]) {
    const sel = F(id);
    if (sel) sel.onchange = () => {
      if (id === "stripEngine") { delete stages.edit_model; delete stages.edit_loras; stageView(); }
      if (sel.value !== "auto") store.set("editEngine", sel.value); save(); };
  }
  // 四視圖：做新角色設定圖（工坊）；常用要求填進框裡；服裝參考圖（圖2）
  F("csOpen").onclick = async () => (await import("./charsheet.js")).open();
  F("sheetPreset").onchange = () => {
    const t = SHEET_PRESETS[F("sheetPreset").value];
    if (t) { F("sheetReq").value = t; save(); }
    F("sheetPreset").value = "";
  };
  const setSheetRef = (r) => { S.sheetRef = r; showSheetRef(); save(); };
  const setSheetRefFile = async (f) => { try { setSheetRef(await uploadFile(f)); } catch (e) { toast(e.message, "err"); } };
  makeDrop(F("sheetRefDrop"), setSheetRefFile);
  F("sheetRefPick").onclick = async () => { const f = await pickFile(); if (f) setSheetRefFile(f); };
  F("sheetRefGallery").onclick = () => pickFromGallery(async (rec) => setSheetRef(await api("/api/to_input", { json: { id: rec.id } })));
  F("sheetRefImg").onclick = () => setSheetRef(null);
  F("ctrlType").onchange = () => {
    const t = F("ctrlType").value;
    F("ctrlPre").value = t === "depth" ? "depth" : t === "pose" ? "pose" : t === "any" ? "canny" : "none";
    F("ctrlInvert").checked = t === "any";
    save();
  };

  // 輸入圖
  const setInitFile = async (f) => { try { setInit(await uploadFile(f)); } catch (e) { toast(e.message, "err"); } };
  makeDrop(F("initDrop"), (first, files) => {
    if (S.mode === "img2img") return refs.addFiles(files);
    return setInitFile(first);
  });
  F("initPick").onclick = async () => { const f = await pickFile(); if (f) setInitFile(f); };
  F("initFromGallery").onclick = () => pickFromGallery(async (rec) => setInit(await api("/api/to_input", { json: { id: rec.id } })));
  F("maskEdit").onclick = () => S.init && mask.open(S.init, (m) => { S.mask = m; showInit(); });
  F("initTagger").onclick = () => S.init && tagger.open({ name: S.init.name }, applyTags, fam(), triggerWords);
  // 提示詞卡的「反推」（2026-11-23）：圖生圖這類有輸入圖就推輸入圖，否則推觀景窗目前那張成品，都沒有就挑一張檔案
  F("promptTagger").onclick = async () => {
    if (S.init && (S.mode === "img2img" || !F("initBox").hidden)) return tagger.open({ name: S.init.name }, applyTags, fam(), triggerWords);
    if (S.current && !isVideo(S.current)) return tagger.open({ id: S.current.id }, applyTags, fam(), triggerWords);
    const f = await pickFile();
    if (!f) return;
    try { tagger.open({ name: (await uploadFile(f)).name }, applyTags, fam(), triggerWords); } catch (e) { toast(e.message, "err"); }
  };
  F("initParams").onclick = () => S.init?.params && applyParams(S.init.params, false);
  document.addEventListener("paste", async (e) => {
    if (!onGenPage() || $("dialog.asset-picker[open]") || !$("#imModal").hidden || !$("#loraPrev").hidden || !$("#taggerModal").hidden) return; // 讀圖片參數、換 LoRA 預覽圖、反推的視窗開著：貼給它們
    const files = [...(e.clipboardData?.files || [])].filter((x) => x.type.startsWith("image/"));
    if (!files.length) return;
    e.preventDefault();
    if (S.mode === "txt2img") setMode("img2img");
    if (S.mode === "img2img") return refs.addFiles(files);
    setInitFile(files[0]);
  });

  // 圖生圖／改圖統一參考匣（單一事實來源：refs[0] 單向投影到 S.init）
  F("refMethod").onchange = e => {
    if (SNAP_FAMS.includes(fam())) snapEnabled = e.target.value === "snap";
    else singleRefModel = e.target.value === "snap" ? F("model").value : "";
    refs.render();
    save();
  };
  F("snapRetry").onclick = async () => {
    await loadSnapCaps();
    if(localTarget()&&snapCaps?.installed&&!snapCaps.adapters?.length)
      await showCheck([{...currentCheck(),reference:true}],true);
  };
  for (const b of $$("[data-snap]")) b.onclick = () => {
    snapSettings.mode = b.dataset.snap;
    if (snapSettings.mode === "style") delete snapSettings.two_characters;
    refs.render(); save();
  };
  F("snapAdapter").onchange = e => {
    if (e.target.value) snapSettings.adapter = e.target.value; else delete snapSettings.adapter;
    delete snapSettings.two_characters;
    if (["style","mix"].includes(snapSettings.mode) && !snapCaps?.style_adapters?.includes(snapSettings.adapter || autoAdapter())) snapSettings.mode = "cs";
    refs.render(); save();
  };
  F("snapDuo").onchange = e => { snapSettings.two_characters = e.target.checked; drawSnapControls(); save(); };
  for (const [id,key] of [["mossCharacter","character_strength"],["mossStyle","style_strength"]]) {
    F(id).oninput=e=>{snapSettings[key]=+e.target.value;F(id+"Out").textContent=e.target.value;save();};
  }
  F("snapMossStrength").oninput = e => { snapSettings.strength = +e.target.value; F("snapMossOut").textContent = e.target.value; save(); };
  F("snapFidelity").oninput = e => {
    snapSettings.fidelity = +e.target.value; F("snapFidelityOut").textContent = e.target.value; save();
  };
  refs.init({
    kreaSlots:kSlots,
    mossCapacity: () => mossV4() && snapCaps?.moss_v4 ? 8 : 4,
    customCapacity: () => wfSet()?.modes?.includes("multiref") ? Math.max(1,...(wfSet().ref_slots || [16])) : 1,
    snapMode: () => snapActive() && (fam() === "moss" && !mossV4() ? "char" : snapSettings.mode || "cs"),
    active: () => S.mode === "img2img",
    onAdjust: () => { if (snapActive() && snapSettings.two_characters) drawSnapControls(); },
    family: () => fam(), prompt: F("prompt"), save: () => save(),
    onChange: () => {
      syncInitFromRefs();
      syncSize();
      familyUI();
      syncWf();
    },
  });

  // AI 改寫提示詞
  pe.init({
    prompt: F("prompt"), save: () => save(), family: () => fam(), mode: () => effectiveMode(), model: () => F("model").value,
    images: () => (S.mode === "img2img" ? refs.get().map((r) => r.name) : S.init && S.mode !== "txt2img" ? [S.init.name] : []),
    size: () => [+F("width").value, +F("height").value],
    canSize: () => !(S.mode === "inpaint" || S.mode === "upscale"),
    setSize: (w, h) => {
      if (S.mode === "img2img" && F("autoSize").checked) F("autoSize").checked = false;
      F("width").value = w; F("height").value = h; syncSize(); save();
    },
  });
  F("refSwitchModel").onclick = async () => {
    if (!familyModel("qwen21") && !S.remoteModels && !(await ensureFeature("lite_qwen","Qwen 2.1"))) return;
    const m = familyModel("qwen21", false);
    if (!m) return toast("找不到 Qwen 2.1 模型", "err");
    F("model").value = m; modelDefaults(); familySwitch(); save();
  };
  F("refSwitchMm").onclick = async () => {
    if (!familyModel("mmimage") && !S.remoteModels && !(await ensureFeature("lite_h3image","MiniMax H3 Image"))) return;
    const m = familyModel("mmimage");
    if (!m) return toast("找不到 MiniMax H3 Image 模型", "err");
    F("model").value = m; modelDefaults(); familySwitch(); save();
  };

  // 控制圖
  F("ctrlMossAdapter").onfocus = () => {
    const choices = (activeModels().loras || []).filter(l => MOSS_CONTROL.is(l.name) || /control|depth/i.test(l.name) && (!l.family || l.family === "moss"));
    F("mossAdapters").replaceChildren(...choices.map(l => el("option", { value: l.name })));
  };
  F("ctrlMossAdapter").oninput = syncMossAdapter;
  F("ctrlMossColor").onchange = syncMossAdapter;
  const setCtrlFile = async (f) => { try { S.ctrl = await uploadFile(f); showCtrl(); save(); } catch (e) { toast(e.message, "err"); } };
  makeDrop(F("ctrlDrop"), setCtrlFile);
  F("ctrlKeep").onclick=()=>{
    const {main,pose}=splitControl(collectParams().control);
    if (!S.ctrl?.name || !main?.image) return toast("請先放入獨立控制圖再疊加","err");
    S.ctrlLayers.push(...[main,pose].filter(Boolean).map(c=>({...c,enabled:true})));
    S.ctrl=null; F("ctrlOn").checked=true;
    showCtrl();save();
  };
  F("ctrlPick").onclick = async () => { const f = await pickFile(); if (f) setCtrlFile(f); };
  F("ctrlImg").onclick = () => { S.ctrl = null; showCtrl(); save(); };

  // LoRA
  F("addLora").onclick = () => loras.openPicker((l, triggers) => addLora(l, triggers), pickerFam(), { multi: true, have: new Set(S.loras.map((x) => x.name)) });

  // 種子、提示詞庫的整套設定
  F("seedRandom").onclick = () => { F("seed").value = ""; save(); };
  F("seedReuse").onclick = () => { if (S.lastSeed != null) F("seed").value = S.lastSeed; save(); };
  F("presetSave").onclick = () => library.saveDialog({ kind: "set" });
  F("presetLib").onclick = () => library.open("set");
  F("presetSel").onchange = () => {
    const v = F("presetSel").value;
    F("presetSel").value = "";
    if (v === "__other") library.open("set", "all");
    else if (v) library.useById(+v);
  };
  recipes.init({
    items:library.recipeItems, used:library.recipeUsed, edit:library.edit, refresh:library.load,
    models:activeModels, read:recipeForm, install:installRecipe, save:()=>library.saveDialog({kind:"set"}),
  });
  loraGroups=mountGroups({
    rows:()=>S.loras, available:()=>activeModels().loras||[], mismatch,
    model:()=>F("model").value, family:fam,
    replace:rows=>{ resetEditDefault(); S.loras=rows; renderLoras(); save(); }
  });
  library.init({
    onGroups:loraGroups.receive,
    recipe:recipes.use,
    collect: libSnapshot, apply: applyLibSet, insert: appendPrompt, replace: (t) => { F("prompt").value = t; save(); },
    family: () => fam(), famOf: (m) => activeModels().unet_family?.[m] || "", current: () => S.current, promptEl: () => F("prompt"),
    onChange: fillSnippets,
  });

  // 生成
  F("genBtn").onclick = generate;
  F("stopBtn").onclick = async () => {
    const id = S.running;
    if (!id || !S.pending.has(id)) {
      toast("目前沒有正在生成的圖，可到任務面板選擇要取消的項目");
      return;
    }
    await (await import("./queue.js")).cancel({ id });
  };
  document.addEventListener("keydown", (e) => {
    // 有浮層開著（提示詞庫、反推、影片、遮罩…）時不要在背景偷偷生成
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && onGenPage() && !document.querySelector(".modal:not([hidden])")) { e.preventDefault(); generate(); }
  });

  // 預覽圖動作
  F("viewImg").onclick = () => S.current && openLightboxRecord(S.current, S.results);
  F("stageStripFollow").checked = store.get("genStripFollow", true);
  F("stageStripFollow").onchange = (e) => store.set("genStripFollow", e.currentTarget.checked);
  F("stageStripGallery").onclick = () => app.showPage("gallery");
  F("viewActions").addEventListener("click", (e) => {
    const b = e.target.closest("[data-act]");
    if (b && S.current && b.dataset.act !== "download") imageAction(b.dataset.act, S.current, b.dataset.act === "play" ? F("viewMore") : b);
  });

  // 隨機頁借走生成頁面板時，面板裡的改動冒泡到隨機頁；膠囊彈出窗（#capLayer，dock.js）暫借面板時冒泡到浮層：三個都要聽（borrow.js）
  const saveSoon = debounce(save, 400), saveNow = debounce(save, 100);
  for (const pg of [F("page-gen"), F("page-taglib"), F("capLayer")].filter(Boolean)) { pg.addEventListener("input", saveSoon); pg.addEventListener("change", saveNow); }
  restore();
  seedRecent();

  // 多節點「送到」下拉＋主生成頁遠端 ComfyUI 入口（P1）＋選遠端節點動態查模型（P2）
  const genNode = F("genNode");
  if (genNode) genNode.onchange = () => syncNodeModels(genNode.value);
  const genNodeCfg = F("genNodeCfg");
  if (genNodeCfg) {
    genNodeCfg.onclick = () => {
      app.showPage("settings");
      setTimeout(() => document.getElementById("setNodes")?.scrollIntoView({ behavior: "smooth", block: "start" }), 60);
    };
  }
  if (F("remoteModelReload")) F("remoteModelReload").onclick = () => syncNodeModels(F("genNode")?.value || "", { force: true });
  if (F("remoteModelBack")) F("remoteModelBack").onclick = () => { if (F("genNode")) F("genNode").value = ""; syncNodeModels(""); };
  refreshGenNode().then(() => { if (genNode?.value) syncNodeModels(genNode.value); });
  setInterval(() => { if (document.visibilityState === "visible") refreshGenNode(); }, 15000);
}

let remoteReqSeq = 0;

/** 切換生成頁「送到」下拉時：選到遠端節點就動態抓它的模型／LoRA 清單（P2），切回自動／本機立刻恢復主節點清單 */
async function syncNodeModels(nodeId, { force = false } = {}) {
  clearTimeout(checkTimer);checkVersion++;F("basicMissing").hidden=true;
  const bar = F("remoteModelBar"), txt = F("remoteModelText");
  const info = nodeId ? lastNodes().find((n) => n.id === nodeId) : null;
  if (!info || info.kind !== "remote") {
    const hadRemote = !!S.remoteModels;
    S.remoteNode = null;
    S.remoteModels = null;
    app.remoteModels = null;
    if (bar) bar.hidden = true;
    if (hadRemote && app.state) applyModels(app.state.models || {});
    else checkBasic();
    return;
  }
  if (!force && S.remoteNode?.id === nodeId && S.remoteModels) return;
  const seq = ++remoteReqSeq;
  if (bar && txt) {
    bar.hidden = false;
    txt.textContent = `正在讀取遠端節點「${info.name}」的模型清單…`;
  }
  try {
    const r = await api(`/api/nodes/${encodeURIComponent(nodeId)}/models`, { timeout: 25000 });
    if (seq !== remoteReqSeq) return;
    S.remoteNode = { id: nodeId, name: r.name || info.name };
    S.remoteModels = r.models || {};
    app.remoteModels = S.remoteModels;
    const unetCount = (S.remoteModels.unets || []).length;
    const loraCount = (S.remoteModels.loras || []).length;
    if (bar && txt) {
      bar.hidden = false;
      txt.textContent = `遠端節點「${S.remoteNode.name}」：已切換成它的模型清單（${unetCount} 個模型、${loraCount} 個 LoRA）`;
    }
    applyModels(S.remoteModels);
  } catch (e) {
    if (seq !== remoteReqSeq) return;
    S.remoteNode = null;
    S.remoteModels = null;
    app.remoteModels = null;
    if (bar && txt) {
      bar.hidden = false;
      txt.textContent = `讀不到遠端節點「${info.name}」的模型清單：${e.message}`;
    }
    toast(`讀遠端模型清單失敗：${e.message}`, "err");
  }
}

// 換模型：卡匣插槽的卡帶退出再插入（動畫在 motion.css 第 11 段）
function swapCart() {
  const w = F("modelWell");
  if (!w) return;
  w.classList.remove("swap");
  void w.offsetWidth;  // 重新觸發動畫
  w.classList.add("swap");
  w.addEventListener("animationend", () => w.classList.remove("swap"), { once: true });
}

// 開機時幻燈片匣先放圖庫最新的 6 張（檔案還在的），待機時就有東西可以點來接著改；已經開始畫了就不放舊的
async function seedRecent() {
  try {
    const r = await api("/api/gallery?offset=0&limit=12&sort=new");
    const ids = r.items.filter((x) => !x.missing).slice(0, 6).map((x) => x.id);
    const recs = (await Promise.all(ids.map((i) => api(`/api/image/${i}`).catch(() => null)))).filter(Boolean);
    if (S.results.length || S.pending.size) return;
    for (const rec of recs) { S.results.push(rec); stripSeen.add(rec.id); }
    renderStrip();
  } catch { /* 圖庫讀不到就算了，幻燈片匣維持空的 */ }
}

// ---------------------------------------------------------------- 伺服器狀態（模型清單等）
function applyModels(m) {
  fillModels(m);
  const starter = store.get("starter", "");
  const mini = store.get("miniStarter", []);
  const miniMatch = (paths, name) => name && paths.find(p=>p.split(/[\\/]/).pop()===name);
  const miniModel = !starter && !store.get("form",{}).model && Array.isArray(mini) && miniMatch(m.unets||[],mini[0]);
  const startFamily = {moss_v4:"moss",lite_anima:"anima",lite_krea:"krea2",lite_moss4:"moss",lite_moss9:"moss",lite_qwen:"qwen21",lite_h3image:"mmimage"}[starter];
  const preset = {anima:"anima-turbo-v1.1",krea2:"krea2_turbo_int8_convrot",moss:starter==="moss_v4"?"moss_image_base_int8_convrot":"moss_image_sft_int8_convrot",qwen21:"qwen_image_2.1_turbo_int8_convrot",mmimage:"minimax_h3_image_pruned_w4a8"}[startFamily];
  const startModel = miniModel || (preset && (m.unets || []).find(n => n.toLowerCase().endsWith(preset+".safetensors")));
  if (startModel && [...F("model").options].some(o => o.value === startModel)) {
    store.set("starter", "");
    F("model").value = startModel;
  }
  mmEncoders(m.text_encoders || []);
  assetDrawer?.refresh();
  if (S.family === undefined) S.family = fam();
  fillSelect(F("sampler"), m.samplers || ["euler"], store.get("form", {}).sampler || "euler");
  fillSelect(F("scheduler"), m.schedulers || ["simple"], store.get("form", {}).scheduler || "simple");
  // 進階 VAE：第一項＝照模型預設（不送 vae）；pixel_space 是 ComfyUI 給像素空間模型用的假選項
  fillSelect(F("vaeSel"), [["", "照模型預設"], ...(m.vaes || []).filter((v) => v !== "pixel_space")], ("vaeSel" in pendingSel ? pendingSel.vaeSel : store.get("form", {}).vaeSel) || "");
  for (const id of ["clipSel","clipSel2"]) fillSelect(F(id), [["", "照模型預設"], ...(m.text_encoders || [])], "");
  loadEncoders();
  if (startFamily === "moss" && F("model").value === startModel) F("mossTe").value = starter === "lite_moss4" ? "4b" : "9b";
  const ts = F("turboLora");
  speedup.fillTurbo(ts, m.turbo_loras, ts.value || store.get("form", {}).turboLora || "");
  fillSelect(F("hiresUpscaler"), m.upscalers || [], store.get("form", {}).hiresUpscaler || "4x-AnimeSharp.safetensors");
  const upOpts = [
    ["steppe:wan21", "Steppe 一步放大（Anima／Qwen・不改臉免二採）"],
    ["steppe:flux2", "Steppe 一步放大（MOSS／FLUX.2・不改臉免二採）"],
    ...(m.upscalers || []).map((u) => [u, u]),
  ];
  fillSelect(F("upModel"), upOpts, store.get("form", {}).upModel || "steppe:wan21");
  syncUpscaleUi();
  for (const k of Object.keys(pendingSel)) delete pendingSel[k];
  library.fillPickers();
  if (startModel && F("model").value === startModel) {
    modelDefaults(); familySwitch();
    if (startFamily === "moss" && fastLora()) setMossFast(true);
    if (miniModel) {
      for (const [key,name] of [["mmTe",mini[1]],["mmPe",mini[3]]]) {
        const match=miniMatch(Array.from(F(key).options,o=>o.value),name);
        if (match) F(key).value=match;
      }
      store.set("miniStarter",[]);
    }
    save();
  } else if (F("model").value && isTurboModel() && !snapActive() &&
      (!store.get("form", {}).model || (F("steps").value === "20" && F("cfg").value === "4.5"))) {
    modelDefaults();
    save();
  }
  if (starter === "lite_h3") {
    store.set("starter", "");
    toast("影片模型已安裝，請開啟「影片」開始製作。", "ok");
  }
  if (!F("negative").value) F("negative").value = defaultNeg();  // 工作流：空白＝照工作流自己的負面提示詞
  const meta = Object.fromEntries((m.loras || []).map((x) => [x.name, x]));
  for (const l of S.loras) if (meta[l.name]) Object.assign(l, { min: meta[l.name].min, max: meta[l.name].max, slider: meta[l.name].slider });
  renderLoras();
  wfFresh = true;
  try { modelHint(); stageView(); } finally { wfFresh = false; }
  promptx.refresh();
  prompttabs.refresh();
}

function syncUpscaleUi() {
  const isSteppe = (F("upModel")?.value || "").startsWith("steppe:");
  if (F("upHffRow")) F("upHffRow").hidden = !isSteppe;
  if (F("upRefineWrap")) F("upRefineWrap").hidden = isSteppe;
  if (F("upRefineRow")) F("upRefineRow").hidden = isSteppe || !F("upRefine")?.checked;
}

let pluginStatus = null;
async function refreshPlugins() {
  try {
    pluginStatus = await api("/api/plugins/status");
    const stLoaded = !pluginStatus.online || !!pluginStatus.steppe?.loaded;
    const amLoaded = !pluginStatus.online || !!pluginStatus.artist_mixer?.loaded;
    if (F("steppePluginBar")) F("steppePluginBar").hidden = stLoaded;
    if (F("upSteppePluginBar")) F("upSteppePluginBar").hidden = stLoaded;
    if (F("amPluginBar")) F("amPluginBar").hidden = amLoaded;
  } catch {}
}

async function installPlugin(kind, btn) {
  const orig = btn.textContent;
  btn.disabled = true;
  btn.textContent = "安裝中…";
  try {
    const r = await api(`/api/plugins/${kind}/install`, { json: {}, timeout: 600000 });
    toast(r.restart ? "外掛已安裝完成，請重開 ComfyUI 讓新節點生效" : "外掛已就緒", "ok");
    await refreshPlugins();
  } catch (e) {
    toast("安裝外掛失敗：" + e.message, "err");
  } finally {
    btn.disabled = false;
    btn.textContent = orig;
  }
}

export async function refreshModelChoices() {
  if (S.remoteNode) await syncNodeModels(S.remoteNode.id, { force:true });
  else await app.refreshState();
}
export function onState(st) {
  // 正看著遠端節點模型清單時，主節點狀態刷新不要把遠端選單洗回本機
  if (S.remoteModels) return;
  applyModels(st.models || {});
  refreshPlugins();
}

// GGUF 是容器，不能由副檔名推定工作流。以當前節點的清單與真正列入選單的選項為準。
const isGguf = name => /\.gguf$/i.test(name);
function showGgufInfo(m, sel) {
  const box = F("ggufInfo");
  box.hidden = typeof m.gguf_loader !== "boolean";
  if (box.hidden) return;
  if(F("ggufInstall")) F("ggufInstall").hidden = !!m.gguf_loader || !!S.remoteNode;
  const files = (m.unets || []).filter(isGguf);
  const listed = new Set([...sel.options].map(o => o.value));
  const skipped = files.filter(name => !listed.has(name));
  const count = files.length - skipped.length;
  F("ggufSummary").textContent = files.length ? "GGUF 模型 · 已列出 " + count + " / " + files.length + " 個" : "找不到 GGUF？";
  const help = !m.gguf_loader
    ? "讀不到 UnetLoaderGGUF。請在目前這台 ComfyUI 安裝或啟用 ComfyUI-GGUF，重開 ComfyUI 後再重新整理。"
    : !files.length
      ? "已連上 UnetLoaderGGUF，清單是空的。請把繪圖主模型放進目前這台 ComfyUI 的 models/diffusion_models 或 models/unet 資料夾，再重新整理。"
      : "選擇標有 GGUF 的主模型會自動使用 UnetLoaderGGUF。能否載入仍取決於節點版本與模型架構。";
  const source = S.remoteNode
    ? " 遠端沒有本機同名檔時，會用檔名推測模型家族。"
    : " 本機依檔頭辨識，請確認繪匣能讀到模型資料夾。";
  F("ggufStatus").textContent = help + (skipped.length
    ? source + " 下列檔案未列入生圖選單。影片請到影片頁，SDXL 需整包 checkpoint，其他架構可匯入作者的工作流。"
    : files.length && S.remoteNode ? source : "");
  const list = F("ggufSkipped");
  list.hidden = !skipped.length;
  list.replaceChildren(...skipped.map(name => el("li", {translate:"no"}, name)));
}

// 模型選單依家族分組；認不出家族的模型（例如別的架構）不列出，免得選了跑不動
function fillModels(m) {
  const sel = F("model"), had = sel.value, want = had || store.get("form", {}).model || "anima-turbo-v1.1.safetensors";
  const fams = m.unet_family || {};
  sel.innerHTML = "";
  // 只列內建流程支援的家族。GGUF 保留完整檔名作為送件值與搜尋依據。
  for (const [key, label] of Object.entries(m.family_names || { anima: "Anima" }).filter(([k]) => BUILTIN_FAMS.includes(k))) {
    const items = (m.unets || []).filter((x) => fams[x] === key);
    if (!items.length) continue;
    const og = el("optgroup", { label });
    for (const x of items) og.append(el("option", { value: x }, isGguf(x) ? "GGUF · " + x : x.replace(/\.safetensors$/, "")));
    sel.append(og);
  }
  const flows = (m.image_workflows || []).filter(w=>!/^PD-K2-v1-(identity|scene|outfit|compose|edit|sheet)-/.test(w.name));
  if (flows.length) sel.append(el("optgroup", { label: "⚙ 生圖工作流" }, ...flows.map((w) => el("option", { value: w.id, title: (w.modes || []).map((m) => modeName[m] || m).join("、") }, "⚙ " + w.name))));
  if ([...sel.options].some((o) => o.value === want)) sel.value = want;
  else if (had && sel.options.length) {
    // 畫面上選的模型從清單消失了（檔案移走、改名、外部資料夾拿掉）：選單會自己跳到第一個，
    // 但程式改 value 不會觸發 onchange，步數／CFG／負面詞還是上一顆的。照換模型的流程走一次，並講一聲
    modelDefaults(); familySwitch(); save();
    toast(`原本選的模型「${had.replace(/\.safetensors$/, "")}」不在清單裡了，改用「${sel.selectedOptions[0]?.textContent || sel.value}」，步數和 CFG 換成它的預設`, "err");
  }
  showGgufInfo(m, sel);
  // ComfyUI 連上了、卻一個認得的模型都沒有（多半是安裝精靈跳過了下載）：給一個回到下載畫面的入口
  F("noModels").hidden = !((app.state?.online || !!S.remoteModels) && Array.isArray(m.unets)) || sel.options.length > 0;
  // 只有 SDXL、Flux 這類內建畫不了的模型（老手）：選單裡不列，告訴他可以把自己的工作流匯進來用。
  // 後端 other_families 另外算了 checkpoints 資料夾的；已經匯入過工作流就不再提
  const other = {};
  for (const x of m.unets || []) { const f = fams[x]; if (f && f !== "other" && !BUILTIN_FAMS.includes(f)) other[f] = (other[f] || 0) + 1; }
  for (const [f, n] of Object.entries(m.other_families || {})) if (!BUILTIN_FAMS.includes(f)) other[f] = Math.max(other[f] || 0, n);
  const names = Object.entries(other).map(([f, n]) => `${(m.family_names || {})[f] || f} ${n} 個`);
  F("otherModels").hidden = !(app.state?.online && names.length && !flows.length);
  if (names.length) F("otherModelsText").textContent = `你的 ComfyUI 裡還有 ${names.join("、")}：生圖站內建的功能畫不了它們，但可以把你平常用的 ComfyUI 工作流匯進來用（之後模型選單最下面會出現「⚙ 工作流」）。`;
  paintDirsPending(m.dirs_pending);
  paintComfyUpdated(m.comfy_updated);
  checkBasic(m);
}

// 加了外部模型資料夾、ComfyUI 還沒讀到：提醒重開（後端 model_dirs::pending_restart）。「不要再提醒」只記這一組資料夾，之後又加新的會再提醒
const dirsPendingSig = (p) => (p?.list || []).map((d) => `${d.kind}|${d.path}`).sort().join("\n");
function paintDirsPending(p) {
  const box = F("dirsPending");
  box.hidden = !p?.list?.length || !app.state?.online || store.get("dirsPendingHide", "") === dirsPendingSig(p);
  if (box.hidden) return;
  F("dirsPendingList").textContent = p.list.map((d) => `${d.label}（${d.path}）`).join("、");
  F("dirsPendingGo").hidden = !p.can_restart;
  F("dirsPendingManual").hidden = !!p.can_restart;
}
function paintComfyUpdated(u) {
  const box = F("comfyUpdated");
  box.hidden = !u?.list?.length;
  if (box.hidden) return;
  F("comfyUpdatedList").textContent = u.list.join("、");
  F("comfyUpdatedGo").hidden = !u.can_restart;
  F("comfyUpdatedManual").hidden = !!u.can_restart;
}
async function restartForUpdate() {
  try {
    await api("/api/models/restart_comfy", { json: {} });
    F("comfyUpdated").hidden = true;
    toast("ComfyUI 重開中，大約半分鐘後就是新版", "ok");
  } catch (e) { toast(e.message, "err"); }
}

// 安裝清單裡的檔（MOSS 加速／編輯 LoRA）不在：問要不要下載，下載好重新整理模型清單再接著做 then（/api/models/fetch_listed）
// 清單裡的 LoRA：檔名對得上 re，或是後端說「別的資料夾已經有同一顆」時記下的名稱（store loraAlias，fetchListed 寫）
function listed(d) {
  d.is = (name) => d.re.test(name) || name === store.get("loraAlias", {})[d.rel];
  return d;
}
fetchListed.last = {};
const rememberAlias = (rel, lora) => lora && store.set("loraAlias", { ...store.get("loraAlias", {}), [rel]: lora });

async function fetchListed(rel, label, size, then) {
  // 先問有沒有：別的資料夾有大小＋SHA256 一樣的同一顆也算（後端回它的名稱 lora），就不用問要不要下載
  try {
    const c = await api("/api/models/fetch_listed", { json: { rel, check: true } });
    if (c.have) {
      // 檔在、LoRA 選單卻還沒列出來（ComfyUI 還沒讀到）：then 又會叫回來，不要一直繞
      if (Date.now() - (fetchListed.last[rel] || 0) < 10000) return toast(`${label.trim()}的檔已經在了，但 ComfyUI 的清單還沒更新：等幾秒再試，或到模型頁按「重開 ComfyUI」`, "err");
      fetchListed.last[rel] = Date.now();
      rememberAlias(rel, c.lora);
      await app.refreshState();
      return then();
    }
  } catch { /* 問不到就照舊問要不要下載 */ }
  if (!confirm(`找不到${label}（${rel}）。現在下載嗎？約 ${size}，下載好會自動套用。`)) return;
  try {
    const r = await api("/api/models/fetch_listed", { json: { rel } });
    if (r.have) { rememberAlias(rel, r.lora); await app.refreshState(); return then(); }
    toast(`開始下載${label}（約 ${size}），好了會自動套用；進度在設定頁的下載清單`, "ok");
    const t = setInterval(async () => {
      let d;
      try { d = ((await api("/api/models/downloads")).downloads || []).find((x) => x.id === r.id); } catch { return; }
      if (!d || d.status === "run") return;
      clearInterval(t);
      if (d.status !== "done") return toast(`${label}下載失敗：${d.error || "不明原因"}（再勾一次會接著下載）`, "err");
      await app.refreshState();
      toast(`${label}下載好了`, "ok");
      then();
    }, 2000);
  } catch (e) { toast(e.message, "err"); }
}

async function restartForDirs() {
  try {
    await api("/api/models/restart_comfy", { json: {} });
    F("dirsPending").hidden = true;
    toast("ComfyUI 重開中，大約半分鐘後模型選單就會多出來", "ok");
  } catch (e) { toast(e.message, "err"); }
}

let checkTimer,checkVersion=0;
function localTarget(){
  return localOnly()||(!S.remoteModels&&F("genNode")?.value==="main");
}
function currentCheck(){
  const family=F("model").value?fam():"";
  return {family,clip_name:clipExpected[family]?F("clipSel").value:"",clip_name2:F("clipSel2").value,
    mm_te:F("mmTe").value,moss_te:F("mossTe").value,vae:F("vaeSel").value};
}
async function showCheck(requests,required=false){
  const version=++checkVersion;
  clearTimeout(checkTimer);
  let issues;
  try{issues=await inspectModels(requests)}catch{issues=[{status:"unknown"}]}
  if(version!==checkVersion)return false;
  const box=F("basicMissing");
  box.hidden=!issues.length;
  if(!issues.length)return true;
  F("basicMissingText").textContent=describe(issues);
  F("basicRepair").hidden=!issues.some(i=>i.status==="missing");
  F("basicRepair").onclick=async()=>{
    try{await repairModels(requests,async()=>{await app.refreshState();if(snapActive())await loadSnapCaps()})}catch(e){toast(e.message,"err")}
    if(version===checkVersion)await showCheck(requests);
  };
  F("basicRecheck").onclick=()=>showCheck(requests);
  if(required)toast(describe(issues),"err");
  return false;
}
function checkBasic(){
  clearTimeout(checkTimer);
  checkVersion++;
  F("basicMissing").hidden=true;
  if(!app.state?.online||!localTarget())return;
  checkTimer=setTimeout(async()=>{
    const pending=installedChecks(store.get("verifyPacks",[]));
    const version=checkVersion+1;
    await showCheck([currentCheck(),...pending]);
    if(checkVersion===version&&pending.length)store.set("verifyPacks",[]);
  },350);
}

const isQwenAnime = () => fam() === "qwen21" && /anime/i.test(F("model").value || "");
// MOSS-Image：官方使用說明建議的負面詞拿掉 nsfw（設定頁的預設負面詞是 Anima 用的 tag）
const MOSS_NEG = "worst quality, bad anatomy, watermark, jpeg artifact";
// SDXL 系（Illustrious、NoobAI、Pony）：NoobAI-XL 1.1 官方說明的負面詞，拿掉 nsfw 和防獸人的那幾個（跟 graphs.rs SDXL_NEG 同一句）
const SDXL_NEG = "worst quality, old, early, low quality, lowres, signature, username, logo, bad hands, mutated hands";
// SDXL 加速版（Lightning、Hyper、Turbo、DMD2、LCM）：檔名看得出來（跟 graphs.rs is_fast_sdxl 同一套）
const isFastSdxl = () => /lightning|hyper|turbo|dmd|lcm/i.test(F("model").value || "");
const sdxlSub = () => activeModels().unet_sub?.[F("model").value] || "";
// 生圖工作流：負面詞空白＝照工作流自己寫的
// Krea 2：Turbo 是 CFG 1，官方範本的負面＝把正面歸零（graphs.rs neg_text），負面詞不會用到；預設留空
const defaultNeg = () => (fam() === "qwen21" ? (isQwenAnime() ? QWEN_ANIME_NEG : QWEN_NEG) : fam() === "moss" ? MOSS_NEG : fam() === "sdxl" ? SDXL_NEG : fam() === "custom" || fam() === "krea2" ? "" : (app.state?.settings?.negative || ""));

// MOSS 快速：lodestones 的 8 步 DMD 加速 LoRA 掛 0.35、步數 10（2026-10-17 實測 3070：25 步約 40 秒 → 約 16 秒，構圖畫風接近）
// 勾選狀態不另外存：清單裡有啟用這顆 LoRA 就算開著（手動移除它，勾勾也會跟著取消）
const MOSS_FAST = listed({ re: /(^|[\\/])moss_speed_dmd[^\\/]*\.safetensors$/i, rel: "loras/moss/moss_speed_dmd_lodestones.safetensors", strength: 0.35, steps: 10, normal: 25 });
const fastLora = () => (activeModels().loras || []).find((x) => MOSS_FAST.is(x.name));
const fastOn = () => S.loras.some((l) => l.enabled && MOSS_FAST.is(l.name));

// MOSS 色彩／深度控制的轉接器（darask0，2026-10-31）：用一般 LoRA 載入器掛，所以放在 loras 底下；graphs.rs MOSS_CONTROL_LORA
const MOSS_CONTROL = listed({ re: /(^|[\\/])moss-color-depth-control[^\\/]*\.safetensors$/i, rel: "loras/moss/moss-color-depth-control.safetensors" });
const controlLora = () => {
  const name = F("ctrlMossAdapter").value.trim();
  return (activeModels().loras || []).find(x => name ? x.name.replaceAll("\\", "/") === name.replaceAll("\\", "/") : MOSS_CONTROL.is(x.name));
};
function syncMossAdapter() {
  F("ctrlMossColors").disabled = !F("ctrlMossColor").checked;
  F("mossAdapterHint").textContent = controlLora() ? "" : F("ctrlMossAdapter").value.trim()
    ? "找不到這個轉接器，請從清單重選或清空改為自動。"
    : "尚未安裝預設轉接器。按生成會先詢問是否補裝，也可在上方選用自己的檔案。";
}

// MOSS 照指令改圖（2026-10-30）：圖生圖時輸入圖當參考圖（ComfyUI 的 TextEncodeMOSSImageEdit，comfy_moss 補丁移植），掛編輯 LoRA
// 預設的 chinoll Moss-Image-Edit 在 MOSS 包裡；使用者自己掛了別的編輯 LoRA（Civitai）就不加
const MOSS_EDIT = listed({ re: /(^|[\\/])moss_edit_chinoll[^\\/]*\.safetensors$/i, rel: "loras/moss/moss_edit_chinoll.safetensors", strength: 1.0 });
const canMossEdit = () => fam() === "moss" && effectiveMode() === "img2img";
const editOn = () => canMossEdit() && F("mossEdit").checked;
// 只收放由開關建立的那一列。手動列（含舊草稿）即使同名也不接管。
let parkedEdit = null, editRequest = 0;
function resetEditDefault(row) {
  ++editRequest;
  parkedEdit = row?.autoMossEdit ? { ...row } : null;
}
function hasManualEdit() {
  return S.loras.some(l => !l.autoMossEdit && (MOSS_EDIT.is(l.name) ||
    (l.enabled && !mismatch(l) && /edit|a2r|2real|2anime/i.test(l.name))));
}
function syncEditDefault() {
  const i = S.loras.findIndex(l => l.autoMossEdit);
  if (i < 0 && !parkedEdit) return false;
  const needed = editOn() && !hasManualEdit();
  if (needed === (i >= 0)) return false;
  if (needed) {
    S.loras.push(parkedEdit);
    parkedEdit = null;
  } else {
    [parkedEdit] = S.loras.splice(i, 1);
  }
  return true;
}
function setMossEdit(on) {
  const request = ++editRequest;
  F("mossEdit").checked = on;
  if (editOn() && !hasManualEdit() && !parkedEdit && !S.loras.some(l => l.autoMossEdit)) {
    const l = (activeModels().loras || []).find(x => MOSS_EDIT.is(x.name) && !mismatch(x));
    if (!l) fetchListed(MOSS_EDIT.rel, " MOSS 編輯 LoRA", "300 MB", () => {
      if (request === editRequest && editOn()) setMossEdit(true);
    });
    else parkedEdit = { autoMossEdit:true, name:l.name, strength:MOSS_EDIT.strength, enabled:true, title:l.title, min:l.min, max:l.max, slider:l.slider };
  }
  renderLoras();
  familyUI();
  save();
}

// MOSS 去色帶（2026-10-31）：MATLOWAI/MOSS-Image-SFT-DeBand 的 L37–41 權重差，一般 LoRA 載入器、強度 1.0，只對 SFT 模型有意義
const MOSS_DEBAND = listed({ re: /(^|[\\/])moss_image_sft_banding_fix_L37-41[^\\/]*\.safetensors$/i, rel: "loras/moss/Excellent-Loras/SFT伪影修复/moss_image_sft_banding_fix_L37-41_bf16.safetensors" });
const debandOn = () => S.loras.some((l) => l.enabled && MOSS_DEBAND.is(l.name));
function setMossDeband(on) {
  if (on) {
    const l = (activeModels().loras || []).find((x) => MOSS_DEBAND.is(x.name));
    if (!l) {
      F("mossDeband").checked = false;
      return fetchListed(MOSS_DEBAND.rel, " MOSS 去色帶修正", "1.1 GB", () => { F("mossDeband").checked = true; setMossDeband(true); });
    }
    const have = S.loras.find((x) => x.name === l.name);
    if (have) Object.assign(have, { enabled: true, strength: 1.0 });
    else S.loras.push({ name: l.name, strength: 1.0, enabled: true, title: l.title, min: l.min, max: l.max, slider: l.slider });
  } else S.loras = S.loras.filter((x) => !MOSS_DEBAND.is(x.name));
  renderLoras();
  save();
}

function setMossFast(on) {
  if (on) {
    const l = fastLora();
    if (!l) {
      F("mossFast").checked = false;
      return fetchListed(MOSS_FAST.rel, " MOSS 加速 LoRA", "1.1 GB", () => { F("mossFast").checked = true; setMossFast(true); });
    }
    const have = S.loras.find((x) => x.name === l.name);
    if (have) Object.assign(have, { enabled: true, strength: MOSS_FAST.strength });
    else S.loras.push({ name: l.name, strength: MOSS_FAST.strength, enabled: true, title: l.title, min: l.min, max: l.max, slider: l.slider });
    S.fastPrevSteps = +F("steps").value;
    F("steps").value = MOSS_FAST.steps;
  } else {
    S.loras = S.loras.filter((x) => !MOSS_FAST.is(x.name));
    F("steps").value = S.fastPrevSteps && S.fastPrevSteps !== MOSS_FAST.steps ? S.fastPrevSteps : MOSS_FAST.normal;
  }
  renderLoras();
  modelHint();
  save();
}

// 換模型：負面詞若還是某個模型的預設值，就換成新模型的預設（自己改過的不動）；換家族時圖生圖重繪幅度也換成建議值
export function mmSize(ratio, mp) {
  const [a, b] = ratio.split(":").map(Number);
  const scale = Math.sqrt(mp * 1024 * 1024 / (a * b));
  return { w: Math.round(a * scale / 32) * 32, h: Math.round(b * scale / 32) * 32 };
}

function mmDimensions() {
  const { w, h } = mmSize(F("mmRatio").value, +F("mmMp").value);
  F("width").value = w;
  F("height").value = h;
  syncSize();
}

function mmEncoders(names) {
  const files = (pattern) => names.filter((n) => pattern.test(n.split(/[\\\\/]/).pop()));
  const te = files(/^qwen3vl_32b_minimax_h3_(nvfp4_awq|int8_convrot)\.safetensors$/i);
  const pe = files(/^(qwen3\.5_9b_w4a8_gptq|qwen3\.8_27b_minimax_h3_image_pe_w4a8_gptq)\.safetensors$/i);
  const prior = F("mmPe").options.length ? F("mmPe").value : store.get("form", {}).mmPe;
  fillSelect(F("mmTe"), te, pendingSel.mmTe || te.find((n) => n.includes("nvfp4")));
  F("mmPe").replaceChildren(el("option", {value:""}, "關"), ...pe.map((n) => el("option", {value:n}, n.includes("27b") ? "27B PE" : "9B")));
  F("mmPe").value = pe.includes(prior) ? prior : "";
}

function mmDefaultPe() {
  // 預設關閉提示詞擴寫器（8GB 顯卡跑思考 VLM 很慢，且可能過濾內容；使用者可手動開啟）
  const sel = F("mmPe");
  if (!sel.value) sel.selectedIndex = 0;
}

// 階段未指定 LoRA 時沿用同家族的生成頁；空陣列明確代表停用。
let stages = {};
function stageFields(data = {}) {
  data ??= {};
  const fields = {};
  for (const key of ["edit_model","edit_loras","refine_model","refine_family","refine_loras"])
    if (data[key] != null) fields[key] = structuredClone(data[key]);
  return fields;
}
function editFamily() {
  const engine = F("stripEngine").value;
  return engine === "auto" ? (fam() === "mmimage" ? "mmimage" : "qwen21") : engine;
}
function stageView() {
  if (S.mode !== "strip") return;
  const models = activeModels(), families = models.unet_family || {};
  const menu = (label, opts, value, change) => {
    const select = el("select", {"aria-label":label, onchange:e=>{ change(e.target.value); stageView(); save(); }});
    fillSelect(select,opts,value);
    if (value && select.value !== value) select.append(el("option",{value,selected:true},"找不到 · "+value));
    return select;
  };
  for (const stage of ["edit","refine"]) {
    const box = F(stage+"Stage"), first = stage === "edit", title = first ? "改圖" : "精修";
    const mk = stage+"_model", lk = stage+"_loras";
    const family = first ? editFamily() : stages.refine_family || "anima";
    const model = stages[mk] || "";
    const choices = Object.entries(families).filter(([,f])=>first ? f === family : BUILTIN_FAMS.includes(f));
    const fallback = first ? family === fam() ? "沿用生成頁" : family === "mmimage" ? "自動選 H3 Image" : "預設 Qwen 2.1 Turbo" : "舊版預設 · Anima Turbo v1.1";
    const modelMenu = menu(title+"底模",[["",fallback],...choices.map(([n,f])=>[n,famShort(f)+" · "+n.replace(/\.safetensors$/i,"")])],model,v=>{
      if (v) stages[mk] = v; else delete stages[mk];
      if (!first) {
        if (v) stages.refine_family = families[v]; else delete stages.refine_family;
        if (family !== (stages.refine_family || "anima")) delete stages[lk];
      }
    });
    const list = stages[lk];
    const opts = (models.loras || []).filter(l=>l.family===family);
    const source = !Array.isArray(list) ? "inherit" : list.length ? "custom" : "off";
    const inherit = family === fam() ? "沿用生成頁 LoRA" : "自動（不同家族，不掛載）";
    const mode = menu(title+" LoRA",[["inherit",inherit],["off","停用"],["custom","單獨設定"]],source,v=>{
      if (v==="inherit") delete stages[lk];
      else stages[lk] = v==="off" ? [] : [{name:"",strength:1}];
    });
    box.replaceChildren(el("label",{},el("span",{class:"sub"},title+"底模"),modelMenu),
      el("label",{},el("span",{class:"sub"},title+" LoRA"),mode));
    if (source !== "custom") continue;
    for (const [i,l] of list.entries()) {
      const pick = menu(title+" LoRA "+(i+1),[["",opts.length?"選擇 LoRA":"沒有相容的 LoRA"],...opts.map(o=>o.name)],l.name,v=>l.name=v);
      const weight = el("input",{type:"number",min:-2,max:3,step:0.05,value:l.strength??1,"aria-label":title+"權重 "+(i+1),
        onchange:e=>{e.target.value=l.strength=clamp(+e.target.value,-2,3); save();}});
      box.append(el("div",{class:"stage-lora"},pick,weight,el("button",{type:"button",class:"akey sm","aria-label":"移除 LoRA",onclick:()=>{list.splice(i,1);stageView();save();}},"×")));
    }
    if (list.every(l=>l.name)) box.append(el("button",{type:"button",class:"akey sm",onclick:()=>{list.push({name:"",strength:1});stageView();save();}},"＋ LoRA"));
  }
}
function stageParams() {
  const out = stageFields(stages);
  for (const key of ["edit_loras","refine_loras"]) if (out[key]) out[key] = out[key].filter(l=>l.name);
  if (!F("stripRefine").checked) {
    delete out.refine_family; delete out.refine_model; delete out.refine_loras;
  }
  return out;
}

function familySwitch() {
  stageView();
  if (encoderOwner !== encoderKey()) loadEncoders();
  advHint();
  renderLoras();
  const f = fam();
  const neg = F("negative").value.trim();
  if (!neg || [app.state?.settings?.negative || "", QWEN_NEG, QWEN_ANIME_NEG, MOSS_NEG, SDXL_NEG].some((d) => d.trim() === neg)) F("negative").value = defaultNeg();
  // 換到另一組工作流（家族都是 custom）也要重新檢查 LoRA 合不合
  const wfChanged = f === "custom" && S.wfModel !== F("model").value;
  if (S.family && S.family !== f) {
    if (S.mode === "img2img") { F("denoise").value = f === "qwen21" || f === "mmimage" ? 1 : 0.6; F("denoiseOut").textContent = F("denoise").value; }
  }
  if ((S.family && S.family !== f) || wfChanged) {
    const off = S.loras.filter(mismatch).length;
    if (off) toast(`清單裡有 ${off} 個 LoRA 不適用這個模型，生成時會略過（劃掉的那幾個）`);
    renderLoras();
  }
  if (S.family !== f) {
    if (f === "mmimage") { mmDimensions(); mmDefaultPe(); }
    syncSize();
    if (refs.isMultiFamily(f) && refs.get().length > refs.maxRefs(f)) toast(`目前有 ${refs.get().length} 張參考圖，新家族最多 ${refs.maxRefs(f)} 張，請先移除多出的圖。`, "err");
    else if (!refs.isMultiFamily(f) && refs.get().length > 1) toast("目前模型只吃第 1 張主圖，其餘參考圖會先保留（切回 Qwen 2.1／MiniMax 可用全部）");
    refs.render();
  }
  prompttabs.refresh();
  S.family = f;
  S.wfModel = f === "custom" ? F("model").value : null;
  library.fillPickers();

}

function fillSelect(sel, items, want) {
  const cur = sel.value || want;
  sel.innerHTML = "";
  const vals = [];
  for (const it of items) {
    const [v, lbl] = Array.isArray(it) ? it : [it, it.replace(/\.safetensors$|\.pth$/, "")];
    vals.push(v);
    sel.append(el("option", { value: v }, lbl));
  }
  if (vals.includes(cur)) sel.value = cur;
  else if (vals.includes(want)) sel.value = want;
}

function isTurboModel() { return /turbo/i.test(F("model").value || ""); }
// 進階 shift 的模型預設值（ComfyUI supported_models 的 sampling_settings；Qwen 2.1、Krea 2 是 Flux 式 mu，換成線性 shift＝e^mu）。
// 跟 graphs::user_shift 同一份家族清單；不在清單裡的家族不能調
const SHIFT_DEF = { anima: "3", moss: "5", qwen21: "1.99", krea2: "3.16", mmimage: "1" };
const shiftOk = () => fam() in SHIFT_DEF && !(fam() === "qwen21" && (isTurboModel() || isOfficialTurbo()));
/** 進階區：shift 的預設值、能不能調，摘要寫出目前改了什麼（收起來也看得到） */
// 模型與送圖節點一起當索引，防止本機的檔名帶去別台。
const encoderIds = ["clipSel", "clipSel2", "clipSkip", "vaeSel", "shift", "mossTe", "mmTe"];
const encoderKey = () => JSON.stringify([F("genNode")?.value || "", fam(), F("model").value]);
let encoderOwner = "";
function rememberEncoders() {
  if (!F("model").value || encoderOwner !== encoderKey() || fam() === "custom") return;
  const values = Object.fromEntries(encoderIds.map(k => [k,F(k).value]));
  store.set("modelEncoders", {...store.get("modelEncoders", {}), [encoderOwner]: values});
}
function selectEncoders(values, warnings = [], pair = fam() === "sdxl") {
  for (const id of encoderIds) {
    const e = F(id);
    const value = values[id] ?? "";
    if (e.tagName === "SELECT" && !Array.from(e.options).some(o => o.value === value)) {
      if (value && id !== "mmTe" && id !== "mossTe") warnings.push("找不到 " + value + "，已改用預設");
      if (id === "mmTe") e.value = Array.from(e.options).find(o=>o.value.includes("nvfp4"))?.value || e.options[0]?.value || "";
      else e.selectedIndex = 0;
    } else e.value = value;
    delete pendingSel[id];
  }
  if (pair && Boolean(F("clipSel").value) !== Boolean(F("clipSel2").value) && warnings.length)
    F("clipSel").value = F("clipSel2").value = "";
  encoderOwner = encoderKey();
}
function loadEncoders() {
  const current = store.get("form", {});
  const saved = store.get("modelEncoders", {})[encoderKey()];
  const warnings = [];
  selectEncoders(saved || (current.model === F("model").value && !S.remoteModels ? current : {}), warnings);
  if (warnings.length) toast(warnings.join("、"), "err");
}
const clipExpected = {
  anima: ["Qwen3 0.6B", /qwen_?3_?0[._]?6b/i],
  qwen21: ["Qwen3-VL 8B", /qwen_?3_?vl_?8b/i],
  krea2: ["Qwen3-VL 4B", /qwen_?3_?vl_?4b/i],
  moss: ["Qwen3.5 9B", /qwen3[._]5_?9b/i],
  sdxl: ["CLIP-L ＋ CLIP-G", /clip[_-]?l/i]
};
function encoderStatus(family, first, second, skip) {
  const [name, pattern] = clipExpected[family] || [];
  if (!name) return ["", ""];
  if (family === "sdxl") {
    if (skip !== "" && (!Number.isInteger(+skip) || +skip < 1 || +skip > 12)) return ["error","CLIP Skip 請填 1 到 12 的整數，或留白。"];
    if (!!first !== !!second || (first && first === second)) return ["error","請分別選擇兩個不同的 CLIP-L 和 CLIP-G 檔案，或一起還原預設。"];
  }
  if (!first) return ["",family === "sdxl" ? "使用模型內建雙編碼器。外接時兩個檔案都要選。層數留白會沿用模型設定。" : "自動配對 " + name + "。可選擇節點上已安裝的其他相容版本。"];
  const base = n => n.split(/[\\/]/).pop().replaceAll("-", "_");
  if (!pattern.test(base(first)) || (family === "sdxl" && !/clip_?g/i.test(base(second))))
    return ["warn","檔名與常用的 " + name + " 不符，請核對架構。改名過的相容檔仍可使用。"];
  return ["","已指定檔案，請確認架構符合 " + name + "。"];
}
function encoderUI() {
  const family = fam(), pair = family === "sdxl";
  const enabled = !!clipExpected[family] && !(family === "moss" && F("mossTe").value === "4b");
  F("encoderBox").hidden = !enabled;
  F("clipPair").hidden = F("skipRow").hidden = !pair;
  F("clipLabel").textContent = pair ? "CLIP-L" : "CLIP／文字編碼器";
  const [level, text] = encoderStatus(family,F("clipSel").value,F("clipSel2").value,F("clipSkip").value);
  F("encoderHint").className = "muted sm " + level;
  F("encoderHint").textContent = text;
  F("encoderReset").hidden = family === "custom";
  return enabled && level === "error" ? text : "";
}
function loraParams(l) {
  const result = { name:l.name, strength:l.strength };
  if (fam() === "sdxl" && l.strength_clip != null) result.strength_clip = l.strength_clip;
  return result;
}

function advHint() {
  encoderUI();
  checkBasic();
  const ok = shiftOk(), d = SHIFT_DEF[fam()];
  F("shift").disabled = !ok;
  F("shift").placeholder = ok ? `預設 ${d}` : "不適用";
  F("shift").title = ok ? `空白＝模型預設 ${d}` : fam() in SHIFT_DEF ? "Qwen 2.1 Turbo 用固定排程，shift 沒有作用" : "這個模型家族不能調 shift";
  F("vaeSel").disabled = fam() === "custom";
  const parts = [];
  if (ok && parseFloat(F("shift").value) > 0) parts.push(`Shift ${F("shift").value}`);
  if (F("vaeSel").value && fam() !== "custom") parts.push(`VAE ${F("vaeSel").value.replace(/\.safetensors$/, "")}`);
  if (!F("encoderBox").hidden && (F("clipSel").value || F("clipSel2").value)) parts.push("自選 CLIP");
  if (fam() === "sdxl" && F("clipSkip").value) parts.push("Skip " + F("clipSkip").value);
  F("advMoreSum").textContent = parts.length ? "進階 · " + parts.join("、") : "進階模型設定";
  F("advMore").hidden = fam() === "custom";
}
// 官方 Qwen-Image-2.1-Turbo（完整模型，或掛官方 Turbo LoRA）：後端用官方 8 步排程（graphs::is_official_qwen21_turbo）
const OFFICIAL_TURBO = /qwen[_-]image[_-]2\.1[_-]turbo/i;
function isOfficialTurbo() {
  return fam() === "qwen21" && (OFFICIAL_TURBO.test(F("model").value || "") || S.loras.some((l) => l.enabled && l.strength && OFFICIAL_TURBO.test(l.name)));
}

// 下拉選單有這個選項才換（ComfyUI 版本不同，清單可能不一樣）
function pick(id, v) { if ([...F(id).options].some((o) => o.value === v)) F(id).value = v; }

function modelDefaults() {
  samplerSpecified = {};
  // 加速 LoRA 只給 MOSS 用，換到別的模型就拿掉
  if (fam() !== "moss" && S.loras.some((l) => MOSS_FAST.is(l.name) || MOSS_DEBAND.is(l.name))) {
    S.loras = S.loras.filter((x) => !MOSS_FAST.is(x.name) && !MOSS_DEBAND.is(x.name));
    renderLoras();
  }
  if (fam() === "moss") { F("steps").value = fastOn() ? MOSS_FAST.steps : MOSS_FAST.normal; F("cfg").value = 3; pick("sampler", "euler"); pick("scheduler", "sgm_uniform"); }
  // 切過 MOSS（sgm_uniform）、SDXL（euler_ancestral）再切回來，取樣器和排程也要回家族預設（對照 api_agent_tools.rs 的 family_defaults；PR #2，SuperBird007）
  else if (fam() === "qwen21") { F("steps").value = isOfficialTurbo() ? 8 : isTurboModel() ? 6 : 25; F("cfg").value = isOfficialTurbo() || isTurboModel() ? 1 : 3; pick("sampler", "euler"); pick("scheduler", "simple"); }
  // Krea 2 Turbo：ComfyUI 內建範本 8 步、CFG 1、euler＋simple。Raw（沒蒸餾）沒有官方建議值：先給一般 DiT 的 30 步、CFG 4
  else if (fam() === "mmimage") { F("steps").value = 6; F("cfg").value = 1; pick("sampler", "euler"); pick("scheduler", "simple"); }
  else if (fam() === "krea2") { F("steps").value = isTurboModel() ? 8 : 30; F("cfg").value = isTurboModel() ? 1 : 4; pick("sampler", "euler"); pick("scheduler", "simple"); }
  // SDXL：NoobAI 官方建議 25～30 步、CFG 5～6、Euler a；加速版 8 步、CFG 1.5（各家建議不一樣，畫不好再照模型頁調）
  else if (fam() === "sdxl") { F("steps").value = isFastSdxl() ? 8 : 28; F("cfg").value = isFastSdxl() ? 1.5 : 5; pick("sampler", "euler_ancestral"); pick("scheduler", isFastSdxl() ? "sgm_uniform" : "normal"); }
  else if (fam() === "custom") { /* 步數、CFG 照工作流，這裡的不用 */ }
  else if (isTurboModel()) { F("steps").value = 8; F("cfg").value = 1; pick("sampler", "euler"); pick("scheduler", "simple"); }
  else {   // 有沒有掛加速 LoRA（turbo.js，助手頁同一套）：有＝euler，沒有＝Anima 一般版的 er_sde
    const t = speedup.turboSteps(F("turboLora").value);
    F("steps").value = t.steps; F("cfg").value = t.cfg;
    pick("sampler", F("turboLora").value ? "euler" : "er_sde"); pick("scheduler", "simple");
  }
  if (snapActive()) snapSamplerDefaults();
  modelHint();
  F("steps")?.dispatchEvent(new Event("change", { bubbles: true }));
}

function modelHint() {
  const q = fam() === "qwen21";
  F("turboRow").hidden = fam() !== "anima" || isTurboModel();
  // Qwen 2.1 Turbo：graphs.sample 用 ManualSigmas（turbo_sigmas），KSampler 的步數和排程不會用到
  const official = isOfficialTurbo();
  const locked = q && (isTurboModel() || official);
  // 工作流組：步數、CFG、取樣器、排程預設照工作流（在「工作流參數」改）；勾了「用生成頁的步數、CFG、取樣器」才用這裡的旋鈕
  const wf = fam() === "custom", wfLock = wf && !wfSet()?.options?.page_sampler;
  for (const id of ["steps", "scheduler"]) {
    F(id).disabled = locked || wfLock;
    F(id).title = locked ? `這個模型固定 ${official ? 8 : 6} 步排程，改了不會生效` : wfLock ? "照工作流（要用這裡的：勾「工作流參數」裡的「用生成頁的步數、CFG、取樣器」）" : "";
  }
  for (const id of ["cfg", "sampler"]) {
    F(id).disabled = wfLock;
    F(id).title = wfLock ? "照工作流（要用這裡的：勾「工作流參數」裡的「用生成頁的步數、CFG、取樣器」）" : "";
  }
  F("hiresSteps").disabled = locked;
  F("hiresSteps").placeholder = locked ? "固定排程" : "沿用主步數";
  F("samplerLock").hidden = !(locked || wfLock);
  if (locked) F("samplerLock").textContent = official
    ? "官方 Qwen 2.1 Turbo 固定用官方的 8 步排程，步數和排程改了不會生效；取樣器、CFG 仍然有作用。"
    : "Qwen 2.1 Turbo 固定用作者的 6 步排程（依尺寸自動計算），步數和排程改了不會生效；取樣器、CFG 仍然有作用。";
  else if (wfLock) F("samplerLock").textContent = "工作流的步數、CFG、取樣器、排程照工作流本身，在上面的「工作流參數」改；勾「用生成頁的步數、CFG、取樣器」才會用這裡的。";
  F("mossFastRow").hidden = fam() !== "moss";
  F("mossFast").checked = fastOn();
  F("mossDebandRow").hidden = fam() !== "moss" || !/sft/i.test(F("model").value || "");
  F("mossDeband").checked = debandOn();
  F("mossTeRow").hidden = fam() !== "moss";
  F("mossCacheRow").hidden = fam() !== "moss";
  advHint();
  F("exportRow").hidden = wf;  // 匯入的工作流本來就是 ComfyUI 的工作流，匯出在設定頁
  F("modelHint").textContent = wf
    ? "匯入的工作流：提示詞、負面提示詞（空白＝照工作流）、種子、寬高（文生圖）、張數、輸入圖、遮罩都會套進工作流；生成頁選的 LoRA 會自動接在主模型載入節點後面。" +
      "步數、CFG、取樣器等其他欄位在下面的「工作流參數」改。要指定放哪裡，可以在節點標題或文字裡寫 {{prompt}}、{{negative}}、{{image}}、{{mask}}、{{model}}、{{sampler}} 這些標記（說明在設定 → 模型與工作流）。" +
      (wfFam() ? `模型家族：${famLabel(wfFam())}，LoRA 只會接同家族的。` : "看不出這組工作流的模型家族，LoRA 都會接上去。")
    : fam() === "moss"
    ? (fastOn()
      ? "MOSS 快速開著：加速 LoRA 0.35＋10 步（CFG 3、euler＋sgm_uniform 照舊），3070 一張約 16 秒。構圖畫風跟 25 步接近，衣服花紋、小配件等細節會換樣子；要最細的那張就取消快速、用 25 步。"
      : "MOSS-Image：25 步、CFG 3、euler＋sgm_uniform（官方 50 步；實測 25 步看不出差別、快一倍。負面提示詞有效）。3070 一張 1024 約 40 秒。") +
      "擅長排版和畫字（中英文都行），提示詞用完整句子描述；要畫的字放在引號裡。不支援 Anima 的 LoRA、構圖控制。"
    : fam() === "mmimage" ? "MiniMax H3 Image 支援文生圖、圖生圖／改圖（最多 16 張參考圖）、局部重繪、擴圖與多視圖編輯。以 <Picture 1> 指名第一張圖，建議 6 步、CFG 1。"
    : fam() === "krea2"
    ? (isTurboModel()
      ? "Krea 2 Turbo：8 步、CFG 1、euler＋simple（ComfyUI 官方範本；負面提示詞無效）。寫實照片、插畫、各種畫風都行，提示詞用英文完整句子描述畫面。可以疊 Krea 2 的 LoRA（官方畫風 LoRA 要寫觸發詞）。"
      : "Krea 2 Raw（沒蒸餾的底模，多半拿來練 LoRA）：先用 30 步、CFG 4，負面提示詞有效。日常出圖建議換 Turbo。")
    : fam() === "sdxl"
    ? (isFastSdxl()
      ? "SDXL 加速版：先用 8 步、CFG 1.5、euler_ancestral＋sgm_uniform（Lightning、DMD2 各家建議不同，畫不好照模型頁調）。"
      : "SDXL：28 步、CFG 5、euler_ancestral＋normal，負面提示詞有效。832×1216、1024×1024 這類約 1MP 的尺寸最穩。") +
      (sdxlSub() === "Pony"
        ? "Pony 系：提示詞開頭寫 score_9, score_8_up, score_7_up，負面寫 score_4, score_5, score_6。"
        : "Illustrious／NoobAI 系：用 Danbooru tag，開頭加 masterpiece, best quality, newest, absurdres, highres。") +
      "只能疊 SDXL 的 LoRA；不支援 Anima 的構圖控制。"
    : q
    ? (official
      ? "官方 Qwen 2.1 Turbo：固定 8 步、CFG 1（負面提示詞無效）。官方建議約 2K（例如 1696×2528），1024 也能畫。研究授權，不能商用。不要再疊其他加速 LoRA。"
      : isTurboModel()
      ? "Noct Q Turbo：固定 6 步、CFG 1（負面提示詞無效）。832×1248 畫人體最穩。提示詞用英文完整句子描述效果最好。"
      : isQwenAnime()
        ? "Noct Q Anime：提示詞開頭寫 An anime illustration of…（沒寫 anime 會畫成照片）。25 步、CFG 3。想快：加「Pruna 加速 8 步」LoRA，步數 8、CFG 1、取樣器 er_sde、排程 beta（畫面會偏灰，適合打草稿）。"
        : "Qwen 2.1：25 步、CFG 3（負面提示詞有效、較慢）；CFG 改 1 快一倍，但負面詞失效。想快可加「Pruna 加速 8 步」LoRA。")
    : isTurboModel()
      ? "turbo 模型：8 步、CFG 1（光影張力較強）。不要再疊 Turbo LoRA。"
      : F("turboLora").value ? "加速 LoRA 開啟：8～12 步、CFG 1。" : "未加速：約 30 步、CFG 4（品質優先、較慢）。";
  familyUI();
  syncWf();
}

// ---------------------------------------------------------------- 工作流組（模式鍵、工作流參數面板）
// 工作流組只有文生圖、圖生圖、局部重繪、放大、多圖參考（image_wf.rs 的 MODES）；擴圖、四視圖這些是內建流程獨有的
/** 選了工作流組：模式鍵只亮它有的（其他灰掉、滑鼠停上去講原因），目前的模式它沒有就切到它的第一個模式，並更新「工作流參數」面板。換回內建模型就全部恢復 */
let wfFresh = false;  // onState 呼叫的那一輪：工作流參數要重新讀（ComfyUI 剛上線、模型清單變了）
/** 把前端合併的 img2img 映射到後端／工作流真實模式（單張→img2img，多張→multiref；工作流組依它實際擁有的模式） */
export function effectiveMode() {
  if (S.mode !== "img2img") return S.mode;
  const f = fam(), n = refs.get().length;
  if (f === "custom") {
    const w = wfSet();
    const hasI = !!w?.modes?.includes("img2img"), hasM = !!w?.modes?.includes("multiref");
    if (hasM && !hasI) return "multiref";
    if (hasI && !hasM) return "img2img";
    return n >= 2 || (hasM && singleRefModel === F("model").value) ? "multiref" : "img2img";
  }
  if (SNAP_FAMS.includes(f)) return snapEnabled || n >= 2 ? "multiref" : "img2img";
  if (f === "qwen21" || f === "mmimage") return n >= 2 || singleRefModel === F("model").value ? "multiref" : "img2img";
  return "img2img";
}

function syncWf() {
  const w = wfSet(), wf = fam() === "custom";
  const wfHas = (m) => (m === "img2img" ? (w.modes.includes("img2img") || w.modes.includes("multiref")) : w.modes.includes(m));
  for (const b of $$("#modeSeg button")) {
    if (b.dataset.t0 === undefined) b.dataset.t0 = b.title || "";
    const m = b.dataset.mode;
    const off = wf && !!w && !wfHas(m);
    b.disabled = off;
    b.title = !off ? b.dataset.t0
      : ["txt2img", "img2img", "inpaint", "upscale"].includes(m)
        ? `「${w.name}」這組工作流沒有${modeName[m]}的工作流。到「設定 → 模型與工作流」，在匯入時選「${modeName[m]}」、放進「${w.name}」就能補上。`
        : "匯入的工作流沒有這個功能（只有文生圖、圖生圖／改圖、局部重繪、放大）：想用它請換回一般模型。";
  }
  // 匯出成 ComfyUI 工作流：只有工作流組也有的那幾種模式匯得出來（匯回去才有地方放）
  const em = effectiveMode();
  const eb = F("exportGraph"), canExp = !kActive() && ["txt2img", "img2img", "inpaint", "upscale", "multiref"].includes(em);
  if (eb.dataset.t0 === undefined) eb.dataset.t0 = eb.title;
  eb.disabled = !canExp;
  eb.title = kActive()?"請到設定的生圖工作流匯出 Krea 2 參考配方":canExp ? eb.dataset.t0 : "這個功能沒辦法匯出成工作流（可以匯出的：文生圖、圖生圖／改圖、局部重繪、放大）";
  if (wf && w && w.modes.length && !wfHas(S.mode)) {
    const old = S.mode;
    const target = w.modes[0] === "multiref" ? "img2img" : w.modes[0];
    toast(`「${w.name}」沒有${modeName[old] || old}的工作流，已切到${modeName[target]}`);
    setMode(target);
    return;  // setMode 裡面會再同步一次
  }
  wfpanel.sync(wf ? w : null, em, wfFresh);
}

/** 打開「用生成頁的步數、CFG、取樣器」：生成頁的旋鈕先對齊工作流原本的值（不然會拿 Anima 的預設去跑別的模型） */
function adoptSampler(v) {
  if (v.steps != null) F("steps").value = v.steps;
  if (v.cfg != null) F("cfg").value = v.cfg;
  if (v.sampler_name) pick("sampler", v.sampler_name);
  if (v.scheduler) pick("scheduler", v.scheduler);
  save();
}

/** 「拿去 ComfyUI 改…」：先開小視窗說明要存什麼、怎麼改、怎麼匯回來（三步說明第一次自動打開），按「存成檔…」才存 */
function exportBuiltin() {
  const p = collectParams();
  const f = fam();
  F("expWhat").textContent = `要存的是：${app.state?.models?.family_names?.[f] || f}的「${modeName[S.mode] || S.mode}」，照生成頁現在的設定（模型、提示詞、步數…）。`;
  // 還沒放圖也能存：後端用佔位圖代替（image_wf::export_placeholders）
  const miss = [];
  if (["img2img", "inpaint", "upscale"].includes(p.mode) && !p.init_image) miss.push("輸入圖");
  if (p.mode === "inpaint" && !p.mask) miss.push("遮罩");
  if (p.mode === "multiref" && !p.refs?.length) miss.push("參考圖");
  F("expHolder").hidden = !miss.length;
  F("expHolder").textContent = miss.length ? `還沒放${miss.join("、")}：先用佔位圖代替（灰色的圖、中間一塊方形的遮罩），到 ComfyUI 再換成你要的。` : "";
  F("expDone").hidden = F("expOpen").hidden = true;
  F("expSteps").open = !store.get("expSeen", false);
  store.set("expSeen", true);
  openModal("#expModal");
  F("expSave").focus();
}

async function exportSave() {
  const b = F("expSave");
  b.disabled = true;
  try {
    const r = await wfpanel.exportGraph(collectParams());
    if (r.cancelled) return;
    const done = F("expDone");
    if (r.format === "api") {
      done.className = "warnbox sm";
      done.textContent = `已存到 ${r.path}。ComfyUI 沒開，存成 API 格式：請用拖的拖進 ComfyUI 畫布，不要放進 workflows 資料夾`;
    } else {
      done.className = "st-ok sm";
      done.textContent = `已存到 ${r.path}`;
    }
    F("expOpen").dataset.path = r.path;
    done.hidden = F("expOpen").hidden = false;
  } catch (e) {
    toast("存不了：" + e.message, "err");
  } finally {
    b.disabled = false;
  }
}

/** 到「設定 → 模型與工作流」的匯入欄 */
function goImport() {
  closeModal("#expModal");
  app.showPage("settings");
  models.focusImport();
}

// ---------------------------------------------------------------- 版面框（MOSS 專用，元件在 layout.js；後端 graphs.rs 的 Layout）
let lay = null;
const layOn = () => fam() === "moss" && (S.mode === "txt2img" || S.mode === "img2img");
function layCount() {
  const n = lay?.count() || 0;
  F("layCount").hidden = !n;
  F("layCount").textContent = String(n).padStart(2, "0");
}
// 畫布比例：圖生圖自動尺寸跟輸入圖，其他照寬高
function layAspect() {
  if (!lay) return;
  const auto = S.mode === "img2img" && !kActive() && F("autoSize").checked && S.init?.width;
  lay.setAspect(auto ? S.init.width : +F("width").value, auto ? S.init.height : +F("height").value);
}

function albumState() {
  F("genAlbumState").textContent = F("genAlbum").value.trim();
}
function syncBudget() {
  const auto = S.mode === "img2img" && F("autoSize").checked;
  const q = fam() === "qwen21", multi = effectiveMode() === "multiref";
  F("qPixelsRow").hidden = !q || !auto;
  F("qRefPixelsRow").hidden = !q || !multi;
  F("mmPixelsRow").hidden = fam() !== "mmimage" || !auto;
  F("pixelBudget").hidden = F("qPixelsRow").hidden && F("qRefPixelsRow").hidden && F("mmPixelsRow").hidden;
  F("mossEditPixels").disabled = !auto;
  F("refPixels").previousElementSibling.textContent = q && multi && F("qRefPixels").value ? "清晰度（手填優先，重選可還原）" : "參考圖清晰度";
}

// 控制圖隨模型一起保存，避免換模式或套用配方後送到舊檔。
const poseMaps = [["depth", "深度"], ["pose", "骨架"]];
function setStageControl(pc) {
  S.stageControl = pc ? { pc, model: F("model").value } : null;
  syncQPose();
  save();
}
function syncQPose() {
  const eligible = fam() === "qwen21" && ["txt2img","img2img","multiref"].includes(effectiveMode());
  F("qPoseBox").hidden = !eligible;
  const pc = eligible && S.stageControl?.model === F("model").value ? S.stageControl.pc : null;

  F("qPoseState").textContent = poseMaps.filter(([k]) => pc?.[k]).map(([,label]) => label).join("＋");
  for (const [k] of poseMaps) {
    const file = pc?.[k];
    F(k+"MapName").textContent = file || "";
    F(k+"MapControls").hidden = !file;
    F(k+"MapRemove").hidden = !file;
    for (const key of ["strength","end"]) {
      const input = F(k+"Map"+key);
      input.value = pc?.[k+"_"+key] ?? "";
      input.placeholder = String(key === "end" ? 0.8 : pc?.strength ?? 0.55);
    }
  }
}
function initQPose() {
  for (const [k, label] of poseMaps) {
    const pick = el("button", { class:"akey sm", type:"button", id:k+"MapPick" }, "選"+label+"圖");
    const remove = el("button", { class:"akey sm", type:"button", id:k+"MapRemove" }, "移除");
    const controls = el("div", { class:"grid2", id:k+"MapControls" });
    F("qPoseMaps").append(el("div", { class:"row gap wrap" }, pick, remove),
      el("div", { class:"muted sm", id:k+"MapName", style:"overflow-wrap:anywhere" }), controls);
    for (const [key, caption] of [["strength","強度"],["end","停止點"]]) {
      const input = el("input", { id:k+"Map"+key, type:"number", min:0, max:key==="end"?1:undefined, step:"any" });
      controls.append(el("label", {}, el("span", { class:"sub" }, label+caption), input));
      input.oninput = () => {
        const pc = S.stageControl?.pc;
        if (!pc?.[k]) return;
        if (input.value && input.validity.valid) pc[k+"_"+key] = +input.value;
        else delete pc[k+"_"+key];
      };
    }
    remove.onclick = () => {
      const pc = { ...S.stageControl.pc };
      delete pc[k]; delete pc[k+"_strength"]; delete pc[k+"_end"];
      setStageControl(pc.depth || pc.pose ? pc : null);
    };
    pick.onclick = async () => {
      const before = S.stageControl, model = F("model").value;
      const file = await pickFile();
      if (!file) return;
      for (const [map] of poseMaps) F(map+"MapPick").disabled = true;
      try {
        const { name } = await uploadFile(file);
        if (before !== S.stageControl || model !== F("model").value) return toast("設定已切換，請重新選擇"+label+"圖");
        const pc = before?.model === model ? before.pc : {};
        setStageControl({ ...pc, uploaded:true, [k]:name });
      } catch (e) { toast(e.message, "err"); }
      finally { for (const [map] of poseMaps) F(map+"MapPick").disabled = false; }
    };
  }
}

// LLLite 只有 Anima 有：Qwen 2.1、MOSS-Image、MiniMax 的構圖控制、LLLite 重繪都不適用
function familyUI() {
  if (syncEditDefault()) renderLoras();
  const mm = fam() === "mmimage", q = fam() === "qwen21", noLllite = fam() !== "anima";
  const multi = refs.isMultiFamily(fam());
  syncSnapPanel();
  const multiActive = kActive() || effectiveMode() === "multiref";
  F("autoSizeRow").hidden = S.mode !== "img2img" || snapActive() || kActive();
  F("negDetails").hidden = mm;
  prompttabs.refresh();
  F("mmOptions").hidden = !mm;
  F("mmCanvas").hidden = !mm || (S.mode === "img2img" && F("autoSize").checked);
  if (S.mode === "img2img") F("autoSizeRow").lastChild.textContent = mm ? mmAutoText(multiActive) : " " + SIZE_AUTO_TEXT.img2img;
  F("refTagHint").textContent = mm ? "<Picture 1>" : "<image1>";
  F("refPixels").hidden = mm || !multi;
  F("refPixels").previousElementSibling.hidden = mm || !multi;
  const rme = F("refMultiExtra");
  if (rme) rme.hidden = !multi || SNAP_FAMS.includes(fam());
  F("refFamilyWarn").hidden = kActive() || multi || S.mode !== "img2img" || refs.get().length < 2;
  if (F("refSwitchModel")) {
    const missing = !familyModel("qwen21");
    F("refSwitchModel").hidden = missing && !!S.remoteModels;
    F("refSwitchModel").textContent = (missing ? "補裝 " : "換成 ") + "Qwen 2.1";
  }
  if (F("refSwitchMm")) {
    const missing = !familyModel("mmimage");
    F("refSwitchMm").hidden = missing && !!S.remoteModels;
    F("refSwitchMm").textContent = (missing ? "補裝 " : "換成 ") + "MiniMax H3 Image";
  }
  F("layBox").hidden = !layOn() || snapActive() || editOn();
  // MOSS：文生圖用色彩／深度控制（另一套欄位，graphs.rs moss_control）
  const mossCtl = fam() === "moss" && S.mode === "txt2img";
  F("controlBox").hidden = snapActive() || !mossCtl && (noLllite || !(S.mode === "txt2img" || S.mode === "img2img"));
  for (const id of ["ctrlTypeWrap", "ctrlPreWrap", "ctrlInvertRow"]) F(id).hidden = mossCtl;
  F("ctrlMossRow").hidden = !mossCtl;
  if (mossCtl) syncMossAdapter();
  syncBudget();
  syncQPose();
  albumState();
  if(F("ctrlStack")) F("ctrlStack").hidden=fam()!=="anima";
  F("hiresBox").hidden = mm || fam() === "custom" || !(S.mode === "txt2img" || (S.mode === "img2img" && !multiActive));
  if (F("steppeBox")) F("steppeBox").hidden = kActive() || !["anima", "qwen21", "krea2", "moss"].includes(fam()) || !["txt2img", "img2img", "multiref"].includes(S.mode);
  if (F("artistMixerBox")) F("artistMixerBox").hidden = fam() !== "anima" || !["txt2img", "img2img", "inpaint", "outpaint"].includes(S.mode);
  F("ipMethodRow").hidden = noLllite;
  // 工作流組：寬高只有文生圖照生成頁；遮罩擴張／柔化、放大模型這些都在工作流裡（「工作流參數」改），生成頁這幾塊沒作用就藏起來
  const cw = fam() === "custom";
  F("sizeBox").hidden = ["inpaint", "upscale", "strip", "sheet", "outpaint"].includes(S.mode) || (cw && S.mode !== "txt2img");
  F("inpaintBox").hidden = S.mode !== "inpaint" || cw;
  F("upscaleBox").hidden = S.mode !== "upscale" || cw;
  F("denoiseBox").hidden = !(S.mode === "inpaint" || (S.mode === "img2img" && !multiActive));
  F("denoiseHint").textContent = (q ? MODE_HINT_Q : mm ? MODE_HINT_MM : fam() === "moss" ? MODE_HINT_M : MODE_HINT)[S.mode] || "";
  F("mossEditRow").hidden = !(fam() === "moss" && effectiveMode() === "img2img");
  F("mossEditOptions").hidden = !editOn();
  if (editOn()) F("denoiseHint").textContent = "照指令改圖：輸入圖只當參考，從空白重畫（重繪固定 1）。提示詞寫要怎麼改，例如「把外套改成紅色，其他保持不變」。";
  pe.refreshTask();
  renderLocked();
}

// ---------------------------------------------------------------- 模式與單一事實來源同步
let syncingRefs = false;
function syncInitFromRefs() {
  if (syncingRefs || S.mode !== "img2img") return;
  const first = refs.get()[0] || null;
  if ((S.init?.name || null) === (first?.name || null)) return;
  S.init = first ? { name: first.name, width: first.width, height: first.height, ...(first.params ? { params: first.params } : {}) } : null;
  S.mask = null;
  showInit();
  viewsrc.onInput();
}

function syncRefsFromInit() {
  if (syncingRefs) return;
  const list = refs.get();
  if (S.init && list[0]?.name !== S.init.name) {
    syncingRefs = true;
    try { refs.setPrimary(S.init, true); } finally { syncingRefs = false; }
  } else if (!S.init && list.length) {
    syncInitFromRefs();
  }
}

function setMode(mode) {
  // 舊圖重用、提示詞庫、localStorage 留著的 "multiref" 一律正規化到合併後的 "img2img"
  if (mode === "multiref") mode = "img2img";
  const modeChanged = S.mode !== mode;
  S.mode = mode;
  viewsrc.onMode(mode);
  if (fam() === "mmimage" && modeChanged) mmDefaultPe();
  $$("#modeSeg button").forEach((b) => b.classList.toggle("on", b.dataset.mode === mode));
  const needInit = mode !== "txt2img";
  F("refBox").hidden = mode !== "img2img";
  const inRefs = mode === "img2img";
  F("initBox").hidden = !needInit || inRefs;
  F("stageAddRef").hidden = inRefs;
  F("initPick").hidden = inRefs;
  F("initHint").textContent = inRefs ? "拖曳或貼上圖片，也可從參考區加入" : "拖曳圖片到這裡、貼上（Ctrl+V），或";
  const holder = F(inRefs ? "refQuickTools" : "initBox");
  if (F("inputActions").parentNode !== holder) holder.append(F("inputActions"));
  F("maskEdit").hidden = mode !== "inpaint";
  F("sizeBox").hidden = mode === "inpaint" || mode === "upscale" || mode === "strip" || mode === "sheet" || mode === "outpaint";
  F("autoSizeRow").hidden = mode !== "img2img";
  F("autoSizeRow").lastChild.textContent = " " + (SIZE_AUTO_TEXT[mode] || SIZE_AUTO_TEXT.img2img);
  F("denoiseBox").hidden = !(mode === "img2img" || mode === "inpaint");
  F("denoiseHint").textContent = MODE_HINT[mode] || "";
  F("inpaintBox").hidden = mode !== "inpaint";
  F("upscaleBox").hidden = mode !== "upscale";
  F("outpaintBox").hidden = mode !== "outpaint";
  F("stripBox").hidden = mode !== "strip";
  stageView();
  F("sheetBox").hidden = mode !== "sheet";
  F("promptBox").hidden = mode === "strip" || mode === "sheet";  // 一鍵脫衣、四視圖不用提示詞框（指令寫在各自的區塊）
  F("hiresBox").hidden = !(mode === "txt2img" || mode === "img2img");
  F("controlBox").hidden = !(mode === "txt2img" || mode === "img2img");
  if (mode === "img2img") syncRefsFromInit();
  if (mode === "img2img" && app.state) {
    if (fam() === "qwen21" || fam() === "mmimage") F("denoise").value = 1;
    else if (!(num("denoise") < 1)) F("denoise").value = 0.6;
  }
  if (mode === "inpaint") F("denoise").value = fam() === "mmimage" ? 1 : fam() === "qwen21" ? 0.9 : fam() === "anima" && F("ipMethod").value === "lllite" ? 1 : 0.75;
  F("denoiseOut").textContent = F("denoise").value;
  if (modeChanged && mode === "img2img") refs.render();
  familyUI();
  syncSize();
  showInit();
  opPreview();
  save();
  syncWf();  // 選了工作流組：這個模式它沒有就切走；更新工作流參數面板
}

// ---------------------------------------------------------------- 擴圖（graphs.rs 的 outpaint：ImagePadForOutpaint＋局部重繪那條路）
const OP_SIDES = ["opTop", "opBottom", "opLeft", "opRight"];
const opVals = () => Object.fromEntries(OP_SIDES.map((id) => [id, Math.max(0, Math.round(+F(id).value || 0))]));
function opQuick(kind) {
  const w = S.init?.width, h = S.init?.height;
  if (!w && kind !== "clear") return toast("先放一張輸入圖", "err");
  const r8 = (v) => Math.ceil(Math.max(0, v) / 8) * 8;
  const set = (t, b, l, r) => { [F("opTop").value, F("opBottom").value, F("opLeft").value, F("opRight").value] = [t, b, l, r].map(r8); };
  if (kind === "clear") set(0, 0, 0, 0);
  else if (kind === "all") set(h / 4, h / 4, w / 4, w / 4);
  else if (kind === "wide") set(0, 0, w / 4, w / 4);
  else if (kind === "tall") set(h / 4, h / 4, 0, 0);
  else if (kind === "down") set(0, h / 2, 0, 0);
  else {
    // 變成某個比例：只往短的那個方向補，兩邊平均
    const [a, b] = kind.split(":").map(Number), want = a / b;
    if (w / h < want) { const add = h * want - w; set(0, 0, add / 2, add / 2); }
    else { const add = w / want - h; set(add / 2, add / 2, 0, 0); }
  }
  opPreview();
  save();
}
function opPreview() {
  const w = S.init?.width, h = S.init?.height;
  const v = opVals();
  const W = (w || 0) + v.opLeft + v.opRight, H = (h || 0) + v.opTop + v.opBottom;
  F("opSize").textContent = w ? `${W}×${H}` : "";
  const box = F("opPreview"), o = F("opOrig");
  if (!w) { box.style.aspectRatio = "3 / 2"; o.hidden = true; F("opInfo").textContent = "先放輸入圖"; return; }
  o.hidden = false;
  box.style.aspectRatio = `${W} / ${H}`;
  Object.assign(o.style, { left: `${(100 * v.opLeft) / W}%`, top: `${(100 * v.opTop) / H}%`, width: `${(100 * w) / W}%`, height: `${(100 * h) / H}%`,
    backgroundImage: `url("/input/${encodeURIComponent(S.init.name)}")` });
  F("opInfo").textContent = W * H > 4096 * 4096 ? "太大了（上限 4096×4096）" : `${w}×${h} → ${W}×${H}`;
}

function syncSize() {
  const auto = S.mode === "img2img" && !snapActive() && !kActive() && F("autoSize").checked;
  const mm = fam() === "mmimage";
  F("mmCanvas").hidden = !mm || auto;
  F("sizeInputs").hidden = mm || auto;
  F("sizeChips").hidden = mm || auto;
  const w = +F("width").value, h = +F("height").value;
  $$("#sizeChips .chip").forEach((c) => c.classList.toggle("on", +c.dataset.w === w && +c.dataset.h === h));
  F("sizeInfo").textContent = auto ? "依主圖比例" : `${((w * h) / 1e6).toFixed(2)} MP`;
  layAspect();
}

// ---------------------------------------------------------------- 輸入圖、控制圖
export function setInit(r, replaceAll = false) {
  S.init = r;
  S.mask = null;
  if (S.mode === "txt2img") setMode("img2img");
  if (S.mode === "img2img" && !syncingRefs) {
    syncingRefs = true;
    try { refs.setPrimary(r, !replaceAll); } finally { syncingRefs = false; }
  }
  showInit();
  viewsrc.onInput();
  save();
}

function showInit() {
  const d = F("initDrop"), img = F("initImg");
  d.querySelector(".mask-overlay")?.remove();
  if (S.init) {
    img.src = `/input/${encodeURIComponent(S.init.name)}`;
    d.classList.add("has");
    F("initInfo").textContent = `${S.init.width}×${S.init.height}` + (S.mode === "inpaint" ? (S.mask ? "・已畫遮罩" : "・尚未畫遮罩") : "");
    if (S.mask && S.mode === "inpaint") d.append(el("img", { class: "mask-overlay", src: `/input/${encodeURIComponent(S.mask.name)}` }));
  } else {
    img.removeAttribute("src");
    d.classList.remove("has");
    F("initInfo").textContent = "";
  }
  F("initParams").hidden = !S.init?.params;
  layAspect();
  opPreview();
}

function showSheetRef() {
  const d = F("sheetRefDrop"), img = F("sheetRefImg");
  if (S.sheetRef) { img.src = `/input/${encodeURIComponent(S.sheetRef.name)}`; img.title = "點一下移除"; d.classList.add("has"); }
  else { img.removeAttribute("src"); d.classList.remove("has"); }
}

function showCtrl() {
  const saved=F("ctrlSaved");
  if(saved) saved.replaceChildren(...(S.ctrlLayers||[]).map((c,i)=>el("div",{class:"row gap wrap"},
    el("span",{class:"sm"},(i+1)+" · "+c.type+" × "+c.strength+" · "+c.image),
    el("button",{type:"button",class:"akey sm",onclick:()=>{S.ctrlLayers.splice(i,1);showCtrl();save();}},"移除"))));
  const d = F("ctrlDrop");
  if (S.ctrl) { F("ctrlImg").src = `/input/${encodeURIComponent(S.ctrl.name)}`; F("ctrlImg").title = "點一下移除"; d.classList.add("has"); }
  else { F("ctrlImg").removeAttribute("src"); d.classList.remove("has"); }
}

/** 塗鴉畫布畫好的草圖當構圖控制（play.js）：開構圖控制、類型、前處理、反轉照 o 設好 */
export function setCtrl(r, o = {}) {
  S.ctrl = r;
  F("ctrlOn").checked = true;
  if (o.type) F("ctrlType").value = o.type;
  if (o.preprocess) F("ctrlPre").value = o.preprocess;
  if (o.invert !== undefined) F("ctrlInvert").checked = !!o.invert;
  F("controlBox").open = true;
  if (S.mode !== "txt2img" && S.mode !== "img2img") setMode("txt2img");
  app.showPage("gen");
  showCtrl();
  save();
}

// ---------------------------------------------------------------- LoRA 疊加
export function addLora(l, triggers) {
  if (S.loras.some((x) => x.name === l.name)) return toast("這個 LoRA 已經在清單裡了");
  S.loras.push({ name: l.name, strength: l.strength ?? (OFFICIAL_TURBO.test(l.name) ? 1 : 0.8), enabled: true, title: l.title, min: l.min, max: l.max, slider: l.slider });
  if (triggers && l.triggers?.length) insertTriggers(l.triggers);
  renderLoras();
  save();
}

const clamp = (v, a, b) => Math.min(b, Math.max(a, v));

// 強度對照：其他設定與種子都固定，只改這個 LoRA 的強度，各生成一張
async function sweep(l) {
  if (!app.state?.online) return toast("ComfyUI 沒有連線", "err");
  if (S.mode === "upscale") return toast("放大模式不能做強度對照", "err");
  if (mismatch(l)) return toast("這個 LoRA 跟目前的模型不同家族，生成時會被略過，沒辦法比較強度", "err");
  const lo = l.min ?? -2, hi = l.max ?? 3;
  // 範圍很大的滑桿（例如 ±20 的胸部滑桿）按比例取點，否則 -1～2 根本看不出差別
  const span = Math.max(Math.abs(lo), Math.abs(hi));
  const vals = (span > 4 ? [-span / 2, -span / 4, 0, span / 4, span / 2] : lo < 0 ? [-1, 0, 1, 2] : [0, 0.5, 1, 1.5, 2])
    .filter((v) => v >= lo && v <= hi);
  const p = collectParams();
  const sourceRevision = (p.init_image || p.refs?.length) ? viewsrc.inputRevision() : null;
  if (p.mode === "multiref" ? !p.refs?.length : S.mode !== "txt2img" && !p.init_image) return toast("請先放入圖片", "err");
  p.seed = p.seed ?? Math.floor(Math.random() * 2 ** 40);
  F("seed").value = p.seed;
  const others = p.loras.filter(x => x.name !== l.name);
  try {
    for (const v of vals) {
      const r = await api("/api/generate", { json: { params: { ...p, loras: (v || loraParams(l).strength_clip) ? [...others, { ...loraParams(l), strength:v }] : others }, count: 1 } });
      for (const j of r.jobs) registerSubmittedJob(j, { seed: j.seed, sourceRevision });
    }
    S.lastSeed = p.seed;
    renderStrip();
    save();
    toast(`已送出 ${vals.length} 張：「${l.title || l.name}」強度 ${vals.join("／")}，種子固定 ${p.seed}`, "ok");
  } catch (e) {
    toast("無法開始：" + e.message, "err");
  }
}

function renderLoras() {
  syncEditDefault();
  // 開關官方 Turbo LoRA 會換排程：步數、CFG 跟著改（第一次只記下狀態，不蓋掉存檔裡的設定）
  const ot = isOfficialTurbo();
  if (S.officialTurbo !== undefined && ot !== S.officialTurbo) { S.officialTurbo = ot; modelDefaults(); }
  S.officialTurbo = ot;
  F("mossFast").checked = fastOn();
  F("mossDeband").checked = debandOn();
  loraGroups?.update();
  const box = F("loraStack");
  box.innerHTML = "";
  loras.hideHoverPreview();
  renderTrig();
  if (!S.loras.length) return box.append(el("div", { class: "muted sm" }, "沒有使用 LoRA"));
  const meta = Object.fromEntries((activeModels().loras || []).map((x) => [x.name, x]));
  S.loras.forEach((l, i) => {
    const bad = mismatch(l);
    const note = bad
      ? (fam() === "custom"
        ? `這個 LoRA 是 ${famShort(loraFam(l))} 用的，工作流「${wfSet()?.name || ""}」是 ${famShort(wfFam())} 的，用不了，生成時會略過。`
        : `這個 LoRA 是 ${famLabel(loraFam(l))} 用的，目前的模型用不了，生成時會略過。`)
      : meta[l.name]?.note || "";
    // 兩行卡（固定舞台 A 案）：第一行勾選、全名（太長換行，下面一行小字是檔名）、✕；第二行拉桿、數字、⇆
    const nm = loras.loraNames(l.title, l.name);
    const row = el("div", { class: "lora-item two" + (l.enabled && !bad ? "" : " off") + (bad ? " mismatch" : "") },
      el("input", { type: "checkbox", checked: l.enabled, title: "暫時停用", onchange: (e) => { delete l.autoMossEdit; l.enabled = e.target.checked; renderLoras(); save(); } }),
      el("div", { class: "nmw", title: (note ? note + "\n\n" : "") + l.name }, el("b", { class: "nm" }, nm.name), nm.file ? el("small", { class: "fn" }, nm.file) : null),
      el("button", { class: "icon lx", title: "移除", onclick: () => { S.loras.splice(i, 1); renderLoras(); save(); } }, "✕"),
      el("input", { type: "range", min: l.min ?? -1, max: l.max ?? 2, step: 0.05, value: l.strength, title: "左右拖曳調整強度",
        oninput: (e) => { l.strength = +e.target.value; row.querySelector("input[type=number]").value = l.strength; loraGroups?.update(); save(); } }),
      el("input", { type: "number", min: l.min ?? -2, max: l.max ?? 3, step: 0.05, value: l.strength,
        onchange: (e) => { l.strength = clamp(+e.target.value, l.min ?? -2, l.max ?? 3); renderLoras(); save(); } }),
      el("button", { class: "icon", title: "強度對照：同一個種子，用幾種強度各畫一張", onclick: () => sweep(l) }, "⇆"),
      note ? el("div", { class: "lora-note" + (S.openNotes.has(l.name) ? " open" : ""), title: "點一下展開／收合",
        onclick: (e) => { S.openNotes.has(l.name) ? S.openNotes.delete(l.name) : S.openNotes.add(l.name); e.currentTarget.classList.toggle("open"); } }, note) : null);
    if (fam() === "sdxl" && !bad) row.append(el("label", {class:"text-weight sub"}, "CLIP 權重",
      el("input", {type:"number", min:-2, max:3, step:0.05, value:l.strength_clip ?? "", placeholder:"跟隨模型", "aria-label":nm.name+" 的 CLIP 權重",
        onchange:e=>{
          if (e.target.value === "") delete l.strength_clip;
          else e.target.value = l.strength_clip = clamp(+e.target.value,-2,3);
          loraGroups?.update();
          save();
        }})));
    const cover=document.createElement("span");
    cover.className="aw-cover";cover.dataset.channel=String(i+1).padStart(2,"0");
    cover.append(loras.miniPreview(meta[l.name]||l));row.append(cover);
    loras.hoverPreview(row.querySelector(".nmw"), meta[l.name]);
    box.append(row);
  });
}

// ---------------------------------------------------------------- 提示詞工具
function fillSnippets() {
  const sel = F("snippetSel");
  sel.innerHTML = '<option value="">＋ 插入片段</option>';
  sel.append(...library.snippetGroups());
  for (const [g, items] of Object.entries(SNIPPETS)) {
    const o = el("optgroup", { label: g });
    items.forEach((t) => o.append(el("option", { value: t }, t)));
    sel.append(o);
  }
}

// 已加入（而且有啟用）的 LoRA 的觸發詞（反推的自動清理也用它判斷有沒有掛 LoRA；漫畫台「用生成頁目前的設定」也帶這個）
export function triggerWords() {
  const meta = Object.fromEntries((activeModels().loras || []).map((x) => [x.name, x]));
  const words = [];
  const seen = new Set();
  for (const l of S.loras) if (l.enabled && !mismatch(l)) for (const t of meta[l.name]?.triggers || []) {
    // C 站的觸發詞常常一整串帶逗號（「a, b, c,」）或尾巴多一個逗號：整理成「a, b, c」，空的不要、重複的不要
    const w = splitTags(t).join(", ");
    const k = splitTags(w).map(normTag).join(",");
    if (w && !seen.has(k)) { seen.add(k); words.push(w); }
  }
  return words;
}

// ---- 觸發詞標籤（2026-11-08 重寫）
// 以前的毛病：觸發詞整串帶逗號（C 站常見「a, b, c,」）或尾巴多一個逗號時，整串拿去跟提示詞的單一 tag 比，永遠對不上
// → 標籤不亮、按一次加一次、長串按了像沒反應；而且「亮不亮」是畫標籤當下記住的，提示詞被程式改掉（套用圖庫參數、AI 改寫、
// 提示詞庫…）後標籤不會更新，按下去方向就反了。現在：
//   1. 提示詞和觸發詞都先拆成單一 tag（半形／全形逗號、換行都算分隔），比對時忽略大小寫、底線／空白、跳脫括號、(tag:1.2) 權重、((多層括號))
//   2. 按下去的當下重新比對，不用舊狀態
//   3. 提示詞的 value 被任何程式改掉也會重畫標籤（watchPromptValue）
//   4. 一整組的觸發詞拆成單顆標籤，可以單顆點，也可以按「整組」一次加／移除；只有一部分在提示詞裡時「整組」顯示外框
const TAG_SEP = /[,，\n]/;
function splitTags(s) {
  return String(s ?? "").split(TAG_SEP).map((x) => x.trim()).filter(Boolean);
}

function normTag(s) {
  let t = String(s ?? "").trim();
  for (let guard = 0; guard < 8; guard++) {
    const m = t.match(/^\((.*)\)$/s) || t.match(/^\[(.*)\]$/s);
    if (!m) break;
    t = m[1].replace(/:\s*-?\d*\.?\d+\s*$/, "").trim();
  }
  return t.replace(/\\/g, "").replace(/_/g, " ").replace(/\s+/g, " ").trim().toLowerCase();
}

const promptTagSet = () => new Set(splitTags(F("prompt").value).map(normTag));

// 把提示詞裡跟 targets（normTag 過的）一樣的 tag 拿掉，連同它後面的分隔符號；其他文字、換行原樣保留
function removeTags(text, targets) {
  const tok = String(text).split(/([,，\n])/);
  const kept = [];
  let dropped = false;
  for (let i = 0; i < tok.length; i += 2) {
    let t = tok[i];
    const sep = tok[i + 1] ?? "";
    if (t.trim() && targets.has(normTag(t))) { dropped = true; continue; }
    // 拿掉的是一行的第一顆：下一顆補上來當行首，前面的空白不要留
    if (dropped && (!kept.length || kept[kept.length - 1].endsWith("\n"))) t = t.replace(/^[ \t]+/, "");
    dropped = false;
    kept.push(t + sep);
  }
  return kept.join("").replace(/^[\s,，]+/, "").replace(/[\s,，]+$/, "").replace(/([,，])(\s*[,，])+/g, "$1");
}

function trigChip(w, have) {
  const on = have.has(normTag(w));
  return el("button", { class: "chip" + (on ? " on" : ""), type: "button", "aria-pressed": on ? "true" : "false",
    title: on ? "點一下從提示詞移除" : "點一下加到提示詞", onclick: () => toggleTrigger(w) }, w);
}

function renderTrig() {
  const words = triggerWords();
  F("trigChips").hidden = !words.length;
  const box = F("trigList");
  box.innerHTML = "";
  const have = promptTagSet();
  for (const w of words) {
    const parts = splitTags(w);
    if (parts.length < 2) { box.append(trigChip(w, have)); continue; }
    const n = parts.filter((p) => have.has(normTag(p))).length;
    const all = n === parts.length;
    box.append(el("span", { class: "trig-group", role: "group" },
      el("button", { class: "chip trig-all" + (all ? " on" : n ? " part" : ""), type: "button", "aria-pressed": all ? "true" : n ? "mixed" : "false",
        title: all ? "整組從提示詞移除" : n ? "缺的補上，整組都加進提示詞" : "整組加到提示詞", onclick: () => toggleTrigger(w) },
        "整組", el("small", {}, `${n}/${parts.length}`)),
      ...parts.map((p) => trigChip(p, have))));
  }
}

// 按下去的當下重新比對：全部都在＝整組移除，否則把缺的補上
function toggleTrigger(w) {
  const t = F("prompt");
  const parts = new Set(splitTags(w).map(normTag));
  if (!parts.size) return;
  const have = promptTagSet();
  if ([...parts].every((p) => have.has(p))) t.value = removeTags(t.value, parts);
  else insertTriggers([w]);
  save();
  renderTrig();
}

// 提示詞被程式改掉（不會觸發 input 事件）也要重畫觸發詞標籤；保留別人先包過的 value（跟 deck.js 的 watchValue 同招）
function watchPromptValue(ta, cb) {
  const desc = Object.getOwnPropertyDescriptor(ta, "value") || Object.getOwnPropertyDescriptor(Object.getPrototypeOf(ta), "value");
  Object.defineProperty(ta, "value", {
    configurable: true,
    get() { return desc.get.call(this); },
    set(v) { desc.set.call(this, v); cb(); },
  });
  ta.addEventListener("input", cb);
}

// 觸發詞插在開頭的品質／評級詞後面（masterpiece, best quality, safe, jgdxstyle, …）：放越前面 LoRA 越穩；沒有品質詞就放最前面
const QUALITY = /^(masterpiece|best quality|amazing quality|high quality|very aesthetic|aesthetic|absurdres|highres|newest|recent|score[_ ]\d+([_ ]up)?|year \d{4}|safe|sensitive|nsfw|explicit)$/i;
export function insertAfterQuality(cur, words) {
  const parts = cur.trim().replace(/,\s*$/, "").split(",");
  const have = new Set(splitTags(cur).map(normTag));
  const add = [];
  for (const w of words.flatMap(splitTags)) {
    const k = normTag(w);
    if (!have.has(k)) { have.add(k); add.push(w); }
  }
  if (!add.length) return cur;
  let i = 0;
  while (i < parts.length && QUALITY.test(normTag(parts[i]))) i++;
  const rest = parts.slice(i).join(",").trim();
  return [...parts.slice(0, i).map((s) => s.trim()), ...add, ...(rest ? [rest] : [])].join(", ");
}

function insertTriggers(words) {
  F("prompt").value = insertAfterQuality(F("prompt").value, words);
  save();
}

// 從資產庫明確要求「傳文字」或「用作參考」。不覆蓋提示詞、既有圖片、遮罩，也不送單。
export async function receiveAsset(item, file) {
  const model=F("model").value, family=fam(), originalMode=S.mode;
  const stillHere=()=>app.page==="assets" && model===F("model").value && originalMode===S.mode;
  if (!model) return toast("請先在生成頁選一個可用的模型。","err");
  if (!file) {
    const plan=await api("/api/assets/"+item.id+"/apply",{json:{family}});
    if (!stillHere()) return;
    if (!plan.text?.trim()) return toast("這份資產沒有適合目前模型的文字。請補上外觀描述，或選一張圖片作參考。","err");
    if (plan.locked) {
      S.locked=lk.addChip(S.locked,{id:item.id,name:item.name,zh:plan.spec?.zh||"",en:plan.spec?.en||"",tags:plan.spec?.tags||"",refs:[]});
      renderLocked();save();
    } else {
      const t=F("prompt"), prior=t.value.trimEnd();
      if (!prior.split("\n").some(s=>s.trim()===plan.text.trim())) {
        t.value=prior?prior+"\n"+plan.text:plan.text;
        t.dispatchEvent(new Event("input",{bubbles:true}));
      }
    }
    app.showPage("gen");
    toast("已帶入「"+item.name+"」的文字。","ok");
    return;
  }
  if (S.mask || (S.init && S.init.name!==refs.get()[0]?.name && refs.get().length)) {
    return toast("生成頁有正在編輯的底圖或遮罩。請先到生成頁確認，再從「資產挑圖」加入。","err");
  }
  const count=()=>Math.max(refs.get().length,S.init?1:0);
  if (count()>=refs.maxRefs(family)) return toast("參考圖已滿。要替換請從生成頁選「換圖」。","err");
  const image=await api("/api/assets/"+item.id+"/to_input",{json:{file}});
  if (!stillHere() || S.mask) return;
  if (refs.get().some(r=>r.name===image.name) || S.init?.name===image.name) {
    app.showPage("gen");
    return toast("這張圖已經在生成頁，沒有重複加入。");
  }
  if (count()>=refs.maxRefs(family)) return toast("參考圖已滿，沒有替換原圖。","err");
  app.showPage("gen");
  if (S.mode!=="img2img") setMode("img2img");
  if (!refs.add(image)) return;
  if (SNAP_FAMS.includes(family) && refs.get().length===1 && !editOn()) {
    F("refMethod").value="snap";
    F("refMethod").dispatchEvent(new Event("change",{bubbles:true}));
  }
  toast("已加入「"+item.name+"」的圖片，保留原提示詞。","ok");
}

export function appendPrompt(text) {
  const t = F("prompt");
  const cur = t.value.trim().replace(/,\s*$/, "");
  const have = new Set(cur.split(",").map((s) => s.trim().toLowerCase()));
  const add = text.split(",").map((s) => s.trim()).filter((s) => s && !have.has(s.toLowerCase()));
  if (!add.length) return;
  t.value = (cur ? cur + ", " : "") + add.join(", ");
  save();
}

function applyTags(text, replace) {
  if (replace) F("prompt").value = text;
  else appendPrompt(text);
  save();
}

// ---------------------------------------------------------------- 收集／套用參數
// 控制層陣列的最後一層是主控制；「深度＋骨架」成對放在尾端，兩層合起來算一張主控制
export function splitControl(control) {
  const all=Array.isArray(control)?control:control?[control]:[], [a,b]=all.slice(-2);
  if (b?.type==="pose" && b.preprocess==="none" && !b.invert && a?.type==="depth")
    return {layers:all.slice(0,-2),main:a,pose:b};
  return {layers:all.slice(0,-1),main:all.at(-1),pose:null};
}

export function collectParams() {
  const em = effectiveMode();
  const p = {
    mode: em, model: F("model").value, turbo_lora: (!isTurboModel() && F("turboLora").value) || false,
    prompt: promptsec.forModel(F("prompt").value).trim(), negative: F("negative").value.trim(),
    steps: +F("steps").value, cfg: +F("cfg").value, sampler: F("sampler").value, scheduler: F("scheduler").value,
    seed: F("seed").value.trim() === "" ? null : +F("seed").value,
    width: +F("width").value, height: +F("height").value,
    loras: S.loras.filter((l) => l.enabled && !mismatch(l) && (!l.autoMossEdit || editOn())).map(loraParams),
  };
  // 進階：有填才送（沒送＝跟以前一樣照模型預設，舊圖的參數也不會多出欄位）
  const sh = parseFloat(F("shift").value);
  if (sh > 0 && shiftOk()) p.shift = sh;
  if (clipExpected[fam()] && !(fam() === "moss" && F("mossTe").value === "4b") && F("clipSel").value) p.clip_name = F("clipSel").value;
  if (fam() === "sdxl") {
    if (F("clipSel2").value) p.clip_name2 = F("clipSel2").value;
    if (F("clipSkip").value) p.clip_skip = +F("clipSkip").value;
  }
  if (F("vaeSel").value && fam() !== "custom") p.vae = F("vaeSel").value;
  if (fam() === "mmimage") {
    Object.assign(p, {mm_te: F("mmTe").value, mm_pe: F("mmPe").value, vae_tiled: +F("mmTiled").value, negative:""});
    p.mm_ratio = F("mmRatio").value;
    p.mm_mp = +F("mmMp").value;
    const { w, h } = mmSize(p.mm_ratio, p.mm_mp);
    p.width = w;
    p.height = h;
  }
  Object.assign(p, pe.paramsFor(p.prompt));  // AI 改寫：原始想法與改寫結果一起存進圖庫
  if (snapActive()) {
    p.snapref = { ...snapSettings };
    if (fam()==="moss" && !mossV4()) {
      for (const k of ["two_characters","character_strength","style_strength"]) delete p.snapref[k];
    }
    p.refs = refs.get().map((r,i) => ({ image: r.name, strength: r.strength ?? 1, width: r.width, height: r.height,
      ...(snapSettings.mode === "mix" ? {snap_role:r.snap_role || (i ? "style" : "char")} : {}) }));
  } else if (em === "multiref") {
    const custom = fam() === "custom";
    p.refs = refs.get().map((r) => ({
      image: r.name, role: r.role, width: r.width, height: r.height,
      ...(custom ? { strength: r.strength ?? 1 } : {}),
    }));
    p.size_mode = F("autoSize").checked ? "auto" : "fixed"; p.pixels = 1024 * 1024; p.ref_pixels = +F("refPixels").value;
  } else if (S.mode !== "txt2img") {
    p.init_image = S.init?.name || refs.get()[0]?.name;
  }
  if (em === "img2img") { p.denoise = num("denoise"); p.size_mode = F("autoSize").checked ? "auto" : "fixed"; p.pixels = fam() === "anima" ? 1024 * 1536 : fam() === "mmimage" ? MM_AUTO_PIXELS.single : 1024 * 1024; }
  if (p.size_mode === "auto" && fam() === "qwen21" && +F("qPixels").value > 0) p.pixels = +F("qPixels").value;
  if (p.size_mode === "auto" && fam() === "mmimage" && +F("mmPixels").value > 0) p.mm_max_pixels = +F("mmPixels").value;
  if (em === "multiref" && fam() === "qwen21" && +F("qRefPixels").value > 0) p.ref_pixels = +F("qRefPixels").value;
  if (S.mode === "inpaint") {
    p.denoise = num("denoise"); p.mask = S.mask?.name;
    p.inpaint = { method: F("ipMethod").value, area: F("ipArea").value, grow: +F("ipGrow").value, blur: +F("ipBlur").value, padding: +F("ipPad").value };
  }
  if (S.mode === "outpaint") {
    const v = opVals();
    p.outpaint = { top: v.opTop, bottom: v.opBottom, left: v.opLeft, right: v.opRight, feather: num("opFeather") };
    p.inpaint = { grow: 8, blur: 16 };
  }
  if (S.mode === "upscale") {
    const upm = F("upModel").value;
    const isSteppe = upm.startsWith("steppe:");
    p.upscale = { upscaler: upm, scale: +F("upScale").value, refine: isSteppe ? false : F("upRefine").checked, denoise: num("upDenoise"), ...(isSteppe ? { hff: num("upHff") } : {}) };
  }
  if (S.mode === "strip") p.strip = { ...stageParams(), target: F("stripTarget").value, keep: F("stripKeep").value, refine: F("stripRefine").checked,
    refine_denoise: num("stripDenoise"), merge: F("stripMerge").checked, extra: F("stripExtra").value.trim(), tags: F("stripTags").value.trim(),
    engine: F("stripEngine")?.value || "auto" };
  if (S.mode === "sheet") p.sheet = { req: F("sheetReq").value.trim(), ref: S.sheetRef?.name || null, engine: F("sheetEngine")?.value || "auto" };
  if (em === "txt2img" || em === "img2img") {
    p.hires = { enabled: F("hiresOn").checked, scale: num("hiresScale"), denoise: num("hiresDenoise"), upscaler: F("hiresUpscaler").value };
    if (!F("hiresSteps").disabled && F("hiresSteps").value) p.hires.steps = clamp(Math.round(num("hiresSteps")),1,80);
    if (F("hiresCfg").value) p.hires.cfg = clamp(num("hiresCfg"),1,15);
    p.control = { enabled: F("ctrlOn").checked, type: F("ctrlType").value, preprocess: F("ctrlPre").value, invert: F("ctrlInvert").checked,
      strength: num("ctrlStr"), start: num("ctrlStart"), end: num("ctrlEnd"), image: S.ctrl?.name || (em === "img2img" ? p.init_image : null) };
    if (fam() === "moss") {
      if (em === "txt2img" && p.control.enabled) p.moss_control = { enabled: true, image: p.control.image, depth: F("ctrlMossDepth").checked,
        color: F("ctrlMossColor").checked, strength: p.control.strength, start:p.control.start, end: p.control.end,
        adapter: controlLora()?.name || F("ctrlMossAdapter").value.trim() || undefined };
      if (p.moss_control?.color && F("ctrlMossColors").value) p.moss_control.colors = +F("ctrlMossColors").value;
      delete p.control;
    } else if (fam()==="anima" && S.ctrlLayers?.length && p.control.enabled) {
      p.control=[...S.ctrlLayers.map(c=>({...c})),...(S.ctrl?.name?[p.control]:[])];
    }
  }
  if (["anima", "qwen21", "krea2", "moss"].includes(fam()) && ["txt2img", "img2img", "multiref"].includes(em) && F("steppeOn")?.checked) {
    p.steppe = { enabled: true, scale: +F("steppeScale").value, hff: num("steppeHff") };
    if (p.hires) p.hires.enabled = false;
  }
  // 姿勢參考圖（MOSS）：有色彩／深度控制轉接器就改用它（深度圖當控制、從空白畫），沒有照舊從深度圖重繪
  if (fam() === "moss" && p.pose_control && controlLora()) p.pose_control = { ...p.pose_control, adapter: controlLora().name };
  if (S.stageControl?.model===p.model && fam()==="qwen21" && ["txt2img","img2img","multiref"].includes(em)) p.pose_control={...S.stageControl.pc};
  if (S.ctrl?.stageFamily===fam()) {
    if (p.moss_control?.enabled) p.moss_control.precomputed_depth=true;
    if (p.control && S.ctrl.stagePose) {
      const layers=Array.isArray(p.control)?p.control:[p.control], main=layers.at(-1);
      if (main?.enabled && main.type==="depth")
        p.control=[...layers,{enabled:true,type:"pose",image:S.ctrl.stagePose,preprocess:"none",invert:false,strength:S.ctrl.stageLayer?.strength??1.05,start:S.ctrl.stageLayer?.start??0,end:S.ctrl.stageLayer?.end??0.88}];
    }
  }
  if (layOn() && !snapActive() && !editOn()) {
    const boxes = lay.usable();
    if (boxes.length) {
      p.layout = boxes;
      const summary = lay.summary();
      if (Object.keys(summary).length) p.layout_summary = summary;
    }
  }
  if (editOn()) {
    p.moss_edit = F("mossEditFormat").value || "auto";
    if (p.size_mode === "auto" && +F("mossEditPixels").value > 0) p.edit_pixels = +F("mossEditPixels").value;
  }
  const album = F("genAlbum").value.trim();
  if (album) p.album = /^\d+$/.test(album) ? Number(album) : album;
  if (fam() === "anima" && F("amOn")?.checked && F("amChain")?.value.trim()) {
    p.artist_mixer = { enabled: true, chain: F("amChain").value.trim(), strength: num("amStrength"), combine_mode: "output_avg", fusion_mode: "interpolate" };
  }
  if (fam() === "moss" && F("mossTe").value === "4b") p.moss_te = "4b";
  if (fam() === "moss") p.moss_cache = F("mossCache").checked;
  if (fam() === "custom") {
    // 工作流組：「工作流參數」面板改過的值（鍵是「節點編號.欄位」，後端最後套上）
    const ov = wfpanel.overrides(F("model").value.slice(3), em);
    if (ov) p.wf_overrides = ov;
  }
  return p;
}

/** 導演台「用生成頁目前的設定」畫每段第一格：模型、加速 LoRA、負面詞、步數、CFG、取樣器、LoRA */
export function baseParams() {
  const p = collectParams();
  return { model: p.model, turbo_lora: p.turbo_lora, negative: p.negative, steps: p.steps, cfg: p.cfg,
    sampler: p.sampler, scheduler: p.scheduler, loras: p.loras, family: fam() };
}

// baseParams 再加上這個家族自己的設定（shift、VAE、文字編碼器）：漫畫台整頁照生成頁的模型畫時用。
// 只給「照這個家族原樣畫」的地方：改圖、四視圖這類會換成別的家族，帶了別家的 VAE 會壞，所以 baseParams 不放
export function familyParams() {
  const p = collectParams();
  return { ...baseParams(), shift: p.shift, vae: p.vae, clip_name:p.clip_name, clip_name2:p.clip_name2, clip_skip:p.clip_skip, moss_te: p.moss_te, moss_cache: p.moss_cache, mm_te: p.mm_te, vae_tiled: p.vae_tiled };
}

function advancedFields(p = {}) {
  const standard = [262144, 524288, 1048576].includes(+p.ref_pixels);
  return {
    genAlbum:String(p.album ?? ""), mossEditFormat:p.moss_edit && p.moss_edit !== "off" ? p.moss_edit : "auto",
    mossEditPixels:p.edit_pixels ?? "", ctrlMossColors:p.moss_control?.colors ?? "", ctrlMossAdapter:p.moss_control?.adapter ?? "",
    qPixels:p.pixels && +p.pixels !== 1048576 && (p.family || fam(p.model)) === "qwen21" ? p.pixels : "",
    mmPixels:p.mm_max_pixels ?? "", qRefPixels:!standard && p.ref_pixels ? p.ref_pixels : "",
    refPixels:standard ? p.ref_pixels : 524288,
  };
}
const FORM_IDS = ["mossCache", "mmRatio", "mmMp", "mmTiled", "mmTe", "mmPe", "prompt", "negative", "width", "height", "autoSize", "denoise", "ipMethod", "ipArea", "ipGrow", "ipBlur", "ipPad", "upModel", "upScale", "upHff", "upRefine", "upDenoise",
  "clipSel", "clipSel2", "clipSkip", "hiresSteps", "hiresCfg", "hiresOn", "hiresScale", "hiresDenoise", "hiresUpscaler", "steppeOn", "steppeScale", "steppeHff", "amOn", "amChain", "amStrength",
  "ctrlOn", "ctrlType", "ctrlPre", "ctrlStr", "ctrlStart", "ctrlEnd", "ctrlInvert", "ctrlMossDepth", "ctrlMossColor", "mossTe", "model", "steps", "cfg", "sampler", "scheduler", "shift", "vaeSel", "turboLora", "seed", "count", "refPixels",
  "stripEngine", "stripTarget", "stripKeep", "stripRefine", "stripDenoise", "stripMerge", "stripExtra", "stripTags", "sheetEngine", "sheetReq",
  "opTop", "opBottom", "opLeft", "opRight", "opFeather", "autoDetail", "detailDenoise"];

// 網頁剛打開時，模型、取樣器這些下拉選單還沒有選項（要等 onState 讀到清單）。
// 這時套進去的值先記在這裡，存表單時照用；不然會存成空字串，重新整理後模型被換回預設、步數卻留著
const pendingSel = {};

function collectForm() {
  const f = { mossEdit:F("mossEdit").checked, parkedEdit, singleRefModel, kreaReference:{...kSettings}, stages:stageFields(stages), mode: S.mode, samplerSpecified: { ...samplerSpecified }, snapEnabled, snapSettings: { ...snapSettings }, snapOwner, snapProfiles: { ...snapProfiles }, loras: S.loras, init: S.init, ctrl: S.ctrl, stageControl:S.stageControl||null, ctrlLayers:(S.ctrlLayers||[]).map(c=>({...c})), refs: refs.get(), sheetRef: S.sheetRef, layout: lay?.get() || [], locked: S.locked };
  for (const id of FORM_IDS) { const e = F(id); f[id] = e.type === "checkbox" ? e.checked : (id in pendingSel ? pendingSel[id] : e.value); }
  f.layoutSummary = lay?.summary?.() || {};
  if (f.stageControl) f.stageControl = structuredClone(f.stageControl);
  return f;
}

function applyForm(f) {
  f = { ...advancedFields(), detailThreshold:"", detailExtra:"", ...f };
  kRestore(f.kreaReference);
  stages = stageFields(f.stages || f.recipe?.params?.strip);
  samplerSpecified = f.samplerSpecified || { steps: f.steps != null, cfg: f.cfg != null };
  for (const id of FORM_IDS) {
    if (!(id in f)) continue;
    const e = F(id);
    if (id === "turboLora") speedup.fillTurbo(e, activeModels().turbo_loras, f[id]);
    else if (e.type === "checkbox") e.checked = !!f[id];
    else if (e.tagName === "SELECT" && f[id] !== "" && f[id] != null && ![...e.options].some((o) => o.value === String(f[id]))) pendingSel[id] = f[id];
    else { e.value = f[id]; delete pendingSel[id]; }
  }
  F("mossCache").checked = f.mossCache !== false;
  F("mossEdit").checked = !!f.mossEdit;
  resetEditDefault(f.parkedEdit);
  S.loras = (f.loras || []).map((l) => ({ ...l }));
  S.ctrlLayers=(f.ctrlLayers||[]).map(c=>({...c}));
  if (f.ctrl !== undefined) S.ctrl = f.ctrl;
  S.stageControl = f.stageControl ? structuredClone(f.stageControl) : null;
  if (f.init !== undefined && S.init?.name !== f.init?.name) {
    S.init = f.init;
    S.mask = null;
    viewsrc.onInput();
  }
  singleRefModel = f.singleRefModel || "";
  snapProfiles = { ...f.snapProfiles };
  snapOwner = SNAP_FAMS.includes(f.snapOwner) ? f.snapOwner : "";
  snapEnabled = !!f.snapEnabled;
  snapSettings = { mode: "cs", fidelity: 1, ...f.snapSettings };
  if (f.refs !== undefined) refs.set(f.refs);
  if (f.sheetRef !== undefined) { S.sheetRef = f.sheetRef; showSheetRef(); }
  if (f.layout !== undefined) { lay.set(f.layout, f.layoutSummary); layCount(); }
  if (f.locked !== undefined) { S.locked = Array.isArray(f.locked) ? f.locked : []; renderLocked(); }
  for (const o of $$("#page-gen output, #page-taglib output, #capLayer output")) { const inp = o.closest("label, div, section")?.querySelector("input[type=range]"); if (inp) o.textContent = inp.value; }
  F("upRefineRow").hidden = !F("upRefine").checked;
  F("stripRefineRow").hidden = !F("stripRefine").checked;
  F("ipPadRow").hidden = F("ipArea").value !== "masked";
  if (app.state) S.family = fam();
  renderLoras(); showCtrl(); modelHint();
  setMode(f.mode || "txt2img");
}

const save = () => { rememberEncoders(); store.set("form", collectForm()); promptx.refresh(); prompttabs.refresh(); };

// 鎖定角色標籤列：換模型、動參考圖時滑過去看的全文跟著變
function renderLocked() {
  lk.render(F("lkRow"), S.locked, { fam: fam(), refNames: S.mode === "img2img" ? refs.get().map((r) => r.name) : [],
    onRemove: (id) => { S.locked = S.locked.filter((c) => c.id !== id); renderLocked(); save(); } });
}

export const DEFAULT_PROMPT = "masterpiece, best quality, safe, 1girl, solo, ";
function restore() {
  const d = {
    prompt: DEFAULT_PROMPT, width: 1024, height: 1536, autoSize: true, denoise: 0.6,
    ipMethod: "lllite", ipArea: "full", ipGrow: 8, ipBlur: 12, ipPad: 64, upScale: "2", upHff: 0.9, upDenoise: 0.3,
    hiresScale: 1.5, hiresDenoise: 0.4, steppeOn: false, steppeScale: "2", steppeHff: 0.9, amOn: false, amChain: "", amStrength: 1.0,
    ctrlType: "any", ctrlPre: "canny", ctrlStr: 1, ctrlStart: 0, ctrlEnd: 1, ctrlInvert: true, ctrlMossDepth: true, ctrlMossColor: true, mossTe: "9b",
    stripTarget: "female", stripKeep: "all", stripRefine: true, stripDenoise: 0.35, stripMerge: true, stripExtra: "", stripTags: "", sheetReq: "",
    opTop: 0, opBottom: 0, opLeft: 0, opRight: 0, opFeather: 40, autoDetail: false, detailDenoise: 0.4,
    steps: 8, cfg: 1, count: "4", mode: "txt2img", shift: "", vaeSel: "",
  };
  applyForm({ ...d, ...store.get("form", {}) });
}

// 從圖庫或圖片讀到的參數套回表單
// 舊圖、API 送的 turbo_lora: true（＝「用預設的加速 LoRA」）→ 這台電腦上實際有的那一顆：官方的優先，沒有就清單第一顆，都沒有就空白。
// 2026-11-10 以前寫死 v0.2 的檔名，這台沒有那顆檔時選單默默落回「不使用」
function defTurbo() {
  return speedup.defTurbo(activeModels().turbo_loras);
}

export function applyParams(p, withMode = true) {
  if(p&&withMode){
    kRestore(p.krea_reference);
    if(p.krea_reference?.model)p={...p,model:p.krea_reference.model,mode:"multiref"};
  }
  if (!p) return toast("這張圖沒有可用的生成參數", "err");
  // 選單沒有這個值（別台電腦、別的軟體的取樣器）就維持目前的，不要變成空白
  const set = (id, v) => {
    const e = F(id);
    if (v === undefined || v === null || !e) return;
    if (e.tagName === "SELECT" && ![...e.options].some((o) => o.value === String(v))) return;
    e.value = v;
  };
  samplerSpecified = { steps: p.steps != null, cfg: p.cfg != null };
  set("prompt", p.prompt); set("negative", p.negative); set("steps", p.steps); set("cfg", p.cfg);
  set("sampler", p.sampler); set("scheduler", p.scheduler); set("seed", p.seed);
  // 進階：那張圖沒改過就清回預設（不然會沿用上一張的 shift／VAE）；VAE 這台沒有就維持預設
  if (p.width && p.height && p.mode !== "upscale") { set("width", p.width); set("height", p.height); }
  const modelMissing = p.model && ![...F("model").options].some((o) => o.value === p.model);
  if (p.model && !modelMissing) F("model").value = p.model;
  // 工作流組做的圖：「工作流參數」面板改過的值也帶回來
  if (p.wf_overrides && (p.model || "").startsWith("wf:")) wfpanel.setOverrides(p.model.slice(3), p.mode || "txt2img", p.wf_overrides);
  speedup.fillTurbo(F("turboLora"), activeModels().turbo_loras, p.turbo_lora === true ? defTurbo() : p.turbo_lora);
  S.family = fam();
  const warnings = [];
  selectEncoders(modelMissing ? {} : {clipSel:p.clip_name,clipSel2:p.clip_name2,clipSkip:p.clip_skip,vaeSel:p.vae,shift:p.shift,mossTe:p.moss_te,mmTe:p.mm_te},warnings);
  F("mossCache").checked = p.moss_cache !== false;
  F("mossEdit").checked = !!p.moss_edit && p.moss_edit !== "off";
  resetEditDefault();
  S.loras = (p.loras || []).map((l) => ({ ...l, enabled: l.enabled !== false }));
  F("hiresOn").checked = !!p.hires?.enabled;
  F("steppeOn").checked = !!p.steppe?.enabled;
  set("hiresSteps",p.hires?.steps ?? ""); set("hiresCfg",p.hires?.cfg ?? "");
  set("hiresUpscaler",p.hires?.upscaler);
  if (p.hires) { set("hiresScale", p.hires.scale); set("hiresDenoise", p.hires.denoise); }
  if (p.steppe && typeof p.steppe === "object") {
    if (p.steppe.scale != null) set("steppeScale", String(p.steppe.scale));
    if (p.steppe.hff != null) set("steppeHff", p.steppe.hff);
  }
  if (p.denoise != null) set("denoise", p.denoise);
  // 局部重繪、放大、多圖參考、構圖控制的細項也照那張圖還原（以前只還原重繪幅度：遮罩擴張／柔化／內距回到表單預設，重畫範圍跟原圖不一樣）
  if (p.inpaint && typeof p.inpaint === "object") {
    set("ipMethod", p.inpaint.method); set("ipArea", p.inpaint.area); set("ipGrow", p.inpaint.grow); set("ipBlur", p.inpaint.blur); set("ipPad", p.inpaint.padding);
    F("ipPadRow").hidden = F("ipArea").value !== "masked";
  }
  if (p.upscale && typeof p.upscale === "object") {
    set("upModel", p.upscale.upscaler); set("upScale", p.upscale.scale); set("upDenoise", p.upscale.denoise);
    if (p.upscale.hff != null) set("upHff", p.upscale.hff);
    if (p.upscale.refine != null) F("upRefine").checked = !!p.upscale.refine;
    syncUpscaleUi();
  }
  if (p.artist_mixer && typeof p.artist_mixer === "object") {
    if (F("amOn")) F("amOn").checked = !!p.artist_mixer.enabled;
    set("amChain", p.artist_mixer.chain);
    if (p.artist_mixer.strength != null) set("amStrength", p.artist_mixer.strength);
  }
  for (const [key, value] of Object.entries(advancedFields(p))) set(key, value);
  S.stageControl = p.pose_control?.uploaded ? { pc:{...p.pose_control}, model:p.model } : null;
  const split=splitControl(p.control), ctl=p.moss_control||split.main;
  S.ctrlLayers=split.layers.map(c=>({...c}));
  S.ctrl=ctl?.image?{name:ctl.image}:null;
  if (S.ctrl && (p.moss_control?.precomputed_depth || split.pose)) {
    Object.assign(S.ctrl,{stageFamily:fam(),stagePose:split.pose?.image,stageLayer:split.pose||undefined});
    if(split.pose){set("ctrlType",ctl.type);set("ctrlPre",ctl.preprocess);set("ctrlStr",ctl.strength);F("ctrlInvert").checked=!!ctl.invert;}
  }
  showCtrl();
  set("ctrlStart",ctl?.start ?? 0); set("ctrlEnd",ctl?.end ?? 1);
  F("ctrlOn").checked = !!ctl?.enabled;
  if (p.moss_control) {
    set("ctrlStr",ctl.strength);
    F("ctrlMossDepth").checked = ctl.depth !== false;
    F("ctrlMossColor").checked = ctl.color !== false;
  }
  if (p.control && ctl?.enabled) {
    set("ctrlType", ctl.type); set("ctrlPre", ctl.preprocess); set("ctrlStr", ctl.strength); set("ctrlEnd", ctl.end);
    if (ctl.invert != null) F("ctrlInvert").checked = !!ctl.invert;
  }
  if (p.strip) {
    stages = stageFields(p.strip);
    set("stripEngine", p.strip.engine || "auto");
    set("stripTarget", p.strip.target); set("stripKeep", p.strip.keep); set("stripDenoise", p.strip.refine_denoise);
    set("stripExtra", p.strip.extra); set("stripTags", p.strip.tags);
    F("stripRefine").checked = p.strip.refine !== false; F("stripMerge").checked = p.strip.merge !== false;
    F("stripRefineRow").hidden = !F("stripRefine").checked;
  }
  if (p.sheet) { set("sheetEngine", p.sheet.engine); set("sheetReq", p.sheet.req); }
  if (p.outpaint) { set("opTop", p.outpaint.top); set("opBottom", p.outpaint.bottom); set("opLeft", p.outpaint.left); set("opRight", p.outpaint.right); set("opFeather", p.outpaint.feather); }
  lay.set(p.layout || [], {...p.summary, ...p.layout_summary}); layCount();  // 重用參數＝重現那張圖：沒有框的圖會把框清掉
  if (p.layout?.length) F("layBox").open = true;
  renderLoras(); modelHint();
  for (const o of $$("#page-gen output, #page-taglib output, #capLayer output")) { const inp = o.closest("label, div, section")?.querySelector("input[type=range]"); if (inp) o.textContent = inp.value; }
  snapOwner = "";
  snapProfiles = {};
  if (["multiref","img2img"].includes(p.mode) && p.size_mode) F("autoSize").checked = p.size_mode === "auto";
  singleRefModel = p.mode === "multiref" && p.refs?.length === 1 && nativeChoice() ? F("model").value : "";
  snapEnabled = p.mode === "multiref" && SNAP_FAMS.includes(fam());
  snapSettings = { mode: "cs", fidelity: 1, ...p.snapref, family:fam() };
  if (p.mode === "multiref" && p.refs) {
    const list = p.refs.map(r => ({ ...r, name: r.image, role: r.role || "person" }));
    S.init = list[0] || null;
    refs.set(list);
  }
  // 文生圖、ComfyUI 匯入的、沒標模式的 → 文生圖；其餘（圖生圖、局部重繪、放大、一鍵脫衣、四視圖、多圖參考）照原模式還原（輸入圖要自己再放一次）
  if (withMode) setMode(["img2img", "inpaint", "outpaint", "upscale", "strip", "sheet", "multiref"].includes(p.mode) ? p.mode : "txt2img");
  if (fam() === "mmimage") {
    set("mmTe", p.mm_te); set("mmPe", p.mm_pe); set("mmTiled", p.vae_tiled);
    set("mmRatio", p.mm_ratio); set("mmMp", p.mm_mp);
    if (p.size_mode) F("autoSize").checked = p.size_mode === "auto";
    mmDimensions();
  }
  pe.restore(p);
  save();
  if (modelMissing) toast(`已套用參數，但模型「${String(p.model).replace(/\.safetensors$/, "")}」不在這台電腦：維持目前的模型，步數和 CFG 是那顆模型的，可能不合`, "err");
  else if (warnings.length) toast(warnings.join("、"),"err");
  else toast("已套用參數（種子也一併帶入，要換構圖請按「隨機」）", "ok");
}

// ---------------------------------------------------------------- 提示詞庫的整套設定
// 表單用來還原編輯狀態，params 是 AI 可直接解讀的有效工作流參數。
// Snapshot with the same validation and rollback path used by the existing recipe editor.
export const captureDeckBranch = () => recipeForm();
export function restoreDeckBranch(form) { applyLibSet(structuredClone(form),true); }

function recipeForm() {
  return structuredClone({...collectForm(), mask:S.mask, sheetRef:S.sheetRef||null});
}

function libSnapshot() {
  const f = recipeForm();
  const params = collectParams();
  if (!F("promptBox").hidden) params.prompt = lk.withLocked(params.prompt, S.locked, fam(), S.mode==="img2img"?refs.get().map(r=>r.name):[]);
  if (!params.init_image && !params.refs?.length) f.init=null;
  if (f.mode!=="img2img") f.refs=[];
  if (!params.mask) f.mask=null;
  if (!params.sheet?.ref) f.sheetRef=null;
  if (!Array.isArray(params.control) && !params.control?.enabled && !params.moss_control?.enabled) {
    f.ctrl=null;
    if(params.control)params.control.image=null;
  }
  f.recipe={version:1,params};
  return f;
}

function installRecipe(f,before) {
  const params=f.recipe?.params;
  if (f.mode==="img2img" && !f.init && f.refs?.length) f.init=f.refs[0];
  const wf=f.model?.startsWith("wf:") && Array.from(F("model").options).some(o=>o.value===f.model) ? f.model.slice(3) : null;
  const mode=params?.mode||f.mode||"txt2img";
  const old=wf?wfpanel.overrides(wf,mode):null;
  const restore=()=>{
    if(wf)wfpanel.setOverrides(wf,mode,old);
    applyLibSet(before,true);
  };
  try {
    if(wf && params)wfpanel.setOverrides(wf,mode,params.wf_overrides);
    applyLibSet(f);
  } catch(e) { restore(); throw e; }
  return restore;
}

// 套用：整套換掉；這台電腦沒有的模型、取樣器之類維持目前的，回傳提醒
function applyLibSet(data,undo=false) {
  const f = { ctrlStart:0, hiresSteps:"", hiresCfg:"", ...data }, warn = [];
  const missingModel = f.model && !Array.from(F("model").options).some(o=>o.value===f.model);
  for (const id of FORM_IDS) {
    const e = F(id);
    if (!(id in f) || e.tagName !== "SELECT" || [...e.options].some((o) => o.value === String(f[id]))) continue;
    if (id === "model") warn.push(`模型「${f[id]}」不在這台電腦上，模型維持目前的`);
    else if (id === "turboLora" && f[id]) warn.push(`加速 LoRA「${f[id]}」不在這台電腦上，改成不使用`);
    if (id === "turboLora") f[id] = ""; else delete f[id];
  }
  const have = new Set((activeModels().loras || []).map((l) => l.name));
  const miss = have.size ? (f.loras || []).filter((l) => !have.has(l.name)).map((l) => l.name.replace(/\.safetensors$/, "")) : [];
  if (miss.length) warn.push(`找不到這些 LoRA：${miss.join("、")}`);
  syncingRefs=true;
  selectEncoders(missingModel ? {} : data,warn,fam(f.model || F("model").value) === "sdxl");
  for (const id of encoderIds) f[id] = F(id).value;
  try { applyForm(f); encoderOwner = encoderKey(); advHint(); } finally { syncingRefs=false; }
  // setMode 會重設重繪幅度和 H3 增強，先完成模式切換再還原。
  if (f.denoise!=null) F("denoiseOut").textContent=F("denoise").value=f.denoise;
  if (f.mmPe!=null && fam()==="mmimage") F("mmPe").value=f.mmPe;
  if (f.mask!==undefined) { S.mask=f.mask; showInit(); }
  if (undo || f.recipe) {
    if (f.seed!=null) F("seed").value=f.seed;
    if (f.recipe?.params && f.prompt===f.recipe.params.prompt) pe.restore(f.recipe.params);
  }
  save();
  library.fillPickers();

  return warn;
}

// 圖片的生成參數 → 表單格式（「存到提示詞庫」用，不會動到目前的表單）
function paramsToForm(p) {
  const keepMode = ["multiref", "img2img", "inpaint", "outpaint", "upscale", "strip", "sheet"].includes(p.mode);
  const f = { mode: keepMode ? p.mode : "txt2img", loras: (p.loras || []).map((l) => ({ ...l, enabled: true })) };
  const put = (k, v) => { if (v !== undefined && v !== null) f[k] = v; };
  if (p.sheet) f.sheetEngine = p.sheet.engine || "auto";
  put("mmTe", p.mm_te); put("mmPe", p.mm_pe); put("mmTiled", p.vae_tiled);
  put("mmRatio", p.mm_ratio); put("mmMp", p.mm_mp);
  put("prompt", p.prompt); put("negative", p.negative); put("steps", p.steps); put("cfg", p.cfg);
  put("sampler", p.sampler); put("scheduler", p.scheduler); put("model", p.model);
  f.clipSel=p.clip_name||""; f.clipSel2=p.clip_name2||""; f.clipSkip=p.clip_skip??"";
  f.ctrlStart=(p.moss_control||p.control)?.start??0;
  f.hiresSteps=p.hires?.steps??""; f.hiresCfg=p.hires?.cfg??"";
  f.shift = p.shift ?? ""; f.vaeSel = p.vae ?? "";
  if (p.width && p.height && p.mode !== "upscale") { f.width = p.width; f.height = p.height; }
  f.turboLora = p.turbo_lora === true ? defTurbo() : (p.turbo_lora || "");
  if (p.hires) { f.hiresOn = !!p.hires.enabled; put("hiresScale", p.hires.scale); put("hiresDenoise", p.hires.denoise); }
  if (p.steppe && typeof p.steppe === "object") {
    f.steppeOn = !!p.steppe.enabled;
    if (p.steppe.scale != null) f.steppeScale = String(p.steppe.scale);
    put("steppeHff", p.steppe.hff);
  }
  if (p.mode === "img2img" && p.denoise != null) f.denoise = p.denoise;
  if (p.strip) {
    f.stages = stageFields(p.strip);
    f.stripEngine = p.strip.engine || "auto";
    put("stripTarget", p.strip.target); put("stripKeep", p.strip.keep); put("stripDenoise", p.strip.refine_denoise);
    put("stripExtra", p.strip.extra); put("stripTags", p.strip.tags);
    f.stripRefine = p.strip.refine !== false; f.stripMerge = p.strip.merge !== false;
  }
  // 從圖庫收配方也保留當次種子、輸入圖、遮罩、控制及工作流節點值。
  f.recipe={version:1,params:structuredClone(p)};
  f.seed=p.seed??"";
  const source=name=>name?{name,width:p.width,height:p.height}:null;
  f.init=source(p.init_image); f.mask=source(p.mask); f.sheetRef=source(p.sheet?.ref);
  f.refs=f.mode==="img2img"&&f.init?[f.init]:[]; f.locked=[]; f.layout=[];
  f.snapOwner=""; f.snapProfiles={}; f.snapEnabled=false; f.snapSettings={mode:"cs",fidelity:1};
  const split=splitControl(p.control), ctrl=p.moss_control||split.main;
  f.stageControl=p.pose_control?.uploaded?{pc:p.pose_control,model:p.model}:null;
  f.ctrlLayers=split.layers; f.ctrlStart=ctrl?.start??0;
  f.ctrl=source(ctrl?.image); f.ctrlOn=!!ctrl?.enabled;
  if(f.ctrl && (p.moss_control?.precomputed_depth || split.pose))Object.assign(f.ctrl,{stageFamily:p.moss_control?"moss":"anima",stagePose:split.pose?.image,stageLayer:split.pose||undefined});
  put("ctrlStr",ctrl?.strength);put("ctrlEnd",ctrl?.end);put("ctrlType",ctrl?.type);put("ctrlPre",ctrl?.preprocess);
  put("ctrlInvert",ctrl?.invert);put("ctrlMossDepth",ctrl?.depth);put("ctrlMossColor",ctrl?.color);
  f.amOn=!!p.artist_mixer?.enabled; put("amChain",p.artist_mixer?.chain);put("amStrength",p.artist_mixer?.strength);
  f.hiresOn=!!p.hires?.enabled; f.steppeOn=!!p.steppe?.enabled;
  put("hiresUpscaler",p.hires?.upscaler);
  Object.assign(f, advancedFields(p));
  f.layoutSummary = {...p.summary, ...p.layout_summary};
  f.mossCache=p.moss_cache!==false;
  f.mossEdit=!!p.moss_edit && p.moss_edit!=="off";
  f.parkedEdit=null;
  f.autoSize=p.size_mode==="auto"; f.mossTe=p.moss_te||"9b";
  put("ipMethod",p.inpaint?.method);put("ipArea",p.inpaint?.area);put("ipGrow",p.inpaint?.grow);
  put("ipBlur",p.inpaint?.blur);put("ipPad",p.inpaint?.padding);put("denoise",p.denoise);
  put("upModel",p.upscale?.upscaler);put("upScale",p.upscale?.scale);put("upHff",p.upscale?.hff);
  put("upRefine",p.upscale?.refine);put("upDenoise",p.upscale?.denoise);
  if (p.sheet) put("sheetReq", p.sheet.req);
  if (p.outpaint) Object.assign(f, { opTop: p.outpaint.top, opBottom: p.outpaint.bottom, opLeft: p.outpaint.left, opRight: p.outpaint.right, opFeather: p.outpaint.feather });
  if (p.layout?.length) f.layout = p.layout;
  if (p.mode === "multiref" && p.refs) {
    f.refs = p.refs.map(r => ({ ...r, name: r.image, role: r.role || "person" }));
    f.init = f.refs[0] || null;
    f.singleRefModel = p.refs.length === 1 && !p.snapref ? p.model : "";
    f.snapEnabled = !!p.snapref || SNAP_FAMS.includes(fam(p.model));
    f.snapSettings = p.snapref;
  }
  return f;
}

// ---------------------------------------------------------------- 生成
let localTraining = null;
let trainingRevision = 0;
let initialTraining = null;
export function confirmGenWhileTraining(state) {
  if (state?.target !== "local" || !["starting","waiting","running"].includes(state.state)) return "";
  return "本機正在訓練 LoRA，出圖可能很慢或讓訓練失敗。仍要出圖嗎？";
}

function paintTrainingBanner() {
  const banner = F("genTrainingNotice");
  if (!banner) return;
  banner.hidden = !confirmGenWhileTraining(localTraining);
  if (!banner.hidden) banner.textContent = localTraining.total ? `本機正在煉 LoRA（第 ${localTraining.step || 0}/${localTraining.total} 步）` :
    localTraining.state === "waiting" ? "本機 LoRA 訓練正在等 ComfyUI 畫完" : "本機正在煉 LoRA（準備中）";
}

async function refreshTraining() {
  const revision = ++trainingRevision;
  try {
    const r = await api("/api/train");
    if (revision !== trainingRevision) return;
    localTraining = r.projects.find(p => p.target === "local" && p.running === "train") || null;
    paintTrainingBanner();
  } catch { /* 下次連線或訓練事件再更新。 */ }
}

export function onTraining(m) {
  if (!m.id || ["caption","install"].includes(m.phase)) return;
  if (["done","stopped","error"].includes(m.state)) {
    if (!localTraining || m.id === localTraining.id) {
      trainingRevision++;
      localTraining = null;
      paintTrainingBanner();
    }
    return;
  }
  if (m.target !== "local" && m.id !== localTraining?.id) return;
  trainingRevision++;
  localTraining = { ...(localTraining?.id === m.id ? localTraining : {}), ...m, target:"local" };
  paintTrainingBanner();
}

async function generate() {
  await initialTraining;
  const warning = confirmGenWhileTraining(localTraining);
  if (warning && !confirm(warning)) return;
  refreshGenNode();  // 排隊數隨時在變：按生成前先更新一次（不用等）
  if (F("genBtn").disabled) return;  // 連按兩下：第一下還在等狀態、等 AI 改寫
  if(kActive()){
    try{kref.plan(kSettings.mode,kSettings.blend,refs.get().length)}
    catch(e){return toast(e.message,"err")}
  }
  if (!app.state) {  // 剛打開網頁、狀態還沒讀到
    F("genBtn").disabled = true;
    try { await app.refreshState(); } finally { F("genBtn").disabled = false; }
  }
  const pickedRemote = F("genNodeWrap") && !F("genNodeWrap").hidden && F("genNode")?.value && S.remoteNode?.id === F("genNode").value;
  if (!app.state?.online && !pickedRemote) return toast("ComfyUI 沒有連線：點狀態列的系統狀態，按「重開 ComfyUI」", "err");
  if (F("genBtn").disabled) return;
  F("genBtn").disabled = true;
  let ok;
  // 一鍵脫衣、四視圖不用提示詞框，也就不跑 AI 改寫
  try {
    // 隨機頁的隨機產生器勾了「每次生成前重抽」：先抽一組套進提示詞，再照常跑 AI 改寫（只在隨機頁按生成時）
    if (app.page === "taglib" && S.mode !== "strip" && S.mode !== "sheet") await wardrobe.beforeGenerate();
    ok = S.mode === "strip" || S.mode === "sheet" || await pe.beforeGenerate();
  } finally { F("genBtn").disabled = false; }
  if (!ok) return;
  const encoderError = encoderUI();
  if (encoderError) { F("advMore").open = true; return toast(encoderError,"err"); }
  const p = collectParams();
  const sourceRevision = (p.init_image || p.refs?.length) ? viewsrc.inputRevision() : null;
  if (fam()==="qwen21" && !F("qPoseBox").hidden) {
    if (F("depthMapPick").disabled) return toast("控制圖上傳中，請稍候再生成", "err");
    for (const [key, label] of poseMaps) {
      if (F(key+"MapControls").hidden) continue;
      if (!F(key+"Mapstrength").validity.valid) return toast(label+"強度請填 0 以上的數字或留空", "err");
      if (!F(key+"Mapend").validity.valid) return toast(label+"停止點請填 0～1 或留空", "err");
    }
  }
  if (p.moss_control?.color && !F("ctrlMossColors").validity.valid) return toast("色塊數請填 2～32 的整數或留空", "err");
  if (p.moss_edit && !F("mossEditPixels").validity.valid) return toast("改圖像素數請填正整數或留空", "err");
  if (["qwen21","mmimage"].includes(fam())) {
    for (const id of ["qPixels","qRefPixels","mmPixels"]) {
      if (!F(id+"Row").hidden && !F(id).validity.valid) return toast("像素數請填正整數或留空", "err");
    }
  }
  if (fam() === "custom") {
    const w = wfSet();
    if (!w) return toast("找不到這組工作流（可能在設定頁被刪掉了）：請在模型選單重新選一個", "err");
    if (!w.modes.includes(p.mode))
      return toast(`「${w.name}」沒有${modeName[p.mode] || p.mode}的工作流：換一個模式，或到「設定 → 模型與工作流」補匯入一個`, "err");
  }
  if (S.mode === "outpaint" && !Object.values(opVals()).some((v) => v > 0)) return toast("擴圖：至少填一邊要往外擴幾像素（或按下面的快捷鈕）", "err");
  const refNames = () => (S.mode === "img2img" ? refs.get().map((r) => r.name) : []);
  // 一鍵脫衣、四視圖沒有提示詞框，不接
  const full = (text) => (F("promptBox").hidden ? text : lk.withLocked(text, S.locked, fam(), refNames()));
  if (S.mode === "img2img") {
    if (fam() === "custom") {
      if (!refs.get().length && !p.init_image) return toast("請先加入至少一張圖片", "err");
    } else if (p.mode === "multiref" || ["qwen21", "mmimage"].includes(fam())) {
      const bad = refs.check(full(p.prompt));
      if (bad) return toast(bad, "err");
    } else if (!p.init_image) {
      return toast("請先放入一張圖片", "err");
    }
  } else if (S.mode !== "txt2img" && !p.init_image) return toast("請先放入一張圖片", "err");
  if (S.mode === "inpaint" && !p.mask) return toast("請先按「畫遮罩」塗出要重繪的區域", "err");
  if (p.control?.enabled && !p.control.image) return toast("構圖控制需要一張控制圖", "err");
  if (fam() === "moss" && S.mode === "txt2img" && F("ctrlOn").checked) {
    if (!S.ctrl?.name) return toast("構圖控制需要一張參考圖：拖進控制圖那一格", "err");
    if (!F("ctrlMossDepth").checked && !F("ctrlMossColor").checked) return toast("深度、色塊至少勾一個", "err");
    if (!controlLora() && F("ctrlMossAdapter").value.trim()) return toast("找不到指定的 MOSS 轉接器，請重選或清空改為自動", "err");
    if (!controlLora()) return fetchListed(MOSS_CONTROL.rel, " MOSS 色彩／深度控制轉接器", "300 MB", () => toast("下載好了，再按一次生成", "ok"));
  }
  const requiredModels = [];
  if (S.mode === "sheet") {
    if (!p.sheet.req) return toast("請先寫「修改要求」，或從常用要求挑一個", "err");
    if (/[图圖]\s*2|<Picture\s*2>|<image2>/i.test(p.sheet.req) && !p.sheet.ref) return toast("要求裡提到圖2，請先放服裝參考圖", "err");
  }
  // 檢查改圖引擎對應的模型是否在本機
  if (S.mode === "strip" || S.mode === "sheet") {
    const eng = (S.mode === "strip" ? p.strip?.engine : p.sheet?.engine) || "auto";
    const fams = activeModels().unet_family || {};
    const hasQwenTurbo = Object.keys(fams).some((k) => k.split(/[\\/]/).pop() === "qwen_image_2.1_turbo_int8_convrot.safetensors") || fam() === "qwen21";
    const hasMm = Object.values(fams).includes("mmimage");
    const wantMm = eng === "mmimage" || (eng === "auto" && fam() === "mmimage");
    requiredModels.push({family:wantMm?"mmimage":"qwen21",mm_te:fam()==="mmimage"?p.mm_te:""});
    if(S.mode==="strip")requiredModels.push({family:p.strip?.refine_family||"anima"});
    if (wantMm && !hasMm && S.remoteModels) return toast(modeName[S.mode] + "選了 MiniMax H3 Image，但模型清單裡找不到 MiniMax 模型", "err");
    if (wantMm && !hasMm && localOnly() && !(await hold(() => ensureMmimage(hasMm, fam() === "mmimage" ? p.mm_te : ""))))
      return toast("MiniMax H3 Image 還沒裝齊，這次沒有送出。不想下載的話，把「改圖引擎」改選 Qwen 2.1", "err");
    if (S.mode === "strip") {
      for (const [key,family] of [["edit",editFamily()],["refine",p.strip.refine_family || "anima"]]) {
        if (key === "refine" && !p.strip.refine) continue;
        const name = p.strip[key+"_model"];
        if (name && fams[name] !== family) return toast("底模不存在或不相容，請重新選擇 "+name,"err");
        for (const l of stages[key+"_loras"] || []) {
          if (!l.name || loraFam(l) !== family) return toast("請選擇相容的 LoRA 或移除空白項目","err");
        }
      }
    }
    if (!wantMm && !hasQwenTurbo && !p.strip?.edit_model) {
      if (!localOnly()) return toast(modeName[S.mode] + "選了 Qwen 2.1（qwen_image_2.1_turbo_int8_convrot），模型清單裡找不到（可改選 MiniMax H3 Image）", "err");
      if (!(await hold(() => ensureFeature("lite_qwen", "Qwen 2.1 改圖")))) return;
    }
  } else if(fam()!=="custom") requiredModels.push({...currentCheck(),...featureRequest({...p,family:fam()},!!snapCaps?.adapters?.length)});
  if(localTarget()&&requiredModels.length&&!(await hold(()=>showCheck(requiredModels,true))))return;
  const count = S.mode === "upscale" ? 1 : +F("count").value;
  const btn = F("genBtn");
  btn.disabled = true;
  try {
    let q = { ...p, prompt: full(p.prompt) };
    if(kActive()){
      if(S.remoteModels)throw Error("Krea 2 參考工作流目前僅支援本機 ComfyUI");
      if(q.loras?.some(l=>Object.values(kref.weights).includes(l.name)))throw Error("編輯權重會自動載入，請從一般 LoRA 列移除重複項目");
      q=await kref.prepare(api,q,{...kSettings},refs.get().slice());
    }
    // 「送到」下拉在看的節點（顯示中才有值）：沒給＝後端自動分配
    const nodeWrap = F("genNodeWrap");
    if (nodeWrap && !nodeWrap.hidden && F("genNode").value) q.node = F("genNode").value;
    if(q.krea_reference){
      if(q.node&&q.node!=="main")throw Error("請將「送到」設為主機");
      q.node="main";
    }
    const ticket=q.krea_reference&&q.wf_overrides?.["44.ticket"];
    const requests=portrait.variations(q,count);
    const r={jobs:[]};
    if(requests){
      try{
        for(const params of requests){
          const response=await api("/api/generate",{json:{params,count:1}});
          r.jobs.push(...response.jobs);
        }
      }catch(e){
        if(!r.jobs.length)throw e;
        toast("已送出 "+r.jobs.length+" 張，其餘未送出："+e.message,"err");
      }
    }else Object.assign(r,await api("/api/generate",{json:{params:q,count}}));
    const run=(ticket||requests)?{ticket,rows:[],total:r.jobs.length,sourceRevision,manual:false,
      asset:refs.get()[0]?.portraitId,model:p.model,prefs:portrait.profile(q.krea_reference),retry:!requests&&q.krea_reference.retry,threshold:q.krea_reference.threshold,request:q}:null;
    if(q.krea_reference){portraitRun=run;drawKref()}else portraitRun=null;
    for(const [i,j] of r.jobs.entries())registerSubmittedJob(j,{seed:j.seed,sourceRevision,run,ticket:requests?.[i]?.wf_overrides?.["44.ticket"]||ticket,index:i+1});
    S.lastSeed = r.jobs[0]?.seed;
    if (r.jobs[0]?.job) globalThis.document?.dispatchEvent(new CustomEvent("paintdeck:submitted", { detail: r.jobs[0].job }));
    renderStrip();
    if (r.jobs[0]?.skipped_loras?.length) skippedToast(r.jobs[0].skipped_loras);
    // 開了卻不會生效的設定（後端 ignored_notes）：照樣會畫，但要講
    if (r.jobs[0]?.notes?.length) toast(r.jobs[0].notes.join("\n"), "err");
    promptx.remember(p.prompt, p.model);
  } catch (e) {
    toast("無法開始生成：" + e.message, "err");
  } finally {
    btn.disabled = false;
  }
}

// 後端因為模型家族不合而略過的 LoRA（生成頁的清單已經先擋掉大部分，這裡是兩邊判斷不一樣的時候）
function skippedToast(names) {
  const list = names.map((n) => n.replace(/\.(safetensors|pt|ckpt)$/i, "")).join("、");
  const w = fam() === "custom" ? wfSet() : null;
  const target = w ? `工作流「${w.name}」${wfFam() ? `（${famShort(wfFam())}）` : ""}` : "目前的模型";
  toast(`這些 LoRA 的模型家族跟${target}不合，這次沒有用上：${list}`, "err");
}

export function onStart(job) {
  // 自己的任務正在跑時，別頁（助手、導演台、漫畫台，或另一台工作節點）的任務開始不要蓋掉它：
  // 蓋掉的話自己那張畫完時對不上，「生成中」收不掉。自己的任務可能比送出的回應早一步開始，所以沒在跑自己的就照記
  if (!S.pending.has(job) && S.pending.has(S.running)) return;
  S.running = job;
  if (S.pending.has(job)) { F("liveBadge").hidden = false; F("liveStep").textContent = ""; }
}

export function onProgress(m) {
  if (S.pending.has(m.job)) F("liveStep").textContent = `${m.value}/${m.max}`;
}

export function onPreview(blob) {
  if (!S.pending.has(S.running) || !followStrip()) return;
  if (!F("viewSrc").hidden && (S.pending.get(S.running).sourceRevision !== viewsrc.inputRevision() || !F("maskModal").hidden || !F("initDrop").hidden)) return;
  if (S.previewUrl) URL.revokeObjectURL(S.previewUrl);
  S.previewUrl = URL.createObjectURL(blob);
  const img = F("viewImg");
  img.src = S.previewUrl;
  img.classList.add("on");
  F("viewEmpty").hidden = true;
}

async function experienceResult(meta,rec){
  const run=meta.run;
  if(!run||run!==portraitRun)return;
  let report=null;
  try{
    if(meta.ticket){
      const url="/input/pd-result-"+meta.ticket+"-"+meta.seed+".json";
      const resp=await fetch(url,{cache:"no-store",signal:AbortSignal.timeout(8000)});
      if(resp.ok)report=await resp.json();
    }
  }catch(e){console.warn("無法取得成品評分",e.message)}
  if(run!==portraitRun||run.rows.some(r=>r.index===meta.index))return;
  run.rows.push({index:meta.index,report,rec});
  const retry=portrait.recovery(run);
  if(retry&&kActive()&&run.sourceRevision===viewsrc.inputRevision()){
    run.tried=true;
    try{
      await new Promise(resolve=>setTimeout(resolve,650));
      const status=await api("/api/jobs");
      if(!status.running&&!status.jobs.some(x=>["queued","running"].includes(x.status))&&portraitRun===run&&kActive()&&!run.manual&&run.sourceRevision===viewsrc.inputRevision()){
        const res=await api("/api/generate",{json:{params:retry,count:1}});
        const j=res.jobs[0];
        run.total++;run.extra=true;
        registerSubmittedJob(j,{seed:j.seed,sourceRevision:run.sourceRevision,run,index:run.total,ticket:retry.wf_overrides["44.ticket"]});
        toast("臉部相似度低於門檻，補抽一張");
      }
    }catch(e){toast("未能補抽："+e.message,"err")}
  }
  if(run.rows.length===run.total)portrait.rememberTop(run);
  if(kActive())drawKref();
  if(run.rows.length===run.total&&!run.manual&&kActive()&&followStrip()&&run.sourceRevision===viewsrc.inputRevision()){
    const winner=portrait.best(run.rows);
    if(winner)viewsrc.select(winner.rec);
  }
}
const EARLY_TTL_MS = 60_000;
const TERMINAL_JOB_STATES = new Set(["done", "success", "error", "cancelled", "canceled", "lost"]);
// ComfyUI 快取命中或極快完成時，WS 的 image / finish 可能比 /api/generate 的 HTTP 回應早到；先暫存避免形成永遠等不到的「等待中」虛空任務
const earlyFinished = new Map();
const earlyImages = new Map();

function pruneEarly(now = Date.now()) {
  for (const [k, v] of earlyFinished) if (now - v.at > EARLY_TTL_MS) earlyFinished.delete(k);
  for (const [k, v] of earlyImages) if (now - v.at > EARLY_TTL_MS) earlyImages.delete(k);
}

function noteCachedEmpty() {
  toast("這張的參數和種子跟上一張完全相同，ComfyUI 直接沿用快取沒有重畫；要重抽請把種子清空（隨機）", "ok");
}

function recordPendingImage(meta, rec) {
  if (!rec) return;
  if (meta) meta.gotImage = true;
  void experienceResult(meta, rec);
  if (!S.results.some((x) => x.id === rec.id)) {
    S.results.unshift(rec);
    if (S.results.length > 200) S.results.pop();
  }
  if (followStrip() && !meta?.run?.manual) viewsrc.onResult(rec, meta?.sourceRevision);
}

function handleTerminalMeta(job, meta, status, error, cachedEmpty = false) {
  if (meta?.run && status !== "done" && status !== "success" && meta.run === portraitRun && ["error", "cancelled", "canceled"].includes(status)) {
    meta.run.total = Math.max(0, meta.run.total - 1);
    meta.run.retry = false;
    if (kActive()) drawKref();
  }
  if (job === S.running) { S.running = null; F("liveBadge").hidden = true; }
  if (status === "error") {
    toast("生成失敗：" + (error || "沒有收到原因：點狀態列的系統狀態看看，或看資料夾裡的 data\\logs\\comfyui.log 最後幾行"), "err");
  } else if ((status === "done" || status === "success") && (cachedEmpty || !meta?.gotImage)) {
    noteCachedEmpty();
  }
}

export function registerSubmittedJob(j, meta) {
  pruneEarly();
  const id = j?.job;
  if (!id) return;
  const entry = { ...meta, gotImage: false };
  const earlyImgs = earlyImages.get(id);
  if (earlyImgs) {
    earlyImages.delete(id);
    for (const rec of earlyImgs.list) recordPendingImage(entry, rec);
  }
  const earlyFin = earlyFinished.get(id);
  if (earlyFin) earlyFinished.delete(id);
  const doneStatus = earlyFin?.status || (TERMINAL_JOB_STATES.has(j.status) ? j.status : "");
  if (doneStatus) {
    handleTerminalMeta(id, entry, doneStatus, earlyFin?.error || j.error || "", !!j.cached_empty);
    return;
  }
  S.pending.set(id, entry);
}

export function onImage(job, rec) {
  if (!S.pending.has(job)) {
    if (job && rec) {
      pruneEarly();
      const box = earlyImages.get(job) || { list: [], at: Date.now() };
      box.list.push(rec);
      box.at = Date.now();
      earlyImages.set(job, box);
    }
    return;  // 只收從生成頁送出的圖；助手、導演台、漫畫台的圖不要混進幻燈片
  }
  recordPendingImage(S.pending.get(job), rec);
  renderStrip();
}

/** ws 斷線重連或佇列歸零時跟後端的任務清單對帳：漏收 finish／image 事件時清掉卡住的「等待中」格子 */
export async function reconcile(opts = {}) {
  const silent = !!opts?.silent;
  if (!silent) initialTraining = refreshTraining();
  if (!S.pending.size) return;
  // 只核對送出查詢時已有的任務，回應抵達前新送出的任務不在快照中。
  const snapshot = [...S.pending];
  let jobs;
  try { jobs = (await api("/api/jobs?limit=300")).jobs; } catch { return; }
  const by = new Map(jobs.map((j) => [j.id, j]));
  let gone = 0;
  let cachedEmptyHit = false;
  for (const [id, meta] of snapshot) {
    if (S.pending.get(id) !== meta) continue;
    let j = by.get(id);
    if (!j && jobs.length >= 300) {
      try {
        const page = await api("/api/jobs?id=" + encodeURIComponent(id));
        j = page.jobs.find(row => row.id === id);
        if ((!j && page.jobs.length) || S.pending.get(id) !== meta) continue;
      } catch { continue; }
    }
    if (j && (j.status === "queued" || j.status === "running")) continue;
    if (j?.status === "done") {
      const imgIds = (j.images || []).filter((x) => x?.id && !x.deleted).map((x) => x.id);
      if (imgIds.length) {
        if (meta?.run) void experienceResult(meta, j.images[0]);
        for (const iid of imgIds) {
          if (!S.results.some((r) => r.id === iid)) {
            const rec = await api(`/api/image/${iid}`).catch(() => null);
            if (rec && S.pending.get(id) === meta) recordPendingImage(meta, rec);
          } else if (meta) meta.gotImage = true;
        }
      } else if (!meta?.gotImage) {
        cachedEmptyHit = true;
      }
    }
    if (S.pending.get(id) !== meta) continue;
    S.pending.delete(id);
    gone++;
    if (id === S.running) S.running = null;
  }
  if (!gone) return;
  if (!S.running) F("liveBadge").hidden = true;
  renderStrip();
  if (cachedEmptyHit) noteCachedEmpty();
  else if (!silent) toast("連線中斷的那段時間有任務結束了：畫好的圖在圖庫", "ok");
}

export function onFinish(m) {
  if (!S.pending.has(m.job)) {
    if (m?.job) {
      pruneEarly();
      earlyFinished.set(m.job, { status: m.status, error: m.error || "", at: Date.now() });
    }
    return;
  }
  const meta = S.pending.get(m.job);
  S.pending.delete(m.job);
  handleTerminalMeta(m.job, meta, m.status, m.error || "");
  renderStrip();
}

function enableActions(enabled) {
  for (const button of $$("#viewActions button")) button.disabled = !enabled;
  const download = $("#viewActions [data-act=download]");
  download.setAttribute("aria-disabled", String(!enabled));
  if (enabled && S.current) {
    download.href = galleryImgUrl(S.current.id);
    paintFavorite(S.current);
  }
  if (!enabled) {
    download.removeAttribute("href");
    F("viewMoreMenu").hidden = true;
    F("viewMore").setAttribute("aria-expanded", "false");
  }
}

function paintFavorite(rec) {
  const button = $("#viewActions [data-act=fav]");
  const label = rec.fav ? "已收藏" : "收藏";
  button.querySelector(".va-name").textContent = label;
  button.title = rec.fav ? "★ 已收藏鎖定保護（點擊取消收藏）" : "加入收藏並鎖定防誤刪";
  button.setAttribute("aria-label", label);
  button.setAttribute("aria-pressed", String(!!rec.fav));
  const delBtn = $("#viewActions [data-act=delete]");
  if (delBtn) {
    delBtn.disabled = !!rec.fav;
    delBtn.title = rec.fav ? "★ 已收藏鎖定保護，請先取消收藏才能移到回收區" : "移到回收區";
  }
}

function show(rec) {
  S.current = rec;
  const img = F("viewImg"), vid = F("viewVid"), isVid = isVideo(rec);
  img.classList.toggle("on", !isVid);
  vid.hidden = !isVid;
  if (isVid) { img.removeAttribute("src"); vid.src = galleryImgUrl(rec.id); vid.play().catch(() => {}); }
  else { vid.pause(); vid.removeAttribute("src"); img.src = galleryImgUrl(rec.id); }
  img.classList.toggle("alpha", rec.mode === "rembg");  // 去背的透明圖墊棋盤格（play.css）
  for (const a of IMAGE_ONLY_ACTS) $$(`#viewActions [data-act="${a}"]`).forEach((b) => (b.hidden = isVid || (a === "strip" && !stripOn())));
  for (const a of VIDEO_ONLY_ACTS) $$(`#viewActions [data-act="${a}"]`).forEach((b) => (b.hidden = !isVid));
  F("viewEmpty").hidden = true;
  const ls = (rec.params?.loras || []).map((x) => `${(x.name || "").replace(/\.safetensors$/, "")} ${x.strength}`);
  F("viewMeta").textContent = `${modeName[rec.mode] || rec.mode}・${rec.width}×${rec.height}・種子 ${rec.seed ?? "-"}` + (ls.length ? `・LoRA：${ls.join("、")}` : "・未用 LoRA") + (rec.gen_seconds != null ? `・花了 ${fmtSecs(rec.gen_seconds)}` : "");
  deck.showImage(rec);
  const dl = $("#viewActions [data-act=download]");
  dl.href = galleryImgUrl(rec.id);
  dl.download = rec.filename;
  paintFavorite(rec);
  $$("#strip img").forEach((i) => i.classList.toggle("sel", +i.dataset.id === rec.id));
}

export function renderStrip() {
  const s = F("strip");
  s.innerHTML = "";
  for (let i = 0; i < S.pending.size; i++) s.append(el("div", { class: "pending" }, "等待中"));
  for (const r of S.results) {
    const cls = [S.current?.id === r.id && "sel", !stripSeen.has(r.id) && "new"].filter(Boolean).join(" ");
    s.append(el("img", { src: galleryThumbUrl(r.id), "data-id": r.id, class: cls,
      role: "button", tabindex: "0", alt: `查看作品 #${r.id}`, onclick: () => viewsrc.select(r),
      onkeydown: e => {
        if (e.key === "Enter" || e.key === " ") { e.preventDefault(); e.currentTarget.click(); }
      } }));
    stripSeen.add(r.id);
  }
  F("stageStripCount").textContent = `共 ${S.results.length} 張`;
  const recent = S.results.filter((r) => !isVideo(r)).slice(0, 2);
  const compare = F("stageStripCompare");
  compare.disabled = recent.length < 2;
  compare.onclick = () => openCompare(recent.map((r) => r.id));
}

function followStrip() {
  return !F("page-gen").classList.contains("stage-split") || F("stageStripFollow").checked;
}
// 幻燈片匣已經出現過的圖（只有新的一張播掉進來的動畫）
const stripSeen = new Set();

// ---------------------------------------------------------------- 圖片動作（預覽區與圖庫共用）
// r＝{name, width, height}（ComfyUI input 裡的檔名）：切到生成頁、換模式、放進輸入圖；局部重繪直接打開遮罩畫布
export function useInput(act, r) {
  app.showPage("gen");
  setMode(act);
  setInit(r, act === "img2img");
  if (act === "inpaint") mask.open(S.init, (m) => { S.mask = m; showInit(); });
}

export async function imageAction(act, rec, btn, quiet = false) {
  try {
    if (act === "reuse") {
      const full = await api(`/api/image/${rec.id}`);
      app.showPage("gen");
      applyParams(full.params);
    } else if (act === "img2img" || act === "inpaint" || act === "outpaint" || act === "upscale" || act === "strip" || act === "sheet") {
      useInput(act, await api("/api/to_input", { json: { id: rec.id } }));
    } else if (act === "charsheet") {
      (await import("./charsheet.js")).open({ gallery: rec });
    } else if (act === "play") {
      play.menu(rec, btn);  // 擴圖、變體、修臉修手、差分、去背（play.js）
    } else if (act === "studio") {
      (await import("./studio.js")).openSendToStudio(rec, btn);
    } else if (act === "asset") {
      (await import("./assets.js")).saveFromGallery(rec);
    } else if (act === "lorapreview") {
      (await import("./loras.js")).previewFromImage(rec);
    } else if (act === "frames") {
      const studio = await import("./studio.js");
      studio.openFrames(rec);
    } else if (act === "multiref") {
      const r = await api("/api/to_input", { json: { id: rec.id } });
      if (S.mode !== "img2img") setMode("img2img");
      const n = refs.add(r);
      if (!quiet && n != null) { app.showPage("gen"); toast(`已加進參考圖（第 ${n} 張）`, "ok"); }
    } else if (act === "video") {
      openVideo(rec);
    } else if (act === "loragroup") {
      const full = await api(`/api/image/${rec.id}`);
      const p = full.params || {};
      loraGroups.save(p.loras,p.family||activeModels().unet_family?.[p.model],"儲存圖片 #"+rec.id+" 的 LoRA");
    } else if (act === "lib") {
      const full = await api(`/api/image/${rec.id}`);
      if (!full.params || !Object.keys(full.params).length) return toast("這張圖沒有生成參數，沒辦法存成整套設定", "err");
      library.saveDialog({ kind: "set", data: paramsToForm(full.params), imageId: rec.id });
    } else if (act === "tagger") {
      tagger.open({ id: rec.id }, (text, replace) => { app.showPage("gen"); applyTags(text, replace); }, fam(), triggerWords);
    } else if (act === "fav") {
      rec.fav = rec.fav ? 0 : 1;
      await api(`/api/image/${rec.id}`, { json: { fav: !!rec.fav } });
      if (btn && !btn.closest("#viewActions")) btn.textContent = rec.fav ? "★ 已收藏" : "☆ 收藏";
      if (S.current?.id === rec.id) paintFavorite(rec);
    } else if (act === "delete") {
      if (rec.fav) {
        toast("這張圖已加入 ★ 收藏（鎖定保護），請先取消收藏再移到回收區", "err");
        return false;
      }
      if (!confirm("把這張圖移到回收區？（圖庫的「回收區」可以還原）")) return false;
      await api(`/api/image/${rec.id}`, { method: "DELETE" });
      forget([rec.id]);
      toast("已移到回收區", "ok");
      return "deleted";
    }
  } catch (e) {
    toast(e.message, "err");
  }
}

// ---------------------------------------------------------------- 讓圖動起來（內建 MiniMax H3，或設定裡匯入的 ComfyUI 影片工作流）
// 2026-10-30 LTX-2.3 退場：內建影片就是 H3（server\api_h3.rs 的 from_gen／submit_from_gen）
/** 內建影片模型的名字（寫在網頁這邊才會進英文字典） */
export const H3_NAME = "MiniMax H3（內建）";
/** 全部的影片模型：{cur＝設定裡選的（{id, name, builtin, info, error}，info＝自訂工作流看懂的摘要，見 video_wf.rs）,
 *  builtin＝內建 H3, flows＝匯入的影片工作流（每筆跟 cur 同格式）} */
async function videoEngines() {
  const r = await api("/api/video/workflows");
  const builtin = { id: r.builtin.id, name: H3_NAME, builtin: true, info: null, error: "" };
  const flow = (w) => ({ id: w.id, name: w.name || w.id, builtin: false, info: w.info || null, pins: w.pins || [], media_slots: w.media_slots || w.info?.media_slots || [], error: w.error || "" });
  const flows = r.workflows.map(flow);
  const cur = r.engine === r.builtin.id ? builtin : flows.find((x) => x.id === r.engine) || { ...flow({ id: r.engine }), error: "找不到這個工作流" };
  return { cur, builtin, flows };
}

// vidSet＝設定裡選的影片模型；vidEng＝這次要用的（下拉可以臨時換成別的匯入工作流或內建 H3，不動設定）
let vidRec = null, vidEng = null, vidSet = null, vidAll = null, vidH3 = [];
let vidMedia = null, vidMediaEpoch = 0;
function paintVidMedia() {
  const epoch = ++vidMediaEpoch;
  F("vidMediaSlots")?.remove();
  vidMedia = null;
  if (!vidEng || vidEng.builtin || vidH3Model()) return;
  const all = store.get("vidMediaSlots", {}), id = vidEng.id;
  vidMedia = mediaSlotsControl({ engine: vidEng, values: all[id] || {},
    isCurrent: () => epoch === vidMediaEpoch && vidEng?.id === id && !vidH3Model(),
    onchange: (values) => { if (epoch !== vidMediaEpoch) return; const saved = store.get("vidMediaSlots", {}); saved[id] = values; store.set("vidMediaSlots", saved); } });
  vidMedia.element.id = "vidMediaSlots";
  F("vidParams").after(vidMedia.element);
}
/** 「動起來」指定了 H3 本機的哪顆模型：回傳模型檔名（空字串＝內建的自動挑，或設定裡的匯入工作流） */
const vidH3Model = () => (F("vidModel").value.startsWith("h3:") ? F("vidModel").value.slice(3) : "");
/** 這次走 H3（內建、或下拉指定了 H3 模型） */
const vidIsH3 = () => !!vidEng?.builtin || !!vidH3Model();

// 影片模型下拉：設定裡的（H3 自動挑或自訂工作流）＋其他匯入的影片工作流＋本機裝了的 H3 模型（GGUF 量化版排前面）。
// 2026-11-10：以前只列設定裡那一個和 H3，匯入了別的影片工作流（Wan、LTX…）在這裡看不到，要先去設定頁換才用得到
function fillVidModel() {
  const sel = F("vidModel"), keep = store.get("vidModel", "");
  const h3 = [...vidH3].sort((a, b) => b.toLowerCase().endsWith(".gguf") - a.toLowerCase().endsWith(".gguf"));
  const others = (vidAll?.flows || []).filter((w) => w.id !== vidSet?.id);
  sel.replaceChildren(el("option", { value: "" }, vidSet ? vidSet.name : H3_NAME),
    ...(vidSet && !vidSet.builtin ? [el("option", { value: "eng:h3" }, H3_NAME)] : []),
    ...others.map((w) => el("option", { value: "wf:" + w.id }, `工作流：${w.name}`)),
    ...h3.map((m) => el("option", { value: "h3:" + m }, m.toLowerCase().endsWith(".gguf") ? `MiniMax H3 本機量化版（${m}）` : `MiniMax H3 本機（${m}）`)));
  sel.value = [...sel.options].some((o) => o.value === keep) ? keep : "";
  pickVidEng();
  paintVidModel();
}

/** 照下拉決定這次用哪個影片模型（wf:＝別的匯入工作流、eng:h3＝內建 H3、其他＝設定裡的） */
function pickVidEng() {
  const v = F("vidModel").value;
  vidEng = v === "eng:h3" ? vidAll?.builtin || vidSet
    : v.startsWith("wf:") ? vidAll?.flows.find((w) => w.id === v.slice(3)) || vidSet
      : vidSet;
}

// 自訂工作流釘到「動起來」的欄位（設定 → 影片模型 → 對應與參數…）：每次可以調，記在這個瀏覽器（每個工作流一份）
const pinStore = () => store.get("vidPins", {});
function paintPins() {
  const box = F("vidParams"), pins = !vidH3Model() && vidEng?.pins?.length ? vidEng.pins : [];
  box.hidden = !pins.length;
  const mine = pinStore()[vidEng?.id] || {};
  box.replaceChildren(...pins.map((p) => {
    const v = p.key in mine ? mine[p.key] : p.value;
    const put = (x) => {
      const all = pinStore(), o = { ...(all[vidEng.id] || {}) };
      if (x === p.value) delete o[p.key]; else o[p.key] = x;
      all[vidEng.id] = o;
      store.set("vidPins", all);
    };
    let c;
    if (typeof p.value === "boolean") { c = el("input", { type: "checkbox", checked: !!v }); c.onchange = () => put(c.checked); }
    else if (typeof p.value === "number") {
      c = el("input", { type: "number", step: "any", value: v });
      c.onchange = () => { const n = c.value === "" ? p.value : +c.value; c.value = n; put(Number.isInteger(p.value) ? Math.round(n) : n); };
    } else { c = el("input", { type: "text", spellcheck: "false", value: v ?? "" }); c.onchange = () => put(c.value); }
    return el("div", { class: "wf-f" }, el("span", { class: "sub", title: `${p.title} #${p.node} · ${p.input}`, translate: "no" }, p.label), c);
  }));
}

/** 「動起來」這次調過的欄位（跟工作流設定的值不一樣的才送） */
function pinOverrides() {
  if (vidH3Model() || !vidEng?.pins?.length) return undefined;
  const mine = pinStore()[vidEng.id] || {}, keys = new Set(vidEng.pins.map((p) => p.key));
  const o = Object.fromEntries(Object.entries(mine).filter(([k]) => keys.has(k)));
  return Object.keys(o).length ? o : undefined;
}

// H3 可以選本機、雲端或 RunningHub（記在這個瀏覽器，預設本機）；雲端與 RunningHub 走 H3 影片台同一條路（/api/h3/generate），影片做好進圖庫
let vidRhStatus = null;
const vidRh = () => vidIsH3() && F("vidWhere").value === "runninghub";
const vidCloud = () => vidIsH3() && F("vidWhere").value === "cloud";
const vidPureT2v = () => !!vidEng && !vidEng.builtin && !vidH3Model() && !vidEng.error && !vidEng.info?.image
  && !(vidEng.media_slots || vidEng.info?.media_slots || []).some((s) => s.role === "first" && s.kind === "image");
const _savedWhere = store.get("h3Where", "local");
F("vidWhere").value = ["local", "cloud", "runninghub"].includes(_savedWhere) ? _savedWhere : "local";
F("vidWhere").onchange = () => {
  store.set("h3Where", F("vidWhere").value);
  if (vidRh() && !vidRhStatus) api("/api/runninghub").then((r) => { vidRhStatus = r; if (vidRh()) paintVidModel(); }).catch(() => {});
  paintVidModel();
};
const rhRateText = (r) => {
  const rate = (r?.rates || []).find((x) => x.instance === r?.instance)?.coins_per_sec;
  return rate != null ? `約 ${rate} RH 幣／秒` : "照秒扣 RH 幣";
};

// 下拉指定了 H3 模型：說明換成那顆的
function paintVidModel() {
  paintPins();
  paintVidMedia();
  F("vidWhereBox").hidden = !vidIsH3();
  if (F("vidT2vBox")) {
    const t2v = vidPureT2v();
    F("vidT2vBox").hidden = !t2v;
    if (!t2v && F("vidT2vOnly")) F("vidT2vOnly").checked = false;
  }
  // 只有一個選項就不用顯示；選了雲端也照樣留著（不然換不回匯入的工作流），只是本機的 H3 模型檔雲端用不到（送出時不帶）
  F("vidModelBox").hidden = F("vidModel").options.length < 2;
  if (vidRh()) {
    F("vidResBox").hidden = F("vidSecsBox").hidden = false;
    if (vidRhStatus && !vidRhStatus.has_key) {
      F("vidEngine").textContent = "RunningHub 還沒填 API Key：請到「API → 其他金鑰 → RunningHub」設定並測試（不花錢）後再送出";
    } else if (vidRhStatus) {
      F("vidEngine").textContent = `MiniMax H3 · RunningHub（${vidRhStatus.site === "cn" ? "中國版" : "國際版"}・${vidRhStatus.instance || "plus"}・${rhRateText(vidRhStatus)}）：免開雲端，成品進圖庫`;
    } else {
      F("vidEngine").textContent = "MiniMax H3 · RunningHub：正在讀取金鑰與機型設定…";
    }
    return;
  }
  if (vidCloud()) {
    F("vidResBox").hidden = F("vidSecsBox").hidden = false;
    F("vidEngine").textContent = "MiniMax H3 雲端：要先在「導演 → H3 影片」開好雲端（勾 H3 影片包），做好的影片會進圖庫";
    return;
  }
  const m = vidH3Model();
  if (!m) return paintVidEngine();
  F("vidResBox").hidden = F("vidSecsBox").hidden = false;
  F("vidEngine").textContent = m.toLowerCase().endsWith(".gguf")
    ? "MiniMax H3 本機量化版：有聲音。8GB 顯卡很慢（實測 480p 3 秒約 15 分鐘），720p、長一點的可能要一兩個小時或記憶體不夠"
    : /w4a8/i.test(m)
      ? "MiniMax H3 本機 w4a8：有聲音，8GB 顯卡跑得動（實測 512×768 5 秒約 3～4 分鐘）"
      : "MiniMax H3 本機：有聲音。這個模型很大，顯卡小的話選 w4a8 版";
}

async function openVideo(rec) {
  vidRec = rec;
  vidRhStatus = null;
  vidMediaEpoch++; vidMedia = null; F("vidMediaSlots")?.remove();
  F("vidSrc").src = galleryImgUrl(rec.id);
  openModal("#vidModal");
  F("vidPrompt").focus();
  vidEng = vidSet = vidAll = null;
  F("vidEngine").textContent = "";
  try { vidAll = await videoEngines(); vidEng = vidSet = vidAll.cur; } catch (e) { F("vidEngine").textContent = "讀不到影片模型的設定：" + e.message; return; }
  paintVidEngine();
  // 本機有 H3 模型就列出來可以指定（讀不到就只有設定裡的）
  try { vidH3 = ((await api("/api/h3/info")).local?.models) || []; } catch { vidH3 = []; }
  fillVidModel();
  if (vidRh()) {
    try { vidRhStatus = await api("/api/runninghub"); paintVidModel(); } catch {}
  }
}

// 設定裡的影片模型（內建 H3 或自訂工作流）的說明和選項
function paintVidEngine() {
  if (!vidEng) return;
  // 自訂工作流：解析度照工作流；讀得到每秒幾格才能選秒數
  const custom = !vidEng.builtin, i = vidEng.info;
  const notes = [];
  if (vidEng.error) notes.push("這個工作流讀不懂：" + vidEng.error);
  else if (custom) {
    if (!i.image) notes.push(vidPureT2v() ? "純文生影片工作流（沒有首格圖欄位）：勾選「不帶首格圖」後可直接送出" : "這個工作流沒有 Load Image，不能從圖生影片");
    notes.push(i.seconds ? "解析度照工作流" : "長度、解析度照工作流");
  } else notes.push("本機自動挑最省顯存的 H3 模型（8GB 顯卡用 w4a8）");
  F("vidEngine").textContent = `影片模型：${vidEng.name}${notes.length ? "・" + notes.join("・") : ""}・到「設定」可以換`;
  F("vidResBox").hidden = custom;
  F("vidSecsBox").hidden = custom && !i?.seconds;
}
F("vidModel").onchange = () => { store.set("vidModel", F("vidModel").value); pickVidEng(); paintVidModel(); };
F("vidGo").onclick = async () => {
  const prompt = F("vidPrompt").value.trim();
  if (!prompt) return toast("請寫動作和聲音的描述", "err");
  const pureT2v = vidPureT2v();
  const skipInit = pureT2v && !!F("vidT2vOnly")?.checked;
  if (pureT2v && !skipInit) return toast("這個工作流沒有首格圖欄位：請勾選「不帶首格圖（只用文字生成影片）」，或換回能圖生影片的模型", "err");
  const b = F("vidGo");
  b.disabled = true;
  try {
    if (vidRh()) {
      vidRhStatus = await api("/api/runninghub");
      paintVidModel();
      if (!vidRhStatus?.has_key) return toast("還沒填 RunningHub API Key：請到「API → 其他金鑰 → RunningHub」設定並測試", "err");
      if (!confirm(`送到 RunningHub 生成 MiniMax H3 影片？\n機型：${vidRhStatus.instance || "plus"}（${rhRateText(vidRhStatus)}），跑多久扣多久；成品會進圖庫。`)) return;
    }
    if(vidIsH3()&&!vidCloud()&&!vidRh()&&localTarget()&&!(await showCheck([{family:"h3"}],true)))return;
    const media = vidMedia?.read() || {};
    const r = skipInit ? null : await api("/api/to_input", { json: { id: vidRec.id } });
    // 雲端／RunningHub 跑的是雲端機器上的模型：本機選的 H3 模型檔不帶過去
    const h3 = vidIsH3(), m = (vidCloud() || vidRh()) ? "" : vidH3Model(), ov = pinOverrides();
    const params = {
      mode: "video", ...(r ? { init_image: r.name } : {}), prompt, seed: -1, video_seconds: +F("vidSecs").value, video_res: F("vidRes").value,
      idea: vidRec.idea || "", model: "", ...(h3 ? { video_engine: "h3" } : vidEng ? { video_engine: vidEng.id } : {}), ...(m ? { h3_model: m } : {}), ...(ov ? { wf_overrides: ov } : {}),
      ...(Object.keys(media).length ? { media_slots: media } : {}) };
    if (vidRh()) {
      await api("/api/h3/generate", { json: { gen: params, where: "runninghub", count: 1 } });
      closeModal("#vidModal");
      return toast("已送到 RunningHub：H3 影片做好會進圖庫", "ok");
    }
    if (vidCloud()) {
      await api("/api/h3/generate", { json: { gen: params, where: "cloud", count: 1 } });
      closeModal("#vidModal");
      return toast("已送到雲端：H3 影片做好會進圖庫（進度在「導演 → H3 影片」）", "ok");
    }
    const res = await api("/api/generate", { json: { count: 1, params } });
    for (const j of res.jobs) registerSubmittedJob(j, { seed: j.seed });
    renderStrip();
    closeModal("#vidModal");
    toast(h3 ? "H3 影片已排入：本機要跑幾分鐘，進度看右上角的任務面板" : "影片已排入", "ok");
  } catch (e) { toast(e.message, "err"); }
  finally { b.disabled = false; }
};

// 圖被移到回收區：從預覽列拿掉
export function forget(ids) {
  const s = new Set(ids);
  viewsrc.forget(s);
  S.results = S.results.filter((r) => !s.has(r.id));
  if (S.current && s.has(S.current.id)) {
    S.current = null;
    viewsrc.select(S.results[0] || null);
    if (!S.results.length) {
      F("viewImg").classList.remove("on");
      F("viewVid").pause();
      F("viewVid").hidden = true;
      F("viewEmpty").hidden = false;
      F("viewMeta").textContent = "";
    }
  }
  renderStrip();
}
