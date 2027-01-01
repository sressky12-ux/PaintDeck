// 訓練頁（煉 LoRA）：六步精靈。每一步後端都先自動做好，這裡給人看一眼、想改就改。
// 後端：/api/train/*（server\api_train.rs、train_run.rs）；設計：design\訓練台_設計.md
import { el, api, toast, copyText, fileB64, galleryThumbUrl } from "./util.js";
import { sshTarget, authLine, looksLikeSsh } from "./ssh.js";
export { sshTarget, authLine, looksLikeSsh };
import { app } from "./state.js";
import { stopTracked } from "./cloud-recovery.js";
import { openCloudSettings } from "./agent.js";
import * as gen from "./gen.js";
import * as kohaku from "./trainkohaku.js";
import { pickFromGallery } from "./gallery.js";

const STEPS = ["專案", "訓練圖", "描述", "參數", "在哪煉", "訓練與驗收"];
const KINDS = [["style", "畫風", "學一種畫法：線條、上色、質感"], ["character", "角色", "學一個固定的人物"], ["concept", "概念／服裝／物件", "學一件衣服、一個道具、一種構圖"]];
const LEVELS = [
  ["smoke", "試跑", "固定 100 步先跑通流程（確認資料、模型與環境正常，雲端租機前推薦先試）"],
  ["light", "輕", "學得淡一點，比較不會蓋掉底模"],
  ["std", "標準", "多數情況用這個"],
  ["full", "充分", "學得重一點，圖少或特徵難抓時用"],
];
const TARGETS = [
  ["local", "本機顯卡", "用這台電腦煉，不用錢、圖不出門"],
  ["cloud", "雲端顯卡", "用你在 AutoDL、恆源雲這類網站租好的機器，或讓繪匣幫你租 RunPod"],
  ["civitai", "C 站", "交給 Civitai 煉，用 Buzz 付"],
  ["modelscope", "魔塔", "實驗性：包好資料集，到魔塔網頁送出"],
];
const CLOUD_WAYS = [
  ["ssh", "我已經租好一台", "AutoDL、恆源雲、矩池雲、Vast.ai…有 SSH 登入指令就能連線"],
  ["runpod", "幫我租一台（RunPod）", "全自動租機、煉完關機；要 RunPod 帳號，用美元儲值"],
  ["colab", "用 Google Colab", "開繪匣的筆記本按全部執行，貼回網址和口令；免費 T4 可煉 SDXL、Anima"],
  ["remote", "進階：自己架小幫手", "自己在訓練機上裝 ai-toolkit、開小幫手，填網址和口令"],
];
const COLAB_URL = "https://colab.research.google.com/github/sressky12-ux/PaintDeck/blob/main/resources/train/paintdeck_colab.ipynb";

const S = { list: [], fams: [], trainer: null, vram: 0, localGpu: null, v: null, step: 1, target: "local", cloud: "ssh", prog: null, gpus: null, quote: null, cmp: null, traits: null, auto: null, draft: { name: "", kind: "style", family: "anima", trigger: "" }, loaded: false };

// ================================================================ 不靠畫面的判斷（tests/train_ui.test.cjs）

export function liveFiles(v) {
  return ((v && v.project && v.project.images) || []).filter((i) => !i.off).map((i) => i.file);
}

// 這一步現在能不能進：能＝空字串，不能＝原因
export function blockReason(step, v) {
  if (step <= 1) return "";
  if (!v || !v.project) return "先在第一步建立專案";
  if (step === 2) return "";
  const files = liveFiles(v);
  if (!files.length) return "先放訓練圖";
  if (step === 3) return "";
  const empty = files.filter((f) => !String((v.captions || {})[f] || "").trim()).length;
  if (empty) return `還有 ${empty} 張沒有描述`;
  if (step <= 5) return "";
  return v.project.run ? "" : "還沒開始訓練";
}

export function needsConfirm(target) {
  return ["runpod", "civitai", "modelscope"].includes(target);
}

// 開始訓練要送的內容；花錢的地方沒確認過＝null（不送）
export function startBody(target, opts, confirmed) {
  if (needsConfirm(target) && !confirmed) return null;
  const b = { target };
  for (const [k, val] of Object.entries(opts || {})) if (val !== undefined && val !== null && val !== "") b[k] = val;
  if (needsConfirm(target)) b.confirm = true;
  return b;
}

// sshTarget / authLine / looksLikeSsh 已抽至 ./ssh.js 並於檔頭 re-export（供 nodes.js 共用）

// 把一則進度事件併進現在的進度（沒帶的欄位留著）
export function applyEvent(run, m) {
  const r = { state: "", step: 0, total: 0, loss: null, log: [], ...(run || {}) };
  if (m.state) r.state = m.state;
  for (const k of ["step", "total", "loss", "log", "phase_index", "sec_per_step", "vram", "queue"]) if (m[k] !== undefined && m[k] !== null) r[k] = m[k];
  if (m.phase_index != null) r.phase = m.phase || "";
  r.msg = m.msg || "";
  return r;
}

export function percent(run) {
  if (!run || !(run.total > 0)) return 0;
  return Math.max(0, Math.min(100, Math.round((run.step / run.total) * 100)));
}

export function stateName(s) {
  const names = { waiting: "等 ComfyUI 畫完", starting: "準備中", running: "訓練中", done: "煉好了", error: "失敗", stopped: "停止了", interrupted: "中斷了", detached: "還在外面跑" };
  return s ? names[s] || s : "還沒開始";
}

export function parseCompareStrengths(raw) {
  const out = [];
  for (const part of String(raw ?? "").split(/[,，\s]+/)) {
    if (!part) continue;
    const v = Number(part);
    if (Number.isFinite(v) && v >= 0.05 && v <= 2.0 && !out.includes(v)) out.push(v);
    if (out.length >= 5) break;
  }
  return out;
}

export function buildCompareBody(allEpochs, opts, base) {
  const excluded = new Set((opts && opts.excludedEpochs) || []);
  const epochs = [...new Set(allEpochs || [])].sort((a, b) => a - b).filter((n) => !excluded.has(n));
  const strengths = parseCompareStrengths(opts?.strengthsText ?? "0.6, 0.8, 1.0");
  const baseline = opts?.baseline !== false;
  const total = epochs.length * strengths.length + (baseline ? 1 : 0);
  let error = "";
  if (!epochs.length) error = "請至少勾選一版";
  else if (!strengths.length) error = "強度請填 0.05～2.0 的數字（最多 5 個）";
  else if (total > 60) error = `共 ${total} 張，超過上限 60 張，請少選幾版或幾個強度`;
  const body = { params: base, strengths };
  if (epochs.length < (allEpochs || []).length) body.epochs = epochs;
  if (!baseline) body.baseline = false;
  return { body, total, epochs, strengths, baseline, error };
}

function readLocalJson(key, fallback) {
  try {
    const raw = localStorage.getItem(key);
    return raw ? JSON.parse(raw) : fallback;
  } catch {
    return fallback;
  }
}

function writeLocalJson(key, val) {
  try { localStorage.setItem(key, JSON.stringify(val)); } catch { /* ignore quota */ }
}

// ================================================================ 讀寫

const F = (id) => document.getElementById(id);
const fam = (id) => S.fams.find((f) => f.id === id);
const cur = () => S.v && S.v.project;
const pid = () => cur() && cur().id;
const busyKind = () => S.v && S.v.running;

async function call(path, json, method) {
  try {
    return await api(path, json === undefined ? { method: method || "GET" } : { json, method });
  } catch (e) {
    toast(e.message, "err");
    return null;
  }
}

// 訓練器狀態快照的序號：每個會帶回 trainer 的請求發出前領號（trainerTicket）。
// 事件（安裝開始／結束、開練被擋）把門檻拉到最新號（bumpTrainer）；套用某個快照也會把門檻拉到它的號。
// 號碼低於門檻的回應一律丟掉：事件之前發出的、或比已套用的快照更舊的，都不能把舊的 busy／installed 蓋回去
let trainerSeq = 0;
let trainerFloor = 0;
// KohakuMoss 自己的門檻：整份快照被 ai-toolkit 事件擋掉時，只在沒落後於已套用的 Kohaku 資料時才合併那一段
let kohakuFloor = 0;
const trainerTicket = () => ++trainerSeq;
function bumpTrainer() { trainerFloor = ++trainerSeq; }
// 安裝狀態一變（不管是哪個請求或事件帶來的）就局部更新：只換「訓練器框」和本機「開始訓練」的停用狀態。
// 不整頁 render()：那會清掉雲端／SSH 沒存的欄位，也會把本機選好的底模重設回第一個
function paintTrainer() {
  const box = F("trToolkitBox");
  if (box) box.replaceWith(trainerBox());
  const go = F("trLocalGo");
  if (go) go.disabled = go.dataset.lock === "1" || !(S.trainer && S.trainer.installed && !S.trainer.busy);
}
function takeTrainer(t, ticket) {
  if (!t || ticket < trainerFloor) return false;
  const before = S.trainer;
  // KohakuMoss 那段有比這份快照更新的資料（它的開始安裝事件或較新的回應）就保留
  if (ticket < kohakuFloor && before?.engines?.kohakumoss) t = { ...t, engines: { ...(t.engines || {}), kohakumoss: before.engines.kohakumoss } };
  trainerFloor = ticket;
  kohakuFloor = Math.max(kohakuFloor, ticket);
  S.trainer = t;
  if (!before || ["installed", "busy", "error"].some((k) => before[k] !== t[k])) paintTrainer();
  else if ((before.log || []).join("\n") !== (t.log || []).join("\n")) {
    // 狀態沒變、只有日誌多了幾行（例如失敗後補到最後的診斷）：只同步日誌框
    const pre = F("trInstallLog");
    if (pre) { pre.hidden = !(t.log || []).length; pre.textContent = (t.log || []).join("\n"); pre.scrollTop = pre.scrollHeight; }
  }
  return true;
}

async function loadList() {
  const ticket = trainerTicket();
  const r = await call("/api/train");
  if (!r) return;
  Object.assign(S, { list: r.projects, fams: r.families, vram: r.vram_gb, localGpu: r.local_gpu || null, loaded: true });
  takeTrainer(r.trainer, ticket);
}

let openRequest = 0;
async function open(id, step) {
  const request = ++openRequest;
  const v = id ? await call(`/api/train/${id}`) : null;
  if (request !== openRequest) return;
  if (id !== pid()) { S.checks = null; S.waitQueue = true; }
  S.v = v;
  S.prog = v && v.project.run ? applyEvent(null, v.project.run) : null;
  S.quote = null; S.cmp = null; S.traits = null; S.auto = null;
  if (v) localStorage.setItem("trainProject", id);
  S.step = step || (v ? firstOpenStep(v) : 1);
  render();
}

// 打開專案時停在哪一步：做到哪就到哪
function firstOpenStep(v) {
  if (v.project.run) return 6;
  for (const s of [5, 4, 3, 2]) if (!blockReason(s, v)) return s === 5 && !(v.project.engine === "kohakumoss" ? v.project.kohaku_params : v.project.params) ? 4 : s;
  return 2;
}

function setView(v) {
  if (!v || !v.project) return;
  S.v = { ...S.v, ...v };
  render();
}

export async function show() {
  if (S.cloud === "ssh") S.sshCfg = (await call("/api/agent/cloud"))?.cfg;
  await loadList();
  if (!S.v) {
    const last = localStorage.getItem("trainProject");
    const hit = S.list.find((p) => p.id === last) || S.list[0];
    await open(hit ? hit.id : null);
  } else render();
}

// ================================================================ 畫面

function render() {
  renderList();
  renderSteps();
  const body = F("trBody");
  body.replaceChildren(...[null, step1, step2, step3, step4, step5, step6][S.step]());
  const next = S.step < 6 ? blockReason(S.step + 1, S.v) : "";
  F("trPrev").disabled = S.step <= 1;
  F("trNext").hidden = S.step >= 6 || (S.step === 1 && !cur());
  F("trNext").disabled = !!next;
  F("trHint").textContent = S.step < 6 && cur() ? next : "";
  const p = cur();
  F("trStatus").textContent = !p ? "待機" : busyKind() === "caption" ? "寫描述中" : S.prog ? `${stateName(S.prog.state)}${S.prog.state === "running" && S.prog.total ? ` ${percent(S.prog)}%` : ""}` : "待機";
  F("trDel").disabled = !p || !!busyKind();
}

function renderList() {
  const box = F("trList");
  box.replaceChildren(
    ...S.list.map((p) => {
      const f = fam(p.family);
      const run = p.running === "train" || p.state === "running" || p.state === "starting";
      return el("button", { class: `tr-proj${p.id === pid() ? " on" : ""}`, type: "button", onclick: () => open(p.id) },
        el("span", { class: `led${run ? " run" : p.state === "done" ? " ok" : p.state === "error" ? " bad" : ""}` }),
        el("b", {}, p.name),
        el("span", { class: "muted sm" }, `${f ? f.label : p.family}・${p.images} ${f && f.video ? "段" : "張"}・${stateName(p.state)}${p.adopted ? "・已採用" : ""}`));
    }),
  );
  if (!S.list.length) box.append(el("div", { class: "empty-span muted sm" }, "還沒有訓練專案。按上面的「新專案」開始。"));
}

function renderSteps() {
  F("trSteps").replaceChildren(
    ...STEPS.map((name, i) => {
      const n = i + 1;
      const why = blockReason(n, S.v);
      return el("button", { type: "button", role: "tab", class: n === S.step ? "on" : "", disabled: !!why && n !== S.step, title: why, onclick: () => { S.step = n; render(); } },
        el("span", { class: "n" }, String(n)), name);
    }),
  );
}

const box = (title, ...kids) => el("section", { class: "box" }, el("label", {}, title), ...kids);
const note = (text) => el("div", { class: "muted sm" }, text);
const keys = (items, value, on) => el("div", { class: "tr-keys" }, ...items.map(([v, name, tip]) => el("button", { type: "button", class: `akey sm${v === value ? " on" : ""}`, title: tip || "", onclick: () => on(v) }, name)));

// ---------------------------------------------------------------- 1 專案
function step1() {
  const p = cur();
  const d = p || S.draft;
  const f = fam(d.family);
  const name = el("input", { type: "text", value: d.name, maxlength: 60, placeholder: "例：我的水彩畫風" });
  const trig = el("input", { type: "text", value: d.trigger || "", maxlength: 32, spellcheck: "false", placeholder: p ? "" : "留空＝自動產生一個不會撞字的" });
  const save = async (patch) => {
    if (!p) { Object.assign(S.draft, patch); render(); return; }
    const v = await call(`/api/train/${p.id}`, patch);
    if (v) { setView(v); await loadList(); renderList(); } else render();
  };
  name.onchange = () => save({ name: name.value.trim() });
  trig.onchange = () => save({ trigger: trig.value.trim() });
  const famSel = el("select", { disabled: !!p }, ...S.fams.map((x) => el("option", { value: x.id, selected: x.id === d.family }, x.label)));
  famSel.onchange = () => save({ family: famSel.value });
  const out = [
    box("專案名字", name),
    box("煉什麼", keys(KINDS, d.kind, (k) => save({ kind: k })), note(KINDS.find((k) => k[0] === d.kind)[2])),
    box("用在哪個模型", famSel,
      d.family === "moss" && (!p || p.engine === "kohakumoss") ? note("本機用 KohakuMoss 引擎（作者 KBlueLeaf），8GB 顯卡就能煉，實測 51 張約 1 小時 20 分。") : f ? note(`${f.base_note}。描述用${f.caption === "tags" ? " Danbooru tag" : "英文句子"}；本機至少要 ${f.min_vram_gb}GB 顯存${S.vram ? `（這台 ${S.vram}GB）` : ""}。`) : null,
      p ? note("模型家族建好就不能改（訓練圖的整理方式和描述寫法都跟著它）。") : null),
    box("觸發詞", trig, note("生圖時打這個詞就會叫出這顆 LoRA。只能用英文、數字、底線、連字號；要夠怪，不要用常見的字（會跟模型本來認得的東西打架）。")),
  ];
  if (!p) {
    out.push(el("div", { class: "toolbar" }, el("button", { class: "akey", type: "button", onclick: async (e) => {
      S.draft.name = name.value.trim(); S.draft.trigger = trig.value.trim();
      if (!S.draft.name) return toast("先取個名字", "err");
      e.target.disabled = true;
      const v = await call("/api/train", S.draft);
      if (!v) return void (e.target.disabled = false);
      S.draft = { name: "", kind: "style", family: S.draft.family, trigger: "" };
      await loadList();
      await open(v.project.id, 2);
    } }, "建立專案")));
  }
  return out;
}

// ---------------------------------------------------------------- 2 訓練圖
// 讀失敗丟 FileReader 原本的錯誤（跟其他頁不同，保留原行為）
const toB64 = (file) => fileB64(file, { rawError: true });

async function addFiles(files) {
  const id = pid();
  let added = 0; const skipped = [];
  for (const [i, f] of files.entries()) {
    F("trStatus").textContent = `加入 ${i + 1}/${files.length}`;
    const v = await call(`/api/train/${id}/images`, { file_name: f.name, data_b64: await toB64(f) });
    if (!v) break;
    added += v.added; skipped.push(...v.skipped); S.v = { ...S.v, ...v };
  }
  afterAdd(added, skipped);
}

function afterAdd(added, skipped, skippedNotice = "") {
  if (skipped.length) toast(`加了 ${added} 個，${skipped.length} 個沒收：${skipped.slice(0, 3).map((s) => `${s.name}（${s.why}）`).join("；")}`, "err");
  else if (added) toast(`加了 ${added} 個`);
  if (skippedNotice) toast(skippedNotice, "err");
  loadList().then(render);
}

function step2() {
  const p = cur();
  const f = fam(p.family);
  const video = f && f.video;
  const rep = S.v.report || {};
  const lock = !!busyKind();
  const pick = el("input", { type: "file", multiple: true, hidden: true, accept: video ? "image/*,video/*" : "image/*" });
  pick.onchange = () => pick.files.length && addFiles([...pick.files]);
  const folder = el("input", { type: "text", placeholder: "貼上資料夾或檔案的路徑，例：D:\\圖\\我的畫風", spellcheck: "false" });
  const addPath = async () => {
    const t = folder.value.trim().replace(/^"|"$/g, "");
    if (!t) return;
    const v = await call(`/api/train/${p.id}/images`, { paths: [t] });
    if (v) { S.v = { ...S.v, ...v }; folder.value = ""; afterAdd(v.added, v.skipped, v.skipped_notice || ""); }
  };
  const drop = el("div", { class: "tr-drop" }, video ? "把圖片或短片拖到這裡" : "把圖片拖到這裡", el("div", { class: "muted sm" }, "會複製一份進專案、縮到約 100 萬像素（不放大）。原圖不會動。"));
  drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("over"); });
  drop.addEventListener("dragleave", () => drop.classList.remove("over"));
  drop.addEventListener("drop", (e) => { e.preventDefault(); drop.classList.remove("over"); const fs = [...e.dataTransfer.files]; if (fs.length && !lock) addFiles(fs); });
  const dupes = new Set((rep.dupes || []).flat());
  const grid = el("div", { class: "tr-grid" }, ...p.images.map((im) => {
    const tags = [im.small ? "偏小" : "", dupes.has(im.file) ? "重複" : ""].filter(Boolean);
    return el("div", { class: `tr-img${im.off ? " off" : ""}`, title: `${im.src_name || im.file}${im.src_w ? `（原圖 ${im.src_w}×${im.src_h}）` : ""}` },
      im.video ? el("div", { class: "tr-vid" }, "影片") : el("img", { src: `/api/train/${p.id}/img/${im.file}`, loading: "lazy", alt: im.file }),
      tags.length ? el("span", { class: "tr-flag" }, tags.join("・")) : null,
      el("div", { class: "tr-img-bar" },
        el("button", { type: "button", disabled: lock, title: im.off ? "勾回來" : "先不用這張（不會刪）", onclick: async () => setView(await call(`/api/train/${p.id}/images/set`, { files: [im.file], off: !im.off })) }, im.off ? "不用" : "用"),
        el("button", { type: "button", disabled: lock, title: "從專案移除（原圖不會動）", onclick: async () => { const v = await call(`/api/train/${p.id}/images/remove`, { files: [im.file] }); if (v) { if (v.remove_failed?.length) toast(`這幾張沒移掉（檔案可能被別的程式開著），還留在專案裡：${v.remove_failed.join("、")}`, "err"); setView(v); loadList().then(renderList); } } }, "✕")));
  }));
  const sug = rep.suggest || [0, 0];
  return [
    box("加訓練圖", drop, pick,
      el("div", { class: "toolbar" },
        el("button", { class: "akey sm", type: "button", disabled: lock, onclick: () => pick.click() }, "選檔案"),
        el("button", { class: "akey sm", type: "button", disabled: lock || video, onclick: () => pickFromGallery(async (recs) => {
          const ids = (Array.isArray(recs) ? recs : [recs]).map((r) => r?.id).filter(Boolean);
          if (!ids.length) return;
          const v = await call(`/api/train/${p.id}/images`, { gallery_ids: ids });
          if (v) { S.v = { ...S.v, ...v }; afterAdd(v.added, v.skipped); }
        }, { title: "從圖庫多選訓練圖", multi: true }) }, "從圖庫挑")),
      el("div", { class: "toolbar" }, folder, el("button", { class: "akey sm", type: "button", disabled: lock, onclick: addPath }, "加入這個路徑"))),
    box(`現在 ${rep.count || 0} ${video ? "段" : "張"}（煉${KINDS.find((k) => k[0] === p.kind)[1]}建議 ${sug[0]}～${sug[1]}）`,
      ...(rep.warnings || []).map((w) => el("div", { class: "tr-warn" }, w)),
      rep.buckets && Object.keys(rep.buckets).length ? note(`長寬比：${Object.entries(rep.buckets).map(([k, n]) => `${k} × ${n}`).join("、")}`) : null,
      grid),
  ];
}

// ---------------------------------------------------------------- 3 描述
async function loadTraits() {
  const r = await call(`/api/train/${pid()}/traits`);
  S.traits = r ? r.traits : [];
  render();
}

function step3() {
  const p = cur();
  const f = fam(p.family);
  const famTags = f && f.caption === "tags";
  const video = !!(f && f.video);
  const capKey = `trainCapMode:${p.id}`;
  const rawMode = readLocalJson(capKey, "auto");
  const capMode = (rawMode === "tags" && !video) || rawMode === "sentence" ? rawMode : "auto";
  const tags = capMode === "auto" ? famTags : capMode === "tags";
  const modeLabel = { auto: "自動（依模型家族）", tags: "強制 tag", sentence: "強制英文句子" };
  const modeSel = el("select", {
    class: "sm",
    disabled: busyKind() === "caption",
    "aria-label": "自動描述格式",
    onchange: (e) => {
      writeLocalJson(capKey, e.target.value);
      render();
    },
  },
    el("option", { value: "auto", selected: capMode === "auto" }, `自動（預設：${famTags ? "tag" : "英文句子"}）`),
    el("option", { value: "tags", selected: capMode === "tags", disabled: video }, video ? "強制 tag（影片只能用句子）" : "強制 tag（WD 反推）"),
    el("option", { value: "sentence", selected: capMode === "sentence" }, "強制英文句子（看圖語言模型）"));
  const files = liveFiles(S.v);
  const empty = files.filter((x) => !(S.v.captions[x] || "").trim()).length;
  const running = busyKind() === "caption";
  const go = async (only_empty) => {
    if (!only_empty && !confirm("全部重寫會蓋掉你改過的描述，確定？")) return;
    const r = await call(`/api/train/${p.id}/caption`, { mode: capMode, only_empty });
    if (r && r.total) { S.v.running = "caption"; render(); } else if (r) toast(r.msg || "沒有要寫的");
  };
  const word = el("input", { type: "text", placeholder: tags ? "一個 tag，例：white background" : "一小段英文，例：plain white background", spellcheck: "false" });
  const bulk = async (body) => { const v = await call(`/api/train/${p.id}/captions`, body); if (v) { S.traits = null; setView(v); } };
  if (tags && p.kind === "character" && S.traits === null && !empty && !running) loadTraits();
  const traits = (S.traits || []).filter((t) => files.some((x) => (S.v.captions[x] || "").toLowerCase().split(",").some((c) => c.trim().replace(/_/g, " ") === t.tag)));
  const rows = el("div", { class: "tr-caps" }, ...p.images.filter((im) => !im.off).map((im) => {
    const ta = el("textarea", { rows: tags ? 3 : 4, spellcheck: "false", disabled: running }, S.v.captions[im.file] || "");
    ta.onchange = async () => { const v = await call(`/api/train/${p.id}/captions`, { file: im.file, text: ta.value }); if (v) { S.v.captions = v.captions; ta.value = v.captions[im.file]; renderSteps(); render(); } };
    return el("div", { class: "tr-cap" }, im.video ? el("div", { class: "tr-vid" }, "影片") : el("img", { src: `/api/train/${p.id}/img/${im.file}`, loading: "lazy", alt: im.file }), ta);
  }));
  return [
    box("自動寫描述",
      note(tags ? "用站內的反推（WD tagger）看圖打 tag，再自動整理：觸發詞放最前面、簽名浮水印這類雜訊拿掉。"
        + (p.kind === "style" ? "煉畫風：畫風、畫師、品質這類詞會拿掉（留著，這些詞就會把畫風分走）。" : p.kind === "character" ? "煉角色：角色名不寫，交給觸發詞。" : "")
        : "用站內的語言模型看圖寫一小段英文。第一次要載入模型，約 1～2 分鐘。" + (f && f.video ? "影片目前要自己寫：講內容、動作、鏡頭怎麼動。" : "")),
      !tags ? el("div", { class: "muted sm", style: "margin-bottom:6px" },
        "看圖寫描述會走「設定 → API 頁對照表」的 caption 連線（支援本機 35B 或外接看圖 API）。",
        el("button", { class: "akey sm", type: "button", style: "margin-left:6px", onclick: () => { if (app.go) app.go("settings"); } }, "前往 API 設定")) : null,
      el("div", { class: "toolbar" },
        el("button", { class: "akey", type: "button", disabled: running || !empty, onclick: () => go(true) }, empty ? `寫還沒寫的 ${empty} 張` : "每張都寫好了"),
        el("button", { class: "akey sm", type: "button", disabled: running, onclick: () => go(false) }, "全部重寫"),
        running ? el("button", { class: "akey sm warn", type: "button", onclick: () => call(`/api/train/${p.id}/stop`, {}) }, "停止") : null,
        el("span", { class: "muted sm", id: "trCapProg" }, running ? "寫描述中…" : "")),
      el("details", { class: "fold", style: "margin-top:6px" },
        el("summary", {}, `描述格式：${modeLabel[capMode]}`),
        el("div", { class: "row gap wrap", style: "margin-top:6px" }, modeSel,
          note(tags ? "需先有反推模型（WD tagger）。" : "需設定本機 35B 或外接看圖 API。")))),
    traits.length ? box("這個角色每張都有的特徵",
      note("這些外觀幾乎每張都出現。煉角色時建議從描述拿掉，讓觸發詞把它們一起記住（不然以後生圖還得自己再打一次）。"),
      el("div", { class: "tr-keys" }, ...traits.map((t) => el("span", { class: "tr-chip" }, `${t.tag}（${Math.round(t.ratio * 100)}%）`))),
      el("div", { class: "toolbar" }, el("button", { class: "akey sm", type: "button", disabled: running, onclick: () => bulk({ drop: traits.map((t) => t.tag) }) }, "全部拿掉"))) : null,
    box("一次改全部", el("div", { class: "toolbar" }, word,
      el("button", { class: "akey sm", type: "button", disabled: running, onclick: () => word.value.trim() && bulk({ add: word.value.trim() }) }, "全部加上"),
      el("button", { class: "akey sm", type: "button", disabled: running, onclick: () => word.value.trim() && bulk({ drop: [word.value.trim()] }) }, "全部拿掉"))),
    box(`每一張的描述（${files.length - empty}/${files.length}）`, note("改完點別的地方就會存。觸發詞會自動留在最前面。"), rows),
  ].filter(Boolean);
}

// ---------------------------------------------------------------- 4 參數
async function loadAuto(level) {
  const id = pid(), req = openRequest;
  const r = await call(`/api/train/${id}/params?level=${level}`);
  if (!r || id !== pid() || (r.engine === "kohakumoss") !== (cur().engine === "kohakumoss")) return;
  S.auto = r;
  if (r.engine === "kohakumoss") {
    if (!cur().kohaku_params && !busyKind()) {
      const v = await call(`/api/train/${id}`, {level, kohaku_params:{base:kohaku.defaultBase(r)}});
      if (id === pid() && v) setView(v);
      else if (id === pid()) render();
    } else render();
    return;
  }
  // 還沒存過就先存自動算的，之後使用者改什麼存什麼
  if (!cur().params) {
    const v = await call(`/api/train/${id}`, { level, params: {}, samples: r.samples });
    // 寫回期間切到別的專案（或重新開了專案）：舊回應不能合進現在的畫面（比照上面 Kohaku 分支）
    if (id !== pid() || req !== openRequest) return;
    setView(v);
  } else render();
}

export function kohakuTimeEstimate(par, info, view) {
  const layer = par.vram === "auto" ? info.vram_layer : par.vram;
  const baseline = view?.speed?.[`${info.gpu}|${layer}`];
  const gradAcc = par.grad_acc ?? 1;
  const minutes = Math.ceil(par.steps * (baseline || 5.8) * gradAcc / 60);
  if (baseline) {
    const seconds = Number((baseline * gradAcc).toFixed(2));
    return `依這台上次的速度推算，每步約 ${seconds} 秒，含約 5 分鐘整理資料，預估約 ${minutes + 5} 分鐘。`;
  }
  return `第一次煉完會記住這台的速度。以 8GB 實測速度粗估，約 ${minutes}～${minutes + 10} 分鐘。`;
}

function kohakuParamPanel(p, info, view, locked, save, reload) {
  const panels = kohaku.paramPanel(p, info, view, locked, save, reload);
  const par = {...info.params, ...p.kohaku_params};
  const field = (key, label, max, help) => el("label", {class: "tr-f"}, label,
    el("input", {type: "number", value: par[key], min: 1, max, step: 1, disabled: locked, onchange: e => {
      if (e.target.reportValidity() && e.target.value !== "") {
        save({kohaku_params: {...par, [key]: Number(e.target.value)}});
      }
    }}), note(help));

  // 沿用引擎面板的底模與顯存控制，更新進階欄位和估時與存檔說明。
  // paramPanel 回傳 [推薦設定框, 進階設定折疊]：兩塊是並排的，進階設定不在推薦設定框裡面
  const [rec, details] = panels;
  const fields = details.querySelector(".tr-fs");
  fields.append(
    field("grad_acc", "梯度累積", 8, "一次看幾批再更新；每批 1 張時，2 代表每步看 2 張。每步時間約兩倍，想維持看圖量通常把步數減半。"),
    field("saves", "存幾版", 20, "依總步數和版數算存檔間隔，最後一步也會存一版。"));
  rec.lastElementChild.replaceWith(note(kohakuTimeEstimate(par, info, view)));
  fields.nextElementSibling.replaceWith(note("依作者配方使用 MOSS 時間取樣（shift 1.0），跳過第 22 層。"));
  return panels;
}

function step4() {
  const p = cur();
  if (!S.auto) { loadAuto(p.level || "std"); return [note("計算中…")]; }
  if (p.engine === "kohakumoss") {
    const save = async patch => {
      const v = await call(`/api/train/${p.id}`,patch);
      if (v && pid() === p.id) setView(v);
    };
    return kohakuParamPanel(p,S.auto,S.trainer?.engines?.kohakumoss,!!busyKind(),save,
      () => pid() === p.id && loadAuto(cur().level || "std"));
  }
  const par = p.params || S.auto.params;
  const lock = !!busyKind();
  const save = async (patch) => setView(await call(`/api/train/${p.id}`, patch));
  const num = (key, label, attrs, tip) => {
    const i = el("input", { type: "number", value: par[key], disabled: lock, ...attrs });
    i.onchange = () => save({ params: { ...par, [key]: Number(i.value) } });
    return el("label", { class: "tr-f", title: tip || "" }, label, i);
  };
  const res = el("input", { type: "text", value: (par.resolution || []).join(", "), disabled: lock });
  res.onchange = () => save({ params: { ...par, resolution: res.value.split(/[,\s]+/).map(Number).filter(Boolean) } });
  const flip = el("input", { type: "checkbox", checked: !!par.flip, disabled: lock });
  flip.onchange = () => save({ params: { ...par, flip: flip.checked } });
  const samples = (p.samples && p.samples.length ? p.samples : S.auto.samples).slice(0, 4);
  const sampleBoxes = samples.map((s, i) => {
    const t = el("textarea", { rows: 2, spellcheck: "false", disabled: lock }, s);
    t.onchange = () => { const all = [...samples]; all[i] = t.value; save({ samples: all }); };
    return t;
  });
  return [
    box("煉多重",
      keys(LEVELS, p.level || "std", (l) => {
        if (l === (p.level || "std")) return;
        const custom = S.auto?.params && p.params && ["steps", "epochs", "rank", "lr"].filter((k) => p.params[k] !== S.auto.params[k]);
        if (custom && custom.length && !confirm(`切換檔位會重設你手調過的參數（${custom.join("、")}），確定切換嗎？`)) return;
        S.auto = null;
        save({ level: l, params: {} }).then(() => loadAuto(l));
      }),
      el("div", { class: "tr-why" }, par.why || ""),
      par.pretrained_lora_path ? el("div", { class: "tr-warn" }, `追加訓練起點：${par.pretrained_lora_path} `,
        el("button", { class: "akey sm", type: "button", onclick: () => save({ params: { ...par, pretrained_lora_path: "" } }) }, "改回從頭煉")) : null,
      (S.v.execution_summary || []).length ? el("div", { class: "muted sm", style: "margin-top:6px" },
        el("b", {}, "實際生效摘要："), ...S.v.execution_summary.map((line) => el("div", {}, "• " + line))) : null,
      note("步數是照「每張圖看幾次」算的，不是越多越好：看太多次只會把訓練圖背起來。")),
    box("存幾版", num("epochs", "版數", { min: 1, max: 30, step: 1 }),
      note("最好的常常不是最後一版。每一版都會留下來，煉完用對照表挑。")),
    el("details", { class: "fold box" }, el("summary", {}, "進階（不確定就不用動）"),
      el("div", { class: "tr-fs" },
        num("steps", "總步數", { min: 50, max: 20000, step: 50 }),
        num("rank", "容量（rank）", { min: 1, max: 128, step: 1 }, "越大學得越細，檔案也越大；太大容易背圖"),
        num("lr", "學習率", { min: 0.000001, max: 0.01, step: 0.00001 }),
        num("caption_dropout", "描述留空機率", { min: 0, max: 0.5, step: 0.01 }, "偶爾不給描述，讓 LoRA 沒打詞也有一點效果"),
        el("label", { class: "tr-f" }, "解析度", res),
        el("label", { class: "tr-f row" }, flip, "左右翻轉（角色不對稱時要關）")),
      el("div", { class: "toolbar" }, el("button", { class: "akey sm", type: "button", disabled: lock, onclick: () => { S.auto = null; save({ level: p.level || "std", params: {} }).then(() => loadAuto(p.level || "std")); } }, "全部改回自動算的"))),
    box("訓練中途的樣張", note("每存一版就用這幾句畫一張，看學得怎麼樣。故意用訓練圖裡沒有的題材：畫得出來才是真的學會，不是背圖。"), ...sampleBoxes),
  ];
}

// ---------------------------------------------------------------- 5 在哪煉
function trainerBox() {
  const t = S.trainer || {};
  if (t.installed && !t.busy) {
    return el("div", { id: "trToolkitBox" },
      note("訓練器已經裝好。"),
      el("details", { class: "fold", style: "margin:6px 0 10px" },
        el("summary", {}, "訓練器維護"),
        note("只移除本機 ai-toolkit 訓練器資料夾；保留 KohakuMoss、已煉好的 LoRA 和所有訓練專案。之後要用本機 ai-toolkit 得重新下載。"),
        el("div", { class: "toolbar" },
          el("button", { class: "akey sm warn", type: "button", disabled: !!busyKind(), onclick: async (e) => {
            if (!confirm("確定要移除本機 ai-toolkit 訓練器？\n\n會刪掉訓練器與它下載的暫存底模（之後要用得重裝）。\nKohakuMoss、煉好的 LoRA 和訓練專案都不會動。")) return;
            e.currentTarget.disabled = true;
            const r = await call("/api/train/trainer/remove", { engine: "toolkit", confirm: true });
            if (r) {
              toast("已移除 ai-toolkit 訓練器", "ok");
              bumpTrainer();
              S.trainer = { ...S.trainer, installed: false, busy: false, error: "", log: [] };
              paintTrainer();
              refreshTrainer();
            } else {
              e.currentTarget.disabled = !!busyKind();
            }
          } }, "移除 ai-toolkit 訓練器"))));
  }
  return el("div", { class: "tr-install", id: "trToolkitBox" },
    t.busy ? note("正在安裝訓練器…可以先去做別的，裝好這裡會變。") : note(`本機要先裝訓練器（ai-toolkit 和它自己的 PyTorch，約下載 ${t.download_gb || 8}GB，裝在繪匣的資料夾裡，不會動到 ComfyUI）。`),
    t.error ? el("div", { class: "tr-warn" }, `上次安裝失敗：${t.error}`) : null,
    el("div", { class: "toolbar" }, el("button", { class: "akey", type: "button", disabled: !!t.busy, onclick: async () => {
      // 安裝可能秒失敗：開始／結束事件比這個 POST 先回來時，事件已經把狀態設好了，不能再把 busy 蓋回 true
      const ticket = trainerTicket();
      if (await call("/api/train/trainer/install", {}) && ticket > trainerFloor) { bumpTrainer(); S.trainer = { ...S.trainer, busy: true, error: "", log: [] }; paintTrainer(); }
    } }, t.busy ? "安裝中…" : "安裝訓練器")),
    (t.log || []).length ? el("pre", { class: "tr-log", id: "trInstallLog" }, t.log.join("\n")) : el("pre", { class: "tr-log", id: "trInstallLog", hidden: true }));
}

// 重抓訓練器狀態；抓失敗隔幾秒再試（最多 3 次）。等待期間門檻變了（有新事件或別的請求已拿到新狀態）就不用再抓
async function refreshTrainer(tries = 3) {
  const floor = trainerFloor;
  for (let i = 0; i < tries; i++) {
    if (i > 0 && trainerFloor !== floor) return;
    const ticket = trainerTicket();
    try {
      takeTrainer(await api("/api/train/trainer"), ticket); // 有變就由 takeTrainer 重畫；被擋代表已有更新的快照
      return;
    } catch {
      if (i === tries - 1) return;
      await new Promise((ok) => setTimeout(ok, 2000 * (i + 1)));
    }
  }
}

async function startTrain(target, opts, confirmText) {
  const p = cur();
  if (confirmText && !confirm(confirmText)) return;
  const body = startBody(target, opts, !!confirmText);
  if (!body) return;
  const r = await call(`/api/train/${p.id}/start`, body);
  if (!r) {
    // 本機開練被擋可能是後端發現訓練器缺套件、撤了「裝好了」：先讓之前發出的快照失效，再重抓，讓「安裝訓練器」按鈕回來
    if (target === "local") { bumpTrainer(); refreshTrainer(); }
    return;
  }
  if (r.manual) { S.quote = { ms: r }; render(); return; }
  S.prog = applyEvent(null, { state: "starting", msg: "準備中…" });
  await open(p.id, 6);
  loadList().then(renderList);
}

// 「我已經租好一台」：貼登入指令 → 讓那台認得繪匣 → 測試 → 開始。主機存在助手的雲端設定（同一台）
async function sshLoad() {
  S.ssh = { ...(S.ssh || {}), loading: true };
  const [st, k] = await Promise.all([call("/api/agent/cloud"), call("/api/agent/cloud/ssh_check", {})]);
  S.sshCfg = (st && st.cfg) || {};
  S.ssh = { ...S.ssh, loading: false, loaded: true, pub: (k && k.pubkey) || "" };
  render();
}

function sshSteps(running) {
  if (!S.ssh || !S.ssh.loaded) {
    if (!S.ssh || !S.ssh.loading) sshLoad();
    return [note("讀取中…")];
  }
  const cfg = S.sshCfg || {};
  const st = S.ssh;
  const port = cfg.ssh_port || 22;
  const saved = cfg.ssh_host ? `帳號 ${cfg.ssh_user || "root"}、主機 ${cfg.ssh_host}、埠 ${port}` : "";
  const cmd = el("input", { type: "text", spellcheck: "false", style: "flex:1;min-width:0", placeholder: "例如 ssh -p 46623 root@i-2.gpushare.com" });
  const seen = note(saved ? `目前用：${saved}` : "還沒貼");
  cmd.addEventListener("input", () => {
    const t = sshTarget(cmd.value);
    seen.textContent = t ? `認出來了：帳號 ${t.user}、主機 ${t.host}、埠 ${t.port}` : cmd.value.trim() ? "認不出來：要像 ssh -p 埠 帳號@主機 這樣的一行" : saved ? `目前用：${saved}` : "還沒貼";
  });
  // 有貼新的就先存；沒貼就用已存的
  const saveCmd = async () => {
    if (!cmd.value.trim()) return !!cfg.ssh_host;
    const t = sshTarget(cmd.value);
    if (!t) { toast("認不出登入指令：要像 ssh -p 46623 root@主機 這樣的一行", "err"); return false; }
    if (t.host === cfg.ssh_host && t.port === port && t.user === (cfg.ssh_user || "root")) return true;
    const r = await call("/api/agent/cloud/config", { ssh_host: t.host, ssh_port: t.port, ssh_user: t.user });
    if (!r) return false;
    S.sshCfg = r.cfg || {};
    Object.assign(st, { msg: "", ok: null });
    return true;
  };
  const save = el("button", { class: "akey sm", type: "button", onclick: async () => { if (cmd.value.trim() && await saveCmd()) { toast("存好了", "ok"); render(); } } }, "儲存");
  const line = authLine(st.pub);
  const msg = el("div", { class: st.ok === false ? "tr-warn" : "tr-why" }, st.msg || "");
  msg.hidden = !st.msg;
  const test = el("button", { class: "akey sm", type: "button", onclick: async () => {
    if (!(await saveCmd())) { if (!cmd.value.trim()) toast("先貼上第 1 步的登入指令", "err"); return; }
    test.disabled = true; msg.hidden = false; msg.className = "tr-why"; msg.textContent = "連線中（最多半分鐘）…";
    try { const r = await api("/api/agent/cloud/ssh_check", { json: { connect: true } }); Object.assign(st, { msg: r.msg, ok: true }); }
    catch (e) { Object.assign(st, { msg: e.message, ok: false }); }
    render();
  } }, "測試連線");
  const key = `trainSsh:${cfg.ssh_user || "root"}@${cfg.ssh_host || ""}:${port}:`;
  const mirror = el("select", {}, ...[["auto", "自動判斷"], ["cn", "中國大陸加速"], ["off", "不用加速"]].map(([value, label]) => el("option", { value }, label)));
  const toolkit = el("input", { type: "text", spellcheck: "false" });
  const base = el("input", { type: "text", spellcheck: "false" });
  for (const [name, field] of [["mirror", mirror], ["toolkit", toolkit], ["base_path", base]]) {
    field.value = localStorage.getItem(key + name) || (name === "mirror" ? "auto" : "");
    field.addEventListener("input", () => localStorage.setItem(key + name, field.value));
  }
  const copy = (label, text, tip) => el("button", { class: "akey sm", type: "button", onclick: async () => { await copyText(text); toast(tip, "ok"); } }, label);
  return [
    el("b", {}, "1. 貼上那台機器的 SSH 登入指令"),
    note("租機網站的實例清單裡會有一行「登入指令」或「SSH」，整行複製過來。密碼不用給繪匣。"),
    el("div", { class: "toolbar" }, cmd, save), seen,
    el("b", {}, "2. 讓那台機器認得繪匣（同一台只要做一次）"),
    cfg.ssh_key ? note(`雲端設定裡指定了自己的私鑰檔（${cfg.ssh_key}），這步可以跳過。`) : null,
    line ? note("打開那台機器的網頁終端機（例如 JupyterLab → Terminal），貼上下面這行、按 Enter。網站有「SSH 公鑰」設定的話，把公鑰貼在那裡也可以。")
      : el("div", { class: "tr-warn" }, "產生不出繪匣的 SSH 金鑰：到 Windows 設定 → 系統 → 選用功能，裝好「OpenSSH 用戶端」，再重開這頁。"),
    line ? el("pre", { class: "tr-log" }, line) : null,
    line ? el("div", { class: "toolbar" }, copy("複製這行", line, "複製好了，貼到那台機器的終端機按 Enter"), copy("只複製公鑰", st.pub, "公鑰複製好了")) : null,
    el("b", {}, "3. 測試連線"),
    el("div", { class: "toolbar" }, test), msg,
    el("b", {}, "4. 開始訓練"),
    note("AutoDL 社群映像裡裝好的 ai-toolkit 會自動找到。找不到才安裝，煉完記得到租機網站關機。"),
    el("details", {}, el("summary", {}, "進階（選填）"),
      el("label", { class: "tr-f" }, "網路", mirror),
      el("label", { class: "tr-f" }, "機器上已經裝好的 ai-toolkit 路徑（留空＝自動找）", toolkit),
      el("label", { class: "tr-f" }, "底模在機器上的路徑（留空＝自動下載；AutoDL 共享硬碟的模型填這裡）", base)),
    el("div", { class: "toolbar" },
      el("button", { class: "akey go", type: "button", disabled: running || !cfg.ssh_host, onclick: () => startTrain("ssh", { mirror: mirror.value, toolkit: toolkit.value.trim(), base_path: base.value.trim() }) }, "開始訓練"),
      el("span", { class: "grow" }),
      el("button", { class: "link sm", type: "button", onclick: () => { app.showPage("agent"); openCloudSettings(); } }, "進階設定（主機上的資料夾、自己的私鑰）")),
  ];
}

function amdGuideBox(gpu) {
  const card = gpu?.name ? `${gpu.name}${gpu.vram_gb ? `（${gpu.vram_gb}GB）` : ""}` : "AMD 顯卡";
  const gfxHint = gpu?.gfx ? `（預期看到 ${gpu.gfx}）` : "（例如 RX 9070 會看到 gfx1201）";
  const openWslRemote = () => {
    try { localStorage.setItem("trainRemoteUrl", "http://127.0.0.1:8000"); } catch {}
    S.target = "cloud";
    S.cloud = "remote";
    S.quote = null;
    render();
  };
  return el("details", { class: "fold box", open: true },
    el("summary", {}, `AMD 顯卡免費本機煉丹教學：WSL2（Ubuntu）＋ ROCm 7.2 接繪匣小幫手（實驗性）`),
    note(`偵測到 ${card}。Windows 原生訓練器（ai-toolkit／KohakuMoss）目前只支援 NVIDIA 顯卡，但 AMD 官方 ROCm 7.2.1 已支援在 Windows 11 的 WSL2（Ubuntu）用 RDNA 4 等 A 卡跑 PyTorch，並直接連回繪匣免費煉丹：`),
    el("ol", { class: "muted sm", style: "margin:8px 0 8px 18px;line-height:1.7" },
      el("li", {}, "確認條件：Windows 11，並更新支援 WSL2 的 AMD Adrenalin 驅動（26.x 以上）。"),
      el("li", {}, "開啟 WSL2 Ubuntu：用系統管理員 PowerShell 執行 ", el("code", {}, "wsl --install -d Ubuntu-24.04"), "，並在 ", el("code", {}, "C:\\Users\\<帳號>\\.wslconfig"), " 調高記憶體（例：", el("code", {}, "memory=20GB"), "、", el("code", {}, "swap=32GB"), "）避免大模型訓練被系統中斷。"),
      el("li", {}, "在 Ubuntu 裝 ROCm 7.2 與 PyTorch：依 AMD 官方 ROCm WSL 指南安裝（務必加 ", el("code", {}, "--no-dkms"), "，不要裝 Linux 核心驅動），執行 ", el("code", {}, "rocminfo"), ` 確認看得到顯卡${gfxHint}，再安裝 `, el("code", {}, "pip install torch torchvision --index-url https://download.pytorch.org/whl/rocm7.2"), "。"),
      el("li", {}, "在 Ubuntu 裝 ai-toolkit 並啟動繪匣小幫手：裝好相容 ROCm 的 ", el("code", {}, "bitsandbytes"), "（或把優化器改用 ", el("code", {}, "adafactor"), "），把繪匣資料夾裡的 ", el("code", {}, "resources/train/agent.py"), " 跑起來：", el("code", {}, "python3 agent.py --port 8000 --token 自訂口令 --work ~/work --toolkit ~/ai-toolkit"), "。"),
      el("li", {}, "回繪匣開始煉：點下方按鈕切到「自架訓練機（小幫手）」，網址填 ", el("code", {}, "http://127.0.0.1:8000"), " 和剛剛設的口令即可（WSL2 會自動把本機 8000 埠轉給 Windows）。"),
    ),
    note("此為社群實驗路線（未於所有 A 卡機型實機驗證）；如果不想折騰環境，也可以直接改選上方的「雲端顯卡」、「C 站」或「魔塔」。"),
    el("div", { class: "toolbar" },
      el("button", { class: "akey go", type: "button", onclick: openWslRemote }, "切到自架小幫手（預填 127.0.0.1:8000）"),
      el("button", { class: "akey", type: "button", onclick: () => { S.target = "cloud"; S.cloud = "ssh"; S.quote = null; render(); } }, "改看雲端顯卡")));
}

function step5() {
  const p = cur();
  const f = fam(p.family);
  const steps = (p.params && p.params.steps) || 0;
  const running = busyKind() === "train";
  const gpu = S.localGpu || null;
  const nonNvidia = !!gpu && gpu.supported === false;
  const cards = el("div", { class: "tr-targets" }, ...TARGETS.map(([id, name, tip]) => el("button", { type: "button", class: `tr-target${S.target === id ? " on" : ""}`, onclick: () => { S.target = id; S.quote = null; render(); } }, el("b", {}, name), el("span", { class: "muted sm" }, tip))));
  let detail;
  if (S.target === "local" && p.engine === "kohakumoss") {
    const kCard = kohaku.engineCard(p,S.trainer?.engines?.kohakumoss,!!busyKind(), {
      wait:S.waitQueue !== false, setWait:v => { S.waitQueue = v; },
      nonNvidia,
      start:() => startTrain("local",{wait_queue:S.waitQueue !== false}, "開始新一輪本機訓練？訓練會占用顯卡，之前的版本會保留。"),
      switchEngine:async () => {
        const v = await call(`/api/train/${p.id}`,{engine:"toolkit"});
        if (v && p.id === pid()) { S.auto = null; setView(v); }
      },
      reloadTrainer:refreshKohakuTrainer, onChecks:checks => { S.checks = checks; },
    });
    detail = gpu?.vendor === "amd" ? [kCard, amdGuideBox(gpu)] : kCard;
  } else if (S.target === "local") {
    const backToKohaku = p.family === "moss" ? el("button", { class: "akey", type: "button", disabled: running, onclick: async () => {
      const v = await call(`/api/train/${p.id}`, { engine: "kohakumoss" });
      if (v && p.id === pid()) { S.auto = null; setView(v); }
    } }, "改回 KohakuMoss 引擎（8GB 就能煉）") : null;
    if (nonNvidia) {
      const cardName = gpu.name ? `${gpu.name}${gpu.vram_gb ? `，${gpu.vram_gb}GB` : ""}` : "";
      const why = gpu.vendor === "amd"
        ? `偵測到 AMD 顯卡（${cardName || "AMD Radeon"}）。Windows 原生本機訓練器（ai-toolkit）目前只支援 NVIDIA 顯卡，無法直接安裝；建議看下方 WSL2 ＋ ROCm 7.2 教學在本機免費煉，或改選「雲端顯卡／C 站／魔塔」。`
        : gpu.vendor === "intel"
          ? `偵測到 Intel 顯卡（${cardName || "Intel"}）。本機訓練器（ai-toolkit）目前只支援 NVIDIA 顯卡，請改用「雲端顯卡」、「C 站」或「魔塔」。`
          : gpu.vendor === "nvidia" && gpu.driver_missing
            ? `偵測到 NVIDIA 顯卡（${cardName || "NVIDIA"}），但驅動還沒就緒（nvidia-smi 無回應）。請先安裝或更新 NVIDIA 驅動後重新啟動繪匣。`
            : `這台電腦沒有偵測到可用的 NVIDIA 顯卡，無法直接在本機執行訓練；請改選「雲端顯卡」、「C 站」或「魔塔」。`;
      const mainCard = box("本機顯卡",
        el("div", { class: "tr-warn" }, why),
        note(`底模：${f.base}`),
        el("div", { class: "toolbar" },
          el("button", { class: "akey go", type: "button", id: "trLocalGo", "data-lock": "1", disabled: true }, "開始訓練"),
          backToKohaku));
      detail = gpu.vendor === "amd" ? [mainCard, amdGuideBox(gpu)] : mainCard;
    } else {
      const enough = !S.vram || S.vram + 0.5 >= f.min_vram_gb;
      const force = !enough && S.vram + 2 >= f.min_vram_gb;
      const warning = force ? `這台 ${S.vram}GB 顯存，比煉 ${f.label} 建議的 ${f.min_vram_gb}GB 少。還是可以煉，但會很慢（8GB 實測 Anima 1550 步約 4～5 小時），訓練時顯卡會被占滿。` : "";
      const sdxl = p.family === "sdxl" ? Object.entries((app.state && app.state.models && app.state.models.unet_family) || {}).filter(([, fm]) => fm === "sdxl").map(([n]) => n) : [];
      const model = p.family === "sdxl" ? el("select", {}, el("option", { value: "" }, "SDXL 官方底模（第一次會下載約 7GB）"), ...sdxl.map((n) => el("option", { value: n }, n))) : null;
      if (model && sdxl.length) model.value = sdxl[0];
      const vramNote = S.vram
        ? `這台 ${S.vram}GB 顯存，煉 ${f.label} 至少要 ${f.min_vram_gb}GB：可以。訓練的時候顯卡會被占滿，先不要生圖。`
        : `未偵測到顯存大小（煉 ${f.label} 建議至少 ${f.min_vram_gb}GB）。訓練的時候顯卡會被占滿，先不要生圖。`;
      detail = box("本機顯卡",
        enough ? note(vramNote)
          : el("div", { class: "tr-warn" }, warning || `這台 ${S.vram}GB 顯存不夠煉 ${f.label}（至少 ${f.min_vram_gb}GB）。改用雲端顯卡或 C 站。`),
        f.gate ? el("div", { class: "tr-warn" }, `這個底模要先到 Hugging Face 按同意才能下載：${f.gate}`) : null,
        model ? el("label", { class: "tr-f" }, "底模", model) : note(`底模：${f.base}（第一次會自動下載）`),
        trainerBox(),
        el("div", { class: "toolbar" }, el("button", { class: "akey go", type: "button", id: "trLocalGo", "data-lock": running || (!enough && !force) ? "1" : "0",
          disabled: running || (!enough && !force) || !(S.trainer && S.trainer.installed && !S.trainer.busy),
          onclick: () => startTrain("local", { model: model ? model.value : "", force: force || undefined }, force ? `${warning}\n\n確定要開始本機訓練嗎？` : "") }, "開始訓練"),
          backToKohaku));
    }
  } else if (S.target === "cloud") {
    const sub = el("div", { class: "tr-targets" }, ...CLOUD_WAYS.map(([id, name, tip]) => el("button", { type: "button", class: `tr-target${S.cloud === id ? " on" : ""}`, onclick: () => { S.cloud = id; render(); } }, el("b", {}, name), el("span", { class: "muted sm" }, tip))));
    if (S.cloud === "runpod") {
      if (!S.gpus) call(`/api/train/${p.id}/quote`, { target: "runpod" }).then((r) => { S.gpus = r ? r.gpus : []; render(); });
      const sel = el("select", {}, ...(S.gpus || []).map((g) => el("option", { value: g.key }, `${g.name}（${g.vram}GB）每小時 $${g.usd_per_hour}・這次約 ${g.hours} 小時 ≈ $${g.usd}${g.stock ? "" : "（現在沒貨）"}`)));
      detail = box("雲端顯卡", note("你的顯卡從哪來？"), sub,
        note("RunPod 使用官方映像，訓練器已裝好。煉完會抓回每一版並關機。金鑰用助手頁「雲端設定」那一把。"),
        S.gpus ? (S.gpus.length ? el("label", { class: "tr-f" }, "顯卡", sel) : el("div", { class: "tr-warn" }, "拿不到顯卡清單：先到助手頁的「雲端設定」填 RunPod 金鑰")) : note("查價中…"),
        note("下載映像約 6GB，通常要 5～10 分鐘，這段也會計費。"),
        el("div", { class: "toolbar" }, el("button", { class: "akey go", type: "button", disabled: running || !(S.gpus && S.gpus.length), onclick: () => { const g = S.gpus.find((x) => x.key === sel.value); startTrain("runpod", { gpu: sel.value }, `要租 ${g.name}，每小時 $${g.usd_per_hour}，這次估計約 $${g.usd}（${g.hours} 小時，${steps} 步）。\n\n按確定就會開機、開始計費；煉完會自動關機。`); } }, "看好了，租機開始")));
    } else if (S.cloud === "ssh") {
      detail = box("雲端顯卡", note("你的顯卡從哪來？"), sub, ...sshSteps(running));
    } else if (S.cloud === "colab") {
      const url = el("input", { type: "text", placeholder: "https://xxxx.trycloudflare.com", spellcheck: "false", value: localStorage.getItem("trainColabUrl") || "" });
      const tok = el("input", { type: "text", placeholder: "筆記本印出來的口令", spellcheck: "false" });
      detail = box("雲端顯卡", note("你的顯卡從哪來？"), sub,
        note("1. 按下面的按鈕在 Colab 開啟繪匣的筆記本，上方選單「執行階段 → 變更執行階段類型」選 T4 GPU，再按「執行階段 → 全部執行」。"),
        el("div", { class: "toolbar" }, el("button", { class: "akey", type: "button", onclick: () => window.open(COLAB_URL, "_blank", "noopener") }, "在 Colab 開啟筆記本")),
        p.engine === "kohakumoss" ? note("MOSS 用 KohakuMoss 引擎：筆記本設定格要把 KOHAKUMOSS 勾起來（顯卡建議 L4 以上，裝引擎和下載權重要多等 10 分鐘左右）；沒勾的話按開始會跳錯誤，不會改用 ai-toolkit。") : null,
        note("2. 等最後一格印出網址和口令（第一次約 5～10 分鐘），貼到下面，按開始訓練。"),
        note("3. Colab 分頁要一直開著；關掉或閒置太久，Colab 會收回機器，訓練會中斷。免費 T4 只有 16GB：SDXL、Anima 可以煉，Qwen、MOSS、Krea 很勉強，H3 不行。"),
        el("label", { class: "tr-f" }, "網址", url), el("label", { class: "tr-f" }, "口令", tok),
        el("div", { class: "toolbar" }, el("button", { class: "akey go", type: "button", disabled: running, onclick: () => {
          if (!/^https:\/\/[a-z0-9-]+\.trycloudflare\.com\/?$/.test(url.value.trim())) return toast("網址要貼筆記本印出來的 https://….trycloudflare.com", "err");
          if (tok.value.trim().length < 8) return toast("口令要貼筆記本印出來的那一串", "err");
          localStorage.setItem("trainColabUrl", url.value.trim());
          startTrain("remote", { url: url.value.trim(), token: tok.value.trim(), vram_gb: 15 });
        } }, "開始訓練")));
    } else {
      const url = el("input", { type: "text", placeholder: "http://192.168.1.50:8000", spellcheck: "false", value: localStorage.getItem("trainRemoteUrl") || "" });
      const tok = el("input", { type: "password", placeholder: "口令（開小幫手時自己設的那一串）" });
      const wrong = el("div", { class: "tr-warn" }, "這看起來是租來那台機器的 SSH 位址，不是小幫手的網址。改用「我已經租好一台」，繪匣會自己裝。 ",
        el("button", { class: "akey sm", type: "button", onclick: async () => {
          const t = sshTarget(url.value);
          if (t) { const r = await call("/api/agent/cloud/config", { ssh_host: t.host, ssh_port: t.port, ssh_user: t.user }); if (r) S.sshCfg = r.cfg; }
          S.cloud = "ssh"; render();
        } }, "幫我改過去"));
      const check = () => { wrong.hidden = !looksLikeSsh(url.value); };
      url.addEventListener("input", check);
      check();
      detail = box("雲端顯卡", note("你的顯卡從哪來？"), sub,
        note("這條要自己在訓練機上裝東西、開小幫手；只是租了一台機器的話，用「我已經租好一台」就好。"),
        note("1. 在 Linux 訓練機上開終端機，下載這個版本的 ai-toolkit，再裝訓練環境。"),
        S.trainer?.commit ? el("pre", { class: "tr-log" }, `mkdir -p ~/paintdeck-train && cd ~/paintdeck-train\ngit clone https://github.com/ostris/ai-toolkit.git && cd ai-toolkit && git switch --detach ${S.trainer.commit} && python3 -m manager install`) : note("讀不到訓練器版本，請重新開啟訓練頁。"),
        note("2. 把繪匣安裝資料夾裡的 resources\\train\\agent.py 複製到那台機器的 ~/paintdeck-train/。"),
        note("3. 把「你的口令」換成至少 8 個字的口令，再開小幫手。"),
        el("pre", { class: "tr-log" }, 'cd ~/paintdeck-train\nPY="$PWD/ai-toolkit/.venv/bin/python"; [ -x "$PY" ] || PY="$PWD/ai-toolkit/venv/bin/python"\n"$PY" agent.py --host 0.0.0.0 --port 6006 --token "你的口令" --work "$PWD/train_work" --toolkit "$PWD/ai-toolkit" --python "$PY"'),
        note("4. 有對外開放的 port，就填那個網址。沒有的話，在這台電腦另開一個終端機，換上自己的埠、帳號和主機，跑下面這行並保持視窗開著。網址填 http://127.0.0.1:6006。"),
        el("pre", { class: "tr-log" }, "ssh -N -L 6006:127.0.0.1:6006 -p <埠> <帳號>@<主機>"),
        el("label", { class: "tr-f" }, "小幫手網址", url), wrong, el("label", { class: "tr-f" }, "口令", tok),
        el("div", { class: "toolbar" }, el("button", { class: "akey go", type: "button", disabled: running, onclick: () => {
          if (tok.value.length < 8) return toast("口令要填開小幫手時設的那一串（至少 8 個字）", "err");
          localStorage.setItem("trainRemoteUrl", url.value.trim());
          startTrain("remote", { url: url.value.trim(), token: tok.value });
        } }, "開始訓練")));
    }
  } else if (S.target === "civitai") {
    const q = S.quote && S.quote.buzz !== undefined ? S.quote : null;
    detail = box("C 站（Civitai）",
      f.civitai ? note("訓練圖和描述會上傳到 Civitai、放在你的帳號底下，由它的機器煉，用 Buzz 付。金鑰用設定頁那一把。繪匣每分鐘去看一次進度，煉好一版抓一版。")
        : el("div", { class: "tr-warn" }, "C 站還不能煉這個家族。"),
      q ? el("div", { class: "tr-why" }, `試算：${q.buzz} Buzz（${q.steps} 步、${q.images} 張）。${q.note}`) : null,
      el("div", { class: "toolbar" },
        el("button", { class: "akey", type: "button", disabled: running || !f.civitai, onclick: async (e) => {
          if (!confirm("試算要先把訓練圖和描述上傳到 Civitai（放在你的帳號底下）。試算本身不扣 Buzz。要上傳嗎？")) return;
          e.target.disabled = true; F("trStatus").textContent = "上傳、試算中…";
          const r = await call(`/api/train/${p.id}/quote`, { target: "civitai", upload_ok: true });
          if (r) S.quote = r;
          render();
        } }, q ? "重新試算" : "上傳並試算"),
        el("button", { class: "akey go", type: "button", disabled: running || !q, onclick: () => startTrain("civitai", { max_cost: q.buzz }, `要花 ${q.buzz} Buzz（${q.steps} 步、${q.images} 張）。按確定就會送出、扣 Buzz。`) }, "看好了，送出訓練")));
  } else {
    const ms = S.quote && S.quote.ms;
    detail = box("魔塔（ModelScope）・實驗性",
      note("魔塔沒有開放訓練用的 API，要在它的網頁（AIGC 專區的模型訓練）送出。繪匣先幫你把訓練圖和描述包成它收的壓縮檔。"),
      f.modelscope ? null : el("div", { class: "tr-warn" }, "魔塔的訓練頁目前沒有這個家族。"),
      ms ? el("div", { class: "tr-why" }, `包好了（${ms.files} 筆）：${ms.zip}`) : null,
      ms ? note(`到 ${ms.url} 建資料集、上傳這個壓縮檔${ms.base ? `，底模選 ${ms.base}` : ""}；步數 ${steps}、rank ${(p.params && p.params.rank) || ""} 照第四步的填。煉好的 LoRA 下載回來丟進 LoRA 資料夾就能用。`) : null,
      el("div", { class: "toolbar" },
        el("button", { class: "akey", type: "button", disabled: !f.modelscope, onclick: () => startTrain("modelscope", {}, "這一步只會在你的電腦上把資料集包成壓縮檔，不會上傳、不花錢。要包嗎？") }, ms ? "重新打包" : "打包資料集"),
        ms ? el("a", { class: "akey sm", href: ms.url, target: "_blank", rel: "noopener" }, "開魔塔訓練頁") : null));
  }
  return [box("在哪煉", cards, p.engine === "kohakumoss" && S.target !== "local" ? note(S.target === "cloud" && S.cloud === "colab" ? "Colab 可以用 KohakuMoss 煉（筆記本要勾 KOHAKUMOSS）；其他雲端用 ai-toolkit 煉" : "雲端用 ai-toolkit 煉") : null, running ? el("div", { class: "tr-warn" }, "這個專案正在訓練，到最後一步看進度。") : null), ...(Array.isArray(detail) ? detail : [detail])];
}

// ---------------------------------------------------------------- 6 訓練與驗收
// 舊版可能在收尾前幾步又存一次，兩批樣張要按實際步數分開。
function epochSamples(e, samples, total) {
  const saved = e.src?.match(/_(\d{9})\.safetensors$/);
  const step = e.step || (saved ? Number(saved[1]) : e.src ? total : 0);
  return step ? samples.filter((s) => s.step === step) : [];
}

function step6() {
  const p = cur();
  const run = p.run || {};
  const prog = S.prog || applyEvent(null, run);
  const running = busyKind() === "train";
  const pc = percent(prog);
  const epochs = [...(run.epochs || [])].sort((a, b) => a.n - b.n);
  const samples = run.samples || [];
  const total = run.total || Number(p.params?.steps);
  const strength = el("select", {}, ...[0.6, 0.7, 0.8, 0.9, 1.0].map((s) => el("option", { value: s, selected: s === 0.8 }, `強度 ${s}`)));
  const where = { local: "本機", remote: "自己的訓練機", ssh: "雲端主機（SSH）", runpod: "RunPod", civitai: "C 站" }[run.target] || "";
  const isKohaku = p.engine === "kohakumoss" && run.engine === "kohakumoss" && (run.target === "local" || run.target === "remote");
  const kohakuLocal = isKohaku && run.target === "local"; // 遠端（Colab）不支援續訓
  const restart = () => startTrain(run.target,{wait_queue:S.waitQueue !== false},"要保留舊版本並重新開始一輪訓練嗎？");
  const head = box(`${where}・${stateName(prog.state)}${run.run_no ? `・第 ${run.run_no} 輪` : ""}`,
    isKohaku ? kohaku.progressRows(prog,S.checks) : null,
    el("div", { class: "tr-bar" }, el("div", { style: `width:${pc}%` })),
    el("div", { class: "toolbar" },
      el("span", { class: "vfd g", id: "trProgText" }, prog.total ? `${prog.step} / ${prog.total}${prog.loss != null ? `　loss ${Number(prog.loss).toFixed(4)}` : ""}` : prog.msg || ""),
      el("span", { class: "grow" }),
      running ? el("button", { class: "akey sm warn", type: "button", onclick: async () => { if (confirm("要停掉這次訓練嗎？已經存好的版本會留著。")) await call(`/api/train/${p.id}/stop`, {}); } }, "停止") : null,
      running && kohakuLocal ? note("停止後可以按『接著煉』從最近一版接下去") : null,
      kohakuLocal && !running && ["interrupted","error","stopped"].includes(prog.state) ? el("button",{class:"akey",type:"button",
        onclick:() => startTrain(run.target,{resume:true,wait_queue:S.waitQueue !== false},"要從最近一個完整存檔接著煉嗎？找不到存檔會開始新的一輪。")}, "接著煉") : null,
      !running && run.remote && run.remote.pod ? el("button", { class: "akey sm warn", type: "button", onclick: async event => {
        const button=event.currentTarget;
        button.disabled=true;
        try {
          const r=await stopTracked(api,`/api/train/${p.id}`,run.remote.pod);
          toast(r.msg || "好了");
          open(p.id,6);
        } catch(e) {toast(e.message,"err");}
        finally {button.disabled=false;}
      } }, "關掉訓練機") : null,
      !running && ["detached", "interrupted", "error", "stopped"].includes(prog.state) ? el("button", { class: "akey sm", type: "button", onclick: () => { S.step = 5; render(); } }, prog.state === "detached" ? "回去接上" : "回去重來") : null),
    run.target === "ssh" && ["done", "stopped"].includes(prog.state) ? note(run.msg || prog.msg) : null,
    !kohakuLocal && prog.state === "error" && (prog.msg || run.error) ? el("div", { class: "tr-warn" }, prog.msg || run.error) : null,
    prog.state === "interrupted" ? el("div", { class: "tr-warn" }, "繪匣中途被關掉，這次訓練沒有跑完。已經存好的版本還在。") : null,
    prog.state === "detached" ? el("div", { class: "tr-warn" }, "訓練還在外面跑（或訓練機還開著、還在計費）。回上一步按開始就會接回去。") : null,
    (prog.sample_error || run.sample_error) ? el("div", { class: "tr-warn" }, `樣張生成失敗（訓練照常進行）：${prog.sample_error || run.sample_error}`) : null,
    (prog.slow_warn || run.slow_warn) ? el("div", { class: "tr-warn" }, prog.slow_warn || run.slow_warn) : null,
    lossSvg(run.loss_history),
    (prog.log || []).length ? el("pre", { class: "tr-log", id: "trRunLog" }, prog.log.slice(-12).join("\n")) : null);
  const cards = el("div", { class: "tr-epochs" }, ...epochs.map((e) => {
    const mine = epochSamples(e, samples, total);
    const adopted = p.adopted && p.adopted.file === e.file;
    return el("div", { class: `tr-epoch${adopted ? " on" : ""}` },
      el("b", {}, `第 ${e.n} 版${e.step ? `（${e.step} 步）` : ""}${adopted ? "（採用中）" : ""}`),
      el("div", { class: "muted sm" }, e.file),
      mine.length ? el("div", { class: "tr-samples" }, ...mine.map((s) => el("img", { src: `/api/train/${p.id}/sample/${s.file}`, loading: "lazy", alt: `第 ${e.n} 版樣張` }))) : null,
      el("div", { class: "toolbar" },
        el("button", { class: "akey sm", type: "button", onclick: async () => { const r = await call(`/api/train/${p.id}/adopt`, { epoch: e.n, strength: Number(strength.value) }); if (r) { toast(`第 ${e.n} 版已經放進 LoRA 卡匣，觸發詞 ${p.trigger}`); S.v.project = r.project; render(); loadList().then(renderList); } } }, "就用這版"),
        !isKohaku && !running ? el("button", { class: "akey sm", type: "button", onclick: async () => {
          const v = await call(`/api/train/${p.id}`, { params: { ...(p.params || {}), pretrained_lora_path: e.file } });
          if (v) { setView(v); toast(`已設第 ${e.n} 版為追加訓練起點（不覆蓋原 LoRA），調好步數／解析度即可開煉`); S.step = 4; render(); }
        } }, "拿這版接著煉") : null));
  }));
  const prompt = el("input", { type: "text", spellcheck: "false", value: (S.cmp && S.cmp.prompt) || (p.samples && p.samples[0]) || p.trigger });
  const epochNums = epochs.map((e) => e.n);
  const cmpKey = `trainCmpOpts:${p.id}`;
  const cmpOpts = { excludedEpochs: [], strengthsText: "0.6, 0.8, 1.0", baseline: true, ...(readLocalJson(cmpKey, {}) || {}) };
  const saveCmpOpts = (next) => { Object.assign(cmpOpts, next); writeLocalJson(cmpKey, cmpOpts); };
  const cmpPlan = () => buildCompareBody(epochNums, cmpOpts, {});
  const cmpSummary = el("span", { class: "muted sm" });
  const cmpWarn = el("div", { class: "tr-warn", hidden: true });
  const cmpRunBtn = el("button", { class: "akey", type: "button", disabled: running || !epochs.length }, "出對照表");
  const syncCmpUi = () => {
    const plan = cmpPlan();
    cmpSummary.textContent = epochs.length ? `將畫 ${plan.total} 張（${plan.epochs.length} 版 × ${plan.strengths.length} 強度${plan.baseline ? " ＋ 不掛對照" : ""}，上限 60 張）` : "";
    cmpWarn.hidden = !epochs.length || !plan.error;
    cmpWarn.textContent = plan.error || "";
    cmpRunBtn.disabled = running || !epochs.length || !!plan.error;
  };
  cmpRunBtn.onclick = async () => {
    const base = { ...gen.collectParams(), mode: "txt2img", prompt: prompt.value.trim(), loras: [] };
    for (const k of ["init_image", "mask", "control", "pose_control", "refs"]) delete base[k];
    const plan = buildCompareBody(epochNums, cmpOpts, base);
    if (plan.error) return toast(plan.error, "err");
    if (isKohaku && !confirm(`要用同一個種子畫 ${plan.total} 張對照圖嗎？會加入出圖佇列。`)) return;
    const pending = new Map();
    S.compareImages = pending;
    const r = await call(`/api/train/${p.id}/compare`, plan.body);
    if (S.compareImages !== pending) return;
    S.compareImages = null;
    if (r && pid() === p.id) {
      for (const cell of r.cells) if (pending.has(cell.job)) cell.image = pending.get(cell.job);
      S.cmp = { ...r, prompt: prompt.value.trim() }; render();
    }
  };
  const excludedSet = new Set(cmpOpts.excludedEpochs || []);
  const epChecks = epochs.map((e) => {
    const cb = el("input", {
      type: "checkbox",
      checked: !excludedSet.has(e.n),
      onchange: () => {
        if (cb.checked) excludedSet.delete(e.n);
        else excludedSet.add(e.n);
        saveCmpOpts({ excludedEpochs: [...excludedSet].sort((a, b) => a - b) });
        syncCmpUi();
      },
    });
    return el("label", { class: "check inline" }, cb, `第 ${e.n} 版`);
  });
  const strInput = el("input", {
    type: "text",
    spellcheck: "false",
    value: cmpOpts.strengthsText,
    placeholder: "0.6, 0.8, 1.0",
    oninput: () => { saveCmpOpts({ strengthsText: strInput.value }); syncCmpUi(); },
  });
  const baseCheck = el("input", {
    type: "checkbox",
    checked: cmpOpts.baseline !== false,
    onchange: () => { saveCmpOpts({ baseline: baseCheck.checked }); syncCmpUi(); },
  });
  const cmpCustom = cmpOpts.excludedEpochs?.length || cmpOpts.baseline === false || (cmpOpts.strengthsText || "").trim() !== "0.6, 0.8, 1.0";
  syncCmpUi();
  const baseline = S.cmp?.cells?.find(c => c.epoch === 0);
  const cmp = S.cmp && S.cmp.cells ? el("div", { class: "tr-cmp", style: `grid-template-columns: auto repeat(${S.cmp.strengths.length + (baseline ? 1 : 0)}, 1fr)` },
    el("span", {}), baseline ? el("b", {}, "不掛（對照）") : null, ...S.cmp.strengths.map((s) => el("b", {}, `強度 ${s}`)),
    ...S.cmp.epochs.flatMap((n) => [el("b", {}, `第 ${n} 版`), baseline ? el("div", {class:"tr-cell"}, baseline.image ? el("img", {src:galleryThumbUrl(baseline.image),alt:"不掛（對照）"}) : "…") : null, ...S.cmp.strengths.map((s) => {
      const c = S.cmp.cells.find((x) => x.epoch === n && x.strength === s);
      return el("div", { class: "tr-cell" }, c && c.image ? el("img", { src: galleryThumbUrl(c.image), alt: `第 ${n} 版 強度 ${s}` }) : "…");
    })])) : null;
  return [
    head,
    ...(kohakuLocal && prog.state === "error" ? [kohaku.errorPanel(p,{...run,...prog},{
      check:() => { S.step = 5; S.target = "local"; render(); },retry:restart,
      economy:async () => {
        if (!confirm("改用 6GB 模式並重開一輪？會比較慢，之前存好的版本會保留。")) return;
        const v = await call(`/api/train/${p.id}`,{kohaku_params:{...p.kohaku_params,vram:"vram_6g"}});
        if (v && pid() === p.id) { setView(v); await startTrain(run.target,{wait_queue:S.waitQueue !== false}); }
      },
    })] : []),
    ...(p.runs_history?.length ? [allHistoryPanel(p)] : []),
    box(`煉好的版本（${epochs.length}）`,
      epochs.length ? el("div", { class: "toolbar" }, el("span", { class: "muted sm" }, "採用時的建議強度"), strength) : note("每存好一版就會出現在這裡，檔案同時放進 LoRA 資料夾。"),
      cards),
    box("對照表",
      isKohaku && /heal/i.test(p.kohaku_params?.base) ? note("出圖建議用 SFT 或你常用的 MOSS 模型，不一定要 heal。") : null,
      note("同一句提示詞、同一個種子，把每一版配幾個強度各畫一張，排成表來挑。用的是生成頁現在選的模型和設定：先到生成頁選好這個家族的模型。"),
      el("label", { class: "tr-f" }, "提示詞", prompt),
      epochs.length ? el("details", { class: "fold", ...(cmpCustom ? { open: true } : {}), style: "margin:6px 0" },
        el("summary", {}, "篩選版本、強度與對照組"),
        el("div", { class: "tr-f", style: "margin-top:6px" }, "要比較的版本",
          el("div", { class: "row gap wrap" }, ...epChecks,
            epochs.length > 2 ? el("button", { class: "akey sm", type: "button", onclick: () => {
              const keep = new Set(epochNums.slice(-2));
              excludedSet.clear();
              for (const n of epochNums) if (!keep.has(n)) excludedSet.add(n);
              saveCmpOpts({ excludedEpochs: [...excludedSet].sort((a, b) => a - b) });
              render();
            } }, "只選最後兩版") : null,
            el("button", { class: "akey sm", type: "button", onclick: () => {
              excludedSet.clear();
              saveCmpOpts({ excludedEpochs: [] });
              render();
            } }, "全選"))),
        el("label", { class: "tr-f" }, "強度組（逗號分隔，最多 5 個，範圍 0.05～2.0）", strInput),
        el("label", { class: "check inline" }, baseCheck, "包含「不掛 LoRA」對照圖")) : null,
      cmpWarn,
      el("div", { class: "toolbar" }, cmpRunBtn, cmpSummary),
      cmp),
  ];
}

// ================================================================ 事件

function paintKohakuInstall() {
  const panel = F("trKInstall");
  if (!panel) return;
  const detailsOpen = panel.querySelector("details")?.open;
  const replacement = kohaku.installProgress(S.trainer?.engines?.kohakumoss);
  if (detailsOpen && replacement.querySelector("details")) replacement.querySelector("details").open = true;
  panel.replaceWith(replacement);
}

async function refreshKohakuTrainer() {
  const ticket = trainerTicket();
  const t = await call("/api/train/trainer");
  if (!t) return;
  // 整份快照被 ai-toolkit 的安裝事件擋掉時，KohakuMoss 那段若不比已套用的舊，就單獨換新（兩個引擎可以同時安裝）
  if (!takeTrainer(t, ticket) && S.trainer && t.engines?.kohakumoss && ticket >= kohakuFloor) {
    kohakuFloor = ticket;
    S.trainer.engines = { ...(S.trainer.engines || {}), kohakumoss: t.engines.kohakumoss };
  }
  paintKohakuInstall();
}

export function onEvent(m) {
  gen.onTraining(m);
  if (m.phase === "install" && m.engine === "kohakumoss") {
    const view = S.trainer?.engines?.kohakumoss;
    if (m.state === "running" && view) {
      if (m.stage !== "buildtools") {
        if (!view.busy) kohakuFloor = ++trainerSeq; // 轉成安裝中：之前發出的快照不能把這段蓋回沒在裝
        view.busy = true;
        view.stage = m.stage;
      }
      view.log = [...(view.log || []),m.msg].slice(-15);
      paintKohakuInstall();
    } else if (m.state !== "running") {
      refreshKohakuTrainer().then(() => { if (app.page === "train" && pid() && S.step === 5) render(); });
      toast(m.msg || "健檢已更新",m.state === "error" ? "err" : "");
    }
    return;
  }
  if (m.phase === "install") {
    // 第一次載入還沒回來：先建一份最小狀態，下面照一般事件處理（開始／結束都會讓那個可能過時的請求失效），再重抓細節
    const fresh = !S.trainer;
    if (fresh) S.trainer = { installed: false, busy: false, error: "", log: [] };
    if (m.state === "running") {
      const was = S.trainer.busy;
      // 只在「轉成安裝中」那一下作廢舊請求並清掉上一輪的錯誤和日誌；逐行訊息不作廢，免得重抓永遠落空
      if (!was) { bumpTrainer(); S.trainer.error = ""; S.trainer.log = []; }
      S.trainer.busy = true;
      S.trainer.log = [...(S.trainer.log || []), m.msg].slice(-15);
      if (fresh) refreshTrainer();
      // 別的視窗或 API 開始安裝：局部更新一次，「開始訓練」才會跟著停用
      if (!was) { paintTrainer(); return; }
      const pre = F("trInstallLog");
      if (pre) { pre.hidden = false; pre.textContent = S.trainer.log.join("\n"); pre.scrollTop = pre.scrollHeight; }
      return;
    }
    // 先就地更新：後面重抓狀態就算失敗，按鈕也不會卡在停用或要求重裝
    bumpTrainer();
    S.trainer.busy = false;
    if (m.state === "done") Object.assign(S.trainer, { installed: true, error: "" });
    else if (m.state === "error") S.trainer.error = m.msg || S.trainer.error;
    paintTrainer();
    refreshTrainer();
    toast(m.state === "done" ? "訓練器裝好了" : `訓練器安裝失敗：${m.msg}`, m.state === "done" ? "" : "err");
    return;
  }
  if (m.id !== pid()) {
    if (!["running","waiting"].includes(m.state) && S.loaded) loadList().then(() => app.page === "train" && renderList());
    return;
  }
  if (m.phase === "caption") {
    if (m.state === "running") {
      const s = F("trCapProg");
      if (s) s.textContent = `寫描述中 ${m.done}/${m.total}`;
      F("trStatus").textContent = `寫描述 ${m.done}/${m.total}`;
      return;
    }
    if (m.msg) toast(m.msg, "err");
    open(pid(), S.step);
    return;
  }
  S.prog = applyEvent(S.prog, m);
  if (!["running","waiting"].includes(m.state) || m.new) {
    // 有新版本、或結束了：重讀專案（版本清單、樣張在專案檔裡）
    open(pid(), S.step).then(() => loadList().then(renderList));
    if (m.state === "done") toast("LoRA 煉好了，到「訓練與驗收」挑一版");
    if (m.state === "error") toast(`訓練失敗：${m.msg}`, "err");
    return;
  }
  if (app.page !== "train") return;
  if (S.step === 6) {
    const stages = F("trKProgress");
    if (stages) stages.replaceWith(kohaku.progressRows(S.prog,S.checks));
    const t = F("trProgText"), bar = document.querySelector("#trBody .tr-bar > div"), log = F("trRunLog");
    if (t) t.textContent = S.prog.total ? `${S.prog.step} / ${S.prog.total}${S.prog.loss != null ? `　loss ${Number(S.prog.loss).toFixed(4)}` : ""}` : S.prog.msg;
    if (bar) bar.style.width = `${percent(S.prog)}%`;
    if (log && S.prog.log.length) log.textContent = S.prog.log.slice(-12).join("\n");
    // 進度條還沒畫、或 log 第一次有東西（那一塊之前沒畫出來）：整頁重畫一次
    if (!t || (!log && S.prog.log.length)) render();
  }
  F("trStatus").textContent = `${stateName(S.prog.state)}${S.prog.total ? ` ${percent(S.prog)}%` : ""}`;
}

// 對照表的格子：生圖完成的事件進來，把圖填進對應的那格
export function onImage(job, rec) {
  if (rec && S.compareImages) S.compareImages.set(job, rec.id);
  const c = S.cmp && S.cmp.cells && S.cmp.cells.find((x) => x.job === job);
  if (!c || !rec) return;
  c.image = rec.id;
  if (app.page === "train" && S.step === 6) render();
}

export function init() {
  F("trNew").onclick = () => { openRequest++; S.v = null; S.prog = null; S.step = 1; render(); };
  F("trPrev").onclick = () => { if (S.step > 1) { S.step--; render(); } };
  F("trNext").onclick = () => { if (S.step < 6 && !blockReason(S.step + 1, S.v)) { S.step++; render(); } };
  F("trDel").onclick = async () => {
    const p = cur();
    if (!p || !confirm(`把訓練專案「${p.name}」搬到「待刪除」？\n\n已經煉好、放進 LoRA 資料夾的檔案不會動。`)) return;
    if (await call(`/api/train/${p.id}`, { confirm: true }, "DELETE")) { S.v = null; localStorage.removeItem("trainProject"); await show(); }
  };
}

function lossSvg(points) {
  if (!Array.isArray(points) || points.length < 2) return null;
  const xs = points.map((p) => Number(p[0]) || 0);
  const ys = points.map((p) => Number(p[1]) || 0);
  const minX = Math.min(...xs), maxX = Math.max(...xs) || 1;
  const minY = Math.min(...ys), maxY = Math.max(...ys);
  const spanX = Math.max(1, maxX - minX);
  const spanY = Math.max(0.0001, maxY - minY);
  const W = 420, H = 90, P = 8;
  const pts = points.map(([x, y]) => {
    const px = P + ((x - minX) / spanX) * (W - P * 2);
    const py = H - P - ((y - minY) / spanY) * (H - P * 2);
    return `${px.toFixed(1)},${py.toFixed(1)}`;
  }).join(" ");
  const wrap = el("div", { class: "muted sm", style: "margin:6px 0" });
  wrap.innerHTML = `<div>Loss 曲線（${minY.toFixed(4)} ～ ${maxY.toFixed(4)}；Loss 是訓練誤差，不是畫質分數，需配合固定條件樣張比較）</div>` +
    `<svg viewBox="0 0 ${W} ${H}" style="width:100%;max-width:460px;height:90px;background:rgba(0,0,0,.18);border-radius:6px;margin-top:4px">` +
    `<polyline fill="none" stroke="var(--ph-green,#6ee7b7)" stroke-width="1.8" points="${pts}"/></svg>`;
  return wrap;
}

function allHistoryPanel(p) {
  const list = [...(p.runs_history || [])].reverse();
  const rows = list.map((h) => {
    const eps = (h.epochs || []).length;
    const isK = h.engine === "kohakumoss";
    const info = isK && h.kohaku_params
      ? `步數 ${h.kohaku_params.steps || "?"} · dim ${h.kohaku_params.dim || "?"} · lr ${h.kohaku_params.lr || "?"}`
      : h.params ? `步數 ${h.params.steps || "?"} · rank ${h.params.rank || "?"} · lr ${h.params.lr || "?"}` : "";
    return el("div", { style: "padding:4px 0;border-bottom:1px solid rgba(255,255,255,.06)" },
      el("div", { class: "row gap" },
        el("b", {}, `第 ${h.run_no} 輪`),
        el("span", { class: "muted sm grow" }, `${eps} 版${info ? ` · ${info}` : ""}`),
        (h.params || h.kohaku_params) ? el("button", { class: "akey sm", type: "button", disabled: !!busyKind(), onclick: async () => {
          const patch = isK ? { level: h.level || "std", kohaku_params: h.kohaku_params } : { level: h.level || "std", params: h.params };
          const v = await call(`/api/train/${p.id}`, patch);
          if (v) { setView(v); toast(`已恢復第 ${h.run_no} 輪的參數設定`); S.step = 4; render(); }
        } }, "套用這輪設定") : null),
      // 舊輪次的成品檔還在 LoRA 資料夾：列出來才找得到
      note(h.ended ? new Date(h.ended * 1000).toLocaleString("zh-TW") : "結束時間未記錄"),
      ...(eps ? h.epochs.map((e) => note(`第 ${e.n} 版${e.step ? `（${e.step} 步）` : ""}　${e.file}`)) : [note("這輪還沒存出版本")]),
      (h.samples || []).length ? el("div", { class: "tr-samples" }, ...h.samples.map((s) =>
        el("img", { src: `/api/train/${p.id}/sample/${encodeURIComponent(s.file)}`, loading: "lazy", title: `第 ${s.step} 步`, alt: `第 ${h.run_no} 輪第 ${s.step} 步樣張` }))) : null);
  });
  return el("details", { class: "fold box" }, el("summary", {}, `過往訓練紀錄（${list.length} 輪，可一鍵恢復設定）`), ...rows);
}
