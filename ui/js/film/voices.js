// 獨立聲音庫與文字轉語音（TTS）面板（後端 server\api_voice.rs）
// 可掛在「資產庫 → 角色」或「影音工作台 → 聲音庫」

const AUDIO_EXT_ACCEPT = "audio/*,.wav,.mp3,.flac,.ogg,.m4a,.aac,.opus";
const TTS_JSON_ACCEPT = ".json,.png,.webp,application/json,image/png,image/webp";

function ensureStyle() {
  if (typeof document === "undefined" || document.getElementById("pdVoicesStyle")) return;
  const s = document.createElement("style");
  s.id = "pdVoicesStyle";
  s.textContent = `
.pd-voices{display:grid;gap:10px;font-size:13px;min-width:0}
.pd-voices *{box-sizing:border-box}
.pd-voices-head{display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap}
.pd-voices-badge{display:inline-flex;align-items:center;gap:4px;padding:2px 8px;border-radius:999px;font-size:12px;border:1px solid var(--line,rgba(128,128,128,.35));opacity:.9}
.pd-voices-badge.ok{border-color:#2f9e66;color:#2f9e66}
.pd-voices-badge.warn{border-color:#c98a1c;color:#c98a1c}
.pd-voices-list{display:grid;gap:8px}
.pd-voice-item{display:grid;gap:6px;padding:8px 10px;border:1px solid var(--line,rgba(128,128,128,.28));border-radius:8px;background:var(--card,var(--key,rgba(128,128,128,.08)));min-width:0}
.pd-voice-meta{display:flex;align-items:center;justify-content:space-between;gap:6px;flex-wrap:wrap;min-width:0}
.pd-voice-name{font-weight:600;word-break:break-word}
.pd-voice-desc{font-size:12px;opacity:.8;word-break:break-word}
.pd-voice-actions{display:flex;align-items:center;gap:6px;flex-wrap:wrap}
.pd-voice-item audio{width:100%;max-width:360px;height:32px}
.pd-voices-sec{display:grid;gap:6px;padding:8px 10px;border:1px solid var(--line,rgba(128,128,128,.28));border-radius:8px;background:var(--card,var(--key,rgba(128,128,128,.05)));min-width:0}
.pd-voices-sec>summary{cursor:pointer;font-weight:600}
.pd-voices-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(160px,1fr));gap:6px}
.pd-voices-field{display:grid;gap:3px;min-width:0}
.pd-voices-field span{font-size:12px;opacity:.8}
.pd-voices-field input,.pd-voices-field textarea{width:100%;min-width:0;max-width:100%;font:inherit;padding:5px 7px;border-radius:6px;border:1px solid var(--line,rgba(128,128,128,.35));background:var(--bg,Canvas);color:var(--fg,CanvasText)}
.pd-voices-row{display:flex;align-items:center;gap:6px;flex-wrap:wrap}
.pd-voices-msg{font-size:12px;min-height:1em;word-break:break-word;opacity:.85}
.pd-voices-msg.err{color:#d14b4b;opacity:1}
.pd-voices-msg.ok{color:#2f9e66;opacity:1}
.pd-voices-btn{font:inherit;font-size:12px;padding:4px 10px;border-radius:6px;border:1px solid var(--line,rgba(128,128,128,.4));background:var(--key,rgba(128,128,128,.12));color:inherit;cursor:pointer}
.pd-voices-btn:hover:not(:disabled){filter:brightness(1.08)}
.pd-voices-btn:disabled{opacity:.5;cursor:not-allowed}
.pd-voices-btn.primary{border-color:#2f9e66;background:rgba(47,158,102,.16)}
.pd-voices-btn.danger{border-color:#d14b4b;color:#d14b4b}
@media(max-width:480px){.pd-voices-grid{grid-template-columns:1fr}.pd-voice-item audio{max-width:100%}}
`;
  document.head.append(s);
}

const mk = (tag, attrs = {}, ...kids) => {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === undefined || v === null || v === false) continue;
    if (k === "class") node.className = v;
    else if (k.startsWith("on") && typeof v === "function") node.addEventListener(k.slice(2), v);
    else if (v === true) node.setAttribute(k, "");
    else node.setAttribute(k, String(v));
  }
  for (const c of kids) if (c !== undefined && c !== null && c !== false) node.append(c);
  return node;
};

const defaultApi = async (url, opts = {}) => {
  const init = { method: opts.method || (opts.json !== undefined ? "POST" : "GET"), headers: {} };
  if (opts.json !== undefined) {
    init.headers["content-type"] = "application/json";
    init.body = JSON.stringify(opts.json);
  }
  const r = await fetch(url, init);
  const text = await r.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = null; }
  if (!r.ok) throw new Error(data?.error || data?.message || text || `HTTP ${r.status}`);
  return data;
};

const readAsBase64 = (file) => new Promise((resolve, reject) => {
  const fr = new FileReader();
  fr.onload = () => resolve(String(fr.result || "").split(",")[1] || "");
  fr.onerror = () => reject(new Error("讀不到這個檔案"));
  fr.readAsDataURL(file);
});

const sourceLabel = (src) => (src === "tts" ? "TTS 合成" : src === "upload" ? "上傳" : src || "聲音");

/**
 * 掛載聲音庫與 TTS 面板
 * @param {HTMLElement} container
 * @param {object} [opts]
 * @param {(voice: object) => Promise<void>|void} [opts.onPick] - 點「套用到…」時的回呼
 * @param {string} [opts.pickLabel]
 * @param {(url: string, opts?: object) => Promise<any>} [opts.apiFn]
 * @param {(msg: string, kind?: string) => void} [opts.notify]
 * @param {() => string} [opts.defaultDesc] - 預設帶入的聲音描述（例如角色卡的聲音欄）
 */
export function mountVoicesPanel(container, opts = {}) {
  if (!container) return null;
  ensureStyle();
  const request = opts.apiFn || defaultApi;
  const notify = opts.notify || (() => {});
  const pickLabel = opts.pickLabel || "套用聲音";
  let state = { voices: [], tts: { ready: false, why: "" } };
  let busy = false;
  let pickedFile = null;

  const badge = mk("span", { class: "pd-voices-badge" }, "讀取中…");
  const countEl = mk("span", { class: "pd-voice-desc" }, "");
  const refreshBtn = mk("button", { type: "button", class: "pd-voices-btn", onclick: () => load() }, "重新整理");
  const msgEl = mk("div", { class: "pd-voices-msg", role: "status" }, "");
  const listEl = mk("div", { class: "pd-voices-list" });

  const setMsg = (text, kind = "") => {
    msgEl.textContent = text || "";
    msgEl.className = "pd-voices-msg" + (kind ? ` ${kind}` : "");
    if (text && kind) notify(text, kind);
  };

  // --- 上傳聲音 ---
  const upName = mk("input", { type: "text", placeholder: "例：小克的聲音" });
  const upDesc = mk("input", { type: "text", placeholder: "選填：少女聲、偏低、語氣溫柔" });
  const upFile = mk("input", { type: "file", accept: AUDIO_EXT_ACCEPT, hidden: true });
  const upFileName = mk("span", { class: "pd-voice-desc" }, "尚未選檔");
  const upPickBtn = mk("button", { type: "button", class: "pd-voices-btn", onclick: () => upFile.click() }, "選擇音檔…");
  const upSaveBtn = mk("button", { type: "button", class: "pd-voices-btn primary", onclick: () => uploadVoice() }, "存進聲音庫");
  upFile.addEventListener("change", () => {
    pickedFile = upFile.files?.[0] || null;
    upFileName.textContent = pickedFile ? pickedFile.name : "尚未選檔";
    if (pickedFile && !upName.value.trim()) upName.value = pickedFile.name.replace(/\.[^.]+$/, "");
  });

  // --- TTS 工作流與合成 ---
  const ttsStatus = mk("div", { class: "pd-voice-desc" }, "");
  const ttsFile = mk("input", { type: "file", accept: TTS_JSON_ACCEPT, hidden: true });
  const ttsImportBtn = mk("button", { type: "button", class: "pd-voices-btn", onclick: () => ttsFile.click() }, "匯入 TTS 工作流…");
  const ttsRemoveBtn = mk("button", { type: "button", class: "pd-voices-btn danger", hidden: true, onclick: () => removeTtsWorkflow() }, "移除 TTS 工作流");
  ttsFile.addEventListener("change", async () => {
    const f = ttsFile.files?.[0];
    ttsFile.value = "";
    if (f) await importTtsWorkflow(f);
  });

  const ttsName = mk("input", { type: "text", placeholder: "例：小克_冷靜版" });
  const ttsDesc = mk("input", { type: "text", placeholder: "聲音描述（對應 {{voice}}）" });
  const ttsText = mk("textarea", { rows: "2", placeholder: "要念的試音句子（對應 {{text}}）" });
  const ttsGoBtn = mk("button", { type: "button", class: "pd-voices-btn primary", onclick: () => runTts() }, "合成並存進聲音庫");
  const ttsSynthBox = mk("div", { class: "pd-voices-grid", hidden: true },
    mk("label", { class: "pd-voices-field" }, mk("span", {}, "聲音名稱"), ttsName),
    mk("label", { class: "pd-voices-field" }, mk("span", {}, "聲音描述（{{voice}}）"), ttsDesc),
    mk("label", { class: "pd-voices-field", style: "grid-column:1/-1" }, mk("span", {}, "要念的句子（{{text}}）"), ttsText),
    mk("div", { class: "pd-voices-row", style: "grid-column:1/-1" }, ttsGoBtn),
  );
  const ttsSec = mk("details", { class: "pd-voices-sec" },
    mk("summary", {}, "文字轉語音（TTS）設定與合成"),
    ttsStatus,
    mk("div", { class: "pd-voice-desc" }, "請在 ComfyUI 匯出 API 格式 JSON：要念的文字欄位填 {{text}}，聲音描述欄位填 {{voice}}（選填），並包含存聲音節點（如 SaveAudio）。"),
    mk("div", { class: "pd-voices-row" }, ttsImportBtn, ttsRemoveBtn, ttsFile),
    ttsSynthBox,
  );

  const upSec = mk("details", { class: "pd-voices-sec" },
    mk("summary", {}, "上傳聲音到聲音庫"),
    mk("div", { class: "pd-voices-grid" },
      mk("label", { class: "pd-voices-field" }, mk("span", {}, "聲音名稱"), upName),
      mk("label", { class: "pd-voices-field" }, mk("span", {}, "聲音描述（選填）"), upDesc),
    ),
    mk("div", { class: "pd-voices-row" }, upPickBtn, upFileName, upSaveBtn, upFile),
  );

  const root = mk("div", { class: "pd-voices" },
    mk("div", { class: "pd-voices-head" },
      mk("div", { class: "pd-voices-row" }, mk("strong", {}, "聲音庫"), countEl, badge),
      refreshBtn,
    ),
    msgEl,
    listEl,
    upSec,
    ttsSec,
  );
  container.replaceChildren(root);

  const setBusy = (on) => {
    busy = on;
    for (const el of [refreshBtn, upPickBtn, upSaveBtn, ttsImportBtn, ttsRemoveBtn, ttsGoBtn]) el.disabled = on;
  };

  function paint() {
    const voices = Array.isArray(state.voices) ? state.voices : [];
    const tts = state.tts || { ready: false };
    countEl.textContent = `${voices.length} 段`;
    badge.textContent = tts.ready ? "TTS 已就緒" : "TTS 尚未設定";
    badge.className = "pd-voices-badge " + (tts.ready ? "ok" : "warn");

    if (tts.ready) {
      ttsStatus.textContent = tts.voice_field
        ? "TTS 工作流已就緒（偵測到 {{text}} 與 {{voice}}）。合成會送往本機 ComfyUI。"
        : "TTS 工作流已就緒（偵測到 {{text}}；未含 {{voice}} 欄，聲音描述僅作備註）。合成會送往本機 ComfyUI。";
      ttsDesc.disabled = !tts.voice_field;
      ttsRemoveBtn.hidden = false;
      ttsSynthBox.hidden = false;
      ttsImportBtn.textContent = "更換 TTS 工作流…";
    } else {
      ttsStatus.textContent = tts.why || "還沒接 TTS：請匯入 ComfyUI 的 TTS 工作流 JSON。";
      ttsRemoveBtn.hidden = true;
      ttsSynthBox.hidden = true;
      ttsImportBtn.textContent = "匯入 TTS 工作流…";
    }

    if (!voices.length) {
      listEl.replaceChildren(mk("div", { class: "pd-voice-desc" }, "聲音庫目前是空的。可上傳 5～30 秒的說話樣本，或匯入 TTS 工作流後合成。"));
      return;
    }

    listEl.replaceChildren(...voices.map((v) => {
      const url = `/api/voices/${encodeURIComponent(v.id)}/file`;
      const actions = mk("div", { class: "pd-voice-actions" },
        opts.onPick ? mk("button", {
          type: "button",
          class: "pd-voices-btn primary",
          onclick: () => pickVoice(v),
        }, pickLabel) : null,
        mk("button", {
          type: "button",
          class: "pd-voices-btn",
          onclick: async () => {
            if (busy) return;
            const desc = v.desc || v.name || "";
            try { await navigator.clipboard.writeText(desc); setMsg(`已複製描述：${desc}`, "ok"); }
            catch { setMsg(`描述：${desc}`); }
          },
        }, "複製描述"),
        mk("a", { class: "pd-voices-btn", href: url, download: v.file || `${v.name || v.id}.wav`, style: "text-decoration:none" }, "下載"),
        mk("button", {
          type: "button",
          class: "pd-voices-btn danger",
          onclick: () => deleteVoice(v),
        }, "移到待刪除"),
      );
      return mk("div", { class: "pd-voice-item", "data-voice-id": v.id },
        mk("div", { class: "pd-voice-meta" },
          mk("span", { class: "pd-voice-name" }, v.name || v.id),
          mk("span", { class: "pd-voices-badge" }, sourceLabel(v.source)),
        ),
        v.desc ? mk("div", { class: "pd-voice-desc" }, v.desc) : null,
        mk("audio", { src: url, controls: true, preload: "none" }),
        actions,
      );
    }));
  }

  async function load() {
    if (busy) return;
    setBusy(true);
    try {
      const data = await request("/api/voices");
      state = { voices: data?.voices || [], tts: data?.tts || { ready: false } };
      if (opts.defaultDesc && !upDesc.value.trim()) upDesc.value = opts.defaultDesc() || "";
      if (opts.defaultDesc && !ttsDesc.value.trim()) ttsDesc.value = opts.defaultDesc() || "";
      paint();
    } catch (e) {
      setMsg("讀不到聲音庫：" + e.message, "err");
      badge.textContent = "讀取失敗";
      badge.className = "pd-voices-badge warn";
    } finally {
      setBusy(false);
    }
  }

  async function uploadVoice() {
    if (busy) return;
    const name = upName.value.trim();
    if (!name) { upName.focus(); return setMsg("請填聲音名稱", "err"); }
    if (!pickedFile) return setMsg("請先選擇音檔（wav / mp3 / flac / ogg / m4a / aac / opus）", "err");
    setBusy(true);
    setMsg("上傳到聲音庫…");
    try {
      const data_b64 = await readAsBase64(pickedFile);
      await request("/api/voices", { json: { name, desc: upDesc.value.trim(), file_name: pickedFile.name, data_b64 } });
      upName.value = "";
      upFile.value = "";
      pickedFile = null;
      upFileName.textContent = "尚未選檔";
      setMsg(`已存進聲音庫：${name}`, "ok");
      busy = false;
      await load();
    } catch (e) {
      setMsg("上傳失敗：" + e.message, "err");
      setBusy(false);
    }
  }

  async function importTtsWorkflow(file) {
    if (busy) return;
    setBusy(true);
    setMsg("檢查並匯入 TTS 工作流…");
    try {
      const data_b64 = await readAsBase64(file);
      await request("/api/voices/tts_workflow", { json: { file_name: file.name, data_b64 } });
      setMsg(`已匯入 TTS 工作流：${file.name}`, "ok");
      busy = false;
      await load();
    } catch (e) {
      setMsg("匯入 TTS 工作流失敗：" + e.message, "err");
      setBusy(false);
    }
  }

  async function removeTtsWorkflow() {
    if (busy) return;
    if (!confirm("移除目前的 TTS 工作流設定？\n已經存進聲音庫的音檔不會受影響。")) return;
    setBusy(true);
    try {
      await request("/api/voices/tts_workflow", { json: { workflow: null } });
      setMsg("已移除 TTS 工作流", "ok");
      busy = false;
      await load();
    } catch (e) {
      setMsg("移除失敗：" + e.message, "err");
      setBusy(false);
    }
  }

  async function runTts() {
    if (busy) return;
    const name = ttsName.value.trim();
    const text = ttsText.value.trim();
    const desc = ttsDesc.value.trim();
    if (!name || !text) return setMsg("請填聲音名稱與要念的句子", "err");
    if (!confirm(`送往本機 ComfyUI 合成「${name}」並存進聲音庫？`)) return;
    setBusy(true);
    setMsg("本機 ComfyUI 合成中…");
    try {
      const saved = await request("/api/voices/tts", { json: { name, desc, text } });
      ttsName.value = "";
      setMsg(`合成完成並已存進聲音庫：${saved?.name || name}`, "ok");
      busy = false;
      await load();
    } catch (e) {
      setMsg("合成失敗：" + e.message, "err");
      setBusy(false);
    }
  }

  async function deleteVoice(v) {
    if (busy) return;
    if (!confirm(`把聲音「${v.name || v.id}」移到待刪除？\n檔案會搬到資料夾的 待刪除\\聲音庫，不會真的刪掉。`)) return;
    setBusy(true);
    try {
      await request(`/api/voices/${encodeURIComponent(v.id)}`, { method: "DELETE" });
      setMsg(`已移到待刪除：${v.name || v.id}`, "ok");
      busy = false;
      await load();
    } catch (e) {
      setMsg("移到待刪除失敗：" + e.message, "err");
      setBusy(false);
    }
  }

  async function pickVoice(v) {
    if (busy || !opts.onPick) return;
    setBusy(true);
    try {
      await opts.onPick(v);
      setMsg(`已套用聲音：${v.name || v.id}`, "ok");
    } catch (e) {
      setMsg("套用聲音失敗：" + e.message, "err");
    } finally {
      setBusy(false);
    }
  }

  load();
  return { refresh: load, getState: () => state };
}
