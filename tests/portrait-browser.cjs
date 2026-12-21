const {chromium}=require(process.env.FUSE_PLAYWRIGHT||"playwright-core"),fs=require("node:fs"),path=require("node:path"),assert=require("node:assert/strict");
(async()=>{
const b=await chromium.launch({executablePath:process.env.FUSE_CHROME});
try{
const p=await b.newPage({viewport:{width:1320,height:900}});p.setDefaultTimeout(5000);
const errors=[];let sent;
p.on("pageerror",e=>errors.push(e.message));
await p.route("**/*",async r=>{
 const url=new URL(r.request().url()),s=url.pathname;
 if(url.origin!=="http://127.0.0.1:8291")return r.abort();
 if(s==="/")return r.fulfill({contentType:"text/html",body:fs.readFileSync("ui/index.html","utf8").replace('<script type="module" src="/static/js/main.js"></script>',"")});
 if(s.startsWith("/static/")){
  if(process.env.KREA_LIVE==="1")return r.continue();
  const file=path.resolve("ui",s.slice(8));if(file.startsWith(path.resolve("ui")+path.sep)&&fs.existsSync(file))return r.fulfill({path:file});return r.abort();
 }
 if(s.startsWith("/input/")&&["genface.png","background.png","outfit.png","side.png"].includes(s.slice(7)))return r.fulfill({path:"work/portrait/input/"+s.slice(7)});
 if(s.startsWith("/input/pd-result-")){
  const seed=s.endsWith("-764.json")?764:765;
  const file=fs.readdirSync("work/portrait/input").find(x=>x.endsWith("-"+seed+".json"));
  return r.fulfill({response:await r.fetch({url:"http://127.0.0.1:8291/input/"+file})});
 }
 if(s==="/api/export"||s.startsWith("/thumb/")||s.startsWith("/img/"))return r.continue();
 if(s.startsWith("/api/image/workflows")||s.startsWith("/api/assets/")||s.startsWith("/api/lib")||s.startsWith("/input/pd-result"))return r.continue();
 if(s==="/api/generate"){
   sent=r.request().postDataJSON();
   return r.fulfill({json:{jobs:[{job:"mock1",seed:764},{job:"mock2",seed:765}]}});
 }
 return r.fulfill({json:s.startsWith("/api/lib")?[]:{}});
});
await p.goto("http://127.0.0.1:8291/");
await p.evaluate(async()=>{
 const {app}=await import("/static/js/state.js");const model="krea2_turbo_int8_convrot.safetensors";
 app.page="gen";app.state={online:true,settings:{},models:{family_names:{krea2:"Krea 2"},unets:[model],unet_family:{[model]:"krea2"},clips:["qwen3vl_4b_int8_convrot.safetensors"],vaes:["qwen_image_vae.safetensors"],loras:[],samplers:["euler"],schedulers:["simple"]}};
 window.gen=await import("/static/js/gen.js");window.refs=await import("/static/js/refs.js");
 gen.init();gen.onState(app.state);gen.applyParams({mode:"img2img",model,prompt:"A portrait in a yellow raincoat",steps:8,cfg:1,sampler:"euler",scheduler:"simple",width:640,height:640});
});
const mode=p.locator('#krefPanel select').first();
await mode.selectOption("angles");
await p.evaluate(()=>refs.set(["genface.png","side.png"].map(name=>({name,width:640,height:640}))));
await p.evaluate(()=>{const a=document.querySelector("#krefPanel").parentElement;document.body.append(a);document.documentElement.classList.add("style-a");document.documentElement.dataset.theme="dark";a.style="display:block;width:350px;max-height:none;position:absolute;top:5px;left:8px;background:#302d28;z-index:99999;padding:10px";});
const press=t=>p.getByRole("button",{name:t,exact:true}).first().click();
await press("角色記憶");
const name="QA"+Date.now();
await p.fill('input[placeholder="新角色名稱"]',name);await press("另存角色");
await p.locator("dialog[open]").getByText(name,{exact:false}).first().waitFor();
await p.fill('dialog[open] input[type="search"]',name);await press("載入");
await p.waitForFunction(()=>refs.get()[0].name.startsWith("aw_asset_"));
assert.equal(await p.evaluate(()=>refs.get().length),2);
await p.evaluate(()=>refs.set(["genface.png","side.png"].map(name=>({name,width:640,height:640}))));
for(const label of ["自動框臉","成品評分"])await p.locator("#krefPanel label").filter({hasText:label}).first().click();
await p.locator("#krefPanel summary").filter({hasText:"人物進階設定"}).click();
await p.selectOption('[aria-label="分段強度"]',"balanced");
await p.evaluate(()=>document.querySelector("#genBtn").click());
for(let i=0;i<80&&!sent;i++)await p.waitForTimeout(100);
console.log(sent?.params?.model,errors,await p.locator("#toasts").innerText());
assert(sent?.params.model.includes("pd3111"));
assert.equal(sent.params.wf_overrides["43.profile"],"balanced");
assert.equal(sent.params.node,"main");
await p.evaluate(()=>{
   gen.onImage("mock1",{id:2,width:640,height:640,filename:"a.png",seed:764});
   gen.onImage("mock2",{id:3,width:640,height:640,filename:"b.png",seed:765});
 });
 await p.waitForFunction(()=>document.querySelector("#krefPanel").innerText.includes("★"));
 console.log((await p.locator("#krefPanel").innerText()).slice(-210));
 const zip=p.waitForEvent("download");
await press("下載本批 ZIP");
const file=await zip;await file.saveAs("work/portrait/export.zip");
assert.deepEqual(errors,[]);
await p.locator("#refBox").screenshot({path:"work/portrait/ui.png"});
console.log("OK");
}finally{await b.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
