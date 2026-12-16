// 所有位置與剪點以 24 fps 整數格表示，結束格不含在內。
export const channels = ["x", "y", "width", "opacity", "volume"];
const uid = () => crypto.randomUUID();
const int = Number.isSafeInteger;
const limit = 12 * 3600 * 24;
const end = (c) => c.start + c.frames;
const bound = (v, min, max) => Number.isFinite(v) && v >= min && v <= max;
const fail = (msg) => {
  throw Error(msg);
};
const kinds = ["video", "audio"];
export function duration(p) {
  let n = p.clips.reduce((s, c) => s + c.out - c.in, 0);
  for (const t of p.tracks || []) for (const c of t.clips) n = Math.max(n, end(c));
  return n;
}
function checkValues(v) {
  if (
    !bound(v.width, 5, 100) ||
    !bound(v.x, 0, 100 - v.width + 1e-8) ||
    !bound(v.y, 0, 100 - v.width + 1e-8) ||
    !bound(v.opacity, 0, 1) ||
    !bound(v.volume, 0, 1)
  )
    fail("請檢查位置、寬度、透明度和音量");
}
export function checkTracks(p) {
  if (p.tracks == null) return;
  const media = new Map(p.shots.flatMap((s) => (s.assets || []).map((a) => [a.id, a])));
  const ids = new Set();
  const unique = (id) => {
    if (typeof id !== "string" || !id || ids.has(id)) fail("軌道或片段識別碼重複");
    ids.add(id);
  };
  if (!Array.isArray(p.tracks) || p.tracks.length > 32) fail("最多 32 條自由軌");
  let count = 0;
  for (const t of p.tracks) {
    unique(t.id);
    if (
      !kinds.includes(t.kind) ||
      !Array.isArray(t.clips) ||
      typeof t.name !== "string" ||
      ![t.locked, t.muted, t.hidden].every((v) => typeof v === "boolean")
    )
      fail("軌道資料無效");
    let until = 0;
    for (const c of [...t.clips].sort((a, b) => a.start - b.start)) {
      unique(c.id);
      const a = media.get(c.asset);
      if (!a || !int(a.length) || typeof c.name !== "string" || (t.kind === "video" && a.kind === "audio"))
        fail("軌道缺少相容素材");
      if (++count > 128) fail("自由軌最多 128 個片段");
      if (
        ![c.start, c.offset, c.frames, c.fade].every(int) ||
        c.frames < 1 ||
        c.offset < 0 ||
        c.start < 0 ||
        !bound(c.rate, 0.25, 4) ||
        end(c) > limit ||
        c.offset + Math.ceil(c.frames * c.rate - 1e-8) > a.length ||
        c.fade < 0 ||
        2 * c.fade > c.frames
      )
        fail("剪點超出來源或有效時間範圍");
      if (c.start < until) fail("同軌片段不能重疊，請移到空位或另一條軌道");
      until = end(c);
      checkValues(c);
      if (!Array.isArray(c.keys) || c.keys.length > 32) fail("每個片段最多 32 個關鍵影格");
      let last = -1;
      for (const k of c.keys) {
        if (!int(k.at) || k.at <= last || k.at >= c.frames) fail("關鍵影格須在片段內，且不可重複");
        last = k.at;
        checkValues(k);
      }
    }
  }
}
export function values(c, f) {
  const keys = c.keys,
    right = keys.findIndex((k) => k.at >= f);
  const b = keys.length ? keys[right < 0 ? keys.length - 1 : right] : c;
  const a = right > 0 ? keys[right - 1] : b;
  const u = a === b ? 0 : (f - a.at) / (b.at - a.at);
  return Object.fromEntries(channels.map((k) => [k, a[k] + (b[k] - a[k]) * u]));
}
export function sample(c, at) {
  const f = at - c.start;
  if (f < 0 || f >= c.frames) return null;
  const v = values(c, f);
  const gain = c.fade ? Math.min(1, f / c.fade, (c.frames - 1 - f) / c.fade) : 1;
  return { ...v, volume: v.volume * gain, opacity: v.opacity * gain, source: c.offset + f * c.rate };
}
export function newTrack(kind, name) {
  return { id: uid(), name, kind, muted: false, locked: false, hidden: false, clips: [] };
}
export function newClip(a, start) {
  return {
    id: uid(),
    name: a.name,
    asset: a.id,
    start,
    offset: 0,
    frames: a.length,
    rate: 1,
    fade: 0,
    keys: [],
    x: 0,
    y: 0,
    width: 100,
    opacity: 1,
    volume: 1,
  };
}
export function findClip(p, id) {
  for (const track of p.tracks || []) {
    const clip = track.clips.find((c) => c.id === id);
    if (clip) return { track, clip };
  }
}
function slice(c, l, r) {
  if (!int(l) || !int(r) || r <= l) fail("至少保留一格");
  const frames = r - l,
    keys = [];
  if (c.keys.length) {
    const times = new Set([l, ...c.keys.filter((k) => k.at >= l && k.at < r).map((k) => k.at), r - 1]);
    for (const f of times) keys.push({ at: f - l, ...values(c, f) });
  }
  return {
    ...c,
    start: c.start + l,
    offset: c.offset + Math.floor(l * c.rate + 1e-8),
    frames,
    keys,
    fade: Math.min(c.fade, Math.floor(frames / 2)),
  };
}
export function retime(c, rate) {
  if (!bound(rate, 0.25, 4)) fail("速度須為 0.25 到 4 倍");
  const frames = Math.floor((c.frames * c.rate + 1e-8) / rate);
  if (!frames) fail("變速後不足一格");
  const keys = c.keys.map((k) => ({ ...k, at: Math.round((k.at * (frames - 1)) / Math.max(1, c.frames - 1)) }));
  return { ...c, keys, frames, rate, fade: Math.min(c.fade, Math.floor(frames / 2)) };
}
// 對軌道副本驗證後才寫回，避免多選遇鎖時只移動一部分。
export function editTracks(p, a) {
  const tracks = structuredClone(p.tracks || []);
  const get = (id) => tracks.find((t) => t.id === id) || fail("請選擇軌道");
  const writable = (t) => (t.locked ? fail("軌道已鎖定") : t);
  const ids = [...new Set(a.ids || [a.id])];
  const clips = () =>
    ids.map((id) => {
      const found = findClip({ tracks }, id) || fail("請先選取片段");
      writable(found.track);
      return found;
    });
  let selection;
  switch (a.type) {
    case "addTrack":
      tracks.unshift(newTrack(a.kind, a.name));
      break;
    case "insert":
      writable(get(a.trackId)).clips.push(a.clip);
      selection = [a.clip.id];
      break;
    case "track": {
      const t = get(a.id);
      for (const k of ["muted", "locked", "hidden", "name"]) if (Object.hasOwn(a.patch, k)) t[k] = a.patch[k];
      break;
    }
    case "order": {
      const t = writable(get(a.id)),
        i = tracks.indexOf(t),
        j = i + a.delta;
      if (tracks[j]) {
        writable(tracks[j]);
        [tracks[i], tracks[j]] = [tracks[j], tracks[i]];
      }
      break;
    }
    case "removeTrack":
      tracks.splice(tracks.indexOf(writable(get(a.id))), 1);
      selection = [];
      break;
    case "move": {
      const list = clips(),
        origin = list[0]?.track;
      for (const { track, clip } of list) {
        if (a.trackId && a.trackId !== track.id) {
          const dest = writable(get(a.trackId));
          if (track.kind !== dest.kind || list.some((x) => x.track !== origin)) fail("跨軌移動限同類型且同一來源軌");
          track.clips.splice(track.clips.indexOf(clip), 1);
          dest.clips.push(clip);
        }
        clip.start += a.delta;
      }
      break;
    }
    case "trim": {
      const [{ clip }] = clips();
      Object.assign(
        clip,
        a.edge === "left" ? slice(clip, a.delta, clip.frames) : slice(clip, 0, clip.frames + a.delta),
      );
      break;
    }
    case "split": {
      const [{ track, clip }] = clips(),
        f = a.frame - clip.start;
      if (f <= 0 || f >= clip.frames) fail("請將播放頭移到片段內");
      const right = { ...slice(clip, f, clip.frames), id: uid() };
      Object.assign(clip, slice(clip, 0, f));
      track.clips.push(right);
      selection = [right.id];
      break;
    }
    case "replace": {
      const [{ clip }] = clips();
      Object.assign(clip, structuredClone(a.clip), { id: a.id });
      break;
    }
    case "delete":
    case "ripple": {
      for (const { track, clip } of clips().sort((a, b) => b.clip.start - a.clip.start)) {
        track.clips.splice(track.clips.indexOf(clip), 1);
        if (a.type === "ripple") for (const x of track.clips) if (x.start >= end(clip)) x.start -= clip.frames;
      }
      selection = [];
      break;
    }
    case "duplicate": {
      const list = clips();
      const delta = Math.max(...list.map((x) => end(x.clip))) - Math.min(...list.map((x) => x.clip.start));
      selection = list.map(({ track, clip }) => {
        const copy = { ...structuredClone(clip), id: uid(), start: clip.start + delta };
        track.clips.push(copy);
        return copy.id;
      });
      break;
    }
    default:
      fail("未知剪輯操作");
  }
  for (const t of tracks) t.clips.sort((x, y) => x.start - y.start);
  checkTracks({ ...p, tracks });
  p.tracks = tracks;
  return selection;
}

// 有字幕的區間把配樂降到三成，前後各用 6 格漸變，保留原素材。
export function duck(c, subtitles) {
  const intervals = [];
  for (const row of subtitles || []) {
    const begin = Math.max(0, row.start - c.start),
      last = Math.min(c.frames - 1, row.start + row.frames - 1 - c.start);
    if (begin > last) continue;
    const prev = intervals.at(-1);
    if (prev && begin <= prev.last + 12) prev.last = last;
    else intervals.push({ begin, last });
  }
  if (!intervals.length) fail("片段沒有涵蓋字幕");
  if (c.keys.length) fail("已有音量關鍵影格，請先移除或另選片段");
  const points = [];
  const add = (at, gain) => points.push({ at, ...values(c, at), volume: c.volume * gain });
  for (const { begin, last } of intervals) {
    if (begin > 0) add(Math.max(0, begin - 6), 1);
    add(begin, 0.3);
    if (last > begin) add(last, 0.3);
    if (last < c.frames - 1) add(Math.min(c.frames - 1, last + 6), 1);
  }
  return { ...c, keys: points };
}

// 兩個重疊片段交叉混音。上層畫面淡入／淡出，底層保持不透明。
export function dissolve(p, ids) {
  if (ids.length !== 2) fail("請按住 Ctrl 選兩個不同軌的重疊片段");
  const [a, b] = ids.map((id) => findClip(p, id)).sort((a, b) => a.clip.start - b.clip.start);
  if (
    a.track === b.track ||
    a.track.kind !== b.track.kind ||
    a.clip.start >= b.clip.start ||
    end(a.clip) >= end(b.clip) ||
    end(a.clip) - b.clip.start < 2
  )
    fail("請選同類型的兩條軌，前後片段要交錯至少兩格");
  if (a.track.locked || b.track.locked) fail("軌道已鎖定");
  if ([a, b].some(({ clip }) => clip.keys.length || clip.fade)) fail("請先移除既有關鍵影格與淡入淡出");
  const top = p.tracks.indexOf(a.track) < p.tracks.indexOf(b.track) ? a : b;
  for (const item of [a, b]) {
    const c = item.clip;
    c.keys = [b.clip.start, end(a.clip) - 1].map((at, j) => {
      const gain = item === a ? 1 - j : j;
      return {
        at: at - c.start,
        ...values(c, 0),
        volume: c.volume * gain,
        opacity: c.opacity * (item === top && item.track.kind === "video" ? gain : 1),
      };
    });
  }
}
