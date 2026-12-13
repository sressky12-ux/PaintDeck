// 漫畫台的拼版：候選圖沿用圖庫 id，使用者放入的素材沿用 input 檔名。
// 預覽和輸出共用同一張 canvas；縮放只影響顯示，不降低 PNG 解析度。
import * as CL from "./comiclayout.js";
import { el, toast, galleryImgUrl } from "./util.js";

export const artURL = id => Number.isSafeInteger(id) && id > 0 ? galleryImgUrl(id) :
  typeof id === "string" && id && !/[\\/:]/.test(id) ? "/input/" + encodeURIComponent(id) : "";
export const cells = p => CL.geometry(p.layout === "custom" ? p.custom : CL.presetCustom(p.layout)).cells;
export function autoGrid(n) {
  if (n < 1 || n > CL.MAX_PANELS) throw Error("一頁可排 1～8 格");
  return CL.rowsToTree(Array.from({ length: Math.ceil(n/2) }, (_, i) =>
    ({ h: 1, cells: i === 0 && n % 2 ? [1] : [1, 1] })));
}
export function storyLines(text) {
  return text.split(/\r?\n/).map(line => line.trim()).filter(Boolean).map(line => {
    const [what, ...words] = line.split(/[|｜]/);
    return { what: what.trim(), line: words.join("｜").trim() };
  });
}
const bounds = poly => {
  const xs = poly.map(v => v[0]), ys = poly.map(v => v[1]);
  const x = Math.min(...xs), y = Math.min(...ys);
  return [x,y, Math.max(...xs)-x, Math.max(...ys)-y];
};
const clamp = (x, min, max) => Math.min(max, Math.max(min, x));
export function ratios(p) {
  const [w,h] = Array.isArray(p.size)&&p.size.length===2?p.size:[832,1248];
  return cells(p).map(c => { const [,,a,b] = bounds(c.poly); return w*a/(h*b); });
}
const anchors = { "top left":[0,0], "top right":[1,0], top:[.5,0], "left side":[0,.5], "right side":[1,.5], bottom:[.5,1] };
function speech(ctx,c,w,h,unit) {
  const text = c.line?.trim();
  if (!text) return false;
  const pad = Math.max(3,unit*9);
  const aw = Math.max(4,w-4*pad), ah = Math.max(5,h-4*pad);
  let lines, tw, lh, size = Math.round((c.letter?.size || 23)*unit);
  for (;;) {
    ctx.font = 'bold '+size+'px "Microsoft JhengHei",sans-serif';
    lines = [""];
    for (const ch of text) {
      if (ch === "\n") { lines.push(""); continue; }
      if (lines.at(-1) && ctx.measureText(lines.at(-1)+ch).width > aw*.84) lines.push("");
      lines[lines.length-1] += ch;
    }
    tw = Math.max(...lines.map(s=>ctx.measureText(s).width));
    lh = size*1.25;
    if ((lines.length*lh <= ah && tw <= aw) || size <= 9) break;
    size--;
  }
  const bw = tw+2*pad, bh = lines.length*lh+2*pad;
  const [ax,ay] = anchors[c.bubble] || anchors.top;
  const x = pad+(w-bw-2*pad)*(c.letter?.x ?? ax);
  const y = pad+(h-bh-2*pad)*(c.letter?.y ?? ay);
  ctx.fillStyle="#fff"; ctx.strokeStyle="#151515"; ctx.lineWidth=Math.max(1,unit*2);
  if(!c.letter?.plain){
    ctx.beginPath(); ctx.roundRect(x,y,bw,bh,c.letter?.caption ? 1 : Math.min(bh/2,unit*20));ctx.fill();ctx.stroke();
  }
  ctx.fillStyle=c.letter?.plain && c.letter.white ? "#fff" : "#111"; ctx.textBaseline="middle"; ctx.textAlign="center";
  lines.forEach((s,k)=>ctx.fillText(s,x+bw/2,y+pad+lh*(k+.5)));
  return lines.length*lh>ah || tw>aw;
}

export function createPress({ canvas, form, note, project, changed, busy, choose }) {
  let index=0, seq=0, dragging=null;
  const cache=new Map();
  function image(src) {
    if (!src) return null;
    if (!cache.has(src)) {
      const im = new Image();
      im.src=src;
      cache.set(src,im.decode().then(()=>im).catch(()=>{cache.delete(src); return null;}));
    }
    return cache.get(src);
  }
  async function paint() {
    const ticket=++seq, p=project();
    if (!p) return;
    const list=cells(p), cards=p.panels.slice(0,list.length);
    const urls=cards.map(c=>artURL(c.pick));
    for(const k of cache.keys()) if(!urls.includes(k)) cache.delete(k);
    const images=await Promise.all(urls.map(image));
    if(ticket!==seq || project()!==p) return;
    const [W,H]=Array.isArray(p.size)&&p.size.length===2?p.size:[832,1248], unit=W/832;
    const ctx=canvas.getContext("2d");
    canvas.width=W;canvas.height=H;
    ctx.fillStyle="white";ctx.fillRect(0,0,W,H);
    const missing=[],overflow=[];
    for(const {cell,i} of list.map((cell,i)=>({cell,i})).sort((a,b)=>Number(a.cell.inset)-Number(b.cell.inset))){
      const c=cards[i]||{}, im=images[i], crop=c.crop||{};
      const poly=cell.poly.map(([x,y])=>[x*W,y*H]);
      const [x,y,w,h]=bounds(poly);
      ctx.save();ctx.beginPath();poly.forEach(([u,v])=>ctx.lineTo(u,v));ctx.closePath();
      ctx.clip();ctx.translate(x,y);
      if(im) {
        const scale=Math.max(w/im.width,h/im.height)*(crop.zoom||1);
        const sw=im.width*scale,sh=im.height*scale;
        ctx.drawImage(im,(w-sw)*(crop.x??.5),(h-sh)*(crop.y??.5),sw,sh);
      } else {
        missing.push(i+1);
        ctx.fillStyle="#eeeae1";ctx.fillRect(0,0,w,h);
        ctx.textAlign="center";ctx.fillStyle="#746d61";ctx.font="bold "+Math.round(27*unit)+"px sans-serif";
        ctx.fillText((i+1)+" · "+(c.pick?"找不到圖片":"待繪製"),w/2,h/2);
      }
      if(c.sfx?.trim()){
        ctx.textAlign="center";ctx.font="italic 900 "+Math.round(40*unit)+"px sans-serif";
        ctx.strokeStyle="white";ctx.lineWidth=6*unit;ctx.strokeText(c.sfx,w*.5,h*.78,w*.78);
        ctx.fillStyle="black";ctx.fillText(c.sfx,w*.5,h*.78,w*.78);
      }
      if(speech(ctx,c,w,h,unit)) overflow.push(i+1);
      ctx.restore();
      if(!cell.brk){
        ctx.beginPath();poly.forEach(([u,v])=>ctx.lineTo(u,v));ctx.closePath();
        ctx.lineJoin="round";ctx.strokeStyle="white";ctx.lineWidth=10*unit;ctx.stroke();
        ctx.strokeStyle="#191919";ctx.lineWidth=2*unit;ctx.stroke();
      }
    }
    note.textContent=[W+" × "+H,missing.length?"第 "+missing.join("、")+" 格缺圖":"全頁已就緒",
      overflow.length?"台詞過長："+overflow.join("、"):""].filter(Boolean).join(" · ");
    return {missing,overflow};
  }
  function redraw(){ return paint(); }
  function render(i=index) {
    const p=project(), layout=cells(p);
    index=clamp(i,0,layout.length-1);
    const c=p.panels[index]; if(!c)return;
    const edit=fn=>{fn();changed();};
    const field=(name,val,fn,props={})=>el("label",{},name,el("input",{...props,value:val,oninput:e=>edit(()=>fn(e.target.value))}));
    const slider=(title,key,group,def,min=0,max=1,step=.01)=>{
      const inp=field(title,c[group]?.[key]??def,v=>{(c[group]??={})[key]=+v;},{type:"range",min,max,step});
      inp.lastChild.dataset.control=group+key;
      return inp;
    };
    const select=el("select",{onchange:e=>render(+e.target.value)},...layout.map((_,k)=>el("option",{value:k,selected:k===index},"第 "+(k+1)+" 格")));
    form.replaceChildren(select,el("div",{class:"muted sm"},"點畫面選格，拖曳移動台詞。"),
      el("label",{},"台詞",el("textarea",{rows:3,oninput:e=>edit(()=>c.line=e.target.value)},c.line||"")),field("狀聲詞",c.sfx||"",v=>c.sfx=v),
      el("label",{},"文字樣式",el("select",{onchange:e=>{
        edit(()=>{c.letter??={};c.letter.plain=e.target.value==="plain";c.letter.caption=e.target.value==="caption";});render();
      }},...[["bubble","對話框"],["caption","方形旁白框"],["plain","純文字 · 透明底"]].map(([value,title])=>
        el("option",{value,selected:value===(c.letter?.plain?"plain":c.letter?.caption?"caption":"bubble")},title)))),
      ...(c.letter?.plain?[el("label",{},el("input",{type:"checkbox",checked:c.letter.white,onchange:e=>edit(()=>c.letter.white=e.target.checked)})," 白字（深色畫面）")]:[]),
      slider("字級","size","letter",23,12,48,1),
      slider("文字左右","x","letter",(anchors[c.bubble]||anchors.top)[0]),
      slider("文字上下","y","letter",(anchors[c.bubble]||anchors.top)[1]),
      slider("放大","zoom","crop",1,1,3),slider("取景左右","x","crop",.5),slider("取景上下","y","crop",.5),
      el("button",{class:"akey sm",onclick:()=>{edit(()=>{delete c.crop; delete c.letter;});render();}},"重設取景和文字位置"),
      el("button",{class:"akey sm",onclick:()=>choose(index)},"回分鏡改這一格"));
    form.querySelectorAll("input, button, select, textarea").forEach(e=>e.disabled=busy());
    redraw();
  }
  function point(e) { const r=canvas.getBoundingClientRect();return [(e.clientX-r.left)/r.width,(e.clientY-r.top)/r.height]; }
  canvas.onpointerdown=e=>{
    if(busy())return;
    const [x,y]=point(e),items=cells(project());
    let i=items.findIndex(c=>c.inset && CL.inPoly(c.poly,x,y));
    if(i<0)i=items.findIndex(c=>CL.inPoly(c.poly,x,y));
    if(i<0)return;
    render(i);
    const c=project().panels[i];
    if(c.line){canvas.setPointerCapture(e.pointerId);dragging={c,box:bounds(items[i].poly),x,y};}
  };
  canvas.onlostpointercapture=()=>{dragging=null;};
  canvas.onpointermove=e=>{
    if(!dragging||busy()) return;
    const {c,box:[u,v,w,h]}=dragging,[x,y]=point(e);
    if(Math.hypot(x-dragging.x,y-dragging.y)<.006)return;
    c.letter??={};c.letter.x=clamp((x-u)/w,0,1);c.letter.y=clamp((y-v)/h,0,1);
    for(const k of ["x","y"]) form.querySelector('[data-control="letter'+k+'"]').value=c.letter[k];
    changed();
  };
  async function download(){
    const p=project(), result=await redraw();
    if(!result)return;
    if(result.missing.length||result.overflow.length)return toast("請先補齊圖片並確認台詞沒有超出版面","err");
    canvas.toBlob(blob=>{
      if(!blob)return toast("匯出失敗","err");
      const url=URL.createObjectURL(blob);
      el("a",{href:url,download:(p.title||"漫畫")+".png"}).click();
      setTimeout(()=>URL.revokeObjectURL(url),60000);
    },"image/png");
  }
  return {render,redraw,download};
}