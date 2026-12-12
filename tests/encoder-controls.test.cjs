const {test} = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const source = require("node:fs").readFileSync(require("node:path").join(__dirname,"../ui/js/gen.js"),"utf8");
const start = source.indexOf("const clipExpected =");
const end = source.indexOf("function encoderUI()",start);
const status = vm.runInNewContext(source.slice(start,end)+"\nencoderStatus");
test("模型預設不需要選檔，SDXL 雙檔缺一或重複會阻止送出",()=>{
  for(const fam of ["sdxl","anima","moss","qwen21","krea2"]) assert.equal(status(fam,"","","")[0],"");
  for(const pair of [["a",""],["","b"],["a","a"]]) assert.equal(status("sdxl",...pair,"")[0],"error");
  for(const v of [0,-1,1.5,13])assert.equal(status("sdxl","","",String(v))[0],"error");
  assert.equal(status("sdxl","clip_l.safetensors","clip_g.safetensors","3")[0],"");
});
test("架構提示容許自訂名稱，常見的 Anima 檔名和巢狀路徑不誤報",()=>{
  assert.equal(status("anima","foo.safetensors","","")[0],"warn");
  assert.equal(status("anima","a\\qwen_3_06b_base.safetensors","","")[0],"");
  assert.equal(status("anima","a/qwen3_0.6b.safetensors","","")[0],"");
});
