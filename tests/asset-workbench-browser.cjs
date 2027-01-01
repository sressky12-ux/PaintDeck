// 只供隔離的 anima-server 開發站；測試庫必須為空或全是 QA9- 假資料。絕不啟動生成。
// PAINTDECK_E2E=... PAINTDECK_RESULTS=... PLAYWRIGHT_CORE=... CHROME_PATH=... node tests/asset-workbench-browser.cjs
const fs=require("node:fs"),path=require("node:path"),A=require("node:assert/strict");
const {chromium}=require(process.env.PLAYWRIGHT_CORE||"playwright-core");
const base=process.env.PAINTDECK_E2E, output=process.env.PAINTDECK_RESULTS;
A.match(base||"",/^http:\/\/127\.0\.0\.1:8[2-9]\d\d$/);A.ok(output);
const get=async route=>{const r=await fetch(base+route);A.ok(r.ok);return r.json()};
const prefix="QA9-"+Date.now()+"-", report={tests:[],errors:[],blocked:[],unexpected:[],sent:[],theme:[]};
const wait=ms=>new Promise(r=>setTimeout(r,ms));
const done=t=>{report.tests.push(t);console.log("PASS",t)};
(async()=>{
 const rows=await get("/api/lib");A.ok(rows.every(x=>x.name.startsWith("QA9-")),"只允許空白或 QA9- 測試資料庫");
 A.equal((await get("/api/state")).online,false,"只允許離線假引擎");
 const b=await chromium.launch({executablePath:process.env.CHROME_PATH,headless:true,args:["--disable-gpu"]});
 const p=await b.newPage({viewport:{width:1500,height:940},serviceWorkers:"block",locale:"zh-TW",colorScheme:"light"});
 const $=s=>p.locator(s), cards=$('#asGrid .as-card'), url=base+'/?solo=audit#assets';
 p.setDefaultTimeout(8500);
 let confirmOnce=false,failNew=true,firsts=0;
 const model="moss_image_base_int8_convrot.safetensors";
 p.on("dialog",d=>{if(confirmOnce){confirmOnce=false;d.accept()}else d.dismiss()});
 p.on("pageerror",e=>report.errors.push(e.stack.slice(0,520)));
 await p.route("**/*",async r=>{
   const request=r.request(),u=new URL(request.url()),k=u.pathname;
   if(u.origin!==base)return r.abort();
   // 只模擬離線站沒有的模型清單、SnapRef 能力及 AI 回覆。資產與圖片 API 全部走實際測試站。
   if(k==="/api/state"){
     const st=await get(k);Object.assign(st.models,{unets:[model],unet_family:{[model]:"moss"},samplers:["euler"],schedulers:["simple"]});return r.fulfill({json:st})
   }
   if(k==="/api/snapref")return r.fulfill({json:{installed:true,moss_v4:true,adapters:["snapref_moss_v4_fp8.safetensors"],modes:["char","style","cs","mix"],matting:{ready:true,model:true,onnxruntime:true}}});
   if(k==="/api/charsheet/spec"){
     report.sent.push(request.postDataJSON().sex);
     return r.fulfill({json:{fields:{sex:{zh:"女性",en:"female",tags:["1girl"]},hair_color:{zh:"藍髮",en:"blue hair",tags:["blue hair"]}},unverified:[]}});
   }
   if(k==="/api/comic/project/new"){
     firsts++;if(failNew)return r.fulfill({status:503,contentType:"text/plain",body:"QA temporary failure"});return r.continue()
   }
   if(k==="/api/generate"){report.unexpected.push(k);return r.abort()}
   if(/^\/api\/(agent\/cloud|keys|secrets|hub\/remote|civitai|booru|llm)/.test(k))return r.abort();
   if(!["GET","HEAD"].includes(request.method())&&!/^\/api\/(lib$|assets\/\d+\/(apply|file|to_input)$|upload$|models\/dependencies|tags\/zh|comic\/project\/save)/.test(k)){
    report.blocked.push(k);return r.abort();
   }
   return r.continue();
 });
 fs.mkdirSync(output,{recursive:true});
 const shot=async name=>{await wait(350);await p.screenshot({path:path.join(output,name+".png")})};
 const save=async(btn='#asSave')=>{
   const pending=p.waitForResponse(r=>r.url()===base+'/api/lib'&&r.request().method()==='POST');
   await $(btn).click();const res=await pending;A.ok(res.ok());const row=await res.json();await wait(290);return row;
 };
 const open=async name=>{await cards.filter({hasText:name}).first().click();await $('#asName').waitFor()};
 const asset=async id=>(await get("/api/lib")).find(x=>x.id===id);
 const reload=async()=>{await p.goto("about:blank");await p.goto(url);await $('#asNew').waitFor();await wait(470)};
 try{
  await reload(); await shot("assets");
  await $('#asRows').click();await $('#asQ').fill('QA9-');await shot("list");await $('#asTiles').click();
  await $('#asNew').click();await $('#asName').fill(prefix+"sky");
  A.equal(await $('#asCastGender').inputValue(),"");
  await $('#asCastGender').selectOption("1boy");await $('#asFolder').fill('QA9-Test');await $('#asLabels').fill("藍髮，領航員");
  await $('[data-section=text]').click();await $('#asLookEn').fill("A navigator in a cream coat.");await $('#asAnima').fill("1girl, blue hair");
  const row=await save();A.equal(row.data.cast_gender,"1boy");A.deepEqual(row.data.tags_anima,["1girl","blue hair"]);
  await reload();await open(row.name);A.equal(await $('#asCastGender').inputValue(),"1boy");
  await $('#asSheetGo').click();await $('#csName').waitFor();await wait(280);A.equal(await $('#csSex').inputValue(),"m");
  await $('#csSex').selectOption('f');const f=await save('#csSave');A.equal(f.data.cast_gender,"1girl");
  await $('#csModal').waitFor({state:'hidden'});await wait(250);
  A.equal(await $('#asCastGender').inputValue(),"1girl");
  await $('#asCastGender').selectOption("");const x=await save(); A.equal(x.data.cast_gender,undefined);
  await $('#asCastGender').selectOption("1boy");const pend=p.waitForResponse(r=>r.url()===base+"/api/lib"&&r.request().method()==="POST");
  await $('#asName').press("Control+s");await pend;await wait(230);
  A.equal((await asset(row.id)).data.cast_gender,"1boy");
  done("新增、重開、工坊改性別、清除手選、Ctrl+S");

  A.equal((await get("/api/app/update")).channel,"public");
  A.equal((await asset(row.id)).data.cast_gender,"1boy");
  for(const family of ["anima","comic","h3","agent","moss","qwen21"]){
   const res=await p.request.post(base+"/api/assets/"+row.id+"/apply",{data:{family}});
   A.ok(res.ok());const plan=await res.json();A.ok(!plan.text.includes("1girl"));
   if(family==="anima")A.match(plan.text,/1boy/);else A.match(plan.text,/navigator/);
  }
  done("公開版  Anima、漫畫、影片、助手、MOSS、Qwen 套用不帶回舊女性標記");
  await $('#asBack').click();await $('#asQ').fill('領航員 藍髮 '+prefix);
  await $('#asFilter').selectOption('1boy');A.equal(await cards.count(),1);await $('#asFilter').selectOption('1girl');A.equal(await cards.count(),0);
  await $("#asGrid .as-first button").click();A.equal(await $('#asFilter').inputValue(),"");
  A.equal(await $('#asQ').inputValue(),"");
  await open(row.name);
  await $('#asName').fill(prefix+"unsaved");await $('#asBack').click();A.equal(await $('#asName').inputValue(),prefix+"unsaved");
  confirmOnce=true;await $('#asBack').click();await $('#asForm').waitFor({state:'hidden'});
  done("多詞搜尋、性別篩選、清除條件、未儲存離開保護");
  const hero=rows.find(x=>x.name.includes('領航員')&&x.data.images?.length);
  if(hero){
   await open(hero.name);await shot("edit");
   await $('#asImgs .as-preview').first().click();await $('dialog.asset-preview').waitFor();await p.keyboard.press("Escape");await $('dialog.asset-preview').waitFor({state:"detached"});
   await $('#asSheetGo').click();await $('#csModal').waitFor();await $('#csStart img').waitFor();await wait(200);
   A.equal(await $('#csSex').inputValue(),"m");await shot("workshop");
   await $('#csJump [data-step="4"]').click();await $('#csSpecGo').click();
   await p.waitForFunction(()=>document.querySelector('#csSpec input[aria-label*="英文"]')?.value==="male");
   A.equal(await $('#csSpec input[aria-label="性別（中文）"]').inputValue(),"男性");
   A.equal(await $('#csSpec input[aria-label="性別（tag）"]').inputValue(),"1boy");
   A.deepEqual(report.sent,['m']);await $('#csSpecLock').click();const locked=await save('#csSave');
   A.equal(locked.data.spec.locked,true);A.match(locked.data.spec.block_en,/male/);
   await wait(250);await $('#asSheetGo').click();await $('#csModal').waitFor();await wait(230);
   A.equal(await $('#csSpec input[aria-label="性別（中文）"]').isDisabled(),true);
   await $('#csSex').selectOption('f');A.ok(await $('#csSexNote').isVisible());await $('#csSex').selectOption('m');
   await $('#csModal [data-close]').first().click();
   done("真圖片預覽、特寫作定稿、模擬 AI 衝突、鎖定保護");
   await $('#asUseText').click();await $('#page-gen.on').waitFor();
   await $('#tabs [data-page=assets]').first().click();await wait(250);
   await $('#asImgs button').filter({hasText:"用作參考"}).first().click();await $('#page-gen.on').waitFor();
   await $('#refCount').filter({hasText:/^1 /}).waitFor();A.equal(await $('#refMethod').inputValue(),"snap");
   await $('#refAssets').click();await $('.asset-picker[open]').waitFor();
   await $('.asset-picker input[type=search]').fill('信使');await $('.asset-picker .ap-grid button').first().click();
   await $('.asset-picker input[type=search]').fill('潮汐');await $('.asset-picker .ap-grid button').first().click();
   A.equal(await $('.asset-picker .ap-order button').count(),2);await $('.asset-picker .ap-order button').last().click();
   A.equal(await $('.asset-picker .ap-order button').count(),1);await $('.asset-picker footer button.go').click();
   await $('#refCount').filter({hasText:/^2 /}).waitFor();
   done("送文字和圖片到生成頁、跨關鍵字選圖、移出一張、順序帶回");
  }
  if(!(await get('/api/comic/projects')).projects?.length) {
    await p.goto(base+'/?solo=audit#comic');await $('#cmLoadRetry').waitFor();
    failNew=false;await $('#cmLoadRetry').click();
    await p.waitForFunction(()=>document.querySelector("#cmProj")?.options.length===1);
    A.equal(firsts,2);done("漫畫台第一次建頁失敗、重試成功、只建一頁");
  }
  A.deepEqual(report.errors,[]);A.deepEqual(report.unexpected,[]);
 }finally{
   fs.writeFileSync(path.join(output,"checks.json"),JSON.stringify(report,null,2));await b.close()
 }
})().catch(e=>{console.error(e.stack.slice(0,700));process.exitCode=1})
