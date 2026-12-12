const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const source = fs.readFileSync(require("node:path").join(__dirname,"../ui/js/health.js"),"utf8")
  .replace(/^import .*$/gm,"").replaceAll("export ","");
function fixture({consent=true,fail=false,cancelled=false,route="page",stale=false}={}) {
  const pack={id:"joy",files:2,label:"JoyCaption",tool:false,missing:{missing:0}};
  const report={packs:[pack],variant:"nvidia",build:11505,minimum:12969,download:800000000,llama:false};
  let starts=0, reads=0;
  const c=vm.createContext({
    document:{getElementById:id=>id==="healthProgress"?{}:null},toast(){},
    app:{state:{pe:{available:{adult:true}}},refreshState:async()=>{}},
    confirm:()=>consent,setTimeout:fn=>fn(),
    api:async(url,options)=>{
      if(url==="/api/llm")return {routes:{agent:{brain:route}}};
      if(url==="/api/pe/status")return {running:false};
      if(url==="/api/setup/health"){reads++;return {...report,llama:!!starts&&!stale};}
      if(url==="/api/setup/run"){
        assert.equal(options.headers["X-Anima-Setup"],"1");
        assert.equal(options.json.only,"engine");starts++;return {ok:true};
      }
      if(url==="/api/setup/status")return {running:false,finished:true,cancelled,problems:fail?["驗證失敗"]:[],overall:{done:1,total:1}};
      throw Error(url);
    }
  });
  vm.runInContext(source,c);
  return {c,report,starts:()=>starts,reads:()=>reads};
}
test("已安裝模型才推薦共用引擎，外部環境及未知顯卡不自動更動",()=>{
  const {c,report:r}=fixture();
  assert.equal(c.autoAllowed(r),true);
  for(const p of [{llama:true},{external:true},{variant:"unknown"},{build:0},{packs:[]},{build:r.minimum}])
    assert.equal(c.autoAllowed({...r,...p}),false);
  r.packs[0].missing.missing=1;
  assert.equal(c.autoAllowed(r),false);
  assert.equal(c.summary(r).partial.length,1);
});
test("同時補裝只啟動一次，完成後強制重新檢查",async()=>{
  const f=fixture();
  assert.deepEqual(await Promise.all([f.c.ensureEngine(),f.c.ensureEngine()]),[true,true]);
  assert.equal(f.starts(),1);assert.equal(f.reads(),2);
});
test("拒絕、取消或複檢失敗不繼續原工作",async()=>{
  const f=fixture({consent:false});assert.equal(await f.c.ensureEngine(),false);assert.equal(f.starts(),0);
  await assert.rejects(fixture({fail:true}).c.ensureEngine(),/驗證失敗/);
  await assert.rejects(fixture({stale:true}).c.ensureEngine(),/複檢未通過/);
  await assert.rejects(fixture({cancelled:true}).c.ensureEngine(),/未完成/);
});
test("雲端與 API 路由不查本機，不下載模型",async()=>{
  for(const route of ["cloud","api:local"]){
    const f=fixture({route});assert.equal(await f.c.prepareLocal("agent","35b"),true);assert.equal(f.reads(),0);
  }
});

test("允許自動更新時仍只補裝過舊的共用引擎",async()=>{
  const f=fixture({consent:false});
  assert.equal(await f.c.ensureEngine(true),true);
  assert.equal(f.starts(),1);
  const external=fixture({consent:false});
  external.report.external=true;
  assert.equal(await external.c.ensureEngine(true),false);
  assert.equal(external.starts(),0);
});
