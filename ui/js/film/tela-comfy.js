import {safeCheckpoint} from "../tela-catalog.js";
// Only export a representable, single-shot plan. No shell fragments, local paths or uploaded bytes.
const graphNode = (class_type, inputs) => ({class_type,inputs});
const allowOptions = {
  "--step-cache":["off","reuse","tea","taylor","reuse+tea","reuse+taylor"],
  "--ref-cache":["off","auto","dna"],"--ref-tokens":["full","pcrg"],
  "--pix-fmt":["yuv420p","yuv444p"]
};
const fail=why=>{throw Error(why)};
const safeMovie=/^h3_[a-f0-9]{1,128}(?:_full|_t\d{1,10})?\.mp4$/;
const safeAudio=/^h3_[a-f0-9]{1,128}(?:_full|_t\d{1,10})?\.wav$/;
// This server resolves bare LoRA names, unlike the direct engine. Never guess if two folders share a filename.
function loraLines(list,catalog){
 return (list||[]).map(l=>{
  const file=l.name?.split(/[/\\]/).pop(),mode=l.mode||"branch";
  if(!Array.isArray(catalog)||!file||!/^[\p{L}\p{N}_][\p{L}\p{N}_.()+ -]*\.safetensors$/iu.test(file)||
     !["ref","branch","fold"].includes(mode)||!Number.isFinite(l.strength)||Math.abs(l.strength)>10)
    fail("請重新掃描並使用可辨識的 LoRA 檔名與強度");
  const key=s=>s.replaceAll("\\","/").toLowerCase();
  const matches=catalog.filter(x=>key(x).split("/").pop()===key(file));
  if(matches.length!==1||key(matches[0])!==key(l.name))fail("LoRA 未安裝或有同名檔，無法確認節點會讀哪一顆");
  return "lora="+file+":"+Number(l.strength.toFixed(3))+":"+mode;
 });
}
function connectMedia(m,render,add,img,ref) {
 if(!m)return;
 if(!Array.isArray(m.items)||m.items.length===0)fail("缺少素材");
 const count=r=>m.items.filter(i=>i.role===r).length;
 const movie=name=>{
  if(!safeMovie.test(name))fail("請重新加入本機影片");
  return add("PDTelaInputClip",{filename:name});
 };
 if(m.sound==="track")fail("指定聲軌是繪匣成片處理，無法等價匯出；保留原聲則可匯出");
 if(m.sound==="forced"){
  if(render.audio==="none"||count("video")+count("audio")!==1)fail("保留原聲需要單一有聲來源");
  render.audio="forced";
 }else if(m.sound && m.sound!=="generate")fail("不支援這種聲音來源");
 if(count("canvas")>1||count("mask")>1||count("mask")&&!count("canvas"))fail("重繪需要一個底片，遮罩限一個");
 const canvas={};
 for(const {role,name} of m.items){
  if(role==="video")ref({video_path:movie(name)});
  else if(role==="audio"){
   if(!safeAudio.test(name))fail("請重新加入本機音訊");
   ref({audio:add("LoadAudio",{audio:name})});
  }else if(role==="canvas"){
   if(name.endsWith(".mp4"))canvas.canvas_video_path=movie(name);
   else canvas.canvas_image=img(name);
  }else if(role==="mask"){
   if(!name.endsWith(".png"))fail("官方遮罩節點只取單格。逐格遮罩請用繪匣拍攝");
   canvas.mask=add("ImageToMask",{image:img(name),channel:"red"});
  }else fail("補聲、動作控制和影片保留遮罩不能與官方節點等價轉換，請用繪匣拍攝");
 }
 if(count("canvas")){
  const denoise=m.denoise??0.65;
  if(!Number.isFinite(denoise)||denoise<0.01||denoise>1)fail("節點的重繪幅度範圍是 0.01～1");
  render.inpaint=add("TelaInpaint",{...canvas,denoise,facefix:!!m.facefix,mask_invert:!!m.invert,mask_grow:m.expand||0,mask_feather:m.feather||0});
 }
}
export function comfyShot(req, defaults = {}, release = false) {
  const tune=req.tune||{},refs=req.refs||[],window=tune.window;
  const checkpoint=req.checkpoint||defaults.default;
  if(!safeCheckpoint(checkpoint))fail("請選已安裝的底模");
  if(defaults.choices && !defaults.choices.includes(checkpoint))fail("本機找不到這顆底模");
  if(!Number.isSafeInteger(req.seed)||req.seed<0)fail("請先填固定種子，才能重現同一鏡");
  if(req.motion?.length || req.keep || (req.first && !req.first.startsWith("h3_")))fail("這鏡含接續或自動裁切，請改用獨立鏡和原生格數");
  if(tune.spectral && tune.spectral!=="off")fail("請關閉 Spectral，避免轉出不同取樣");
  if(req.steps>100 || (tune.cfg??1)<=0 || (tune.cfg??1)>20 || req.frames>1024)fail("超出節點的步數、引導或格數範圍");
  if(!["lcm","euler","piflow","res_multistep","res_2s","er_sde","euler_ancestral","dpmpp_2m","dpmpp_2m_sde","dpmpp_3m_sde"].includes(tune.sampler||"lcm"))fail("這個取樣器未列入節點");
  if(tune.quant && !["int8","w4a8","w4a4","nvfp4","nvfp4a8","bf16"].includes(tune.quant))fail("這個量化方式未列入節點");
  if(tune.text_encoder && !/^[^\\/:*?"<>|\r\n]+\.safetensors$/i.test(tune.text_encoder))fail("文字編碼器請使用檔名");
  if(req.frames>(window?.frames??362) && (window?.frames??362)>0)fail("目前請在繪匣處理跨窗接合");
  const [width,height]=req.size.split("x").map(Number);
  if(width*height*req.frames>210000000)fail("節點解碼畫面會用掉過多記憶體，請縮短片段或降低尺寸");
  const local={checkpoint,vram_budget:"auto",idle_seconds:30};
  if(req.budget)local.vram_custom=String(req.budget)+"mb";
  if(tune.quant)local.dit_quant=tune.quant;
  if(tune.text_encoder)local.text_encoder=tune.text_encoder;
  const opts={sampler:tune.sampler||"lcm",shift:tune.shift||"12/2",spark:req.spark?"on":"off"};
  const render={server_url:"http://127.0.0.1:8080",server:["1",0],advanced:["2",0],
    size:["4",0],frames:["4",1],seconds:0,prompt:req.prompt,seed:req.seed,audio:req.silent?"none":"generate",
    steps:req.steps,cfg:tune.cfg??1,crf:tune.crf??16,pix_fmt:"yuv420p",decode_tensors:true};
  if(tune.negative)render.prompt_neg=tune.negative;
  const extra=loraLines(req.loras,defaults.loraNames);
  let actor;
  const seen=new Set();
  for(const [key,value] of tune.extra||[]){
    if(seen.has(key))fail("請移除重複的自訂選項："+key);
    seen.add(key);
    if(key==="--keyframe-until" && /^0(?:\.\d+)?$|^1(?:\.0+)?$/.test(value))render.keyframe_until=+value;
    else if(key==="--remake"&&["on","off"].includes(value))render.remake=value==="on";
    else if(key==="--refmod"&&/^[\p{L}\p{N}][\p{L}\p{N}_. -]*\.safetensors(?::(?:0(?:\.\d+)?|1(?:\.0+)?))?$/iu.test(value))actor=value;
    else if(key==="--ref-tokens"&&/^pcrg:0\.\d+$/.test(value))extra.push("ref-tokens="+value);
    else if(allowOptions[key]?.includes(value)){
      if(key==="--pix-fmt")render.pix_fmt=value;
      else opts[key.slice(2).replaceAll("-","_")]=value;
    }else fail("無法等價匯出 "+key+"，請在繪匣拍攝");
  }
  if(extra.length)opts.extra_options=extra.join("\n");
  const g={
    1:graphNode("PDTelaLocal4070",local),
    2:graphNode("TelaAdvancedOptions",opts),
    3:graphNode("TelaVideoRender",render),
    4:graphNode("PDTelaShot",{width,height,frames:req.frames,seconds:+(req.frames/24).toFixed(3)}),
    5:graphNode("CreateVideo",{images:["3",1],fps:24,...(req.silent?{}:{audio:["3",2]})}),
    6:graphNode("SaveVideo",{video:["5",0],filename_prefix:"video/PaintDeck_Tela",format:"auto",codec:"auto"})
  };
  let counter=6;
  const image=name=>{
    if(!/^h3_[0-9a-f]+\.(png|webp|jpe?g)$/i.test(name))fail("請先重新加入本機參考圖");
    const id=String(++counter);g[id]=graphNode("LoadImage",{image:name});return [id,0];
  };
  if(req.first)render.first_frame=image(req.first);
  if(req.last)render.last_frame=image(req.last);
  let previous;
  const add=(type,inputs)=>{
    const id=String(++counter);g[id]=graphNode(type,inputs);return [id,0];
  };
  const ref=inputs=>{previous=add("TelaRefs",{...inputs,...(previous?{prev_refs:previous}:{})})};
  for(const picture of refs)ref({image:image(picture)});
  connectMedia(req.media,render,add,image,ref);
  if(actor)ref({refmod:actor});
  if(previous)render.refs=previous;
  if(req.pins)render.pins=req.pins.map(n=>n??"none").join(",");
  if(release)g[String(++counter)]=graphNode("PDTelaReleaseLocal",{server:["1",0],after_video:["3",0],release:true});
  return g;
}
