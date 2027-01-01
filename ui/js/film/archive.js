import { imageFields } from "./continuity.js";
import { checkTelaMedia } from "./tela-media.js";
import { checkBoard } from "./h3-board.js";
import { fps, id, validate } from "./project.js";

// 4-byte little-endian JSON 長度、UTF-8 清單、依序拼接的原檔。影片用 Blob.slice，避免整部轉 base64。
function media(p) {
  const list = p.shots.flatMap((s) => s.assets || []);
  if (p.music) list.push(p.music);
  return list;
}
function imageOwners(p) {
  return p.shots.flatMap(s => [s,...(s.assets||[]).map(a=>a.recipe?.shot).filter(Boolean)]);
}
/** 姿勢圖有兩處：使用中的，和切到 ComfyUI 時收起來的。 */
const poseLists = (s) => [s.poses, s.parked?.poses].filter(Boolean);
function images(p) {
  return new Set(imageOwners(p).flatMap((s) => [...imageFields.map((k) => s[k]),...(s.legacyRefs||[]),
    ...Object.values(s.moreRefs || {}).flat(), ...(s.h3Board?.items || []).map(x => x.name), ...(s.telaMedia?.items || []).map(x=>x.name),
    ...poseLists(s).flat().map((x) => x.file)]).filter(Boolean));
}
export async function pack(project, read, readImage) {
  const p = structuredClone(validate(project)),
    items = [],
    parts = [];
  async function add(kind, key, file) {
    if (!file?.size) throw Error("缺少素材，未建立備份");
    items.push({ kind, key, size: file.size, type: file.type });
    parts.push(file);
  }
  for (const a of media(p)) await add("media", a.id, await read(a.id));
  for (const name of images(p)) await add("image", name, await readImage(name));
  const json = new TextEncoder().encode(JSON.stringify({ format: "PaintDeckFilm1", project: p, items }));
  if (json.length > 16777216) throw Error("清單超過 16 MiB");
  const header = new DataView(new ArrayBuffer(4));
  header.setUint32(0, json.length, true);
  return new Blob([header, json, ...parts], { type: "application/octet-stream" });
}
export async function unpack(file, putImage) {
  const invalid = () => {
    throw Error("專案檔不完整或格式不支援");
  };
  if (file.size < 5) invalid();
  const size = new DataView(await file.slice(0, 4).arrayBuffer()).getUint32(0, true);
  if (size > 16777216 || size + 4 > file.size) invalid();
  const { format, project: p, items } = JSON.parse(await file.slice(4, 4 + size).text());
  if (format !== "PaintDeckFilm1" || typeof p?.title !== "string" || !Array.isArray(items)) invalid();
  validate(p);
  const files = new Map(),
    pics = new Map(),
    blobs = new Map(),
    ids = new Map();
  let pos = size + 4;
  for (const item of items) {
    if (
      !Number.isSafeInteger(item.size) ||
      item.size < 1 ||
      typeof item.key !== "string" ||
      !["media", "image"].includes(item.kind)
    )
      invalid();
    const map = item.kind === "media" ? files : pics;
    if (map.has(item.key)) invalid();
    map.set(item.key, file.slice(pos, pos + item.size, item.type));
    pos += item.size;
  }
  if (pos !== file.size || files.size !== media(p).length || pics.size !== images(p).size) invalid();
  for (const a of media(p)) {
    if (
      !files.has(a.id) ||
      ids.has(a.id) ||
      typeof a.name !== "string" ||
      !Number.isSafeInteger(a.length) ||
      a.length < 1
    )
      invalid();
    const fresh = id();
    ids.set(a.id, fresh);
    blobs.set(fresh, files.get(a.id));
    a.id = fresh;
  }
  for (const l of [...(p.layers || []), ...(p.tracks || []).flatMap(t=>t.clips)]) {
    if (!ids.has(l.asset)) invalid();
    l.asset = ids.get(l.asset);
  }
  for (const s of p.shots) {
    if (
      !Number.isSafeInteger(s.id) ||
      typeof s.prompt !== "string" ||
      typeof s.title !== "string" ||
      !Number.isSafeInteger(s.length) ||
      s.length < 1
    )
      invalid();
    if (s.asset) {
      s.asset = ids.get(s.asset);
      if (!s.asset || !s.assets?.some((a) => a.id === s.asset && a.length === s.length)) invalid();
    }
    if (s.link) {
      const fields = s.link.split(":");
      if (ids.has(fields[1])) fields[1] = ids.get(fields[1]);
      s.link = fields.join(":");
    }
    if (s.derivedFrom) s.derivedFrom.asset = ids.get(s.derivedFrom.asset);
    // 工作佇列和來源站台綁定，副本保留歷史，不從同名的另一個任務取回結果。
    if (s.job) {
      s.archivedJob = s.job;
      delete s.job;
    }
    if (s.origin?.file || s.origin?.gallery) {
      s.archivedOrigin = s.origin;
      delete s.origin;
    }
  }
  if (p.music && (!(p.music.volume >= 0 && p.music.volume <= 1) || !Number.isSafeInteger(p.music.start)))
    invalid();
  const boardFiles = new Set();
  for (const s of imageOwners(p)) {
    checkBoard(s.h3Board);
    checkTelaMedia(s.telaMedia);
    for (const i of s.telaMedia?.items || []) boardFiles.add(i.name);
    for (const i of s.h3Board?.items || []) boardFiles.add(i.name);
  }
  for (const name of images(p)) {
    if (!pics.has(name) || !(boardFiles.has(name) || /^h3_[0-9a-f]+\.(png|jpe?g|webp)$/i.test(name))) invalid();
  }
  const names = new Map(), videos = new Map();
  for (const name of images(p)) {
    const stored = await putImage(name, pics.get(name));
    if (typeof stored === "string") names.set(name, stored);
    else {
      // Old backups only knew the container duration, including any extra audio tail.
      // Use the checked video track for both the board and the saved take's recipe.
      if (stored?.kind !== "video" || !stored.preserved || !Number.isSafeInteger(stored.frames) || stored.frames < 1 ||
          !Number.isSafeInteger(stored.w) || stored.w < 1 || !Number.isSafeInteger(stored.h) || stored.h < 1 ||
          typeof stored.name !== "string" || typeof stored.audio !== "boolean") invalid();
      names.set(name, stored.name);
      videos.set(name, stored);
    }
  }
  for (const s of imageOwners(p)) for (const k of imageFields) if (s[k]) s[k] = names.get(s[k]);
  for (const s of imageOwners(p)) {
    if (s.legacyRefs) s.legacyRefs=s.legacyRefs.map(n=>names.get(n));
    if (s.moreRefs) for (const role of Object.keys(s.moreRefs)) s.moreRefs[role] = s.moreRefs[role].map(n => names.get(n));
    for (const item of s.telaMedia?.items || []) {
      const v = videos.get(item.name);
      if (v) {
        Object.assign(item, { frames: v.frames, w: v.w, h: v.h, hasSound: v.audio });
        if (!Number.isFinite(item.secs) || Math.round(item.secs * fps) !== v.frames) item.secs = v.frames / fps;
      }
      item.name = names.get(item.name);
    }
    for (const item of s.h3Board?.items || []) item.name = names.get(item.name);
    for (const list of poseLists(s)) for (const x of list) x.file=names.get(x.file);
    if (!s.link) continue;
    const fields=s.link.split(":");
    if(ids.has(fields[1])) fields[1]=ids.get(fields[1]);
    s.link=fields.join(":");
  }
  // 別人給的作品可能夾帶自訂引擎參數，先全部關掉，由使用者自己打開。
  let flags = 0;
  for (const s of imageOwners(p)) {
    for (const x of s.setup?.tune?.extra || []) if (!x.off) { x.off = true; flags++; }
    const h = s.setup?.h3, n = (h?.disable?.length || 0) + (h?.overrides?.length || 0);
    if (!n) continue;
    s.setup.h3 = { ...h, held: { disable: h.disable || [], overrides: h.overrides || [] }, disable: [], overrides: [] };
    flags += n;
  }
  for (const c of p.clips) delete c.repair;
  p.id = id();
  p.title += " · 還原";
  return { project: validate(p), blobs, flags };
}
