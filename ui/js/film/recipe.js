import { compose } from "./beats.js";
import { checkRefs, enabledRefs, motionCount, resolveMentions } from "./continuity.js";
import { activePoses, beatsOf, checkPoses, windowPlan } from "./poses.js";

// 常用尺寸只是捷徑，任何 32 倍數的寬高都能填。
export const sizes = ["704x1280","1280x704","864x480","960x544","1344x768","1920x1088","352x608","448x800","544x960","768x1344","608x352","800x448","640x480","480x640","512x512","768x768"];
export const presetTune = { sampler:"lcm", shift:"12/2", cfg:1, negative:"", window:null, quant:"", text_encoder:"", crf:16, spectral:"", spectral_pins:false, extra:[] };
export const autoWindow = { frames:362, overlap:90, blend:"warmup:4:22", rope:"local" };
/** ComfyUI · H3 專用。disable 與 overrides 直接對應節點圖，格式見後端 h3/patch.rs。 */
export const presetH3 = { size:"", scheduler:"simple", cfg:1, negative:"", shift_video:null, shift_audio:null, disable:[], overrides:[] };
export const defaults = { v:2, engine:"comfy", size:"704x1280", quality:"fast", steps:8, spark:true, budget:0, sampler:"res_multistep", two_pass:false, selflift:true, speedup:true, silent:false, device:null, warm:true, model:"", loras:[], tune:presetTune, h3:presetH3 };
const maxFrames = 144000;
const loraModes = ["branch","fold","ref"];
export const validSize = (v) => {
  const m = /^(\d+)x(\d+)$/.exec(v);
  return !!m && m.slice(1).every((n) => +n >= 128 && +n <= 8192 && +n % 32 === 0 && String(+n) === n);
};
export function normalizeLoras(list) {
  if (list == null) return [];
  if (!Array.isArray(list) || list.length > 32) throw Error("影片 LoRA 最多 32 顆");
  const out = [], seen = new Set();
  for (const item of list) {
    const name = typeof item?.name === "string" ? item.name.trim() : "";
    const strength = item?.strength == null ? 1 : Number(item.strength);
    if (!name || !Number.isFinite(strength) || strength < -10 || strength > 10)
      throw Error("影片 LoRA 名稱或強度無效（強度需介於 -10～10）");
    if (item.mode != null && item.mode !== "" && !loraModes.includes(item.mode)) throw Error("LoRA 掛載方式只能是 branch、fold 或 ref");
    if (seen.has(name)) continue;
    seen.add(name);
    out.push({ name, strength: Math.round(strength * 1000) / 1000, ...(item.mode ? { mode:item.mode } : {}), ...(item.off ? { off:true } : {}) });
  }
  return out;
}
export const activeLoras = (list) => normalizeLoras(list).filter((l) => !l.off).map(({ off, ...l }) => l);
export function normalizeTune(raw) {
  const t = { ...presetTune, ...raw };
  const bad = (why) => { throw Error("進階設定：" + why); };
  if (!/^[a-z0-9_]{1,40}$/.test(t.sampler)) bad("取樣器名稱無效");
  if (!/^\d+(\.\d+)?\/\d+(\.\d+)?$/.test(t.shift)) bad("Shift 要寫成 影像/聲音，例如 12/2");
  if (!Number.isFinite(t.cfg) || t.cfg < 0 || t.cfg > 100) bad("CFG 須為 0～100");
  if (typeof t.negative !== "string" || t.negative.length > 8000) bad("負向提示詞過長");
  if (!Number.isInteger(t.crf) || t.crf < 0 || t.crf > 51) bad("輸出品質 CRF 須為 0～51");
  if (t.quant && !/^[a-z0-9]{2,12}$/.test(t.quant)) bad("底模載入方式無效");
  if (t.text_encoder && !/^[^\\/:*?"<>|]+\.safetensors$/i.test(t.text_encoder)) bad("文字編碼器名稱無效");
  if (t.spectral && !/^[a-z0-9:.,_]{1,80}$/.test(t.spectral)) bad("Spectral 設定無效");
  if (t.window != null) {
    const w = { ...autoWindow, ...t.window };
    if (![w.frames, w.overlap].every((n) => Number.isInteger(n) && n >= 0 && n <= maxFrames)) bad("分窗格數須為非負整數");
    if (w.frames && w.overlap >= w.frames) bad("分窗重疊要小於每窗格數");
    if (!/^[a-z0-9:]{1,40}$/.test(w.blend) || !["local","global"].includes(w.rope)) bad("分窗接合方式無效");
    t.window = w;
  }
  if (!Array.isArray(t.extra) || t.extra.length > 60) bad("自訂參數最多 60 項");
  t.extra = t.extra.map((x) => {
    const flag = String(x?.flag || "").trim(), value = String(x?.value ?? "").trim();
    if (!/^--[a-z][a-z0-9-]{1,40}$/.test(flag)) bad("自訂參數要以 -- 開頭，例如 --spark-topk");
    return { flag, value, ...(x.off ? { off:true } : {}) };
  });
  return t;
}
export function normalizeH3(raw) {
  const h = { ...presetH3, ...raw };
  const bad = (why) => { throw Error("H3 進階設定：" + why); };
  if (h.size && !validSize(h.size)) bad("尺寸的寬高都要是 32 的倍數，介於 128～8192");
  if (!/^[a-z0-9_]{1,40}$/i.test(h.scheduler)) bad("排程器名稱無效");
  if (!Number.isFinite(h.cfg) || h.cfg < 0 || h.cfg > 100) bad("CFG 須為 0～100");
  if (typeof h.negative !== "string" || h.negative.length > 8000) bad("負向提示詞過長");
  for (const k of ["shift_video","shift_audio"]) if (h[k] !== null && !(h[k] >= 0.01 && h[k] <= 100)) bad("Shift 須為 0.01～100，留空照預設");
  if (!Array.isArray(h.disable) || !Array.isArray(h.overrides) || h.disable.length + h.overrides.length > 200) bad("節點調整格式無效");
  return h;
}
/** 舊的均衡、精修會把尺寸乘二才交片；改成直接拍大，超過 704×1280 的量就縮回來，免得拍攝時間暴增。 */
function finalSize(size) {
  if (!validSize(size)) return size;
  const [w, h] = size.split("x").map(Number), k = Math.max(1, Math.min(2, Math.sqrt((704 * 1280) / (w * h))));
  return [w, h].map((n) => Math.round((n * k) / 32) * 32).join("x");
}
export function settings(s) {
  const p = {...defaults,...s.setup};
  // 早期作品沒寫尺寸，靠的是當時的預設；建議尺寸後來改過，接續鏡頭不能跟著變。
  if (s.setup && !s.setup.size) p.size = "960x544";
  // 舊版的總加速鍵關閉時，兩個子選項即使勾著也沒有生效。
  if (p.accelerate === false) { p.selflift=false; p.speedup=false; }
  delete p.accelerate;
  // 5500 是舊版塞進每一鏡的預設值，不是使用者選的；改成依當下顯卡自動決定。
  if (s.setup && s.setup.v == null) { if (p.accel ? !p.accel.manual : p.budget === 5500) p.budget = 0; p.v = 2; }
  // 底模只留一個欄位，免得面板改了、拍攝單仍照本機影片頁的舊選擇。
  // 極速、均衡、精修已併成一種拍法，留下來的是顯卡、常駐和 Spectral 三個普通選項。
  if (p.accel) {
    const { mode, checkpoint, device, keep, spectral } = p.accel;
    if (checkpoint) p.model ||= checkpoint;
    if (mode === "balanced" || mode === "refine") p.size = finalSize(p.size);
    if (device != null) p.device = device;
    if (typeof keep === "boolean") p.warm = keep;
    if (spectral && !p.tune?.spectral) p.tune = { ...p.tune, spectral:"on" };
  }
  delete p.accel;
  p.loras = normalizeLoras(p.loras);
  p.tune = normalizeTune(p.tune);
  p.h3 = normalizeH3(p.h3);
  if (!["comfy","tela"].includes(p.engine)) throw Error("生成引擎無效");
  if (!validSize(p.size)) throw Error("尺寸的寬高都要是 32 的倍數，介於 128～8192");
  if (!Number.isInteger(p.steps) || p.steps < 1 || p.steps > 200) throw Error("取樣步數須為 1～200");
  if (!Number.isInteger(p.budget) || (p.budget !== 0 && (p.budget < 1000 || p.budget > 1048576))) throw Error("顯存預算請填 1000 MB 以上，留空為自動");
  if (p.device !== null && !(Number.isInteger(p.device) && p.device >= 0 && p.device < 256)) throw Error("顯卡編號無效");
  if (!["fast","standard","high"].includes(p.quality) || !/^[a-z0-9_]{1,40}$/.test(p.sampler) ||
      [p.selflift,p.two_pass,p.speedup,p.spark,p.silent,p.warm].some(x=>typeof x!=="boolean") ||
      typeof p.model!=="string" || (p.model && !/^[^\\/:*?"<>|]+\.safetensors$/i.test(p.model))) throw Error("鏡頭設定無效，請檢查引擎與底模");
  return p;
}
/** 存檔用。自動預算不寫進去：舊版繪匣不認得 0，留空它會用自己的預設，作品才能兩邊開。 */
export function storedSetup(p) {
  const { budget, ...rest } = p;
  return budget ? { ...rest, budget } : rest;
}
/** H3 只能拍 17k+5 格。想要的長度往上補，成片再裁回精準格數。 */
export function telaFrames(length, motion) {
  const lead = motion ? motionCount : 0;
  if (!Number.isInteger(length) || length < 1 || length + lead > maxFrames) throw Error("片長須為 1～" + maxFrames + " 格");
  return 5 + 17 * Math.max(motion ? 2 : 1, Math.ceil((length + lead - 5) / 17));
}
/** 實際會分幾窗、提示詞幾段。畫面說明和送出共用，避免兩邊算法不同。 */
export function telaLayout(s) {
  const frames = telaFrames(s.length, s.motion), t = settings(s).tune;
  return { frames, windows: windowPlan(frames, t.window || autoWindow), beats: beatsOf(s.prompt) };
}
/** 這一鏡開不了 Spectral 的原因，空字串＝可以開。2026-12-25 核對 Tela 0.5.26：前三項引擎會直接拒拍；
 * 釘格拍得出來，但它先算小圖再放大，釘的圖會整張消失，所以預設不開，使用者可以硬開。首尾幀不受影響。 */
export function spectralBlock(s) {
  const t = settings(s).tune, plan = telaLayout(s);
  if (!t.spectral || t.spectral === "off") return "";
  if (s.motion) return "動作接續";
  if (plan.windows.length > 1) return "超過一窗的長片";
  if (!["lcm","euler","piflow","res_multistep","dpmpp_2m"].includes(t.sampler)) return "取樣器 " + t.sampler;
  // 片尾要裁時，尾幀也是改用釘格送出。
  const pinned = activePoses(s.poses || []).some((x) => x.at !== null) || (s.last && plan.frames !== s.length);
  return pinned && !t.spectral_pins ? "釘格的圖" : "";
}
export function telaPlan(s, ticket, seed, first, motion) {
  checkRefs(s);
  const p = settings(s), t = p.tune, poses = activePoses(checkPoses(s.poses || [], s.length));
  // 有釘格的圖排前面，參考圖接在後面，<Picture N> 依這個順序編號。
  const refs = [...poses.map((x) => x.file), ...enabledRefs(s)];
  const frames = telaFrames(s.length, s.motion), lead = s.motion ? motionCount : 0, tail = frames - lead !== s.length;
  const prompt = resolveMentions(compose(s), s, refs);
  if (p.engine !== "tela" || motion.length !== (s.motion ? motionCount : 0) || (first && s.motion) || !s.prompt.trim())
    throw Error("請檢查動作接續、首幀及提示詞");
  if (new TextEncoder().encode(prompt).length > 200000) throw Error("提示詞過長（最多 200000 位元組）");
  // 時間軸填的是成片格號；接續鏡頭實拍前 22 格是上一鏡的重疊，送出時往後挪。
  const pins = [...poses.map((x) => (x.at === null ? null : x.at + lead)), ...enabledRefs(s).map(() => null)];
  if (first && pins.includes(0)) throw Error("首幀和第 0 格的姿勢圖重複了，請留一張");
  if (s.last && pins.includes(s.length - 1 + lead)) throw Error("尾幀和最後一格的姿勢圖重複了，請留一張");
  // 片尾要裁時，引擎的尾幀會落在被裁掉的那段，改釘在成片真正的最後一格。
  const pinLast = !!s.last && tail;
  if (pinLast) { refs.push(s.last); pins.push(s.length - 1 + lead); }
  const count = refs.length + (first ? 1 : 0) + (s.last && !pinLast ? 1 : 0);
  for (const m of prompt.matchAll(/<Picture (\d+)>/g))
    if (+m[1] < 1 || +m[1] > count) throw Error(m[0] + " 沒有對應素材");
  if (t.cfg > 1 && !t.negative.trim()) throw Error("CFG 大於 1 時，Tela 規定要填負向提示詞");
  const req = {ticket,prompt,seed,frames,size:p.size,steps:p.steps,spark:p.spark,budget:p.budget,
    first:first||null,last:pinLast?null:s.last||null,refs,motion};
  if (tail) req.keep = s.length;
  const loras = activeLoras(p.loras);
  if (loras.length) req.loras = loras;
  if (pins.some((n) => n != null)) req.pins = pins;
  if (p.silent) req.silent = true;
  if (p.model) req.checkpoint = p.model;
  const tune = {};
  for (const k of ["sampler","shift","cfg","negative","quant","text_encoder","crf","spectral"])
    if (t[k] !== presetTune[k] && !(k === "spectral" && spectralBlock(s))) tune[k] = t[k];
  if (t.window) tune.window = t.window;
  const extra = t.extra.filter((x) => !x.off).map((x) => [x.flag, x.value]);
  if (extra.length) tune.extra = extra;
  if (Object.keys(tune).length) req.tune = tune;
  return req;
}
export function snapshotRecipe(s,request,prev) {
  const {prompt,first,last,character,scene,prop,propOff,aliases,slate,characterOff,sceneOff,seed,link,motion,motionNative,length,setup,legacyRefs,legacyOff,beats,poses}=s;
  return structuredClone({version:1,shot:{prompt,first,last,character,scene,prop,propOff,aliases,slate,characterOff,sceneOff,seed,link,motion,motionNative,length,setup,legacyRefs,legacyOff,beats,poses},
    source:link&&prev?{id:prev.id,in:prev.in,out:prev.out}:null,request});
}
