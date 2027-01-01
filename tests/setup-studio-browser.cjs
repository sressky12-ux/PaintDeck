// 隔離完整精靈頁面，包含 scan/check/run/status；所有網路皆由測試回應。
const {chromium}=require(process.env.FUSE_PLAYWRIGHT||"playwright-core"),assert=require("node:assert/strict"),fs=require("node:fs");
const source=JSON.parse(fs.readFileSync('resources/share/models_full.json','utf8'));
const tags={moss_v4:"多人與畫風參考",lite_anima:"動漫插畫",lite_krea:"寫實",lite_moss4:"MOSS 4B",lite_moss9:"MOSS 9B",lite_qwen:"千問",lite_h3:"影片",lite_h3image:"圖片編輯",joy:"看圖寫描述",pe:"AI 助手",anima:"Anima",moss:"MOSS",qwen:"Qwen"};
const packs=Object.entries(tags).map(([id,label])=>{
 const re={moss_v4:/snapref_moss_v4|moss_image_base_int8|flux2-vae|qwen3.5_9b_w4a8/,lite_anima:/anima-lllite-|anima-turbo-lora-|snapref_v3_fp8|anima-turbo-v1\.1|qwen_3_06b_base|qwen_image_vae\./,lite_krea:/krea2_turbo|qwen3vl_4b|qwen_image_vae\./,lite_moss4:/moss_speed_dmd_lodestones|moss_edit_chinoll|moss-color-depth-control|moss_image_sft_int8|flux2-vae|Qwen3.5-4B|moss_qwen35/,lite_moss9:/moss_speed_dmd_lodestones|moss_edit_chinoll|moss-color-depth-control|moss_image_sft_int8|flux2-vae|qwen3.5_9b_w4a8/,lite_qwen:/qwen_image_2.1_fun_controlnet|qwen_image_2.1_turbo_int8|qwen3vl_8b|qwen_image_2.1_vae/,lite_h3:/video_vae|audio_vae|32b_minimax_h3_nvfp4|10eros.*w4a8/i,lite_h3image:/h3_image_pruned_w4a8|32b_minimax_h3_nvfp4|h3_image_vae/}[id]||/qwen_image_vae\./;
 const parts=source.filter(f=>re.test(f.path)).map(f=>[f.path,f.size]);
 return {id,label,desc:label,tool:true,missing:{missing:parts.length,bytes:parts.reduce((a,b)=>a+b[1],0),parts}}
});
const fresh={data_root:"D:/PaintDeck/Library",comfy_dir:"D:/PaintDeck/Engine"};
const scan={fresh,data:[],comfy:[],disks:[{drive:"D:",free:160e9,total:500e9}],vcredist:{ok:true},comfy_download:{version:"0.50.0",size:1970315900},amd_choices:[],gpus:[{vendor:"nvidia",name:"NVIDIA GeForce RTX 3070",vram_mb:8192}],auto:{variant:"nvidia",why:"nvidia"},lite:{vram_mb:8192,ram:32*2**30}};
const check={data:{path:fresh.data_root,free:160e9},comfy:{path:fresh.comfy_dir,download_size:1970315900,free:160e9},gpu:{variant:'nvidia'},variant:'nvidia',basic_packs:['anima','qwen','moss'],rocm10:{},packs};
(async()=>{
const b=await chromium.launch({executablePath:process.env.FUSE_CHROME||"C:/Program Files/Google/Chrome/Application/chrome.exe"});
try{
const p=await b.newPage({viewport:{width:1280,height:800}}),calls=[],errors=[];
p.setDefaultTimeout(5000);
p.on('pageerror',e=>{errors.push(e.message);console.log(e.message)});p.on('dialog',d=>d.accept());
let status={running:false,finished:false,items:[],problems:[],log:[]};
await p.route('**/*',r=>{
 const path=new URL(r.request().url()).pathname;
 if(path==="/"||path==="/setup")return r.fulfill({path:"ui/setup.html"});
 if(path.startsWith('/static/'))return r.fulfill({path:'ui/'+path.slice(8)});
 if(path==='/api/setup/cancel')Object.assign(status,{running:false,finished:true,cancelled:true,can_enter:false,problems:["已暫停"]});
 if(path==='/api/setup/run'){const q=r.request().postDataJSON();calls.push(q);Object.assign(status,{request:q,running:true,finished:false})}
 const json=({'/api/setup/scan':scan,'/api/setup/check':check,'/api/setup/status':status,'/api/setup/model_scan/status':{found:[],suggest:[]}})[path]||{};
 return r.fulfill({json});
});
const start=async(path="/")=>{await p.goto("http://127.0.0.1:19902"+path);await p.waitForFunction(()=>document.querySelector("#purposeTitle")?.getClientRects().length>0)};
const click=id=>p.click('#'+id),next=()=>click('nextBtn'),card=id=>p.locator('#studioGallery input[value="'+id+'"]');
const snap=async name=>{await p.waitForFunction(()=>[...document.images].every(i=>i.complete&&i.naturalWidth));if(process.env.WIZ_SHOT)await p.screenshot({path:(process.env.WIZ_DIR || 'work')+'/wiz-'+name+'.png'})};
assert(!source.some(f=>/snapref_moss_v1_pre1/i.test(f.path)));
// Optional Civitai downloads must not be submitted silently. The standard Tela
// route must not be replaced by the installed custom checkpoint on the review page.
const optional=source.filter(x=>x.url?.includes("civitai.com")&&!x.path.startsWith("loras/qwen21/")).map(x=>[x.path,x.size]);
const base=source.find(x=>x.path.startsWith("tela/diffusion_models/"));
const paidPack={id:"anima_loras",requires:"anima",label:"Anima 常用 LoRA",desc:"選配",tool:true,missing:{missing:optional.length,civitai:optional.length,bytes:optional.reduce((a,v)=>a+v[1],0),parts:optional}};
const localPack={id:"tela",label:"Tela",desc:"影片",tool:true,alternative:{name:"custom.safetensors",rel:base.path,bytes:base.size},missing:{missing:1,bytes:base.size,parts:[[base.path,base.size]]}};
packs.push(paidPack,localPack);
assert(optional.length>0);
await start("/setup#models/anima_loras");
await next();await p.locator('#tryAnonymous').waitFor();
assert(await p.isDisabled("#nextBtn"));
await p.check("#tryAnonymous");assert(!(await p.isDisabled("#nextBtn")));
await p.uncheck("#tryAnonymous");assert(await p.isDisabled("#nextBtn"));
await snap("optional");
await click("omitCiv");await next();
assert(!await p.locator('#tryAnonymous').count());
assert(!await p.isDisabled("#nextBtn"));
assert.equal(calls.length,0);
await start("/setup#models/tela-standard");await p.locator('#standardTela').waitFor();
assert(await p.isChecked("#standardTela"));await next();assert(await p.isChecked("#standardTela"));
await snap("tela-standard");
await start("/setup#models/tela");await p.locator('#standardTela').waitFor();assert(!await p.isChecked("#standardTela"));
packs.splice(-2);
console.log("PASS Civitai 選配不預勾，略過後保留主套件；Tela 自備與補裝標準分開");
await start("/setup#models/moss_legacy");
await p.locator("#routeAlert").waitFor();
assert.match(await p.innerText("#routeAlert"),/PRE1 已停止提供/);
assert.equal(await p.locator("#studioGallery input:checked").count(),0);
assert(await p.isDisabled("#nextBtn"));assert.equal(calls.length,0);
await card("moss_v4").check();await next();
assert.match(await p.innerText("#studioReview"),/ComfyUI 0\.50\.0/);
assert.doesNotMatch(await p.locator("#installPlan").textContent(),/pre1/i);
assert.equal(calls.length,0);
console.log("PASS 舊 PRE1 連結不下載，使用者重選 v4 後確認頁顯示推薦 0.50.0");
await start();await snap("home");await card('lite_anima').waitFor();
assert(await p.evaluate(()=> {
  const css=s=>getComputedStyle(document.querySelector(s)), rect=s=>document.querySelector(s).getBoundingClientRect();
  return css(".step.on").color!==css(".step:not(.on)").color && !!css(".step.on").getPropertyValue("--a-screen") &&
    css(".unit-head").backgroundImage.includes("aw-grain") && rect(".badge b").right<rect("#settingsBtn").left;
}));
assert(await card("lite_anima").isChecked());await card('lite_qwen').check();await card('lite_moss9').check();
assert.match(await p.innerText("#studioGallery"),/多人與畫風參考/);
await card("moss_v4").check();
await next();
assert.match(await p.innerText("#studioReview"),/多人與畫風參考/);
assert.match(await p.locator("#installPlan").textContent(),/snapref_moss_v4/);
assert.doesNotMatch(await p.locator("#installPlan").textContent(),/pre1|selected_tags/);
await click('prevBtn');await card("moss_v4").uncheck();
await snap('cards');
const choices=()=>p.locator('#studioGallery input:checked').evaluateAll(ns=>ns.map(n=>n.value));
const original=await choices();
for(const btn of await p.locator('.useSlot .still').all()){
 await btn.click();await p.waitForSelector("dialog[open]");
 assert((await p.locator("dialog[open]").boundingBox()).width>700);
 if(await p.locator('.setupReel video').count()){
  await p.waitForFunction(()=>document.querySelector('.setupReel video').duration>14);
  await p.locator('.setupReel video').evaluate(v=>{v.muted=true;return v.play()});
  await p.waitForFunction(()=>document.querySelector('.setupReel video').currentTime>0.1);
 }else{
  if(await p.locator('.setupReel .before').count()){
   const box=await p.locator('.reelFrame').boundingBox();
   await p.mouse.move(box.x+box.width*.4,box.y+50);await p.mouse.down();
   await p.mouse.move(box.x+box.width*.8,box.y+50);await p.mouse.up();
   assert.equal(await p.locator('.compare input').inputValue(),'80');
   await p.locator('.compare input').fill('39');
   assert.equal(await p.locator('.reelFrame').evaluate(e=>e.style.getPropertyValue('--cut')),'39%');
   if(await btn.getAttribute('data-reel')==='lite_h3image')await snap('compare');
  }
  const count=Number((await p.innerText('.reelFoot b')).split('/')[1]);
  const unique=new Set();
  for(let i=1;i<=count;i++){
   await p.waitForFunction(()=>[...document.querySelectorAll('.reelPair img')].every(img=>img.complete&&img.naturalWidth>=1000));
   unique.add(await p.locator('.reelPair img').first().getAttribute('src'));
   if(i===2&&await btn.getAttribute('data-reel')==='lite_qwen')await snap('snow');
   await p.click('[data-next]');
  }
  assert.equal(unique.size,count);assert.match(await p.innerText('.reelFoot b'),/^1 /);
 }
 await p.keyboard.press("Escape");await p.waitForSelector("dialog[open]",{state:'detached'});
}
assert.deepEqual(await choices(),original);
await card('lite_moss9').uncheck();
await click("toggleRoute");assert.match(await p.innerText("#keptPacks"),/千問/);
await click("toggleRoute");assert(await card("lite_qwen").isChecked());
await next();await snap('confirm');assert.equal(calls.length,0);
await next();await p.waitForTimeout(300);assert.deepEqual(calls[0].packs,['lite_anima','lite_qwen']);
await p.reload();await p.locator('#cancelBtn').waitFor();
Object.assign(status,{running:false,finished:true,can_enter:true,problems:["缺少文字編碼器"],checked_packs:[{id:"lite_anima",missing:["text_encoders/test"]}]});
await p.locator("#skipBtn").waitFor();await snap('partial');assert.match(await p.innerText('#skipBtn'),/先進入繪匣/);
check.data.valid=true;check.comfy.ok=true;await next();await p.waitForTimeout(500);
assert.deepEqual(calls[1].packs,calls[0].packs);assert.equal(calls[1].data_mode,"reuse");
Object.assign(status,{running:false,finished:true,can_enter:true,problems:[],checked_packs:[{id:"lite_anima",missing:[]},{id:"lite_qwen",missing:[]}]});
await p.waitForFunction(()=>document.querySelector('#nextBtn').textContent.includes('開啟繪匣'));
await snap('ready');
console.log("PASS 初裝、切換保留、多選、確認、重開、缺件重試、沿用、完成");
status={running:false,finished:false,items:[],problems:[],log:[],pending:calls[0]};
await start();await click('continueSetup');await p.locator('#editPath').waitFor();await click('prevBtn');await card('lite_qwen').waitFor();assert(await card("lite_qwen").isChecked());
status.pending=null;await p.evaluate(()=>localStorage.clear());check.data.valid=false;check.comfy.ok=false;
check.data.free=1e9;await start();await card('lite_anima').waitFor();assert(await p.isDisabled("#nextBtn"));assert.match(await p.innerText('#navHint'),/空間不足/);
check.data.free=160e9;check.comfy.moss_problem="環境不相容";await start();await card('lite_moss9').check();assert(await p.isDisabled("#nextBtn"));await click('mossChoice');assert(await card('lite_moss4').isChecked());assert(await p.isDisabled("#nextBtn"));
await card("lite_moss4").uncheck();assert(await p.isEnabled("#nextBtn"));await p.setViewportSize({width:390,height:844});await snap("phone");
assert(await p.locator("#body").evaluate(x=>x.scrollWidth<=x.clientWidth+1));
console.log("PASS 中斷恢復、容量不足、MOSS 不支援、4B／9B、手機寬度");
await p.setViewportSize({width:1280,height:800});await start("/setup");await click("toggleRoute");await p.click('[data-set=none]');await next();await next();await p.waitForTimeout(300);
assert.deepEqual(calls.at(-1).packs,[]);assert.deepEqual(errors,[]);
console.log("PASS 進階只裝環境");
await click("cancelBtn");await p.waitForFunction(()=>document.querySelector("#nextBtn").textContent==="繼續安裝");
assert(await p.locator("#skipBtn").isHidden());
await next();await p.waitForTimeout(500);assert.equal(calls.length,4);assert.deepEqual(calls[3].packs,[]);
console.log("PASS 暫停、不開放未就緒環境、接續空環境原計畫");
status={running:false,finished:false,items:[],log:[],problems:[]};
await p.evaluate(()=>localStorage.clear());scan.data=[{path:"D:/a",valid:true},{path:"D:/b",valid:true}];
await p.goto("http://127.0.0.1:19902/");
await p.locator("#dataOpts input").first().waitFor();
await p.waitForFunction(()=>document.getElementById("navHint").innerText.includes("選擇"));
assert(await p.isDisabled("#nextBtn"));
assert.equal(await p.locator("#dataOpts :checked").count(),0);
assert.match(await p.innerText("#navHint"),/選擇/);scan.data=[];
console.log("PASS 多份圖庫不擅自選擇");
scan.gpus=[];scan.auto={variant:"cpu",why:"none"};check.variant="cpu";check.gpu={variant:"cpu"};check.comfy.moss_problem="";
await start();await card("lite_anima").waitFor();assert(!(await card("lite_anima").isChecked()));assert(await p.isDisabled("#nextBtn"));
await card("lite_krea").check();assert(await p.isEnabled("#nextBtn"));await next();await click("editPath");await p.waitForFunction(()=>!document.querySelector('#nextBtn').disabled);
await next();assert(await card("lite_krea").isChecked());
console.log("PASS 無顯示卡、手選模型、改位置不清選項");
await p.emulateMedia({colorScheme:"dark"});await snap("dark");await p.emulateMedia({colorScheme:"light"});
check.comfy.ok=true;check.comfy.version="0.43.0";
await start();await p.click("#moreTools summary");await card("lite_h3image").check();await next();
assert.match(await p.innerText("#studioReview"),/舊版 ComfyUI.*MiniMax H3 圖片/);
check.comfy.upgrade_to="0.50.0";
await start();await p.click("#moreTools summary");await card("lite_h3image").check();await next();
assert.match(await p.innerText("#studioReview"),/升級到 0\.50\.0/);
assert.match(await p.innerText("#studioReview"),/不升級 ComfyUI/);
await click('prevBtn');await click('toggleRoute');await p.check("#maintain");await next();
assert.match(await p.innerText("#studioReview"),/更新 ComfyUI 至 0\.50\.0/);
console.log("PASS 既有 0.43 外部引擎警示、受管理版只在明選時升級");
const before=calls.length;
status={running:true,finished:false,request:null,items:[],log:[],problems:[]};
await p.reload();await p.locator('#cancelBtn').waitFor();
const file=source.find(f=>f.path.includes('IQ4_XS-00001'));
const manual={...file,path:'D:/Models/'+file.path+'.part'};
Object.assign(status,{running:false,finished:true,problems:["missing"],can_enter:false,
 items:[{key:"model/"+file.path,label:file.path,status:"error",error:"SHA256 不同",manual}]});
await p.waitForFunction(()=>document.querySelector("#nextBtn").textContent==="重試缺件");
await p.locator('.manual-model summary').click();
const help=await p.innerText('.manual-model');
for(const value of [manual.path,file.url,file.sha256,String(file.size)])assert(help.includes(value),value);
assert.equal(await p.locator('.manual-model button').count(),3);
console.log("PASS 手動補單一分片：指定網址、.part 路徑、大小和校驗碼");
await next();assert.equal(calls.length,before);assert.match(await p.innerText('#navHint'),/重新選擇/);
assert.deepEqual(errors,[]);console.log("PASS 遺失紀錄不送空請求");
}finally{await b.close()}
})()
