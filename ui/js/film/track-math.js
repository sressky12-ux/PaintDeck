// 繪匣多軌時間軸純數學運算：時間碼、尺規、淡入淡出、屬性求值、吸附、修剪邊界與重疊檢查

export const FPS = 24;
export const HEADER_WIDTH = 184;
export const SNAP_THRESHOLD_PX = 8;
export const MIN_ZOOM = 12;
export const MAX_ZOOM = 800;
export const DEFAULT_ZOOM = 96;

export const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
export const pad2 = (n) => String(Math.max(0, Math.floor(n))).padStart(2, "0");

/** 24fps 時間碼 MM:SS.FF */
export function formatTimecode(frame) {
  const f = Math.max(0, Math.round(Number(frame) || 0));
  const mins = Math.floor(f / (FPS * 60));
  const secs = Math.floor(f / FPS) % 60;
  const rem = f % FPS;
  return `${pad2(mins)}:${pad2(secs)}.${pad2(rem)}`;
}

/** 依目前每秒像素（zoom）計算尺規主刻與次刻間距（單位：格） */
export function rulerStep(zoom) {
  const z = clamp(Number(zoom) || DEFAULT_ZOOM, MIN_ZOOM, MAX_ZOOM);
  const pxPerFrame = z / FPS;
  const candidates = [
    { majorFrames: 6, minorFrames: 1, showFrames: true },
    { majorFrames: 12, minorFrames: 2, showFrames: true },
    { majorFrames: 24, minorFrames: 4, showFrames: false },
    { majorFrames: 48, minorFrames: 8, showFrames: false },
    { majorFrames: 120, minorFrames: 24, showFrames: false },
    { majorFrames: 240, minorFrames: 24, showFrames: false },
    { majorFrames: 360, minorFrames: 72, showFrames: false },
    { majorFrames: 720, minorFrames: 144, showFrames: false },
    { majorFrames: 1440, minorFrames: 240, showFrames: false },
  ];
  for (const c of candidates) {
    if (c.majorFrames * pxPerFrame >= 68) return c;
  }
  return candidates[candidates.length - 1];
}

/** 統一契約：淡入淡出係數 min(1, local/fade, (frames-1-local)/fade) */
export function fadeFactor(clip, localFrame) {
  const fade = Number(clip?.fade) || 0;
  const frames = Math.max(1, Number(clip?.frames) || 1);
  if (fade <= 0) return 1;
  const local = clamp(Number(localFrame) || 0, 0, frames - 1);
  return clamp(Math.min(1, local / fade, (frames - 1 - local) / fade), 0, 1);
}

/** 統一契約：關鍵影格插值（無則靜態，非空依 at 排序，前後端保持，兩點線性） */
export function evalClipProp(clip, localFrame, prop) {
  const fallback = Number.isFinite(clip?.[prop]) ? clip[prop] : prop === "opacity" || prop === "volume" ? 1 : 0;
  const keys = clip?.keys;
  if (!Array.isArray(keys) || keys.length === 0) return fallback;
  const valid = [];
  for (const k of keys) {
    if (k && Number.isFinite(k.at) && Number.isFinite(k[prop])) valid.push(k);
  }
  if (!valid.length) return fallback;
  valid.sort((a, b) => a.at - b.at);
  if (localFrame <= valid[0].at) return valid[0][prop];
  const last = valid[valid.length - 1];
  if (localFrame >= last.at) return last[prop];
  for (let i = 0; i < valid.length - 1; i++) {
    const a = valid[i];
    const b = valid[i + 1];
    if (localFrame >= a.at && localFrame <= b.at) {
      if (b.at === a.at) return b[prop];
      const t = (localFrame - a.at) / (b.at - a.at);
      return a[prop] + (b[prop] - a[prop]) * t;
    }
  }
  return fallback;
}

/** 收集 p.shots[].assets 索引 */
export function collectAssets(p) {
  const map = new Map();
  for (const s of p?.shots || []) {
    for (const a of s?.assets || []) {
      if (a && typeof a.id === "string") map.set(a.id, a);
    }
  }
  return map;
}

/** 計算主片參考區間、最長軌尾與時間軸像素尺寸 */
export function computeTimelineMetrics(p, frame, zoom) {
  const z = clamp(Number(zoom) || DEFAULT_ZOOM, MIN_ZOOM, MAX_ZOOM);
  const pxPerFrame = z / FPS;
  const shotMap = new Map((p?.shots || []).map((s) => [s.id, s]));
  const mainClips = [];
  let mainLen = 0;
  for (const c of p?.clips || []) {
    const frames = Math.max(0, (Number(c?.out) || 0) - (Number(c?.in) || 0));
    if (frames <= 0) continue;
    mainClips.push({
      clip: c,
      shot: shotMap.get(c.id) || null,
      start: mainLen,
      frames,
    });
    mainLen += frames;
  }
  let maxTrackEnd = 0;
  for (const t of p?.tracks || []) {
    for (const c of t?.clips || []) {
      const end = Math.max(0, Number(c?.start) || 0) + Math.max(1, Number(c?.frames) || 1);
      if (end > maxTrackEnd) maxTrackEnd = end;
    }
  }
  let maxLayerEnd = 0;
  for (const l of p?.layers || []) {
    const end = Math.max(0, Number(l?.start) || 0) + Math.max(0, Number(l?.frames) || 0);
    if (end > maxLayerEnd) maxLayerEnd = end;
  }
  const subtitles = [];
  let maxSubEnd = 0;
  if (Array.isArray(p?.subtitles)) {
    for (const sub of p.subtitles) {
      if (!sub || !Number.isFinite(sub.start) || !Number.isFinite(sub.frames)) continue;
      const start = Math.max(0, Math.round(sub.start));
      const frames = Math.max(1, Math.round(sub.frames));
      const text = typeof sub.text === "string" ? sub.text : "";
      subtitles.push({ start, frames, text });
      if (start + frames > maxSubEnd) maxSubEnd = start + frames;
    }
  }
  const curFrame = Math.max(0, Math.round(Number(frame) || 0));
  const contentEnd = Math.max(mainLen, maxTrackEnd, maxLayerEnd, maxSubEnd, FPS);
  const padFrames = Math.max(FPS * 2, Math.ceil(160 / pxPerFrame));
  const totalFrames = Math.max(contentEnd, curFrame + 1) + padFrames;
  const timelineWidth = Math.max(320, Math.ceil(totalFrames * pxPerFrame));
  return {
    mainClips,
    mainLen,
    maxTrackEnd,
    subtitles,
    contentEnd,
    totalFrames,
    zoom: z,
    pxPerFrame,
    timelineWidth,
  };
}

/** 收集所有磁吸目標格點（0、播放頭、主片剪點、字幕首尾、其餘未移動片段的首尾） */
export function collectSnapTargets(p, excludeIds, playheadFrame) {
  const exclude = excludeIds instanceof Set ? excludeIds : new Set(excludeIds || []);
  const points = new Set([0]);
  if (Number.isFinite(playheadFrame) && playheadFrame >= 0) {
    points.add(Math.round(playheadFrame));
  }
  let acc = 0;
  for (const c of p?.clips || []) {
    const len = Math.max(0, (Number(c?.out) || 0) - (Number(c?.in) || 0));
    acc += len;
    points.add(acc);
  }
  if (Array.isArray(p?.subtitles)) {
    for (const sub of p.subtitles) {
      if (!sub || !Number.isFinite(sub.start) || !Number.isFinite(sub.frames)) continue;
      const start = Math.max(0, Math.round(sub.start));
      const frames = Math.max(1, Math.round(sub.frames));
      points.add(start);
      points.add(start + frames);
    }
  }
  for (const t of p?.tracks || []) {
    for (const c of t?.clips || []) {
      if (!c || exclude.has(c.id)) continue;
      const start = Math.max(0, Math.round(Number(c.start) || 0));
      const frames = Math.max(1, Math.round(Number(c.frames) || 1));
      points.add(start);
      points.add(start + frames);
    }
  }
  return Array.from(points).sort((a, b) => a - b);
}

/** 計算片段移動時的磁吸結果（保證所有移動片段 start >= 0） */
export function snapMoveDelta(clipsToMove, rawDelta, snapTargets, pxPerFrame, snapEnabled) {
  if (!clipsToMove?.length) return { delta: 0, snappedFrame: null };
  let minStart = Infinity;
  for (const c of clipsToMove) {
    if (c.start < minStart) minStart = c.start;
  }
  const minDelta = -minStart;
  let delta = Math.max(minDelta, Math.round(rawDelta));
  if (!snapEnabled || !snapTargets?.length || !pxPerFrame) {
    return { delta, snappedFrame: null };
  }
  const threshFrames = SNAP_THRESHOLD_PX / pxPerFrame;
  let bestDist = threshFrames + 1e-6;
  let bestDelta = delta;
  let snappedFrame = null;

  for (const c of clipsToMove) {
    const edges = [c.start + delta, c.start + c.frames + delta];
    for (const edgePos of edges) {
      for (const target of snapTargets) {
        const diff = target - edgePos;
        const dist = Math.abs(diff);
        if (dist < bestDist) {
          const candDelta = delta + diff;
          if (candDelta >= minDelta) {
            bestDist = dist;
            bestDelta = candDelta;
            snappedFrame = target;
          }
        }
      }
    }
  }
  return { delta: Math.round(bestDelta), snappedFrame };
}

/** 依統一契約計算單端裁切邊界（含 rate、ceil(frames*rate)、同軌不重疊） */
export function computeTrimBounds(track, clip, edge, assetLength) {
  const start = Math.max(0, Math.round(Number(clip.start) || 0));
  const frames = Math.max(1, Math.round(Number(clip.frames) || 1));
  const offset = Math.max(0, Math.round(Number(clip.offset) || 0));
  const rate = clamp(Number(clip.rate) || 1, 0.25, 4);
  const end = start + frames;
  const hasLen = Number.isFinite(assetLength) && assetLength > 0;
  const others = (track?.clips || []).filter((c) => c && c.id !== clip.id);

  if (edge === "left") {
    let prevEnd = 0;
    for (const o of others) {
      const oEnd = o.start + o.frames;
      if (oEnd <= start && oEnd > prevEnd) prevEnd = oEnd;
    }
    const maxDelta = frames - 1;
    let minDelta = Math.max(-start, prevEnd - start, -Math.floor(offset / rate));
    if (hasLen) {
      // 確保向左延伸後新 offset + ceil(newFrames * rate) <= assetLength
      while (minDelta < 0) {
        const newFrames = frames - minDelta;
        const newOffset = Math.max(0, offset + Math.floor(minDelta * rate + 1e-8));
        if (newOffset + Math.ceil(newFrames * rate - 1e-8) <= assetLength) break;
        minDelta++;
      }
    }
    return { minDelta: Math.min(minDelta, maxDelta), maxDelta };
  }

  // edge === "right"
  let nextStart = Infinity;
  for (const o of others) {
    if (o.start >= end && o.start < nextStart) nextStart = o.start;
  }
  const minDelta = 1 - frames;
  let maxDelta = Number.isFinite(nextStart) ? nextStart - end : Infinity;
  if (hasLen) {
    const avail = Math.max(0, Math.floor(assetLength) - offset);
    let maxFrames = Math.max(1, Math.floor(avail / rate));
    while (maxFrames > 1 && Math.ceil(maxFrames * rate - 1e-8) > avail) maxFrames--;
    while (Math.ceil((maxFrames + 1) * rate - 1e-8) <= avail) maxFrames++;
    maxDelta = Math.min(maxDelta, Math.max(minDelta, maxFrames - frames));
  }
  return { minDelta, maxDelta: Math.max(minDelta, maxDelta) };
}

/** 計算裁切磁吸與邊界夾限 */
export function snapTrimDelta(track, clip, edge, rawDelta, assetLength, snapTargets, pxPerFrame, snapEnabled) {
  const { minDelta, maxDelta } = computeTrimBounds(track, clip, edge, assetLength);
  let delta = clamp(Math.round(rawDelta), minDelta, maxDelta);
  if (!snapEnabled || !snapTargets?.length || !pxPerFrame) {
    return { delta, snappedFrame: null };
  }
  const baseEdge = edge === "left" ? clip.start : clip.start + clip.frames;
  const proposed = baseEdge + delta;
  const threshFrames = SNAP_THRESHOLD_PX / pxPerFrame;
  let bestDist = threshFrames + 1e-6;
  let bestDelta = delta;
  let snappedFrame = null;

  for (const target of snapTargets) {
    const diff = target - proposed;
    const dist = Math.abs(diff);
    if (dist < bestDist) {
      const cand = delta + diff;
      if (cand >= minDelta && cand <= maxDelta) {
        bestDist = dist;
        bestDelta = cand;
        snappedFrame = target;
      }
    }
  }
  return { delta: Math.round(bestDelta), snappedFrame };
}

/** 檢查移動片段在目標軌上是否會與非移動片段重疊 */
export function hasTrackOverlap(track, movingIds, delta, incomingClips = null) {
  if (!track) return false;
  const movingSet = movingIds instanceof Set ? movingIds : new Set(movingIds || []);
  const statics = (track.clips || []).filter((c) => !movingSet.has(c.id));
  const moved = (incomingClips || (track.clips || []).filter((c) => movingSet.has(c.id))).map((c) => ({
    id: c.id,
    start: c.start + delta,
    end: c.start + delta + c.frames,
  }));
  for (const m of moved) {
    if (m.start < 0) return true;
    for (const s of statics) {
      if (m.start < s.start + s.frames && m.end > s.start) return true;
    }
  }
  // 多選片段彼此之間檢查
  for (let i = 0; i < moved.length; i++) {
    for (let j = i + 1; j < moved.length; j++) {
      if (moved[i].start < moved[j].end && moved[i].end > moved[j].start) return true;
    }
  }
  return false;
}
