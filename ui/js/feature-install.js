// 本機缺件才提示。不同入口共用下載，拒絕、失敗或中斷都不執行原操作。
import { api, toast } from "./util.js";
import { app } from "./state.js";
const active = new Map();
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
// 下載安裝清單裡的一個檔，等到下載完（導演台的 Tela 一鍵安裝也用）
export async function downloadListed(rel) {
  const r = await api("/api/models/fetch_listed", {json:{rel}});
  if (r.have) return;
  for (;;) {
    await delay(1200);
    const list = (await api("/api/models/downloads")).downloads;
    const job = list.find(d => d.id === r.id);
    if (!job) throw new Error("找不到下載進度，請到設定檢查下載清單。");
    if (job.status === "done") return;
    if (job.status !== "run") throw new Error(job.error || "已中斷下載，可在設定重試。");
  }
}
async function install(id, label) {
  const {files} = await api("/api/models/fetch_listed", {json:{check_pack:id}});
  if (!files.length) return true;
  const gb = (files.reduce((n,f) => n + f.size, 0) / 1e9).toFixed(2);
  if (!confirm(`使用「${label}」還需要 ${files.length} 個模型檔，共 ${gb} GB。下載完會繼續剛才的操作。\n\n${files.map(f => f.rel.split("/").pop()).join("\n")}\n\n現在下載嗎？`)) return false;
  toast("正在補裝「" + label + "」，可在設定查看進度或取消下載。", "ok");
  for (const {rel} of files) await downloadListed(rel);
  const after = await api("/api/models/fetch_listed", {json:{check_pack:id}});
  if (after.files.length) throw Error("複檢仍找不到 "+after.files[0].rel+"，請核對模型位置。");
  await app.refreshState();
  return true;
}
export function ensureFeature(id, label) {
  if (!active.has(id)) active.set(id, install(id,label).catch(e => {
    toast("補裝失敗：" + e.message, "err"); return false;
  }).finally(() => active.delete(id)));
  return active.get(id);
}
