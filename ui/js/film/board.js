import {sizes} from "./recipe.js";
import {mountShelf} from "./shelf.js";
const $=id=>document.getElementById(id);
const say=t=>$("labMsg").textContent=t;
const formats={balanced:"均衡",fast:"極速",refine:"原生精修"};
const sizeText=n=>(n/1e9).toFixed(2)+" GB";
const option=(s,v)=>new Option(s,v);
const jobs="/api/film/jobs/";
const automatic="eros-v1-int4.safetensors";
export function suggest(gpu,size,mode){
 const free=gpu&&gpu.total>=gpu.used?(gpu.total-gpu.used)/1048576:null;
 const target=size==="448x800"||size==="800x448"?7000:mode==="refine"?6500:5500;
 if(free===null)return {budget:target,warning:"顯存未知，可自行調整或先拍 5 秒"};
 return {budget:Math.max(3000,Math.min(target,Math.floor((free-512)/100)*100)),warning:free<3600?"顯存餘量偏低，建議等候或拍短鏡":""};
}
function metricKey(cap,c,layers){
 const gpu=cap?.vram?.find(v=>v.index===c.device)||cap?.vram?.[0];
 if(!cap||!gpu)return null;
 return "film.timing."+JSON.stringify([gpu.name,gpu.total,cap.devices?.map(d=>d.driver),cap.engine,c.mode,c.checkpoint||automatic,c.steps,c.frames,c.budget,c.size,c.spectral,c.keep,c.spark,layers]);
}
function history(key){
 try{return JSON.parse(localStorage.getItem(key)||"[]")}catch{return []}
}
function estimate(key){
 if(!key)return "";
 const rows=history(key).map(x=>x.seconds).sort((a,b)=>a-b);
 if(!rows.length)return "";
 return rows.length===1?"上次 "+rows[0]+" 秒":"近 "+rows.length+" 次中位數 "+rows[Math.floor(rows.length/2)]+" 秒（"+rows[0]+"～"+rows.at(-1)+"）";
}
export function board({api,shot,apply,go,notify}){
 const mode=$("boardMode"),model=$("boardModel"),card=$("boardGPU"),size=$("boardSize"),budget=$("boardBudget"),install=$("boardInstall"),steps=$("boardSteps"),spec=$("boardSpectral"),warm=$("boardWarm"),time=$("boardTime");
 let cap=null,h3=[],rev=0,current,selected,selectedH3;
 const choices=()=>cap?.choices||[automatic];
 function fill(){
 const comfy=mode.value==="comfy",list=comfy?h3:choices(),picked=comfy?selectedH3:selected;
 model.replaceChildren(option(comfy?"依已安裝的 H3 自動選擇":"推薦 · 10Eros Max v1 INT4",""));
 for(const n of new Set([...list,...(picked?[picked]:[])]))model.add(option(n+(list.includes(n)?"":" · 待核對"),n));
 model.value=picked||"";
 model.disabled=mode.value==="classic";
 }
 function device(){return cap?.vram?.find(x=>String(x.index)===card.value)||cap?.vram?.[0]}
 function draw(){
 const prof=mode.value,g=device(),enhanced=Object.hasOwn(formats,prof);
 $("boardOptions").hidden=$("boardOnly").hidden=!enhanced;
 $("boardHelp").textContent=prof==="comfy"?"可指定已安裝 H3 模型。原圖工作流另在匯入頁儲存。":prof==="classic"?"沿用原本的首尾幀、接續及參考素材設定。":"文字生影片。可在 Tela 的 diffusion_models 目錄加入相容的 W4A8 底模，選定後不會自動替換。";
 $("boardTitle").textContent=g?.name||cap?.devices?.[0]?.name||"可手動設定 · 偵測未完成";
 $("boardStats").textContent=cap?[g?"目前顯存餘量 "+((g.total-g.used)/1073741824).toFixed(1)+" GiB":"顯存未知",cap.ram?"RAM "+Math.round(cap.ram/1073741824)+" GiB":"",cap.ram_free?"RAM 可用 "+(cap.ram_free/1073741824).toFixed(1)+" GiB":"",cap.model_free?"模型磁碟剩餘 "+sizeText(cap.model_free):"",cap.engine,cap.cuda].filter(Boolean).join(" · "):"讀取裝置中，仍可編輯";
 spec.disabled=prof==="refine";if(spec.disabled)spec.checked=false;
 const rec=suggest(g,size.value,prof),n=+budget.value||rec.budget;
 budget.placeholder="自動 · "+rec.budget;
 const predicted=estimate(metricKey(cap,{mode:prof,checkpoint:model.value,device:card.value===""?null:+card.value,steps:+steps.value,frames:+time.value,budget:n,size:size.value,spectral:spec.checked,keep:warm.checked,spark:current?.setup?.spark??true},current?.setup?.loras||[]));
 const output=size.value.split("x").map(x=>+x*(prof==="fast"?1:2)).join(" × ");
 const warn=g&&n>=(g.total-g.used)/1048576?"顯存預算高於餘量，建議先釋放顯存。":rec.warning;
 $("boardResult").textContent=enhanced?[output+" · "+(time.value/24).toFixed(2)+" 秒 · "+n+" MB",prof==="refine"?"原生雙輪，完成前沒有可播放初稿":prof==="balanced"?"先看初稿，背景兩倍放大":"直接交片",warn,predicted||"尚無同設定紀錄"].filter(Boolean).join(" ／ "):"依原引擎拍攝設定";
 const missing=cap?.[prof];
 const items=Array.isArray(missing)?missing.filter(x=>!(model.value&&model.value!==automatic&&x.name===automatic)):[];
 const bytes=items.reduce((s,x)=>s+x.size,(cap?.engine_size||0)+(cap&&!cap.ffmpeg?114768076:0));
 $("boardMissing").textContent=!cap?"將在送出前核對缺件":missing?.error||(!bytes?"已找到必要套件":("需要補齊約 "+sizeText(bytes)+" · "+[...(!cap.ffmpeg?["FFmpeg"]:[]),...(cap.engine_size?["Tela"]:[]),...items.map(x=>x.name)].filter(Boolean).join("、")));
 $("boardGo").textContent=enhanced&&bytes&&install.value!=="offline"?"安裝並開拍":"套用並開拍";
 }
 async function probe(){
 const v=++rev;
 try{
 const c=await api("/api/film/capabilities");
 if(v!==rev)return;cap=c;
 const keep=card.value;
 card.replaceChildren(option("系統預設",""),...c.vram.map(g=>option(g.index+" · "+g.name,g.index)));
 if(keep&&![...card.options].some(x=>x.value===keep))card.add(option(keep+" · 未偵測到",keep));
 card.value=keep;fill();draw();
 }catch(e){if(v===rev)say("無法自動偵測，保留手動設定。"+e.message)}
 }
 async function refreshComfy(){
 if(mode.value!=="comfy")return;
 try{const info=await api("/api/h3/info");h3=(info.local?.models||[]).filter(x=>typeof x==="string");fill()}catch(e){say(e.message)}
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
 current=shot();const c=current.setup||{},v=c.accel||{};
 mode.value=c.engine==="tela"?(v.mode||"classic"):"balanced";
 if(c.h3Model&&c.engine==="comfy")mode.value="comfy";
 selected=v.checkpoint||"";selectedH3=c.h3Model||"";
 size.replaceChildren(...sizes.map(n=>option(n,n)));
 size.value=v.mode||c.engine==="tela"?c.size:"352x608";
 time.replaceChildren(...[124,243,362].map((n,i)=>option((i+1)*5+" 秒",n)));
 let frames=Math.max(39,Math.min(362,5+17*Math.round((current.length-5)/17)));
 if(![124,243,362].includes(frames))time.add(option(frames+" 格",frames));
 time.value=String(frames);steps.value=c.steps||8;budget.value=v.manual?c.budget:"";
 if(v.device!=null&&![...card.options].some(x=>+x.value===v.device&&x.value))card.add(option("GPU "+v.device,v.device));
 card.value=v.device??"";
 warm.checked=v.keep??true;spec.checked=v.spectral??true;
 install.value=localStorage.getItem("film.install")||"ask";
 say("");fill();tab("plan");$("lab").showModal();probe();refreshComfy()
 }
 function config(){
 const n=+budget.value||suggest(device(),size.value,mode.value).budget;
 if(!Number.isInteger(n)||n<3000||n>24000||!steps.checkValidity()||!steps.value)throw Error("檢查顯存預算與步數");
 return {mode:mode.value,checkpoint:model.value||null,device:card.value===""?null:+card.value,manual:!!budget.value,keep:warm.checked,spectral:spec.checked&&mode.value!=="refine",budget:n,steps:+steps.value,size:size.value,frames:+time.value};
 }
 async function applyFlow(flow,rows,kind){
 if(current!==shot())throw Error("請重開目前鏡頭的設定");
 const loras=rows.filter(r=>r.on&&r.strength!==0);
 if(loras.length>8||loras.some(r=>!Number.isFinite(r.strength)||Math.abs(r.strength)>2)||new Set(loras.map(x=>x.name)).size!==loras.length)throw Error("請先檢查重複項目、強度及啟用數量（最多 8 顆）");
 const values={loras:loras.map(({name,strength})=>({name,strength}))};
 if(kind==="tela"){
 if(!flow.h3||flow.first)throw Error("只支援已辨識的 H3 文字拍攝");
 if(!confirm("另建 Tela 近似設定。底模改為 INT4，使用 Spark 與 Spectral，第二輪改為 RelayVSR。原始工作流留在候選。套用到這一鏡？"))return;
 mode.value="balanced";selected="";fill();spec.checked=true;
 const c=flow.controls;
 if(c.duration&&c.duration>0&&c.duration<=15){
 const frames=Math.max(39,Math.min(362,5+17*Math.round((c.duration*24-5)/17)));
 if(![...time.options].some(x=>+x.value===frames))time.add(option(frames+" 格",frames));time.value=frames;
 }
 if(c.ratio==="4:3")size.value="640x480";
 if(c.steps>=4&&c.steps<=16)steps.value=c.steps;
 Object.assign(values,config());
 }
 apply(current,values);$("lab").close();notify("已套用，原檔保留。請核對鏡頭及 LoRA 檔名。")
 }
 function order(request,c,only=false){
 const policy=localStorage.getItem("film.install")||"ask";
 const ask=policy==="ask"&&(!cap||!cap.ffmpeg||cap.engine_size||cap[c.mode]?.length||cap[c.mode]?.error);
 if(ask&&!confirm("同意 Tela 與 H3 授權，下載缺少的必要元件？"+(only?"":" 安裝後將接續拍攝。")))return null;
 return {shot:request,mode:c.mode,device:c.device,checkpoint:c.checkpoint,spectral:c.spectral,keep:c.keep,install:policy!=="offline",install_only:only};
 }
 async function save(run,only){
 if(current!==shot())throw Error("鏡頭已切換，請重開設定");
 const configValue=config();
 if(mode.value==="comfy")configValue.h3Model=model.value;
 localStorage.setItem("film.install",install.value);
 if(only){
 const {frames,size,budget,steps}=configValue;
 const entry=order({ticket:crypto.randomUUID(),prompt:"install",seed:0,frames,size,budget,steps,refs:[],motion:[],spark:true},configValue,true);
 if(!entry)return;
 const {ticket}=await api("/api/film/jobs",{json:entry});say("已安排安裝，可繼續操作");
 const poll=async()=>{const s=await api(jobs+ticket);say(s.error||s.phase);if(s.running)setTimeout(()=>poll().catch(e=>say(e.message)),1000);else probe()};
 await poll();return;
 }
 apply(current,configValue);$("lab").close();if(run)go()
 }
 $("openLab").onclick=open;
 $("closeLab").onclick=()=>$("lab").close();
 $("lab").addEventListener("close",()=>shelf.pause());
 $("probeAgain").onclick=()=>{probe();refreshComfy()};
 model.onchange=()=>{if(mode.value==="comfy")selectedH3=model.value;else selected=model.value;draw()};
 mode.onchange=()=>{fill();draw();refreshComfy()};
 for(const e of [budget,size,card,time,install,warm,spec,steps])e.oninput=draw;
 for(const [key,run,only] of [["boardOnly",false,true],["boardUse",false,false],["boardGo",true,false]])$(key).onclick=()=>save(run,only).catch(e=>say(e.message));
 return {order,
   key(c,q){return metricKey(cap,{...c,...q},q.loras||[])},
   record(ref,r){
     if(!ref.metric||!r.total_ms)return;
     const seen=history(ref.metric);
     if(seen.some(x=>x.id===ref.ticket))return;
     try{localStorage.setItem(ref.metric,JSON.stringify([...seen,{id:ref.ticket,seconds:Math.round(+r.total_ms/1000)}].slice(-20)))}catch{say("本機空間不足，未更新耗時統計")}
   }
 };
}
