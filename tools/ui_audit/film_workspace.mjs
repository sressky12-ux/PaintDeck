import { openEdge } from "./cdp.mjs";
import { spawn, execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { existsSync, readFileSync, writeFileSync, mkdirSync, mkdtempSync } from "node:fs";
import net from "node:net";
mkdirSync("work", { recursive: true });
const base = mkdtempSync(resolve("work/film-")),
  root = base + "/site";
console.log("隔離測試目錄", base);
const ffmpeg = (...args) => execFileSync("ffmpeg", ["-v", "error", ...args], { cwd: base, windowsHide: true });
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
    PAINTDECK_TELA_ROOT: root + "/missing",
    COMFY_URL: "http://127.0.0.1:1",
    ANIMA_WEB: resolve("ui"),
    ANIMA_RES: resolve("resources"),
  },
});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let e;
try {
  e = await openEdge({ port: 0, width: 1680, height: 1050 });
  const ev = e.evaluate;
  e.on("Runtime.exceptionThrown", (x) => console.log(x.exceptionDetails.exception?.description?.slice(0, 240)));
  const url = "http://127.0.0.1:" + port + "/";
  await e.navigate(url);
  await sleep(900);
  await ev("localStorage.setItem('dirTab','video');localStorage.setItem('videoSub','long')");
  await e.navigate(url + "?old=1#director");
  await sleep(2000);
  const state = await ev(
    `(()=>{const f=document.querySelector('#filmWorkspace'),d=f.contentDocument;return [f.src,f.clientWidth,f.clientHeight,d?.body?.inert,d?.querySelector('#engine')?.value,document.querySelectorAll('#h3Work,#hcHost,#stFrame,#dirProj').length]})()`,
  );
  console.log(state);
  await e.screenshot(base + "/default.png");
  if (!state[0] || state[1] < 600 || state[2] < 300 || state[3] || state[4] !== "comfy" || state[5])
    throw Error("entry");

  const run = (s) =>
    ev(
      "(()=>{const d=document.getElementById('filmWorkspace').contentDocument,$=id=>d.getElementById(id);" + s + "})()",
    );
  await run(
    "$('startPrompt').click();$('longText').value='Sea and wind';$('saveText').click();$('recipe').open=true;$('inspectRecipe').click()",
  );
  for (let i = 0; i < 80 && !(await run("return $('planDialog').open")); i++) await sleep(100);
  if (!(await run("return $('planDialog').open"))) throw Error(await run("return $('notice').textContent"));
  await run("$('graphLoad').click()");
  for (let i = 0; i < 60 && (await run("return $('graphLoad').disabled")); i++) await sleep(100);
  if (!(await run("return $('graphResult').querySelectorAll('details').length>3")))
    throw Error(await run("return $('graphResult').textContent"));
  if (!(await run("return $('graphResult').textContent.includes('輸出 124 格')"))) throw Error("計畫格數錯誤");
  await run("$('graphResult').querySelector('button').click()");
  await sleep(250);
  await e.screenshot(base + "/graph.png");
  await run("$('planDialog').close()");
  const params = {
    h3_mode: "board",
    prompt: "Sea and wind",
    seed: 8,
    items: [],
    seconds: 5,
    split_encode: "on",
    steps: 8,
  };
  const graph = (body) =>
    fetch(url + "api/h3/preview-graph", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ params: body }),
    });
  const split = await (await graph(params)).json();
  if (split.stages?.length !== 2) throw Error(JSON.stringify(split).slice(0, 200));
  if ((await graph({ ...params, items: [{ kind: "image", name: "../bad.png", use: "anchor" }] })).ok)
    throw Error("無效素材未擋下");
  console.log(
    "graph PASS",
    split.stages.map((x) => Object.keys(x).length),
  );
  const buf = readFileSync("work/film-lHWUHl/film.pdFilm");
  await run("window.parts=[];d.defaultView.confirm=()=>true;");
  for (let i = 0; i < buf.length; i += 128000)
    await run(
      "window.parts.push(Uint8Array.from(atob('" +
        buf.subarray(i, i + 128000).toString("base64") +
        "'),c=>c.charCodeAt(0)))",
    );
  await run(
    "const dt=new DataTransfer();dt.items.add(new File(window.parts,'sample.pdFilm'));$('bundle').files=dt.files;$('bundle').dispatchEvent(new Event('change'));$('recipe').open=false",
  );
  await sleep(1800);
  console.log(
    await run("return [$('projects').selectedOptions[0].text,$('notice').textContent,$('strip').children.length]"),
  );
  await run("$('strip').children[1].click();$('seek').value=220;$('seek').dispatchEvent(new Event('input'));");
  await sleep(1600);
  await e.screenshot(base + "/project.png");
  if (!(await run("return $('strip').children.length===2&&$('end').value==='102'"))) throw Error("還原異常");
  const check = async (s) => {
    if (!(await run("return " + s))) throw Error(s);
  };
  await check("$('strip').querySelectorAll('canvas[data-tiles]').length===2");
  await check("$('promptBelow').contains($('prompt'))");
  await e.send("Emulation.setFocusEmulationEnabled", { enabled: true });
  const promptBefore = await run("return $('prompt').value");
  const compact = await run("return $('prompt').clientHeight");
  await run("$('prompt').focus();$('prompt').setSelectionRange(5,18)");
  console.log(
    await run(
      "return [d.activeElement.id,d.hasFocus(),$('prompt').clientHeight,$('movie').clientHeight,$('promptDock').style.cssText,$('prompt').disabled]",
    ),
  );
  await check("$('prompt').clientHeight>=" + (compact + 60) + "&&$('movie').clientHeight>140");
  await e.screenshot(base + "/writing.png");
  await run("$('dockRefs').click()");
  await check("!$('dockPicks').hidden&&$('dockPicks').querySelector('img')");
  await sleep(250);
  await e.screenshot(base + "/refs.png");
  await run("$('dockRefs').click();$('play').click()");
  await check("$('prompt').clientHeight===" + compact);
  await run(
    "$('play').click();$('prompt').blur();$('prompt').focus();$('promptGrip').dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowUp'}))",
  );
  const pinned = await run("return $('prompt').offsetHeight");
  await run("$('play').click()");
  await check("$('prompt').offsetHeight===" + pinned);
  await run("$('play').click();$('dockOptions').click();$('dockPlace').click()");
  await check("$('promptSide').contains($('prompt'))&&$('prompt').selectionStart===5&&$('prompt').selectionEnd===18");
  if (promptBefore !== (await run("return $('prompt').value"))) throw Error("停靠改動原文");
  await run(
    "$('resetPanels').click();$('prompt').blur();$('seek').value=220;$('seek').dispatchEvent(new Event('input'))",
  );
  await check("$('promptBelow').contains($('prompt'))");
  await run("$('widePrompt').click()");
  await check("$('writer').open&&$('longText').value.length>500");
  await e.screenshot(base + "/prompt.png");
  await run("$('longText').value+='測試';$('cancelText').click()");
  await check("!$('prompt').value.endsWith('測試')");
  await run("$('focusDesk').click()");
  await sleep(300);
  console.log("focus", await ev("document.getElementById('filmWorkspace').getBoundingClientRect().toJSON()"));
  await check("d.documentElement.clientWidth>=1650");
  await run("$('focusDesk').click();$('historyTab').click()");
  const cd = await e.send("DOM.getDocument", { depth: -1, pierce: true });
  const pick = (n) =>
    n.nodeName === "INPUT" && n.attributes?.some((v, i, a) => v === "id" && a[i + 1] === "file")
      ? n
      : [...(n.children || []), ...(n.contentDocument ? [n.contentDocument] : [])].map(pick).find(Boolean);
  await run("$('candidate').click()");
  await e.send("DOM.setFileInputFiles", { nodeId: pick(cd.root).nodeId, files: [resolve("work/film-lHWUHl/out.mp4")] });
  await sleep(1200);
  await check("$('historyList').children.length===2");
  await run("$('compare').click();$('syncPlay').click()");
  await sleep(600);
  await check("+$('pairSeek').value>0");
  await run("$('syncPlay').click();$('pairSeek').value=47;$('pairSeek').oninput()");
  await sleep(380);
  await e.screenshot(base + "/compare.png");
  await run("$('closeCompare').click();$('historyList').querySelector('button').click()");
  await check("$('historyList').querySelector('button').getAttribute('aria-pressed')==='true'");
  await run(`$('multi').click();$('newVideo').click();
 const a=$('historyList').querySelector('.takeCard'), lane=$('trackView').querySelector('.tv-lane[data-track-id]');
 const dt=new DataTransfer();a.dispatchEvent(new DragEvent('dragstart',{dataTransfer:dt,bubbles:true}));
 lane.dispatchEvent(new DragEvent('drop',{dataTransfer:dt,bubbles:true,clientX:lane.getBoundingClientRect().left+10}));`);
  await check("$('trackView').querySelectorAll('.tv-clip-video').length===1");
  await run("$('undo').click();$('undo').click();$('multi').click();$('assetsTab').click()");
  const before = await run("return $('bin').clientWidth");
  await run("$('gripLeft').dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight'}))");
  await check("$('bin').clientWidth===" + (before + 12));
  await run("$('resetPanels').click()");
  await check("$('bin').clientWidth===" + before);
  for (const mode of ["edit", "fx", "color", "mix", "direct"]) {
    await run("$('" + mode + "').click()");
    await check("d.body.dataset.mode==='" + mode + "'");
  }
  await run("$('multi').click();$('copyMain').click();$('detach').click();$('edit').click()");
  await sleep(1300);
  await e.screenshot(base + "/multi.png");
  for (const [w, h] of [
    [1366, 768],
    [1024, 768],
    [800, 720],
  ]) {
    await e.setViewport(w, h);
    await sleep(340);
    console.log(
      w,
      await run(
        "return [d.documentElement.scrollWidth,d.documentElement.clientWidth,$('monitor').clientHeight,$('movie').clientWidth,$('inspector').clientWidth,$('trackView').clientHeight]",
      ),
    );
    await e.screenshot(base + "/w" + w + ".png");
  }
  await run("$('multi').click();$('direct').click();$('prompt').focus()");
  await sleep(260);
  console.log(
    "narrow",
    await run(
      "return [$('prompt').clientHeight,$('screen').clientHeight,$('monitor').clientHeight,$('monitor').scrollHeight]",
    ),
  );
  await check("$('screen').clientHeight>=100&&$('monitor').scrollHeight<=$('monitor').clientHeight+1");
  await e.screenshot(base + "/small.png");
  await run("$('prompt').value+='暫存草稿';$('prompt').dispatchEvent(new Event('input',{bubbles:true}))");
  await sleep(650);
  await run("$('strip').firstChild.click()");
  await check("!$('prompt').value.endsWith('暫存草稿')");
  await run("$('strip').lastChild.click()");
  await check("$('prompt').value.endsWith('暫存草稿')");
  await run("$('edit').click()");
  await check("!$('prompt').getClientRects().length");
  await run("$('direct').click();$('dockOptions').click();$('dockPlace').click();$('dockPin').click()");
  await sleep(400);
  await ev("document.getElementById('filmWorkspace').contentWindow.location.reload()");
  await sleep(1300);
  await check("$('promptSide').contains($('prompt'))&&$('dockPin').getAttribute('aria-pressed')==='true'");
  console.log("PASS");
} finally {
  child.kill();
  await e?.close();
}
