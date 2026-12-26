// node --test tests/gen_ghost_job.test.cjs
// 驗證生成頁「虛空任務」修復：finish / image 早於 /api/generate 回應到達、後端 sync_job 秒完帶狀態、以及佇列歸零靜默對帳。
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const SRC = fs.readFileSync(path.join(__dirname, '../ui/js/gen.js'), 'utf8');

function extractBlock() {
  const start = SRC.indexOf('const EARLY_TTL_MS = 60_000;');
  const end = SRC.indexOf('function enableActions(enabled) {', start);
  assert.ok(start >= 0 && end > start, 'gen.js 找不到任務事件處理區塊');
  return SRC.slice(start, end).replace(/^export /gm, '');
}

function makeHarness(apiImpl) {
  const toasts = [];
  const badges = { liveBadge: { hidden: false } };
  let stripRenders = 0;
  let refreshTrainingCalls = 0;
  const ctx = {
    S: { pending: new Map(), results: [], running: null },
    portraitRun: null,
    F: (id) => badges[id] || { hidden: false },
    toast: (msg, kind) => toasts.push({ msg, kind }),
    experienceResult: async () => {},
    followStrip: () => false,
    viewsrc: { onResult: () => {} },
    kActive: () => false,
    drawKref: () => {},
    renderStrip: () => { stripRenders++; },
    refreshTraining: () => { refreshTrainingCalls++; return Promise.resolve(); },
    initialTraining: null,
    api: apiImpl || (async () => ({ jobs: [] })),
    Date,
    Map,
    Set,
  };
  vm.createContext(ctx);
  vm.runInContext(
    extractBlock() + '\nthis.H = { registerSubmittedJob, onImage, onFinish, reconcile };',
    ctx,
  );
  return {
    H: ctx.H,
    S: ctx.S,
    toasts,
    badges,
    get stripRenders() { return stripRenders; },
    get refreshTrainingCalls() { return refreshTrainingCalls; },
  };
}

test('WS finish 早於 /api/generate 回應到達時不留下等待中虛空任務，並提示快取略過', () => {
  const h = makeHarness();
  h.H.onFinish({ job: 'job-race-1', status: 'done' });
  h.H.registerSubmittedJob({ job: 'job-race-1', seed: 12345 }, { seed: 12345 });
  assert.equal(h.S.pending.size, 0);
  assert.equal(h.toasts.length, 1);
  assert.match(h.toasts[0].msg, /快取/);
});

test('後端 sync_job 秒完直接回傳 status=done 與 cached_empty 時不進 pending', () => {
  const h = makeHarness();
  h.H.registerSubmittedJob({ job: 'job-sync-1', seed: 99, status: 'done', cached_empty: true }, { seed: 99 });
  assert.equal(h.S.pending.size, 0);
  assert.equal(h.toasts.length, 1);
  assert.match(h.toasts[0].msg, /快取/);
});

test('WS image 與 finish 皆早到時仍正確收進 results 且不誤報快取略過', () => {
  const h = makeHarness();
  h.H.onImage('job-fast-img', { id: 777, filename: 'ok.png' });
  h.H.onFinish({ job: 'job-fast-img', status: 'done' });
  h.H.registerSubmittedJob({ job: 'job-fast-img', seed: 7 }, { seed: 7 });
  assert.equal(h.S.pending.size, 0);
  assert.deepEqual(h.S.results.map((r) => r.id), [777]);
  assert.equal(h.toasts.length, 0);
});

test('一般任務收到 finish 但沒收到圖時清除 pending 並提示快取略過', () => {
  const h = makeHarness();
  h.H.registerSubmittedJob({ job: 'job-empty', seed: 5 }, { seed: 5 });
  assert.equal(h.S.pending.size, 1);
  h.H.onFinish({ job: 'job-empty', status: 'done' });
  assert.equal(h.S.pending.size, 0);
  assert.equal(h.toasts.length, 1);
  assert.match(h.toasts[0].msg, /快取/);
});

test('佇列歸零靜默對帳會清掉幽靈 pending、補收漏掉的圖，且不跳斷線提示', async () => {
  const h = makeHarness(async (url) => {
    if (url.startsWith('/api/jobs')) {
      return {
        jobs: [
          { id: 'ghost-img', status: 'done', images: [{ id: 888, deleted: 0 }] },
          { id: 'ghost-empty', status: 'done', images: [] },
        ],
      };
    }
    if (url === '/api/image/888') return { id: 888, filename: 'recovered.png' };
    return {};
  });
  h.H.registerSubmittedJob({ job: 'ghost-img', seed: 1 }, { seed: 1 });
  h.H.registerSubmittedJob({ job: 'ghost-empty', seed: 2 }, { seed: 2 });
  assert.equal(h.S.pending.size, 2);
  await h.H.reconcile({ silent: true });
  assert.equal(h.S.pending.size, 0);
  assert.equal(h.refreshTrainingCalls, 0);
  assert.deepEqual(h.S.results.map((r) => r.id), [888]);
  assert.equal(h.toasts.length, 1);
  assert.match(h.toasts[0].msg, /快取/);
  assert.doesNotMatch(h.toasts[0].msg, /連線中斷/);
});

test("對帳期間剛送出的任務不被過期快照清掉", async () => {
  let resolve;
  const h=makeHarness(()=>new Promise(r=>resolve=r));
  h.H.registerSubmittedJob({job:"old"},{});
  const done=h.H.reconcile({silent:true});
  h.H.registerSubmittedJob({job:"new"},{});
  resolve({jobs:[{id:"old",status:"done",images:[]}]});
  await done;
  assert.deepEqual([...h.S.pending.keys()],["new"]);
});

test("超過300筆時逐筆確認，查詢中斷保留任務，恢復後補回圖庫作品", async () => {
  let step=0;
  const h=makeHarness(async url=>{
    if(url.includes("limit=")) return {jobs:Array.from({length:300},(_,id)=>({id:String(id)}))};
    if(url==="/api/image/432")return {id:432};
    assert.equal(url,"/api/jobs?id=old");
    if(++step===1)throw Error("offline");
    return {jobs:[{id:"old",status:step===2?"running":"done",images:[{id:432}]}]};
  });
  h.H.registerSubmittedJob({job:"old"},{});
  for(const size of [1,1,0]){await h.H.reconcile({silent:true});assert.equal(h.S.pending.size,size);}
  assert.equal(h.S.results[0].id,432);
});
