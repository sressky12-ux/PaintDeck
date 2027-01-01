const test = require("node:test");
const assert = require("node:assert/strict");
const core = import("../ui/js/film/project.js");

test("分割保留來源範圍、音量和字幕，兩片有獨立 ID", async () => {
  const { create, split, validate, sum } = await core;
  const p = create("片");
  Object.assign(p.clips[0], { in: 12, volume: 0.3, caption: "風聲" });
  split(p, 0, 40);
  assert.equal(sum(p.clips), 108);
  assert.deepEqual(
    p.clips.map((c) => [c.in, c.out]),
    [
      [12, 52],
      [52, 120],
    ],
  );
  assert.equal(p.clips[1].caption, "風聲");
  assert.equal(p.clips[1].volume, 0.3);
  assert.notEqual(p.clips[0].clipId, p.clips[1].clipId);
  assert.deepEqual(validate(JSON.parse(JSON.stringify(p))), p);
  for (const pos of [0, -1, 0.5, 40, 41]) assert.throws(() => split(p, 0, pos));
});
test("短版本拒絕套用到分割鏡頭，足長版本保留剪點", async () => {
  const { create, split, adopt } = await core;
  const p = create("片");
  split(p, 0, 30);
  const old = structuredClone(p);
  assert.throws(() => adopt(p, p.shots[0], { id: "B", length: 119 }));
  assert.deepEqual(p, old);
  adopt(p, p.shots[0], { id: "C", length: 129 });
  assert.deepEqual(p.clips, old.clips);
  assert.equal(p.shots[0].asset, "C");
});
test("舊鏈另存只留拍攝資料，不把舊 ID、結果或任務狀態送出", async () => {
  const { fromLegacy, draft } = await core;
  const src = {
    id: "old",
    title: "片",
    first: "a.png",
    segments: [
      { text: "甲", secs: 5, selected_take: "t", files: { end: "a.mp4" } },
      { text: "乙", secs: 15, last: "b.png" },
    ],
  };
  const original = structuredClone(src),
    p = fromLegacy(src, true),
    next = draft(p, 0);
  assert.deepEqual(src, original);
  assert.notEqual(p.id, src.id);
  assert.equal(next.id, undefined);
  assert.equal(next.first, "a.png");
  assert.equal(next.segments[1].last, "b.png");
  assert.equal(next.segments[0].files, undefined);
  assert.equal(p.shots[0].origin.file, "a.mp4");
  p.shots[0].length += 24;
  p.clips[0].out += 24;
  assert.throws(() => draft(p, 0), /接續/);
  assert.equal(draft(p, 1, true).segments.length, 1);
});
test("不默默截短舊案，任何長度都照填送出，空詞與超出節點範圍才擋", async () => {
  const { fromLegacy, draft } = await core;
  for (const [seconds, video] of [
    [151, "甲"],
    [5, "  "],
  ]) {
    const p = fromLegacy({ title: "片", segments: [{ seconds, video }] }, false);
    assert.equal(p.shots[0].length, seconds * 24);
    assert.throws(() => draft(p, 0));
  }
  for (const seconds of [4, 5.5, 16]) {
    const p = fromLegacy({ title: "片", segments: [{ seconds, video: "甲" }] }, false);
    assert.equal(draft(p, 0, true).segments[0].secs, seconds);
  }
  assert.throws(() => fromLegacy({ segments: [] }, false));
});
test("ComfyUI 引擎：尺寸、取樣、CFG、節點開關與改值照填送出，沒動過就不出現", async () => {
  const { localRequest } = await import("../ui/js/film/local.js");
  const send = (setup) => localRequest({ segments: [{ secs: 7.25, text: "x" }] }, {}, "id", false, { setup }).params;
  const plain = send({});
  for (const k of ["size", "cfg", "negative", "shift_video", "disable", "overrides", "silent"]) assert.equal(plain[k], undefined, k);
  assert.equal(plain.scheduler, "simple");
  const h3 = { size: "608x1088", scheduler: "beta", cfg: 3, negative: "blurry", shift_video: 9, disable: ["SaveImage"], overrides: [{ class: "BasicScheduler", inputs: { steps: 12 } }] };
  const p = send({ silent: true, sampler: "dpmpp_2m", h3 });
  for (const [k, v] of Object.entries(h3)) assert.deepEqual(p[k], v, k);
  assert.deepEqual([p.seconds, p.sampler, p.silent], [7.25, "dpmpp_2m", true]);
  assert.throws(() => send({ h3: { size: "600x600" } }), /32/);
});
test("匯入別人的作品：自訂旗標與節點調整先關閉，連舊版本配方一起", async () => {
  const { pack, unpack } = await import("../ui/js/film/archive.js");
  const { create } = await core;
  const setup = () => ({ engine: "tela", tune: { extra: [{ flag: "--spark-topk", value: "9" }] }, h3: { disable: ["SaveImage"], overrides: [{ class: "BasicScheduler", inputs: { steps: 3 } }] } });
  const p = create("別人的");
  p.shots[0].setup = setup();
  p.shots[0].assets = [{ id: "a", name: "a.mp4", length: 120, recipe: { version: 1, shot: { setup: setup() }, request: {} } }];
  const file = await pack(p, async () => new Blob(["x"]), async () => null);
  const r = await unpack(file, async (n) => n);
  assert.equal(r.flags, 6);
  for (const s of [r.project.shots[0], r.project.shots[0].assets[0].recipe.shot]) {
    assert.equal(s.setup.tune.extra[0].off, true);
    assert.deepEqual([s.setup.h3.disable, s.setup.h3.overrides, s.setup.h3.held.disable], [[], [], ["SaveImage"]]);
  }
});
test("拒絕未知格式、重複識別碼與越界剪點", async () => {
  const { create, validate } = await core;
  for (const edit of [
    (p) => p.schemaVersion++,
    (p) => p.clips.push(p.clips[0]),
    (p) => p.clips[0].out++,
    (p) => (p.clips[0].in = 0.2),
    (p) => (p.shots = []),
  ]) {
    const p = create("片");
    edit(p);
    assert.throws(() => validate(p));
  }
});
test("淡黑與縮放兩端、配樂偏移與淡化", async () => {
  const { effects, musicAt } = await import("../ui/js/film/effects.js");
  const c = { in: 15, out: 40, fade: 6, zoomIn: 100, zoomOut: 150 };
  assert.deepEqual(effects(c, 0), { scale: 1, opacity: 0 });
  assert.deepEqual(effects(c, 12), { scale: 1.25, opacity: 1 });
  assert.deepEqual(effects(c, 24), { scale: 1.5, opacity: 0 });
  const m = { start: 24, length: 72, volume: 0.8, fade: 24 };
  assert.equal(musicAt(m, 23), null);
  assert.deepEqual(musicAt(m, 36), { time: 0.5, volume: 0.4 });
  assert.equal(musicAt(m, 84).volume, 0.4);
  assert.equal(musicAt(m, 96), null);
});
test("攜帶式專案封裝與還原時重編素材 ID，拒絕截斷檔", async () => {
  const { pack, unpack } = await import("../ui/js/film/archive.js");
  const { create } = await core;
  const p = create("雨");
  Object.assign(p.shots[0], {
    asset: "old",
    assets: [{ id: "old", name: "a.mp4", length: 120 }],
    first: "h3_123456abcdef.png",
    job: { id: "foreign" },
  });
  p.music = { id: "music", name: "b.wav", start: 0, volume: 0.5, length: 180 };
  const blob = await pack(
    p,
    (k) => new Blob([k]),
    (k) => new Blob([k]),
  );
  const r = await unpack(blob, async (k, file) => {
    assert.equal(await file.text(), k);
    return "h3_abcdef123456.png";
  });
  assert.notEqual(p.id, r.project.id);
  const s = r.project.shots[0];
  assert.equal(s.job, undefined);
  assert.equal(s.archivedJob.id, "foreign");
  assert.notEqual(s.asset, "old");
  assert.equal(s.asset, s.assets[0].id);
  assert.equal(await r.blobs.get(s.asset).text(), "old");
  assert.equal(await r.blobs.get(r.project.music.id).text(), "music");
  assert.equal(s.first, "h3_abcdef123456.png");
  await assert.rejects(unpack(blob.slice(0, -1), () => {}));
});

test("疊影起訖、超界拒絕、素材去重與還原", async () => {
  const { create, validate } = await core;
  const { addLayer, layerTime } = await import("../ui/js/film/layers.js");
  const { manifest } = await import("../ui/js/film/offline.js");
  const { pack, unpack } = await import("../ui/js/film/archive.js");
  const p = create("雙軌"),
    asset = { id: "v", name: "v.mp4", length: 120 };
  Object.assign(p.shots[0], { asset: "v", assets: [asset] });
  addLayer(p, asset, 33);
  const l = p.layers[0];
  assert.equal(layerTime(l, 32), null);
  assert.equal(layerTime(l, 33), 0);
  assert.equal(layerTime(l, 119), 86 / 24);
  assert.equal(layerTime(l, 120), null);
  l.width = 99;
  assert.throws(() => validate(p));
  l.width = 40;
  const read = () => new Blob(["movie"]);
  const { files, plan } = await manifest(p, 720, read);
  assert.equal(files.length, 1);
  assert.equal(plan.clips[0].file, plan.layers[0].file);
  const { project: copy } = await unpack(await pack(p, read));
  assert.notEqual(copy.layers[0].asset, l.asset);
  assert.equal(copy.layers[0].asset, copy.shots[0].asset);
});
test("離線輸出會擋下待拍主軌，舊分鏡保留圖庫來源", async () => {
  const { fromLegacy } = await core;
  const { manifest } = await import("../ui/js/film/offline.js");
  const p = fromLegacy({ title: "舊", segments: [{ seconds: 6, video_id: 18 }] }, false);
  assert.equal(p.shots[0].origin.gallery, 18);
  await assert.rejects(
    manifest(p, 720, () => null),
    /待拍/,
  );
});

test("FableCut 主軌與疊影轉副本，缺檔或主軌空隙擋下", async () => {
  const { convertCut } = await import("../ui/js/film/legacy.js");
  const a = { kind: "video", track: "V1", start: 0, in: 0.5, duration: 2, mediaId: "film" };
  const doc = {
    media: [{ id: "film", src: "media/test.mp4" }],
    clips: [a, { ...a, track: "V2", start: 1, duration: 0.5 }],
  };
  const files = [{ name: "test.mp4" }];
  const { project: p } = await convertCut(doc, files, async () => 120);
  assert.equal(p.clips[0].in, 12);
  assert.equal(p.clips[0].out, 60);
  assert.equal(p.layers[0].start, 24);
  assert.equal(p.layers[0].frames, 12);
  await assert.rejects(
    convertCut(doc, [], async () => 120),
    /來源影片/,
  );
  a.start = 0.5;
  await assert.rejects(
    convertCut(doc, files, async () => 120),
    /空隙/,
  );
});

test("2 秒重拍取前後素材補成五秒，單鏡拍攝和回填都保留原剪點", async () => {
  const { create, draft, retakeRange, adopt, len } = await core;
  const range = retakeRange({ in: 96, out: 144 }, 240);
  assert.deepEqual(range, { start: 60, end: 180, frames: 120, inside: 36 });
  assert.equal(retakeRange({ in: 0, out: 17 }, 120).inside, 0);
  assert.equal(retakeRange({ in: 117, out: 120 }, 120).inside, 117);
  assert.throws(() => retakeRange({ in: 0, out: 30 }, 96));
  const p = create("片");
  p.shots[0].prompt = "列車進站";
  p.shots[0].retakeWindow = { start: 36, end: 84 };
  Object.assign(p.clips[0], { in: 36, out: 84 });
  assert.equal(draft(p, 0, true).segments[0].secs, 5);
  adopt(p, p.shots[0], { id: "video", length: 120 });
  assert.equal(len(p.clips[0]), 48);
});
test("本機單鏡使用短片引擎的兩階段編碼、加速與頭尾錨點", async () => {
  const { localRequest, filmJob } = await import("../ui/js/film/local.js");
  const req = localRequest(
    { first: "a.png", segments: [{ text: "沿著海岸", secs: 5, last: "b.png" }] },
    { pick: "w4a8", split_encode: true, chunk: true, selflift: true },
    "test",
    true,
  );
  assert.equal(req.where, "local");
  assert.equal(req.count, 1);
  assert.equal(req.params.split_encode, "on");
  assert.equal(req.params.ff_chunks, 8);
  assert(req.params.speedup && req.params.selflift && !req.params.two_pass);
  assert.deepEqual(
    req.params.items.map((x) => x.secs),
    [0, -1],
  );
  const job = await filmJob(async () => ({ jobs: [{ id: "other" }, { id: "mine", params: req.params }] }), {
    ticket: "test",
  });
  assert.equal(job.id, "mine");
});

test("單鏡第一段搶先回應也能追蹤，只收取自己的影片", async () => {
  const { startShot } = await import("../ui/js/film/local.js");
  const oldWS = global.WebSocket,
    oldLocation = global.location;
  let ws;
  try {
    global.location = { host: "localhost", protocol: "http:" };
    global.WebSocket = class {
      constructor() {
        ws = this;
        queueMicrotask(() => this.onopen());
      }
      close() {
        this.onclose();
      }
      event(m) {
        this.onmessage({ data: JSON.stringify(m) });
      }
    };
    const updates = [];
    await startShot(
      async (url) => {
        assert.equal(url, "/api/h3/generate");
        ws.event({ type: "h3", task: "mine", state: "queued_local", jobs: ["abc"] });
        return { task: "mine" };
      },
      {},
      (m) => updates.push(m),
    );
    ws.event({ type: "image", job: "wrong", image: { id: 10 } });
    ws.event({ type: "image", job: "abc", image: { id: 20 } });
    assert.equal(updates.length, 2);
    assert.equal(updates[1].gallery, 20);
  } finally {
    ws?.close();
    global.WebSocket = oldWS;
    if (oldLocation === undefined) delete global.location;
    else global.location = oldLocation;
  }
});

test("接續參考可逐項關閉，保留頭尾編號、素材去重及固定種子 0", async () => {
  const { create, draft, validate } = await core;
  const { localRequest } = await import("../ui/js/film/local.js");
  const p = create("接續"), s = p.shots[0];
  Object.assign(s, { first: "h3_a.png", last: "h3_b.png", character: "h3_c.png", scene: "h3_d.png", seed: 0, prompt: "轉身" });
  const send = () => localRequest(draft(p, 0, true), { split_encode: true }, "a", false, s).params;
  assert.deepEqual(draft(p, 0).segments[0].refs, ["h3_c.png", "h3_d.png"]);
  assert.deepEqual(send().items.map(x => x.use), ["anchor", "anchor", "ref", "ref"]);
  assert.match(send().prompt, /<Picture 3>.*<Picture 4>.*轉身/);
  assert.equal(send().seed, 0);
  s.characterOff = true;
  assert.match(send().prompt, /setting.*<Picture 3>/);
  s.sceneOff = true;
  assert.equal(send().items.length, 2);
  assert.equal(send().prompt, "轉身");
  assert.equal(draft(p, 0).segments[0].refs, undefined);
  s.sceneOff = s.characterOff = false;
  s.scene = s.character;
  assert.equal(send().items.length, 3);
  assert.equal(send().prompt.match(/<Picture 3>/g).length, 2);
  s.seed = 3.5;
  assert.throws(() => validate(p), /種子/);
  s.seed = null;
  s.scene = "../bad.png";
  assert.throws(() => validate(p), /參考圖/);
});

test("H3 單鏡：同用途多張、鎖臉、釘圖影音和編碼選項可還原，停用後不帶新欄位", async () => {
  const { create, draft } = await core;
  const { localRequest } = await import("../ui/js/film/local.js");
  const { setRoleImages, inheritRefs } = await import("../ui/js/film/continuity.js");
  const { snapshotRecipe } = await import("../ui/js/film/recipe.js");
  const { pack, unpack } = await import("../ui/js/film/archive.js");
  const p = create("素材板"), s = p.shots[0];
  const caps = { split_encode: true, chunk: true, choices: { text_encoders: ["h3/a.gguf"] } };
  const send = () => localRequest(draft(p, 0, true), caps, "test", false, s);
  s.prompt = "轉身";
  const before = send();
  setRoleImages(s, "character", ["h3_a.png", "h3_b.png", "h3_a.png"]);
  s.h3Board = { cast: [{ id: 3, name: "阿春", look_en: "Blue shirt", look_zh: "", refmod: "paintdeck/pd_char_3" }], refmod: true, items: [
    { kind: "image", use: "anchor", name: "h3_c.png", secs: 1.5, as_ref: false, label: "釘圖" },
    { kind: "video", use: "control", name: "h3_d_full.mp4", control_type: "none", control_strength: 0.6 },
    { kind: "audio", use: "ref", name: "h3_e_full.wav" },
  ] };
  s.setup = { h3: { count: 3, ff_chunks: 2, te: "h3/a.gguf" } };
  const { params, count } = send();
  assert.equal(count, 3);
  assert.deepEqual([params.ff_chunks, params.te, params.split_encode], [2, "h3/a.gguf", "off"]);
  assert.deepEqual(params.refmods, ["paintdeck/pd_char_3"]);
  assert.match(params.prompt, /阿春.*Blue shirt.*<Picture 1> and <Picture 2>/);
  assert.deepEqual(params.items[2], { kind: "image", name: "h3_c.png", use: "anchor", secs: 1.5, as_ref: false });
  assert.deepEqual([params.control_type,params.control_strength], ["none", 0.6]);
  assert.equal(inheritRefs(s).h3Board.items, undefined);
  assert.deepEqual(snapshotRecipe(s, params).shot.h3Board, s.h3Board);
  const backup = await pack(p, null, name => new Blob([name]));
  const copy = (await unpack(backup, n => n.replace("h3_", "h3_f"))).project.shots[0];
  assert.deepEqual(copy.moreRefs.character, ["h3_fb.png"]);
  assert.equal(copy.h3Board.items[1].name, "h3_fd_full.mp4");
  s.setup.h3.split_encode = "on";
  assert.throws(send, /參考影片或聲音/);
  s.h3Board.items[2] = { ...s.h3Board.items[2], use: "anchor", secs: 0 };
  assert.equal(send().params.split_encode, "on");
  s.h3Board.items[0].secs = 8;
  assert.throws(send, /超出這一鏡/);
  s.characterOff = s.h3Board.off = true;
  delete s.setup;
  assert.deepEqual(send(), before);
});

test("關掉的接續圖仍隨備份還原，跨鏡只收一次", async () => {
  const { create, clipFor } = await core;
  const { pack, unpack } = await import("../ui/js/film/archive.js");
  const { inheritRefs } = await import("../ui/js/film/continuity.js");
  const p = create("列車"), s = p.shots[0];
  Object.assign(s, { scene: "h3_aa.png", sceneOff: true, seed: 778 });
  const next = { ...inheritRefs(s), id: 1, title: "下一鏡", prompt: "", length: 120 };
  p.shots.push(next);
  p.clips.push(clipFor(next));
  let count = 0;
  const blob = await pack(p, null, () => { count++; return new Blob(["png"]); });
  assert.equal(count, 1);
  const result = (await unpack(blob, () => "h3_bb.png")).project;
  assert.deepEqual(result.shots.map(x => x.scene), ["h3_bb.png","h3_bb.png"]);
  assert.equal(result.shots[1].sceneOff, true);
  assert.equal(result.shots[1].seed, undefined);
  assert.equal(result.shots[0].seed, 778);
});

test("片尾只分析可見範圍，無明顯落差留原剪點", async () => {
  const { sampleChanges, tailFrames, suggest, detail } = await import("../ui/js/film/continuity.js");
  assert.deepEqual(tailFrames({in: 0, out: 90}, true), Array.from({length:12}, (_, i) => 67 + i * 2));
  assert.deepEqual(tailFrames({in: 60, out: 64}, true), [61,63]);
  assert.deepEqual(sampleChanges([{gray:[1,2]}, {gray:[9,0]}, {gray:[9,0]}]), [5,0]);
  assert.deepEqual(tailFrames({in: 24, out: 29}), [24,26,28]);
  assert.deepEqual(tailFrames({in: 0, out: 120}), [107,109,111,113,115,117,119]);
  assert.equal(suggest([0,0,0]), 2);
  assert.equal(suggest([20,19,18]), 2);
  assert.equal(suggest([20,19,5]), 1);
  assert.equal(detail(new Uint8Array(9),3), 0);
  assert.equal(detail([0,0,0,0,100,0,0,0,0],3), 400);
});

test("動作接續按剪點取 22 幀，舊後端及超界要求明確攔下", async () => {
  const { motionRange } = await import("../ui/js/film/continuity.js");
  const { localRequest } = await import("../ui/js/film/local.js");
  const s = { motion: true, link: "1:a:120", length: 120, scene: "h3_b.png" };
  const c = { in: 10, out: 120 }, caps = { motion_frames: 22, split_encode: true, ref_latents: true };
  const ns = motionRange(s, c, caps);
  assert.deepEqual(ns, Array.from({ length: 22 }, (_, i) => 98 + i));
  const names = ns.map(n => "h3_" + n + ".png");
  const chain = { segments: [{ secs: 5, text: "向右" }] };
  const send = () => localRequest(chain, caps, "1", true, s, names).params;
  assert.equal(send().items.length, 23);
  assert.match(send().prompt, /<Picture 1>/);
  assert.deepEqual(send().items.filter(x => x.use === "motion").map(x => x.name), names);
  assert.throws(() => motionRange(s, c, {}), /更新/);
  assert.throws(() => motionRange(s, { in: 99, out: 120 }, caps), /不足/);
  assert.equal(motionRange({ ...s, length: 480 }, c, caps).length, 22, "接續秒數不設上限");
  assert.throws(() => motionRange({ ...s, last: "x" }, c, caps), /移除/);
  caps.ref_latents = false;
  assert.throws(send, /AnimaH3AddRefLatents/);
  caps.ref_latents = true;
  s.last = chain.segments[0].last = "h3_cc.png";
  assert.throws(send, /未支援動作收尾/);
  caps.motion_end = true;
  assert.equal(send().motion_native, undefined);
  s.motionNative = true;
  assert.throws(send, /未支援沿用/);
  caps.motion_native = true;
  assert.equal(send().motion_native, true);
  const items = send().items;
  assert.equal(items.filter((x) => x.use === "motion_end").length, 1);
  assert.equal(items.filter((x) => x.use === "anchor").length, 0);
  assert.match(send().prompt, /<Picture 1>/);
  names.pop();
  assert.throws(send, /22 張/);
});

test("接縫差值獨立比較，排除接縫本身，單格不捏造對照", async () => {
  const { joinStats } = await import("../ui/js/film/continuity.js");
  const rows = [0, 1, 3, 203, 206, 211].map((n) => ({ gray: Uint8Array.of(n, n) }));
  assert.deepEqual(joinStats(rows, 3), { jump: 200, typical: 2.5 });
  assert.deepEqual(joinStats(rows.slice(2, 4), 1), { jump: 200, typical: null });
  assert.deepEqual(joinStats(rows.slice(1), 2), { jump: 200, typical: 3 });
});

test("跨鏡人物對照從剪點取樣，待拍鏡往前找、遇空鏡就停止", async () => {
  const { portraitSamples } = await import("../ui/js/film/portrait.js");
  const clips = [1,2,3,4,5].map((asset) => ({ asset, in: 8, out: 19 }));
  const sample = () => portraitSamples(clips, 4, (c) => c.asset);
  assert.deepEqual(sample().map(r => r.asset), [3,3,3,4,4,4,5,5,5]);
  clips[4].asset = clips[2].asset = null;
  assert.deepEqual(sample().map(r => r.frame), [8,13,18]);
  clips[3].out = 9;
  assert.equal(sample().length, 1);
  clips[3].asset = null;
  assert.deepEqual(sample(), []);
});

test("人物對照找回位移後的紋理，平坦畫面要求核對，取景框不出界", async () => {
  const { matchRegion, square } = await import("../ui/js/film/portrait.js");
  const make = (dx) => {
    const gray = new Uint8Array(160 * 120);
    for (let y = 34; y < 85; y++)
      for (let x = 50; x < 110; x++) gray[y * 160 + x + dx] = (x * 47 + y * 31 + x * y) % 255;
    return { w: 160, h: 120, gray };
  };
  assert.deepEqual(matchRegion(make(0), make(16), {x:.5,y:.5}, .4), {x:.6,y:.5,uncertain:false});
  const flat = make(0);
  flat.gray.fill(30);
  assert.equal(matchRegion(flat, make(0), {x:.5,y:.5}, .4).uncertain, true);
  assert.deepEqual(square(120, 200, 1, 0, .5), { x:60, y:0, size:60 });
});

test("逐段銳化僅送 MP4，舊專案不插濾鏡，拒絕任意強度", async () => {
  const { create, split, validate } = await core;
  const { manifest } = await import("../ui/js/film/offline.js");
  const p = create("髮夾");
  p.shots[0].asset = "v";
  split(p, 0, 64);
  p.clips[1].sharpen = 25;
  const { plan } = await manifest(p, 720, () => new Blob(["x"]));
  assert.equal(plan.clips[0].sharpen, undefined);
  assert.equal(plan.clips[1].sharpen, 25);
  p.clips[1].sharpen = 99;
  assert.throws(() => validate(p));
});

test("原尺寸接續只看 32 倍數，大小由使用者決定", async () => {
  const { checkMotionSize } = await import("../ui/js/film/continuity.js");
  for (const size of [[864, 480], [1344, 768], [1920, 1088], [224, 416]]) assert.doesNotThrow(() => checkMotionSize({ width: size[0], height: size[1] }));
  assert.throws(() => checkMotionSize({ width: 1920, height: 1080 }), /32/);
});

test("接縫慢放各取半秒，短片不補格，不採集剪點外的畫面", async () => {
  const { joinWindow } = await import("../ui/js/film/join-player.js");
  const { cut, rows } = joinWindow({ in: 18, out: 51 }, { in: 76, out: 110 });
  assert.equal(cut, 12);
  assert.equal(rows.length, 24);
  assert.deepEqual(rows.slice(cut - 1, cut + 1), [{ side: 0, frame: 50 }, { side: 1, frame: 76 }]);
  assert.deepEqual(joinWindow({ in: 42, out: 43 }, { in: 1, out: 2 }), {
    cut: 1, rows: [{ side: 0, frame: 42 }, { side: 1, frame: 1 }],
  });
});

test("Tela 有效格數、參考編號、空白提示和引導長度", async()=>{
 const {telaPlan,telaFrames,settings,snapshotRecipe}=await import("../ui/js/film/recipe.js");
 assert.equal(settings({}).engine,"comfy");
 assert.equal(telaFrames(102,true),124);
 assert.equal(telaFrames(120,false),124);
 const s={prompt:"<Picture 1> run",length:102,setup:{engine:"tela"},character:"h3_abc.png",motion:true};
 const motion=Array.from({length:22},(_,i)=>"h3_"+i+".png");
 const r=telaPlan(s,"dry",0,null,motion);
 assert.equal(r.frames,124);assert.equal(r.seed,0);assert.equal(r.prompt,s.prompt);
 assert.throws(()=>telaPlan({...s,characterOff:true},"dry",0,null,motion));
 assert.throws(()=>telaPlan({...s,prompt:" "},"dry",0,null,motion));
 assert.throws(()=>telaPlan(s,"dry",0,null,motion.slice(1)));
 const saved=snapshotRecipe(s,r);
 s.prompt="changed";s.setup.engine="comfy";motion.pop();
 assert.equal(saved.shot.setup.engine,"tela");assert.equal(saved.request.motion.length,22);
 assert.equal(saved.shot.prompt,"<Picture 1> run");
});
test("分時提示依時間排序、保留原詞與聲音欄位、停用不送",async()=>{
 const {compose}=await import("../ui/js/film/beats.js");
 const beat={track:"camera",start:24,end:72,enabled:true,locked:true,text:"track"};
 const s={length:120,prompt:"look\n\noverall_soundscape: wind\n\nnon_diegetic_music: None.",beats:[beat,{...beat,track:"action",start:0,text:"run"},{...beat,enabled:false,text:"skip"},{...beat,track:"music",text:"piano"}]};
 const out=compose(s);
 assert.ok(out.indexOf("run")<out.indexOf("track")&&out.indexOf("track")<out.indexOf("overall_soundscape"));
 assert.match(out,/00:01.000 to 00:03.000/);
 assert.doesNotMatch(out,/None|skip/);
 assert.throws(()=>compose({...s,length:40}));
 assert.equal(compose({...s,beats:[]}),s.prompt);
});
test("逐鏡畫質和獨立加速選項傳到 ComfyUI",async()=>{
 const {localRequest}=await import("../ui/js/film/local.js");
 const {checkMotionSize}=await import("../ui/js/film/continuity.js");
 const req=localRequest({segments:[{secs:5,text:"x"}]},{selflift:true},"id",true,{setup:{selflift:false,speedup:true,steps:10,quality:"high",sampler:"euler"}});
 assert.equal(req.params.steps,10);assert.equal(req.params.quality,"high");assert.equal(req.params.selflift,undefined);assert.equal(req.params.speedup,true);
 assert.doesNotThrow(()=>checkMotionSize({width:1344,height:768},"high"));
 assert.doesNotThrow(()=>checkMotionSize({width:960,height:544},"standard"));
 // 影片 LoRA：同時支援 ComfyUI H3 與 Tela，不掛時不汙染舊 payload
 const reqLora=localRequest({segments:[{secs:5,text:"x"}]},{},"id",false,{setup:{loras:[{name:"h3/style.safetensors",strength:0.75}]}});
 assert.deepEqual(reqLora.params.loras,[{name:"h3/style.safetensors",strength:0.75}]);
 assert.equal(req.params.loras,undefined);
 const {telaPlan}=await import("../ui/js/film/recipe.js");
 const tp=telaPlan({prompt:"walk",length:124,setup:{engine:"tela",loras:[{name:"h3/style.safetensors",strength:0.8}]}},"dry",1,null,[]);
 assert.deepEqual(tp.loras,[{name:"h3/style.safetensors",strength:0.8}]);
 assert.throws(()=>telaPlan({prompt:"walk",length:124,setup:{engine:"tela",loras:[{name:"a.safetensors",strength:11}]}},"dry",1,null,[]));
});
test("舊案參考與種子進副本，關閉舊參考不影響原始專案",async()=>{
 const {fromLegacy,draft}=await core;
 const data={title:"a",id:"d",segments:[{text:"x",secs:5,refs:["h3_abc.png"],seed:0}]};
 const p=fromLegacy(data,true);assert.equal(p.shots[0].seed,0);
 assert.deepEqual(draft(p,0,true).segments[0].refs,["h3_abc.png"]);
 p.shots[0].legacyOff=true;assert.equal(draft(p,0,true).segments[0].refs,undefined);
 assert.deepEqual(data.segments[0].refs,["h3_abc.png"]);
});

test("H3 二次取樣需要實際節點，排除首幀及 SelfLift",async()=>{
 const {localRequest}=await import("../ui/js/film/local.js");
 const send=(caps,setup={},extra={})=>localRequest({segments:[{secs:5,text:"x"}],...extra},caps,"id",true,{setup:{selflift:false,two_pass:true,...setup}}).params;
 assert.equal(send({two_pass:true}).two_pass,true);
 assert.equal(send({two_pass:true}).selflift,undefined);
 assert.throws(()=>send({}),/健檢/);
 assert.throws(()=>send({two_pass:true},{selflift:true}),/SelfLift/);
 assert.throws(()=>send({two_pass:true},{},{first:"a.png"}),/首尾幀/);
});

test("舊鏡頭的總加速開關只影響實際生效的選項，不會在轉檔後偷偷打開", async () => {
  const { settings } = await import("../ui/js/film/recipe.js");
  const old = { accelerate:false, speedup:true, selflift:true };
  const cfg = settings({setup:old});
  assert.deepEqual([cfg.selflift,cfg.speedup,"accelerate" in cfg],[false,false,false]);
  assert.equal(old.selflift,true);
  assert.deepEqual(settings({setup:cfg}),cfg);
  assert.equal(settings({setup:{...old,two_pass:true}}).two_pass,true);
  assert.equal(settings({setup:{}}).selflift,true);
});
