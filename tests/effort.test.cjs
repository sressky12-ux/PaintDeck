const {test}=require("node:test");
const assert=require("node:assert/strict");
const vm=require("node:vm");
const fs=require("node:fs"),path=require("node:path");
const src=fs.readFileSync(path.join(__dirname,"../ui/js/llm.js"),"utf8");
const make=(rows,api)=>{
  const env={document:{querySelectorAll:()=>rows},api,toast(){},D:null};
  vm.runInNewContext(src.slice(src.indexOf("const effortQueue"),src.indexOf("function paintRoutes")),env);
  return env;
};
test("改寫面板與設定頁同步，快速變更依序保存，失敗時還原",async()=>{
  const rows=["rewrite","rewrite","agent"].map(effort=>({dataset:{effort}})),calls=[];
  const app=make(rows,async(url,{json})=>{
    assert.equal(url,"/api/llm/routes");
    calls.push(json.rewrite.effort);
    assert.deepEqual(Object.keys(json.rewrite),["effort"]);
    if(calls.length===3)throw Error("offline");
    return json;
  });
  app.readEfforts({rewrite:{effort:"auto"},agent:{effort:"off"}});
  const set=value=>app.changeEffort({target:{dataset:{effort:"rewrite"},value}});
  await Promise.all([set("low"),set("high")]);
  assert.deepEqual(rows.map(r=>r.value),["high","high","off"]);
  await set("auto");
  assert.deepEqual(rows.map(r=>r.value),["high","high","off"]);
  await set("auto");
  assert.deepEqual(calls,["low","high","auto","auto"]);
  assert.deepEqual(rows.map(r=>r.value),["auto","auto","off"]);
});
