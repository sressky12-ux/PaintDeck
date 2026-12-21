// Versioned local workflow templates. User text and image names only enter the generation request.
export const modes={
  angles:["多角度同一人",["正面","側面"]],
  redraw:["重繪原圖",["主圖"]],
  identity:["角色重構",["人物"]],
  scene:["指定場景",["人物","場景"]],
  outfit:["指定服裝",["人物","服裝"]],
  compose:["人物＋場景＋服裝",["人物","場景","服裝"]],
  edit:["保留構圖改圖",["原圖"]],
  sheet:["角色設定圖",["人物"]],
};
export const weights={identity:"krea2_identity_edit_v2_r64.safetensors",general:"krea2_general_edit_v2_r64.safetensors"};
export function plan(mode,blend="auto",count=0){
 if(!Object.hasOwn(modes,mode)||mode==="redraw")throw Error("請選擇 Krea 2 參考方式");
 const labels=modes[mode][1].slice();
 if(mode==="angles"&&count===3)labels.push("另一角度");
 if(mode==="compose")while(labels.length<Math.min(6,count))labels.push("物件 "+(labels.length-2));
 if(mode==="sheet"&&count>1)labels.push("服裝");
 if(count!==labels.length)throw Error("請依序放入 "+labels.join("、")+"。目前有 "+count+" 張，請補齊或移除多餘圖片。");
 const recipe=blend==="auto"?(mode==="edit"?"general":["compose","outfit","sheet"].includes(mode)?"mix":"identity"):blend;
 if(!["identity","general","mix"].includes(recipe))throw Error("不支援的 Krea 2 配方");
 return {labels,recipe,name:"PD-K2-v1-"+mode+"-"+recipe+"-"+count};
}
export function template(mode,recipe,count,crop=false){
 const selected=plan(mode,recipe,count),{labels,name}=selected,graph={};
 recipe=selected.recipe;
 function add(id,class_type,inputs,title){
   graph[id]={class_type,inputs,...(title?{_meta:{title}}:{})};return [String(id),0];
 }
 let model=add(1,"UNETLoader",{unet_name:"krea2_turbo_int8_convrot.safetensors",weight_dtype:"default"});
 const clip=add(2,"CLIPLoader",{clip_name:"qwen3vl_4b_int8_convrot.safetensors",type:"krea2",device:"default"});
 const vae=add(3,"VAELoader",{vae_name:"qwen_image_vae.safetensors"});
 const sheet=mode==="sheet";
 const latent=sheet?null:add(4,"EmptyLatentImage",{width:768,height:768,batch_size:1});
 for(const [i,key] of ["identity","general"].entries()){
  if(recipe===key||recipe==="mix")model=add(5+i,"LoraLoaderModelOnly",{model,lora_name:weights[key],strength_model:recipe==="mix"?.5:1});
 }
 const images=labels.map((label,i)=>add(20+i,"LoadImage",{image:"reference"+(i+1)+".png"},label+" {{ref"+(i+1)+"}}"));
 const common={model,clip,vae};
 if(crop)images[0]=add(31,"ImageCrop",{image:images[0],x:0,y:0,width:256,height:256});
 if(sheet){
   add(9,"Krea2CharacterSheet",{...common,image:images[0],character:"person",body:"",outfit:"",details:"{{prompt}}",views:"portrait, front, side, back",megapixels:1,multiple:16,rebalance:0,...(images[1]?{outfit_image:images[1]}:{})});
 }else{
   const inputs={...common,latent,prompt:"{{prompt}}",identity_strength:1,scene_strength:1,grounding_px:512,rebalance:0};
   let n=1;
   labels.forEach((label,i)=>{
    if(label==="人物"||label==="正面")inputs.identity=images[i];
    else if(label==="場景"||label==="原圖")inputs.scene=images[i];
    else {inputs["reference_"+n]=images[i];inputs["reference_"+n+"_strength"]=1;n++}
   });
   add(9,"Krea2Compose",inputs);
 }
 const samples=add(10,"KSampler",{model:["9",0],positive:["9",1],negative:["9",2],latent_image:["9",sheet?3:8],seed:1,steps:8,cfg:1,sampler_name:"euler",scheduler:"simple",denoise:1});
 add(12,"SaveImage",{images:add(11,"VAEDecode",{samples,vae}),filename_prefix:"PaintDeck/Krea2"},"{{mode:multiref}} {{family:krea2}}");
 return {name:name+(crop?"-crop":""),mode:"multiref",family:"krea2",graph};
}
// The template key captures wiring only. Input images, settings and report keys stay per request.
export function smartGraph(wf,options){
 const {mode,autoFace,cutout,curve,review,repair}=options;
 if(["edit","sheet","redraw"].includes(mode))return wf;
 const g=wf.graph,compose=g[9].inputs;
 const needPrep=!!(autoFace||cutout),phased=["free","balanced"].includes(curve);
 if(!needPrep&&!phased&&!review&&!repair)return wf;
 const node=(id,class_type,inputs)=>{g[id]={class_type,inputs};return [String(id),0]};
 wf.name+="-pd3"+[needPrep,phased,!!(review||repair)].map(Number).join("");
 if(needPrep){
  const prep=(image,id)=>node(id,"PDPortraitPrepare",{image,crop:true,cut:false});
  compose.identity=prep(compose.identity,40);
  if(mode==="angles")for(let i=1;i<=2;i++){
   const slot="reference_"+i;
   if(compose[slot])compose[slot]=prep(compose[slot],40+i);
  }
 }
 if(phased)g[10].inputs.model=node(43,"PDPortraitSchedule",{model:["9",0],profile:"balanced",strength:1});
 if(review||repair){
  const inputs={image:["11",0],source:compose.identity,ticket:"off",repair:"off",threshold:55,model:g[10].inputs.model,positive:g[10].inputs.positive,negative:g[10].inputs.negative,vae:["3",0]};
  if(needPrep)inputs.info=["40",1];
  if(compose.scene)inputs.scene=compose.scene;
  if(mode==="outfit"||mode==="compose")inputs.outfit=compose.reference_1;
  g[12].inputs.images=node(44,"PDPortraitReview",inputs);
 }
 return wf;
}
export async function prepare(api,p,options,refs){
 const {mode,blend,px,power}=options;
 const {recipe}=plan(mode,blend,refs.length);
 const rect=mode!=="edit"&&options.region?.file===refs[0]?.name?options.region:null;
 const wf=smartGraph(template(mode,recipe,refs.length,!!rect),options);
 const {name}=wf;
 if(refs.some(r=>!r.name))throw Error("尚有圖片未完成上傳");
 const list=await api("/api/image/workflows");
 let item=list.workflows.find(x=>x.name===name);
 if(!item){
  const result=await api("/api/image/workflows",{json:wf,timeout:60000});
  item=result.workflow;
  if(!item?.id)throw Error("無法建立 Krea 2 參考工作流");
 }
 if(!item.modes?.includes("multiref"))throw Error("Krea 2 參考工作流格式有誤，請檢查設定頁");
 const fields=await api("/api/image/workflows/"+encodeURIComponent(item.id)+"/fields?mode=multiref",{timeout:30000});
 const nodes=fields.fields||[];
 if(!nodes.some(f=>String(f.node)==="9"&&f.class===(mode==="sheet"?"Krea2CharacterSheet":"Krea2Compose")&&!f.node_missing))
   throw Error("找不到 GG Krea2 節點。請安裝並重啟 ComfyUI，或改選重繪原圖。");
 if(rect&&!nodes.some(f=>f.class==="ImageCrop"))throw Error("找不到 ImageCrop 裁切節點，請檢查 ComfyUI 版本");
 for(const [id,node] of Object.entries(wf.graph)){
  if(node.class_type.startsWith("PDPortrait")&&!nodes.some(f=>String(f.node)===id&&f.class===node.class_type&&!f.node_missing))
    throw Error("找不到人物節點，請安裝新版參考工具並重啟 ComfyUI，或關閉自動處理、分段與評分");
 }
 if(nodes.some(f=>f.node_missing))throw Error("工作流缺少節點，請確認 ComfyUI 已載入 GG Krea2");
 const missing=nodes.filter(f=>f.input==="lora_name"&&f.missing).map(f=>f.value);
 if(missing.length)throw Error("缺少 "+missing.join("、")+"，請查看參考圖下方的安裝說明。");
 if(p.model?.toLowerCase().endsWith(".gguf"))throw Error("目前的 Krea 2 參考功能需使用 safetensors 底模");
 const overrides={"1.unet_name":p.model,"10.steps":p.steps,"10.cfg":p.cfg,"10.sampler_name":p.sampler,"10.scheduler":p.scheduler};
 if(mode==="angles"){
   for(let i=1;i<refs.length;i++)overrides["9.reference_"+i+"_strength"]=options.anglePower??.75;
 }
 for(const id of [40,41,42])if(wf.graph[id]){
   overrides[id+".crop"]=!!options.autoFace&&!(id===40&&rect);
   overrides[id+".cut"]=!!options.cutout;
 }
 if(wf.graph[43]){
   overrides["43.strength"]=power;overrides["43.profile"]=options.curve;
 }
 if(wf.graph[44]){
   overrides["44.ticket"]=crypto.randomUUID().replaceAll("-","");
   overrides["44.repair"]=options.repair?"krea":"off";
   overrides["44.threshold"]=options.threshold??55;
 }
 if(rect){
  for(const k of ["x","y","width","height"]){
   const v=rect[k];
   if(!Number.isInteger(v)||v<(["x","y"].includes(k)?0:64))throw Error("人物範圍無效，請重新框選");
   overrides["31."+k]=v;
  }
 }
 if(p.clip_name)overrides["2.clip_name"]=p.clip_name;
 if(p.vae)overrides["3.vae_name"]=p.vae;
 if(mode==="sheet")overrides["9.megapixels"]=Math.min(4,Math.max(.25,p.width*p.height/1e6));
 else Object.assign(overrides,{"4.width":p.width,"4.height":p.height,"9.identity_strength":power,"9.grounding_px":px});
 for(const field of nodes){
  if(!["unet_name","clip_name","vae_name"].includes(field.input))continue;
  const file=overrides[field.key]||field.value;
  if(field.options?.length&&!field.options.includes(file))throw Error("目前的 ComfyUI 找不到 "+file);
 }
 if(mode!=="sheet"){
  overrides["9.scene_strength"]=options.scene??1;
  if(mode==="outfit"||mode==="compose")overrides["9.reference_1_strength"]=options.clothes??1;
 }
 const {init_image,denoise,hires,steppe,size_mode,pixels,...base}=p;
 return {...base,mode:"multiref",model:item.id.startsWith("wf:")?item.id:"wf:"+item.id,refs:refs.map(r=>({image:r.name,width:r.width,height:r.height})),wf_overrides:overrides,
   krea_reference:{...options,sequence:["sheet","edit"].includes(mode)?"off":options.sequence,region:rect,model:p.model},turbo_lora:false};
}


// Each fragment describes something visible. Insertion is explicit and reversible.
export const cues={
  "閉嘴微笑":"Relaxed eyes and lips gently pressed together in a closed-mouth smile.",
  "露出髮型":"The entire hairstyle is visible from the hairline to the crown.",
  "帽子放下":"The hood lies folded flat on the upper back.",
  "拉高衣領":"The new jacket is zipped all the way up to the chin. The front is a single uninterrupted panel of fabric with a central zipper.",
  "多視圖同裝":"The exact same clothes, layers, colors and sleeve lengths are visible in every view, including the side profile and back view.",
  "自然站姿":"The shoulders are relaxed, with both arms hanging naturally at the sides.",
  "全身入鏡":"A full-length view from hair to shoes. Both feet rest on the ground, with a visible strip of floor and a soft shadow beneath the soles.",
  "保留服裝細節":"The person is wearing the clothes in the outfit reference. Match the cut, colors, fabric texture and layer order of each garment.",
  "坐原有椅子":"The person sits on the single chair already present in the scene. Their hips rest on its seat and their back touches its backrest. The chair remains in its original position.",
  "沿用場景":"Match the location and scale of the existing furniture. Light falls on the person from the same direction as in the scene reference.",
  "日系動畫":"A clean cel-shaded anime illustration with crisp contours, flat colors and graphic shadows."
};
export function insertCue(text,label){
 const fragment=cues[label];
 if(!Object.hasOwn(cues,label)||text.includes(fragment))return text;
 const original=text.trimEnd();
 return original+(original?(/[.!?。！？]$/.test(original)?" ":". "):"")+fragment;
}
