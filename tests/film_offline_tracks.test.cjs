// 多軌、獨立字幕、調色的離線輸出清單（offline.js manifest），規則沿用 tracks.js／finish.js。
const test = require("node:test");
const assert = require("node:assert/strict");

// 最小畫布替身：記錄字幕畫布尺寸與繪製行
const drawn = [];
globalThis.document = {
  createElement() {
    const c = {
      width: 0,
      height: 0,
      getContext: () => ({
        scale() {},
        translate(x, y) {
          c.dy = y;
        },
        strokeText() {},
        fillText(t, x, y) {
          (c.lines ||= []).push([t, y]);
        },
      }),
      toBlob(cb) {
        drawn.push(c);
        cb(new Blob(["png"]));
      },
    };
    return c;
  },
};

function project() {
  const assets = [
    { id: "v", name: "v.mp4", length: 120 },
    { id: "b", name: "b.mp4", length: 200 },
    { id: "s", name: "voice.wav", length: 96, kind: "audio" },
  ];
  return {
    schemaVersion: 1,
    id: "p",
    title: "多軌",
    fps: 24,
    shots: [{ id: 0, title: "一", prompt: "", take: 0, length: 120, link: null, asset: "v", assets }],
    clips: [{ clipId: "c0", id: 0, in: 0, out: 48, volume: 1, caption: "字卡", grade: { brightness: 1.2, contrast: 1, saturation: 0.5 } }],
    tracks: [
      {
        id: "t1",
        name: "畫中畫",
        kind: "video",
        locked: false,
        muted: false,
        hidden: false,
        clips: [
          { id: "a", name: "b", asset: "b", start: 30, offset: 10, frames: 60, rate: 2, fade: 6, x: 0, y: 0, width: 40, opacity: 1, volume: 0.5,
            keys: [{ at: 0, x: 0, y: 0, width: 40, opacity: 1, volume: 0.5 }, { at: 59, x: 50, y: 10, width: 50, opacity: 0.2, volume: 0 }] },
        ],
      },
      { id: "t2", name: "旁白", kind: "audio", locked: true, muted: false, hidden: false,
        clips: [{ id: "s1", name: "voice", asset: "s", start: 0, offset: 0, frames: 96, rate: 1, fade: 0, x: 0, y: 0, width: 100, opacity: 1, volume: 1, keys: [] }] },
      { id: "t3", name: "停用", kind: "video", locked: false, muted: true, hidden: true,
        clips: [{ id: "h", name: "v", asset: "v", start: 100, offset: 0, frames: 20, rate: 1, fade: 0, x: 0, y: 0, width: 100, opacity: 1, volume: 1, keys: [] }] },
    ],
    subtitles: [
      { start: 0, frames: 24, text: "第一行\n第二行" },
      { start: 40, frames: 20, text: "單行" },
    ],
  };
}

test("多軌清單：素材去重、隱藏靜音不上傳、軌道順序與關鍵影格保留", async () => {
  const { manifest } = await import("../ui/js/film/offline.js");
  const reads = [];
  const { plan, files } = await manifest(project(), 720, (k) => (reads.push(k), new Blob([k])));
  assert.deepEqual(reads, ["v", "b", "s"]);
  assert.equal(plan.tracks.length, 3);
  assert.deepEqual(plan.tracks.map((t) => t.kind), ["video", "audio", "video"]);
  const [pip] = plan.tracks[0].clips;
  assert.equal(pip.rate, 2);
  assert.equal(pip.keys.length, 2);
  assert.equal(pip.keys[1].x, 50);
  assert.equal(plan.tracks[0].hidden, false);
  // 隱藏＋靜音片段只留時間，沒有素材
  assert.equal(plan.tracks[2].clips[0].file, undefined);
  assert.equal(plan.tracks[2].clips[0].start, 100);
  assert.deepEqual(plan.clips[0].grade, { brightness: 1.2, contrast: 1, saturation: 0.5 });
  // 字卡 1 張＋字幕 2 張（字帶 1280×180，雙行行距 54）
  assert.equal(plan.subtitles.length, 2);
  assert.deepEqual(plan.subtitles.map(({ start, frames }) => [start, frames]), [[0, 24], [40, 20]]);
  assert.equal(files.length, 3 + 1 + 2);
  const band = drawn.at(-2);
  assert.deepEqual([band.width, band.height, band.dy], [1280, 180, -540]);
  assert.deepEqual(band.lines, [["第一行", 606], ["第二行", 660]]);
});

test("主片聲音剪點：單鏡和停用不寫入；多鏡傳入毫秒值", async () => {
  const { manifest } = await import("../ui/js/film/offline.js");
  const p=project(), render=()=>manifest(p,720,k=>new Blob([k]));
  p.seamMs=5;
  assert.equal((await render()).plan.seam_ms,undefined);
  p.clips.push({...p.clips[0],clipId:"c2",in:60,out:92});
  assert.equal((await render()).plan.seam_ms,5);
  p.seamMs=0;
  assert.equal((await render()).plan.seam_ms,undefined);
  p.seamMs=50;
  await assert.rejects(render(),/剪點淡化/);
});
test("剪點淡化遇到舊後端，不能拿沒有淡化的成片冒充",async()=>{
  const {renderMP4}=await import("../ui/js/film/offline.js");
  const p=project(),orig=globalThis.fetch;
  p.seamMs=3;p.clips.push({...p.clips[0],clipId:"c2",in:64,out:92});
  try {
    globalThis.fetch=async()=>new Response(new Blob(["test"]),{headers:{"x-paintdeck-film":"tracks,subtitles,grade"}});
    await assert.rejects(renderMP4(p,720,k=>new Blob([k])),/剪點淡化/);
  } finally {globalThis.fetch=orig}
});
test("舊專案沒有 tracks／subtitles／grade 時清單不變", async () => {
  const { manifest } = await import("../ui/js/film/offline.js");
  const p = project();
  delete p.tracks;
  delete p.subtitles;
  delete p.clips[0].grade;
  p.clips[0].caption = "";
  const { plan } = await manifest(p, 720, () => new Blob(["x"]));
  assert.deepEqual(Object.keys(plan).sort(), ["clips", "height", "layers"]);
  assert.equal(plan.clips[0].grade, undefined);
  // 中性調色不送出
  p.clips[0].grade = { brightness: 1, contrast: 1, saturation: 1 };
  assert.equal((await manifest(p, 720, () => new Blob(["x"]))).plan.clips[0].grade, undefined);
});

test("同軌重疊、超出素材、字幕三行與調色越界都擋下", async () => {
  const { manifest } = await import("../ui/js/film/offline.js");
  const read = () => new Blob(["x"]);
  let p = project();
  p.tracks[0].clips.push({ ...p.tracks[0].clips[0], id: "a2", start: 50, keys: [] });
  await assert.rejects(manifest(p, 720, read), /重疊/);
  p = project();
  p.tracks[0].clips[0].frames = 100; // 2 倍速需 200 格，offset 10 超出 200
  p.tracks[0].clips[0].keys = [];
  await assert.rejects(manifest(p, 720, read));
  p = project();
  p.subtitles[0].text = "一\n二\n三";
  await assert.rejects(manifest(p, 720, read), /兩行/);
  p = project();
  p.clips[0].grade.saturation = 3;
  await assert.rejects(manifest(p, 720, read), /調色/);
});
