import {
  duck,
  dissolve,
  duration,
  editTracks,
  findClip,
  newClip,
  newTrack,
  retime,
  sample,
  values,
  checkTracks,
} from "./tracks.js";
import { clearTrackCache, renderTracks, updatePlayhead } from "./track-view.js";
import { fps, id } from "./project.js";

const $ = (k) => document.getElementById(k);
async function probe(file, kind) {
  const v = document.createElement("video"),
    url = URL.createObjectURL(file);
  try {
    await new Promise((ok, fail) => {
      v.onloadedmetadata = ok;
      v.onerror = () => fail(Error("無法讀取 " + file.name));
      v.src = url;
    });
    const length = Math.floor(v.duration * fps + 0.0001);
    if (!Number.isSafeInteger(length) || length < 1 || (kind === "video" && !v.videoWidth))
      throw Error("素材長度或類型不符 " + file.name);
    return { id: id(), length, name: file.name, kind, prompt: "" };
  } finally {
    v.removeAttribute("src");
    v.load();
    URL.revokeObjectURL(url);
  }
}

export function multitrack({ project, time, seek, stop, change, notify, videos, register, main }) {
  let selected = [],
    target = "",
    opened = false;
  const players = new Map(),
    host = $("trackView");
  const get = (id) => findClip(project(), id);
  const current = () => project().tracks?.find((t) => t.id === target);
  function pause() {
    for (const v of players.values()) v.pause();
  }
  function sync(playing) {
    const at = time(),
      active = new Set();
    if (opened) updatePlayhead(host, at);
    for (const [i, t] of (project().tracks || []).entries()) {
      for (const c of t.clips) {
        const q = sample(c, at),
          url = videos.get(c.asset);
        if (!q || !url) continue;
        active.add(c.id);
        let v = players.get(c.id);
        if (!v) {
          v = document.createElement(t.kind);
          v.playsInline = true;
          v.onerror = () => {
            if (players.get(c.id) === v) notify("無法預覽 " + c.name);
          };
          players.set(c.id, v);
          $("trackOverlay").append(v);
        }
        if (v.src !== url) v.src = url;
        v.volume = Math.min(1, Math.max(0, q.volume));
        v.muted = t.muted;
        v.playbackRate = c.rate;
        if (t.kind === "video")
          Object.assign(v.style, {
            zIndex: 32 - i,
            left: q.x + "%",
            top: q.y + "%",
            width: q.width + "%",
            height: q.width + "%",
            opacity: t.hidden ? 0 : q.opacity,
          });
        if (!playing || v.ended || Math.abs(v.currentTime - q.source / fps) > 0.1)
          v.currentTime = (Math.floor(q.source) + (playing ? 0 : 0.5)) / fps;
        if (playing && v.paused && !v.ended)
          v.play().catch((e) => {
            if (e.name !== "AbortError") notify("無法播放 " + c.name);
          });
      }
    }
    for (const [k, v] of players)
      if (!active.has(k)) {
        players.delete(k);
        v.pause();
        v.removeAttribute("src");
        v.load();
        v.remove();
      }
  }
  function dropTarget(e){
    const lane=e.target.closest(".tv-lane[data-track-id]");
    return lane&&e.dataTransfer.types.includes("application/x-paintdeck-take")?lane:null;
  }
  host.addEventListener("dragover",e=>{
    if(dropTarget(e)){e.preventDefault();e.dataTransfer.dropEffect="copy";}
  });
  host.addEventListener("drop",e=>{
    const lane=dropTarget(e);
    if(!lane)return;
    e.preventDefault();
    const id=e.dataTransfer.getData("application/x-paintdeck-take");
    const a=project().shots.flatMap(s=>s.assets||[]).find(a=>a.id===id);
    if(!a)return;
    const start=Math.max(0,Math.round((e.clientX-lane.getBoundingClientRect().left)*24/Number($("trackZoom").value)));
    edit({type:"insert",trackId:lane.dataset.trackId,clip:newClip(a,start)});
  });
  function controls() {
    const list = $("trackList"),
      tracks = project().tracks || [];
    if (!current()) target = tracks[0]?.id || "";
    list.replaceChildren(...tracks.map((t) => new Option((t.kind === "audio" ? "♫ " : "▣ ") + t.name, t.id)));
    list.value = target;
    for (const k of ["trackImport", "dropTrack"]) $(k).disabled = !current() || current().locked;
    for (const k of ["inspect", "cutTrack"]) $(k).disabled = selected.length !== 1;
    for (const k of ["eraseTrack", "ripple", "cloneTrack"]) $(k).disabled = !selected.length;
    $("crossMix").disabled = selected.length !== 2;
    $("duckMusic").disabled =
      selected.length !== 1 || get(selected[0])?.track.kind !== "audio" || !project().subtitles?.length;
    $("trackHelp").textContent = selected.length
      ? "已選 " + selected.length + " 段 · Alt＋方向鍵微調一格"
      : "新增軌道後匯入素材，雙擊片段調整速度和關鍵影格";
  }
  function select(ids) {
    selected.splice(0, selected.length, ...ids.filter((k) => get(k)));
    if (selected.length) target = get(selected[0]).track.id;
    const found=selected.length===1 && get(selected[0]);
    const panel=$("trackContext");
    panel.hidden=!found;
    if(found){
      const {track,clip}=found;
      const b=document.createElement("button");
      b.textContent=track.kind==="audio"?"調整音量與速度":"位置、速度與關鍵影格";
      b.disabled=track.locked;
      b.onclick=()=>inspect(clip.id);
      panel.replaceChildren(track.name+" / "+clip.name+" · "+clip.frames+" 格",b);
    }
    controls();
  }
  function edit(a) {
    change(() => {
      selected = editTracks(project(), a) ?? selected;
    });
  }
  function render() {
    $("multiPanel").hidden = !opened;
    $("multi").setAttribute("aria-expanded", String(opened));
    document.body.classList.toggle("multi", opened);
    if (!opened) {
      $("trackContext").hidden=true;
      host.replaceChildren();
      return;
    }
    select(selected);
    renderTracks(host, project(), {
      frame: time(),
      selected,
      zoom: +$("trackZoom").value,
      snap: $("magnet").checked,
      url: (k) => videos.get(k),
      seek: (n) => {
        stop();
        seek(Math.min(duration(project()) - 1, n));
      },
      select,
      edit,
      inspect,
    });
  }
  function reset() {
    clearTrackCache();
    selected = [];
    target = "";
    opened = !!project().tracks?.length;
  }
  $("multi").onclick = () => {
    stop();
    opened = !opened;
    selected = [];
    render();
  };
  $("trackList").onchange = (e) => {
    target = e.target.value;
    selected = [];
    render();
  };
  $("magnet").onchange = $("trackZoom").oninput = render;
  function add(kind) {
    const p = project(),
      n = (p.tracks || []).filter((t) => t.kind === kind).length + 1;
    const t = newTrack(kind, (kind === "audio" ? "音訊 " : "影片 ") + n);
    (p.tracks ??= []).unshift(t);
    target = t.id;
    selected = [];
    return t;
  }
  $("newVideo").onclick = () => change(() => add("video"));
  $("newAudio").onclick = () => change(() => add("audio"));
  $("dropTrack").onclick = () => {
    if (current() && (!current().clips.length || confirm("移除整條軌道及其中的片段？可復原。")))
      edit({ type: "removeTrack", id: target });
  };
  for (const [k, kind] of [
    ["copyMain", "video"],
    ["detach", "audio"],
  ])
    $(k).onclick = () =>
      change(() => {
        const { c, s, start } = main();
        if (!s.asset) throw Error("請先為主片選取影片");
        const a = s.assets.find((a) => a.id === s.asset),
          t = add(kind);
        const clip = { ...newClip(a, start), offset: c.in, frames: c.out - c.in, volume: 0 };
        if (kind === "audio") {
          clip.volume = c.volume;
          c.volume = 0;
        } else Object.assign(clip, { width: 36, x: 61, y: 4 });
        selected = editTracks(project(), { type: "insert", trackId: t.id, clip });
      });
  const input = $("trackFile");
  $("trackImport").onclick = () => {
    stop();
    input.accept = current().kind === "audio" ? "audio/*" : "video/*";
    input.value = "";
    input.click();
  };
  input.onchange = async () => {
    const p = project(),
      t = current(),
      files = [...input.files];
    input.value = "";
    if (!files.length || !t) return;
    let pos = time();
    try {
      const entries = [];
      for (const file of files) entries.push(await probe(file, t.kind));
      if (project() !== p || current() !== t) throw Error("軌道已變更，請重新匯入");
      change(() => {
        if (t.locked) throw Error("軌道已鎖定");
        const clips = entries.map((a) => {
          const c = newClip(a, pos);
          pos += a.length;
          return c;
        });
        t.clips.push(...clips);
        t.clips.sort((a, b) => a.start - b.start);
        entries.forEach((a, i) => register(a, files[i], false));
        checkTracks(p);
        entries.forEach((a, i) => register(a, files[i], true));
        selected = clips.map((c) => c.id);
      });
    } catch (e) {
      notify(e.message);
    }
  };
  for (const [k, type] of Object.entries({
    cutTrack: "split",
    cloneTrack: "duplicate",
    eraseTrack: "delete",
    ripple: "ripple",
  }))
    $(k).onclick = () => edit({ type, ids: selected, frame: time() });
  $("crossMix").onclick = () => change(() => dissolve(project(), selected));
  $("duckMusic").onclick = () =>
    change(() => {
      const { clip } = get(selected[0]);
      editTracks(project(), { type: "replace", id: clip.id, clip: duck(clip, project().subtitles) });
    });
  $("inspect").onclick = () => inspect(selected[0]);
  function key(e) {
    if (!opened || !selected.length) return false;
    if (e.altKey && ["ArrowLeft", "ArrowRight"].includes(e.key))
      edit({ type: "move", ids: selected, delta: e.key === "ArrowLeft" ? -1 : 1 });
    else if (e.key === "Delete") $(e.shiftKey ? "ripple" : "eraseTrack").click();
    else if (e.ctrlKey && e.key === "d") $("cloneTrack").click();
    else if (!e.ctrlKey && e.key.toLowerCase() === "s") $("cutTrack").click();
    else return false;
    return true;
  }
  function inspect(id) {
    stop();
    const found = get(id);
    if (!found || found.track.locked) return notify("請先選取未鎖定的片段");
    const { track, clip } = found,
      form = $("clipForm"),
      dialog = $("trackInspector"),
      at = $("keyAt");
    let draft = structuredClone(clip);
    const fields = {},
      visual = track.kind === "video";
    $("clipName").textContent = clip.name;
    $("clipError").textContent = "";
    $("clipFields").replaceChildren();
    const channels = visual ? ["volume", "x", "y", "width", "opacity"] : ["volume"];
    for (const [name, label, min, max, step] of [
      ["start", "起始格", 0],
      ["offset", "素材入點", 0],
      ["frames", "播放格數", 1],
      ["rate", "倍速", 0.25, 4, 0.01],
      ["fade", "淡入淡出格數", 0],
      ["volume", "音量", 0, 1, "any"],
      ["x", "左位置 %", 0, 100, "any"],
      ["y", "上位置 %", 0, 100, "any"],
      ["width", "寬度 %", 5, 100, "any"],
      ["opacity", "不透明度", 0, 1, "any"],
    ]) {
      if (!visual && ["x", "y", "width", "opacity"].includes(name)) continue;
      const l = document.createElement("label"),
        input = document.createElement("input");
      Object.assign(input, { name, type: "number", min, step: step || 1, required: true, value: draft[name] });
      if (max !== undefined) input.max = max;
      l.append(label, input);
      $("clipFields").append(l);
      fields[name] = input;
    }
    function show(f) {
      at.max = draft.frames - 1;
      at.value = Math.max(0, Math.min(+at.max, f));
      const v = values(draft, +at.value);
      for (const k of channels) fields[k].value = v[k];
      $("keyRemove").disabled = !draft.keys.some((k) => k.at === +at.value);
      $("keyList").replaceChildren(
        ...draft.keys.map((k) => {
          const b = document.createElement("button");
          b.type = "button";
          b.textContent = "◆ " + k.at;
          b.onclick = () => show(k.at);
          return b;
        }),
      );
    }
    function record() {
      const f = +at.value,
        v = values(draft, f);
      for (const k of channels) v[k] = fields[k].valueAsNumber;
      draft.keys = draft.keys
        .filter((k) => k.at !== f)
        .concat({ at: f, ...v })
        .sort((a, b) => a.at - b.at);
      show(f);
    }
    $("keyAdd").onclick = () => {
      if (form.reportValidity()) record();
    };
    $("keyRemove").onclick = () => {
      draft.keys = draft.keys.filter((k) => k.at !== +at.value);
      show(+at.value);
    };
    at.onchange = () => show(+at.value);
    fields.frames.onchange = () => {
      if (fields.frames.validity.valid) {
        draft.frames = +fields.frames.value;
        at.max = draft.frames - 1;
      }
    };
    fields.rate.onchange = () => {
      try {
        const ratio = draft.rate / +fields.rate.value;
        draft = retime(draft, +fields.rate.value);
        fields.frames.value = draft.frames;
        fields.fade.value = draft.fade;
        show(Math.round(+at.value * ratio));
      } catch (e) {
        fields.rate.value = draft.rate;
        $("clipError").textContent = e.message;
      }
    };
    form.onsubmit = (e) => {
      e.preventDefault();
      try {
        if (get(id)?.clip !== clip) throw Error("片段已變更，請重新開啟");
        const v = values(draft, +at.value);
        if (draft.keys.length && channels.some((k) => v[k] !== +fields[k].value)) record();
        for (const [k, input] of Object.entries(fields))
          if (!draft.keys.length || !channels.includes(k)) draft[k] = +input.value;
        const a = { type: "replace", id, clip: draft };
        editTracks({ ...project() }, a);
        dialog.close();
        edit(a);
      } catch (e) {
        $("clipError").textContent = e.message;
      }
    };
    $("clipCancel").onclick = () => dialog.close();
    show(time() - clip.start);
    dialog.showModal();
  }
  return { render, reset, sync, pause, key };
}
