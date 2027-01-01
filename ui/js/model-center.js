import { $, api, el, toast } from "./util.js";
import { app } from "./state.js";

import { mountModelShelf } from "./model-shelf.js";
let shelf;
const url = "/api/models/center";
const btn = (text, fn, css = "") => el("button", { class: "akey sm " + css, type: "button", onclick: fn }, text);
const sum = rows => rows.reduce((n,r) => n + r.size, 0);
const bytes = n => {
  const i = Math.min(4, Math.floor(Math.log(Math.max(n,1)) / Math.log(1024)));
  return (n / 1024 ** i).toLocaleString("zh-TW", { maximumFractionDigits: 2 }) + " " + ["B","KiB","MiB","GiB","TiB"][i];
};
const full = r => (r.root + "/" + r.name).replace(/^\\\\\?\\/, "").replaceAll("\\","/");
let page = "installed", files = [], rows = [], host, search, sort, kind, flags, list, bar, tabs, status, stats, scan;
let loading = false, scanned = false;
const selected = new Set();
const modelName = p => String(p || "").replaceAll("\\","/").toLowerCase();
const counts = a => {
  const m = new Map();
  for (const k of a) m.set(k, (m.get(k) || 0) + 1);
  return m;
};

function annotate() {
  // Only compare explicit version numbers in an otherwise identical filename series.
  const newest = new Map();
  const chosen = modelName($("#model")?.value);
  const cmp = new Intl.Collator("en", { numeric: true });
  for (const r of files) {
    r.file = r.name.split("/").pop();
    r.chosen = !r.removed && ["diffusion_models","checkpoints"].includes(r.kind) && chosen===modelName(r.name);
    const match = r.file.match(/(?:^|[-_. ])(v\d+(?:[._]\d+)*[a-z]*)(?=[-_ .]|$)/i);
    r.version = r.versionName || match?.[1] || "";
    r.series = match && r.kind + "/" + r.name.replace(match[1],"@").toLowerCase();
    if (!r.removed && r.series && cmp.compare(r.version, newest.get(r.series) || "") > 0) newest.set(r.series,r.version);
  }
  for (const r of files) {
    r.older = !r.removed && r.series && cmp.compare(r.version,newest.get(r.series)) < 0;
    r.tags = [r.version, r.older && "同系列較舊", r.family && r.family !== "other" && r.family,
      r.chosen && "生成頁已選",r.external && "外部", r.listed && ("安裝包依賴 · "+(r.pack || r.kind)), r.active && "任務使用中", r.offline && "原目錄未連線"].filter(Boolean);
  }
}

function init(refreshImages) {
  host = el("div",{class:"mc-files"});
  search = el("input",{ type:"search", placeholder:"搜尋名稱、路徑、版本…", "aria-label":"搜尋模型", oninput:draw });
  const pick = (name, options) => el("select", {"aria-label":name,onchange:draw},
    options.map(([value,label])=>el("option",{value},label)));
  kind = pick("模型分類",[]);
  flags = pick("檔案狀態",[["","所有狀態"],["listed","安裝包依賴"],["active","任務使用中"],["chosen","生成頁已選"],["older","同系列較舊"],["external","外部資料夾"]]);
  sort = pick("排序",[["big","容量大到小"],["small","容量小到大"],["name","依檔名"],["time","最新修改"]]);
  tabs = el("div",{class:"mc-tabs"});
  stats = el("div",{class:"mc-stats"});
  bar = el("div",{class:"mc-bar"});
  status = el("div",{role:"status",class:"mc-status"});
  list = el("div",{class:"mc-list"});
  scan = btn("比對重複檔案", scanDuplicates);
  host.replaceChildren(el("div",{class:"mc-head"},el("h3",{},"檔案管理"), scan, btn("重新整理",readFiles)),
    stats,tabs,el("div",{class:"mc-tools"},search,kind,flags,sort),bar,list,status);
  shelf = mountModelShelf($("#modelCenter"),host,readFiles,refreshImages);
}

function setPage(key) {
  page=key; search.value=kind.value=flags.value="";
  draw();
}

function draw() {
  selected.clear();
  const live=files.filter(r=>!r.removed), bin=files.filter(r=>r.removed), dup=live.filter(r=>r.group);
  const source = page==="bin" ? bin : page==="duplicates" ? dup : live;
  stats.replaceChildren(...[["已安裝",sum(live)],["待刪除仍占用",sum(bin)],["選取容量",0]].map(([label,n])=>
    el("div",{},el("small",{},label),el("strong",{},bytes(n)))));
  tabs.replaceChildren(...[["installed","已安裝",live.length],["duplicates","重複檔案",scanned?dup.length:"未掃描"],["bin","待刪除",bin.length]].map(([key,title,n])=>{
    const b=btn(title+" · "+n,()=>setPage(key)); b.setAttribute("aria-pressed",String(key===page)); return b;
  }));
  const q=search.value.trim().toLowerCase();
  rows=source.filter(r=>(!kind.value||kind.value===r.kind)&&(!flags.value||r[flags.value])
    && [full(r),r.label,...r.tags].join(" ").toLowerCase().includes(q));
  const compare=(a,b)=>({name:()=>a.name.localeCompare(b.name),small:()=>a.size-b.size,time:()=>b.modified-a.modified,big:()=>b.size-a.size}[sort.value]());
  rows.sort((a,b)=>page==="duplicates" && a.group!==b.group ?
    compare({ ...a,name:a.groupName,modified:a.groupTime },{ ...b,name:b.groupName,modified:b.groupTime }) || a.group-b.group : compare(a,b));
  list.replaceChildren();
  if (!rows.length) list.append(el("p",{class:"mc-empty"},page==="duplicates"&&!scanned?"按「比對重複檔案」，逐組驗證相同大小的檔案。":page==="bin"&&!bin.length?"這裡只列出從模型管理移出的檔案。":"沒有符合條件的檔案"));
  for (const r of rows) {
    const check=el("input",{type:"checkbox",value:r.id,disabled:r.active,"aria-label":r.file,
      onchange:()=>{if(check.checked)selected.add(r.id);else selected.delete(r.id);sync();}});
    const pic=el("span",{class:"mc-pic"},({checkpoints:"CKPT",diffusion_models:"主模型",text_encoders:"文字",snapref_moss:"MOSS"})[r.kind] || r.label?.split("（")[0]?.slice(0,4) || "模型");
    if(r.preview){
      const src=r.preview.startsWith("/api/models/center/") ? r.preview+"&name="+encodeURIComponent(r.name):r.preview;
      const media=el(r.video?"video":"img",{src,muted:true,playsinline:true,preload:"metadata",loading:"lazy",alt:"",
        onerror:()=>media.remove()});
      pic.append(media);
    }
    list.append(el("label",{class:"mc-row"},check,pic,
      el("span",{class:"mc-copy"},el("b",{translate:"no"},r.file),
        el("small",{translate:"no",title:full(r)},full(r)),
        el("span",{class:"mc-tags"},[r.group && "重複組 "+r.group,r.label,...r.tags].filter(Boolean).map(t=>el("span",{},t)))),
      el("span",{class:"mc-size"},bytes(r.size),el("small",{},new Date(r.modified*1000).toLocaleDateString("zh-TW")))));
  }
  list.scrollTop=0;
  const all=el("input",{type:"checkbox",onchange:()=>{
    for(const input of list.querySelectorAll("input:enabled")){
      input.checked=all.checked;
      if(all.checked)selected.add(input.value);else selected.delete(input.value);
    }
    sync();
  }});
  bar.replaceChildren(el("label",{},all,"全選結果"),el("span",{}),
    page==="bin"?btn("復原",()=>confirmAction("restore")):btn("移到待刪除",()=>confirmAction("trash")),
    btn("永久刪除",()=>confirmAction("delete"),"warn"));
  sync();
}

function sync(){
  const available=rows.filter(r=>!r.active).length;
  const check=$("input",bar);
  check.checked=!!available&&selected.size===available;
  check.indeterminate=!!selected.size&&!check.checked;
  check.disabled=!available;
  $("span",bar).textContent="已選 "+selected.size+" / "+rows.length;
  for(const b of bar.querySelectorAll("button")) b.disabled=!selected.size;
  $("strong",stats.lastElementChild).textContent=bytes(sum(rows.filter(r=>selected.has(r.id))));
}

async function reload(message=""){
  const data=await api(url,{timeout:0});
  files=data.files; scanned=false; annotate();
  const previous=kind.value;
  const kinds=new Map(files.map(r=>[r.kind,r.label]));
  kind.replaceChildren(el("option",{value:""},"全部分類"),...[...kinds].map(([value,label])=>el("option",{value},label)));
  kind.value=kinds.has(previous)?previous:"";
  draw();
  status.textContent=message || (data.busy?"生成佇列忙碌，暫時無法搬移或刪除模型。":"容量依檔案大小估算。移到待刪除仍占空間，永久刪除才會釋放。");
}

async function task(label,fn){
  if(loading)return;
  loading=true; host.inert=true;status.textContent=label;
  try {await fn();} catch(e){status.textContent=e.message;toast(e.message,"err");}
  finally{loading=false;host.inert=false;}
}
export function show(refreshImages,section){
  if(!host)init(refreshImages);
  return shelf.show(section);
}
function readFiles(){
  return task("正在讀取模型清單…",()=>reload());
}

async function scanDuplicates(){
  await task("正在比對檔案…",async()=>{
    const live=files.filter(r=>!r.removed && r.size);
    const sizes=counts(live.map(r=>r.size));
    const targets=live.filter(r=>sizes.get(r.size)>1);
    const byHash=new Map();
    let failed=0;
    for(let i=0;i<targets.length;i+=12){
      status.textContent="正在比對 SHA-256 · "+i+" / "+targets.length;
      const result=await api(url,{json:{action:"hash",ids:targets.slice(i,i+12).map(r=>r.id)},timeout:0});
      failed+=result.errors.length;
      for(const item of result.done){
        if(!byHash.has(item.sha256))byHash.set(item.sha256,[]);
        byHash.get(item.sha256).push(item.id);
      }
    }
    for(const r of live)delete r.group;
    let group=0;
    for(const ids of byHash.values())if(ids.length>1){
      group++;
      const first=live.find(r=>r.id===ids[0]);
      for(const r of live)if(ids.includes(r.id))Object.assign(r,{group,groupName:first.name,groupTime:first.modified});
    }
    scanned=true;setPage("duplicates");
    status.textContent="找到 "+group+" 組內容相同的模型。請保留需要的路徑。"+(failed?"無法比對 "+failed+" 個檔案。":"");
  });
}

function confirmAction(action){
  const items=rows.filter(r=>selected.has(r.id));
  if(!items.length)return;
  const deleting=action==="delete", restore=action==="restore";
  const title=deleting?"永久刪除":restore?"復原":"移到待刪除";
  const warn=items.some(r=>r.listed || r.external);
  const allCopies=items.some(r=>r.group && files.every(f=>f.group!==r.group || selected.has(f.id)));
  const dialog=el("dialog",{id:"mc-confirm"});
  const accept=btn("確認"+title,async()=>{
    dialog.close();
    await task("正在處理…",async()=>{
      const result=await api(url,{json:{action,ids:items.map(r=>r.id),permanent:deleting},timeout:0});
      const message=title+"完成 "+result.done.length+" / "+items.length;
      await reload(message);
      if(result.errors.length){
        const names=new Map(items.map(r=>[r.id,r.name]));
        const failures=el("dialog",{class:"mc-confirm"},el("h3",{},message),
          el("ul",{},result.errors.map(e=>el("li",{},(names.get(e.id)||"檔案")+" · "+e.error))),
          btn("關閉",()=>failures.close()));
        failures.onclose=()=>failures.remove();
        document.body.append(failures);failures.showModal();
      }
      if(result.done.length)await app.refreshState();
    });
  },deleting?"warn":"go");
  const ack=el("input",{type:"checkbox",onchange:()=>{accept.disabled=!ack.checked;}});
  accept.disabled=deleting;
  dialog.className="mc-confirm";
  dialog.append(el("h3",{},title+" "+items.length+" 個模型？"),
    el("p",{},deleting?"預計最多釋放 "+bytes(sum(items))+"。檔案不經資源回收筒，無法復原。共用硬連結可能不釋放空間。":
      restore?"回到原資料夾，遇到同名檔會略過。":"可復原，檔案仍占用 "+bytes(sum(items))+"。移出後，使用這些模型的工作流可能無法執行。"),
    el("ul",{},items.map(r=>el("li",{},el("b",{},r.file+" · "+bytes(r.size)),el("small",{translate:"no"},full(r))))));
  if(allCopies&&!restore)dialog.append(el("p",{class:"mc-warn"},"至少有一組重複模型已選取全部副本，原位置將不保留任何一份。"));
  if(items.some(r=>r.chosen))dialog.append(el("p",{class:"mc-warn"},"包含生成頁目前選用的模型。"));
  if(warn&&!restore)dialog.append(el("p",{class:"mc-warn"},"包含安裝包依賴或外部共用模型，也可能影響其他工具。"));
  if(deleting)dialog.append(el("label",{},ack,"我確認要永久刪除清單中的檔案"));
  dialog.append(el("div",{class:"mc-head"},btn("取消",()=>dialog.close()),accept));
  dialog.onclose=()=>dialog.remove();
  document.body.append(dialog);dialog.showModal();
}
