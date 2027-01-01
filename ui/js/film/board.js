import {fillCheckpoints, missingLabel, requirements, modelSummary, selectedModel} from "../tela-catalog.js";
import {normalizeLoras,settings} from "./recipe.js";
import {mountShelf} from "./shelf.js";
const $=id=>document.getElementById(id);
const say=t=>$("labMsg").textContent=t;
const sizeText=n=>(n/1e9).toFixed(2)+" GB";
const option=(s,v)=>new Option(s,v);
const jobs="/api/film/jobs/";
/** 後端開拍當下會用同一條公式重算；這裡只負責讓使用者先看到大概會用多少。 */
export function suggest(gpu){
 const total=gpu?.total/1048576,free=gpu&&gpu.total>=gpu.used?(gpu.total-gpu.used)/1048576:null;
 if(free===null)return {budget:0,warning:"顯存未知，開拍時由引擎決定"};
 return {budget:Math.max(1000,Math.floor(Math.min(total*5/6,free-512))),warning:free<3600?"顯存餘量偏低，建議先釋放顯存或拍短鏡":""};
}
function metricKey(cap,request,device){
 const gpu=cap?.vram?.find(v=>v.index===device)||cap?.vram?.[0];
 if(!gpu)return null;
 const {ticket,prompt,seed,first,last,refs,motion,...how}=request;
 return "film.timing."+JSON.stringify([gpu.name,gpu.total,cap.engine,cap.default,how,refs.length,motion.length,!!first,!!last]);
}
function history(key){
 try{return JSON.parse(localStorage.getItem(key)||"[]")}catch{return []}
}
export function board({api,shot,apply,go,notify}){
 const mode=$("boardMode"),model=$("boardModel"),card=$("boardGPU"),install=$("boardInstall");
 let cap=null,h3=[],rev=0,fetchId=0,previewId=0,current,selected,selectedH3,installing=false;
 const main=()=>cap?.default||cap?.builtin||"內建底模";
 async function capabilities(){
  const seq=++fetchId, c=await api("/api/film/capabilities");
  if(seq!==fetchId)return c;
  cap=c;
  for(const list of [card,$("telaDevice")]){
   const keep=list.value;
   list.replaceChildren(option("系統預設",""),...c.vram.map(g=>option(g.index+" · "+g.name,g.index)));
   if(keep&&![...list.options].some(x=>x.value===keep))list.add(option(keep+" · 未偵測到",keep));
   list.value=keep;
  }
  return c;
 }
 function fill(){
  const comfy=mode.value==="comfy",list=comfy?h3:cap?.choices||[],picked=comfy?selectedH3:selected;
  if(!comfy){fillCheckpoints(model,cap,picked);return}
  model.replaceChildren(option(comfy?"依已安裝的 H3 自動選擇":"跟著預設 · "+main(),""));
  for(const n of new Set([...list,...(picked?[picked]:[])]))model.add(option(n+(list.includes(n)?"":" · 待核對"),n));
  model.value=picked||"";
 }
 function draw(){
  const tela=mode.value==="tela",g=cap?.vram?.find(x=>String(x.index)===card.value)||cap?.vram?.[0];
  $("boardOptions").hidden=$("boardOnly").hidden=!tela;
  $("boardHelp").textContent=tela?(cap?modelSummary(selectedModel(cap,model.value)):"讀取底模中…"):"可指定已安裝 H3 模型。原圖工作流另在匯入頁儲存。";
  $("boardTitle").textContent=g?.name||cap?.devices?.[0]?.name||"可手動設定 · 偵測未完成";
  $("boardStats").textContent=cap?[g?"目前顯存餘量 "+((g.total-g.used)/1073741824).toFixed(1)+" GiB":"顯存未知",cap.ram?"RAM "+Math.round(cap.ram/1073741824)+" GiB":"",cap.ram_free?"RAM 可用 "+(cap.ram_free/1073741824).toFixed(1)+" GiB":"",cap.model_free?"模型磁碟剩餘 "+sizeText(cap.model_free):"",cap.engine_size?"將安裝 Tela "+cap.engine+" · "+cap.cuda:""].filter(Boolean).join(" · "):"讀取裝置中，仍可編輯";
  const c=settings(current),times=history(current.job?.metric).map(x=>x.seconds);
  $("boardResult").textContent=tela?[c.size.replace("x"," × "),(current.length/24).toFixed(2)+" 秒",suggest(g).warning,times.length?"上次同設定 "+times.at(-1)+" 秒":""].filter(Boolean).join(" ／ "):"依原引擎拍攝設定";
  const seq=++previewId, status=$("boardMissing");
  const buttons=(apply,go,only)=>{
   $("boardUse").disabled=!apply;
   $("boardGo").disabled=!go;
   $("boardOnly").disabled=!only||installing;
  };
  $("boardGo").textContent="套用並開拍";
  status.hidden=!tela;
  if(!tela) {
   const ok=!model.value||h3.includes(model.value);
   buttons(ok,ok,false);
   return;
  }
  status.textContent="核對這一鏡的檔案…";
  buttons(false,false,false);
  if(!cap)return;
  requirements(api,model.value,c.tune.text_encoder).then(need=>{
   if(seq!==previewId)return;
   const more=need.names.length>0, offline=install.value==="offline";
   status.textContent=missingLabel(need)+(more&&offline?"。目前只用本機檔案。":"");
   if(more&&!offline)$("boardGo").textContent="安裝並開拍";
   buttons(true,!more||!offline,more&&!offline);
  }).catch(e=>{
   if(seq===previewId)status.textContent=e.message;
  });
 }
 async function probe(){
  const v=++rev; cap=null; draw();
  try{await capabilities();if(v===rev){fill();draw()}}
  catch(e){if(v===rev){$("boardMissing").textContent="無法檢查必要套件。";say("請重新偵測。"+e.message)}}
 }
 async function refreshComfy(){
  if(mode.value!=="comfy")return;
  try{const info=await api("/api/h3/info");h3=(info.local?.models||[]).filter(x=>typeof x==="string");if(mode.value==="comfy"){fill();draw()}}catch(e){say(e.message)}
 }
 function tab(id){
  for(const b of document.querySelectorAll("#labNav button")){
   $(b.dataset.page).hidden=b.dataset.page!==id;b.setAttribute("aria-pressed",b.dataset.page===id)
  }
  if(id==="plan")draw();
 }
 const shelf=mountShelf({api,say,applyFlow});
 for(const b of document.querySelectorAll("#labNav button"))b.onclick=()=>{tab(b.dataset.page);if(b.dataset.page!=="plan")shelf.refresh()};
 function open(){
  current=shot();const c=settings(current);
  mode.value=c.engine;
  selected=c.model;selectedH3=c.h3Model||"";
  if(c.device!=null&&![...card.options].some(x=>x.value===String(c.device)))card.add(option("GPU "+c.device,c.device));
  card.value=c.device??"";
  install.value=localStorage.getItem("film.install")||"ask";
  say("");fill();tab("plan");$("lab").showModal();probe();refreshComfy()
 }
 async function applyFlow(flow,rows,kind){
  if(current!==shot())throw Error("請重開目前鏡頭的設定");
  const loras=rows.filter(r=>r.on&&r.strength!==0);
  if(new Set(loras.map(x=>x.name)).size!==loras.length)throw Error("有重複的 LoRA，請先移除一顆");
  const values={loras:normalizeLoras(loras.map(({name,strength})=>({name,strength})))};
  if(kind==="tela"){
   if(!flow.h3||flow.first)throw Error("只支援已辨識的 H3 文字拍攝");
   if(!confirm("另建 Tela 近似設定。底模改用目前預設，直接拍成片尺寸並開啟加速，不做第二輪。原始工作流留在候選。套用到這一鏡？"))return;
   const c=flow.controls;
   Object.assign(values,{mode:"tela",checkpoint:"",size:{"4:3":"1088x800","16:9":"1280x704"}[c.ratio]||"704x1280",spectral:"on"});
   if(c.duration>0)values.frames=Math.round(c.duration*24);
   if(c.steps>=1&&c.steps<=200)values.steps=c.steps;
  }
  apply(current,values);$("lab").close();notify("已套用，原檔保留。請核對鏡頭及 LoRA 檔名。")
 }
 /** 把鏡頭請求包成拍攝單。每次都重新核對缺件，補過或刪過檔案才看得準。使用者不同意下載就回傳 null。 */
 async function order(request,{device=null,warm=true}={},only=false){
  const policy=localStorage.getItem("film.install")||"ask",need=await requirements(api,request.checkpoint,request.tune?.text_encoder);
  if(need.names.length&&policy==="offline")throw Error("缺少 "+need.names.join("、")+"。目前設為只用本機檔案，可在「本機影片」改");
  if(need.names.length&&policy==="ask"&&!confirm("同意 Tela 與 H3 授權，下載缺少的必要元件？約 "+sizeText(need.bytes)+"："+need.names.join("、")+(only?"":"。安裝後會接著拍攝。")))return null;
  const shot={...request,checkpoint:need.checkpoint};let spectral=false;
  // 常駐服務只收沒有進階設定的鏡頭，所以 Spectral 改放在拍攝單上，連拍才不用每次重載模型。
  if(shot.tune?.spectral==="on"&&!shot.pins){
   const {spectral:_,...tune}=shot.tune;spectral=true;
   if(Object.keys(tune).length)shot.tune=tune;else delete shot.tune;
  }
  return {shot,mode:"fast",device,checkpoint:null,spectral,keep:warm,install:need.names.length>0,install_only:only};
 }
 async function save(run,only){
  if(current!==shot())throw Error("鏡頭已切換，請重開設定");
  localStorage.setItem("film.install",install.value);
  const device=card.value===""?null:+card.value;
  if(only){
   const owner=current,key=model.value,encoder=settings(current).tune.text_encoder;
   if(installing)return;
   installing=true; $("boardOnly").disabled=true;
   try{
   const entry=await order({ticket:crypto.randomUUID(),prompt:"install",seed:0,frames:22,size:"704x1280",budget:0,steps:8,first:null,last:null,refs:[],motion:[],spark:true,...(key?{checkpoint:key}:{}),...(encoder?{tune:{text_encoder:encoder}}:{})},{device},true);
   if(!entry||owner!==shot()||model.value!==key||mode.value!=="tela"||!$("lab").open)return;
   if(!entry.install){say("已找到必要套件");return;}
   const {ticket}=await api("/api/film/jobs",{json:entry});say("已安排安裝，可繼續操作");
   for(;;){
    const s=await api(jobs+ticket);
    if(owner===shot()&&$("lab").open)say(s.error||s.phase);
    if(!s.running)break;
    await new Promise(resolve=>setTimeout(resolve,1000));
   }
   $("modelRefresh").click();
   }finally{installing=false;if($("lab").open)probe()}
   return;
  }
  apply(current,mode.value==="comfy"?{mode:"comfy",h3Model:model.value}:{mode:"tela",checkpoint:model.value,device});
  $("lab").close();if(run)go()
 }
 $("openLab").onclick=open;
 $("closeLab").onclick=()=>$("lab").close();
 $("lab").addEventListener("close",()=>{rev++;previewId++;shelf.pause()});
 $("probeAgain").onclick=()=>{probe();refreshComfy()};
 model.onchange=()=>{if(mode.value==="comfy")selectedH3=model.value;else selected=model.value;draw()};
 mode.onchange=()=>{fill();draw();refreshComfy()};
 card.onchange=install.onchange=draw;
 for(const [key,run,only] of [["boardOnly",false,true],["boardUse",false,false],["boardGo",true,false]])$(key).onclick=()=>save(run,only).catch(e=>say(e.message));
 // 顯卡清單面板上也要用，開頁就先讀一次；讀不到不影響編輯。
 capabilities().catch(()=>{});
 return {order,main,
  key:(request,device)=>metricKey(cap,request,device),
  record(ref,r){
   if(!ref.metric||!r.total_ms)return;
   const seen=history(ref.metric);
   if(seen.some(x=>x.id===ref.ticket))return;
   try{localStorage.setItem(ref.metric,JSON.stringify([...seen,{id:ref.ticket,seconds:Math.round(+r.total_ms/1000)}].slice(-20)))}catch{say("本機空間不足，未更新耗時統計")}
  }
 };
}
