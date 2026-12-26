import { activePoses, addPoses, checkPoses, dropPoses, freeFrame, gapFrame, poseLimit, spreadPoses } from "./poses.js";

const CARD = 40, ROW = 30, BAND = 30, LEAD = 14;
const STEPS = [0.1, 0.25, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1200, 3600];

const el = (tag, name, text) => {
  const x = document.createElement(tag);
  if (name) x.className = name;
  if (text != null) x.textContent = text;
  return x;
};
const button = (name, text, label) => {
  const b = el("button", name, text);
  b.type = "button";
  if (label) { b.title = label; b.setAttribute("aria-label", label); }
  return b;
};
const svg = (tag, attrs) => {
  const x = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(attrs)) x.setAttribute(k, v);
  return x;
};
// 沒動到的文字不重寫，讀屏才不會每次重繪都重念。
const say = (node, text) => { if (node.textContent !== text) node.textContent = text; };
const setAttrs = (node, attrs) => {
  for (const [k, v] of Object.entries(attrs))
    if (v == null) node.removeAttribute(k);
    else if (node.getAttribute(k) !== String(v)) node.setAttribute(k, v);
};

/** 同一張圖可以放好幾次，所以用「檔名＋第幾次出現」認人；陣列順序從不重排，拖過彼此也不會認錯。 */
function keysOf(poses) {
  const seen = new Map();
  return poses.map((p) => {
    const n = seen.get(p.file) || 0;
    seen.set(p.file, n + 1);
    return p.file + "#" + n;
  });
}

/** 縮圖擠在一起時往兩側讓開；真的放不下才分列、疊放，每張至少露出一截可以點。xs 要由小到大。 */
export function fanOut(xs, width, card) {
  const rows = Math.max(1, Math.min(3, Math.ceil((xs.length * 24) / Math.max(1, width))));
  const out = xs.map((x, i) => ({ x, row: i % rows }));
  for (let r = 0; r < rows; r++) {
    const line = out.filter((p) => p.row === r), n = line.length;
    const gap = n > 1 ? Math.min(card + 4, width / (n - 1)) : 0;
    const right = line.map((p) => p.x), left = [...right];
    for (let i = 1; i < n; i++) right[i] = Math.max(right[i], right[i - 1] + gap);
    for (let i = n - 2; i >= 0; i--) left[i] = Math.min(left[i], left[i + 1] - gap);
    // 往右推與往左推各算一次取平均，整群才會留在原本的時間附近。
    const x = right.map((v, i) => (v + left[i]) / 2);
    for (let i = 0; i < n; i++) x[i] = Math.max(x[i], i * gap);
    for (let i = n - 1; i >= 0; i--) x[i] = Math.min(x[i], width - (n - 1 - i) * gap);
    line.forEach((p, i) => (p.x = x[i]));
  }
  return out;
}

export function mountPoseDesk(host, ctx) {
  const fps = ctx.fps || 24;
  const root = el("div", "pd-desk");
  root.setAttribute("role", "group");
  root.setAttribute("aria-label", "姿勢時間軸");

  const head = el("div", "pd-head"), sum = el("span", "pd-sum"), note = el("span", "pd-note"), tools = el("div", "pd-tools");
  const add = button("pd-btn pd-add", "＋ 加姿勢圖"), even = button("pd-btn", "平均分配", "平均分配釘住的姿勢圖"), clear = button("pd-btn", "清空", "清空全部姿勢圖");
  tools.append(add, even, clear);
  head.append(el("b", "pd-title", "姿勢時間軸"), sum, note, tools);

  const time = el("div", "pd-time"), lane = el("div", "pd-lane"), ticks = el("div", "pd-ticks"), band = el("div", "pd-band");
  const wires = svg("svg", { class: "pd-wires", "aria-hidden": "true" }), mark = el("div", "pd-mark"), bubble = el("span", "pd-bubble");
  mark.append(bubble);
  mark.hidden = true;
  ticks.setAttribute("aria-hidden", "true");
  lane.append(ticks, band, wires, mark);
  time.append(lane);

  const tray = el("div", "pd-tray"), trayList = el("div", "pd-tray-list");
  tray.append(el("span", "pd-tray-name", "沒上軸"), trayList);

  const editor = el("div", "pd-edit"), hint = el("span", "pd-hint"), fields = el("div", "pd-fields");
  const prev = button("pd-btn pd-step", "‹", "選前一張"), next = button("pd-btn pd-step", "›", "選後一張");
  const face = el("img", "pd-face"), who = el("b", "pd-who"), where = el("span", "pd-where");
  where.translate = false;
  const field = (type, text, label) => {
    const wrap = el("label", type === "checkbox" ? "pd-check" : "pd-num"), input = el("input");
    input.type = type;
    input.setAttribute("aria-label", label);
    wrap.append(...(type === "checkbox" ? [input, text] : [text, input]));
    return [wrap, input];
  };
  const [secWrap, sec] = field("number", "秒", "釘在第幾秒"), [atWrap, at] = field("number", "格", "釘在第幾格");
  const [pinWrap, pin] = field("checkbox", "釘在時間軸", "釘在時間軸，關掉就只當參考"), [onWrap, on] = field("checkbox", "啟用", "啟用，關掉就保留但不送出");
  sec.min = at.min = 0;
  sec.step = "any";
  at.step = 1;
  sec.inputMode = "decimal";
  at.inputMode = "numeric";
  sec.placeholder = at.placeholder = "未釘";
  const swap = button("pd-btn", "換圖", "換掉這張姿勢圖"), del = button("pd-btn", "移除", "移除這張姿勢圖");
  const nav = el("div", "pd-nav"), nums = el("div", "pd-nums"), checks = el("div", "pd-checks"), acts = el("div", "pd-acts");
  nav.append(prev, face, next, who);
  nums.append(secWrap, atWrap);
  checks.append(pinWrap, onWrap);
  acts.append(swap, del);
  fields.append(nav, acts, nums, checks, where);
  editor.append(hint, fields);

  const picker = (many, label) => {
    const f = el("input");
    f.type = "file";
    f.accept = "image/png,image/jpeg,image/webp";
    f.multiple = many;
    f.hidden = true;
    f.setAttribute("aria-label", label);
    return f;
  };
  const addFile = picker(true, "選擇姿勢圖"), swapFile = picker(false, "選擇要換上的姿勢圖");
  root.append(head, time, tray, editor, addFile, swapFile);
  host.replaceChildren(root);

  const pins = new Map(), chips = new Map();
  let visible = false, shotId = null, picked = null, typing = null, drag = null, late = false, busy = false, swapKey = null;
  let view = { shot: null, poses: [], keys: [], locked: true, length: 1, plan: null };

  const idOf = (s) => s.id ?? s;
  const stamp = (n) => (n / fps).toFixed(2) + " 秒・" + n + " 格";
  const frameAt = (x) => {
    const r = lane.getBoundingClientRect();
    return Math.max(0, Math.min(view.length - 1, Math.round(((x - r.left) / r.width) * view.length)));
  };
  const indexOf = (key) => view.keys.indexOf(key);
  /** 選取與鍵盤走訪的順序：軸上由左到右，再來是托盤。 */
  const order = () => [...pins.keys()].sort((a, b) => poseOf(a).at - poseOf(b).at).concat([...chips.keys()]);
  const poseOf = (key) => view.poses[indexOf(key)];
  const nodeOf = (key) => pins.get(key) || chips.get(key);

  function edit(fn) {
    if (busy || view.locked) return;
    ctx.change(() => {
      const s = ctx.shot(), list = s.poses || [];
      const out = fn(list, s);
      if (out.length) s.poses = out;
      else delete s.poses;
    });
    // 被拒絕的修改會換掉整個鏡頭物件，外面不一定會再叫一次重繪。
    paint(ctx.shot(), visible);
  }
  const patch = (key, more) => edit((list) => {
    const i = keysOf(list).indexOf(key);
    return list.map((p, n) => {
      if (n !== i) return p;
      const q = { ...p, ...more };
      if (!q.off) delete q.off;
      return q;
    });
  });
  const others = (key) => view.poses.filter((_, i) => i !== indexOf(key));

  function moveTo(key, want, dir) {
    const p = poseOf(key);
    if (!p || !Number.isFinite(want)) return render();
    const goal = Math.max(0, Math.min(view.length - 1, Math.round(want)));
    // 關閉中的不佔格，等重新啟用時才需要讓位。
    const n = p.off ? goal : freeFrame(others(key), goal, view.length, dir);
    if (n === null || n === p.at) return render();
    patch(key, { at: n });
    if (!dir && n !== goal && poseOf(key)?.at === n) ctx.notify("第 " + goal + " 格已經有姿勢圖，改放在第 " + n + " 格");
  }
  function remove(key) {
    if (view.locked || busy || indexOf(key) < 0) return;
    const list = order(), i = list.indexOf(key), near = list[i + 1] || list[i - 1];
    // 同一張圖放好幾次時，移掉前面的會讓後面的序號遞補，所以記住的是那一張本身。
    const keep = near && poseOf(near);
    edit((all) => all.filter((_, n) => keysOf(all)[n] !== key));
    if (view.poses.length === list.length) return;
    picked = keep ? view.keys[view.poses.indexOf(keep)] ?? null : null;
    render();
    (nodeOf(picked) || add).focus({ preventScroll: true });
  }
  function select(key) {
    if (picked === key) return;
    picked = key;
    typing = null;
    render();
  }

  async function send(files, then) {
    if (busy || view.locked) return;
    const images = [...files].filter((f) => /^image\/(png|jpeg|webp)$/.test(f.type) || /\.(png|jpe?g|webp)$/i.test(f.name));
    if (!images.length) return files.length ? ctx.notify("姿勢圖要用 PNG、JPEG 或 WebP") : undefined;
    if (then.grow && view.poses.length + images.length > poseLimit) return ctx.notify("姿勢圖最多 " + poseLimit + " 張");
    const s = ctx.shot();
    busy = true;
    render();
    let names = null;
    try {
      names = checkPoses((await ctx.upload(images)).map((file) => ({ file, at: null })), 1).map((p) => p.file);
    } catch (e) {
      ctx.notify(e.message);
    }
    busy = false;
    paint(ctx.shot(), visible);
    if (!names?.length) return;
    if (ctx.shot() !== s) return ctx.notify("上傳途中鏡頭已切換或復原，這批圖沒有套用，請再加一次");
    if (view.locked) return ctx.notify("這一鏡目前不能修改，這批圖沒有套用");
    then.apply(names);
  }
  const append = (place) => ({
    grow: true,
    apply(names) {
      edit((list, s) => {
        const out = place == null ? addPoses(list, names, s.length) : dropPoses(list, names, place, s.length);
        picked = keysOf(out)[list.length];
        return out;
      });
    },
  });
  const replace = (key) => ({
    apply([file]) {
      edit((list) => {
        const i = keysOf(list).indexOf(key), out = list.map((p, n) => (n === i ? { ...p, file } : p));
        if (i >= 0) picked = keysOf(out)[i];
        return out;
      });
    },
  });

  function startDrag(e, key) {
    if (e.button || drag) return;
    const node = e.currentTarget;
    // Safari 點按鈕不會取得焦點，方向鍵就接不上。
    node.focus({ preventScroll: true });
    select(key);
    const p = poseOf(key);
    if (view.locked || busy || !p) return;
    const stop = new AbortController(), listen = { signal: stop.signal };
    const slack = e.pointerType === "touch" ? 7 : 3, from = p.at, x0 = e.clientX, id = e.pointerId;
    const per = view.length / lane.getBoundingClientRect().width;
    drag = { key, at: from, live: false, end };
    node.setPointerCapture(id);
    function end(commit) {
      if (!drag) return;
      const { at: n, live } = drag;
      stop.abort();
      drag = null;
      node.classList.remove("pd-live");
      if (commit && live && n !== from) patch(key, { at: n });
      else if (late) paint(ctx.shot(), visible);
      else render();
      late = false;
    }
    node.addEventListener("pointermove", (m) => {
      if (m.pointerId !== id) return;
      if (!drag.live && Math.abs(m.clientX - x0) < slack) return;
      drag.live = true;
      node.classList.add("pd-live");
      typing = null;
      drag.at = freeFrame(others(key), from + (m.clientX - x0) * per, view.length) ?? from;
      layout();
      paintFields();
    }, listen);
    node.addEventListener("pointerup", () => end(true), listen);
    node.addEventListener("pointercancel", () => end(false), listen);
    node.addEventListener("lostpointercapture", () => end(false), listen);
    addEventListener("keydown", (k) => {
      if (k.key !== "Escape") return;
      k.preventDefault();
      k.stopPropagation();
      end(false);
    }, { ...listen, capture: true });
  }

  function makePin(key) {
    const node = button("pd-pin"), img = el("img"), no = el("span", "pd-no");
    img.alt = "";
    img.draggable = false;
    node.setAttribute("role", "slider");
    node.setAttribute("aria-valuemin", 0);
    node.append(img, no);
    node.onfocus = () => select(key);
    node.onclick = () => select(key);
    node.onpointerdown = (e) => startDrag(e, key);
    node.onkeydown = (e) => {
      const dir = { ArrowLeft: -1, ArrowDown: -1, ArrowRight: 1, ArrowUp: 1 }[e.key];
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (dir) {
        e.preventDefault();
        if (!drag && !view.locked) moveTo(key, poseOf(key).at + dir * (e.shiftKey ? 12 : 1), dir);
      } else if (e.key === "Delete") {
        e.preventDefault();
        if (!drag) remove(key);
      }
    };
    return node;
  }
  function makeChip(key) {
    const node = button("pd-chip"), img = el("img"), tag = el("span");
    img.alt = "";
    img.draggable = false;
    node.append(img, tag);
    node.onfocus = () => select(key);
    node.onclick = () => select(key);
    node.onkeydown = (e) => {
      if (e.key !== "Delete") return;
      e.preventDefault();
      remove(key);
    };
    return node;
  }
  function sync(map, keys, make, parent) {
    for (const [key, node] of map) if (!keys.includes(key)) { node.remove(); map.delete(key); }
    for (const key of keys) {
      if (!map.has(key)) { map.set(key, make(key)); parent.append(map.get(key)); }
      const img = map.get(key).firstChild, src = "/input/" + encodeURIComponent(poseOf(key).file);
      if (img.getAttribute("src") !== src) img.src = src;
    }
  }

  /** Tab 要照時間走；正被聚焦的那張不能搬動，搬了會失焦，所以改搬它前後的。 */
  function line(nodes) {
    const all = [...lane.children], now = nodes.map((x) => all.indexOf(x));
    if (now.every((n, i) => !i || n > now[i - 1])) return;
    const held = nodes.indexOf(document.activeElement);
    nodes.forEach((x, i) => { if (i < held) nodes[held].before(x); else if (i > held) lane.append(x); });
  }

  const beatOf = (i) => {
    const beats = view.plan.beats, n = Math.min(i, beats.length - 1);
    return { text: beats[n] || "", n, kept: i > n };
  };
  function paintBand(width) {
    const { windows } = view.plan, scale = width / view.length, step = STEPS.find((s) => s * fps * scale >= 54) || STEPS.at(-1);
    const total = view.length / fps, marks = [];
    for (let i = 0; i * step <= total + 1e-6; i++) {
      const t = i * step, m = Math.floor(t / 60);
      const x = el("span", "pd-tick", total < 60 ? t + "s" : m + ":" + String(Math.round(t - m * 60)).padStart(2, "0"));
      x.style.left = t * fps * scale + "px";
      marks.push(x);
    }
    ticks.replaceChildren(...marks);
    const parts = [];
    windows.forEach((w, i) => {
      if (w.start >= view.length) return;
      const from = i ? Math.max(w.start, windows[i - 1].end) : 0, until = Math.min(windows[i + 1]?.start ?? w.end, view.length);
      const stop = Math.min(windows[i + 1]?.start ?? view.length, view.length), beat = beatOf(i);
      const cell = el("div", "pd-win" + (i % 2 ? " pd-odd" : "") + (beat.kept ? " pd-kept" : ""));
      cell.style.left = w.start * scale + "px";
      cell.style.width = Math.max(0, stop - w.start) * scale + "px";
      cell.style.paddingLeft = (from - w.start) * scale + 5 + "px";
      const about = "第 " + (i + 1) + " 窗：" + (beat.text ? (beat.kept ? "沿用第 " + (beat.n + 1) + " 段「" : "「") + beat.text + "」" : "提示詞還沒寫");
      cell.title = about;
      if ((until - from) * scale > 26) {
        const text = el("span", "pd-win-text", beat.text && (until - from) * scale > 58 ? (beat.kept ? "↳ " : "") + beat.text : "");
        text.translate = false;
        cell.append(el("i", "", i + 1), text);
      }
      parts.push(cell);
      if (i && w.start < Math.min(from, view.length)) {
        const over = el("div", "pd-over");
        over.style.left = w.start * scale + "px";
        over.style.width = (Math.min(from, view.length) - w.start) * scale + "px";
        over.title = "第 " + i + "、" + (i + 1) + " 窗的重疊區，接縫在這裡融合";
        parts.push(over);
      }
    });
    band.replaceChildren(...parts);
  }
  function layout() {
    const width = lane.clientWidth;
    if (!width || !view.poses.length) return;
    const scale = width / view.length, live = drag?.live ? drag : null;
    const xOf = (key) => Math.min(width, (live?.key === key ? live.at : poseOf(key).at) * scale);
    const still = [...pins.keys()].filter((k) => k !== live?.key).sort((a, b) => poseOf(a).at - poseOf(b).at);
    const spots = fanOut(still.map(xOf), width, CARD).map((p, i) => ({ ...p, key: still[i] }));
    // 拖曳中的那張跟著手走，不參與讓位，其他縮圖才不會一路跳。
    if (live) spots.push({ key: live.key, x: xOf(live.key), row: 0 });
    const rows = Math.max(1, ...spots.map((p) => p.row + 1));
    lane.style.height = 18 + BAND + (pins.size ? LEAD + 54 + (rows - 1) * ROW : 0) + "px";
    const lines = [];
    for (const { key, x, row } of spots) {
      const node = pins.get(key), a = xOf(key), y = LEAD + row * ROW, chosen = key === picked;
      node.style.left = x + "px";
      node.style.top = 18 + BAND + y + "px";
      // 選取的不抬高：太擠時一抬高就會把隔壁露出的那一截蓋住，點不到。
      node.style.zIndex = key === live?.key ? 9 : 2 + row;
      const g = svg("g", chosen ? { class: "pd-on" } : {});
      g.append(svg("path", { d: `M${a} 5V${BAND + 3}L${x} ${BAND + y}` }), svg("circle", { cx: a, cy: 5, r: chosen ? 4.5 : 3.5 }));
      if (chosen) lines.push(g);
      else lines.unshift(g);
    }
    wires.replaceChildren(...lines);
    if (live) showMark(live.at, stamp(live.at));
    else mark.hidden = true;
  }
  function showMark(n, text) {
    const width = lane.clientWidth, x = (n / view.length) * width;
    mark.hidden = false;
    mark.style.left = x + "px";
    say(bubble, text);
    const half = bubble.offsetWidth / 2;
    bubble.style.transform = `translateX(${Math.max(half - x, Math.min(width - half - x, 0)) - half}px)`;
  }

  function paintFields() {
    const p = poseOf(picked);
    fields.hidden = !p;
    hint.hidden = !!p;
    say(hint, view.locked ? "這一鏡已經拍好或正在重拍，姿勢圖只能看" : "點一張姿勢圖來改時間、換圖或暫時關掉；左右拖曳可以直接移動");
    if (!p) return;
    const n = drag?.key === picked ? drag.at : p.at, rank = activePoses(view.poses).indexOf(p) + 1, still = view.locked || busy;
    const src = "/input/" + encodeURIComponent(p.file);
    if (face.getAttribute("src") !== src) face.src = src;
    face.alt = "";
    say(who, rank ? "姿勢 " + rank : "已關閉");
    who.title = rank ? "在提示詞裡寫 <Picture " + rank + "> 就是指這張" : "";
    // 打到一半的數字不能被重繪蓋掉。
    if (!typing) {
      sec.value = n === null ? "" : (n / fps).toFixed(2);
      at.value = n === null ? "" : n;
    }
    sec.max = ((view.length - 1) / fps).toFixed(2);
    at.max = view.length - 1;
    pin.checked = n !== null;
    on.checked = !p.off;
    for (const x of [sec, at, pin, on, swap, del]) x.disabled = still;
    prev.disabled = next.disabled = view.poses.length < 2;
    const i = n === null ? -1 : view.plan.windows.findLastIndex((w) => n >= w.start), beat = i < 0 ? null : beatOf(i);
    say(where, p.off ? "保留在這裡，不會送出" : n === null ? "只當參考，不指定時間" : "第 " + (i + 1) + " 窗" + (beat?.text ? "・" + beat.text : ""));
    where.title = beat?.text || "";
  }

  function render() {
    const { poses, keys, locked, length, plan } = view, still = locked || busy, some = poses.length > 0;
    root.classList.toggle("pd-empty", !some);
    root.setAttribute("aria-busy", busy);
    for (const x of [time, editor, even, clear]) x.hidden = !some;
    add.disabled = still;
    say(add, busy ? "上傳中…" : "＋ 加姿勢圖");
    even.disabled = still || !poses.some((p) => !p.off && p.at !== null);
    clear.disabled = still;

    const wins = plan.windows.length, beats = plan.beats.filter(Boolean).length, seconds = (length / fps).toFixed(length % fps ? 2 : 0) + " 秒";
    say(sum, some
      ? [poses.length + " 張", seconds, "分 " + wins + " 窗", beats ? "提示詞 " + beats + " 段" : "提示詞還沒寫"].join("・")
      : "放幾張姿勢圖釘在時間點上，AI 會補出中間動作");
    say(note, !some || !beats || beats === wins ? ""
      : beats < wins ? "後 " + (wins - beats) + " 窗沿用最後一段"
      : "多出的 " + (beats - wins) + " 段用不到");
    note.hidden = !note.textContent;
    note.classList.toggle("pd-warn", beats > wins);

    const lit = (i) => !poses[i].off && poses[i].at !== null;
    sync(pins, keys.filter((_, i) => lit(i)), makePin, lane);
    line([...pins.keys()].sort((a, b) => poseOf(a).at - poseOf(b).at).map((k) => pins.get(k)));
    sync(chips, keys.filter((_, i) => !lit(i)), makeChip, trayList);
    tray.hidden = !chips.size;
    const ranks = activePoses(poses);
    for (const [key, node] of pins) {
      const p = poseOf(key), n = ranks.indexOf(p) + 1;
      say(node.lastChild, String(n));
      node.title = "姿勢 " + n + "・" + stamp(p.at);
      setAttrs(node, {
        "aria-label": "姿勢 " + n, "aria-valuemax": length - 1, "aria-valuenow": p.at, "aria-valuetext": stamp(p.at),
        "aria-current": key === picked ? "true" : null, "aria-disabled": still ? "true" : null,
      });
    }
    for (const [key, node] of chips) {
      const p = poseOf(key), n = ranks.indexOf(p) + 1, text = p.off ? "已關閉" : "參考 " + n;
      say(node.lastChild, text);
      node.classList.toggle("pd-off", !!p.off);
      setAttrs(node, { "aria-label": p.off ? "已關閉的姿勢圖" + (p.at === null ? "" : "，原本在 " + stamp(p.at)) : "姿勢 " + n + "，只當參考", "aria-pressed": String(key === picked) });
    }
    root.classList.toggle("pd-locked", locked);
    paintFields();
    if (some && lane.clientWidth) { paintBand(lane.clientWidth); layout(); }
  }

  function planOf(s) {
    const whole = { frames: s.length, windows: [{ start: 0, end: s.length }], beats: [""] };
    // 設定填到一半時算不出分窗，時間軸仍要能用。
    try {
      const p = ctx.plan(s);
      return p?.windows?.length ? { ...p, beats: p.beats?.length ? p.beats : [""] } : whole;
    } catch { return whole; }
  }
  function paint(s, show) {
    visible = !!show && !!s;
    const same = !!s && idOf(s) === shotId, locked = !s || !!ctx.locked(s);
    if (drag) {
      if (visible && same && !locked) { late = true; return; }
      late = false;
      drag.end(false);
    }
    host.hidden = !visible;
    if (!same) picked = typing = null;
    shotId = s ? idOf(s) : null;
    if (!s) return;
    const poses = s.poses || [];
    view = { shot: s, poses, keys: keysOf(poses), locked, length: Math.max(1, s.length), plan: planOf(s) };
    if (indexOf(picked) < 0) picked = null;
    if (typing && (typing !== picked || !visible || locked)) typing = null;
    if (visible) render();
  }

  add.onclick = () => addFile.click();
  addFile.onchange = () => { const files = [...addFile.files]; addFile.value = ""; void send(files, append(null)); };
  even.onclick = () => edit((list, s) => spreadPoses(list, s.length));
  clear.onclick = () => { picked = null; ctx.clear(); paint(ctx.shot(), visible); };
  const walk = (dir) => () => {
    const list = order(), n = list.length;
    select(list[(list.indexOf(picked) + dir + n) % n]);
    nodeOf(picked).scrollIntoView({ block: "nearest", inline: "nearest" });
  };
  prev.onclick = walk(-1);
  next.onclick = walk(1);
  sec.oninput = () => { typing = picked; at.value = sec.value === "" ? "" : Math.round(sec.valueAsNumber * fps); };
  at.oninput = () => { typing = picked; sec.value = at.value === "" ? "" : (at.valueAsNumber / fps).toFixed(2); };
  for (const [input, unit] of [[sec, fps], [at, 1]])
    input.onchange = () => {
      const key = typing;
      typing = null;
      // 打字途中換了鏡頭或那張圖已不在，就不能套到別張上。
      if (key && key === picked) moveTo(key, input.valueAsNumber * unit);
      else paintFields();
    };
  for (const input of [sec, at]) input.onblur = () => { if (typing) { typing = null; paintFields(); } };
  pin.onchange = () => {
    if (!pin.checked) return patch(picked, { at: null });
    const n = gapFrame(others(picked), view.length);
    if (n !== null) return patch(picked, { at: n });
    ctx.notify("時間軸已經沒有空格");
    render();
  };
  on.onchange = () => {
    const p = poseOf(picked);
    if (!on.checked) return patch(picked, { off: true });
    patch(picked, { off: false, at: p.at === null ? null : freeFrame(others(picked), p.at, view.length) });
  };
  swap.onclick = () => { swapKey = picked; swapFile.click(); };
  swapFile.onchange = () => { const files = [...swapFile.files]; swapFile.value = ""; void send(files, replace(swapKey)); };
  del.onclick = () => remove(picked);

  // 工作台把方向鍵當成逐格播放，姿勢軸自己用掉的就不再往外傳。
  root.addEventListener("keydown", (e) => { if (e.defaultPrevented) e.stopPropagation(); });

  const hasFiles = (e) => [...(e.dataTransfer?.types || [])].includes("Files");
  const overTime = (e) => !time.hidden && time.contains(e.target);
  const leave = () => { root.classList.remove("pd-drop"); if (!drag) mark.hidden = true; };
  root.addEventListener("dragover", (e) => {
    if (!hasFiles(e)) return;
    // 唯讀時也要攔下，否則瀏覽器會直接開啟那張圖、離開工作台。
    e.preventDefault();
    e.stopPropagation();
    const open = !view.locked && !busy;
    e.dataTransfer.dropEffect = open ? "copy" : "none";
    root.classList.toggle("pd-drop", open);
    if (open && overTime(e)) { const n = frameAt(e.clientX); showMark(n, "放在 " + stamp(n)); }
    else mark.hidden = true;
  });
  root.addEventListener("dragleave", (e) => { if (!root.contains(e.relatedTarget)) leave(); });
  root.addEventListener("drop", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    e.stopPropagation();
    const place = overTime(e) ? frameAt(e.clientX) : null;
    leave();
    void send([...e.dataTransfer.files], append(place));
  });

  let wide = 0;
  new ResizeObserver(() => {
    if (lane.clientWidth === wide) return;
    wide = lane.clientWidth;
    if (visible && wide && view.poses.length) { paintBand(wide); layout(); }
  }).observe(lane);
  host.hidden = true;
  return { paint };
}
