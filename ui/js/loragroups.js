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
// 26.1213.2 以前的伺服器只接受整套設定。只認自己寫入的標記，避免誤改一般配方。
export function isGroup(item) {
  return item.kind === kind || (item.kind === "set" && item.data?.paintdeck_lora_group === 1);
}

export async function writeGroup(body, post) {
  try {
    return await post(body);
  } catch (e) {
    if (e.status !== 400 || !["不認得的類型","不认得的类型","Unknown type"].includes(e.data?.error)) throw e;
    return post({...body, kind:"set", data:{...body.data, paintdeck_lora_group:1}});
  }
}

const label = a => a.map(l => l.name.split(/[\\/]/).pop().replace(/\.safetensors$/i,"") + " " + l.strength +
  (l.strength_clip == null ? "" : " / CLIP " + l.strength_clip) + (l.enabled ? "" : "（關）")).join("、");
const button = (name,onclick,cls="") => el("button",{type:"button",class:"akey sm "+cls,onclick},name);

const baseName = name => name.split(/[\\/]/).pop().replace(/\.safetensors$/i,"");
function preview(rows, family, ctx) {
  const available = new Set(ctx.available().map(x=>x.name));
  const table=el("div",{class:"lg-stack"});
  const head=el("div",{class:"lg-line lg-columns"},el("span",{},"序"),el("span",{},"LoRA 名稱"),el("span",{},"權重"),el("span",{},"CLIP"),el("span",{},"狀態"));
  table.append(head);
  let blocked=false;
  rows.forEach((l,i)=>{
    const missing=!available.has(l.name), incompatible=!missing&&l.enabled&&ctx.mismatch(l);
    const state=missing?"缺檔":incompatible?"不相容":l.enabled?"啟用":"停用";
    const key=missing||incompatible?"bad":l.enabled?"ok":"off";
    if(key==="bad")blocked=true;
    const name=el("div",{class:"lg-file",title:l.name,translate:"no"},baseName(l.name));
    const cut=Math.max(l.name.lastIndexOf("/"),l.name.lastIndexOf("\\"));
    if(cut>=0)name.append(el("small",{},l.name.slice(0,cut)));
    table.append(el("div",{class:"lg-line lg-"+key},el("span",{},String(i+1).padStart(2,"0")),name,
      el("b",{},String(l.strength)),el("span",{},String(l.strength_clip??"—")),el("span",{},state)));
  });
  const summary=el("div",{class:"lg-summary"},
    el("b",{},`啟用 ${rows.filter(l=>l.enabled).length} / ${rows.length}`),
    el("span",{translate:"no"},family||"any"));
  return {summary,table,blocked};
}
export function changes(before,after){
  const byName=new Map(before.map((x,i)=>[x.name,{...x,index:i}]));
  const lines=[];
  after.forEach((row,i)=>{
    const prev=byName.get(row.name);
    if(!prev){lines.push("＋ "+row.name);return}
    byName.delete(row.name);
    const diff=[];
    if(prev.index!==i)diff.push("#"+(prev.index+1)+" → #"+(i+1));
    if(prev.strength!==row.strength)diff.push(prev.strength+" → "+row.strength);
    if(prev.strength_clip!==row.strength_clip)diff.push("CLIP "+(prev.strength_clip??"—")+" → "+(row.strength_clip??"—"));
    if(prev.enabled!==row.enabled)diff.push(row.enabled?"改為啟用":"改為停用");
    if(diff.length)lines.push(row.name+"　"+diff.join(" · "));
  });
  for(const name of byName.keys())lines.push("− "+name);
  return lines;
}
function explain(e,operation) {
  const detail=e.message||String(e);
  if(e.status===401||e.status===403)return "連線授權失效，請檢查登入或代理設定。";
  if(e.status===404)return "找不到組合或服務，請重新整理清單並確認連線。";
  if(e.status===400&&/不認得的類型|不认得的类型|Unknown type/.test(detail))
    return "後端不支援此格式，請確認繪匣網頁和伺服器版本。";
  if(e instanceof TypeError||/逾時|timeout/i.test(detail))
    return operation==="讀取"?"無法讀取清單，請確認伺服器連線後再試。":"尚未確認是否寫入。請先重新讀取清單，避免重複操作。";
  return operation+"失敗 · "+detail;
}
const availabilityHint="請檢查目前工作節點的 LoRA 清單與模型家族。原卡匣未變更。";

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
    recipes=all.filter(g=>g.kind==="set" && !isGroup(g) && Array.isArray(g.data?.loras) && g.data.loras.length);
    groups=all.filter(g=>isGroup(g) && Array.isArray(g.data?.loras)).sort((a,b)=>b.updated-a.updated||b.id-a.id);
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
      const issue=e.message+"。"+availabilityHint;
      if(dlg.open)error.textContent=issue;
      else toast(issue,"err");
    }
  }
  F("lgUndo").onclick=()=>{
    if(!undo)return;
    if(ctx.model()!==undo.model)return toast("請切回原本的模型再復原","err");
    const rows=ctx.rows();
    if((!rows.length||JSON.stringify(snapshot(rows))!==undo.after) && !confirm("已調整過卡匣，仍要復原到套用組合前嗎？"))return;
    const prev=undo.before;undo=null;ctx.replace(prev);
  };
  const ok=F("lgConfirm"),hint=F("lgHint"),warning=F("lgWarning");
  function open(title,placeholder) {
    F("lgTitle").textContent=title;
    list.replaceChildren();error.textContent=warning.textContent=hint.textContent="";
    input.value="";input.placeholder=placeholder;input.setAttribute("aria-label",placeholder);
    input.oninput=null;input.onkeydown=null;
    ok.hidden=true;
    if(!dlg.open)dlg.showModal();
    input.focus();
  }
  function lock(on){
    sending=on;
    for(const el of [input,ok,F("lgClose")])el.disabled=on;
    list.inert=on;
    dlg.setAttribute("aria-busy",String(on));
  }
  dlg.oncancel=e=>{if(sending)e.preventDefault()};
  async function refresh() {
    const seq=++revision;
    const all=await api("/api/lib",{timeout:15000});
    if(seq!==revision)return false;
    receive(all);
    return true;
  }
  function save(rows, family, source) {
    if(sending)return;
    let data;
    try { data={loras:snapshot(rows)}; } catch(e){return toast(e.message,"err");}
    open(source,"輸入組合名稱");
    const view=preview(data.loras,family,ctx);
    list.append(view.summary,view.table);
    hint.textContent=view.blocked?"可先儲存。套用前請補齊檔案或切換模型。":"只儲存名稱、順序與參數，不複製模型檔。";
    ok.hidden=false;
    function checkName(){
      const name=input.value.trim();
      const old=name&&groups.find(x=>x.name===name);
      warning.replaceChildren();
      ok.textContent=old?"檢查並覆寫":"儲存組合";
      if(!old)return;
      warning.append(el("b",{},"已有同名組合，儲存會覆寫原有內容。"));
      let diff;
      try{diff=changes(snapshot(old.data.loras),data.loras)}
      catch{diff=["舊組合資料不完整，無法比對。"]}
      if(old.family&&old.family!==(family||"any"))diff.unshift(old.family+" → "+(family||"any"));
      warning.append(el("div",{class:"lg-diff"},diff.join("\n")||"組合內容相同"));
    }
    input.oninput=()=>{error.textContent="";checkName()};
    input.onkeydown=e=>{if(e.key==="Enter"&&!e.isComposing){e.preventDefault();ok.click();}};
    checkName();
    ok.onclick=async()=>{
      const name=input.value.trim();
      if(!name){error.textContent="請輸入組合名稱";input.focus();return;}
      if(sending)return;
      const known=groups.find(x=>x.name===name);
      lock(true);
      ok.textContent="正在確認…";
      error.textContent="";
      let phase="讀取";
      try {
        if(!await refresh())throw Error("清單已變更，請再確認一次");
        const matches=groups.filter(x=>x.name===name);
        const old=matches[0];
        checkName();
        if(matches.length>1)throw Error("有多個同名組合，請換一個名稱儲存。");
        if(known && (!old || old.id!==known.id || old.updated!==known.updated || JSON.stringify(old.data)!==JSON.stringify(known.data))){
          error.textContent="組合已在其他地方變更，請重新確認內容後再儲存。";
          return;
        }
        if(old&&!confirm(`覆寫「${name}」？\n${warning.lastElementChild.textContent.slice(0,600)}\n\n只更新這筆組合，同名配方不受影響。`))return;
        phase="儲存";
        ok.textContent="儲存中…";
        const item=await writeGroup({id:old?.id,kind,name,family:family||"any",data},
          json=>api("/api/lib",{json,timeout:30000}));
        if(!isGroup(item)||!Array.isArray(item.data?.loras))throw Error("伺服器未回傳有效的 LoRA 組合，請重新整理確認");
        revision++;
        receive([item,...recipes,...groups.filter(x=>x.id!==item.id)]);
        dlg.close();F("lgQuick").scrollLeft=0;
        toast(item.kind==="set"?`已用相容格式儲存「${name}」，請確認伺服器版本`:"已儲存「"+name+"」，可在 LoRA 卡匣套用","ok");
      } catch(e){error.textContent=explain(e,phase);}
      finally{lock(false);if(dlg.open)checkName();}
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
      const visible=[...groups,...recipes].filter(g=>[g.name,...g.data.loras.map(l=>l?.name)].join(" ").toLowerCase().includes(q));
      hint.textContent=`組合 ${groups.length} · 可取用配方 ${recipes.length}`;
      for(const g of visible){
        const recipe=!isGroup(g);
        const card=el("details",{class:"lg-entry"});
        const summary=el("summary",{},el("b",{translate:"no"},g.name),el("small",{},recipe?"配方":g.kind==="set"?"相容格式":"組合"),el("small",{},`${g.data.loras.length} 顆`));
        card.append(summary);
        function fill(){
          if(!card.open||card.children.length>1)return;
          const actions=el("div",{class:"lg-actions"});
          try{
            const rows=snapshot(g.data.loras),view=preview(rows,g.family,ctx);
            card.append(view.summary,view.table);
            if(view.blocked)card.append(el("p",{class:"lg-problem"},recipe?"目前節點缺檔或模型不相容，仍可另存。":availabilityHint));
            const pick=recipe?button("另存為組合",()=>save(rows,g.family,"只取配方中的 LoRA"),"go"):button("套用組合",()=>apply(g),"go");
            pick.disabled=!recipe&&view.blocked;
            actions.append(pick);
          }catch(e){card.append(el("p",{class:"lg-problem"},e.message))}
          if(!recipe)actions.prepend(button("刪除",async()=>{
            if(sending||!confirm("刪除組合「"+g.name+"」？不會刪除 LoRA 檔案。"))return;
            error.textContent="";lock(true);
            try {
              await api("/api/lib/"+g.id,{method:"DELETE",timeout:30000});
              revision++;receive([...recipes,...groups.filter(x=>x.id!==g.id)]);
              render();
            }catch(e){error.textContent=explain(e,"刪除");}
            finally{lock(false);}
          }));
          card.append(actions);
        }
        card.ontoggle=fill;
        if(!list.children.length){card.open=true;fill()}
        list.append(card);
      }
      if(!visible.length)list.textContent=q?"沒有相符組合":"調好強度後按「存成組合」，或從成品選單儲存。";
    };
    input.oninput=render;render();
    try {await refresh();if(input.oninput===render)render();}catch(e){if(input.oninput===render)error.textContent=explain(e,"讀取");}
  };
  return {update,receive,save};
}
