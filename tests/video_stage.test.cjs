// 中央舞台第二期：影片頁（短片、長片、拍攝單抽屜）的結構與膠囊摘要
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const html = fs.readFileSync(path.join(__dirname, '../ui/index.html'), 'utf8');
const mainJs = fs.readFileSync(path.join(__dirname, '../ui/js/main.js'), 'utf8');

const count = (s, needle) => s.split(needle).length - 1;
function load() {
  const source = fs.readFileSync(path.join(__dirname, 'fixtures/legacy-film/videostage.js'), 'utf8')
    .replace(/^import .*;\r?\n/gm, '').replace(/^export /gm, '');
  const store = { get: (_k, d) => d, set() {} };
  const context = vm.createContext({ console, store, app: {}, el: () => null, $: () => null, $$: () => [], debounce: (f) => f });
  vm.runInContext(source + '\nglobalThis.subject = { fmtShots, fmtWhere };', context, { filename: 'videostage.js' });
  return context.subject;
}

test('fmtShots、fmtWhere', () => {
  const { fmtShots, fmtWhere } = load();
  assert.equal(fmtShots(0), '—');
  assert.equal(fmtShots(3), '3 鏡');
  assert.equal(fmtWhere('  雲端顯卡 '), '雲端顯卡');
  assert.equal(fmtWhere(''), '—');
  assert.equal(fmtWhere(undefined), '—');
});
test('導演首頁固定載入新工作台，不再掛舊介面和初始化程式',()=>{
  const studio=fs.readFileSync(path.join(__dirname,'../ui/js/studio.js'),'utf8');
  assert.equal(count(html,'id="filmWorkspace"'),1);
  assert.match(studio,/export function show\(\) \{ setTab\("film"\)/);
  assert.ok(studio.includes('/static/film.html'));
  for(const id of ['dirProj','stFrame','h3Work','hcHost','videoSub','shDrawer','dirCharModal','stExpModal','stTipsModal'])
    assert.equal(count(html,'id="'+id+'"'),0,id);
  for(const mod of ['director','h3','h3chain','shotsheet','videostage'])
    assert.ok(!mainJs.includes(mod+'.init('),mod);
});
test('舊專案匯入、刀剪、鏡頭重拍與本機長片同頁提供',()=>{
  const film=fs.readFileSync(path.join(__dirname,'../ui/film.html'),'utf8');
  for(const id of ['legacy','cutImport','engine','inspectRecipe','reuseRecipe','runChain','inspectJoin','projectActions','retakeDialog','retakeStatus','retakeStop','recover','mp4'])
    assert.equal(count(film,'id="'+id+'"'),1,id);
  for(const op of ["rename","copy","backup","delete"])assert.equal(count(film,'data-op="'+op+'"'),1,op);
});
