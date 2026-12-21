import {el,api,toast,store,galleryThumbUrl} from "./util.js";
const line=(...nodes)=>el("div",{style:"display:flex;flex-wrap:wrap;gap:6px;align-items:center;margin:6px 0"},...nodes);
const btn=(name,click)=>el("button",{type:"button",class:"akey sm",onclick:click},name);
const note=t=>el("div",{class:"muted sm",style:"line-height:1.6;overflow-wrap:anywhere"},t);
export function inferRoles(items){
 const outfits=items.filter(x=>x.role==="outfit"),scenes=items.filter(x=>x.role==="scene");
 const people=items.filter(x=>["base","person",undefined].includes(x.role));
 if(outfits.length>1||scenes.length>1||!people.length)return null;
 if(people.length===items.length&&items.length<=3)return {mode:items.length===1?"identity":"angles",items};
 if(people.length!==1)return null;
 const extras=items.filter(x=>x.role==="object");
 const sorted=[...people,...scenes,...outfits,...extras];
 if(sorted.length!==items.length||sorted.length>6||extras.length&&!(outfits.length&&scenes.length))return null;
 return {mode:scenes.length?(outfits.length?"compose":"scene"):"outfit",items:sorted};
}
export const sequences={
  expression:["a relaxed neutral expression","a closed-mouth smile","a surprised expression with raised eyebrows","a determined gaze","a thoughtful expression","a broad joyful smile","a worried expression","an amused sideways glance"],
  wardrobe:["a navy tailored suit","an ivory knitted sweater","a green field jacket","a denim jumpsuit","a black evening outfit","an orange raincoat","a burgundy velvet jacket","a white linen shirt"],
  views:["front view, plain background, neutral expression","left profile portrait, even lighting","right profile portrait, even lighting","rear view showing the hair silhouette","three-quarter portrait from the left","three-quarter portrait from the right","full-length standing view, shoes on the ground","a seated portrait, natural expression"],
  style:["a realistic editorial photograph","a cel-shaded Japanese anime illustration","a watercolor painting","a graphic ink illustration"],
};
export function variations(q,count){
 const list=sequences[q.krea_reference?.sequence];
 if(!Array.isArray(list))return null;
 return Array.from({length:count},(_,i)=>({...q,prompt:q.prompt.trimEnd()+"\n"+list[i%list.length]+".",
   seed:q.seed==null||q.seed<0?q.seed:q.seed+i,
   wf_overrides:{...q.wf_overrides,...(q.wf_overrides?.["44.ticket"]?{"44.ticket":crypto.randomUUID().replaceAll("-","")}:{})}}));
}
export const defaults={retry:false,sequence:"off",autoFace:false,cutout:false,curve:"steady",review:false,repair:false,threshold:55,anglePower:.75};
export function config(values={}){
 const result={...defaults};
 if(Object.hasOwn(sequences,values.sequence))result.sequence=values.sequence;
 for(const key of ["autoFace","cutout","review","repair","retry"])result[key]=values[key]===true;
 if(["steady","free","balanced"].includes(values.curve))result.curve=values.curve;
 if([40,55,70,85].includes(values.threshold))result.threshold=values.threshold;
 if([.5,.75,1].includes(values.anglePower))result.anglePower=values.anglePower;
 if(result.repair||result.retry)result.review=true;
 return result;
}
export function rememberTop(run){
 const winner=best(run.rows);
 if(!run.asset||!winner)return;
 const key=profileKey(run.asset,run.model)+".best";
 const old=store.get(key,null);
 if(!old||old.score<winner.report.score)store.set(key,{score:winner.report.score,profile:run.prefs});
}
const profileKey=(id,model)=>"portrait.v1."+id+"."+model;
export function profile(o){
 return {...config(o),sequence:"off",retry:false,power:o.power,px:o.px,blend:o.blend};
}
export async function savePerson(name,look,images,settings,model){
 if(!name.trim()||!images.length)throw Error("需要角色名稱和一張人物圖");
 let asset=await api("/api/lib",{json:{kind:"char",name:name.trim(),folder:"角色參考",data:{look_en:look.trim()}}});
 if(!asset?.id)throw Error("沒有收到新角色編號");
 try{
  for(const ref of images)asset=await api("/api/assets/"+asset.id+"/file",{json:{input:ref.name,role:"person"}});
 }catch(e){throw Error("角色已建立，圖片未全部存入，請到資產庫確認。"+e.message)}
 store.set(profileKey(asset.id,model),profile(settings));
 return asset;
}
export async function readPerson(it,model){
 const cards=(it.data?.images||[]).filter(x=>x.file).slice(0,3);
 if(!cards.length)throw Error("此角色沒有圖片");
 const images=await Promise.all(cards.map(x=>api("/api/assets/"+it.id+"/to_input",{json:{file:x.file}})));
 return {images:images.map(x=>({...x,role:"person"})),prefs:store.get(profileKey(it.id,model),null)};
}
function library(ctx){
 const m=el("dialog",{style:"background:var(--a-panel,#302b25);color:var(--a-ink,#eee);border:1px solid #92785a;border-radius:12px;width:min(580px,94vw);max-height:85dvh;margin:auto;padding:16px"});
 const list=el("div"),search=el("input",{placeholder:"找角色或資料夾",type:"search"});
 const name=el("input",{placeholder:"新角色名稱",maxlength:80});
 const look=el("input",{placeholder:"外觀描述（選填）",maxlength:500});
 const images=ctx.refs().slice(0,ctx.settings.mode==="angles"?3:1);
 const feedback=note("讀取中…");
 const add=btn("另存角色",async()=>{
   add.disabled=true;
   try{
    const item=await savePerson(name.value,look.value,images,ctx.settings,ctx.model);
    feedback.textContent="已存入資產庫 · "+item.name;name.value="";look.value="";await load();
   }catch(e){feedback.textContent=e.message}finally{add.disabled=false}
 });
 let all=[];
 function show(){
  const term=search.value.trim().toLowerCase();
  list.replaceChildren();
  const rows=all.filter(it=>(it.name+" "+it.folder).toLowerCase().includes(term));
  feedback.textContent=rows.length+" 個有圖片的角色。載入會替換本次人物圖。";
  for(const it of rows.slice(0,80)){
    const choose=btn("載入",async()=>{
      choose.disabled=true;
      try{
       const {images,prefs}=await readPerson(it,ctx.model);
       if(!m.open)return;
       ctx.restore(images,prefs,it.id);m.close();
      }catch(e){feedback.textContent=e.message;choose.disabled=false}
    });
    const remember=btn("記住設定",()=>{
      store.set(profileKey(it.id,ctx.model),profile(ctx.settings));feedback.textContent="已記住「"+it.name+"」在此底模的參數";
    });
    const bestSaved=store.get(profileKey(it.id,ctx.model)+".best",null);
    const reuse=bestSaved?btn("用最高分 "+bestSaved.score,async()=>{
      try{const {images}=await readPerson(it,ctx.model);if(m.open){ctx.restore(images,bestSaved.profile,it.id);m.close()}}
      catch(e){feedback.textContent=e.message}
    }):null;
    list.append(line(el("img",{src:"/api/assets/file/"+encodeURIComponent(it.data.images[0].file),width:44,height:52,style:"object-fit:cover",loading:"lazy",alt:""}),
      el("span",{style:"flex:1;min-width:90px;overflow-wrap:anywhere"},it.name+" · "+it.data.images.length+" 張"),choose,remember,reuse));
  }
 }
 async function load(){
   try{
    all=(await api("/api/lib?kind=char")).filter(x=>x.kind==="char"&&x.data?.images?.[0]?.file);show();
   }catch(e){feedback.textContent=e.message}
 }
 search.oninput=show;
 m.append(line(el("strong",{},"角色記憶"),btn("關閉",()=>m.close())),note("圖片存到繪匣資產庫，參數依角色與底模保存在這個瀏覽器。多角度請放同一人，依序讀取前三張。"),
  line(name,look,add),line(search),feedback,list);
 document.body.append(m);m.onclose=()=>m.remove();m.showModal();void load();
}
export function controls(ctx){
 const o=ctx.settings;
 const flag=(key,label)=>el("label",{class:"check inline"},el("input",{type:"checkbox",checked:o[key],onchange:e=>{
   o[key]=e.target.checked;if(key==="review"&&!o.review){o.repair=false;o.retry=false}if(o.repair||o.retry)o.review=true;ctx.change();
 }}),label);
 const choice=(key,title,options)=>el("label",{},title+" ",el("select",{"aria-label":title,style:"width:auto",onchange:e=>{
   o[key]=["curve","sequence"].includes(key)?e.target.value:Number(e.target.value);ctx.change();
 }},...Object.entries(options).map(([v,t])=>el("option",{value:v,selected:String(o[key])===v},t))));
 const section=el("div",{},line(Object.assign(btn("角色記憶",()=>library(ctx)),{id:"mxPersonButton"}),btn("自動排列",()=>{
   const pair=inferRoles(ctx.refs());if(!pair)return toast("無法判斷用途，請手動指定圖片順序");
   ctx.arrange(pair);toast(pair.mode==="angles"?"已設多角度，請確認為同一人":"已依圖片用途排列");
 })));
 if(["sheet","edit","redraw"].includes(o.mode))return section;
 section.append(line(flag("autoFace","自動框臉"),flag("review","成品評分")));
 const advanced=el("details",{open:ctx.open},el("summary",{style:"cursor:pointer"},"人物進階設定"),
  line(flag("cutout","去背"),choice("curve","分段強度",{steady:"固定",balanced:"平衡",free:"構圖自由"})),
  line(flag("repair","低分時用同一顆 Krea 2 修臉"),choice("threshold","低於",{40:"40 分",55:"55 分",70:"70 分",85:"85 分"})),
  line(flag("retry","整批臉部分數不足時多抽一張")),
  note("需要 PaintDeck Portrait 節點。單臉才自動框選，手動畫框優先。去背使用灰底。修臉沿用本次模型與參考圖，只修改臉部範圍，只有分數提高才替換。"));
 advanced.append(line(choice("sequence","系列",{off:"沿用原提示",expression:"表情差分",wardrobe:"多套服裝",views:"角色素材",style:"畫風轉換"})));
 if(o.sequence!=="off")advanced.append(note("依生成張數逐張加入不同描述，超過組數會循環。請先移除互相衝突的文字。"));
 if(o.mode==="angles")advanced.append(line(choice("anglePower","輔助角度",{"0.5":"輕",0.75:"中",1:"強"})));
 advanced.ontoggle=()=>{if(advanced.isConnected)ctx.setOpen(advanced.open)};
 section.append(advanced);
 return section;
}
export function recovery(run){
 if(!run.retry||run.tried||!run.request||run.manual||run.rows.length!==run.total)return null;
 const winner=best(run.rows);
 const ranked=run.rows.filter(x=>Number.isFinite(x.report?.face));
 if(!winner||ranked.length!==run.rows.length||ranked.some(x=>x.report.face>=run.threshold))return null;
 const copy=structuredClone(run.request);
 copy.seed=null;
 const strength=Math.min(3,copy.krea_reference.power+.35);
 copy.krea_reference.power=strength;
 copy.krea_reference.retry=false;
 copy.wf_overrides["9.identity_strength"]=strength;
 if("43.strength" in copy.wf_overrides)copy.wf_overrides["43.strength"]=strength;
 copy.wf_overrides["44.ticket"]=crypto.randomUUID().replaceAll("-","");
 return copy;
}
export function best(rows){
 const valid=rows.filter(x=>Number.isFinite(x.report?.face)&&Number.isFinite(x.report.score));
 return valid.sort((a,b)=>b.report.score-a.report.score)[0];
}
export function scores(panel,run,select){
 const {rows,total}=run;
 const top=best(rows);
 const area=el("details",{open:true},el("summary",{},(run.ticket?"成品比較 ":"系列成品 ")+rows.length+" / "+total));
 if(rows.length){
   const download=btn("下載本批 ZIP",async()=>{
     download.disabled=true;
     try{
       const r=await fetch("/api/export",{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify({ids:rows.map(x=>x.rec.id)})});
       if(!r.ok)throw Error("本批成品未能打包");
       const url=URL.createObjectURL(await r.blob());
       el("a",{href:url,download:"PaintDeck-"+Date.now()+".zip"}).click();
       setTimeout(()=>URL.revokeObjectURL(url),60000);
     }catch(e){toast(e.message,"err")}finally{download.disabled=false}
   });
   area.append(download);
 }
 const states={off:"",kept:"保留原圖",improved:"修臉採用",unavailable:"修復不可用",not_needed:"無須修復",no_face:"略過修復"};
 const arranged=rows.slice().sort((a,b)=>Number(b===top)-Number(a===top));
 for(const row of arranged){
   const r=row.report;
   const name=(row===top?"★ ":"")+"第 "+row.index+" 張";
   const score=r?.face!=null?name+" · "+r.score+" 分":run.ticket?name+" · 未排名":name;
   const info=r?[r.face==null?"無法比對單一臉孔":"臉部 "+r.face,"清晰 "+r.sharp,r.cloth!=null?"衣色 "+r.cloth:"",r.scene!=null?"背景色 "+r.scene:"",r.prep?.cropped?"已框臉":"",r.prep?.removed?"已去背":"",states[r.repair]].filter(Boolean).join(" · "):run.ticket?"未取得報告":"";
   const pick=btn(score,()=>select(row.rec));
   const img=el("img",{src:galleryThumbUrl(row.rec.id),width:40,height:44,style:"object-fit:cover;margin-right:5px;vertical-align:middle",alt:""});
   pick.prepend(img);
   const attach=run.asset?btn("加入角色",async()=>{
     attach.disabled=true;
     try{
       await api("/api/assets/"+run.asset+"/file",{json:{gallery_id:row.rec.id,role:"person"}});
       row.attached=true;attach.textContent="已加入";
     }catch(e){attach.disabled=false;toast(e.message,"err")}
   }):null;
   if(attach&&row.attached){attach.disabled=true;attach.textContent="已加入"}
   area.append(line(pick,attach,note(info)));
 }
 if(run.tried)area.append(note(run.extra?"已補抽一次，保留所有結果。":"佇列忙碌或參考已改，本批未補抽。"));
 if(run.ticket)area.append(note("分數用於同批相對比較，不是身分驗證。動漫、側臉與遮擋可能誤判，點任一張可切換。"));
 panel.append(area);
}
