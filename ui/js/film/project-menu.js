import * as db from "./storage.js";
import { duration } from "./tracks.js";
import { fps } from "./project.js";
import { grab } from "./frames.js";

const $ = id => document.getElementById(id);
function element(tag, cls, text) {
  const node = document.createElement(tag);
  node.className = cls;
  if (text != null) node.textContent = text;
  return node;
}
function lengthLabel(frames) {
  const seconds = Math.ceil(frames / fps);
  return Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
}

// 只解碼可見列的第一段可用影片，圖像留在記憶體，不改作品或寫入素材庫。
function covers() {
  const cache = new Map(), waiting = new Set();
  let running = 0;
  const observer = new IntersectionObserver(entries => {
    for (const e of entries) {
      if (e.isIntersecting) waiting.add(e.target);
      else waiting.delete(e.target);
    }
    pump();
  }, {root:$("projectRows")});
  function pump() {
    while (running < 2 && waiting.size) {
      const node = waiting.values().next().value;
      waiting.delete(node);
      observer.unobserve(node);
      if (!node.isConnected || !node.closest(":popover-open")) continue;
      running++;
      show(node).catch(() => { node.title = "無法預覽，仍可管理作品"; })
        .finally(() => { running--; pump(); });
    }
  }
  async function show(node) {
    const {asset,frame} = node.dataset, key = JSON.stringify([asset,frame]);
    if (!cache.has(key)) {
      const file = await db.media(asset);
      if (!node.isConnected) return;
      if (!file) throw Error("找不到素材");
      const url = URL.createObjectURL(file);
      try {
        const image = await grab(url, +frame);
        const small = element("canvas","");
        small.width = 192;
        small.height = 108;
        const scale = Math.max(192/image.width,108/image.height);
        const w = image.width*scale, h = image.height*scale;
        small.getContext("2d").drawImage(image,(192-w)/2,(108-h)/2,w,h);
        if (cache.size >= 48) cache.delete(cache.keys().next().value);
        cache.set(key,small.toDataURL("image/jpeg",.8));
      } finally { URL.revokeObjectURL(url); }
    }
    const img = new Image();
    img.alt = "";
    img.src = cache.get(key);
    node.replaceChildren(img);
  }
  return {
    watch(node,project) {
      const shots = new Map(project.shots.map(s=>[s.id,s]));
      for (const clip of project.clips) {
        const asset = shots.get(clip.id)?.asset;
        if (!asset) continue;
        node.dataset.asset = asset;
        node.dataset.frame = clip.in;
        observer.observe(node);
        break;
      }
    },
    clear() { observer.disconnect(); waiting.clear(); }
  };
}

export function projectMenu({current, open, manage, flush, stop, notify}) {
  const menu=$("fileMenu"), list=$("projectRows"), search=$("projectSearch"), sort=$("projectSort");
  const coversView=covers();
  let rows=[], request=0, busy=false;
  function position() {
    const box=$("projects").getBoundingClientRect();
    menu.style.left="clamp(5px, "+box.left+"px, calc(100vw - min(442px, 100vw - 12px) - 5px))";
    menu.style.top=Math.max(4,Math.min(box.bottom+5,innerHeight-menu.offsetHeight-5))+"px";
  }
  function fail(error) {
    notify(error.message);
    $("projectError").textContent=error.message;
  }
  async function refresh() {
    const seq=++request;
    const result=await db.projects();
    if(seq!==request || !menu.matches(":popover-open"))return;
    rows=result;render();
  }
  async function run(row, op) {
    if(busy)return;
    busy=true;
    $("projectError").textContent="";
    try {
      if(op==="open"){
        menu.hidePopover();
        if(row.project.id!==current().id){stop();await flush();await open(row);}
      }else{
        const live=row.project.id===current().id;
        if(live)stop();
        document.body.inert=true;
        try {
          if(live)await flush();
          await manage(row,op);
        } finally { document.body.inert=false; }
        if(live && (op==="copy"||op==="delete") && current().id!==row.project.id)menu.hidePopover();
        else await refresh();
      }
    }catch(e){fail(e);}
    finally{busy=false;}
  }
  function render(){
    coversView.clear();
    const q=search.value.trim().toLowerCase();
    const matches=rows.filter(r=>r.project.title.toLowerCase().includes(q));
    matches.sort((a,b)=>sort.value==="title"?a.project.title.localeCompare(b.project.title,"zh-TW",{numeric:true}):
      (sort.value==="length" ? duration(b.project)-duration(a.project) : 0)||b.updated-a.updated);
    $("projectCount").textContent=q?matches.length+" / "+rows.length:String(rows.length);
    list.replaceChildren();
    for(const row of matches){
      const p=row.project,live=p.id===current().id;
      const item=element("div","pm-item"),pick=element("button","pm-pick"),cover=element("span","pm-cover","▶");
      const info=element("span","pm-info"), name=element("b","",p.title);
      name.translate=false;pick.title=p.title;
      pick.setAttribute("aria-current",String(live));
      const updated=new Date(row.updated);
      const date=element("time","",updated.toLocaleString("zh-TW",{month:"numeric",day:"numeric",hour:"2-digit",minute:"2-digit",hour12:false}));
      date.title=updated.toLocaleString();
      const count=p.shots.filter(s=>!s.audioOnly&&!s.trackOnly).length;
      const meta=element("small","",`${count} 鏡 · ${lengthLabel(duration(p))}　`);
      meta.append(date);
      info.append(name,meta);
      pick.append(cover,info);
      if(live)pick.append(element("small","pm-badge","編輯中"));
      pick.onclick=()=>run(row,"open");
      const more=element("button","pm-more","⋯"), actions=element("div","pm-actions");
      more.setAttribute("aria-label","管理作品 · "+p.title);
      more.setAttribute("aria-expanded","false");
      actions.hidden=true;
      more.onclick=()=>{
        const expand=actions.hidden;
        for(const btn of list.querySelectorAll('.pm-more[aria-expanded="true"]')){
          btn.nextElementSibling.hidden=true;
          btn.setAttribute("aria-expanded","false");
        }
        actions.hidden=!expand;
        more.setAttribute("aria-expanded",String(expand));
        position();
        if(expand)item.scrollIntoView({block:"nearest"});
      };
      actions.append($("projectActions").content.cloneNode(true));
      for(const btn of actions.querySelectorAll("[data-op]"))btn.onclick=()=>run(row,btn.dataset.op);
      item.append(pick,more,actions);
      list.append(item);
      coversView.watch(cover,p);
    }
    if(!matches.length)list.append(element("div","pm-empty","找不到相符的作品"));
    position();
  }
  search.oninput=sort.onchange=render;
  menu.addEventListener("click",e=>{
    if(e.target.closest("#new,.pm-tools button"))menu.hidePopover();
  });
  menu.addEventListener("toggle",async()=>{
    if(!menu.matches(":popover-open")){request++;coversView.clear();list.replaceChildren();rows=[];return;}
    search.value="";$("projectError").textContent="";$("projectCount").textContent="";
    position();search.focus();
    try {await flush();await refresh();} catch(e){fail(e);}
  });
  window.addEventListener("resize",()=>{if(menu.matches(":popover-open"))position()});
}
