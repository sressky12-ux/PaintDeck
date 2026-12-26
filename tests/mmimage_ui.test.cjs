const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const { readFileSync } = require("node:fs");
const read = (file) => readFileSync(require("node:path").join(__dirname, "..", file), "utf8");
const gen = read("ui/js/gen.js");

test("切換家族保留整匣參考圖，並依現在的上限檢查", () => {
  const refs = read("ui/js/refs.js").replace(/^import .*$/gm, "").replace(/^export /gm, "");
  const box = vm.createContext({ toast() {} });
  vm.runInContext(refs + "\nrefs = Array(16).fill({}); ctx = {family: () => 'mmimage'};", box);
  assert.equal(vm.runInContext("maxRefs()", box), 16);
  vm.runInContext("ctx.family = () => 'qwen21'", box);
  assert.equal(vm.runInContext("maxRefs()", box), 10);
  assert.match(vm.runInContext("check('')", box), /10/);
  assert.equal(vm.runInContext("get().length", box), 16);
  vm.runInContext("ctx.family = () => 'anima'", box);
  assert.equal(vm.runInContext("maxRefs()", box), 8);
  assert.match(vm.runInContext("check('')", box), /8/);
  assert.equal(vm.runInContext("get().length", box), 16);
});
const snapFamilies = gen.match(/const SNAP_FAMS = [^;]+;/)[0];
test("Anima 和 MOSS 單張可選 SnapRef，多張自動切換，其他模式維持原行為", () => {
  const source = gen.match(/function effectiveMode\([\s\S]*?\n\}/)[0];
  const mode = (family, n, snapEnabled, page = "img2img", singleRefModel = "") => vm.runInNewContext(snapFamilies + source + ";effectiveMode()", {
    S: { mode: page }, fam: () => family, refs: { get: () => Array(n) }, snapEnabled, singleRefModel, F: () => ({value:family})
  });
  assert.equal(mode("anima", 1, false), "img2img");
  assert.equal(mode("anima", 1, true), "multiref");
  assert.equal(mode("anima", 2, false), "multiref");
  assert.equal(mode("anima", 2, true, "inpaint"), "inpaint");
  assert.equal(mode("qwen21", 1, true), "img2img");
  assert.equal(mode("mmimage", 2, false), "multiref");
  for (const f of ["qwen21","mmimage"]) {
    assert.equal(mode(f, 1, false, "img2img", f), "multiref");
    assert.equal(mode(f, 1, false, "img2img", "another-model"), "img2img");
    assert.equal(mode(f, 1, false, "inpaint", f), "inpaint");
  }
  assert.equal(mode("moss", 2, true), "multiref", "MOSS 支援角色參考");
  assert.equal(mode("moss", 2, false), "multiref");
  assert.equal(mode("moss", 1, false), "img2img");
  assert.equal(mode("moss", 1, true), "multiref");
});
test("生成頁把單張 SnapRef 的強度、模式與輸出尺寸送進請求", async () => {
  const controls = { model: { value: "anima-turbo" }, prompt: { value: "running" }, negative: { value: "" },
    seed: { value: "" }, width: { value: "832" }, height: { value: "1216" }, count: { value: "1" }, genNodeWrap: { hidden: true } };
  const requests = [];
  const ctx = {
    F: id => controls[id] ||= { value: "", hidden: false }, S: { mode: "img2img", loras: [], pending: new Map() },
    app: { state: { online: true } }, initialTraining: null, localTraining: null, confirmGenWhileTraining: () => false,
    localTarget: () => true, hold: f=>f(), snapCaps:{adapters:["v3"]},
    currentCheck:()=>({family:"anima"}), featureRequest:()=>({reference:true}),
    showCheck: async rows=>{ assert.equal(rows[0].family,"anima");assert(rows[0].reference);return true; },
    portrait:{variations:()=>null}, kActive:()=>false, refreshGenNode() {}, snapActive: () => true, snapEnabled: true, snapSettings: { mode: "char", fidelity: 0 },
    fam: () => "anima", isTurboModel: () => true, pe: { beforeGenerate: () => true, paramsFor: () => ({}) },
    promptsec: { forModel: t => t }, refs: { get: () => [{ name: "character.png", strength: 0 }], check: () => null },
    viewsrc: { inputRevision: () => 0 }, layOn: () => false, editOn: () => false, lk: { withLocked: t => t },
    api: async (url, body) => { requests.push({ url, ...body.json }); return { jobs: [{ job: "fake", seed: 1 }] }; },
    hold:fn=>fn(), currentCheck:()=>({model:controls.model.value}), snapCaps:{adapters:["v3"]},
    featureRequest:p=>({family:p.family}), localTarget:()=>true, showCheck:async rows=>{assert.equal(rows[0].family,"anima");return true;},
    registerSubmittedJob:j=>assert.equal(j.job,"fake"),
    renderStrip() {}, promptx: { remember() {} }, toast: message => assert.fail(message)
  };
  const functions = ["effectiveMode", "collectParams", "generate"].map(name =>
    gen.match(new RegExp("(?:async )?function " + name + "\\([\\s\\S]*?\\n\\}"))[0]);
  functions.unshift(snapFamilies, gen.slice(gen.indexOf("const clipExpected ="),gen.indexOf("function advHint()")));
  await vm.runInNewContext(functions.join("\n") + "\ngenerate()", ctx);
  assert.equal(requests.length, 1);
  const { url, params } = requests[0];
  assert.equal(url, "/api/generate");
  assert.equal(params.mode, "multiref");
  assert.equal(params.refs[0].strength, 0);
  assert.equal(params.refs[0].image, "character.png");
  assert.deepEqual({ ...params.snapref }, { mode: "char", fidelity: 0 });
  assert.deepEqual([params.width, params.height], [832, 1216]);
});
test("MiniMax 官方比例、4MP 預設與 32 對齊", () => {
  const size = vm.runInNewContext("(" + gen.match(/function mmSize\([\s\S]*?\n\}/)[0] + ")");
  assert.deepEqual({...size("1:1", 4)}, {w:2048, h:2048});
  for (const [ratio, mp] of [["16:9",16], ["21:9",20]]) {
    const {w,h} = size(ratio,mp);
    assert.equal(w % 32 + h % 32, 0);
    assert.ok(Math.abs(w*h/(mp*1024*1024)-1)<0.03);
  }
});
test("生成頁依 MiniMax 家族收起負面詞", () => {
  assert.ok(gen.includes('F("negDetails").hidden = mm'));
});

test("延遲的上傳不會寫進下一份草稿，連續匯入依選圖順序完成", async () => {
  const source = read("ui/js/refs.js").replace(/^import .*$/gm, "").replace(/^export /gm, "");
  let release;
  const pending = new Promise(resolve => { release = resolve; });
  const names = [];
  const box = vm.createContext({
    $:()=>null, toast(){}, uploadFile:async f=>{
      names.push(f.name);
      if (f.name === "slow") await pending;
      return {name:f.name};
    }
  });
  vm.runInContext(source + '\nctx={family:()=>"anima",save(){}};globalThis.r={get,set,addFiles};',box);
  const image = name=>({name,type:"image/png"});
  const a=box.r.addFiles([image('slow')]);
  await new Promise(resolve=>setImmediate(resolve));
  box.r.set([image('new')]);
  const b=box.r.addFiles([image('a'),image('b')]);
  const c=box.r.addFiles([image('c')]);
  assert.deepEqual(names,['slow']);
  release();
  await Promise.all([a,b,c]);
  assert.deepEqual(Array.from(box.r.get(),it=>it.name),['new','a','b','c']);
});

test("MOSS 的角色參考不套用原生多圖提示詞檢查", () => {
  const source = read("ui/js/refs.js").replace(/^import .*$/gm, "").replace(/^export /gm, "");
  const box=vm.createContext({toast:()=>assert.fail("不應提醒插入 image 標記")});
  vm.runInContext(source+'\nctx={family:()=>"moss"};refs=[{},{}];',box);
  assert.equal(vm.runInContext('check("")',box),null);
});

test("同一份草稿切換 Anima 與 MOSS，各自保留單張用途及權重", () => {
  const ctx = vm.createContext({portrait:{defaults:{}},snapEnabled:true,snapSettings:{mode:"style",adapter:"v3",fidelity:0}});
  vm.runInContext(snapFamilies + gen.slice(gen.indexOf("let snapOwner"),gen.indexOf("function syncSnapPanel")),ctx);
  ctx.selectSnapProfile("anima");
  ctx.selectSnapProfile("moss");
  assert.equal(ctx.snapEnabled,false);
  assert.equal(ctx.snapSettings.adapter,undefined);
  ctx.snapSettings.strength=1.35;
  ctx.selectSnapProfile("qwen21");
  ctx.selectSnapProfile("anima");
  assert.equal(ctx.snapEnabled,true);
  assert.deepEqual({...ctx.snapSettings},{mode:"style",adapter:"v3",fidelity:0});
  ctx.selectSnapProfile("moss");
  assert.equal(ctx.snapSettings.strength,1.35);
});
