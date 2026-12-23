const {chromium}=require(process.env.FUSE_PLAYWRIGHT||"playwright-core"), assert=require("node:assert/strict");
(async()=>{
 const b=await chromium.launch({executablePath:process.env.FUSE_CHROME||"C:/Program Files/Google/Chrome/Application/chrome.exe"});
 try{
 const p=await b.newPage();p.setDefaultTimeout(12000);
 const errors=[], fetched=[], families=[];
 p.on("pageerror",e=>errors.push(e.message));
 p.on("dialog",d=>d.accept());
 let missing=true,posts=0,slow=false;
 const rel="text_encoders/qwen_3_06b_base.safetensors";
 const targets=[rel,'vae/qwen_image_vae.safetensors','loras/snapref_v3_fp8.safetensors','model_patches/anima-lllite-pose-1.safetensors'];
 const manifest=JSON.parse(require("node:fs").readFileSync("resources/share/models_full.json","utf8"));
 const missingFiles=targets.map(rel=>({rel,status:"missing",size:manifest.find(x=>x.path===rel).size}));
 await p.route("**/*",async r=>{
 const req=r.request(),path=new URL(req.url()).pathname;
 if(req.method()==="GET"&&path!=="/api/models/downloads")return r.continue();
 if(path==="/api/models/dependencies"){
 const q=req.postDataJSON();families.push(q.family);
 if(slow&&q.family==="anima") await new Promise(res=>setTimeout(res,1700));
 return r.fulfill({json:{issues:missing&&q.family==="anima"?missingFiles:[]}});
 }
 if(path==="/api/models/fetch_listed"){fetched.push(req.postDataJSON().rel);return r.fulfill({json:{id:8123}})}
 if(path==="/api/models/downloads"){if(fetched.length>=targets.length)missing=false;return r.fulfill({json:{downloads:[{id:8123,status:"done"}]}})}
 if(path==="/api/generate")posts++;
 return r.fulfill({json:{}});
 });
 await p.goto("http://127.0.0.1:8197/#gen",{waitUntil:"domcontentloaded"});
 await p.waitForFunction(()=>[...document.querySelectorAll("#model option")].some(a=>a.value.startsWith("anima-turbo")));
 const model=await p.locator("#model option").evaluateAll(opts=>opts.find(x=>x.value.startsWith("anima-turbo")).value);
 await p.selectOption("#model",model);
 await p.locator("#basicRepair").waitFor();
 await p.fill("#prompt","test");
 await p.click("#genBtn");
 await p.waitForTimeout(600);assert.equal(posts,0);
 await p.click("#basicRepair");
 await p.locator("#basicMissing").waitFor({state:"hidden"});
 assert.deepEqual(fetched,targets);assert.equal(posts,0);
 await p.selectOption("#model","qwen_image_2.1_turbo_int8_convrot.safetensors");await p.waitForTimeout(1400);
 assert(families.includes("qwen21"));
 missing=true;slow=true;
 const sent=p.waitForRequest(r=>r.url().endsWith("/api/models/dependencies")&&r.postDataJSON()?.family==="anima");
 await p.selectOption("#model",model);await sent;
 await p.selectOption("#model","qwen_image_2.1_turbo_int8_convrot.safetensors");
 await p.waitForTimeout(2100);
 assert(await p.locator("#basicMissing").isHidden());
 assert.deepEqual(errors,[]);
 console.log("PASS",families,fetched,"generation POST",posts)
 }finally{await b.close()}
})()