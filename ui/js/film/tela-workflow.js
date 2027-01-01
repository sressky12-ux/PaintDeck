// Built-in shot plans ship with the UI, not in a local user's saved presets.
// They only affect a pending shot. Media, identity, seed, and the selected model stay put.
import { activePoses, checkPoses, poseLimit } from "./poses.js";
import { settings, storedSetup, telaFrames } from "./recipe.js";
import { checkBeats } from "./beats.js";
import { motionCount } from "./continuity.js";
import { mediaScript, swapDirection } from "./tela-media.js";

// Only render recognized numbers and states; imported projects can contain arbitrary text.
export function receipt(t) {
  if(!t)return "";
  const items=[];
  if(Number.isFinite(t.ms)&&t.ms>0)items.push("耗時 "+(t.ms/1000).toFixed(1)+" 秒");
  if(t.kind==="service_started")items.push("新啟動常駐服務");
  if(t.kind==="service_reused")items.push("沿用常駐服務");
  if(t.kind==="single")items.push("單次載入");
  if(Number.isFinite(t.peak_gib)&&t.peak_gib>0)items.push("顯存峰值 "+t.peak_gib.toFixed(2)+" GiB");
  if(Number.isFinite(t.dit_sec)&&t.dit_sec>0)items.push("去噪 "+t.dit_sec.toFixed(1)+" 秒");
  if(t.dense_fallback===true)items.push("引擎略過 Spark，改用完整注意力");
  if(t.spectral_step===true)items.push("已執行 Spectral");
  if(t.pcrg===true)items.push("已執行 PCRG");
  if(Number.isSafeInteger(t.held_last)&&t.held_last>0&&t.held_last<144000)items.push("控制片不足，重複末格 "+t.held_last+" 格");
  return items.join(" · ");
}


// Pending shot only. Retain the budget, sampler, personal presets and draft direction.
// A source with long audio can have a container duration longer than the actual picture.
export function sourceFrames(clip) {
  const n=Number.isSafeInteger(clip?.frames)&&clip.frames>0 ? clip.frames :
    Number.isFinite(clip?.secs) ? Math.round(clip.secs*24) : 0;
  if(!(n>0))throw Error("讀不到原片格數，請重新選取影片");
  telaFrames(n,false);
  return n;
}

export function wholeSwap(s, direction = "") {
  const cfg=settings(s), media=s.telaMedia;
  if (cfg.engine!=="tela" || s.asset || s.retakeWindow || media?.mode!=="swap" || media.off)
    throw Error("請先選一個待拍的 Tela 換角鏡頭");
  const active=media.items.filter(i=>!i.off);
  if (active.length!==1 || active[0].role!=="video")
    throw Error("整段換角只沿用一支原片，請先停用其他影音。另配音可用「插入提示骨架」。");
  if (s.motion || s.link || s.beats?.length || activePoses(s.poses||[]).length)
    throw Error("這一鏡有接續、編排或釘格；請另開未接續的鏡頭，或手動設定格數");
  const clip=active[0], length=sourceFrames(clip);
  if (clip.w>0 && clip.h>0) cfg.size=fitFrame(cfg.size,clip.w,clip.h);
  if (typeof clip.hasSound!=="boolean") throw Error("無法確認原聲，請重新選取原片");
  const sound=clip.hasSound===true && !cfg.silent ? "forced" : "generate";
  if (clip.hasSound===false) cfg.silent=true;
  const setup=storedSetup(cfg),telaMedia={...media,sound};
  const prompt=mediaScript({...s,setup,telaMedia},swapDirection(s,direction));
  return {length,setup,telaMedia,prompt};
}

export const shotPlans = [
  { id:"insert", name:"腳步／單次撞擊", length:39, note:"一個動作就收，適合腳步、擋拳或切入特寫。" },
  { id:"close", name:"反應近景", length:56, note:"留給一次閃避和反擊，動作從首幀直接接著走。" },
  { id:"exchange", name:"雙人攻防", length:73, note:"放雙人全身首幀。要鎖打點，再把接觸姿勢放進中間幀。" },
  { id:"follow", name:"連招／跟拍", length:107, note:"保留轉身和落地空間；連續動作先試只給首幀。" },
  { id:"long", name:"長鏡頭分窗", length:175, window:{frames:107,overlap:39,blend:"warmup:4:22",rope:"local"}, note:"兩窗重疊 39 格。可用分時編排指定動作、鏡頭和現場聲。" },
];

// Nearest 32-pixel size at about the same pixel budget. Never changes aspect without a click.
export function fitFrame(size,width,height) {
  if(!Number.isFinite(width)||!Number.isFinite(height)||width<=0||height<=0)throw Error("無法讀取素材尺寸");
  const [w,h]=size.split("x").map(Number);
  const k=Math.sqrt(w*h/(width*height));
  const snap=x=>Math.min(8192,Math.max(128,Math.round(x*k/32)*32));
  return snap(width)+"x"+snap(height);
}
export function middleFrame(s, fraction=.5) {
  const taken = new Set(activePoses(s.poses || []).map(x=>x.at));
  const n = s.length, mid = Math.round((n-1) * fraction);
  if ((s.poses || []).length >= poseLimit) return null;
  for (let offset = 0; offset < n; offset++) {
    for (const i of [mid+offset, mid-offset])
      if (i>0 && i<n-1 && !taken.has(i)) return i;
  }
  return null;
}

export function editPin(s, index, entry) {
  if (s.asset || s.retakeWindow || settings(s).engine !== "tela") throw Error("請先選待拍的 Tela 鏡頭");
  const list = [...(s.poses||[])];
  if (!Number.isInteger(index) || index<0 || index>list.length) throw Error("找不到姿勢圖");
  if (entry && (!Number.isInteger(entry.at) || entry.at<1 || entry.at>=s.length-1))
    throw Error("中間幀要在首尾之間；首格為第 0 格");
  if (entry) list[index] = entry;
  else list.splice(index,1);
  checkPoses(list,s.length);
  if (list.length) s.poses = list; else delete s.poses;
}

function localUpscaler(assets) {
  return assets?.latent_upscale_models?.find(x=>/^minimax_h3_latent_upscaler_3d_conv_v1_(?:bf|fp)16\.safetensors$/i.test(x));
}
function outputPass(s,cfg,spec,pass,assets) {
  if(!pass)return;
  const budget={draft:[640,352],base:[960,544],native:[1280,704],double:[640,352]}[pass];
  if(!budget)throw Error("未選擇可用的出片方式");
  if(cfg.tune.extra.some(x=>!x.off&&["--latent-upscaler","--upscaler"].includes(x.flag)))
    throw Error("本鏡已有放大設定，請先關閉，或選保留目前尺寸");
  const [w,h]=cfg.size.split("x").map(Number);
  const standard=Math.abs(Math.max(w,h)/Math.min(w,h)-16/9)<.06;
  cfg.size=standard?(w>h?budget:[budget[1],budget[0]]).join("x"):fitFrame(budget.join("x"),w,h);
  if(pass==="double"){
    const model=localUpscaler(assets);
    if(!model)throw Error("這台電腦尚未安裝 H3 潛空間放大模型");
    if(spec.window||s.motion||(s.telaMedia&&!s.telaMedia.off&&s.telaMedia.items?.some(i=>!i.off&&["dub","canvas","control"].includes(i.role))))
      throw Error("預演精修適用單窗新鏡；這一鏡建議先拍再用成片驗收放大");
    if(cfg.tune.spectral&&cfg.tune.spectral!=="off")throw Error("預演精修請先關閉 Spectral 或勾選下方的取樣設定");
    cfg.tune.extra=[...cfg.tune.extra,{flag:"--latent-upscaler",value:model+":denoise=0.3:x2"}];
  }
}
export function shotPlan(s, id, applySettings = false, pass="", assets={}) {
  const spec = shotPlans.find(x=>x.id===id);
  const cfg = settings(s);
  if (!spec || s.asset || s.retakeWindow || cfg.engine !== "tela") throw Error("只能套用到待拍的 Tela 鏡頭");
  const length = s.motion ? spec.length-motionCount : spec.length;
  telaFrames(length,s.motion);
  // Never silently displace a user's timing cues or convert a middle pose to a last frame.
  if ((s.poses||[]).some(p=>p.at!=null && (p.at>=length || (p.at===length-1 && s.last && !p.off))))
    throw Error("這會截掉或重疊姿勢圖，請先在姿勢時間軸調整位置");
  checkBeats({...s,length});
  if (s.telaMedia && !s.telaMedia.off && s.telaMedia.items?.some(i=>!i.off && i.role==="dub"))
    throw Error("補聲請在原片旁按「沿用片長」");
  if (spec.window) {
    if (s.telaMedia && !s.telaMedia.off && s.telaMedia.items?.some(i=>!i.off && i.role==="control"))
      throw Error("動作控制不支援分窗");
    if (cfg.tune.extra.some(x=>!x.off && ["--step-cache","--ref-cache","--keyframe-until","--latent-upscaler"].includes(x.flag)))
      throw Error("請先關閉快取、釘幀退出或放大，再套用分窗");
    if (!applySettings && (cfg.tune.cfg>1 || cfg.tune.spectral || !["lcm","euler","euler_ancestral","piflow","res_2s"].includes(cfg.tune.sampler)))
      throw Error("分窗設定不相容，請改取樣或勾選下方的取樣設定");
  }
  if (applySettings) {
    if (cfg.tune.extra.some(x=>!x.off && ["--guidance","--step-cache","--knots","--slg"].includes(x.flag)))
      throw Error("沿用取樣前，請先確認自訂引導、取樣時程與快取，或取消勾選");
    cfg.steps=8; cfg.spark=true;
    Object.assign(cfg.tune,{sampler:"lcm",shift:"12/2",cfg:1,spectral:"",spectral_pins:false});
  }
  if (spec.window) cfg.tune.window={...spec.window};
  outputPass(s,cfg,spec,pass,assets);
  return {length,setup:storedSetup(cfg)};
}

const $ = id=>document.getElementById(id);
const button = (text,onclick)=>Object.assign(document.createElement("button"),{type:"button",textContent:text,onclick});
export function mountShotTools({shot,change,resizeShot,notify,locked,upload,assets=()=>({})}) {
  const pass=$("flowPass"),pick=$("shotFlow"),action=$("applyFlow"),sampling=$("flowSampling"),desc=$("flowHelp");
  for (const spec of shotPlans) pick.append(new Option(spec.name+" · "+spec.length+" f",spec.id));
  function explain() {
    const s=shot(),spec=shotPlans.find(x=>x.id===pick.value);
    action.disabled=true;
    pass.querySelector("option[value=double]").hidden=!localUpscaler(assets());
    if (!spec || settings(s).engine!=="tela") { desc.textContent=""; return; }
    let text=spec.note;
    try {
      const {length,setup}=shotPlan(s,spec.id,sampling.checked,pass.value,assets());
      text="成片 "+length+" 格 · "+(length/24).toFixed(2)+" 秒"+(s.motion?"（另有 22 格接續）":"")+"。"+text;
      if(pass.value)text=setup.size.replace("x","×")+(pass.value==="double"?" → "+setup.size.split("x").map(n=>2*n).join("×"):"")+" · "+text;
      if(!s.motion&&(length===39||length===73))text+=" 踢擋可試第 "+(length===39?17:32)+" 格放接觸圖。";
      action.disabled=locked(s);
    } catch(e) { text=e.message; }
    desc.textContent=text;
  }
  pick.onchange=pass.onchange=sampling.onchange=explain;
  $("telaAssist").addEventListener("tela-catalog",explain);
  action.onclick=()=>{
    const s=shot();
    try {
      const {length,setup}=shotPlan(s,pick.value,sampling.checked,pass.value,assets());
      pass.value="";
      change(()=>{ if(s.length!==length) resizeShot(s,length);s.setup=setup; });
    } catch(e) { notify(e.message); }
  };
  const root=$("telaAnchors");
  function offerAspect(s, group) {
    const clip=s.telaMedia && !s.telaMedia.off && s.telaMedia.items?.find(i=>!i.off && ["video","dub","canvas","control"].includes(i.role) && i.w && i.h);
    const first=s.first || s.last;
    if(!first&&!clip)return;
    const apply=(width,height)=>{
      if(s!==shot()||locked(s)||!root.contains(group)||!(width>0&&height>0))return;
      const source=first?(s.first?"首幀":"尾幀"):"原片";
      const cfg=settings(s),next=fitFrame(cfg.size,width,height);
      if(next===cfg.size)return;
      const btn=button("依"+source+"比例 · "+next,()=>{
        if(s!==shot() || locked(s) || settings(s).engine!=="tela")return;
        change(()=>s.setup=storedSetup({...settings(s),size:next}));
      });
      btn.id="tfAspect";
      btn.title="目前為 "+cfg.size+"。維持約略像素總量，寬高對齊 32。";
      const [w,h]=cfg.size.split("x").map(Number);
      if((width-height)*(w-h)<0){
        const tip=document.createElement("small");tip.className="tf-aspect";
        tip.textContent=source+"和影片方向不同，人物可能被裁切。";group.append(tip);
      }
      group.append(btn);
    };
    if(first){
      const image=new Image();
      image.onload=()=>apply(image.naturalWidth,image.naturalHeight);
      image.src="/input/"+encodeURIComponent(first);
    } else apply(clip.w,clip.h);
  }
  let busy=false;
  function paint(s){
    explain();
    root.hidden=settings(s).engine!=="tela" || locked(s) || s.length<3;
    if(root.hidden){root.replaceChildren();return;}
    const pins=(s.poses||[]).map((item,index)=>({item,index})).filter(x=>!x.item.off && x.item.at>0 && x.item.at<s.length-1).sort((a,b)=>a.item.at-b.item.at);
    const next=middleFrame(s),group=document.createElement("div");
    group.className="tf-markers";
    const render=(item,index)=>{
      const row=document.createElement("div");
      row.className="tf-pin";
      const label=document.createElement("label");
      label.textContent="第";
      const field=Object.assign(document.createElement("input"),{type:"number",min:1,max:s.length-2,step:1,value:item?.at??next});
      field.setAttribute("aria-label",item?"調整中間幀格號":"新增中間幀格號");
      label.append(field," 格");
      const stamp=document.createElement("small");
      const timing=()=>stamp.textContent=Number.isInteger(field.valueAsNumber)?(field.valueAsNumber/24).toFixed(2)+" s":"";
      field.oninput=timing;timing();
      if(item){
        const image=Object.assign(document.createElement("img"),{alt:"中間幀 "+item.at,src:"/input/"+encodeURIComponent(item.file)});
        const update=(entry)=>{
          if(s!==shot() || s.poses?.[index]!==item)return notify("鏡頭已改變，請重新選取");
          try{
            const draft={...s};editPin(draft,index,entry);
            change(()=>{if(draft.poses)s.poses=draft.poses;else delete s.poses});
          }catch(e){paint(s);notify(e.message)}
        };
        field.onchange=()=>update({...item,at:field.valueAsNumber});
        const drop=button("移除",()=>update(null));drop.setAttribute("aria-label","移除第 "+item.at+" 格姿勢");
        row.append(image,label,stamp,drop);
      }else{
        const pic=Object.assign(document.createElement("input"),{type:"file",accept:".png,.jpg,.jpeg,.webp",hidden:true});
        const add=button("＋ 中間幀",()=>pic.click());add.id="tfAdd";add.disabled=busy;
        const send=async file=>{
          const at=field.valueAsNumber;
          if(!file||busy)return;
          const length=s.length;
          if(!Number.isInteger(at)||at<1||at>=length-1)return notify("請在第 1 到 "+(length-2)+" 格之間選擇位置");
          if(pins.some(x=>x.item.at===at))return notify("第 "+at+" 格已有姿勢圖");
          try{
            add.disabled=busy=true;
            const [name]=await upload([file]);
            if(s!==shot()||s.length!==length||locked(s))throw Error("鏡頭已變更，沒有加入中間幀");
            const draft={...s};editPin(draft,s.poses?.length||0,{file:name,at});
            change(()=>s.poses=draft.poses);
          }catch(e){notify(e.message)}
          finally{busy=false;paint(shot())}
        };
        pic.onchange=()=>void send(pic.files[0]);
        add.ondragover=e=>e.preventDefault();
        add.ondrop=e=>{e.preventDefault();void send(e.dataTransfer.files[0])};
        row.append(add,label,stamp,pic);
      }
      group.append(row);
    };
    for(const {item,index} of pins.slice(0,4))render(item,index);
    if(next!=null)render();
    if(pins.length>4)group.append(button("全部 "+pins.length+" 張",()=>$("poseOpen").click()));
    root.replaceChildren(group);
    offerAspect(s,group);
  }
  return {paint};
}
