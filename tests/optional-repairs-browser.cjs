const {chromium}=require(process.env.FUSE_PLAYWRIGHT||"playwright-core"),assert=require('node:assert/strict'),fs=require('node:fs');
(async()=>{
 const b=await chromium.launch({executablePath:process.env.FUSE_CHROME||"C:/Program Files/Google/Chrome/Application/chrome.exe"});
 try{
  const p=await b.newPage({viewport:{width:960,height:660}}),errors=[],posts=[];
  p.on('pageerror',e=>errors.push(e.message));p.setDefaultTimeout(5000);
  let remote=false,ready=false;
  const versions={base:"0.43.0",selected:"base",installed:[],recommended:"0.50.0",bytes:1970315900};
  let live=versions.base,offered={version:versions.recommended,bytes:versions.bytes};
  const html=fs.readFileSync("ui/index.html","utf8").match(/<section class="box" id="setUpdates"[\s\S]*?<\/section>/)[0];
  const js=fs.readFileSync("ui/js/health.js","utf8").replace(/^import .*$/gm,"");
  await p.route('**/*',async r=>{
   const path=new URL(r.request().url()).pathname;
   if(path==='/')return r.fulfill({contentType:'text/html; charset=utf-8',body:'<!doctype html><meta charset="utf-8"><link rel="stylesheet" href="/static/css/app.css"><main style="padding:22px">'+html+'</main><script type="module" src="/health.js"></script>'});
   if(path==='/health.js')return r.fulfill({contentType:'application/javascript',body:'const app={};const api=async(s,o={})=>{const r=await fetch(s,{method:o.json?"POST":"GET",body:JSON.stringify(o.json)});if(!r.ok)throw Error("下載中斷");return r.json()};\n'+js+'\ninitCheckup();initVersions()'});
   if(path.startsWith('/static/'))return r.fulfill({path:'ui/'+path.slice(8)});
   if(path==='/api/system/checkup')return r.fulfill({json:{comfy:live}});
   if(path==='/api/comfy/versions'){
    const {action,version}=JSON.parse(r.request().postData());
    if(action==="check")return r.fulfill({json:offered});
    if(action==="download")versions.installed.push(version);
    if(action==="select"){versions.previous=versions.selected;versions.selected=version}
    return r.fulfill({json:versions});
   }
   if(path==='/api/plugins/status')return r.fulfill({json:{online:true,remote,audit:{gguf:ready,selflift:ready,refmod:ready,h3hq:ready,h3weight:ready}}});
   if(r.request().method()==='POST'){posts.push(path);if(path.includes('selflift'))return r.fulfill({status:500})}
   return r.fulfill({json:{}});
  });
  await p.goto("http://127.0.0.1:19904/");await p.click('#quickCheck');
  const panel=p.locator('#optionalRepairs'),boxes=panel.locator('input');
  await panel.waitFor();assert.equal(await boxes.count(),4);
  assert(await panel.locator('button').isDisabled());
  for(const box of await boxes.all())await box.check();
  await panel.locator('button').click();
  await panel.getByText(/下載中斷/).waitFor();
  assert.deepEqual(posts,['/api/plugins/gguf/install','/api/plugins/selflift/install','/api/plugins/h3hq/install','/api/refmod/install']);
  assert.match(await panel.innerText(),/重開 ComfyUI/);
  for(const state of ['remote','ready']){
   remote=state==='remote';ready=!remote;await p.click('#quickCheck');
   await p.waitForFunction(()=>!document.querySelector('#quickCheck').disabled);
   assert(await panel.isHidden());
  }
  await p.click("#comfyVersions summary");
  const click=text=>p.locator("#comfyVersionActions button",{hasText:text}).click();
  await click("查詢官方最新版");
  await p.getByText(/官方最新版就是推薦版/).waitFor();
  assert.doesNotMatch(await p.innerText("#comfyVersionInfo"),/試用/);
  assert.equal(await p.locator("#comfyVersionActions button",{hasText:"下載推薦版 0.50.0"}).count(),1);
  assert.equal(await p.locator("#comfyVersionActions button",{hasText:"下載官方試用版"}).count(),0);
  offered={version:"99.1.0",bytes:2100000000}; // 模擬未來發行的不同版本
  await click("查詢官方最新版");await click("下載官方試用版");
  await p.locator("#comfyVersionNote").getByText(/已備妥/).waitFor();
  assert.equal(versions.selected,"base");
  if(process.env.WIZ_SHOT)await p.locator("#comfyVersions").screenshot({path:"work/wiz-version.png"});
  await click("下次啟用 99.1.0");
  await p.locator("#comfyVersionInfo").getByText(/下次啟動：99.1.0/).waitFor();
  assert.equal(live,"0.43.0");
  live="99.1.0";await click("重新整理");
  await p.locator("#comfyVersionInfo").getByText(/執行中：99.1.0/).waitFor();
  await click("回滾至 原版");
  await p.locator("#comfyVersionInfo").getByText(/下次啟動：原版/).waitFor();
  assert.equal(versions.selected,"base");
  assert.equal(posts.length,4);
  console.log("PASS 官方試用下載、分開切換、執行版核對與回滾不自動重啟");
  assert.deepEqual(errors,[]);console.log("PASS 選配診斷、四項補裝分流、部分失敗不擋下一項、遠端與已就緒不顯示");
 }finally{await b.close()}
})()