import { openEdge } from "./cdp.mjs";
import { spawn, execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { writeFileSync, mkdirSync, mkdtempSync } from "node:fs";
import net from "node:net";
mkdirSync("work", { recursive: true });
const base = mkdtempSync(resolve("work/film-")),
  root = base + "/site";
console.log("隔離測試目錄", base);
const ffmpeg = (...args) => execFileSync("ffmpeg", ["-v", "error", ...args], { cwd: base, windowsHide: true });
ffmpeg(
  "-f",
  "lavfi",
  "-i",
  "testsrc2=s=320x180:r=24:d=6",
  "-f",
  "lavfi",
  "-i",
  "sine=frequency=440:sample_rate=48000:duration=6",
  "-c:v",
  "libx264",
  "-threads",
  "2",
  "-c:a",
  "aac",
  "moving.mp4",
);
ffmpeg("-f", "lavfi", "-i", "sine=frequency=1200:sample_rate=48000:duration=4", "music.wav");
for (const sub of ["data", "fake/custom_nodes", "fake/models", "fake/input"])
  mkdirSync(root + "/" + sub, { recursive: true });
const server = net.createServer();
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const port = server.address().port;
await new Promise((r) => server.close(r));
process.env.TEMP = process.env.TMP = base;
const child = spawn("src-tauri/target/debug/anima-server.exe", [], {
  windowsHide: true,
  env: {
    ...process.env,
    ANIMA_PORT: "" + port,
    ANIMA_ROOT: root,
    COMFY_ROOT: root + "/fake",
    COMFY_URL: "http://127.0.0.1:1",
    ANIMA_WEB: resolve("ui"),
    ANIMA_RES: resolve("resources"),
  },
});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let e;
try {
  e = await openEdge({ port: 0, width: 1366, height: 768 });
  const ev = e.evaluate;
  e.on("Runtime.exceptionThrown", (x) => console.log(x.exceptionDetails.exception?.description?.slice(0, 240)));
  await e.navigate("http://127.0.0.1:" + port + "/#director");
  await sleep(500);
  const embedded = await ev("document.querySelector('#filmWorkspace')?.src");
  if (!/^[/]static-[a-f0-9]+[/]film[.]html$/.test(new URL(embedded).pathname) || await ev("!!document.querySelector('#h3Work,#hcHost,#dirProj,#stFrame')"))
    throw Error("導演首頁未切換至新版");
  const entry = await ev("document.querySelector('a[href*=film]')?.href");
  if (!entry || embedded !== entry || new URL(entry).origin !== "http://127.0.0.1:" + port) throw Error("找不到測試站入口");
  await e.navigate(entry);
  const run = async (s) =>
    ev(
      "(()=>{const $=id=>document.getElementById(id),click=id=>$(id).click(),set=(id,x)=>{$(id).value=x;$(id).dispatchEvent(new Event('change'))};" +
        s +
        "})()",
    );
  const waitFor = async (s) => {
    for (let i = 0; i < 240; i++) {
      if (await run("return " + s)) return;
      await sleep(100);
    }
    throw Error(s + " " + (await run("return $('notice').innerText")));
  };
  await waitFor("!document.body.inert");
  await run("window.confirm=()=>true;click('story');$('storyText').value='海岸\\n列車';click('accept')");
  await waitFor("$('strip').children.length===2&&!document.body.inert");
  await run("click('chain')");
  await waitFor("$('notice').textContent.includes('已另存')");
  console.log(
    "chain",
    await ev(
      "(async()=>{const xs=(await(await fetch('/api/h3/chains')).json()).chains;return Promise.all(xs.map(async x=>(await(await fetch('/api/h3/chain/'+x.id)).json()).segments.map(s=>s.text)))})()",
    ),
  );
  await run("click('legacy')");
  await waitFor("$('dialog').open");
  await run("$('choices').value=[...$('choices').options].find(o=>o.value.startsWith('h')).value;click('accept')");
  await waitFor("!document.body.inert&&$('projectName').textContent.includes('拍攝稿')");
  await run("window.prompt=()=> '試片';click('new')");
  await waitFor("$('projectName').textContent==='試片'");
  const { root: dom } = await e.send("DOM.getDocument");
  const { nodeId } = await e.send("DOM.querySelector", { nodeId: dom.nodeId, selector: "#file" });
  const send = () => e.send("DOM.setFileInputFiles", { nodeId, files: [base + "/moving.mp4"] });
  await send();
  await waitFor("!$('movie').hidden&&$('movie').readyState>=2");
  await run(
    "click('edit');set('start',8);set('end',56);$('seek').value=24;$('seek').dispatchEvent(new Event('input'));click('split');set('caption','跨海列車');click('mix');set('volume',45);click('undo');click('redo')",
  );
  await waitFor("$('strip').children.length===2&&$('notice').textContent.startsWith('已存')");
  await run("click('direct');$('continuity').open=true;click('inspectJoin')");
  await waitFor("$('joinDialog').open&&$('joinGrid').children.length===6");
  await run("click('joinLoop')");
  await waitFor("!$('joinPanel').hidden&&$('joinPlay').textContent==='暫停'");
  await run("click('joinCut')");
  await waitFor("$('joinNow').textContent.includes('第 33 幀')&&$('joinScrub').value==='12'");
  await run("click('joinBack')");
  await waitFor("$('joinNow').textContent.includes('前段 · 第 32 幀')");
  await run("click('joinLoop')");
  await waitFor("$('joinPanel').hidden&&!$('joinGrid').hidden");
  await run("click('joinLoop');click('joinCut')");
  await waitFor("!$('joinPanel').hidden&&$('joinGrid').hidden&&$('joinNow').textContent.includes('接點')");
  await run("click('joinNext');set('joinRate','0.5');click('joinPlay');$('joinDialog').close()");
  await waitFor("$('joinPanel').hidden&&!$('joinLoop').hidden");
  await run("click('scanMotion')");
  await waitFor("$('tailDialog').open&&$('tailGrid').children.length===12&&$('tailGrid').textContent.includes('變化')&&!$('tailGrid').querySelector('.hot')");
  await run("$('tailDialog').close();click('scanTail')");
  await waitFor("$('tailDialog').open&&$('tailGrid').children.length===7");
  await run("$('tailDialog').close();$('refSlots').lastChild.querySelector('button[aria-label]').click()");
  await waitFor("$('refCount').textContent==='1 張'&&$('refSlots').querySelector('img')?.naturalWidth>0");
  await run("$('refSlots').lastChild.querySelector('input').click()");
  await waitFor("$('refCount').textContent==='關閉'");
  await run("click('portraits')");
  await waitFor("$('portraitDialog').open&&$('portraitGrid').children.length===6");
  await run("set('portraitSize',50);click('portraitAlign');$('portraitGrid').lastChild.querySelector('button').click();click('portraitCrop');click('portraitApply')");
  await waitFor("!$('portraitDialog').open&&$('refCount').textContent==='1 張'&&$('refSlots').firstChild.querySelector('img')?.naturalWidth>0");
  if (!await run("const img=$('refSlots').firstChild.querySelector('img');return img.naturalWidth===90&&img.naturalHeight===90"))
    throw Error("人物裁圖未使用原始畫面尺寸");
  await run("click('portraits')");
  await waitFor("$('portraitDialog').open&&$('portraitGrid').children.length===7");
  await run("click('portraitClose');click('undo')");
  await waitFor("$('refCount').textContent==='關閉'");
  await run("click('edit');set('zoomOut',125);set('sharpen',25);set('fade',6);click('mix')");
  const audioNode = await e.send("DOM.querySelector", { nodeId: dom.nodeId, selector: "#musicFile" });
  await e.send("DOM.setFileInputFiles", { nodeId: audioNode.nodeId, files: [base + "/music.wav"] });
  await waitFor("!$('musicTrack').hidden&&$('notice').textContent.startsWith('已存')");

  await e.navigate("http://127.0.0.1:" + port + "/static/film.html?reload");
  await waitFor("!document.body.inert&&$('movie').readyState>=2");
  await run("$('strip').lastChild.click();click('edit')");
  await waitFor(
    "$('sharpen').value==='25'&&$('caption').value==='跨海列車'&&$('start').value==='32'&&$('end').value==='56'&&$('movie').volume===.45",
  );
  for (const [w, h] of [
    [800, 720],
    [1024, 768],
    [1920, 1080],
    [1366, 768],
  ]) {
    await e.setViewport(w, h);
    await sleep(130);
    console.log(
      w,
      await run(
        "return [document.documentElement.scrollWidth,$('movie').clientWidth,$('strip').getBoundingClientRect().bottom]",
      ),
    );
  }
  await e.screenshot(base + "/live.png");
  await e.send("Runtime.evaluate", { expression: "document.getElementById('export').click()", userGesture: true });
  await waitFor("$('notice').querySelector('a')");
  const data = await ev(
    "(async()=>{const b=await(await fetch(document.querySelector('#notice a').href)).blob();return new Promise(r=>{const f=new FileReader();f.onload=()=>r(f.result.split(',')[1]);f.readAsDataURL(b)})})()",
  );
  writeFileSync(base + "/out.webm", Buffer.from(data, "base64"));
  await run(
    "click('layerNew');$('layerRows').querySelector('button').click();const form=$('layerForm');form.elements.start.value=8;form.elements.frames.value=32;form.elements.opacity.value=80;form.requestSubmit()",
  );
  await waitFor("$('layerRows').children.length===1&&$('notice').textContent.startsWith('已存')");
  await run("set('quality','720');click('mp4')");
  await waitFor("$('notice').querySelector('a')?.download.endsWith('.mp4')");
  const encoded = await ev(
    "(async()=>{const b=await(await fetch(document.querySelector('#notice a').href)).blob();return new Promise(r=>{const f=new FileReader();f.onload=()=>r(f.result.split(',')[1]);f.readAsDataURL(b)})})()",
  );
  writeFileSync(base + "/out.mp4", Buffer.from(encoded, "base64"));
  const meta = JSON.parse(
    execFileSync("ffprobe", ["-v", "error", "-show_streams", "-of", "json", base + "/out.mp4"]),
  );
  const video = meta.streams.find((s) => s.codec_type === "video"),
    audio = meta.streams.find((s) => s.codec_type === "audio");
  if (
    +video.nb_frames !== 48 ||
    video.width !== 1280 ||
    audio.sample_rate !== "48000" ||
    Math.abs(+audio.duration - 2) > 0.001
  )
    throw Error(JSON.stringify(meta));
  console.log("MP4", video.nb_frames, audio.duration);
  await run("$('seek').value=14;$('seek').dispatchEvent(new Event('input'))");
  await sleep(300);
  await e.screenshot(base + "/layers.png");

  await run("window.confirm=()=>true;window.prompt=()=> '越過橋梁';$('strip').firstChild.click();click('bridge')");
  await waitFor("!document.body.inert&&$('frames').querySelectorAll('img').length===2");
  await run("click('single')");
  await waitFor("$('notice').textContent.includes('已另存')");
  console.log(
    "bridge",
    await ev(
      "(async()=>{const xs=(await(await fetch('/api/h3/chains')).json()).chains;for(const x of xs){const c=await(await fetch('/api/h3/chain/'+x.id)).json();if(c.segments[0].text==='越過橋梁'&&c.first&&c.segments[0].last&&c.first!==c.segments[0].last)return [c.first,c.segments[0].last]}throw Error('missing frames')})()",
    ),
  );
  await e.screenshot(base + "/bridge.png");
  await run(
    "HTMLAnchorElement.prototype.click=async function(){window.savedFilm=await(await fetch(this.href)).blob()};click('projects')",
  );
  await waitFor("document.querySelector('.pm-item:has([aria-current=true]) [data-op=backup]')");
  await run("document.querySelector('.pm-item:has([aria-current=true]) [data-op=backup]').click()");
  await waitFor("window.savedFilm?.size>0");
  await run("if($('fileMenu').matches(':popover-open'))$('fileMenu').hidePopover()");
  await run("click('undo');click('undo')");
  await waitFor("$('strip').children.length===2&&$('notice').textContent.startsWith('已存')");
  console.log(
    "conflict",
    await ev(
      "(async()=>{const db=await import('/static/js/film/storage.js'),r=(await db.projects()).find(x=>x.project.title==='試片');try{await db.write(r.project,r.revision-1,new Map());throw Error('unexpected write')}catch(e){if(!e.message.includes('另一頁'))throw e;return e.message}})()",
    ),
  );

  ffmpeg("-i", "out.webm", "-fps_mode", "passthrough", "-enc_time_base:v", "1:1000", "-f", "null", "-");
  await run("click('repair')");
  await waitFor("!$('returnRepair').hidden&&$('notice').textContent.includes('已送往拆幀台')");
  const built = await ev(`(async()=>{
    const db=await import('/static/js/film/storage.js')
    const r=(await db.projects()).find(x=>x.project.title==='試片')
    const session=r.project.clips[0].repair.session
    const result=await fetch('/api/studio/frames/'+session+'/build',{method:'POST',headers:{'Content-Type':'application/json'},body:'{}'})
    const data=await result.json()
    if(!result.ok)throw Error(data.error)
    return data.image.id
  })()`);
  await run("click('returnRepair')");
  await waitFor(
    "$('returnRepair').hidden&&$('name').textContent.includes('修幀')&&$('notice').textContent.startsWith('已存')",
  );
  console.log("CPU 拆幀接回", built);
  await run("click('undo');click('undo')");
  await waitFor("$('strip').children.length===2&&$('notice').textContent.startsWith('已存')");

  await run(
    "click('direct');$('prompt').focus();$('prompt').value='修改後的運鏡';$('prompt').dispatchEvent(new Event('input'))",
  );
  await waitFor("$('notice').textContent.startsWith('已存')&&$('prompt').value==='修改後的運鏡'");
  await sleep(800);
  const saved = await ev(
    "(async()=>{const db=await import('/static/js/film/storage.js');return (await db.projects()).find(x=>x.project.title==='試片').project.shots[0].prompt})()",
  );
  if (saved !== "修改後的運鏡") throw Error("提示詞未存");
  await run(
    "const dt=new DataTransfer();dt.items.add(new File([window.savedFilm],'sample.pdFilm'));$('bundle').files=dt.files;$('bundle').dispatchEvent(new Event('change'))",
  );
  await waitFor(
    "!document.body.inert&&$('projectName').textContent.includes('還原')&&$('movie').readyState>=2&&!$('musicTrack').hidden&&$('strip').children.length===3",
  );
  await run("$('strip').children[1].click()");
  await waitFor(
    "$('frames').querySelectorAll('img').length===2&&[...$('frames').querySelectorAll('img')].every(i=>i.naturalWidth>0)",
  );
  console.log("備份含影片配樂及參考圖，還原通過", await run("return savedFilm.size"));
  await run(`window.originalFetch=window.fetch
    window.fetch=async(path,options)=>{
      const reply=o=>new Response(JSON.stringify(o),{headers:{"Content-Type":"application/json"}})
      if(path==="/api/director/project/new")return reply({id:"mock1",title:"預覽測試"})
      if(path==="/api/director/project"||path==="/api/director/write")return reply({ok:true})
      if(path==="/api/director/project/mock1")return reply({title:"預覽測試",segments:[{video:"海浪",seconds:5},{video:"遠景",seconds:5}]})
      return window.originalFetch(path,options)
    }
    click("story");$("storyText").value="海浪。遠景。";click("ai")`);
  await waitFor("$('aiStatus').querySelector('button')");
  await run("$('aiStatus').querySelector('button').click()");
  await waitFor("$('reviewStory').open&&$('storyShots').children.length===2");
  await run("click('useStory')");
  await waitFor("!document.body.inert&&$('prompt').value==='海浪'&&$('strip').children.length===2");
  await run("window.fetch=window.originalFetch");
  console.log("模擬 AI 拆鏡、預覽及建立副本通過");

  console.log("PASS", data.length);
} finally {
  child.kill();
  await e?.close();
}
