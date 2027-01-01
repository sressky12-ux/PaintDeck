// Use existing controls and event handlers. No duplicate generation state.
import {store} from './util.js';
const get=id=>document.getElementById(id);
const page=get('page-gen'), root=document.documentElement;
const lang=(a,b)=>root.lang.startsWith('en')?b:a;
function button(label,handler,cls='mx-key'){
 const el=document.createElement('button');el.type='button';el.className=cls;el.textContent=label;el.onclick=handler;return el
}
const wide=matchMedia('(min-width:901px)');
const rail=document.createElement('div');rail.id='mxRail';page.append(rail);
const switcher=button('',()=>{store.set('awConsole',!page.classList.contains('mx'));sync()},'mx-key mx-switch');
get('stageModes').append(switcher);
function sync(){
 const value=store.get('awConsole',true);
 page.classList.toggle('mx',value);
 switcher.textContent=value?lang('分欄','Columns'):lang('工作台','Studio');
 switcher.title=lang('切換布局，保留目前控制與內容','Switch layout');
 if((!wide.matches||!value)&&get('mxFixed'))releaseCompare();
 const first=get('stageTabPrompt');first.textContent=value&&wide.matches?lang('生成紀錄','History'):lang('提示詞','Prompt');
 first.setAttribute('aria-controls',value&&wide.matches?'mxFilm':'stagePanePrompt');
 page.querySelector('.studio-film').id='mxFilm';
 (get('stageTabTasks').getAttribute('aria-selected')==='true'?get('stageTabTasks'):first).click();
}
wide.addEventListener('change',sync);
const left=page.querySelector('[data-zone="left"]');
function reveal(id,focus=false){
 const item=get(id);if(!item||item.hidden)return;
 if(left.contains(item)&&left.classList.contains('collapsed'))left.querySelector('.dock-rail')?.click();
 const panel=item.closest('.dock-panel');
 if(panel?.classList.contains('folded'))panel.querySelector('.dock-fold')?.click();
 requestAnimationFrame(()=>{item.scrollIntoView({block:'start',inline:'nearest'});if(focus)item.focus({preventScroll:true})})
}
function add(id,title,fn){const b=button(title,fn);b.id='mx'+id;rail.append(b);return b}
add('Models',lang('模型','Model'),()=>reveal('modelBox'));
const reference=add('Ref',lang('圖片參考','Reference'),()=>{
 if(get('refBox').hidden&&get('initBox').hidden)get('modeSeg').querySelector('[data-mode="img2img"]')?.click();
 reveal(!get('refBox').hidden?'refBox':!get('initBox').hidden?'initBox':'modelBox')
});
const size=add('Size',lang('尺寸','Size'),()=>{const panel=page.querySelector('[data-dock="params"]');if(panel){if(!panel.id)panel.id='mxParams';reveal(panel.id)}});
const tray=add('Tray',lang('片匣','Slides'),()=>reveal('refTray'));
const people=add('People',lang('角色記憶','Cast'),()=>get('mxPersonButton')?.click());
add('Assets',lang('資產','Assets'),()=>get('stageAssets').click());
add('Random',lang('隨機提示詞','Random'),()=>get('tabs').querySelector('[data-page=taglib]').click());
const spring=document.createElement('span');spring.className='mx-spring';rail.append(spring);
function counts(){
 const k=get('krefPanel');people.hidden=!(k&&!k.hidden&&k.querySelector('#mxPersonButton'));
 tray.hidden=get('refBox').hidden||!get('refTray').querySelector('.pic-row');
 const n=get('refTray').querySelectorAll('.pic-row').length;
 reference.textContent=(page.classList.contains('aw-krea')?lang('Krea 2 參考','Krea 2 Ref'):lang('圖片參考','References'))+(n?'  '+n:'');
 size.textContent=lang('尺寸','Size')+(!get('sizeBox').hidden?'  '+get('width').value+' × '+get('height').value:'');
}
// Derived controls are bound to the live Krea option lists, never guessed numeric ranges.
function attachFaders(){
 const panel=get('krefPanel');if(!panel||panel.hidden||get('refBox').hidden)return;
 const mode=panel.querySelector('[data-krea-key=mode]')?.value;
 const keys={compose:['power','scene','clothes'],scene:['power','scene'],outfit:['power','clothes'],identity:['power'],angles:['power'],edit:['scene']}[mode]||[];
 const cards=get('refTray').querySelectorAll('.pic-row');
 keys.forEach((key,i)=>{
  const card=cards[i],control=panel.querySelector('[data-krea-key='+key+']');
  if(!control||!card||card.classList.contains('excess'))return;
  const old=card.querySelector('.mx-fader');
  if(old?.source===control)return;
  old?.remove();
  const line=document.createElement('label'),input=document.createElement('input'),out=document.createElement('output');
  line.className='pic-strength mx-fader';line.source=control;line.title=control.getAttribute('aria-label');
  const ordered=Array.from(control.options).sort((a,b)=>Number(a.value)-Number(b.value));
  input.type='range';input.min=0;input.max=ordered.length-1;input.step=1;input.value=ordered.findIndex(o=>o.selected);
  input.setAttribute('aria-label',line.title);
  const read=()=>{out.textContent=ordered[input.value].textContent;input.setAttribute('aria-valuetext',out.textContent)};
  read();input.oninput=read;
  input.onchange=()=>{if(!control.isConnected)return;const focus=document.activeElement===input;
    control.value=ordered[input.value].value;control.dispatchEvent(new Event('change',{bubbles:true}));
    if(focus)requestAnimationFrame(()=>get('refTray').querySelectorAll('.pic-row')[i]?.querySelector('.mx-fader input')?.focus({preventScroll:true}))
  };
  line.append(input,out);card.append(line)
 })
}
const observe=new MutationObserver(()=>{counts();attachFaders()});
for(const el of [get('refBox'),get('sizeInfo'),get('sizeBox')])observe.observe(el,{childList:true,subtree:true,attributes:true,attributeFilter:['hidden']});
page.addEventListener('change',counts);counts();

// Keep the native fields and their listeners when changing workspaces.
const sourceDeck=document.createElement('aside'),box=get('refBox'),strength=get('denoiseBox');
sourceDeck.id='awSource';sourceDeck.hidden=true;page.append(sourceDeck);
const home=document.createComment('refBox'),slot=document.createComment('denoiseBox');
box.before(home);strength.before(slot);
const sourceTitle=box.querySelector('.ref-title strong');
const quick=button('Krea 2 參考',()=>{
 if(box.hidden)get('modeSeg').querySelector('[data-mode=img2img]').click();
 requestAnimationFrame(()=>{placeSource();reveal('refBox');sourceDeck.scrollTop=0;if(!wide.matches)requestAnimationFrame(()=>sourceTitle.scrollIntoView({block:'start'}))})
});
quick.id='krLaunch';get('modelWell').after(quick);
function placeSource(){
 const open=!box.hidden&&page.classList.contains('mx');
 const docked=open&&wide.matches&&page.classList.contains('stage-split');
 sourceDeck.hidden=!docked;
 if(docked){
   if(box.parentNode!==sourceDeck){sourceDeck.append(box);sourceDeck.scrollTop=0}
 }else if(box.previousSibling!==home)home.after(box);
 if(open){
   if(strength.parentNode!==box)box.querySelector('.ref-title').after(strength);
 }else if(strength.previousSibling!==slot)slot.after(strength);
 const k=page.classList.contains('aw-krea');
 const name=k?'Krea 2  /  '+lang('圖片參考','Reference'):lang('圖片參考','Reference');
 if(sourceTitle.textContent!==name)sourceTitle.textContent=name;
 quick.hidden=!k||docked;
 counts();
}
const sourceWatch=new MutationObserver(placeSource);
sourceWatch.observe(page,{attributes:true,attributeFilter:['class']});
sourceWatch.observe(box,{attributes:true,attributeFilter:['hidden']});
wide.addEventListener('change',placeSource);placeSource();
reference.addEventListener('click',()=>{sourceDeck.scrollTop=0});

const grip=add('Gripper','━━━━',()=>{});grip.title=lang('拖曳或用上下鍵調整高度，按兩下重設','Drag or use arrows, double click resets');grip.setAttribute('role','separator');grip.setAttribute('aria-label',grip.title);
const promptGrip=get('promptGrip');
promptGrip.title=grip.title;
promptGrip.setAttribute('aria-label',lang('調整提示詞高度','Resize prompt'));
const layout=()=>!page.classList.contains('stage-split')?'mobile':page.classList.contains('mx')?'console':'column';
const editor=()=>get('prompt').offsetHeight?get('prompt'):get('negative');
const saved=Object.fromEntries(['console','column','mobile'].map(k=>[k,Number(store.get(k+'Height',0))||0]));
function applyHeight(mode,n){
 const bottom=mode==='console', min=bottom?214:104;
 const max=Math.max(min,Math.round(bottom?page.clientHeight*.65:innerHeight*.7));
 const prop=bottom?'--mx-height':'--prompt-'+mode;
 n=n?Math.min(max,Math.max(min,Math.round(n))):0;
 if(n)page.style.setProperty(prop,(mode==='column'?'0 0 ':'')+n+'px');
 else page.style.removeProperty(prop);
 for(const handle of [grip,promptGrip]){
  handle.setAttribute('aria-valuemin',min);
  handle.setAttribute('aria-valuemax',max);
  handle.setAttribute('aria-valuenow',n||(bottom?get('stagePanePrompt'):editor()).offsetHeight);
 }
 return n;
}
function restoreHeight(){
 if(!page.clientHeight)return;
 const mode=layout();
 promptGrip.textContent=mode==='console'?lang('↕ 上拉放大','↕ Drag up'):lang('↕ 下拉放大','↕ Drag down');
 applyHeight(mode,saved[mode]);
}
new ResizeObserver(restoreHeight).observe(page);
new MutationObserver(restoreHeight).observe(page,{attributes:true,attributeFilter:['class']});
restoreHeight();
for(const handle of [grip,promptGrip]){
 let drag=null;
 const measure=mode=>(mode==='console'?get('stagePanePrompt'):editor()).offsetHeight;
 function save(mode,n){
  saved[mode]=applyHeight(mode,n);
  store.set(mode+'Height',saved[mode]);
 }
 handle.onpointerdown=e=>{
  if(e.button!==0||!e.isPrimary)return;
  const mode=layout();
  drag={mode,start:measure(mode),y:e.clientY,id:e.pointerId};
  handle.setPointerCapture(e.pointerId);
 };
 handle.onpointermove=e=>{
  if(drag?.id!==e.pointerId)return;
  const delta=(e.clientY-drag.y)*(drag.mode==='console'?-1:1);
  if(Math.abs(delta)>2||drag.next)drag.next=applyHeight(drag.mode,drag.start+delta);
 };
 handle.onlostpointercapture=e=>{
  if(drag?.id!==e.pointerId)return;
  if(drag.next)save(drag.mode,drag.next);
  drag=null;
 };
 handle.onpointercancel=()=>{drag=null;restoreHeight()};
 handle.ondblclick=()=>save(layout(),0);
 handle.onkeydown=e=>{
  if(!['ArrowUp','ArrowDown','Enter'].includes(e.key))return;
  e.preventDefault();
  const mode=layout(),grow=(e.key==='ArrowUp')===(mode==='console');
  save(mode,e.key==='Enter'?0:measure(mode)+(grow?24:-24));
 };
}
const pin=add('Quick',lang('釘選參數','Pin'),()=>{const pop=get('mxPins');pop.hidden=!pop.hidden});
const pins=document.createElement('div');pins.id='mxPins';pins.hidden=true;
for(const id of ['seed','steps','cfg','count']){
 const el=get(id);if(!el)continue;
 const label={seed:lang('種子','Seed'),steps:lang('步數','Steps'),cfg:'CFG',count:lang('張數','Batch')}[id];
 const b=button(label,()=>{
   page.querySelector('[data-cap=sampler]')?.click();
   requestAnimationFrame(()=>{el.scrollIntoView({block:'nearest'});el.focus()})
 });
 const tick=document.createElement('input');tick.type='checkbox';tick.checked=store.get('mxPin'+id,false);
 const line=document.createElement('label');line.append(tick,' '+label);pins.append(line);
 const update=()=>{b.hidden=!tick.checked;b.textContent=label+' '+(el.value||'—')};
 tick.onchange=()=>{store.set('mxPin'+id,tick.checked);update()};
 el.addEventListener('input',update);el.addEventListener('change',update);
 rail.insertBefore(b,pin);update();b.onpointerenter=update;
 new MutationObserver(update).observe(get('capRow'),{childList:true,subtree:true,characterData:true});
}
page.append(pins);document.addEventListener('pointerdown',e=>{if(!pins.contains(e.target)&&!pin.contains(e.target))pins.hidden=true});
document.addEventListener('keydown',e=>{if(e.key==='Escape')pins.hidden=true});
get('tabs').addEventListener('click',()=>{pins.hidden=true});
const bar=document.createElement('div');bar.id='mxBar';
const rec=button(lang('生成','Generate'),()=>get('genBtn').click(),'mx-key mx-rec');
const stop=button(lang('停止','Stop'),()=>get('stopBtn').click());
bar.append(button(lang('設定區','Inputs'),()=>get('modelBox').scrollIntoView()),button(lang('提示詞','Prompt'),()=>get('promptBox').scrollIntoView()),button(lang('任務','Jobs'),()=>get('stageJobs').click()),stop,rec);
page.append(bar);
const toTop=()=>{window.scrollTo({top:0,behavior:'instant'});get('unit').scrollIntoView({block:'start'})};
bar.prepend(button('↑',toTop));bar.firstChild.title=lang('回到頁首','Top');
function updateBar(){rec.disabled=get('genBtn').disabled;stop.disabled=get('stopBtn').disabled;rec.textContent=get('genBtn').firstChild?.nextSibling?.textContent?.trim()||lang('生成','Generate')}
for(const el of [get('genBtn'),get('stopBtn')])new MutationObserver(updateBar).observe(el,{attributes:true,attributeFilter:['disabled'],childList:true});
const visibleActions=new IntersectionObserver(([entry])=>{
 const visible=entry.intersectionRatio>.98 && entry.boundingClientRect.height>0;
 bar.classList.toggle('mx-native',visible)
},{threshold:[0,.98,1],rootMargin:'0px 0px -55px 0px'});
visibleActions.observe(get('genBtn'));
updateBar();attachFaders();
const still=document.createElement('img');still.id='mxFixed';still.alt=lang('固定的比較圖','Pinned image');still.hidden=true;get('viewer').prepend(still);
const cmp=button(lang('固定比較','Compare'),()=>{
 if(!still.hidden)return releaseCompare();
 const img=get('viewImg');if(!img.naturalWidth||!img.getClientRects().length)return;
 still.src=img.currentSrc;still.hidden=false;cmp.textContent=lang('結束比較','Close');cmp.classList.add('on')
});
cmp.id='mxCompare';get('viewActions').prepend(cmp);cmp.disabled=true;
function releaseCompare(){still.hidden=true;still.removeAttribute('src');cmp.classList.remove('on');cmp.textContent=lang('固定比較','Compare')}
const updateCompare=()=>{const im=get('viewImg');cmp.disabled=still.hidden&&(!im.naturalWidth||!im.getClientRects().length||im.src.startsWith('blob:'))};
get('viewImg').addEventListener('load',updateCompare);
new ResizeObserver(updateCompare).observe(get('viewImg'));
document.addEventListener('keydown',e=>{if(e.key==='Escape'&&!still.hidden&&!e.defaultPrevented&&!document.querySelector('dialog[open],.modal:not([hidden]),.cap-pop'))releaseCompare()});
sync();


const inspector=get('galInspector');
if(inspector){
 let selected='';
 const measure=new ResizeObserver(entries=>{
  for(const {target} of entries){
   const toggle=target.parentElement?.querySelector('.mx-read');
   if(toggle)toggle.hidden=!target.classList.contains('mx-open')&&target.scrollHeight<=target.clientHeight+1;
  }
 });
 const refreshDetails=()=>{
  measure.disconnect();
  const id=inspector.querySelector('.ins-id')?.textContent||'';
  if(selected!==id){inspector.scrollTop=0;selected=id}
  for(const value of inspector.querySelectorAll('.ins-kv-row > .v[translate="no"]')){
   const row=value.parentElement;
   row.classList.add('mx-long');
   const toggle=button('',()=>{
    const open=value.classList.toggle('mx-open');
    toggle.textContent=open?lang('收合','Collapse'):lang('展開全文','Show all');
    toggle.setAttribute('aria-expanded',String(open));
   },'mx-read');
   toggle.textContent=lang('展開全文','Show all');toggle.hidden=true;toggle.setAttribute('aria-expanded','false');
   row.querySelector('.k').append(toggle);measure.observe(value)
  }
 };
 new MutationObserver(refreshDetails).observe(inspector,{childList:true});refreshDetails()
}
