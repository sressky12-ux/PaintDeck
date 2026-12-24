// 生成頁配方。和整套設定共用同一筆資料，版本 0 是過去的表單，版本 1 另存送往生成器的參數。
import { el, api, toast, modeName, openModal, closeModal, copyText } from "./util.js";
import { app } from "./state.js";

const F=id=>document.getElementById(id);
const short=s=>String(s||"未指定").split(/[\\/]/).pop().replace(/\.safetensors$/i,"");
const live=d=>(d.loras||[]).filter(l=>l.enabled!==false);
const label=d=>modeName[d.recipe?.params?.mode||d.mode]||"文生圖";
const size=d=>d.width&&d.height?d.width+" × "+d.height:"自動";
const summary=d=>[label(d),size(d),live(d).length+" 個 LoRA"].join(" · ");
const has=(id,v)=>!v||Array.from(F(id).options).some(o=>o.value===String(v));
const part=(cls,t)=>el("div",{class:cls},t);
const button=(title,fn,cls="akey sm")=>el("button",{type:"button",class:cls,onclick:fn},title);
let ctx, selected, last, filter="all", ticket=0, applyTicket=0, missing=[];
export function compose(data, before, scope, random) {
  const d=structuredClone(data);
  if(!d.recipe && d.refs?.length && d.init===undefined)d.init=d.refs[0];
  if(scope==="keep") {
    d.prompt=before.prompt;
    d.negative=before.negative;
    d.locked=before.locked;
  }
  if(random)d.seed="";
  return d;
}
export function changes(a,b){
  const lines=d=>live(d).map(l=>short(l.name)+" × "+l.strength+(l.strength_clip!=null?" (CLIP "+l.strength_clip+")":"")).join("、")||"無";
  const fields=[["模型",d=>short(d.model)],["模式",label],["尺寸",size],["步數 / CFG",d=>(d.steps??"—")+" / "+(d.cfg??"—")],
    ["取樣",d=>[d.sampler,d.scheduler].filter(Boolean).join(" · ")||"預設"],["LoRA",lines],
    ["編碼器",d=>[d.clipSel,d.clipSel2].filter(Boolean).map(short).join(" + ")||"預設"],
    ["CLIP Skip",d=>d.clipSkip||"預設"],["VAE",d=>d.vaeSel?short(d.vaeSel):"預設"],
    ["二次步數 / CFG",d=>d.hiresOn?[d.hiresSteps||"沿用",d.hiresCfg||"沿用"].join(" / "):"關"],
    ["構圖區間",d=>d.ctrlOn?(d.ctrlStart||0)+" – "+(d.ctrlEnd||1):"關"],
    ["種子",d=>d.seed===undefined?"沿用目前":String(d.seed??"")||"隨機"],["參考圖",d=>(d.refs?.length||Number(!!d.init))+" 張"]];
  return fields.map(([k,get])=>[k,get(a),get(b)]);
}
function problems(d, missing) {
  const a=[];
  for(const [id,k] of [["model","模型或工作流"],["vaeSel","VAE"],["clipSel","CLIP"],["clipSel2","CLIP-G"],["turboLora","加速 LoRA"],["sampler","取樣器"],["scheduler","排程器"]]){
    if(!has(id,d[id]))a.push(k+"未安裝或不可用　"+short(d[id]));
  }
  const models=ctx.models();
  const names=new Set([...(models.loras_all||[]),...(models.loras||[])].map(l=>l.name||l));
  for(const l of live(d))if(!names.has(l.name))a.push("缺少 LoRA　"+short(l.name));
  for(const s of missing)a.push("找不到素材　"+s);
  if(d.mode && d.mode!=="txt2img" && !d.init?.name&&!d.refs?.length)a.push("需重新放入輸入圖");
  if(d.mode==="inpaint"&&!d.mask?.name)a.push("需補遮罩");
  return a;
}
function card(it){
  const d=it.data||{}, cover=it.has_thumb?
    el("img",{src:"/api/lib/"+it.id+"/thumb?v="+it.updated,loading:"lazy",alt:""}):
    el("span",{class:"rc-stamp"},"#"+it.id);
  const b=button("",()=>select(it.id),"rc-card");
  b.replaceChildren(cover,el("span",{},el("strong",{},(it.fav?"★ ":"")+it.name),el("small",{},short(d.model)),el("small",{},summary(d))));
  b.dataset.recipe=it.id;
  b.setAttribute("aria-pressed",String(it.id===selected?.id));
  return b;
}
function render(want){
  ++applyTicket;
  const words=F("rcFind").value.trim().toLowerCase().split(/\s+/);
  const list=ctx.items().filter(r=>{
    const d=r.data||{};
    if(filter==="fav"&&!r.fav||filter==="recent"&&!r.used||filter==="same"&&d.model!==F("model").value)return false;
    const hay=[r.name,r.folder,r.family,r.note,...r.tags,d.model,label(d),...live(d).map(l=>l.name)].join(" ").toLowerCase();
    return words.every(w=>hay.includes(w));
  }).sort((a,b)=>(filter==="recent"?0:b.fav-a.fav)||(b.used||0)-(a.used||0)||b.updated-a.updated);
  F("rcList").replaceChildren(...list.map(card));
  F("rcCount").textContent=list.length+" 份";
  if(list.length)select(list.find(r=>r.id===want)?.id||list[0].id);
  else {
    ++ticket; selected=null;
    F("rcList").append(part("muted pad","沒有符合的配方"));
    F("rcPreview").replaceChildren(part("pad","先在生成頁調好參數，再按「存配方」。已存的整套設定也會列在這裡。"));
    F("rcApply").disabled=true;
  }
}
async function select(id){
  ++applyTicket;
  const t=++ticket;
  F("rcPreview").replaceChildren(part("muted pad","讀取配方中…"));
  selected=null; F("rcApply").disabled=true;
  F("rcList").querySelectorAll("button").forEach(b=>b.setAttribute("aria-pressed",String(+b.dataset.recipe===id)));
  try{
    const {item,missing_inputs}=await api("/api/recipes/"+id);
    if(t!==ticket)return;
    selected=item;
    missing=missing_inputs;
    paintPreview(item);
    F("rcApply").disabled=false;
    F("rcPreview").scrollTop=0;
  }catch(e){ if(t===ticket)F("rcPreview").replaceChildren(part("rc-warn",e.message)); }
}
function paintPreview(item) {
    const {id}=item, before=ctx.read();
    const d=compose(item.data,before,F("rcScope").value,F("rcRandom").checked);
    const boxed=d.recipe?.version===1;
    const warnings=problems(d,missing);
    const box=F("rcPreview");
    const rows=changes(before,d).map(([k,old,v])=>el("div",{class:"rc-diff"+(old!==v?" changed":"")},
      el("span",{},k),el("span",{},old),el("strong",{},v)));
    box.replaceChildren(part("rc-id",(boxed?"生成配方":"舊整套設定")+"   /   #"+item.id),
      el("h2",{},item.name),part("muted sm",[item.folder,...item.tags.map(t=>"#"+t)].filter(Boolean).join("   ")),
      ...(item.note?[part("rc-note",item.note)]:[]),
      el("div",{class:"rc-diff head"},el("span",{},"參數"),el("span",{},"目前"),el("strong",{},"套用後")),
      ...rows,
      part("rc-note","提示詞　"+(d.prompt||"空白")),
      ...(d.negative?[part("rc-note","負面詞　"+d.negative)]:[]),
      ...(d.recipe?.params?.wf_overrides?[part("rc-note","自訂工作流已記錄 "+Object.keys(d.recipe.params.wf_overrides).length+" 個節點欄位")]:[]),
      ...(!boxed?[part("muted sm","舊設定只還原有記錄的欄位，沒有儲存的種子沿用目前值。")]:[]),
      ...warnings.map(w=>part("rc-warn",w)),
      el("div",{class:"row gap wrap"},
        button("編輯名稱與標籤",()=>{closeModal("#rcModal");ctx.edit(item);}),
        button("複製給 AI",async()=>{
          await copyText("繪匣配方 #"+id+"「"+item.name+"」。請讀 GET /api/recipes/"+id+"，檢查 missing_inputs。用 POST /api/recipes/"+id+"/preview 送到生成頁供我預覽，不要直接出圖。");
          toast("已複製配方編號與呼叫方式","ok");
        })));
}
export function open(id){
  ++applyTicket;
  F("rcFind").value="";
  F("rcScope").value="full";
  F("rcRandom").checked=false;
  filter="all";
  F("rcFilters").querySelectorAll("button").forEach(b=>b.classList.toggle("on",b.dataset.filter===filter));
  openModal("#rcModal");
  render(id);
  F("rcFind").focus();
  F("rcList").querySelector('[aria-pressed=true]')?.scrollIntoView({block:"nearest"});
}
export async function fromAI(id){
  await ctx.refresh();
  if(!ctx.items().some(x=>x.id===id))return toast("這份配方已不存在","err");
  open(id);
}
export async function use(it,scope="full",random=false){
  const request=++applyTicket;
  const fromDialog=!F("rcModal").hidden;
  try{
    const {item,missing_inputs}=await api("/api/recipes/"+it.id);
    if(request!==applyTicket || (fromDialog && F("rcModal").hidden))return;
    if(it.updated!==item.updated){await fromAI(item.id);return toast("配方剛剛有更新，請再看一次差異");}
    const before=ctx.read();
    const d=compose(item.data,before,scope,random);
    const warnings=problems(d,missing_inputs);
    if(warnings.length&&!confirm(warnings.join("\n")+"\n\n仍要套用可用的設定？缺少的模型會沿用目前選擇。"))return;
    // 使用者允許略過缺件時，不用已失效的素材覆蓋新輸入或保留失效的遮罩。
    if (missing_inputs.length) {
      for (const k of ["init","mask","ctrl","sheetRef"]) if(missing_inputs.includes(d[k]?.name))d[k]=null;
      d.refs=(d.refs||[]).filter(r=>!missing_inputs.includes(r.name));
      if(!d.init)d.mask=null;
      d.ctrlLayers=(d.ctrlLayers||[]).filter(c=>!missing_inputs.includes(c.image));
      if(!d.ctrl&&!d.ctrlLayers.length)d.ctrlOn=false;
    }
    const restore=ctx.install(d,before);
    last={restore,name:item.name};
    F("rcUndo").disabled=false;
    F("rcState").textContent=item.name;
    F("rcState").title="上次套用　"+item.name;
    closeModal("#rcModal");
    app.showPage("gen");
    ctx.used(item);
    toast(warnings.length?"已套用可用項目，請補齊缺少的資源":"已套用「"+item.name+"」，可以復原",warnings.length?"err":"ok");
  }catch(e){if(request===applyTicket)toast("無法套用配方　"+e.message,"err");}
}
export function init(c){
  ctx=c;
  F("rcOpen").onclick=()=>open();
  F("rcStore").onclick=()=>ctx.save();
  F("rcSave").onclick=()=>{closeModal("#rcModal");ctx.save();};
  F("rcUndo").onclick=()=>{
    if(!last)return;
    ++applyTicket;
    last.restore();
    last=null;
    F("rcUndo").disabled=true;
    F("rcState").textContent="";
    toast("已復原套用前的設定","ok");
  };
  F("rcScope").onchange=F("rcRandom").onchange=()=>{
    ++applyTicket;
    if(selected)paintPreview(selected);
  };
  F("rcFind").oninput=()=>render(selected?.id);
  F("rcFilters").querySelectorAll("button").forEach(b=>b.onclick=()=>{
    filter=b.dataset.filter;
    for(const x of F("rcFilters").children)x.classList.toggle("on",b===x);
    render(selected?.id);
  });
  F("rcApply").onclick=async()=>{
    if(!selected)return;
    F("rcApply").disabled=true;
    try{await use(selected,F("rcScope").value,F("rcRandom").checked);}
    finally{F("rcApply").disabled=!selected;}
  };
  document.addEventListener("lib-updated",()=>{
    const rows=ctx.items().filter(r=>r.fav||r.used).sort((a,b)=>b.fav-a.fav||(b.used||0)-(a.used||0));
    F("rcFast").replaceChildren(...rows.slice(0,3).map(r=>{
      const b=button((r.fav?"★ ":"")+r.name,()=>use(r),"chip");
      b.title="套用「"+r.name+"」 · "+summary(r.data);
      return b;
    }));
  });
}
