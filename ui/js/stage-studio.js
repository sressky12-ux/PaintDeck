import { $, el, store, toast } from "./util.js";

export function fitStudio(width, collapsed, sizes) {
  const available = Math.max(0, width - 20 - 320);
  const left = collapsed ? 0 : Math.min(Math.max(260, sizes.left || 290), 430, Math.max(260, available - 320));
  const right = Math.min(Math.max(320, sizes.right || Math.round(width * 285 / 1000)), 590,
    Math.max(320, available - (collapsed ? 34 : left)));
  return { left, right };
}

function initGrips(page) {
  const leftPane = $('[data-zone="left"]', page);
  const sizes = {};
  const saved = store.get("studioWidths", {});
  const grips = {};
  for (const side of ["left", "right"]) {
    if (Number.isFinite(saved?.[side])) sizes[side] = saved[side];
    const grip = grips[side] = $(`[data-split="${side}"]`, page);
    grip.classList.remove("off");
    grip.removeAttribute("aria-hidden");
    grip.setAttribute("role", "separator");
    grip.setAttribute("aria-orientation", "vertical");
    grip.title = (side === "left" ? "設定" : "創作") + "欄寬度 · 拖曳或方向鍵調整，按兩下重設";
    grip.setAttribute("aria-label", grip.title);
    const direction = side === "left" ? 1 : -1;
    let drag;
    const adjust = value => {
      sizes[side] = fitStudio(page.clientWidth, leftPane.classList.contains("collapsed"),
        { ...sizes, [side]: Math.max(1, value) })[side];
      layout();
    };
    const save = () => store.set("studioWidths", sizes);
    grip.onpointerdown = e => {
      if (e.button || !e.isPrimary) return;
      grip.setPointerCapture(e.pointerId);
      drag = { x: e.clientX, start: Number(grip.getAttribute("aria-valuenow")) };
      grip.classList.add("on");
    };
    grip.onpointermove = e => {
      if (drag && grip.hasPointerCapture(e.pointerId)) adjust(drag.start + direction * (e.clientX - drag.x));
    };
    grip.onlostpointercapture = () => { drag = null; grip.classList.remove("on"); save(); };
    grip.ondblclick = () => { delete sizes[side]; layout(); save(); };
    grip.onkeydown = e => {
      if (!["ArrowLeft", "ArrowRight", "Home", "End", "Enter"].includes(e.key)) return;
      e.preventDefault();
      if (e.key === "Enter") return grip.ondblclick();
      const delta = (e.key === "ArrowRight" ? 12 : -12) * direction;
      adjust(e.key === "Home" ? 1 : e.key === "End" ? 999 : Number(grip.getAttribute("aria-valuenow")) + delta);
      save();
    };
  }
  function layout() {
    if (!page.clientWidth) return;
    const collapsed = leftPane.classList.contains("collapsed");
    const fit = fitStudio(page.clientWidth, collapsed, sizes);
    for (const [side, grip] of Object.entries(grips)) {
      grip.hidden = !fit[side];
      grip.tabIndex = grip.hidden ? -1 : 0;
      grip.setAttribute("aria-valuenow", fit[side]);
      grip.setAttribute("aria-valuemin", side === "left" ? 260 : 320);
      grip.setAttribute("aria-valuemax", fitStudio(page.clientWidth, collapsed, { ...sizes, [side]: 999 })[side]);
      page.style.setProperty("--studio-" + side, fit[side] ? fit[side] + "px" : "var(--dock-l)");
    }
  }
  $("#studioReset").onclick = () => {
    delete sizes.left;
    delete sizes.right;
    store.set("studioWidths", {});
    layout();
    toast("已重設生成頁欄寬");
  };
  new ResizeObserver(layout).observe(page);
  new MutationObserver(layout).observe(leftPane, { attributes: true, attributeFilter: ["class"] });
  layout();
}

export function initStudio(page) {
  initGrips(page);
  const main = $(".dock-main", page);
  const strip = $("#strip"), controls = $(".stage-strip-controls");
  const label = strip.previousElementSibling;
  const taskCount = $("#stageTasksN");
  const film = el("div", { class: "studio-film" });
  main.append(film);
  const placeFilm = () => {
    const desktop = page.classList.contains("stage-split");
    if (desktop === (strip.parentElement === film)) return;
    label.hidden = desktop;
    $(desktop ? "#stageTabTasks" : "#stageTasksBtn").append(taskCount);
    if (desktop) film.append(strip, controls);
    else { label.after(strip); $("#genRow").after(controls); }
  };
  const focus = el("button", { type: "button", class: "akey sm", id: "studioFocus",
    title: "專注畫布 · Esc 返回", "aria-pressed": "false" }, "專注");
  $(".readout", main).append(focus);
  const animate = (node, frames, duration) => {
    if (!page.classList.contains("studio-quiet") && node.offsetWidth) node.animate(frames, { duration, easing: "cubic-bezier(.2,.8,.25,1)" });
  };
  const setFocus = on => {
    page.classList.toggle("studio-focus", on);
    animate($(".monitor", main), [{ opacity: .72, translate: "0 5px" }, { opacity: 1, translate: "none" }], 210);
    focus.textContent = on ? "返回" : "專注";
    focus.setAttribute("aria-pressed", String(on));
  };
  focus.onclick = () => setFocus(!page.classList.contains("studio-focus"));
  document.addEventListener("keydown", e => {
    if (e.key === "Escape" && !e.defaultPrevented && page.classList.contains("studio-focus")
        && !document.querySelector('dialog[open], .modal:not([hidden]), :popover-open')) setFocus(false);
  });
  new MutationObserver(() => {
    placeFilm();
    if (!page.matches(".on.stage-split") && page.classList.contains("studio-focus")) setFocus(false);
  }).observe(page, { attributes: true, attributeFilter: ["class"] });
  placeFilm();
  strip.addEventListener("wheel", e => {
    if (e.ctrlKey || e.shiftKey || e.deltaX || !e.deltaY || strip.parentElement !== film) return;
    const before = strip.scrollLeft;
    strip.scrollLeft += e.deltaY * (e.deltaMode === 1 ? 16 : 1);
    if (strip.scrollLeft !== before) e.preventDefault();
  }, { passive: false });

  const more = el("button", { type: "button", class: "akey sm", id: "studioTools",
    "aria-expanded": "false", "aria-controls": "studioToolRow" }, "詞工具 ▾");
  const tools = $("#promptBox .tools");
  tools.id = "studioToolRow";
  tools.before(more);
  more.onclick = () => {
    const open = more.getAttribute("aria-expanded") !== "true";
    more.setAttribute("aria-expanded", String(open));
    more.textContent = open ? "詞工具 ▴" : "詞工具 ▾";
  };
  const preview = el("button", { type: "button", class: "pzh-toggle", id: "studioPreview",
    "aria-pressed": "false", title: "顯示完整提示詞預覽" }, "預覽");
  tools.append(preview);
  preview.onclick = () => preview.setAttribute("aria-pressed", String(page.classList.toggle("studio-preview")));
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const quiet = $("#studioQuiet");
  quiet.checked = store.get("studioQuiet", false);
  const syncMotion = () => page.classList.toggle("studio-quiet", quiet.checked || reduced.matches);
  reduced.addEventListener("change", syncMotion);
  quiet.onchange = () => { store.set("studioQuiet", quiet.checked); syncMotion(); };
  syncMotion();
  $("#model").addEventListener("change", () => animate($("#modelWell"),
    [{ transform: "translateY(-4px)", opacity: .65 }, { transform: "translateY(1px)", offset: .7 }, { transform: "none" }], 260));
  $("#viewImg").addEventListener("load", e => animate(e.target, [{ opacity: .4 }, { opacity: 1 }], 200));
}
