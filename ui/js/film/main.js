import { clipLevels } from "./film-levels.js";
import { createFilmShoot } from "./shoot.js";
import { joinPlayer } from "./join-player.js";
import { portraitPicker, portraitSamples, snapshot, cropPortrait } from "./portrait.js";
import { resolveMentions, motionCount, inspectJoin, sampleTail, sampleChanges, suggest, roles, inheritRefs, enabledRefs, roleImages, setRoleImages } from "./continuity.js";
import { filmJob, filmJobs } from "./local.js";
import { activeBoard, boardItems, castSheet, castPrompt } from "./h3-board.js";
import { mountBoard, roleList } from "./h3-board-ui.js";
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
  comfyMax,
  validate,
  split,
  adopt,
  fromLegacy,
  draft,
} from "./project.js";
import { workspace } from "./workspace.js";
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
  const image = posters.get(s.asset) || posters.get(s.first) || posters.get(s.poses?.[0]?.file) || posters.get(s.last);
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
const needsMP4=()=>project.seamMs&&clips().length>1||project.layers?.length||project.tracks?.some(t=>t.clips.length)||project.subtitles?.length||clips().some(c=>c.grade);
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
  $("emptyStage").hidden=!!(timer||s.asset||s.first||s.last||s.poses?.length||s.prompt||s.job||project.clips.length!==1||project.layers?.length||project.tracks?.length);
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
const paintClipLevels=clipLevels({shot,current,read:k=>pending.get(k)||db.media(k),change});
function render() {
  const s = shot(),
    c = current(),
    external = !!s.asset,
    prev = clips()[focusIndex - 1];
  frame = Math.max(0, Math.min(frame, (focusIndex===clips().length-1?duration(project)-before():len(c)) - 1));
  $("name").textContent = pad(focusIndex + 1) + "　" + s.title;
  // 分割、重排或從檔案開第一鏡之後，內部資產 ID 不是時間軸鏡號。
  $("shot").textContent = "鏡頭 " + pad(focusIndex + 1);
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
    el.classList.toggle("has-frame", !!(s[field] || src.asset));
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
  $("seamRow").hidden = clips().length<2;
  $("seamMs").value = String(project.seamMs||0);
  paintClipLevels();
  $("caption").value = c.caption;
  $("takes").hidden = false;
  $("versions").replaceChildren(...(s.assets || []).map((a) => new Option(a.name, a.id)));
  $("versions").value = s.asset || "";
  $("versions").hidden = !s.assets?.length;
  $("seconds").disabled = external || !!s.retakeWindow;
  $("export").disabled = !!needsMP4();
  $("export").title = needsMP4() ? "多軌、字幕、調色或剪點淡化請匯出 MP4" : "即時錄製 WebM";
  $("fetchTake").disabled = !s.origin?.file && !s.origin?.gallery && !s.job;
  $("returnRepair").hidden = !c.repair;
  $("stopShoot").hidden = !s.job?.local || !!s.assets?.some((a) => a.recipe?.request?.ticket === s.job.ticket);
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
// 選完字後瀏覽器不一定再送 input，要在這裡補排存檔。
$("prompt").addEventListener("compositionend", () => {
  clearTimeout(promptTimer);
  promptTimer = setTimeout(flushPrompt, 500);
});
$("prompt").onchange = flushPrompt;
$("motionSize").onchange = (e) => change(() => (shot().motionNative = e.target.checked));
$("link").onchange = (e) =>
  change(() => {
    const wasMotion = !!shot().motion;
    shot().motion = e.target.value === "2";
    if (settings(shot()).engine==="tela" && wasMotion!==shot().motion && !shot().asset) {
      // 沒指定過長度的鏡頭沿用原本的實拍格數，免得為了 22 格重疊多一次裁尾重編碼。
      const total=shot().length+(wasMotion?motionCount:0);
      if((total-5)%17===0&&total>2*motionCount)resizeShot(shot(),total-(shot().motion?motionCount:0));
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
  const n = Math.round(+e.target.value * fps),
    s = shot(),
    refs = clips().filter((c) => c.id === s.id);
  if (!(n >= 1 && n <= comfyMax)) return invalid("片長須為 0.05～149 秒");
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
    for (const s of p.shots) for (const k of [s.first, s.last, s.poses?.[0]?.file]) if (k) poster(k);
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
  if (t) await load(fresh(t));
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
      !s.last && !s.character && !s.scene && !s.prop && !s.h3Board && !s.telaMedia && !s.poses?.length && !s.parked?.poses && !s.slate && s.seed == null &&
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
$("seamMs").onchange = (e) => change(()=>{
  if(+e.target.value)project.seamMs=+e.target.value;else delete project.seamMs;
});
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
    for(const k of [...Object.keys(roles),"legacyRefs","aliases","moreRefs"])delete s[k];
    const refs = inheritRefs(prev);
    delete refs.h3Board;
    Object.assign(s, refs, {slate:prev.slate||""});
  });
});
const paintBoard = mountBoard({ shot, change, notify });
function renderRefs(s) {
  paintBoard(s);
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
      choose = document.createElement("button");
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
            setRoleImages(s, role, [name, ...roleImages(s, role).slice(1)]);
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
      row.append(roleList(s, role, pickImage, change), alias);
    }
    slots.append(row);
  }
}
$("startPrompt").onclick=()=>$("widePrompt").click();
$("startFrame").onclick=()=>pickImage("first");
$("startMovie").onclick=()=>$("importBtn").click();
function pickImage(field, index = 0) {
  const owner = shot(),
    input = $("picture"), grouped = Object.hasOwn(roles, field), existing = grouped ? roleImages(owner, field) : [];
  input.multiple = grouped && index === existing.length;
  input.onchange = async () => {
    const files = Array.from(input.files);
    input.value = "";
    if (!files.length) return;
    try {
      const names = [];
      for (const file of files) {
        const r = await api("/api/h3/media", {
          json: { file_name: file.name, data_b64: await fileB64(file) },
          timeout: 300000,
        });
        if (owner !== shot() || r.kind !== "image") throw Error("未套用圖片，請重新選取");
        names.push(r.name);
        poster(r.name);
      }
      if (grouped && roleImages(owner, field).join() !== existing.join()) throw Error("參考圖已變更，請重新選取");
      change(() => {
        if (grouped) {
          existing.splice(index, 1, ...names);
          setRoleImages(owner, field, existing);
          owner[field + "Off"] = false;
        } else owner[field] = names[0];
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
    const targets = single ? [shot()] : clips().map(source);
    if (targets.some(s => boardItems(s).length || activeBoard(s).live))
      throw Error("釘圖與混合影音只用於本機單鏡；另存長片前請先關閉素材板或停用這些素材");
    const sheets = targets.map(castSheet);
    if (sheets.some(sh => sh?.refmod) && sheets.some(sh => JSON.stringify(sh) !== JSON.stringify(sheets[0])))
      throw Error("長片鎖臉套用全片，請讓每鏡使用相同角色與鎖臉設定，或改用本機單鏡");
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
    chain.where="local";
    chain.review=false;
    chain.quality=({standard:"std",fast:"fast",high:"high"})[settings(targets[0]).quality];
    if(single){
      const seg=chain.segments[0],text=resolveMentions(seg.text,shot(),enabledRefs(shot()));
      if(text!==seg.text&&(chain.first||seg.last))throw Error("拍攝稿首尾幀與參考編號可能衝突，請直接用本機拍此鏡");
      seg.text=text;
    }
    if (sheets[0] && sheets.every(sh => JSON.stringify(sh) === JSON.stringify(sheets[0]))) chain.sheet = sheets[0];
    chain.segments.forEach((seg, i) => { seg.text = castPrompt(seg.text, sheets[i]); });
    const r = await api("/api/h3/chain/save", { json: { chain } });
    if (targets.every((s) => project.shots.includes(s))) {
      change(() => targets.forEach((s, index) => (s.job = { id: r.id, index, chainLocal:true, local:true })));
      await queue;
      if (dirty) return;
    }
    notify("已另存「" + chain.title + "」，按「本機拍長片」可開始。");
  });
async function scriptDesk(tab) {
  $("shootMenu").hidePopover();
  const { openScriptDesk } = await import("./script-desk.js");
  openScriptDesk({ project, focusIndex, tab });
}
action("scriptSheet", () => scriptDesk("sheet"));
action("scriptRuns", () => scriptDesk("runs"));
action("runChain",async()=>{
  const ref=shot().job;
  if(!ref?.chainLocal)throw Error("請先儲存本機拍攝稿");
  const saved=await api("/api/h3/chain/"+encodeURIComponent(ref.id));
  if(saved.where!=="local"||saved.running||saved.segments.some(x=>x.status==="done"||x.pending_take))return scriptDesk("runs");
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
    const from=ref.recipe?.upscale?.from;
    await addMedia(file,(from?"放大 "+ref.recipe.upscale.scale+" 倍-":"Tela-")+ref.ticket.slice(0,8)+".mp4",true,false,null,ref.recipe);
    // 還停在當初送去放大的那一版才換上，使用者中途改採別版就只收進版本列。
    const made=owner.assets.find(a=>a.recipe?.request?.ticket===ref.ticket);
    if(from && made && owner.asset===from && clips().filter(c=>c.id===owner.id).every(c=>c.out<=made.length)) {
      change(()=>adopt(project,owner,made));
      // 等存檔提示過去再說，不然會被「已存」蓋掉。
      setTimeout(()=>void queue.finally(()=>notify("放大完成，已換上。原片還在版本列，隨時能換回來。")));
    }
    return;
  }
  if (ref.ticket && ref.count > 1) {
    const rows = await filmJobs(api, ref);
    let added = 0;
    for (const row of rows.slice().reverse()) {
      const id = row.images?.find(x => !x.deleted)?.id;
      if (!id || owner.assets?.some(a => a.recipe?.request?.film_ticket === ref.ticket && a.recipe.gallery === id)) continue;
      const response = await fetch("/img/" + encodeURIComponent(id));
      if (!response.ok) throw Error("圖庫影片不存在：" + id);
      const file = await response.blob();
      if (owner !== shot() || owner.job !== ref) throw Error("鏡頭或任務已切換，請重新取回");
      const recipe = structuredClone(ref.recipe);
      recipe.gallery = id;
      recipe.request.seed = row.params.seed ?? recipe.request.seed;
      await addMedia(file, "分鏡-" + id + ".mp4", true, false, null, recipe);
      added++;
    }
    const error = rows.find(r => r.error)?.error;
    return notify("本批 " + ref.count + " 支，新增 " + added + " 個候選版本。" +
      (error || (rows.length < ref.count || rows.some(r => ["queued","running"].includes(r.status)) ? "其他版本完成後可再取回。" : "")));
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
    if (!offline && needsMP4()) throw Error("多軌、字幕、調色或剪點淡化請使用匯出 MP4");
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
/** 新作品直接帶入使用者自己的預設設定組；既有作品不受影響。 */
function fresh(name) {
  const p = create(name), setup = starter();
  if (!setup) return p;
  p.shots[0].setup = setup;
  if (setup.engine === "tela") p.clips[0].out = p.shots[0].length = 124;
  return p;
}
async function init() {
  await i18n.init();
  await db.open();
  const [last] = (await db.projects()).sort((a, b) => b.updated - a.updated);
  if (!last) await presetsReady;
  await load(last?.project || fresh("第一部作品"), last?.revision);
}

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
      if (!r.ok) throw Error("找不到參考素材 " + name);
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
      const media=/\.(mp4|wav)$/i.test(name);
      const r = await api("/api/h3/media", {
        json: { file_name: name, data_b64: await fileB64(blob), ...(media ? {max_secs:0,restore_film:true} : {}) },
        timeout: 300000,
      });
      if (media && !r.preserved) throw Error("伺服器尚未支援原樣還原參考影音，請更新後再試");
      if (r.kind !== (/\.mp4$/i.test(name) ? "video" : /\.wav$/i.test(name) ? "audio" : "image") || !r.name) throw Error("參考素材讀取失敗");
      return r.kind === "video" ? r : r.name;
    });
    const rev = await db.write(data.project, 0, data.blobs);
    await load(data.project, rev);
    if (data.flags) notify("這份作品帶了 " + data.flags + " 項自訂引擎參數或節點調整，已先關閉。需要的話到拍攝設定打開");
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
import { settings, storedSetup } from "./recipe.js";
import { directing } from "./directing.js";
import { mountFilmCheck } from "./film-check.js";
const endpoint = "/api/film/tela";
const advisor=mountAdvisor({api,shot,notify,go:()=>$("shoot").click(),apply:applyShotModel});
function applyShotModel(s,v){
  flushPrompt();
  if(s.asset||s.retakeWindow)throw Error("請選未裁切的待拍鏡頭");
  change(()=>{
    if(v.loras)setSetup(s,"loras",v.loras);
    if(!v.mode)return;
    setSetup(s,"engine",v.mode);
    if(v.mode==="comfy")s.setup.h3Model=v.h3Model;
    else {
      const now=settings(s);
      if(v.frames)resizeShot(s,v.frames);
      s.setup=storedSetup({...now,model:v.checkpoint,...(v.device===undefined?{}:{device:v.device}),...(v.size?{size:v.size}:{}),...(v.steps?{steps:v.steps}:{}),
        ...(v.spectral?{tune:{...now.tune,spectral:v.spectral}}:{})});
    }
    $("recipe").open=true;
  });
}
$("draftClose").onclick=()=>$("draftModal").close();
$("draftModal").onclose=()=>{$("draftPlayer").pause();$("draftPlayer").removeAttribute("src");$("draftPlayer").load()};

mountFilmCheck({button:"filmCheck",project:()=>project,focus:()=>focusIndex,videos,seek:(n)=>seek(before()+n),notify,action,enlarge:(s,how)=>enlarge(s,how)});
directing({project:()=>project,focus:()=>focusIndex,select,change,api,endpoint,action,videos,grab,flushPrompt});
const { enlarge, showSettings, resizeShot, setSetup, telaPath, watchTela, watchStory, starter, presetsReady } = createFilmShoot({
  action,
  addMedia,
  advisor,
  change,
  clips,
  current,
  endpoint,
  flushPrompt,
  key,
  load,
  notify,
  poster,
  save,
  shot,
  source,
  stop,
  videos,
  getProject: () => project,
  getFocusIndex: () => focusIndex,
  getGeneration: () => generation,
  getQueue: () => queue,
  getDirty: () => dirty,
  nextUid: () => uid++,
  resetView: () => {
    editing = mixing = false;
    frame = 0;
  },
});

let voicesPanel = null;
$("voicesOpen")?.addEventListener("click", async () => {
  const dlg = $("voicesDialog");
  if (!dlg) return;
  dlg.showModal();
  if (!voicesPanel) {
    const { mountVoicesPanel } = await import("./voices.js");
    voicesPanel = mountVoicesPanel($("voicesMount"), { apiFn: api, notify });
  } else {
    voicesPanel.refresh();
  }
});
$("voicesClose")?.addEventListener("click", () => $("voicesDialog")?.close());

// Same-origin parent only. A cold start first loads the last project; do not guess
// which shot it contains. Accept an explicit selection, not an arbitrary setup.
init().then(()=>{
  if(window.parent===window)return;
  window.paintDeckFilmModels = {
    current(){
      const s=shot(), cfg=settings(s);
      return {id:s.id,project:project.id,title:project.title,index:focusIndex+1,
        mode:cfg.engine,name:cfg.engine==="tela"?cfg.model:cfg.h3Model};
    },
    async choose({mode,name},target){
      const s=shot(), id=project.id;
      if(target?.project!==id || target.id!==s.id || !["tela","comfy"].includes(mode))
        throw Error("待拍鏡頭已切換，請重選底模。");
      if(s.asset||s.retakeWindow||s.job)throw Error("這一鏡已有素材或任務。請先選空白的待拍鏡頭。");
      if(document.querySelector("dialog[open]"))throw Error("請先關閉片場的對話框，再套用模型。");
      const ok=mode==="tela" ? (await api("/api/film/tela")).choices?.includes(name)
        : (await api("/api/h3/info")).local?.models?.includes(name);
      if(!ok)throw Error("這顆底模已不在清單內，請重新掃描。");
      if(project.id!==id||s!==shot()||s.asset||s.retakeWindow||s.job||!window.frameElement?.getClientRects().length)
        throw Error("已離開原鏡頭，未套用。");
      applyShotModel(s,mode==="tela"?{mode,checkpoint:name}:{mode,h3Model:name});
      if(shot()!==s||this.current().name!==name||this.current().mode!==mode)throw Error("鏡頭設定未通過檢查，請在片場確認。");
      window.dispatchEvent(new Event("paintdeck-models-changed"));
      await queue;
      if(dirty)throw Error("尚未存入作品，請在片場檢查儲存狀態。");
      notify("已套用到這一鏡 · "+name);
    }
  };
}).catch((e) => notify("開啟失敗 · " + e.message));
