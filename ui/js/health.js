// 安裝助手與生圖站共用設定；只有明確的 engine 作業可以更換引擎。
import { api, toast, uploadFile, store } from "./util.js";
import { app } from "./state.js";

const get = id => document.getElementById(id);
const setup = (path, body) => api("/api/setup/" + path, {
  headers: {"X-Anima-Setup":"1"}, timeout: 60000, ...(body ? {json:body} : {})
});
let checking, repairing, last;
const ai = p => ["joy","pe","pe_35b"].includes(p.id);
const size = n => n >= 1e9 ? (n/1e9).toFixed(2)+" GB" : Math.ceil(n/1e6)+" MB";
export function summary(r) {
  const packs = r.packs.filter(p=>!p.id.startsWith("lite_")).map(p=>{
    if(p.id==="tela" && p.alternative && p.missing.missing===1 && p.missing.parts?.[0]?.[0]===p.alternative.rel)
      return {...p,localAlternative:true,missing:{...p.missing,missing:0}};
    if(p.id!=="mmimage" || !p.recipes?.length) return p;
    // An installed INT8/BF16 route must not be reported as an incomplete W4A8 kit.
    const usable=p.recipes.filter(x=>!x.missing.missing);
    if(!usable.length) return p;
    const count=usable.filter(x=>!x.recipe.pe).length;
    return {...usable[0],id:p.id,label:"MiniMax H3 Image · "+count+" 種主模型與編碼器組合"+(usable.some(x=>x.recipe.pe)?" · 27B PE":"")};
  });
  const ready = packs.filter(p=>p.tool && !p.missing.missing && !p.nodes?.length);
  const components = packs.filter(p=>p.tool && !p.missing.missing && p.nodes?.length);
  const affected = packs.filter(p=>ai(p) && p.files > 0 && !p.missing.missing && !r.llama);
  const partial = packs.filter(p=>p.missing.missing && p.missing.missing < p.files && !p.optional);
  return {ready,affected,partial,components};
}
function paint(r) {
  const {ready,affected,partial,components} = summary(r);
  api("/api/system").then(s=>{
    const g = 2**30, vram = s.vram?.total/g, ram = s.ram?.total/g;
    get("healthAdvice").textContent = [s.vram?.name, vram && Math.round(vram)+" GB 顯存",
      ram && Math.round(ram)+" GB 記憶體", s.disk?.free && "資料碟可用 "+size(s.disk.free),
      r.variant === "cpu" || vram < 7.6 ? "建議先試 Anima 或 MOSS 4B" :
        ram < 30 ? "建議先用較小模型，35B 助手可改接 API" :
        vram < 12 ? "建議用低顯存設定，影片與本機助手分開跑" : ""].filter(Boolean).join(" · ");
  }).catch(()=>{});
  get("healthTest").disabled = !r.tagger && !ready.some(p=>p.id==="joy");
  const engine = r.build ? "llama.cpp b"+r.build : "未偵測到可用引擎";
  get("healthState").textContent = [r.variant.toUpperCase(), "ComfyUI "+(r.comfy || "版本未知")+(r.old?"（建議更新）":""),
    engine, ready.length+" 項檔案齊全"].join(" · ");
  const list = get("healthList");
  list.replaceChildren();
  for (const p of [...affected,...components,...partial,...ready]) {
    const item = document.createElement("li");
    const state=p.missing.missing?"缺 "+p.missing.missing+" 個檔案":!p.tool?"需要共用引擎":
      p.nodes?.length?"請確認節點："+p.nodes.join("、"):p.localAlternative?"使用本機替代模型："+p.alternative.name:
      p.id==="h3_hq"?"權重已在，請確認 H3 放大節點":p.id==="moss_cut"?"權重已在，需確認 onnxruntime":"檔案齊全";
    item.textContent=p.label+"　"+state;
    list.append(item);
  }
  const fix = get("healthFix");
  fix.hidden = r.llama || !(affected.length || r.build);
  fix.textContent = "修復共用引擎（"+size(r.download)+"）";
  const note = get("engineNotice");
  note.hidden = !affected.length || sessionStorage.getItem("engineSkip") === String(r.minimum);
  get("engineMessage").textContent = affected.map(p=>p.label).join("、")+" 的模型已齊。"+engine+"，需要相容的 b"+r.minimum+" 以上版本。";
}
export function health(force=false) {
  if (checking) return checking;
  if (!force && last && Date.now()-last.at < 60000) return Promise.resolve(last.data);
  checking = setup("health").then(r=>{
    if (!Array.isArray(r?.packs)) throw Error("此版本無法檢查引擎，請開啟安裝助手。");
    last = {at:Date.now(),data:r};
    if (get("healthState")) paint(r);
    return r;
  }).finally(()=>{checking=null;});
  return checking;
}
export function autoAllowed(r) {
  return !r.external && r.variant !== "unknown" && !r.llama && r.build > 0 && r.build < r.minimum && summary(r).affected.length > 0;
}
async function install(r, automatic) {
  if (r.llama) return true;
  if (r.variant === "unknown") throw Error("無法判斷顯示卡，請先到安裝助手指定環境。");
  const st = await api("/api/pe/status");
  if (st.running || st.busy) throw Error("本機 AI 正在使用引擎，請等工作完成後點頂列的模型名稱卸載，再重試。");
  if (!(automatic && autoAllowed(r)) && !confirm("更新共用 llama.cpp 引擎？下載約 "+size(r.download)+"。\n保留舊版備份，不下載模型。"+(r.external?"\n目前使用外部 ComfyUI，將更新它的繪匣引擎。":""))) return false;
  const line = get("healthProgress");
  line.hidden = false;
  const text = s=>{
    line.textContent=s;
    if (get("healthState")) get("healthState").textContent=s;
  };
  text("準備下載引擎…");
  toast("正在更新共用引擎，可在設定查看進度。","ok");
  await setup("run",{only:"engine"});
  for (;;) {
    await new Promise(resolve=>setTimeout(resolve,1000));
    const s = await setup("status");
    const {done,total} = s.overall;
    text(s.phase+(total ? " · "+size(done)+" / "+size(total) : ""));
    if (!s.running) {
      if (!s.finished || s.cancelled || s.problems?.length) throw Error(s.problems?.[0] || "引擎更新未完成");
      break;
    }
  }
  if (!(await health(true)).llama) throw Error("複檢未通過，請開啟安裝助手。");
  await app.refreshState();
  toast("引擎已更新並通過啟動測試。","ok");
  return true;
}
export async function ensureEngine(automatic=false) {
  if (repairing) return repairing;
  let r;
  try { r = await health(); }
  catch (e) {
    // 遠端節點或較舊的 headless 服務沒有安裝助手，已可用時沿用原流程。
    if (app.state?.pe?.available?.server) return true;
    throw e;
  }
  if (r.llama) return true;
  if (automatic && !autoAllowed(r)) return false;
  if (!repairing) repairing = install(r,automatic).finally(()=>{
    repairing=null;
    get("healthProgress").hidden=true;
  });
  return repairing;
}
function initVersions(){
 const panel=get("comfyVersions");
 if(!panel)return;
 const info=get("comfyVersionInfo"),actions=get("comfyVersionActions"),note=get("comfyVersionNote");
 let st,latest,live,busy=false;
 const request=(action,version)=>api("/api/comfy/versions",{json:{action,version},timeout:action==="download"?0:35000});
 const name=id=>id==="base"?"原版 "+st.base:id;
 const button=(text,run,go=false)=>{
   const el=document.createElement("button");el.type="button";el.className="akey sm"+(go?" go":"");el.textContent=text;
   el.onclick=()=>execute(run);actions.append(el);
 };
 function draw(){
   actions.replaceChildren();
   if(!st){info.textContent="版本資訊未取得";button("重新整理",refresh);return}
   info.textContent=["執行中："+(live||"未連線")+"　／　下次啟動："+name(st.selected),
      "繪匣推薦："+st.recommended+(latest?"　／　官方最新版："+latest.version+(latest.version===st.recommended?"":"（試用）"):"")].join("\n");
   const installed=new Set([st.base,...st.installed]);
   const download=(label,version,bytes,primary)=>{
     if(!bytes||installed.has(version))return;
     button("下載"+label+" "+version+" · "+size(bytes),async()=>{
       note.textContent="下載與驗證中，可在下載清單查看進度。完成後仍會保留目前版本。";
       st=await request("download",version);
       note.textContent="已備妥 "+version+"。按「下次啟用」才會切換。";
     },primary);
   };
   download("推薦版",st.recommended,st.bytes,true);
   button("查詢官方最新版",async()=>{
     latest=await request("check");
     note.textContent=installed.has(latest.version)?"官方最新版已安裝。":
       latest.version===st.recommended?"官方最新版就是推薦版，按「下載推薦版」即可。":"試用版尚未經繪匣完整驗證，若不相容可切回原版。";
   });
   if(latest&&latest.version!==st.recommended)download("官方試用版",latest.version,latest.bytes,false);
   const choose=id=>async()=>{
     st=await request("select",id);
     note.textContent="已指定下次啟用 "+name(st.selected)+"。沒有中斷工作；請等工作完成後再重開 ComfyUI。";
   };
   if(st.previous)button("回滾至 "+name(st.previous),choose(st.previous));
   for(const id of ["base",...st.installed]){
     if(id!==st.selected&&id!==st.previous)button("下次啟用 "+name(id),choose(id));
   }
   if((st.selected==="base"?st.base:st.selected)!==live)button("重開 ComfyUI 套用",async()=>{
     if(!confirm("重開會中斷執行中的工作，確認已完成再繼續。"))return;
     await api("/api/models/restart_comfy",{json:{},timeout:90000});
     live=null;note.textContent="重開中，稍後按重新整理確認實際版本。";
   });
   button("重新整理",refresh);
 }
 async function execute(fn){
   if(busy)return;
   busy=true;note.textContent="處理中…";
   for(const el of actions.children)el.disabled=true;
   try{await fn();if(note.textContent==="處理中…")note.textContent=""}
   catch(e){note.textContent=e.message}
   finally{busy=false;draw()}
 }
 async function refresh(){
   st=null;
   st=await request("status");
   live=(await api("/api/system/checkup",{timeout:12000}).catch(()=>null))?.comfy;
 }
 panel.ontoggle=()=>{if(panel.open)execute(refresh)};
}

export function initHealth() {
  initVersions();
  initCheckup();
  const failed = e=>{get("healthState").textContent=e.message;toast(e.message,"err");};
  get("healthCheck").onclick = ()=>health(true).catch(failed);
  get("healthFix").onclick = get("engineFix").onclick = ()=>ensureEngine().catch(failed);
  get("engineLater").onclick = ()=>{
    get("engineNotice").hidden=true;
    sessionStorage.setItem("engineSkip",String(last.data.minimum));
  };
  const auto = get("healthAuto");
  auto.checked = store.get("healthAuto",false) === true;
  auto.onchange = ()=>store.set("healthAuto",auto.checked);
  get("healthTest").onclick = testCaption;
  health().then(async r=>{
    if (!auto.checked || !autoAllowed(r) || new URLSearchParams(location.search).has("solo")) return;
    const key = "attempt."+r.build+"."+r.minimum;
    if (sessionStorage.getItem(key)) return;
    sessionStorage.setItem(key,"1");
    await ensureEngine(true);
  }).catch(e=>{get("healthState").textContent=e.message;});
}
import { ensureFeature } from "./feature-install.js";
export async function prepareLocal(feature, brain) {
  try {
    const route = (await api("/api/llm")).routes?.[feature]?.brain;
    const active = route && route !== "page" ? route : brain;
    if (active && !["35b","auto","page"].includes(active)) return true;
  } catch { return true; } // 無法解析時交回原本的後端路由，不代選本機。
  try {
    if (!(await ensureEngine())) return false;
    const av = app.state?.pe?.available;
    if (av && !av.adult) return ensureFeature("pe","AI 改寫與生圖助手");
    return true;
  } catch(e) { toast(e.message,"err"); return false; }
}

async function testCaption() {
  const button=get("healthTest"), out=get("healthResult");
  if (button.disabled || button.dataset.running) return;
  button.dataset.running="1";
  button.disabled=true;
  out.hidden=false;
  out.textContent="正在核對本機模型與佇列…";
  const results=[];
  try {
    const [r,pe] = await Promise.all([health(true),api("/api/pe/status")]);
    button.disabled=true;
    if (pe.busy || app.state?.remaining > 0 || repairing) throw Error("目前有工作執行中，請稍後再測。");
    const response = await fetch("/static/health-sample.png");
    if (!response.ok) throw Error("讀不到內建測試圖。");
    const {name}=await uploadFile(await response.blob());
    const run=async(label,fn)=>{
      out.textContent=[...results,label+" 實測中…"].join(" · ");
      try { results.push(label+" "+await fn()); }
      catch(e) { results.push(label+" 未通過，"+e.message); }
    };
    if (r.tagger) await run("WD",async()=>{
      const tags=await api("/api/tagger",{json:{name,general:0.35},timeout:180000});
      if (!Array.isArray(tags.general)) throw Error("沒有收到標籤結果");
      return "已回傳 "+tags.general.length+" 個一般標籤";
    });
    if (summary(r).ready.some(p=>p.id==="joy")) await run("JoyCaption",async()=>{
      const v=await api("/api/pe/joycaption",{json:{name,rid:"health-"+Date.now(),prompt:"Describe this icon in one short English sentence."},timeout:300000});
      if (!v.prompt?.trim()) throw Error("回傳空白");
      return "已回傳描述「"+v.prompt.slice(0,140)+"」";
    });
    out.textContent=results.join(" · ") || "尚未安裝可測試的圖片反推功能。";
  } catch(e) { out.textContent=e.message; }
  finally { delete button.dataset.running; button.disabled=false; }
}

// 只輸出白名單欄位。絕不拼原始 API 回覆、路徑、錯誤文字或工作資料。
const policies={
  balanced:"平衡 · 視剩餘顯存和記憶體決定是否卸載，資訊不足就先釋放。",
  fast:"極速 · 一般文生圖在容量足夠時盡量保留助手，遇到顯存不足可改低記憶體。",
  low:"低記憶體 · 生圖前優先卸載繪匣管理的本機助手，包含 CPU 模型。"
};
const reasons={low:"低記憶體模式",unknown_model:"模型大小未知",unknown_gpu:"顯卡資料不足",ram:"記憶體不足",vram:"顯存餘裕不足",large_job:"大圖或大批次",enough:"容量足夠"};
const failures={memory:"記憶體或顯存不足",network:"連線異常",disk:"磁碟空間不足",missing:"缺少檔案或節點",other:"其他錯誤"};
export function checkupText(v,healthState,plugins){
  const num=x=>Number.isFinite(x)&&x>=0?String(x):"未知";
  const ver=x=>typeof x==="string"&&/^[\d.]{1,24}$/.test(x)?x:"未知";
  const known=(map,key)=>Object.hasOwn(map,key)?map[key]:"未知";
  const flag=x=>x===true?"是":x===false?"否":"未知";
  const pair=(a,b)=>num(a)+" / "+num(b)+" GiB";
  const lines=[
    "繪匣 "+ver(v.version)+"　"+(v.managed_update?"獨立更新":"一般安裝"),
    "安裝位置相符　"+flag(v.install_match)+"　換版警告　"+flag(v.update_warning),
    "ComfyUI "+ver(v.comfy)+"　連線　"+flag(v.online),
    "Python "+ver(v.python)+"　PyTorch "+ver(v.pytorch)+"　CUDA 裝置　"+flag(v.stats?v.cuda:null),
    "記憶體可用 / 總量　"+pair(v.ram_free_gib,v.ram_gib),
    "顯存可用 / 總量　"+pair(v.vram_free_gib,v.vram_gib),
    "資料碟可用　"+num(v.data_free_gib)+" GiB",
    "本機連線 "+num(v.local_profiles)+"　有回應 "+num(v.local_ready)+"　由繪匣啟動 "+num(v.managed_local_running),
    "Strata 自動卸載連線 "+num(v.strata_auto_unload)+"　內建助手運行中　"+flag(v.builtin_running),
    "資源模式　"+known(policies,v.memory_policy).split(" · ")[0]
  ];
  if(v.last_plan)lines.push("最近一次調度　"+(v.last_plan.keep?"允許常駐":"優先釋放")+" · "+known(reasons,v.last_plan.reason));
  if(healthState){
    const {ready,partial,affected}=summary(healthState);
    lines.push("套件齊全 "+ready.length+"　部分缺件 "+partial.length+"　待修引擎 "+affected.length);
  }else lines.push("安裝精靈資訊未取得");
  if(plugins?.online)lines.push("選配節點　Steppe "+flag(plugins.steppe?.loaded)+"　Artist Mixer "+flag(plugins.artist_mixer?.loaded));
  if(plugins?.online&&plugins.audit){
    const groups=[
      ["繪圖核心",{core:"基礎取樣",gguf:"GGUF 讀取",anima:"Anima 控制與參考",moss:"MOSS 編輯與參考",moss_v4:"SnapRef Moss v4 欄位",moss4:"MOSS 4B",qwen:"千問改圖及姿勢",h3image:"H3 圖片"}],
      ["輔助功能",{pose:"照片抓姿勢",depth:"深度辨識",comic:"漫畫修整",prompt:"提示詞改寫"}],
      ["影片選配",{h3refs:"多圖參考",h3chain:"長片接續",h3chunk:"顯存切塊",h3hq:"二次取樣",refmod:"RefMod 鎖臉",selflift:"SelfLift"}]
    ];
    for(const [title,group] of groups){
      const missing=Object.entries(group).filter(([id])=>plugins.audit[id]===false).map(([,label])=>label);
      lines.push(title+"節點　"+(missing.length?"未備齊："+missing.join("、"):"已載入"));
    }
    if(plugins.audit.moss_v4===false)lines.push("SnapRef Moss v4　請從安裝與修復更新節點，重開 ComfyUI 再偵測。");
    const mat=plugins.matting;
    if(mat?.model===false||mat?.onnxruntime===false)lines.push("MOSS 去背缺件　"+[mat.onnxruntime===false?"onnxruntime":"",mat.model===false?"isnetis.onnx":""].filter(Boolean).join("、")+"。安裝與修復 → MOSS 自動去背景。");
    else if(mat?.model && mat?.onnxruntime)lines.push("MOSS 去背　套件和權重皆可見");
    else lines.push("MOSS 去背　未取得節點狀態");
    if(plugins.audit.h3image===false)lines.push("MiniMax H3 圖片　請用安裝與修復更新 ComfyUI；外部整合包請用原更新器更新，不需重抓圖片模型。");
    if(plugins.audit.h3chain===false)lines.push("長片接續　第一次在本機拍長片時會安裝，重開 ComfyUI 後生效。");
    if(plugins.audit.h3weight===false)lines.push("H3 放大權重　目前沒有節點列出相容權重");
    lines.push("節點與模型檔分開檢查，未裝的選配不影響其他用途。");
  }
  lines.push("最近失敗類型　"+(v.last_failure?known(failures,v.last_failure):"無紀錄"));
  if(v.install_match===false||v.update_warning)lines.push("建議　核對原捷徑及安裝位置，用同頻道完整安裝檔修復。");
  if(!v.online)lines.push("建議　先確認 ComfyUI 已啟動，檢查設定中的連線位置。");
  if(v.last_failure==="memory"||v.vram_gib<=8&&v.vram_gib!=null)lines.push("建議　選低記憶體、減少張數，並開啟按需看圖。");
  if(v.data_free_gib!=null&&v.data_free_gib<10)lines.push("建議　先檢查資料碟容量，再下載新模型。");
  return lines.join("\n");
}
export function repairOptions(p){
 if(!p?.online||p.remote||!p.audit)return [];
 const a=p.audit, options=[];
 if(a.gguf===false)options.push(["gguf","讀取 GGUF 模型（含 Python 套件）"]);
 for(const [id,label] of [["selflift","SelfLift 省記憶體取樣"],["h3hq","H3 高畫質二次取樣"]]){
   if(a[id]===false||a.h3weight===false&&a[id]===true)options.push([id,label]);
 }
 if(a.h3chunk===false)options.push(["h3chunk","H3 顯存切塊（KJNodes）"]);
 if(a.refmod===false)options.push(["refmod","RefMod 影片角色鎖臉"]);
 return options;
}
export async function installOptions(kinds,notify){
 const done=[],failed=[];
 for(const [id,label] of kinds){
   notify("正在補裝："+label);
   try{
     if(id==="h3chunk"){
       const result=await api("/api/film/dependencies",{json:{install:true,nodes:["ComfyUI-KJNodes"]},timeout:1800000});
       if(!result.installed?.includes("ComfyUI-KJNodes"))throw Error("無法安裝 KJNodes，請檢查是否有同名目錄。");
     }else{
       await api(id==="refmod"?"/api/refmod/install":"/api/plugins/"+id+"/install",{json:{},timeout:1800000});
     }
     done.push(label);
   }catch(e){failed.push(label+"："+e.message)}
 }
 return [done.length?"已安裝："+done.join("、")+"。等工作結束後重開 ComfyUI，再按一鍵診斷。":"",...failed].filter(Boolean).join("\n");
}
function paintRepairs(p){
 const panel=get("optionalRepairs");
 if(!panel)return;
 const options=repairOptions(p);
 panel.replaceChildren();panel.hidden=!options.length;
 if(!options.length)return;
 const hint=document.createElement("p");
 hint.className="muted sm";
 hint.textContent="以下為本機選配，勾選需要的再補裝。"+(options.some(([id])=>id==="selflift"||id==="h3hq")?"兩種取樣共用約 691 MB 的放大模型，已有就不重複下載。":"");
 const controls=document.createElement("div");controls.className="row gap wrap";
 const button=document.createElement("button");button.type="button";button.className="akey sm go";button.textContent="補裝勾選項目";button.disabled=true;
 const checks=options.map(([,name])=>{
   const label=document.createElement("label"),box=document.createElement("input");
   box.type="checkbox";box.onchange=()=>button.disabled=!checks.some(c=>c.checked);
   label.append(box," "+name);controls.append(label);return box;
 });
 const note=document.createElement("p");note.setAttribute("role","status");note.style.whiteSpace="pre-wrap";
 button.onclick=async()=>{
   const selected=options.filter((_,i)=>checks[i].checked);
   const check=get("quickCheck");
   check.disabled=button.disabled=true;
   for(const box of checks)box.disabled=true;
   try{note.textContent=await installOptions(selected,msg=>note.textContent=msg)}
   finally{check.disabled=button.disabled=false;for(const box of checks)box.disabled=false;}
 };
 controls.append(button);panel.append(hint,controls,note);
}
function initCheckup(){
 const policy=get("memoryPolicy"),check=get("quickCheck"),file=get("exportCheckup"),report=get("checkupText"),fix=get("checkupRepair");
 if(!policy||!check)return;
 let lastReport="";
 const show=()=>get("memoryExplain").textContent=policies[policy.value]+" 明確勾選的 Strata 自動卸載仍會執行。";
 const reset=()=>{paintRepairs(null);lastReport="";file.disabled=true;report.hidden=fix.hidden=true;};
 policy.onchange=async()=>{
   reset();show();policy.disabled=true;
   try{await api("/api/settings",{json:{memory_policy:policy.value}});await app.refreshState();toast("已儲存記憶體模式","ok");}
   catch(e){policy.value=app.state?.settings?.memory_policy||"balanced";show();toast(e.message,"err");}
   finally{policy.disabled=false;}
 };
 const paintPolicy=()=>{if(!policy.disabled)policy.value=app.state?.settings?.memory_policy||"balanced";show();};
 paintPolicy();
 get("setUpdates").addEventListener("paintdeck-settings",paintPolicy);
 check.onclick=async()=>{
   if(check.disabled)return;
   reset();check.disabled=true;report.hidden=false;report.textContent="正在檢查環境與連線…";
   try{
     const [v,r,p]=await Promise.all([api("/api/system/checkup",{timeout:12000}),health(true).catch(()=>null),api("/api/plugins/status?audit=1",{timeout:20000}).catch(()=>null)]);
     paintRepairs(p);
     lastReport=checkupText(v,r,p);report.textContent=lastReport;
     file.disabled=false;
     fix.hidden=!r||!!r.llama||!(summary(r).affected.length||r.build);
   }catch(e){report.textContent="無法完成檢查，請確認繪匣服務是否在線。";}
   finally{check.disabled=false;}
 };
 fix.onclick=async()=>{
   fix.disabled=true;
   try{if(await ensureEngine())await check.onclick();}catch(e){toast(e.message,"err");}
   finally{fix.disabled=false;}
 };
 file.onclick=()=>{
   if(!lastReport)return;
   const url=URL.createObjectURL(new Blob(["\uFEFF",lastReport],{type:"text/plain;charset=utf-8"}));
   const a=document.createElement("a");a.download="PaintDeck-checkup.txt";a.href=url;a.click();setTimeout(()=>URL.revokeObjectURL(url),1000);
 };
}
