// 全域拖放加裝模型（2026-12-10）：在視窗任何地方把 LoRA／主模型／VAE…拖進來就自動歸位。
// 拖曳中看不到檔名，只看得到類型：模型檔的類型是空的，圖片、影片、文字有類型 → 有類型的照舊交給各頁自己的拖放區。
// 放開時只要全部是模型檔就由這裡收（各頁的拖放區不會拿到 .safetensors）；混了別的檔就只收模型檔、其他的照舊往下傳。
// 後端：PUT /api/models/upload（LoRA 照家族分子資料夾、撞名回 conflict）、POST /api/models/place {same}、/api/models/discard、
// GET /api/models/learned（放好的 LoRA 去 Civitai 用 SHA256 查觸發詞、底模；查不到看檔頭）。設定頁「選檔案…」也走這裡。
import { el, api, toast, fmtBytes } from "./util.js";
import { app } from "./state.js";

const EXTS = ["safetensors", "sft", "ckpt", "pt", "pth", "bin", "gguf", "onnx"]; // 同 model_dirs::EXTS
const FAM = { anima: "Anima", qwen21: "Qwen 2.1", moss: "MOSS", krea2: "Krea 2", mmimage: "MiniMax H3 Image", sdxl: "SDXL", sd15: "SD1.5", flux: "Flux", sd3: "SD3" };
export const isModelFile = (f) => EXTS.includes((f.name.split(".").pop() || "").toLowerCase());

/** 拖的是檔案、而且每個都沒有圖片／影片／聲音／文字類型（模型檔、資料夾都是空類型） */
const looksModel = (dt) => !!dt && dt.types.includes("Files") && [...dt.items].every((i) => i.kind === "file" && !/^(image|video|audio|text)\//.test(i.type));

let overlay = null, tray = null, list = null, hideTimer = 0;

export function init() {
  overlay = el("div", { class: "mdrop-overlay", hidden: true, "aria-hidden": "true" },
    el("div", { class: "mdrop-msg" }, el("b", {}, "放開就加裝模型"), el("span", {}, "LoRA、主模型、VAE 都可以，會自動判斷要放哪裡")));
  document.body.append(overlay);
  // 冒泡階段才決定：各頁的拖放區（參考圖、圖庫匯入…）已經 preventDefault 的就讓它們自己亮
  document.addEventListener("dragover", (e) => {
    if (e.defaultPrevented || !looksModel(e.dataTransfer)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
    overlay.hidden = false;
    clearTimeout(hideTimer);
    hideTimer = setTimeout(hideOverlay, 200); // dragover 會一直來；離開視窗、按 Esc 之後就不來了
  });
  // 擷取階段先看：放開的有模型檔就先收走，免得圖片拖放區拿到 .safetensors 報錯
  document.addEventListener("drop", (e) => {
    hideOverlay();
    const files = [...(e.dataTransfer?.files || [])];
    const models = files.filter(isModelFile);
    if (!models.length) {
      // 空類型但不是模型檔（資料夾、zip…）：dragover 是這裡放行的，別讓視窗把檔案打開；不擋傳遞，各頁拖放區照樣收得到
      if (looksModel(e.dataTransfer)) e.preventDefault();
      return;
    }
    if (models.length === files.length) { e.preventDefault(); e.stopPropagation(); }
    addModels(models);
  }, true);
}

function hideOverlay() { clearTimeout(hideTimer); if (overlay) overlay.hidden = true; }

/** 收一批模型檔（kind＝"auto" 自己判斷分類，設定頁可以指定） */
export function addModels(files, kind = "auto") {
  for (const f of files) upload(f, kind);
}

function ensureTray() {
  if (tray?.isConnected) return;
  list = el("div", { class: "mdrop-list" });
  const close = el("button", { class: "mdrop-x", type: "button", "aria-label": "關閉加裝模型清單", title: "關閉（還在上傳的會繼續）", onclick: closeTray }, "×");
  // 放在提示訊息的欄位最下面：訊息會疊在它上面，不會互相蓋住；進度數字一直變，不要讓讀螢幕軟體一直念
  tray = el("div", { class: "mdrop-tray", role: "region", "aria-label": "加裝模型", "aria-live": "off" },
    el("div", { class: "mdrop-head" }, el("span", {}, "加裝模型"), close), list);
  (document.getElementById("toasts") || document.body).append(tray);
}

function closeTray() {
  // 還在跑或等你選的留著，其他收掉；全收完就整個關
  for (const r of [...list.children]) if (r.dataset.state === "done" || r.dataset.state === "err") r.remove();
  if (!list.children.length) tray.remove();
}

function row(name) {
  ensureTray();
  const bar = el("progress", { max: 1, value: 0 });
  const msg = el("div", { class: "mdrop-msgline" }, "上傳中…");
  const acts = el("div", { class: "mdrop-acts" });
  const r = el("div", { class: "mdrop-row", "data-state": "run" }, el("div", { class: "mdrop-name", translate: "no", title: name }, name), bar, msg, acts);
  list.prepend(r);
  const set = (state, text) => { r.dataset.state = state; msg.textContent = text; };
  return { r, bar, msg, acts, set };
}

function upload(file, kind) {
  const job = row(file.name);
  const xhr = new XMLHttpRequest();
  xhr.open("PUT", `/api/models/upload?name=${encodeURIComponent(file.name)}&kind=${encodeURIComponent(kind || "auto")}`);
  xhr.upload.onprogress = (e) => {
    if (!e.lengthComputable) return;
    job.bar.value = e.loaded / e.total;
    job.msg.textContent = `${Math.floor((e.loaded / e.total) * 100)}%・${fmtBytes(e.loaded)} / ${fmtBytes(e.total)}`;
  };
  xhr.onload = () => {
    let r = null;
    try { r = JSON.parse(xhr.responseText); } catch { /* 非 JSON */ }
    if (xhr.status !== 200) return job.set("err", r?.error || `HTTP ${xhr.status}`);
    job.msg.textContent = "整理中…";
    result(job, r);
  };
  xhr.onerror = () => job.set("err", "上傳失敗（連線中斷）");
  xhr.send(file);
}

/** 別的入口（設定頁「複製進來」）收件：結果一樣顯示在這個清單。回傳 Promise<是否成功收到回應> */
export async function trackModel(title, text, promise) {
  const job = row(title);
  job.msg.textContent = text;
  try { result(job, await promise); return true; }
  catch (e) { job.set("err", e.message); return false; }
}

const where = (r) => `「${r.label || r.kind}」${r.rel && r.rel.includes("\\") ? `的 ${r.rel.split("\\").slice(0, -1).join("\\")} 資料夾` : ""}${FAM[r.family] ? `（${FAM[r.family]}）` : ""}`;

/** 歸位結果：放好了、要選分類、撞名、出錯 */
function result(job, r) {
  job.bar.value = 1;
  job.acts.replaceChildren();
  if (r.placed) {
    job.set("done", `已放進${where(r)}${r.name !== job.r.querySelector(".mdrop-name").textContent ? `，改名為 ${r.name}` : ""}`);
    app.refreshState();
    if (r.learning) learn(job, r.rel);
    return;
  }
  if (r.need_kind) {
    job.set("ask", `${r.why || "認不出是哪一類"}：選分類`);
    const sel = el("select", { "aria-label": "模型分類" }, el("option", { value: "" }, "選分類…"),
      ...KINDS.map((k) => el("option", { value: k.id }, k.label)));
    job.acts.append(sel, btn("放進去", async () => {
      if (!sel.value) return toast("先選分類", "err");
      await place(job, { name: r.name, kind: sel.value, id: r.id });
    }));
    return;
  }
  if (r.conflict) {
    const same = r.same_size ? "，大小一樣，多半是同一顆" : "";
    job.set("ask", `${where(r)}已經有同名的 ${r.rel}（舊的 ${fmtBytes(r.old_size)}，這份 ${fmtBytes(r.new_size)}${same}）`);
    const args = { name: r.name, kind: r.kind, id: r.id };
    job.acts.append(
      btn("取代舊的", () => place(job, { ...args, same: "replace" }), "舊的搬到待刪除資料夾，不會真的刪掉"),
      btn("改名放進去", () => place(job, { ...args, same: "rename" }), "這份改名成 檔名_2 放進去，兩個都留著"),
      btn("取消", async () => {
        try { if (r.id) await api("/api/models/discard", { json: { id: r.id } }); job.acts.replaceChildren(); job.set("done", "取消了，沒有放進去"); } catch (e) { toast(e.message, "err"); }
      }, "丟掉這次收下的那份（你電腦裡原本的檔不會動）"));
    return;
  }
  job.set("err", r.error || "失敗");
}

// /api/models/dirs 的分類，設定頁沒開過時自己讀一次
let KINDS = [];
api("/api/models/dirs").then((d) => { KINDS = d.kinds || []; }).catch(() => {});

const btn = (text, on, title) => el("button", { class: "akey sm", type: "button", title: title || null, onclick: on }, text);

async function place(job, body) {
  for (const b of job.acts.querySelectorAll("button, select")) b.disabled = true;
  try { result(job, await api("/api/models/place", { json: body })); }
  catch (e) { toast(e.message, "err"); for (const b of job.acts.querySelectorAll("button, select")) b.disabled = false; }
}

/** 放好的 LoRA：等背景查 Civitai／檔頭（算 SHA256 要讀完整個檔，大檔要幾秒） */
async function learn(job, rel) {
  const base = job.msg.textContent;
  const line = el("div", { class: "mdrop-learn" }, "查 Civitai 中…");
  job.msg.after(line);
  for (let i = 0; i < 120; i++) {
    await new Promise((ok) => setTimeout(ok, 1500));
    let s;
    try { s = await api(`/api/models/learned?name=${encodeURIComponent(rel)}`); } catch { continue; }
    if (s.status === "looking") continue;
    const trig = (s.triggers || []).join(", ");
    line.textContent = s.status === "civitai" ? `Civitai：${s.title || "找到了"}${trig ? `・觸發詞：${trig}` : "・沒有觸發詞"}`
      : s.status === "header" ? `Civitai 查不到，從檔案裡讀到觸發詞：${trig}`
      : s.status === "error" ? `補資料失敗：${s.error}`
      : `Civitai 查不到${s.civitai_error ? `（${s.civitai_error}）` : ""}，觸發詞要到 LoRA 庫自己填`;
    if (s.status === "civitai" || s.status === "header") app.refreshState();
    job.msg.textContent = base;
    return;
  }
  line.textContent = "查太久了，先不等；之後到 LoRA 庫看";
}
