// Isolated Playwright fixture. No live server or user data.
const {chromium}=require(process.env.PLAYWRIGHT_CORE||"playwright-core");
const assert=require("node:assert/strict");
const fs=require("node:fs"),path=require("node:path");
(async()=>{
 const b=await chromium.launch({executablePath:process.env.CHROME_PATH});
 try {
 const html=fs.readFileSync("ui/index.html","utf8");
 const dialog=html.match(/<dialog id="lgDialog"[\s\S]*?<\/dialog>/)[0];
 const head=html.match(/<link rel="stylesheet"[^>]+>/g).join("");
 const origin="http://127.0.0.1:19376";
 const data=[.65,.7,.45,1.4,.55,1.2].map((strength,i)=>({
   name:["S1_Dramatic Lighting Anima_V2","Anima_NIJI_SWEET_SPOT_v5","anima-base-1-light-concepts-v31","zodaplus_v2_anima_fp16","anima-highres-aesthetic-boost","anima_base_slider_step800"][i]+".safetensors",
   strength,enabled:i!==4,...(i===1?{strength_clip:0}:{})
 }));
 for(const width of [1280,390]){
 const p=await b.newPage({viewport:{width,height:800}});
 const errors=[];p.on("pageerror",e=>errors.push(e.message));p.setDefaultTimeout(3500);
 const old=structuredClone(data);old[0].strength=.5;old[4].enabled=true;
 let items=[{id:1,name:"too_high",kind:"set",data:{loras:data}},{id:2,name:"too_high",kind:"lora_group",family:"anima",data:{loras:old}}];
 let writes=0,fail=false;
 await p.route("**/*",r=>{
   const u=new URL(r.request().url());
   if(u.origin!==origin)return r.abort();
   if(u.pathname==="/")return r.fulfill({contentType:"text/html; charset=utf-8",body:'<!doctype html><html lang="zh-Hant" class="style-a" data-theme="'+(width===390?'dark':'light')+'">'+head+'<body><button id="lgAll">組合</button><button id="lgSave">存成組合</button><button id="lgUndo">復原</button><div id="lgQuick"></div><div id="toasts"></div>'+dialog+'</body></html>'});
   if(u.pathname.startsWith("/api/lib")){
     if(r.request().method()==="POST"){
       writes++;if(fail)return r.fulfill({status:403,json:{error:"no"}});
       const v=r.request().postDataJSON();assert.equal(v.id,2);
       items[1]=v;return r.fulfill({json:v})
     }
     if(r.request().method()==="DELETE"){items=items.filter(x=>x.id!==2);return r.fulfill({json:{}})}
     return r.fulfill({json:items});
   }
   return r.fulfill({path:path.resolve("ui","."+u.pathname.replace(/^\/static\//,"/"))}).catch(()=>r.abort());
 });
 await p.goto(origin);
 await p.evaluate(async rows=>{
  const {mountGroups}=await import("/static/js/loragroups.js");
  window.available=rows;window.swaps=0;
  const g=mountGroups({rows:()=>rows,available:()=>window.available,model:()=>"demo",family:()=>"anima",mismatch:l=>window.incompatible&&l.name===rows[1].name,replace:next=>{rows=next;window.swaps++;g.update()}});
  g.receive(await (await fetch("/api/lib")).json());
 },data);
 await p.click("#lgSave");await p.fill("#lgInput","too_high");
 assert.equal(await p.locator("#lgList .lg-line").count(),7);
 assert.match(await p.innerText("#lgWarning"),/0.5 → 0.65/);
 assert.match(await p.innerText("#lgWarning"),/改為停用/);
 assert.equal(await p.locator(".lg-line").nth(2).locator("span").nth(1).textContent(),"0");
 assert(await p.locator('#lgDialog').evaluate(d=>d.scrollWidth<=d.clientWidth+1));
 if(process.env.PD_UI_SHOTS)await p.locator("#lgDialog").screenshot({path:process.env.PD_UI_SHOTS+"/lora-"+width+".png"});
 p.once("dialog",d=>d.dismiss());await p.click("#lgConfirm");await p.waitForFunction(()=>document.getElementById('lgDialog').getAttribute('aria-busy')==='false');
 assert.equal(writes,0);
 items[1].updated=22;
 await p.click("#lgConfirm");await p.waitForFunction(()=>document.querySelector("#lgError").textContent.includes("其他地方"));
 assert.equal(writes,0);fail=true;p.once("dialog",d=>d.accept());await p.click("#lgConfirm");
 await p.waitForFunction(()=>document.getElementById("lgError").textContent.includes("授權"));
 assert.equal(writes,1);assert.equal(await p.inputValue("#lgInput"),"too_high");
 fail=false;p.once("dialog",d=>d.accept());await p.click("#lgConfirm");await p.waitForSelector("#lgDialog",{state:"hidden"});
 assert.equal(items[0].kind,"set");assert.equal(items[1].data.loras[0].strength,.65);
 await p.evaluate(()=>{window.available=window.available.slice(1);window.incompatible=true});
 await p.click("#lgAll");await p.waitForSelector(".lg-entry .lg-actions");
 assert.equal(await p.locator(".lg-line.lg-bad").count(),2);
 assert(await p.locator(".lg-entry .go").first().isDisabled());
 assert.equal(await p.evaluate(()=>window.swaps),0);
 await p.fill("#lgInput","nothing-found");assert.match(await p.innerText("#lgList"),/沒有相符/);
 await p.click("#lgClose");await p.evaluate(rows=>{window.available=rows;window.incompatible=false},data);
 await p.click("#lgAll");await p.locator(".lg-entry .go").first().click();
 assert.equal(await p.evaluate(()=>window.swaps),1);
 await p.click("#lgUndo");assert.equal(await p.evaluate(()=>window.swaps),2);
 await p.click("#lgAll");p.once("dialog",d=>d.accept());await p.getByRole("button",{name:"刪除",exact:true}).click();
 await p.waitForFunction(()=>!document.querySelector("#lgQuick button"));
 assert.equal(items.length,1);assert.deepEqual(errors,[]);
 await p.close();console.log(width,"PASS");
 }
 }finally{await b.close()}
})().catch(e=>{console.error(e);process.exitCode=1})
