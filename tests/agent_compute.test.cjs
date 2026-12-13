const {test}=require("node:test");
const assert=require("node:assert/strict");
const fs=require("node:fs"),path=require("node:path"),vm=require("node:vm");
const read=p=>fs.readFileSync(path.join(__dirname,"../ui",p),"utf8");
const js=read("js/agent.js");
const control=js.slice(js.indexOf("function validCompute("),js.indexOf("function paintSettings()"));
const {validCompute,computePolicy}=vm.runInNewContext(control+";({validCompute,computePolicy})");
test("自動分配與手動層數互斥，區分零、留空、超出範圍",()=>{
 for(const cfg of [{},{cpu_moe:0},{gpu_layers:99},{fit_mib:512},{fit_mib:4096},{ctx:65536,flash:false,kv:16}])assert.ok(validCompute(cfg));
 for(const cfg of [{threads:0},{threads:129},{fit_mib:256},{fit_mib:999},{fit_mib:1280,cpu_moe:37},{gpu_layers:1,cpu_moe:0},{kv:4,flash:false},{args:"foo"},{ctx:1}])assert.ok(!validCompute(cfg));
});
test("三個預設與自訂對應",()=>{
 assert.equal(computePolicy({cpu_moe:99}),"eco");
 assert.equal(computePolicy({fit_mib:1280}),"fast");
 assert.equal(computePolicy({fit_mib:2048}),"balanced");
 assert.equal(computePolicy({cpu_moe:0}),"manual");
});
test("控制台的欄位識別碼都唯一且存在",()=>{
 const html=read("index.html");
 for(const m of control.matchAll(/\$\("(\w+)"\)/g))assert.equal(html.split('id="ag'+m[1]+'"').length,2,m[1]);
});
