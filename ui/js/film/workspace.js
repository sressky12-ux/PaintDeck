import { duration } from "./tracks.js";
import { mentionNames, roles, resolveMentions, enabledRefs } from "./continuity.js";
const $ = (k) => document.getElementById(k);
const button = (label, fn) => {
  const b = document.createElement("button");
  b.textContent = label;
  b.onclick = fn;
  return b;
};
function panels() {
  const root = document.body,
    storage = "paintdeck.film.panels.1";
  let prefs = {};
  try {
    prefs = JSON.parse(localStorage.getItem(storage)) || {};
  } catch {}
  function apply() {
    for (const [axis, v] of Object.entries({ left: 216, right: 324, bottom: 0 })) {
      const px = prefs[axis];
      root.style.setProperty("--" + axis, Number.isFinite(px) && px > 0 ? px + "px" : v ? v + "px" : "");
    }
  }
  function save() {
    try {
      localStorage.setItem(storage, JSON.stringify(prefs));
    } catch {}
  }
  apply();
  $("resetPanels").onclick = () => {
    prefs = {};
    apply();
    save();
  };
  for (const [handle, axis, area, sign, min, max] of [
    ["gripLeft", "left", "bin", 1, 145, 420],
    ["gripRight", "right", "inspector", -1, 245, 560],
    ["gripBottom", "bottom", "timeline", -1, 124, 600],
  ]) {
    const el = $(handle),
      vertical = axis === "bottom";
    const size = () => (vertical ? $(area).offsetHeight : $(area).offsetWidth);
    const pos = (e) => (vertical ? e.clientY : e.clientX);
    const adjust = (n) => {
      prefs[axis] = Math.min(max, Math.max(min, n));
      apply();
    };
    el.onpointerdown = (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      el.setPointerCapture(e.pointerId);
      const start = size(),
        p = pos(e);
      el.onpointermove = (m) => adjust(start + (pos(m) - p) * sign);
      el.onlostpointercapture = () => {
        el.onpointermove = null;
        save();
      };
    };
    el.ondblclick = () => {
      delete prefs[axis];
      apply();
      save();
    };
    el.onkeydown = (e) => {
      if (!(vertical ? ["ArrowUp", "ArrowDown"] : ["ArrowLeft", "ArrowRight"]).includes(e.key)) return;
      e.preventDefault();
      e.stopPropagation();
      adjust(size() + sign * (["ArrowLeft", "ArrowUp"].includes(e.key) ? -12 : 12));
      save();
    };
  }
  const embedded = parent !== window;
  function focus(on) {
    if (embedded) {
      const frame = window.frameElement;
      if (!frame) return;
      if (on) frame.setAttribute("data-immersive", "");
      else frame.removeAttribute("data-immersive");
    }
    root.classList.toggle("immersive", on);
    $("focusDesk").textContent = on ? "退出沉浸" : "沉浸";
    $("focusDesk").setAttribute("aria-pressed", String(on));
  }
  if (embedded) focus(false);
  $("focusDesk").onclick = () => focus(!root.classList.contains("immersive"));
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !document.querySelector("dialog[open],:popover-open")) focus(false);
  });
  window.addEventListener("pagehide", () => focus(false));
  for (const menu of document.querySelectorAll("[popover]:not(#fileMenu)")) {
    const trigger = document.querySelector('[popovertarget="' + menu.id + '"]');
    menu.ontoggle = () => {
      if (!menu.matches(":popover-open")) return;
      const r = trigger.getBoundingClientRect();
      menu.style.left = Math.max(4, Math.min(innerWidth - menu.offsetWidth - 6, r.left)) + "px";
      menu.style.top = Math.max(4, Math.min(innerHeight - menu.offsetHeight - 6, r.bottom + 5)) + "px";
    };
    menu.onclick = (e) => {
      if (e.target.closest("button") && menu.matches(":popover-open")) menu.hidePopover();
    };
  }
}
export function workspace({ project, shot, current, stop, videos, change, flushPrompt, adopt, notify, time }) {
  panels();
  const dock = promptDock(shot, stop);
  let history = false,
    activeMode = "",
    keys = "",
    pairFrame = 0;
  const active = () => shot().assets || [];
  function setTab(h) {
    history = h;
    $("historyList").hidden = !h;
    for (const k of ["binTitle", "shelf", "story"]) $(k).hidden = h;
    $("historyTab").classList.toggle("on", h);
    if (!h) $("historyList").replaceChildren();
  }
  for (const k of ["layout", "assetsTab"])
    $(k).addEventListener(
      "click",
      () => {
        setTab(false);
        keys = "";
      },
      { capture: true },
    );
  $("historyTab").onclick = () => {
    stop();
    setTab(true);
    keys = "";
    takes();
  };
  function use(a) {
    if (!active().includes(a)) return;
    if (a.id !== shot().asset) change(() => adopt(project(), shot(), a));
  }
  function takes() {
    const s = shot(),
      list = active(),
      key = JSON.stringify([project().id, s.id, history, s.asset, list.map((a) => [a.id, a.favorite])]);
    $("assetsTab").classList.toggle("on", !history && !document.body.classList.contains("board"));
    $("layout").classList.toggle("on", !history && document.body.classList.contains("board"));
    if (keys === key) return;
    keys = key;
    $("compare").disabled = list.length < 2;
    $("compare").title = list.length < 2 ? "匯入或生成第二版後即可比較" : "並排同步比較";
    $("takeRow").replaceChildren();
    $("historyList").replaceChildren();
    if (!list.length) {
      $("takeRow").textContent = "尚未拍攝";
      $("historyList").textContent = "選取鏡頭後，生成或匯入候選影片。";
    }
    list.forEach((a, i) => {
      const picked = a.id === s.asset,
        label = "V" + String(i + 1).padStart(2, "0"),
        url = videos.get(a.id);
      const tag = button((a.favorite ? "★ " : "") + label, () => use(a));
      tag.title = a.name + " · " + a.length + " 格";
      tag.classList.toggle("on", picked);
      $("takeRow").append(tag);
      if (!history) return;
      const card = document.createElement("div"),
        v = document.createElement("video"),
        line = document.createElement("div");
      card.className = "takeCard";
      line.className = "row";
      v.muted = true;
      v.loop = true;
      v.playsInline = true;
      v.preload = "metadata";
      if (url) v.src = url;
      v.onloadedmetadata = () => {
        v.currentTime = Math.min(0.5, v.duration / 3);
      };
      card.onpointerenter = () => v.play().catch(() => {});
      card.onpointerleave = () => v.pause();
      const star = button(a.favorite ? "★" : "☆", () => change(() => (a.favorite = !a.favorite)));
      star.title = "收藏此版";
      star.setAttribute("aria-pressed", String(!!a.favorite));
      card.draggable = true;
      card.title = "拖到影片軌或音訊軌";
      card.ondragstart = (e) => {
        e.dataTransfer.setData("application/x-paintdeck-take", a.id);
        e.dataTransfer.effectAllowed = "copy";
      };
      const pick = button(picked ? "已採用" : "採用", () => use(a));
      pick.disabled = picked;
      const name = document.createElement("span");
      name.textContent = a.name;
      name.title = a.name;
      line.append(label, star, pick);
      card.append(v, line, name);
      $("historyList").append(card);
    });
  }
  const writer = $("writer"),
    txt = $("longText");
  $("widePrompt").onclick = () => {
    stop();
    flushPrompt();
    const s = shot();
    txt.value = s.prompt;
    $("writerName").textContent = s.title;
    const update = () => {
      $("letterCount").textContent = Array.from(txt.value).length + " 字元";
      try {
        resolveMentions(txt.value, s, enabledRefs(s));
        $("writerStatus").textContent = "使用 @人物、@場景、@道具 指向本鏡啟用的參考圖。Ctrl + Enter 套用。";
      } catch (e) {
        $("writerStatus").textContent = e.message;
      }
    };
    $("mentionBar").replaceChildren(
      ...Object.entries(mentionNames(s)).map(([k, label]) => {
        const b = button(label, () => {
          txt.setRangeText(label, txt.selectionStart, txt.selectionEnd, "end");
          txt.focus();
          update();
        });
        b.disabled = !s[k] || !!s[k + "Off"];
        b.title = b.disabled ? "請先加入並啟用" + roles[k] : roles[k];
        return b;
      }),
    );
    txt.oninput = update;
    update();
    $("saveText").onclick = () => {
      if (shot() !== s) {
        $("writerStatus").textContent = "鏡頭已切換，請複製草稿再關閉";
        return;
      }
      if (s.prompt !== txt.value) change(() => (s.prompt = txt.value));
      writer.close();
    };
    txt.onkeydown = (e) => {
      if (!e.isComposing && e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
        e.preventDefault();
        $("saveText").click();
      }
    };
    writer.showModal();
    txt.focus();
  };
  $("cancelText").onclick = () => writer.close();
  for (const id of ["dockGuide", "writerGuide"]) {
    $(id).onclick = async () => {
      stop();
      const owner = shot(), editing = writer.open;
      try {
        const { openGuide } = await import("./guide.js");
        if (owner !== shot() || editing !== writer.open || $("filmGuide").open) return;
        openGuide(owner, editing ? txt.value : $("prompt").value, text => {
          if (owner !== shot() || editing !== writer.open) return notify("鏡頭已變更，請重新開啟指南");
          if (!editing) $("widePrompt").click();
          txt.value = text;
          txt.dispatchEvent(new Event("input"));
          txt.focus();
          txt.setSelectionRange(0, 0);
          txt.scrollTop = 0;
        });
      } catch (error) {
        notify("無法開啟寫作指南：" + error.message);
      }
    };
  }
  const compare = $("compareDialog"),
    slider = $("pairSeek");
  const players = () => [...$("pair").querySelectorAll("video")];
  function pause() {
    cancelAnimationFrame(pairFrame);
    pairFrame = 0;
    players().forEach((v) => v.pause());
    $("syncPlay").textContent = "同步播放";
  }
  function align(n) {
    const frame = Math.min(+slider.max, Math.max(0, n));
    slider.value = frame;
    $("pairTime").textContent = frame + " / " + slider.max + " 格";
    for (const v of players()) v.currentTime = (frame + 0.5) / 24;
  }
  function drawPair() {
    pause();
    const options = [...$("pair").querySelectorAll("select")];
    const selected = options.map((o) => active().find((a) => a.id === o.value));
    slider.max = Math.min(...selected.map((a) => a.length)) - 1;
    players().forEach((v, i) => {
      v.src = videos.get(selected[i].id);
      v.onloadedmetadata = () => (v.currentTime = (+slider.value + 0.5) / 24);
    });
    align(+slider.value);
  }
  $("compare").onclick = () => {
    stop();
    slider.value = 0;
    const list = active(),
      chosen = list.find((a) => a.id === shot().asset) || list[0];
    $("pair").replaceChildren(
      ...[chosen, list.find((a) => a !== chosen)].map((a, i) => {
        const col = document.createElement("div"),
          select = document.createElement("select"),
          v = document.createElement("video");
        select.setAttribute("aria-label", i ? "右側版本" : "左側版本");
        list.forEach((x, j) => select.add(new Option("V" + (j + 1) + " · " + x.name, x.id)));
        select.value = a.id;
        select.onchange = drawPair;
        v.muted = true;
        v.playsInline = true;
        col.append(
          select,
          v,
          button("採用此版", () => {
            compare.close();
            use(list.find((x) => x.id === select.value));
          }),
        );
        return col;
      }),
    );
    compare.showModal();
    drawPair();
  };
  $("closeCompare").onclick = () => compare.close();
  compare.onclose = () => {
    pause();
    $("pair").replaceChildren();
  };
  slider.oninput = () => {
    pause();
    align(+slider.value);
  };
  $("syncPlay").onclick = async () => {
    if (pairFrame) return pause();
    if (+slider.value >= +slider.max) align(0);
    const [a, b] = players();
    try {
      await Promise.all([a.play(), b.play()]);
    } catch {
      pause();
      notify("比較影片無法播放");
      return;
    }
    function tick() {
      if (!compare.open || a.ended || b.ended || a.currentTime * 24 >= +slider.max) {
        pause();
        align(+slider.max);
        return;
      }
      if (Math.abs(b.currentTime - a.currentTime) > 0.065) b.currentTime = a.currentTime;
      slider.value = Math.floor(a.currentTime * 24);
      $("pairTime").textContent = slider.value + " / " + slider.max + " 格";
      pairFrame = requestAnimationFrame(tick);
    }
    $("syncPlay").textContent = "暫停";
    tick();
  };
  const host = $("trackView");
  function viewport() {
    const span = $("viewPort");
    if (!project() || !host.clientWidth) {
      span.hidden = true;
      return;
    }
    const width = (duration(project()) * Number($("trackZoom").value)) / 24;
    const visible = host.clientWidth - 184;
    span.hidden = width <= visible;
    span.style.left = Math.min(100, (host.scrollLeft * 100) / width) + "%";
    span.style.width = Math.max(0, (Math.min(width - host.scrollLeft, visible) * 100) / width) + "%";
  }
  host.addEventListener("scroll", viewport);
  new ResizeObserver(viewport).observe(host);
  $("trackZoom").addEventListener("input", () => requestAnimationFrame(viewport));
  $("seek").addEventListener("input", () => {
    if (host.clientWidth > 184)
      host.scrollLeft = Math.max(
        0,
        (+$("seek").value * Number($("trackZoom").value)) / 24 - (host.clientWidth - 184) / 2,
      );
  });
  function position(playing) {
    dock.playback(playing);
    $("overview").style.setProperty("--cursor", (100 * time()) / Math.max(1, duration(project()) - 1) + "%");
  }
  function overview() {
    if (!project()) return;
    const p = project(),
      canvas = $("overviewMap"),
      w = (canvas.width = 2000),
      h = (canvas.height = 40),
      g = canvas.getContext("2d"),
      k = w / duration(p);
    let x = 0;
    for (const c of p.clips) {
      const width = (c.out - c.in) * k;
      g.fillStyle = c === current() ? "#eba057" : "#537da2";
      g.fillRect(x, 4, Math.max(1, width - 3), 16);
      x += width;
    }
    for (const t of p.tracks || [])
      for (const c of t.clips) {
        g.fillStyle = t.kind === "audio" ? "#4eac98" : "#8b81bc";
        g.fillRect(c.start * k, t.kind === "audio" ? 31 : 22, c.frames * k, 7);
      }
  }
  new ResizeObserver(overview).observe($("overview"));
  function render(mode) {
    document.body.dataset.mode = mode;
    dock.render(mode);
    for (const k of ["direct", "edit", "fx", "color", "mix"]) {
      $(k).classList.toggle("on", mode === k);
      $(k).setAttribute("aria-pressed", String(k === mode));
    }
    if (mode !== activeMode) {
      $("inspector").scrollTop = 0;
      if (mode === "color") $("gradeFields").open = true;
      activeMode = mode;
    }
    takes();
    overview();
    viewport();
  }
  return { render, position };
}

const nodeName = (x) => (typeof x === "string" ? x : x.class + (x.title ? " · " + x.title : ""));
function nodeEdits(host, edit, apply) {
  for (const [kind, label] of [["disable", "已停用 "], ["overrides", "已改值 "]])
    edit[kind].forEach((x, i) => {
      const extra = kind === "overrides" ? "（" + Object.entries(x.inputs).map((p) => p.join("＝")).join("、") + "）" : "";
      host.append(button("↺ " + label + nodeName(x) + extra, () => apply({ [kind]: edit[kind].filter((_, n) => n !== i) }, true)));
    });
}
function nodeFields(card, node, info, edit, apply) {
  const same = (x) => x.class === node.class_type && (x.title || "") === (info.title || "");
  const ref = { class: node.class_type, ...(info.title ? { title: info.title } : {}) };
  if (info.can_disable) card.append(button("停用這個節點", () => apply({ disable: [...edit.disable, ref] })));
  for (const [name, value] of Object.entries(node.inputs)) {
    if (value === null || typeof value === "object") continue;
    const label = document.createElement("label"), box = document.createElement("input");
    if (typeof value === "boolean") Object.assign(box, { type: "checkbox", checked: value });
    else Object.assign(box, { type: typeof value === "number" ? "number" : "text", step: "any", value });
    label.append(name, box);
    box.onchange = () => {
      const next = box.type === "checkbox" ? box.checked : box.type === "number" ? Number(box.value) : box.value;
      const old = edit.overrides.find(same);
      apply({ overrides: [...edit.overrides.filter((x) => !same(x)), { ...ref, inputs: { ...old?.inputs, [name]: next } }] });
    };
    card.append(label);
  }
}
export function graphPanel(data, api, edit) {
  const trigger = $("graphLoad"),
    host = $("graphResult");
  let q = data.request, prepare = edit?.prepare;
  const group = q.h3_mode === "board",
    temporary = !!data.context || q.items?.some((x) => x.name === "上一鏡可見尾格");
  host.replaceChildren();
  trigger.hidden = !group;
  trigger.disabled = temporary && !prepare;
  $("rawRecipe").open = !group || temporary;
  if (!group) host.textContent = "Tela 直接執行本機拍攝單，不經 ComfyUI。";
  else if (temporary && !prepare) host.textContent = "上一鏡的接續畫面會在開拍時擷取。此處檔名為示意，取回後可依紀錄重建節點。";
  const session = {};
  graphPanel.session = session;
  /** 改動先試組，組得起來才存；拿掉既有的調整則一定存，否則壞掉的那項永遠清不掉。 */
  async function load(patch, force) {
    trigger.disabled = true;
    host.textContent = "正在組合節點…";
    try {
      if (prepare) {
        q = await prepare();
        prepare = null;
      }
      const next = { ...q };
      if (edit) for (const k of ["disable", "overrides"]) {
        const list = patch?.[k] || edit[k];
        if (list.length) next[k] = list; else delete next[k];
      }
      const keep = () => { if (patch) { Object.assign(edit, patch); edit.save(patch); } q = next; };
      if (force) keep();
      const graph = await api("/api/h3/preview-graph", { json: { params: next, ref_latents: data.ref_latents } });
      if (graphPanel.session !== session) return;
      if (!force) keep();
      if (edit) $("planText").textContent = "拍攝預覽\n" + JSON.stringify(q, null, 2);
      host.textContent =
        "預計輸出 " +
        graph.info.frames +
        " 格 · 依拍攝單重建，不會開拍。隨機種子以 0 預覽，實際節點依本機可用功能調整。";
      if (graph.info.warnings?.length) host.append(Object.assign(document.createElement("p"), { textContent: "提醒：" + graph.info.warnings.join("；") }));
      if (edit) nodeEdits(host, edit, load);
      for (const [i, nodes] of graph.stages.entries()) {
        const title = document.createElement("h3");
        title.textContent =
          (graph.stages.length === 1 ? "生成流程" : i ? "取樣與解碼" : "文字編碼") +
          " · " +
          Object.keys(nodes).length +
          " 個節點";
        host.append(title);
        const links = new Map();
        for (const [key, node] of Object.entries(nodes)) {
          const card = document.createElement("details"),
            summary = document.createElement("summary"),
            pre = document.createElement("pre");
          links.set(key, card);
          summary.textContent = "#" + key + "　" + node.class_type;
          card.append(summary);
          for (const [label, value] of Object.entries(node.inputs)) {
            if (Array.isArray(value) && Object.hasOwn(nodes, value[0])) {
              const jump = button(label + " ← #" + value[0], () => {
                const dest = links.get(String(value[0]));
                dest.open = true;
                dest.scrollIntoView({ block: "nearest" });
                dest.firstChild.focus();
              });
              card.append(jump);
            }
          }
          if (edit) nodeFields(card, node, graph.nodes?.[i]?.[key] || {}, edit, load);
          pre.textContent = JSON.stringify(node.inputs, null, 2);
          card.append(pre);
          host.append(card);
        }
      }
    } catch (e) {
      if (graphPanel.session !== session) return;
      host.textContent = (patch && !force ? "這項修改沒有套用 · " : "暫時無法組圖 · ") + e.message;
      if (edit) {
        host.append(button("重新載入節點", () => load()));
        nodeEdits(host, edit, load);
      }
    } finally {
      if (graphPanel.session === session) trigger.disabled = false;
    }
  }
  trigger.onclick = () => load();
}

// 左右位置共用同一個 textarea，避免移動時丟掉輸入法組字、選取範圍或草稿。
function promptDock(shot, stop) {
  const dock = $("promptDock"),
    text = $("prompt"),
    grip = $("promptGrip"),
    picks = $("dockPicks");
  const key = "paintdeck.film.prompt.1";
  let state;
  try {
    state = JSON.parse(localStorage.getItem(key));
  } catch {}
  let right = state?.right === true;
  let fixed = Number.isFinite(state?.height) ? Math.max(48, Math.min(620, state.height)) : 0;
  let expanded = false,
    lastShot = null,
    playing = false;
  function save() {
    try {
      localStorage.setItem(key, JSON.stringify({ right, height: fixed }));
    } catch {}
  }
  function count() {
    $("dockCount").textContent = Array.from(text.value).length + " 字元";
  }
  function size() {
    const open = fixed ? fixed > 85 : expanded;
    dock.classList.toggle("tall", open);
    dock.style.setProperty("--written", fixed ? fixed + "px" : open ? "clamp(145px,19vh,242px)" : "54px");
    $("dockSize").textContent = open ? "收小" : "展開";
    $("dockSize").setAttribute("aria-expanded", String(open));
    $("dockPlace").textContent = right ? "移至預覽下方" : "移到右欄";
    $("dockPin").textContent = fixed ? "恢復自動伸縮" : "固定目前高度";
    $("dockPin").setAttribute("aria-pressed", String(!!fixed));
    grip.setAttribute("aria-valuemin", "0");
    grip.setAttribute("aria-valuemax", "620");
    grip.setAttribute("aria-valuenow", String(text.offsetHeight));
  }
  function place() {
    const dest = right ? $("promptSide") : $("promptBelow");
    const holder = document.body.dataset.mode === "direct" && !right ? $("inspectorVersions") : $("monitorVersions");
    if ($("versionDock").parentElement !== holder) holder.append($("versionDock"));
    const top = text.scrollTop,
      a = text.selectionStart,
      b = text.selectionEnd;
    if (dock.parentElement !== dest) {
      dest.append(dock);
      text.setSelectionRange(a, b);
      text.scrollTop = top;
    }
    $("promptBelow").hidden = right || document.body.dataset.mode !== "direct";
    $("promptSide").hidden = !right;
    size();
  }
  function resize(v) {
    fixed = Math.round(Math.max(48, Math.min(620, v)));
    size();
  }
  function auto() {
    fixed = 0;
    expanded = document.activeElement === text;
    size();
    save();
  }
  $("resetPanels").addEventListener("click", () => {
    right = false;
    auto();
    place();
  });
  $("dockPlace").onclick = () => {
    right = !right;
    place();
    save();
    if (right) dock.scrollIntoView({ block: "nearest" });
  };
  $("dockPin").onclick = () => {
    if (fixed) return auto();
    resize(text.offsetHeight);
    save();
  };
  $("dockSize").onclick = () => {
    stop();
    if (fixed) {
      resize(fixed > 85 ? 54 : 180);
      save();
    } else {
      expanded = !expanded;
      size();
    }
  };
  $("dockCues").onclick = () => $("cues").click();
  text.addEventListener("focus", () => {
    stop();
    if (!fixed) {
      expanded = true;
      size();
    }
  });
  text.addEventListener("input", count);
  text.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !e.isComposing) {
      picks.hidden = true;
      text.blur();
      if (!fixed) {
        expanded = false;
        size();
      }
    }
  });
  grip.ondblclick = auto;
  grip.onpointerdown = (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    grip.setPointerCapture(e.pointerId);
    const start = e.clientY,
      h = text.offsetHeight;
    grip.onpointermove = (m) => resize(h + start - m.clientY);
    grip.onlostpointercapture = () => {
      grip.onpointermove = null;
      save();
    };
  };
  grip.onkeydown = (e) => {
    if (!["ArrowUp", "ArrowDown"].includes(e.key)) return;
    e.preventDefault();
    e.stopPropagation();
    resize(text.offsetHeight + (e.key === "ArrowUp" ? 20 : -20));
    save();
  };
  function references() {
    const s = shot(),
      buttons = [];
    for (const [role, label] of Object.entries(mentionNames(s))) {
      if (!s[role] || s[role + "Off"]) continue;
      const pick = button(label, () => {
        const start = text.selectionStart,
          end = text.selectionEnd;
        text.setRangeText(label + " ", start > 0 && text.value[start - 1] === "@" ? start - 1 : start, end, "end");
        picks.hidden = true;
        text.focus();
        text.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const img = new Image();
      img.alt = roles[role];
      img.src = "/input/" + encodeURIComponent(s[role]);
      pick.prepend(img);
      buttons.push(pick);
    }
    buttons.push(
      button("管理參考圖", () => {
        picks.hidden = true;
        $("continuity").open = true;
        $("continuity").scrollIntoView({ block: "nearest" });
      }),
    );
    picks.replaceChildren(...buttons);
    picks.hidden = false;
  }
  $("dockRefs").onclick = () => {
    if (picks.hidden) references();
    else picks.hidden = true;
  };
  text.addEventListener("input", (e) => {
    if (e.isComposing) return;
    if (e.data === "@") references();
    else picks.hidden = true;
  });
  document.addEventListener("pointerdown", (e) => {
    if (!picks.contains(e.target) && e.target !== $("dockRefs")) picks.hidden = true;
  });
  return {
    render(mode) {
      if (lastShot !== shot() || mode !== "direct") {
        picks.hidden = true;
        expanded = false;
        lastShot = shot();
      }
      place();
      count();
    },
    playback(on) {
      if (playing === on) return;
      playing = on;
      if (on) {
        picks.hidden = true;
        if (!fixed) {
          expanded = false;
          size();
        }
      }
    },
  };
}
