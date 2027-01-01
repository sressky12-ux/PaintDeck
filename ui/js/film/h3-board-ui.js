import { api, fileB64 } from "../util.js";
import { enabledRefs, roleImages, setRoleImages, roles } from "./continuity.js";
import { boardUses, boardItems, refmodNote } from "./h3-board.js";

const $ = id => document.getElementById(id);
const node = (tag, props = {}) => Object.assign(document.createElement(tag), props);
const button = (textContent, onclick, disabled = false) => node("button", { type: "button", textContent, onclick, disabled });
function label(text, field) {
  const el = node("label");
  if (field.type === "checkbox") el.append(field, text);
  else el.append(text, field);
  return el;
}
function controls(idx, list, save, description) {
  const row = node("div", { className: "row" });
  const move = to => {
    const next = list.slice();
    const [item] = next.splice(idx, 1);
    if (to != null) next.splice(to, 0, item);
    save(next);
  };
  if (list.length > 1) row.append(button("上移", () => move(idx - 1), !idx), button("下移", () => move(idx + 1), idx === list.length - 1));
  row.append(button("移除", () => { if (confirm("從這一鏡移除" + description + "？原檔保留，可復原。")) move(null); }));
  return row;
}
export function roleList(s, role, pickImage, change) {
  const list = node("div", { className: "ref-list" }), names = roleImages(s, role);
  names.forEach((name, i) => {
    const row = controls(i, names, next => change(() => setRoleImages(s, role, next)), roles[role] + "第 " + (i + 1) + " 張");
    const img = node("img", { src: "/input/" + encodeURIComponent(name), alt: roles[role] + (i + 1) });
    if (i > 0) row.prepend(button("換圖", () => pickImage(role, i)));
    row.prepend(img, String(i + 1));
    list.append(row);
  });
  list.append(button("＋ 同用途加圖", () => pickImage(role, names.length), names.length >= 9));
  if (names.length > 1) list.append(node("small", { textContent: "同組一起啟用。＠名稱指向第一張，其他圖也會送出。" }));
  return list;
}

export function mountBoard({ shot, change, notify }) {
  const panel = $("h3Board"), picker = $("h3CastPick");
  let characters = [], status, tools, hasLoaded = false, loading = false;
  const edit = fn => change(() => fn(shot().h3Board ??= {}));
  const set = patch => edit(b => Object.assign(b, patch));
  $("h3BoardOn").onchange = e => set({ off: !e.target.checked });
  $("h3Live").onchange = e => set({ live: e.target.checked });
  $("h3Lock").onchange = e => set({ refmod: e.target.checked });
  $("h3CastAdd").onclick = () => {
    const c = characters.find(c => String(c.id) === picker.value);
    if (!c) return;
    edit(b => (b.cast ??= []).push(c));
  };
  $("h3CastReload").onclick = load;
  panel.ontoggle = () => { if (panel.open && !hasLoaded) load(); };
  async function load() {
    if (loading) return;
    loading = true;
    $("h3CastReload").disabled = true;
    $("h3LockNote").textContent = "正在讀取資產庫和本機狀態…";
    const [assets, st, studio] = await Promise.all([
      api("/api/lib").catch(() => null), api("/api/refmod/status").catch(() => null), api("/api/studio/status").catch(() => null),
    ]);
    characters = (assets || []).filter(a => a.kind === "char").map(a => {
      const d = a.data || {}, spec = d.spec?.locked ? d.spec : {};
      return {
        id: a.id, name: a.name || "角色 " + a.id,
        look_zh: spec.block_zh || spec.block_en ? spec.block_zh || "" : d.look_zh || "",
        look_en: spec.block_zh || spec.block_en ? spec.block_en || "" : d.look_en || "",
        refmod: d.refmod?.file ? d.refmod.name : "",
      };
    }).filter(c => c.look_en || c.look_zh || c.refmod);
    status = st;
    tools = studio;
    hasLoaded = true;
    loading = false;
    $("h3CastReload").disabled = false;
    paint(shot());
    if (!assets) $("h3LockNote").textContent = "資產庫暫時無法讀取，請重新整理。";
  }
  const accepts = { image: ".png,.jpg,.jpeg,.webp", video: ".mp4,.webm,.mov,.mkv,.m4v,.gif", audio: ".wav,.mp3,.flac,.ogg,.m4a,.aac,.opus" };
  const lanes = new Map();
  let chosen = "";
  function browse(kind) {
    chosen = kind;
    $("h3Files").accept = accepts[kind] || Object.values(accepts).join(",");
    $("h3Files").click();
  }
  $("h3AddMedia").onclick = () => browse("");
  for (const [kind, title] of [["image", "參考圖"], ["video", "參考影片"], ["audio", "參考音訊"]]) {
    const lane = node("div", { className: "gen-lane" });
    lane.dataset.kind = kind;
    const count = node("small"), list = node("div", { className: "gen-list" });
    const add = button("＋ 加入", () => browse(kind));
    const clear = button("清空", () => {
      if (confirm("清空本鏡素材板的" + title + "？原檔保留，可復原。"))
        edit(b => { b.items = b.items.filter(i => i.kind !== kind); });
    });
    const head = node("div", {className:"row"});
    head.append(node("b", {textContent:title}), count);
    const actions = node("div", {className:"row"});
    actions.append(add, clear);
    add.setAttribute("aria-label","加入" + title);
    clear.setAttribute("aria-label","清空" + title);
    lane.append(head, list, actions);
    lane.ondragover = e => {
      if (!e.dataTransfer.types.includes("Files")) return;
      e.preventDefault();
      lane.classList.add("receiving");
    };
    lane.ondragleave = e => { if (!lane.contains(e.relatedTarget)) lane.classList.remove("receiving"); };
    lane.ondrop = e => {
      e.preventDefault();
      lane.classList.remove("receiving");
      if (!add.disabled) addFiles(Array.from(e.dataTransfer.files), kind);
    };
    $("genLanes").append(lane);
    lanes.set(kind, {count, list, add, clear});
  }
  $("h3Files").onchange = async e => {
    const files = Array.from(e.target.files);
    e.target.value = "";
    await addFiles(files, chosen);
  };
  async function addFiles(files, kind) {
    const s = shot();
    if (!files.length || $("h3AddMedia").disabled) return;
    if (kind && files.some(f => !accepts[kind].split(",").some(ext => f.name.toLowerCase().endsWith(ext)))) {
      notify("請將符合格式的素材放在對應欄位：" + accepts[kind]);
      return;
    }
    $("h3AddMedia").disabled = true;
    for (const lane of lanes.values()) lane.add.disabled = true;
    const items = [];
    try {
      for (const file of files) {
        if (tools?.ffmpeg === false && !/\.(png|jpe?g|webp)$/i.test(file.name)) throw Error("請先到「安裝與修復」補齊 FFmpeg，再加影片或聲音");
        $("h3BoardNote").textContent = "準備素材 " + (items.length + 1) + " / " + files.length + "…";
        const r = await api("/api/h3/media", {
          json: { file_name: file.name, data_b64: await fileB64(file), max_secs: 0 }, timeout: 300000,
        });
        if (s !== shot()) throw Error("鏡頭已切換，請重新加入素材");
        if (kind && r.kind !== kind) throw Error("素材類型不符，請從對應欄位加入");
        items.push({ kind: r.kind, name: r.name, label: file.name, hasSound: !!r.audio,
          use: !kind && r.kind === "image" ? "anchor" : "ref", secs: Math.round(s.length / 24 * 50) / 100 });
      }
      edit(b => (b.items ??= []).push(...items));
    } catch (err) {
      $("h3BoardNote").textContent = err.message;
      notify(err.message);
    } finally {
      $("h3AddMedia").disabled = false;
      for (const lane of lanes.values()) lane.add.disabled = false;
    }
  }

  function paint(s) {
    panel.hidden = s.setup?.engine === "tela";
    const b = s.h3Board || {}, items = b.items || [], cast = b.cast || [];
    $("h3BoardCount").textContent = b.off ? "關閉" : boardItems(s).length + " 件 · " + cast.length + " 位";
    $("h3BoardOn").checked = !b.off;
    $("h3Live").checked = !!b.live;
    $("h3Lock").checked = !!b.refmod;
    $("h3Lock").disabled = !b.refmod && (!status?.loaded || !cast.some(c => c.refmod));
    const available = characters.filter(c => !cast.some(x => x.id === c.id));
    const prev = picker.value;
    picker.replaceChildren(...available.map(c => new Option(c.name + (c.refmod ? " · RefMod" : ""), c.id)));
    if (available.some(c => String(c.id) === prev)) picker.value = prev;
    if (!available.length) picker.add(new Option(characters.length ? "角色已全數加入" : "請先在資產庫填寫角色外觀", ""));
    $("h3CastAdd").disabled = !available.length || cast.length >= 8;
    $("h3LockNote").textContent = refmodNote(status);
    $("h3CastRows").replaceChildren(...cast.map((c, index) => {
      const row = node("div", { className: "h3-entry" });
      const body = node("details");
      body.append(node("summary", { textContent: "S" + (index + 1) + " · " + c.name + (c.refmod ? " · RefMod" : "") }),
        node("small", { textContent: c.look_en || c.look_zh || "僅有臉部資料，勾選鎖臉才會生效。" }));
      row.append(body, controls(index, cast, next => set({ cast: next, refmod: !!b.refmod && next.some(x => x.refmod) }), c.name));
      return row;
    }));
    let pic = (s.first || (s.link && !s.motion) ? 1 : 0) + (s.last && !s.motion ? 1 : 0) +
      enabledRefs(s).filter(n => n !== s.first && (s.motion || n !== s.last)).length;
    const active = boardItems(s);
    let video = 0, sound = active.filter(i => i.kind === "video" && i.use === "ref" && i.audio).length, voice = 0;
    for (const [kind, lane] of lanes) {
      const n = items.filter(item => item.kind === kind).length;
      lane.clear.disabled = !n;
      lane.count.textContent = n + " 件" + (n && b.off ? " · 已停用" : "");
      lane.list.replaceChildren();
      if (!n) {
        const empty = button("", () => { if (!lane.add.disabled) browse(kind); });
        empty.className = "gen-drop";
        empty.setAttribute("aria-label",lane.add.getAttribute("aria-label") + "檔案");
        empty.append(node("span",{textContent:{image:"PNG · JPG · WEBP",video:"MP4 · MOV · WEBM",audio:"WAV · MP3 · FLAC"}[kind]}));
        lane.list.append(empty);
      }
    }
    $("h3Rows").replaceChildren(...items.map((item, idx) => {
      let tag = "";
      if (!b.off && !item.off) {
        if (item.kind === "image" && (item.use === "ref" || item.as_ref !== false)) tag = "<Picture " + (++pic) + ">";
        if (item.kind === "video" && item.use === "ref") tag = "<Video " + (++video) + ">" + (item.audio ? " <Audio " + (++voice) + ">" : "");
        if (item.kind === "audio" && item.use === "ref") tag = "<Audio " + (++sound) + ">";
      }
      const row = node("div", { className: "h3-entry" });
      const entry = button((b.off || item.off ? "停用 · " : tag + " ") + (item.label || item.name), () => {
        panel.open = true;
        row.scrollIntoView({block:"nearest"});
        row.querySelector("input").focus({preventScroll:true});
      });
      entry.title = "設定用途、順序或移除 · " + (item.label || item.name);
      entry.className = "gen-item";
      if (item.kind === "image") entry.prepend(node("img", {src:"/input/" + encodeURIComponent(item.name), alt:""}));
      lanes.get(item.kind).list.append(entry);
      const update = patch => edit(() => Object.assign(item, patch));
      const toggle = (key, text, checked) => label(text, node("input", { type: "checkbox", checked, onchange: e => update({ [key]: e.target.checked }) }));
      function select(key, text, options, fallback) {
        const el = node("select");
        for (const [key, name] of Object.entries(options)) el.add(new Option(name, key));
        el.value = item[key] ?? fallback;
        el.onchange = () => update(key === "use" && el.value === "control"
          ? { use: "control", control_type: item.control_type ?? "pose", control_strength: item.control_strength ?? 1 }
          : { [key]: el.value });
        row.append(label(text, el));
      }
      function number(key, text, min, max) {
        const el = node("input", { type: "number", step: "any", min, max, value: item[key] ?? 0 });
        el.onchange = () => update({ [key]: el.valueAsNumber });
        row.append(label(text, el));
      }
      row.append(label((idx + 1) + " · " + (item.label || item.name), node("input", {
        type: "checkbox", checked: !item.off, onchange: e => update({ off: !e.target.checked }),
      })));
      if (item.kind === "image") row.append(node("img", { src: "/input/" + encodeURIComponent(item.name), alt: "釘圖或參考圖" }));
      if (tag) row.append(node("code", { textContent: tag }));
      select("use", "用途", boardUses[item.kind]);
      if (item.use === "anchor") {
        number("secs", "放在第幾秒", item.kind === "image" ? -1 : 0, s.length / 24);
        if (item.kind === "image") row.append(toggle("as_ref", "也當參考", item.as_ref !== false));
      }
      if (item.kind === "video") {
        if (item.use !== "control" && item.hasSound) row.append(toggle("audio", "帶原聲", !!item.audio));
        if (item.use === "guide") select("lora", "改造方式", { "": "不加效果", swap: "換角色", vfx: "特效", style: "換畫風" }, "");
        if (item.use === "control") {
          select("control_type", "引導方式", { pose: "抽骨架", canny: "抽輪廓", none: "已處理的控制片（如深度）" });
          number("control_strength", "控制強度", 0, 2);
        }
      }
      row.append(controls(idx, items, next => set({ items: next }), item.label || "素材"));
      return row;
    }));
    const hints = [];
    if (tools?.ffmpeg === false) hints.push("請先到「安裝與修復」補齊 FFmpeg 才能加入影音。");
    if (active.some(i => i.kind !== "image" && i.use === "ref")) hints.push("有影音參考，預設改為單段編碼，顯存用量會增加。");
    if (active.some(i => i.use === "control")) hints.push("控制影片需要 H3 Fun ControlNet；抽骨架另需 SDPose 和 RT-DETR。");
    if (b.live || active.some(i => i.use === "guide" && i.lora)) hints.push("請在模型管理確認已安裝對應 H3 改造 LoRA。");
    if (pic + video + sound - voice > 12) hints.push("參考素材超過建議的 12 個，可能互相干擾。");
    if (cast.length) hints.push("角色外觀會加到提示詞前，新增下一鏡也會沿用。");
    $("h3BoardNote").textContent = hints.join("");
  }
  return paint;
}
