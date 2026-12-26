/**
 * 姿勢圖的純運算，不碰 DOM。
 * 一張姿勢＝{file:"h3_….png", at:整數|null, off?:true}；at=null 不釘格只當參考，off 保留但不送出。
 */
export const poseLimit = 64;

const pinned = (p) => !p.off && p.at !== null;
const byAt = (a, b) => a.at - b.at;
const clamp = (n, low, high) => Math.max(low, Math.min(high, n));

export function checkPoses(poses, length) {
  if (!Array.isArray(poses) || poses.length > poseLimit) throw Error("姿勢圖最多 " + poseLimit + " 張");
  const taken = new Set();
  for (const p of poses) {
    if (typeof p?.file !== "string" || !/^h3_[0-9a-f]+\.(png|jpe?g|webp)$/i.test(p.file)) throw Error("姿勢圖檔名無效");
    if (p.off !== undefined && typeof p.off !== "boolean") throw Error("姿勢圖的啟用狀態無效");
    if (p.at !== null && !Number.isInteger(p.at)) throw Error("姿勢圖的格數要是整數，或設為不釘格");
    if (!pinned(p)) continue;
    if (p.at < 0 || p.at >= length) throw Error("姿勢圖的格數要在片長之內（0～" + (length - 1) + "）");
    if (taken.has(p.at)) throw Error("第 " + p.at + " 格已經有姿勢圖，請錯開");
    taken.add(p.at);
  }
  return poses;
}

/** 送出順序，也就是提示詞裡 <Picture N> 的編號。 */
export function activePoses(poses) {
  return [...poses.filter(pinned).sort(byAt), ...poses.filter((p) => !p.off && p.at === null)];
}

/** 關閉中的不佔位置，否則畫面上看得到的反而排不平均。 */
export function spreadPoses(poses, length) {
  const order = poses.filter(pinned).sort(byAt), n = Math.min(order.length, length);
  const spot = new Map(order.map((p, i) => [p, i >= n ? null : n < 2 ? 0 : Math.round((i * (length - 1)) / (n - 1))]));
  return poses.map((p) => (spot.has(p) ? { ...p, at: spot.get(p) } : p));
}

/** 最大空隙裡的落點：兩張之間取中點，片頭片尾直接貼邊；沒有空格回 null。 */
export function gapFrame(poses, length) {
  const at = poses.filter((p) => pinned(p) && p.at < length).map((p) => p.at).sort((a, b) => a - b);
  if (!at.length) return length > 0 ? 0 : null;
  const gaps = at.slice(1).map((b, i) => ({ size: b - at[i], at: Math.round((at[i] + b) / 2) })).filter((g) => g.size > 1);
  gaps.push({ size: length - 1 - at.at(-1), at: length - 1 }, { size: at[0], at: 0 });
  const best = gaps.reduce((a, b) => (b.size > a.size ? b : a));
  return best.size > 0 ? best.at : null;
}

/** 想放的格被佔了就找最近的空格；dir 為 ±1 時只往那個方向找，方向鍵才不會原地彈回。 */
export function freeFrame(poses, want, length, dir = 0) {
  const taken = new Set(poses.filter(pinned).map((p) => p.at));
  const from = clamp(Math.round(want), 0, length - 1);
  for (let d = 0; d < length; d++)
    for (const n of dir ? [from + dir * d] : [from + d, from - d])
      if (n >= 0 && n < length && !taken.has(n)) return n;
  return null;
}

export function addPoses(poses, files, length) {
  if (!poses.some(pinned)) return [...poses, ...spreadPoses(files.map((file, at) => ({ file, at })), length)];
  const out = [...poses];
  for (const file of files) out.push({ file, at: gapFrame(out, length) });
  return out;
}

/** 拖放加入：第一張就在放下的那格，其餘平均排到下一張（或片尾）之前。 */
export function dropPoses(poses, files, at, length) {
  const later = poses.filter((p) => pinned(p) && p.at > at && p.at < length).map((p) => p.at);
  const end = later.length ? Math.min(...later) : length - 1;
  const steps = Math.max(1, files.length - (later.length ? 0 : 1));
  const out = [...poses];
  files.forEach((file, i) => out.push({ file, at: freeFrame(out, at + (i * (end - at)) / steps, length) }));
  return out;
}

export function fitPoses(poses, length) {
  const over = poses.filter((p) => pinned(p) && p.at >= length).sort(byAt);
  const last = Math.max(-1, ...poses.filter((p) => pinned(p) && p.at < length).map((p) => p.at));
  const room = length - 1 - last, n = Math.min(over.length, room);
  const spot = new Map(over.map((p, i) => [p, i < n ? last + Math.round(((i + 1) * room) / n) : null]));
  return { poses: poses.map((p) => (spot.has(p) ? { ...p, at: spot.get(p) } : p)), moved: over.length };
}

/** 引擎在 latent 上分窗（每 17 格對 5 個 latent），直接用像素格除會在邊界差一窗。 */
export function windowPlan(frames, win) {
  if (!win?.frames || frames <= win.frames) return [{ start: 0, end: frames }];
  const latent = (f) => (5 * (f - 5)) / 17 + 2, pixel = (l) => ((l - 2) * 17) / 5 + 5;
  const snap = (f) => Math.max(0, Math.round((f - 5) / 17)) * 5 + 2;
  const size = Math.max(7, snap(win.frames));
  // 重疊不小於窗長時引擎會自己報錯；這裡只要保證每窗都有前進，畫面才算得完。
  const overlap = win.overlap ? Math.min(size - 5, snap(win.overlap)) : 0;
  const step = size - overlap, count = Math.max(1, 1 + Math.ceil((latent(frames) - size) / step));
  const shared = overlap ? pixel(overlap) : 0, end = (i) => Math.round(pixel(size + i * step));
  return Array.from({ length: count }, (_, i) => ({
    start: i ? end(i - 1) - shared : 0,
    end: i === count - 1 ? frames : Math.min(frames, end(i)),
  }));
}

export function beatsOf(prompt) {
  const list = String(prompt ?? "").split("||").map((x) => x.trim()).filter(Boolean);
  return list.length ? list : [""];
}
