// Single source for the model shelf, shot inspector and local-install dialog.
// “Ready” means a usable model header, not that its engine / VAEs are present.
export const modelStates = {
  ready: "已安裝", download: "可下載", review: "待確認", incompatible: "不相容",
};
export const modelSources = {
  tela: "Tela", legacy: "Tela 舊目錄", comfy: "ComfyUI", standard: "標準套件",
};
export const modelUsable = x => x?.state === "ready" || x?.state === "download";
export const modelPrecision = p => p && p !== "auto" ? p.toUpperCase() : "自動";
export function safeCheckpoint(name) {
  if (typeof name !== "string" || new TextEncoder().encode(name).length > 512) return false;
  const parts = name.split("/"), file = parts.at(-1);
  return parts.length <= 9 && new TextEncoder().encode(file).length <= 260 &&
    file.endsWith(".safetensors") && parts.every(s => s && s === s.trim() && !/^[.-]|[. ]$|[\\:*?"<>|\x00-\x1f\x7f-\x9f]/.test(s));
}
export function catalogRows(data) {
  if (Array.isArray(data?.catalog?.entries)) return data.catalog.entries;
  // Old server during an update: allow viewing the list, never invent a download.
  return (data?.choices || []).map(name => ({name, state:"ready", source:"tela", precision:"auto"}));
}
export function selectedModel(data, selected) {
  return catalogRows(data).find(r => r.name === (selected || data?.default));
}
export function fillCheckpoints(el, data, selected = "") {
  const main = data?.default, rows = catalogRows(data);
  const entry = selectedModel(data, selected);
  el.dataset.stationModel = main || "";
  el.dataset.precision = entry?.precision || "";
  el.dataset.checkpoint = selected || main || "";
  el.replaceChildren(new Option(main ? "跟著預設 · " + main : "跟著預設", ""));
  for (const [state,label] of Object.entries(modelStates)) {
    const items = rows.filter(x => x.state === state);
    if (!items.length) continue;
    const group = document.createElement("optgroup");
    group.label = label + " · " + items.length;
    for (const x of items) {
      const opt = new Option(x.name + (x.precision && x.precision !== "auto" ? " · " + modelPrecision(x.precision) : ""), x.name);
      opt.disabled = !modelUsable(x);
      opt.title = [modelSources[x.source], x.reason].filter(Boolean).join(" · ");
      group.append(opt);
    }
    el.append(group);
  }
  if (selected && !entry) el.add(new Option(selected + (data ? " · 這台沒有" : " · 讀取中"), selected));
  el.value = selected;
  return entry;
}
export function modelSummary(x) {
  if (!x) return "這台電腦沒有這顆底模。請改選，或放入 models\\tela\\diffusion_models 後重新掃描。";
  const info = [modelStates[x.state], modelSources[x.source], modelPrecision(x.precision)];
  if (x.state !== "ready") info.push(x.reason);
  else if (x.control === false) info.push("不支援動作控制");
  if (x.duplicates) info.push("另有 " + x.duplicates + " 個同名檔");
  return info.filter(Boolean).join(" · ");
}
export function requiredFiles(plan) {
  if (!Array.isArray(plan?.missing) || !Number.isSafeInteger(plan.engine) || plan.engine < 0 ||
      typeof plan.ffmpeg !== "boolean" || !safeCheckpoint(plan.checkpoint) ||
      plan.missing.some(x => !x?.name || !Number.isSafeInteger(x.size) || x.size < 0))
    throw Error("缺件檢查未完成，請重新整理繪匣再試。");
  const files = [...plan.missing];
  if (plan.engine) files.push({name:"Tela",size:plan.engine});
  if (plan.ffmpeg) files.push({name:"FFmpeg",size:114768076});
  return {...plan, names:files.map(x=>x.name), bytes:files.reduce((n,x)=>n+x.size,0)};
}
export async function requirements(api, checkpoint = "", text_encoder = "", mode = "fast") {
  const plan = requiredFiles(await api("/api/film/tela/requirements", { json:{ checkpoint, text_encoder, mode } }));
  if ((checkpoint && plan.checkpoint !== checkpoint) || (text_encoder && plan.text_encoder !== text_encoder))
    throw Error("模型已變更，請重新檢查。");
  return plan;
}
export const sizeLabel = n => n >= 1e9 ? (n / 1e9).toFixed(2) + " GB" : n>=1e6 ? Math.ceil(n/1e6)+" MB" : n>=1000 ? Math.ceil(n/1000)+" KB" : n+" B";
export const missingLabel = plan => plan.names.length
  ? "需要補齊約 " + sizeLabel(plan.bytes) + " · " + plan.names.join("、") : "已找到必要套件";
