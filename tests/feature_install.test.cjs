const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const path = require("node:path");
const code = fs.readFileSync(path.join(__dirname,"../ui/js/feature-install.js"),"utf8")
  .replace(/^import .*$/gm,"").replace("export function","function");
function fixture(files, allow=true, status="done") {
  const calls=[], notices=[];
  let refresh=0;
  const ctx = vm.createContext({
    confirm: msg => {notices.push(msg);return allow;},
    toast: msg => notices.push(msg),
    app:{refreshState:async()=>refresh++},
    setTimeout:fn=>fn(),
    api:async (url,options)=>{
      calls.push(options?.json || url);
      if(options?.json.check_pack) return {files:calls.some(c=>c.rel) && status==="done" ? [] : files};
      if(options?.json.rel) return {id:17};
      return {downloads:[{id:17,status}]};
    },
  });
  vm.runInContext(code,ctx);
  return {calls,notices,refresh:()=>refresh,ensure:()=>ctx.ensureFeature("joy","JoyCaption")};
}
const files=[{rel:"LLM/a",size:4900000000},{rel:"LLM/b",size:900000000}];
test("補裝只列缺檔，已有或拒絕時不發下載請求",async()=>{
  const a=fixture([]),b=fixture(files,false);
  assert.equal(await a.ensure(),true);
  assert.equal(a.notices.length,0);
  assert.equal(await b.ensure(),false);
  assert.equal(b.calls.length,1);
  assert.match(b.notices[0],/5\.80 GB/);
});
test("同一功能同時觸發只下載一次，兩個檔案齊全才重新整理",async()=>{
  const a=fixture(files);
  assert.deepEqual(await Promise.all([a.ensure(),a.ensure()]),[true,true]);
  assert.deepEqual(a.calls.filter(c=>c.rel).map(c=>c.rel),["LLM/a","LLM/b"]);
  assert.equal(a.refresh(),1);
});
test("中斷時停止後續檔案，保留重新補裝入口",async()=>{
  const a=fixture(files,true,"cancelled");
  assert.equal(await a.ensure(),false);
  assert.equal(await a.ensure(),false);
  assert.deepEqual(a.calls.filter(c=>c.rel).map(c=>c.rel),["LLM/a","LLM/a"]);
  assert.equal(a.refresh(),0);
});

test("下載已結束但實體檔複檢失敗，不續跑原功能",async()=>{
  const ctx = vm.createContext({
    confirm:()=>true, toast(){}, setTimeout:fn=>fn(),
    app:{refreshState:async()=>assert.fail('不應繼續')},
    api:async(url,opts)=>opts?.json?.check_pack ? {files} :
      opts?.json?.rel ? {id:8} : {downloads:[{id:8,status:"done"}]}
  });
  vm.runInContext(code,ctx);
  assert.equal(await ctx.ensureFeature("joy","JoyCaption"),false);
});
