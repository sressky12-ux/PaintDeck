// LoRA 卡匣只保存可重現的疊加參數。成品永遠取自圖庫紀錄，不讀畫面上的滑桿。
import { el, api, toast } from "./util.js";

export function snapshot(rows) {
  if (!Array.isArray(rows) || !rows.length) throw Error("沒有可儲存的 LoRA");
  const seen = new Set();
  return rows.map(l => {
    if (!l || typeof l.name !== "string" || !l.name.trim() || !Number.isFinite(l.strength)
      || (l.strength_clip != null && !Number.isFinite(l.strength_clip))) throw Error("LoRA 名稱或強度不完整");
    if (seen.has(l.name)) throw Error("組合有重複的 LoRA：" + l.name);
    seen.add(l.name);
    const row = {name:l.name, strength:l.strength, enabled:l.enabled !== false};
    if (l.strength_clip != null) row.strength_clip = l.strength_clip;
    return row;
  });
}

export function resolveStack(rows, available, mismatch) {
  const list = snapshot(rows);
  const index = new Map(available.map(l => [l.name, l]));
  const missing = list.filter(l => !index.has(l.name));
  if (missing.length) throw Error("缺少 LoRA：" + missing.map(l=>l.name).join("、"));
  const bad = list.filter(l => l.enabled && mismatch(l));
  if (bad.length) throw Error("與目前模型不相容：" + bad.map(l=>l.name).join("、"));
  return list.map(l => {
    const {title,min,max,slider} = index.get(l.name);
    return {...l,title,min,max,slider};
  });
}

const kind = "lora_group";
const label = a => a.map(l => l.name.split(/[\\/]/).pop().replace(/\.safetensors$/i,"") + " " + l.strength +
  (l.strength_clip == null ? "" : " / CLIP " + l.strength_clip) + (l.enabled ? "" : "（關）")).join("、");
const button = (name,onclick,cls="") => el("button",{type:"button",class:"akey sm "+cls,onclick},name);

export function mountGroups(ctx) {
  const F = id => document.getElementById(id);
  let groups=[], recipes=[], undo=null, revision=0, sending=false;
  const dlg=F("lgDialog"), input=F("lgInput"), list=F("lgList"), error=F("lgError");
  function update() {
    const rows=ctx.rows();
    F("lgSave").disabled=!rows.length;
    F("lgUndo").disabled=!undo;
    let active;
    if (rows.length) {
      try {
        const key=JSON.stringify(snapshot(rows));
        active=groups.find(g=>JSON.stringify(g.data.loras)===key);
      } catch { /* 編輯中的無效值不標為已套用 */ }
    }
    for (const b of F("lgQuick").children) b.setAttribute("aria-pressed",String(b.dataset.id===String(active?.id)));
  }
  function receive(all) {
    recipes=all.filter(g=>g.kind==="set" && Array.isArray(g.data?.loras) && g.data.loras.length);
    groups=all.filter(g=>g.kind===kind && Array.isArray(g.data?.loras)).sort((a,b)=>b.updated-a.updated||b.id-a.id);
    F("lgQuick").replaceChildren(...groups.slice(0,6).map(g=>{
      const b=button(g.name,()=>apply(g));
      b.dataset.id=g.id;
      try { b.title=label(snapshot(g.data.loras)); } catch { b.title="資料不完整"; }
      return b;
    }));
    F("lgQuick").hidden=!groups.length;
    update();
  }
  function apply(g) {
    try {
      const next=resolveStack(g.data.loras,ctx.available(),ctx.mismatch);
      undo={before:structuredClone(ctx.rows()),after:JSON.stringify(snapshot(next)),model:ctx.model()};
      ctx.replace(next);
      if(dlg.open)dlg.close();
      toast("已套用「"+g.name+"」，可復原","ok");
    } catch(e) {
      if(dlg.open)error.textContent=e.message;
      else toast(e.message,"err");
    }
  }
  F("lgUndo").onclick=()=>{
    if(!undo)return;
    if(ctx.model()!==undo.model)return toast("請切回原本的模型再復原","err");
    const rows=ctx.rows();
    if((!rows.length||JSON.stringify(snapshot(rows))!==undo.after) && !confirm("已調整過卡匣，仍要復原到套用組合前嗎？"))return;
    const prev=undo.before;undo=null;ctx.replace(prev);
  };
  function open(title,placeholder) {
    F("lgTitle").textContent=title;
    list.replaceChildren();error.textContent="";
    input.value="";input.placeholder=placeholder;input.setAttribute("aria-label",placeholder);
    input.oninput=null;input.onkeydown=null;
    F("lgConfirm").hidden=true;
    if(!dlg.open)dlg.showModal();
    input.focus();
  }
  async function refresh() {
    const seq=++revision;
    const all=await api("/api/lib");
    if(seq===revision)receive(all);
    return all;
  }
  function save(rows, family, source) {
    if(sending)return;
    let data;
    try { data={loras:snapshot(rows)}; } catch(e){return toast(e.message,"err");}
    open(source,"輸入組合名稱");
    list.textContent=label(data.loras);
    const ok=F("lgConfirm");
    ok.hidden=false;
    input.onkeydown=e=>{if(e.key==="Enter"&&!e.isComposing){e.preventDefault();ok.click();}};
    ok.onclick=async()=>{
      const name=input.value.trim();
      if(!name){error.textContent="請輸入組合名稱";input.focus();return;}
      if(sending)return;
      ok.disabled=input.disabled=sending=true;
      error.textContent="";
      try {
        const all=await refresh();
        if(!dlg.open)return;
        const old=all.find(x=>x.kind===kind&&x.name===name);
        if(old&&!confirm("更新已儲存的組合「"+name+"」？"))return;
        const item=await api("/api/lib",{json:{id:old?.id,kind,name,family:family||"any",data}});
        revision++;
        receive([item,...recipes,...groups.filter(x=>x.id!==item.id)]);
        dlg.close();F("lgQuick").scrollLeft=0;
        toast("已儲存「"+name+"」，可在 LoRA 卡匣套用","ok");
      } catch(e){error.textContent=e.message;}
      finally{ok.disabled=input.disabled=sending=false;}
    };
  }
  F("lgSave").onclick=()=>save(ctx.rows(),ctx.family(),"儲存目前卡匣");
  F("lgClose").onclick=()=>dlg.close();
  F("lgAll").onclick=async()=>{
    if(sending)return;
    open("LoRA 組合","搜尋組合或 LoRA 名稱");
    const render=()=>{
      const q=input.value.trim().toLowerCase();
      list.replaceChildren();
      for(const g of groups){
        let detail;
        try {detail=label(snapshot(g.data.loras));}catch{detail="資料不完整";}
        if(![g.name,detail].join(" ").toLowerCase().includes(q))continue;
        const pick=button(g.name,()=>apply(g),"lg-pick");
        pick.append(el("small",{},detail));
        const remove=button("刪除",async()=>{
          if(!confirm("刪除組合「"+g.name+"」？不會刪除 LoRA 檔案。"))return;
          remove.disabled=true;
          try {
            await api("/api/lib/"+g.id,{method:"DELETE"});
            revision++;receive([...recipes,...groups.filter(x=>x.id!==g.id)]);
            if(input.oninput===render)render();
          }catch(e){error.textContent=e.message;remove.disabled=false;}
        });
        list.append(el("div",{class:"lg-entry"},pick,remove));
      }
      for(const g of recipes){
        if(![g.name,...g.data.loras.map(l=>l?.name)].join(" ").toLowerCase().includes(q))continue;
        const pick=button("從配方儲存 · "+g.name,()=>save(g.data.loras,g.family,"只取配方中的 LoRA"),"lg-pick");
        pick.append(el("small",{},g.data.loras.length+" 顆 · 不套用其他設定"));
        list.append(el("div",{class:"lg-entry"},pick));
      }
      if(!list.children.length)list.textContent=q?"沒有相符組合":"調好強度後按「存成組合」，或從成品選單儲存。";
    };
    input.oninput=render;render();
    try {await refresh();if(input.oninput===render)render();}catch(e){error.textContent=e.message;}
  };
  return {update,receive,save};
}
