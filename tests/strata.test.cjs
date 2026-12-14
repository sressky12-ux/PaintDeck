const {test} = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const source = require("node:fs").readFileSync(require("node:path").join(__dirname,"../ui/js/llm.js"),"utf8");
test("Strata 新連線預設自動卸載，可關閉並切換至其他服務商", () => {
  const fields = {};
  const F = id => fields[id] ||= {value:"",addEventListener(){}};
  const handlers = source.slice(source.indexOf('F("lfProvider").onchange'), source.indexOf('F("lfSave").onclick'));
  vm.runInNewContext(source.slice(source.indexOf("function localRows"), source.indexOf("function editProfile")) + handlers,
    {F, D:{providers:[{id:"strata"},{id:"other"}]}});
  F("lfProvider").value = "strata";
  F("lfProvider").onchange();
  assert.equal(F("lfStrata").checked,true);
  assert.equal(F("lfLaunchRow").hidden,true);
  F("lfStrata").checked = false;
  F("lfStrata").onchange();
  assert.equal(F("lfLaunchRow").hidden,false);
  F("lfProvider").value = "other";
  F("lfProvider").onchange();
  assert.equal(F("lfStrataRow").hidden,true);
  assert.equal(F("lfLocal").checked,false);
});
