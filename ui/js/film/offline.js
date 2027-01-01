import { len, validate } from "./project.js";
import { checkTracks, duration } from "./tracks.js";
import { checkSubtitles, filter } from "./finish.js";

// 字卡與獨立字幕共用畫布：720 基準，最多兩行，末行基線 660、行距 54。
// band=true 只畫下方四分之一字帶（後端疊在 y=3/4 高），省記憶體。
async function caption(text, h, band = false) {
  const lines = String(text).split("\n").slice(-2);
  const canvas = document.createElement("canvas");
  canvas.width = (h * 16) / 9;
  canvas.height = band ? h / 4 : h;
  const g = canvas.getContext("2d");
  g.scale(h / 720, h / 720);
  if (band) g.translate(0, -540);
  g.textAlign = "center";
  g.lineWidth = 6;
  g.lineJoin = "round";
  g.font = "bold 44px sans-serif";
  lines.forEach((line, i) => {
    const y = 660 - (lines.length - 1 - i) * 54;
    g.strokeText(line, 640, y, 1200);
    g.fillStyle = "white";
    g.fillText(line, 640, y, 1200);
  });
  return new Promise((resolve, reject) => canvas.toBlob((b) => (b ? resolve(b) : reject(Error("無法產生字幕")))));
}

// 片段是否實際出畫面／出聲。隱藏又無聲的片段不上傳素材，只用來撐出時間軸長度。
function contributes(t, c) {
  const keys = c.keys || [];
  const seen = t.kind === "video" && !t.hidden && (keys.length ? keys.some((k) => k.opacity > 0) : c.opacity > 0);
  const heard = !t.muted && (keys.length ? keys.some((k) => k.volume > 0) : c.volume > 0);
  return seen || heard;
}
function gradeOf(c) {
  if (c.grade === undefined) return null;
  filter(c.grade);
  const { brightness, contrast, saturation } = c.grade;
  return brightness === 1 && contrast === 1 && saturation === 1 ? null : { brightness, contrast, saturation };
}

export async function manifest(p, height, read) {
  // 規則以 tracks.js／finish.js 為準（validate 內也會呼叫）
  validate(p);
  checkTracks(p);
  if (p.subtitles !== undefined) checkSubtitles(p.subtitles, duration(p));
  const files = [],
    ids = new Map();
  async function file(key) {
    if (!key) throw Error("還有待拍片段，請先套用影片版本");
    if (!ids.has(key)) {
      const blob = await read(key);
      if (!blob?.size) throw Error("缺少來源檔案");
      ids.set(key, files.push(blob) - 1);
    }
    return ids.get(key);
  }
  const plan = { height, clips: [], layers: [] };
  if (p.seamMs && p.clips.length > 1) plan.seam_ms=p.seamMs;
  for (const c of p.clips) {
    const entry = {
      file: await file(p.shots.find((s) => s.id === c.id).asset),
      start: c.in,
      frames: len(c),
      volume: c.volume,
      zoom: [c.zoomIn ?? 100, c.zoomOut ?? 100],
      fade: Math.min(c.fade || 0, Math.floor(len(c) / 2)),
    };
    if (c.sharpen) entry.sharpen = c.sharpen;
    const grade = gradeOf(c);
    if (grade) entry.grade = grade;
    if (c.caption) entry.caption = files.push(await caption(c.caption, height)) - 1;
    plan.clips.push(entry);
  }
  for (const { asset, start, offset, frames, x, y, width, opacity, volume } of p.layers || []) {
    plan.layers.push({ file: await file(asset), start, offset, frames, x, y, width, opacity, volume });
  }
  if (p.tracks?.length) {
    plan.tracks = [];
    for (const t of p.tracks) {
      const clips = [];
      for (const c of t.clips) {
        const keys = (c.keys || []).map(({ at, x, y, width, opacity, volume }) => ({ at, x, y, width, opacity, volume }));
        const { start, offset, frames, volume, opacity, x, y, width, rate, fade } = c;
        const entry = { start, offset, frames, volume, opacity, x, y, width, rate, fade, keys };
        if (contributes(t, c)) entry.file = await file(c.asset);
        clips.push(entry);
      }
      plan.tracks.push({ kind: t.kind, muted: t.muted, hidden: t.hidden, clips });
    }
  }
  if (p.subtitles?.length) {
    plan.subtitles = [];
    for (const s of p.subtitles)
      plan.subtitles.push({ file: files.push(await caption(s.text, height, true)) - 1, start: s.start, frames: s.frames });
  }
  const m = p.music;
  if (m)
    plan.music = { file: await file(m.id), start: m.start, frames: m.length, fade: m.fade || 0, volume: m.volume };
  return { plan, files };
}
export async function renderMP4(project, height, read, signal) {
  const { plan, files } = await manifest(project, height, read);
  const data = new FormData();
  data.append("plan", JSON.stringify(plan));
  for (const file of files) data.append("file", file, "media");
  const r = await fetch("/api/film/render", { method: "POST", body: data, signal });
  if (!r.ok) throw Error((await r.json().catch(() => null))?.error || "離線輸出失敗，請確認伺服器版本與 FFmpeg");
  if (plan.clips.some((c) => c.sharpen) && r.headers.get("x-paintdeck-sharpen") !== "on")
    throw Error("伺服器未確認套用銳化，請更新繪匣或關閉銳化後再匯出");
  const features = (r.headers.get("x-paintdeck-film") || "").split(",");
  for (const [need, used] of [
    ["seam", plan.seam_ms],
    ["tracks", plan.tracks],
    ["subtitles", plan.subtitles],
    ["grade", plan.clips.some((c) => c.grade)],
  ])
    if (used && !features.includes(need)) throw Error(need==="seam"?"伺服器尚未支援剪點淡化，請更新或關閉後再匯出":"伺服器版本過舊，未套用多軌、字幕或調色，請更新繪匣");
  return r.blob();
}
