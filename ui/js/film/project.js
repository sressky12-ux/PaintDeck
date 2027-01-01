// 成片以 24 fps 的整數格編輯。來源素材保留原檔，out 不含該幀。
import { checkRefs, enabledRefs, resolveMentions } from "./continuity.js";
import { compose, checkBeats } from "./beats.js";
import { settings } from "./recipe.js";
import { checkSubtitles, filter } from "./finish.js";
import { checkTracks, duration } from "./tracks.js";
import { validateLayers } from "./layers.js";
export const fps = 24;
export const id = () => crypto.randomUUID();
export const len = (clip) => clip.out - clip.in;
export const sum = (clips) => clips.reduce((n, c) => n + len(c), 0);
export const clipFor = (s) => ({ clipId: id(), id: s.id, in: 0, out: s.length, volume: 1, caption: "" });
export function create(title, shots = [{ id: 0, title: "第一鏡", prompt: "", take: 0, length: 120, link: null }]) {
  return { schemaVersion: 1, id: id(), title, fps, shots, clips: shots.map(clipFor) };
}
export function validate(p) {
  if (p?.schemaVersion !== 1 || p.fps !== fps || !p.id || !p.clips?.length) throw Error("無法讀取此專案版本");
  if (p.seamMs!==undefined&&![0,3,5,10,20].includes(p.seamMs)) throw Error("主片剪點淡化值無效");
  const map = new Map(p.shots.map((s) => [s.id, s]));
  if (map.size !== p.shots.length) throw Error("鏡頭識別碼重複");
  for (const s of p.shots) { checkRefs(s); if(s.slate!=null&&(typeof s.slate!=="string"||s.slate.length>1600))throw Error("場記最多 1600 字"); settings(s); checkBeats(s); }
  const seen = new Set();
  for (const c of p.clips) {
    const s = map.get(c.id);
    if (
      !s || s.audioOnly ||
      !c.clipId ||
      ![0, 25, 45].includes(c.sharpen ?? 0) ||
      seen.has(c.clipId) ||
      ![c.in, c.out, s.length].every(Number.isSafeInteger) ||
      c.in < 0 ||
      c.out > s.length ||
      len(c) < 1 ||
      !(c.volume >= 0 && c.volume <= 1)
    )
      throw Error("片段資料或剪點無效");
    filter(c.grade);
    seen.add(c.clipId);
  }
  if (p.layers != null) validateLayers(p);
  checkTracks(p);
  if(p.subtitles!==undefined)checkSubtitles(p.subtitles,duration(p));
  return p;
}
export function split(p, i, offset) {
  const c = p.clips[i];
  if (!Number.isInteger(offset) || offset <= 0 || offset >= len(c)) throw Error("請在片段內分割");
  const at = c.in + offset;
  p.clips.splice(i + 1, 0, { ...c, clipId: id(), in: at });
  c.out = at;
}
export function adopt(p, s, asset) {
  const refs = p.clips.filter((c) => c.id === s.id);
  if (!Number.isSafeInteger(asset.length) || asset.length < 1 || refs.some((c) => c.out > asset.length))
    throw Error("候選版本短於現有剪點，請先裁切。");
  s.asset = asset.id;
  s.length = asset.length;
}
export function fromLegacy(data, chain) {
  if (!data.segments?.length) throw Error("這份草稿還沒有分鏡");
  const p = create(
    data.title + " · 副本",
    data.segments.map((s, i) => {
      const seconds = Number(chain ? s.secs : (s.seconds ?? data.settings?.seconds ?? 5));
      if (!Number.isFinite(seconds) || seconds <= 0) throw Error("第 " + (i + 1) + " 鏡的秒數無效");
      return {
        id: i,
        title: s.title || "鏡頭 " + (i + 1),
        prompt: (chain ? s.text : s.video || s.summary) || "",
        length: Math.round(seconds * fps),
        take: 0,
        link: null,
        first: i === 0 && chain ? data.first : null,
        last: chain ? s.last : null,
        ...(Number.isSafeInteger(s.seed) && s.seed >= 0 && s.seed <= 2147483647 ? {seed:s.seed} : {}),
        ...(chain ? {legacyRefs:(s.refs ?? data.refs ?? [data.ref]).filter(x=>typeof x==="string" && /^h3_[a-f0-9]+\.(png|jpe?g|webp)$/i.test(x))} : {}),
        origin: {
          id: data.id,
          index: i,
          take: s.selected_take,
          gallery: chain ? null : s.video_id,
          file: chain ? s.files?.end || s.takes?.find((t) => t.id === s.pending_take)?.result?.files?.end : null,
        },
      };
    }),
  );
  for (let i = 1; i < p.shots.length; i++)
    if (chain || data.segments[i].continue) p.shots[i].link = [i - 1, 0, p.shots[i - 1].length].join(":");
  p.origin = { type: chain ? "chain" : "director", id: data.id };
  return validate(p);
}
/** H3 節點上限 3600 格，且只收 17k+5，能拍的最大值是 3592。 */
export const comfyMax = 3592;
export function draft(p, index, single = false) {
  const clips = single ? [p.clips[index]] : p.clips;
  if (clips.length > 99) throw Error("一次最多 99 鏡");
  const seen = new Set();
  let previous;
  const segments = clips.map((c, i) => {
    const s = p.shots.find((x) => x.id === c.id);
    const exactRetake = single && s.retakeWindow && s.retakeWindow.start === c.in && s.retakeWindow.end === c.out;
    if (s.asset || seen.has(s.id) || (!exactRetake && (c.in || c.out !== s.length)))
      throw Error("請選未裁切的待拍鏡頭，或用單鏡另存");
    if (i && (s.first || s.link !== [previous.id, previous.take, previous.length].join(":")))
      throw Error("第 " + (i + 1) + " 鏡接續不相符，請改用單鏡或重新確認接續");
    if (s.poses?.some((x) => !x.off)) throw Error("這一鏡有姿勢圖，只有 Tela 會用。請把引擎切到 Tela，或先清空姿勢圖");
    if (!s.prompt.trim()) throw Error("請填寫第 " + (i + 1) + " 鏡提示詞");
    // 長片逐段接續時，接續節點要求每段至少 2 秒。
    if (s.length > comfyMax || (!single && s.length < 2 * fps)) throw Error("第 " + (i + 1) + " 鏡的長度超出 ComfyUI 節點範圍（" + (single ? "最長 149" : "2～149") + " 秒）");
    seen.add(s.id);
    previous = s;
    const refs = enabledRefs(s);
    const text=compose(s);
    if(!single && (s.first||s.last) && resolveMentions(text,s,refs)!==text)throw Error("長片首尾幀與素材編號可能衝突，請改用本機拍此鏡");
    return { ...(refs.length ? { refs } : {}), text: single ? text : resolveMentions(text,s,refs), secs: s.length / fps, last: s.last || null, lines: [], status: "todo" };
  });
  return {
    title: p.title + " · 拍攝稿",
    review: true,
    aspect: "16:9",
    first: p.shots.find((s) => s.id === clips[0].id).first || null,
    segments,
  };
}

/** 用原片兩側的畫面補足模型最短秒數，成片只取原剪點範圍。 */
export function retakeRange(c, length) {
  const n = len(c),
    frames = Math.max(5 * fps, Math.ceil(n / fps) * fps);
  if (frames > 15 * fps) throw Error("超過 15 秒，請先分割片段");
  if (length < frames) throw Error("原片缺少足夠的前後畫面，請改用補拍或延伸");
  const start = Math.min(length - frames, Math.max(0, c.in - Math.floor((frames - n) / 2)));
  return { start, end: start + frames, frames, inside: c.in - start };
}
