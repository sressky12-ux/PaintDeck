const test = require("node:test");
const assert = require("node:assert/strict");

const load = () => import("../ui/js/film/poses.js");
const pose = (n, at, more) => ({ file: "h3_" + n.toString(16).padStart(4, "0") + ".png", at, ...more });
const ats = (list) => list.map((p) => p.at);

test("檢查：釘格要在片長內、不重複；順序不限，不釘與關閉的不受格號限制", async () => {
  const { checkPoses } = await load();
  const good = [pose(1, 361), pose(2, 0), pose(3, null), pose(4, null), pose(5, 0, { off: true }), pose(6, 9000, { off: true })];
  assert.equal(checkPoses(good, 362), good);
  assert.deepEqual(checkPoses([], 362), []);
  for (const at of [-1, 362, 1.5, NaN, "3", undefined]) assert.throws(() => checkPoses([pose(1, at)], 362), /格數/, String(at));
  assert.throws(() => checkPoses([pose(1, 7), pose(2, 7)], 362), /第 7 格/);
  for (const file of ["../x.png", "h3_zz.png", "h3_ab.gif", "h3_ab.png/..", "", null]) assert.throws(() => checkPoses([{ file, at: 0 }], 362), /檔名/);
  assert.throws(() => checkPoses([pose(1, 0, { off: "yes" })], 362), /啟用/);
  assert.throws(() => checkPoses({ 0: pose(1, 0) }, 362));
});

test("檢查：最多 64 張", async () => {
  const { checkPoses } = await load();
  const many = Array.from({ length: 65 }, (_, i) => pose(i, i));
  assert.equal(checkPoses(many.slice(1), 362).length, 64);
  assert.throws(() => checkPoses(many, 362), /64/);
});

test("送出順序：釘格的依時間在前，不釘的在後，關閉的不送；不改原陣列", async () => {
  const { activePoses } = await load();
  const list = [pose(1, null), pose(2, 300), pose(3, 5, { off: true }), pose(4, 10), pose(5, null)];
  const before = structuredClone(list);
  assert.deepEqual(activePoses(list), [list[3], list[1], list[0], list[4]]);
  assert.deepEqual(list, before);
});

test("平均分配：頭尾貼齊，只動啟用中有釘格的，並維持時間先後", async () => {
  const { spreadPoses, checkPoses } = await load();
  assert.deepEqual(ats(spreadPoses([pose(1, 5), pose(2, 6), pose(3, 7)], 362)), [0, 181, 361]);
  assert.deepEqual(ats(spreadPoses([pose(1, 90), pose(2, null), pose(3, 7), pose(4, 50, { off: true })], 362)), [361, null, 0, 50]);
  assert.deepEqual(ats(spreadPoses([pose(1, 90)], 362)), [0]);
  assert.deepEqual(spreadPoses([], 362), []);
  const tight = spreadPoses(Array.from({ length: 30 }, (_, i) => pose(i, i)), 22);
  checkPoses(tight, 22);
  assert.equal(tight.filter((p) => p.at === null).length, 8, "比格數多的改成不釘格");
});

test("加圖：手調的格號原封不動，新圖補進最大空隙", async () => {
  const { addPoses } = await load();
  const hand = [pose(1, 0), pose(2, 37), pose(3, 200)];
  const before = structuredClone(hand);
  const out = addPoses(hand, ["h3_aa.png", "h3_bb.png"], 1450);
  assert.deepEqual(out.slice(0, 3), before);
  assert.deepEqual(hand, before);
  assert.deepEqual(ats(out.slice(3)), [1449, 825], "先補片尾，再補剩下最大空隙的中點");
  assert.deepEqual(ats(addPoses([pose(1, 100), pose(2, 121)], ["h3_aa.png"], 122)), [100, 121, 0], "片頭空著就補片頭");
});

test("加圖：沒有釘格的時候平均分配；塞滿時改成不釘格", async () => {
  const { addPoses, checkPoses } = await load();
  assert.deepEqual(ats(addPoses([], ["h3_a.png", "h3_b.png", "h3_c.png"], 362)), [0, 181, 361]);
  assert.deepEqual(ats(addPoses([pose(1, null), pose(2, 40, { off: true })], ["h3_a.png", "h3_b.png"], 362)), [null, 40, 0, 361]);
  assert.deepEqual(ats(addPoses([], ["h3_a.png"], 362)), [0]);
  const full = addPoses([pose(0, 3)], Array.from({ length: 23 }, (_, i) => "h3_" + i + ".png"), 22);
  checkPoses(full, 22);
  assert.equal(full[0].at, 3);
  assert.equal(full.filter((p) => p.at === null).length, 2);
});

test("拖放：第一張就在放下的格，其餘不越過下一張", async () => {
  const { dropPoses, checkPoses } = await load();
  assert.deepEqual(ats(dropPoses([pose(1, 0), pose(2, 300)], ["h3_a.png"], 120, 362)), [0, 300, 120]);
  assert.deepEqual(ats(dropPoses([pose(1, 0), pose(2, 300)], ["h3_a.png", "h3_b.png"], 100, 362)), [0, 300, 100, 200]);
  assert.deepEqual(ats(dropPoses([pose(1, 0)], ["h3_a.png", "h3_b.png"], 100, 362)), [0, 100, 361]);
  assert.deepEqual(ats(dropPoses([pose(1, 50)], ["h3_a.png"], 50, 362)), [50, 51], "撞到既有的就讓一格，不擠走別人");
  checkPoses(dropPoses([pose(1, 21)], ["h3_a.png", "h3_b.png", "h3_c.png"], 21, 22), 22);
});

test("縮短片長：範圍內的不動，只有超出的往後排，放不下的改成不釘格", async () => {
  const { fitPoses, checkPoses } = await load();
  const list = [pose(1, 0), pose(2, 37), pose(3, 800), pose(4, 1449), pose(5, null), pose(6, 999, { off: true })];
  const before = structuredClone(list);
  const fit = fitPoses(list, 362);
  assert.deepEqual(ats(fit.poses), [0, 37, 199, 361, null, 999]);
  assert.equal(fit.moved, 2);
  assert.deepEqual(list, before);
  checkPoses(fit.poses, 362);
  const same = fitPoses(list, 2000);
  assert.deepEqual(same, { poses: before, moved: 0 }, "拉長時完全不動");
  assert.deepEqual(fitPoses([pose(1, 21), pose(2, 40)], 22), { poses: [pose(1, 21), pose(2, null)], moved: 1 });
  const late = fitPoses([pose(1, 500), pose(2, 600)], 100);
  assert.deepEqual(ats(late.poses), [49, 99]);
  assert.deepEqual(fitPoses([], 22), { poses: [], moved: 0 });
});

test("找空格：就近讓位；指定方向時不回頭", async () => {
  const { freeFrame } = await load();
  const list = [pose(1, 10), pose(2, 11), pose(3, 12, { off: true })];
  assert.equal(freeFrame(list, 10, 362), 9);
  assert.equal(freeFrame(list, 10, 362, 1), 12);
  assert.equal(freeFrame(list, 11, 362, -1), 9);
  assert.equal(freeFrame(list, 9999, 362), 361);
  assert.equal(freeFrame(list, -5, 362), 0);
  assert.equal(freeFrame([pose(1, 0)], 0, 362, -1), null);
  assert.equal(freeFrame([pose(1, 0)], 0, 1), null);
});

test("分窗：和引擎的窗數一致，重疊等於設定值", async () => {
  const { windowPlan } = await load();
  const win = { frames: 362, overlap: 90 };
  assert.deepEqual(windowPlan(362, win), [{ start: 0, end: 362 }]);
  assert.equal(windowPlan(379, win).length, 2);
  assert.deepEqual(windowPlan(1450, win), [0, 272, 544, 816, 1088].map((start) => ({ start, end: start + 362 })));
  assert.equal(windowPlan(2266, win).length, 8);
  const cut = windowPlan(2164, win);
  assert.equal(cut.length, 8);
  assert.deepEqual(cut.at(-1), { start: 1904, end: 2164 });
  assert.deepEqual(windowPlan(2164, { frames: 0, overlap: 90 }), [{ start: 0, end: 2164 }]);
  assert.deepEqual(windowPlan(2164), [{ start: 0, end: 2164 }]);
});

test("分窗：不重疊時首尾相接；離譜的設定也算得完", async () => {
  const { windowPlan } = await load();
  const flush = windowPlan(1450, { frames: 362, overlap: 0 });
  assert.equal(flush.length, 4);
  flush.slice(1).forEach((w, i) => assert.equal(w.start, flush[i].end));
  assert.equal(flush.at(-1).end, 1450);
  for (const win of [{ frames: 90, overlap: 90 }, { frames: 5, overlap: 3 }, { frames: 100, overlap: 500 }]) {
    const plan = windowPlan(1450, win);
    assert.equal(plan.at(-1).end, 1450);
    plan.slice(1).forEach((w, i) => assert.ok(w.start > plan[i].start && w.end >= plan[i].end));
  }
});

test("提示詞分段：去空白、濾空，至少一段", async () => {
  const { beatsOf } = await load();
  assert.deepEqual(beatsOf(" 紙船出發 ||  || 漂過池塘|| "), ["紙船出發", "漂過池塘"]);
  assert.deepEqual(beatsOf("單段 | 不切"), ["單段 | 不切"]);
  for (const x of ["", " || ", null, undefined]) assert.deepEqual(beatsOf(x), [""]);
});

test("縮圖錯開：同一列不重疊、不出界、維持先後；太擠時分列仍各露出一截", async () => {
  const { fanOut } = await import("../ui/js/film/pose-desk.js");
  const near = fanOut([500, 501, 502], 1000, 40);
  assert.deepEqual(near.map((p) => p.row), [0, 0, 0]);
  assert.deepEqual(near.map((p) => Math.round(p.x)), [457, 501, 545]);
  const edge = fanOut([0, 1, 998, 1000], 1000, 40).map((p) => p.x);
  assert.deepEqual(edge, [0, 44, 956, 1000]);
  assert.deepEqual(fanOut([], 1000, 40), []);
  assert.deepEqual(fanOut([333], 340, 40), [{ x: 333, row: 0 }]);
  const crowd = fanOut(Array.from({ length: 64 }, (_, i) => i / 10), 336, 40);
  for (const row of [0, 1, 2]) {
    const xs = crowd.filter((p) => p.row === row).map((p) => p.x);
    xs.slice(1).forEach((x, i) => assert.ok(x - xs[i] > 14, "每張至少露出 14px"));
    assert.ok(xs[0] >= -0.01 && xs.at(-1) <= 336.01);
  }
});
