import { api, el } from "../util.js";
import { createSheet } from "./script-sheet.js";
import { createRuns } from "./script-runs.js";

export function openScriptDesk({ project, focusIndex, tab }) {
  const modal = el("dialog", { class: "script-desk", "aria-label": "拍攝稿" });
  const status = el("div", { class: "sd-note", role: "status" });
  const page = el("div", { class: "sd-page" });
  const bar = el("div", { class: "sd-row" });
  const say = (s) => { status.textContent = s; };
  let busy = false;
  const run = async (fn) => {
    if (busy || !modal.open) return;
    busy = true;
    page.inert = bar.inert = true;
    say("處理中…");
    try {
      await fn();
      if (status.textContent === "處理中…") say("");
    } catch (e) {
      say(e.message);
    } finally {
      busy = false;
      page.inert = bar.inert = false;
    }
  };
  function button(label, fn, opts = {}) {
    return el("button", { type: "button", ...opts, onclick: () => run(fn) }, label);
  }
  function select(label, pairs, value, update) {
    const input = el("select", { "aria-label": label, onchange: () => update(input.value) },
      ...pairs.map(([v, text]) => new Option(text, v)));
    input.value = value;
    return el("label", {}, label, input);
  }
  function check(label, checked, update, disabled = false) {
    return el("label", { class: "sd-check" }, el("input", { type: "checkbox", checked, disabled,
      onchange: (e) => update(e.target.checked) }), label);
  }
  const row = (...children) => el("div", { class: "sd-row" }, ...children.filter(Boolean));
  const note = (...children) => el("div", { class: "sd-note" }, ...children);
  const details = (label, ...children) => el("details", {}, el("summary", {}, label), ...children);
  const post = (path, json) => api("/api/" + path, { json });
  const optional = path => api("/api/" + path).catch(() => null);
  const opts = { page, modal, project, focusIndex, button, check, select, row, note, details, post, optional, say, run };
  const runs = createRuns(opts);
  const sheet = createSheet(opts);
  const edit = button("拍攝單", () => open("sheet"));
  const library = button("續拍與選版", () => open("runs"));
  async function open(mode, source) {
    tab = mode;
    runs.stopPolling();
    edit.setAttribute("aria-pressed", tab === "sheet");
    library.setAttribute("aria-pressed", tab === "runs");
    page.replaceChildren();
    page.scrollTop = 0;
    if (tab === "sheet") await sheet.show(source);
    else await runs.show(source);
  }
  opts.open = open;
  bar.append(edit, library, el("span", { class: "space" }), button("關閉", () => modal.close()));
  modal.append(bar, status, page);
  modal.addEventListener("cancel", e => { if (busy) e.preventDefault(); });
  modal.addEventListener("close", () => { runs.stopPolling(); modal.remove(); }, { once: true });
  document.body.append(modal);
  modal.showModal();
  run(() => open(tab));
}
