import {still} from "./setup-showcase.js";
// 同一份安裝選擇供精簡、進階與重試使用；不把顯示名稱當成模型 ID。
const cards = [
 ["lite_anima","動漫與插畫","Anima","檔案小，擅長角色和畫風。真人或複雜多人構圖建議改選其他工具。"],
 ["lite_krea","美感與攝影","Krea 2","想直接畫出有氛圍的成品，或重視光影、色彩和整體美感，從這裡開始。"],
 ["lite_qwen","修改現有圖片","千問 Qwen 2.1","改衣服、背景或局部細節的首選。也能直接用文字畫新圖。"],
 ["moss","全能創作與多圖參考","MOSS","從角色插畫、寫實人像到奇幻場景。能融合多張參考圖、改圖、控制構圖，也擅長排版與畫字。"],
 ["lite_h3image","進階圖片編輯","MiniMax H3 Image","以改圖為主，適合再試另一種編輯效果。不建議用來處理私密部位細節。"],
 ["lite_h3","讓圖片動起來","MiniMax H3 Video","把靜態圖片做成有聲短片。需要較多空間和記憶體，之後也可以加裝。"]
];
export function gallery(packs,chosen,small,gb,esc) {
 const byId=id=>packs.find(p=>p.id===id);
 const view=cards.map(([key,title,model,desc])=>{
   const id=key==="moss"?(small?"lite_moss4":"lite_moss9"):key,p=byId(id);
   if(!p)return "";
   return `<article class="useSlot">${still(key)}<label class="useCard"><input type="checkbox" value="${id}" ${chosen.has(id)?"checked":""}>
    <strong>${title}</strong><span class="meta" translate="no">${model} · ${p.missing.bytes?gb(p.missing.bytes):"已備齊"}</span><span>${desc}</span></label></article>`;
 }).join("");
 const extra=[["pe","AI 創作助手","協助整理想法、改寫描述與漫畫分鏡"],["joy","看圖寫描述","從圖片找出畫面元素和關鍵字"]].map(([id,title,desc])=>{
 const p=byId(id);
 return p?`<label class="extra"><input type="checkbox" value="${id}" ${chosen.has(id)?"checked":""}><b>${title}</b> · ${gb(p.missing.bytes)}<small>${desc}</small></label>`:"";
 }).join("");
 return `<p>點圖片看作品，點下方名稱選擇要安裝的工具。可多選。</p>
 <div class="useGrid">${view}</div>
 ${[...chosen].some(k=>k.startsWith("lite_moss"))?`<label class="extra"><input type="checkbox" id="mossChoice" ${small?"checked":""}>MOSS 省記憶體模式（4B，取消則用 9B）</label>`:""}
 <details><summary>模型使用心得與細節限制</summary><p>上述建議來自實際使用經驗。處理成人題材的生殖器細節時，MiniMax 圖片版容易失真；千問搭配合適的 LoRA（調整模型表現的小型外掛）通常稍好，仍需檢查成品。MOSS 能用參考圖、構圖和文字描述一起控制作品。想讓畫風更鮮明，可細寫光影、筆觸與材質，或搭配風格 LoRA。</p></details>
 <details><summary>會一起安裝什麼？</summary><p>繪匣會補齊所選模型的文字編碼器、圖片解碼器（VAE）及隨附節點。Anima 含角色參考、加速與構圖；MOSS 含多圖參考、加速、改圖及構圖外掛；千問含姿勢控制。共用檔案只下載一次。</p><p>照片轉骨架、深度估算等額外工具在使用時檢查。個人收藏的畫風 LoRA 請到進階設定選擇。</p></details>
 <h3>選配工具</h3><div class="routes">${extra}</div>`;
}
export function restorePlan(request){
 const old=request.data_mode==="reuse";
 return {data:old?"manual":"new",dataManual:old?request.data_root:"",dataNew:request.data_root,
 comfy:"manual",comfyManual:request.comfy_dir,comfyNew:request.comfy_dir,python:request.python||"",external:!!request.external,
 gpu:request.gpu||"auto",amd_gfx:request.amd_gfx||"",packs:new Set(request.packs),small:request.packs.includes("lite_moss4"),lite:!!request.guided};
}