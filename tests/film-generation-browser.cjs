// Standalone Chrome test: route all browser traffic to fixtures, including generation and cancellation.
const {chromium} = require(process.env.PLAYWRIGHT_CORE || "playwright-core");
const path = require("node:path"), assert = require("node:assert/strict");
(async () => {
  const browser = await chromium.launch({executablePath: process.env.CHROME_PATH});
  try {
    const p = await browser.newPage({viewport:{width:1366,height:768}});
    p.setDefaultTimeout(3500);
    const errors = [], origin = "http://127.0.0.1:18723", root = path.resolve("ui");
    p.on("pageerror", e => errors.push(e.message));
    p.on("dialog", d => d.accept());
    let request, stopped;
    await p.routeWebSocket("**/ws", () => {});
    await p.route("**/*", r => {
      const u = new URL(r.request().url()), route = u.pathname;
      if(u.origin !== origin) return r.abort();
      if(route.startsWith("/api/")) {
        let json = route === "/api/jobs" ? {jobs:[]} : [];
        if(route === "/api/film/presets") json = {items:[]};
        if(route === "/api/h3/info") json = {local:{online:true,split_encode:true,models:["H3.safetensors"],h3_loras:["Motion.safetensors"]}};
        if(route === "/api/h3/media") {
          const name = r.request().postDataJSON().file_name;
          json = {kind:{"png":"image","mp4":"video","wav":"audio"}[name.split(".").pop()],name};
        }
        if(route === "/api/h3/generate") { request=r.request().postDataJSON(); json={task:"fixture"}; }
        if(route === "/api/h3/stop") stopped = r.request().postDataJSON();
        return r.fulfill({json});
      }
      if(route.startsWith("/input/")) return r.fulfill({contentType:"image/svg+xml",body:'<svg xmlns="http://www.w3.org/2000/svg" width="42" height="32"><circle cx="20" cy="16" r="12" fill="teal"/></svg>'});
      const file = path.resolve(root,"."+route.replace(/^\/static\//,"/"));
      return file.startsWith(root+path.sep) ? r.fulfill({path:file}).catch(()=>r.abort()) : r.abort();
    });
    await p.goto(origin+"/static/film.html");
    await p.waitForSelector("body.generating:not([inert])");
    for (const [width,height] of [[390,800],[1024,640],[1366,768],[1920,1080]]) {
      await p.setViewportSize({width,height});
      assert.deepEqual(await p.evaluate(()=>["genScroll","genCore","genDesk"].filter(id=>{
        const el=document.getElementById(id);return el.scrollWidth>el.clientWidth+1;
      })),[]);
      assert.ok(await p.locator("#shoot").evaluate(el=>el.getBoundingClientRect().bottom<=innerHeight));
      if(process.env.FILM_SCREEN) await p.screenshot({path:path.join(process.env.FILM_SCREEN,width+".png")});
    }
    await p.fill("#prompt","風吹過芒草，鏡頭向前。");
    await p.fill("#fixedSeed","314");
    await p.fill("#sampleSteps","7");
    await p.locator("#sampleSteps").blur();
    await p.selectOption("#h3Pick","H3.safetensors");
    await p.click('[data-page="loraBox"]');
    await p.selectOption("#loraPick","Motion.safetensors");
    await p.click("#loraAdd");
    await p.click('[data-page="genSettings"]');
    for(const [kind,ext] of [["image","png"],["video","mp4"],["audio","wav"]]){
      const lane = p.locator('[data-kind="'+kind+'"].gen-lane');
      const chooser=p.waitForEvent("filechooser");
      await lane.getByText("＋ 加入").click();
      await (await chooser).setFiles({name:"h3_ab."+ext,mimeType:kind+"/"+ext,buffer:Buffer.from("fixture")});
      await lane.locator(".gen-item").waitFor();
    }
    await p.click('[data-kind="image"] .gen-item');
    assert.ok(await p.isVisible("#h3Rows"));
    await p.click("#h3Board summary");
    await p.click('[data-kind="video"] .row:last-child button:last-child');
    assert.equal(await p.locator(".gen-item").count(),2);
    await p.click("#undo");
    assert.equal(await p.locator(".gen-item").count(),3);
    await p.selectOption("#engine","tela");
    assert.ok(!await p.isVisible("#genLanes") && await p.isVisible("#telaSecs"));
    await p.selectOption("#engine","comfy");
    for(const id of ["direct","edit","color","fx","mix","generateView","genPreview","generateView"]) {
      await p.click("#"+id);
      assert.equal(await p.isVisible("#genDesk"),id==="generateView");
      assert.equal(await p.inputValue("#prompt"),"風吹過芒草，鏡頭向前。");
    }
    await p.reload();
    await p.waitForSelector("body.generating:not([inert])");
    assert.equal(await p.locator(".gen-item").count(),3);
    await p.click("#dockRefs");
    await p.getByRole("button",{name:"<Video 1>", exact:true}).click();
    await p.locator("#prompt").blur();
    await p.click("#dockRefs");
    await p.getByText("管理參考圖",{exact:true}).click();
    assert.ok(await p.isVisible("#refSlots"));
    await p.click("#genRoles summary");
    await p.locator(".gen-lane[data-kind=image]").evaluate(el=>{
      const dataTransfer=new DataTransfer();
      dataTransfer.items.add(new File(["fixture"],"h3_ac.png",{type:"image/png"}));
      el.dispatchEvent(new DragEvent("drop",{dataTransfer,bubbles:true,cancelable:true}));
    });
    await p.waitForFunction(()=>document.querySelectorAll(".gen-item").length===4);
    await p.click("#undo");
    await p.click("#inspectRecipe");
    await p.locator("#flowNodes button").filter({hasText:"LoRA"}).click();
    assert.ok(await p.isVisible("#loraPick"));
    for(const width of [390,1152,1440]){
      await p.setViewportSize({width,height:870});
      const overflow = await p.evaluate(()=>[...document.querySelectorAll("#genDesk,#genOptions,#genScroll,.gen-lane,#genRack")].filter(el=>el.scrollWidth>el.clientWidth+1).map(el=>el.id||el.className));
      assert.deepEqual(overflow,[]);
      if(process.env.FILM_SCREEN) await p.screenshot({path:path.join(process.env.FILM_SCREEN,"filled-"+width+".png")});
    }
    await p.click("#shoot");
    await p.waitForSelector("#shoot:not([data-busy])");
    assert.ok(request, await p.innerText("#notice"));
    const q=request.params;
    assert.equal(request.where,"local");
    assert.ok(q.prompt.includes("<Video 1>"));
    assert.equal(q.steps,7); assert.equal(q.seed,314);
    assert.equal(q.model,"H3.safetensors");
    assert.equal(q.loras[0].name,"Motion.safetensors");
    assert.deepEqual(q.items.map(i=>i.kind+":"+i.use),["image:ref","video:ref","audio:ref"]);
    await p.click("#stopShoot");
    await p.waitForSelector("#stopShoot:not([data-busy])");
    assert.deepEqual(stopped,{task:"fixture"});
    assert.deepEqual(errors,[]);
    console.log("PASS: responsive generation, references, undo, engine, editor roundtrip, reload, local payload and stop");
  } finally { await browser.close(); }
})();
