// 導演首頁只掛新版影音工作台。預演、混音、拆幀共用原本的素材服務。
import { $, $$, el, api, toast, openModal, closeModal, pickFile, store, copyText, typing, fmtBytes, isVideo } from "./util.js";
import { pickFromGallery, openLightbox } from "./gallery.js";
import * as gen from "./gen.js";
import { app } from "./state.js";
import * as i18n from "./i18n.js";
const F = (id) => document.getElementById(id);
let tab = "film";
// 取用首頁已加上本次啟動前綴的網址，內嵌與獨立視窗共用同一版模組。
const filmUrl = () => F("filmWindow")?.href || "/static/film.html";
export function init() {
  $("#dirTabs").addEventListener("click", (e) => { const b = e.target.closest("button[data-t]"); if (b) setTab(b.dataset.t); });
  F("stAiOpen").onclick = openAi;
  if (F("stLegacyOpen")) F("stLegacyOpen").onclick = openLegacyModal;
  initLegacy();
  F("mdEdit").onclick = () => setTab("film");
  F("frPickGallery").onclick = () => F("frNew").click();
  F("frPickFile").onclick = () => F("frFile").click();
  // 標題列的「AI MCP」：每一頁都看得到（同樣開這個視窗）
  const top = F("aiBtn");
  if (top) top.onclick = openAi;
  // 第一次開程式的一次性導引（按「知道了」或開過視窗就不再跳）
  if (!store.get(AI_HINT_KEY, false)) {
    F("aiHint").hidden = false;
    F("aiBtn").classList.add("pip");
  }
  if (F("aiHintOpen")) F("aiHintOpen").onclick = () => F("stAiMcp").focus();
  if (F("aiHintHide")) F("aiHintHide").onclick = hideAiHint;
  // AI MCP 燈號：開程式先問一次，之後每 10 秒問（MCP 伺服器 15 秒一次心跳）
  refreshAiLink();
  const aiTimer = setInterval(refreshAiLink, 10000);
  if (aiTimer.unref) aiTimer.unref();

  initFrames();
  setTab(tab, true);
}

export function show() { setTab("film"); }
window.openFilmTool=(tool)=>{
  if(tool==="ai")return openAi();
  if(tool==="legacy")return openLegacyModal();
  if(tool==="window")return window.open(filmUrl(),"_blank","noopener");
  if([...F("dirTabs").querySelectorAll("button")].some(b=>b.dataset.t===tool))setTab(tool);
};
export function openTab(t) { setTab(t); }
export function openVideo() { setTab("film"); }
export function openFramesSession(sid) { setTab("frames", true); framesShow(sid); }
function setTab(t, quiet=false) {
  tab=["frames","mixdesk"].includes(t)?t:"film";
  for(const b of $$("#dirTabs button")) {
    const on=b.dataset.t===tab;
    b.classList.toggle("on",on);
    b.setAttribute("aria-selected",String(on));
  }
  for(const s of $$("#page-director > section[data-tab]")) s.hidden=s.dataset.tab!==tab;
  if(tab!=="frames") stopPlay();
  if(quiet||app.page!=="director")return;
  const frame=F("filmWorkspace");
  F("dirTabs").parentElement.hidden=tab==="film";
  if(tab==="film"&&!frame.hasAttribute("src"))frame.src=filmUrl();
  if(tab==="frames")framesShow();
  if (tab === "mixdesk") mixdeskShow();
}
// ================================================================ 混音台（ui/mixdesk.html；同一個伺服器的獨立頁面）
function mixdeskShow() {
  const fr = F("mdFrame");
  if (!fr.dataset.on) { fr.src = "/mixdesk"; fr.dataset.on = "1"; }
  F("mdFull").onclick = () => { F("mdBody").classList.add("full"); F("mdUnfull").hidden = false; };
  F("mdUnfull").onclick = () => { F("mdBody").classList.remove("full"); F("mdUnfull").hidden = true; };
  // 全螢幕：先放大到整個視窗（瀏覽器不准蓋滿螢幕時也有效），再請瀏覽器蓋滿螢幕；Esc 退出全螢幕後還是放大狀態，紅鈕縮回
  F("mdFs").onclick = () => { F("mdFull").onclick(); F("mdBody").requestFullscreen?.().catch(() => {}); };
  // 混音台的「🎬 影片 → 從圖庫挑」借用這裡的圖庫挑選器（全螢幕時先退出，不然看不到視窗）
  window.mixdeskPickVideo = (cb) => {
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
    pickFromGallery(cb, { video: "only", title: "選一支影片給混音台配樂" });
  };
}

// ---------------------------------------------------------------- 給 AI 操作
/** 第一次接 AI 時貼給它的開場白（要它先看狀態、讀說明、動手前先問） */
const AI_HELLO = "請用 anima_docs 查 paintdeck 學習繪匣功能與提示詞。只寫提示詞時不用送件，要執行再用 anima_status 確認本機狀態。要花錢、刪東西、改設定之前一定要先問我；每做完一步就跟我說結果，不要自己一直往下做。";
const AI_HINT_KEY = "aiHintSeen";

/** 關掉導引橫幅，並記住（之後不再跳） */
function hideAiHint() {
  const h = F("aiHint");
  if (h) h.hidden = true;
  F("aiBtn").classList.remove("pip");
  store.set(AI_HINT_KEY, true);
}

/** 標題列的 AI MCP 燈號：問後端最近一次 MCP 心跳（未接上紅燈、接上綠燈） */
async function refreshAiLink() {
  const chip = F("aiBtn");
  if (!chip) return;
  try {
    const r = await api("/api/ai/link");
    chip.classList.toggle("on", !!r.online);
    const st = F("aiState");
    if (st) st.textContent = r.online ? "已接上" : "未接上";
    chip.title = r.online
      ? `AI MCP：已接上（${r.client || "AI 程式"}），點這裡看設定`
      : "AI MCP：還沒接上（點這裡看怎麼接）";
  } catch {
    chip.classList.remove("on");
  }
}

/** 「給 AI 操作」視窗（影音工作台、設定頁、標題列的 AI MCP 共用） */
export async function sendToEditor(id) {
  app.showPage("director");
  setTab("film");
  try {
    const frame=F("filmWorkspace");
    for(let i=0;i<200;i++) {
      if(frame.contentWindow?.importFilmVideo) return await frame.contentWindow.importFilmVideo(id);
      await new Promise(resolve=>setTimeout(resolve,50));
    }
    throw Error("工作台尚未就緒");
  } catch(e) { toast(e.message,"err"); }
}
let sendRec = null;
function initLegacy() {
  const modal = F("stLegacyModal");
  if (modal) {
    F("stLegRefresh").onclick = refreshLegacy;
    F("stLegStart").onclick = async () => {
      F("stLegStart").disabled = true;
      try {
        await api("/api/studio/start", { json: {} });
        toast("舊剪輯台已啟動", "ok");
      } catch (e) { toast(e.message, "err"); }
      await refreshLegacy();
    };
    F("stLegStop").onclick = async () => {
      if (!confirm("確定停止舊剪輯台？未儲存的剪輯進度可能遺失。")) return;
      F("stLegStop").disabled = true;
      try {
        await api("/api/studio/stop", { json: {} });
        toast("舊剪輯台已停止", "ok");
      } catch (e) { toast(e.message, "err"); }
      await refreshLegacy();
    };
    modal.addEventListener("click", async (e) => {
      const b = e.target.closest("button[data-leg-open]");
      if (!b) return;
      b.disabled = true;
      try { await api("/api/studio/open", { json: { which: b.dataset.legOpen } }); }
      catch (err) { toast(err.message, "err"); }
      finally { b.disabled = false; }
    });
  }
  if (F("stSendModal")) {
    F("stSendFilmBtn").onclick = () => {
      const r = sendRec;
      if (!r || !isVideo(r)) return;
      closeModal("#stSendModal");
      sendToEditor(r.id);
    };
    F("stSendLegBtn").onclick = async () => {
      const r = sendRec;
      if (!r) return;
      const b = F("stSendLegBtn");
      b.disabled = true;
      try {
        await importToLegacy(r.id, b);
        closeModal("#stSendModal");
      } finally { b.disabled = false; }
    };
    F("stSendLegManage").onclick = () => {
      closeModal("#stSendModal");
      openLegacyModal();
    };
  }
}

export async function importToLegacy(id, btn) {
  if (btn) btn.disabled = true;
  try {
    await api("/api/studio/import", { json: { id } });
    toast("已放進舊剪輯台素材區（可在「舊剪輯台…」開啟查看）", "ok");
    return true;
  } catch (e) {
    toast(e.message, "err");
    return false;
  } finally { if (btn) btn.disabled = false; }
}

function legacyBlocker(st) {
  if (!st.installed) return "舊剪輯台（FableCut）尚未安裝。";
  if (!st.running && !st.node) return "找不到 Node.js：請打開「安裝與修復」再跑一次安裝。";
  return "";
}

export async function openSendToStudio(rec) {
  if (!rec) return;
  sendRec = rec;
  const vid = isVideo(rec);
  F("stSendTarget").textContent = `${vid ? "影片" : "圖片"} #${rec.id}`;
  F("stSendFilmBtn").disabled = !vid;
  F("stSendFilmNote").textContent = vid
    ? "直接加入「導演 → 影音工作台」目前專案的素材與時間軸。"
    : "新版影音工作台目前只收影片，圖片請送到下方舊剪輯台。";
  F("stSendLegBtn").disabled = true;
  F("stSendLegStatus").textContent = "讀取舊剪輯台狀態中…";
  openModal("#stSendModal");
  try {
    const st = await api("/api/studio/status");
    if (sendRec !== rec) return;
    const block = legacyBlocker(st);
    F("stSendLegBtn").disabled = !!block;
    F("stSendLegStatus").textContent = block
      || (st.running
        ? `舊剪輯台運行中（${st.url}），可直接加入素材區。`
        : `舊剪輯台目前未啟動；按下後會自動啟動（port ${st.port}）並加入素材區。`);
  } catch (e) {
    if (sendRec !== rec) return;
    F("stSendLegStatus").textContent = `讀取狀態失敗：${e.message}`;
  }
}

export async function openLegacyModal() {
  openModal("#stLegacyModal");
  await refreshLegacy();
}

async function refreshLegacy() {
  const box = F("stLegStatus"), list = F("stLegExports"), note = F("stLegExpNote");
  F("stLegStart").disabled = F("stLegStop").disabled = true;
  F("stLegOpenWeb").hidden = true;
  const [stRes, exRes] = await Promise.allSettled([api("/api/studio/status"), api("/api/studio/exports")]);
  if (stRes.status === "fulfilled") {
    const st = stRes.value;
    const block = legacyBlocker(st);
    box.replaceChildren(
      el("div", {}, `狀態：${!st.installed ? "未安裝" : st.running ? `運行中（${st.ours ? "由繪匣啟動" : "由外部啟動，例如 AI MCP"}）` : "未啟動"}・連接埠 ${st.port}`),
      el("div", { class: "muted sm" }, `工具：Node.js ${st.node ? "已找到" : "缺少"}・ffmpeg ${st.ffmpeg ? "已找到" : "缺少"}`),
      el("div", { class: "muted sm" }, `資料夾：${st.data_dir || "—"}`),
    );
    if (block) box.append(el("div", { class: "muted sm" }, block));
    else if (!st.ffmpeg) box.append(el("div", { class: "muted sm" }, "找不到 ffmpeg：匯出與讀取影片資訊前，請打開「安裝與修復」補齊工具。"));
    else if (st.running && !st.ours) box.append(el("div", { class: "muted sm" }, "這個舊剪輯台不是繪匣啟動的，要從啟動它的地方關閉。"));
    F("stLegStart").disabled = !!block || !!st.running;
    F("stLegStop").disabled = !st.running || !st.ours;
    if (st.running && st.url) {
      F("stLegOpenWeb").href = st.url;
      F("stLegOpenWeb").hidden = false;
    }
  } else {
    box.textContent = `讀取狀態失敗：${stRes.reason?.message || stRes.reason}`;
  }
  list.replaceChildren();
  note.textContent = "";
  if (exRes.status !== "fulfilled") {
    note.textContent = `讀取匯出清單失敗：${exRes.reason?.message || exRes.reason}`;
    return;
  }
  const exportsList = exRes.value?.exports || [];
  note.textContent = exportsList.length ? `共 ${exportsList.length} 支匯出檔案（${exRes.value.dir || ""}）` : "exports 資料夾目前沒有匯出的影片。";
  for (const item of exportsList) {
    const isMp4 = String(item.name || "").toLowerCase().endsWith(".mp4");
    const btn = el("button", { class: "akey sm" + (isMp4 ? " go" : ""), type: "button", disabled: !isMp4 }, isMp4 ? "存回圖庫" : "僅收 MP4");
    if (isMp4) {
      btn.onclick = async () => {
        btn.disabled = true;
        try {
          const r = await api("/api/studio/exports/save", { json: { name: item.name } });
          toast(`已存回圖庫（#${r.image.id}）`, "ok");
          note.replaceChildren(
            `已將「${item.name}」存回圖庫 #${r.image.id} `,
            el("button", { class: "akey sm", type: "button", onclick: () => { closeModal("#stLegacyModal"); openLightbox([r.image], 0); } }, "看影片"),
            " ",
            el("button", { class: "akey sm", type: "button", onclick: () => { closeModal("#stLegacyModal"); sendToEditor(r.image.id); } }, "送到影音工作台"),
          );
        } catch (e) { toast(e.message, "err"); }
        finally { btn.disabled = false; }
      };
    }
    const when = item.time ? new Date(item.time * 1000).toLocaleString([], { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" }) : "";
    list.append(el("div", { class: "row between gap wrap", style: "padding:6px 8px;border:1px solid var(--groove);border-radius:4px" },
      el("div", { style: "min-width:0;overflow-wrap:anywhere" },
        el("b", {}, item.name),
        el("div", { class: "muted sm" }, `${fmtBytes(item.size || 0)}${when ? `・${when}` : ""}` + (isMp4 ? "" : "・目前僅支援 MP4 存回圖庫（匯出時請選 MP4）")),
      ),
      btn,
    ));
  }
}

export async function openAi() {
  refreshAiLink();
  openModal("#stAiModal");
  F("stAiNote").textContent = "";
  let r;
  try { r = await api("/api/studio/ai"); } catch (e) { return toast(e.message, "err"); }
  const skill = r.skill?.trim();
  F("stSkill").hidden = !skill;
  F("stSkillNote").textContent = skill ? "支援技能的工具可放入 paintdeck/SKILL.md。接上 MCP 可用 anima_docs 查 paintdeck，另可選讀官方文件（需連網）。" : "目前版本找不到技能檔，仍可使用下方說明。";
  if (skill) {
    F("stSkillCopy").onclick = async () => {
      try {
        await copyText(r.skill);
        F("stSkillNote").textContent = "已複製技能全文，可貼給 AI。";
      } catch { F("stSkillNote").textContent = "複製失敗，請改用下載。"; }
    };
    F("stSkillSave").onclick = () => {
      const a = document.createElement("a");
      a.href = URL.createObjectURL(new Blob([r.skill], {type:"text/markdown;charset=utf-8"}));
      a.download = "SKILL.md";
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 60000);
    };
  }
  F("stAiMcp").value = r.mcp_json;
  F("stAiGuide").value = r.guide;
  F("stAiHello").value = AI_HELLO;
  const copy = (id, text, what) => (F(id).onclick = async () => { await copyText(text); F("stAiNote").textContent = `已複製${what}`; });
  copy("stAiCopyMcp", r.mcp_json, " MCP 設定");
  copy("stAiCopyDsh", r.dsh_yaml, " dsh 版設定");
  copy("stAiCopyToml", r.codex_toml, " Codex 版設定");
  copy("stAiCopyGuide", r.guide, "說明，貼給 AI 就行");
  copy("stAiCopyHello", AI_HELLO, "開場白，貼進 AI 的第一個訊息就行");
  if (!r.mcp.mcpServers[r.mcp_name].command.toLowerCase().endsWith("node.exe")) {
    F("stAiNote").textContent = "還沒有 Node.js：打開「安裝與修復」再跑一次安裝，設定裡的路徑才會是對的";
  }
}

// ================================================================ 拆幀台
let sess = null;   // 目前這份的 meta
let cur = 1;       // 目前第幾幀（從 1 開始）
let playing = null;

const fUrl = (n, thumb) => `/api/studio/frames/${sess.id}/${thumb ? "t" : "f"}/${n}?v=${sess.rev?.[n] || 0}`;
const fmtFps = (f) => (Math.round(f * 100) / 100).toString();
// 原片第幾秒（只拆一段時加上開始秒數）
const secs = (n) => ((+sess.range?.start || 0) + (n - 1) / (sess.fps || 24)).toFixed(2);
const setFrStatus = (s) => (F("frStatus").textContent = s);

function initFrames() {
  F("frNew").onclick = () => pickFromGallery(splitRec, { video: "only" });
  F("frFile").onclick = () => { F("frFilePick").value = ""; F("frFilePick").click(); };
  F("frFilePick").onchange = () => { const f = F("frFilePick").files[0]; if (f) splitFile(f); };
  F("frSess").onchange = () => openSess(F("frSess").value);
  F("frDel").onclick = delSess;
  F("frGpu").checked = store.get("frGpu", true);
  F("frGpu").onchange = () => store.set("frGpu", F("frGpu").checked);
  F("frStorage").onclick = showFrameStorage;
  F("frPrev").onclick = () => go(cur - 1);
  F("frNext").onclick = () => go(cur + 1);
  F("frPlay").onclick = togglePlay;
  F("frSlider").oninput = () => { stopPlay(); go(+F("frSlider").value); };
  F("frBuild").onclick = build;
  F("frOps").addEventListener("click", (e) => { const b = e.target.closest("button[data-op]"); if (b) op(b.dataset.op, b); });
  initInspect();
  document.addEventListener("keydown", (e) => {
    if (app.page !== "director" || tab !== "frames" || !sess || typing(e) || e.ctrlKey || e.altKey || e.metaKey) return;
    if (document.querySelector(".modal:not([hidden])")) return;
    if (e.key === "ArrowLeft") { e.preventDefault(); stopPlay(); go(cur - (e.shiftKey ? 10 : 1)); }
    else if (e.key === "ArrowRight") { e.preventDefault(); stopPlay(); go(cur + (e.shiftKey ? 10 : 1)); }
    else if (e.key === " ") { e.preventDefault(); togglePlay(); }
  });
}

// 外部影片沒有圖庫編號：用檔名；只拆一段的標出秒數
const srcLabel = (s) => (s.source?.id != null ? `#${s.source.id}` : `📁${s.source?.filename || "外部影片"}`) +
  (s.range && (s.range.start > 0 || s.range.end < s.range.of - 0.05) ? `（${(+s.range.start).toFixed(1)}～${(+s.range.end).toFixed(1)}s）` : "") +
  (s.range?.sampled ? `（每秒抽 ${fmtFps(s.fps)} 幀）` : "");
const sessLabel = (s) => `${srcLabel(s)}・${s.frames} 幀・${fmtFps(s.fps)}fps・${s.width}×${s.height}` +
  (s.edited ? `・改了 ${s.edited} 幀` : "") + `・${new Date(s.created * 1000).toLocaleString([], { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" })}`;

async function framesShow(want) {
  let r;
  try { r = await api("/api/studio/frames"); } catch (e) { return toast(e.message, "err"); }
  const sel = F("frSess");
  sel.replaceChildren();
  for (const s of r.sessions) sel.append(el("option", { value: s.id }, sessLabel(s)));
  if (!r.sessions.length) {
    sel.append(el("option", { value: "" }, "還沒拆過影片"));
    return openSess("");
  }
  const id = [want, sess?.id, store.get("frSess", "")].find((x) => x && r.sessions.some((s) => s.id === x)) || r.sessions[0].id;
  sel.value = id;
  if (sess?.id !== id || want) await openSess(id); else renderPending();
}

async function openSess(id) {
  stopPlay();
  if (!id) { sess = null; renderSess(); return; }
  try { sess = await api(`/api/studio/frames/${id}`); } catch (e) { toast(e.message, "err"); sess = null; }
  if (sess) store.set("frSess", sess.id);
  cur = 1;
  renderSess();
}

function renderSess() {
  const has = !!sess;
  F("frBig").hidden = !has;
  F("frEmpty").hidden = has;
  F("frDel").disabled = !has;
  F("frBuild").disabled = !has;
  $$("#frOps button, #frOps input, #frPrev, #frNext, #frPlay, #frSlider").forEach((b) => (b.disabled = !has));
  resetInspect(has);
  const g = F("frGrid");
  g.replaceChildren();
  if (!has) { F("frNo").textContent = "—"; F("frInfo").textContent = ""; F("frEditInfo").textContent = ""; renderPending(); setFrStatus("待機"); return; }
  F("frCopyFrom").max = sess.frames;
  F("frSlider").max = sess.frames;
  const frag = document.createDocumentFragment();
  for (let n = 1; n <= sess.frames; n++) {
    frag.append(el("button", { class: "fr-cell" + (sess.edited?.[n] ? " ed" : ""), type: "button", "data-n": n, title: `第 ${n} 幀（${secs(n)} 秒）`, onclick: () => { stopPlay(); go(n); } },
      el("img", { src: fUrl(n, true), loading: "lazy", alt: "" }), el("span", { class: "fr-n" }, n)));
  }
  g.append(frag);
  renderInfo();
  renderPending();
  setFrStatus(sess.source?.id != null ? `來自圖庫 #${sess.source.id}` : `外部影片：${sess.source?.filename || "?"}`);
  go(cur);
}

function renderInfo() {
  const k = Object.keys(sess.edited || {}).length;
  const o = [...F("frSess").options].find((x) => x.value === sess.id);
  if (o) o.textContent = sessLabel({ ...sess, edited: k });
  F("frInfo").textContent = `${sess.frames} 幀・${fmtFps(sess.fps)}fps・${(+sess.duration || 0).toFixed(1)} 秒・${sess.audio ? "有聲音（接回時照原樣放回去）" : "沒有聲音"}・改了 ${k} 幀` +
    (sess.builds?.length ? `・已接回 ${sess.builds.length} 次（圖庫 #${sess.builds.join("、#")}）` : "") +
    (sess.decode === "cpu_fallback" ? "・CUDA 無法使用，已改 CPU 完成" : sess.decode === "cpu" ? "・CPU 解碼" : sess.decode === "cuda_preferred" ? "・GPU 解碼優先" : "");
}

function go(n, thumb = false) {
  if (!sess) return;
  cur = Math.max(1, Math.min(sess.frames, n));
  F("frBig").src = fUrl(cur, thumb);
  F("frSlider").value = cur;
  F("frNo").textContent = `${cur} / ${sess.frames}・${secs(cur)}s`;
  const ed = sess.edited?.[cur];
  F("frEditInfo").textContent = ed ? `這一幀換過（${ed}），不滿意可以按「換回原本的」` : "";
  F("frGrid").querySelector(".fr-cell.on")?.classList.remove("on");
  const c = F("frGrid").children[cur - 1];  // 格子照幀號排，第 n 幀是第 n 個
  if (c) { c.classList.add("on"); if (!playing) c.scrollIntoView({ block: "nearest" }); }
}

function togglePlay() { if (playing) stopPlay(); else startPlay(); }
function startPlay() {
  if (!sess) return;
  if (cur >= sess.frames) cur = 1;
  F("frPlay").textContent = "暫停";
  // 播放時用縮圖（小、快），停下來換回原圖
  playing = setInterval(() => { if (cur >= sess.frames) return stopPlay(); go(cur + 1, true); }, 1000 / (sess.fps || 24));
}
function stopPlay() {
  if (!playing) return;
  clearInterval(playing);
  playing = null;
  F("frPlay").textContent = "播放";
  go(cur);
}

function refreshCell(n) {
  const c = $(`#frGrid .fr-cell[data-n="${n}"]`);
  if (!c) return;
  c.classList.toggle("ed", !!sess.edited?.[n]);
  c.querySelector("img").src = fUrl(n, true);
}

function applyMeta(m, n) {
  sess = m;
  refreshCell(n);
  renderInfo();
  go(cur);
  if (hasAna) F("frAnaStatus").textContent = "已有幀被修改，請重新按「分析並繪圖」更新結果。";
}

async function edit(n, body) {
  applyMeta(await api(`/api/studio/frames/${sess.id}/edit`, { json: { n, ...body } }), n);
}

async function op(kind, btn) {
  if (!sess) return toast("先拆一支影片", "err");
  stopPlay();
  const n = cur;
  btn.disabled = true;
  try {
    if (kind === "blend") { await edit(n, { op: "blend" }); toast(`第 ${n} 幀改成前後兩幀的平均`, "ok"); }
    else if (kind === "prev" || kind === "next" || kind === "copy") {
      const from = kind === "prev" ? n - 1 : kind === "next" ? n + 1 : parseInt(F("frCopyFrom").value, 10);
      if (kind === "copy" && (!Number.isInteger(from) || from < 1 || from > sess.frames)) return toast(`請輸入 1～${sess.frames} 的來源幀號`, "err");
      if (kind === "copy" && from === n) return toast("來源就是目前這一幀", "err");
      if (from < 1 || from > sess.frames) return toast(kind === "prev" ? "這是第一幀，前面沒有了" : "這是最後一幀，後面沒有了", "err");
      await edit(n, { op: "copy", from });
      toast(`第 ${n} 幀改成跟第 ${from} 幀一樣`, "ok");
    } else if (kind === "restore") { await edit(n, { op: "restore" }); toast(`第 ${n} 幀換回原本的`, "ok"); }
    else if (kind === "gallery") {
      pickFromGallery(async (rec) => {
        try { await edit(n, { op: "gallery", image_id: rec.id }); toast(`第 ${n} 幀換成圖庫 #${rec.id}`, "ok"); } catch (e) { toast(e.message, "err"); }
      }, { title: `選一張圖換掉第 ${n} 幀` });
    } else if (kind === "upload") {
      const f = await pickFile();
      if (!f) return;
      const r = await fetch(`/api/studio/frames/${sess.id}/upload?n=${n}`, { method: "POST", body: f });
      const d = await r.json().catch(() => ({}));
      if (!r.ok) throw new Error(d.error || `HTTP ${r.status}`);
      applyMeta(d, n);
      toast(`第 ${n} 幀換成 ${f.name}`, "ok");
    } else if (kind === "inpaint" || kind === "img2img") {
      const r = await api(`/api/studio/frames/${sess.id}/to_input`, { json: { n } });
      store.set("frPending", { sid: sess.id, n, at: Date.now() });
      gen.useInput(kind, r);
      toast("畫好之後回到「導演 → 拆幀台」，按黃框裡的「選畫好的圖換進去」", "ok");
    }
  } catch (e) {
    toast(e.message, "err");
  } finally {
    btn.disabled = false;
  }
}

// 送去重畫的那一幀：回來時提醒換進去
function renderPending() {
  const p = store.get("frPending", null);
  const box = F("frPending");
  if (!p || !sess || p.sid !== sess.id) { box.hidden = true; return; }
  box.hidden = false;
  box.replaceChildren(
    el("span", {}, `第 ${p.n} 幀送去重畫了。畫好之後：`),
    el("button", { class: "akey sm go", type: "button", onclick: () => pickFromGallery(async (rec) => {
      try {
        await edit(p.n, { op: "gallery", image_id: rec.id });
        store.set("frPending", null);
        renderPending();
        go(p.n);
        toast(`第 ${p.n} 幀換成圖庫 #${rec.id}`, "ok");
      } catch (e) { toast(e.message, "err"); }
    }, { title: `選畫好的圖換掉第 ${p.n} 幀` }) }, "選畫好的圖換進去"),
    el("button", { class: "akey sm", type: "button", onclick: () => { store.set("frPending", null); renderPending(); } }, "不用了"));
}

/** 範圍／抽樣／縮小欄位 → {start, end, fps, max_h}（空白的不送） */
function splitOpts() {
  const o = { cpu: !F("frGpu").checked };
  for (const [k, id] of [["start", "frStart"], ["end", "frEnd"], ["fps", "frFps"], ["max_h", "frMaxH"]]) {
    const v = parseFloat(F(id).value);
    if (Number.isFinite(v) && v > 0) o[k] = v;
  }
  return o;
}

/** 電腦裡的影片：整個檔案送上去（不轉 base64，大檔也行），拆完生圖站會刪掉那份暫存 */
async function splitFile(file) {
  const o = splitOpts();
  const q = new URLSearchParams({ name: file.name, ...Object.fromEntries(Object.entries(o).map(([k, v]) => [k, String(v)])) });
  F("frNew").disabled = F("frFile").disabled = true;
  setFrStatus(`上傳並拆幀中…（${fmtBytes(file.size)}）`);
  try {
    const r = await fetch(`/api/studio/frames/split_file?${q}`, { method: "POST", body: file });
    const m = await r.json().catch(() => ({}));
    if (!r.ok) throw new Error(m.error || `HTTP ${r.status}`);
    toast(`拆好了：${m.frames} 幀`, "ok");
    await framesShow(m.id);
  } catch (e) {
    toast(e.message, "err");
    setFrStatus("拆幀失敗");
  } finally {
    F("frNew").disabled = F("frFile").disabled = false;
  }
}

async function splitRec(rec) {
  let r;
  try { r = await api("/api/studio/frames"); } catch { r = { sessions: [] }; }
  const old = r.sessions.find((s) => s.source?.id === rec.id);
  if (old && confirm(`這支影片拆過了（${old.frames} 幀，改了 ${old.edited} 幀）。\n按「確定」打開上次的；按「取消」重新拆一份新的。`)) {
    return framesShow(old.id);
  }
  F("frNew").disabled = true;
  setFrStatus("拆幀中…（10 秒的影片大約幾秒）");
  try {
    const m = await api("/api/studio/frames/split", { json: { id: rec.id, ...splitOpts() }, timeout: 15 * 60 * 1000 });
    toast(`拆好了：${m.frames} 幀`, "ok");
    await framesShow(m.id);
  } catch (e) {
    toast(e.message, "err");
    setFrStatus("拆幀失敗");
  } finally {
    F("frNew").disabled = false;
  }
}

// 圖庫／預覽區的「拆幀修片」
export async function openFrames(rec) {
  app.showPage("director");
  setTab("frames",true);
  await splitRec(rec);
}

async function showFrameStorage() {
  stopPlay();
  const sid = sess?.id || "";
  const opener = F("frStorage");
  opener.disabled = true;
  try {
    const info = await api(`/api/studio/frames/storage?sid=${encodeURIComponent(sid)}`);
    const box = F("frStorageInfo");
    box.replaceChildren();
    for (const [scope, label] of [["session", "這份拆幀"], ["trash", "已移除拆幀"]]) {
      const data = info[scope];
      const button = F(scope === "session" ? "frClearSession" : "frClearTrash");
      button.disabled = !data?.sessions || data.skipped > 0;
      if (!data) continue;
      box.append(el("p", {}, `${label}：${fmtBytes(data.bytes)}（${data.sessions} 份）`), el("p", { class: "muted sm" }, data.path));
      if (data.skipped) box.append(el("p", { class: "muted" }, "含連結或無法讀取的檔案，暫不清除。"));
      button.onclick = async () => {
        if (button.disabled) return;
        if (!confirm(`永久清除「${label}」？約 ${fmtBytes(data.bytes)}。\n包含拆幀圖片、聲音及所有修幀紀錄，無法復原。原影片和接回後的影片會保留。`)) return;
        F("frClearSession").disabled = F("frClearTrash").disabled = true;
        F("frStorage").disabled = true;
        try {
          const result = await api("/api/studio/frames/clear", { json: { scope, sid, confirm: true }, timeout: 15 * 60 * 1000 });
          toast(`已釋放 ${fmtBytes(result.bytes)}`, "ok");
          if (result.skipped) toast("部分檔案未清除，可能正在使用；請稍後重試。", "err");
          if (scope === "session" && result.removed) {
            if (store.get("frPending", null)?.sid === sid) store.set("frPending", null);
            if (sess?.id === sid) { stopPlay(); sess = null; renderSess(); }
          }
          closeModal("#frStorageModal");
          await framesShow();
        } catch (e) {
          toast(e.message, "err");
          closeModal("#frStorageModal");
        } finally { F("frStorage").disabled = false; }
      };
    }
    openModal("#frStorageModal");
  } catch (e) { toast(e.message, "err"); }
  finally { opener.disabled = false; }
}

async function delSess() {
  if (!sess || !confirm("這份拆開的幀移到待刪除？（圖庫裡的影片不受影響）")) return;
  try { await api(`/api/studio/frames/${sess.id}/delete`, { json: {} }); } catch (e) { return toast(e.message, "err"); }
  if (store.get("frPending", null)?.sid === sess.id) store.set("frPending", null);
  sess = null;
  toast("已移到待刪除", "ok");
  framesShow();
}

async function build() {
  if (!sess) return;
  stopPlay();
  const b = F("frBuild");
  b.disabled = true;
  setFrStatus("接回影片中…");
  try {
    const r = await api(`/api/studio/frames/${sess.id}/build`, { json: {} });
    sess.builds = [...(sess.builds || []), r.image.id];
    renderInfo();
    setFrStatus(`接好了：圖庫 #${r.image.id}`);
    toast(`接好了，存進圖庫（#${r.image.id}）`, "ok");
    F("frInfo").append(" ", el("button", { class: "akey sm", type: "button", onclick: () => openLightbox([r.image], 0) }, "看影片"),
      " ", el("button", { class: "akey sm", type: "button", title: "加進新版影音工作台（導演 → 影音工作台）", onclick: () => sendToEditor(r.image.id) }, "送到影音工作台"),
      " ", el("button", { class: "akey sm", type: "button", title: "放入舊剪輯台（FableCut）素材區", onclick: (ev) => importToLegacy(r.image.id, ev.currentTarget) }, "送到舊剪輯台"));
  } catch (e) {
    toast(e.message, "err");
    setFrStatus("接回失敗");
  } finally {
    b.disabled = false;
  }
}

const INSPECT_PREFS_KEY = "frInspectPrefs";
const blobUrls = { sheet: "", diff: "", graph: "" };
let hasAna = false;
let graphRange = null;

function setBlobImg(slot, imgId, wrapId, openId, blob) {
  if (blobUrls[slot]) URL.revokeObjectURL(blobUrls[slot]);
  blobUrls[slot] = blob ? URL.createObjectURL(blob) : "";
  const img = F(imgId), wrap = F(wrapId), open = F(openId);
  if (blobUrls[slot]) {
    img.src = blobUrls[slot];
    open.href = blobUrls[slot];
    wrap.hidden = false;
    open.hidden = false;
  } else {
    img.removeAttribute("src");
    open.removeAttribute("href");
    wrap.hidden = true;
    open.hidden = true;
  }
}

function saveInspectPrefs() {
  store.set(INSPECT_PREFS_KEY, {
    step: F("frSheetStep").value,
    cols: F("frSheetCols").value,
    h: F("frSheetH").value,
    diffH: F("frDiffH").value,
    graphW: F("frGraphW").value,
    cx: F("frCropX").value,
    cy: F("frCropY").value,
    cw: F("frCropW").value,
    ch: F("frCropH").value,
  });
}

function initInspect() {
  if (!F("frInspect")) return;
  const prefs = store.get(INSPECT_PREFS_KEY, null);
  if (prefs) {
    if (prefs.step) F("frSheetStep").value = prefs.step;
    if (prefs.cols) F("frSheetCols").value = prefs.cols;
    if (prefs.h) F("frSheetH").value = prefs.h;
    if (prefs.diffH) F("frDiffH").value = prefs.diffH;
    if (prefs.graphW) F("frGraphW").value = prefs.graphW;
    for (const [id, k] of [["frCropX", "cx"], ["frCropY", "cy"], ["frCropW", "cw"], ["frCropH", "ch"]]) {
      if (prefs[k] !== undefined) F(id).value = prefs[k];
    }
  }
  for (const id of ["frSheetStep", "frSheetCols", "frSheetH", "frDiffH", "frGraphW", "frCropX", "frCropY", "frCropW", "frCropH"]) {
    F(id).addEventListener("change", saveInspectPrefs);
  }
  F("frCropReset").onclick = () => {
    for (const id of ["frCropX", "frCropY", "frCropW", "frCropH"]) F(id).value = "";
    saveInspectPrefs();
  };
  F("frSheetFromCur").onclick = () => {
    if (!sess) return;
    const step = Math.max(1, parseInt(F("frSheetStep").value, 10) || 1);
    F("frSheetFrom").value = cur;
    F("frSheetTo").value = Math.min(sess.frames, cur + step * 15);
  };
  F("frDiffUseCur").onclick = () => {
    if (!sess) return;
    F("frDiffA").value = cur;
    F("frDiffB").value = "";
  };
  F("frSheetBtn").onclick = runSheet;
  F("frDiffBtn").onclick = runDiff;
  F("frAnaBtn").onclick = runAnalyze;
  F("frGraphImg").onclick = (e) => {
    if (!sess || !graphRange) return;
    const rect = e.currentTarget.getBoundingClientRect();
    if (rect.width <= 0) return;
    const frac = Math.max(0, Math.min(0.9999, (e.clientX - rect.left) / rect.width));
    const n = graphRange.from + Math.floor(frac * (graphRange.to - graphRange.from + 1));
    stopPlay();
    go(n);
  };
}

function resetInspect(has) {
  if (!F("frInspect")) return;
  $$("#frInspect button, #frInspect input").forEach((el) => (el.disabled = !has));
  setBlobImg("sheet", "frSheetImg", "frSheetWrap", "frSheetOpen", null);
  setBlobImg("diff", "frDiffImg", "frDiffWrap", "frDiffOpen", null);
  setBlobImg("graph", "frGraphImg", "frGraphWrap", "frGraphOpen", null);
  F("frSheetStatus").textContent = "";
  F("frDiffStatus").textContent = "";
  F("frAnaStatus").textContent = "";
  F("frAnaSummary").hidden = true;
  F("frAnaSummary").replaceChildren();
  hasAna = false;
  graphRange = null;
  if (has) {
    for (const id of ["frSheetFrom", "frSheetTo", "frDiffA", "frDiffB", "frGraphFrom", "frGraphTo"]) F(id).max = sess.frames;
    F("frSheetFrom").value = 1;
    F("frSheetTo").value = Math.min(48, sess.frames);
    F("frDiffA").value = 1;
    F("frDiffB").value = "";
    F("frGraphFrom").value = 1;
    F("frGraphTo").value = sess.frames;
  }
}

function cropParam() {
  const vals = ["frCropX", "frCropY", "frCropW", "frCropH"].map((id) => F(id).value.trim());
  if (vals.every((v) => !v)) return "";
  if (vals.some((v) => !v)) throw new Error("局部裁切需填滿 X、Y、寬、高，或按「全畫面」清空");
  const [x, y, w, h] = vals.map(Number);
  if (![x, y, w, h].every(Number.isFinite) || x < 0 || x > 1 || y < 0 || y > 1 || w <= 0 || h <= 0 || x + w > 1.0001 || y + h > 1.0001) {
    throw new Error("裁切比例需為 0～1，寬高大於 0，且 X＋寬、Y＋高不能超過 1");
  }
  return [x, y, w, h].join(",");
}

async function fetchBlobChecked(url) {
  const r = await fetch(url);
  if (!r.ok) {
    let msg = `HTTP ${r.status}`;
    try { const d = await r.json(); if (d.error) msg = d.error; } catch {}
    throw new Error(msg);
  }
  return r.blob();
}

function revTag() {
  return encodeURIComponent(JSON.stringify(sess?.rev || {}));
}

async function runSheet() {
  if (!sess) return;
  const btn = F("frSheetBtn");
  btn.disabled = true;
  F("frSheetStatus").textContent = "產生格表中…";
  try {
    const from = parseInt(F("frSheetFrom").value, 10) || 1;
    const to = Math.min(sess.frames, parseInt(F("frSheetTo").value, 10) || sess.frames);
    const step = Math.max(1, parseInt(F("frSheetStep").value, 10) || 1);
    const cols = Math.max(1, Math.min(12, parseInt(F("frSheetCols").value, 10) || 8));
    const h = Math.max(48, Math.min(1080, parseInt(F("frSheetH").value, 10) || 160));
    if (from < 1 || from > to) throw new Error(`範圍不對（共 ${sess.frames} 幀）`);
    const crop = cropParam();
    saveInspectPrefs();
    const q = new URLSearchParams({ from, to, step, cols, h, v: revTag() });
    if (crop) q.set("crop", crop);
    const count = Math.floor((to - from) / step) + 1;
    const blob = await fetchBlobChecked(`/api/studio/frames/${sess.id}/sheet?${q}`);
    setBlobImg("sheet", "frSheetImg", "frSheetWrap", "frSheetOpen", blob);
    F("frSheetStatus").textContent = `已產生第 ${from}～${to} 幀（間隔 ${step}、${cols} 欄、高 ${h}px` + (crop ? `、裁切 ${crop}` : "、全畫面") + (count > 100 ? "；超過上限，僅顯示前 100 格" : "") + "）";
  } catch (e) {
    F("frSheetStatus").textContent = e.message;
    toast(e.message, "err");
  } finally { btn.disabled = false; }
}

async function runDiff() {
  if (!sess) return;
  const btn = F("frDiffBtn");
  btn.disabled = true;
  F("frDiffStatus").textContent = "產生差異熱圖中…";
  try {
    const a = parseInt(F("frDiffA").value, 10);
    const bRaw = F("frDiffB").value.trim();
    const b = bRaw ? parseInt(bRaw, 10) : a + 1;
    const h = Math.max(120, Math.min(1080, parseInt(F("frDiffH").value, 10) || 480));
    if (!Number.isInteger(a) || a < 1 || a > sess.frames) throw new Error(`幀 A 需在 1～${sess.frames} 之間`);
    if (!Number.isInteger(b) || b < 1 || b > sess.frames) throw new Error(`幀 B 需在 1～${sess.frames} 之間`);
    const crop = cropParam();
    saveInspectPrefs();
    const q = new URLSearchParams({ a, b, h, v: revTag() });
    if (crop) q.set("crop", crop);
    const blob = await fetchBlobChecked(`/api/studio/frames/${sess.id}/diff?${q}`);
    setBlobImg("diff", "frDiffImg", "frDiffWrap", "frDiffOpen", blob);
    F("frDiffStatus").textContent = `已比對第 ${a} 幀與第 ${b} 幀（高 ${h}px` + (crop ? `、裁切 ${crop}` : "、全畫面") + "）";
  } catch (e) {
    F("frDiffStatus").textContent = e.message;
    toast(e.message, "err");
  } finally { btn.disabled = false; }
}

function jumpChips(items, labelOf, nOf) {
  const wrap = el("span", { class: "row gap wrap", style: "display:inline-flex;align-items:center" });
  for (const it of items.slice(0, 24)) {
    const n = nOf(it);
    wrap.append(el("button", { class: "akey sm", type: "button", onclick: () => { stopPlay(); go(n); } }, labelOf(it)));
  }
  if (items.length > 24) wrap.append(el("span", { class: "muted sm" }, `…另有 ${items.length - 24} 處`));
  return wrap;
}

async function runAnalyze() {
  if (!sess) return;
  const btn = F("frAnaBtn");
  btn.disabled = true;
  F("frAnaStatus").textContent = "分析變化量與音量中…";
  try {
    const from = Math.max(1, parseInt(F("frGraphFrom").value, 10) || 1);
    const toRaw = F("frGraphTo").value.trim();
    const to = Math.min(sess.frames, toRaw ? parseInt(toRaw, 10) : sess.frames);
    const w = Math.max(400, Math.min(6000, parseInt(F("frGraphW").value, 10) || 1200));
    if (from >= to) throw new Error(`範圍至少需 2 幀（目前 ${from}～${to}，共 ${sess.frames} 幀）`);
    saveInspectPrefs();
    const q = new URLSearchParams({ from, to, w, v: revTag() });
    const [ana, blob] = await Promise.all([
      api(`/api/studio/frames/${sess.id}/analyze?full=1`),
      fetchBlobChecked(`/api/studio/frames/${sess.id}/graph?${q}`),
    ]);
    hasAna = true;
    graphRange = { from, to };
    setBlobImg("graph", "frGraphImg", "frGraphWrap", "frGraphOpen", blob);
    const cuts = ana.cuts || [], jumps = ana.jumps || [], shots = ana.shots || [];
    const dups = ana.dups || {}, loud = ana.loud_db || [];
    const sum = F("frAnaSummary");
    sum.replaceChildren();
    let loudMin = Infinity, loudMax = -Infinity;
    for (const v of loud) { if (v < loudMin) loudMin = v; if (v > loudMax) loudMax = v; }
    const loudTxt = loud.length
      ? `音量範圍 ${loudMin.toFixed(1)}～${loudMax.toFixed(1)} dBFS（共 ${loud.length} 幀）`
      : "無音軌，僅顯示畫面變化";
    sum.append(el("div", { class: "muted sm" }, `共 ${ana.frames} 幀・中位變化 ${ana.median ?? 0}・${loudTxt}`));
    const gaps = (dups.common_gaps || []).map(([g, c]) => `間隔 ${g} 格（${c} 次）`).join("、");
    sum.append(el("div", { class: "sm" }, `重複幀：${dups.count || 0} 幀（${(((dups.ratio || 0) * 100)).toFixed(1)}%）${gaps ? "・常見" + gaps : ""}`));
    sum.append(el("div", { class: "row gap wrap sm" }, el("b", {}, `硬剪接（${cuts.length}）：`), cuts.length ? jumpChips(cuts, (c) => `#${c.n} (${c.src_t}s)`, (c) => c.n) : el("span", { class: "muted" }, "無")));
    sum.append(el("div", { class: "row gap wrap sm" }, el("b", {}, `小跳動（${jumps.length}）：`), jumps.length ? jumpChips(jumps, (j) => `#${j.n} (${j.src_t}s)`, (j) => j.n) : el("span", { class: "muted" }, "無")));
    sum.append(el("div", { class: "row gap wrap sm" }, el("b", {}, `鏡頭段落（${shots.length}）：`), shots.length ? jumpChips(shots, (s) => `${s.from}–${s.to} (${s.secs}s)`, (s) => s.from) : el("span", { class: "muted" }, "無")));
    sum.hidden = false;
    F("frAnaStatus").textContent = `已分析第 ${from}～${to} 幀（圖寬 ${w}px）`;
  } catch (e) {
    F("frAnaStatus").textContent = e.message;
    toast(e.message, "err");
  } finally { btn.disabled = false; }
}
