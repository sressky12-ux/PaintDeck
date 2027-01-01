const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const src = require("node:fs").readFileSync(require("node:path").join(__dirname, "../ui/js/gen.js"), "utf8");
const name = "moss/moss_edit_chinoll.safetensors";
const noop = () => {};

// 跑生成頁的表單、LoRA 列、用途切換和請求組裝。下載只記錄回呼。
function page(available = [{ name }]) {
  const fields = {}, downloads = [];
  const field = id => fields[id] ??= { value:"", checked:false, lastChild:{}, previousElementSibling:{}, append() {} };
  field("model").value = "moss";
  let images = [{ name:"one.png" }];
  const box = vm.createContext({
    $: sel => field(sel.slice(1)), $$: () => [], structuredClone, downloads,
    app:{ state:{ models:{ unet_family:{ moss:"moss" }, loras:available } } },
    store:{ get:(_, d) => d, set:noop }, refs:{ get:()=>images, set:list=>images=list, isMultiFamily:()=>true, syncView:noop },
    portrait:{ defaults:{} }, promptsec:{ forModel:t=>t }, pe:{ paramsFor:()=>({}), refreshTask:noop },
    promptx:{ refresh:noop }, prompttabs:{ refresh:noop }, speedup:{ fillTurbo:noop },
    loras:{ hideHoverPreview:noop, loraNames:()=>({name}), miniPreview:noop, hoverPreview:noop },
    el:()=>({ append:noop, querySelector:()=>({}) }), document:{ createElement:()=>({dataset:{},append:noop}) }
  });
  vm.runInContext(src.slice(0, src.indexOf("let localTraining")).replace(/^import .*$/gm,"").replace(/^export /gm,"") + `
    fetchListed = (...args) => downloads.push(args.at(-1));
    loadSnapCaps = drawSnapControls = drawKref = renderLocked = renderTrig = rememberEncoders =
      showCtrl = showSheetRef = modelHint = layCount = kRestore = () => {};
    lay = { usable:()=>[], set() {}, get:()=>[] };
    setMode = mode => { S.mode = mode; familyUI(); };
    S.mode = "img2img";
    Object.assign(globalThis, { S, captureDeckBranch, snap: on => { snapEnabled = on; familyUI(); } });
  `, box);
  return Object.assign(box, { field, available, params:()=>structuredClone(box.collectParams()) });
}

test("取消只撤自動列，切單張角色、多張、文生圖及換家族都不夾帶，返回保留強度", () => {
  const g = page();
  g.setMossEdit(true);
  g.setMossEdit(true);
  assert.equal(g.params().moss_edit, "auto");
  assert.deepEqual(g.params().loras, [{ name, strength:1 }]);
  g.S.loras[0].strength = 0;
  g.snap(true);
  assert.equal(g.field("mossEditRow").hidden, true);
  assert.equal(g.params().mode, "multiref");
  assert.ok(g.params().snapref);
  assert.equal(g.S.loras.length, 0);
  assert.equal(g.params().moss_edit, undefined);
  g.snap(false);
  assert.deepEqual(g.params().loras, [{ name, strength:0 }]);
  g.refs.set([{name:"a"}, {name:"b"}]);
  assert.deepEqual(g.params().loras, []); // 重繪 UI 之前也不能送錯
  g.familyUI();
  assert.equal(g.S.loras.length, 0);
  g.refs.set([{name:"a"}]);
  g.familyUI();
  g.setMode("txt2img");
  assert.deepEqual(g.params().loras, []);
  g.setMode("img2img");
  g.field("model").value = "anima";
  g.familyUI();
  assert.deepEqual(g.params().loras, []);
  g.field("model").value = "moss";
  g.familyUI();
  assert.deepEqual(g.params().loras, [{ name, strength:0 }]);
  g.setMossEdit(false);
  assert.deepEqual(g.params().loras, []);
  assert.equal(g.params().moss_edit, undefined);
});

test("手動同名、停用、替代編輯 LoRA 和其他列都不覆寫", () => {
  for (const row of [{name, enabled:false}, {name, enabled:true}, {name:"my_A2R", enabled:true}]) {
    const g = page();
    const rows = [{...row, strength:-0.45}, {name:"style", strength:0, enabled:true}];
    g.S.loras = structuredClone(rows);
    g.setMossEdit(true);
    assert.deepEqual(g.S.loras, rows);
    g.setMossEdit(false);
    assert.deepEqual(g.S.loras, rows);
    assert.equal(g.downloads.length, 0);
  }
});

test("改圖中加掛替代品只退自動列；同名手動重加不繼承自動身分", () => {
  const g = page();
  g.addLora({name:"style", strength:-0.2});
  g.setMossEdit(true);
  g.addLora({name:"portrait_2real", strength:0.55});
  const manual = [{name:"style", strength:-0.2}, {name:"portrait_2real", strength:0.55}];
  assert.deepEqual(g.params().loras, manual);
  g.setMossEdit(false);
  assert.deepEqual(g.params().loras, manual);
  g.addLora({name, strength:0});
  g.setMossEdit(true);
  g.setMossEdit(false);
  assert.deepEqual(g.params().loras, [...manual, {name, strength:0}]);
});

test("自動列與開關可跨草稿還原，舊草稿同名不推定為自動，手動移除不復活", () => {
  const g = page();
  g.setMossEdit(true);
  g.S.loras[0].strength = 0.37;
  const active = g.captureDeckBranch();
  g.snap(true);
  const paused = g.captureDeckBranch();
  g.applyForm({mode:"img2img", loras:[{name, enabled:true, strength:0.6}]});
  assert.equal(g.params().moss_edit, undefined);
  assert.deepEqual(g.params().loras, [{name, strength:0.6}]);
  g.applyForm(paused);
  assert.deepEqual(g.params().loras, []);
  g.snap(false);
  assert.equal(g.params().moss_edit, "auto");
  assert.deepEqual(g.params().loras, [{name, strength:0.37}]);
  g.applyForm(active);
  g.setMossEdit(false);
  assert.deepEqual(g.params().loras, []);
  g.setMossEdit(true);
  g.S.loras.splice(0, 1);
  g.renderLoras();
  g.snap(true);
  g.snap(false);
  assert.deepEqual(g.params().loras, []);
});

test("改圖格式和像素隨草稿還原，固定尺寸與關閉改圖時不夾帶像素", () => {
  const g = page();
  g.field("autoSize").type = "checkbox";
  g.field("autoSize").checked = true;
  g.field("mossEditFormat").value = "ai-toolkit (kv_cache off)";
  g.field("mossEditPixels").value = "812345";
  g.setMossEdit(true);
  const draft = g.captureDeckBranch();
  g.field("autoSize").checked = false;
  assert.equal(g.params().edit_pixels, undefined);
  g.applyForm(draft);
  assert.equal(g.params().moss_edit, "ai-toolkit (kv_cache off)");
  assert.equal(g.params().edit_pixels, 812345);
  g.setMossEdit(false);
  assert.equal(g.params().edit_pixels, undefined);
  assert.equal(g.params().moss_edit, undefined);
});

test("下載完成只套用到仍在等它的改圖用途", () => {
  for (const change of [g=>g.setMossEdit(false), g=>g.snap(true),
    g=>g.applyForm({mode:"img2img", mossEdit:true, loras:[]}), null]) {
    const g = page([]);
    g.setMossEdit(true);
    change?.(g);
    g.available.push({name});
    g.downloads[0]();
    assert.equal(g.S.loras.length, change ? 0 : 1);
  }
});
