import { compose } from "./beats.js";
import { checkRefs, enabledRefs, motionCount, resolveMentions } from "./continuity.js";

export const sizes = ["864x480","960x544","1344x768","1920x1088","352x608","448x800","608x352","800x448","640x480","480x640","512x512"];
export const defaults = { engine:"comfy", size:"960x544", quality:"fast", steps:8, spark:true, budget:5500, sampler:"res_multistep", two_pass:false, selflift:true, speedup:true, loras:[] };
export function normalizeLoras(list) {
  if (list == null) return [];
  if (!Array.isArray(list) || list.length > 8) throw Error("影片 LoRA 最多 8 顆");
  const out = [], seen = new Set();
  for (const item of list) {
    const name = typeof item?.name === "string" ? item.name.trim() : "";
    const strength = item?.strength == null ? 1 : Number(item.strength);
    if (!name || !Number.isFinite(strength) || strength < -2 || strength > 2)
      throw Error("影片 LoRA 名稱或強度無效（強度需介於 -2～2）");
    if (seen.has(name)) continue;
    seen.add(name);
    out.push({ name, strength: Math.round(strength * 100) / 100 });
  }
  return out;
}
export function settings(s) {
  const p = {...defaults,...s.setup};
  // 舊版的總加速鍵關閉時，兩個子選項即使勾著也沒有生效。
  if (p.accelerate === false) { p.selflift=false; p.speedup=false; }
  delete p.accelerate;
  p.loras = normalizeLoras(p.loras);
  if (!["comfy","tela"].includes(p.engine) || !sizes.includes(p.size) ||
      !["fast","standard","high"].includes(p.quality) || !["res_multistep","euler","lcm"].includes(p.sampler) ||
      !Number.isInteger(p.steps) || p.steps<4 || p.steps>16 || !Number.isInteger(p.budget) || p.budget<3000 || p.budget>24000 ||
      [p.selflift,p.two_pass,p.speedup,p.spark].some(x=>typeof x!=="boolean")) throw Error("鏡頭設定無效，請檢查引擎、步數及顯存");
  return p;
}
export function telaLength(total,motion) {
  if(!Number.isInteger(total)||total<39||total>362||(total-5)%17) throw Error("Tela 總幀數須為 39～362 的 17 倍數加 5");
  return total-(motion?motionCount:0);
}
export function telaPlan(s, ticket, seed, first, motion) {
  checkRefs(s);
  const prompt=resolveMentions(compose(s),s,enabledRefs(s));
  const p=settings(s), frames=s.length+motion.length;
  if(p.engine!=="tela" || motion.length!==(s.motion?motionCount:0) || (first&&s.motion) || !s.prompt.trim() ||
     new TextEncoder().encode(prompt).length>24000) throw Error("請檢查動作接續、首幀及提示詞（最多 24000 位元組）");
  telaLength(frames,s.motion);
  const refs=enabledRefs(s);
  if(refs.length>2) throw Error("此 Tela 工作流最多兩張參考圖");
  const count=refs.length || (first?1:0)+(s.last?1:0);
  for(const m of prompt.matchAll(/<Picture (\d+)>/g))
    if(+m[1]<1||+m[1]>count) throw Error(m[0]+" 沒有對應素材");
  const req = {ticket,prompt,seed,frames,size:p.size,steps:p.steps,spark:p.spark,budget:p.budget,
    first:first||null,last:s.last||null,refs,motion};
  if (p.loras.length) req.loras = p.loras;
  return req;
}
export function snapshotRecipe(s,request,prev) {
  const {prompt,first,last,character,scene,prop,propOff,aliases,slate,characterOff,sceneOff,seed,link,motion,motionNative,length,setup,legacyRefs,legacyOff,beats}=s;
  return structuredClone({version:1,shot:{prompt,first,last,character,scene,prop,propOff,aliases,slate,characterOff,sceneOff,seed,link,motion,motionNative,length,setup,legacyRefs,legacyOff,beats},
    source:link&&prev?{id:prev.id,in:prev.in,out:prev.out}:null,request});
}
