export const boardUses = {
  image: { anchor: "指定秒數釘圖", ref: "一般參考" },
  video: { ref: "影片參考", continue: "接著拍", guide: "整段改造", control: "動作與輪廓" },
  audio: { ref: "取音色／配樂", anchor: "指定秒數放原聲" },
};
const files = {
  image: /^h3_[a-f0-9]+\.(png|jpe?g|webp)$/i,
  video: /^h3_[a-f0-9]+(_full|_t\d+)?\.mp4$/i,
  audio: /^h3_[a-f0-9]+(_full|_t\d+)?\.wav$/i,
};
export function checkBoard(b) {
  if (b == null) return;
  const items = b.items ?? [], cast = b.cast ?? [];
  if (typeof b !== "object" || Array.isArray(b) || !Array.isArray(items) || !Array.isArray(cast) ||
      [b.off, b.live, b.refmod].some(x => x != null && typeof x !== "boolean")) throw Error("H3 素材板格式無效");
  if (cast.length > 8 || new Set(cast.map(c => c?.id)).size !== cast.length) throw Error("固定角色最多 8 位，不能重複");
  for (const c of cast) {
    if (!Number.isSafeInteger(c?.id) || c.id < 1 || typeof c.name !== "string" ||
        typeof c.look_zh !== "string" || typeof c.look_en !== "string" ||
        ![undefined, "", "paintdeck/pd_char_" + c.id].includes(c.refmod)) throw Error("固定角色資料無效");
  }
  for (const i of items) {
    if (!i || !Object.hasOwn(boardUses, i.kind) || !Object.hasOwn(boardUses[i.kind], i.use) ||
        typeof i.name !== "string" || !files[i.kind].test(i.name) ||
        (i.label != null && typeof i.label !== "string") ||
        [i.audio, i.hasSound, i.as_ref, i.off].some(x => x != null && typeof x !== "boolean"))
      throw Error("H3 素材檔名或用途無效");
    if (i.use === "anchor" && (!Number.isFinite(i.secs) || (i.secs < 0 && !(i.kind === "image" && i.secs === -1))))
      throw Error("釘圖或原聲位置要填秒數，最後一幀可填 -1");
    if (i.use === "guide" && !["", "swap", "vfx", "style"].includes(i.lora ?? "")) throw Error("改造方式無效");
    if (i.use === "control" && (!["pose", "canny", "none"].includes(i.control_type) || !Number.isFinite(i.control_strength) ||
        i.control_strength < 0 || i.control_strength > 2)) throw Error("請選控制方式，強度限 0～2");
  }
}

export const activeBoard = s => s?.h3Board?.off ? {} : s?.h3Board || {};
export const boardItems = s => (activeBoard(s).items || []).filter(i => !i.off);
export function castSheet(s) {
  const b = activeBoard(s);
  if (!b.cast?.length) return null;
  return { refmod: !!b.refmod, cast: b.cast.map((c, index) => ({
    name: c.name, speaker: "S" + (index + 1), locked: true, look_zh: c.look_zh, look_en: c.look_en, refmod: c.refmod || "",
  })) };
}
export function castPrompt(text, sheet) {
  const lines = (sheet?.cast || []).map(c => {
    const look = c.look_en || c.look_zh;
    return look ? c.name + " (" + c.speaker + "): " + look + (/[.!?。！？]$/u.test(look) ? "" : ".") : "";
  }).filter(Boolean);
  return [...lines, text].join(" ");
}
export function checkCast(s, status, assets) {
  const sheet = castSheet(s);
  if (!sheet?.refmod) return;
  if (!status?.loaded) throw Error(refmodNote(status));
  for (const c of sheet.cast.filter(c => c.refmod)) {
    const asset = assets.find(a => a.kind === "char" && a.data?.refmod?.name === c.refmod);
    if (!asset || !asset.data.refmod.file || asset.name !== c.name)
      throw Error("請在素材板移除舊的「" + c.name + "」再從資產庫加入，檢查角色卡是否已有 RefMod。");
  }
}
export function refmodNote(st) {
  if (st?.loaded) return "RefMod 就緒，只鎖有製作臉部資料的角色。";
  if (st?.installed) return "請開啟或重啟 ComfyUI 後重新整理，載入 RefMod。";
  return "鎖臉需 RefMod。到資產庫的角色卡按「做 RefMod」，依提示安裝並重啟 ComfyUI。";
}
export function applyBoard(params, shot, caps, h) {
  const b = activeBoard(shot);
  const sheet = castSheet(shot);
  if (sheet) {
    params.prompt = castPrompt(params.prompt, sheet);
    if (sheet.refmod) {
      params.refmods = sheet.cast.map(c => c.refmod).filter(Boolean);
      if (!params.refmods.length) throw Error("請先在資產庫製作 RefMod，再重新加入角色或取消鎖臉");
    }
  }
  const { items } = params;
  for (const i of boardItems(shot)) {
    const item = { kind: i.kind, name: i.name, use: i.use };
    if (i.use === "anchor") {
      item.secs = i.secs;
      if (i.kind === "image" && i.as_ref === false) item.as_ref = false;
    }
    if (i.kind === "video") {
      if (i.use === "control") {
        params.control_type = i.control_type;
        params.control_strength = i.control_strength;
      } else if (i.audio) item.audio = true;
      if (i.use === "guide") item.lora = i.lora || "";
    }
    items.push(item);
  }
  if (b.live) params.lora_mode = "live";
  const refs = kind => items.filter(x => x.kind === kind && x.use === "ref").length;
  const pics = items.filter(i => i.kind === "image" && ["ref", "anchor"].includes(i.use) && i.as_ref !== false).length;
  const videos = refs("video"), audios = refs("audio"), limits = caps.choices?.limits || {};
  if (pics > (limits.images ?? 9)) throw Error("參考圖含首尾幀最多 " + (limits.images ?? 9) + " 張，可取消釘圖的「也當參考」");
  if (videos > (limits.videos ?? 3) || audios > (limits.audios ?? 3)) throw Error("參考影片或參考聲音超出節點上限，請減少素材");
  const frames = new Set(shot?.motion && shot.last ? [-1] : []);
  for (const i of items.filter(i => i.use === "anchor")) {
    const at = i.secs === -1 ? -1 : Math.round(i.secs * 24);
    if (at >= Math.round(params.seconds * 24)) throw Error("釘圖或原聲位置超出這一鏡，請調整秒數");
    if (i.kind === "image") {
      if (frames.has(at)) throw Error("同一格只能釘一張圖，請檢查首尾幀與秒數");
      frames.add(at);
    }
  }
  const editing = items.filter(i => i.kind === "video" && i.use !== "ref");
  if (editing.length && shot?.motion) throw Error("接上一鏡動作不能同時接續、改造或控制影片");
  if (editing.filter(i => i.use !== "control").length > 1 || editing.filter(i => i.use === "control").length > 1)
    throw Error("影片接續和整段改造合計限一段，動作控制也限一段");
  if (editing.some(i => i.use === "continue") && frames.has(0)) throw Error("接著拍不能同時指定首幀或在第 0 秒釘圖");
  if (b.live && editing.some(i => i.lora)) throw Error("動態桌布不能同時套用影片改造風格");
  if (!pics && (b.live || editing.some(i => i.lora === "swap"))) throw Error("換角色或動態桌布至少需要一張參考圖");
  if (shot?.setup?.silent && items.some(i => i.audio || i.kind === "audio")) throw Error("使用聲音素材請取消「不生成聲音」");

  if (h.te) {
    if (caps.choices?.text_encoders && !caps.choices.text_encoders.includes(h.te)) throw Error("本機找不到指定的文字編碼器，請重新選擇");
    params.te = h.te;
  }
  if (h.ff_chunks > 1 && !caps.chunk) throw Error("請先補裝 KJNodes 的 MiniMaxChunkFeedForward，或將切塊改回預設");
  if (h.ff_chunks || caps.chunk) params.ff_chunks = h.ff_chunks || 8;
  if (h.split_encode === "on" && !caps.split_encode) throw Error("本機缺少兩段式編碼節點，請改回預設");
  const split = h.split_encode || (caps.split_encode ? (videos || audios ? "off" : "on") : "");
  if (split === "on") {
    if (videos || audios) throw Error("參考影片或聲音需關閉兩段式編碼，請改回預設");
    if (caps.ref_latents === false && pics && (refs("image") || b.live || editing.some(i => i.lora || i.use === "control") ||
        items.some(i => i.use === "anchor" && i.kind === "image" && (shot?.motion || i.as_ref === false || ![0, -1].includes(i.secs)))))
      throw Error("多圖參考缺少 AnimaH3AddRefLatents，請先安裝或關閉兩段式編碼");
  }
  if (split) params.split_encode = split;
}
