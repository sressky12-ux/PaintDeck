import { api, el, toast } from "./util.js";
const F=id=>document.getElementById(id);
const fields={what:"畫面",line:"台詞",sfx:"音效"};
const compact=(text,n)=>String(text||"").slice(0,n);
export function pageText(p) {
  return {
    script:compact(p.script,3600),cast:compact(p.cast,600),light:compact(p.light,150),mood:compact(p.mood,150),
    characters:(p.chars||[]).slice(0,12).map(c=>compact(c.name,50)).filter(Boolean),
    panels:p.panels.slice(0,8).map((c,i)=>({index:i+1,locked:!!c.locked,what:compact(c.what,420),line:compact(c.line,160),sfx:compact(c.sfx,60)}))
  };
}
export function proposal(page, response) {
  const items=[],seen=new Set();
  function add(i,key,value) {
    if(typeof value!=="string" || value.length>6000 || !value.trim() && key==="script")return;
    const obj=i===-1?page:page.panels[i];
    if((obj?.[key]||"").length>({script:3600,what:420,line:160,sfx:60})[key])return;
    if(!obj||obj.locked||seen.has(i+":"+key)||value===(obj[key]||""))return;
    seen.add(i+":"+key);
    items.push({i,key,label:i===-1?"本頁劇本":"第 "+(i+1)+" 格 · "+fields[key],before:obj[key]||"",after:value});
  }
  add(-1,"script",response.script);
  if(Array.isArray(response.panels))for(const patch of response.panels){
    if(!Number.isInteger(patch?.index)||patch.index<1||patch.index>page.panels.length)continue;
    for(const key of Object.keys(fields))add(patch.index-1,key,patch[key]);
  }
  return items;
}
export function applyChanges(page, items, undo=false) {
  if(!items.length)return false;
  const targets=items.map(({i})=>i===-1?page:page.panels[i]);
  const [from,to]=undo?["after","before"]:["before","after"];
  if(targets.some((obj,i)=>!obj||obj.locked||(obj[items[i].key]||"")!==items[i][from]))return false;
  items.forEach((item,i)=>{targets[i][item.key]=item[to];});
  return true;
}

const scopes={script:"只改劇本",line:"只改台詞",what:"只改畫面"};
export const scopedItems=(items,scope)=>scope?items.filter(item=>item.key===scope):items;
function fingerprint(p) {
  return JSON.stringify([p.id,p.layout,p.custom,p.script,p.cast,p.light,p.mood,p.chars,
    p.panels.map(c=>[c.what,c.line,c.sfx,c.locked,c.who,c.shot])]);
}
export function mountAssistant({project, busy, sync, models, layout}) {
  const sessions=new Map(), pane=F("cmAssistant"), input=F("cmAsk"), feed=F("cmFeed"), desk=F("cbDesk");
  let current=null,job=null;
  const brain=F("cmChatBrain");
  function brains(){
    const files=models()||[];
    if(!files.length){
      brain.replaceChildren(new Option("本機自動選擇","35b"));
      brain.title="未找到本機助手時，請在安裝與修復勾選 AI 改寫、生圖助手";
      return;
    }
    const options=files.filter(f=>f.name).map(f=>{
      const name=f.name.replace(/\.gguf$/i,"").replace(/-00001-of-\d+$/,"");
      const brief=name.match(/^Qwen[0-9.]+[-_]\d+B(?:[-_]A\d+B)?/i)?.[0];
      const o=new Option(brief&&files.filter(x=>x.name.startsWith(brief)).length===1?brief.replaceAll("-"," "):name,f.name);
      o.title=f.name;
      return o;
    });
    if(!options.length)return;
    const old=brain.value;
    brain.replaceChildren(...options);
    brain.value=options.find(o=>o.value===old)?.value||options.find(o=>/^qwen4[-_]35b/i.test(o.value))?.value||options[0].value;
    brain.title=brain.value;
  }
  brain.onchange=()=>{brain.title=brain.value;};
  function scopeLabel(){
    const badge=F("cmScope");
    badge.hidden=!current?.scope;
    badge.replaceChildren();
    if(current?.scope)badge.append(button(scopes[current.scope]+" ×",()=>{current.scope="";scopeLabel();}));
  }
  function toggle(open){
    desk.classList.toggle("cm-chatting",open);
    F("cmChatToggle").setAttribute("aria-expanded",String(open));
    pane.hidden=!open;
    if(open){
      if(innerWidth<=1080)desk.classList.remove("cb-toggle");
      if(current)input.focus({preventScroll:true});
      feed.scrollTop=feed.scrollHeight;
    }
    layout();
  }
  function refresh() {
    const p=project();
    if(!p)return;
    if(!sessions.has(p.id))sessions.set(p.id,{id:p.id,messages:[],draft:""});
    const s=sessions.get(p.id);
    if(current!==s){current=s;input.value=s.draft;scopeLabel();brains();}
    render(s);
  }
  const button=(label,run,cls="akey sm")=>el("button",{type:"button",class:cls,onclick:run},label);
  function render(s) {
    if(current!==s)return;
    const waiting=job?.session===s;
    F("cmSend").disabled=!!job||busy()||!input.value.trim();
    for(const b of pane.querySelectorAll("[data-suggest]"))b.disabled=busy();
    F("cmChatBrain").disabled=!!job;
    F("cmCancel").hidden=!waiting;
    F("cmCancel").disabled=!!job?.stop;
    F("cmSend").hidden=waiting;
    F("cmReset").disabled=waiting||!s.messages.length;
    F("cmChatState").textContent=waiting?"正在讀稿…":job?"其他頁回覆中":busy()?"繪製中，稍後可送出":"本機 · 僅讀本頁文字";
    const content=[];
    if(!s.messages.length)content.push(el("div",{class:"cm-greeting"},
      el("div",{class:"cm-avatar","aria-hidden":"true"}),el("strong",{},"這一頁想怎麼演？"),
      el("p",{},"可以一起想劇情，也能指定一格改寫。你確認後才會套用。")));
    for(const m of s.messages) {
      const bubble=el("article",{class:"cm-bubble "+m.role},
        el("small",{},m.role==="user"?"你":m.role==="error"?"未完成":"漫畫助手"),el("div",{},m.text));
      if(m.role==="error" && m.ask)bubble.append(button("帶回輸入框",()=>{input.value=m.ask;input.dispatchEvent(new Event("input"));input.focus();}));
      if(m.items?.length){
        const box=el("details",{class:"cm-patch",open:s.last===m&&!m.used},
          el("summary",{},"改稿預覽 · "+m.items.length+" 處"));
        const active=s.last===m;
        const action=button("",()=>commit(s,m),m.used?"akey sm":"akey sm go");
        const update=()=>{
          const n=m.items.filter(x=>!x.skip).length;
          action.textContent=m.used?"復原改稿":"套用 "+n+" 處";
          action.disabled=!n||!!job||busy();
        };
        for(const patch of m.items){
          const check=el("input",{type:"checkbox",checked:!patch.skip,disabled:!active||m.used,
            onchange:()=>{patch.skip=!check.checked;update();}});
          box.append(el("div",{},el("label",{},check,patch.label),
            el("del",{},patch.before||"（空白）"),el("ins",{},patch.after||"（清空）")));
        }
        bubble.append(box);
        update();
        if(active)bubble.append(el("div",{class:"cm-apply"},action));
      }
      content.push(bubble);
    }
    if(waiting)content.push(el("div",{class:"cm-thinking",role:"status"},"正在整理分鏡，首次載入模型會比較久…"));
    const bottom=feed.scrollHeight-feed.clientHeight-feed.scrollTop<60;
    feed.replaceChildren(...content);
    if(s.scroll&&feed.lastElementChild)feed.scrollTop+=feed.lastElementChild.getBoundingClientRect().top-feed.getBoundingClientRect().top-12;
    else if(bottom||waiting)feed.scrollTop=feed.scrollHeight;
    s.scroll=false;
  }
  function commit(s,m) {
    const p=project();
    if(!p||busy()||job)return toast("請等目前的工作完成","err");
    if(current!==s || p.id!==s.id || m!==s.last || m.anchor!==fingerprint(p) ||
        !applyChanges(p,m.items.filter(x=>!x.skip),m.used)){
      return toast("這頁已修改或鎖定，請讓助手重新讀稿，避免蓋掉新內容。","err");
    }
    m.used=!m.used;
    m.anchor=fingerprint(p);
    sync(p);
    render(s);
    toast(m.used?"已套用改稿":"已復原改稿","ok");
  }
  async function send(){
    const text=input.value.trim(),s=current,p=project();
    if(!text||!s||job||busy()||!p||s.id!==p.id)return;
    if(text.length>1500)return toast("問題最多 1500 字，請縮短後再送出","err");
    const page=pageText(p),anchor=fingerprint(p),scope=s.scope;
    const history=s.messages.filter(m=>m.role!=="error").slice(-6).map(m=>({role:m.role,text:compact(m.text,460)}));
    const rid="comic-chat-"+(crypto.randomUUID?.()||Date.now()+"-"+Math.random().toString(36).slice(2));
    const req={session:s,rid,stop:false};
    job=req;s.scope="";scopeLabel();s.messages.push({role:"user",text});s.draft=input.value="";render(s);
    try {
      const result=await api("/api/comic/advice",{json:{rid,ask:text,history,page,brain:F("cmChatBrain").value},timeout:0});
      if(req.stop)return;
      const m={role:"assistant",text:result.reply||"請確認以下改稿。",anchor,items:scopedItems(proposal(p,result),scope)};
      if(m.items.length)s.last=m;
      else if(scope)m.text+="\n未取得可套用的"+scopes[scope].slice(2)+"變更。";
      if((p.script||"").length>3600)m.text+="\n劇本較長，只讀取前 3600 字，已保留完整原稿。";
      s.messages.push(m);
    }catch(e){
      if(!req.stop)s.messages.push({role:"error",ask:text,text:/404|Not Found/i.test(e.message)?"請更新繪匣主程式以啟用漫畫助手。":e.message});
    }finally{
      if(req.stop)s.messages.push({role:"error",ask:text,text:"已停止。"});
      if(job===req)job=null;
      s.scroll=true;
      if(current)render(current);
    }
  }
  F("cmChatToggle").onclick=()=>toggle(pane.hidden);
  F("cmChatClose").onclick=()=>toggle(false);
  F("cmReset").onclick=()=>{
    if(!current||job?.session===current||!confirm("清空本頁對話與改稿預覽？已套用的內容會保留。"))return;
    current.messages=[];current.last=null;render(current);
  };
  F("cmSend").onclick=send;
  F("cmCancel").onclick=async()=>{
    const req=job;
    if(!req||req.session!==current)return;
    req.stop=true;
    F("cmCancel").disabled=true;
    F("cmChatState").textContent="正在停止…";
    try{await api("/api/pe/cancel",{json:{rid:req.rid}});}catch(e){toast(e.message,"err");}
  };
  input.onkeydown=e=>{if(e.key==="Enter"&&!e.isComposing){e.stopPropagation();if(e.ctrlKey||e.metaKey){e.preventDefault();send();}}};
  input.oninput=()=>{if(current){current.draft=input.value;if(!input.value){current.scope="";scopeLabel();}}F("cmSend").disabled=!!job||busy()||!input.value.trim();};
  for(const b of pane.querySelectorAll("[data-suggest]"))b.onclick=()=>{
    if(!current||busy())return;
    if(input.value&&[...pane.querySelectorAll("[data-suggest]")].some(x=>x.dataset.suggest===input.value))input.value="";
    current.scope=b.dataset.scope;
    scopeLabel();
    input.value=(input.value?input.value+"\n":"")+b.dataset.suggest;
    input.dispatchEvent(new Event("input"));input.focus();
  };
  pane.addEventListener("keydown",e=>{if(e.key==="Escape"){toggle(false);F("cmChatToggle").focus();}});
  toggle(innerWidth>=1200);
  return {refresh,toggle};
}
