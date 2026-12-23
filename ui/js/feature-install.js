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
// only：只補這幾個檔（這一包的其他精度、使用者已經有替代檔的不用下）
async function missing(id, only) {
  const {files} = await api("/api/models/fetch_listed", {json:{check_pack:id}});
  return only ? files.filter(f => only.includes(f.rel)) : files;
}
async function install(id, label, only) {
  const files = await missing(id, only);
  if (!files.length) return true;
  const gb = (files.reduce((n,f) => n + f.size, 0) / 1e9).toFixed(2);
  if (!confirm(`使用「${label}」還需要 ${files.length} 個模型檔，共 ${gb} GB。下載完會繼續剛才的操作。\n\n${files.map(f => f.rel.split("/").pop()).join("\n")}\n\n現在下載嗎？`)) return false;
  toast("正在補裝「" + label + "」，可在設定查看進度或取消下載。", "ok");
  for (const {rel} of files) await downloadListed(rel);
  const after = await missing(id, only);
  if (after.length) throw Error("複檢仍找不到 "+after[0].rel+"，請核對模型位置。");
  await app.refreshState();
  return true;
}
export function ensureFeature(id, label, only) {
  if (!active.has(id)) active.set(id, install(id,label,only).catch(e => {
    toast("補裝失敗：" + e.message, "err"); return false;
  }).finally(() => active.delete(id)));
  return active.get(id);
}
/** 用 MiniMax H3 Image 前先查主模型、VAE、文字編碼器，缺了就問要不要補（2026-12-22 回報：只有主模型也送得出去，跳出叫人裝 H3 影片的錯）。
 *  hasModel：模型清單裡有沒有主模型；te：生成頁選的文字編碼器（空白＝預設） */
export async function ensureMmimage(hasModel, te = "") {
  const state = await api("/api/play/models?te=" + encodeURIComponent(te)).catch(() => ({}));  // 查不到就不擋，送出後 ComfyUI 會自己報
  const need = [...(state.mmimage_missing || [])];
  if (!hasModel) need.unshift("diffusion_models/minimax_h3_image_pruned_w4a8.safetensors");
  return !need.length || ensureFeature("lite_h3image", "MiniMax H3 Image（圖片，不是影片）", need);
}
