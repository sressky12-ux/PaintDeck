const {test} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');
const source = fs.readFileSync(path.join(__dirname, '../ui/js/setup.js'), 'utf8');
const gib = 2 ** 30;

// 只載入第三頁需要的程式碼：packDone 到「4. 安裝」之前（F、$$、DOM 換成假的）
function planHarness() {
  const nodes = new Map();
  const F = id => { if (!nodes.has(id)) nodes.set(id, {innerHTML:'', value:'', onclick:null}); return nodes.get(id); };
  const context = vm.createContext({
    F, $$: () => [],
    gb: n => `${(n / gib).toFixed(1)} GB`,
    esc: s => String(s ?? '').replace(/[&<>"]/g, c => `&#${c.charCodeAt(0)};`),
    isLinux: () => false,
    // 第三頁的「掃描範圍」（只掃指定的資料夾）載入時會讀記住的設定
    store: {get: (k, d) => d, set() {}}, addScanDir: list => list,
    scan: null, chk: null, pick: {packs: new Set()},
  });
  const begin = source.indexOf('const packDone =');
  const end = source.indexOf('// ---------------------------------------------------------------- 4. 安裝');
  assert.ok(begin > -1 && end > begin, 'setup.js 的第三頁區塊找不到');
  vm.runInContext(source.slice(begin, end), context);
  return context;
}

const pack = (id, label, bytes = 0) => ({id, label, requires:null, missing:{missing:bytes ? 1 : 0, bytes}, tool:true});
const packParts = (id, label, parts = [], toolBytes = 0, toolOk = true) => {
  const bytes = parts.reduce((a, [, n]) => a + n, 0) + (toolOk ? 0 : toolBytes);
  return {
    id, label, requires: null, tool: toolOk,
    missing: { missing: parts.length, bytes, parts, tool_bytes: toolOk ? 0 : toolBytes },
  };
};
function fixture() {
  return {
    variant:'nvidia', rocm10:{need:false, bytes:0},
    tagger:true, llama:true, vcredist:true, studio_tools:true, workflows_missing:0,
    gpu:{}, data:{path:'D:\\data', free:100 * gib},
    comfy:{path:'D:\\comfy', ok:true, exists:true, free:100 * gib, download_size:2 * gib, moss_problem:''},
    packs:[pack('anima','動漫',10 * gib), pack('moss','MOSS',0), pack('studio','影音',5 * gib)],
  };
}

test('勾了未齊的包進 install、已齊的在 skip、沒勾的在 notInstalled', () => {
  const c = planHarness();
  const chk = fixture();
  const plan = c.buildPlan(chk, new Set(['anima']));
  assert.deepEqual(plan.install.map(p => p.id), ['anima']);
  assert.equal(plan.install[0].bytes, 10 * gib);
  assert.deepEqual(plan.skip.map(p => p.id), ['moss']);
  assert.deepEqual(plan.notInstalled.map(p => p.id), ['studio']);
});

test('moss_problem 只在勾了 moss 時才進 blockers', () => {
  const c = planHarness();
  const chk = fixture();
  chk.comfy.moss_problem = 'MOSS 需要新版 ComfyUI';
  chk.packs[1] = pack('moss', 'MOSS', 1 * gib);
  assert.equal(c.buildPlan(chk, new Set(['moss'])).blockers.includes('MOSS 需要新版 ComfyUI'), true);
  assert.equal(c.buildPlan(chk, new Set(['anima'])).blockers.includes('MOSS 需要新版 ComfyUI'), false);
});

test('diskPlan 的 total 等於 dataNeed 加 comfyNeed，同碟合併成一項檢查', () => {
  const c = planHarness();
  const chk = fixture();
  const plan = c.diskPlan(chk, [chk.packs[0]]);
  assert.equal(plan.total, plan.dataNeed + plan.comfyNeed);
  assert.equal(plan.checks.length, 1);
  assert.equal(plan.checks[0][0], '資料與 ComfyUI');
  assert.equal(plan.checks[0][1], plan.total);
});

test('ComfyUI 不存在且不能沿用時列進 extras 與 blockers', () => {
  const c = planHarness();
  const chk = fixture();
  chk.comfy.ok = false;
  chk.comfy.exists = true;
  chk.comfy.problem = '這個資料夾沒有 ComfyUI';
  chk.data.selection_problem = '資料夾不能寫入';
  assert.equal(c.buildPlan(chk, new Set()).blockers.includes('資料夾不能寫入'), true);
  assert.equal(c.buildPlan(chk, new Set()).blockers.includes('這個資料夾沒有 ComfyUI'), true);
  chk.comfy.exists = false;
  const plan = c.buildPlan(chk, new Set());
  assert.equal(plan.blockers.includes('這個資料夾沒有 ComfyUI'), false);
  assert.equal(plan.extras.some(s => /^下載 ComfyUI（約 /.test(s)), true);
});

test('共用實體模型檔與 studio／llama 工具分開去重，不重複計入容量', () => {
  const c = planHarness();
  const chk = fixture();
  chk.llama = false;
  chk.studio_tools = false;
  const vae = 0.5 * gib;
  const animaMain = 4 * gib;
  const kreaMain = 18 * gib;
  const studioTool = 0.6 * gib;
  const llamaTool = 1.3 * gib;
  chk.packs = [
    packParts('anima', 'Anima', [['vae/qwen_image_vae.safetensors', vae], ['diffusion_models/anima.safetensors', animaMain]]),
    packParts('krea2', 'Krea 2', [['vae/qwen_image_vae.safetensors', vae], ['diffusion_models/krea2.safetensors', kreaMain]]),
    packParts('studio', '影音工具', [], studioTool, false),
    packParts('joy', 'JoyCaption', [['LLM/joy.gguf', 5 * gib]], llamaTool, false),
  ];
  const plan = c.buildPlan(chk, new Set(['anima', 'krea2', 'studio', 'joy']));
  const byId = Object.fromEntries(plan.install.map(p => [p.id, p.bytes]));
  assert.equal(byId.anima, vae + animaMain);
  assert.equal(byId.krea2, kreaMain);
  assert.equal(byId.studio, studioTool);
  assert.equal(byId.joy, 5 * gib + llamaTool);
  assert.equal(plan.disk.comfyNeed, vae + animaMain + kreaMain + 5 * gib + llamaTool);
  assert.equal(plan.disk.dataNeed, studioTool + 0.8 * gib);
});

test('兩種模式都不預裝 WD 反推，明選時只算缺件容量', () => {
  const c = planHarness();
  const chk = fixture();
  chk.tagger = false;
  chk.packs = [
    packParts('anima', 'Anima', [['diffusion_models/anima.safetensors', 4 * gib]]),
    packParts('lite_anima', '動漫插畫', [['diffusion_models/anima-turbo-v1.1.safetensors', 4 * gib]]),
    packParts('lite_moss4', '海報與漫畫', [['diffusion_models/moss.safetensors', 6 * gib]]),
  ];
  const litePlan = c.buildPlan(chk, new Set(['lite_anima']));
  assert.equal(litePlan.extras.some(s => s.includes('反推模型')), false);
  assert.equal(litePlan.disk.dataNeed, 0);
  assert.equal(litePlan.disk.comfyNeed, 4 * gib);

  const normalPlan = c.buildPlan(chk, new Set(['anima']));
  assert.equal(normalPlan.extras.some(s => s.includes('反推')), false);
  assert.equal(normalPlan.disk.dataNeed, 0);
  chk.packs.push(packParts("tagger","WD",[],1260744467,false));
  assert.equal(c.buildPlan(chk, new Set(["tagger"])).disk.dataNeed,1260744467);

  // 精簡 MOSS 一樣要檢查 moss_problem
  chk.comfy.moss_problem = 'MOSS 需要新版 ComfyUI';
  assert.equal(c.buildPlan(chk, new Set(['lite_moss4'])).blockers.includes('MOSS 需要新版 ComfyUI'), true);
  assert.equal(c.buildPlan(chk, new Set(['lite_anima'])).blockers.includes('MOSS 需要新版 ComfyUI'), false);
});

test('Joy、pe 與 pe_35b 共用 llama.cpp，單選都會補裝、合選只計一次容量', () => {
  const c = planHarness();
  const chk = fixture();
  chk.llama = false;
  const llamaTool = 1_300_000_000;
  const joyBytes = 5_800_000_000;
  const peBytes = 32_000_000_000;
  const pe35bBytes = 17_000_000_000;
  chk.packs = [
    packParts('joy', 'JoyCaption', [['LLM/joy.gguf', 5_000_000_000], ['LLM/joy-mmproj.gguf', 800_000_000]], llamaTool, false),
    packParts('pe', 'AI 改寫', [['LLM/qwen4-1.gguf', 20_000_000_000], ['LLM/qwen4-2.gguf', 12_000_000_000]], llamaTool, false),
    packParts('pe_35b', 'Qwen3.6 35B', [['LLM/qwen36.gguf', pe35bBytes]], llamaTool, false),
  ];

  // 單選 joy 或 pe_35b 都會拉 llama.cpp
  for (const id of ['joy', 'pe_35b']) {
    const single = c.buildPlan(chk, new Set([id]));
    assert.equal(single.extras.filter(s => s === 'llama.cpp').length, 1);
    assert.equal(single.disk.dataNeed, 0.8 * gib);
  }

  // 合選 joy + pe + pe_35b：llama.cpp 工具本體與壓縮檔都只算一次
  const combined = c.buildPlan(chk, new Set(['joy', 'pe', 'pe_35b']));
  assert.equal(combined.extras.filter(s => s === 'llama.cpp').length, 1);
  const byId = Object.fromEntries(combined.install.map(p => [p.id, p.bytes]));
  assert.equal(byId.joy, joyBytes + llamaTool);
  assert.equal(byId.pe, peBytes);
  assert.equal(byId.pe_35b, pe35bBytes);
  assert.equal(combined.disk.dataNeed, 0.8 * gib);
  assert.equal(combined.disk.comfyNeed, joyBytes + peBytes + pe35bBytes + llamaTool);

  // 非 NVIDIA 改估 Vulkan 壓縮檔（0.04 GB）
  chk.variant = 'amd';
  const vulkan = c.buildPlan(chk, new Set(['joy', 'pe']));
  assert.equal(vulkan.disk.dataNeed, 0.04 * gib);
});

test('精簡與一般模式互相隔離，不相關配方不混入 install／skip／notInstalled', () => {
  const c = planHarness();
  const chk = fixture();
  chk.packs = [
    packParts('anima', 'Anima', [['diffusion_models/anima.safetensors', 4 * gib]]),
    packParts('moss', 'MOSS', []),
    packParts('studio', '影音工具', [['tool', 1 * gib]]),
    packParts('joy', 'JoyCaption', []),
    packParts('lite_anima', '動漫插畫', [['diffusion_models/anima-turbo-v1.1.safetensors', 4 * gib]]),
    packParts('lite_krea', '寫實攝影', []),
    packParts('lite_moss4', '海報與漫畫', [['diffusion_models/moss.safetensors', 6 * gib]]),
  ];

  // 精簡模式：只顯示已勾選的精簡方案與選配，未勾選的標準包與其他 lite_* 不混入
  const litePlan = c.buildPlan(chk, new Set(['lite_anima', 'joy']));
  assert.deepEqual(litePlan.install.map(p => p.id), ['lite_anima']);
  assert.deepEqual(litePlan.skip.map(p => p.id), ['joy']);
  assert.deepEqual(litePlan.notInstalled, []);

  // 一般模式：所有 lite_* 配方不管已裝未裝都不混入任何清單
  const normalPlan = c.buildPlan(chk, new Set(['anima']));
  assert.deepEqual(normalPlan.install.map(p => p.id), ['anima']);
  assert.deepEqual(normalPlan.skip.map(p => p.id), ['moss', 'joy']);
  assert.deepEqual(normalPlan.notInstalled.map(p => p.id), ['studio']);
  for (const list of [normalPlan.install, normalPlan.skip, normalPlan.notInstalled]) {
    assert.equal(list.some(p => p.id.startsWith('lite_')), false);
  }
});

test('智慧補裝只選已具備模型的共用引擎，分列模型和工具容量', () => {
  const h = planHarness();
  const ready = {...packParts('joy','Joy',[],gib,false),files:2};
  const partial = {...packParts('pe','Qwen',[['part',3*gib]],gib,false),files:4};
  const studio = {...ready,id:'studio'};
  assert.deepEqual(Array.from(h.engineRepairs([ready,partial,studio]), p=>p.id), ['joy']);
  assert.match(h.packMissing(ready), /模型檔已齊.*只需.*1.0 GB/);
  assert.match(h.packMissing(partial), /3.0 GB.*另需.*1.0 GB/);
  assert.equal(h.engineRepairs([{...ready,tool:true}]).length,0);
});

test('MiniMax 自訂配方按路徑計費、保留其他功能、整套切回不殘留',()=>{
  const c=planHarness(),chk=fixture(),sel=new Set(['h3','lite_h3image']);
  const id='mmr_int8_nvfp4_plain',mm=packParts('mmimage','基本包',[['unused',30]]);
  mm.recipes=[{...packParts(id,'選配',[['te',10],['unet',20]]),recipe:{model:'int8'}}];
  chk.packs=[packParts('h3','影片',[['te',10]]),mm,packParts('mmimage_hq','全套',[['hq',90]])];
  c.chooseMini(sel,id);
  assert.deepEqual([...sel],['h3',id]);
  assert.equal(c.selectedPacks(chk,sel).reduce((n,x)=>n+x.missing.bytes,0),30);
  c.chooseMini(sel,'mmimage_hq');
  assert.deepEqual([...sel],['h3','mmimage','mmimage_hq']);
  c.chooseMini(sel,'');assert.deepEqual([...sel],['h3']);
});

test("實際工具逐檔去重：兩個助手共用 llama，但不能吃掉 Tela 或影音工具",()=>{
 const c=planHarness(), chk=fixture();
 const llama={id:"llama",label:"llama.cpp",bytes:769299696,expanded:1300000000,volume:"comfy",ready:false};
 const media=[{id:"tools/node",bytes:37618919,expanded:150000000,volume:"data"},{id:"tools/ffmpeg",bytes:114768076,expanded:450000000,volume:"data"}];
 const tela={id:"tela.bin",label:"Tela",bytes:607675862,expanded:1500000000,volume:"tela"};
 const make=(id,tools)=>({...packParts(id,id,[],tools.reduce((n,t)=>n+t.bytes,0),false),tools});
 chk.packs=[make("pe",[llama]),make("joy",[llama]),make("studio",media),make("tela",[tela])];
 chk.comfy.path="E:\\Engine";
 const plan=c.buildPlan(chk,new Set(["joy","tela","pe","studio"]));
 const download=llama.bytes+tela.bytes+37618919+114768076;
 assert.equal(plan.disk.download,download);
 assert.equal(plan.tools.length,4);
 assert.equal(plan.disk.comfyNeed,llama.expanded);
 assert.equal(plan.disk.dataNeed,download+600000000+tela.expanded);
 assert.equal(plan.disk.retained,download);
 assert.equal(plan.disk.final,llama.expanded+tela.expanded+600000000);
 assert.equal(plan.disk.checks.length,2);
});
test("Tela 本機替代品不等於標準檔，明選才算另裝",()=>{
 const c=planHarness(), chk=fixture();
 const rel="tela/diffusion_models/eros-v1-int4.safetensors",bytes=11773589696;
 chk.packs=[{...packParts("tela","Tela",[[rel,bytes]]),alternative:{name:"alternate.safetensors",rel,bytes}}];
 assert.equal(c.buildPlan(chk,new Set(["tela"])).disk.download,0);
 c.pick.standardTela=true;
 assert.equal(c.buildPlan(chk,new Set(["tela"])).disk.download,bytes);
});

test("分碟要在解壓工作碟和暫存保留碟都容得下壓縮檔，只算一份下載量",()=>{
 const c=planHarness(),chk=fixture();
 chk.comfy={path:"E:\\Engine",ok:false,exists:false,free:6*gib,download_size:2*gib};
 const d=c.buildPlan(chk,new Set()).disk;
 assert.equal(d.download,2*gib);
 assert.equal(d.dataNeed,2*gib);
 assert.equal(d.comfyNeed,5*gib);
 assert.equal(d.total,7*gib);
 assert.equal(d.checks[1][1],7*gib);
 assert.equal(d.short[0][0],"ComfyUI");
 chk.gpu.legacy=true;
 assert.equal(c.buildPlan(chk,new Set()).disk.comfyNeed,5.5*gib);
 c.isLinux=()=>true;
 assert.equal(c.buildPlan(chk,new Set()).disk.comfyNeed,8e9);
});
test("現成資料站沒選任何項目不會帶環境、反推或舊工作流",()=>{
 const c=planHarness(),chk=fixture();
 chk.tagger=false;chk.vcredist=false;chk.workflows_missing=3;chk.rocm10={need:true,bytes:9e8};
 const plan=c.buildPlan(chk,new Set());
 assert.equal(plan.disk.download,0);assert.equal(plan.disk.total,0);assert.deepEqual(Array.from(plan.extras),[]);
});
