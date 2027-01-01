const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const { readFileSync } = require("node:fs");
const source = readFileSync(require("node:path").join(__dirname, "../ui/js/gen.js"), "utf8");
const tick = () => new Promise(resolve => setImmediate(resolve));
const caps = { installed:true, adapters:["v3"], modes:["cs"] };

function panel(family = "anima", count = 1) {
  const fields = {}, requests = [], timers = [];
  const F = id => fields[id] ??= { classList:{toggle(){}}, previousElementSibling:{}, replaceChildren(...items) { this.items = items; }, append() {} };
  const ctx = vm.createContext({
    localTarget:()=>true, portrait:{defaults:{}}, F, S:{ mode:"img2img", family }, fam:() => ctx.S.family, isTurboModel:() => false,
    refs:{ get:() => Array(count), syncView(){} }, el:(_, o, label) => label, $$:() => [],
    api:url => new Promise((resolve, reject) => requests.push({ url, resolve, reject })),
    setTimeout:fn => timers.push(fn)
  });
  const panelCode = source.slice(source.indexOf("let snapEnabled"), source.indexOf("const F = (id)"));
  vm.runInContext(panelCode.replace("export function", "function") +
    source.match(/function effectiveMode\([\s\S]*?\n\}/)[0] + "\nsnapEnabled = true;\n" +
    source.match(/F\("snapRetry"\).onclick = async \(\) => \{[\s\S]*?\n  \};/)[0], ctx);
  F("steps").value = "31";
  ctx.syncSnapPanel();
  return { ctx, F, requests, timers };
}

for (const family of ["anima", "moss"]) for (const count of [1, 2]) {
  test(`${family} ${count} 張，離線後上線只補查一次並保留設定`, async () => {
    const { ctx, F, requests, timers } = panel(family, count);
    requests[0].reject(Error("offline"));
    await tick();
    assert.equal(F("snapRetry").hidden, false);
    assert.equal(timers.length, 0);
    F("steps").value = "27";
    ctx.onSnapConnection(true);
    ctx.onSnapConnection(true);
    ctx.syncSnapPanel();
    assert.equal(requests.length, 2);
    assert.equal(requests[1].url, "/api/snapref?family=" + family);
    assert.equal(F("snapRetry").hidden, true);
    const adapter=family==="moss"?"snapref_moss_v1_pre1_fp8.safetensors":"v3";
    requests[1].resolve({...caps,adapters:[adapter]});
    await tick();
    if (family === "moss") {
      assert.match(F("snapStatus").textContent, /新版 SnapRef v4/);
      assert.equal(F("snapInstall").href, "/setup#models/moss_v4");
      assert.equal(F("snapRetry").hidden, true);
    } else assert.equal(F("snapStatus").hidden, true);
    assert.ok(F("snapAdapter").items[0].includes(adapter));
    assert.equal(F("steps").value, "27");
    ctx.S.mode = "txt2img";
    ctx.syncSnapPanel();
    assert.equal(F("steps").value, "31");
  });
}

test("上線後才收到舊錯誤，延遲補查一次，持續失敗可手動偵測", async () => {
  const { ctx, F, requests, timers } = panel();
  ctx.onSnapConnection(true);
  requests[0].reject(Error("late"));
  await tick();
  timers.shift()();
  requests[1].reject(Error("again"));
  await tick();
  assert.equal(timers.length, 0);
  assert.equal(F("snapRetry").hidden, false);
  await Promise.all([F("snapRetry").onclick(), requests[2].resolve(caps)]);
  assert.equal(F("snapRetry").hidden, true);
  assert.equal(F("snapStatus").hidden, true);
});

test("切換家族取消舊計時器，關閉面板忽略晚到回應", async () => {
  const { ctx, F, requests, timers } = panel("anima", 2);
  ctx.onSnapConnection(true);
  requests[0].reject(Error("temporary"));
  await tick();
  ctx.S.family = "moss";
  ctx.syncSnapPanel();
  timers.shift()();
  assert.equal(requests.length, 2);
  ctx.S.mode = "txt2img";
  ctx.syncSnapPanel();
  requests[1].reject(Error("late"));
  await tick();
  assert.equal(F("snapRetry").hidden, true);
  assert.equal(F("snapStatus").hidden, true);
  assert.equal(timers.length, 0);
});

test("缺節點或缺權重只提供手動重查", async () => {
  for (const installed of [false, true]) {
    const { ctx, F, requests, timers } = panel();
    requests[0].resolve({ installed, adapters:[] });
    await tick();
    ctx.onSnapConnection(true);
    assert.equal(requests.length, 1);
    assert.equal(timers.length, 0);
    assert.equal(F("snapRetry").hidden, false);
    assert.match(F("snapStatus").textContent, installed ? /權重/ : /節點/);
  }
});

test("MOSS SFT 不因為 v4 排在第一個就自動錯配，Base 也不退回 PRE1", async()=>{
  const {ctx,F,requests}=panel("moss");
  const base="moss_image_base_int8_convrot.safetensors",sft="moss_image_sft_int8_convrot.safetensors";
  const v4="snapref_moss_v4_fp8.safetensors",legacy="snapref_moss_v1_pre1_fp8.safetensors";
  F("model").options=[{value:sft},{value:base}];
  F("model").value=sft;
  requests[0].resolve({...caps,adapters:[v4],moss_v4:true});
  await tick();
  assert.equal(ctx.autoAdapter(),"");assert.equal(F("snapUseBase").hidden,false);
  F("model").value=base;assert.equal(ctx.autoAdapter(),v4);
  vm.runInContext('snapCaps.adapters=["'+legacy+'"]',ctx);
  assert.equal(ctx.autoAdapter(),"");
  F("model").value=sft;assert.equal(ctx.autoAdapter(),legacy);
});
