import { checkTelaMedia } from "./tela-media.js";
import { checkBoard } from "./h3-board.js";
export const imageFields = ["first", "last", "character", "scene", "prop"];
export const roles = { character: "人物與服裝", scene: "場景與畫風", prop: "道具與細節" };

export function roleImages(s, role) {
  return s[role] ? [s[role], ...(s.moreRefs?.[role] || [])] : [];
}
export function setRoleImages(s, role, list) {
  const names = [...new Set(list)];
  if (names.length > 9) throw Error("同一用途最多 9 張參考圖");
  s[role] = names[0] || null;
  if (names.length > 1) (s.moreRefs ??= {})[role] = names.slice(1);
  else if (s.moreRefs) delete s.moreRefs[role];
}
export function enabledRefs(s) {
  const list = [];
  for (const role of Object.keys(roles)) {
    if (!s[role + "Off"]) for (const name of roleImages(s, role)) if (!list.includes(name)) list.push(name);
  }
  if (!s.legacyOff) for(const name of s.legacyRefs||[]) if(!list.includes(name)) list.push(name);
  return list;
}

export function inheritRefs(s) {
  const copy = {};
  for (const role of Object.keys(roles)) {
    if (s[role]) {
      copy[role] = s[role];
      copy[role + "Off"] = !!s[role + "Off"];
    }
  }
  if(s.aliases)copy.aliases={...s.aliases};
  if (s.moreRefs) copy.moreRefs = structuredClone(s.moreRefs);
  if (s.h3Board?.cast?.length) copy.h3Board = { cast: structuredClone(s.h3Board.cast), refmod: !!s.h3Board.refmod, off: !!s.h3Board.off };
  if (s.legacyRefs) Object.assign(copy,{legacyRefs:[...s.legacyRefs],legacyOff:!!s.legacyOff});
  return copy;
}

// 素材板依圖片出現順序編號。先保留首尾圖原編號，再補角色與場景。
export const mentions={character:"@人物",scene:"@場景",prop:"@道具"};
export function mentionNames(s) {
  const names={...mentions};
  const seen=new Set(Object.values(mentions));
  if(s.aliases!=null){
    if(typeof s.aliases!=="object"||Array.isArray(s.aliases))throw Error("參考名稱格式無效");
    for(const [role,value] of Object.entries(s.aliases)){
      if(!Object.hasOwn(roles,role)||typeof value!=="string"||!/^([\p{L}\p{N}_-]{1,32})$/u.test(value))
        throw Error("參考名稱限 1～32 個文字、數字、底線或連字號");
      const token="@"+value;
      if(seen.has(token))throw Error("參考名稱不可重複或使用保留名稱");
      seen.add(token);
      names[role]=token;
    }
  }
  return names;
}
export function resolveMentions(text,s,ordered) {
  const tokens=new Map([...Object.entries(mentions),...Object.entries(mentionNames(s))].map(([role,name])=>[name,role]));
  const pattern=new RegExp([...tokens.keys()].sort((a,b)=>b.length-a.length).join("|"),"gu");
  return text.replace(pattern,token=>{
    const role=tokens.get(token);
    const n=ordered.indexOf(s[role]);
    if(!s[role]||s[role+"Off"]||n<0)throw Error("請先加入並啟用 "+token+" 參考圖");
    return "<Picture "+(n+1)+">";
  });
}
export function referencePrompt(s, items) {
  const hints = [];
  for (const role of Object.keys(roles)) {
    if (!s[role] || s[role + "Off"]) continue;
    const pictures = roleImages(s, role).map(name => {
      let index = items.findIndex((x) => x.name === name);
      if (index < 0) index = items.push({ kind: "image", name, use: "ref" }) - 1;
      return "<Picture " + (index + 1) + ">";
    });
    hints.push("Keep the " + (role === "character" ? "character identity, hair and outfit" : role === "prop" ? "prop design, material and markings" : "setting, architecture and color palette") +
      " of " + pictures.join(" and ") + ".");
  }
  if (!s.legacyOff) for(const name of s.legacyRefs||[]) {
    if(!items.some(x=>x.name===name)) items.push({kind:"image",name,use:"ref"});
  }
  return [...hints, resolveMentions(s.prompt,s,items.map(item=>item.name))].join(" ");
}

export const motionCount = 22;
export function checkMotionSize({ width, height }) {
  if (![width, height].every((n) => n >= 32 && n % 32 === 0))
    throw Error("不能沿用 " + width + "×" + height + "。H3 的寬高都要是 32 的倍數，請取消沿用原片尺寸。");
}

export function motionRange(s, prev, caps) {
  if (caps.motion_frames !== motionCount) throw Error("請更新繪匣後端，並檢查 ImageBatch、MiniMaxH3AddGuide、ImageFromBatch、TrimAudioDuration 節點");
  if (s.motionNative && !caps.motion_native) throw Error("目前後端未支援沿用原片尺寸，請更新繪匣");
  if (s.first || !s.link) throw Error("動作接續需要連結上一鏡，請先移除首幀");
  if (s.last && !caps.motion_end) throw Error("目前後端未支援動作收尾，請先更新繪匣或移除尾幀");
  if (prev.out - prev.in < motionCount) throw Error("上一段可見畫面不足 22 幀");
  return Array.from({ length: motionCount }, (_, i) => prev.out - motionCount + i);
}

export function checkRefs(s) {
  mentionNames(s);
  checkBoard(s.h3Board);
  checkTelaMedia(s.telaMedia);
  if (s.moreRefs != null) {
    if (typeof s.moreRefs !== "object" || Array.isArray(s.moreRefs)) throw Error("參考圖分組無效");
    for (const [role, list] of Object.entries(s.moreRefs)) {
      if (!Object.hasOwn(roles, role) || !s[role] || !Array.isArray(list) || list.length > 8 ||
          list.some(n => typeof n !== "string" || !/^h3_[0-9a-f]+\.(png|jpe?g|webp)$/i.test(n)) ||
          new Set([s[role], ...list]).size !== list.length + 1) throw Error("同用途參考圖重複或格式無效");
    }
  }
  if(s.legacyRefs!=null && (!Array.isArray(s.legacyRefs)||s.legacyRefs.some(x=>typeof x!=="string"||!/^h3_[a-f0-9]+\.(png|jpe?g|webp)$/i.test(x)))) throw Error("舊案參考圖檔名無效");
  if (s.motionNative != null && typeof s.motionNative !== "boolean") throw Error("原片尺寸設定無效");
  if (s.motion != null && typeof s.motion !== "boolean") throw Error("動作接續設定無效");
  for (const role of Object.keys(roles)) {
    if (s[role] != null && (typeof s[role] !== "string" || !/^h3_[0-9a-f]+\.(png|jpe?g|webp)$/i.test(s[role])))
      throw Error("參考圖檔名無效");
    if (s[role + "Off"] != null && typeof s[role + "Off"] !== "boolean") throw Error("參考圖開關無效");
  }
  if (s.seed != null && (!Number.isSafeInteger(s.seed) || s.seed < 0 || s.seed > 2147483647))
    throw Error("種子須為 0 到 2147483647 的整數，留空為隨機");
}
/** 僅比較同一片段尾端的局部反差，避免把換景、運鏡、刻意景深直接判定為劣化。 */
export function detail(gray, width) {
  let sum = 0;
  for (let i = width + 1; i < gray.length - width - 1; i++) {
    if (i % width === 0 || i % width === width - 1) continue;
    sum += Math.abs(4 * gray[i] - gray[i - 1] - gray[i + 1] - gray[i - width] - gray[i + width]);
  }
  return sum / ((width - 2) * (gray.length / width - 2));
}

export function tailFrames(clip, motion = false) {
  const frames = [];
  for (let i = clip.out - 1; i >= Math.max(clip.in, clip.out - (motion ? 23 : 13)); i -= 2) frames.unshift(i);
  return frames;
}

export function suggest(scores) {
  const last = scores.length - 1;
  const peak = Math.max(...scores);
  if (peak < 1 || scores[last] >= 0.85 * peak) return last;
  return scores.findLastIndex((v) => v >= peak * 0.95);
}

export function sampleTail(clip, grab, motion = false) {
  return sampleFrames(tailFrames(clip, motion), grab);
}
async function sampleFrames(frames, grab, fixed = false) {
  const rows = [];
  for (const frame of frames) {
    const source = await grab(frame);
    const canvas = document.createElement("canvas");
    canvas.width = 256;
    canvas.height = fixed ? 144 : Math.max(8, Math.min(512, Math.round(256 * source.height / source.width)));
    const ctx = canvas.getContext("2d");
    const scale = Math.min(canvas.width / source.width, canvas.height / source.height);
    const w = source.width * scale, h = source.height * scale;
    ctx.drawImage(source, (canvas.width - w) / 2, (canvas.height - h) / 2, w, h);
    const pixels = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
    const gray = new Uint8Array(pixels.length / 4);
    for (let i = 0; i < gray.length; i++) {
      const j = i * 4;
      gray[i] = (pixels[j] * 77 + pixels[j + 1] * 150 + pixels[j + 2] * 29) >> 8;
    }
    rows.push({ frame, canvas, gray, score: detail(gray, canvas.width) });
  }
  return rows;
}

export function sampleChanges(rows) {
  return rows.slice(1).map(({ gray }, i) => {
    const prev = rows[i].gray;
    let sum = 0;
    for (let j = 0; j < gray.length; j++) sum += Math.abs(gray[j] - prev[j]);
    return sum / gray.length;
  });
}

export function joinStats(rows, index) {
  const diffs = sampleChanges(rows);
  const [jump] = diffs.splice(index - 1, 1);
  diffs.sort((a, b) => a - b);
  const mid = Math.floor(diffs.length / 2);
  const typical = !diffs.length ? null : diffs.length % 2 ? diffs[mid] : (diffs[mid - 1] + diffs[mid]) / 2;
  return { jump, typical };
}

export async function inspectJoin(left, right, grabLeft, grabRight) {
  const before = Array.from({ length: Math.min(3, left.out - left.in) }, (_, i) => left.out - 1 - i).reverse();
  const after = Array.from({ length: Math.min(3, right.out - right.in) }, (_, i) => right.in + i);
  const rows = [...await sampleFrames(before, grabLeft, true), ...await sampleFrames(after, grabRight, true)];
  return { rows, index: before.length, ...joinStats(rows, before.length) };
}
