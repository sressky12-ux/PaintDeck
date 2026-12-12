// 安裝助手與生圖站共用設定；只有明確的 engine 作業可以更換引擎。
import { api, toast, uploadFile, store } from "./util.js";
import { app } from "./state.js";

const get = id => document.getElementById(id);
const setup = (path, body) => api("/api/setup/" + path, {
  headers: {"X-Anima-Setup":"1"}, timeout: 60000, ...(body ? {json:body} : {})
});
let checking, repairing, last;
const ai = p => ["joy","pe","pe_35b"].includes(p.id);
const size = n => n >= 1e9 ? (n/1e9).toFixed(2)+" GB" : Math.ceil(n/1e6)+" MB";
export function summary(r) {
  const packs = r.packs.filter(p=>!p.id.startsWith("lite_"));
  const ready = packs.filter(p=>p.tool && !p.missing.missing);
  const affected = packs.filter(p=>ai(p) && p.files > 0 && !p.missing.missing && !r.llama);
  const partial = packs.filter(p=>p.missing.missing && p.missing.missing < p.files && !p.optional);
  return {ready,affected,partial};
}
function paint(r) {
  const {ready,affected,partial} = summary(r);
  api("/api/system").then(s=>{
    const g = 2**30, vram = s.vram?.total/g, ram = s.ram?.total/g;
    get("healthAdvice").textContent = [s.vram?.name, vram && Math.round(vram)+" GB 顯存",
      ram && Math.round(ram)+" GB 記憶體", s.disk?.free && "資料碟可用 "+size(s.disk.free),
      r.variant === "cpu" || vram < 7.6 ? "建議先試 Anima 或 MOSS 4B" :
        ram < 30 ? "建議先用較小模型，35B 助手可改接 API" :
        vram < 12 ? "建議用低顯存設定，影片與本機助手分開跑" : ""].filter(Boolean).join(" · ");
  }).catch(()=>{});
  get("healthTest").disabled = !r.tagger && !ready.some(p=>p.id==="joy");
  const engine = r.build ? "llama.cpp b"+r.build : "未偵測到可用引擎";
  get("healthState").textContent = [r.variant.toUpperCase(), "ComfyUI "+(r.comfy || "版本未知")+(r.old?"（建議更新）":""),
    engine, ready.length+" 項檔案齊全"].join(" · ");
  const list = get("healthList");
  list.replaceChildren();
  for (const p of [...affected,...partial,...ready]) {
    const item = document.createElement("li");
    item.textContent = p.label + "　" + (p.missing.missing ? "缺 "+p.missing.missing+" 個檔案" : p.tool ? "檔案齊全" : "需要共用引擎");
    list.append(item);
  }
  const fix = get("healthFix");
  fix.hidden = r.llama || !(affected.length || r.build);
  fix.textContent = "修復共用引擎（"+size(r.download)+"）";
  const note = get("engineNotice");
  note.hidden = !affected.length || sessionStorage.getItem("engineSkip") === String(r.minimum);
  get("engineMessage").textContent = affected.map(p=>p.label).join("、")+" 的模型已齊。"+engine+"，需要相容的 b"+r.minimum+" 以上版本。";
}
export function health(force=false) {
  if (checking) return checking;
  if (!force && last && Date.now()-last.at < 60000) return Promise.resolve(last.data);
  checking = setup("health").then(r=>{
    if (!Array.isArray(r?.packs)) throw Error("此版本無法檢查引擎，請開啟安裝助手。");
    last = {at:Date.now(),data:r};
    if (get("healthState")) paint(r);
    return r;
  }).finally(()=>{checking=null;});
  return checking;
}
export function autoAllowed(r) {
  return !r.external && r.variant !== "unknown" && !r.llama && r.build > 0 && r.build < r.minimum && summary(r).affected.length > 0;
}
async function install(r, automatic) {
  if (r.llama) return true;
  if (r.variant === "unknown") throw Error("無法判斷顯示卡，請先到安裝助手指定環境。");
  const st = await api("/api/pe/status");
  if (st.running || st.busy) throw Error("本機 AI 正在使用引擎，請等工作完成後點頂列的模型名稱卸載，再重試。");
  if (!(automatic && autoAllowed(r)) && !confirm("更新共用 llama.cpp 引擎？下載約 "+size(r.download)+"。\n保留舊版備份，不下載模型。"+(r.external?"\n目前使用外部 ComfyUI，將更新它的繪匣引擎。":""))) return false;
  const line = get("healthProgress");
  line.hidden = false;
  const text = s=>{
    line.textContent=s;
    if (get("healthState")) get("healthState").textContent=s;
  };
  text("準備下載引擎…");
  toast("正在更新共用引擎，可在設定查看進度。","ok");
  await setup("run",{only:"engine"});
  for (;;) {
    await new Promise(resolve=>setTimeout(resolve,1000));
    const s = await setup("status");
    const {done,total} = s.overall;
    text(s.phase+(total ? " · "+size(done)+" / "+size(total) : ""));
    if (!s.running) {
      if (!s.finished || s.cancelled || s.problems?.length) throw Error(s.problems?.[0] || "引擎更新未完成");
      break;
    }
  }
  if (!(await health(true)).llama) throw Error("複檢未通過，請開啟安裝助手。");
  await app.refreshState();
  toast("引擎已更新並通過啟動測試。","ok");
  return true;
}
export async function ensureEngine(automatic=false) {
  if (repairing) return repairing;
  let r;
  try { r = await health(); }
  catch (e) {
    // 遠端節點或較舊的 headless 服務沒有安裝助手，已可用時沿用原流程。
    if (app.state?.pe?.available?.server) return true;
    throw e;
  }
  if (r.llama) return true;
  if (automatic && !autoAllowed(r)) return false;
  if (!repairing) repairing = install(r,automatic).finally(()=>{
    repairing=null;
    get("healthProgress").hidden=true;
  });
  return repairing;
}
export function initHealth() {
  const failed = e=>{get("healthState").textContent=e.message;toast(e.message,"err");};
  get("healthCheck").onclick = ()=>health(true).catch(failed);
  get("healthFix").onclick = get("engineFix").onclick = ()=>ensureEngine().catch(failed);
  get("engineLater").onclick = ()=>{
    get("engineNotice").hidden=true;
    sessionStorage.setItem("engineSkip",String(last.data.minimum));
  };
  const auto = get("healthAuto");
  auto.checked = store.get("healthAuto",false) === true;
  auto.onchange = ()=>store.set("healthAuto",auto.checked);
  get("healthTest").onclick = testCaption;
  health().then(async r=>{
    if (!auto.checked || !autoAllowed(r) || new URLSearchParams(location.search).has("solo")) return;
    const key = "attempt."+r.build+"."+r.minimum;
    if (sessionStorage.getItem(key)) return;
    sessionStorage.setItem(key,"1");
    await ensureEngine(true);
  }).catch(e=>{get("healthState").textContent=e.message;});
}
import { ensureFeature } from "./feature-install.js";
export async function prepareLocal(feature, brain) {
  try {
    const route = (await api("/api/llm")).routes?.[feature]?.brain;
    const active = route && route !== "page" ? route : brain;
    if (active && !["35b","auto","page"].includes(active)) return true;
  } catch { return true; } // 無法解析時交回原本的後端路由，不代選本機。
  try {
    if (!(await ensureEngine())) return false;
    const av = app.state?.pe?.available;
    if (av && !av.adult) return ensureFeature("pe","AI 改寫與生圖助手");
    return true;
  } catch(e) { toast(e.message,"err"); return false; }
}

async function testCaption() {
  const button=get("healthTest"), out=get("healthResult");
  if (button.disabled || button.dataset.running) return;
  button.dataset.running="1";
  button.disabled=true;
  out.hidden=false;
  out.textContent="正在核對本機模型與佇列…";
  const results=[];
  try {
    const [r,pe] = await Promise.all([health(true),api("/api/pe/status")]);
    button.disabled=true;
    if (pe.busy || app.state?.remaining > 0 || repairing) throw Error("目前有工作執行中，請稍後再測。");
    const response = await fetch("/static/health-sample.png");
    if (!response.ok) throw Error("讀不到內建測試圖。");
    const {name}=await uploadFile(await response.blob());
    const run=async(label,fn)=>{
      out.textContent=[...results,label+" 實測中…"].join(" · ");
      try { results.push(label+" "+await fn()); }
      catch(e) { results.push(label+" 未通過，"+e.message); }
    };
    if (r.tagger) await run("WD",async()=>{
      const tags=await api("/api/tagger",{json:{name,general:0.35},timeout:180000});
      if (!Array.isArray(tags.general)) throw Error("沒有收到標籤結果");
      return "已回傳 "+tags.general.length+" 個一般標籤";
    });
    if (summary(r).ready.some(p=>p.id==="joy")) await run("JoyCaption",async()=>{
      const v=await api("/api/pe/joycaption",{json:{name,rid:"health-"+Date.now(),prompt:"Describe this icon in one short English sentence."},timeout:300000});
      if (!v.prompt?.trim()) throw Error("回傳空白");
      return "已回傳描述「"+v.prompt.slice(0,140)+"」";
    });
    out.textContent=results.join(" · ") || "尚未安裝可測試的圖片反推功能。";
  } catch(e) { out.textContent=e.message; }
  finally { delete button.dataset.running; button.disabled=false; }
}
