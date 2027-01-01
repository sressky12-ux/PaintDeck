const {chromium}=require(process.env.FUSE_PLAYWRIGHT),fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
(async()=>{
 const b=await chromium.launch({executablePath:process.env.FUSE_CHROME||'C:/Program Files/Google/Chrome/Application/chrome.exe'});
 try{
 const page=await b.newPage({viewport:{width:1366,height:768}});
 const errors=[];
 page.on('pageerror',e=>errors.push(e.message));
 await page.route('**/*',r=>{
  const u=new URL(r.request().url()),file=path.resolve('ui','.'+(u.pathname==='/'?'/index.html':u.pathname.replace(/^\/static\//,'/')));
  if(u.hostname!=='127.0.0.1'||r.request().method()!=='GET')return r.fulfill({json:{}});
  if(file.startsWith(path.resolve('ui')+path.sep)&&fs.existsSync(file)&&fs.statSync(file).isFile())return r.fulfill({path:file});
  return r.continue();
 });
 page.setDefaultTimeout(5000);
 await page.goto('http://127.0.0.1:'+ (process.env.PD_TEST_PORT||8190) +'/#gen',{waitUntil:'domcontentloaded'});
 await page.waitForSelector('#prompt',{state:'visible'});
 await page.waitForTimeout(450);
 const grip=page.locator('#promptGrip'), ta=page.locator('#prompt');
 const height=async()=>Math.round((await ta.boundingBox()).height);
 const drag=async dy=>{
  await grip.scrollIntoViewIfNeeded();
  const g=await grip.boundingBox(),x=g.x+g.width/2,y=g.y+g.height/2;
  await page.mouse.move(x,y);await page.mouse.down();
  await page.mouse.move(x,y+dy,{steps:8});await page.mouse.up();await page.waitForTimeout(160);
 };
 const base=await height();await drag(-120);
 const tall=await height();
 console.log({base,tall});assert(tall>=base+100);
 await page.reload({waitUntil:'domcontentloaded'});await grip.waitFor();await page.waitForTimeout(300);
 assert(Math.abs(await height()-tall)<4);
 for(const id of ['prompt','negative']){
  if(id==='negative')await page.locator('#promptTabNeg').click();
  const box=page.locator('#'+id);
  await box.fill('cat, dog, (blue:1.2), mountains\n'.repeat(50));
  await box.evaluate(t=>t.scrollTop=0);
  await box.hover();await page.mouse.wheel(0,120);await page.waitForTimeout(160);
  const [top,h]=await box.evaluate(t=>[t.scrollTop,t.clientHeight]);
  console.log(id,{top,h});assert(top>0&&top<=h/2+1);
  await box.evaluate(t=>t.scrollTop=t.scrollHeight);
  const outer=()=>page.locator('[data-dock=prompt]').evaluate(t=>t.scrollTop);
  const y=await outer();await page.mouse.wheel(0,120);await page.waitForTimeout(160);assert.equal(await outer(),y);
 }
 await page.locator('#promptTabPos').click();
 await grip.dblclick();await page.waitForTimeout(120);assert(Math.abs(await height()-base)<4);
 await grip.press('ArrowUp');assert(await height()>base);
 await page.locator('.mx-switch').first().click();await page.waitForTimeout(250);
 const column=await height();await drag(60);console.log('column',column,await height());assert(await height()>column+45);
 await page.setViewportSize({width:390,height:840});await page.waitForTimeout(300);
 const phone=await height();await drag(90);console.log('phone',phone,await height());assert(await height()>phone+75);
 assert.deepEqual(errors,[]);
 }finally{await b.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
