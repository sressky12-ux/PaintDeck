// node --test tests/track-view.test.cjs
// 繪匣多軌時間軸 UI 元件（ui/js/film/track-view.js + ui/css/track-view.css）單元與實機瀏覽器回歸測試
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const { execFileSync } = require("node:child_process");
const { pathToFileURL } = require("node:url");

const ROOT = path.resolve(__dirname, "..");
const UI_ROOT = path.join(ROOT, "ui");
const WORK_DIR = path.join(ROOT, "work", "tracks-1216", "neon");
const MOD_URL = pathToFileURL(path.join(UI_ROOT, "js", "film", "track-view.js")).href;
const CDP_URL = pathToFileURL(path.join(ROOT, "tools", "ui_audit", "cdp.mjs")).href;

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".mp4": "video/mp4",
  ".wav": "audio/wav",
};

/** 產生 16-bit PCM 48kHz 單聲道正弦波 WAV（無需外部工具即可驗波形解碼） */
function makeWavBuffer(seconds = 3, freq = 520, sampleRate = 48000) {
  const samples = Math.floor(seconds * sampleRate);
  const dataBytes = samples * 2;
  const buf = Buffer.alloc(44 + dataBytes);
  buf.write("RIFF", 0);
  buf.writeUInt32LE(36 + dataBytes, 4);
  buf.write("WAVE", 8);
  buf.write("fmt ", 12);
  buf.writeUInt32LE(16, 16);
  buf.writeUInt16LE(1, 20); // PCM
  buf.writeUInt16LE(1, 22); // mono
  buf.writeUInt32LE(sampleRate, 24);
  buf.writeUInt32LE(sampleRate * 2, 28);
  buf.writeUInt16LE(2, 32);
  buf.writeUInt16LE(16, 34);
  buf.write("data", 36);
  buf.writeUInt32LE(dataBytes, 40);
  for (let i = 0; i < samples; i++) {
    const env = 0.35 + 0.55 * Math.abs(Math.sin((2 * Math.PI * i) / (sampleRate * 0.5)));
    const s = Math.sin((2 * Math.PI * freq * i) / sampleRate) * env;
    buf.writeInt16LE(Math.round(s * 30000), 44 + i * 2);
  }
  return buf;
}

/** 嘗試用 ffmpeg 產生純合成短片（完全本機合成、無 GPU、無私人素材） */
function ensureSynthMp4(filePath, colorSpec = "testsrc2=s=320x180:r=24:d=4") {
  if (fs.existsSync(filePath)) return true;
  try {
    fs.mkdirSync(path.dirname(filePath), { recursive: true });
    execFileSync(
      "ffmpeg",
      [
        "-y", "-v", "error",
        "-f", "lavfi", "-i", colorSpec,
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-threads", "2",
        filePath,
      ],
      { windowsHide: true, timeout: 20000 },
    );
    return fs.existsSync(filePath);
  } catch {
    return false;
  }
}

function findBrowser() {
  const candidates = [
    process.env.PAINTDECK_AUDIT_BROWSER,
    "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
    "C:/Program Files/Microsoft/Edge/Application/msedge.exe",
    "C:/Program Files/Google/Chrome/Application/chrome.exe",
  ].filter(Boolean);
  return candidates.find((p) => fs.existsSync(p)) || null;
}

test("純函式契約：時間碼、淡入淡出、關鍵影格插值、磁吸、裁切邊界與字幕計算", async () => {
  const mod = await import(MOD_URL);

  assert.equal(mod.FPS, 24);
  assert.equal(mod.formatTimecode(0), "00:00.00");
  assert.equal(mod.formatTimecode(24), "00:01.00");
  assert.equal(mod.formatTimecode(24 * 62 + 15), "01:02.15");

  // 淡入淡出公式 min(1, local/fade, (frames-1-local)/fade)
  const fc = { frames: 25, fade: 6 };
  assert.equal(mod.fadeFactor(fc, 0), 0);
  assert.equal(mod.fadeFactor(fc, 3), 0.5);
  assert.equal(mod.fadeFactor(fc, 12), 1);
  assert.equal(mod.fadeFactor(fc, 21), 0.5);
  assert.equal(mod.fadeFactor(fc, 24), 0);

  // 關鍵影格：空則靜態，非空依 at 排序，前後端保持，兩點線性
  assert.equal(mod.evalClipProp({ volume: 0.65, keys: [] }, 10, "volume"), 0.65);
  const kc = {
    volume: 1,
    keys: [
      { at: 40, volume: 0.2, opacity: 0.3 },
      { at: 10, volume: 0.8, opacity: 0.9 },
    ],
  };
  assert.equal(mod.evalClipProp(kc, 0, "volume"), 0.8);
  assert.ok(Math.abs(mod.evalClipProp(kc, 25, "volume") - 0.5) < 1e-9);
  assert.equal(mod.evalClipProp(kc, 90, "opacity"), 0.3);

  // 專案長度（含主片、軌道尾、可選字幕）與磁吸
  const p = {
    id: "unit-1",
    shots: [{ id: 0, title: "S1", assets: [{ id: "a1", name: "v.mp4", length: 120 }] }],
    clips: [{ clipId: "m1", id: 0, in: 0, out: 48 }],
    subtitles: [
      { start: 6, frames: 24, text: "第一句" },
      { start: 130, frames: 30, text: "尾段字幕" },
    ],
    tracks: [
      {
        id: "v1",
        kind: "video",
        name: "V1",
        locked: false,
        muted: false,
        hidden: false,
        clips: [
          { id: "c0", asset: "a1", name: "前", start: 0, offset: 0, frames: 20, rate: 1 },
          { id: "c1", asset: "a1", name: "中", start: 30, offset: 15, frames: 40, rate: 1.5 },
          { id: "c2", asset: "a1", name: "後", start: 90, offset: 0, frames: 24, rate: 1 },
        ],
      },
    ],
  };
  const m = mod.computeTimelineMetrics(p, 12, 96);
  assert.equal(m.mainLen, 48);
  assert.equal(m.maxTrackEnd, 114);
  assert.equal(m.subtitles.length, 2);
  assert.equal(m.contentEnd, 160); // 字幕尾端 160 超過軌尾 114

  const targets = mod.collectSnapTargets(p, new Set(["c1"]), 12);
  assert.ok(targets.includes(6) && targets.includes(30) && targets.includes(48) && targets.includes(90));

  // rate=1.5 裁切邊界：offset=15, assetLen=100 => avail=85 => maxFrames=56 (ceil(56*1.5)=84<=85, ceil(57*1.5)=86>85)
  const rightB = mod.computeTrimBounds(p.tracks[0], p.tracks[0].clips[1], "right", 100);
  assert.equal(rightB.maxDelta, 16);
  // 左端受前片 end=20 與 offset=15/1.5=10 共同限制 => -10
  const leftB = mod.computeTrimBounds(p.tracks[0], p.tracks[0].clips[1], "left", 100);
  assert.equal(leftB.minDelta, -10);
  assert.equal(leftB.maxDelta, 39);

  // 同軌重疊偵測
  assert.equal(mod.hasTrackOverlap(p.tracks[0], ["c1"], 20), false);
  assert.equal(mod.hasTrackOverlap(p.tracks[0], ["c1"], 21), true);
});

test("CSS 樣式嚴格限定在 #trackView 內，無全域洩漏", () => {
  const css = fs
    .readFileSync(path.join(UI_ROOT, "css", "track-view.css"), "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, "");
  const headers = [...css.matchAll(/([^{}]+)\{/g)].map((m) => m[1].trim()).filter(Boolean);
  assert.ok(headers.length > 15, "track-view.css 規則數量異常偏少");
  for (const h of headers) {
    if (h.startsWith("@")) continue;
    for (const sel of h.split(",")) {
      const s = sel.trim();
      assert.ok(s.startsWith("#trackView"), `發現未限定在 #trackView 的選擇器：${s}`);
    }
  }
});

test("瀏覽器整合：拖曳磁吸、就地多選、雙擊、波形／縮圖、唯讀字幕帶、鍵盤可用性與跨專案快取回收", async (t) => {
  const browserPath = findBrowser();
  if (!browserPath) return t.skip("本機未安裝 Edge 或 Chrome，略過實機瀏覽器測試");

  fs.mkdirSync(WORK_DIR, { recursive: true });
  const wavA = makeWavBuffer(3, 440);
  const wavB = makeWavBuffer(2.5, 880);
  const mp4APath = path.join(WORK_DIR, "synth_a.mp4");
  const mp4BPath = path.join(WORK_DIR, "synth_b.mp4");
  const hasVideo = ensureSynthMp4(mp4APath, "testsrc2=s=320x180:r=24:d=4") &&
    ensureSynthMp4(mp4BPath, "smptebars=s=320x180:r=24:d=3");

  const harnessHtml = `<!doctype html>
<html lang="zh-Hant">
<head>
  <meta charset="utf-8" />
  <title>TrackView 測試頁</title>
  <link rel="stylesheet" href="/css/film.css" />
  <link rel="stylesheet" href="/css/track-view.css" />
  <style>body{padding:12px} section{margin:0}</style>
</head>
<body>
  <section>
    <div id="trackView"></div>
  </section>
  <script type="module">
    import { renderTracks, updatePlayhead, clearTrackCache, getTrackCacheStats } from "/js/film/track-view.js";

    const host = document.getElementById("trackView");
    const log = { seeks: [], selects: [], edits: [], inspects: [] };
    const [wavABlob, wavBBlob] = await Promise.all([
      fetch("/media/a.wav").then((r) => r.blob()),
      fetch("/media/b.wav").then((r) => r.blob()),
    ]);
    let vidAUrl, vidBUrl;
    const hasVideo = ${JSON.stringify(hasVideo)};
    if (hasVideo) {
      const [mp4ABlob, mp4BBlob] = await Promise.all([
        fetch("/media/a.mp4").then((r) => r.blob()),
        fetch("/media/b.mp4").then((r) => r.blob()),
      ]);
      vidAUrl = URL.createObjectURL(mp4ABlob);
      vidBUrl = URL.createObjectURL(mp4BBlob);
    }
    const audAUrl = URL.createObjectURL(wavABlob);
    const audBUrl = URL.createObjectURL(wavBBlob);
    const urls = new Map([
      ["aud-a", audAUrl],
      ["aud-b", audBUrl],
      ...(hasVideo ? [["vid-a", vidAUrl], ["vid-b", vidBUrl]] : []),
    ]);

    const projectA = {
      schemaVersion: 1,
      id: "proj-A",
      title: "作品甲",
      fps: 24,
      shots: [
        {
          id: 0,
          title: "海濱起跑",
          length: 72,
          asset: hasVideo ? "vid-a" : null,
          assets: [
            { id: "vid-a", name: "a.mp4", length: 96 },
            { id: "aud-a", name: "a.wav", length: 72 },
          ],
        },
        { id: 1, title: "夕陽回眸", length: 48, asset: null, assets: [] },
      ],
      clips: [
        { clipId: "m1", id: 0, in: 0, out: 72, volume: 1, caption: "" },
        { clipId: "m2", id: 1, in: 0, out: 48, volume: 1, caption: "" },
      ],
      subtitles: [
        { start: 6, frames: 36, text: "海風吹過防波堤" },
        { start: 60, frames: 42, text: "她轉過身望向遠方" },
      ],
      tracks: [
        {
          id: "tv1",
          kind: "video",
          name: "前景疊影",
          locked: false,
          muted: false,
          hidden: false,
          clips: [
            {
              id: "c1",
              asset: "vid-a",
              name: "花瓣前景",
              start: 12,
              offset: 0,
              frames: 48,
              volume: 0.8,
              opacity: 1,
              x: 10,
              y: 10,
              width: 50,
              rate: 1,
              fade: 10,
              keys: [
                { at: 0, x: 10, y: 10, width: 50, opacity: 1, volume: 0.8 },
                { at: 24, x: 20, y: 12, width: 60, opacity: 0.6, volume: 0.4 },
              ],
            },
            {
              id: "c2",
              asset: "vid-a",
              name: "尾段慢鏡",
              start: 84,
              offset: 0,
              frames: 60,
              volume: 1,
              opacity: 1,
              x: 0,
              y: 0,
              width: 100,
              rate: 1.5,
              fade: 6,
              keys: [],
            },
          ],
        },
        {
          id: "tv2",
          kind: "video",
          name: "空影片軌",
          locked: false,
          muted: false,
          hidden: false,
          clips: [],
        },
        {
          id: "ta1",
          kind: "audio",
          name: "配樂軌",
          locked: false,
          muted: false,
          hidden: false,
          clips: [
            {
              id: "c3",
              asset: "aud-a",
              name: "浪聲主音",
              start: 0,
              offset: 0,
              frames: 72,
              volume: 0.9,
              opacity: 1,
              x: 0,
              y: 0,
              width: 100,
              rate: 1,
              fade: 12,
              keys: [{ at: 0, volume: 0.4 }, { at: 36, volume: 1.0 }, { at: 71, volume: 0.2 }],
            },
          ],
        },
        {
          id: "ta2",
          kind: "audio",
          name: "鎖定旁白",
          locked: true,
          muted: true,
          hidden: false,
          clips: [
            {
              id: "c4",
              asset: "missing",
              name: "缺檔旁白",
              start: 24,
              offset: 0,
              frames: 36,
              volume: 1,
              opacity: 1,
              x: 0,
              y: 0,
              width: 100,
              rate: 1,
              fade: 0,
              keys: [],
            },
          ],
        },
      ],
    };

    const projectB = {
      schemaVersion: 1,
      id: "proj-B",
      title: "作品乙",
      fps: 24,
      shots: [
        {
          id: 0,
          title: "新片頭",
          length: 72,
          assets: [
            { id: "vid-b", name: "b.mp4", length: 72 },
            { id: "aud-b", name: "b.wav", length: 60 },
          ],
        },
      ],
      clips: [{ clipId: "mb1", id: 0, in: 0, out: 72, volume: 1, caption: "" }],
      tracks: [
        {
          id: "bv1",
          kind: "video",
          name: "乙影片",
          locked: false,
          muted: false,
          hidden: false,
          clips: [{ id: "bc1", asset: "vid-b", name: "B片", start: 0, offset: 0, frames: 48, volume: 1, opacity: 1, x: 0, y: 0, width: 100, rate: 1, fade: 0, keys: [] }],
        },
        {
          id: "ba1",
          kind: "audio",
          name: "乙音訊",
          locked: false,
          muted: false,
          hidden: false,
          clips: [{ id: "bc2", asset: "aud-b", name: "B音", start: 12, offset: 0, frames: 48, volume: 1, opacity: 1, x: 0, y: 0, width: 100, rate: 1, fade: 0, keys: [] }],
        },
      ],
    };

    const projectEmpty = {
      schemaVersion: 1,
      id: "proj-C",
      title: "空軌作品",
      fps: 24,
      shots: [{ id: 0, title: "單鏡", length: 48, assets: [] }],
      clips: [{ clipId: "mc1", id: 0, in: 0, out: 48, volume: 1, caption: "" }],
      tracks: [],
    };

    const state = { frame: 24, selected: ["c1"], zoom: 96, snap: true, selectMode: "inplace" };
    let curProject = projectA;

    function makeCtx() {
      const ctx = {
        frame: state.frame,
        selected: state.selected, // 刻意沿用同一陣列參考，模擬主串就地變更
        zoom: state.zoom,
        snap: state.snap,
        url: (id) => urls.get(id),
        seek(f) {
          log.seeks.push(f);
          state.frame = f;
        },
        select(ids) {
          log.selects.push([...ids]);
          // 主串實務：就地變更 selected 陣列
          state.selected.splice(0, state.selected.length, ...ids);
          if (state.selectMode === "rerender") {
            renderTracks(host, curProject, makeCtx());
          }
        },
        edit(action) {
          log.edits.push(action);
        },
        inspect(clipId) {
          log.inspects.push(clipId);
        },
      };
      return ctx;
    }

    window.__tv = {
      host,
      log,
      state,
      projectA,
      projectB,
      projectEmpty,
      renderTracks,
      updatePlayhead,
      clearTrackCache,
      getTrackCacheStats,
      mount(proj) {
        curProject = proj;
        renderTracks(host, curProject, makeCtx());
      },
      rerender() {
        renderTracks(host, curProject, makeCtx());
      },
    };
    window.__tv.mount(projectA);
    window.__tv.ready = true;
  </script>
</body>
</html>`;

  const server = http.createServer((req, res) => {
    const u = new URL(req.url, "http://127.0.0.1");
    if (u.pathname === "/test.html") {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(harnessHtml);
      return;
    }
    if (u.pathname === "/media/a.wav") {
      res.writeHead(200, { "content-type": "audio/wav" });
      res.end(wavA);
      return;
    }
    if (u.pathname === "/media/b.wav") {
      res.writeHead(200, { "content-type": "audio/wav" });
      res.end(wavB);
      return;
    }
    if (u.pathname === "/media/a.mp4" && hasVideo) {
      res.writeHead(200, { "content-type": "video/mp4" });
      res.end(fs.readFileSync(mp4APath));
      return;
    }
    if (u.pathname === "/media/b.mp4" && hasVideo) {
      res.writeHead(200, { "content-type": "video/mp4" });
      res.end(fs.readFileSync(mp4BPath));
      return;
    }
    const fp = path.resolve(UI_ROOT, "." + u.pathname);
    if (!fp.startsWith(UI_ROOT) || !fs.existsSync(fp)) {
      res.writeHead(404);
      res.end("not found");
      return;
    }
    res.writeHead(200, { "content-type": MIME[path.extname(fp)] || "application/octet-stream" });
    res.end(fs.readFileSync(fp));
  });

  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  t.after(() => server.close());

  const { openEdge } = await import(CDP_URL);
  const edge = await openEdge({ port: 0, width: 1280, height: 760 });
  t.after(() => edge.close());

  const exceptions = [];
  edge.on("Runtime.exceptionThrown", (ev) => {
    exceptions.push(ev.exceptionDetails?.exception?.description || ev.exceptionDetails?.text || "exception");
  });

  await edge.navigate(`http://127.0.0.1:${server.address().port}/test.html`);
  for (let i = 0; i < 40; i++) {
    if (await edge.evaluate(`Boolean(window.__tv?.ready)`)) break;
    await new Promise((r) => setTimeout(r, 80));
  }

  // 等待波形與縮圖非同步解碼完成
  for (let i = 0; i < 30; i++) {
    const st = await edge.evaluate(`window.__tv.getTrackCacheStats()`);
    if (st.waves >= 1 && (!hasVideo || st.thumbs >= 1)) break;
    await new Promise((r) => setTimeout(r, 100));
  }

  // 1. 檢查波形、縮圖像素、主片唯讀、空白填黑與唯讀字幕帶
  const initial = await edge.evaluate(`(() => {
    const countPixels = (sel) => {
      const c = document.querySelector(sel);
      if (!c || !c.width || !c.height) return 0;
      const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
      let n = 0;
      for (let i = 3; i < d.length; i += 16) if (d[i] > 20) n++;
      return n;
    };
    const subRow = document.querySelector('[data-role="subtitles-ref"]');
    const mainRow = document.querySelector('[data-role="main-ref"]');
    return {
      wavePixels: countPixels('.tv-clip[data-clip-id="c3"] canvas'),
      thumbPixels: countPixels('.tv-clip[data-clip-id="c1"] canvas'),
      subCount: document.querySelectorAll('[data-role="subtitle-item"]').length,
      subAfterMain: Boolean(mainRow && subRow && mainRow.nextElementSibling === subRow),
      blackTail: document.querySelector('.tv-main-black')?.textContent || "",
      stats: window.__tv.getTrackCacheStats(),
    };
  })()`);
  assert.ok(initial.wavePixels > 40, `音訊波形應繪出可見像素，實際=${initial.wavePixels}`);
  if (hasVideo) assert.ok(initial.thumbPixels > 40, `影片連續縮圖應繪出可見像素，實際=${initial.thumbPixels}`);
  assert.equal(initial.subCount, 2);
  assert.equal(initial.subAfterMain, true, "唯讀字幕帶必須位於主片參考列正下方");
  assert.match(initial.blackTail, /空白填黑/);

  // 選配截圖存於 work/tracks-1216/neon 供視覺檢視
  if (process.env.TRACK_VIEW_SCREENSHOT === "1") {
    const shot = await edge.send("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(WORK_DIR, "track-view-preview.png"), Buffer.from(shot.data, "base64"));
  }

  // 2. 唯讀字幕帶點選跳轉
  await edge.evaluate(`(() => {
    window.__tv.log.seeks.length = 0;
    document.querySelector('[data-role="subtitle-item"][data-index="1"]').click();
  })()`);
  const subJump = await edge.evaluate(`({
    seeks: window.__tv.log.seeks,
    phFrame: document.querySelector('.tv-playhead-line').dataset.frame,
  })`);
  assert.deepEqual(subJump.seeks, [60]);
  assert.equal(subJump.phFrame, "60");

  // 3. updatePlayhead 高效率原地更新（不重建 DOM）
  const ph = await edge.evaluate(`(() => {
    const a = document.querySelector('.tv-playhead-line');
    window.__tv.updatePlayhead(window.__tv.host, 30);
    const b = document.querySelector('.tv-playhead-line');
    return { same: a === b, tf: b.style.transform, tc: document.querySelector('.tv-corner-tc').textContent };
  })()`);
  assert.equal(ph.same, true);
  assert.match(ph.tf, /^translate3d\(120px,\s*0(?:px)?,\s*0(?:px)?\)$/);
  assert.equal(ph.tc, "00:01.06");

  // 4. 就地變更 selected 模式：Ctrl+多選、再 Ctrl+取消、點空白取消、拖動整個多選群組
  const multi = await edge.evaluate(`(() => {
    window.__tv.state.selectMode = "inplace";
    window.__tv.log.selects.length = 0;
    window.__tv.log.edits.length = 0;
    const clickClip = (id, ctrl = false) => {
      const el = document.querySelector('.tv-clip[data-clip-id="' + id + '"]');
      const r = el.getBoundingClientRect();
      const x = r.left + r.width / 2, y = r.top + r.height / 2;
      el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: x, clientY: y, ctrlKey: ctrl }));
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, clientX: x, clientY: y, ctrlKey: ctrl }));
    };
    // 初始已選 c1 -> Ctrl+click c2 => [c1, c2]
    clickClip("c2", true);
    const domSelectedAfterCtrl = [...document.querySelectorAll('.tv-clip.is-selected')].map((e) => e.dataset.clipId);

    // 拖動已多選的 c1（同軌雙選 c1+c2），應一起搬移並帶上 [c1, c2]
    const c1 = document.querySelector('.tv-clip[data-clip-id="c1"]');
    const r1 = c1.getBoundingClientRect();
    c1.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: r1.left + 20, clientY: r1.top + 20 }));
    window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, button: 0, clientX: r1.left + 20 + 24, clientY: r1.top + 20 }));
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, clientX: r1.left + 20 + 24, clientY: r1.top + 20 }));
    const groupMove = window.__tv.log.edits.at(-1);

    // 再 Ctrl+click c2 取消 c2 => 只剩 [c1]
    clickClip("c2", true);
    const afterToggleOff = [...document.querySelectorAll('.tv-clip.is-selected')].map((e) => e.dataset.clipId);

    // 點軌道空白處清除選取 => []
    const lane = document.querySelector('.tv-lane[data-track-id="tv2"]');
    const lr = lane.getBoundingClientRect();
    lane.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: lr.left + 20, clientY: lr.top + 20 }));
    const afterClear = [...document.querySelectorAll('.tv-clip.is-selected')].map((e) => e.dataset.clipId);

    return { domSelectedAfterCtrl, groupMove, afterToggleOff, afterClear };
  })()`);
  assert.deepEqual(multi.domSelectedAfterCtrl, ["c1", "c2"]);
  assert.deepEqual(multi.groupMove, { type: "move", ids: ["c1", "c2"], delta: 6, trackId: "tv1" });
  assert.deepEqual(multi.afterToggleOff, ["c1"]);
  assert.deepEqual(multi.afterClear, []);

  // 5. 拖曳磁吸與跨軌、鎖定軌阻擋、裁切、Escape 取消拖曳
  const dragTrim = await edge.evaluate(`(() => {
    window.__tv.log.edits.length = 0;
    // 5a. 拖 c1 (start=12) 右移 +71px (~17.75f -> 29.75 磁吸至播放頭 30 => delta=+18) 並跨軌到 tv2
    const c1 = document.querySelector('.tv-clip[data-clip-id="c1"]');
    const tv2 = document.querySelector('.tv-lane[data-track-id="tv2"]');
    const r1 = c1.getBoundingClientRect(), r2 = tv2.getBoundingClientRect();
    c1.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: r1.left + 20, clientY: r1.top + 20 }));
    window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, button: 0, clientX: r1.left + 20 + 71, clientY: r2.top + 20 }));
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, clientX: r1.left + 20 + 71, clientY: r2.top + 20 }));
    const snapCrossMove = window.__tv.log.edits.at(-1);

    // 5b. 拖曳中途按 Escape 應取消，不送 edit
    const countBeforeEsc = window.__tv.log.edits.length;
    c1.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: r1.left + 20, clientY: r1.top + 20 }));
    window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, button: 0, clientX: r1.left + 60, clientY: r1.top + 20 }));
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, clientX: r1.left + 60, clientY: r1.top + 20 }));
    const escapedNoEdit = window.__tv.log.edits.length === countBeforeEsc;

    // 5c. 拖 c1 (12..60) 右端裁切把手 +40px (+10格 -> 70) 距主片剪點 72 僅 2 格 (8px)，應磁吸至 72 => delta=+12
    const hr = c1.querySelector('.tv-handle-r');
    const hrr = hr.getBoundingClientRect();
    hr.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: hrr.left + 2, clientY: hrr.top + 10 }));
    window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, button: 0, clientX: hrr.left + 42, clientY: hrr.top + 10 }));
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, clientX: hrr.left + 42, clientY: hrr.top + 10 }));
    const trimRightSnap = window.__tv.log.edits.at(-1);

    // 5c-2. 按住 Alt 暫關磁吸裁切 +40px => 精確 +10 格
    hr.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: hrr.left + 2, clientY: hrr.top + 10 }));
    window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, button: 0, clientX: hrr.left + 42, clientY: hrr.top + 10, altKey: true }));
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, clientX: hrr.left + 42, clientY: hrr.top + 10, altKey: true }));
    const trimRightFree = window.__tv.log.edits.at(-1);

    // 5d. 鎖定軌 c4 不可拖動（也不應有裁切把手）
    const countBeforeLocked = window.__tv.log.edits.length;
    const c4 = document.querySelector('.tv-clip[data-clip-id="c4"]');
    const r4 = c4.getBoundingClientRect();
    c4.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: r4.left + 20, clientY: r4.top + 20 }));
    window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, button: 0, clientX: r4.left + 80, clientY: r4.top + 20 }));
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, clientX: r4.left + 80, clientY: r4.top + 20 }));
    const lockedBlocked = window.__tv.log.edits.length === countBeforeLocked && c4.querySelectorAll('.tv-handle').length === 0;

    return { snapCrossMove, escapedNoEdit, trimRightSnap, trimRightFree, lockedBlocked };
  })()`);
  assert.deepEqual(dragTrim.snapCrossMove, { type: "move", ids: ["c1"], delta: 18, trackId: "tv2" });
  assert.equal(dragTrim.escapedNoEdit, true);
  assert.deepEqual(dragTrim.trimRightSnap, { type: "trim", id: "c1", edge: "right", delta: 12 });
  assert.deepEqual(dragTrim.trimRightFree, { type: "trim", id: "c1", edge: "right", delta: 10 });
  assert.equal(dragTrim.lockedBlocked, true);

  // 6. 同步重繪模式下的雙擊 inspect & 鍵盤可用性（Enter 開屬性、Enter/F2 改名、空白鍵不攔截、按鈕 aria）
  const kbd = await edge.evaluate(`(() => {
    window.__tv.state.selectMode = "rerender";
    window.__tv.log.inspects.length = 0;
    window.__tv.log.edits.length = 0;

    // 雙擊 c2（第一下會同步重繪 DOM，第二下仍須命中 inspect）
    const clickC2 = () => {
      const el = document.querySelector('.tv-clip[data-clip-id="c2"]');
      const r = el.getBoundingClientRect();
      const x = r.left + 20, y = r.top + 20;
      el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: x, clientY: y }));
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, clientX: x, clientY: y }));
    };
    clickC2();
    clickC2();

    // 鍵盤聚焦 c1 按 Enter -> 觸發 inspect("c1")
    const c1 = document.querySelector('.tv-clip[data-clip-id="c1"]');
    c1.focus();
    const spaceEv = new KeyboardEvent("keydown", { key: " ", bubbles: true, cancelable: true });
    c1.dispatchEvent(spaceEv);
    const spaceNotSwallowed = !spaceEv.defaultPrevented;
    c1.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));

    // 軌道名稱聚焦按 Enter -> 進入行內改名 -> 輸入新名稱按 Enter -> 送 track.patch.name
    const nameEl = document.querySelector('.tv-row-track[data-track-id="tv1"] .tv-track-name');
    nameEl.focus();
    nameEl.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    const inp = document.querySelector('.tv-row-track[data-track-id="tv1"] .tv-name-input');
    const renameOpened = Boolean(inp);
    if (inp) {
      inp.value = "鍵盤改名軌";
      inp.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    }

    // 軌道按鈕 aria-label / aria-pressed 與 order/track 事件
    const hideBtn = document.querySelector('.tv-row-track[data-track-id="tv1"] [data-action="hide"]');
    const muteBtn = document.querySelector('.tv-row-track[data-track-id="tv1"] [data-action="mute"]');
    const downBtn = document.querySelector('.tv-row-track[data-track-id="tv1"] [data-action="down"]');
    const ariaOk = Boolean(hideBtn?.getAttribute("aria-label") && hideBtn?.getAttribute("aria-pressed") === "false" && muteBtn?.getAttribute("aria-label"));
    hideBtn.click();
    downBtn.click();

    return {
      inspects: [...window.__tv.log.inspects],
      edits: [...window.__tv.log.edits],
      spaceNotSwallowed,
      renameOpened,
      ariaOk,
    };
  })()`);
  assert.deepEqual(kbd.inspects, ["c2", "c1"]);
  assert.equal(kbd.spaceNotSwallowed, true, "片段聚焦時不得吞掉主串全域 Space 快捷鍵");
  assert.equal(kbd.renameOpened, true);
  assert.equal(kbd.ariaOk, true);
  assert.deepEqual(kbd.edits, [
    { type: "track", id: "tv1", patch: { name: "鍵盤改名軌" } },
    { type: "track", id: "tv1", patch: { hidden: true } },
    { type: "order", id: "tv1", delta: 1 },
  ]);

  // 7. 多次載入切換專案與資源回收（A -> B -> 空軌 C -> A -> clearTrackCache）
  await edge.evaluate(`(() => {
    window.__tv.host.scrollLeft = 240;
    window.__tv.mount(window.__tv.projectB);
  })()`);
  for (let i = 0; i < 30; i++) {
    const st = await edge.evaluate(`window.__tv.getTrackCacheStats()`);
    if (st.waves >= 1 && (!hasVideo || st.thumbs >= 1)) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  const afterB = await edge.evaluate(`({
    scrollLeft: window.__tv.host.scrollLeft,
    subRowExists: Boolean(document.querySelector('[data-role="subtitles-ref"]')),
    stats: window.__tv.getTrackCacheStats(),
  })`);
  assert.equal(afterB.scrollLeft, 0, "切換專案應重設捲動位置至起點");
  assert.equal(afterB.subRowExists, false, "無 p.subtitles 時不應渲染字幕帶");
  assert.equal(afterB.stats.waves, 1, "切換至作品乙後應僅保留作品乙的 1 筆波形快取（作品甲已回收）");

  // 切到空軌專案 C：所有縮圖與波形快取須自動回收歸零
  await edge.evaluate(`window.__tv.mount(window.__tv.projectEmpty)`);
  await new Promise((r) => setTimeout(r, 150));
  const afterEmpty = await edge.evaluate(`({
    emptyVisible: Boolean(document.querySelector('[data-role="empty-tracks"]')),
    stats: window.__tv.getTrackCacheStats(),
  })`);
  assert.equal(afterEmpty.emptyVisible, true);
  assert.equal(afterEmpty.stats.thumbs, 0, "切至空軌專案後影片縮圖快取應全數回收");
  assert.equal(afterEmpty.stats.waves, 0, "切至空軌專案後音訊波形快取應全數回收");
  assert.equal(afterEmpty.stats.pendingVideoUrls, 0);
  assert.equal(afterEmpty.stats.queuedAudioUrls, 0);

  // 再重載作品甲並呼叫 clearTrackCache 確認完全釋放
  await edge.evaluate(`(() => {
    window.__tv.mount(window.__tv.projectA);
    window.__tv.clearTrackCache();
  })()`);
  const afterClear = await edge.evaluate(`window.__tv.getTrackCacheStats()`);
  assert.equal(afterClear.thumbs, 0);
  assert.equal(afterClear.waves, 0);

  assert.deepEqual(exceptions, [], `瀏覽器執行期間不應有例外：${exceptions.join("; ")}`);
});
