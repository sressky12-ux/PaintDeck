const {test}=require("node:test");
const assert=require("node:assert/strict");
const fs=require("node:fs");
const path=require("node:path");
const vm=require("node:vm");
const files=require("../resources/share/models_full.json");
const backups=require("../resources/share/mirrors.json");

test("魔搭備援必須對應有雜湊的清單模型並鎖定版本",()=>{
  const catalog=new Map(files.map(file=>[file.url,file]));
  assert.ok(Object.keys(backups).length>0);
  for(const [original,mirror] of Object.entries(backups)){
    const model=catalog.get(original);
    assert.ok(model,original);
    assert.match(model.sha256,/^[a-f0-9]{64}$/);
    assert.ok(model.size>0);
    const url=new URL(mirror);
    assert.equal(url.origin,"https://www.modelscope.cn");
    assert.equal(url.username+url.password+url.search+url.hash,"");
    assert.match(url.pathname,/^\/models\/[^/]+\/[^/]+\/resolve\/[a-f0-9]{40}\//);
  }
});

test("安裝助手低速時使用 B/s 或 KB/s，避免顯示為零",()=>{
  const js=fs.readFileSync(path.resolve(__dirname,"../ui/js/setup.js"),"utf8");
  const rate=vm.runInNewContext(js.slice(js.indexOf("function fmtRate("),js.indexOf("function fmtEta("))+";fmtRate");
  assert.equal(rate(523),"523 B/s");
  assert.equal(rate(102400),"100 KB/s");
  assert.equal(rate(1572864),"1.5 MB/s");
});
