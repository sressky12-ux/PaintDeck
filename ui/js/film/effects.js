// 預覽與即時輸出共用。兩個縮放關鍵影格與首尾淡黑均以片段內時間計算。
export function effects(c, frame) {
  const end = Math.max(0, c.out - c.in - 1);
  const f = Math.max(0, Math.min(end, frame));
  const start = c.zoomIn ?? 100,
    finish = c.zoomOut ?? 100;
  const fade = Math.min(c.fade || 0, Math.floor(end / 2));
  return {
    scale: (start + ((finish - start) * f) / Math.max(1, end)) / 100,
    opacity: fade ? Math.min(1, f / fade, (end - f) / fade) : 1,
  };
}
export function musicAt(music, frame) {
  if (!music) return null;
  const local = frame - music.start;
  if (local < 0 || local >= music.length) return null;
  const fade = music.fade || 0;
  return {
    time: local / 24,
    volume: music.volume * (fade ? Math.min(1, local / fade, (music.length - local) / fade) : 1),
  };
}
