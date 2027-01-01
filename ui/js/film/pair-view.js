// Compare two takes on the 24 fps edit timeline. Alignment belongs to this
// dialog only: never rewrite an asset, a trim or the prepared recipe.
import { fps } from "./project.js";

export function overlap(left, right, a = 0, b = 0) {
  if (![left, right, a, b].every(Number.isSafeInteger) || a < 0 || b < 0 || a >= left || b >= right)
    throw Error("對齊格要在各自的影片內，首格為 0");
  const at = Math.min(a, b);
  const count = at + Math.min(left - a, right - b);
  return { from: [a - at, b - at], at, count };
}

// Use visible shot positions. Engine request pins may include a 22-frame
// continuation lead-in, or the last frame of a trimmed render.
export function singlePose(asset) {
  const shot = asset?.recipe?.shot;
  if (shot?.length !== asset?.length || !Array.isArray(shot?.poses)) return null;
  const list = shot.poses.filter(p => p && !p.off && Number.isInteger(p.at) && p.at > 0 && p.at < shot.length - 1);
  return list.length === 1 ? list[0].at : null;
}

// Only use the saved take's source, never whatever happens to be on the next
// shooting board. Keep this entry out of the project, timeline and asset map.
export function comparisonSource(s) {
  const takes=s?.assets;
  if(!takes?.length)return null;
  const selected=takes.find(a=>a.id===s.asset)||takes[0];
  const m=selected.recipe?.shot?.telaMedia;
  if(m?.off || !Array.isArray(m?.items))return null;
  const guides=m.items.filter(i=>i&&!i.off&&["video","canvas","dub"].includes(i.role));
  if(guides.length!==1)return null;
  const f=guides[0];
  if(typeof f.name!=="string" || !/^h3_[a-f0-9]{1,128}(?:_full|_t[0-9]{1,10})?\.mp4$/.test(f.name))return null;
  const id="original:"+f.name;
  if(takes.some(a=>a.id===id))return null;
  const length=Number.isSafeInteger(f.frames)&&f.frames>0 ? f.frames : Math.round(f.secs*fps);
  if(!Number.isSafeInteger(length)||length<1||length>144000)return null;
  return {id,name:"原片 · "+(typeof f.label==="string"&&f.label?f.label:f.name),
    length, url:"/input/"+encodeURIComponent(f.name)};
}

export function mountPair({ active, shot, videos, stop, use }) {
  const $ = id => document.getElementById(id);
  const dialog = $("compareDialog"), holder = $("pair"), slider = $("pairSeek"), toggle = $("syncPlay");
  const marks = [$("markA"), $("markB")];
  let span, source = null, cols = [], run = 0, raf = 0, playing = false;
  function pause() {
    run++;
    playing = false;
    cancelAnimationFrame(raf);
    cols.forEach(c => c.video.pause());
    toggle.textContent = "同步播放";
  }
  function show(frame) {
    slider.value = frame;
    $("pairTime").textContent = "A " + (span.from[0]+frame) + "　B " + (span.from[1]+frame);
    $("pairPrev").disabled = frame === 0;
    $("pairNext").disabled = frame === span.count - 1;
  }
  function seek(n) {
    pause();
    const frame = Math.max(0, Math.min(span.count - 1, n));
    show(frame);
    cols.forEach(({video}, i) => {
      if (video.readyState >= 1) video.currentTime = (span.from[i] + frame + .5) / fps;
    });
  }
  function align(a, b) {
    pause();
    try {
      span = overlap(cols[0].take.length, cols[1].take.length, a, b);
    } catch (error) {
      $("pairMessage").textContent = error.message;
      return;
    }
    marks[0].value = a;
    marks[1].value = b;
    slider.max = span.count - 1;
    toggle.disabled = span.count < 2;
    $("pairMessage").textContent = (a || b ? "對齊 A " + a + " ↔ B " + b : "片頭同步") + " · 重疊 " + span.count + " 格";
    seek(span.at);
  }
  function listen() {
    cols.forEach(({video}, i) => {
      video.muted = $("pairListen").value !== String(i);
      video.playbackRate = Number($("pairRate").value);
    });
  }
  function load() {
    pause();
    const list = source ? [...active(),source] : active();
    for (const [i,c] of cols.entries()) {
      c.take = list.find(t => t.id === c.select.value);
      if (!c.take || (c.take !== source && !videos.has(c.take.id))) {
        dialog.close();
        return;
      }
      const a = c.take, seed = a.recipe?.request?.seed;
      c.info.textContent = a.length + " 格" + (Number.isSafeInteger(seed) ? " · 種子 " + seed : "");
      marks[i].max = a.length-1;
      c.video.onloadedmetadata = () => {
        if (cols[i] !== c) return;
        c.video.currentTime = (span.from[i] + Number(slider.value) + .5) / fps;
        listen();
      };
      c.pick.disabled = a === source;
      c.pick.textContent = a === source ? "僅供對照" : "採用此版";
      c.video.onerror = () => {
        if(cols[i]!==c)return;
        pause();
        $("pairMessage").textContent=a===source ? "讀不到原片，請從含原片的作品備份還原。" : "影片無法解碼";
      };
      c.video.src = a === source ? source.url : videos.get(a.id);
    }
    const pins = cols.map(c => singlePose(c.take));
    $("pairPin").hidden = pins.includes(null);
    $("pairPin").onclick = () => align(...pins);
    listen();
    align(0,0);
  }
  $("compare").onclick = () => {
    if(dialog.open)return;
    source=comparisonSource(shot());
    const list = source ? [...active(),source] : active();
    if(list.length < 2)return;
    stop();
    const first = (source && list.length===2) ? source : list.find(a => a.id === shot().asset) || list[0];
    $("pairListen").value = "";
    $("pairRate").value = "1";
    cols = [first, list.find(a => a !== first)].map((a,i) => {
      const el = document.createElement("div"), select = document.createElement("select");
      const video = document.createElement("video"), info = document.createElement("small");
      const row = document.createElement("div"), pick = document.createElement("button");
      select.setAttribute("aria-label", i ? "右側版本" : "左側版本");
      list.forEach((x,j) => select.add(new Option((i ? "B" : "A") + " ／ " + (x===source?"":"V"+(j+1)+" · ") + x.name, x.id)));
      select.value = a.id;
      select.onchange = load;
      video.muted = true;
      video.playsInline = true;
      video.preload = "auto";
      pick.textContent = "採用此版";
      pick.onclick = () => {
        const next = list.find(x => x.id === select.value);
        if(!next || next===source)return;
        dialog.close();
        use(next);
      };
      row.className = "pair-meta";
      row.append(info,pick);
      el.append(select,video,row);
      return { el, video, info, select, pick };
    });
    holder.replaceChildren(...cols.map(c => c.el));
    dialog.showModal();
    load();
  };
  $("closeCompare").onclick = () => dialog.close();
  dialog.onclose = () => {
    pause();
    for (const {video} of cols) {
      video.onloadedmetadata = video.onerror = null;
      video.removeAttribute("src");
      video.load();
    }
    source = null;
    cols = [];
    holder.replaceChildren();
  };
  $("pairListen").onchange = $("pairRate").onchange = listen;
  slider.oninput = () => seek(+slider.value);
  $("pairPrev").onclick = () => seek(+slider.value - 1);
  $("pairNext").onclick = () => seek(+slider.value + 1);
  $("pairReset").onclick = () => align(0,0);
  $("pairAlign").onclick = () => align(...marks.map(m => m.valueAsNumber));
  for (const m of marks) {
    m.oninput = pause;
    m.onkeydown = e => { if(e.key === "Enter") { e.preventDefault(); $("pairAlign").click(); } };
  }
  dialog.addEventListener("keydown", e => {
    if (e.target.matches("input,select,textarea") || e.ctrlKey || e.altKey || e.metaKey) return;
    if (!["ArrowLeft","ArrowRight"].includes(e.key)) return;
    e.preventDefault();
    seek(+slider.value + (e.key === "ArrowLeft" ? -1 : 1));
  });
  toggle.onclick = async () => {
    if (playing) return seek(+slider.value);
    if (+slider.value >= span.count - 1) seek(0);
    const token = ++run;
    playing = true;
    toggle.textContent = "暫停";
    const [a,b] = cols.map(c => c.video);
    try {
      await Promise.all([a.play(), b.play()]);
    } catch {
      if (run === token) {
        pause();
        $("pairMessage").textContent = "比較影片無法播放";
      }
      return;
    }
    function tick() {
      if (run !== token || !dialog.open) return;
      const elapsed = Math.max(0, a.currentTime * fps - span.from[0]);
      if (a.ended || b.ended || elapsed >= span.count - 1) {
        seek(span.count - 1);
        return;
      }
      const target = (span.from[1] + elapsed) / fps;
      if (!b.seeking && Math.abs(b.currentTime-target) > 1 / fps) b.currentTime = target;
      show(Math.floor(elapsed));
      raf = requestAnimationFrame(tick);
    }
    tick();
  };
}
