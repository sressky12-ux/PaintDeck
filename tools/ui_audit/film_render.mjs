import { spawn, execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, readdirSync } from "node:fs";
import net from "node:net";
import assert from "node:assert/strict";
mkdirSync("work", { recursive: true });
const base = mkdtempSync(resolve("work/film-render-"));
console.log(base);
const run = (bin, ...args) =>
  execFileSync(bin, ["-v", "error", ...args], { cwd: base, windowsHide: true, maxBuffer: 32 * 1024 * 1024 });
for (const [name, color, ratio] of [
  ["blue", "blue", "180x320"],
  ["red", "red", "320x180"],
  ["white", "white", "320x180"],
]) {
  run(
    "ffmpeg",
    "-f",
    "lavfi",
    "-i",
    "color=" + color + ":size=" + ratio + ":rate=30000/1001:d=2",
    "-vf",
    "select='if(lt(t,1),1,not(mod(n,2)))'",
    "-fps_mode",
    "vfr",
    "-c:v",
    "libx264",
    name + ".mp4",
  );
}
for (const sub of ["data", "fake/input", "fake/models", "fake/custom_nodes"])
  mkdirSync(base + "/" + sub, { recursive: true });
const test = net.createServer();
await new Promise((r) => test.listen(0, "127.0.0.1", r));
const port = test.address().port;
await new Promise((r) => test.close(r));
const child = spawn("src-tauri/target/debug/anima-server.exe", [], {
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
try {
  for (let i = 0; i < 60; i++) {
    try {
      if ((await fetch(url + "/static/film.html")).ok) break;
    } catch {}
    await new Promise((r) => setTimeout(r, 100));
  }
  const plan = {
    height: 1080,
    clips: [0, 1].map((file, i) => ({
      file,
      start: 5,
      sharpen: i ? 25 : 45,
      frames: i ? 22 : 17,
      volume: 1,
      zoom: [100, 100],
      fade: 0,
    })),
    layers: [{ file: 2, start: 9, offset: 7, frames: 14, x: 0, y: 0, width: 40, opacity: 1, volume: 0 }],
  };
  async function render(p) {
    const form = new FormData();
    form.append("plan", JSON.stringify(p));
    for (const color of ["blue", "red", "white"])
      form.append("file", new Blob([readFileSync(base + "/" + color + ".mp4")]), "clip");
    return fetch(url + "/api/film/render", { method: "POST", body: form });
  }
  const response = await render(plan);
  if (!response.ok) throw Error(await response.text());
  assert.equal(response.headers.get("x-paintdeck-sharpen"), "on");
  writeFileSync(base + "/out.mp4", new Uint8Array(await response.arrayBuffer()));
  const meta = JSON.parse(run("ffprobe", "-show_streams", "-of", "json", "out.mp4"));
  const [v, a] = meta.streams;
  assert.equal(+v.nb_frames, 39);
  assert.equal(v.height, 1080);
  assert.equal(a.sample_rate, "48000");
  assert(Math.abs(+a.duration - 39 / 24) < 0.001);
  const rgb = run(
    "ffmpeg",
    "-i",
    "out.mp4",
    "-vf",
    "scale=32:18",
    "-pix_fmt",
    "rgb24",
    "-f",
    "rawvideo",
    "pipe:1",
  );
  for (let n = 0; n < 39; n++) {
    const pix = (x, y) => [...rgb.subarray((n * 576 + 32 * y + x) * 3, (n * 576 + 32 * y + x) * 3 + 3)];
    const center = pix(16, 9),
      corner = pix(4, 3);
    assert(center[n < 17 ? 2 : 0] > 200, "剪點錯位 " + n + " " + center);
    assert.equal(
      corner.every((x) => x > 230),
      n >= 9 && n < 23,
      "疊影範圍錯位 " + n + " " + corner,
    );
  }
  const invalidSharpen = await render({ ...plan, clips: [{ ...plan.clips[0], sharpen: 99 }] });
  assert.equal(invalidSharpen.status, 400);
  assert.match(await invalidSharpen.text(), /銳化/);
  const bad = await render({ ...plan, clips: [{ ...plan.clips[0], file: 8 }] });
  assert.equal(bad.status, 400);
  await bad.text();
  assert(!readdirSync(base + "/data").some((n) => n.startsWith("film-")));
  console.log("PASS 1080p VFR 39 幀，17 幀換鏡，疊影 [9,23)，無聲軌、錯誤索引及暫存清理");
} finally {
  child.kill();
}
