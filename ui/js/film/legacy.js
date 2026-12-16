import { create, clipFor, fps, id, validate } from "./project.js";

// 僅對應使用者挑選的檔案，project.json 內的 src 只用來比對檔名。
export async function convertCut(doc, files, inspect) {
  if (!Array.isArray(doc?.media) || !Array.isArray(doc?.clips)) throw Error("請選 FableCut 的 project.json");
  const p = create(String(doc.name || "FableCut") + " · 副本", []),
    blobs = new Map(),
    sources = new Map(),
    notes = [];
  const clips = doc.clips
    .filter((c) => !c.disabled && !doc.disabledTracks?.includes(c.track))
    .sort((a, b) => a.start - b.start);
  const videos = clips.filter((c) => c.kind === "video");
  const tracks = [...new Set(videos.map((c) => c.track))].sort(
    (a, b) => parseInt(a.slice(1)) - parseInt(b.slice(1)),
  );
  if (!videos.length) throw Error("沒有可轉入的影片軌");
  const ignored = clips.length - videos.length;
  if (ignored) notes.push(ignored + " 個非影片片段留在舊案");
  let cursor = 0;
  for (const track of tracks)
    for (const c of videos.filter((c) => c.track === track)) {
      const meta = doc.media.find((m) => m.id === c.mediaId);
      if (!meta) throw Error("來源資料缺失：" + c.name);
      let s = sources.get(meta.id);
      if (!s) {
        const name = decodeURIComponent(
          String(meta.src || "")
            .split(/[?#]/)[0]
            .split(/[\\/]/)
            .pop(),
        );
        let matches = files.filter((f) => f.name === name);
        if (!matches.length) matches = files.filter((f) => f.name === meta.name);
        if (matches.length !== 1) throw Error("請連同唯一的來源影片一起選取：" + (name || meta.name));
        const file = matches[0],
          length = await inspect(file);
        const a = { id: id(), name: file.name, length };
        s = {
          id: sources.size,
          title: String(meta.name || file.name),
          take: 0,
          prompt: "",
          link: null,
          length,
          asset: a.id,
          assets: [a],
        };
        p.shots.push(s);
        sources.set(meta.id, s);
        blobs.set(a.id, file);
      }
      const pos = Math.round(c.start * fps),
        offset = Math.round((c.in ?? 0) * fps),
        frames = Math.round((c.start + c.duration) * fps) - pos;
      if (
        ![pos, offset, frames].every(Number.isSafeInteger) ||
        pos < 0 ||
        offset < 0 ||
        frames < 1 ||
        offset + frames > s.length ||
        (c.props?.speed != null && c.props.speed !== 1)
      )
        throw Error("片段變速或剪點無法對應，請用舊剪輯台開啟：" + c.name);
      const volume = Math.max(0, Math.min(1, c.props?.volume ?? 1));
      if (track === tracks[0]) {
        if (pos !== cursor) throw Error("主軌有空隙或重疊，請用舊剪輯台開啟，避免剪點移位");
        p.clips.push({ ...clipFor(s), in: offset, out: offset + frames, volume });
        cursor += frames;
      } else {
        if (pos + frames > cursor) throw Error("疊影超出主軌長度，請用舊剪輯台開啟");
        (p.layers ??= []).push({
          key: id(),
          asset: s.asset,
          start: pos,
          offset,
          frames,
          width: 100,
          x: 0,
          y: 0,
          volume,
          opacity: 1,
        });
      }
    }
  notes.push("保留影片剪點及片段音量，疊影以全畫面加入。原轉場、特效、變形、獨立音軌、字幕與動畫未套用。");
  p.migrationNotes = notes;
  return { project: validate(p), blobs, notes };
}
