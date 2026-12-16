// 繪匣影音工作台 · 獨立多軌時間軸 UI 元件（純 ES 模組，不修改主程式與資料本體）
// 匯出 renderTracks(host, p, ctx) 與 updatePlayhead(host, frame)

export const FPS = 24;
export const HEADER_WIDTH = 184;
export const SNAP_THRESHOLD_PX = 8;

const MIN_ZOOM = 12;
const MAX_ZOOM = 800;
const DEFAULT_ZOOM = 96;
const TILE_W = 74;
const TILE_H = 50;
const MAX_CANVAS_CSS_W = 1600;
const MAX_VIDEO_CONCURRENCY = 2;
const MAX_THUMB_CACHE = 300;
const MAX_AUDIO_CONCURRENCY = 2;
const MAX_WAVE_CACHE = 64;
const WAVE_PEAKS_PER_SEC = 100;
const DRAG_THRESHOLD_PX = 3;
const DBLCLICK_MS = 380;
const DBLCLICK_DIST_PX = 6;
const VIDEO_SEEK_TIMEOUT_MS = 8000;

const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
const pad2 = (n) => String(Math.max(0, Math.floor(n))).padStart(2, "0");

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

/* ═══════════════════════════════════════════════════════════════════════════
   限併發快取管理（影片連續縮圖 + 音訊波形峰值）
   ═══════════════════════════════════════════════════════════════════════════ */

function lruGet(map, key) {
  if (!map.has(key)) return undefined;
  const val = map.get(key);
  map.delete(key);
  map.set(key, val);
  return val;
}

function lruSet(map, key, val, limit) {
  if (map.has(key)) map.delete(key);
  map.set(key, val);
  while (map.size > limit) {
    const oldest = map.keys().next().value;
    map.delete(oldest);
  }
}

class ThumbManager {
  constructor() {
    this.cache = new Map(); // `${url}#f${qFrame}` -> HTMLCanvasElement
    this.failedUrls = new Set();
    this.pendingByUrl = new Map(); // url -> Map<qFrame, { qFrame, timeSec, waiters: [] }>
    this.urlQueue = [];
    this.activeWorkers = 0;
    this.activeUrls = new Set();
  }

  key(url, qFrame) {
    return `${url}#f${qFrame}`;
  }

  get(url, qFrame) {
    return lruGet(this.cache, this.key(url, qFrame));
  }

  request(url, qFrame, timeSec, isAlive, onReady) {
    if (!url || this.failedUrls.has(url) || typeof document === "undefined") return;
    const hit = this.get(url, qFrame);
    if (hit) {
      onReady(hit);
      return;
    }
    let bucket = this.pendingByUrl.get(url);
    if (!bucket) {
      bucket = new Map();
      this.pendingByUrl.set(url, bucket);
      if (!this.activeUrls.has(url)) this.urlQueue.push(url);
    }
    let entry = bucket.get(qFrame);
    if (!entry) {
      entry = { qFrame, timeSec, waiters: [] };
      bucket.set(qFrame, entry);
    }
    entry.waiters.push({ isAlive, onReady });
    this._pump();
  }

  _pump() {
    while (this.activeWorkers < MAX_VIDEO_CONCURRENCY && this.urlQueue.length > 0) {
      const url = this.urlQueue.shift();
      const bucket = this.pendingByUrl.get(url);
      if (!bucket || bucket.size === 0 || this.activeUrls.has(url)) continue;
      this.activeWorkers++;
      this.activeUrls.add(url);
      this._runWorker(url).finally(() => {
        this.activeWorkers--;
        this.activeUrls.delete(url);
        const rem = this.pendingByUrl.get(url);
        if (rem && rem.size > 0 && !this.failedUrls.has(url)) {
          this.urlQueue.push(url);
        } else {
          this.pendingByUrl.delete(url);
        }
        this._pump();
      });
    }
  }

  async _runWorker(url) {
    const v = document.createElement("video");
    v.muted = true;
    v.playsInline = true;
    v.preload = "auto";
    try {
      await new Promise((resolve, reject) => {
        const tid = setTimeout(() => reject(new Error("video-meta-timeout")), VIDEO_SEEK_TIMEOUT_MS);
        v.onloadedmetadata = () => {
          clearTimeout(tid);
          resolve();
        };
        v.onerror = () => {
          clearTimeout(tid);
          reject(new Error("video-meta-error"));
        };
        v.src = url;
      });
      const duration = Number.isFinite(v.duration) && v.duration > 0 ? v.duration : 0;
      const vw = v.videoWidth || 0;
      const vh = v.videoHeight || 0;
      if (!vw || !vh) {
        this.failedUrls.add(url);
        this.pendingByUrl.delete(url);
        return;
      }

      while (true) {
        const bucket = this.pendingByUrl.get(url);
        if (!bucket || bucket.size === 0) break;
        const firstKey = bucket.keys().next().value;
        const job = bucket.get(firstKey);
        bucket.delete(firstKey);

        const aliveWaiters = job.waiters.filter((w) => w.isAlive());
        if (!aliveWaiters.length) continue;

        const cached = this.get(url, job.qFrame);
        if (cached) {
          for (const w of aliveWaiters) if (w.isAlive()) w.onReady(cached);
          continue;
        }

        const targetTime = duration > 0 ? clamp(job.timeSec, 0, Math.max(0, duration - 0.01)) : Math.max(0, job.timeSec);
        try {
          await new Promise((resolve, reject) => {
            const tid = setTimeout(() => reject(new Error("seek-timeout")), VIDEO_SEEK_TIMEOUT_MS);
            const done = () => {
              clearTimeout(tid);
              v.onseeked = null;
              v.onerror = null;
              resolve();
            };
            v.onseeked = done;
            v.onerror = () => {
              clearTimeout(tid);
              v.onseeked = null;
              v.onerror = null;
              reject(new Error("seek-error"));
            };
            if (Math.abs(v.currentTime - targetTime) < 0.002 && v.readyState >= 2) {
              done();
            } else {
              v.currentTime = targetTime;
            }
          });
          if (!aliveWaiters.some((w) => w.isAlive())) continue;
          const tile = document.createElement("canvas");
          tile.width = TILE_W;
          tile.height = TILE_H;
          const g = tile.getContext("2d");
          if (g) {
            const scale = Math.max(TILE_W / vw, TILE_H / vh);
            const dw = vw * scale;
            const dh = vh * scale;
            g.drawImage(v, (TILE_W - dw) / 2, (TILE_H - dh) / 2, dw, dh);
            lruSet(this.cache, this.key(url, job.qFrame), tile, MAX_THUMB_CACHE);
            for (const w of aliveWaiters) if (w.isAlive()) w.onReady(tile);
          }
        } catch {
          // 單格尋址失敗略過，不中斷同支影片其餘格
        }
      }
    } catch {
      this.failedUrls.add(url);
      this.pendingByUrl.delete(url);
    } finally {
      try {
        v.onloadedmetadata = null;
        v.onseeked = null;
        v.onerror = null;
        v.pause();
        v.removeAttribute("src");
        v.load();
      } catch {
        // ignore cleanup error
      }
    }
  }

  prune(activeUrls) {
    for (const key of Array.from(this.cache.keys())) {
      const idx = key.lastIndexOf("#f");
      const url = idx >= 0 ? key.slice(0, idx) : key;
      if (!activeUrls.has(url)) this.cache.delete(key);
    }
    for (const url of Array.from(this.failedUrls)) {
      if (!activeUrls.has(url)) this.failedUrls.delete(url);
    }
    for (const url of Array.from(this.pendingByUrl.keys())) {
      if (!activeUrls.has(url)) this.pendingByUrl.delete(url);
    }
    this.urlQueue = this.urlQueue.filter((u) => activeUrls.has(u));
  }

  clear() {
    this.cache.clear();
    this.failedUrls.clear();
    this.pendingByUrl.clear();
    this.urlQueue.length = 0;
  }
}

class WaveManager {
  constructor() {
    this.cache = new Map(); // url -> { duration, peaksPerSec, min, max } | { empty: true }
    this.waiters = new Map(); // url -> Array<{ isAlive, onReady }>
    this.queue = [];
    this.inflight = new Map(); // url -> AbortController
    this.audioCtx = null;
  }

  _getAudioContext() {
    if (this.audioCtx) return this.audioCtx;
    const AC = typeof window !== "undefined" ? window.AudioContext || window.webkitAudioContext : null;
    if (!AC) return null;
    this.audioCtx = new AC();
    return this.audioCtx;
  }

  get(url) {
    return lruGet(this.cache, url);
  }

  request(url, isAlive, onReady) {
    if (!url || typeof fetch !== "function") return;
    const hit = this.get(url);
    if (hit) {
      if (!hit.empty) onReady(hit);
      return;
    }
    let list = this.waiters.get(url);
    if (!list) {
      list = [];
      this.waiters.set(url, list);
      if (!this.inflight.has(url)) this.queue.push(url);
    }
    list.push({ isAlive, onReady });
    this._pump();
  }

  _pump() {
    while (this.inflight.size < MAX_AUDIO_CONCURRENCY && this.queue.length > 0) {
      const url = this.queue.shift();
      const list = this.waiters.get(url);
      if (!list || !list.some((w) => w.isAlive())) {
        this.waiters.delete(url);
        continue;
      }
      if (this.inflight.has(url)) continue;
      const ac = new AbortController();
      this.inflight.set(url, ac);
      this._decode(url, ac.signal).finally(() => {
        this.inflight.delete(url);
        this._pump();
      });
    }
  }

  async _decode(url, signal) {
    try {
      const res = await fetch(url, { signal });
      if (!res.ok) throw new Error("fetch-failed");
      const buf = await res.arrayBuffer();
      if (signal.aborted) return;
      const audioCtx = this._getAudioContext();
      if (!audioCtx) throw new Error("no-audiocontext");
      const audioBuf = await audioCtx.decodeAudioData(buf);
      if (signal.aborted) return;

      const duration = audioBuf.duration || 0;
      const totalBins = Math.max(1, Math.ceil(duration * WAVE_PEAKS_PER_SEC));
      const min = new Float32Array(totalBins);
      const max = new Float32Array(totalBins);
      const channels = [];
      for (let ch = 0; ch < audioBuf.numberOfChannels; ch++) channels.push(audioBuf.getChannelData(ch));
      const len = audioBuf.length;
      const samplesPerBin = Math.max(1, len / totalBins);
      // 每箱抽樣步長限制，長音訊也能毫秒完成
      const stride = Math.max(1, Math.floor(samplesPerBin / 64));

      for (let b = 0; b < totalBins; b++) {
        const s0 = Math.floor(b * samplesPerBin);
        const s1 = Math.min(len, Math.ceil((b + 1) * samplesPerBin));
        let lo = 0;
        let hi = 0;
        for (let i = s0; i < s1; i += stride) {
          let sum = 0;
          for (let c = 0; c < channels.length; c++) sum += channels[c][i];
          const v = sum / channels.length;
          if (v < lo) lo = v;
          if (v > hi) hi = v;
        }
        min[b] = lo;
        max[b] = hi;
      }
      const peaks = { duration, peaksPerSec: WAVE_PEAKS_PER_SEC, min, max };
      lruSet(this.cache, url, peaks, MAX_WAVE_CACHE);
      const list = this.waiters.get(url) || [];
      this.waiters.delete(url);
      for (const w of list) if (w.isAlive()) w.onReady(peaks);
    } catch (err) {
      if (err?.name === "AbortError" || signal.aborted) {
        this.waiters.delete(url);
        return;
      }
      lruSet(this.cache, url, { empty: true }, MAX_WAVE_CACHE);
      this.waiters.delete(url);
    }
  }

  prune(activeUrls) {
    for (const url of Array.from(this.cache.keys())) {
      if (!activeUrls.has(url)) this.cache.delete(url);
    }
    for (const [url, ac] of Array.from(this.inflight.entries())) {
      if (!activeUrls.has(url)) {
        ac.abort();
        this.inflight.delete(url);
      }
    }
    for (const url of Array.from(this.waiters.keys())) {
      if (!activeUrls.has(url)) this.waiters.delete(url);
    }
    this.queue = this.queue.filter((u) => activeUrls.has(u));
    if (this.cache.size === 0 && this.inflight.size === 0 && this.waiters.size === 0) {
      if (this.audioCtx?.state === "running" && typeof this.audioCtx.suspend === "function") {
        this.audioCtx.suspend().catch(() => {});
      }
    }
  }

  clear() {
    for (const ac of this.inflight.values()) ac.abort();
    this.inflight.clear();
    this.cache.clear();
    this.waiters.clear();
    this.queue.length = 0;
    if (this.audioCtx && typeof this.audioCtx.close === "function") {
      this.audioCtx.close().catch(() => {});
      this.audioCtx = null;
    }
  }
}

const thumbManager = new ThumbManager();
const waveManager = new WaveManager();

/** 清除縮圖與波形快取（主串可在切換／關閉專案時選擇呼叫） */
export function clearTrackCache() {
  thumbManager.clear();
  waveManager.clear();
}

/** 檢視目前縮圖與波形快取及併發狀態（供診斷與測試驗證資源回收） */
export function getTrackCacheStats() {
  return {
    thumbs: thumbManager.cache.size,
    waves: waveManager.cache.size,
    activeVideoWorkers: thumbManager.activeWorkers,
    inflightAudio: waveManager.inflight.size,
    pendingVideoUrls: thumbManager.pendingByUrl.size,
    queuedAudioUrls: waveManager.queue.length,
  };
}

/* ═══════════════════════════════════════════════════════════════════════════
   樣式自動載入備援（若宿主尚未引入 track-view.css 且 film.css 未含 --tv-loaded）
   ═══════════════════════════════════════════════════════════════════════════ */

function ensureStylesheet(host) {
  if (typeof document === "undefined" || !host) return;
  if (!host.id && !document.getElementById("trackView")) {
    host.id = "trackView";
  }
  try {
    if (typeof getComputedStyle === "function" && getComputedStyle(host).getPropertyValue("--tv-loaded").trim()) {
      return;
    }
  } catch {
    // ignore in detached DOM
  }
  if (document.querySelector('link[data-track-view="1"]')) return;
  const link = document.createElement("link");
  link.rel = "stylesheet";
  link.dataset.trackView = "1";
  link.href = new URL("../../css/track-view.css", import.meta.url).href;
  (document.head || document.documentElement).append(link);
}

/* ═══════════════════════════════════════════════════════════════════════════
   宿主狀態與可見區渲染（尺規刻度、連續縮圖、音訊波形）
   ═══════════════════════════════════════════════════════════════════════════ */

const hostStates = new WeakMap();

function getOrCreateState(host) {
  let state = hostStates.get(host);
  if (!state) {
    state = {
      p: null,
      ctx: null,
      metrics: null,
      zoom: DEFAULT_ZOOM,
      frame: 0,
      renderToken: 0,
      playheadLineEl: null,
      playheadHeadEl: null,
      cornerTcEl: null,
      rulerEl: null,
      rulerTicksEl: null,
      snapGuideEl: null,
      dragTipEl: null,
      clipEntries: [],
      laneElements: new Map(),
      clipElements: new Map(),
      lastClick: null,
      activeDragAbort: null,
      dragging: false,
      scrubbing: false,
      scrollRaf: 0,
      scrollBound: false,
      lastRulerKey: "",
    };
    hostStates.set(host, state);
  }
  if (!state.scrollBound) {
    state.scrollBound = true;
    host.addEventListener(
      "scroll",
      () => {
        if (state.scrollRaf) return;
        const schedule = typeof requestAnimationFrame === "function" ? requestAnimationFrame : (fn) => setTimeout(fn, 16);
        state.scrollRaf = schedule(() => {
          state.scrollRaf = 0;
          renderVisibleRegion(host, state);
        });
      },
      { passive: true },
    );
  }
  return state;
}

function getViewportRange(host) {
  const scrollLeft = host.scrollLeft || 0;
  const viewW = Math.max(360, (host.clientWidth || 960) - HEADER_WIDTH);
  return {
    scrollLeft,
    viewW,
    visL: Math.max(0, scrollLeft - 180),
    visR: scrollLeft + viewW + 180,
  };
}

function renderVisibleRulerTicks(host, state) {
  if (!state.rulerTicksEl || !state.metrics) return;
  const { pxPerFrame, totalFrames } = state.metrics;
  const { visL, visR } = getViewportRange(host);
  const { majorFrames, minorFrames, showFrames } = rulerStep(state.metrics.zoom);

  const startMajor = Math.max(0, Math.floor(visL / pxPerFrame / majorFrames) * majorFrames);
  const endFrame = Math.min(totalFrames, Math.ceil(visR / pxPerFrame) + majorFrames);
  const key = `${state.renderToken}|${startMajor}|${endFrame}|${majorFrames}|${minorFrames}`;
  if (state.lastRulerKey === key) return;
  state.lastRulerKey = key;

  const frag = document.createDocumentFragment();
  for (let f = startMajor; f <= endFrame; f += minorFrames) {
    const isMajor = f % majorFrames === 0;
    const x = f * pxPerFrame;
    const tick = document.createElement("div");
    tick.className = isMajor ? "tv-tick major" : "tv-tick";
    tick.style.left = `${x}px`;
    if (isMajor) {
      const label = document.createElement("span");
      label.className = "tv-tick-label";
      if (showFrames) {
        label.textContent = formatTimecode(f);
      } else {
        const secs = Math.floor(f / FPS);
        label.textContent = `${pad2(Math.floor(secs / 60))}:${pad2(secs % 60)}`;
      }
      tick.append(label);
    }
    frag.append(tick);
  }
  state.rulerTicksEl.replaceChildren(frag);
}

function drawAudioWaveform(entry, peaks, sliceOffsetPx, sliceW, clipH) {
  const { canvas, clip, pxPerFrame } = entry;
  const dpr = typeof window !== "undefined" ? Math.min(window.devicePixelRatio || 1, 2) : 1;
  const cw = Math.max(1, Math.round(sliceW * dpr));
  const ch = Math.max(1, Math.round(clipH * dpr));
  if (canvas.width !== cw || canvas.height !== ch) {
    canvas.width = cw;
    canvas.height = ch;
  }
  const g = canvas.getContext("2d");
  if (!g) return;
  g.save();
  g.scale(dpr, dpr);
  g.clearRect(0, 0, sliceW, clipH);

  const mid = clipH * 0.5;
  const maxAmp = Math.max(4, clipH * 0.42);
  const rate = clamp(Number(clip.rate) || 1, 0.25, 4);
  const offset = Math.max(0, Number(clip.offset) || 0);
  const totalFrames = Math.max(1, Number(clip.frames) || 1);

  // 中心基線
  g.strokeStyle = "rgba(232, 246, 240, 0.25)";
  g.lineWidth = 1;
  g.beginPath();
  g.moveTo(0, mid);
  g.lineTo(sliceW, mid);
  g.stroke();

  if (peaks && !peaks.empty) {
    const pps = peaks.peaksPerSec;
    const minArr = peaks.min;
    const maxArr = peaks.max;
    const binsLen = minArr.length;
    const stepPx = 2;

    g.fillStyle = "rgba(205, 239, 226, 0.88)";
    for (let x = 0; x < sliceW; x += stepPx) {
      const localFrame0 = clamp((sliceOffsetPx + x) / pxPerFrame, 0, totalFrames - 1);
      const localFrame1 = clamp((sliceOffsetPx + x + stepPx) / pxPerFrame, 0, totalFrames);
      const sec0 = (offset + localFrame0 * rate) / FPS;
      const sec1 = (offset + localFrame1 * rate) / FPS;
      const b0 = clamp(Math.floor(sec0 * pps), 0, binsLen - 1);
      const b1 = clamp(Math.max(b0, Math.floor(sec1 * pps)), 0, binsLen - 1);
      let lo = 0;
      let hi = 0;
      for (let b = b0; b <= b1; b++) {
        if (minArr[b] < lo) lo = minArr[b];
        if (maxArr[b] > hi) hi = maxArr[b];
      }
      const vol = clamp(evalClipProp(clip, localFrame0, "volume"), 0, 1);
      const gain = vol * fadeFactor(clip, localFrame0);
      const yTop = mid - hi * maxAmp * gain;
      const yBot = mid - lo * maxAmp * gain;
      const h = Math.max(1.2, yBot - yTop);
      g.fillRect(x, yTop, Math.max(1, stepPx - 0.5), h);
    }
  }

  // 若有音量關鍵影格或淡入淡出，畫出細包絡線
  if ((clip.keys && clip.keys.length > 0) || (clip.fade && clip.fade > 0)) {
    g.strokeStyle = "rgba(255, 214, 138, 0.75)";
    g.lineWidth = 1.25;
    g.beginPath();
    const samples = Math.max(2, Math.ceil(sliceW / 6));
    for (let i = 0; i <= samples; i++) {
      const x = (i / samples) * sliceW;
      const localFrame = clamp((sliceOffsetPx + x) / pxPerFrame, 0, totalFrames - 1);
      const gain = clamp(evalClipProp(clip, localFrame, "volume"), 0, 1) * fadeFactor(clip, localFrame);
      const y = clipH - 3 - gain * (clipH - 8);
      if (i === 0) g.moveTo(x, y);
      else g.lineTo(x, y);
    }
    g.stroke();
  }
  g.restore();
}

function renderVisibleClipMedia(host, state) {
  const { visL, visR } = getViewportRange(host);
  const token = state.renderToken;
  const dpr = typeof window !== "undefined" ? Math.min(window.devicePixelRatio || 1, 2) : 1;

  for (const entry of state.clipEntries) {
    const { clip, kind, url, assetLen, canvas, startPx, widthPx, pxPerFrame } = entry;
    const clipL = startPx;
    const clipR = startPx + widthPx;
    const sliceL = Math.max(clipL, visL);
    const sliceR = Math.min(clipR, visR);

    if (sliceR <= sliceL || widthPx < 4) {
      if (canvas.width !== 0) {
        canvas.width = 0;
        canvas.height = 0;
      }
      entry.lastSliceKey = "";
      continue;
    }

    const sliceOffsetPx = Math.floor(sliceL - clipL);
    const sliceW = Math.min(MAX_CANVAS_CSS_W, Math.max(1, Math.ceil(sliceR - sliceL)));
    const clipH = TILE_H;
    const sliceKey = `${sliceOffsetPx}|${sliceW}`;
    if (entry.lastSliceKey === sliceKey) continue;
    entry.lastSliceKey = sliceKey;

    canvas.style.left = `${sliceOffsetPx}px`;
    canvas.style.width = `${sliceW}px`;

    if (kind === "audio") {
      const peaks = url ? waveManager.get(url) : null;
      drawAudioWaveform(entry, peaks, sliceOffsetPx, sliceW, clipH);
      if (url && !peaks) {
        const isAlive = () => state.renderToken === token && canvas.isConnected && entry.lastSliceKey === sliceKey;
        waveManager.request(url, isAlive, (readyPeaks) => {
          if (isAlive()) drawAudioWaveform(entry, readyPeaks, sliceOffsetPx, sliceW, clipH);
        });
      }
      continue;
    }

    // 影片連續縮圖
    const cw = Math.max(1, Math.round(sliceW * dpr));
    const ch = Math.max(1, Math.round(clipH * dpr));
    if (canvas.width !== cw || canvas.height !== ch) {
      canvas.width = cw;
      canvas.height = ch;
    }
    const g = canvas.getContext("2d");
    if (!g) continue;
    g.save();
    g.scale(dpr, dpr);
    g.clearRect(0, 0, sliceW, clipH);

    const rate = clamp(Number(clip.rate) || 1, 0.25, 4);
    const offset = Math.max(0, Number(clip.offset) || 0);
    const frames = Math.max(1, Number(clip.frames) || 1);
    const firstTile = Math.floor(sliceOffsetPx / TILE_W);
    const lastTile = Math.floor((sliceOffsetPx + sliceW - 1) / TILE_W);

    for (let ti = firstTile; ti <= lastTile; ti++) {
      const tileLeft = ti * TILE_W;
      const drawX = tileLeft - sliceOffsetPx;
      const centerPx = Math.min(widthPx, tileLeft + TILE_W * 0.5);
      const localFrame = clamp(centerPx / pxPerFrame, 0, frames - 1);
      let srcFrame = offset + localFrame * rate;
      if (assetLen > 0) srcFrame = clamp(srcFrame, 0, assetLen - 1);
      const qFrame = Math.max(0, Math.round(srcFrame));

      const cached = url ? thumbManager.get(url, qFrame) : null;
      if (cached) {
        g.drawImage(cached, drawX, 0, TILE_W, clipH);
        g.strokeStyle = "rgba(255, 253, 245, 0.16)";
        g.lineWidth = 1;
        g.beginPath();
        g.moveTo(drawX + 0.5, 0);
        g.lineTo(drawX + 0.5, clipH);
        g.stroke();
      } else {
        // 格線佔位
        g.fillStyle = ti % 2 === 0 ? "rgba(255, 253, 245, 0.05)" : "rgba(0, 0, 0, 0.08)";
        g.fillRect(drawX, 0, TILE_W - 1, clipH);
        if (url) {
          const isAlive = () => state.renderToken === token && canvas.isConnected && entry.lastSliceKey === sliceKey;
          thumbManager.request(url, qFrame, (qFrame + 0.5) / FPS, isAlive, (tileCanvas) => {
            if (!isAlive()) return;
            const ctx2 = canvas.getContext("2d");
            if (!ctx2) return;
            ctx2.save();
            ctx2.scale(dpr, dpr);
            ctx2.drawImage(tileCanvas, drawX, 0, TILE_W, clipH);
            ctx2.strokeStyle = "rgba(255, 253, 245, 0.16)";
            ctx2.lineWidth = 1;
            ctx2.beginPath();
            ctx2.moveTo(drawX + 0.5, 0);
            ctx2.lineTo(drawX + 0.5, clipH);
            ctx2.stroke();
            ctx2.restore();
          });
        }
      }
    }
    g.restore();
  }
}

function renderVisibleRegion(host, state) {
  renderVisibleRulerTicks(host, state);
  renderVisibleClipMedia(host, state);
}

/* ═══════════════════════════════════════════════════════════════════════════
   輔助互動（磁吸線、浮動提示、內聯改名、尺規刷動、拖動與裁切）
   ═══════════════════════════════════════════════════════════════════════════ */

function showSnapGuide(state, snappedFrame) {
  if (!state.snapGuideEl || !state.metrics) return;
  if (snappedFrame == null) {
    state.snapGuideEl.classList.remove("is-visible");
    return;
  }
  const x = snappedFrame * state.metrics.pxPerFrame;
  state.snapGuideEl.style.transform = `translate3d(${x}px, 0, 0)`;
  state.snapGuideEl.classList.add("is-visible");
}

function showDragTip(state, xPx, text) {
  if (!state.dragTipEl) return;
  if (!text) {
    state.dragTipEl.classList.remove("is-visible");
    return;
  }
  state.dragTipEl.textContent = text;
  const maxX = Math.max(0, (state.metrics?.timelineWidth || 300) - 140);
  state.dragTipEl.style.transform = `translate3d(${clamp(xPx, 4, maxX)}px, 0, 0)`;
  state.dragTipEl.classList.add("is-visible");
}

function startInlineRename(nameEl, track, emitEdit) {
  const input = document.createElement("input");
  input.type = "text";
  input.className = "tv-name-input";
  input.value = track.name || "";
  input.setAttribute("aria-label", "軌道名稱");
  let finished = false;
  const commit = (save) => {
    if (finished) return;
    finished = true;
    const next = input.value.trim();
    input.replaceWith(nameEl);
    if (save && next && next !== track.name) {
      nameEl.textContent = next;
      emitEdit({ type: "track", id: track.id, patch: { name: next } });
    }
  };
  input.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") {
      e.preventDefault();
      commit(true);
    } else if (e.key === "Escape") {
      e.preventDefault();
      commit(false);
    }
  });
  input.addEventListener("blur", () => commit(true));
  input.addEventListener("pointerdown", (e) => e.stopPropagation());
  nameEl.replaceWith(input);
  input.focus();
  input.select();
}

function bindRulerScrub(host, state, rulerEl) {
  const seekAtClientX = (clientX, force = false) => {
    const rect = rulerEl.getBoundingClientRect();
    const x = Math.max(0, clientX - rect.left);
    const f = Math.max(0, Math.round(x / state.metrics.pxPerFrame));
    if (force || f !== state.frame) {
      updatePlayhead(host, f);
      if (typeof state.ctx?.seek === "function") state.ctx.seek(f);
    }
  };

  rulerEl.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    state.scrubbing = true;
    seekAtClientX(e.clientX, true);
    try {
      rulerEl.setPointerCapture(e.pointerId);
    } catch {
      // ignore in synthetic tests
    }
    const ac = new AbortController();
    state.activeDragAbort?.abort();
    state.activeDragAbort = ac;

    const end = () => {
      state.scrubbing = false;
      ac.abort();
      if (state.activeDragAbort === ac) state.activeDragAbort = null;
    };
    window.addEventListener("pointermove", (ev) => seekAtClientX(ev.clientX), { signal: ac.signal });
    window.addEventListener("pointerup", end, { signal: ac.signal });
    window.addEventListener("pointercancel", end, { signal: ac.signal });
  });
}

function bindTrimHandle(host, state, handleEl, track, clip, edge, assetLen) {
  handleEl.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || track.locked) return;
    e.preventDefault();
    e.stopPropagation();

    const clipEl = state.clipElements.get(clip.id);
    if (!clipEl) return;
    const { pxPerFrame } = state.metrics;
    const originX = e.clientX;
    const snapTargets = collectSnapTargets(state.p, new Set([clip.id]), state.frame);
    let currentDelta = 0;
    let moved = false;

    state.dragging = true;
    state.activeDragAbort?.abort();
    const ac = new AbortController();
    state.activeDragAbort = ac;

    try {
      handleEl.setPointerCapture(e.pointerId);
    } catch {
      // ignore
    }

    const restoreVisual = () => {
      clipEl.style.left = `${clip.start * pxPerFrame}px`;
      clipEl.style.width = `${Math.max(4, clip.frames * pxPerFrame)}px`;
      clipEl.classList.remove("is-dragging");
      showSnapGuide(state, null);
      showDragTip(state, 0, "");
    };

    const cleanup = (commit) => {
      state.dragging = false;
      ac.abort();
      if (state.activeDragAbort === ac) state.activeDragAbort = null;
      restoreVisual();
      if (commit && moved && currentDelta !== 0 && typeof state.ctx?.edit === "function") {
        state.ctx.edit({ type: "trim", id: clip.id, edge, delta: currentDelta });
      }
    };

    window.addEventListener(
      "pointermove",
      (ev) => {
        const dx = ev.clientX - originX;
        if (!moved && Math.abs(dx) < DRAG_THRESHOLD_PX) return;
        moved = true;
        clipEl.classList.add("is-dragging");
        const rawDelta = dx / pxPerFrame;
        const snapOn = Boolean(state.ctx?.snap) && !ev.altKey;
        const res = snapTrimDelta(track, clip, edge, rawDelta, assetLen, snapTargets, pxPerFrame, snapOn);
        currentDelta = res.delta;

        const newStart = edge === "left" ? clip.start + currentDelta : clip.start;
        const newFrames = edge === "left" ? clip.frames - currentDelta : clip.frames + currentDelta;
        const leftPx = newStart * pxPerFrame;
        const widthPx = Math.max(4, newFrames * pxPerFrame);
        clipEl.style.left = `${leftPx}px`;
        clipEl.style.width = `${widthPx}px`;

        showSnapGuide(state, res.snappedFrame);
        const sign = currentDelta > 0 ? "+" : "";
        const tipX = edge === "left" ? leftPx : leftPx + widthPx;
        showDragTip(state, tipX, `${sign}${currentDelta} 格 · ${(newFrames / FPS).toFixed(2)}s`);
      },
      { signal: ac.signal },
    );

    window.addEventListener(
      "keydown",
      (ev) => {
        if (ev.key === "Escape") {
          ev.preventDefault();
          cleanup(false);
        }
      },
      { signal: ac.signal },
    );
    window.addEventListener("pointerup", () => cleanup(true), { signal: ac.signal });
    window.addEventListener("pointercancel", () => cleanup(false), { signal: ac.signal });
  });

  handleEl.addEventListener("dblclick", (e) => e.stopPropagation());
}

function getSelectedIds(state) {
  return Array.isArray(state.ctx?.selected) ? state.ctx.selected : [];
}

function syncSelectionUI(state, ids) {
  const set = new Set(ids || []);
  for (const [clipId, el] of state.clipElements.entries()) {
    const on = set.has(clipId);
    el.classList.toggle("is-selected", on);
    el.dataset.selected = String(on);
    el.setAttribute("aria-selected", String(on));
  }
}

function invokeSelect(state, nextIds) {
  if (typeof state.ctx?.select !== "function") return;
  const tokenBefore = state.renderToken;
  state.ctx.select(nextIds);
  // 若主串在 ctx.select 採就地變更 selected 陣列而不重跑 renderTracks，仍確保 DOM 選取狀態同步
  if (state.renderToken === tokenBefore) {
    const live = Array.isArray(state.ctx?.selected) ? state.ctx.selected : nextIds;
    syncSelectionUI(state, live);
  }
}

function bindClipInteraction(host, state, clipEl, track, clip) {
  clipEl.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      e.stopPropagation();
      if (typeof state.ctx?.inspect === "function") state.ctx.inspect(clip.id);
    }
  });

  clipEl.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    if (e.target.closest(".tv-handle")) return;
    e.preventDefault();
    e.stopPropagation();

    const tracks = state.p?.tracks || [];
    const selectedIds = getSelectedIds(state);
    const selectedSet = new Set(selectedIds);

    const originX = e.clientX;
    const originY = e.clientY;
    const ctrlToggle = e.ctrlKey || e.metaKey;
    const canDrag = !track.locked && !ctrlToggle;

    // 決定此次拖動要搬移哪些片段
    const clipTrackMap = new Map();
    const clipObjMap = new Map();
    for (const t of tracks) {
      for (const c of t.clips || []) {
        clipTrackMap.set(c.id, t);
        clipObjMap.set(c.id, c);
      }
    }

    let movingIds = selectedSet.has(clip.id) ? selectedIds.filter((id) => clipObjMap.has(id)) : [clip.id];
    movingIds = movingIds.filter((id) => !clipTrackMap.get(id)?.locked);
    if (!movingIds.length) movingIds = [clip.id];

    const movingClips = movingIds.map((id) => clipObjMap.get(id)).filter(Boolean);
    const originTrackIds = new Set(movingIds.map((id) => clipTrackMap.get(id)?.id));
    const singleTrackMove = originTrackIds.size === 1;
    const snapTargets = collectSnapTargets(state.p, new Set(movingIds), state.frame);
    const { pxPerFrame } = state.metrics;

    let moved = false;
    let currentDelta = 0;
    let targetTrack = track;

    const ac = new AbortController();
    state.activeDragAbort?.abort();
    state.activeDragAbort = ac;

    try {
      clipEl.setPointerCapture(e.pointerId);
    } catch {
      // ignore
    }

    const clearDropHighlights = () => {
      for (const lane of state.laneElements.values()) {
        lane.classList.remove("is-drop-target", "is-drop-invalid");
      }
    };

    const originRow = clipEl.closest(".tv-row-track");

    const restoreVisuals = () => {
      if (originRow) originRow.classList.remove("is-drag-origin");
      for (const id of movingIds) {
        const el = state.clipElements.get(id);
        if (el) {
          el.style.transform = "";
          el.classList.remove("is-dragging", "is-conflict");
        }
      }
      clearDropHighlights();
      showSnapGuide(state, null);
      showDragTip(state, 0, "");
    };

    const detectTargetTrack = (clientY) => {
      if (!singleTrackMove) return track;
      clearDropHighlights();
      let found = null;
      for (const t of tracks) {
        const lane = state.laneElements.get(t.id);
        if (!lane) continue;
        const rect = lane.getBoundingClientRect();
        if (clientY >= rect.top && clientY <= rect.bottom) {
          if (t.kind === track.kind && !t.locked) {
            if (t.id !== track.id) lane.classList.add("is-drop-target");
            found = t;
          } else {
            lane.classList.add("is-drop-invalid");
          }
          break;
        }
      }
      return found || targetTrack;
    };

    const handleClickRelease = (upEvent) => {
      const now = Date.now();
      const prev = state.lastClick;
      const isDouble =
        !ctrlToggle &&
        prev &&
        prev.clipId === clip.id &&
        now - prev.time <= DBLCLICK_MS &&
        Math.hypot(upEvent.clientX - prev.x, upEvent.clientY - prev.y) <= DBLCLICK_DIST_PX;

      if (isDouble) {
        state.lastClick = null;
        if (typeof state.ctx?.inspect === "function") state.ctx.inspect(clip.id);
        return;
      }

      state.lastClick = { clipId: clip.id, time: now, x: upEvent.clientX, y: upEvent.clientY };
      if (typeof state.ctx?.select === "function") {
        const liveSelected = getSelectedIds(state);
        if (ctrlToggle) {
          const next = new Set(liveSelected);
          if (next.has(clip.id)) next.delete(clip.id);
          else next.add(clip.id);
          invokeSelect(state, Array.from(next));
        } else {
          invokeSelect(state, [clip.id]);
        }
      }
    };

    const finish = (commit, upEvent) => {
      state.dragging = false;
      ac.abort();
      if (state.activeDragAbort === ac) state.activeDragAbort = null;
      restoreVisuals();

      if (!moved) {
        if (commit && upEvent) handleClickRelease(upEvent);
        return;
      }
      if (!commit) return;

      const trackChanged = singleTrackMove && targetTrack.id !== track.id;
      if (currentDelta !== 0 || trackChanged) {
        const editFn = state.ctx?.edit;
        if (!selectedSet.has(clip.id)) {
          invokeSelect(state, [...movingIds]);
        }
        if (typeof editFn === "function") {
          editFn({
            type: "move",
            ids: [...movingIds],
            delta: currentDelta,
            trackId: singleTrackMove ? targetTrack.id : null,
          });
        }
      }
    };

    if (canDrag) {
      window.addEventListener(
        "pointermove",
        (ev) => {
          const dx = ev.clientX - originX;
          const dy = ev.clientY - originY;
          if (!moved && Math.hypot(dx, dy) < DRAG_THRESHOLD_PX) return;
          moved = true;
          state.dragging = true;
          if (originRow) originRow.classList.add("is-drag-origin");

          const rawDelta = dx / pxPerFrame;
          const snapOn = Boolean(state.ctx?.snap) && !ev.altKey;
          const res = snapMoveDelta(movingClips, rawDelta, snapTargets, pxPerFrame, snapOn);
          currentDelta = res.delta;
          targetTrack = detectTargetTrack(ev.clientY);

          const originLane = state.laneElements.get(track.id);
          const targetLane = state.laneElements.get(targetTrack.id);
          const shiftY =
            singleTrackMove && originLane && targetLane
              ? targetLane.getBoundingClientRect().top - originLane.getBoundingClientRect().top
              : 0;
          const shiftX = currentDelta * pxPerFrame;

          // 重疊衝突即時視覺提示
          let conflict = false;
          if (singleTrackMove) {
            conflict = hasTrackOverlap(targetTrack, movingIds, currentDelta, movingClips);
          } else {
            for (const tid of originTrackIds) {
              const t = tracks.find((x) => x.id === tid);
              if (hasTrackOverlap(t, movingIds, currentDelta)) {
                conflict = true;
                break;
              }
            }
          }

          for (const id of movingIds) {
            const el = state.clipElements.get(id);
            if (!el) continue;
            el.classList.add("is-dragging");
            el.classList.toggle("is-conflict", conflict);
            el.style.transform = `translate3d(${shiftX}px, ${shiftY}px, 0)`;
          }

          showSnapGuide(state, res.snappedFrame);
          const sign = currentDelta > 0 ? "+" : "";
          const tipText =
            (singleTrackMove && targetTrack.id !== track.id ? `→ ${targetTrack.name || targetTrack.id} · ` : "") +
            `${formatTimecode(clip.start + currentDelta)} (${sign}${currentDelta} 格)`;
          showDragTip(state, (clip.start + currentDelta) * pxPerFrame, tipText);
        },
        { signal: ac.signal },
      );

      window.addEventListener(
        "keydown",
        (ev) => {
          if (ev.key === "Escape") {
            ev.preventDefault();
            finish(false, null);
          }
        },
        { signal: ac.signal },
      );
    }

    window.addEventListener("pointerup", (ev) => finish(true, ev), { signal: ac.signal });
    window.addEventListener("pointercancel", () => finish(false, null), { signal: ac.signal });
  });
}

/* ═══════════════════════════════════════════════════════════════════════════
   主要匯出 API：renderTracks(host, p, ctx) 與 updatePlayhead(host, frame)
   ═══════════════════════════════════════════════════════════════════════════ */

/**
 * 高效率更新播放頭位置（不重建 DOM、不觸發重排迴圈）
 * @param {HTMLElement} host
 * @param {number} frame
 */
export function updatePlayhead(host, frame) {
  if (!host) return;
  const state = hostStates.get(host);
  if (!state || !state.metrics) return;
  const f = Math.max(0, Math.round(Number(frame) || 0));
  const pxPerFrame = state.metrics.pxPerFrame;
  const prevX = state.frame * pxPerFrame;
  const x = f * pxPerFrame;

  // 播放期間自動跟捲：只在原本播放頭位於可視範圍內、且剛跨出邊界時平移，避免干擾手動檢視
  let nextScrollLeft = null;
  if (!state.dragging && !state.scrubbing && host.clientWidth > HEADER_WIDTH) {
    const viewW = host.clientWidth - HEADER_WIDTH;
    const curLeft = host.scrollLeft;
    const wasInView = prevX >= curLeft - 2 && prevX <= curLeft + viewW + 2;
    if (wasInView && (x > curLeft + viewW - 24 || x < curLeft)) {
      nextScrollLeft = Math.max(0, x - Math.min(48, viewW * 0.15));
    }
  }

  const tf = `translate3d(${x}px, 0, 0)`;
  if (state.playheadLineEl) {
    state.playheadLineEl.style.transform = tf;
    state.playheadLineEl.dataset.frame = String(f);
  }
  if (state.playheadHeadEl) {
    state.playheadHeadEl.style.transform = tf;
    state.playheadHeadEl.dataset.frame = String(f);
  }
  if (f !== state.frame && state.cornerTcEl) {
    state.cornerTcEl.textContent = formatTimecode(f);
  }
  state.frame = f;
  if (nextScrollLeft !== null) {
    host.scrollLeft = nextScrollLeft;
  }
}

/**
 * 渲染完整多軌時間軸 UI（尺規、播放頭、主片唯讀參考、影片／音訊軌、縮圖與波形）
 * @param {HTMLElement} host
 * @param {object} p
 * @param {object} ctx
 */
export function renderTracks(host, p, ctx = {}) {
  if (!host) return;
  ensureStylesheet(host);

  const state = getOrCreateState(host);
  state.activeDragAbort?.abort();
  state.activeDragAbort = null;
  state.dragging = false;
  state.scrubbing = false;

  const switchedProject = Boolean(state.p && p && state.p.id && p.id && state.p.id !== p.id);
  const prevScrollLeft = switchedProject ? 0 : host.scrollLeft || 0;
  const prevScrollTop = switchedProject ? 0 : host.scrollTop || 0;
  const prevZoom = switchedProject ? 0 : state.metrics?.zoom || 0;
  const prevPxPerFrame = switchedProject ? 0 : state.metrics?.pxPerFrame || 0;
  const prevViewW = Math.max(0, (host.clientWidth || 0) - HEADER_WIDTH);
  if (switchedProject) state.lastClick = null;

  const frame = Math.max(0, Math.round(Number(ctx?.frame) || 0));
  const zoom = clamp(Number(ctx?.zoom) || DEFAULT_ZOOM, MIN_ZOOM, MAX_ZOOM);
  const selectedIds = Array.isArray(ctx?.selected) ? ctx.selected : [];
  const selectedSet = new Set(selectedIds);
  const getUrl = typeof ctx?.url === "function" ? ctx.url : () => undefined;
  const emitEdit = (action) => {
    if (typeof ctx?.edit === "function") ctx.edit(action);
  };

  const metrics = computeTimelineMetrics(p, frame, zoom);
  const assets = collectAssets(p);
  const tracks = Array.isArray(p?.tracks) ? p.tracks : [];

  state.renderToken++;
  state.p = p;
  state.ctx = ctx;
  state.metrics = metrics;
  state.zoom = metrics.zoom;
  state.frame = frame;
  state.clipEntries = [];
  state.laneElements = new Map();
  state.clipElements = new Map();
  state.lastRulerKey = "";

  // 收集目前仍在使用中的 blob URL 並清理過期快取
  const activeUrls = new Set();
  for (const t of tracks) {
    for (const c of t?.clips || []) {
      const u = getUrl(c.asset);
      if (u) activeUrls.add(u);
    }
  }
  thumbManager.prune(activeUrls);
  waveManager.prune(activeUrls);

  const { pxPerFrame, mainClips, mainLen, subtitles, contentEnd } = metrics;
  const minLaneWidth = Math.max(320, (host.clientWidth || 0) - HEADER_WIDTH);
  const timelineWidth = Math.max(metrics.timelineWidth, minLaneWidth);
  metrics.timelineWidth = timelineWidth;
  metrics.totalFrames = Math.max(metrics.totalFrames, Math.ceil(timelineWidth / pxPerFrame));

  const canvas = document.createElement("div");
  canvas.className = "tv-canvas";
  canvas.style.width = `${HEADER_WIDTH + timelineWidth}px`;

  // ── 1. 頂部尺規列 ──
  const rulerRow = document.createElement("div");
  rulerRow.className = "tv-ruler-row";

  const corner = document.createElement("div");
  corner.className = "tv-corner";
  const cornerTc = document.createElement("span");
  cornerTc.className = "tv-corner-tc";
  cornerTc.textContent = formatTimecode(frame);
  const cornerMeta = document.createElement("span");
  cornerMeta.className = "tv-corner-meta";
  cornerMeta.textContent = `${tracks.length} 軌`;
  corner.append(cornerTc, cornerMeta);

  const ruler = document.createElement("div");
  ruler.className = "tv-ruler";
  ruler.dataset.role = "ruler";
  ruler.style.width = `${timelineWidth}px`;
  ruler.title = "點按或拖動可移動播放頭";

  const rulerTicks = document.createElement("div");
  rulerTicks.className = "tv-ruler-ticks";

  const playheadHead = document.createElement("div");
  playheadHead.className = "tv-playhead-head";
  playheadHead.dataset.role = "playhead-head";
  const cap = document.createElement("div");
  cap.className = "tv-playhead-cap";
  const stem = document.createElement("div");
  stem.className = "tv-playhead-stem";
  playheadHead.append(cap, stem);

  ruler.append(rulerTicks, playheadHead);
  rulerRow.append(corner, ruler);
  canvas.append(rulerRow);

  // ── 2. 主片唯讀參考列 ──
  const mainRow = document.createElement("div");
  mainRow.className = "tv-row tv-row-main";
  mainRow.dataset.role = "main-ref";

  const mainHead = document.createElement("div");
  mainHead.className = "tv-head";
  const mainTitle = document.createElement("div");
  mainTitle.className = "tv-main-title";
  const mainBadge = document.createElement("span");
  mainBadge.className = "tv-badge tv-badge-main";
  mainBadge.textContent = "主片";
  const mainSub = document.createElement("span");
  mainSub.textContent = "唯讀參考";
  mainTitle.append(mainBadge, mainSub);

  const mainDur = document.createElement("span");
  mainDur.className = "tv-main-dur";
  mainDur.textContent = `${(mainLen / FPS).toFixed(1)}s`;
  mainHead.append(mainTitle, mainDur);

  const mainLane = document.createElement("div");
  mainLane.className = "tv-lane tv-lane-main";
  mainLane.style.width = `${timelineWidth}px`;
  mainLane.title = "主片序列唯讀參考（點按可跳轉播放頭）";

  mainClips.forEach((item, idx) => {
    const el = document.createElement("div");
    el.className = "tv-main-clip" + (item.shot?.asset ? "" : " is-pending");
    el.style.left = `${item.start * pxPerFrame}px`;
    el.style.width = `${Math.max(2, item.frames * pxPerFrame - 1)}px`;
    const idxSpan = document.createElement("span");
    idxSpan.className = "tv-main-clip-idx";
    idxSpan.textContent = pad2(idx + 1);
    const nameSpan = document.createElement("span");
    nameSpan.className = "tv-main-clip-name";
    nameSpan.textContent = item.shot?.title || `鏡頭 ${idx + 1}`;
    el.append(idxSpan, nameSpan);
    mainLane.append(el);
  });

  if (contentEnd > mainLen) {
    const blackEl = document.createElement("div");
    blackEl.className = "tv-main-black";
    blackEl.style.left = `${mainLen * pxPerFrame}px`;
    blackEl.style.width = `${Math.max(4, (contentEnd - mainLen) * pxPerFrame)}px`;
    blackEl.textContent = `空白填黑 · ${((contentEnd - mainLen) / FPS).toFixed(2)}s`;
    mainLane.append(blackEl);
  }

  mainLane.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    const rect = mainLane.getBoundingClientRect();
    const f = Math.max(0, Math.round((e.clientX - rect.left) / pxPerFrame));
    updatePlayhead(host, f);
    if (typeof ctx?.seek === "function") ctx.seek(f);
  });

  mainRow.append(mainHead, mainLane);
  canvas.append(mainRow);

  // ── 2b. 唯讀字幕帶（僅於 p.subtitles 有內容時顯示，點選跳轉） ──
  if (subtitles.length > 0) {
    const subRow = document.createElement("div");
    subRow.className = "tv-row tv-row-sub";
    subRow.dataset.role = "subtitles-ref";

    const subHead = document.createElement("div");
    subHead.className = "tv-head";
    const subTitle = document.createElement("div");
    subTitle.className = "tv-main-title";
    const subBadge = document.createElement("span");
    subBadge.className = "tv-badge tv-badge-sub";
    subBadge.textContent = "字幕";
    const subSub = document.createElement("span");
    subSub.textContent = "唯讀";
    subTitle.append(subBadge, subSub);

    const subCount = document.createElement("span");
    subCount.className = "tv-main-dur";
    subCount.textContent = `${subtitles.length} 句`;
    subHead.append(subTitle, subCount);

    const subLane = document.createElement("div");
    subLane.className = "tv-lane tv-lane-sub";
    subLane.style.width = `${timelineWidth}px`;
    subLane.title = "字幕唯讀參考帶（點選字幕可跳轉播放頭）";

    subLane.addEventListener("pointerdown", (e) => {
      if (e.button !== 0 || e.target !== subLane) return;
      const rect = subLane.getBoundingClientRect();
      const f = Math.max(0, Math.round((e.clientX - rect.left) / pxPerFrame));
      updatePlayhead(host, f);
      if (typeof ctx?.seek === "function") ctx.seek(f);
    });

    subtitles.forEach((sub, idx) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "tv-sub-item";
      btn.dataset.role = "subtitle-item";
      btn.dataset.index = String(idx);
      btn.dataset.start = String(sub.start);
      btn.dataset.frames = String(sub.frames);
      btn.style.left = `${sub.start * pxPerFrame}px`;
      btn.style.width = `${Math.max(8, sub.frames * pxPerFrame - 1)}px`;
      const label = sub.text.trim() || "(字幕)";
      btn.textContent = label;
      btn.title = `${formatTimecode(sub.start)} · ${label}（點選跳轉）`;
      btn.setAttribute("aria-label", `字幕 ${label}，跳轉至 ${formatTimecode(sub.start)}`);
      btn.addEventListener("click", (e) => {
        e.stopPropagation();
        updatePlayhead(host, sub.start);
        if (typeof ctx?.seek === "function") ctx.seek(sub.start);
      });
      subLane.append(btn);
    });

    subRow.append(subHead, subLane);
    canvas.append(subRow);
  }

  // ── 3. 影片與音訊軌道列（前面軌道在最上，後面在下） ──
  if (tracks.length === 0) {
    const empty = document.createElement("div");
    empty.className = "tv-empty-tracks";
    empty.dataset.role = "empty-tracks";
    empty.textContent = "目前沒有疊加軌道，可從上方工具列新增影片軌或音訊軌。";
    canvas.append(empty);
  } else {
    let vCount = 0;
    let aCount = 0;

    tracks.forEach((track, ti) => {
      const isVideo = track.kind !== "audio";
      const kindCode = isVideo ? `V${++vCount}` : `A${++aCount}`;

      const row = document.createElement("div");
      row.className = "tv-row tv-row-track";
      row.dataset.trackId = track.id;
      row.dataset.trackKind = track.kind;
      row.dataset.locked = String(Boolean(track.locked));
      row.dataset.hidden = String(Boolean(isVideo && track.hidden));
      row.dataset.muted = String(Boolean(track.muted));

      // 軌道表頭
      const head = document.createElement("div");
      head.className = "tv-head";

      const headTop = document.createElement("div");
      headTop.className = "tv-head-top";

      const badge = document.createElement("span");
      badge.className = `tv-badge ${isVideo ? "tv-badge-video" : "tv-badge-audio"}`;
      badge.textContent = kindCode;
      badge.title = isVideo ? "影片軌（越上方圖層越前）" : "音訊軌";

      const nameEl = document.createElement("span");
      nameEl.className = "tv-track-name";
      nameEl.tabIndex = 0;
      nameEl.setAttribute("role", "button");
      nameEl.textContent = track.name || (isVideo ? `影片軌 ${vCount}` : `音訊軌 ${aCount}`);
      nameEl.title = `${nameEl.textContent}（雙擊或按 Enter 重新命名）`;
      nameEl.setAttribute("aria-label", `軌道名稱 ${nameEl.textContent}，雙擊或按 Enter 重新命名`);
      nameEl.addEventListener("dblclick", (e) => {
        e.stopPropagation();
        startInlineRename(nameEl, track, emitEdit);
      });
      nameEl.addEventListener("keydown", (e) => {
        if (e.key === "Enter" || e.key === "F2") {
          e.preventDefault();
          e.stopPropagation();
          startInlineRename(nameEl, track, emitEdit);
        }
      });

      headTop.append(badge, nameEl);

      const controls = document.createElement("div");
      controls.className = "tv-head-controls";

      const mkBtn = (action, text, title, active, disabled, onClick) => {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "tv-btn" + (active ? " is-on" : "");
        b.dataset.action = action;
        b.textContent = text;
        b.title = title;
        b.setAttribute("aria-label", title);
        if (active !== null) b.setAttribute("aria-pressed", String(Boolean(active)));
        b.disabled = Boolean(disabled);
        b.addEventListener("click", (e) => {
          e.stopPropagation();
          onClick();
        });
        return b;
      };

      controls.append(
        mkBtn("up", "↑", "上移一軌（圖層往前）", null, ti === 0, () =>
          emitEdit({ type: "order", id: track.id, delta: -1 }),
        ),
        mkBtn("down", "↓", "下移一軌（圖層往後）", null, ti === tracks.length - 1, () =>
          emitEdit({ type: "order", id: track.id, delta: 1 }),
        ),
      );
      if (isVideo) {
        controls.append(
          mkBtn("hide", track.hidden ? "隱" : "顯", track.hidden ? "顯示影片軌" : "隱藏影片軌", Boolean(track.hidden), false, () =>
            emitEdit({ type: "track", id: track.id, patch: { hidden: !track.hidden } }),
          ),
        );
      }
      controls.append(
        mkBtn("mute", "靜", track.muted ? "取消靜音" : "靜音軌道", Boolean(track.muted), false, () =>
          emitEdit({ type: "track", id: track.id, patch: { muted: !track.muted } }),
        ),
        mkBtn("lock", "鎖", track.locked ? "解除鎖定" : "鎖定軌道", Boolean(track.locked), false, () =>
          emitEdit({ type: "track", id: track.id, patch: { locked: !track.locked } }),
        ),
      );

      head.append(headTop, controls);

      // 軌道跑道
      const lane = document.createElement("div");
      lane.className = "tv-lane";
      lane.dataset.trackId = track.id;
      lane.dataset.trackKind = track.kind;
      lane.style.width = `${timelineWidth}px`;
      state.laneElements.set(track.id, lane);

      // 點擊空白處取消選取（即時讀取目前 selected 陣列，相容就地變更）
      lane.addEventListener("pointerdown", (e) => {
        if (e.button !== 0 || e.target !== lane) return;
        if (getSelectedIds(state).length > 0) {
          invokeSelect(state, []);
        }
      });

      const clips = Array.isArray(track.clips) ? track.clips : [];
      if (clips.length === 0) {
        const hint = document.createElement("span");
        hint.className = "tv-empty-lane-hint";
        hint.textContent = track.locked ? "空軌道（已鎖定）" : "空軌道";
        lane.append(hint);
      }

      for (const clip of clips) {
        const start = Math.max(0, Math.round(Number(clip.start) || 0));
        const frames = Math.max(1, Math.round(Number(clip.frames) || 1));
        const rate = clamp(Number(clip.rate) || 1, 0.25, 4);
        const fade = Math.max(0, Math.round(Number(clip.fade) || 0));
        const startPx = start * pxPerFrame;
        const widthPx = Math.max(4, frames * pxPerFrame);
        const assetInfo = assets.get(clip.asset);
        const assetLen = Number.isFinite(assetInfo?.length) ? assetInfo.length : 0;
        const url = getUrl(clip.asset);
        const isSelected = selectedSet.has(clip.id);

        const clipEl = document.createElement("div");
        clipEl.className = `tv-clip ${isVideo ? "tv-clip-video" : "tv-clip-audio"}${isSelected ? " is-selected" : ""}`;
        clipEl.tabIndex = 0;
        clipEl.setAttribute("role", "option");
        clipEl.setAttribute("aria-selected", String(isSelected));
        clipEl.dataset.clipId = clip.id;
        clipEl.dataset.trackId = track.id;
        clipEl.dataset.assetId = clip.asset || "";
        clipEl.dataset.selected = String(isSelected);
        clipEl.style.left = `${startPx}px`;
        clipEl.style.width = `${widthPx}px`;

        const displayName = clip.name || assetInfo?.name || clip.id;
        const desc = `${displayName} · ${formatTimecode(start)} (${(frames / FPS).toFixed(2)}s${rate !== 1 ? `, ${rate}×` : ""})`;
        clipEl.title = desc;
        clipEl.setAttribute("aria-label", desc);

        // 縮圖／波形畫布層
        const mediaWrap = document.createElement("div");
        mediaWrap.className = "tv-clip-media";
        const mediaCanvas = document.createElement("canvas");
        mediaCanvas.className = "tv-clip-canvas";
        mediaWrap.append(mediaCanvas);
        clipEl.append(mediaWrap);

        state.clipEntries.push({
          clip,
          track,
          kind: isVideo ? "video" : "audio",
          url,
          assetLen,
          canvas: mediaCanvas,
          startPx,
          widthPx,
          pxPerFrame,
          lastSliceKey: "",
        });

        // 首尾淡入淡出視覺斜坡
        if (fade > 0) {
          const fadePx = Math.min(widthPx * 0.5, fade * pxPerFrame);
          if (fadePx >= 2) {
            const fadeL = document.createElement("div");
            fadeL.className = "tv-clip-fade tv-clip-fade-l";
            fadeL.style.width = `${fadePx}px`;
            const fadeR = document.createElement("div");
            fadeR.className = "tv-clip-fade tv-clip-fade-r";
            fadeR.style.width = `${fadePx}px`;
            clipEl.append(fadeL, fadeR);
          }
        }

        // 片段標題列
        const label = document.createElement("div");
        label.className = "tv-clip-label";
        const labelName = document.createElement("span");
        labelName.className = "tv-clip-name";
        labelName.textContent = displayName;
        label.append(labelName);
        if (rate !== 1) {
          const rateTag = document.createElement("span");
          rateTag.className = "tv-clip-tag";
          rateTag.textContent = `${Number(rate.toFixed(2))}×`;
          label.append(rateTag);
        }
        if (!url) {
          const warnTag = document.createElement("span");
          warnTag.className = "tv-clip-tag is-warn";
          warnTag.textContent = "缺檔";
          label.append(warnTag);
        }
        clipEl.append(label);

        // 關鍵影格菱形標記
        if (Array.isArray(clip.keys) && clip.keys.length > 0) {
          const keysBar = document.createElement("div");
          keysBar.className = "tv-clip-keys";
          for (const k of clip.keys) {
            if (!k || !Number.isFinite(k.at)) continue;
            const at = clamp(k.at, 0, Math.max(0, frames - 1));
            const dot = document.createElement("span");
            dot.className = "tv-key";
            dot.style.left = `${at * pxPerFrame}px`;
            keysBar.append(dot);
          }
          clipEl.append(keysBar);
        }

        // 左右裁切把手（未鎖定才顯示）
        if (!track.locked) {
          const handleL = document.createElement("div");
          handleL.className = "tv-handle tv-handle-l";
          handleL.dataset.edge = "left";
          handleL.title = "拖動裁切起點";
          const handleR = document.createElement("div");
          handleR.className = "tv-handle tv-handle-r";
          handleR.dataset.edge = "right";
          handleR.title = "拖動裁切終點";
          clipEl.append(handleL, handleR);
          bindTrimHandle(host, state, handleL, track, clip, "left", assetLen);
          bindTrimHandle(host, state, handleR, track, clip, "right", assetLen);
        }

        state.clipElements.set(clip.id, clipEl);
        bindClipInteraction(host, state, clipEl, track, clip);
        lane.append(clipEl);
      }

      row.append(head, lane);
      canvas.append(row);
    });
  }

  // ── 4. 播放頭貫穿線、磁吸參考線與拖曳讀數 ──
  const overlay = document.createElement("div");
  overlay.className = "tv-body-overlay";
  const playheadLine = document.createElement("div");
  playheadLine.className = "tv-playhead-line";
  playheadLine.dataset.role = "playhead-line";
  const snapGuide = document.createElement("div");
  snapGuide.className = "tv-snap-guide";
  const dragTip = document.createElement("div");
  dragTip.className = "tv-drag-tip";
  overlay.append(snapGuide, playheadLine, dragTip);
  canvas.append(overlay);

  // 保存 DOM 引用
  state.playheadLineEl = playheadLine;
  state.playheadHeadEl = playheadHead;
  state.cornerTcEl = cornerTc;
  state.rulerEl = ruler;
  state.rulerTicksEl = rulerTicks;
  state.snapGuideEl = snapGuide;
  state.dragTipEl = dragTip;

  bindRulerScrub(host, state, ruler);

  host.replaceChildren(canvas);

  // 還原或依縮放錨點計算捲動位置
  if (prevZoom > 0 && prevZoom !== metrics.zoom && prevPxPerFrame > 0 && prevViewW > 0) {
    const prevPlayX = frame * prevPxPerFrame;
    const playVisible = prevPlayX >= prevScrollLeft && prevPlayX <= prevScrollLeft + prevViewW;
    if (playVisible) {
      const offsetInView = prevPlayX - prevScrollLeft;
      host.scrollLeft = Math.max(0, frame * pxPerFrame - offsetInView);
    } else {
      const centerFrame = (prevScrollLeft + prevViewW * 0.5) / prevPxPerFrame;
      host.scrollLeft = Math.max(0, centerFrame * pxPerFrame - prevViewW * 0.5);
    }
  } else {
    host.scrollLeft = prevScrollLeft;
  }
  host.scrollTop = prevScrollTop;

  // 初始定位播放頭（避免觸發跟捲）
  const savedDragging = state.dragging;
  state.dragging = true;
  updatePlayhead(host, frame);
  state.dragging = savedDragging;

  // 渲染目前可視範圍的尺規刻度、縮圖與波形
  renderVisibleRegion(host, state);
}

// 主片使用與自由軌相同的解碼佇列。只為看得到的片段取樣，縮放後依新欄寬重排。
export function mainStrip(rail,clips,urlFor){
  let observer,resize;
  const visible=new Set();
  function paint(canvas){
    const c=clips[+canvas.dataset.index],url=urlFor(c);
    const w=Math.round(canvas.clientWidth),h=Math.round(canvas.clientHeight);
    if(!url||!w||!h||!canvas.isConnected)return;
    const n=Math.max(1,Math.round(w/(h*16/9)));
    if(canvas.dataset.tiles===String(n))return;
    canvas.dataset.tiles=String(n);
    canvas.removeAttribute("data-shot");
    canvas.width=w;canvas.height=h;
    const g=canvas.getContext("2d");
    for(let i=0;i<n;i++){
      const f=c.in+Math.floor((c.out-c.in)*(i+.5)/n);
      const live=()=>canvas.isConnected&&canvas.dataset.tiles===String(n);
      thumbManager.request(url,f,(f+.5)/FPS,live,tile=>{
        if(live())g.drawImage(tile,Math.floor(i*w/n),0,Math.ceil(w/n),h);
      });
    }
  }
  observer=new IntersectionObserver(entries=>{
    for(const entry of entries){
      if(entry.isIntersecting){visible.add(entry.target);paint(entry.target);}
      else visible.delete(entry.target);
    }
  });
  resize=new ResizeObserver(()=>visible.forEach(paint));
  rail.querySelectorAll("canvas").forEach((canvas,i)=>{
    canvas.dataset.index=i;observer.observe(canvas);resize.observe(canvas);
  });
  return ()=>{observer.disconnect();resize.disconnect();visible.clear();};
}
