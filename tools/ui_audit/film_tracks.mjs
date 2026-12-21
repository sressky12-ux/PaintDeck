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
const launch = () => spawn("src-tauri/target/debug/anima-server.exe", [], {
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
let child=launch();
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let e;
try {
  e = await openEdge({ port: 0, width: 1500, height: 960 });
  const ev = e.evaluate;
  e.on("Runtime.exceptionThrown", (x) => console.log(x.exceptionDetails.exception?.description?.slice(0, 240)));
  await e.navigate("http://127.0.0.1:" + port + "/#director");
  await sleep(500);
  const embedded = await ev("document.querySelector('#filmWorkspace')?.src");
  if (
    !/^[/]static-[a-f0-9]+[/]film[.]html$/.test(new URL(embedded).pathname) ||
    (await ev("!!document.querySelector('#h3Work,#hcHost,#dirProj,#stFrame')"))
  )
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
    for (let i = 0; i < 600; i++) {
      if (await run("return " + s)) return;
      await sleep(100);
    }
    throw Error(s + " " + (await run("return $('notice').innerText")));
  };
  await waitFor("!document.body.inert");
  const [a, b, c] = process.argv.slice(2).filter((x) => x !== "--preview");
  const upload = async (selector, path) => {
    const { root } = await e.send("DOM.getDocument");
    const { nodeId } = await e.send("DOM.querySelector", { nodeId: root.nodeId, selector });
    await e.send("DOM.setFileInputFiles", { nodeId, files: [resolve(path)] });
  };
  async function blob(url) {
    const size = await ev(
      "(async()=>{window.data=new Uint8Array(await(await fetch(" + url + ")).arrayBuffer());return data.length})()",
    );
    const parts = [];
    for (let j = 0; j < size; j += 180000)
      parts.push(
        Buffer.from(
          await ev("btoa(data.slice(" + j + "," + (j + 180000) + ").reduce((s,b)=>s+String.fromCharCode(b),''))"),
          "base64",
        ),
      );
    return Buffer.concat(parts);
  }
  const check = async (condition) => {
    if (!(await run("return " + condition)))
      throw Error(condition + " / " + (await run("return $('notice').textContent+' '+$('clipError').textContent")));
  };
  const seek = (n) => run("$('seek').value=" + n + ";$('seek').dispatchEvent(new Event('input'))");
  await run("window.confirm=()=>true;window.prompt=()=> '潮風 · 月台與列車';click('new')");
  await waitFor("$('projectName').textContent.includes('潮風')");
  if (!a) {
    ffmpeg(
      "-f",
      "lavfi",
      "-i",
      "color=black:s=320x180:r=24:d=3",
      "-f",
      "lavfi",
      "-i",
      "color=white:s=320x180:r=24:d=3",
      "-f",
      "lavfi",
      "-i",
      "sine=frequency=440:sample_rate=48000:duration=6",
      "-filter_complex",
      "[0:v][1:v]concat=n=2:v=1:a=0[v]",
      "-map",
      "[v]",
      "-map",
      "2:a",
      "-c:v",
      "libx264",
      "-c:a",
      "aac",
      "cut.mp4",
    );
  }
  if (!a) {
    const fixture = (path) =>
      execFileSync("ffmpeg", [
        "-v",
        "error",
        "-i",
        base + "/" + path,
        "-frames:v",
        "124",
        "-c:v",
        "libx264",
        "-an",
        "-movflags",
        "frag_keyframe+empty_moov",
        "-f",
        "mp4",
        "pipe:1",
      ]).toString("base64");
    await run(`window.raw=window.fetch;window.seeds=[];const samples=${JSON.stringify([fixture("cut.mp4"), fixture("moving.mp4")])};
      window.fetch=async(path,opt={})=>{
        if(path==="/api/film/tela"&&opt.method==="POST"){seeds.push(JSON.parse(opt.body).seed);return Response.json({ok:true})}
        if(path==="/api/film/tela")return Response.json({available:true,model:"fixture"});
        if(String(path).startsWith("/api/film/tela/"))return new Response(Uint8Array.from(atob(samples[seeds.length-1]),v=>v.charCodeAt(0)),{headers:{"content-type":"video/mp4"}});
        return raw(path,opt)
      };
      set('engine','tela');set('prompt','海風');set('retryLimit',2);click('shoot')`);
    await waitFor("!$('shoot').dataset.busy");
    await check("seeds.length===2&&$('versions').options.length===2&&$('retryLimit').value==='0'");
    console.log("MOCK RETAKES", await run("return seeds"));
    await run("window.fetch=raw;window.prompt=()=> '實剪';click('new')");
    await waitFor("$('projectName').textContent==='實剪'");
  }
  await upload("#file", a || base + "/cut.mp4");
  await waitFor("!$('movie').hidden&&$('movie').readyState>=2");
  await run("click('shotPlan')");
  await waitFor("$('runRows').children.length===1");
  console.time("scan");
  await run("click('runClose');click('sceneCut')");
  await waitFor("$('sceneStatus').textContent.includes('候選')");
  console.timeEnd("scan");
  console.log("SCAN", await run("return $('sceneStatus').textContent"));
  if (a) await run("click('sceneClose')");
  else {
    await waitFor("!$('sceneApply').disabled");
    await check("$('sceneList').querySelector('input').value==='72'");
    await run("click('sceneApply')");
    await check("$('strip').children.length===2");
    await run("click('undo')");
  }
  await run("set('saturation',90);click('multi');click('detach')");
  await check("$('trackOverlay').querySelector('audio')&&$('movie').volume===0");
  await run("click('undo')");
  await check("$('movie').volume===1");
  await run("click('redo');click('newVideo')");
  await upload("#trackFile", b || base + "/moving.mp4");
  await waitFor("$('trackOverlay').querySelector('video')?.readyState>=2");
  await run(`click('inspect');const f=$('clipForm').elements;
    f.rate.value=1.5;f.rate.onchange();f.volume.value=0;f.width.value=35;f.x.value=4;f.y.value=5;click('keyAdd');
    set('keyAt',60);f.x.value=16;click('keyAdd');$('clipForm').requestSubmit()`);
  await check("!$('trackInspector').open");
  await seek(30);
  await check("Math.abs(parseFloat($('trackOverlay').querySelector('video').style.left)-10)<.1");
  await run("click('cutTrack')");
  await check("$('trackView').querySelectorAll('[data-clip-id]').length===3");
  await run("click('undo');click('magnet')");
  async function drag(selector, dx) {
    const [x, y] = await ev(
      "(()=>{let el=document.querySelector(" +
        JSON.stringify(selector) +
        ");el.scrollIntoView({block:'nearest'});let r=el.getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]})()",
    );
    for (const [type, d] of [
      ["mousePressed", 0],
      ["mouseMoved", dx],
      ["mouseReleased", dx],
    ])
      await e.send("Input.dispatchMouseEvent", {
        type,
        x: x + d,
        y,
        button: "left",
        buttons: type === "mouseReleased" ? 0 : 1,
        clickCount: 1,
      });
  }
  await drag(".tv-clip-video", 33);
  await check("Math.abs(parseFloat(document.querySelector('.tv-clip-video').style.left)-33)<1");
  await drag(".tv-clip-video [data-edge=right]", -11);
  await run("click('inspect')");
  await check("+$('clipForm').elements.frames.value===" + (b ? 78 : 92));
  await run("click('clipCancel');click('newVideo')");
  await seek(96);
  await upload("#trackFile", c || base + "/moving.mp4");
  await waitFor("document.querySelectorAll('.tv-clip-video').length===2");
  await run(`click('inspect');const f=$('clipForm').elements;f.volume.value=.1;f.fade.value=8;$('clipForm').requestSubmit();
    click('subtitleEdit');$('subtitleText').value='1\\n00:00:01,000 --> 00:00:03,000\\n潮風   /   01\\n\\n2\\n00:00:04,000 --> 00:00:06,000\\n末班列車';click('subtitleApply')`);
  await seek(48);
  await check("$('captionView').textContent.includes('潮風')");
  await run("click('newAudio')");
  ffmpeg("-f", "lavfi", "-i", "sine=frequency=660:sample_rate=48000:duration=1", "tail.wav");
  await seek(a ? 214 : 238);
  await upload("#trackFile", base + "/tail.wav");
  await waitFor("document.querySelectorAll('.tv-clip-audio').length===2");
  const frames = +(await run("return +$('seek').max+1"));
  if (frames !== (a ? 238 : 262)) throw Error("length " + frames);
  await seek(frames - 3);
  await check("$('movie').hidden&&$('trackOverlay').querySelector('audio')");
  await run(
    "click('inspect');const f=$('clipForm').elements;f.volume.value=.03;f.fade.value=10;$('clipForm').requestSubmit()",
  );
  await seek(48);
  await waitFor("$('notice').textContent.startsWith('已存')");
  await sleep(900);
  await run("window.scrollTo(0,0)");
  await e.screenshot(base + "/tracks.png");
  await run(
    "HTMLAnchorElement.prototype.click=async function(){window.savedFilm=await(await fetch(this.href)).blob()};click('projects')",
  );
  await waitFor("document.querySelector('.pm-item:has([aria-current=true]) [data-op=backup]')");
  await run("document.querySelector('.pm-item:has([aria-current=true]) [data-op=backup]').click()");
  await waitFor("window.savedFilm?.size>0");
  await run("if($('fileMenu').matches(':popover-open'))$('fileMenu').hidePopover()");
  writeFileSync(base + "/tracks.pdFilm", await blob("URL.createObjectURL(window.savedFilm)"));
  await upload("#bundle", base + "/tracks.pdFilm");
  await waitFor("!document.body.inert&&$('projectName').textContent.includes('還原')");
  await check("document.querySelectorAll('.tv-clip').length===4&&+$('seek').max+1===" + frames);
  console.log("RESTORED", frames);
  if (!process.argv.includes("--preview")) {
    await run("set('quality','720');click('mp4')");
    await waitFor("!$('mp4').dataset.busy");
    await check("$('notice').querySelector('a')?.download.endsWith('.mp4')");
    writeFileSync(base + "/tracks.mp4", await blob("document.querySelector('#notice a').href"));
    const streams = JSON.parse(
      execFileSync("ffprobe", ["-v", "error", "-show_streams", "-of", "json", base + "/tracks.mp4"]),
    ).streams;
    if (
      +streams.find((x) => x.codec_type === "video").nb_frames !== frames ||
      Math.abs(+streams.find((x) => x.codec_type === "audio").duration - frames / 24) > 0.045
    )
      throw Error("音畫長度錯誤");
    console.log("MP4 PASS", frames);
  }
  // 同一瀏覽器和埠重開隔離後端，專案仍在，模組網址必須換新。
  await e.navigate("about:blank");
  await new Promise(done=>{child.once("exit",done);child.kill();});
  child=launch();
  const origin="http://127.0.0.1:"+port;
  for(let i=0;i<100;i++){
    if(await fetch(origin).then(r=>r.ok).catch(()=>false))break;
    await sleep(100);
  }
  await e.navigate(origin+"/#director");
  await waitFor("$('filmWorkspace')?.contentDocument?.querySelectorAll('.tv-clip').length===4");
  const fresh=await ev("document.querySelector('#filmWorkspace').src");
  if(fresh===embedded||fresh!==await ev("document.querySelector('#filmWindow').href"))throw Error("重啟後工作台路徑沒有更新");
  const modules=await ev("performance.getEntriesByType('resource').length && document.querySelector('#filmWorkspace').contentWindow.performance.getEntriesByType('resource').map(x=>x.name)");
  for(const mod of ["main","shoot","track-view","track-math","track-media","multitrack","directing","retakes","offline"])
    if(!modules.includes(new URL("js/film/"+mod+".js",fresh).href))throw Error("模組網址未更新 "+mod);
  console.log("RESTART PASS",embedded,fresh);
  await e.screenshot(base+"/restart.png");
} catch (err) {
  if (e) await e.screenshot(base + "/fail.png");
  throw err;
} finally {
  child.kill();
  await e?.close();
}
