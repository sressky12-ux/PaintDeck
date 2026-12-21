// Run against a local preview with Krea 2 listed. All writes stay in this browser context.
const assert = require("node:assert/strict");
const {chromium} = require(process.env.FUSE_PLAYWRIGHT || "playwright-core");
(async()=>{
 const b=await chromium.launch({executablePath:process.env.FUSE_CHROME});
 try{
 const root='http://127.0.0.1:'+Number(process.env.AW_TEST_PORT||8196);
 const p=await b.newPage({viewport:{width:1440,height:900},hasTouch:true});
 const ev=f=>p.evaluate(f), wait=n=>p.waitForTimeout(n), errors=[];
 p.on('pageerror',e=>errors.push(e.message));
 await p.addInitScript(()=>localStorage.setItem('aw_studioGuide1','{}'));
 await p.route('**/*',route=>{
   const req=route.request(),url=new URL(req.url());
   if(url.origin!==root)return route.abort();
   if(req.method()!=='GET')return route.fulfill({json:{}});
   if(req.resourceType()==='image')return route.fulfill({contentType:'image/svg+xml',body:'<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="#999"/></svg>'});
   return route.continue()
 });
 await p.goto(root,{waitUntil:'domcontentloaded'});
 await p.waitForFunction(()=>document.querySelector('#mxRef')&&document.querySelector('#model').value);
 const model=await ev(()=>[...document.querySelector('#model').options].find(o=>/krea2_turbo_int8/i.test(o.value))?.value);
 assert(model,'Krea 2 Turbo required');
 await p.waitForSelector('#awInstrument');
 await p.selectOption('#model',model);
 await p.click('#mxRef');
 await p.selectOption('[data-krea-key=mode]','compose');
 await ev(async()=>{
   window.r=await import(new URL('refs.js',document.querySelector('script[src*="/js/main.js"]').src));
   r.set(['genface.png','background.png','outfit.png'].map(name=>({name,width:640,height:640})));
 });
 await p.waitForSelector('.mx-fader input',{timeout:5000}).catch(async e=>{
 console.log(await ev(()=>[r.get().length,document.querySelector('#refBox').innerText.slice(0,240)]),errors);throw e
 });
await ev(()=>{window.dragCount=0;document.addEventListener('dragstart',e=>{if(e.target.closest('#refTray'))dragCount++},true)});
for (const m of ['angles','compose']){
await p.selectOption('[data-krea-key=mode]',m);await wait(220);
for(let n=0;n<await p.locator('.mx-fader input:visible').count();n++){
const f=p.locator('.mx-fader input:visible').nth(n);
const {x,y,width,height}=await f.boundingBox(),a=await f.evaluate(e=>(+e.value-e.min)/(e.max-e.min));
await p.mouse.move(x+10+(width-20)*a,y+height/2);await p.mouse.down();await p.mouse.move(x+width-1,y+height/2,{steps:12});await p.mouse.up();await wait(250);
assert.equal(await f.evaluate(e=>e.value===e.max),true);assert.equal(await ev(()=>dragCount),0);console.log(m,await ev(()=>[dragCount,[...document.querySelectorAll('.mx-fader input')].map(e=>e.value),r.get().map(e=>e.name)]))
}}
const slider=p.locator('.mx-fader input').first();
await slider.focus();await p.keyboard.press('ArrowLeft');await wait(350);
assert.equal(await p.locator('[data-krea-key=power]').inputValue(),'2.5');
await p.setViewportSize({width:390,height:844});await wait(300);await slider.evaluate(e=>e.scrollIntoView({block:'center'}));await wait(350);
const {x,y,width,height}=await slider.boundingBox(),cdp=await p.context().newCDPSession(p);
for(const [type,ratio] of [['touchStart',.81],['touchMove',.55],['touchMove',.21],['touchMove',.01],['touchEnd',0]]){
 await cdp.send('Input.dispatchTouchEvent',{type,touchPoints:ratio?[{x:x+ratio*width,y:y+height/2}]:[]});await wait(90)
}
await wait(260);console.log('touch',await p.locator('[data-krea-key=power]').inputValue());
assert.equal(await p.locator('[data-krea-key=power]').inputValue(),'0.5');
assert.equal(await ev(()=>dragCount),0);
await p.setViewportSize({width:1440,height:900});await wait(500);
let imgs=p.locator('#refTray .pic-row img');
await imgs.first().dragTo(imgs.nth(1));await wait(300);assert.equal(await ev(()=>r.get()[0].name),'background.png');console.log('sort',await ev(()=>[dragCount,r.get().map(e=>e.name)]),errors);

 assert.deepEqual(errors,[]);
 }finally{await b.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
