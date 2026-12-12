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
test("Anima 單張可選 SnapRef，多張自動切換；MOSS 要開角色參考才走多圖；其他模式維持原行為", () => {
  const source = gen.match(/function effectiveMode\([\s\S]*?\n\}/)[0];
  const mode = (family, n, snapEnabled, page = "img2img") => vm.runInNewContext(source + ";effectiveMode()", {
    S: { mode: page }, fam: () => family, refs: { get: () => Array(n) }, snapEnabled
  });
  assert.equal(mode("anima", 1, false), "img2img");
  assert.equal(mode("anima", 1, true), "multiref");
  assert.equal(mode("anima", 2, false), "multiref");
  assert.equal(mode("anima", 2, true, "inpaint"), "inpaint");
  assert.equal(mode("qwen21", 1, true), "img2img");
  assert.equal(mode("mmimage", 2, false), "multiref");
  assert.equal(mode("moss", 2, true), "multiref", "MOSS 開了角色參考（SnapRef-Moss）才走多圖");
  assert.equal(mode("moss", 2, false), "img2img");
});
test("生成頁把單張 SnapRef 的強度、模式與輸出尺寸送進請求", async () => {
  const controls = { model: { value: "anima-turbo" }, prompt: { value: "running" }, negative: { value: "" },
    seed: { value: "" }, width: { value: "832" }, height: { value: "1216" }, count: { value: "1" }, genNodeWrap: { hidden: true } };
  const requests = [];
  const ctx = {
    F: id => controls[id] ||= { value: "", hidden: false }, S: { mode: "img2img", loras: [], pending: new Map() },
    app: { state: { online: true } }, initialTraining: null, localTraining: null, confirmGenWhileTraining: () => false,
    refreshGenNode() {}, snapActive: () => true, snapEnabled: true, snapSettings: { mode: "char", fidelity: 0 },
    fam: () => "anima", isTurboModel: () => true, pe: { beforeGenerate: () => true, paramsFor: () => ({}) },
    promptsec: { forModel: t => t }, refs: { get: () => [{ name: "character.png", strength: 0 }], check: () => null },
    viewsrc: { inputRevision: () => 0 }, layOn: () => false, editOn: () => false, lk: { withLocked: t => t },
    api: async (url, body) => { requests.push({ url, ...body.json }); return { jobs: [{ job: "fake", seed: 1 }] }; },
    renderStrip() {}, promptx: { remember() {} }, toast: message => assert.fail(message)
  };
  const functions = ["effectiveMode", "collectParams", "generate"].map(name =>
    gen.match(new RegExp("(?:async )?function " + name + "\\([\\s\\S]*?\\n\\}"))[0]);
  functions.unshift(gen.slice(gen.indexOf("const clipExpected ="),gen.indexOf("function advHint()")));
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
