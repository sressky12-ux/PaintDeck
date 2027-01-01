const test=require('node:test'), assert=require('node:assert/strict');
const wf=import('../ui/js/film/tela-workflow.js');
const recipe=import('../ui/js/film/recipe.js');
const graph=import('../ui/js/film/tela-comfy.js');
const audio=import('../ui/js/film/film-levels.js');
function fresh(changes={}){
 return {length:73,seed:42,prompt:'She slips the punch and springs up.',
  setup:{engine:'tela',model:'motion-int4.safetensors',steps:11,size:'960x544',tune:{sampler:'euler'}},...changes};
}
test('動作工作流只改指定欄位，沒有寫入新作品預設',async()=>{
 const {shotPlan}=await wf;const s=fresh(),before=structuredClone(s);
 const close=shotPlan(s,'close');
 assert.equal(close.length,56);assert.equal(close.setup.steps,11);assert.equal(close.setup.model,s.setup.model);
 const quick=shotPlan(s,'insert',true);assert.equal(quick.setup.steps,8);assert.equal(quick.setup.tune.sampler,'lcm');
 assert.deepEqual(s,before);assert.equal(shotPlan({...s,motion:true},'exchange').length,51);
 assert.equal(shotPlan(s,'long').setup.tune.window.overlap,39);
});
test('分時、釘格和補聲受保護；舊片不允許套用',async()=>{
 const {shotPlan}=await wf;
 for(const extra of [{asset:'a'},{poses:[{file:'h3_a.png',at:49}]},{last:'h3_b.png',poses:[{file:'h3_c.png',at:38}]},{beats:[{track:'camera',enabled:true,locked:false,start:5,end:70,text:'pan right'}]},{telaMedia:{items:[{role:'dub'}]}}])
  assert.throws(()=>shotPlan(fresh(extra),'insert'));
});
test('中間幀與姿勢時間軸同一份資料，不擠掉既有格',async()=>{
 const {editPin,middleFrame}=await wf;const s=fresh();
 assert.equal(middleFrame(s),36);editPin(s,0,{file:'h3_a.png',at:36});
 assert.equal(middleFrame(s),37);
 for (const i of [0,36,72,1.2])assert.throws(()=>editPin(s,1,{file:'h3_b.png',at:i}));
 assert.equal(s.poses.length,1);editPin(s,0,null);assert.equal(s.poses,undefined);
 assert.equal(middleFrame({...s,length:2}),null);assert.throws(()=>editPin({...s,asset:'m'},0,{file:'h3_c.png',at:7}));
});
test('橫幅／直幅跟隨比例、維持像素預算並對齊 32',async()=>{
 const {fitFrame}=await wf;assert.equal(fitFrame('704x1280',1536,864),'1280x704');
 assert.equal(fitFrame('960x544',544,960),'544x960');assert.throws(()=>fitFrame('960x544',0,0));
});
test('三幀 JSON 圖連接真實載圖、格號、種子和輸出，不留本機絕對位置',async()=>{
 const {comfyShot}=await graph,{telaPlan}=await recipe;
 const s=fresh({first:'h3_a.png',last:'h3_c.png',poses:[{file:'h3_b.png',at:32}]});
 const request=telaPlan(s,'ticket',s.seed,s.first,[]),g=comfyShot(request);
 const b=g['3'].inputs;
 assert.equal(b.seed,42);assert.equal(b.pins,'32');assert.equal(g['4'].inputs.frames,73);
 assert.equal(g[b.first_frame[0]].inputs.image,s.first);assert.equal(g[b.last_frame[0]].inputs.image,s.last);
 assert.equal(g[g[b.refs[0]].inputs.image[0]].inputs.image,'h3_b.png');
 assert.deepEqual(g[5].inputs.audio,['3',2]);assert.equal(g[6].class_type,'SaveVideo');
 const mute=comfyShot({...request,silent:true});assert.equal(mute[5].inputs.audio,undefined);
 for(const extra of [{first:'../bad.png'},{media:{}},{seed:'隨機'},{keep:60},{tune:{extra:[['--anything','bad']]}},{loras:[{}]},{checkpoint:'C:/somewhere/file.safetensors'}])assert.throws(()=>comfyShot({...request,...extra}));
});
test('峰值上限只降低音量，無訊號或已經安靜不調整',async()=>{
 const {headroom}=await audio;assert.equal(headroom(null,0.55,-3).volume,.55);
 assert.equal(headroom(1.7,0,-3).volume,0);assert.equal(headroom(-20,1,-3).volume,1);
 for(const limit of [-1,-3,-6,-9])for(const peak of [-5,0,.85,1,5]){
  const level=headroom(peak,.94,limit);assert.ok(level.volume<=.94);
  assert.ok(peak+20*Math.log10(level.volume)<=limit+.0001);
 }
 assert.throws(()=>headroom(Infinity,1,-3));
});
test('阻擋分窗控制、修臉釘幀和 INT4 合併',async()=>{
 const {telaPlan}=await recipe;
 const s=fresh({first:'h3_a.png',telaMedia:{items:[{role:'canvas',name:'h3_b.png'},{role:'mask',name:'h3_c.png'}],facefix:true}});
 assert.throws(()=>telaPlan(s,'ticket',1,s.first,[]),/集中修臉/);
 const m=fresh({length:400,telaMedia:{items:[{role:'control',name:'h3_e.png'}],controlnet:'h3-control.safetensors'}});
 assert.throws(()=>telaPlan(m,'ticket',1,null,[]),/分窗/);
 const l=fresh();l.setup.loras=[{name:'lora.safetensors',strength:.6,mode:'fold'}];
 assert.throws(()=>telaPlan(l,'ticket',1,null,[]),/旁掛/);
});
test('出片方式維持方向、不丟進階設定、精修需要本機權重',async()=>{
 const {shotPlan}=await wf;
 const s=fresh(), assets={latent_upscale_models:["minimax_h3_latent_upscaler_3d_conv_v1_fp16.safetensors"]};
 assert.equal(shotPlan(s,"insert",false,"native").setup.size,"1280x704");
 assert.throws(()=>shotPlan(s,"insert",true,"double"),/尚未安裝/);
 const q=shotPlan(s,"insert",true,"double",assets);
 assert.equal(q.setup.size,"640x352");
 assert.deepEqual(q.setup.tune.extra,[{flag:"--latent-upscaler",value:assets.latent_upscale_models[0]+":denoise=0.3:x2"}]);
 assert.throws(()=>shotPlan({...s,setup:q.setup},"close",false,"base",assets),/已有放大/);
 assert.equal(s.setup.size,"960x544");assert.equal(s.setup.tune.extra,undefined);
 s.setup.size="704x1280";
 assert.equal(shotPlan(s,"exchange",false,"base").setup.size,"544x960");
 assert.throws(()=>shotPlan(s,"long",true,"double",assets),/單窗/);
});
test('動作控制核對模型與載入方式；Viggle 和角色要有實際來源',async()=>{
 const {telaPlan}=await recipe;
 const r=s=>telaPlan(s,'ticket',1,null,[]);
 const s=fresh({telaMedia:{items:[{role:"control",name:"h3_a.png"}],controlnet:"patch-h3.safetensors"}});
 assert.throws(()=>r(s),/4 位元/);
 s.setup.tune.quant="int8";assert.throws(()=>r(s),/4 位元/);
 s.setup.model="raw.safetensors";assert.equal(r(s).tune.quant,"int8");
 const m=fresh({telaMedia:{mode:"swap",items:[{role:"video",name:"h3_ab_full.mp4"}]},scene:"h3_ae.png"});
 assert.throws(()=>r(m),/人物圖/);m.setup.tune.extra=[{flag:"--refmod",value:"actor.safetensors:0.8"},{flag:"--remake",value:"on"}];
 assert.match(r(m).prompt,/supplied RefMod/);
 m.telaMedia.items=[];m.telaMedia.mode="reference";
 assert.throws(()=>r(m),/Viggle/);
});
test('保留遮罩只搭配單支精簡影片；可選動態遮罩，不需要假人物圖',async()=>{
 const {telaPlan}=await recipe,r=s=>telaPlan(s,'ticket',1,null,[]);
 const mask={role:"ref_mask",name:"h3_bb_full.mp4"};
 const s=fresh({character:"h3_b.png",telaMedia:{items:[mask]}});
 assert.throws(()=>r(s),/參考影片/);delete s.character;
 const movie={role:"video",name:"h3_cc_full.mp4"};
 s.telaMedia.items.unshift(movie);
 assert.throws(()=>r(s),/PCRG/);
 s.setup.tune.extra=[{flag:"--ref-tokens",value:"pcrg:0.25"}];
 assert.equal(r(s).media.items[1].name,mask.name);
 s.telaMedia.items[1].name="h3_bd.png";
 assert.equal(r(s).media.items[1].name,"h3_bd.png");
 s.telaMedia.items=[movie,mask,movie];assert.throws(()=>r(s),/參考影片/);
 delete s.telaMedia;assert.throws(()=>r(s),/PCRG/);
});
test('匯出：同機影片、換角、原聲、音訊與局部重繪實際接線',async()=>{
 const {comfyShot}=await graph;
 const p={checkpoint:"raw.safetensors",frames:39,seed:5,size:"960x544",steps:8,prompt:"Exchange."};
 const vid={role:"video",name:"h3_abcdef_full.mp4"}, voice={role:"audio",name:"h3_f2_t777.wav"};
 const exp=(items,sound="generate",other={},ext={})=>comfyShot({...p,...other,media:{items,sound,...ext}});
 const g=exp([vid],"forced",{tune:{extra:[["--refmod","person.safetensors:0.9"],["--remake","on"]]}});
 assert.equal(g[3].inputs.audio,"forced");assert.equal(g[3].inputs.remake,true);
 const get=link=>g[link[0]];
 const actor=get(g[3].inputs.refs).inputs;
 assert.equal(actor.refmod,"person.safetensors:0.9");
 const src=get(get(actor.prev_refs).inputs.video_path);
 assert.equal(src.inputs.filename,vid.name);assert.equal(src.class_type,"PDTelaInputClip");
 const a=exp([voice]);assert.equal(a[a[a[3].inputs.refs[0]].inputs.audio[0]].class_type,"LoadAudio");
 const canvas={...vid,role:"canvas"},mask={role:"mask",name:"h3_ddd.png"};
 const c=exp([canvas,mask],"generate",{},{feather:3,expand:6,invert:true,denoise:0.92});
 const ic=c[c[3].inputs.inpaint[0]];
 assert.equal(ic.class_type,"TelaInpaint");assert.equal(ic.inputs.mask_invert,true);assert.equal(ic.inputs.denoise,0.92);
 assert.equal(c[ic.inputs.mask[0]].inputs.channel,"red");assert.equal(c[ic.inputs.canvas_video_path[0]].class_type,"PDTelaInputClip");
 for(const bad of [[{...vid,name:"../video.mp4"}],[{...voice,name:"secret.wav"}],[{...vid,role:"dub"}],[canvas,{...vid,role:"mask"}],[{...vid,role:"control"}]])assert.throws(()=>exp(bad));
 assert.throws(()=>exp([voice],"track"),/指定聲軌/);
});
test('匯出 LoRA 僅用可解析、唯一的檔名，不帶目錄也不吞掉模式',async()=>{
 const {comfyShot}=await graph;
 const p={checkpoint:"raw.safetensors",frames:39,seed:5,size:"960x544",steps:8,prompt:"Action.",loras:[{name:"h3/motion.safetensors",strength:.65}]};
 const a=comfyShot(p,{loraNames:["h3/motion.safetensors"]});
 assert.equal(a[2].inputs.extra_options,"lora=motion.safetensors:0.65:branch");
 assert.throws(()=>comfyShot(p,{loraNames:["h3/motion.safetensors","old/motion.safetensors"]}),/同名/);
});
test('拍攝回條只接受數字和已知狀態，不把記錄原文寫進畫面',async()=>{
 const {receipt}=await wf;
 assert.equal(receipt({ms:"user text",dit_sec:-3,peak_gib:"private",kind:"secret",spectral_step:1}),"");
 assert.equal(receipt({pcrg:"true",held_last:"secret"}),"");
 assert.equal(receipt({pcrg:true,held_last:72}),"已執行 PCRG · 控制片不足，重複末格 72 格");
 assert.equal(receipt({ms:34435,kind:"service_reused"}),"耗時 34.4 秒 · 沿用常駐服務");
 assert.match(receipt({ms:54000,dit_sec:18.85,peak_gib:10.8,dense_fallback:true,spectral_step:true}),/10.80 GiB.*略過 Spark.*Spectral/);
});
