import { api,fileB64 } from "../util.js";
import { mediaRoles, controlProblem, mediaScript, updateCast } from "./tela-media.js";
import { sourceFrames, wholeSwap } from "./tela-workflow.js";
import { roleImages } from "./continuity.js";
import { downloadListed } from "../feature-install.js";
const $=id=>document.getElementById(id);
const el=(tag,text="",props={})=>Object.assign(document.createElement(tag),{textContent:text},props);
const btn=(label,onclick)=>el("button",label,{type:"button",onclick});
function select(id,values,value,cb) {
  const s=el("select","",{id,onchange:e=>cb(e.target.value)});
  for(const [k,n] of values)s.add(new Option(n,k));
  if(value&&!values.some(([k])=>k===value))s.add(new Option("本機缺少 · "+value,value));
  s.value=value;return s;
}
function label(text,input){const l=el("label",text);if(input.type==="checkbox")l.prepend(input);else l.append(input);return l}
const accepts={video:".mp4,.webm,.mov,.mkv,.gif,.m4v",audio:".mp3,.wav,.ogg,.flac,.m4a,.aac,.opus",image:".png,.webp,.jpg,.jpeg"};
export function mountTelaMedia({shot,change,notify,locked,resizeShot}) {
 const panel=$("telaBoard");
 let catalog=null,loading=false,busy=false,installing=false;
 const latent=$("tmInstallLatent");
 const addons={
  control:["model_patches/minimax_h3_fun_controlnet_union_pruned_int8_convrot.safetensors","H3 ControlNet","2.30 GB"],
  latent:["latent_upscale_models/minimax_h3_latent_upscaler_3d_conv_v1_fp16.safetensors","H3 潛空間放大器","691 MB"]
 };
 async function install(which) {
   if(installing||!Object.hasOwn(addons,which))return;
   if(localStorage.getItem("film.install")==="offline")return notify("目前設定為只用本機檔案，未下載。");
   const [rel,title,bytes]=addons[which];
   if(!confirm("從安裝清單下載「"+title+"」約 "+bytes+"？可在設定查看進度或取消。\n"+rel+"\n下載不會改變本鏡設定或預設模型。"))return;
   installing=true;paint(shot());
   try{
    notify("下載 "+title+"…");
    await downloadListed(rel);
    await scan();
    notify("已安裝 "+title+"，請在本鏡選用。");
   }catch(e){notify(e.message)}
   finally{installing=false;paint(shot())}
 }
 latent.onclick=()=>install("latent");
 const modify=fn=>change(()=>fn(shot().telaMedia??={items:[]}));
 const set=(key,val)=>modify(m=>m[key]=val);
 async function scan(){
  if(loading)return;
  loading=true;
  try{catalog=(await api("/api/film/tela/catalog")).assets||{}}
  catch{catalog={};notify("讀不到本機模型清單，請重新掃描")}
  finally{loading=false;paint(shot());$("telaAssist").dispatchEvent(new Event("tela-catalog"))}
 }
 $("modelRefresh").addEventListener("click",scan);
 const actor=$("tmActor"),build=$("tmActorBuild"),use=$("tmActorUse"),status=$("tmActorState");
 const actorFiles=s=>s.characterOff?[]:roleImages(s,"character");
 let encoding=false,created=null;
 function showActor(s){
  const count=actorFiles(s).length;
  actor.hidden=s.setup?.engine!=="tela" || !count&&!encoding&&!created;
  if(actor.hidden)return;
  $("tmActorCount").textContent=(count?"用已啟用的 "+count+" 張人物與服裝圖。":"請在上方加入並啟用人物圖。")+"預先編碼，留在這台電腦供其他鏡頭選用，不訓練模型。";
  build.disabled=encoding||!count||locked(s);
  use.hidden=encoding||!created||locked(s);
  if(!use.hidden)use.textContent="本鏡套用「"+created.label+"」";
 }
 build.onclick=async()=>{
  const s=shot(),files=actorFiles(s),label=$("tmActorLabel").value.trim();
  if(encoding||!files.length||locked(s))return;
  if(!/^[\p{L}\p{N}][\p{L}\p{N}_-]{0,31}$/u.test(label)){status.textContent="請填寫 1 到 32 個中英文字或數字，可用 - 或 _ 分隔。";return}
  if(!confirm("使用 "+files.length+" 張已啟用人物圖，建立本機角色「"+label+"」？會暫時使用顯卡，並釋放閒置模型。"))return;
  encoding=true;created=null;showActor(s);
  status.textContent="正在編碼「"+label+"」…";
  try{
   const spec={label,files,device:s.setup.device??0};
   const r=await api("/api/film/tela/engine",{json:{action:"build_refmod",spec},timeout:620000});
   if(!r.file?.endsWith(".safetensors"))throw Error("後端未回傳角色檔，請檢查繪匣版本");
   await scan();
   created={file:r.file,label};
   status.textContent="已建立 "+r.file+"。未自動改動鏡頭。可在「引導、快取與輸出」調整強度。";
  }catch(e){status.textContent=e.message}
  finally{encoding=false;showActor(shot())}
 };
 use.onclick=()=>{
  if(!created||locked(shot()))return;
  const field=$("tm-refmod");
  if(!field||![...field.options].some(o=>o.value===created.file)){notify("找不到新角色，請重新掃描模型並確認引擎支援 RefMod");return}
  if(field.value&&field.value!==created.file&&!confirm("替換本鏡目前使用的 RefMod？"))return;
  field.value=created.file;field.dispatchEvent(new Event("change",{bubbles:true}));
  status.textContent="已套用 "+created.file+"。原參考圖仍在，如只用角色檔可關閉上方人物圖。";
 };
 async function memory(release) {
  $("tmRelease").disabled=$("tmMemory").disabled=true;
  try{
   if(release){
    await api("/api/film/tela/engine",{json:{action:"free_idle"}});
    await new Promise(resolve=>setTimeout(resolve,2400));
   }
   const caps=await api("/api/film/capabilities");
   const rows=(caps.vram||[]).filter(g=>Number.isFinite(g.total-g.used)).map(g=>g.name+" 可用 "+(Math.max(0,g.total-g.used)/1073741824).toFixed(2)+" GiB");
   if(Number.isFinite(caps.ram_free))rows.push("系統 RAM 可用 "+(caps.ram_free/1073741824).toFixed(2)+" GiB");
   if(Number.isFinite(caps.ram_free)&&caps.ram_free<6*1073741824)rows.push("系統餘量偏低，解碼前可能不足；也請檢查閒置的節點服務");
   $("tmFree").textContent=(release?"已送出釋放要求 · ":"")+(rows.join("／")||"目前無法讀取記憶體");
  }catch(e){$("tmFree").textContent=e.message}
  finally{$("tmRelease").disabled=$("tmMemory").disabled=false}
 }
 $("tmMemory").onclick=()=>memory(false);
 $("tmRelease").onclick=()=>memory(true);
 async function colorMask(source,hex,range,role){
  const input=role==="ref_mask"?"video":"canvas";
  const owner=shot();
  if(busy||locked(owner))return;
  if(!/^h3_[a-f0-9]+(?:_full|_t[0-9]+)?\.mp4$/.test(source.name)||!/^#[a-f0-9]{6}$/i.test(hex)||!Number.isInteger(range)||range<1||range>40)
    return notify("請選擇影片、顏色和 1～40% 的取色範圍");
  if(owner.telaMedia.items.some(i=>i.role===role)&&!confirm("以這次取色的結果替換本鏡的"+mediaRoles[role][0]+"？原始檔不變。"))return;
  busy=true;
  const unchanged=()=>owner===shot()&&!locked(owner)&&owner.telaMedia?.items.some(i=>i===source&&!i.off&&i.role===input);
  try{
   notify("依影片顏色製作逐格遮罩…");
   const response=await fetch("/input/"+encodeURIComponent(source.name));
   if(!response.ok)throw Error("讀不到影片，請重新加入");
   const clip=await response.blob();
   if(!unchanged())throw Error("底片已變更，未製作遮罩");
   const mask_color={rgb:parseInt(hex.slice(1),16),range};
   const r=await api("/api/h3/media",{json:{file_name:source.name,data_b64:await fileB64(clip),max_secs:0,mask_color},timeout:300000});
   if(!r.mask_color||r.kind!=="video"||!mediaRoles[role][2].test(r.name))throw Error("未產生取色遮罩，請確認繪匣與 FFmpeg 版本");
   if(!unchanged())throw Error("底片已變更，未套用遮罩");
   modify(m=>{
    m.items=m.items.filter(i=>i.role!==role);
    m.items.push({role,name:r.name,label:"取色 "+hex+" · "+range+"%",secs:r.secs,w:r.w,h:r.h,hasSound:false});
   });
   notify(role==="ref_mask"?"已加入保留遮罩。請啟用參考精簡並預覽白色範圍。":"已加入取色遮罩。先按預覽檢查白色區域，再調整擴張或羽化。");
  }catch(e){notify(e.message)}
  finally{busy=false}
 }
 const upload=async (role,files,edges=false)=>{
  if(busy||!files.length)return;
  const owner=shot();busy=true;
  try{
   const rows=[];
   for(const file of files){
    notify((edges?"正在取得動作輪廓":"準備 "+mediaRoles[role][0])+" · "+(rows.length+1)+"/"+files.length);
    const r=await api("/api/h3/media",{json:{file_name:file.name,data_b64:await fileB64(file),max_secs:0,...(edges?{control_edges:true}:{})},timeout:300000});
    if(edges&&!r.control_edges)throw Error("本機後端未支援取輪廓，請先更新繪匣");
    if(!mediaRoles[role].slice(1).some(re=>re.test(r.name)))throw Error("素材格式不符 · "+mediaRoles[role][0]);
    if(owner!==shot())throw Error("鏡頭已變更，請重新選擇素材");
    rows.push({role,name:r.name,label:(edges?"輪廓 · ":"")+file.name,secs:r.secs,w:r.w,h:r.h,hasSound:!!r.audio,...(r.kind==="video"&&Number.isSafeInteger(r.frames)?{frames:r.frames}:{})});
   }
   modify(m=>{
    if(!["video","audio"].includes(role))m.items=m.items.filter(i=>i.role!==role);
    m.items.push(...rows);
   })
  }catch(e){notify(e.message)}finally{busy=false}
 };
 function picker(role,title,edges=false){
  const multiple=["video","audio"].includes(role);
  const b=btn(title,()=>{
    const f=el("input","",{type:"file",multiple,accept:edges?accepts.video:role==="audio"?accepts.audio:["video","dub"].includes(role)?accepts.video:["ref_mask","mask"].includes(role)?".png,"+accepts.video:accepts.video+","+accepts.image});
    f.onchange=()=>upload(role,[...f.files],edges);f.click();
  });
  b.dataset.telaAdd=edges?"edges":role;
  b.ondragover=e=>e.preventDefault();
  b.ondrop=e=>{e.preventDefault();upload(role,[...e.dataTransfer.files].slice(0,multiple?16:1),edges)};
  return b;
 }
 function paint(s){
  const visible=s.setup?.engine==="tela";
  panel.hidden=!visible;showActor(s);
  latent.hidden=!visible||!catalog?.latent_upscale_models||catalog.latent_upscale_models.some(n=>/^minimax_h3_latent_upscaler_3d_conv_v1_(?:bf|fp)16\.safetensors$/i.test(n));
  latent.disabled=installing;
  if(!visible)return;
  if(!catalog&&!loading)void scan();
  const m=s.telaMedia||{},items=m.items||[],enabled=items.filter(i=>!i.off);
  const has=k=>enabled.some(i=>i.role===k);
  const box=el("div","",{className:"tm-tools"}),rows=el("div","",{className:"tm-rows"});
  const mode=select("tmMode",[["reference","影音參考"],["swap","換角色"],["remake","影片改造"],["dub","原片補聲"],["canvas","局部重繪"],["control","動作控制"]],m.mode||"reference",value=>{
    modify(data=>{
     const prev=data.mode||"reference";
     const forMode=k=>["dub","canvas","control"].includes(k)?k:"video";
     const main=data.items.filter(i=>i.role===forMode(prev));
     // A raw clip and a control map are not interchangeable. Keep both rather than silently rebinding them.
     if(prev!=="control"&&value!=="control"&&main.length===1&&main[0].name.endsWith(".mp4")&&!data.items.some(i=>i.role===forMode(value)))main[0].role=forMode(value);
     data.mode=value;data.swap=value==="swap";
     if(value==="dub"||value==="control"||value==="canvas")data.sound="generate";
    });
  });
  box.append(mode);
  const kind=mode.value;
  const guidance=el("small",({
   swap:"開場站位不是人物追蹤。有遮擋時，除了填新演員特徵，先在上方提示詞寫明原本要換誰、保留誰，以及再露臉時的動作。帶稿會沿用片長、比例與原聲，不會覆蓋手改稿。",
   remake:"寫明要保留的動作與要改的風格。原片可能蓋過新畫風；只想借動作，可改用「動作控制」取輪廓。",
   dub:"保留原影片畫面，按畫面重新生成聲音。請使用與原片相同格數。",
   canvas:"白色遮罩區域重繪，黑色保留；不放遮罩則整張重繪。",
   control:"已有骨架、深度或輪廓的素材可直接加入；只有原片則用「從影片取輪廓」。都要選控制模型。",
   reference:"拖到相應按鈕或點選加入。素材可逐件停用、重新排序。"
  })[kind]);
  if(kind==="dub")box.append(picker("dub","＋ 原片"));
  else if(kind==="canvas")box.append(picker("canvas","＋ 底圖或影片"),picker("mask","＋ 遮罩"));
  else if(kind==="control")box.append(picker("control","＋ 控制圖或影片"),picker("control","從影片取輪廓",true));
  else box.append(picker("video",kind==="reference"?"＋ 參考影片":"＋ 原影片"),picker("audio","＋ 音訊"));
  if(kind==="reference"&&enabled.filter(i=>i.role==="video").length===1)box.append(picker("ref_mask","＋ 影片保留遮罩"));
  const opts=el("div","",{className:"tm-tools"});
  if(items.length){
   opts.append(label("使用素材",el("input","",{type:"checkbox",checked:!m.off,onchange:e=>set("off",!e.target.checked)})));
   if(!has("dub")&&(has("video")||has("audio")||(m.sound&&m.sound!=="generate"))){
    const choices=[["generate","參考後生成新聲音"],["forced","保留原聲"]];
    if(has("audio")||m.sound==="track")choices.push(["track","使用指定音訊"]);
    const sound=select("tmSound",choices,m.sound||"generate",v=>{
     if(kind!=="swap")return set("sound",v);
     // A generated script owns its sound section. Never replace a user's script.
     let next;
     try{next=updateCast(s,{sound:v},$("prompt").value)}
     catch {set("sound",v);notify("聲音設定已改，請在手寫稿中確認聲音說明。");return}
     change(()=>Object.assign(s,next));
    });
    if(kind==="swap"&&s.setup?.silent&&!has("audio")){
     sound.disabled=true;
     opts.append(el("small","本鏡靜音。取消「不生成聲音」後可選擇音源。"));
    }else opts.append(sound);
    if(has("audio"))opts.append(el("small",m.sound==="track"?"以指定音訊作成片聲軌。":"參考節奏不保證對拍；要精準沿用一段音訊，請選「使用指定音訊」。"));
   }
  }
  const number=(text,key,value,min,max,step)=>opts.append(label(text,el("input","",{id:"tm_"+key,type:"number",min,max,step,value:m[key]??value,onchange:e=>{
    const v=e.target.valueAsNumber;
    if(Number.isFinite(v)&&v>=min&&v<=max&&(step!==1||Number.isInteger(v)))set(key,v);else {notify(text+" 超出範圍");paint(shot())}
  }})));
  if(has("ref_mask")&&!m.off){
   const tokens=s.setup?.tune?.extra?.find(k=>k.flag==="--ref-tokens"&&!k.off)?.value||"full";
   const one=enabled.filter(i=>i.role==="video").length===1;
   opts.append(el("small",!one?"保留遮罩只用於一段參考影片，不適用靜止圖。可停用遮罩以沿用原稿。":
    tokens==="full"?"請啟用參考精簡，遮罩才有作用。要改影片局部，請改用「局部重繪」。":"白色區域保留參考影片的細節；不是重繪區域。"));
   if(tokens==="full"&&!has("control")&&one){
    const prune=btn("影片精簡 · PCRG 0.25",()=>{
     if(shot()!==s||locked(s))return;
     const field=$("tm-ref-tokens");
     if(!field||![...field.options].some(o=>o.value==="pcrg:0.25"))return notify("此版本無法使用 PCRG，請檢查 Tela 參數。");
     field.value="pcrg:0.25";field.dispatchEvent(new Event("change",{bubbles:true}));
    });
    prune.id="tmMaskPrune";opts.append(prune);
   }
  }
  if(has("canvas"))number("重繪幅度","denoise",.65,.001,1,.01);
  const videos=enabled.filter(i=>i.role==="video");
  const base=kind==="canvas"?enabled.find(i=>i.role==="canvas"&&i.name.endsWith(".mp4")):
    kind==="reference"&&videos.length===1?videos[0]:null;
  if(base){
   const role=kind==="canvas"?"mask":"ref_mask";
   const group=el("details","",{className:"tm-key"}),tool=el("div","",{className:"tm-tools"});
   const last=items.find(i=>i.role===role)?.label?.match(/^取色 (#[0-9a-f]{6}) · (\d+)%$/i);
   const rgb=el("input","",{id:"tmKeyRGB",type:"color",value:last?.[1]||"#c60707"});
   const range=el("input","",{id:"tmKeyRange",type:"number",min:1,max:40,step:1,value:last?.[2]||14});
   const make=btn("製作取色遮罩",async()=>{
    if(busy)return notify("請等目前的素材處理結束");
    make.disabled=true;
    try{await colorMask(base,rgb.value,range.valueAsNumber,role)}finally{make.disabled=false}
   });
   make.id="tmKeyBuild";
   tool.append(label("顏色",rgb),label("範圍 %",range),make);
   group.append(el("summary",role==="mask"?"從底片取色做動態遮罩":"從參考影片取色做保留遮罩"),tool,el("small","每格尋找接近的顏色，適合顏色鮮明的衣物。範圍越大選到越多，同色背景也會被選到。"));
   opts.append(group);
  }
  if(has("mask")){
   number("羽化 px","feather",0,0,256,1);number("擴張 px","expand",0,0,256,1);
   for(const [key,name] of [["invert","反轉遮罩"],["facefix","集中修臉"]])opts.append(label(name,el("input","",{type:"checkbox",id:"tm_"+key,checked:!!m[key],onchange:e=>set(key,e.target.checked)})));
  }
  if(has("control")||kind==="control"){
   const files=catalog?.model_patches||[];
   if(enabled.some(i=>i.role==="control"&&!i.name.endsWith(".mp4")))
    opts.append(el("small","單張輪廓會重複至片尾；要保留位移，請選與成片同長的控制影片。"));
   const why=controlProblem(s.setup?.model||$("telaModel").dataset.stationModel,s.setup?.tune?.quant||"",$("telaModel").dataset.precision);
   if(catalog?.model_patches&&!files.length){
    const get=btn("安裝選配 ControlNet · 2.30 GB",()=>install("control"));
    get.disabled=installing||!!why;opts.append(get);
   }
   if(why&&(has("control")||kind==="control")) {
    opts.append(el("small",why,{className:"tm-alert"}));
    const model=$("telaModel"),raw=[...model.options].filter(o=>!o.disabled&&/bf16|fp16|fp32/i.test(o.value)&&!/int4|w4a|nvfp4/i.test(o.value));
    if(raw.length===1 && !/這台沒有/.test(raw[0].textContent)) {
     const pick=btn("改用原重 · INT8 載入",()=>{
      if(shot()!==s || locked(s))return;
      model.value=raw[0].value;model.dispatchEvent(new Event("change",{bubbles:true}));
      $("tuneQuant").value="int8";$("tuneQuant").dispatchEvent(new Event("change",{bubbles:true}));
     });
     pick.title=raw[0].value;pick.id="tmControlInt8";opts.append(pick);
    }
   }
   opts.append(select("tmControl",[["",files.length?"選擇 H3 ControlNet":"缺少 H3 控制模型"],...files.map(n=>[n,n])],m.controlnet||"",v=>set("controlnet",v)));
   number("控制強度","strength",1,0,3,.05);number("起點","from",0,0,1,.05);number("終點","until",1,0,1,.05);
  }
  let video=0,sound=0;
  items.forEach((i,index)=>{
   const row=el("div","",{className:"tm-row"});
   const tag=i.off||m.off?"":i.role==="video"?"<Video "+(++video)+">":i.role==="audio"&&m.sound!=="track"?"<Audio "+(++sound)+">":"";
   const toggle=el("input","",{type:"checkbox",checked:!i.off,onchange:e=>modify(data=>data.items[index].off=!e.target.checked)});
   toggle.setAttribute("aria-label","使用 "+(i.label||i.name));
   row.append(toggle);
   if(tag)row.append(el("code",tag));
   row.append(el("span",mediaRoles[i.role][0]+" · "+(i.label||i.name)+(i.secs?" · "+i.secs.toFixed(2)+"s":"")));
   if(["control","mask","canvas","ref_mask","video","dub"].includes(i.role)&&!i.off&&/^h3_[a-f0-9]+(?:_full|_t[0-9]+)?\.(mp4|png|jpe?g|webp)$/.test(i.name)){
    const preview=btn("預覽",()=>{
     const old=row.querySelector(".tm-play");
     if(old){old.remove();preview.textContent="預覽";return;}
     const src="/input/"+encodeURIComponent(i.name);
     const view=i.name.endsWith(".mp4")?el("video","",{controls:true,muted:true,playsInline:true,src}):el("img","",{alt:mediaRoles[i.role][0],src});
     view.className="tm-play";row.append(view);preview.textContent="收起";
    });
    preview.dataset.tmPreview=i.role;row.append(preview);
   }
   if(i.name.endsWith(".mp4")&&i.secs>0){
    row.append(btn("沿用片長",()=>{
     const frames=$("totalFrames");if(frames.disabled)return notify("本鏡片長已鎖定");
     try { frames.value=sourceFrames(i);frames.dispatchEvent(new Event("change",{bubbles:true})); }catch(e){notify(e.message)}
    }));
   }
   if(index>0)row.append(btn("上移",()=>modify(data=>data.items.splice(index-1,0,...data.items.splice(index,1)))));
   row.append(btn("移除",()=>modify(data=>{data.items.splice(index,1);if(!data.items.length)data.sound="generate"})));
   rows.append(row);
  });
  // Clicking an action while typing normally blurs the field and rebuilds
  // this panel before the click arrives. Read the live form in that same action.
  const scriptAction=(text,fn)=>{
   const b=btn(text,fn);
   b.onmousedown=e=>{
    if(e.button===0 && ["tmLook","prompt"].includes(document.activeElement?.id))e.preventDefault();
   };
   return b;
  };
  const activeDraft=()=>{
   const t=$("prompt").value,look=$("tmLook");
   if(kind!=="swap" || !look || look.value.trim()===(m.castLook||""))return {...s,prompt:t};
   return {...s,...updateCast(s,{castLook:look.value.trim()},t)};
  };
  if(kind==="swap"){
   const origin=enabled.find(i=>i.role==="video");
   // Imported projects deliberately park engine flags. Explain the effect without
   // enabling an imported option or changing an existing shot.
   const remake=(s.setup?.tune?.extra||[]).filter(x=>x.flag==="--remake");
   if(remake.some(x=>x.off&&x.value==="on") && !remake.some(x=>!x.off)){
    opts.append(el("small","這鏡的 Viggle 改造參數已停用。"+(locked(s)?"要沿用，先按「複製此版重拍」，再":"要沿用，請")+"在「引導、快取與輸出」把 Viggle 改造設為 on。",{id:"tmRemakeHeld",className:"tm-alert"}));
   }
   const changes=(patch,control,previous)=>{
    if(s!==shot()||locked(s))return;
    try{
     const text=$("prompt").value,next=updateCast(s,patch,text);
     change(()=>Object.assign(s,next));
     if(next.prompt!==text)notify("換角稿已更新，請檢查原本短句中的站位和外貌是否一致。");
    }catch(e){control.value=previous;notify(e.message)}
   };
   const side=["left","middle","right"].includes(m.opening)?m.opening:"lead";
   const opening=select("tmOpening",[["lead","原片主角"],["left","開場左側"],["middle","開場中央"],["right","開場右側"]],
    side,v=>changes({opening:v},opening,side));
   opening.disabled=locked(s);
   box.append(label("換掉誰　",opening));
   const appearance=el("input","",{id:"tmLook",type:"text",maxLength:500,disabled:locked(s),value:m.castLook||"",
    placeholder:"選填 · 描述照片裡的臉、髮型與衣著，幫助遮擋後辨認"});
   appearance.onchange=()=>changes({castLook:appearance.value.trim()},appearance,m.castLook||"");
   const lookRow=label("新演員特徵",appearance);
   lookRow.className="tm-look";box.append(lookRow);
   const whole=scriptAction("帶入整段換角稿",()=>{
    if(s!==shot()||locked(s))return;
    try{
     const input=activeDraft();
     const next=wholeSwap(input,input.prompt);
     change(()=>{
       if(s.length!==next.length)resizeShot(s,next.length);
       s.setup=next.setup;
       s.telaMedia=next.telaMedia;
       s.prompt=next.prompt;
     });
     if(s===shot()&&s.prompt===next.prompt)
       notify("已帶入 "+s.length+" 格・"+next.setup.size+"・"+(next.setup.silent?"靜音":"原聲")+"。請核對原片中的人與新演員，再拍攝。");
    }catch(e){notify(e.message)}
   });
   whole.id="tmWhole";
   whole.disabled=locked(s)||!origin||m.off===true;
   whole.title="沿用原片格數和比例，保留原聲（原片無聲或本鏡靜音則不生聲音），把現有短句放進換角稿。不會直接開拍。";
   box.append(whole);
   if(origin&&!m.off){
    try{
     const count=sourceFrames(origin);
     if(count!==s.length)opts.append(el("small","原片 "+count+" 格，本鏡 "+s.length+" 格。要從頭換到尾，請帶入整段或沿用片長。",{className:"tm-alert"}));
    }catch(e){opts.append(el("small",e.message))}
   }
  }
  if(kind==="swap"||kind==="remake"){
    box.append(scriptAction("插入提示骨架",()=>{
      if(s!==shot()||locked(s))return;
      const t=$("prompt");
      try {
       const input=activeDraft(),prompt=mediaScript(input,input.prompt);
       change(()=>{s.prompt=prompt;s.telaMedia=input.telaMedia});
       t.focus();
       notify("已保留原稿，請確認換的是誰、要改的風格和聲音，再檢查拍攝單。");
      } catch(e){notify(e.message);t.focus()}
    }));
  }
  panel.replaceChildren(box,guidance,rows,opts);
  if(items.length)panel.append(el("small","使用影音或遮罩時採單次載入。切換用途不會清掉其他素材，請停用不需要的項目。"));
 }
 return {paint,assets:()=>catalog||{}};
}

// Each shortcut edits the same extra flag as the generic editor. No extra hidden defaults.
export function paintTelaKnobs(list,assets,write,flags) {
 const root=$("telaKnobs");
 const rows=[
  ["Viggle 改造 · 一片＋角色","remake",["on","off"]],
  ["參考快取","ref-cache",["auto","dna","dna:3"]],
  ["參考精簡（PCRG 限影片）","ref-tokens",["full","pcrg","pcrg:0.25","codec"]],
  ["採樣步快取","step-cache",["reuse","tea","taylor","reuse+tea","reuse+taylor","liteca"]],
  ["引導方式 · CFG > 1","guidance",["linear","zero-star","apg","tcfg"]],
  ["跳層引導 · 層號","slg",["7","8","9"]],
  ["釘幀退出門檻","keyframe-until",["0.1","0.3","0.5","0.7","0.9"]],
  ["接續雜訊","prefix-noise-aug",["0.025","0.05","0.1","0.2"]],
  ["視訊編碼","video-codec",["auto","libx264","h264_nvenc"]],
  ["像素格式","pix-fmt",["yuv420p","yuv444p"]],
  ["顯存分塊","qkv-chunk",["2048","4096","8192"]],
  ["記憶體預算","ram-budget",["8gb","12gb","16gb","24gb"]],
  ["CUDA 圖","cuda-graph",["auto","on","off"]],
  ["固定角色 · RefMod","refmod",assets.refmods||[]],
  ["風格向量","dial",assets.dials||[]],
  ["潛空間放大","latent-upscaler",(assets.latent_upscale_models||[]).filter(n=>/h3/i.test(n)).map(n=>n+":denoise=0.3:x2")],
  ["成片放大","upscaler",(assets.upscale_models||[]).filter(n=>/relayvsr|seedvr2/i.test(n))],
 ];
 const nodes=[];
 for(const [text,name,values] of rows){
  const flag="--"+name;
  if(flags.length&&!flags.includes(flag))continue;
  const active=list.find(x=>x.flag===flag&&!x.off);
  const choices=[...values];
  if(name==="refmod" && active){
   const [file,amount="1",copies,...rest]=active.value.split(":");
   if(file && values.includes(file) && !rest.length && Number.isFinite(+amount) && copies===undefined){
    const strength=el("input","",{id:"tmRefStrength",type:"number",min:0,max:1,step:0.05,value:amount});
    strength.onchange=()=>{
     const x=strength.valueAsNumber;
     if(!Number.isFinite(x)||x<0||x>1){strength.value=amount;return}
     write(list.map(item=>item===active?{...item,value:file+(x===1?"":":"+x)}:item));
    };
    const sel=select("tm-refmod",[["","不使用"],...choices.map(v=>[v,v])],file,v=>{
     const next=list.filter(x=>x.flag!==flag||x.off);
     if(v)next.push({flag,value:v});write(next);
    });
    nodes.push(label(text,sel),label("角色強度",strength));continue;
   }
  }
  if(active&&!choices.includes(active.value))choices.push(active.value);
  if(!values.length&&!active)continue;
  const s=select("tm-"+name,[["","依引擎預設"],...choices.map(v=>[v,v])],active?.value||"",v=>{
   const rest=list.filter(x=>x.flag!==flag||x.off);
   if(v)rest.push({flag,value:v});
   write(rest);
  });
  s.title=flag;nodes.push(label(text,s));
 }
 root.replaceChildren(...nodes,el("small","調整會同步到「自訂 Tela 參數」。未安裝的選配模型不列出；進階值可在下方修改。"));
}
