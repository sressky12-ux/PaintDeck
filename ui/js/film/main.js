import { joinPlayer } from "./join-player.js";
import { portraitPicker, portraitSamples, snapshot, cropPortrait } from "./portrait.js";
import { resolveMentions, motionCount, inspectJoin, checkMotionSize, motionRange, sampleTail, sampleChanges, suggest, roles, inheritRefs, enabledRefs } from "./continuity.js";
import { localRequest, filmJob, startShot } from "./local.js";
import { api, fileB64 } from "../util.js";
import * as i18n from "../i18n.js";
import {
  retakeRange,
  fps,
  id,
  len,
  sum,
  create,
  clipFor,
  validate,
  split,
  adopt,
  fromLegacy,
  draft,
} from "./project.js";
import { workspace,graphPanel } from "./workspace.js";
import { multitrack } from "./multitrack.js";
import { filter, finishPanel } from "./finish.js";
import { duration } from "./tracks.js";
import * as db from "./storage.js";
import { projectMenu } from "./project-menu.js";
const $ = (id) => document.getElementById(id);
import { PreviewLayers, addLayer } from "./layers.js";
import { renderMP4 } from "./offline.js";
const overlays = new PreviewLayers($("overlay"));
const videos = new Map(),
  past = [],
  future = [],
  pending = new Map();
let uid = 1,
  focusIndex = 0,
  frame = 0,
  submode = "",
  editing = false,
  mixing = false,
  board = false,
  timer = 0,
  dragged;
let project,
  revision = 0,
  queue = Promise.resolve(),
  dirty = false,
  generation = 0;
const clips = () => project.clips,
  current = () => clips()[focusIndex],
  source = (c) => project.shots.find((s) => s.id === c.id),
  shot = () => source(current());
const before = () => sum(clips().slice(0, focusIndex));
const key = (c) => [c.id, source(c).asset || source(c).take, c.out].join(":");
const pad = (n) => String(n).padStart(2, "0"),
  tc = (n) => pad(Math.floor(n / 1440)) + ":" + pad(Math.floor(n / 24) % 60) + "." + pad(n % 24);
function draw(el, s, f) {
  const g = el.getContext("2d"),
    w = el.width,
    h = el.height;
  g.fillStyle = "#191c21";
  g.fillRect(0, 0, w, h);
  const image = posters.get(s.asset) || posters.get(s.first) || posters.get(s.last);
  if (image?.width) {
    const k = Math.min(w / image.width, h / image.height);
    g.drawImage(image, (w - image.width * k) / 2, (h - image.height * k) / 2, image.width * k, image.height * k);
    return;
  }
  if(w<400){
    g.fillStyle="#95643b";
    for(let i=0;i<3;i++)g.fillRect(w/2-17+i*13,h/2-10,8,20);
    return;
  }
  g.textAlign = "center";
  g.fillStyle = "#ffe3a4";
  g.font = w / 23 + "px system-ui";
  g.fillText(s.asset ? "影片 · " + s.title : "待拍 · " + s.title, w / 2, h * 0.46, w * 0.9);
  g.font = w / 37 + "px system-ui";
  g.fillStyle = "#e6e2d5";
  g.fillText(s.prompt.slice(0, 32) || "選擇首幀或輸入提示詞", w / 2, h * 0.63, w * 0.9);
}
function thumb(s, f) {
  const el = document.createElement("canvas");
  el.dataset.shot = s.id;
  el.width = 288;
  el.height = 162;
  draw(el, s, f);
  return el;
}
const renderFinish=finishPanel({project:()=>project,clip:current,time:()=>before()+frame,duration,change,stop});
const needsMP4=()=>project.layers?.length||project.tracks?.some(t=>t.clips.length)||project.subtitles?.length||clips().some(c=>c.grade);
const multi=multitrack({
  project:()=>project,time:()=>before()+frame,seek,stop,change,notify:msg=>notify(msg),videos,
  main:()=>({c:current(),s:shot(),start:before()}),
  register(a,file,mountNow){
    if(!mountNow)project.shots.push({id:uid++,title:a.name,prompt:"",length:a.length,take:0,link:null,asset:a.id,assets:[a],trackOnly:true,audioOnly:a.kind==="audio"});
    else {pending.set(a.id,file);mount(a.id,file);}
  }
});
const desk=workspace({project:()=>project,shot,current,stop,videos,change,flushPrompt,adopt,notify:msg=>notify(msg),time:()=>before()+frame});
function stop() {
  multi.pause();
  overlays.pause();
  musicPlayer.pause();
  cancelAnimationFrame(timer);
  timer = 0;
  $("play").textContent = "▶ 播放";
  $("movie").pause();
}
function preview() {
  const c = current(),
    s = shot(),
    f = c.in + frame,
    v = $("movie"),
    url = videos.get(s.asset);
  overlays.sync(project.layers || [], videos, before() + frame, !!timer);
  syncMusic();
  multi.sync(!!timer);
  desk.position(!!timer);
  $("emptyStage").hidden=!!(timer||s.asset||s.first||s.last||s.prompt||s.job||project.clips.length!==1||project.layers?.length||project.tracks?.length);
  const fx = effects(c, frame);
  v.style.transform = "scale(" + fx.scale + ")";
  v.style.opacity = fx.opacity;
  $("seek").value = before() + frame;
  $("time").textContent = tc(before() + frame) + " / " + tc(duration(project));
  v.style.filter=filter(c.grade);
  const at=before()+frame;
  const sub=project.subtitles?.find(row=>at>=row.start&&at<row.start+row.frames);
  $("captionView").textContent=sub?.text??(frame>=len(c)?"":c.caption);
  if(frame>=len(c)){
    v.pause();v.hidden=true;$("view").hidden=true;
    return;
  }

  v.volume = c.volume;
  v.hidden = !url;
  $("view").hidden = !!url;
  if (!url) {
    v.pause();
    draw($("view"), s, f);
    return;
  }
  if (v.src !== url) v.src = url;
  if (!timer || Math.abs(v.currentTime - f / fps) > 0.12) v.currentTime = (f + (timer ? 0 : 0.5)) / fps;
  if (timer && v.paused)
    v.play().catch((e) => {
      if (e.name !== "AbortError") {
        stop();
        $("warn").textContent = "影片無法播放";
      }
    });
}
import { mainStrip } from "./track-view.js";
let stopStrip;
function render() {
  const s = shot(),
    c = current(),
    external = !!s.asset,
    prev = clips()[focusIndex - 1];
  frame = Math.max(0, Math.min(frame, (focusIndex===clips().length-1?duration(project)-before():len(c)) - 1));
  $("name").textContent = pad(focusIndex + 1) + "　" + s.title;
  $("shot").textContent = "鏡頭 " + pad(s.id + 1);
  $("duration").textContent = "片段 " + (len(c) / fps).toFixed(2) + " 秒";
  $("seek").max = duration(project) - 1;
  $("director").hidden = editing || mixing;
  $("editor").hidden = !editing;
  $("takes").hidden = false;
  if ($("prompt").value !== s.prompt) {
    $("prompt").value = s.prompt;
    $("prompt").setSelectionRange(0,0);
    $("prompt").scrollTop = 0;
  }
  $("seconds").value = s.length / fps;
  $("sharpen").value = c.sharpen ?? 0;
  $("start").value = c.in;
  $("end").value = c.out;
  $("link").value = s.motion ? "2" : s.link ? "1" : "0";
  $("link").options[2].disabled = !prev || prev.id === s.id || !source(prev).asset;
  $("motionNote").hidden = !s.motion;
  $("motionSizeLabel").hidden = !s.motion;
  $("motionSize").checked = !!s.motionNative;
  showSettings(s);
  $("seconds").max = s.motion ? 14 : 15;
  $("link").options[1].disabled = !prev || prev.id === s.id;
  $("warn").textContent =
    s.link && (!prev || key(prev) !== s.link) && (!prev || prev.id !== s.id)
      ? "上一鏡已變動，請檢查接續。原片已保留。"
      : "";
  $("portraits").disabled = !s.asset && !(prev && source(prev).asset);
  $("inspectJoin").disabled = !s.asset || !prev || !source(prev).asset;
  $("scanMotion").disabled = $("scanTail").disabled = !s.asset || len(c) < 3;
  renderRefs(s);
  $("frames").replaceChildren();
  for (const [title, src, f] of [
    [
      "首幀",
      s.link && prev && prev.id !== s.id ? source(prev) : s,
      s.link && prev && prev.id !== s.id ? prev.out - 1 : c.in,
    ],
    ["尾幀", s, c.out - 1],
  ]) {
    const el = document.createElement("label"),
      field = title === "首幀" ? "first" : "last",
      btn = document.createElement("button");
    btn.textContent = s[field] ? "移除" + title : "選" + title;
    btn.onclick = () => {
      if (s[field]) change(() => (s[field] = null));
      else pickImage(field);
    };
    if (s[field]) {
      const img = new Image();
      img.src = "/input/" + encodeURIComponent(s[field]);
      el.append(img);
    } else if (src.asset) {
      const elFrame = thumb(src, f);
      el.append(elFrame);
      if (!timer && !editing && !mixing)
        grab(videos.get(src.asset), f)
          .then((canvas) => {
            if (elFrame.isConnected) elFrame.replaceWith(canvas);
          })
          .catch(() => {
            elFrame.title = "無法讀取此幀";
          });
    } else el.append(thumb(src, f));
    el.append(btn);
    $("frames").append(el);
  }
  for (const [id, on] of [
    ["mix", mixing],
    ["direct", !editing && !mixing],
    ["edit", editing],
  ])
    $(id).classList.toggle("on", on);
  $("mixPanel").hidden = $("musicPanel").hidden = !mixing;
  const m = project.music;
  $("musicProps").hidden = $("musicTrack").hidden = !m;
  if (m) {
    $("musicVolume").value = m.volume * 100;
    $("musicStart").value = m.start / fps;
    $("musicFade").checked = !!m.fade;
    $("musicTrack").textContent =
      "♫　" + m.name + "　／　" + tc(m.start) + "　／　" + Math.round(m.volume * 100) + "%";
  }
  for (const field of ["zoomIn", "zoomOut", "fade"]) $(field).value = c[field] ?? (field === "fade" ? 0 : 100);
  $("repair").disabled = !s.asset;
  $("titles").hidden = !editing;
  $("volume").value = c.volume * 100;
  $("gain").textContent = Math.round(c.volume * 100) + "%";
  $("caption").value = c.caption;
  $("takes").hidden = false;
  $("versions").replaceChildren(...(s.assets || []).map((a) => new Option(a.name, a.id)));
  $("versions").value = s.asset || "";
  $("versions").hidden = !s.assets?.length;
  $("seconds").disabled = external || !!s.retakeWindow;
  $("export").disabled = !!needsMP4();
  $("export").title = needsMP4() ? "多軌、字幕軌或調色請匯出 MP4" : "即時錄製 WebM";
  $("fetchTake").disabled = !s.origin?.file && !s.origin?.gallery && !s.job;
  $("returnRepair").hidden = !c.repair;
  $("stopShoot").hidden = !s.job?.local;
  $("shoot").disabled = !!s.asset;
  watchTela(s);
  for (const name of ["extend", "still", "retake"]) $(name).disabled = !s.asset;
  $("bridge").disabled = !s.asset || !clips()[focusIndex + 1] || !source(clips()[focusIndex + 1]).asset;
  $("remove").disabled = clips().length === 1;
  $("undo").disabled = !past.length;
  $("redo").disabled = !future.length;
  $("left").disabled = !prev;
  $("right").disabled = focusIndex === clips().length - 1;
  $("binTitle").textContent = board ? "分鏡清單　／　" + clips().length : "專案素材　／　" + project.shots.filter(s=>!s.audioOnly).length;
  for (const id of ["strip", "shelf"]) {
    const rail = id === "strip",
      items = rail || board ? clips() : project.shots.filter(s=>!s.audioOnly).map((s) => ({ id: s.id, in: 0, out: s.length }));
    $(id).replaceChildren();
    items.forEach((item, i) => {
      const src = source(item),
        el = document.createElement("button");
      el.classList.toggle("on", rail || board ? i === focusIndex : src === s);
      el.append(
        thumb(src, item.in),
        pad(i + 1) +
          "　" +
          src.title +
          (rail ? " · " + Number((len(item) / fps).toFixed(2)) + "s" : board ? "\n" + src.prompt : ""),
      );
      el.onclick = () => {
        const pos = rail || board ? i : clips().findIndex((x) => x.id === item.id);
        if (pos >= 0) select(pos);
        else
          change(() => {
            clips().splice(++focusIndex, 0, clipFor(src));
            frame = 0;
          });
      };
      if (rail) {
        el.style.flexGrow = len(item);
        el.draggable = true;
        el.ondragstart = (e) => {
          dragged = i;
          e.dataTransfer.setData("text/plain", String(i));
        };
        el.ondragover = (e) => e.preventDefault();
        el.ondragend = () => (dragged = undefined);
        el.ondrop = (e) => {
          e.preventDefault();
          if (Number.isInteger(dragged)) move(dragged, i);
          dragged = undefined;
        };
      }
      $(id).append(el);
    });
  }
  stopStrip?.();
  stopStrip=mainStrip($("strip"),clips(),c=>videos.get(source(c).asset));
  renderLayers();
  renderFinish();
  multi.render();
  desk.render(editing?submode||"edit":mixing?"mix":"direct",board);
  preview();
}
function select(i) {
  stop();
  focusIndex = i;
  frame = 0;
  render();
}
function snap() {
  return structuredClone({ project, focusIndex, frame });
}
function change(fn) {
  stop();
  past.push(snap());
  try {
    fn();
    validate(project);
  } catch (e) {
    ({ project, focusIndex, frame } = past.pop());
    return invalid(e.message);
  }
  if (past.length > 100) past.shift();
  future.length = 0;
  render();
  save();
}
function restore(from, to) {
  if (!from.length) return;
  stop();
  to.push(snap());
  ({ project, focusIndex, frame } = from.pop());
  render();
  save();
}
function move(i, j) {
  if (i === j || !clips()[j]) return;
  change(() => {
    const [c] = clips().splice(i, 1);
    clips().splice(j, 0, c);
    focusIndex = j;
    frame = 0;
  });
}
function seek(n) {
  n = Math.max(0, Math.min(n, duration(project) - 1));
  let i = 0;
  while (i+1<clips().length && n >= len(clips()[i])) n -= len(clips()[i++]);
  frame = n;
  if (i === focusIndex) preview();
  else {
    focusIndex = i;
    render();
  }
}
$("play").onclick = () => {
  if (timer) return stop();
  if (before() + frame === duration(project) - 1) seek(0);
  const start = performance.now(),
    offset = before() + frame;
  $("play").textContent = "Ⅱ 暫停";
  function tick(now) {
    const n = offset + Math.floor(((now - start) * fps) / 1000);
    if (n >= duration(project)) {
      stop();
      seek(duration(project) - 1);
      return;
    }
    if (n !== before() + frame) seek(n);
    timer = requestAnimationFrame(tick);
  }
  timer = requestAnimationFrame(tick);
  preview();
};
$("seek").oninput = (e) => {
  stop();
  seek(+e.target.value);
};
$("back").onclick = () => {
  stop();
  seek(before() + frame - 1);
};
$("next").onclick = () => {
  stop();
  seek(before() + frame + 1);
};
$("layout").onclick = () => {
  board = true;
  document.body.classList.toggle("board", board);

  render();
};
$("assetsTab").onclick=()=>{board=false;document.body.classList.remove("board");render();};
for(const mode of ["fx","color"])$(mode).onclick=()=>{
  stop();submode=mode;mixing=false;editing=true;render();
};
$("direct").onclick = () => {
  mixing = false;
  editing = false;
  render();
};
$("edit").onclick = () => {
  submode="";
  mixing = false;
  editing = true;
  render();
};
$("undo").onclick = () => restore(past, future);
$("redo").onclick = () => restore(future, past);
$("left").onclick = () => move(focusIndex, focusIndex - 1);
$("right").onclick = () => move(focusIndex, focusIndex + 1);
for (const el of document.querySelectorAll("aside input,aside textarea,aside select"))
  el.addEventListener("focus", stop);
// 輸入停頓後儲存，保留選取範圍，避免中文輸入法組字期間重繪。
let promptTimer;
function flushPrompt() {
  clearTimeout(promptTimer);
  const el = $("prompt");
  if (el.value === shot().prompt) return;
  const { selectionStart, selectionEnd, scrollTop } = el;
  change(() => (shot().prompt = el.value));
  el.setSelectionRange(selectionStart, selectionEnd);
  el.scrollTop = scrollTop;
}
$("prompt").oncompositionstart = () => clearTimeout(promptTimer);
$("prompt").oninput = (e) => {
  clearTimeout(promptTimer);
  if (!e.isComposing) promptTimer = setTimeout(flushPrompt, 500);
};
$("prompt").onchange = flushPrompt;
$("motionSize").onchange = (e) => change(() => (shot().motionNative = e.target.checked));
$("link").onchange = (e) =>
  change(() => {
    const wasMotion = !!shot().motion;
    shot().motion = e.target.value === "2";
    if (settings(shot()).engine==="tela" && wasMotion!==shot().motion && !shot().asset) {
      const total=shot().length+(wasMotion?motionCount:0);
      resizeShot(shot(),telaLength(total,shot().motion));
    }
    shot().link = +e.target.value ? key(clips()[focusIndex - 1]) : null;
    if (shot().link) shot().first = null;
  });
$("mix").onclick = () => {
  editing = false;
  mixing = true;
  render();
};
$("seconds").onchange = (e) => {
  const n = +e.target.value * fps,
    s = shot(),
    refs = clips().filter((c) => c.id === s.id);
  if (s.motion && n > 14 * fps) return invalid("動作接續最多新增 14 秒");
  if (!Number.isInteger(n / fps) || n < 120 || n > 360) return invalid("請輸入 5 到 15 的整數。");
  const whole = refs.length === 1 && current().in === 0 && current().out === s.length;
  if (!whole && refs.some((c) => c.out > n)) return invalid("新版太短，會截掉已剪片段。請先調整剪點。");
  change(() => {
    if (whole) current().out = n;
    s.length = n;
  });
};
function trim(a, b) {
  if (!Number.isInteger(a) || !Number.isInteger(b) || a < 0 || b <= a || b > shot().length)
    return invalid("範圍須在 0 到 " + shot().length + " 幀內，至少留一幀。");
  change(() => {
    current().in = a;
    current().out = b;
    frame = 0;
  });
}
$("start").onchange = $("end").onchange = () => trim(+$("start").value, +$("end").value);
$("trimL").onclick = () => trim(current().in + frame, current().out);
$("trimR").onclick = () => trim(current().in, current().in + frame + 1);
$("split").onclick = () => {
  stop();
  if (!frame) return invalid("請先把播放頭移到片段中間。");
  change(() => {
    split(project, focusIndex, frame);
    focusIndex++;
    frame = 0;
  });
};
$("add").onclick = () => {
  change(() => {
    const s = { id: uid++, title: "鏡頭 " + uid, length: 120, take: 0, prompt: "", link: key(current()) };
    Object.assign(s, inheritRefs(shot()));
    if (shot().setup) s.setup=structuredClone(shot().setup);
    if (settings(s).engine==="tela") s.length=124;
    project.shots.push(s);
    clips().splice(++focusIndex, 0, clipFor(s));
    frame = 0;
    editing = mixing = false;
  });
  $("prompt").focus();
};

const posters = new Map();
const musicPlayer = new Audio();
import { effects, musicAt } from "./effects.js";
function syncMusic() {
  const m = project.music,
    at = musicAt(m, before() + frame);
  if (!at) {
    musicPlayer.pause();
    return;
  }
  if (musicPlayer.src !== videos.get(m.id)) musicPlayer.src = videos.get(m.id);
  musicPlayer.volume = at.volume;
  if (!timer || Math.abs(musicPlayer.currentTime - at.time) > 0.12) musicPlayer.currentTime = at.time;
  if (timer && musicPlayer.paused)
    musicPlayer.play().catch((e) => {
      if (e.name !== "AbortError") notify("配樂播放失敗");
    });
}
function invalid(message) { render(); notify(message); }
const notify = (text) => ($("notice").textContent = text);
function action(button, fn) {
  $(button).onclick = async () => {
    stop();
    const trigger = $(button);
    if (trigger.dataset.busy) return;
    trigger.dataset.busy = "true";
    try {
      await fn();
    } catch (e) {
      notify(e.message);
    } finally {
      delete trigger.dataset.busy;
    }
  };
}
function save() {
  const data = structuredClone(project),
    blobs = new Map(pending),
    ticket = ++generation;
  dirty = true;
  notify("儲存中…");
  queue = queue
    .then(async () => {
      revision = await db.write(data, revision, blobs);
      for (const k of blobs.keys()) pending.delete(k);
      if (ticket === generation) {
        dirty = false;
        notify("已存到此瀏覽器 · " + data.title);
        if (project.id === data.id) syncProjectTitle();
      }
    })
    .catch((e) => notify("尚未儲存 · " + e.message));
  return queue;
}
async function load(p, rev = 0) {
  validate(p);
  stop();
  document.body.inert = true;
  try {
    await queue;
    if (dirty) throw Error("請先另存目前的作品");
    const loaded = new Map();
    for (const s of p.shots)
      for (const a of s.assets || []) {
        const blob = await db.media(a.id);
        if (!blob) throw Error("找不到素材 " + a.name);
        loaded.set(a.id, blob);
      }
    const musicFile = p.music && (await db.media(p.music.id));
    if (p.music && !musicFile) throw Error("找不到配樂");
    for (const url of videos.values()) URL.revokeObjectURL(url);
    videos.clear();
    posters.clear();
    project = p;
    multi.reset();
    revision = rev;
    frame = focusIndex = 0;
    uid = Math.max(...p.shots.map((s) => s.id)) + 1;
    past.length = future.length = 0;
    submode="";
    mixing = editing = false;
    for (const [k, b] of loaded) mount(k, b);
    if (p.music) videos.set(p.music.id, URL.createObjectURL(musicFile));
    for (const s of p.shots) for (const k of [s.first, s.last]) if (k) poster(k);
    render();
    if (!rev) await save();
    else notify("已開啟 · " + p.title);
    syncProjectTitle();
  } finally {
    document.body.inert = false;
  }
}
function syncProjectTitle() {
  $("projectName").textContent = project.title;
  $("projects").title = project.title;
}
projectMenu({
  current: () => project,
  open: (row) => load(row.project, row.revision),
  notify, stop,
  async flush() {
    flushPrompt();
    await queue;
  },
  async manage(row, operation) {
    const current = row.project.id === project.id;
    if (current && operation !== "copy" && operation !== "backup" && (dirty || row.revision !== revision))
      throw Error("作品尚未存妥或已在其他分頁修改，請先另存副本");
    const target = current ? project : row.project;
    if (operation === "backup") return backup(target, current ? new Map(pending) : new Map());
    if (operation === "rename") {
      const name = title(target.title);
      if (!name || name === target.title) return;
      if (current) {
        change(() => { project.title = name; });
        await queue;
        if (dirty) throw Error("改名尚未儲存，請先另存副本");
        syncProjectTitle();
      } else await db.write({...target,title:name},row.revision,new Map());
    } else if (operation === "copy") {
      const name = title(target.title + " · 副本");
      if (!name) return;
      const copy = structuredClone({ ...target, title:name, id:id() });
      const rev = await db.write(copy, 0, current ? new Map(pending) : new Map());
      if (current) {
        pending.clear();
        dirty = false;
        project = copy;
        revision = rev;
        past.length = future.length = 0;
        syncProjectTitle();
        render();
      }
      notify("已存到此瀏覽器 · " + name);
    } else if (operation === "delete") {
      if (!confirm(`刪除「${target.title}」？\n此瀏覽器內的作品及專用影音素材將永久刪除。其他作品共用的素材、原始檔和匯出檔會保留。`)) return;
      const next = await db.removeProject(target.id,row.revision);
      if (current) {
        try { await load(next.project,next.revision); }
        catch (error) {
          await load(create("未命名作品"));
          notify("已刪除，無法開啟下一部作品：" + error.message);
        }
      } else notify("已刪除「" + target.title + "」");
    }
  }
});
function title(defaultTitle) {
  return prompt("作品名稱", defaultTitle)?.trim();
}
action("new", async () => {
  const t = title("未命名作品");
  if (t) await load(create(t));
});
window.addEventListener("beforeunload", (e) => {
  if (dirty || (project && $("prompt").value !== shot().prompt)) {
    e.preventDefault();
    e.returnValue = "";
  }
});
function refreshThumbs() {
  for (const el of document.querySelectorAll("canvas[data-shot]")) {
    const s = project.shots.find((x) => x.id === Number(el.dataset.shot));
    if (s) draw(el, s, 0);
  }
}
function poster(name) {
  const image = new Image();
  posters.set(name, image);
  image.onload = () => {
    if (!timer) {
      refreshThumbs();
      if (!shot().asset) preview();
    }
  };
  image.src = "/input/" + encodeURIComponent(name);
}
function mount(k, file) {
  const url = URL.createObjectURL(file);
  videos.set(k, url);
  if(file.type.startsWith("audio/"))return;
  grab(url, 0)
    .then((image) => {
      if (videos.get(k) !== url) return;
      const el = document.createElement("canvas");
      el.width = 256;
      el.height = 144;
      el.getContext("2d").drawImage(image, 0, 0, 256, 144);
      posters.set(k, el);
      if (!timer) refreshThumbs();
    })
    .catch(() => {
      /* 播放仍可使用，縮圖保留檔名 */
    });
}
let asCandidate = false;
action("importBtn", () => {
  asCandidate = false;
  $("file").click();
});
action("candidate", () => {
  asCandidate = true;
  $("file").click();
});
async function addMedia(file, name, candidate, layer = false, repair = null, recipe = null) {
  const owner = project,
    s = shot();
  const url = URL.createObjectURL(file),
    v = document.createElement("video");
  let length;
  try {
    await new Promise((resolve, reject) => {
      v.onloadeddata = resolve;
      v.onerror = () => reject(Error("無法解碼 " + name));
      v.src = url;
    });
    length = Math.floor(v.duration * fps + 0.0001);
    if (!Number.isSafeInteger(length) || length < 1) throw Error("影片長度無效");
  } finally {
    URL.revokeObjectURL(url);
  }
  if (owner !== project || s !== shot()) throw Error("選取已變更，請重新匯入");
  const a = { id: id(), name, length, prompt: candidate ? s.prompt : "" };
  if(recipe) {
    a.recipe=structuredClone(recipe);
    a.prompt=recipe.shot.prompt;
  }
  if (repair && (current() !== repair || length < len(repair)))
    throw Error("片段已切換或修幀結果太短，未修改原片");
  pending.set(a.id, file);
  mount(a.id, file);
  change(() => {
    if (repair) {
      const item = {
        id: uid++,
        title: s.title + " · 修幀",
        length,
        take: 0,
        prompt: s.prompt,
        link: null,
        asset: a.id,
        assets: [a],
        ...inheritRefs(s),
        derivedFrom: { asset: s.asset, start: repair.in, end: repair.out, mode: "repair" },
      };
      project.shots.push(item);
      const count = len(repair);
      Object.assign(repair, { id: item.id, in: 0, out: count });
      delete repair.repair;
      return;
    }
    if (layer) {
      project.shots.push({
        id: uid++,
        title: name,
        length,
        take: 0,
        prompt: "",
        link: null,
        asset: a.id,
        assets: [a],
      });
      addLayer(project, a, before() + frame);
      return;
    }
    if (candidate) {
      (s.assets ??= []).push(a);
      if (
        !s.asset &&
        clips()
          .filter((c) => c.id === s.id)
          .every((c) => c.out <= length)
      )
        adopt(project, s, a);
      return;
    }
    const item = { id: uid++, title: name, length, take: 0, prompt: "", link: null, asset: a.id, assets: [a] };
    if (
      project.shots.filter(x=>!x.audioOnly&&!x.trackOnly).length === 1 &&
      clips().length === 1 &&
      !s.prompt &&
      !s.asset &&
      !s.assets?.length &&
      !s.first &&
      !s.last && !s.character && !s.scene && !s.prop && !s.slate && s.seed == null &&
      !s.origin &&
      !s.job &&
      !current().caption
    ) {
      project.shots = project.shots.map(x=>x===s?item:x);
      project.clips = [clipFor(item)];
    } else {
      project.shots.push(item);
      clips().splice(++focusIndex, 0, clipFor(item));
    }
    frame = 0;
    submode="";
    editing = true;
    mixing = false;
  });
  if (candidate && s.asset !== a.id) $("warn").textContent = "候選已加入，選擇版本即可套用。";
}
$("file").onchange = async (e) => {
  const file = e.target.files[0];
  e.target.value = "";
  if (file)
    try {
      await addMedia(file, file.name, asCandidate);
    } catch (e) {
      notify(e.message);
    }
};
$("versions").onchange = (e) =>
  change(() =>
    adopt(
      project,
      shot(),
      shot().assets.find((a) => a.id === e.target.value),
    ),
  );
$("volume").oninput = (e) => {
  $("gain").textContent = e.target.value + "%";
  $("movie").volume = +e.target.value / 100;
};
$("volume").onchange = (e) => change(() => (current().volume = +e.target.value / 100));
$("caption").onchange = (e) => change(() => (current().caption = e.target.value));
$("remove").onclick = () => {
  if (clips().length > 1)
    change(() => {
      clips().splice(focusIndex, 1);
      focusIndex = Math.min(focusIndex, clips().length - 1);
      frame = 0;
    });
};
$("fixedSeed").onchange = (e) => {
  const el = e.target;
  if (!el.validity.valid) {
    el.value = shot().seed ?? "";
    return invalid("種子須為 0 到 2147483647 的整數");
  }
  change(() => (shot().seed = el.value === "" ? null : Number(el.value)));
};
$("slate").onchange=()=>change(()=>shot().slate=$("slate").value);
action("slatePrev",()=>{
  if(!focusIndex)return;
  const prev=source(clips()[focusIndex-1]),s=shot();
  if((s.slate||Object.keys(roles).some(k=>s[k])||s.legacyRefs?.length)&&!confirm("將以前一鏡的場記與參考圖取代本鏡設定，可復原。"))return;
  change(()=>{
    for(const k of [...Object.keys(roles),"legacyRefs","aliases"])delete s[k];
    Object.assign(s,inheritRefs(prev),{slate:prev.slate||""});
  });
});
function renderRefs(s) {
  if($("retryLimit").dataset.owner!==project.id+":"+s.id){
    $("retryLimit").value="0";$("retryLimit").dataset.owner=project.id+":"+s.id;
  }
  $("slate").value=s.slate||"";
  $("slatePrev").disabled=!focusIndex||source(clips()[focusIndex-1])===s;
  const refs = enabledRefs(s);
  $("refCount").textContent = refs.length ? refs.length + " 張" : "關閉";
  $("fixedSeed").value = s.seed ?? "";
  $("refNote").textContent = refs.length
    ? "本機單鏡使用多圖參考。另存 H3 拍攝稿會帶參考圖，首尾幀可能限制模型直接參考。"
    : "未加入額外參考圖。";
  const slots = $("refSlots");
  slots.replaceChildren();
  if(s.legacyRefs?.length) {
    const label=document.createElement("label"),toggle=document.createElement("input");
    toggle.type="checkbox";toggle.checked=!s.legacyOff;
    toggle.onchange=()=>change(()=>s.legacyOff=!toggle.checked);
    label.append(toggle,"舊案參考圖 · "+s.legacyRefs.length+" 張");
    slots.append(label);
  }
  for (const [role, label] of Object.entries(roles)) {
    const row = document.createElement("div"), toggle = document.createElement("input"),
      choose = document.createElement("button"), remove = document.createElement("button");
    toggle.type = "checkbox";
    toggle.checked = !!s[role] && !s[role + "Off"];
    toggle.disabled = !s[role];
    toggle.setAttribute("aria-label", "啟用" + label);
    toggle.onchange = () => change(() => (s[role + "Off"] = !toggle.checked));
    choose.textContent = (s[role] ? "換" : "選") + label;
    choose.onclick = () => pickImage(role);
    row.append(toggle, choose);
    if (s.asset) {
      const capture = document.createElement("button");
      capture.textContent = "用此幀";
      capture.setAttribute("aria-label", "將播放頭原片畫面用於" + label);
      capture.onclick = async () => {
        stop();
        const clip = current(), pos = clip.in + frame, asset = s.asset, rev = generation;
        capture.disabled = true;
        try {
          const name = await reference(await grab(videos.get(asset), pos));
          if (current() !== clip || s !== shot() || asset !== s.asset || rev !== generation)
            throw Error("選取已變動，請重新擷取");
          change(() => {
            s[role] = name;
            s[role + "Off"] = false;
          });
        } catch (e) {
          notify(e.message);
        } finally {
          capture.disabled = false;
        }
      };
      row.append(capture);
    }
    if (s[role]) {
      const img = new Image();
      img.src = "/input/" + encodeURIComponent(s[role]);
      img.alt = label;
      remove.textContent = "移除";
      remove.onclick = () => change(() => (s[role] = null));
      const alias=document.createElement("input");
      alias.type="text";alias.maxLength=32;
      alias.placeholder="自訂名稱，例如 "+({character:"小白",scene:"海邊車站",prop:"紅色行李箱"})[role];
      alias.setAttribute("aria-label",label+"的提示詞名稱");
      alias.value=s.aliases?.[role]||"";
      alias.onchange=()=>change(()=>{
        const next=alias.value.trim().replace(/^@/,"");
        const old=s.aliases?.[role];
        if(old&&next!==old&&[s.prompt,...(s.beats||[]).map(b=>b.text)].some(t=>t.includes("@"+old)))
          throw Error("提示詞仍引用 @"+old+"，請先改用通用名稱再重新命名");
        s.aliases={...s.aliases};
        if(next)s.aliases[role]=next;
        else delete s.aliases[role];
      });
      row.append(img, remove,alias);
    }
    slots.append(row);
  }
}
$("startPrompt").onclick=()=>$("widePrompt").click();
$("startFrame").onclick=()=>pickImage("first");
$("startMovie").onclick=()=>$("importBtn").click();
function pickImage(field) {
  const owner = shot(),
    input = $("picture");
  input.onchange = async () => {
    const file = input.files[0];
    input.value = "";
    if (!file) return;
    try {
      const r = await api("/api/h3/media", {
        json: { file_name: file.name, data_b64: await fileB64(file) },
        timeout: 300000,
      });
      if (owner !== shot() || r.kind !== "image") throw Error("未套用圖片，請重新選取");
      poster(r.name);
      change(() => {
        owner[field] = r.name;
        if (Object.hasOwn(roles, field)) owner[field + "Off"] = false;
        if (field === "first") { owner.link = null; owner.motion = false; }
      });
    } catch (e) {
      notify(e.message);
    }
  };
  input.click();
}
function dialog(story) {
  $("heading").textContent = story ? "從故事建立新作品" : "轉入副本";
  $("info").textContent = story
    ? "逐行建立可離線使用。AI 拆鏡會交由繪匣目前的語言模型處理。"
    : "複製提示詞、長度和接續。H3 保留首尾幀與成品來源，原始素材和歷史版本仍在舊案。";
  $("choices").hidden = story;
  $("storyText").hidden = $("ai").hidden = !story;
  $("accept").textContent = story ? "逐行建立" : "建立副本";
  $("dialog").showModal();
}
$("cancel").onclick = () => $("dialog").close();
action("legacy", async () => {
  const [d, h] = await Promise.all([api("/api/director/projects"), api("/api/h3/chains")]);
  const options = [
    ...(d.projects || []).map((x) => new Option("分鏡 · " + x.title, "d" + x.id)),
    ...(h.chains || []).map((x) => new Option("H3 · " + x.title, "h" + x.id)),
  ];
  if (!options.length) throw Error("目前沒有舊分鏡或長片");
  $("choices").replaceChildren(...options);
  dialog(false);
});
action("story", () => dialog(true));
action("accept", async () => {
  const story = !$("storyText").hidden,
    k = $("choices").value;
  $("dialog").close();
  if (story) {
    const lines = $("storyText")
      .value.split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (!lines.length) throw Error("請先輸入故事");
    const p = fromLegacy(
      { title: lines[0].slice(0, 16), segments: lines.map((video, i) => ({ video, continue: i > 0 })) },
      false,
    );
    delete p.origin;
    for (const s of p.shots) delete s.origin;
    await load(p);
  } else {
    const chain = k[0] === "h";
    await load(
      fromLegacy(
        await api((chain ? "/api/h3/chain/" : "/api/director/project/") + encodeURIComponent(k.slice(1))),
        chain,
      ),
    );
  }
});
action("ai", async () => {
  if ($("ai").disabled) return;
  const story = $("storyText").value.trim();
  if (!story) {
    $("info").textContent = "請先輸入故事";
    return;
  }
  if (!confirm("將建立新的分鏡草稿並使用目前設定的 AI 服務。確認執行？")) return;
  $("dialog").close();
  const p = await api("/api/director/project/new", { json: { title: story.slice(0, 16) } });
  await api("/api/director/project", {
    json: { id: p.id, title: p.title, settings: p.settings || {}, story, segments: [] },
  });
  await api("/api/director/write", { json: { id: p.id, what: "plan" } });
  watchStory(p.id);
});
for (const mode of ["single", "chain"])
  action(mode, async () => {
    if ((mode === "single" ? [shot()] : clips().map(source)).some(s=>settings(s).engine==="tela"))
      throw Error("此處儲存 ComfyUI 長片。Tela 請用本機拍此鏡，整部作品可備份。");
    if ((mode === "single" ? [shot()] : clips().map(source)).some((s) => s.motion))
      throw Error("22 幀動作接續只支援本機拍此鏡，另存拍攝稿前請改接尾幀。");
    const single = mode === "single",
      chain = draft(project, focusIndex, single);
    if (
      !confirm(
        "另存 " +
          chain.segments.length +
          " 鏡到影片拍攝清單？" +
          (single ? "單鏡不繼承前鏡。" : "") +
          (chain.segments.some((x) => x.refs) ? "會帶參考圖，首尾幀可能限制直接參考。" : "") +
          (chain.segments.some((_, i) => (single ? shot() : source(clips()[i])).seed != null) ? "固定種子只用於本機單鏡。" : "") +
          "長片使用本機 V14，沿用第一鏡畫質，不會套用各鏡取樣與加速設定。儲存後不會自動開拍。",
      )
    )
      return;
    const targets = single ? [shot()] : clips().map(source);
    chain.where="local";
    chain.review=false;
    chain.quality=({standard:"std",fast:"fast",high:"high"})[settings(targets[0]).quality];
    if(single){
      const seg=chain.segments[0],text=resolveMentions(seg.text,shot(),enabledRefs(shot()));
      if(text!==seg.text&&(chain.first||seg.last))throw Error("拍攝稿首尾幀與參考編號可能衝突，請直接用本機拍此鏡");
      seg.text=text;
    }
    const r = await api("/api/h3/chain/save", { json: { chain } });
    if (targets.every((s) => project.shots.includes(s))) {
      change(() => targets.forEach((s, index) => (s.job = { id: r.id, index, chainLocal:true, local:true })));
      await queue;
      if (dirty) return;
    }
    notify("已另存「" + chain.title + "」，按「本機拍長片」可開始。");
  });
action("runChain",async()=>{
  const ref=shot().job;
  if(!ref?.chainLocal)throw Error("請先儲存本機拍攝稿");
  const saved=await api("/api/h3/chain/"+encodeURIComponent(ref.id));
  if(saved.where!=="local"||saved.running||saved.segments.some(x=>x.status==="done"))throw Error("只可開拍未啟動的本機長片");
  if(!confirm("使用本機 ComfyUI V14 拍攝已儲存的 "+saved.segments.length+" 鏡？未儲存的改動不會套用。"))return;
  await api("/api/h3/chain/run",{json:{id:ref.id}});
  notify("長片已送出。完成後逐鏡取回成品。");
});
action("fetchTake", async () => {
  const owner = shot(),
    ref = owner.job || owner.origin;
  if (ref.tela) {
    const response=await fetch(telaPath(ref));
    if(response.status===202) return notify("Tela 拍攝中，請稍後取回。");
    if(!response.ok) throw Error((await response.json()).error || "取回拍攝失敗");
    const file=await response.blob();
    if(owner!==shot() || ref!==owner.job) throw Error("鏡頭已切換，請重新取回");
    if(owner.assets?.some(a=>a.recipe?.request?.ticket===ref.ticket)) return notify("此版已取回");
    return addMedia(file,"Tela-"+ref.ticket.slice(0,8)+".mp4",true,false,null,ref.recipe);
  }
  if (ref.ticket && !ref.gallery) {
    const row = await filmJob(api, ref);
    if (owner !== shot()) throw Error("鏡頭已切換");
    if (row?.error) throw Error(row.error);
    const image = row?.images?.find((x) => !x.deleted);
    if (!image) throw Error("還沒有成品，請查看繪匣任務面板。");
    ref.gallery = image.id;
  }
  if (ref.gallery) {
    const response = await fetch("/img/" + encodeURIComponent(ref.gallery));
    if (!response.ok) throw Error("原分鏡的圖庫影片不存在");
    const file = await response.blob();
    if (owner !== shot()) throw Error("鏡頭已切換");
    return addMedia(file, "分鏡-" + ref.gallery + ".mp4", true,false,null,ref.recipe);
  }
  const path = "/api/h3/chain/" + encodeURIComponent(ref.id);
  const result = await api(path),
    seg = result.segments[ref.index],
    name = seg?.takes?.find((t) => t.id === seg.pending_take)?.result?.files?.end || seg?.files?.end;
  if (result.running) throw Error("仍在拍攝，請稍後取回");
  if (seg?.error && !name) throw Error(seg.error);
  if (!name) throw Error("這一鏡尚無成品");
  const response = await fetch(path + "/file/" + encodeURIComponent(name));
  if (!response.ok) throw Error("取回成品失敗");
  const blob = await response.blob();
  if (owner !== shot()) throw Error("鏡頭已切換，請重新取回");
  await addMedia(blob, name, true);
});

import { record } from "./export.js";
let exportUrl;
for (const output of ["export", "mp4"])
  action(output, async () => {
    const offline = output === "mp4";
    if (!offline && needsMP4()) throw Error("多軌、字幕軌或調色請使用匯出 MP4");
    const abort = new AbortController(),
      cancel = document.createElement("button");
    cancel.textContent = "取消匯出";
    cancel.onclick = () => abort.abort(Error("已取消匯出"));
    const locked = [...document.querySelectorAll("header,main,section,footer")];
    locked.forEach((el) => (el.inert = true));
    try {
      if (offline) {
        notify("正在離線合成 MP4，可切到其他分頁　");
        $("notice").append(cancel);
      }
      const file = offline
        ? await renderMP4(project, +$("quality").value, (k) => pending.get(k) || db.media(k), abort.signal)
        : await record(
            project,
            videos,
            (n) => {
              notify("正在即時錄製 720p 預覽 · " + n + "%　請保持前景　");
              $("notice").append(cancel);
            },
            abort.signal,
          );
      if (exportUrl) URL.revokeObjectURL(exportUrl);
      exportUrl = URL.createObjectURL(file);
      const a = document.createElement("a");
      a.href = exportUrl;
      a.download = project.title + (offline ? ".mp4" : ".webm");
      a.textContent = offline ? "儲存 MP4 成片" : "儲存 WebM 影片";
      a.style.color = "white";
      notify(offline ? "成片輸出完成　" : "預覽錄製完成　");
      $("notice").append(a);
    } finally {
      locked.forEach((el) => (el.inert = false));
    }
  });
document.addEventListener("keydown", (e) => {
  if (
    document.body.inert ||
    document.querySelector("dialog[open], #fileMenu:popover-open") ||
    $("export").closest("header").inert ||
    e.target.matches("input,textarea,select")
  )
    return;
  if(multi.key(e)){e.preventDefault();return;}
  if(e.altKey)return;
  const key = e.ctrlKey
    ? { z: "undo", y: "redo" }[e.key]
    : { ArrowLeft: "back", ArrowRight: "next", " ": "play" }[e.key];
  if (key && !(e.key === " " && e.target.matches("button"))) {
    e.preventDefault();
    $(key).click();
  }
});
async function init() {
  await i18n.init();
  await db.open();
  const [last] = (await db.projects()).sort((a, b) => b.updated - a.updated);
  await load(last?.project || create("第一部作品"), last?.revision);
}
init().catch((e) => notify("開啟失敗 · " + e.message));

import { grab, reference } from "./frames.js";
action("still", async () => {
  const c = current(),
    pos = c.in + frame;
  const canvas = await grab(videos.get(source(c).asset), pos);
  const link = document.createElement("a");
  link.download = "frame-" + pos + ".png";
  link.href = canvas.toDataURL();
  link.click();
});
// 只取選區兩端的實際畫面，建立獨立待拍鏡頭。原片可由復原或素材庫取回。
for (const mode of ["extend", "bridge", "retake"])
  action(mode, async () => {
    const c = current(),
      s = shot(),
      next = clips()[focusIndex + 1];
    const replace = mode === "retake",
      range = replace ? retakeRange(c, s.length) : null,
      duration = replace ? range.frames : fps * 5;
    const explanation =
      replace && len(c) !== duration
        ? "含前後畫面，拍完只取第 " + range.inside + " 至 " + (range.inside + len(c) - 1) + " 幀。"
        : "";
    const name = { extend: "延伸", bridge: "補拍過場", retake: "重拍片段" }[mode];
    const text = prompt(
      name + " · " + duration / fps + " 秒。" + explanation + "會擷取參考圖並建立待拍鏡頭，原片保留在素材庫。",
      s.prompt,
    )?.trim();
    if (!text) return;
    document.body.inert = true;
    try {
      notify("正在擷取參考圖…");
      const first = await reference(await grab(videos.get(s.asset), replace ? range.start : c.out - 1));
      const last = replace
        ? await reference(await grab(videos.get(s.asset), range.end - 1))
        : mode === "bridge"
          ? await reference(await grab(videos.get(source(next).asset), next.in))
          : null;
      if (c !== current()) throw Error("剪點已改變，請重新擷取");
      poster(first);
      if (last) poster(last);
      change(() => {
        const item = {
          id: uid++,
          title: name,
          length: duration,
          take: 0,
          prompt: text,
          link: null,
          first,
          last,
          ...inheritRefs(s),
          derivedFrom: { asset: s.asset, start: c.in, end: c.out, mode },
        };
        project.shots.push(item);
        if (!replace) focusIndex++;
        const clip = clipFor(item);
        if (replace) {
          Object.assign(clip, c, { id: item.id, in: range.inside, out: range.inside + len(c) });
          delete clip.repair;
          item.retakeWindow = { start: clip.in, end: clip.out };
        }
        clips().splice(focusIndex, replace ? 1 : 0, clip);
        frame = 0;
        editing = mixing = false;
      });
    } finally {
      document.body.inert = false;
    }
  });

for (const field of ["zoomIn", "zoomOut", "fade"])
  $(field).onchange = (e) => {
    const value = Number(e.target.value);
    if (field !== "fade" && !(value >= 100 && value <= 300)) return invalid("縮放範圍為 100 到 300%");
    change(() => (current()[field] = value));
  };
$("sharpen").onchange = (e) => change(() => (current().sharpen = Number(e.target.value)));
action("chooseMusic", () => $("musicFile").click());
$("musicFile").onchange = async (e) => {
  const file = e.target.files[0];
  e.target.value = "";
  if (!file) return;
  const owner = project,
    player = new Audio(),
    url = URL.createObjectURL(file);
  try {
    await new Promise((resolve, reject) => {
      player.onloadeddata = resolve;
      player.onerror = () => reject(Error("音樂無法解碼"));
      player.src = url;
    });
    const length = Math.floor(player.duration * fps);
    if (!Number.isSafeInteger(length) || length < 1 || owner !== project) throw Error("無法加入這段配樂");
    const key = id();
    videos.set(key, url);
    pending.set(key, file);
    change(() => (project.music = { id: key, name: file.name, length, volume: 0.4, start: 0, fade: 24 }));
  } catch (err) {
    URL.revokeObjectURL(url);
    notify(err.message);
  }
};
$("musicVolume").onchange = (e) => change(() => (project.music.volume = +e.target.value / 100));
$("musicStart").onchange = (e) => {
  const start = Math.round(+e.target.value * fps);
  if (!Number.isSafeInteger(start) || start < 0 || start >= sum(clips())) return invalid("配樂起點須位於時間軸內");
  change(() => (project.music.start = start));
};
$("musicFade").onchange = (e) => change(() => (project.music.fade = e.target.checked ? 24 : 0));
action("clearMusic", () => change(() => delete project.music));
action("repair", async () => {
  const c = current(),
    s = shot(),
    a = s.assets.find((x) => x.id === s.asset);
  if (!confirm("把選取片段送往拆幀台？使用 CPU 拆圖，會佔用本機硬碟。")) return;
  const file = (await db.media(a.id)) || pending.get(a.id);
  if (!file) throw Error("找不到影片檔");
  const query = new URLSearchParams({ name: a.name, start: c.in / fps, end: c.out / fps, cpu: true });
  notify("正在拆幀…");
  const r = await api("/api/studio/frames/split_file?" + query, { method: "POST", body: file, timeout: 900000 });
  if (
    !clips().includes(c) ||
    source(c).asset !== a.id ||
    c.in / fps !== Number(query.get("start")) ||
    c.out / fps !== Number(query.get("end"))
  )
    throw Error("剪點已改變，請從拆幀台開啟 " + r.id);
  change(() => (c.repair = { session: r.id, asset: a.id, start: c.in, end: c.out }));
  await queue;
  if (!dirty) notify("已送往拆幀台，共 " + r.frames + " 幀。接回後點「取回修幀」。");
});

import { pack, unpack } from "./archive.js";
async function backup(target, files) {
  const title = target.title;
  const file = await pack(
    target,
    (key) => files.get(key) || db.media(key),
    async (name) => {
      const r = await fetch("/input/" + encodeURIComponent(name));
      if (!r.ok) throw Error("找不到參考圖 " + name);
      return r.blob();
    },
  );
  const link = document.createElement("a");
  link.download = title + ".pdFilm";
  link.href = URL.createObjectURL(file);
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 60000);
}
action("recover", () => $("bundle").click());
$("bundle").onchange = async (e) => {
  const file = e.target.files[0];
  e.target.value = "";
  if (!file) return;
  document.body.inert = true;
  try {
    await queue;
    if (dirty) throw Error("請先另存目前的作品");
    const data = await unpack(file, async (name, blob) => {
      const r = await api("/api/h3/media", {
        json: { file_name: name, data_b64: await fileB64(blob) },
        timeout: 300000,
      });
      if (r.kind !== "image" || !r.name) throw Error("參考圖讀取失敗");
      return r.name;
    });
    const rev = await db.write(data.project, 0, data.blobs);
    await load(data.project, rev);
  } catch (err) {
    notify("還原失敗 · " + err.message);
  } finally {
    document.body.inert = false;
  }
};

function assets() {
  return project.shots.flatMap((s) => s.assets || []);
}
function renderLayers() {
  const options = assets().filter(a=>a.kind!=="audio"),
    layers = project.layers || [],
    total = sum(clips());
  const sel = $("layerSource"),
    old = sel.value;
  sel.replaceChildren(...options.map((a) => new Option(a.name, a.id)));
  if (options.some((a) => a.id === old)) sel.value = old;
  $("layerNew").disabled = !options.length;
  $("layerRows").replaceChildren(
    ...layers.map((l, i) => {
      const row = document.createElement("div"),
        bar = document.createElement("button");
      const name = options.find((a) => a.id === l.asset)?.name;
      const span = document.createElement("span");
      span.textContent = "V" + (i + 2);
      const track = document.createElement("div");
      bar.textContent = name + " · " + tc(l.start) + " – " + tc(l.start + l.frames);
      if (l.start + l.frames > total) bar.textContent += "　超出主軌，輸出會截短";
      bar.title = bar.textContent;
      bar.style.marginLeft = Math.min(94, (100 * l.start) / total) + "%";
      bar.style.width = Math.min(100, Math.max(6, (100 * Math.min(l.frames, total - l.start)) / total)) + "%";
      bar.onclick = () => editLayer(l);
      track.append(bar);
      row.append(span, track);
      return row;
    }),
  );
}
action("layerNew", () =>
  change(() =>
    addLayer(
      project,
      assets().find((a) => a.id === $("layerSource").value),
      before() + frame,
    ),
  ),
);
action("layerImport", () => $("layerFile").click());
$("layerFile").onchange = async (e) => {
  const file = e.target.files[0];
  e.target.value = "";
  if (file)
    try {
      await addMedia(file, file.name, false, true);
    } catch (err) {
      notify(err.message);
    }
};
function editLayer(item) {
  stop();
  const dlg = $("layerDialog"),
    form = $("layerForm"),
    fields = $("layerFields");
  $("layerError").textContent = "";
  fields.replaceChildren();
  for (const [key, label] of Object.entries({
    start: "時間軸起點（幀）",
    offset: "來源起點（幀）",
    frames: "長度（幀）",
    width: "畫面寬度 %",
    x: "左側位置 %",
    y: "頂端位置 %",
    opacity: "透明度（100 為不透明）",
    volume: "音量 %",
  })) {
    const el = document.createElement("label"),
      input = document.createElement("input");
    el.textContent = label;
    input.type = "number";
    input.name = key;
    input.required = true;
    input.min = 0;
    input.value = Math.round(item[key] * (["opacity", "volume"].includes(key) ? 100 : 1));
    el.append(input);
    fields.append(el);
  }
  $("layerCancel").onclick = () => dlg.close();
  function remove() {
    project.layers.splice(project.layers.indexOf(item), 1);
  }
  $("layerRemove").onclick = () => {
    dlg.close();
    change(remove);
  };
  $("layerUp").onclick = () => {
    dlg.close();
    change(() => {
      remove();
      project.layers.push(item);
    });
  };
  form.onsubmit = (e) => {
    e.preventDefault();
    const patch = Object.fromEntries(
      [...new FormData(form)].map(([k, v]) => [k, +v / (["opacity", "volume"].includes(k) ? 100 : 1)]),
    );
    try {
      const layers = project.layers.map((l) => (l === item ? { ...item, ...patch } : l));
      validate({ ...project, layers });
      dlg.close();
      change(() => (project.layers = layers));
    } catch (err) {
      $("layerError").textContent = err.message;
    }
  };
  dlg.showModal();
}

action("returnRepair", async () => {
  const clip = current(),
    r = clip.repair;
  if (!r) return;
  const session = await api("/api/studio/frames/" + encodeURIComponent(r.session));
  const latest = session.builds?.at(-1);
  if (!latest) throw Error("請先在拆幀台把修好的畫面接回影片");
  const response = await fetch("/img/" + encodeURIComponent(latest));
  if (!response.ok) throw Error("修幀影片不在圖庫");
  const file = await response.blob();
  if (clip !== current() || clip.in !== r.start || clip.out !== r.end || shot().asset !== r.asset)
    throw Error("送修後選取或剪點已改變，保留原片");
  if (confirm("套用圖庫 #" + latest + " 到這個片段？原片留在素材庫。"))
    await addMedia(file, "修幀-" + latest + ".mp4", false, false, clip);
});
action("portraits", async () => {
  const owner = shot(), clip = current(), rev = generation;
  const check = () => {
    if (owner !== shot() || current() !== clip || rev !== generation) throw Error("素材或剪點已變動，請重新開啟人物對照");
  };
  const rows = portraitSamples(clips(), focusIndex, (c) => source(c).asset);
  if (!rows.length) throw Error("請先選有影片的片段或它的下一鏡");
  async function original(row) {
    if (row.asset) return grab(videos.get(row.asset), row.frame);
    const image = new Image();
    image.src = "/input/" + encodeURIComponent(owner.character);
    await image.decode();
    const canvas = document.createElement("canvas");
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    canvas.getContext("2d").drawImage(image, 0, 0);
    return canvas;
  }
  if (owner.character) rows.unshift({ label: "人物原圖" });
  for (const [i, row] of rows.entries()) {
    check();
    notify("讀取人物畫面 " + (i + 1) + " / " + rows.length);
    Object.assign(row, snapshot(await original(row)));
  }
  check();
  notify("已讀取人物對照");
  portraitPicker(rows, async (row, ratio, end) => {
    check();
    const src = await original(row);
    const name = await reference(ratio ? cropPortrait(src, row.point, ratio) : src);
    check();
    change(() => {
      if (end) owner.last = name;
      else {
        owner.character = name;
        owner.characterOff = false;
      }
    });
  }, !!owner.motion && !owner.asset);
});
action("inspectJoin", async () => {
  const c = current(), previous = clips()[focusIndex - 1], revisionAtStart = generation;
  const left = videos.get(source(previous).asset), right = videos.get(shot().asset);
  notify("正在比較剪點前後的原片…");
  const info = await inspectJoin(previous, c, (n) => grab(left, n), (n) => grab(right, n));
  if (current() !== c || generation !== revisionAtStart) throw Error("剪點或素材已變動，請重新比較");
  $("joinGrid").replaceChildren(...info.rows.map(({ canvas, frame }, i) => {
    const el = document.createElement("div");
    const prefix = i < info.index ? "前段" : "本段";
    el.append(canvas, prefix + " · 第 " + (frame + 1) + " 幀");
    if (i === info.index) el.className = "joined";
    return el;
  }));
  const typical = info.typical == null ? "無足夠畫面" : info.typical.toFixed(2);
  $("joinStats").textContent = "剪點差值 " + info.jump.toFixed(2) + "　段內差值中位數 " + typical;
  notify("接縫比較完成");
  joinPlayer($("joinDialog"), previous, c, (side, n) => grab(side ? right : left, n));
  $("joinDialog").showModal();
});
action("scanTail", () => compareTail(false));
action("scanMotion", () => compareTail(true));
async function compareTail(motion) {
  const clip = current(), asset = shot().asset, url = videos.get(asset);
  const start = clip.in, end = clip.out;
  const stale = () => clip !== current() || shot().asset !== asset || clip.in !== start || clip.out !== end;
  notify("正在比較片尾…");
  const rows = await sampleTail(clip, (n) => grab(url, n), motion);
  if (stale()) throw Error("片段或版本已換，請重新比較");
  $("tailHelp").textContent = motion
    ? "片尾最多 22 幀前，每兩幀取樣。變化是與前一張的平均亮度差，運鏡與閃光也會影響。請看手勢、步伐和道具再選。"
    : "末半秒每兩幀取樣。數字越高，邊緣越明顯。請另看動作、台詞與運鏡。";
  const changes = motion ? sampleChanges(rows) : [];
  const pick = motion ? -1 : suggest(rows.map((r) => r.score));
  $("tailGrid").replaceChildren(...rows.map(({ frame: n, canvas, score }, i) => {
    const button = document.createElement("button");
    const count = end - 1 - n;
    const metric = motion ? (i ? "變化 " + changes[i - 1].toFixed(1) : "起點") : score.toFixed(1);
    button.append(canvas, (count ? "提前 " + count + " 幀" : "原剪點") + " · " + metric);
    if (i === pick) {
      button.className = "hot";
      button.append("（建議）");
    }
    button.onclick = () => {
      $("tailDialog").close();
      if (stale()) return notify("剪點已變更，請重新比較");
      if (count && !confirm("縮短此段 " + count + " 幀？後續接續與配樂位置請再檢查。")) return;
      if (count) trim(start, n + 1);
      frame = len(current()) - 1;
      render();
    };
    return button;
  }));
  notify("片尾比較完成");
  $("tailDialog").showModal();
}
import { board as mountAdvisor } from "./board.js";
import { settings, sizes, telaLength, telaPlan, snapshotRecipe } from "./recipe.js";
import { showTela } from "./tela-setup.js";
import { directing } from "./directing.js";
const endpoint = "/api/film/tela";
for(const n of sizes)if(![...$("nativeSize").options].some(x=>x.value===n))$("nativeSize").add(new Option(n,n));
const advisor=mountAdvisor({api,shot,notify,go:()=>$("shoot").click(),apply(s,v){
  flushPrompt();
  if(s.asset||s.retakeWindow)throw Error("請選未裁切的待拍鏡頭");
  const enhanced=v.mode&&!["classic","comfy"].includes(v.mode);
  if(enhanced&&(s.link||s.motion||s.first||s.last||enabledRefs(s).length))throw Error("新版先支援純文字，含參考素材請選原版");
  if(enhanced&&(current().in||current().out!==s.length||clips().filter(x=>x.id===s.id).length!==1))throw Error("請選未裁切的單鏡頭");
  change(()=>{
    if(v.loras)setSetup(s,"loras",v.loras);
    if(!v.mode)return;
    setSetup(s,"engine",v.mode==="comfy"?"comfy":"tela");
    s.setup.accel=null;
    if(v.mode==="comfy")s.setup.h3Model=v.h3Model;
    if(enhanced){
      const {size,frames,budget,steps,loras,...opts}=v;
      resizeShot(s,frames);
      Object.assign(s.setup,{size,budget,steps,accel:opts});
      $("retryLimit").value="0";
    }
    $("recipe").open=true;
  });
}});
$("draftClose").onclick=()=>$("draftModal").close();
$("draftModal").onclose=()=>{$("draftPlayer").pause();$("draftPlayer").removeAttribute("src");$("draftPlayer").load()};

directing({project:()=>project,focus:()=>focusIndex,select,change,api,endpoint,action,videos,grab,flushPrompt});
const configFields = { engine:"engine", nativeSize:"size", genQuality:"quality", sampleSteps:"steps", vram:"budget", spark:"spark", sampler:"sampler", selflift:"selflift", speedup:"speedup" };
let loraCatalog = null, catalogRevision=0;
$("filmLoraSearch").oninput=paintLoraPick;
const loraKey = (n) => String(n || "").replace(/\\/g, "/");
const loraBase = (n) => String(n || "").split(/[\\/]/).pop().replace(/\.(safetensors|sft|pt)$/i, "");
function paintLoraPick() {
  const sel = $("loraPick");
  if (!sel) return;
  const prev = sel.value;
  sel.replaceChildren(new Option("選擇 H3 影片 LoRA…", ""));
  if (!loraCatalog) return;
  const search=$("filmLoraSearch").value.toLowerCase().trim();
  let left=120;
  const addGroup=(label,list)=>{
    const g=document.createElement("optgroup");g.label=label;
    for(const name of list){
      if(!left)break;
      if(search&&!name.toLowerCase().includes(search))continue;
      g.append(new Option(loraBase(name),name));left--;
    }
    if(g.childElementCount)sel.append(g);
  };
  addGroup("H3 影片 LoRA",loraCatalog.h3);
  addGroup("其他本機 LoRA",loraCatalog.other);
  if ([...sel.options].some((o) => o.value === prev)) sel.value = prev;
  $("loraHint").textContent = loraCatalog.h3.length
    ? `找到 ${loraCatalog.h3.length} 顆 H3 影片 LoRA（共 ${loraCatalog.all.length} 顆本機 LoRA）；ComfyUI H3 與 Tela 都支援。`
    : loraCatalog.all.length
      ? `尚未偵測到 H3 家族 LoRA（其他本機 LoRA 共 ${loraCatalog.all.length} 顆）；請把 H3 LoRA 放進 ComfyUI\\models\\loras 後按重新整理。`
      : "目前沒有掃到本機 LoRA；放進 ComfyUI\\models\\loras 後按重新整理就會出現。";
}
async function loadLoras(force = false) {
  if (loraCatalog && !force) return;
  const all = new Map(), h3 = new Set();
  const add = (n, isH3) => {
    const k = loraKey(n);
    if (!k) return;
    if (!all.has(k)) all.set(k, n);
    if (isH3) h3.add(k);
  };
  const revision=++catalogRevision;
  const telaInfo=await api(endpoint+"/catalog").catch(()=>null);
  const h3Info=telaInfo?null:await api("/api/h3/info").catch(()=>null);
  if(revision!==catalogRevision)return;
  for (const n of h3Info?.local?.h3_loras || []) add(n, true);
  for (const n of h3Info?.local?.loras || []) add(n, false);
  for (const n of telaInfo?.h3_loras || []) add(n, true);
  for (const n of telaInfo?.loras || []) add(n, false);
  const sortVal = (keys) => keys.map((k) => all.get(k)).sort((a, b) => a.localeCompare(b));
  const names=sortVal([...all.keys()]);loraCatalog={h3:sortVal([...h3]),all:names,other:names.filter(n=>!h3.has(n))};
  paintLoraPick();
}
function paintLoraList(s, list) {
  const box = $("loraList");
  if (!box) return;
  box.replaceChildren(...list.map((item, idx) => {
    const row = document.createElement("div");
    row.className = "lora-row";
    const label = document.createElement("span");
    label.textContent = loraBase(item.name);
    label.title = item.name;
    const strength = document.createElement("input");
    strength.type = "number";
    strength.min = "-2";
    strength.max = "2";
    strength.step = "0.05";
    strength.value = String(item.strength);
    strength.ariaLabel = label.textContent + " 強度";
    strength.onchange = () => {
      const v = Math.max(-2, Math.min(2, Number(strength.value) || 0));
      change(() => {
        const next = settings(s).loras.map((x, i) => (i === idx ? { ...x, strength: v } : x));
        setSetup(s, "loras", next);
      });
    };
    const del = document.createElement("button");
    del.type = "button";
    del.textContent = "✕";
    del.title = "移除這顆 LoRA";
    del.onclick = () => change(() => setSetup(s, "loras", settings(s).loras.filter((_, i) => i !== idx)));
    row.append(label, strength, del);
    return row;
  }));
}
function showSettings(s) {
  const cfg = settings(s), tela = cfg.engine === "tela";
  $("labSummary").textContent=tela&&cfg.accel?({fast:"極速",balanced:"均衡",refine:"精修"}[cfg.accel.mode]+" · "+cfg.size+" · "+(cfg.accel.checkpoint||"10Eros INT4")):(!tela&&cfg.h3Model||"");
  for (const [name,k] of Object.entries(configFields)) {
    const el = $(name);
    if (el.type === "checkbox") el.checked = cfg[k];
    else el.value = cfg[k];
  }
  $("cues").textContent="分時提示 · "+(s.beats?.length || 0);
  const loraTag = cfg.loras.length ? " · " + cfg.loras.length + " LoRA" : "";
  $("recipeLabel").textContent=(tela?"Tela · "+cfg.size:"H3 · "+({fast:"快速",standard:"標準",high:"細緻"})[cfg.quality])+loraTag;
  paintLoraList(s, cfg.loras);
  $("runChain").hidden=!s.job?.chainLocal;
  $("telaFields").hidden = !tela;
  $("comfyFields").hidden = tela;
  $("seconds").hidden = $("accelerate").parentElement.hidden = $("seconds").labels[0].hidden = tela;
  $("accelerate").checked = s.setup?.accelerate ?? true;
  $("sampler").disabled = cfg.selflift && $("accelerate").checked;
  $("motionSizeLabel").hidden = tela || !s.motion;
  $("motionNote").hidden = tela || !s.motion;
  $("totalFrames").value = s.length + (s.motion ? motionCount : 0);
  $("netFrames").textContent = (s.motion ? "扣除 22 格動作，" : "") + "成片 " + s.length + " 格 · " + (s.length/fps).toFixed(3) + " 秒";
  $("totalFrames").disabled = !!s.asset || !!s.retakeWindow;
  $("reuseRecipe").disabled = !s.assets?.find(a=>a.id===s.asset)?.recipe;
  if (tela && !$("telaStatus").textContent) showTela($("telaStatus"), $("telaEngine"));
}
function resizeShot(s,n) {
  const ranges=clips().filter(c=>c.id===s.id);
  if (ranges.length!==1 || current().in || current().out!==s.length || s.asset || s.retakeWindow)
    throw Error("請在未裁切的待拍鏡頭設定格數");
  current().out = s.length = n;
}
function setSetup(s,k,v) {
  const old=settings(s);
  s.setup={...old,[k]:v};
  const cfg=settings(s);
  if(k==="engine" && cfg.engine!==old.engine && !s.asset) {
    if(cfg.engine==="tela") {
      const raw=s.length+(s.motion?motionCount:0);
      resizeShot(s,telaLength(Math.min(362,Math.max(39,5+17*Math.round((raw-5)/17))),s.motion));
    } else resizeShot(s,Math.min(s.motion?14:15,Math.max(5,Math.round(s.length/fps)))*fps);
  }
}
for(let n=39;n<=362;n+=17) $("totalFrames").add(new Option(n+" 格",n));
$("totalFrames").onchange=e=>change(()=>resizeShot(shot(),telaLength(+e.target.value,shot().motion)));
for(const [name,k] of Object.entries(configFields)) $(name).onchange=()=>{
  const el=$(name);
  const val=el.type==="checkbox"?el.checked:el.type==="number"?Number(el.value):el.value;
  if (k==="engine") $("telaStatus").textContent="";
  change(()=>setSetup(shot(),k,val));
};
$("accelerate").onchange=()=>change(()=>setSetup(shot(),"accelerate",$("accelerate").checked));
$("recipe").addEventListener("toggle", () => { if ($("recipe").open) void loadLoras(false); });
$("loraPick").addEventListener("focus", () => void loadLoras(false));
$("loraRefresh").onclick = () => void loadLoras(true);
$("loraAdd").onclick = () => {
  const name = $("loraPick").value;
  if (!name) return notify("請先選一顆影片 LoRA");
  const cur = settings(shot()).loras;
  if (cur.some((x) => loraKey(x.name) === loraKey(name))) return notify("這顆 LoRA 已經加入了");
  if (cur.length >= 8) return notify("單鏡最多掛 8 顆 LoRA");
  change(() => setSetup(shot(), "loras", [...cur, { name, strength: 1 }]));
};
function previousFor(s) {
  if (!s.link) return null;
  const prev=clips()[focusIndex-1];
  if(!prev || key(prev)!==s.link || !source(prev).asset) throw Error("請先採用上一鏡影片並確認接續");
  return prev;
}
const telaPath = ref => endpoint+"/"+encodeURIComponent(ref.ticket);
let watchTimer, watching;
function watchTela(s) {
  const ref=s.job, el=$("telaProgress");
  if(watching!==ref)$("draftActions").hidden=true;
  const pending=ref?.tela&&!s.assets?.some(a=>a.recipe?.request?.ticket===ref.ticket);
  if(!pending){
    clearTimeout(watchTimer);watching=null;el.hidden=true;$("draftActions").hidden=true;return;
  }
  el.hidden=false;
  if(watching===ref)return;
  clearTimeout(watchTimer);
  watching=ref;
  const poll=async()=>{
    if(watching!==ref)return;
    try{
      if(ref.enhanced){
        const url="/api/film/jobs/"+encodeURIComponent(ref.ticket);
        const r=await api(url,{cache:"no-store"});
        if(watching!==ref)return;
        el.textContent=r.error||r.phase;
        $("stopShoot").hidden=!r.running;
        $("draftActions").hidden=!r.draft&&!r.error;
        $("draftWatch").hidden=!r.draft;
        $("resumeJob").hidden=!r.error;
        $("resumeJob").textContent=r.draft?"只重試放大":"重新拍攝";
        $("draftWatch").onclick=()=>{
          $("draftPlayer").src=$("draftDownload").href=url+"/draft";
          $("draftModal").showModal();
        };
        $("resumeJob").onclick=async()=>{
          try{await api(url+"/resume",{json:{}});watching=null;watchTela(shot())}catch(e){notify(e.message)}
        };
        if(!r.running){
          if(r.done)advisor.record(ref,r);
          if(r.done)el.textContent="已可取回成片"+(r.total_ms?" · "+(+r.total_ms/1000).toFixed(1)+" 秒":"");
          return;
        }
        watchTimer=setTimeout(poll,500);return;
      }
      const response=await fetch(telaPath(ref),{method:"HEAD",cache:"no-store"});
      if(watching!==ref)return;
      if(response.status===202){
        const elapsed=Math.max(0,Math.floor((Date.now()-(ref.started||Date.now()))/1000));
        el.textContent="Tela 拍攝中 · "+elapsed+" 秒";
      }else if(response.ok){
        el.textContent="拍攝完成，請取回成品";
        $("stopShoot").hidden=true;
        return;
      }else if(Date.now()-(ref.started||0)>10000){
        el.textContent="拍攝未完成，請按取回成品查看原因";
        return;
      }
    }catch{if(watching===ref)el.textContent="正在重新連線…";}
    if(watching===ref)watchTimer=setTimeout(poll,3000);
  };
  el.textContent="準備拍攝…";
  watchTimer=setTimeout(poll,1500);
}
async function shootTela(s) {
  const rev=generation, c=current(), prev=previousFor(s);
  const check=()=>{if(shot()!==s||current()!==c||generation!==rev)throw Error("鏡頭已變動，請重新檢查");};
  if(c.in||c.out!==s.length||s.asset)throw Error("請選未裁切的待拍鏡頭");
  const cfg=settings(s);
  if(cfg.accel){
    if(s.link||s.motion||s.first||s.last||enabledRefs(s).length)throw Error("請改用原版 Tela 處理接續或參考圖");
    if(s.job?.tela){
      const prevState=await fetch(telaPath(s.job),{method:"HEAD",cache:"no-store"});
      if(prevState.ok)throw Error("上一鏡仍在拍攝或尚未取回");
      if(s.job.enhanced&&(await api("/api/film/jobs/"+s.job.ticket)).draft)throw Error("已有初稿，請先取回或繼續放大");
    }
    check();
    const ticket=id(),seed=s.seed??crypto.getRandomValues(new Uint32Array(1))[0];
    const request=telaPlan(s,ticket,seed,null,[]);
    if(request.loras)request.loras=request.loras.filter(l=>l.strength!==0);
    const order=advisor.order(request,cfg.accel);
    if(!order)return;
    const recipe=snapshotRecipe(s,request,prev);
    recipe.model=order.checkpoint||"eros-v1-int4.safetensors";
    const task={local:true,tela:true,enhanced:true,ticket,recipe,metric:advisor.key(cfg.accel,request),started:Date.now()};
    change(()=>s.job=task);
    notify("正在送出拍攝單…");
    await queue;
    if(dirty||s.job!==task||!project.shots.includes(s))throw Error("拍攝單未存妥");
    try{await api("/api/film/jobs",{json:order})}
    catch(e){
      if(!(await api("/api/film/jobs/"+ticket).catch(()=>null))){
        if(s.job===task)change(()=>{delete s.job});
        throw e;
      }
    }
    if(shot()===s){watching=null;watchTela(s);notify("任務已受理，可繼續編輯。")}
    return;
  }
  const info=await api(endpoint);
  check();
  if(!info.available)throw Error("缺少 "+info.missing.join("、")+"。可切回 ComfyUI。");
  if(info.busy)throw Error("另一鏡正在拍攝");
  if(s.job?.tela && (await fetch(telaPath(s.job),{method:"HEAD",cache:"no-store"})).ok)
    throw Error("這一鏡已有任務，請先取回或停止。");
  check();
  const seed=s.seed??(crypto.getRandomValues(new Uint32Array(1))[0]>>>1);
  const limit=+$("retryLimit").value;
  const extra=limit?"若片尾疑似停格，將自動更換種子，含首次最多拍 "+(limit+1)+" 版。":"";
  let first=s.first, motion=[];
  if(!confirm("使用本機 Tela · "+settings(s).size+" · "+s.length+" 格，種子 "+seed+"。成品保存在本機工作目錄。"+extra))return;
  if(prev) {
    const url=videos.get(source(prev).asset);
    if(s.motion) {
      if(prev.out-prev.in<motionCount) throw Error("上一段可見畫面不足 22 幀");
      for(let n=prev.out-motionCount;n<prev.out;n++){
        check();notify("擷取接續畫面 "+(motion.length+1)+" / 22");
        motion.push(await reference(await grab(url,n)));
      }
    } else first=await reference(await grab(url,prev.out-1));
  }
  check();
  const ticket=id(), request=telaPlan(s,ticket,seed,first,motion);
  if(limit)return runRetakes(s,request,prev,info.model,limit);
  const recipe=snapshotRecipe(s,request,prev);
  recipe.model=info.model;
  change(()=>s.job={local:true,tela:true,ticket,recipe,started:Date.now()});
  await queue;
  if(dirty||s!==shot()||s.job?.ticket!==ticket)throw Error("拍攝單未存妥");
  await api(endpoint,{json:request,timeout:60000});
  if(shot()===s)notify("Tela 已開拍，完成後請取回成品。可切換鏡頭。");
}
action("inspectRecipe",async()=>{
  const s=shot(), cfg=settings(s), stored=s.assets?.find(a=>a.id===s.asset)?.recipe || s.job?.recipe;
  let data=stored;
  if(!stored || (!s.asset && !s.job)) {
    const prev=previousFor(s);
    const first=s.first||(!s.motion&&prev?"上一鏡可見尾格":null);
    const motion=s.motion?Array.from({length:22},(_,i)=>"h3_"+i+".png"):[];
    if(s.motion&&(!prev||prev.out-prev.in<22)) throw Error("請確認上一鏡有 22 格");
    if(cfg.engine==="tela"){
      const info=await api(endpoint);
      data={...info,request:telaPlan(s,"預覽",s.seed??"隨機",first,motion)};
    }else{
      const caps=(await api("/api/h3/info")).local;
      const chain=draft(project,focusIndex,true);
      chain.first=first;
      data={online:caps.online,ref_latents:caps.ref_latents,request:localRequest(chain,caps,"預覽",$("accelerate").checked,s,motion).params};
    }
    if(motion.length)data.context="前段格號 "+(prev.out-22)+"～"+(prev.out-1)+"，預覽檔名為示意";
  }
  if(shot()!==s)return;
  const q=data.request||{},state=stored?.shot||s;
  const nodes=[
    ["參考素材",enabledRefs(state).length+" 張", "continuity"],
    ["分時提示",(state.beats||[]).filter(b=>b.enabled).length+" 段","cues"],
    ["接續方式",state.motion?"22 格動作":state.link?"尾格":state.first?"首幀":"獨立","link"],
    ["引擎",q.size?"Tela · "+q.size:"ComfyUI · "+(q.quality||"fast"),"recipeLabel"],
    ["取樣",q.steps+" 步 · "+(q.size?"LCM":q.selflift?"SelfLift":q.sampler),"sampleSteps"],
    ["LoRA",(q.loras?.length||0) ? q.loras.length+" 顆" : "無","loraPick"],
    ["時間軸",state.length+" 格","seconds"]
  ];
  $("flowNodes").replaceChildren(...nodes.map(([name,label,field])=>{
    const button=document.createElement("button");button.textContent=name+" · "+label;
    button.disabled=!!stored;button.onclick=()=>{
      $("planDialog").close();const el=$(field);
      if(el.closest("details"))el.closest("details").open=true;
      if(field==="cues")el.click();
      else if(field==="seconds"&&cfg.engine==="tela")$("totalFrames").focus();
      else {el.scrollIntoView({block:"nearest"});el.focus();}
    };
    return button;
  }));
  $("planText").textContent=(stored?"此版送出紀錄":"拍攝預覽")+"\n"+JSON.stringify(data,null,2);
  graphPanel(data,api);
  $("planDialog").showModal();
});
action("reuseRecipe",()=>{
  const s=shot(), r=s.assets?.find(a=>a.id===s.asset)?.recipe;
  if(!r)return;
  const next={...structuredClone(r.shot),id:uid++,title:s.title+" · 重拍",take:0};
  if(Number.isInteger(r.request.seed)&&r.request.seed>=0)next.seed=r.request.seed;
  change(()=>{
    project.shots.push(next);
    clips().splice(focusIndex,0,clipFor(next));
    editing=mixing=false;frame=0;
  });
});

action("shoot", async () => {
  flushPrompt();
  if(settings(shot()).engine==="tela")return shootTela(shot());
  const s = shot(),
    chain = draft(project, focusIndex, true);
  chain.where = "local";
  const revisionAtStart = generation, clip = current(), accelerate = $("accelerate").checked;
  const check = () => {
    if (s !== shot() || clip !== current() || generation !== revisionAtStart || accelerate !== $("accelerate").checked)
      throw Error("鏡頭或拍攝設定已變更，請重新開拍");
  };
  const caps = (await api("/api/h3/info")).local;
  check();
  if (!caps.online) throw Error("本機 ComfyUI 沒有連線");
  if (s.motion && caps.split_encode && caps.ref_latents === false && enabledRefs(s).length)
    throw Error("多圖參考缺少 AnimaH3AddRefLatents，請先安裝或關閉參考");
  if (!caps.split_encode && !confirm("缺少兩階段節點，繼續可能會用完記憶體。仍要開拍？")) return;
  const motion = [], secs = chain.segments[0].secs;
  const description = "使用本機顯卡拍攝 " + secs + " 秒，參考圖 " + enabledRefs(s).length +
    " 張，種子 " + (s.seed ?? "隨機") + "。完成後會保留在本機圖庫。";
  if (s.link && !s.first) {
    const prev = clips()[focusIndex - 1];
    if (!prev || key(prev) !== s.link || !source(prev).asset)
      throw Error("請先採用上一鏡影片並確認接續，或改用獨立起拍");
    const url = videos.get(source(prev).asset);
    if (s.motion) {
      const frames = motionRange(s, prev, caps);
      const ending = (s.motionNative ? "沿用原片尺寸。" : "") + (s.last ? "指定尾幀會引導構圖回到選定畫面，姿勢差異大可能跳動。" : "");
      if (!confirm("取上一段原片末 22 幀，生成後會裁掉重疊影音。" + ending + description)) return;
      for (const n of frames) {
        check();
        notify("擷取接續畫面 " + (motion.length + 1) + " / " + frames.length);
        const image = await grab(url, n);
        check();
        if (s.motionNative && !motion.length) checkMotionSize(image,settings(s).quality);
        motion.push(await reference(image));
      }
    } else {
      if (!confirm("取上一段可見尾幀。" + description)) return;
      chain.first = await reference(await grab(url, prev.out - 1));
    }
  } else if (!confirm(description)) return;
  check();
  const ticket = id(), body = localRequest(chain, caps, ticket, accelerate, s, motion);
  change(() => (s.job = { local: true, ticket, recipe:snapshotRecipe(s,body.params,clips()[focusIndex-1]) }));
  await queue;
  if (dirty || s !== shot() || s.job?.ticket !== ticket) throw Error("專案未存妥或鏡頭已變更，未開拍");
  const r = await startShot(api, body, (update) => {
    const owner = project.shots.find((x) => x.job?.ticket === ticket);
    if (!owner) return;
    if (update.job) owner.job.job = update.job;
    if (update.gallery) {
      owner.job.gallery = update.gallery;
      save();
    }
    if (owner === shot()) $("warn").textContent = update.message;
  });
  if (s.job?.ticket === ticket && project.shots.includes(s)) {
    s.job.task = r.task;
    await save();
    if (!dirty) notify("已送本機單鏡拍攝，完成後點「取回成品」。");
  }
});
action("stopShoot", async () => {
  const job = shot().job;
  if (!job?.local || (!job.enhanced&&!confirm("停止這一鏡的本機拍攝？"))) return;
  if (job.enhanced) await api("/api/film/jobs/"+job.ticket,{method:"DELETE"});
  else if (job.tela) await api(telaPath(job),{method:"DELETE"});
  else if (job.ticket) {
    const row = await filmJob(api, job);
    if (row && ["queued", "running"].includes(row.status)) await api("/api/cancel", { json: { job: row.id } });
    else if (!row && job.task) await api("/api/h3/stop", { json: { task: job.task } });
    else throw Error("目前沒有可停止的拍攝");
  } else await api("/api/h3/chain/stop", { json: { id: job.id } });
  notify("已送出停止請求");
});
import { convertCut } from "./legacy.js";
action("cutImport", () => $("cutFiles").click());
$("cutFiles").onchange = async (e) => {
  const files = Array.from(e.target.files);
  e.target.value = "";
  if (!files.length) return;
  const docs = files.filter((f) => /\.json$/i.test(f.name));
  if (docs.length !== 1) return notify("請一起選取一份 project.json 與用到的影片");
  document.body.inert = true;
  try {
    await queue;
    if (dirty) throw Error("請先另存目前作品");
    const data = await convertCut(JSON.parse(await docs[0].text()), files, async (file) => {
      const url = URL.createObjectURL(file),
        v = document.createElement("video");
      try {
        await new Promise((resolve, reject) => {
          v.onloadedmetadata = resolve;
          v.onerror = () => reject(Error("無法解碼 " + file.name));
          v.src = url;
        });
        return Math.floor(v.duration * fps + 0.0001);
      } finally {
        URL.revokeObjectURL(url);
      }
    });
    if (!confirm("建立「" + data.project.title + "」？\n" + data.notes.join("\n"))) return;
    const rev = await db.write(data.project, 0, data.blobs);
    await load(data.project, rev);
  } catch (err) {
    notify(err.message);
  } finally {
    document.body.inert = false;
  }
};

async function watchStory(job) {
  const status = $("aiStatus"),
    dlg = $("reviewStory");
  $("ai").disabled = true;
  status.hidden = false;
  status.textContent = "AI 拆鏡中，可繼續剪輯。";
  try {
    let p;
    do {
      await new Promise((r) => setTimeout(r, 2500));
      p = await api("/api/director/project/" + encodeURIComponent(job));
      status.textContent =
        "影片提示詞已寫好 " + p.segments.filter((s) => s.video?.trim()).length + "／" + p.segments.length + " 鏡";
    } while (p.running);
    if (!p.segments.length) throw Error("沒有產生分鏡，請在劇情分鏡查看任務");
    const button = document.createElement("button");
    button.textContent = "預覽 " + p.segments.length + " 鏡";
    button.onclick = () => {
      $("storyShots").replaceChildren(
        ...p.segments.map((s, i) => {
          const box = document.createElement("p");
          box.textContent = i + 1 + "　" + (s.title || "") + "　" + (s.video || s.summary || "尚未寫詞");
          return box;
        }),
      );
      dlg.showModal();
    };
    status.append("　", button);
    dlg.onclose = () => {
      status.hidden = true;
      $("ai").disabled = false;
    };
    $("later").onclick = () => dlg.close();
    action("useStory", async () => {
      dlg.close();
      await load(fromLegacy(p, false));
    });
  } catch (e) {
    status.textContent = e.message + "。草稿可由舊案轉入。";
    $("ai").disabled = false;
  }
}

window.importFilmVideo=async (galleryId)=>{
  if(!Number.isSafeInteger(galleryId)||galleryId<1||document.body.inert) throw Error("工作台尚未就緒或影片編號無效");
  const owner=project;
  const r=await fetch("/img/"+galleryId);
  if(!r.ok)throw Error("讀取影片失敗");
  const media=await r.blob();
  if(project!==owner)throw Error("已切換專案");
  await addMedia(media,"影片-"+galleryId+".mp4",false);
};

if (parent!==window && typeof parent.openFilmTool==="function") {
  document.body.classList.add("embedded");
  if(parent.document.querySelector('#dirTabs [data-ic="cam"]')) {
    const tool=parent.document.querySelector('#dirTabs [data-ic="cam"]');
    $("filmTools").add(new Option(tool.textContent,tool.dataset.t));
  }
  $("filmTools").hidden=false;
  $("filmTools").onchange=e=>{
    const value=e.target.value;
    e.target.value="";
    stop();
    parent.openFilmTool(value);
  };
}
import { editBeats } from "./beats.js";
action("cues",()=>{
  flushPrompt();
  const s=shot();
  editBeats($("cueDialog"),s,rows=>{
    if(s===shot())change(()=>s.beats=rows);
  });
});
action("library",async()=>{
  const s=shot(), items=await api("/api/lib");
  if(s!==shot())return;
  const list=$("assetList");
  list.replaceChildren();
  for(const it of items)for(const im of it.data?.images||[]){
    if(!im.file) continue;
    const b=document.createElement("button"),pic=new Image();
    pic.loading="lazy";pic.src="/api/assets/file/"+encodeURIComponent(im.file);
    b.append(pic,document.createTextNode(it.name||im.role||"參考圖"));
    b.onclick=async()=>{
      const role=$("assetRole").value;
      try{
        $("assetDialog").close();
        const res=await fetch(pic.src);
        if(!res.ok)throw Error("資產圖讀取失敗");
        const blob=await res.blob();
        const r=await api("/api/h3/media",{json:{file_name:im.file,data_b64:await fileB64(blob)}});
        if(shot()!==s||r.kind!=="image") throw Error("鏡頭已切換或素材無效");
        poster(r.name);
        change(()=>{
          s[role]=r.name;
          if(role==="first"){s.link=null;s.motion=false;}
          if(Object.hasOwn(roles,role))s[role+"Off"]=false;
        });
      }catch(e){notify(e.message)}
    };
    list.append(b);
  }
  if(!list.children.length)list.textContent="資產庫沒有圖片，可直接從本機選取。";
  $("assetDialog").showModal();
});

import { retakes } from "./retakes.js";
async function runRetakes(s,request,prev,model,limit){
  const d=$("retakeDialog"),status=$("retakeStatus"),controller=new AbortController(),signal=controller.signal;
  const original=snapshotRecipe(s,request,prev);
  let active,recipe;
  const cancel=()=>{
    if(signal.aborted)return;
    controller.abort();
    if(active)api(telaPath(active),{method:"DELETE"}).catch(()=>notify("已停止自動重拍，請檢查當前任務狀態"));
  };
  d.oncancel=e=>{e.preventDefault();cancel();};
  $("retakeStop").onclick=cancel;
  d.showModal();
  try{
    const result=await retakes({
      request,signal,limit,
      async submit(next,pass){
        if(shot()!==s)throw Error("已切換鏡頭");
        status.textContent="第 "+(pass+1)+" / "+(limit+1)+" 版 · 種子 "+next.seed;
        recipe={...structuredClone(original),model,request:next};
        change(()=>s.job={local:true,tela:true,ticket:next.ticket,recipe,started:Date.now()});
        await queue;
        signal.throwIfAborted();
        if(dirty||s!==shot()||s.job?.ticket!==next.ticket)throw Error("拍攝單未存妥");
        await api(endpoint,{json:next,timeout:60000});
        active=next;
        if(signal.aborted)await api(telaPath(next),{method:"DELETE"});
      },
      async receive(next){
        while(true){
          const r=await fetch(telaPath(next),{signal,cache:"no-store"});
          if(r.status!==202){
            if(!r.ok)throw Error((await r.json()).error||"無法取回本次成品");
            const blob=await r.blob();
            active=null;
            return blob;
          }
          await new Promise(resolve=>setTimeout(resolve,2500));
        }
      },
      async measure(file){
        status.textContent="比對最後 10 格…";
        const url=URL.createObjectURL(file);
        try{
          const rows=await sampleTail({in:0,out:original.shot.length},n=>grab(url,n));
          return sampleChanges(rows);
        }finally{URL.revokeObjectURL(url);}
      },
      async keep(next,blob,report){
        if(s!==shot()||s.job?.ticket!==next.ticket)throw Error("鏡頭已切換，請手動取回");
        recipe.tail=report;
        await addMedia(blob,"Tela "+next.seed+(report.still?" · 疑似停格":" · 有動作"),true,false,null,recipe);
        await queue;
        if(dirty||!s.assets?.some(a=>a.recipe?.request?.ticket===next.ticket))throw Error("本版未存妥，停止重拍");
      }
    });
    notify("已保留 "+result.length+" 版，"+(result.at(-1).still?"最後一版仍疑似停格。":"片尾有變化。")+"請從拍攝版本挑選。");
  }catch(e){
    if(!signal.aborted)throw e;
    notify("已停止自動重拍，已保存版本仍可使用。");
  }finally{
    $("retryLimit").value="0";
    d.close();
  }
}
