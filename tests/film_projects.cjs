// Run from repository root with PLAYWRIGHT_CORE and CHROME_PATH pointing at a local browser.
const { chromium } = require(process.env.PLAYWRIGHT_CORE || "playwright-core");
const assert = require("node:assert/strict");
const path = require("node:path");
(async () => {
  const browser = await chromium.launch({executablePath:process.env.CHROME_PATH});
  try {
    const context = await browser.newContext({viewport:{width:1366,height:768}});
    const origin = "http://127.0.0.1:18723";
    const root = path.resolve("ui");
    await context.route("**/*", route => {
      const url = new URL(route.request().url());
      if (url.origin !== origin) return route.abort();
      // Simulate the empty legacy response until the first project is saved.
      if (url.pathname==="/api/film/presets") return route.fulfill({json:[]});
      if (url.pathname==="/api/film/capabilities") return route.fulfill({json:{vram:[],choices:[]}});
      if (url.pathname.startsWith("/api/")) return route.fulfill({json:[]});
      const file = path.resolve(root, "." + url.pathname.replace(/^\/static\//,"/"));
      if (!file.startsWith(root + path.sep)) return route.abort();
      return route.fulfill({path:file}).catch(()=>route.abort());
    });
    const p=await context.newPage(), errors=[];
    p.setDefaultTimeout(5000);
    p.on("pageerror",e=>errors.push(e.message));
    const ready=()=>p.waitForSelector("body:not([inert]) #projectName");
    const openMenu=async()=>{
      if(!await p.locator('#fileMenu').isVisible())await p.click("#projects");
      await p.waitForSelector(".pm-item");
    };
    const titles=async()=>{await openMenu();return p.locator(".pm-info b").allTextContents()};
    const item=name=>p.locator(".pm-item").filter({has:p.getByText(name,{exact:true})});
    const action=async(name,op,answer)=>{
      await openMenu();
      const row=item(name);
      if(!await row.locator(".pm-actions").isVisible())await row.locator(".pm-more").click();
      const dialog=p.waitForEvent("dialog");
      const click=row.locator('[data-op="'+op+'"]').click();
      const d=await dialog;
      if(answer===false)await d.dismiss();else await d.accept(answer);
      await click;
      await p.waitForFunction(()=>!document.body.inert);
      return d.message();
    };
    await p.goto(origin+"/static/film.html");
    try {
      await ready();
      await p.locator('#recipe').evaluate(n=>n.open=true);
      for(const mode of ["hq","direct","lift"]){
        await p.selectOption('#samplePath',mode,{force:true});
        await p.waitForTimeout(180);
        assert.equal(await p.inputValue('#samplePath'),mode);
        await p.reload();await ready();
        assert.equal(await p.inputValue('#samplePath'),mode);
      }
      console.log("PASS route + reload");
      await action("第一部作品","rename","雲海");
      await p.waitForFunction(()=>document.querySelector("#projectName").textContent==="雲海");
      await action("雲海","copy","雲海副本");
      assert.deepEqual((await titles()).sort(),["雲海","雲海副本"]);
      assert.match(await action("雲海副本","delete",false),/雲海副本/);
      assert.equal((await titles()).length,2);
      await action("雲海","rename","夕陽");
      await item("夕陽").waitFor();
      assert.equal(await p.textContent("#projectName"),"雲海副本");
      await p.fill("#projectSearch","夕");
      assert.deepEqual(await titles(),["夕陽"]);
      await p.fill("#projectSearch","");
      await p.selectOption("#projectSort","title");
      await action("夕陽","copy","晨霧");
      await item("晨霧").waitFor();
      await action("晨霧","delete");
      await item("晨霧").waitFor({state:"detached"});
      assert.equal(await p.textContent("#projectName"),"雲海副本");
      await item("夕陽").locator(".pm-more").click();
      const download=p.waitForEvent("download");
      await item("夕陽").locator('[data-op="backup"]').click();
      assert.equal((await download).suggestedFilename(),"夕陽.pdFilm");
      await item("夕陽").locator(".pm-pick").click();
      await p.waitForFunction(()=>document.querySelector("#projectName").textContent==="夕陽");
      await action("夕陽","delete");
      await p.waitForFunction(()=>document.querySelector("#projectName").textContent==="雲海副本");
      await action("雲海副本","delete");
      await p.waitForFunction(()=>document.querySelector("#projectName").textContent==="未命名作品");
      await p.reload(); await ready();
      assert.deepEqual(await titles(),["未命名作品"]);
      const result=await p.evaluate(async()=>{
        const db=await import("./js/film/storage.js");
        const {create}=await import("./js/film/project.js");
        const base=create("A");
        base.shots[0].assets=[{id:"shared",length:120},{id:"only",length:120}];
        base.music={id:"music",length:120,volume:1,start:0,fade:0};
        const blob=new Blob(["demo"]);
        const rev=await db.write(base,0,new Map([["shared",blob],["only",blob],["music",blob]]));
        const other=structuredClone(base);
        other.id="copy";other.shots[0].assets.pop();
        await db.write(other,0,new Map());
        const rev2=await db.write(base,rev,new Map());
        const stale=await db.removeProject(base.id,rev).then(()=>false,()=>true);
        const before=!!await db.media("only");
        await db.removeProject(base.id,rev2);
        const kept=[!!await db.media("shared"),!!await db.media("music"),!!await db.media("only")];
        await db.removeProject(other.id,1);
        const dangling=await db.write(other,0,new Map()).then(()=>false,()=>true);
        return [stale,before,...kept,!!await db.media("shared"),!!await db.media("music"),dangling,(await db.projects()).length];
      });
      assert.deepEqual(result,[true,true,true,true,false,false,false,true,1]);
      const demo=await p.evaluate(async()=>{
        const db=await import("./js/film/storage.js"),{create}=await import("./js/film/project.js");
        const p=create("遺失素材");
        p.shots[0].asset="missing";
        p.shots[0].assets=[{id:"missing",length:120}];
        const rev=await db.write(p,0,new Map([["missing",new Blob(["invalid"])]]));
        return rev;
      });
      assert.equal(demo,1);
      await p.keyboard.press("Escape");
      await action("遺失素材","rename","離線片段");
      await item("離線片段").waitFor();
      await action("離線片段","delete");
      await item("離線片段").waitFor({state:"detached"});
      assert.equal(await p.textContent("#projectName"),"未命名作品");
      await p.keyboard.press("Escape");
      await p.evaluate(async()=>{
        const db=await import("./js/film/storage.js"),{create}=await import("./js/film/project.js");
        const c=document.createElement("canvas");c.width=256;c.height=144;
        const g=c.getContext("2d");
        for(const [i,name] of ["海岬來信","月台的燈光","日落歸航"].entries()){
          const stream=c.captureStream(0),rec=new MediaRecorder(stream),chunks=[];
          const finish=new Promise(resolve=>rec.onstop=()=>resolve(new Blob(chunks,{type:rec.mimeType})));
          rec.ondataavailable=e=>chunks.push(e.data);rec.start(100);
          // 等編碼器產出第一批畫格，避免忙碌時只錄到 WebM 標頭。
          const track=stream.getVideoTracks()[0];
          for(let n=0;n<90;n++){
            const sky=g.createLinearGradient(0,0,0,144);
            sky.addColorStop(0,["#255276","#191835","#8e3847"][i]);
            sky.addColorStop(.66,["#ffcf83","#9379b2","#ffad53"][i]);sky.addColorStop(1,"#324463");
            g.fillStyle=sky;g.fillRect(0,0,256,144);g.fillStyle="#ffecc9";g.beginPath();g.arc(90+i*26+n,68,20,0,7);g.fill();
            g.fillStyle="#1d283c";g.beginPath();g.moveTo(0,70);g.lineTo(70,98);g.lineTo(186,103);g.lineTo(256,73);g.lineTo(256,144);g.lineTo(0,144);g.fill();
            track.requestFrame();
            await new Promise(r=>setTimeout(r,55));
            if(n>=5 && chunks.some(x=>x.size>256)) break;
          }
          rec.stop();const blob=await finish;stream.getTracks().forEach(t=>t.stop());
          if(blob.size<=256)throw Error("沒有錄到測試畫格："+name);
          const p=create(name);p.shots[0].asset=p.id;p.shots[0].assets=[{id:p.id,length:120}];p.clips[0].out=72+i*24;
          await db.write(p,0,new Map([[p.id,blob]]));
        }
      });
      await openMenu();
      await p.selectOption("#projectSort","length");
      await p.waitForFunction(()=>document.querySelectorAll(".pm-cover img").length===3,null,{timeout:20000});
      assert.equal((await titles()).at(-1),"海岬來信");
      await item("月台的燈光").locator(".pm-more").click();
      for(const width of [1366,390]){
        await p.setViewportSize({width,height:768});
        await p.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));
        const box=await p.locator("#fileMenu").boundingBox();
        assert(box.x>=0 && box.x+box.width<=width+1,JSON.stringify(box));
        assert(await p.locator("#fileMenu").evaluate(e=>e.scrollWidth<=e.clientWidth+1));
        if(process.env.PD_UI_SHOTS)await p.locator("#fileMenu").screenshot({path:process.env.PD_UI_SHOTS+"/film-"+width+".png"});
      }
      assert.deepEqual(errors,[]);
      console.log("PASS rename, copy, cancel, delete, last project, reload, revision conflict, shared video/music, stale copy");
    }catch(e){console.error(errors,await p.locator("#notice").textContent(),await p.locator(".pm-cover").evaluateAll(ns=>ns.map(n=>[n.title,n.childElementCount,n.dataset.asset])));throw e}
  }finally{await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
