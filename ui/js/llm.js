// 左邊「API」頁（2026-11-02，設計：design\API總機與指令預設_設計.md；後端 server\api_llm.rs、brains.rs）：
// 大模型連線（多組）、誰用哪顆腦袋、指令預設（學 SillyTavern，可匯入它的預設 JSON）、各種金鑰集中顯示
import { $, el, api, toast } from "./util.js";
import { app } from "./state.js";
import { modelChoice } from "./modelchoice.js";
import { watchSelect } from "./choice.js";
import { openPrompt } from "./settings.js";
import { openCloudSettings } from "./agent.js";

let D = null;        // GET /api/llm
let profileModels;
let editing = null;  // 正在編的那組預設（整份物件）
const F = (id) => $("#" + id);

// 每個功能的內建指令在設定頁「自訂系統提示詞」的哪一份（空字串＝內建指令是程式依內容產生的，不能改）
export const BUILTIN_ID = { agent: "agent", rewrite: "t2i", translate: "translate", shotsheet: "agent_h3_sheet", h3writer: "agent_h3_base", director: "director_describe", caption: "", comic: "", colorbook: "", charsheet: "" };

// ---------------------------------------------------------------- 純函式（tests\llm.test.cjs）

/** 對照表的腦袋選項：照頁面、本機、雲端，再加每一組連線 */
export function brainOptions(profiles) {
  const base = [["page", "照頁面上的選擇"], ["35b", "本機 35B"], ["9b", "本機 9B 舊模型"], ["cloud", "雲端"]];
  return base.concat((profiles || []).map((p) => [`api:${p.id}`, `API：${p.name}${p.ready ? "" : "（沒填好）"}`]));
}

/** 段落上下移（佔位段也能搬）。回傳新陣列 */
export function moveBlock(blocks, i, dir) {
  const j = i + dir;
  if (j < 0 || j >= blocks.length) return blocks.slice();
  const out = blocks.slice();
  [out[i], out[j]] = [out[j], out[i]];
  return out;
}

/** 刪段落：功能內建指令、請求內容兩個佔位段不能刪 */
export function removeBlock(blocks, i) {
  if (!blocks[i] || blocks[i].kind !== "text") return blocks.slice();
  return blocks.filter((_, k) => k !== i);
}

/**
 * 「新增破限範本（給助手用）」（2026-11-24 玩家：「破限預設怎麼加？直接導入就回覆格式錯誤」）：
 * 破限段在功能內建指令前面、預填留空、參數照功能，助手和改寫這些要固定格式回覆的功能也能用
 */
export function jailbreakTemplate() {
  return { id: "", name: "破限範本（助手、改寫可用）",
    blocks: [{ id: "", name: "破限", role: "system", content: "（把你的破限文字貼在這裡，取代這一行。思維鏈、狀態欄、正文格式、字數這類規定回覆格式的內容不要貼進來）", enabled: true, kind: "text" },
      { id: "builtin", name: "功能內建指令", role: "system", content: "", enabled: true, kind: "builtin" },
      { id: "request", name: "功能的請求內容", role: "user", content: "", enabled: true, kind: "request" }],
    params: {}, prefill: "", squash_system: false, user_name: "User", char_name: "Assistant" };
}

/**
 * 助手欄的「預設」下拉（2026-11-24 使用者：「在助手欄位即可改[預設]的設定」）：
 * 跟對照表「生圖助手」那一格是同一個設定。d＝GET /api/llm。回傳 {options: [[值, 字]], value, brain, note}
 */
export function agentPresetView(d) {
  const r = d?.routes?.agent || {};
  const list = d?.presets || [];
  const options = [["", "不套"], ...list.map((p) => [p.id, p.name])];
  const notes = [];
  if (r.preset && !list.some((p) => p.id === r.preset)) {
    options.push([r.preset, "（選的預設不見了）"]);
    notes.push("選的預設已經刪掉，現在等於不套");
  }
  const brain = r.brain || "page";
  if (brain !== "page") notes.push("API 頁對照表把助手的腦袋固定了，上面選哪顆都不算數");
  return { options, value: r.preset || "", brain, note: notes.join("；") };
}

/** 從助手欄跳過來編某一組預設 */
export async function editPreset(id) {
  await show();
  if (!D?.presets.some((x) => x.id === id)) return;
  F("lpSel").value = id;
  await loadPreset(id);
  F("lpSel").scrollIntoView({ block: "center" });
}

/** 匯入報告 → 一行一件 */
export function reportLines(report) {
  return (report || []).length ? report.map((r) => "・" + r) : ["・全部照原樣匯入"];
}

// ---------------------------------------------------------------- 畫面

export async function show() {
  try { D = await api("/api/llm"); } catch (e) { toast("讀不到 API 設定：" + e.message, "err"); return; }
  paintProfiles();
  paintRoutes();
  readEfforts(D.routes);
  paintPresetList();
  paintKeys();
}

/** 給其他頁做下拉用：[{id, name}] */
export function profiles() { return (D?.profiles || []).map((p) => ({ id: p.id, name: p.name })); }

function visionText(v) { return v === true ? "看得到圖" : v === false ? "看不到圖（會改用反推）" : "還沒測看不看得到圖"; }

function paintProfiles() {
  const box = F("llmProfiles");
  box.replaceChildren();
  if (!D.profiles.length) box.append(el("div", { class: "muted sm" }, "還沒有任何連線。按「＋新增連線」，選服務商、貼金鑰、填模型名稱。"));
  for (const p of D.profiles) {
    box.append(el("div", { class: "llm-card" },
      el("div", { class: "llm-card-h" }, el("b", {}, p.name), p.id === D.default ? el("span", { class: "llm-tag" }, "預設") : "",
        el("span", { class: "muted sm" }, providerName(p.provider))),
      el("div", { class: "muted sm" }, `${p.model || "（還沒填模型）"}・${p.has_key ? "金鑰已設定" : "沒有金鑰"}・${visionText(p.vision)}${p.local_gpu ? (p.strata_unload ? "・生圖前自動卸載" : p.launch ? "・本機模型（繪匣管開關）" : "・本機模型") : ""}`),
      el("div", { class: "row gap wrap" },
        el("button", { class: "akey sm", type: "button", onclick: () => editProfile(p) }, "編輯"),
        el("button", { class: "akey sm", type: "button", onclick: () => testProfile(p.id) }, "測試"),
        el("button", { class: "akey sm warn", type: "button", onclick: () => delProfile(p) }, "刪除"))));
  }
}

function providerName(id) { return (D.providers.find((x) => x.id === id) || {}).name || "自訂"; }

function localRows() {
  const local = F("lfLocal").checked;
  const strata = local && F("lfProvider").value === "strata";
  F("lfStrataRow").hidden = !strata;
  if (!strata) F("lfStrata").checked = false;
  F("lfLaunchRow").hidden = !local || F("lfStrata").checked;
}

function editProfile(p) {
  const f = F("llmForm");
  f.hidden = false;
  F("lfId").value = p?.id || "";
  const sel = F("lfProvider");
  sel.replaceChildren(...D.providers.map((x) => el("option", { value: x.id }, x.name)));
  sel.value = p?.provider || "deepseek";
  F("lfName").value = p?.name || "";
  F("lfUrl").value = p?.url ?? (D.providers.find((x) => x.id === sel.value)?.url || "");
  F("lfModel").value = p?.model || "";
  F("lfLocal").checked = p ? !!p.local_gpu : sel.value === "strata";
  F("lfLaunch").value = p?.launch || "";
  F("lfStrata").checked = p ? !!p.strata_unload : sel.value === "strata";
  localRows();
  F("lfKey").value = "";
  keyHint(p?.has_key);
  F("lfMsg").textContent = "";
  profileModels.reset();
  f.scrollIntoView({ block: "nearest" });
}

function keyHint(hasKey) {
  F("lfKey").placeholder = hasKey ? "已設定，留空沿用。要移除請按「清掉金鑰」" : "貼上金鑰（加密存在這台電腦）";
}

async function saveProfile(extra = {}) {
  const body = { id: F("lfId").value, provider: F("lfProvider").value, name: F("lfName").value.trim() || providerName(F("lfProvider").value),
    url: F("lfUrl").value.trim(), model: F("lfModel").value.trim(),
    local_gpu: F("lfLocal").checked, strata_unload: F("lfStrata").checked,
    launch: F("lfLocal").checked && !F("lfStrata").checked ? F("lfLaunch").value.trim() : "", ...extra };
  if (!("key" in extra) && F("lfKey").value.trim()) body.key = F("lfKey").value.trim();
  const r = await api("/api/llm/profile", { json: body });
  F("lfId").value = r.id;
  F("lfKey").value = "";
  if ("key" in body) keyHint(!!body.key);
  profileModels.saved();
  await show();
  return r;
}

async function testProfile(id) {
  toast("測試中…（會花一點點 token）");
  try { const r = await api("/api/llm/profile/test", { json: { id }, timeout: 150000 }); toast(r.msg, "ok"); await show(); }
  catch (e) { toast("測試失敗：" + e.message, "err"); }
}

async function delProfile(p) {
  if (!confirm(`刪掉連線「${p.name}」？金鑰也會一起清掉。`)) return;
  try { await api("/api/llm/profile/delete", { json: { id: p.id } }); await show(); } catch (e) { toast(e.message, "err"); }
}

// 每功能只有一份設定。旋鈕可能連續跨過好幾格，依序存，最後一格才更新畫面。
const effortQueue = new Map();
const savedEffort = new Map();
function reflectEffort(feature, value) {
  for (const field of document.querySelectorAll("[data-effort]")) {
    if (field.dataset.effort === feature) field.value = value;
  }
}
function readEfforts(routes) {
  for (const [key, row] of Object.entries(routes)) {
    if (effortQueue.has(key)) continue;
    savedEffort.set(key, row.effort || "auto");
    reflectEffort(key, row.effort || "auto");
  }
}
function changeEffort(event) {
  const field = event.target, key = field.dataset.effort, value = field.value;
  reflectEffort(key, value);
  const job = (effortQueue.get(key) || Promise.resolve()).then(async () => {
    try {
      const rows = await api("/api/llm/routes", { json: { [key]: { effort: value } } });
      savedEffort.set(key, rows[key].effort);
      if (D) D.routes[key] = rows[key];
    } catch (e) {
      if (effortQueue.get(key) === job) toast("推理設定未儲存：" + e.message, "err");
    } finally {
      if (effortQueue.get(key) === job) {
        effortQueue.delete(key);
        reflectEffort(key, savedEffort.get(key) || "auto");
      }
    }
  });
  effortQueue.set(key, job);
  return job;
}

function paintRoutes() {
  const tb = F("llmRoutes");
  tb.replaceChildren();
  const opts = brainOptions(D.profiles);
  for (const f of D.features) {
    const r = D.routes[f.id] || { brain: "page", preset: null };
    const b = el("select", { class: "sm", "aria-label": `${f.name}用哪顆腦袋` }, ...opts.map(([v, t]) => el("option", { value: v }, t)));
    b.value = opts.some((o) => o[0] === r.brain) ? r.brain : "page";
    const p = el("select", { class: "sm", "aria-label": `${f.name}套哪組指令預設` }, el("option", { value: "" }, "不套"), ...D.presets.map((x) => el("option", { value: x.id }, x.name)));
    p.value = r.preset || "";
    const save = async () => {
      try { D.routes = await api("/api/llm/routes", { json: { [f.id]: { brain: b.value, preset: p.value } } }); toast(`${f.name}：已存`, "ok"); }
      catch (e) { toast(e.message, "err"); }
    };
    b.onchange = save; p.onchange = save;
    const pid = BUILTIN_ID[f.id];
    const link = pid
      ? el("button", { class: "akey sm", type: "button", title: "打開設定頁的「自訂系統提示詞」，改這個功能自己的指令（改壞了可以還原）", onclick: () => { app.showPage("settings"); openPrompt(pid); } }, "改內建指令")
      : el("span", { class: "muted sm", title: "這個功能的內建指令是程式依內容產生的，只能在指令預設裡前後加段" }, "程式產生");
    const label = f.id === "rewrite" ? "依內容" : ({ off:"關", low:"低", high:"高" })[f.auto_effort] || "關";
    const effort = el("select", {class:"sm route-effort", "aria-label":f.name+"推理強度"},
      ...[["auto","自動 · "+label],["off","關"],["low","低"],["high","高"]].map(([value,t]) => el("option",{value},t)));
    effort.dataset.effort = f.id;
    effort.value = r.effort || "auto";
    effort.onchange = changeEffort;
    tb.append(el("tr", {}, el("td", {}, f.name, effort), el("td", {}, b), el("td", {}, p), el("td", {}, link)));
    watchSelect(b, "模型連線");
    watchSelect(p, "指令預設");
  }
}

// ---------------------------------------------------------------- 指令預設

function paintPresetList() {
  const sel = F("lpSel");
  const keep = editing?.id || sel.value;
  sel.replaceChildren(el("option", { value: "" }, D.presets.length ? "（選一組來編）" : "（還沒有預設）"), ...D.presets.map((x) => el("option", { value: x.id }, x.name)));
  if (D.presets.some((x) => x.id === keep)) sel.value = keep;
  if (!sel.value) { editing = null; paintEditor(); }
}

async function loadPreset(id) {
  if (!id) { editing = null; paintEditor(); return; }
  try { editing = await api("/api/llm/preset/get", { json: { id } }); paintEditor(); } catch (e) { toast(e.message, "err"); }
}

function newPreset() {
  editing = { id: "", name: "新的預設", blocks: [{ id: "builtin", name: "功能內建指令", role: "system", content: "", enabled: true, kind: "builtin" }, { id: "request", name: "功能的請求內容", role: "user", content: "", enabled: true, kind: "request" }],
    params: {}, prefill: "", squash_system: false, user_name: "User", char_name: "Assistant" };
  F("lpSel").value = "";
  paintEditor();
}

const PARAMS = [["temperature", "溫度", "0.7"], ["top_p", "top_p", "0.95"], ["top_k", "top_k（只有本機）", "40"], ["frequency_penalty", "頻率懲罰", "0"], ["presence_penalty", "存在懲罰", "0"], ["max_tokens", "最多回幾個字（token）", "4096"]];

function paintEditor() {
  const box = F("lpEditor");
  box.hidden = !editing;
  if (!editing) return;
  F("lpName").value = editing.name;
  F("lpPrefill").value = editing.prefill || "";
  F("lpSquash").checked = !!editing.squash_system;
  F("lpRewrite").checked = !!editing.params?.rewrite;
  F("lpExtra").value = editing.params?.extra ? JSON.stringify(editing.params.extra) : "";
  F("lpUser").value = editing.user_name || "";
  F("lpChar").value = editing.char_name || "";
  const pbox = F("lpParams");
  pbox.replaceChildren(...PARAMS.map(([k, name, ph]) => el("label", { class: "llm-param" }, name,
    el("input", { type: "number", step: "any", class: "sm", placeholder: `照功能（例 ${ph}）`, value: editing.params?.[k] ?? "", oninput: (e) => {
      const v = e.target.value.trim();
      editing.params = { ...editing.params, [k]: v === "" ? null : Number(v) };
    } }))));
  paintBlocks();
}

function paintBlocks() {
  const list = F("lpBlocks");
  list.replaceChildren();
  editing.blocks.forEach((b, i) => {
    const marker = b.kind !== "text";
    const head = el("div", { class: "row gap wrap" },
      el("input", { type: "checkbox", checked: b.enabled !== false, disabled: marker, title: marker ? "這一段一定會送" : "關掉就不送", onchange: (e) => { b.enabled = e.target.checked; } }),
      marker ? el("b", {}, b.kind === "builtin" ? "〔功能內建指令〕" : "〔功能的請求內容〕")
        : el("input", { class: "sm", value: b.name || "", placeholder: "段落名稱", oninput: (e) => { b.name = e.target.value; } }),
      marker ? el("span", { class: "muted sm" }, b.kind === "builtin" ? "每個功能自己的系統指令會放在這裡" : "功能本來要送的對話或請求會放在這裡")
        : el("select", { class: "sm", "aria-label": "角色", onchange: (e) => { b.role = e.target.value; } }, ...["system", "user", "assistant"].map((r) => el("option", { value: r, selected: b.role === r }, r))),
      el("span", { class: "sp" }),
      el("button", { class: "akey sm", type: "button", title: "往上移", onclick: () => { editing.blocks = moveBlock(editing.blocks, i, -1); paintBlocks(); } }, "↑"),
      el("button", { class: "akey sm", type: "button", title: "往下移", onclick: () => { editing.blocks = moveBlock(editing.blocks, i, 1); paintBlocks(); } }, "↓"),
      marker ? "" : el("button", { class: "akey sm warn", type: "button", onclick: () => { editing.blocks = removeBlock(editing.blocks, i); paintBlocks(); } }, "刪"));
    const body = marker ? "" : el("textarea", { rows: 3, spellcheck: "false", value: b.content || "", oninput: (e) => { b.content = e.target.value; } });
    if (body) body.value = b.content || "";
    list.append(el("div", { class: "llm-block" + (marker ? " marker" : "") }, head, body));
  });
}

/** 額外請求參數：空白＝null；JSON 物件照回；其他（壞 JSON、陣列、數字）＝false */
export function parseExtra(text) {
  const t = String(text || "").trim();
  if (!t) return null;
  try {
    const v = JSON.parse(t);
    return v && typeof v === "object" && !Array.isArray(v) ? v : false;
  } catch { return false; }
}

async function savePreset() {
  if (!editing) return;
  editing.name = F("lpName").value.trim() || "未命名預設";
  editing.prefill = F("lpPrefill").value;
  editing.squash_system = F("lpSquash").checked;
  editing.user_name = F("lpUser").value;
  editing.char_name = F("lpChar").value;
  const extra = parseExtra(F("lpExtra").value);
  if (extra === false) { toast("額外請求參數要是一個 JSON 物件，例 {\"reasoning_effort\": \"low\"}", "err"); return; }
  editing.params = { ...editing.params, rewrite: F("lpRewrite").checked, extra };
  try { editing = await api("/api/llm/preset", { json: editing }); toast("預設存好了", "ok"); await show(); F("lpSel").value = editing.id; }
  catch (e) { toast("存不了：" + e.message, "err"); }
}

async function addJailbreak() {
  try {
    editing = await api("/api/llm/preset", { json: jailbreakTemplate() });
    await show();
    F("lpSel").value = editing.id;
    paintEditor();
    toast("破限範本建好了：把破限文字貼進「破限」那段、儲存，再到上面的對照表給助手套用", "ok");
  } catch (e) { toast("建不了：" + e.message, "err"); }
}

async function delPreset() {
  if (!editing?.id) { editing = null; paintEditor(); return; }
  if (!confirm(`刪掉預設「${editing.name}」？對照表用到它的功能會變成不套預設。`)) return;
  try { await api("/api/llm/preset/delete", { json: { id: editing.id } }); editing = null; await show(); } catch (e) { toast(e.message, "err"); }
}

async function importPreset(file) {
  if (!file) return;
  try {
    const text = await file.text();
    const r = await api("/api/llm/preset/import", { json: { json: text, name: file.name } });
    editing = r.preset;
    await show();
    F("lpSel").value = editing.id;
    paintEditor();
    F("lpReport").hidden = false;
    F("lpReport").replaceChildren(el("b", {}, `匯入「${editing.name}」：`), ...reportLines(r.report).map((t) => el("div", {}, t)));
  } catch (e) { toast("匯入失敗：" + e.message, "err"); }
}

// ---------------------------------------------------------------- 其他金鑰（RunPod、雲端腦袋、RunningHub 在原本的設定視窗改，這裡只看狀態）

export function formatRhModels(models) {
  return Object.entries(models && typeof models === "object" ? models : {})
    .map(([from, to]) => `${from}=${to}`)
    .join("\n");
}

export function parseRhModels(text) {
  const out = {};
  for (const raw of String(text || "").split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const eq = line.indexOf("=");
    if (eq <= 0) return { error: `格式不對：「${line}」（每行要寫「本機檔名=RunningHub檔名」）` };
    const from = line.slice(0, eq).trim();
    const to = line.slice(eq + 1).trim();
    if (!from || !to) return { error: `格式不對：「${line}」（等號兩邊都要填檔名）` };
    if (to.includes("..")) return { error: `RunningHub 檔名不能含 ..：「${to}」` };
    out[from] = to;
  }
  return { models: out };
}

let rhData = null;
const RH_INST_LABEL = { default: "default（24GB）", plus: "plus（48GB，H3 建議）", ultra: "ultra（84GB）" };

function paintRh(r) {
  if (!r || !F("rhBox")) return;
  rhData = r;
  const set = (id, ok, text) => { if (F(id)) { F(id).textContent = text; F(id).classList.toggle("ok", ok); } };
  set("lkRh", !!r.has_key, r.has_key ? `已設定（${r.site === "cn" ? "中國版" : "國際版"}・${r.instance || "plus"}）` : "還沒設定");
  if (F("rhKey")) F("rhKey").placeholder = r.has_key ? "已設定（留空＝保留原金鑰）" : "貼上 RunningHub API Key";
  if (F("rhClearKey")) F("rhClearKey").disabled = !r.has_key;
  if (F("rhBox").contains(document.activeElement)) return;
  if (F("rhSite") && r.site) F("rhSite").value = r.site;
  if (F("rhInstance")) {
    const rates = new Map((r.rates || []).map((x) => [x.instance, x.coins_per_sec]));
    const insts = Array.isArray(r.instances) && r.instances.length ? r.instances : ["default", "plus", "ultra"];
    F("rhInstance").replaceChildren(...insts.map((k) => {
      const rate = rates.get(k);
      const label = `${RH_INST_LABEL[k] || k}${rate != null ? `・約 ${rate} RH 幣／秒` : ""}`;
      return el("option", { value: k }, label);
    }));
    F("rhInstance").value = r.instance || "plus";
  }
  if (F("rhWorkflowId")) F("rhWorkflowId").value = r.workflow_id || "";
  if (F("rhModels")) F("rhModels").value = formatRhModels(r.models);
}

async function saveRh(extra = {}) {
  const parsed = parseRhModels(F("rhModels")?.value || "");
  if (parsed.error) throw new Error(parsed.error);
  const body = {
    site: F("rhSite")?.value || "ai",
    instance: F("rhInstance")?.value || "plus",
    workflow_id: (F("rhWorkflowId")?.value || "").trim(),
    models: parsed.models,
  };
  const key = (F("rhKey")?.value || "").trim();
  if ("key" in extra) body.key = extra.key;
  else if (key) body.key = key;
  const r = await api("/api/runninghub/config", { json: body });
  if (F("rhKey")) F("rhKey").value = "";
  paintRh(r);
  return r;
}

async function testRh() {
  const msg = F("rhMsg");
  if (msg) msg.textContent = "測試連線中（不花錢）…";
  try {
    if ((F("rhKey")?.value || "").trim()) await saveRh();
    const r = await api("/api/runninghub/test", { json: {} });
    const parts = ["連線正常"];
    if (r.coins != null) parts.push(`餘額 ${r.coins} RH 幣`);
    if (r.running != null) parts.push(`執行中任務 ${r.running} 件`);
    if (r.money != null && r.money !== "") parts.push(`帳戶金額 ${r.money}`);
    if (msg) msg.textContent = parts.join("・");
    toast("RunningHub 連線正常", "ok");
  } catch (e) {
    if (msg) msg.textContent = "測試失敗：" + e.message;
    toast("RunningHub 測試失敗：" + e.message, "err");
  }
}

export function openRunningHub() {
  app.showPage("api");
  const box = F("rhBox");
  if (box) {
    box.open = true;
    box.scrollIntoView({ block: "center" });
    F("rhKey")?.focus();
  }
  api("/api/runninghub").then(paintRh).catch(() => {});
}

async function paintKeys() {
  const set = (id, ok, text) => { F(id).textContent = text; F(id).classList.toggle("ok", ok); };
  try {
    const c = (await api("/api/agent/cloud")).cfg || {};
    set("lkRunpod", !!(c.has_runpod_key || c.runpod_env), c.has_runpod_key ? "已設定" : c.runpod_env ? "用環境變數 RUNPOD_API_KEY" : "還沒設定");
    set("lkCloudLlm", !!c.has_llm_key, c.has_llm_key ? "已設定" : "還沒設定（自己架的不用）");
  } catch { set("lkRunpod", false, "讀不到"); }
  try { paintRh(await api("/api/runninghub")); } catch { set("lkRh", false, "讀不到"); }
}

export function init() {
  for (const field of document.querySelectorAll("[data-effort]")) field.onchange = changeEffort;
  api("/api/llm").then(d => {
    if (!D) readEfforts(d.routes);
  }).catch(e => toast("讀不到推理設定：" + e.message, "err"));
  profileModels = modelChoice({prefix:"lf", url:F("lfUrl"), key:F("lfKey"), profile:()=>F("lfId").value, provider:F("lfProvider")});
  F("llmAdd").onclick = () => editProfile(null);
  F("lfProvider").onchange = () => {
    const p = D.providers.find((x) => x.id === F("lfProvider").value);
    if (p && p.url) F("lfUrl").value = p.url;
    if (!F("lfName").value.trim()) F("lfName").value = p?.name || "";
    F("lfStrata").checked = F("lfLocal").checked = p?.id === "strata";
    localRows();
  };
  F("llmForm").addEventListener("input", () => { F("lfMsg").textContent = ""; });
  F("lfLocal").onchange = F("lfStrata").onchange = localRows;
  F("lfSave").onclick = async () => { try { await saveProfile(); F("lfMsg").textContent = "存好了"; } catch (e) { F("lfMsg").textContent = e.message; } };
  F("lfTest").onclick = async () => { try { const r = await saveProfile(); await testProfile(r.id); } catch (e) { F("lfMsg").textContent = e.message; } };
  F("lfClearKey").onclick = async () => { if (!F("lfId").value || !confirm("清掉這組的金鑰？")) return; try { await saveProfile({ key: "" }); profileModels.reset(); F("lfMsg").textContent = "金鑰清掉了"; } catch (e) { F("lfMsg").textContent = e.message; } };
  F("lfClose").onclick = () => { profileModels.reset(); F("llmForm").hidden = true; };
  F("lpSel").onchange = () => loadPreset(F("lpSel").value);
  F("lpNew").onclick = newPreset;
  F("lpJailbreak").onclick = addJailbreak;
  F("lpAddBlock").onclick = () => { if (!editing) return; editing.blocks.push({ id: "", name: "新段落", role: "system", content: "", enabled: true, kind: "text" }); paintBlocks(); };
  F("lpSave").onclick = savePreset;
  F("lpDelete").onclick = delPreset;
  F("lpImport").onclick = () => F("lpFile").click();
  F("lpFile").onchange = (e) => { importPreset(e.target.files[0]); e.target.value = ""; };
  F("lkCloudGo").onclick = () => { app.showPage("agent"); openCloudSettings(); };
  F("lkRhGo").onclick = () => openRunningHub();
  F("rhSave")?.addEventListener("click", async () => {
    try {
      await saveRh();
      if (F("rhMsg")) F("rhMsg").textContent = "已儲存 RunningHub 設定";
      toast("已儲存 RunningHub 設定", "ok");
    } catch (e) {
      if (F("rhMsg")) F("rhMsg").textContent = e.message;
      toast("存不了：" + e.message, "err");
    }
  });
  F("rhTest")?.addEventListener("click", testRh);
  F("rhClearKey")?.addEventListener("click", async () => {
    if (!rhData?.has_key || !confirm("確定清除 RunningHub API Key？之後需要重新貼上才能使用 RunningHub。")) return;
    try {
      await saveRh({ key: "" });
      if (F("rhMsg")) F("rhMsg").textContent = "已清除 RunningHub API Key";
      toast("已清除 RunningHub API Key", "ok");
    } catch (e) {
      if (F("rhMsg")) F("rhMsg").textContent = e.message;
      toast(e.message, "err");
    }
  });
}
