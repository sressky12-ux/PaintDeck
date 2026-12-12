const {test}=require("node:test");
const assert=require("node:assert/strict");
const vm=require("node:vm");
const source=require("node:fs").readFileSync(require("node:path").join(__dirname,"../ui/js/updates.js"),"utf8");
const code=source.slice(source.indexOf("let announced"),source.indexOf("function paint("));
test("升級提示顯示一次，離線不誤報已安裝",async()=>{
  const storage=new Map();
  const localStorage={getItem:k=>storage.get(k),setItem:(k,v)=>storage.set(k,v)};
  const controls={releaseWelcome:{hidden:true},releaseDismiss:{},releaseDeps:{},releaseVersion:{}};
  const run=()=>vm.runInNewContext(code+';welcome("26.1212.11")',{F:k=>controls[k],localStorage,api:async()=>({online:false})});
  await run();
  assert.equal(controls.releaseWelcome.hidden,false);
  assert.match(controls.releaseDeps.textContent,/尚未連線/);
  controls.releaseDismiss.onclick();
  await run();
  assert.equal(controls.releaseWelcome.hidden,true);
});
