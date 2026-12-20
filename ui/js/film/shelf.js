const $=id=>document.getElementById(id);
const tag=(t,v)=>{const e=document.createElement(t);e.textContent=v;return e};
let connection;
function db(){
 return connection??=new Promise((ok,fail)=>{
 const q=indexedDB.open("paintdeck.film.flows",1);
 q.onupgradeneeded=()=>{for(const k of ["items","files"])q.result.createObjectStore(k)};
 q.onsuccess=()=>ok(q.result);q.onerror=()=>fail(q.error)
 });
}
async function transaction(action,stores=["items"],mode="readwrite"){
 const t=(await db()).transaction(stores,mode);
 return new Promise((ok,fail)=>{
 const req=action(t.objectStore("items"),stores.length>1?t.objectStore("files"):null);
 t.oncomplete=()=>ok(req?.result);t.onabort=()=>fail(t.error||Error("寫入失敗"))
 });
}
function parse(file,save){
 return new Promise((ok,fail)=>{
 const worker=new Worker(new URL("./workflow-worker.js",import.meta.url),{type:"module"});
 const stop=()=>{clearTimeout(timer);worker.terminate()};
 const timer=setTimeout(()=>{stop();fail(Error("分析逾時，請分開匯入"))},60000);
 worker.onmessage=e=>{stop();if(e.data.error)fail(Error(e.data.error));else ok(e.data)};
 worker.onerror=e=>{stop();fail(Error(e.message||"工作流分析失敗"))};
 worker.postMessage({file,save})
 })
}
export function mountShelf({api,say,applyFlow}){
 let list="best",items=[],reverse=false;
 const run=fn=>async()=>{try{await fn()}catch(e){say(e.message)}};
 const button=(t,fn)=>{const b=tag("button",t);b.onclick=run(fn);return b};
 const pause=()=>["A","B"].forEach(k=>$("play"+k).pause());
 const source=o=>transaction((s,f)=>f.get(o.hash),["items","files"],"readonly");
 const select=async(o,group,other=null)=>{
 await transaction(s=>{
 if(group==="best"){
 const q=s.openCursor();q.onsuccess=()=>{const cur=q.result;if(!cur)return;
 if(cur.value.group==="best"&&cur.key!==o.hash)cur.update({...cur.value,group:"archive"});
 cur.continue()}
 }
 s.put({...o,group},o.hash);if(other)s.put({...other,group:"archive"},other.hash)
 });
 list=group;await refresh();say("已更新，其他版本與原檔仍保留。")
 };
 async function importFiles(files){
 list="new";let added=0,duplicates=0;const errors=[];
 for(const file of files){
 try{
 say("分析中 · "+file.name);
 const {hash,info}=await parse(file,false);
 let exists=false;
 await transaction((s,f)=>{
 const r=s.get(hash);r.onsuccess=()=>{if(r.result){exists=true;list=r.result.group;return}
 s.add({name:file.name,hash,info,group:"new",at:Date.now()},hash);f.add(file,hash)}
 },["items","files"]);
 if(exists)duplicates++;else added++;
 }catch(e){errors.push(file.name+"："+e.message)}
 }
 if(added)list="new";await refresh();say(["新增 "+added+" 套，已合併 "+duplicates+" 份重複檔",...errors].join(" ／ "))
 }
 function inspectItem(o){
 const x=o.info,c=x.controls,box=$("analysis"),rows=structuredClone(o.edited||x.loras);
 box.replaceChildren(tag("h3",o.name),tag("p",x.format+" · "+x.total+" 節點宣告 · "+x.subgraphs+" 子圖 · "+(x.two?"2D 雙輪":"請核對生成路徑")));
 const summary=[c.duration?c.duration+" 秒":"",c.ratio,c.sampler,c.steps?c.steps+" 步":"",x.first?"首圖引導":"",...x.notes].filter(Boolean);
 box.append(tag("p",summary.join(" · ")));
 const deps=tag("details","");deps.append(tag("summary","模型 "+x.models.length+" 筆 ／ 外掛線索 "+x.ext.length+" 組"));
 for(const t of [...x.models.map(m=>m.type+" · "+m.file),...x.ext])deps.append(tag("p",t));box.append(deps);
 const details=tag("details",""),title=tag("summary","");details.append(title);box.append(details);
 const count=()=>title.textContent="LoRA 配方 · "+rows.filter(r=>r.on&&r.strength!==0).length+" / "+rows.length+" 啟用";
 count();
 for(const r of rows){
 const line=tag("label",""),on=tag("input",""),value=tag("input","");line.className="weight";
 on.type="checkbox";on.checked=r.on;on.onchange=()=>{r.on=on.checked;count()};
 value.type="number";value.step="0.01";value.value=r.strength??"";value.oninput=()=>{r.strength=value.valueAsNumber;count()};
 line.append(on,tag("span",r.name),value);details.append(line)
 }
 details.append(button("儲存配方",async()=>{if(rows.some(r=>!Number.isFinite(r.strength)))throw Error("請核對強度");o.edited=rows;await transaction(s=>s.put(o,o.hash));say("配方已保存，原檔未修改")}));
 const actions=tag("div","");actions.className="labRow";
 const assets=tag("div","");
 actions.append(button("檢查與補齊元件",async()=>{
   const input=()=>({models:[...x.models.map(m=>m.file),...rows.filter(r=>r.on&&r.strength!==0).map(r=>r.name)],nodes:x.ext});
   const before=input();
   say("比對已安裝檔案…");
   const r=await api("/api/film/dependencies",{json:before});
   assets.replaceChildren(tag("p","找到 "+r.installed.length+" 項。"+(r.unknown.length?"待核對："+r.unknown.join("、"):"")));
   say("已比對模型與節點");
   if(!r.needed.length)return;
   const gb=(r.needed.reduce((n,a)=>n+a.size,0)/1e9).toFixed(2);
   for(const a of r.needed)assets.append(tag("p",a.name+" · "+(a.size/1e6).toFixed(1)+" MB"+(a.node?" · "+a.source:"")));
   const start=button("下載並安裝 · "+gb+" GB",async()=>{
    if(JSON.stringify(before)!==JSON.stringify(input()))throw Error("配方有變，請先重新檢查");
    if(!confirm("安裝所列模型與外掛？外掛是可執行程式，僅安裝上述已固定版本的來源。安裝後須重啟 ComfyUI 並核對相依套件。"))return;
    start.disabled=true;
    try{
     say("背景安裝中，可繼續工作。進度在下載清單。");
     await api("/api/film/dependencies",{json:{...before,install:true},timeout:0});
     say("已完成已知項目，請重啟 ComfyUI 後核對節點。");assets.replaceChildren()
    }finally{start.disabled=false}
   });assets.append(start)
 }));box.append(assets);
 actions.append(button("只套用 LoRA",()=>applyFlow(x,rows,"lora")));
 if(x.h3&&!x.first)actions.append(button("另建 Tela 近似設定",()=>applyFlow(x,rows,"tela")));
 actions.append(button("匯入原流程",async()=>{
 say("核對原始節點…");
 const data=await parse(await source(o),true);
 const result=await api("/api/video/workflows",{json:{name:o.hash.slice(0,10)+"-"+o.name.replace(/\.json$/i,""),...data}});
 say((result.workflow?.error?"須補欄位："+result.workflow.error:"已加入自訂影片工作流。")+(result.warnings||[]).join("；"))
 }),button("匯出原檔",async()=>{
 const a=tag("a","");a.href=URL.createObjectURL(await source(o));a.download=o.name;a.click();setTimeout(()=>URL.revokeObjectURL(a.href),5000)
 }));
 box.append(actions,tag("small","配方存放在目前瀏覽器。原流程需要 ComfyUI 對應節點，修改過的 LoRA 只用於套用配方。"));
 }
 async function refresh(){
 items=(await transaction(s=>s.getAll(),["items"],"readonly")).sort((a,b)=>b.at-a.at);
 const shown=items.filter(x=>x.group===list);
 for(const b of document.querySelectorAll("#poolTabs button"))b.setAttribute("aria-pressed",list===b.dataset.list);
 const shelf=$("flowShelf");shelf.replaceChildren();$("analysis").replaceChildren();
 if(!shown.length)shelf.append(tag("p",list==="best"?"尚未選出首選。匯入後在候選區比較。":"目前沒有項目"));
 for(const o of shown){
 const e=tag("div","");e.className="labFlow";e.append(button(o.name,()=>inspectItem(o)));
 if(list!=="best"&&list!=="archive")e.append(button("設為首選",()=>select(o,"best")));
 e.append(button(list==="archive"?"還原":"封存",()=>select(o,list==="archive"?"new":"archive")));shelf.append(e)
 }
 if(shown.length)inspectItem(shown[0]);
 for(const k of ["A","B"]){
 const sel=$("choice"+k);sel.replaceChildren(...items.filter(o=>o.group!=="archive").map(o=>new Option(o.name,o.hash)));
 sel.selectedIndex=k==="A"?0:1
 }
 }
 for(const b of document.querySelectorAll("#poolTabs button"))b.onclick=run(()=>{list=b.dataset.list;return refresh()});
 $("flowPick").onchange=run(async()=>{const files=[...$("flowPick").files];$("flowPick").value="";await importFiles(files)});
 $("flows").ondragover=e=>e.preventDefault();
 $("flows").ondrop=e=>{e.preventDefault();run(()=>importFiles([...e.dataTransfer.files]))()};
 const players=[$("playA"),$("playB")];
 for(const [i,k] of ["A","B"].entries()){
 $("video"+k).onchange=()=>{const f=$("video"+k).files[0];if(!f)return;const v=players[i];if(v.src)URL.revokeObjectURL(v.src);v.src=URL.createObjectURL(f)}
 }
 $("abPlay").onclick=run(async()=>{
 if(players.some(v=>!v.readyState))throw Error("請分別選擇兩支可播放的試片");
 reverse=crypto.getRandomValues(new Uint8Array(1))[0]%2===1;
 players[0].style.order=reverse?"2":"0";players[1].style.order="1";
 $("choiceA").parentElement.parentElement.hidden=true;
 await Promise.all(players.map(v=>{v.currentTime=0;return v.play()}))
 });
 $("abPause").onclick=pause;
 $("abPause").insertAdjacentElement("afterend",button("重選試片",()=>{
    pause();reverse=false;players.forEach(v=>v.style.order="0");$("choiceA").parentElement.parentElement.hidden=false;
 }));
 $("abStep").onclick=()=>{pause();const t=players[0].currentTime+1/24;for(const v of players)v.currentTime=t};
 for(const [i,key] of ["keepA","keepB","neither"].entries())$(key).onclick=run(async()=>{
 const pair=["A","B"].map(k=>items.find(o=>o.hash===$("choice"+k).value));
 if(pair.includes(undefined)||pair[0]===pair[1]||players.some(v=>!v.readyState))throw Error("請先選兩套不同的工作流和試片");
 pause();if(reverse)pair.reverse();
 if(i===1)pair.reverse();
 await select(pair[0],i===2?"archive":"best",pair[1]);$("choiceA").parentElement.parentElement.hidden=false;
 say(i===2?"兩套都已封存":"首選 · "+pair[0].name);
 for(const v of players){URL.revokeObjectURL(v.src);v.removeAttribute("src");v.load()}
 $("videoA").value=$("videoB").value=""
 });
 return {refresh:run(refresh),pause}
}
