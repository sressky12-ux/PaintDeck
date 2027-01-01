import {still} from "./setup-showcase.js";

// 文案說明用途；價格、版本及是否缺件以這次選定的資料夾為準。
const cards = [
  ["lite_anima","畫動漫插畫","Anima Turbo","畫角色、插畫，或照著參考圖的畫風創作。"],
  ["lite_krea","畫寫實照片","Krea 2","用文字描述人像、商品或風景。"],
  ["lite_qwen","修改照片","Qwen 2.1","上傳圖片，說出想改的衣服、背景或細節。"],
  ["moss_v4","多人與畫風參考","MOSS Base ＋ SnapRef v4","分別指定角色與畫風，最多 4 人、8 張參考圖。"],
  ["moss","改圖與文字排版","MOSS SFT","照指令改圖，製作帶有中英文的海報。"],
  ["lite_h3","做有聲短片","H3 Video","讓圖片動起來，或用一段描述生成影片。"]
];
const extras = [
  ["lite_h3image","高解析度改圖","H3 Image · 適合多圖合成"],
  ["pe","AI 創作助手","在本機整理想法、改寫提示詞"],
  ["joy","看圖寫描述","用英文描述圖片內容"],
  ["tagger","圖片轉標籤","WD · 從圖片提取關鍵字"],
  ["tela","高速影片","Tela · INT4，包含影音工具"],
  ["moss_cut","參考圖自動去背","搭配 MOSS 多人參考"]
];
const packTitles=new Map([...cards,...extras].map(([id,title])=>[id,title]));
export function setupPackTitle(id, label) {
  if(label && label!==id) return label;
  if(id==="lite_moss4" || id==="lite_moss9") return packTitles.get("moss") + (id.endsWith("4")?" · 4B":" · 9B");
  return packTitles.get(id)||id;
}
export const cardIds = new Set([...cards,...extras].map(c=>c[0]).concat(["lite_moss4","lite_moss9"]));
cardIds.delete("moss");
export function gallery(packs, chosen, small, gb, esc, open=false) {
  const byId=id=>packs.find(p=>p.id===id);
  const size=p=>p.missing.bytes?(p.total>p.missing.bytes?"補 ":"")+gb(p.missing.bytes):p.nodes?.length?"補節點":p.alternative?"沿用本機":"檔案已齊";
  const whole=p=>p.total&&p.total!==p.missing.bytes?'<small class="whole">整組 '+gb(p.total)+'</small>':"";
  const box=id=>`<input type="checkbox" value="${id}" ${chosen.has(id)?"checked":""}>`;
  const view=cards.map(([key,title,model,desc])=>{
    const id=key==="moss"?(small?"lite_moss4":"lite_moss9"):key,p=byId(id);
    if(!p)return "";
    const picture=key==="moss_v4"
      ? '<div class="mosaic" aria-label="參考圖放置示意"><img src="/static/guide/showcase/m2.webp" alt=""><img src="/static/guide/showcase/m8.webp" alt=""><span>參考示意</span></div>'
      : still(key);
    return `<article class="useSlot">${picture}<label class="useCard">${box(id)}
      <strong>${title}</strong><span class="explain">${desc}</span>
      <span class="meta"><span translate="no">${model}${key==="moss"?(small?" · 4B":" · 9B"):""}</span><b>${esc(size(p))}${whole(p)}</b></span>
    </label>${key==="moss" && chosen.has(id)?`<label class="smallMode"><input id="mossChoice" type="checkbox" ${small?"checked":""}>省記憶體模式（4B）</label>`:""}</article>`;
  }).join("");
  const extra=extras.map(([id,title,desc])=>{
    const p=byId(id);
    return p?`<label class="extra">${box(id)}<span><b>${title}</b><small>${desc}</small></span><span>${esc(size(p))}</span></label>`:"";
  }).join("");
  const n=extras.filter(([key])=>chosen.has(key)).length;
  return `<div class="useGrid">${view}</div>
    <details class="aux" id="moreTools" ${open || n?"open":""}><summary>更多工具${n?" · 已選 "+n:""} <span class="muted">高速影片、去背、AI 助手、圖片反推</span></summary>
    <div class="extraGrid">${extra}</div>
    ${byId("lite_h3image")?'<button type="button" class="flat" data-reel="lite_h3image">看 H3 改圖前後對照</button>':""}</details>`;
}
export function restorePlan(request){
 const old=request.data_mode==="reuse";
 return {data:old?"manual":"new",dataManual:old?request.data_root:"",dataNew:request.data_root,
 comfy:"manual",comfyManual:request.comfy_dir,comfyNew:request.comfy_dir,python:request.python||"",external:!!request.external,
 maintain:!!request.maintain,standardTela:!request.use_tela,gpu:request.gpu||"auto",amd_gfx:request.amd_gfx||"",packs:new Set(request.packs),small:request.packs.includes("lite_moss4"),lite:!!request.guided};
}