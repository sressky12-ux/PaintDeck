const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');
const load = (name) => import('../ui/js/repair/' + name);

test('清楚度與自動調色：動最少、一定達標', async () => {
  const { ratio, over, suggest, hex, needed } = await load('color.js');
  assert.equal(ratio([0, 0, 0], [255, 255, 255]).toFixed(1), '21.0');
  assert.deepEqual(over([0, 0, 0, 0.5], [255, 255, 255, 1]).slice(0, 3), [127.5, 127.5, 127.5]);
  for (const [fg, bg] of [[[109, 100, 80, 1], [82, 85, 86, 1]], [[255, 203, 138, 1], [226, 222, 212, 1]], [[128, 128, 128, 1], [128, 128, 128, 1]]]) {
    assert.ok(ratio(suggest(fg, bg), bg) >= 4.5);
  }
  assert.equal(hex(suggest([10, 10, 10, 1], [255, 255, 255, 1])), '#0a0a0a');
  assert.equal(needed(24, 400), 3);
  assert.equal(needed(13, 700), 4.5);
});

test('選擇器權重：:where 不算、:is 取最重', async () => {
  const { weigh, splitTop } = await load('rules.js');
  assert.deepEqual(weigh('html.style-a :is(.a, #b) p::before'), [1, 1, 3]);
  assert.deepEqual(weigh(':where(#x .y) [data-a="1"]:hover'), [0, 2, 0]);
  assert.deepEqual(splitTop(':is(.a,.b) i, u'), [':is(.a,.b) i', 'u']);
});

test('試調只影響那個主題，偽元素留在最後', async () => {
  const { scoped, cssOf } = await load('patches.js');
  assert.equal(scoped('.a, textarea::placeholder', 'silver'), '.a:where(html[data-aw="silver"] *), textarea:where(html[data-aw="silver"] *)::placeholder');
  assert.match(cssOf({ selector: '.a', theme: 'graphite', size: 12 }), /^\.a:where\(.+\)\{font-size:12px!important\}$/);
  assert.equal(cssOf({ selector: '.a', theme: 'graphite', note: '只有備註' }), '');
});

test('掃描：疊層、漸層、半透明、收著的都算對，不誤報', async (t) => {
  const { openEdge } = await import('../tools/ui_audit/cdp.mjs');
  const roots = { '/js/': '../ui/js/', '/': 'fixtures/' };
  const server = http.createServer((req, res) => {
    const base = req.url.startsWith('/js/') ? '/js/' : '/';
    const file = path.join(__dirname, roots[base], req.url.slice(base.length));
    if (!fs.existsSync(file) || !fs.statSync(file).isFile()) return res.writeHead(404).end();
    res.writeHead(200, { 'content-type': file.endsWith('.js') ? 'text/javascript' : 'text/html; charset=utf-8' }).end(fs.readFileSync(file));
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  t.after(() => server.close());
  const edge = await openEdge({ port: 0 });
  t.after(() => edge.close());
  await edge.navigate(`http://127.0.0.1:${server.address().port}/repair_fixture.html`);
  const found = await edge.evaluate(`import('/js/repair/scan.js').then(async ({ scan }) => {
    const pick = async (o) => (await scan(o)).filter((d) => ['contrast', 'tiny'].includes(d.kind)).map((d) => d.kind + d.selector);
    return [await pick(), await pick({ asleep: true })];
  })`);
  assert.deepEqual(found[0], ['contrast#gold', 'contrast#half', 'tiny#tiny']);
  assert.deepEqual(found[1], ['contrast#gold', 'contrast#half', 'tiny#tiny', 'contrast#asleep']);
  const rule = await edge.evaluate(`import('/js/repair/rules.js').then(async ({ blame }) => (await blame(document.querySelector('#gold'))).part)`);
  assert.equal(rule, '.gold');
});
