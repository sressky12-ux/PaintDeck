// 生成頁「讀圖片參數…」（2026-10-29；2026-12-18 補缺少 LoRA 自動至 C 站／魔塔尋找與下載）：
// 拖一張圖進來 → /api/image/meta 讀出生成參數（生圖站、ComfyUI、WebUI／C 站、NovelAI…）→
// 摘要（模型、LoRA 標出這台電腦有沒有；缺的 LoRA 可自動至 C 站／魔塔尋找並一鍵下載）→ 套用到生成頁。
import { $, el, api, toast, fmtBytes, openModal, closeModal, makeDrop, pickFile, copyText } from "./util.js";
import { app } from "./state.js";

let opts = { apply: () => {}, importWf: () => {} };
let cur = null; // { file, url, r, resolved: Map<string, object>, autoDl: boolean }
const activeDownloads = new Map(); // assetKey -> { via, id, fileName, status, match, pct?, error? }
const pollListeners = new Set();
let dlPollTimer = null;

const SOURCE = {
  anima: "生圖站（繪匣）",
  comfyui: "ComfyUI",
  webui: "WebUI（A1111／Forge／C 站）",
  novelai: "NovelAI",
  other: "其他軟體（SwarmUI、Fooocus…）",
};

/** 這台電腦有沒有：先比完整名稱，再比去掉資料夾、副檔名後的名字（WebUI 只寫檔名、沒有副檔名） */
export const stem = (s) =>
  String(s || "")
    .replace(/\\/g, "/")
    .split("/")
    .pop()
    .replace(/\.(safetensors|ckpt|pt|pth|bin|gguf)$/i, "")
    .toLowerCase();

export function findIn(names, want) {
  if (!want) return null;
  return names.find((n) => n === want) || names.find((n) => stem(n) === stem(want)) || null;
}

/** 先比對原本檔名；若本輪已從 C 站／魔塔下載對應檔（例如原作者改過中文檔名），改對下載後的本機檔 */
export function resolveInstalledLora(names, want, downloadedFileName) {
  return findIn(names, want) || (downloadedFileName ? findIn(names, downloadedFileName) : null);
}

/** 挑出圖片參數裡這台電腦還沒有的 LoRA（純函式，便於單元測試） */
export function missingLoras(params, installedNames, downloadedMap = null) {
  const ls = Array.isArray(params?.loras) ? params.loras : [];
  const names = Array.isArray(installedNames) ? installedNames : [];
  return ls.filter((l) => {
    if (!l?.name) return false;
    const dl = downloadedMap?.get?.(assetKey("lora", l.name)) || downloadedMap?.get?.(stem(l.name));
    if (dl?.status === "done") return false;
    return !resolveInstalledLora(names, l.name, dl?.status === "done" ? dl.fileName : null);
  });
}

/** 含中文字優先跳魔塔，純英文優先跳 C 站 */
export function preferredHubSource(name) {
  return /[\u3400-\u9fff]/.test(String(name || "")) ? "modelscope" : "civitai";
}

/** opts.apply(params)：套用到生成頁；opts.importWf(file)：匯入成工作流 */
export function init(o) {
  opts = { ...opts, ...o };
  makeDrop($("#imDrop"), read);
  $("#imPick").onclick = async () => { const f = await pickFile("image/png,image/webp,image/jpeg"); if (f) read(f); };
  document.addEventListener("paste", (e) => {
    if ($("#imModal").hidden) return;
    const f = [...(e.clipboardData?.files || [])].find((x) => x.type.startsWith("image/"));
    if (!f) return;
    e.preventDefault();
    read(f);
  });
  $("#imApply").onclick = apply;
  $("#imWf").onclick = () => { if (cur?.file) { closeModal("#imModal"); opts.importWf(cur.file); } };
  $("#imCopy").onclick = () => { const t = cur?.r?.params?.prompt; if (t) copyText(t).then(() => toast("已複製提示詞", "ok")); };
}

/** 打開視窗；有給檔案就直接讀 */
export function open(file) {
  openModal("#imModal");
  if (file) read(file);
}

const modelNames = () => [...($("#model")?.options || [])].map((o) => o.value).filter((v) => v && !v.startsWith("wf:"));
const loraNames = () => (app.state?.models?.loras || []).map((l) => l.name);
export const assetKey = (kind, name) => `${kind || "lora"}:${stem(name || "")}`;
const loraKey = (l) => assetKey("lora", l?.name || "");
const KIND_LABEL = { lora: "LoRA", model: "主模型", vae: "VAE" };

async function read(file) {
  if (cur?.url) URL.revokeObjectURL(cur.url);
  cur = { file, url: URL.createObjectURL(file), r: null, resolved: new Map(), autoDl: false, resolvingAll: false };
  $("#imImg").src = cur.url;
  $("#imDrop").classList.add("has");
  $("#imOut").replaceChildren(el("div", { class: "muted sm" }, "讀取中…"));
  buttons();
  const fd = new FormData();
  fd.append("file", file, file.name);
  try {
    const res = await fetch("/api/image/meta", { method: "POST", body: fd });
    const r = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(r.error || `讀取失敗（${res.status}）`);
    cur.r = r;
    render(r);
  } catch (e) {
    $("#imOut").replaceChildren(el("div", { class: "warnbox sm" }, e.message));
  }
  buttons();
}

function buttons() {
  const r = cur?.r;
  $("#imApply").disabled = !r?.params;
  $("#imCopy").disabled = !r?.params?.prompt;
  $("#imWf").hidden = !r?.workflow;
}

function jumpHub(name, source, kind = "lora", { closeImgModal = true } = {}) {
  if (closeImgModal && !$("#imModal")?.hidden) closeModal("#imModal");
  if (typeof app.hubFind === "function") {
    app.hubFind(name, kind, source || preferredHubSource(name));
  } else {
    app.showPage?.("civitai");
  }
}

/** 依後端回傳的 match 物件決定徽章文字（撞名降級為同名候選，避免誤當唯一精確命中） */
export function matchBadgeText(m) {
  if (m?.exact) return "✓ 精確命中";
  if (m?.match_kind === "ambiguous_file") return "同名候選（請確認）";
  return "相似候選";
}

async function resolveAssetApi({ name, kind = "lora", model = "", family = "", hash = "", version_id }) {
  return api("/api/hub/resolve_asset", {
    json: {
      name,
      kind,
      model,
      family,
      hash,
      version_id: version_id || undefined,
    },
    timeout: 90000,
  });
}

async function resolveOne(item, { autoDownload = false } = {}) {
  const myCur = cur;
  if (!myCur?.r?.params) return null;
  const kind = item.kind || "lora";
  const key = assetKey(kind, item.name);
  myCur.resolved.set(key, { loading: true });
  render(myCur.r);
  try {
    const res = await resolveAssetApi({
      name: item.name,
      kind,
      model: kind === "lora" ? (myCur.r.params.model || "") : "",
      family: myCur.r.params.family || "",
      hash: item.hash || "",
      version_id: item.version_id,
    });
    if (cur !== myCur) return null;
    myCur.resolved.set(key, { loading: false, res });
    render(myCur.r);
    if (autoDownload && res.exact && res.matches?.[0]) {
      await startAssetDownload(key, item.name, res.matches[0], () => cur?.r && render(cur.r));
    }
    return res;
  } catch (e) {
    if (cur !== myCur) return null;
    myCur.resolved.set(key, { loading: false, error: e.message });
    render(myCur.r);
    return null;
  }
}

async function resolveAllMissing() {
  const myCur = cur;
  if (!myCur?.r?.params || myCur.resolvingAll) return;
  const missing = missingLoras(myCur.r.params, loraNames(), activeDownloads);
  if (!missing.length) return toast("所有 LoRA 這台都已經有了", "ok");
  myCur.resolvingAll = true;
  render(myCur.r);
  let exactHits = 0;
  let candHits = 0;
  try {
    for (const l of missing) {
      if (cur !== myCur) return;
      const res = await resolveOne(l, { autoDownload: myCur.autoDl });
      if (res?.exact) exactHits++;
      else if (res?.matches?.length) candHits++;
    }
    if (cur !== myCur) return;
    if (exactHits) toast(`找到 ${exactHits} 個精確命中` + (candHits ? `、${candHits} 個相似候選` : ""), "ok");
    else if (candHits) toast(`找到 ${candHits} 個相似候選，請確認後點下載`, "ok");
    else toast("C 站與魔塔都沒找到相符的 LoRA，可點「去下載中心」改關鍵字搜", "err");
  } finally {
    if (cur === myCur) {
      myCur.resolvingAll = false;
      render(myCur.r);
    }
  }
}

async function downloadAllExact() {
  const myCur = cur;
  if (!myCur?.r?.params) return;
  const missing = missingLoras(myCur.r.params, loraNames(), activeDownloads);
  let started = 0;
  for (const l of missing) {
    const key = loraKey(l);
    if (activeDownloads.has(key)) continue;
    const entry = myCur.resolved.get(key);
    const top = entry?.res?.exact ? entry.res.matches?.[0] : null;
    if (top) {
      await startAssetDownload(key, l.name, top, () => cur?.r && render(cur.r));
      started++;
    }
  }
  if (!started) toast("目前沒有尚未開始下載的精確命中 LoRA", "ok");
}

async function startAssetDownload(key, fallbackName, match, onChange) {
  if (activeDownloads.has(key) && activeDownloads.get(key).status === "downloading") return;
  activeDownloads.set(key, { via: null, id: null, fileName: match.file?.name || fallbackName, status: "starting", match });
  onChange?.();
  try {
    const r = await api("/api/hub/download", { json: match.download });
    activeDownloads.set(key, {
      via: r.via,
      id: String(r.via === "civitai" ? r.key : r.id),
      fileName: match.file?.name || fallbackName,
      status: "downloading",
      match,
    });
    toast(`已開始下載「${match.file?.name || match.title}」（${match.source_label || match.source}）`, "ok");
    onChange?.();
    pollDownloads();
  } catch (e) {
    activeDownloads.set(key, { via: null, id: null, fileName: match.file?.name || fallbackName, status: "error", error: e.message, match });
    toast(`下載失敗：${e.message}`, "err");
    onChange?.();
  }
}

async function pollDownloads() {
  clearTimeout(dlPollTimer);
  const tracking = [...activeDownloads.entries()].filter(([, d]) => d.status === "downloading" || d.status === "starting");
  if (!tracking.length) return;
  try {
    const [civ, mod] = await Promise.all([
      api("/api/downloads").catch(() => []),
      api("/api/models/downloads").then((r) => r.downloads || []).catch(() => []),
    ]);
    let finishedAny = false;
    for (const [, d] of tracking) {
      const row = d.via === "civitai"
        ? civ.find((x) => String(x.key) === d.id)
        : mod.find((x) => String(x.id) === d.id);
      if (!row) continue;
      if (row.status === "done") {
        d.status = "done";
        finishedAny = true;
        toast(`「${d.fileName}」下載完成`, "ok");
      } else if (row.status === "error" || row.status === "cancelled") {
        d.status = "error";
        d.error = row.error || (row.status === "cancelled" ? "已取消" : "下載失敗");
      } else if (row.total > 0) {
        d.pct = Math.min(99, Math.round((row.done / row.total) * 100));
      }
    }
    if (finishedAny && typeof app.refreshState === "function") {
      await app.refreshState().catch(() => {});
    }
    if (cur?.r && !$("#imModal").hidden) render(cur.r);
    for (const fn of [...pollListeners]) fn();
  } catch { /* 稍後重試 */ }
  if ([...activeDownloads.values()].some((d) => d.status === "downloading" || d.status === "starting")) {
    dlPollTimer = setTimeout(pollDownloads, 1500);
  }
}

function buildResolveBox({ key, name, kind = "lora", entry, onDownload, onJump }) {
  const dl = activeDownloads.get(key);
  if (!entry && !dl) return null;
  const labelKind = KIND_LABEL[kind] || "模型";

  const box = el("div", { class: "im-lora-res" });
  if (entry?.loading) {
    box.append(el("div", { class: "muted sm" }, `正在 C 站與魔塔尋找相符的${labelKind}…`));
    return box;
  }
  if (entry?.error) {
    box.append(el("div", { class: "err sm" }, `尋找失敗：${entry.error}`));
    return box;
  }
  const res = entry?.res;
  if (!res) return null;

  if (res.status === "installed") {
    box.append(el("div", { class: "ok sm" }, `✓ 這台電腦已經有這個${labelKind}了`));
    return box;
  }
  const matches = res.matches || [];
  if (!matches.length) {
    const errs = Object.entries(res.errors || {}).filter(([, v]) => v).map(([k, v]) => `${k === "modelscope" ? "魔塔" : "C 站"}：${v}`);
    const term = res.query_terms?.[0] || name;
    box.append(
      el(
        "div",
        { class: "im-cand" },
        el(
          "div",
          { class: "im-cand-info" },
          el("div", { class: "muted sm" }, `C 站與魔塔都沒找到直接相符的${labelKind}` + (errs.length ? `（${errs.join("；")}）` : "")),
          el("div", { class: "im-cand-sub" }, `搜尋關鍵字：${(res.query_terms || []).join(" / ") || name}`)
        ),
        el("button", { type: "button", class: "akey sm", onclick: () => onJump(term, "modelscope", kind) }, "到魔塔手動搜"),
        el("button", { type: "button", class: "akey sm", onclick: () => onJump(term, "civitai", kind) }, "到 C 站手動搜")
      )
    );
    return box;
  }

  const hasAmbiguous = matches.some((m) => m.match_kind === "ambiguous_file");
  if (hasAmbiguous) {
    box.append(el("div", { class: "muted sm" }, "多個模型共用同一個檔名，請依封面與標題確認後點下載（不會自動盲目下載）"));
  }

  for (const m of matches.slice(0, 5)) {
    const isThisDl = dl && dl.match?.id === m.id && dl.match?.file?.name === m.file?.name;
    const dlBtnText = isThisDl
      ? dl.status === "done"
        ? "✓ 已下載"
        : dl.status === "error"
          ? "重試下載"
          : dl.pct != null
            ? `下載中 ${dl.pct}%…`
            : "下載中…"
      : "下載";
    const sizeTxt = m.file?.size ? fmtBytes(m.file.size) : "";
    const metaParts = [m.file?.name, sizeTxt, m.family_label || m.base].filter(Boolean);
    box.append(
      el(
        "div",
        { class: "im-cand" + (m.exact ? " exact" : "") },
        m.image ? el("img", { class: "im-cand-thumb", src: m.image, alt: "", loading: "lazy", onerror: (e) => { e.target.hidden = true; } }) : null,
        el(
          "div",
          { class: "im-cand-info" },
          el(
            "div",
            { class: "im-cand-title" },
            el("span", { class: "im-pill src" }, m.source_label || (m.source === "modelscope" ? "魔塔" : "C 站")),
            el("span", { class: "im-pill " + (m.exact ? "ok" : "warn") }, matchBadgeText(m)),
            m.url
              ? el("a", { href: m.url, target: "_blank", rel: "noopener", translate: "no" }, m.title || m.id)
              : el("span", { translate: "no" }, m.title || m.id)
          ),
          el("div", { class: "im-cand-sub", translate: "no" }, metaParts.join(" · ")),
          isThisDl && dl.status === "error" ? el("div", { class: "err sm" }, dl.error || "下載失敗") : null
        ),
        el(
          "button",
          {
            type: "button",
            class: "akey sm" + (m.exact ? " go" : ""),
            disabled: isThisDl && (dl.status === "starting" || dl.status === "downloading" || dl.status === "done"),
            onclick: () => onDownload(m),
          },
          dlBtnText
        )
      )
    );
  }
  return box;
}

function renderResolveBox(item) {
  const kind = item.kind || "lora";
  const key = assetKey(kind, item.name);
  return buildResolveBox({
    key,
    name: item.name,
    kind,
    entry: cur?.resolved?.get(key),
    onDownload: (m) => startAssetDownload(key, item.name, m, () => cur?.r && render(cur.r)),
    onJump: (term, src, k) => jumpHub(term, src, k),
  });
}

/** 供設定頁「匯入成工作流」等介面複用：把缺漏的 LoRA／主模型／VAE 清單掛上自動尋找與內聯下載 */
export function mountMissingAssets(container, items, { family = "" } = {}) {
  const list = (items || []).filter((x) => x?.name && (x.kind === "lora" || x.kind === "model" || x.kind === "vae"));
  if (!list.length) return;
  const state = { resolved: new Map(), autoDl: false, resolvingAll: false };
  const wrap = el("div", { class: "im-wf-resolve" });
  container.append(wrap);

  const onJump = (term, src, k) => jumpHub(term, src, k, { closeImgModal: false });
  const resolveItem = async (it, { autoDownload = false } = {}) => {
    const key = assetKey(it.kind, it.name);
    state.resolved.set(key, { loading: true });
    paint();
    try {
      const res = await resolveAssetApi({ name: it.name, kind: it.kind, family });
      state.resolved.set(key, { loading: false, res });
      paint();
      if (autoDownload && res.exact && res.matches?.[0]) {
        await startAssetDownload(key, it.name, res.matches[0], paint);
      }
      return res;
    } catch (e) {
      state.resolved.set(key, { loading: false, error: e.message });
      paint();
      return null;
    }
  };
  const resolveAll = async () => {
    if (state.resolvingAll) return;
    state.resolvingAll = true;
    paint();
    let exactHits = 0;
    let candHits = 0;
    try {
      for (const it of list) {
        if (!wrap.isConnected) return;
        const key = assetKey(it.kind, it.name);
        if (activeDownloads.get(key)?.status === "done") continue;
        const res = await resolveItem(it, { autoDownload: state.autoDl });
        if (res?.exact) exactHits++;
        else if (res?.matches?.length) candHits++;
      }
      if (!wrap.isConnected) return;
      if (exactHits) toast(`找到 ${exactHits} 個精確命中` + (candHits ? `、${candHits} 個相似候選` : ""), "ok");
      else if (candHits) toast(`找到 ${candHits} 個相似候選，請確認後點下載`, "ok");
      else toast("C 站與魔塔都沒找到直接相符的模型，可點「去下載中心」手動搜", "err");
    } finally {
      state.resolvingAll = false;
      paint();
    }
  };
  const dlAllExact = async () => {
    let started = 0;
    for (const it of list) {
      const key = assetKey(it.kind, it.name);
      if (activeDownloads.has(key)) continue;
      const top = state.resolved.get(key)?.res?.exact ? state.resolved.get(key).res.matches?.[0] : null;
      if (top) {
        await startAssetDownload(key, it.name, top, paint);
        started++;
      }
    }
    if (!started) toast("目前沒有尚未開始下載的精確命中項目", "ok");
  };

  function paint() {
    if (!wrap.isConnected) {
      pollListeners.delete(paint);
      return;
    }
    const pending = list.filter((it) => activeDownloads.get(assetKey(it.kind, it.name))?.status !== "done");
    const exactReady = pending.filter((it) => {
      const key = assetKey(it.kind, it.name);
      const dl = activeDownloads.get(key);
      return state.resolved.get(key)?.res?.exact && !(dl && (dl.status === "downloading" || dl.status === "done"));
    });
    const nodes = [];
    if (pending.length) {
      const chk = el("input", {
        type: "checkbox",
        checked: state.autoDl,
        onchange: (e) => { state.autoDl = e.target.checked; },
      });
      nodes.push(
        el(
          "div",
          { class: "im-lora-bar" },
          el(
            "button",
            { type: "button", class: "akey sm go", disabled: state.resolvingAll, onclick: resolveAll },
            state.resolvingAll ? "正在自動尋找中…" : `自動尋找缺少的 LoRA／模型（${pending.length}）`
          ),
          el("label", {}, chk, "精確命中自動開始下載"),
          exactReady.length
            ? el("button", { type: "button", class: "akey sm", onclick: dlAllExact }, `一鍵下載全部精確命中（${exactReady.length}）`)
            : null
        )
      );
    }
    for (const it of list) {
      const key = assetKey(it.kind, it.name);
      const dl = activeDownloads.get(key);
      const dlDone = dl?.status === "done";
      const busy = !!state.resolved.get(key)?.loading;
      const renamedDone = dlDone && dl.fileName && stem(dl.fileName) !== stem(it.name);
      nodes.push(
        el(
          "div",
          { class: "im-lora-item" },
          el(
            "div",
            { class: "im-lora-hd" },
            el("span", { translate: "no" }, `${it.name}（${KIND_LABEL[it.kind] || it.kind}）`),
            dlDone
              ? el("b", { class: "ok" }, renamedDone ? `✓ 已下載（對應 ${dl.fileName}）` : "✓ 已下載")
              : [
                  el("button", { type: "button", class: "akey sm", disabled: busy, onclick: () => resolveItem(it, { autoDownload: state.autoDl }) }, busy ? "尋找中…" : "找並下載"),
                  el("button", { type: "button", class: "akey sm", onclick: () => onJump(it.name, preferredHubSource(it.name), it.kind) }, "去下載中心"),
                ]
          ),
          dlDone ? null : buildResolveBox({
            key,
            name: it.name,
            kind: it.kind,
            entry: state.resolved.get(key),
            onDownload: (m) => startAssetDownload(key, it.name, m, paint),
            onJump,
          })
        )
      );
    }
    wrap.replaceChildren(...nodes);
  }
  pollListeners.add(paint);
  paint();
}

function render(r) {
  const p = r.params, out = [];
  const row = (k, v) => out.push(el("dt", {}, k), el("dd", {}, v));
  if (r.source) row("來源", SOURCE[r.source] || r.source);
  if (p) {
    if (p.prompt) row("提示詞", el("pre", {}, p.prompt));
    if (p.negative) row("負面", el("pre", {}, p.negative));
    const nums = [
      p.steps != null && `步數 ${p.steps}`, p.cfg != null && `CFG ${p.cfg}`,
      p.sampler && `取樣器 ${p.sampler}`, p.scheduler && `排程 ${p.scheduler}`,
      p.seed != null && `種子 ${p.seed}`, p.width && p.height && `${p.width}×${p.height}`,
      p.shift && `Shift ${p.shift}`, p.vae && `VAE ${p.vae}`,
    ].filter(Boolean);
    if (nums.length) row("取樣", nums.join("・"));
    if (p.model) {
      const mKey = assetKey("model", p.model);
      const mDl = activeDownloads.get(mKey);
      const mDlDone = mDl?.status === "done";
      const have = resolveInstalledLora(modelNames(), p.model, mDlDone ? mDl.fileName : null) || mDlDone;
      const mBusy = !!cur?.resolved?.get(mKey)?.loading;
      const mRenamed = mDlDone && mDl.fileName && stem(mDl.fileName) !== stem(p.model);
      const modelItem = { kind: "model", name: p.model, hash: p.model_hash || "", version_id: p.model_version_id };
      row(
        "模型",
        el(
          "div",
          { class: "im-lora-item" },
          el(
            "div",
            { class: "im-lora-hd" },
            el("span", { translate: "no" }, p.model),
            have
              ? el("b", { class: "ok" }, mRenamed ? `✓ 已下載（對應 ${mDl.fileName}）` : mDlDone ? "✓ 已下載" : "✓ 這台有")
              : [
                  el("b", { class: "err" }, "✗ 這台沒有（套用時維持目前的模型）"),
                  el("button", { type: "button", class: "akey sm", disabled: mBusy, onclick: () => resolveOne(modelItem, { autoDownload: !!cur?.autoDl }) }, mBusy ? "尋找中…" : "找並下載"),
                  el("button", { type: "button", class: "akey sm", title: "帶入模型名稱跳到下載中心手動搜尋", onclick: () => jumpHub(p.model, preferredHubSource(p.model), "model") }, "去下載中心"),
                ]
          ),
          have ? null : renderResolveBox(modelItem)
        )
      );
    }
    const ls = p.loras || [];
    if (ls.length) {
      const names = loraNames();
      const miss = missingLoras(p, names, activeDownloads);
      const exactReady = miss.filter((l) => {
        const key = loraKey(l);
        const dl = activeDownloads.get(key);
        return cur?.resolved?.get(key)?.res?.exact && !(dl && (dl.status === "downloading" || dl.status === "done"));
      });
      const loraNodes = [];
      if (miss.length) {
        const autoChk = el("input", {
          type: "checkbox",
          checked: !!cur?.autoDl,
          onchange: (e) => { if (cur) cur.autoDl = e.target.checked; },
        });
        loraNodes.push(
          el(
            "div",
            { class: "im-lora-bar" },
            el(
              "button",
              {
                type: "button",
                class: "akey sm go",
                id: "imResolveAll",
                disabled: !!cur?.resolvingAll,
                onclick: resolveAllMissing,
              },
              cur?.resolvingAll ? "正在自動尋找中…" : `自動尋找缺少的 LoRA（${miss.length}）`
            ),
            el("label", {}, autoChk, "精確命中自動開始下載"),
            exactReady.length
              ? el("button", { type: "button", class: "akey sm", id: "imDlExactAll", onclick: downloadAllExact }, `一鍵下載全部精確命中（${exactReady.length}）`)
              : null
          )
        );
      }
      for (const l of ls) {
        const key = loraKey(l);
        const dl = activeDownloads.get(key);
        const dlDone = dl?.status === "done";
        const localHit = resolveInstalledLora(names, l.name, dlDone ? dl.fileName : null);
        const have = !!localHit || dlDone;
        const renamedDone = dlDone && dl.fileName && stem(dl.fileName) !== stem(l.name);
        const busy = !!cur?.resolved?.get(key)?.loading;
        loraNodes.push(
          el(
            "div",
            { class: "im-lora-item" },
            el(
              "div",
              { class: "im-lora-hd" },
              el("span", { translate: "no" }, `${l.name}（${l.strength ?? 1}）`),
              have
                ? el("b", { class: "ok" }, renamedDone ? `✓ 已下載（對應 ${dl.fileName}）` : dlDone ? "✓ 已下載" : "✓ 這台有")
                : [
                    el("b", { class: "err" }, "✗ 這台沒有"),
                    el(
                      "button",
                      {
                        type: "button",
                        class: "akey sm",
                        disabled: busy,
                        onclick: () => resolveOne(l, { autoDownload: !!cur?.autoDl }),
                      },
                      busy ? "尋找中…" : "找並下載"
                    ),
                    el(
                      "button",
                      {
                        type: "button",
                        class: "akey sm",
                        title: "帶入名稱跳到下載中心手動搜尋",
                        onclick: () => jumpHub(l.name),
                      },
                      "去下載中心"
                    ),
                  ]
            ),
            have ? null : renderResolveBox(l)
          )
        );
      }
      row("LoRA", el("div", {}, ...loraNodes));
    }
  }
  const box = [el("dl", { class: "im-grid" }, ...out)];
  if (r.workflow) box.push(el("div", { class: "muted sm" }, "圖裡有完整的 ComfyUI 工作流：按「匯入成工作流」就能在生成頁的模型選單用它（缺的節點、模型會列出來）。"));
  for (const n of r.notes || []) box.push(el("div", { class: "notice sm" }, n));
  $("#imOut").replaceChildren(...box);
}

/** 模型、LoRA 換成這台電腦上的檔名；沒有的拿掉並提醒 */
function apply() {
  const p = cur?.r?.params;
  if (!p) return;
  const q = { ...p }, miss = [];
  if (q.model) {
    const mDl = activeDownloads.get(assetKey("model", q.model));
    const m = resolveInstalledLora(modelNames(), q.model, mDl?.status === "done" ? mDl.fileName : null);
    if (m) q.model = m; else { miss.push(`模型「${q.model}」`); delete q.model; }
  }
  const names = loraNames();
  q.loras = (p.loras || []).flatMap((l) => {
    const dl = activeDownloads.get(loraKey(l));
    const n = resolveInstalledLora(names, l.name, dl?.status === "done" ? dl.fileName : null);
    if (!n) { miss.push(`LoRA「${l.name}」`); return []; }
    return [{ ...l, name: n }];
  });
  const turbo = [...$("#turboLora").options].map((o) => o.value);
  if (typeof q.turbo_lora === "string" && !turbo.includes(q.turbo_lora)) q.turbo_lora = false;
  closeModal("#imModal");
  opts.apply(q);
  if (miss.length) toast(`這台電腦沒有：${miss.join("、")}（可以到「下載」找）`, "err");
}
