// 繪匣多軌時間軸媒體快取：限併發影片縮圖擷取與音訊波形峰值解碼
import { clamp } from "./track-math.js";

export const TILE_W = 74;
export const TILE_H = 50;
const MAX_VIDEO_CONCURRENCY = 2;
const MAX_THUMB_CACHE = 300;
const MAX_AUDIO_CONCURRENCY = 2;
const MAX_WAVE_CACHE = 64;
export const WAVE_PEAKS_PER_SEC = 100;
const VIDEO_SEEK_TIMEOUT_MS = 8000;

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

export const thumbManager = new ThumbManager();
export const waveManager = new WaveManager();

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
