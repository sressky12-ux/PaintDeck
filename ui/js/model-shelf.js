// Purpose first; destructive tools live in a different pane (model-center.js).
import { $, api, el, toast } from "./util.js";
import { app } from "./state.js";
import { catalogRows, modelSources, modelStates, modelPrecision, requirements, missingLabel, sizeLabel } from "./tela-catalog.js";

const sections = [["image","生圖"],["film","影片"],["assistant","助手"],["files","檔案管理"]];
const locations = {
  tela:"models/tela/diffusion_models",legacy:"Tela/models/diffusion_models",
  comfy:"models/diffusion_models",standard:"models/tela/diffusion_models",
};
const titleOf = item => item.label || item.name;
const keyOf = item => item.mode + ":" + item.name;
const rank = x => x.active ? 0 : x.state==="ready" ? 1 : x.state==="download" ? 2 : 3;
const sortModels = (a,b) => rank(a)-rank(b) || a.group.localeCompare(b.group) || titleOf(a).localeCompare(titleOf(b),undefined,{numeric:true});
const btn = (title,fn,cls="") => el("button",{type:"button",class:"akey sm "+cls,onclick:fn},title);
const setup = (pack,label="安裝與修復",primary=false) => el("a",{
  class:"akey sm "+(primary?"go":""), href:"/setup#models"+(pack?"/"+pack:""), target:"_blank", rel:"noopener"
},label);
function focusSetting(id) {
  app.showPage("settings");
  const node=$(id);
  if(!node)return;
  for(let p=node;p;p=p.parentElement)if(p.tagName==="DETAILS")p.open=true;
  requestAnimationFrame(()=>{
    node.scrollIntoView({block:"center"});
    node.focus({preventScroll:true});
  });
}
function filmWindow() {
  const frame=$("#filmWorkspace");
  try {
    const w=frame?.contentWindow;
    if(w && w.location.origin===location.origin)return w;
  } catch { /* Other origin: no access. */ }
}
function activeShot() {
  try { return filmWindow()?.paintDeckFilmModels?.current(); } catch { return null; }
}
async function useInFilm(item) {
  const before=activeShot();
  app.showPage("director");
  for(let tries=0;tries<200;tries++) {
    if(app.page!=="director")return;
    const api=filmWindow()?.paintDeckFilmModels;
    if(api) {
      const target=before||api.current();
      if(!before && !confirm("套用到「"+target.title+"」第 "+target.index+" 鏡？\n"+item.name+"\n不會改變預設底模。"))return;
      await api.choose(item,target);
      return;
    }
    await new Promise(resolve=>setTimeout(resolve,50));
  }
  throw Error("片場尚未就緒，沒有改動鏡頭。");
}
function imageChoices() {
  const sel=$("#model"), node=$("#genNode"), remote=node?.value && node.selectedOptions[0]?.textContent;
  const source=remote||"本機 ComfyUI";
  return [...(sel?.options||[])].filter(x=>x.value&&!x.disabled).map(o=>{
    const flow=o.parentElement?.label?.includes("⚙")||o.text.startsWith("⚙");
    return {mode:"image",name:o.value, label:flow?o.text.replace(/^⚙\s*/,""):o.value,
      group:flow?"生圖工作流":o.parentElement?.label||"生圖", state:"ready", source,
      active:o.value===sel.value, flow, reason:flow?o.title:remote?"遠端節點會使用自己的模型清單。":"",
      format:flow?"工作流":/\.gguf$/i.test(o.value)?"GGUF":o.value.split(".").at(-1)};
  });
}
function imageUse(item) {
  const fresh=imageChoices().find(x=>keyOf(x)===keyOf(item)&&x.source===item.source);
  if(!fresh) throw Error("節點或模型清單已變更，請重新掃描。");
  const select=$("#model");
  if(select.value!==item.name) {
    select.value=item.name;
    select.dispatchEvent(new Event("change",{bubbles:true}));
  }
  if(select.value!==item.name)throw Error("模型選擇沒有生效，請在生成頁確認。");
  app.showPage("gen");
  toast("生成頁已選 · "+titleOf(item));
}
export function assistantChoices(state) {
  const list=state?.pe?.general_models||[], pref=state?.settings?.pe_general||"auto";
  const specific=!["auto","9b","35b"].includes(pref);
  const rows=list.map(x=>({mode:"assistant",state:"ready",name:x.name,bytes:x.size,active:pref===x.name,
    group:x.qwen?"Qwen":"其他 GGUF",format:x.vision?"文字＋看圖":"僅文字",source:"LLM",
    reason:[!x.vision&&"若要讓助手看圖，請在同一個資料夾加入配對的 mmproj。",!x.qwen&&"非 Qwen 模型可能無法正確回傳生圖格式。"].filter(Boolean).join(" ")}));
  if(specific&&!rows.some(x=>x.active))rows.unshift({mode:"assistant",state:"review",active:true,name:pref,group:"目前設定",reason:"找不到原本指定的模型。可恢復自動或改選其他檔案。"});
  return rows;
}
export function filmChoices(data, comfy, shot) {
  const defaultName=data?.default;
  const rows=catalogRows(data).map(x=>({...x,mode:"tela",group:"Tela",format:modelPrecision(x.precision),
    byDefault:defaultName===x.name, pinned:data?.catalog?.preference===x.name,
    active:shot?.mode==="tela"&&(shot.name||defaultName)===x.name}));
  for(const name of comfy?.local?.models||[])if(typeof name==="string"&&name)rows.push({
    name,mode:"comfy",group:"ComfyUI",state:"ready",format:"H3",source:"comfy",
    active:shot?.mode==="comfy"&&shot.name===name,reason:"使用本機 H3 節點，模型與參數不會沿用 Tela 設定。"});
  return rows;
}
export function filterModels(rows,filter,query) {
  const parts=query.trim().toLowerCase().split(/\s+/);
  return rows.filter(x=>(!filter||(filter==="selected"?x.active||x.byDefault:x.state===filter)) &&
    parts.every(k=>[x.name,x.label,x.group,x.format,x.source,modelStates[x.state]].join(" ").toLowerCase().includes(k)));
}
const selectedLabel = row => row.active ? (row.mode==="image"?"生成頁已選":row.mode==="assistant"?"已指定":"本鏡") : "";
const stateLabel = x => x.mode==="image" ? "可選用" : modelStates[x.state];
export function mountModelShelf(container,files,loadFiles,refreshImages) {
  const nav=el("nav",{class:"ms-nav","aria-label":"模型用途"});
  const info=el("div",{class:"ms-info",role:"status"});
  const list=el("div",{class:"ms-list",role:"group","aria-label":"模型清單"});
  const detail=el("article",{class:"ms-detail","aria-label":"模型詳情"});
  const search=el("input",{type:"search","aria-label":"搜尋模型",placeholder:"搜尋模型、家族或格式…",oninput:render});
  const filter=el("select",{"aria-label":"篩選狀態",onchange:render});
  const count=el("output",{class:"ms-count"});
  const bar=el("div",{class:"ms-query"},search,filter,count);
  const body=el("div",{class:"ms-body"},el("section",{class:"ms-rail"},bar,list),detail);
  const tray=el("div",{class:"ms-tray"});
  const rack=el("div",{class:"ms-rack"},info,body,tray);
  const refresh=btn("重新掃描",()=>load(true));
  const head=el("div",{class:"ms-header"},el("h2",{},"模型管理"),nav,refresh);
  let page="image", data=[], tela=null, view=0, inspected=0, changing=false;
  const preferred=new Map();
  const browser=el("div",{class:"ms-browser"},head,rack,files);
  const showPage=key=>{
    if(changing)return;
    if(!sections.some(([id])=>id===key))key="image";
    if(key!==page){search.value="";filter.value="";}
    page=key;
    for(const el of nav.children)el.setAttribute("aria-pressed",String(el.dataset.key===key));
    rack.hidden=key==="files";
    files.hidden=!rack.hidden;
    refresh.hidden=rack.hidden;
    return load();
  };
  for(const [id,label] of sections) {
    const b=btn(label,()=>showPage(id)); b.dataset.key=id;
    nav.append(b);
  }
  container.replaceChildren(browser);
  async function load(rescan=false) {
    const request=++view;
    inspected++;
    if(page==="files")return loadFiles();
    refresh.disabled=true;
    const image=page==="image",film=page==="film";
    const addDir=()=>focusSetting("#mdPath");
    tray.replaceChildren(btn("外部模型資料夾",addDir),image?btn("匯入工作流",()=>focusSetting("#mdFlowImport")):
      film?btn("開啟片場",()=>app.showPage("director")):btn("助手設定",()=>focusSetting("#setPeGeneral")),
      setup(image?"":film?"tela":"pe","安裝與修復"));
    info.textContent="正在讀取模型…";
    list.replaceChildren(); detail.replaceChildren(); count.textContent="—";
    data=[]; tela=null;
    try {
      if(film) {
        const [t,c]=await Promise.allSettled([api("/api/film/tela",{timeout:20000}),api("/api/h3/info",{timeout:15000})]);
        if(view!==request)return;
        tela=t.value;
        if(!tela&&!c.value)throw Error(t.reason?.message||"讀不到影片模型。");
        const current=activeShot();
        const prefs=tela?.catalog?.preference;
        data=filmChoices(tela,c.value,current);
        const errors=[t.reason&&"Tela 清單讀取失敗",c.reason&&"ComfyUI 清單讀取失敗",prefs&&prefs!==tela?.default&&"指定的預設已不可用，暫時使用自動選擇"].filter(Boolean);
        info.textContent=errors.length?errors.join(" · "):current?
          "第 "+current.index+" 鏡 · "+(current.name||"跟著預設"):"只套用一鏡或更改預設，兩者分開設定。";
        if(rescan)filmWindow()?.dispatchEvent(new Event("paintdeck-models-changed"));
      } else {
        if(image&&rescan)await refreshImages();
        else if(rescan||!app.state)await app.refreshState();
        if(view!==request)return;
        data=image?imageChoices():assistantChoices(app.state);
        const pref=app.state?.settings?.pe_general||"auto";
        info.textContent=image ? (data[0]?.source||"本機 ComfyUI")+
          (!app.state?.online&&!$("#genNode")?.value?" · 尚未連線，請檢查引擎。":" · 與生成頁的模型選單同步。")
          : "本機通用模型 · "+(pref==="auto"?"自動選擇":pref)+"。雲端和各功能的指定模型不會跟著變更。";
      }
      const had=filter.value;
      const choices=[["","全部狀態"],["selected","已選或預設"],...Object.entries(modelStates).filter(([k])=>film||data.some(x=>x.state===k))];
      filter.replaceChildren(...choices.map(([value,label])=>el("option",{value},image&&value==="ready"?"可選用":label)));
      filter.value=choices.some(([k])=>k===had)?had:"";
      data.sort(sortModels);
      render();
    } catch(e) {
      if(view===request){info.textContent=e.message;list.replaceChildren(btn("再試一次",()=>load(true)));}
    } finally { if(view===request)refresh.disabled=false; }
  }
  function render() {
    const rows=filterModels(data,filter.value,search.value);
    count.textContent=rows.length+" / "+data.length;
    const selected=rows.find(x=>keyOf(x)===preferred.get(page))||rows.find(x=>x.active)||rows.find(x=>x.byDefault)||rows[0];
    const entries=rows.map(row=>{
      const badges=[selectedLabel(row),row.byDefault&&"預設"].filter(Boolean).join(" · ");
      const key=keyOf(row);
      const b=el("button",{type:"button",class:"ms-item","data-state":row.state,"data-key":key,
        title:titleOf(row), "aria-pressed":String(row===selected)},
        el("span",{class:"ms-dot","aria-hidden":"true"}),
        el("span",{class:"ms-name"},el("strong",{translate:"no"},titleOf(row)),el("small",{},[row.group,row.format,row.bytes&&sizeLabel(row.bytes)].filter(Boolean).join("  ·  "))),
        el("span",{class:"ms-marker"},badges||stateLabel(row)));
      b.addEventListener("click",()=>{
        preferred.set(page,key);
        for(const other of list.children)other.setAttribute("aria-pressed",String(b===other));
        inspect(row);
        if(matchMedia("(max-width: 740px)").matches)detail.scrollIntoView({block:"nearest"});
      });
      return b;
    });
    list.replaceChildren(...entries);
    if(selected) {
      inspect(selected);
      const el=list.querySelector("[aria-pressed=true]");
      if(el.offsetTop<list.scrollTop||el.offsetTop+el.offsetHeight>list.scrollTop+list.clientHeight)list.scrollTop=el.offsetTop;
      return;
    }
    inspected++;
    const none=!data.length;
    const clear=btn("清除篩選",()=>{filter.value=search.value="";render();});
    list.replaceChildren(el("div",{class:"ms-blank"},none?"還沒有可選的模型":"沒有符合的模型",!none?clear:null));
    const texts={
      image:["加入生圖模型","安裝生圖套件，或接上已有的模型資料夾。需要自訂節點時，也能匯入作者的生圖工作流。",""],
      film:["加入影片模型","將 H3 底模放入 models/tela/diffusion_models，再按重新掃描。","tela"],
      assistant:["加入助手模型","將 .gguf 放進 models/LLM。需要看圖時，再加上配對的 mmproj。","pe"],
    }[page];
    detail.replaceChildren(none?el("div",{class:"ms-empty"},el("h3",{},texts[0]),el("p",{},texts[1]),setup(texts[2],"選擇要安裝的項目",true)):el("p",{},"請換個關鍵字或清除篩選。"));
  }
  async function act(fn) {
    if(changing)return;
    changing=true;browser.inert=true;
    try {await fn();}
    catch(e){toast(e.message,"err");}
    finally{browser.inert=false;changing=false;}
  }
  function inspect(item) {
    const seq=++inspected;
    const facts=el("dl",{class:"ms-facts"});
    const add=(name,value)=>{ if(value)facts.append(el("dt",{},name),el("dd",{},value)); };
    const actions=el("div",{class:"ms-actions"}), notes=el("div",{class:"ms-notes","aria-live":"polite"});
    const action=(title,fn,primary=false)=>actions.append(btn(title,()=>act(fn),primary?"go":""));
    const note=(text,warn=false)=>{ if(text)notes.append(el("p",{class:warn?"ms-warning":""},text)); };
    const banner=el("div",{class:"ms-screen","data-state":item.state},
      el("div",{},el("span",{},item.group),el("span",{},stateLabel(item))),
      el("h3",{translate:"no"},titleOf(item)));
    detail.replaceChildren(banner,facts,notes,actions);
    detail.scrollTop=0;
    add("目前使用",[selectedLabel(item),item.byDefault&&(item.pinned?"指定預設":"自動預設")].filter(Boolean).join(" · "));
    add("檔案大小",item.bytes?sizeLabel(item.bytes):"");
    if(item.mode==="image"){
      add("送往",item.source);
      add("類型",item.format);
      note(item.reason);
      if(!item.flow&&!item.active)note("套用時會載入該家族的生成設定，不會開始生圖。");
      action(item.active?"回到生成頁":"在生成頁使用",()=>imageUse(item),true);
      if(item.flow)action("管理工作流",()=>focusSetting("#mdFlowImport"));
    } else if(item.mode==="assistant") {
      const pref=app.state?.settings?.pe_general||"auto";
      add("能力",item.format);
      add("資料夾","models/LLM");
      note(item.reason,item.state!=="ready");
      const save=async name=>{
        if(name!=="auto") {
          const s=await api("/api/state");
          if(!s.pe?.general_models?.some(x=>x.name===name))throw Error("檔案已移走，請重新掃描。");
        }
        await api("/api/settings",{json:{pe_general:name}});
        await app.refreshState();
        if(app.state?.settings?.pe_general!==name)throw Error("未取得更新後的設定，請重新整理確認。");
        toast(name==="auto"?"助手已恢復自動選擇":"已設為本機通用模型");
        await load();
      };
      if(item.state==="ready"&&!item.active)action("設為本機通用模型",()=>save(item.name),true);
      if(pref!=="auto")action("恢復自動選擇",()=>save("auto"));
      action("個別功能設定",()=>app.showPage("api"));
    } else if(item.mode==="comfy") {
      add("引擎","ComfyUI · H3");
      note(item.reason);
      action("只套用這一鏡",()=>useInFilm(item),true);
    } else {
      add("精度",item.format);
      add("位置",locations[item.source]||modelSources[item.source]);
      if(item.state==="ready"||item.state==="download")
        add("動作控制",item.control?"支援 · 另需控制模型":"不支援 · 請改用 INT8 或原始權重");
      if(item.duplicates)note("另有 "+item.duplicates+" 個同名檔。會優先使用上方位置，建議為其他檔案改名。",true);
      if(item.state!=="ready")note(item.reason,true);
      if(["ready","download"].includes(item.state)){
        const need=el("p",{},"核對必要套件…"); notes.append(need);
        requirements(api,item.name).then(plan=>{
          if(seq!==inspected)return;
          need.textContent=missingLabel(plan);
          if(plan.names.length){
            need.className="ms-warning";
            actions.prepend(setup(item.source==="standard"?"tela-standard":"tela","查看安裝項目",item.state!=="ready"));
          }
        }).catch(e=>{if(seq===inspected){need.textContent=e.message;need.className="ms-warning";}});
      }
      const setDefault=async name=>{
        await api("/api/film/tela/engine",{json:{action:"model",name}});
        filmWindow()?.dispatchEvent(new Event("paintdeck-models-changed"));
        toast(name?"已設為影片預設底模":"影片預設已恢復自動");
        await load();
      };
      if(item.state==="ready") {
        action("只套用這一鏡",()=>useInFilm(item),true);
        if(!item.pinned)action("設為影片預設",()=>setDefault(item.name));
        if(!item.pinned)note("更改預設會影響所有選「跟著預設」的鏡頭。");
      } else if(item.state!=="download") {
        actions.append(btn("檢查檔案",()=>showPage("files")));
        actions.append(setup("tela","檢查或修復"));
      }
      if(tela?.catalog?.preference)action("恢復自動預設",()=>setDefault(""));
    }
  }
  return {show:(key=page)=>showPage(key)};
}
