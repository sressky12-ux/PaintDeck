import { fps, id, sum } from "./project.js";
export function addLayer(project, asset, start) {
  const remaining = sum(project.clips) - start;
  if (remaining < 1 || !asset) throw Error("請選擇影片及起點");
  const item = {
    key: id(),
    asset: asset.id,
    start,
    offset: 0,
    frames: Math.min(remaining, asset.length),
    x: 60,
    y: 5,
    width: 35,
    opacity: 1,
    volume: 0,
  };
  (project.layers ??= []).push(item);
  return item.key;
}
export function validateLayers(p) {
  const sources = new Map(p.shots.flatMap((s) => s.assets || []).map((a) => [a.id, a.length]));
  const keys = new Set();
  if (!Array.isArray(p.layers) || p.layers.length > 64) throw Error("最多支援 64 條疊影軌");
  for (const l of p.layers) {
    if (
      !l.key ||
      keys.has(l.key) ||
      !sources.has(l.asset) ||
      ![l.start, l.offset, l.frames, l.x, l.y, l.width].every(Number.isSafeInteger) ||
      l.offset < 0 ||
      l.frames < 1 ||
      l.offset + l.frames > sources.get(l.asset) ||
      l.start < 0 ||
      l.x < 0 ||
      l.y < 0 ||
      l.width < 5 ||
      Math.max(l.x, l.y) + l.width > 100 ||
      ![l.volume, l.opacity].every((v) => Number.isFinite(v) && v >= 0 && v <= 1)
    )
      throw Error("疊影軌超出素材或畫面範圍");
    keys.add(l.key);
  }
}
export function layerTime(l, frame) {
  const elapsed = frame - l.start;
  return elapsed < 0 || elapsed >= l.frames ? null : (elapsed + l.offset) / fps;
}
export class PreviewLayers {
  constructor(host) {
    this.host = host;
    this.nodes = new Map();
  }
  pause() {
    for (const v of this.nodes.values()) v.pause();
  }
  sync(layers, urls, frame, playing) {
    const active = new Set();
    for (const [i, l] of layers.entries()) {
      const time = layerTime(l, frame);
      if (time == null) continue;
      active.add(l.key);
      let v = this.nodes.get(l.key);
      if (!v) {
        v = document.createElement("video");
        v.playsInline = true;
        this.nodes.set(l.key, v);
        this.host.append(v);
        v.onerror = () => {
          this.host.title = "疊影素材無法解碼";
        };
      }
      if (v.src !== urls.get(l.asset)) v.src = urls.get(l.asset);
      Object.assign(v.style, {
        zIndex: i + 1,
        left: l.x + "%",
        top: l.y + "%",
        width: l.width + "%",
        height: l.width + "%",
        opacity: l.opacity,
      });
      v.volume = l.volume;
      if (!playing || Math.abs(time - v.currentTime) > 0.1) v.currentTime = time + (playing ? 0 : 0.5 / fps);
      if (playing && v.paused) v.play().catch(() => {});
    }
    for (const [k, v] of this.nodes)
      if (!active.has(k)) {
        v.pause();
        v.remove();
        this.nodes.delete(k);
      }
  }
}
