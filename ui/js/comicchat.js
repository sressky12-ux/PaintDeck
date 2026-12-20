import { api, el, toast } from "./util.js";
const F=id=>document.getElementById(id);
const fields={what:"畫面",line:"台詞",sfx:"音效"};
const textValue=value=>typeof value==="string"?value:"";
export function pageText(p) {
  return {
    script:textValue(p.script),cast:textValue(p.cast),light:textValue(p.light),mood:textValue(p.mood),
    characters:(p.chars||[]).map(c=>textValue(c.name)).filter(Boolean),
    panels:p.panels.map((c,i)=>({index:i+1,locked:!!c.locked,shot:c.shot,who:c.who,bubble:c.bubble,lettering:c.letter?.plain?"plain":c.letter?.caption?"caption":"bubble",what:textValue(c.what),line:textValue(c.line),sfx:textValue(c.sfx)}))
  };
}
export function chatHistory(messages) {
  return messages.filter(m=>m.role==="user"||m.role==="assistant").map(({role,text})=>({role,text:textValue(text)}));
}
export function proposal(page, response) {
  const items=[],seen=new Set();
  function add(i,key,value) {
    if(typeof value!=="string" || value.length>6000 || !value.trim() && key==="script")return;
    const obj=i===-1?page:page.panels[i];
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

// 本次明確指令可以直接送出。其他說法交給 Qwen 判讀，但歷史、引用和改稿本身不能觸發。
export function drawRequest(text,scope="") {
  if(scope)return null;
  const ask=text.replace(/「[^」]*」|『[^』]*』|“[^”]*”|"[^"]*"/g,"").trim();
  const s=ask.replace(/\s+/g,"").replace(/[画页图绘这别请帮给来张]/g,c=>({"画":"畫","页":"頁","图":"圖","绘":"繪","这":"這","别":"別","请":"請","帮":"幫","给":"給","来":"來","张":"張"})[c])
    .replace(/(?:能不能|可不可以)(?=(?:請你|請|你)?(?:幫我|替我))/g,"");
  const action=/(?:重?畫(?!面|風|风|質|质|法|家|布|作|師|师)|重繪|繪[製制]|出圖|生圖|生成(?:這|一|第|整|漫|圖)|做一頁漫畫|(?:來|給我|出)一?(?:張|頁漫畫))/;
  // 「不要出圖」和「出圖，不要文字」意義不同。問做法、引述、否定繪製都留在討論。
  if(/(?:不要|先不|暫不|暂不|別|不必|不用|不准|不能|不可以|請勿)(?:再|急著|直接|幫我|讓他|把這頁)?(?:重?畫|重繪|繪[製制]|生成|出圖|生圖|來|給我|出一)/.test(s)
    || /暫停|暂停|取消|如何|怎[麼么]|[為为]什[麼么]|會不會|只(?:寫|写|討論|讨论|要文字|說|说)/.test(s)
    || /能不能|可不可以/.test(s) || (/只改/.test(s)&&!/(?:畫這頁|畫整頁|重畫第|出圖|生圖)/.test(s)))return null;
  if(/[?？]/.test(s)&&!/(?:請|幫我|替我)/.test(s))return null;
  const command=action.test(s.replace(/[漫動动插]畫/g,"")) || /^(?:\/draw\b|(?:please\s+)?(?:draw|redraw|render)\b)/i.test(ask);
  if(!command)return null;
  const ids=Array.from(s.matchAll(/第(\d+|[一二兩三四五六七八九十])格/g),m=>
    /^\d+$/.test(m[1])?Number(m[1]):"〇一二三四五六七八九十".indexOf(m[1].replace("兩","二")));
  if(ids.length>1||/第[\d一二三四五六七八]+[、,到至和與与-]/.test(s))throw new Error("請一次指定一格，或說「畫這頁」。");
  const direct=/^(?:請|幫我|給我|给我|直接|開始|开始|再|重)*(?:畫|繪[製制]|出圖|生成)(?:(?:這一?頁|整頁|本頁|一頁|一張|一张)?漫畫|這一?頁|整頁|本頁|第[一二兩三四五六七八\d]+格|出來|出来)?[吧了！!。]*$/.test(s);
  if(ids.length)return {target:"panel",index:ids[0],direct};
  if(/這一?格|那一?格/.test(s))throw new Error("請指定格號，例如「重畫第 2 格」。");
  return {target:"page",direct};
}

export function renderPlan(page,request,result,items,ask,brain) {
  if(!request)return null;
  const single=request.target==="panel", i=request.index-1;
  if(single&&(!Number.isInteger(i)||!page.panels[i]))throw new Error("指定的格號超出本頁範圍。");
  if(single&&page.panels[i].locked)throw new Error("第 "+request.index+" 格已鎖定，請先解除鎖定。");
  if(result.draw && (result.draw.target!==request.target || (single && result.draw.index!==request.index)))
    throw new Error("助手理解的繪製範圍與指令不同，請重新指定整頁或格號。");
  if(!request.direct && !result.draw)return null;
  const edits=new Map();
  for(const item of items) {
    if(item.i<0||(single&&item.i!==i)||!Object.hasOwn(fields,item.key))continue;
    if(!edits.has(item.i))edits.set(item.i,{index:item.i+1});
    edits.get(item.i)[item.key]=item.after;
  }
  const draft=Array.from(edits.values());
  const hasDrawing=page.panels.some((card,n)=>(!single||n===i)&&(edits.get(n)?.what??card.what)?.trim());
  if(!single && (!hasDrawing || (!draft.length && result.script?.trim?.())) && ["anima","moss"].includes(page.image?.family||"moss")){
    const story=(typeof result.script==="string"&&result.script.trim())||[page.script,ask].filter(Boolean).join("\n");
    if(story.trim() && story.length<=4000)return {target:"page",artist:brain,story};
  }
  if(!hasDrawing)throw new Error(single?"這格還沒有畫面描述，請告訴助手想畫什麼。":"這一頁還沒有可畫的分鏡，請補充想畫的內容。");
  return {target:request.target,index:request.index,draft};
}

const scopes={script:"只改劇本",line:"只改台詞",what:"只改畫面"};
export const scopedItems=(items,scope)=>scope?items.filter(item=>item.key===scope):items;
function fingerprint(p) {
  return JSON.stringify([p.id,p.layout,p.custom,p.script,p.cast,p.light,p.mood,p.chars,
    p.panels.map(c=>[c.what,c.line,c.sfx,c.locked,c.who,c.shot])]);
}
const drawAnchor=p=>JSON.stringify([fingerprint(p),p.image,p.loras,p.trigger,p.size,p.panels.map(c=>[c.hard_tags,c.soft_phrases,c.pick,c.letter,c.takes])]);
export function visualRefs(p,mode="auto") {
  if(mode==="off")return [];
  const list=[];
  const add=(id,label,kind=typeof id==="number"?"gallery":"input")=>{
    if(id)list.push({id,label,kind});
  };
  for(const c of p.chars||[]) {
    for(const [i,id] of (c.refs||[]).entries()){
      add(id,(c.name||"角色")+" 參考 "+(i+1),"asset");
      if(mode!=="all")break;
    }
  }
  p.panels.forEach((c,i)=>{
    add(c.pick,"第 "+(i+1)+" 格選圖");
    if(mode==="all")for(const [j,t] of (c.takes||[]).entries())
      if(t.id!==c.pick)add(t.id,"第 "+(i+1)+" 格候選 "+(j+1));
  });
  const run=p.runs?.[0];
  if(run && (mode==="all" || !p.panels.some(c=>c.pick)))add(run.fill||run.fix||run.page,"先前整頁成品");
  return list;
}

// One explicit production request owns the loop. A review never mutates unrelated panels.
export async function completePage({project,ask,paint,progress,check,rounds}) {
  const log=[];
  for(let pass=0;;pass++){
    check();
    const p=project(), anchor=drawAnchor(p), previous=p.panels.map(c=>c.pick);
    const stage=pass?"review":"plan";
    progress(pass?"看圖校對 · 第 "+pass+" 次":"讀取劇本與角色，安排分鏡");
    const result=await ask(stage,p);
    check();
    if(drawAnchor(project())!==anchor)throw Error("作品已改動，停止套用舊分鏡。");
    if(result.reply)log.push(result.reply);
    if(!Array.isArray(result.panels))throw Error(result.reply||"未取得分鏡，請重新送出。");
    const next=structuredClone(p.panels), indexes=[];
    for(const patch of result.panels){
      const i=patch?.index-1, card=next[i];
      if(!Number.isInteger(patch?.index)||!card||indexes.includes(i))
        throw Error("分鏡格號無效或重複，已停止套用。");
      if(card.locked){
        if(pass)throw Error("校對建議修改已鎖定的第 "+(i+1)+" 格，已保留原圖。");
        continue;
      }
      if(pass&&!(typeof patch.what==="string"&&patch.what.trim()))
        throw Error("第 "+(i+1)+" 格缺少校對後的畫面描述，已保留原圖。");
      for(const k of pass?["what"]:["what","line","sfx","shot"])
        if(typeof patch[k]==="string")card[k]=patch[k];
      if(!pass && Array.isArray(patch.who))card.who=[...new Set(patch.who.filter(n=>p.chars?.some(c=>c.name===n)))];
      if(!pass && ["top left","top","top right","left side","right side","bottom"].includes(patch.bubble))card.bubble=patch.bubble;
      if(!pass && ["bubble","caption","plain"].includes(patch.lettering))
        card.letter={...card.letter,plain:patch.lettering==="plain",caption:patch.lettering==="caption"};
      if(card.what?.trim())indexes.push(i);
    }
    if(!pass){
      for(const [i,c] of next.entries()){
        if(c.locked)continue;
        if(!c.what?.trim())throw Error("第 "+(i+1)+" 格缺畫面描述，未改動原稿。");
        if(!indexes.includes(i))indexes.push(i);
      }
      if(!indexes.length)throw Error("本頁沒有可繪製的格子。");
    }else if(!indexes.length||pass>rounds){
      if(indexes.length)log.push("尚有建議重畫的格子："+indexes.map(i=>i+1).join("、"));
      return log.join("\n");
    }
    indexes.sort((a,b)=>a-b);
    progress((pass?"修正":"繪製")+"第 "+indexes.map(i=>i+1).join("、")+" 格");
    await paint(next,indexes);
    check();
    for(const i of indexes)if(!project().panels[i]?.pick||project().panels[i].pick===previous[i])
      throw Error("第 "+(i+1)+" 格未取得新圖，已保留完成的候選。");
  }
}
export function mountAssistant({preferences, project, busy, sync, models, layout, artistInfo, draw, stop, paint, finish}) {
  const sessions=new Map(), pane=F("cmAssistant"), input=F("cmAsk"), feed=F("cmFeed"), desk=F("cbDesk");
  let current=null,job=null,apiProfile;
  const prefKey="comicAssistantChoice";
  let choice=preferences?.get(prefKey,null), route;
  function setApiProfile(profile,nextRoute="page"){
    // Keep the UI selection and its destination together. Require a fresh choice after an edit.
    const changed=brain.value==="api" && apiProfile?.target_id!==profile?.target_id;
    route=nextRoute;
    apiProfile=profile && {name:profile.name,model:profile.model,target_id:profile.target_id};
    brains(changed);
    if(current)render(current);
  }
  const brain=F("cmChatBrain");
  function brains(changed=false){
    const files=(models()||[]).filter(f=>f.name);
    const options=files.map(f=>{
      const name=f.name.replace(/\.gguf$/i,"").replace(/-00001-of-\d+$/,"");
      const brief=name.match(/^Qwen[0-9.]+[-_]\d+B(?:[-_]A\d+B)?/i)?.[0];
      const o=new Option(brief&&files.filter(x=>x.name.startsWith(brief)).length===1?brief.replaceAll("-"," "):name,f.name);
      o.title=f.name;
      return o;
    });
    if(!options.length)options.push(new Option("本機自動選擇","35b"));
    const old=brain.value;
    const label="外接 API（漫畫台）";
    const apiOption=new Option(apiProfile?label+" · "+apiProfile.name+" / "+apiProfile.model:label,"api");
    apiOption.title="使用 API 頁的漫畫台連線，跟隨頁面時使用預設 API";
    apiOption.apiTarget=apiProfile?.target_id;
    apiOption.disabled=!apiOption.apiTarget;
    const saved=route && choice?.route===route ? choice : null;
    const stale=changed || old==="missing" ||
      (saved?.value==="api" && saved.target!==apiOption.apiTarget) ||
      (saved && saved.value!=="api" && !options.some(o=>o.value===saved.value));
    const missing=new Option("原模型或連線已變更，請重新選擇","missing");
    missing.disabled=true;
    brain.replaceChildren(...options,apiOption,...(stale?[missing]:[]));
    const useApi=!apiOption.disabled && (old==="api" || route?.startsWith("api:") || !files.length);
    const local=options.find(o=>o.value===old)||options.find(o=>/^qwen4[-_]35b/i.test(o.value))||options[0];
    brain.value=stale?"missing":saved?.value || (useApi?"api":local.value);
    // A stored local model that disappeared must never silently switch to an external service.
    F("cmBrainHelp").hidden=!!files.length && !stale || brain.value==="api";
    F("cmBrainHelpReason").textContent=stale?"原模型或連線已變更，請重新選擇。":"尚無可用的助手模型。";
    brain.title=brain.selectedOptions[0]?.title||brain.value;
  }
  brain.onchange=()=>{
    if(route && brain.value!=="missing" && brain.value!=="35b"){
      choice={route,value:brain.value,target:brain.selectedOptions[0]?.apiTarget};
      preferences?.set(prefKey,choice);
    }
    brains();
    brain.title=brain.selectedOptions[0]?.title||brain.value;
    if(current)render(current);else artistInfo?.();
  };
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
    F("cmChatBrain").disabled=!!job||busy();
    F("cmDrawPage").disabled=!!job||busy();
    for(const id of ["cmProduce","cmVision","cmRounds"])F(id).disabled=!!job||busy();
    F("cmSeen").textContent=visualRefs(project(),F("cmVision").value).length+" 張";
    F("cmInstructions").disabled=!!job||busy();
    artistInfo?.();
    F("cmCancel").hidden=!waiting;
    F("cmCancel").disabled=!!job?.stop;
    F("cmSend").hidden=waiting;
    F("cmReset").disabled=waiting||!s.messages.length;
    F("cmChatState").textContent=waiting?(job.progress||"正在讀稿…"):job?"其他頁回覆中":busy()?"作業中，可按上方「停止」":
      brain.value==="api"?"劇本、對話與所選附圖會送至漫畫台 API。":"指定整頁或格號就能直接畫";
    const content=[];
    if(!s.messages.length)content.push(el("div",{class:"cm-greeting"},
      el("div",{class:"cm-avatar","aria-hidden":"true"}),el("strong",{},"這一頁想怎麼演？"),
      el("p",{},"寫下故事，按「完成本頁」讓助手分鏡、逐格繪製、看圖校對與拼版。也可以只問問題，或指定重畫某一格。")));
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
    if(waiting)content.push(el("div",{class:"cm-thinking",role:"status"},job.progress||"正在讀稿與整理附圖…"));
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
  async function send(produce=false){
    const s=current,p=project();
    const text=input.value.trim()||(produce?"照本頁劇本和分鏡完成整頁。":"");
    if(!text||!s||job||busy()||!p||s.id!==p.id)return;
    if(produce&&!p.panels.some(c=>!c.locked))return toast("本頁沒有可繪製的格子。","err");
    const page=pageText(p),anchor=fingerprint(p),beforeDraw=drawAnchor(p),scope=s.scope;
    const brain=F("cmChatBrain").value, instructions=F("cmInstructions").value;
    const selected=F("cmChatBrain").selectedOptions[0];
    if(!selected || selected.disabled)return toast("原模型或連線已變更，請重新選擇模型","err");
    // One snapshot for planning, every review and any subsequent quick draw.
    const destination=brain==="api"?{api_target:selected.apiTarget||""}:{};
    let target;
    try {
      if(!produce)target=drawRequest(text,scope);
      if(target?.target==="page" && /(?:全部|整頁|整页|全頁|整套|一整頁|整本).{0,6}(?:畫完|画完|完成|繪製完|绘制完)|逐格(?:畫完|画完|繪製|绘制)/.test(text) && F("cmVision").value!=="off")produce=true;
      if(target?.target==="panel") {
        const card=p.panels[target.index-1];
        if(!card)throw new Error("這頁沒有第 "+target.index+" 格。");
        if(card.locked)throw new Error("第 "+target.index+" 格已鎖定，請先解除鎖定。");
      }
    } catch(e) { return toast(e.message,"err"); }
    const history=chatHistory(s.messages);
    const rid="comic-chat-"+(crypto.randomUUID?.()||Date.now()+"-"+Math.random().toString(36).slice(2));
    const req={session:s,rid,stop:false};
    job=req;s.scope="";scopeLabel();s.messages.push({role:"user",text});s.draft=input.value="";render(s);
    try {
      // 已有分鏡的純繪製指令可直接送出，包含新情節時由所選助手構思這次使用的畫面。
      const vision=F("cmVision").value;
      const images=visualRefs(p,vision);
      if(produce){
        if(brain==="35b")throw Error("請設定 API 或下載本機助手。");
        const check=()=>{
          if(req.stop||current!==s||project()?.id!==p.id)throw Error("作品已切換，已停止。");
        };
        const rounds=Number(F("cmRounds").value);
        if(!Number.isSafeInteger(rounds)||rounds<0)throw Error("請輸入非負整數的修正輪數。");
        const reply=await completePage({
          project,check,rounds,
          progress:msg=>{req.progress=msg;render(s);},
          ask:(stage,doc)=>api("/api/comic/advice",{json:{rid,ask:text,history,page:pageText(doc),brain,...destination,instructions,stage,
            images:visualRefs(doc,vision)},timeout:0}),
          paint:async(next,indexes)=>{
            req.rendering=true;
            try{await paint(next,indexes,check);}finally{req.rendering=false;}
          }
        });
        check();
        const issues=await finish();
        check();
        s.messages.push({role:"assistant",text:"已進入拼版。"+issues+"\n"+reply});
        return;
      }
      const ready=!images.length&&target?.direct && (target.target==="panel" ? p.panels[target.index-1].what?.trim() : p.panels.some(c=>c.what?.trim()));
      if(!ready && brain==="35b")throw Error("尚無助手模型，請設定 API 或下載本機助手。");
      const result=ready ? {draw:target} :
        await api("/api/comic/advice",{json:{rid,ask:text,history,page,brain,...destination,target,instructions,images},timeout:0});
      if(req.stop)return;
      const m={role:"assistant",text:result.reply||"請確認以下改稿。",anchor,items:scopedItems(proposal(p,result),scope)};
      if(target && (current!==s || !project() || beforeDraw!==drawAnchor(project()) || busy()))
        throw new Error("本頁、分鏡或繪圖設定已變動，這次沒有送出。請確認後再畫。");
      const plan=renderPlan(p,target,result,m.items,text,brain);
      if(target && !plan)m.text+="\n尚未送圖。可按「畫這頁」直接繪製現有分鏡。";
      if(plan) {
        req.rendering=true;
        const accepted=await draw({...plan,...destination,instructions});
        if(req.stop)return;
        if(!accepted)throw new Error("繪製沒有送出，請檢查儲存狀態和繪圖模型。");
        m.text=(plan.target==="panel"?"第 "+plan.index+" 格已送出，請在「繪製」查看候選圖。":"整頁已送出，請在「整頁直出與舊圖」查看。")+
          (m.items.length?" 本次使用暫定分鏡，原稿尚未修改。":"");
      }
      if(m.items.length)s.last=m;
      else if(scope)m.text+="\n未取得可套用的"+scopes[scope].slice(2)+"變更。";
      s.messages.push(m);
    }catch(e){
      if(!req.stop)s.messages.push({role:"error",ask:text,text:/^(?:HTTP )?404(?: Not Found)?$|^Not Found$/i.test(e.message)?"請更新繪匣主程式以啟用漫畫助手。":e.message});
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
  F("cmSend").onclick=()=>send();
  F("cmVision").onchange=()=>{if(current)render(current);};
  F("cmProduce").onclick=()=>{
    if(!current||job||busy())return;
    if(F("cmVision").value==="off")return toast("完成本頁需要看圖，請選擇附圖範圍。","err");
    current.scope="";scopeLabel();send(true);
  };
  F("cmDrawPage").onclick=()=>{
    if(!current||job||busy())return;
    const draft=input.value.trim();
    current.scope="";scopeLabel();
    input.value=draft?"畫這頁，"+draft:"畫這頁";
    send();
  };
  F("cmCancel").onclick=async()=>{
    const req=job;
    if(!req||req.session!==current)return;
    req.stop=true;
    F("cmCancel").disabled=true;
    F("cmChatState").textContent="正在停止…";
    try{if(req.rendering)await stop();else await api("/api/pe/cancel",{json:{rid:req.rid}});}catch(e){toast(e.message,"err");}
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
  return {refresh,toggle,setApiProfile,refreshBrains:brains,stopDrawing:()=>{if(job?.rendering)job.stop=true;}};
}
