const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const load = () => import("../ui/js/film/quality.js");
const { cases } = JSON.parse(fs.readFileSync(path.join(__dirname, "fixtures/film_quality.json"), "utf8"));
const bytes = (c) => new Uint8Array(Buffer.from(c.rgb, "base64"));
const near = (a, b) => assert.ok(Math.abs(a - b) < 1e-5, a + " ≠ " + b);

// 同一份資料也由實驗室 runner/tests/test_film_check.py 驗 Python 版。
for (const c of cases)
  test("成片驗收：" + c.name, async () => {
    const { analyze } = await load(),
      r = analyze(bytes(c), c);
    assert.deepEqual(r.cuts.map((x) => [x.frame, x.pin]), c.expect.cuts);
    assert.deepEqual(r.flashes.map((x) => [x.frame, x.length]), c.expect.flashes);
    assert.deepEqual(r.freezes.map((x) => [x.start, x.length]), c.expect.freezes);
    assert.equal(r.drift.hit, c.expect.drift);
    assert.equal(r.still, c.expect.still);
    assert.equal(r.ok, !(r.cuts.length || r.flashes.length || r.freezes.length || r.drift.hit));
    assert.ok(r.changes instanceof Float32Array && r.changes.length === c.frames && r.changes[0] === 0);
    near(r.median, c.values.median);
    [...r.cuts, ...r.flashes].forEach((x, i) => (near(x.score, c.values.scores[i][0]), near(x.ratio, c.values.scores[i][1])));
    [r.drift.score, ...r.drift.from, ...r.drift.to, r.drift.worst].forEach((x, i) => near(x, c.values.drift[i]));
  });

test("成片驗收：分塊餵與一次餵結論相同，塊界不漏也不多報", async () => {
  const { analyze, meter } = await load();
  for (const c of cases)
    for (const step of [1, 7, 50, 51]) {
      const m = meter(c.size),
        rgb = bytes(c);
      for (let i = 0; i < c.frames; i += step) m.push(rgb.slice(i * c.size, (i + step) * c.size));
      assert.deepEqual(m.finish({ fps: c.fps, pins: c.pins }), analyze(rgb, c), c.name);
    }
});

test("成片驗收：格數不符要報錯，報告寫明查了什麼與沒查什麼", async () => {
  const { analyze, report, findings } = await load(),
    find = (name) => cases.find((c) => c.name === name);
  assert.throws(() => analyze(new Uint8Array(47), { frames: 1, size: 48 }), /不完整/);
  assert.throws(() => analyze(new Uint8Array(48), { frames: 2, size: 48 }), /不完整/);
  const clean = report(analyze(bytes(cases[0]), cases[0]), { title: "紙船" });
  assert.match(clean, /紙船[\s\S]*已檢查[\s\S]*沒有發現問題[\s\S]*沒檢查：手指/);
  const cut = find("一處硬切落在釘格旁"),
    rows = findings(analyze(bytes(cut), cut));
  assert.deepEqual([rows[0].type, rows[0].frame, rows[0].pair, rows[0].time], ["硬切", 60, [59, 60], "2.50 秒"]);
  assert.match(rows[0].detail, /釘格 59/);
  const hold = find("十二格停格");
  assert.deepEqual(findings(analyze(bytes(hold), hold))[0].pair, [59, 71]);
});
