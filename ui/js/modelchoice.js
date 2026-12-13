import { api, el } from "./util.js";
import { openChoices, valuesOf } from "./choice.js";

// API 頁、助手與雲端共用。抓取不儲存，也不以搜尋框的內容取代原本的名稱。
export function modelChoice({ prefix, url, key, profile, provider, source, clearDash=false }) {
  const by = suffix => document.getElementById(prefix+suffix);
  const input = by("Model"), trigger = by("Fetch"), refresh = by("Refresh");
  const note = by("ModelNote"), options = by("Models");
  let items = [], generation = 0, dialog = null, busy = false, edits = 0;
  const say = (text, state="")=>{
    note.textContent = text;
    note.dataset.state = state;
  };
  function render() {
    trigger.disabled = busy;
    trigger.setAttribute("aria-busy",String(busy));
    trigger.textContent = busy ? "抓取中…" : items.length ? "選擇模型（"+items.length+"）" : "抓模型清單";
    refresh.hidden = !items.length;
    refresh.disabled = busy;
  }
  function reset() {
    generation++;
    dialog?.close();
    dialog = null;
    busy = false;
    items = [];
    options.replaceChildren();
    render();
    say("抓取後自動開啟清單，選好再儲存。");
  }
  function choose() {
    dialog = openChoices(input, "選擇模型", items, {
      onPick: () => say("已填入模型名稱，按「儲存」套用。","ok")
    });
  }
  async function fetchList() {
    if (busy) return;
    const base = url.value.trim();
    if (!base) { say("請先填寫服務網址。","error"); url.focus(); return; }
    const ticket = ++generation, before = edits;
    const payload = {url:base};
    if (source) payload.source = source;
    if (profile) payload.id = profile();
    const typed = key.value.trim();
    if (typed) payload.key = clearDash && typed==="-" ? "" : typed;
    busy = true;
    render();
    say("正在向服務商查詢模型…");
    try {
      const m = await api("/api/llm/profile/models",{json:payload, timeout:40000});
      if (ticket!==generation) return;
      items = valuesOf(Array.isArray(m.models) ? m.models : []);
      options.replaceChildren(...items.map(value=>el("option",{value})));
      if (!items.length) {
        say("服務沒有回傳模型，可以直接輸入模型名稱。","error");
        return;
      }
      say("共 "+items.length+" 個模型，可搜尋名稱或手動輸入。","ok");
      // 使用者已離開、開始手填或開了其他視窗時，不突然搶走焦點。
      const here = [document.body, trigger, refresh].includes(document.activeElement);
      if (edits===before && here && trigger.getClientRects().length && !document.querySelector("dialog[open]") &&
          ![...document.querySelectorAll(".modal:not([hidden])")].some(m=>!m.contains(input))) {
        busy = false;
        render();
        trigger.focus({preventScroll:true});
        choose();
      }
    } catch(e) {
      if (ticket!==generation) return;
      const message = String(e.message || "查詢失敗").replace(/。可以直接自己打模型名稱$/, "");
      say(message + (items.length ? "。仍可選用上次清單。" : "。可重試或手動輸入。"), "error");
    } finally {
      if (ticket===generation) {busy=false;render();}
    }
  }
  trigger.onclick = () => items.length ? choose() : fetchList();
  refresh.onclick = fetchList;
  input.addEventListener("input",()=>{
    edits++;
    if (!busy) say("按「儲存」套用模型名稱。");
  });
  for (const field of [url,key]) field.addEventListener("input",reset);
  provider?.addEventListener("change",reset);
  reset();
  function saved() {
    generation++;
    busy = false;
    render();
    say(items.length ? "已儲存，可從清單重選或直接修改名稱。" : "已儲存，可隨時抓取模型清單。","ok");
  }
  return {reset, saved};
}
