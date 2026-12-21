import {store,toast,api,el} from './util.js';
import {app} from './state.js';
import * as gen from './gen.js';
import {click} from './deck.js';
import * as queue from './queue.js';
const id=k=>document.getElementById(k),root=document.documentElement,page=id('page-gen');
const zh=(a,b)=>root.lang.startsWith('en')?b:a;
const button=(label,title,action)=>el('button',{type:'button',class:'mx-key',title,'aria-label':title,onclick:action},label);
const reduce=matchMedia('(prefers-reduced-motion:reduce)');
const motion=()=>!reduce.matches&&!id('studioQuiet').checked;
const text=(e,s)=>{s=String(s);if(e.textContent!==s)e.textContent=s};
const pair=n=>String(n).padStart(2,'0');
const time=n=>Number.isFinite(n)&&n>=0?pair(Math.floor(n/60))+':'+pair(Math.floor(n%60)):'--:--';
const measure=(x,min,max)=>Math.min(max,Math.max(min,x));
const well=id('modelWell'), select=id('model');
const tag=el('span',{class:'aw-model-tag','aria-hidden':'true'});
well.prepend(tag);
function syncModel(){
 const index=Array.from(select.options).filter(o=>o.value&&!o.disabled).indexOf(select.selectedOptions[0]);
 text(tag,'MODEL  /  '+(index<0?'—':pair(index+1)));const label=select.selectedOptions[0]?.textContent.trim()||'';if(select.title!==label)select.title=label;
}
new MutationObserver(syncModel).observe(select,{childList:true,subtree:true});
select.addEventListener('change',syncModel);syncModel();
const handle=well.querySelector('.cart-reels');
handle.title=zh('開啟模型清單','Choose model');
well.addEventListener('click',e=>{
 if(select.disabled||e.target.closest('select,button'))return;
 const picker=well.querySelector('.pick-native-button');
 if(picker&&!picker.disabled){picker.click();return}
 select.focus();if(select.showPicker){try{select.showPicker()}catch{select.focus()}}
});
const meter=el('div',{id:'awInstrument','aria-live':'off'});
meter.innerHTML='<button id="awSignal" type="button"><i></i><strong></strong></button><span class="aw-index">AW • 02</span><div class="aw-pair"><span>GPU</span><i><b></b></i><output>—</output></div><div class="aw-pair"><span>VRAM</span><i><b></b></i><output>—</output></div><div class="aw-motion"><i></i><i></i></div><span class="aw-flex"></span><span class="aw-steps"><small>STEP</small><b>— / —</b></span><span class="aw-time"><small>ETA</small><b>--:--</b></span><button type="button" id="awWait"><small>QUEUE</small><b>00</b></button>';
id('osdl').parentElement.prepend(meter);
const fields=meter.querySelectorAll('.aw-pair');
id('awSignal').title=zh('查看系統狀態','System status');
id('awSignal').onclick=()=>id('sysBtn').click();
id('awWait').onclick=()=>id('queueInfo').click();id('awWait').title=zh('開啟任務','Jobs');
meter.querySelector('.aw-index').textContent='SYSTEM';
function gauge(box,n,title){
 const good=Number.isFinite(n);
 box.querySelector('b').style.width=(good?measure(n,0,100):0)+'%';
 text(box.querySelector('output'),good?Math.round(n)+'%':'—');
 box.title=title;box.classList.toggle('hot',good&&n>=95)
}

let disconnected=false,online=app.state?.online,active=null,terminal=null,expiry=0,stamp=0,lastGPU=0;
function sensors(data){
 const v=data?.vram;
 if(data)online=data.online;
 const chip=v?.name?.match(/(?:RTX|GTX|RX)\s*\d+(?:\s*(?:Ti|SUPER))?/i)?.[0];
 text(meter.querySelector('.aw-index'),chip||'SYSTEM');
 if(Number.isFinite(v?.load)){lastGPU=Date.now();gauge(fields[0],v.load,v.name||'GPU')}
 gauge(fields[1],v?.total>0&&Number.isFinite(v.free)?100*(v.total-v.free)/v.total:null,v?.name||'VRAM');
 if(!data)online=false;
}
document.addEventListener('aw:sensors',e=>sensors(e.detail));
api('/api/system').then(sensors,()=>sensors(null));
async function gpu(){
 if(document.hidden||!['8196','8197'].includes(location.port))return;
 try{
 const r=await fetch('/static/aw-meter.json?t='+Date.now(),{cache:'no-store'});
 if(!r.ok)throw Error('GPU');
 const all=await r.json(),v=all.find(x=>x.index===0);
 if(!v||Date.now()-v.time>12000)throw Error('stale');
 lastGPU=v.time;gauge(fields[0],v.load,'GPU 0'+(v.temp!=null?' · '+v.temp+' °C':''))
 }catch{gauge(fields[0],null,zh('沒有即時讀值','No telemetry'))}
}
gpu();setInterval(gpu,4000);
const status={off:['離線','OFFLINE'],ready:['待機','READY'],queue:['排隊','QUEUED'],work:['執行中','RUN'],load:['準備中','PREP'],error:['失敗','ERROR'],done:['完成','DONE'],cancelled:['取消','STOP']};
function terminalState(s){terminal=s;expiry=Date.now()+(s==='error'?12000:3200)}
function paint(){
 const now=Date.now();
 if(now-lastGPU>14000)gauge(fields[0],null,zh('讀值已過期','No live data'));
 const queueCount=Number(id('qcnt').textContent)||0;
 const state=disconnected||online===false?'off':active?(active.max?'work':'load'):terminal&&now<expiry?terminal:queueCount?'queue':'ready';
 if(root.dataset.drive!==state){root.dataset.drive=state;text(id('awSignal').querySelector('strong'),zh(...status[state]))}
 const moving=state==='load'||state==='work';
 const step=active?.max>0&&moving;
 text(meter.querySelector('.aw-steps b'),step?pair(active.value)+' / '+pair(active.max):'— / —');
 text(id('awWait').querySelector('b'),pair(queueCount));
 const left=active?.remaining,age=(now-stamp)/1000;
 text(meter.querySelector('.aw-time b'),step&&left!=null&&left>=age?time(Math.ceil(left-age)):'--:--');
 const percent=step?measure(active.value/active.max*100,0,100):0;
 meter.style.setProperty('--sampled',percent+'%');
 id('genBtn').setAttribute('aria-busy',String(moving));
 if(active?.model)meter.title=active.model;else meter.removeAttribute('title');
 const busy=state==='load'||state==='work';well.classList.toggle('aw-engaged',busy);

}
const ended=new Set();
document.addEventListener('aw:transport',e=>{
 const m=e.detail;
 if(m.type==='disconnect'){disconnected=true;active=null}
 if(m.type==='comfy'||m.type==='hello'){disconnected=false;online=m.online;if(!online)active=null}
 if(m.type==='queue'){online=true;if(!m.remaining)active=null}
 if(m.type==='start'){ended.delete(m.job);online=true;active={id:m.job};terminal=null;stamp=Date.now()}
 if(m.type==='progress'&&m.max>0&&!ended.has(m.job)){
 const prev=active,now=Date.now();
 const valid=prev&&prev.id===m.job&&prev.max===m.max&&m.value>prev.value;
 const next=valid?(now-stamp)/1000/(m.value-prev.value):null;
 const rate=valid&&prev.rate?prev.rate*.7+next*.3:next;
 active={id:m.job,value:m.value,max:m.max,rate,remaining:rate?(m.max-m.value)*rate:null,model:prev?.model};stamp=now;terminal=null
 }
 if(m.type==='finish'){
 ended.add(m.job);if(ended.size>80)ended.delete(ended.values().next().value);
 if(!active||m.job===active.id){active=null;terminalState(m.status==='error'?'error':m.status==='cancelled'||m.status==='lost'?'cancelled':'done')}
 }
 paint()
});
queue.onJobs(jobs=>{
 const progress=queue.readTransport();
 if(progress&&!ended.has(progress.id)&&(!active||active.id!==progress.id||!active.max)){
 active=progress;stamp=Date.now()
 }else if(active&&!progress&&jobs.some(j=>j.id===active.id&&!['running','queued'].includes(j.status)))active=null;
 paint()
});
new MutationObserver(paint).observe(id('qcnt'),{childList:true,characterData:true,subtree:true});
paint();setInterval(()=>{if(!document.hidden){paint();syncModel()}},1000);
const errorTimers=new Map();
new MutationObserver(entries=>{
 for(const entry of entries)for(const child of entry.addedNodes){
  if(!child.classList?.contains('err'))continue;
  const message=child.textContent;
  const target=/LoRA/i.test(message)?document.querySelector('[data-cap=lora]'):/參考圖|圖片用途|人物|多餘圖片/.test(message)?id('mxRef'):/模型|GGUF|VAE/.test(message)?well:/ComfyUI|伺服器/.test(message)?id('statusStrip'):null;
  if(target){
   target.classList.add('aw-fault');clearTimeout(errorTimers.get(target));errorTimers.set(target,setTimeout(()=>{target.classList.remove('aw-fault');errorTimers.delete(target)},8500))
  }
 }
}).observe(id('toasts'),{childList:true});
const localTabs={gen:'IMAGE',taglib:'CAST',director:'STUDIO',comic:'LAYOUT',agent:'COMMS',gallery:'LIGHTBOX',assets:'ARCHIVE',posewear:'POSE',booru:'BROWSE',modelcenter:'BANK',loras:'RACK',civitai:'LINK',train:'LAB',api:'ROUTING',settings:'SERVICE'};
const bank=el('span',{id:'awBank','aria-hidden':'true'});id('topPage').after(bank);
function updateBank(){
 const name=document.querySelector('#tabs .pkey.on')?.dataset.page||app.page;
 root.dataset.station=name;text(bank,localTabs[name]||'AW');
 bank.title=id('topPage').textContent;
}
new MutationObserver(updateBank).observe(id('tabs'),{subtree:true,attributes:true,attributeFilter:['aria-current']});updateBank();
const img=id('viewImg'),strip=id('strip');
const slide=(elem,frames,duration=205)=>{if(motion()&&elem.getClientRects().length)elem.animate(frames,{duration,easing:'cubic-bezier(.2,.7,.2,1)'})};
let prevImage='';
img.addEventListener('load',()=>{
 if(!img.src||img.src.startsWith('blob:')||prevImage===img.src)return;
 if(prevImage&&!document.hidden&&img.getClientRects().length)click('shutter');
 prevImage=img.src;
 slide(img,[{transform:'translateY(-10px)',opacity:.32},{transform:'translateY(1px)',opacity:1,offset:.83},{transform:'none'}]);syncFilm()
});
const track=id('mxFilm')||page.querySelector('.studio-film');
const filmBar=el('div',{class:'aw-filmbar'});
const indexLabel=el('b',{},'00');
const mark=button('☆',zh('標記目前底片','Flag frame'),()=>{const n=gen.S.current?.id;if(n==null)return;marked.has(n)?marked.delete(n):marked.add(n);store.set('awFlags',[...marked].slice(-500));syncFilm()});
const just=button(zh('只看標記','Flagged'),zh('切換標記篩選','Toggle filter'),()=>{only=!only;syncFilm()});
const marked=new Set(store.get('awFlags',[]));let only=false,drag=null;
const branchMenu=button(zh('分支','Branch'),zh('以目前成品開分支或取回草稿','Start a new branch'),branches);
filmBar.append(indexLabel,mark,just,branchMenu);track.prepend(filmBar);
const order=[];
const byID=()=>Array.from(strip.querySelectorAll('img[data-id]'));
function syncFilm(){
 const slides=byID(), ids=new Set(slides.map(x=>x.dataset.id)),selected=gen.S.current?.id;
 for(let n=order.length-1;n>=0;n--)if(!ids.has(order[n]))order.splice(n,1);
 const known=new Set(order);const fresh=slides.map(x=>x.dataset.id).filter(k=>!known.has(k));order.unshift(...fresh);
 const positions=new Map(order.map((k,i)=>[k,i]));
 const total=slides.filter(x=>marked.has(+x.dataset.id)).length;
 if(!total||!page.classList.contains('stage-split')||!page.classList.contains('mx'))only=false;
 for(const el of slides){
 const key=el.dataset.id,isMarked=marked.has(+key);
 el.style.order=positions.get(key)+1;el.classList.toggle('aw-flag',isMarked);
 el.classList.toggle('aw-skip',only&&!isMarked);
 el.title=(isMarked?'★ ':'')+'#'+key+' · '+zh('拖曳排序，雙擊標記','Drag to sort, double-click to flag');
 el.draggable=true;
 }
 text(indexLabel,pair(only?total:slides.length)+' / '+pair(total)+' ★');
 indexLabel.title=zh('顯示張數／已標記張數','Visible / flagged');
 mark.disabled=!slides.some(x=>+x.dataset.id===selected);text(mark,marked.has(selected)?'★':'☆');
 just.disabled=!total;just.classList.toggle('on',only);
}
new MutationObserver(syncFilm).observe(strip,{childList:true});
new MutationObserver(syncFilm).observe(page,{attributes:true,attributeFilter:['class']});
strip.addEventListener('dblclick',e=>{if(e.target.matches('img[data-id]'))mark.click()});
strip.addEventListener('dragstart',e=>{if(!e.target.matches('img[data-id]'))return;drag=e.target.dataset.id;e.dataTransfer.effectAllowed='copyMove';e.dataTransfer.setData('text/uri-list',e.target.src)});
strip.addEventListener('dragover',e=>{if(drag&&e.target.matches('img[data-id]')){e.preventDefault();e.dataTransfer.dropEffect='move'}});
strip.addEventListener('drop',e=>{if(!drag||!e.target.matches('img[data-id]'))return;e.preventDefault();e.stopPropagation();
 const a=order.indexOf(drag),b=order.indexOf(e.target.dataset.id);if(a>=0&&b>=0){order.splice(a,1);order.splice(b,0,drag);syncFilm()}drag=null});
strip.addEventListener('dragend',()=>{drag=null});
strip.addEventListener('click',()=>requestAnimationFrame(syncFilm));syncFilm();
function browse(dir){
 const items=byID().filter(i=>!i.classList.contains('aw-skip')).sort((a,b)=>Number(a.style.order)-Number(b.style.order));
 const pos=items.findIndex(e=>e.classList.contains('sel'));if(!items.length)return;
 const target=items[(pos<0?0:pos+dir+items.length)%items.length];target.click();target.scrollIntoView({block:'nearest',inline:'nearest'})
}
const branchKey='aw_deckBranches_v1';
function readBranches(){
 try{
  const list=JSON.parse(localStorage.getItem(branchKey)||'[]');
  return Array.isArray(list)?list.filter(x=>x?.form&&typeof x.form==='object'&&typeof x.stamp==='string').slice(0,16):[];
 }catch{return []}
}
let sessions=readBranches();
function persistBranches(){
 try{localStorage.setItem(branchKey,JSON.stringify(sessions))}
 catch{toast(zh('瀏覽器儲存空間不足，這次變更只保留到關閉頁面','Storage unavailable. Changes are temporary.'),'err')}
}
window.addEventListener('storage',e=>{if(e.key===branchKey||e.key===null){sessions=readBranches();if(modal.open)branches()}});
const modal=el('dialog',{id:'awBranches'});document.body.append(modal);
function branches(){
 const current=gen.S.current, eligible=!!(current&&img.getClientRects().length&&img.naturalWidth&&!img.src.startsWith('blob:'));
 const title=el('h3',{},zh('創作分支','Branches'),button('×',zh('關閉','Close'),()=>modal.close()));
 const save=()=>{sessions.unshift({stamp:new Date().toLocaleString(),form:gen.captureDeckBranch(),source:gen.S.current?.id});if(sessions.length>16)sessions.pop();persistBranches()};
 const fork=button(zh('以這張為底圖','Use image'),zh('暫存草稿並設為底圖','Snapshot and use as input'),async()=>{
   if(!eligible)return;fork.disabled=true;
   try{const source=await api('/api/to_input',{json:{id:current.id}});save();gen.useInput('img2img',source);modal.close();toast(zh('已暫存原草稿，從這張開始改圖','Draft saved. Editing image.'))}
   catch(e){toast(e.message,'err')}finally{fork.disabled=false}
 });
 fork.disabled=!eligible;
 const keep=button(zh('暫存目前草稿','Save draft'),zh('暫存參數與提示詞','Store current draft'),()=>{save();branches()});
 modal.replaceChildren(title,el('p',{},zh('切換前會保留當前草稿。本機瀏覽器保留最近 16 份，底圖沿用原檔。','Up to 16 drafts in this browser. Source files must remain available.')),el('div',{class:'aw-row'},fork,keep));
 for(const s of sessions){
  const row=el('div',{class:'aw-row'},el('span',{},s.stamp+' · '+(s.source?'#'+s.source:'—')+' · '+(s.form.prompt||s.form.model||'').slice(0,54)));
  row.append(button(zh('取回','Recall'),zh('還原草稿','Restore draft'),()=>{const back=gen.captureDeckBranch();save();try{gen.restoreDeckBranch(s.form);syncModel();modal.close()}catch(e){gen.restoreDeckBranch(back);toast(e.message,'err')}}));
  row.append(button(zh('刪除','Delete'),zh('刪除這份分支','Delete this draft'),()=>{
   const index=sessions.indexOf(s);if(index<0)return;
   sessions.splice(index,1);persistBranches();branches()
  }));
  modal.append(row)
 }
 if(!modal.open)modal.showModal()
}
const screen=el('div',{id:'awFocusKeys'});
const exit=()=>{if(page.classList.contains('studio-focus'))id('studioFocus').click()};
screen.append(button('◀',zh('前張','Previous'),()=>browse(-1)),button('▶',zh('後張','Next'),()=>browse(1)),button('☆',zh('收藏','Favorite'),()=>document.querySelector('#viewActions [data-act=fav]')?.click()),button(zh('比較','Compare'),zh('固定與解除比較','Compare'),()=>{const pin=id('mxFixed').hidden;id('mxCompare').click();if(pin&&!id('mxFixed').hidden)browse(1)}),button(zh('分支','Branch'),zh('分支','Branch'),()=>{exit();branches()}),button(zh('返回','Back'),zh('退出專注','Leave focus'),exit));
id('viewer').append(screen);
const [back,forward,heart,compareKey]=screen.querySelectorAll('button');
function reflect(){
 const original=document.querySelector('#viewActions [data-act=fav]');
 heart.disabled=!original||original.disabled||!gen.S.current;
 text(heart,gen.S.current?.fav?'★':'☆');
 heart.classList.toggle('on',!!gen.S.current?.fav);
 compareKey.disabled=id('mxCompare').disabled;
 text(compareKey,id('mxFixed').hidden?zh('比較','Compare'):zh('結束比較','End compare'));
 back.disabled=forward.disabled=!strip.querySelector('img:not(.aw-skip)')
}
new MutationObserver(reflect).observe(id('viewActions'),{childList:true,subtree:true,attributes:true,attributeFilter:['disabled','class']});
new MutationObserver(reflect).observe(id('mxFixed'),{attributes:true,attributeFilter:['hidden']});
new MutationObserver(reflect).observe(strip,{childList:true,subtree:true,attributes:true,attributeFilter:['class']});
reflect();
document.addEventListener('keydown',e=>{
 if(!page.classList.contains('studio-focus')||!page.classList.contains('on')||document.querySelector('dialog[open],.modal:not([hidden]),.cap-pop')||e.target.closest('input,textarea,select,[contenteditable]')||e.ctrlKey||e.altKey)return;
 if(e.key==='ArrowLeft'||e.key==='ArrowRight'){e.preventDefault();browse(e.key==='ArrowLeft'?-1:1)}
});
const loraStack=id('loraStack');
let installed=0;
const observeRack=()=>{
 const rows=loraStack.querySelectorAll('.lora-item');
 if(rows.length>installed&&installed>=0&&rows[rows.length-1].getClientRects().length){
  click('cassette');slide(rows[rows.length-1],[{opacity:0,transform:'translateX(20px)'},{opacity:1,transform:'translateX(0)'}])
 }
 installed=rows.length
};
new MutationObserver(observeRack).observe(loraStack,{childList:true});
document.addEventListener('click',e=>{
 const chip=e.target.closest('[data-cap=lora]');
 if(!chip||chip.getAttribute('aria-expanded')!=='true')return;
 const pop=id(chip.getAttribute('aria-controls'));if(!pop)return;
 pop.classList.add('aw-rack');slide(pop,[{opacity:.3,transform:'translateY(16px)'},{opacity:1,transform:'none'}])
});
