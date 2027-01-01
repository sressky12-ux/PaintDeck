const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const gen = require("node:fs").readFileSync(require("node:path").join(__dirname,"../ui/js/gen.js"),"utf8");
function route(data, style = "anime") {
  const src=gen.slice(gen.indexOf("let stages = {}"),gen.indexOf("function familySwitch()"));
  return JSON.parse(JSON.stringify(vm.runInNewContext(src+";stages=stageFields(data);stageParams()", {structuredClone,data,F:id=>id==="stripRefine"?{checked:style!=="off"}:{value:style}})));
}
test("同家族沿用、停用和獨立 LoRA 可分辨，舊設定不注入底模",()=>{
  assert.deepEqual(route({}),{});
  assert.deepEqual(route({edit_loras:[],refine_loras:[{name:"b",strength:0.5},{name:""}]}),
    {edit_loras:[],refine_loras:[{name:"b",strength:0.5}]});
});
test("關閉精修不送上一顆底模或精修 LoRA，重開可還原",()=>{
  const saved={edit_model:"a",refine_model:"b",refine_family:"sdxl",refine_loras:[]};
  assert.deepEqual(route(saved,"off"),{edit_model:"a"});
  assert.deepEqual(route(saved,"photo"),saved);
  assert.deepEqual(route(saved,"anime"),saved);
});
