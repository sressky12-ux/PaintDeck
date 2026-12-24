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
test("安裝檢查分開列出繪圖、輔助及影片缺件，離線不誤報",()=>{
 const {c}=fixture();
 const state={online:true,audit:{qwen:false,depth:false,h3hq:false,refmod:false,selflift:true}};
 const msg=c.checkupText({},null,state);
 assert.match(msg,/繪圖核心節點　未備齊：千問/);
 assert.match(msg,/輔助功能節點　未備齊：深度辨識/);
 assert.match(msg,/影片選配節點　未備齊：二次取樣、RefMod/);
 assert.doesNotMatch(msg,/SelfLift/);
 assert.doesNotMatch(c.checkupText({},null,{...state,online:false}),/影片選配節點/);
});
test("選配補裝：只在本機、有可靠診斷才列出，共用權重遺失時也能修復",async()=>{
 const {c}=fixture();
 const p={online:true,audit:{gguf:false,h3weight:false,selflift:true,h3hq:false,refmod:false}};
 const kinds=c.repairOptions(p);
 assert.equal(kinds.map(x=>x[0]).join(","),"gguf,selflift,h3hq,refmod");
 for(const q of [{...p,remote:true},{...p,online:false},{online:true},null])assert.equal(c.repairOptions(q).length,0);
 const calls=[];
 c.api=async url=>{calls.push(url);if(url.includes("selflift"))throw Error("中斷")};
 const text=await c.installOptions(kinds,()=>{});
 assert.deepEqual(calls,["/api/plugins/gguf/install","/api/plugins/selflift/install","/api/plugins/h3hq/install","/api/refmod/install"]);
 assert.match(text,/SelfLift.*中斷/);assert.match(text,/重開 ComfyUI/);
 p.audit.h3weight=true;
 assert.equal(c.repairOptions(p).length,3);
 const chunk=c.repairOptions({online:true,audit:{h3chunk:false}});
 c.api=async (url,{json})=>{assert.equal(url,"/api/film/dependencies");assert.equal(json.nodes[0],"ComfyUI-KJNodes");assert.equal(json.install,true);return {installed:json.nodes}};
 assert.match(await c.installOptions(chunk,()=>{}),/重開 ComfyUI/);
 c.api=async()=>({installed:[],unknown:["ComfyUI-KJNodes"]});
 assert.match(await c.installOptions(chunk,()=>{}),/無法安裝/);
});

test("已有完整 INT8 配方，不能誤報缺少另一組基本權重",()=>{
  const {c,report:r}=fixture();
  r.packs=[{id:"mmimage",tool:true,files:3,missing:{missing:2},recipes:[
    {id:"mmr_int8_int8_plain",tool:true,recipe:{pe:false},files:3,missing:{missing:0}},
    {id:"mmr_int8_int8_pe",tool:true,recipe:{pe:true},files:4,missing:{missing:1}}
  ]}];
  assert.equal(c.summary(r).partial.length,0);
  assert.equal(c.summary(r).ready.length,1);
  r.packs[0].recipes[0].missing.missing=1;
  assert.equal(c.summary(r).partial.length,1);
});
