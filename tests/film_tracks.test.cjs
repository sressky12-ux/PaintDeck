const test = require("node:test"),
  assert = require("node:assert/strict");
async function setup() {
  const core = await import("../ui/js/film/project.js"),
    m = await import("../ui/js/film/tracks.js");
  const p = core.create("實剪"),
    a = { name: "風", id: "wind", length: 240 };
  p.shots[0].assets = [a];
  const t = m.newTrack("video", "近景"),
    c = m.newClip(a, 12);
  t.clips.push(c);
  p.tracks = [t];
  return { ...core, ...m, p, c, t, edit: (x) => m.editTracks(p, x) };
}
test("主片結束後保留自由軌，備份還原重映射素材", async () => {
  const { p, duration, validate } = await setup();
  const { pack, unpack } = await import("../ui/js/film/archive.js");
  const { project: r, blobs } = await unpack(await pack(p, () => new Blob(["fixture"])));
  assert.equal(duration(r), 252);
  validate(r);
  assert.notEqual(r.tracks[0].clips[0].asset, "wind");
  assert.ok(blobs.has(r.tracks[0].clips[0].asset));
  delete p.tracks;
  assert.equal(duration(validate(p)), 120);
});
test("變速再分割，邊界保留位置與音量", async () => {
  const { p, c, edit, sample, retime, values } = await setup();
  c.keys = [
    { at: 0, ...values(c, 0), volume: 0 },
    { at: 239, ...values(c, 0), volume: 1 },
  ];
  const v = retime(c, 1.5);
  edit({ type: "replace", id: c.id, clip: v });
  edit({ type: "split", id: c.id, frame: 93 });
  const [l, r] = p.tracks[0].clips;
  assert.equal(l.frames, 81);
  assert.equal(r.frames, 79);
  assert.equal(r.offset, 121);
  assert.equal(sample(l, 93), null);
  assert.equal(sample(v, 93).volume, sample(r, 93).volume);
  assert.equal(sample(l, 92).volume, sample(v, 92).volume);
});
test("多選遇鎖軌、同軌重疊完全回復", async () => {
  const { p, t, c, newTrack, edit, id } = await setup();
  const b = newTrack("video", "遠景"),
    x = { ...c, id: id() };
  b.clips.push(x);
  p.tracks.push(b);
  b.locked = true;
  assert.throws(() => edit({ type: "move", ids: [c.id, x.id], delta: 3 }), /鎖/);
  assert.equal(p.tracks[0].clips[0].start, 12);
  b.locked = false;
  assert.throws(() => edit({ type: "move", ids: [x.id], delta: 0, trackId: t.id }), /重疊/);
  edit({ type: "move", ids: [x.id], delta: 240, trackId: t.id });
  assert.equal(p.tracks[0].clips.length, 2);
});
test("裁切、淡出、複製和波紋刪除", async () => {
  const { p, c, edit, sample } = await setup();
  c.fade = 8;
  edit({ type: "trim", id: c.id, edge: "left", delta: 10 });
  const [copy] = edit({ type: "duplicate", ids: [c.id] });
  edit({ type: "ripple", ids: [c.id] });
  const r = p.tracks[0].clips[0];
  assert.deepEqual([r.id, r.start, r.frames, r.offset], [copy, 22, 230, 10]);
  assert.equal(sample(r, 251).volume, 0);
  assert.equal(sample(r, 30).opacity, 1);
  assert.throws(() => edit({ type: "trim", id: r.id, edge: "right", delta: 1 }));
});
test("音訊不得當影像，非法關鍵格拒絕載入", async () => {
  const { validate, p, c, values } = await setup();
  p.shots[0].assets[0].kind = "audio";
  assert.throws(() => validate(p));
  p.tracks[0].kind = "audio";
  validate(p);
  c.keys = [{ at: 240, ...values(c, 0) }];
  assert.throws(() => validate(p));
});
test("SRT / VTT 兩行、非整秒、邊界、重疊與超長字幕", async () => {
  const { decodeSubtitles, encodeSubtitles } = await import("../ui/js/film/finish.js");
  const cues = decodeSubtitles("WEBVTT\n\n00:00.042 --> 00:01.000\n風\n港\n\n00:01.000 --> 00:02.000\n潮", 48);
  assert.equal(cues[0].start, 1);
  assert.equal(cues[0].frames, 23);
  assert.deepEqual(decodeSubtitles(encodeSubtitles(cues), 48), cues);
  assert.throws(() => decodeSubtitles(encodeSubtitles(cues), 47));
  assert.throws(() => decodeSubtitles(encodeSubtitles([...cues, ...cues]), 48));
  assert.throws(() => decodeSubtitles("00:00.000 --> 00:01.000\n" + "潮".repeat(81), 24));
});
test("調色限定數值及範圍，不能插入濾鏡字串", async () => {
  const { validate, p } = await setup();
  const g = (p.clips[0].grade = { brightness: 0.5, saturation: 0, contrast: 1.5 });
  validate(p);
  g.saturation = "1";
  assert.throws(() => validate(p));
  g.saturation = 2.01;
  assert.throws(() => validate(p));
});
test("全片預檢逐鏡說明，Tela 可拍 124 格，Comfy 前鏡無素材須等待", async () => {
  const { reviewShots } = await import("../ui/js/film/directing.js");
  const { create } = await setup(),
    p = create("潮風", [
      { id: 1, title: "碼頭", prompt: "日出", length: 124, setup: { engine: "tela" } },
      { id: 2, title: "船上", prompt: "回頭", length: 120, link: "1:0:124" },
      { id: 3, title: "雨", prompt: "", length: 120 },
    ]);
  const result = reviewShots(p, { online: true }, { available: true });
  assert.equal(result[0].ready, true);
  assert.match(result[1].note, /前鏡/);
  assert.match(result[2].note, /提示詞/);
  assert.equal(result[2].at, 244);
});
test("換景門檻、最小間距、取局部峰值", async () => {
  const { cutPoints, difference, fingerprint } = await import("../ui/js/film/directing.js");
  const a = fingerprint(new Uint8Array(12)),
    b = fingerprint(new Uint8Array(12).fill(255));
  assert.equal(difference(a, b), 1);
  assert.equal(difference(a, a), 0);
  const scores = Array(88).fill(0);
  scores[2] = 1;
  scores[18] = 0.5;
  scores[25] = 0.9;
  scores[60] = 0.8;
  scores[85] = 1;
  assert.deepEqual(cutPoints(scores, 0.36, 12), [25, 60]);
});
test("字幕音量避讓自動併近句，僅改音量", async () => {
  const { duck, c, sample } = await setup();
  const x = duck(c, [
    { start: 32, frames: 12 },
    { start: 48, frames: 15 },
  ]);
  assert.equal(x.keys.length, 4);
  assert.equal(sample(x, 15).volume, 1);
  assert.equal(sample(x, 46).volume, 0.3);
  assert.equal(sample(x, 69).volume, 1);
  assert.equal(sample(x, 48).opacity, 1);
  assert.throws(() => duck(x, []));
});
test("交叉淡化讓頂層退場、底層保持，聲音線性銜接", async () => {
  const { c, p, newTrack, id, dissolve, sample, validate } = await setup();
  const t = newTrack("video", "底");
  const b = { ...c, id: id(), start: 221 };
  t.clips.push(b);
  p.tracks.push(t);
  dissolve(p, [b.id, c.id]);
  validate(p);
  assert.equal(sample(c, 236).opacity, 0.5);
  assert.equal(sample(b, 236).opacity, 1);
  assert.equal(sample(c, 236).volume + sample(b, 236).volume, 1);
  assert.equal(sample(c, 251).volume, 0);
  assert.equal(sample(b, 251).volume, 1);
});
test("片尾重拍在上限內換種子，有動作就停止，取消後不再送出", async () => {
  const { retakes } = await import("../ui/js/film/retakes.js");
  const controller = new AbortController(),
    kept = [];
  const plan = {
    signal: controller.signal,
    limit: 3,
    request: { seed: 42, ticket: "a" },
    submit: async () => {},
    receive: (q) => q.seed,
    measure: (n) => Array(5).fill(n === 43 ? 5 : 0.1),
    keep: (q) => kept.push(q.seed),
  };
  await retakes(plan);
  assert.deepEqual(kept, [42, 43]);
  kept.length = 0;
  await retakes({ ...plan, limit: 1, measure: () => Array(5).fill(0.1) });
  assert.deepEqual(kept, [42, 43]);
  await assert.rejects(retakes({ ...plan, submit: () => controller.abort() }), { name: "AbortError" });
  assert.deepEqual(kept, [42, 43]);
  await assert.rejects(retakes({ ...plan, limit: 4 }), /上限/);
});
test("場記只進拍攝快照，道具參考可開關並隨備份還原", async () => {
  const { create } = await setup(),
    p = create("道具");
  const { snapshotRecipe } = await import("../ui/js/film/recipe.js");
  const { pack, unpack } = await import("../ui/js/film/archive.js");
  const { enabledRefs, referencePrompt } = await import("../ui/js/film/continuity.js");
  const s = p.shots[0];
  s.slate = "右側一支紅髮夾";
  s.prop = "h3_abcdef.png";
  assert.ok(!referencePrompt(s, []).includes(s.slate));
  assert.equal(snapshotRecipe(s, {}, null).shot.slate, s.slate);
  const r = await unpack(await pack(p, null, () => new Blob(["photo"])), () => "h3_123.png");
  assert.deepEqual(enabledRefs(r.project.shots[0]), ["h3_123.png"]);
  s.propOff = true;
  assert.deepEqual(enabledRefs(s), []);
});
