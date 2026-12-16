// 多軌離線輸出實測：node tools/ui_audit/film_tracks_render.mjs
// 需先 cargo build --no-default-features --bin anima-server。素材全由 ffmpeg 色塊／正弦波自建。
import { spawn, execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { mkdirSync, mkdtempSync, writeFileSync, readFileSync, readdirSync } from "node:fs";
import net from "node:net";
import assert from "node:assert/strict";

const root = resolve(process.env.FILM_WORK || "work/tracks-1216/opus");
mkdirSync(root, { recursive: true });
const base = mkdtempSync(root + "/render-");
console.log(base);
const run = (bin, ...args) =>
  execFileSync(bin, ["-v", "error", ...args], { cwd: base, windowsHide: true, maxBuffer: 256 * 1024 * 1024 });
const lavfi = (out, ...args) => run("ffmpeg", "-y", ...args, out);
// 主片：紅 48 格＋440 Hz
lavfi("main.mp4", "-f", "lavfi", "-i", "color=red:s=320x180:r=24:d=2", "-f", "lavfi", "-i", "sine=f=440:r=48000:d=2", "-shortest", "-c:v", "libx264", "-c:a", "aac");
// 灰階遞增：第 N 格亮度 N*4（全範圍），驗變速取格
lavfi("ramp.mp4", "-f", "lavfi", "-i", "color=black:s=320x180:r=24:d=3", "-vf", "format=gray,geq=lum='16+N*4',format=yuv420p", "-c:v", "libx264", "-crf", "0");
lavfi("blue.mp4", "-f", "lavfi", "-i", "color=blue:s=320x180:r=30000/1001:d=4", "-c:v", "libx264");
lavfi("green.mp4", "-f", "lavfi", "-i", "color=0x00ff00:s=320x180:r=24:d=2", "-c:v", "libx264");
lavfi("voice.wav", "-f", "lavfi", "-i", "sine=f=880:r=44100:d=3");
// 字卡（全畫面，中上黃塊）與字幕字帶（白）
lavfi("caption.png", "-f", "lavfi", "-i", "color=yellow:s=320x180,format=rgba,geq=r='255':g='255':b='0':a='if(lt(Y,50)*gt(X,170)*lt(X,260),255,0)'", "-frames:v", "1");
lavfi("band.png", "-f", "lavfi", "-i", "color=white:s=320x45,format=rgba", "-frames:v", "1");
const files = ["main.mp4", "ramp.mp4", "blue.mp4", "green.mp4", "voice.wav", "caption.png", "band.png"];

const clip = (o) => ({ offset: 0, volume: 0, opacity: 1, x: 0, y: 0, width: 50, rate: 1, fade: 0, keys: [], ...o });
const plan = {
  height: 720,
  clips: [{ file: 0, start: 0, frames: 48, volume: 1, zoom: [100, 100], fade: 0, caption: 5, grade: { saturation: 0 } }],
  layers: [],
  music: null,
  tracks: [
    {
      kind: "video",
      muted: false,
      hidden: false,
      clips: [
        clip({ file: 1, start: 12, frames: 24, rate: 2 }),
        clip({
          file: 3,
          start: 48,
          frames: 24,
          keys: [
            { at: 0, x: 0, y: 0, width: 20, opacity: 1, volume: 0 },
            { at: 23, x: 50, y: 0, width: 50, opacity: 1, volume: 0 },
          ],
        }),
      ],
    },
    {
      kind: "video",
      muted: true,
      hidden: false,
      clips: [
        clip({
          file: 2,
          start: 0,
          frames: 72,
          x: 50,
          y: 50,
          keys: [
            { at: 0, x: 50, y: 50, width: 50, opacity: 1, volume: 1 },
            { at: 71, x: 50, y: 50, width: 50, opacity: 0, volume: 1 },
          ],
        }),
      ],
    },
    { kind: "audio", muted: false, hidden: false, clips: [clip({ file: 4, start: 60, frames: 24, volume: 1, rate: 0.5, fade: 6 })] },
    { kind: "video", muted: true, hidden: true, clips: [clip({ start: 90, frames: 6 })] },
  ],
  subtitles: [{ file: 6, start: 30, frames: 10 }],
};
const port = await new Promise((r) => {
  const s = net.createServer().listen(0, "127.0.0.1", () => {
    const p = s.address().port;
    s.close(() => r(p));
  });
});
for (const sub of ["data", "fake/input", "fake/models", "fake/custom_nodes"]) mkdirSync(base + "/" + sub, { recursive: true });
const child = spawn(resolve("src-tauri/target/debug/anima-server.exe"), [], {
  windowsHide: true,
  env: {
    ...process.env,
    ANIMA_PORT: String(port),
    ANIMA_ROOT: base,
    COMFY_ROOT: base + "/fake",
    COMFY_URL: "http://127.0.0.1:1",
    ANIMA_WEB: resolve("ui"),
    ANIMA_RES: resolve("resources"),
  },
});
const url = "http://127.0.0.1:" + port;
async function render(p, list = files) {
  const form = new FormData();
  form.append("plan", JSON.stringify(p));
  for (const f of list) form.append("file", new Blob([readFileSync(base + "/" + f)]), "media");
  return fetch(url + "/api/film/render", { method: "POST", body: form });
}
try {
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(url + "/static/film.html")).ok) break;
    } catch {}
    await new Promise((r) => setTimeout(r, 100));
  }
  const t0 = Date.now();
  const response = await render(plan);
  if (!response.ok) throw Error(await response.text());
  assert.match(response.headers.get("x-paintdeck-film"), /tracks/);
  writeFileSync(base + "/out.mp4", new Uint8Array(await response.arrayBuffer()));
  console.log("render ms", Date.now() - t0);
  const meta = JSON.parse(run("ffprobe", "-count_frames", "-show_streams", "-of", "json", "out.mp4"));
  const v = meta.streams.find((s) => s.codec_type === "video"),
    a = meta.streams.find((s) => s.codec_type === "audio");
  assert.equal(+v.nb_read_frames, 96, "總長＝最長軌尾");
  assert.equal(v.height, 720);
  assert(Math.abs(+a.duration - 4) < 0.03, "音訊長度 " + a.duration);
  // 完整解碼
  run("ffmpeg", "-i", "out.mp4", "-f", "null", "-");
  const W = 64,
    H = 36;
  const rgb = run("ffmpeg", "-i", "out.mp4", "-vf", `scale=${W}:${H}:flags=area`, "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1");
  const px = (n, x, y) => [...rgb.subarray((n * W * H + y * W + x) * 3, (n * W * H + y * W + x) * 3 + 3)];
  const near = (got, want, tol, msg) =>
    assert(
      got.every((v, i) => Math.abs(v - want[i]) <= tol),
      msg + " got " + got + " want " + want,
    );
  // 調色：紅色飽和度 0 → 約 (54,54,54)
  near(px(5, 8, 12), [54, 54, 54], 14, "主片去飽和");
  // 字卡黃塊在第 5 格，第 35 格讓位給字幕
  near(px(5, 42, 4), [255, 255, 0], 40, "字卡");
  near(px(35, 42, 4), [54, 54, 54], 14, "字幕同格時字卡讓位");
  near(px(35, 32, 33), [255, 255, 255], 20, "字幕在最上層");
  near(px(41, 16, 33), [54, 54, 54], 30, "字幕結束");
  // 變速 2 倍：時間軸第 12+L 格取素材 floor(2L)，亮度 16+4*floor(2L)
  for (const L of [0, 3, 10, 23]) {
    const want = 16 + 4 * Math.floor(2 * L);
    const got = px(12 + L, 8, 8);
    assert(Math.abs(got[0] - want) <= 6 && Math.abs(got[0] - got[2]) <= 6, "變速取格 L=" + L + " got " + got + " want " + want);
  }
  near(px(36, 8, 8), [54, 54, 54], 14, "第一軌片段結束");
  // 第二軌（下層）：右下藍框透明度 1→0 線性
  for (const k of [0, 30, 47]) {
    const o = 1 - k / 71;
    near(px(k, 48, 22), [54 * (1 - o), 54 * (1 - o), 54 * (1 - o) + 255 * o], 22, "藍框透明度 " + k);
  }
  for (const k of [50, 70]) {
    const o = 1 - k / 71;
    near(px(k, 48, 22), [0, 0, 255 * o], 22, "主片後黑底上的藍框 " + k);
  }
  // 第一軌（上層）綠框寬度 20→50%、x 0→50%
  near(px(48, 4, 2), [0, 255, 0], 40, "綠框起點");
  near(px(48, 20, 10), [0, 0, 0], 30, "綠框起點外為黑");
  near(px(71, 48, 8), [0, 255, 0], 40, "綠框終點");
  near(px(71, 4, 2), [0, 0, 0], 30, "綠框終點外為黑");
  // 綠框在右下藍框之上
  near(px(71, 40, 16), [0, 255, 0], 40, "上層軌蓋住下層");
  near(px(80, 32, 18), [0, 0, 0], 8, "主片後空白填黑");
  near(px(95, 32, 18), [0, 0, 0], 8, "隱藏軌只撐長度");
  // 聲音：主片 440 Hz、音訊軌 0.5 倍速仍為 880 Hz、淡入淡出、其餘靜音
  const pcm = run("ffmpeg", "-i", "out.mp4", "-ac", "1", "-ar", "48000", "-f", "s16le", "pipe:1");
  const s = new Int16Array(pcm.buffer, pcm.byteOffset, pcm.length / 2);
  const rms = (k) => {
    let t = 0;
    for (let i = k * 2000; i < (k + 1) * 2000; i++) t += (s[i] / 32768) ** 2;
    return Math.sqrt(t / 2000);
  };
  const hz = (k) => {
    let z = 0;
    for (let i = k * 2000 + 1; i < (k + 1) * 2000; i++) if ((s[i - 1] < 0) !== (s[i] < 0)) z++;
    return (z / 2) * 24;
  };
  const loud = rms(20);
  assert(loud > 0.05, "主片有聲 " + loud);
  assert(Math.abs(hz(20) - 440) < 30, "主片音高 " + hz(20));
  for (const k of [50, 58, 88, 94]) assert(rms(k) < 0.002, "靜音區 " + k + " " + rms(k));
  assert(rms(60) < 0.03, "淡入起點 " + rms(60));
  assert(rms(70) > 0.05, "音訊軌主體 " + rms(70));
  assert(rms(63) > rms(61) && rms(63) < rms(70), "淡入遞增");
  assert(rms(83) < 0.03, "淡出終點 " + rms(83));
  assert(Math.abs(hz(70) - 880) < 40, "變速不變調 " + hz(70));
  // 舊專案（無 tracks）仍可輸出且長度為主片
  const legacy = await render({ height: 720, clips: [{ file: 0, start: 0, frames: 30, volume: 1, zoom: [100, 120], fade: 3, caption: null }], layers: [], music: null }, ["main.mp4"]);
  assert(legacy.ok, await legacy.clone().text());
  writeFileSync(base + "/legacy.mp4", new Uint8Array(await legacy.arrayBuffer()));
  assert.equal(+JSON.parse(run("ffprobe", "-count_frames", "-show_streams", "-select_streams", "v", "-of", "json", "legacy.mp4")).streams[0].nb_read_frames, 30);
  // 錯誤：重疊、音訊軌放無聲素材、缺素材
  const bad = async (p, re, list) => {
    const r = await render(p, list);
    assert.equal(r.status, 400);
    assert.match(await r.text(), re);
  };
  const overlap = structuredClone(plan);
  overlap.tracks[0].clips[1].start = 30;
  await bad(overlap, /重疊/);
  const silent = structuredClone(plan);
  silent.tracks[2].clips[0].file = 3;
  await bad(silent, /沒有聲音/);
  const missing = structuredClone(plan);
  delete missing.tracks[0].clips[0].file;
  await bad(missing, /缺少素材/);
  const subs = structuredClone(plan);
  subs.subtitles.push({ file: 6, start: 35, frames: 4 });
  await bad(subs, /字幕/);
  assert(!readdirSync(base + "/data").some((n) => n.startsWith("film-")), "暫存清理");
  console.log("PASS 多軌 96 格：變速取格、關鍵影格位置寬度透明度、層次、主片後黑底、隱藏軌撐長、調色、字幕優先、440 Hz／880 Hz 不變調、淡化、錯誤擋下");
} finally {
  child.kill();
}
