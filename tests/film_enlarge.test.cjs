const test = require("node:test");
const assert = require("node:assert/strict");
const load = () => import("../ui/js/film/enlarge.js");

test("放大尺寸照倍率換算，寬高一律偶數", async () => {
  const { enlargePlan } = await load();
  assert.deepEqual(enlargePlan(704, 1280, 2), [1408, 2560]);
  assert.deepEqual(enlargePlan(352, 640, 1.5), [528, 960]);
  assert.ok(enlargePlan(353, 641, 1.3).every((n) => n % 2 === 0));
});

test("放大擋掉無效倍率和超出上限的尺寸", async () => {
  const { enlargePlan } = await load();
  for (const bad of [0, 1, -2, 4.1, NaN]) assert.throws(() => enlargePlan(704, 1280, bad), /倍率/);
  assert.throws(() => enlargePlan(2560, 1440, 4), /8192/);
  assert.throws(() => enlargePlan(0, 0, 2), /尺寸/);
});

test("小片提醒重拍，大片只說明原片會留著", async () => {
  const { enlargeHint } = await load();
  assert.match(enlargeHint(352, 640), /重拍/);
  assert.match(enlargeHint(704, 1280), /原片會留著/);
});

test("放大前保留中斷初稿，查不到狀態也不能覆蓋舊任務",async()=>{
  const code=require("node:fs").readFileSync(require("node:path").join(__dirname,"../ui/js/film/shoot.js"),"utf8");
  const prior={ticket:"previous",tela:true,enhanced:true};
  const shot={asset:"one",assets:[{id:"one"}],job:prior};
  for(const online of [true,false]){
    const enlarge=require("node:vm").runInNewContext("("+code.slice(code.indexOf("async function enlarge("),code.indexOf("async function shootTela(")).trim()+")",{
      videos:new Map([["one","clip"]]),taken:()=>false,telaPath:()=>"result",fetch:async()=>({ok:false}),
      api:async url=>{assert.equal(url,"/api/film/jobs/previous");if(!online)throw Error("offline");return {draft:true};}
    });
    await assert.rejects(enlarge(shot,{scale:2,detail:null}),online?/已有初稿/:/offline/);
    assert.equal(shot.job,prior);
  }
});
