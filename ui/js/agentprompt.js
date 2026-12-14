// 生圖助手的正面詞與確認卡。文字歸當前對話，勾選狀態永遠從文字重算。
import { el, toast, store } from "./util.js";
import { adjustWeight } from "./promptx.js";

const F = id => document.getElementById(id);
const slot = "{{prompt}}";
const modeTips = {
  locked: "保留手寫詞，助手補背景、動作與光影。可插入 {{prompt}} 指定補詞位置。",
  exact: "原文送出，不自動補詞。放入 {{prompt}} 才會在該處加入助手的文字。",
  hint: "交給助手參考，可改寫或省略。要保留原句請改用鎖定。"
};
export function splitWords(value) {
  const out = [];
  let depth = 0, quote = false, slash = false, start = 0;
  const text = String(value || "");
  for (let i=0; i<text.length; i++) {
    const c = text[i];
    if (slash) { slash=false; continue; }
    if (c === "\\") { slash=true; continue; }
    if (c === '"') quote=!quote;
    if (quote) continue;
    if ("([{".includes(c)) depth++;
    if (")]}".includes(c)) depth=Math.max(depth-1,0);
    if (!depth && ",，\n".includes(c)) {
      out.push(text.slice(start,i).trim());
      start=i+1;
    }
  }
  return [...out,text.slice(start).trim()].filter(Boolean);
}
function norm(t) {
  t=t.trim();
  for (let i=0;i<8;i++) {
    const m=t.match(/^\((.*)\)$/s)||t.match(/^\[(.*)\]$/s);
    if (!m) break;
    t=m[1].replace(/:\s*[-+]?\d*\.?\d+\s*$/,"").trim();
  }
  return t.replace(/\\/g,"").replace(/_/g," ").replace(/\s+/g," ").toLowerCase();
}
export function toggleWords(text, group, replaceGroups=null) {
  const wanted=new Set(group.map(norm));
  const words=splitWords(text), have=new Set(words.map(norm));
  const remove=replaceGroups ? new Set(replaceGroups.flat().map(norm).filter(t=>!wanted.has(t))) :
    [...wanted].every(t=>have.has(t)) ? wanted : new Set();
  const kept=words.filter(t=>!remove.has(norm(t)));
  if (remove===wanted) return kept.join(", ");
  const missing=group.filter(t=>!have.has(norm(t)) && have.add(norm(t)));
  const pos=kept.indexOf(slot);
  kept.splice(pos<0 ? kept.length : pos,0,...missing);
  return kept.join(", ");
}
function weightKeys(ta) {
  ta.addEventListener("keydown", e=>{
    if (e.ctrlKey && (e.key==="ArrowUp" || e.key==="ArrowDown")) {
      e.preventDefault();e.stopPropagation();
      adjustWeight(ta,e.key==="ArrowUp" ? 0.05 : -0.05);
    }
  });
}
function editText(ta, next) {
  if (ta.value===next) return;
  ta.focus({preventScroll:true});
  ta.select();
  if (!document.execCommand("insertText",false,next)) ta.value=next;
  ta.dispatchEvent(new Event("input",{bubbles:true}));
  ta.dispatchEvent(new Event("change",{bubbles:true}));
}
export function cardGroups(target,ta,loras,metadata,policy=null) {
  const groups=loras.map(l=>[l.name,(metadata.get(l.name)?.triggers || []).map(splitWords).filter(g=>g.length)]).filter(([,g])=>g.length);
  const signature=JSON.stringify([groups,policy?.id,policy?.rules,policy?.enabled]);
  if (target._signature!==signature) {
    const opened=new Set(Array.from(target.querySelectorAll("details[open] summary"),e=>e.title));
    target._signature=signature;
    target.replaceChildren();
    if (!groups.length) target.append(el("div",{class:"muted sm"},"掛上有觸發詞的 LoRA，就能在這裡選詞。"));
    for (const [name,sets] of groups) {
      const wrap=el("details",{class:"ag-triggers",open:groups.length===1||opened.has(name)},
        el("summary",{title:name},name.split(/[\\/]/).pop().replace(/\.safetensors$/i,""),el("small",{},sets.length+" 組")));
      if(policy){
        const selected=policy.rules?.[name];
        const active=Array.isArray(selected);
        const label=active?(selected.length?"只補指定的 "+selected.length+" 詞":"完全手動"):"智慧篩選";
        const control=el("div",{class:"ag-rule"},
          el("span",{class:"muted sm"},policy.enabled?"這顆 · "+label:"自動補詞已關閉"),
          el("button",{type:"button",class:"akey sm",onclick:()=>policy.save(name,null)},"智慧"),
          el("button",{type:"button",class:"akey sm",onclick:()=>policy.save(name,[])},"手動"),
          el("button",{type:"button",class:"akey sm",title:"只允許自動補回這顆 LoRA 在正面詞中已選的項目",onclick:()=>{
            const have=new Set(splitWords(ta.value.replaceAll(slot,",")).map(norm));
            const picked=[...new Set(sets.flat().filter(w=>have.has(norm(w))))];
            if(!picked.length)return toast("先選要保留的觸發詞","err");
            policy.save(name,picked);
          }},"記住已選"));
        if(active&&selected.length)control.append(el("small",{translate:"no"},selected.join(", ")));
        wrap.append(control);
      }
      const toggle=(words,label)=>{
        const b=el("button",{type:"button",class:"ag-tag",translate:"no",onclick:()=>editText(ta,toggleWords(ta.value,words))},label);
        b._words=words.map(norm);
        return b;
      };
      for (const [i,set] of sets.entries()) {
        const row=el("div",{class:"ag-tags"});
        if (set.length>1) row.append(toggle(set,"整組"));
        if (sets.length>1 && set.length>1) row.append(el("button",{type:"button",class:"ag-only",title:"移除同一顆 LoRA 其他組的搭配詞，保留獨立角色詞及其他文字",
          onclick:()=>editText(ta,toggleWords(ta.value,set,sets.filter(g=>g.length>1)))}, "只用第 "+(i+1)+" 組"));
        for (const word of set) row.append(toggle([word],word));
        wrap.append(row);
      }
      target.append(wrap);
    }
    target._sync=()=>{
      const have=new Set(splitWords(ta.value.replaceAll(slot,",")).map(norm));
      for(const b of target.querySelectorAll(".ag-tag")){
        const n=b._words.filter(t=>have.has(t)).length;
        b.setAttribute("aria-pressed",n===b._words.length?"true":n?"mixed":"false");
        if(b._words.length>1)b.textContent="整組 "+n+"/"+b._words.length;
      }
    };
  }
  target._sync?.();
}
export function bindEditor(current,save) {
  const ta=F("agPositive"), box=F("agTriggerGroups");
  let key="", timer=0, pending=null;
  function flush() {
    clearTimeout(timer);
    if(!pending)return;
    const {id,text}=pending;
    pending=null;
    return save({positive:text},id);
  }
  function update() {
    box._sync?.();
    F("agTagCount").textContent=splitWords(ta.value).length+" 段";
    F("agSlot").disabled=ta.value.includes(slot)||F("agPosMode").value==="hint";
  }
  ta.addEventListener("input",()=>{
    if(!key)return;
    update();
    pending={id:key,text:ta.value};
    clearTimeout(timer);
    timer=setTimeout(flush,300);
  });
  ta.onchange=flush;
  weightKeys(ta);
  weightKeys(F("agBNeg"));
  F("agPosMode").onchange=e=>{flush();save({positive_mode:e.target.value});};
  F("agAutoTriggers").onchange=e=>save({auto_triggers:e.target.checked});
  F("agFinalReview").onchange=e=>save({final_review:e.target.checked});
  F("agReviewOn").onchange=e=>save({review_prompts:e.target.checked});
  F("agSlot").onclick=()=>editText(ta, [ta.value.trim(),slot].filter(Boolean).join(", "));
  F("agTakePositive").onclick=()=>{
    const text=F("prompt").value;
    if(!text.trim())return toast("生成頁的正面提示詞是空的","err");
    if(ta.value.trim() && text!==ta.value && !confirm("用生成頁的正面詞取代目前手寫內容？"))return;
    editText(ta,text);
  };
  return {
    flush,
    paint(metadata) {
      const s=current();if(!s)return;
      if(key!==s.id){flush();key=s.id;}
      const st=s.settings;
      if(!pending && ta.value!==(st.positive||""))ta.value=st.positive||"";
      const mode=st.positive_mode||"locked";
      F("agPosMode").value=mode;
      F("agPosHint").textContent=modeTips[mode];
      F("agAutoTriggers").checked=mode!=="exact" && st.auto_triggers!==false;
      F("agAutoTriggers").disabled=mode==="exact";
      F("agReviewOn").checked=!!st.review_prompts;
      F("agReviewLabel").hidden=st.mode==="prompt";
      F("agFinalReview").checked=!!st.final_review;
      F("agFinalLabel").hidden=st.mode==="prompt";
      cardGroups(box,ta,st.base?.loras||[],metadata,{id:s.id,rules:st.trigger_rules,enabled:mode!=="exact"&&st.auto_triggers!==false,
        save(name,words){
          if(current()?.id!==s.id)return;
          flush();
          const rules={...current().settings.trigger_rules};
          if(words===null)delete rules[name];else rules[name]=words;
          save({trigger_rules:rules},s.id).then(ok=>{if(ok)toast("這顆 LoRA 的規則已儲存，新對話也會沿用","ok")});
        }});
      update();
    }
  };
}

export function reviewCard(d,metadata,submit) {
  const p=d.params, name="agReview-"+d.key;
  const local=store.get(name,null);
  const positive=el("textarea",{rows:5,id:"agReviewPositive",spellcheck:"false",translate:"no"});
  const negative=el("textarea",{rows:2,id:"agReviewNegative",spellcheck:"false",translate:"no"});
  positive.value=local?.positive??p.prompt??"";
  negative.value=local?.negative??p.negative??"";
  const groups=el("div",{class:"ag-review-groups"});
  const remember=()=>{
    store.set(name,{positive:positive.value,negative:negative.value});
    groups._sync?.();
  };
  for(const ta of [positive,negative]){weightKeys(ta);ta.oninput=remember;}
  cardGroups(groups,positive,p.loras||[],metadata);
  const send=el("button",{type:"button",class:"akey go",id:"agApprove"},"確認生成");
  const cancel=el("button",{type:"button",class:"akey",id:"agReject"},"取消這輪");
  const reset=el("button",{type:"button",class:"akey sm"},"還原本輪");
  reset.onclick=()=>{positive.value=p.prompt;negative.value=p.negative||"";remember();};
  async function decide(ok){
    if(send.disabled)return;
    if(ok && !positive.value.trim()){positive.focus();return toast("正面提示詞不能空白","err");}
    send.disabled=cancel.disabled=reset.disabled=true;
    try {
      if(await submit({key:d.key,ok,prompt:positive.value,negative:negative.value}))store.set(name,null);
    } finally { send.disabled=cancel.disabled=reset.disabled=false; }
  }
  send.onclick=()=>decide(true); cancel.onclick=()=>decide(false);
  const dims=p.size_mode==="auto"?"依原圖比例":p.width&&p.height?p.width+" × "+p.height:"";
  return el("section",{class:"ag-review",id:"agReview","aria-label":"生成前確認"},
    el("div",{class:"ag-review-head"},el("strong",{},"第 "+d.round+" 輪 · 等你確認"),el("span",{},[d.cloud?"雲端":"本機",dims,d.count+" 張"].filter(Boolean).join(" · "))),
    el("div",{class:"muted sm"},"本輪送出前可直接修改，確認後不再補詞。下輪沿用生圖設定。"),
    d.event?.added?.length?el("div",{class:"sm ag-added"},"已自動補入："+d.event.added.join(", ")):null,
    el("label",{for:positive.id},"正面提示詞"),positive,
    groups.querySelector("details")?groups:null,
    el("label",{for:negative.id},"反向提示詞"),negative,
    el("div",{class:"row gap wrap"},reset,el("span",{class:"sp"}),cancel,send));
}

export function tracePrompt(ev) {
  if(!ev.model_prompt && !ev.fixed_text && !ev.added?.length)return null;
  const used=ev.used_prompt||ev.action?.prompt||"";
  const final=new Set(splitWords(used).map(norm));
  const removed=splitWords(ev.model_prompt).filter(w=>!final.has(norm(w)));
  const line=(title,value)=>value?el("div",{},el("strong",{},title),el("pre",{translate:"no"},value)):null;
  return el("details",{class:"ag-trace"},el("summary",{},"提示詞對照"),
    line(ev.fixed_mode==="hint"?"手寫參考":"手寫固定",ev.fixed_text),
    line("助手原稿",ev.model_prompt),
    line("繪匣送審前自動補入",ev.added?.join(", ")),
    line("原稿中未送出的片段",removed.join(", ")),
    ev.reviewed?line("確認後送出",used):null);
}
