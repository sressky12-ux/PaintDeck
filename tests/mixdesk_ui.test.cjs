// node --test --test-isolation=none tests/mixdesk_ui.test.cjs
// 混音台（私人版，設計 docs/superpowers/specs/2026-11-04-mixdesk-panel-design.md）：導演台分頁、iframe、放大／全螢幕的接線
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

const read = (p) => fs.readFileSync(path.join(__dirname, '..', p), 'utf8');

test('tab_button_and_section_exist', () => {
  const html = read('ui/index.html');
  assert.match(html, /<button data-t="mixdesk"[^>]*>混音台<\/button>/);
  const sec = html.slice(html.indexOf('data-tab="mixdesk"'), html.indexOf('</section>', html.indexOf('data-tab="mixdesk"')));
  assert.ok(sec.length > 0, '沒有 data-tab="mixdesk" 的 section');
  assert.match(sec, /<iframe id="mdFrame"[^>]*allow="fullscreen"/);
  for (const id of ['mdFull', 'mdFs', 'mdBody', 'mdUnfull']) assert.match(sec, new RegExp(`id="${id}"`), id);
});

test('studio_js_wires_mixdesk', () => {
  const js = read('ui/js/studio.js');
  // 公開版匯出時預演台被切掉，"previz" 這格不在
  assert.match(js, /\["frames",(?:"previz",)?"mixdesk"\]\.includes\(t\)/);
  assert.match(js, /if \(tab === "mixdesk"\) mixdeskShow\(\);/);
  const fn = js.slice(js.indexOf('function mixdeskShow'), js.indexOf('\n}\n', js.indexOf('function mixdeskShow')));
  assert.match(fn, /fr\.src = "\/mixdesk"/);
  assert.match(fn, /requestFullscreen/);
});

test('mixdesk_html_loads_module', () => {
  const html = read('ui/mixdesk.html');
  assert.match(html, /<script type="module" src="\/static\/js\/mixdesk\/main\.js"><\/script>/);
  assert.match(html, /\/static\/css\/mixdesk\.css/);
});

// 公私版都要保留混音台；在匯出的來源樹上實際跑同一項檢查，沒有跳過分支。
test('channel_contract_for_studio_and_routes', () => {
  const live = read('src-tauri/src/server/mod.rs');
  const isPublic = /pub const CHANNEL: &str = "public";/.test(read('src-tauri/src/updater.rs'));
  for(const file of ['ui/index.html','ui/js/studio.js','src-tauri/src/server/mod.rs']){
    assert.equal(/previz/i.test(read(file)),!isPublic,file);
  }
  assert.match(read('ui/index.html'), /data-t="mixdesk"/);
  assert.match(read('ui/index.html'), /<!-- 混音台：/);
  assert.match(read('ui/js/studio.js'), /混音台（ui\/mixdesk\.html/);
  assert.match(read('resources/extras/fablecut/anima-guide.md'), /## 混音台：/);
  assert.equal((live.match(/api_mixdesk::/g) || []).length,16);
  assert.match(live,/api_mixdesk::voices/);
});
