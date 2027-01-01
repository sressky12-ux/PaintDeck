// Media belongs to a shot, never a global preset. Keep the Comfy and Tela boards separate.
const clip=/^h3_[a-f0-9]+(?:_full|_t[0-9]+)?\.mp4$/;
const audio=/^h3_[a-f0-9]+(?:_full|_t[0-9]+)?\.wav$/;
const picture=/^h3_[a-f0-9]+\.(?:png|jpe?g|webp)$/;
const png=/^h3_[a-f0-9]+\.png$/;
export const mediaRoles = {
 video:["影片參考",clip], audio:["音訊參考",audio], dub:["原片補聲",clip],
 canvas:["重繪底片",picture,clip], mask:["重繪遮罩",png,clip], control:["動作控制",picture,clip], ref_mask:["參考影片保留遮罩",png,clip]
};
export function controlProblem(model="",quant="",precision="") {
 model=precision || model.split("/").at(-1);
 const low=/int4|w4a[48]|nvfp4/i, explicit=/^(int8|bf16)$/i.test(quant);
 if(low.test(model))return "動作控制不支援已壓成 4 位元的底模。請改選原始權重並以 INT8 載入，或用 INT8 底模。";
 if(quant&&!explicit)return "動作控制的底模載入方式須為 INT8 或 BF16。";
 if(!quant&&precision==="auto")return "動作控制不能用預設的 4 位元載入方式。若是原始權重，請明確選 INT8 或 BF16。";
 return "";
}
const startingPosition = side => ({
 left:"the performer who starts on the left", middle:"the performer who starts in the center", right:"the performer who starts on the right"
})[["left","middle","right"].includes(side)?side:"lead"] || "the original lead performer";
const castName = side => ({left:"LEFT",middle:"CENTER",right:"RIGHT"})[["left","middle","right"].includes(side)?side:"lead"] || "lead";
const structured = /(?:subject_definitions|integrated_multimodal_description|detailed_description|overall_soundscape|non_diegetic_music)\s*:|\|\|/i;
function castLook(m) {
 const raw=typeof m.castLook==="string"?m.castLook.trim():"";
 if(raw.length>500 || /[\n\r@<>]/.test(raw) || structured.test(raw))
   throw Error("新演員特徵請用 500 字內的短句，不放素材標記或分段");
 return raw && !/[.?!。！？]$/.test(raw)?raw+".":raw;
}

// The photo owns the identity for the whole shot. The source person supplies movement
// and expression only. Keep the original person out of the positive final composition.
function swapText(m,actor,copied) {
 const target=startingPosition(m.opening), identity=castLook(m);
 const side=castName(m.opening);
 const position=side==="lead"?"the lead performer":"the "+side+" performer";
 const match=identity?" "+identity:" Use the same face, age, hair, build and complete wardrobe as in that reference.";
 const area=side==="lead"?"the lead position":"the original "+side.toLowerCase()+" position";
 return {
   defs:[
    "<Subject 1> is the person shown in "+actor+"."+match,
    "<Subject 2> is ONLY the physical and facial performance of "+target+" in <Video 1>. It supplies motion and expression, never appearance.",
    "<Subject 3> refers to the other people already in <Video 1>, if present. Each retains their own appearance and performance."
   ],
   rules:[
    "<Subject 1> (appears in [Shot 1]): fully_preserved - keep the face, hairline, age, skin tone, build and clothing in "+actor+" throughout the entire shot. Adapt only the lighting to the set.",
    "<Subject 2> (appears in [Shot 1]): attribute_transfer - transfer this performance exclusively to <Subject 1>. Discard the source performer's facial features, silhouette, hairstyle and costume.",
    "<Subject 3> (where present in [Shot 1]): fully_preserved - preserve appearance, placement, exact movement, gaze and expression."
   ],
   edit:"From the first frame to the last, "+position+" is <Subject 1> performing <Subject 2>. Keep the other cast, set and camera unchanged."+(copied?" Copy <Audio 1>.":""),
   detail:"In "+area+", <Subject 1> carries the entire performance of <Subject 2> with the exact source rhythm, direction, range of motion, breathing, eye line, blinks and changes of expression. Follow the original trajectory of the head and hands, adapting the movement to the build of <Subject 1>. Keep the original depth order and contact timing during overlap. Follow this same person even when positions cross. Every time the face comes back into view after a turn or an obstruction it is the face of <Subject 1> in "+actor+", with the same facial proportions and hairline through the final frame. Preserve the other performers and their actions in <Video 1>. Keep the original camera path, framing, focus, setting and lighting."
 };
}

// Explicit insert only. Keep a user's existing direction verbatim, and never wrap a structured script twice.
export function mediaScript(s, direction="") {
 if(structured.test(direction))
   throw Error("已有分段或結構化提示詞，請直接編輯原稿");
 const m=s.telaMedia||{},swap=m.mode==="swap",items=m.off?[]:(m.items||[]).filter(i=>!i.off);
 const videos=items.filter(i=>i.role==="video");
 if(videos.length!==1)throw Error("這個提示骨架需要一段原影片");
 const mod=s.setup?.tune?.extra?.some(x=>!x.off&&x.flag==="--refmod"&&x.value&&!["off","none"].includes(x.value));
 const actor=s.character&&!s.characterOff?"@人物":mod?"the supplied character RefMod":null;
 if(swap&&!actor)throw Error("先放入新人物圖或套用角色檔，再插入換角骨架");
 const copied=!s.setup?.silent && m.sound==="forced"&&videos[0].hasSound===true&&!items.some(i=>i.role==="audio");
 const defs=[swap?"<Video 1> is the original source shot. It supplies camera movement, duration, staging, lighting and all performance timing.":
   "<Video 1> is the source for the setting, framing, camera movement, action and timing."];
 const rules=["<Video 1> (source of [Shot 1]): partially_preserved - retain its staging, lens movement, pace and shot duration."];
 const cast=swap?swapText(m,actor,copied):null;
 if(cast){defs.push(...cast.defs);rules.push(...cast.rules)}
 if(copied){
   defs.push("<Audio 1> is the original synchronized production audio of <Video 1>.");
   rules.push("<Audio 1>: fully_copy - retain the original sound and synchronization.");
 }
 const task="video editing"+(swap?" + reference generation":"")+(copied?" + audio reuse":"");
 const edit=swap?cast.edit:"Transform the visual treatment while preserving the performance and spatial relationships.";
 const look=swap?"Use the lighting, texture and visual style of the original photography.":"Carry the new surface, palette and lighting consistently through the shot.";
 const detail=swap?cast.detail:"Follow the movement in <Video 1> continuously. Keep the silhouettes readable at the fastest moment and preserve who acts, who reacts and the camera path.";
 return ["subject_definitions:\n"+defs.join("\n"),"summary:\n["+task+"] The target video is an edited version of <Video 1>. "+edit,
  "retention_analysis:\n"+rules.join("\n"),"detailed_description:\n"+look+"\n[Shot 1] "+detail+(direction.trim()?"\n"+direction:""),
  "overall_soundscape: "+(s.setup?.silent?"N/A":copied?"Copy <Audio 1> in full.":m.sound==="track"?"Use the supplied soundtrack in sync with visible motion.":"Natural ambience of the setting, with physical sounds timed to visible actions."),
  "non_diegetic_music: N/A"].join("\n\n");
}

// Allow editing an automatically generated swap without wrapping it again.
// Refuse to rewrite any part of a hand-edited structured script.
export function swapDirection(s,text) {
 if(!structured.test(text))return text;
 if(s.telaMedia?.mode==="swap"){
   const base=mediaScript(s), end=base.lastIndexOf("\n\noverall_soundscape:");
   if(text===base)return "";
   const prefix=base.slice(0,end)+"\n", suffix=base.slice(end);
   if(end>0 && text.startsWith(prefix) && text.endsWith(suffix)){
     const original=text.slice(prefix.length,-suffix.length);
     if(!structured.test(original)&&mediaScript(s,original)===text)return original;
   }
 }
 throw Error("這份稿已分段或手動修改，請直接編輯原稿，避免覆蓋。");
}

export function updateCast(s,patch,text) {
 const media={...s.telaMedia,...patch};
 castLook(media);
 if(!structured.test(text))return {telaMedia:media,prompt:text};
 const original=swapDirection(s,text);
 return {telaMedia:media,prompt:mediaScript({...s,telaMedia:media},original)};
}

// Toggle the sound section only in our own untouched template. Remember the
// audible preference in the shot, not in the muted request sent to the engine.
export function castWithSound(s,silent) {
 if(s.telaMedia?.mode!=="swap" || !structured.test(s.prompt))return s.prompt;
 try{
  const plain=swapDirection(s,s.prompt);
  return mediaScript({...s,setup:{...s.setup,silent}},plain);
 }catch{return s.prompt}
}

export function checkTelaMedia(m) {
 if(m==null)return;
 if(m.castLook!=null && (typeof m.castLook!=="string"||m.castLook.length>500))throw Error("新演員特徵欄無效");
 if(!Array.isArray(m.items)||m.items.length>36||!["generate","forced","track"].includes(m.sound||"generate"))throw Error("Tela 素材設定無效");
 for(const i of m.items) {
  if(!i||!Object.hasOwn(mediaRoles,i.role)||typeof i.name!=="string"||!mediaRoles[i.role].slice(1).some(re=>re.test(i.name))||
   (i.label!=null&&typeof i.label!=="string"))throw Error("Tela 素材名稱或格式不符");
 }
}
export function addTelaMedia(s,req) {
 const m=s.telaMedia;
 checkTelaMedia(m);
 if(!m || m.off)return;
 const needed={swap:"video",remake:"video",dub:"dub",canvas:"canvas",control:"control"}[m.mode];
 if(needed&&!m.items.some(x=>x.role===needed&&!x.off))throw Error("Tela：請先加入"+mediaRoles[needed][0]+"，或切回「影音參考」");
 if(!m.items.length)return;
 const active=m.items.filter(i=>!i.off);
 if(!active.length)return;
 const take=role=>active.filter(i=>i.role===role);
 const video=take("video"), sound=take("audio"), dub=take("dub").length, canvas=take("canvas").length, mask=take("mask").length;
 const fail=msg=>{throw Error("Tela："+msg)};
 const out={items:active.map(({role,name})=>({role,name})),sound:m.sound||"generate"};
 const flags=new Set((req.tune?.extra||[]).map(x=>x[0]));
 for(const role of Object.keys(mediaRoles))if(take(role).length>(["audio","video"].includes(role)?16:1))fail(mediaRoles[role][0]+"超過上限");
 const swap=m.mode==="swap"||m.swap;
 if (swap && req.silent && !sound.length && out.sound==="forced")out.sound="generate";
 const actor=!s.characterOff&&s.character&&req.refs.includes(s.character);
 const mod=(req.tune?.extra||[]).some(([key,val])=>key==="--refmod"&&val&&!["off","none"].includes(val));
 if(swap&&(video.length!==1||(!actor&&!mod)))fail("換角色需要一段原影片和已啟用的人物圖或 RefMod");
 if(swap&&!req.prompt.includes("<Video 1>")){
  const slot=actor?"the person in <Picture "+(1+req.refs.indexOf(s.character))+">":"the character in the supplied RefMod";
  const identity=castLook(m);
  req.prompt="Replace only "+startingPosition(m.opening)+" in <Video 1> with "+slot+" for the entire shot. "+(identity?identity+" ":"")+"Preserve the other cast, action, timing, camera motion and background of <Video 1>.\n"+req.prompt;
 }
 if(m.mode==="remake" && !video.length)fail("影片改造需要原影片");
 if(m.mode==="remake" && !req.prompt.includes("<Video 1>"))req.prompt="Recreate <Video 1>, preserving framing and motion. "+req.prompt;
 if(req.silent&&(dub||sound.length||out.sound!=="generate"))fail("使用聲音素材前請取消「不生成聲音」");
 if(out.sound==="forced" && (video.length+sound.length!==1 || video[0]?.hasSound===false))fail("保留原聲需一段有聲影片或單一音訊");
 if(out.sound==="track"&&sound.length!==1)fail("指定聲軌需要恰好一段音訊");
 if(dub&&(active.length!==1||req.first||req.last||req.refs.length||req.motion.length||out.sound!=="generate"))fail("原片補聲僅限一段影片，不可另加參考或釘幀");
 if(mask&&!canvas)fail("遮罩需搭配重繪底片");
 if(take("ref_mask").length){
  if(video.length!==1)fail("參考遮罩只用於一段參考影片，不適用靜止圖；要修改畫面請用局部重繪");
  const mode=new Map(req.tune?.extra||[]).get("--ref-tokens")||"";
  if(!/^(pcrg|codec)(:|$)/.test(mode))fail("請先啟用 PCRG 或 Codec 精簡，否則保留遮罩沒有作用");
 }
 if(canvas)out.denoise=m.denoise??0.65;
 if(mask)Object.assign(out,{facefix:!!m.facefix,invert:!!m.invert,feather:m.feather??0,expand:m.expand??0});
 if(take("control").length){
  if(!m.controlnet)fail("請選擇已安裝的 H3 ControlNet");
  if(canvas||["--step-cache","--ref-cache","--ref-tokens","--latent-upscaler"].some(k=>flags.has(k)))fail("動作控制不能同時開啟畫布、快取、參考裁切或兩段放大");
  Object.assign(out,{controlnet:m.controlnet,strength:m.strength??1,from:m.from??0,until:m.until??1});
  if(out.until<=out.from)fail("控制結束比例須大於起點");
 }
 for(const hit of req.prompt.matchAll(/<(Video|Audio) (\d+)>/g)){
  const count=hit[1]==="Video"?video.length:sound.length+video.filter(i=>i.hasSound).length;
  if(+hit[2]<1||+hit[2]>count)fail(hit[0]+" 沒有對應素材");
 }
 req.media=out;
}
