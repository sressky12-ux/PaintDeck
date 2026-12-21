const {chromium}=require(process.env.FUSE_PLAYWRIGHT||"playwright-core"),fs=require("node:fs"),path=require("node:path"),assert=require("node:assert/strict");
(async()=>{
const b=await chromium.launch({executablePath:process.env.FUSE_CHROME});
try{
const p=await b.newPage({viewport:{width:1320,height:900}});p.setDefaultTimeout(5000);
const errors=[];let sent;
p.on("pageerror",e=>errors.push(e.message));
await p.route("**/*",async r=>{
 const url=new URL(r.request().url()),s=url.pathname;
 if(url.origin!=="http://127.0.0.1:8190")return r.abort();
 if(s==="/")return r.fulfill({contentType:"text/html",body:fs.readFileSync("ui/index.html","utf8").replace(/<script type="module" src="\/static\/js\/main\.js(?:\?[^"]*)?"><\/script>/,"")});
 if(s.startsWith("/static/")){
  if(process.env.KREA_LIVE==="1")return r.continue();
  const file=path.resolve("ui",s.slice(8));if(file.startsWith(path.resolve("ui")+path.sep)&&fs.existsSync(file))return r.fulfill({path:file});return r.abort();
 }
 if(s.startsWith("/input/")&&["genface.png","background.png","outfit.png"].includes(s.slice(7)))return r.fulfill({path:"work/k2qa/input/"+s.slice(7)});
 if(s.startsWith("/api/image/workflows")&&r.request().method()==="GET")return r.continue();
 if(s==="/api/generate"){sent=r.request().postDataJSON();return r.fulfill({json:{jobs:[{job:"test",seed:12}]}})}
 return r.fulfill({json:s.startsWith("/api/lib")?[]:{}});
});
await p.goto("http://127.0.0.1:8190/");
await p.evaluate(async()=>{
 const {app}=await import("/static/js/state.js");const model="krea2_turbo_int8_convrot.safetensors";
 app.page="gen";app.state={online:true,settings:{},models:{family_names:{krea2:"Krea 2"},unets:[model],unet_family:{[model]:"krea2"},clips:["qwen3vl_4b_int8_convrot.safetensors"],vaes:["qwen_image_vae.safetensors"],loras:[],samplers:["euler"],schedulers:["simple"]}};
 window.gen=await import("/static/js/gen.js");window.refs=await import("/static/js/refs.js");
 gen.init();gen.onState(app.state);gen.applyParams({mode:"img2img",model,prompt:"A portrait in a yellow raincoat",steps:8,cfg:1,sampler:"euler",scheduler:"simple",width:640,height:640});
});
const mode=p.locator('#krefPanel select').first();
console.log("panel",await p.locator("#krefPanel").count(),errors);
assert.equal(await mode.inputValue(),"redraw");
await p.evaluate(()=>{document.querySelector("#autoSize").checked=true});
await mode.selectOption("compose");
assert.equal(await p.locator("#sizeInputs").evaluate(e=>e.hidden),false);
await p.evaluate(()=>refs.set(["genface.png","background.png","outfit.png"].map(name=>({name,width:640,height:640}))));
console.log(await p.locator("#refTray").innerText());
assert.equal(await p.evaluate(()=>refs.maxRefs()),6);
assert.match(await p.locator("#refTray").innerText(),/服裝/);
await mode.selectOption("identity");
await p.evaluate(()=>document.querySelector("#genBtn").click());
await p.waitForTimeout(160);assert(!sent);assert.match(await p.locator("#toasts").innerText(),/多餘圖片/);
await p.evaluate(()=>refs.set([{name:"genface.png",width:640,height:640}]));
await p.evaluate(()=>document.querySelector("#genBtn").click());
for(let i=0;i<100&&!sent;i++) await p.waitForTimeout(100);
if(!sent) console.log('No submission', await p.locator('#toasts').innerText(),errors);
console.log("submit",sent?.params?.model);
assert.equal(sent?.params?.node,"main");assert.equal(sent?.params?.model,"wf:PD-K2-v1-identity-identity-1");assert.equal(sent.params.refs[0].image,"genface.png");
await p.evaluate(()=>document.querySelector("#krefPanel .kr-use button[title]").click());
await p.waitForFunction(()=>document.querySelector("dialog[open] img")?.naturalWidth>0);
const bb=await p.locator("dialog[open] img").boundingBox();
await p.mouse.move(bb.x+15,bb.y+12);await p.mouse.down();await p.mouse.move(bb.x+bb.width*.8,bb.y+bb.height*.8,{steps:8});await p.mouse.up();
await p.getByRole("button",{name:"使用範圍"}).click();
assert.match(await p.locator("#krefPanel").innerText(),/已框選/);
await p.evaluate(params=>gen.applyParams(params),sent.params);
assert.equal(await mode.inputValue(),"identity");
await mode.selectOption("compose");
await p.evaluate(()=>refs.set(["genface.png","background.png","outfit.png"].map(name=>({name,width:640,height:640}))));
await p.evaluate(()=>{const panel=document.querySelector('#krefPanel').closest('section')||document.querySelector('#krefPanel').parentElement;window.panel=panel});
await p.evaluate(()=>{const a=document.querySelector("#krefPanel").parentElement;document.body.append(a);a.hidden=false;document.body.style="display:block;padding:18px";a.style="display:block;width:700px;height:auto;max-height:none;position:relative;z-index:99999;background:#292722;padding:12px";document.documentElement.dataset.theme="dark";document.documentElement.classList.add("style-a");});
await p.locator("#krefPanel summary").filter({hasText:"提示詞補強"}).click();
const prev=await p.inputValue("#prompt");
await p.getByRole("button",{name:"閉嘴微笑",exact:true}).click();
assert.match(await p.inputValue("#prompt"),/closed-mouth smile/);
await p.getByRole("button",{name:"撤回加入",exact:true}).click();
assert.equal(await p.inputValue("#prompt"),prev);
await p.locator("#krefPanel").locator("..").screenshot({path:"work/k2qa/controls.png",timeout:2500});
await p.evaluate(()=>{document.querySelector("#krefPanel").parentElement.style.width="342px"});
await p.locator("#krefPanel").locator("..").screenshot({path:"work/k2qa/narrow.png"});
assert(await p.locator("#krefPanel").evaluate(x=>x.scrollWidth<=x.clientWidth+1));
await mode.selectOption("redraw");
assert.equal(await p.evaluate(()=>refs.maxRefs()),1);
assert.equal(await p.locator("#denoiseBox").evaluate(e=>e.hidden),false);
await p.evaluate(()=>gen.applyParams({mode:"txt2img",model:"krea2_turbo_int8_convrot.safetensors",prompt:"test"}));
assert(await p.locator("#krefPanel").evaluate(e=>e.hidden));
console.log(errors);assert.deepEqual(errors,[]);
}finally{await b.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
