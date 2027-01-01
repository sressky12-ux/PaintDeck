// node --test --test-isolation=none tests/train_ui.test.cjs
// 訓練頁（ui/js/train.js）不靠畫面的那幾個判斷：哪一步能不能進、進度事件怎麼併、花錢的地方沒確認不能送
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const SRC = fs.readFileSync(path.join(__dirname, '../ui/js/train.js'), 'utf8');
const SSH_SRC = fs.readFileSync(path.join(__dirname, '../ui/js/ssh.js'), 'utf8');
const UTIL = fs.readFileSync(path.join(__dirname, '../ui/js/util.js'), 'utf8').replace(/^export /gm, '');

function grab(head) { return SRC.includes(head) ? grabFrom(SRC, head) : grabFrom(SSH_SRC, head); }

function grabFrom(source, head) {
  const i = source.indexOf(head);
  assert.ok(i >= 0, `train.js 找不到 ${head}`);
  let depth = 0;
  for (let k = source.indexOf('{', i); k < source.length; k++) {
    if (source[k] === '{') depth++;
    else if (source[k] === '}' && --depth === 0) return source.slice(i, k + 1).replace(/^export /, '');
  }
  throw new Error(`${head} 大括號沒配對`);
}

const ctx = {};
vm.createContext(ctx);
vm.runInContext(
  ['export function liveFiles(', 'export function blockReason(', 'export function needsConfirm(', 'export function startBody(', 'export function applyEvent(', 'export function percent(', 'export function stateName(', 'export function sshTarget(', 'export function authLine(', 'export function looksLikeSsh(']
    .map(grab).join('\n') + '\nthis.T = { liveFiles, blockReason, needsConfirm, startBody, applyEvent, percent, stateName, sshTarget, authLine, looksLikeSsh };',
  ctx,
);
const T = ctx.T;

const view = (images, captions, run = null) => ({ project: { id: 't0123456789ab', images, run }, captions });

test('沒有專案只能待在第一步', () => {
  assert.equal(T.blockReason(1, null), '');
  for (const s of [2, 3, 4, 5, 6]) assert.match(T.blockReason(s, null), /專案/);
});

test('KohakuMoss 記錄的速度與首次估時都依梯度累積倍數換算', () => {
  const estimate = vm.runInNewContext(`${grab('export function kohakuTimeEstimate(')}\nkohakuTimeEstimate`);
  const par = { steps: 1200, vram: 'auto', grad_acc: 2 };
  const info = { gpu: 'RTX 3070', vram_layer: 'vram_12g' };
  const view = { speed: { 'RTX 3070|vram_12g': 5.8 } };
  assert.match(estimate(par, info, view), /每步約 11\.6 秒.*約 237 分鐘/);
  assert.match(estimate(par, info), /約 232～242 分鐘/);
  assert.match(estimate({ ...par, grad_acc: undefined }, info, view), /每步約 5\.8 秒.*約 121 分鐘/);
});

test('KohakuMoss 梯度累積和存檔版數送回參數，訓練中鎖定欄位', () => {
  const appended = [];
  const sibling = { replaceWith: () => {} };
  const fields = { append: (...nodes) => appended.push(...nodes), nextElementSibling: sibling };
  const details = { querySelector: () => fields };
  // 跟 trainkohaku.js paramPanel 一樣的形狀：[推薦設定框, 進階設定折疊] 兩塊並排（以前假資料把折疊包在框裡，參數頁當掉也測不出來）
  const rec = { lastElementChild: sibling, querySelector: () => null };
  const panel = vm.runInNewContext(`${grab('function kohakuParamPanel(')}\nkohakuParamPanel`, {
    kohaku: { paramPanel: () => [rec, details] },
    el: (tag, attrs, ...children) => ({ tag, attrs, children }),
    note: text => text,
    kohakuTimeEstimate: () => '',
  });
  const info = { params: { steps: 800, grad_acc: 1, saves: 4 } };
  const changes = [];
  const save = patch => changes.push(patch);
  panel({}, info, {}, false, save);
  const inputs = appended.map(label => label.children[1].attrs);
  assert.deepEqual(inputs.map(a => [a.value, a.min, a.max, a.step, a.disabled]), [[1, 1, 8, 1, false], [4, 1, 20, 1, false]]);
  inputs[0].onchange({ target: { reportValidity: () => true, value: '2' } });
  inputs[1].onchange({ target: { reportValidity: () => true, value: '6' } });
  assert.equal(changes[0].kohaku_params.grad_acc, 2);
  assert.equal(changes[1].kohaku_params.saves, 6);
  panel({ kohaku_params: { grad_acc: 2, saves: 6 } }, info, {}, true, save);
  assert.deepEqual(appended.slice(2).map(label => [label.children[1].attrs.value, label.children[1].attrs.disabled]), [[2, true], [6, true]]);
});

test('沒圖不能到描述；勾掉的不算圖', () => {
  assert.equal(T.blockReason(2, view([], {})), '');
  assert.match(T.blockReason(3, view([], {})), /訓練圖/);
  assert.match(T.blockReason(3, view([{ file: 'a.png', off: true }], {})), /訓練圖/);
  assert.equal(T.blockReason(3, view([{ file: 'a.png' }], {})), '');
});

test('沒描述不能到參數和在哪煉，講得出還差幾張', () => {
  const v = view([{ file: 'a.png' }, { file: 'b.png' }, { file: 'c.png', off: true }], { 'a.png': 'x, 1girl', 'b.png': '', 'c.png': '' });
  assert.deepEqual([...T.liveFiles(v)], ['a.png', 'b.png']);
  assert.match(T.blockReason(4, v), /1 張/);
  assert.match(T.blockReason(5, v), /1 張/);
  v.captions['b.png'] = 'x, 1boy';
  assert.equal(T.blockReason(4, v), '');
  assert.equal(T.blockReason(5, v), '');
});

test('SSH 開始時帶上主機路徑和加速設定，留空沿用預設', () => {
  const opts = { toolkit: '/opt/kit', base_path: '/data/model', mirror: 'cn' };
  assert.deepEqual({ ...T.startBody('ssh', opts, false) }, { target: 'ssh', ...opts });
  assert.deepEqual({ ...T.startBody('ssh', { toolkit: '', base_path: '', mirror: 'auto' }, false) }, { target: 'ssh', mirror: 'auto' });
});

test('還沒開始訓練不能到驗收', () => {
  const caps = { 'a.png': 'x' };
  assert.match(T.blockReason(6, view([{ file: 'a.png' }], caps)), /還沒/);
  assert.equal(T.blockReason(6, view([{ file: 'a.png' }], caps, { state: 'running' })), '');
});

test('花錢的地方沒確認不送', () => {
  assert.equal(T.needsConfirm('local'), false);
  assert.equal(T.needsConfirm('remote'), false);
  for (const t of ['runpod', 'civitai', 'modelscope']) {
    assert.equal(T.needsConfirm(t), true);
    assert.equal(T.startBody(t, { gpu: 'a40', max_cost: 500 }, false), null);
    assert.equal(T.startBody(t, { gpu: 'a40', max_cost: 500 }, true).confirm, true);
  }
  const b = T.startBody('local', { model: 'x.safetensors', junk: undefined }, false);
  assert.equal(b.target, 'local');
  assert.equal(b.model, 'x.safetensors');
  assert.equal('confirm' in b, false);
  assert.equal('junk' in b, false);
});

function localStep(vram, confirm) {
  const elements = [], requests = [];
  const api = vm.runInNewContext(UTIL + '\napi;', {
    document: { addEventListener() {} }, AbortController, setTimeout, clearTimeout,
    fetch(path, opts) {
      requests.push({ path, method: opts.method, body: JSON.parse(opts.body) });
      return { ok: true, json: async () => null };
    },
  });
  const page = {
    S: { target: 'local', vram, trainer: { installed: true } },
    cur: () => ({ id: 't0123456789ab', family: 'anima' }),
    fam: () => ({ label: 'Anima', min_vram_gb: 10 }),
    busyKind: () => '', TARGETS: [], box: () => {}, note: () => {}, trainerBox: () => {},
    el(tag, attrs, ...kids) {
      const node = { tag, attrs, kids };
      elements.push(node);
      return node;
    },
    confirm, api, bumpTrainer() {}, refreshTrainer() {},
  };
  vm.runInNewContext(
    ['export function needsConfirm(', 'export function startBody(', 'async function call(', 'async function startTrain(', 'function step5(']
      .map(grab).join('\n') + '\nstep5();', page,
  );
  const button = elements.find((n) => n.tag === 'button' && n.kids.includes('開始訓練'));
  const warning = elements.find((n) => n.attrs.class === 'tr-warn');
  return { button: button.attrs, warning: warning?.kids[0], requests };
}

test('顯存足夠或在原有 0.5GB 容許範圍，直接開始且不送 force', async () => {
  for (const vram of [10, 9.5]) {
    const { button, warning, requests } = localStep(vram, () => assert.fail('不應要求確認'));
    assert.equal(button.disabled, false);
    assert.equal(warning, undefined);
    await button.onclick();
    assert.deepEqual(requests, [{ path: '/api/train/t0123456789ab/start', method: 'POST', body: { target: 'local' } }]);
  }
});

test('顯存少 2GB 仍可按，取消不送，確認才送 force', async () => {
  let accept = false;
  const prompts = [];
  const { button, warning, requests } = localStep(8, (msg) => { prompts.push(msg); return accept; });
  assert.equal(button.disabled, false);
  assert.match(warning, /8GB.*10GB.*Anima 1550 步.*4～5 小時.*顯卡會被占滿/);
  await button.onclick();
  assert.equal(requests.length, 0);
  accept = true;
  await button.onclick();
  assert.equal(prompts.length, 2);
  for (const msg of prompts) assert.ok(msg.includes(warning));
  assert.deepEqual(requests, [{ path: '/api/train/t0123456789ab/start', method: 'POST', body: { target: 'local', force: true } }]);
});

test('顯存少超過 2GB 會停用本機開始按鈕', () => {
  const { button, warning } = localStep(7.9);
  assert.equal(button.disabled, true);
  assert.match(warning, /改用雲端顯卡或 C 站/);
});

test('進度事件只更新有帶的欄位', () => {
  let r = T.applyEvent({ state: 'starting', step: 0, total: 0, log: [] }, { state: 'running', step: 120, total: 1250, loss: 0.123, log: ['a', 'b'] });
  assert.deepEqual({ ...r }, { state: 'running', step: 120, total: 1250, loss: 0.123, log: ['a', 'b'], msg: '' });
  r = T.applyEvent(r, { state: 'running', msg: '上傳 6 筆訓練資料…' });
  assert.equal(r.step, 120);
  assert.equal(r.msg, '上傳 6 筆訓練資料…');
  r = T.applyEvent(r, { state: 'error', msg: '顯存不夠' });
  assert.equal(r.state, 'error');
  assert.equal(r.msg, '顯存不夠');
  assert.equal(T.percent({ step: 125, total: 1250 }), 10);
  assert.equal(T.percent({ step: 5, total: 0 }), 0);
  assert.equal(T.percent({ step: 9999, total: 100 }), 100);
  assert.equal(T.percent(null), 0);
});

test('狀態有中文名字，沒看過的原樣顯示', () => {
  assert.equal(T.stateName('running'), '訓練中');
  assert.equal(T.stateName('interrupted'), '中斷了');
  assert.equal(T.stateName('detached'), '還在外面跑');
  assert.equal(T.stateName(''), '還沒開始');
  assert.equal(T.stateName('weird'), 'weird');
});

function kohakuFn(name, file = 'trainkohaku.js') {
  const src = fs.readFileSync(path.join(__dirname, '../ui/js', file), 'utf8');
  return vm.runInNewContext(grabFrom(src, 'export function ' + name + '(') + '\n' + name);
}

test('安裝六階段保留斷點並標示進行中的階段', () => {
  const rows = kohakuFn('kohakuStageRows')({ busy: true, stage: 'torch', stages_done: ['uv','source','venv'] });
  assert.equal(rows.length, 6);
  assert.equal(rows[2].state, 'done');
  assert.equal(rows[3].state, 'running');
  assert.equal(rows[4].state, 'todo');
});

test('健檢黃燈可煉，紅燈與尚未取得健檢時不能開始', () => {
  const lights = kohakuFn('checkLights');
  assert.equal(lights({rows:[{state:'warn'}]}).canStart, true);
  assert.equal(lights({rows:[{state:'bad'}]}).canStart, false);
  assert.equal(lights(null).canStart, false);
});

test('三段進度分別呈現，訓練尚未出第一步時提醒編譯', () => {
  const rows = kohakuFn('phaseRows')({phase:'train',phase_index:3,step:0,state:'running'});
  assert.deepEqual(Array.from(rows, r => r.label), ['整理描述','整理圖片','訓練']);
  assert.equal(rows[0].state, 'done');
  assert.match(rows[2].text, /第一次要編譯顯卡程式/);
});

test('剩餘時間取當次速度優先，沒有資料就留白', () => {
  const eta = kohakuFn('etaText');
  assert.match(eta({step:400,total:800},5.8), /3[89] 分鐘/);
  assert.match(eta({step:400,total:800,sec_per_step:3},5.8), /20 分鐘/);
  assert.equal(eta({step:0,total:800}), '');
});

test('只有本機訓練才確認出圖', () => {
  const ask = kohakuFn('confirmGenWhileTraining', 'gen.js');
  assert.ok(ask({target:'local',state:'running'}));
  assert.equal(ask({target:'runpod',state:'running'}), '');
  assert.equal(ask({target:'local',state:'done'}), '');
  assert.equal(ask(null), '');
});

test('五種健檢修正先確認，網址與下載中心走各自的入口', async () => {
  const src = fs.readFileSync(path.join(__dirname,'../ui/js/trainkohaku.js'),'utf8');
  let accepted = false;
  const calls = [], questions = [], urls = [], pages = [];
  const repair = vm.runInNewContext(grabFrom(src,'async function repair(') + '\nrepair', {
    installConfirm:'安裝引擎', confirm:q => (questions.push(q),accepted),
    post:async (path,body) => { calls.push([path,body]); return {ok:false,url:'https://example.invalid/tools',id:1}; },
    api:async () => ({downloads:[{id:1,status:'done'}]}),
    window:{open:url => urls.push(url)}, app:{showPage:page => pages.push(page)},
  });
  for (const action of ['install_engine','install_buildtools','download_heal','open_url','open_hub']) {
    const fix = {action, url:'https://example.invalid/driver',confirm:'確認修正'};
    accepted = false;
    const before = calls.length + urls.length + pages.length;
    await repair(fix, () => {});
    assert.equal(calls.length + urls.length + pages.length,before);
    accepted = true;
    await repair(fix, () => {});
  }
  assert.equal(questions.length,10);
  assert.deepEqual(calls.map(([path]) => path),['/api/train/kohaku/install','/api/train/kohaku/buildtools','/api/train/kohaku/download_heal']);
  assert.ok(calls[1][1].confirm && calls[2][1].confirm);
  assert.deepEqual(urls,['https://example.invalid/tools','https://example.invalid/driver']);
  assert.deepEqual(pages,['civitai']);
});

test('缺少 heal 時優先用現有 Base，保留可下載的 heal 選項', () => {
  const choose = kohakuFn('defaultBase');
  const data = {bases:[{file:'heal',tested:true,missing:true},{file:'MOSS-Base'}],params:{base:'heal'}};
  assert.equal(choose(data),'MOSS-Base');
  data.bases[0].missing = false;
  assert.equal(choose(data),'heal');
});

test('雲端 SSH：貼登入指令、主機:埠、貼錯成網址都認得出來', () => {
  const same = (a, b) => assert.deepEqual(JSON.parse(JSON.stringify(a)), b);
  same(T.sshTarget('ssh -p 46623 root@i-2.gpushare.com'), { host: 'i-2.gpushare.com', port: 46623, user: 'root' });
  same(T.sshTarget('  ssh root@connect.westb.seetacloud.com -p 12345 '), { host: 'connect.westb.seetacloud.com', port: 12345, user: 'root' });
  same(T.sshTarget('http://i-2.gpushare.com:46623/'), { host: 'i-2.gpushare.com', port: 46623, user: 'root' });
  same(T.sshTarget('ubuntu@1.2.3.4'), { host: '1.2.3.4', port: 22, user: 'ubuntu' });
  same(T.sshTarget('ssh -i ~/.ssh/k -p22 -l me host.example'), { host: 'host.example', port: 22, user: 'me' });
  assert.equal(T.sshTarget(''), null);
  assert.equal(T.sshTarget('ssh -p 22'), null);
});

test('雲端 SSH：授權那行只在有公鑰時產生，網址欄填 SSH 位址會被認出來', () => {
  assert.equal(T.authLine(''), '');
  assert.ok(T.authLine('ssh-ed25519 AAAA anima-agent\n').includes("echo 'ssh-ed25519 AAAA anima-agent' >> ~/.ssh/authorized_keys"));
  assert.ok(T.looksLikeSsh('http://i-2.gpushare.com:46623/'));
  assert.ok(T.looksLikeSsh('connect.westb.seetacloud.com'));
  assert.ok(!T.looksLikeSsh('http://192.168.1.50:8000'));
});

test('樣張依存檔步數分版，舊版倒數第二批與成品不混在一起', () => {
  const pick = vm.runInNewContext('(' + grab('function epochSamples(') + ')');
  for (const [n, step] of [[8, 1648], [7, 1449], [7, 1400]]) {
    const samples = [step, 1650].flatMap(step => [0, 1, 2, 3].map(idx => ({ step, idx })));
    const src = 'x/x_' + String(step).padStart(9, '0') + '.safetensors';
    assert.deepEqual(pick({ n, src }, samples, 1650), samples.slice(0, 4));
    assert.deepEqual(pick({ n: n + 1, src: 'x/x.safetensors' }, samples, 1650), samples.slice(4));
    assert.equal(pick({ n, src }, samples.slice(4), 1650).length, 0);
  }
});

test('AMD 9070 本機訓練：不誤判顯存可以、隱藏安裝器、顯示 WSL2 教學並保留切回 KohakuMoss', async () => {
  const elements = [], requests = [];
  let trainerBoxCalled = 0;
  let rendered = 0;
  const storage = {};
  const page = {
    S: { target: 'local', cloud: 'ssh', vram: 0, localGpu: { vendor: 'amd', name: 'AMD Radeon RX 9070', vram_gb: 16, gfx: 'gfx1201', supported: false }, trainer: { installed: false } },
    cur: () => ({ id: 't0123456789ab', family: 'moss', engine: 'toolkit' }),
    fam: () => ({ label: 'MOSS-Image', min_vram_gb: 16, base: 'OpenMOSS-Team/MOSS-Image-Base' }),
    pid: () => 't0123456789ab',
    busyKind: () => '', TARGETS: [],
    box: (title, ...kids) => ({ tag: 'box', title, kids }),
    note: (text) => ({ tag: 'note', text }),
    trainerBox: () => { trainerBoxCalled++; return { tag: 'trainerBox' }; },
    render: () => { rendered++; },
    setView: () => {},
    localStorage: { setItem: (k, v) => { storage[k] = v; } },
    el(tag, attrs, ...kids) {
      const node = { tag, attrs: attrs || {}, kids };
      elements.push(node);
      return node;
    },
    async call(path, body) { requests.push({ path, body }); return { project: { id: 't0123456789ab', family: 'moss', engine: 'kohakumoss' } }; },
  };
  vm.runInNewContext(
    ['function amdGuideBox(', 'function step5('].map(grab).join('\n') + '\nstep5();',
    page,
  );
  assert.equal(trainerBoxCalled, 0, 'AMD 本機不應再顯示 ai-toolkit 安裝框');
  const warn = elements.find((n) => n.attrs.class === 'tr-warn');
  assert.ok(warn && warn.kids[0].includes('AMD Radeon RX 9070') && warn.kids[0].includes('NVIDIA'));
  const startBtn = elements.find((n) => n.tag === 'button' && n.kids.includes('開始訓練'));
  assert.equal(startBtn.attrs.disabled, true);
  const backBtn = elements.find((n) => n.tag === 'button' && n.kids.some((k) => typeof k === 'string' && k.includes('改回 KohakuMoss')));
  assert.ok(backBtn, 'MOSS 切到 toolkit 後要有改回 KohakuMoss 按鈕');
  await backBtn.attrs.onclick();
  assert.deepEqual(JSON.parse(JSON.stringify(requests)), [{ path: '/api/train/t0123456789ab', body: { engine: 'kohakumoss' } }]);
  const wslSummary = elements.find((n) => n.tag === 'summary' && n.kids.some((k) => typeof k === 'string' && k.includes('WSL2')));
  assert.ok(wslSummary, 'AMD 顯卡應顯示 WSL2 + ROCm 7.2 教學');
  const wslBtn = elements.find((n) => n.tag === 'button' && n.kids.some((k) => typeof k === 'string' && k.includes('127.0.0.1:8000')));
  assert.ok(wslBtn);
  wslBtn.attrs.onclick();
  assert.equal(page.S.target, 'cloud');
  assert.equal(page.S.cloud, 'remote');
  assert.equal(storage.trainRemoteUrl, 'http://127.0.0.1:8000');
  assert.equal(rendered, 1);
});

test('對照表組裝：預設不帶 epochs 與 baseline，自訂時正確過濾與擋超量', () => {
  const ctx2 = vm.createContext({});
  vm.runInContext(
    ['export function parseCompareStrengths(', 'export function buildCompareBody('].map(grab).join('\n') +
    '\nthis.P = { parseCompareStrengths, buildCompareBody };',
    ctx2,
  );
  const { parseCompareStrengths, buildCompareBody } = ctx2.P;
  assert.deepEqual(Array.from(parseCompareStrengths('0.6, 0.8 1.0, 0.8, 9, 0.01, 1.2, 1.4, 1.6')), [0.6, 0.8, 1, 1.2, 1.4]);
  const def = buildCompareBody([1, 2, 3], { excludedEpochs: [], strengthsText: '0.6, 0.8, 1.0', baseline: true }, { seed: 1 });
  assert.equal(def.error, '');
  assert.equal(def.total, 10);
  assert.equal('epochs' in def.body, false);
  assert.equal('baseline' in def.body, false);
  const custom = buildCompareBody([1, 2, 3, 4], { excludedEpochs: [1, 3], strengthsText: '0.5, 0.9', baseline: false }, { seed: 1 });
  assert.equal(custom.error, '');
  assert.equal(custom.total, 4);
  assert.deepEqual(Array.from(custom.body.epochs), [2, 4]);
  assert.deepEqual(Array.from(custom.body.strengths), [0.5, 0.9]);
  assert.equal(custom.body.baseline, false);
  const many = buildCompareBody(Array.from({ length: 13 }, (_, i) => i + 1), { excludedEpochs: [], strengthsText: '0.4, 0.6, 0.8, 1.0, 1.2', baseline: true }, {});
  assert.match(many.error, /超過上限 60 張/);
});
