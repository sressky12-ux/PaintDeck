import { initStudio } from "./stage-studio.js";
import * as queue from "./queue.js";
import { $, $$, el, modeName, debounce, galleryThumbUrl } from "./util.js";
import { setWide } from "./promptzh.js";

export function fmtSampler(steps, cfg, count) {
  return [steps === "" ? "" : `${steps} 步`, cfg === "" ? "" : `CFG ${cfg}`,
    count === "" ? "" : `×${count}`].filter(Boolean).join(" · ");
}

export function fmtCount(n) { return n > 0 ? String(n) : "—"; }

export function fmtModel(name, max = 18) {
  const base = name.split(/[\\/]/).pop().replace(/\.(safetensors|gguf|ckpt)$/i, "");
  const chars = Array.from(base);
  return chars.length > max ? chars.slice(0, max - 1).join("") + "…" : base;
}

// 生成頁沒在顯示（隨機頁借走提示詞卡）：左區看不到，ENGINE、尺寸膠囊才出現
const offGen = () => !$("#page-gen").classList.contains("on");

export function capsSpec() {
  return { host: $("#capRow"), chips: {
    source: { label: document.documentElement.classList.contains("style-a") ? "模型" : "ENGINE", visible: offGen, summary: () => fmtModel($("#model").selectedOptions[0]?.textContent.trim() || "—") },
    lora: { label: "LORA", summary: () => fmtCount($$("#loraStack .lora-item:not(.off)").length) },
    params: { label: "尺寸", visible: offGen, summary: () => {
      if (!$("#autoSizeRow").hidden && $("#autoSize").checked) return $("#sizeInfo").textContent;
      return $("#width").value && $("#height").value ? `${$("#width").value}×${$("#height").value}` : "—";
    } },
    sampler: { label: "取樣", summary: () => fmtSampler($("#steps").value, $("#cfg").value, $("#count").value) },
    extra: { label: "附加", summary: () => fmtCount($$("#addons details:not([hidden]) > summary input:checked").length) },
    layout: { label: "版面框", summary: () => fmtCount(Number($("#layCount").textContent)), visible: () => !$("#layBox").hidden },
    pe: { label: "AI 改寫", summary: () => ($("#peAuto")?.checked ? "自動開" : "") },
  } };
}

let dock;
export function refreshChips() {
  dock?.refreshCaps();
}

// 模式列換行或字級變動時，重新判定生成列是否適合固定在底部。
function watchViewer() {
  const page = $("#page-gen"), monitor = $(".monitor", page), viewer = $(".viewer", monitor);
  const bottom = $('[data-zone="bottom"]', page);
  const measure = () => {
    // 卡會被 dock 重建，每次重抓。矮卡改用單列橫向捲動，保留生成鍵。
    const compose = $("[data-id=compose] > .dock-body", page);
    compose?.classList.toggle("short", compose.clientHeight > 0 && compose.clientHeight < 340);
  };
  // 普通滑鼠也能捲動窄卡的兩列工具。到達端點後交回外層垂直捲動。
  for (const row of [$("#capRow"), $("#promptBox .tools")]) {
    row?.addEventListener("wheel", e => {
      if (e.ctrlKey || e.shiftKey || e.deltaX || !e.deltaY || e.defaultPrevented) return;
      if (row.scrollWidth <= row.clientWidth || getComputedStyle(row).overflowX !== "auto") return;
      const before = row.scrollLeft;
      row.scrollLeft += e.deltaY * (e.deltaMode === 1 ? 16 : 1);
      if (row.scrollLeft !== before) e.preventDefault();
    }, { passive: false });
  }
  const observer = new ResizeObserver(measure);
  for (const node of [monitor, viewer, bottom]) observer.observe(node);
  measure();
}

function initLayout(page, tasksBtn, api) {
  const viewport = matchMedia("(min-width: 901px)");

  const panes = { prompt: $('[data-zone="bottom"]', page), tasks: $('[data-zone="right"]', page) };
  const tabs = el("div", { class: "stage-side-tabs", role: "tablist", "aria-label": "右欄分頁", hidden: true },
    el("button", { type: "button", class: "akey sm", role: "tab", id: "stageTabPrompt", "aria-controls": "stagePanePrompt" }, "提示詞"),
    el("button", { type: "button", class: "akey sm", role: "tab", id: "stageTabTasks", "aria-controls": "stagePaneTasks" }, "任務匣"));
  const [promptTab, tasksTab] = tabs.children;
  const choices = { prompt: promptTab, tasks: tasksTab };
  for (const [name, tab] of Object.entries(choices)) panes[name].id = tab.getAttribute("aria-controls");
  page.prepend(tabs);

  let split = false, active = "prompt";
  function paintTasksBtn() {
    tasksBtn.setAttribute("aria-pressed", String(split ? active === "tasks" : api.zoneOpen("right")));
  }
  function select(name) {
    active = name;
    for (const [id, tab] of Object.entries(choices)) {
      const selected = id === name;
      tab.setAttribute("aria-selected", String(selected));
      tab.tabIndex = selected ? 0 : -1;
      panes[id].hidden = split && !selected && !(id === "prompt" && page.classList.contains("mx"));
    }
    paintTasksBtn();
  }
  promptTab.onclick = () => select("prompt");
  tasksTab.onclick = () => select("tasks");
  tabs.addEventListener("keydown", (e) => {
    if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(e.key)) return;
    e.preventDefault();
    const next = e.key === "Home" ? "prompt" : e.key === "End" ? "tasks" : active === "prompt" ? "tasks" : "prompt";
    select(next);
    choices[next].focus();
  });
  tasksBtn.onclick = () => {
    if (split) select(active === "prompt" ? "tasks" : "prompt");
    else { api.toggleZone("right"); paintTasksBtn(); }
  };
  addEventListener("resize", debounce(paintTasksBtn, 150));
  page.addEventListener("click", (e) => { if (e.target.closest(".dock-rail, .dock-btn")) paintTasksBtn(); });

  function apply() {
    split = viewport.matches;
    page.classList.toggle("stage-split", split);
    tabs.hidden = !split;
    tasksBtn.title = split ? "切換提示詞與任務匣" : "收起／打開任務欄";
    for (const [name, pane] of Object.entries(panes)) {
      if (split) {
        pane.setAttribute("role", "tabpanel");
        pane.setAttribute("aria-labelledby", choices[name].id);
      } else {
        pane.removeAttribute("role");
        pane.removeAttribute("aria-labelledby");
      }
    }
    select(active);
    syncComparison();
  }
  const roomy = matchMedia("(min-width: 1400px) and (min-height: 820px)");
  const syncComparison = () => setWide(split && roomy.matches && page.classList.contains("on"));
  roomy.addEventListener("change", syncComparison);
  new MutationObserver(syncComparison).observe(page, { attributes: true, attributeFilter: ["class"] });
  viewport.addEventListener("change", apply);
  apply();
}

export function init(api) {
  dock = api;
  queue.onJobs(renderTasks);
  initLayout($("#page-gen"), $("#stageTasksBtn"), api);
  initStudio($("#page-gen"));
  $("#stageJobs").onclick = (e) => {
    e.stopPropagation();
    if ($("#jobsDrawer").hidden) queue.toggle();
  };
  const assets = $("#genAssets"), assetButton = $("#stageAssets");
  const refresh = debounce(() => {
    refreshChips();
    const model = $("#model").selectedOptions[0]?.textContent.trim() || "—";
    const label = $("#stageStripModel");
    label.textContent = label.title = model;
    assetButton.setAttribute("aria-expanded", String(!!assets.querySelector('[aria-expanded="true"]')));
  }, 100);
  for (const content of $$("#page-gen .dock-grp, #stageModes")) {
    content.addEventListener("input", refresh);
    content.addEventListener("change", refresh);
  }
  const observer = new MutationObserver(refresh);
  for (const node of $$("#model, #sizeInfo, #sizeVfd, #loraStack, #advBox .knobs, #layCount, #peStatus, #genAssets")) {
    observer.observe(node, { childList: true, characterData: true, subtree: true });
  }
  observer.observe($("#layBox"), { attributes: true, attributeFilter: ["hidden"] });
  // 只在使用者選擇圖生圖時定位，還原草稿與背景切換不搶捲動位置。
  $("#modeSeg").addEventListener("click", e => {
    if (!e.target.closest('[data-mode="img2img"]')) return;
    const box = $("#refBox");
    if (innerWidth > 900 && !api.zoneOpen("left")) api.toggleZone("left", true);
    box.closest(".dock-panel.folded")?.querySelector(".dock-fold")?.click();
    requestAnimationFrame(() => {
      if (!box.hidden) box.scrollIntoView({ block:"nearest", inline:"nearest" });
    });
  });
  $("#stageAddRef").onclick = () => {
    const mode = $("#modeSeg button.on")?.dataset.mode;
    if (mode === "txt2img") $("#modeSeg button[data-mode='img2img']")?.click();
    ($("#refBox").hidden ? $("#initPick") : $("#refPick")).click();
  };
  assetButton.onclick = () => assets.querySelector(".adr-head button")?.click();
  const compose = $('[data-dock="compose"]');
  $("#promptZoom").onclick = (e) => {
    e.currentTarget.setAttribute("aria-pressed", String(compose.classList.toggle("expanded")));
  };
  const more = $("#viewMore"), menu = $("#viewMoreMenu");
  function setMenu(show) {
    menu.hidden = !show;
    more.setAttribute("aria-expanded", String(show));
  }
  more.onclick = () => {
    setMenu(menu.hidden);
    if (menu.hidden) more.focus();
    else menu.querySelector("[role=menuitem]:not([hidden])")?.focus();
  };
  menu.addEventListener("click", (e) => { if (e.target.closest("[data-act]")) setMenu(false); });
  document.addEventListener("pointerdown", (e) => {
    if (!menu.hidden && !menu.contains(e.target) && !more.contains(e.target)) setMenu(false);
  });
  document.addEventListener("keydown", (e) => {
    if (!menu.hidden && e.key === "Escape") { setMenu(false); more.focus(); }
  });
  if (document.documentElement.classList.contains("style-a")) $("#stageQueue").textContent = "佇列 · 0";
  refresh();
  watchViewer();
}

export function taskCards(jobs, max = 4) {
  const running = jobs.filter((j) => j.status === "running");
  const queued = jobs.filter((j) => j.status === "queued");
  const finished = jobs.filter((j) => j.status !== "running" && j.status !== "queued")
    .sort((a, b) => (b.finished || b.created || 0) - (a.finished || a.created || 0));
  return [...running, ...queued, ...finished].slice(0, max);
}

export function renderTasks(jobs) {
  const cards = taskCards(jobs).map((job) => {
    const s = job.summary || {};
    const running = job.status === "running";
    const thumb = job.images?.find((img) => !img.deleted);
    const card = el("article", { class: `job ${job.status}`, "data-job": job.id },
      el("div", { class: "job-head" },
        el("span", { class: `badge st-${job.status}` }, queue.STATUS[job.status] || job.status),
        el("span", { class: "muted sm" }, modeName[s.mode] || s.mode || ""),
        el("span", { class: "grow" }),
        running || job.status === "queued"
          ? queue.actionButton(job, "akey sm", running ? "停止" : "取消", () => queue.cancel(job))
          : ["error", "lost"].includes(job.status)
            ? queue.actionButton(job, "akey sm", "重試", () => queue.retry(job, false), job.error || "沿用原參數再跑一次")
            : null),
      el("div", { class: "job-prompt", title: s.prompt || "" }, s.idea || queue.promptLine(s.prompt)),
      thumb ? el("img", { class: "task-thumb", src: galleryThumbUrl(thumb.id), alt: "成品縮圖", loading: "lazy" }) : null,
      running ? el("div", { class: "job-prog" }, el("div", { class: "bar" }, el("div")), el("span", { class: "job-eta sm" })) : null);
    if (running) queue.paintProgress(card, job.id);
    return card;
  });
  const active = jobs.filter((j) => ["running", "queued"].includes(j.status)).length;
  $("#stageQueue").textContent = document.documentElement.classList.contains("style-a") ? `佇列 · ${active}` : `QUEUE · ${active}`;
  $("#stageTasksN").textContent = String(active);
  $("#stageTasksN").hidden = !active;
  $("#stageTasks").replaceChildren(...(cards.length ? cards : [el("p", { class: "muted sm" }, "目前沒有任務。")]));
}
