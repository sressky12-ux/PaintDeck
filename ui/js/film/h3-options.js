// ComfyUI · H3 的自由設定。選單一律讀那台 ComfyUI 現有的東西，裝了新取樣器或底模就會出現。
import { api } from "../util.js";
import { settings } from "./recipe.js";

const $ = (id) => document.getElementById(id);

export function mountH3Options({ shot, change, setSetup }) {
  let caps = null, loading = null;
  const set = (patch) => change(() => setSetup(shot(), "h3", { ...settings(shot()).h3, ...patch }));
  const number = (e) => (e.target.value === "" ? null : +e.target.value);
  $("h3Size").onchange = (e) => {
    // 自動靠到最近的 32 倍數；寫法不對就原樣交給檢查，讓錯誤訊息說明。
    const m = /^\s*(\d+)\s*[x×*]\s*(\d+)\s*$/i.exec(e.target.value);
    set({ size: m ? m.slice(1).map((n) => Math.max(128, Math.round(n / 32) * 32)).join("x") : e.target.value.trim() });
  };
  $("h3Scheduler").onchange = (e) => set({ scheduler: e.target.value.trim() || "simple" });
  $("h3Cfg").onchange = (e) => set({ cfg: number(e) ?? 1 });
  $("h3ShiftV").onchange = (e) => set({ shift_video: number(e) });
  $("h3ShiftA").onchange = (e) => set({ shift_audio: number(e) });
  $("h3Negative").onchange = (e) => set({ negative: e.target.value });
  $("h3Silent").onchange = (e) => change(() => setSetup(shot(), "silent", e.target.checked));
  $("h3Pick").onchange = (e) => change(() => setSetup(shot(), "h3Model", e.target.value));
  $("h3Count").onchange = e => set({ count: +e.target.value });
  $("h3Split").onchange = e => set({ split_encode: e.target.value });
  $("h3Chunks").onchange = e => set({ ff_chunks: +e.target.value });
  $("h3Text").onchange = e => set({ te: e.target.value });
  $("h3Reload").onclick = () => { caps = null; load(); };
  $("h3Nodes").onclick = () => {
    $("inspectRecipe").click();
    // 拍攝單要先讀後端才打得開，開好再幫忙按「組合節點」。
    const wait = new MutationObserver(() => { if ($("planDialog").open) { wait.disconnect(); $("graphLoad").click(); } });
    wait.observe($("planDialog"), { attributes: true, attributeFilter: ["open"] });
    setTimeout(() => wait.disconnect(), 15000);
  };
  $("h3NodesReset").onclick = () => set({ disable: [], overrides: [] });

  $("h3Held").onclick = () => {
    const { held, ...h } = settings(shot()).h3;
    if (held && confirm("套用作品附帶的節點調整？\n" + JSON.stringify(held, null, 1).slice(0, 1500)))
      change(() => setSetup(shot(), "h3", { ...h, disable: [...h.disable, ...held.disable], overrides: [...h.overrides, ...held.overrides] }));
  };

  const fill = (id, list) => $(id).replaceChildren(...(list || []).map((x) => new Option("", x)));
  function paintModels(picked) {
    const list = (caps?.models || []).filter((x) => typeof x === "string");
    $("h3Pick").replaceChildren(new Option("自動選擇", ""), ...list.map((x) => new Option(x, x)));
    if (picked && !list.includes(picked)) $("h3Pick").add(new Option(picked + (caps ? " · 這台沒有" : ""), picked));
    $("h3Pick").value = picked || "";
    const h = settings(shot()).h3;
    const encoders = [...new Set((caps?.choices?.text_encoders || []).filter(n => typeof n === "string"))];
    $("h3Text").replaceChildren(new Option("預設編碼器", ""), ...encoders.map(n => new Option(n, n)));
    if (h.te && !encoders.includes(h.te)) $("h3Text").add(new Option(h.te + (caps ? " · 這台沒有" : ""), h.te));
    $("h3Text").value = h.te || "";
    $("h3Count").value = h.count || 1;
    $("h3Split").value = h.split_encode || "";
    $("h3Chunks").value = h.ff_chunks || 0;
    $("h3Split").querySelector('[value="on"]').disabled = !caps?.split_encode;
    for (const opt of $("h3Chunks").options) opt.disabled = +opt.value > 1 && !caps?.chunk;
    $("h3MemoryNote").textContent = !caps ? "請連線 ComfyUI 後重新讀取本機節點。" : [
      caps.split_encode ? "兩段式會先釋放文字編碼器；參考影片或聲音時預設關閉。" : "補裝 SaveConditioning 與 ConditioningLoader 才能強制兩段式。",
      caps.chunk ? "" : "要切塊請補裝 KJNodes 的 MiniMaxChunkFeedForward。",
      h.count > 1 ? "多支會分開排隊，可分批取回成為候選版本。" : "",
    ].join("");
  }
  function load() {
    if (caps || loading) return;
    loading = api("/api/h3/info").then((r) => {
      if (!r.local?.online) return paintModels(settings(shot()).h3Model);
      caps = r.local;
      fill("h3Samplers", caps.choices?.samplers);
      fill("h3Schedulers", caps.choices?.schedulers);
      paintModels(settings(shot()).h3Model);
    }).catch(() => {}).finally(() => { loading = null; });
  }
  return { paint(cfg) {
    const h = cfg.h3, edits = h.disable.length + h.overrides.length;
    $("h3Size").value = h.size;
    $("h3Scheduler").value = h.scheduler;
    $("h3Cfg").value = h.cfg;
    $("h3ShiftV").value = h.shift_video ?? "";
    $("h3ShiftA").value = h.shift_audio ?? "";
    $("h3Negative").value = h.negative;
    $("h3Silent").checked = cfg.silent;
    $("genQuality").disabled = !!h.size;
    $("h3Nodes").textContent = "節點開關與數值 · " + (edits ? edits + " 項調整" : "未調整");
    $("h3NodesReset").hidden = !edits;
    $("h3Held").hidden = !h.held;
    if (h.held) $("h3Held").textContent = "作品附帶 " + (h.held.disable.length + h.held.overrides.length) + " 項節點調整，未套用 · 查看";
    paintModels(cfg.h3Model);
    load();
  } };
}
