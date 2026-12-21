import {el,toast} from "./util.js";

// Selection is expressed in input pixels; the source file is never modified.
export function selectRegion(file,previous,onSave){
 const box=el("dialog",{style:"background:var(--a-panel,#292622);color:var(--a-ink,#eee);border:1px solid #85745e;border-radius:10px;max-width:94vw;padding:16px;margin:auto"});
 const photo=el("img",{alt:"人物來源",draggable:"false",style:"display:block;max-height:62vh;max-width:min(84vw,760px);user-select:none"});
 const frame=el("div",{hidden:true,style:"position:absolute;border:2px solid #ff9239;box-shadow:0 0 0 1500px #0009;pointer-events:none;box-sizing:border-box"});
 const stage=el("div",{style:"position:relative;overflow:hidden;cursor:crosshair;touch-action:none;width:fit-content;margin:12px auto"},photo,frame);
 const status=el("span",{role:"status"},"從頭頂拖曳到肩膀");
 const button=(label,fn)=>el("button",{type:"button",class:"akey sm",onclick:fn},label);
 let start=null,area=null;
 const use=button("使用範圍",()=>{if(!area||file.name!==area.file)return;onSave(area);box.close()});
 use.disabled=true;
 const draw=rect=>{
   const w=photo.naturalWidth,h=photo.naturalHeight;
   area=rect;frame.hidden=!area;
   if(rect)Object.assign(frame.style,{left:rect.x/w*100+"%",top:rect.y/h*100+"%",width:rect.width/w*100+"%",height:rect.height/h*100+"%"});
   use.disabled=!rect||Math.min(rect.width,rect.height)<64;
   status.textContent=rect?(use.disabled?"請至少框選 64 × 64 像素":rect.width+" × "+rect.height+" px"):"拖曳框選人物";
 };
 const point=e=>{
   const b=photo.getBoundingClientRect(),norm=n=>Math.max(0,Math.min(1,n));
   return [Math.round(norm((e.clientX-b.left)/b.width)*photo.naturalWidth),Math.round(norm((e.clientY-b.top)/b.height)*photo.naturalHeight)];
 };
 stage.onpointerdown=e=>{
   if(!photo.naturalWidth||e.button!==0||start)return;
   start=point(e);stage.setPointerCapture(e.pointerId);
 };
 stage.onpointermove=e=>{
   if(!start||!stage.hasPointerCapture(e.pointerId))return;
   const [x,y]=point(e),[a,b]=start;
   draw({file:file.name,x:Math.min(a,x),y:Math.min(b,y),width:Math.abs(a-x),height:Math.abs(b-y)});
 };
 stage.onpointerup=e=>{stage.onpointermove(e);start=null};
 stage.onpointercancel=()=>{start=null};
 photo.onload=()=>{if(previous?.file===file.name)draw(previous)};
 photo.onerror=()=>{box.close();toast("讀不到人物圖片，請重新加入","err")};
 box.append(el("strong",{},"只參考框內人物"),el("p",{class:"muted sm"},"保留髮型、臉部和少量肩膀，可減少原服裝干擾。原圖不會變動。"),stage,
  el("div",{style:"display:flex;align-items:center;gap:8px;flex-wrap:wrap"},status,button("取消",()=>box.close()),button("恢復整張",()=>{onSave(null);box.close()}),use));
 box.onclose=()=>box.remove();document.body.append(box);box.showModal();
 photo.src="/input/"+encodeURIComponent(file.name);
}
