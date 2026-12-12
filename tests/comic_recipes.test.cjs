const { test } = require("node:test");
const assert = require("node:assert/strict");
const {readFileSync}=require("node:fs");
const {join}=require("node:path");
const vm=require("node:vm");
function moduleFns(name,keys,extra={}) {
  const source=readFileSync(join(__dirname,"../ui/js/"+name+".js"),"utf8")
    .replace(/^import .*;\r?\n/gm,"").replace(/^export /gm,"");
  return vm.runInNewContext(source+"\n;({"+keys+"})",{structuredClone,...extra});
}
const CL=moduleFns("comiclayout","geometry,rowsToTree,presetCustom,MAX_PANELS");
const board=moduleFns("comicboard","cells,autoGrid,artURL,ratios,storyLines",{CL,galleryImgUrl:id=>"/img/"+id});
const recipe=moduleFns("recipes","compose,changes",{modeName:{txt2img:"文生圖"}});
test("漫畫台：每行一格保留台詞中的分隔符號，略過空白行",()=>{
  const rows=board.storyLines(" 海岸｜到家了｜真的？\r\n\n 車站 | 再見 ");
  assert.equal(rows.length,2);
  assert.equal(rows[0].line,"到家了｜真的？");
  assert.equal(rows[1].what,"車站");
});
test("漫畫台：單格到八格、所有內建版型均能取得實際長寬比",()=>{
  for(let n=1;n<=8;n++) {
    const p={layout:"custom",custom:board.autoGrid(n)};
    assert.equal(board.cells(p).length,n);
    assert.ok(board.ratios(p).every(r=>r>0&&Number.isFinite(r)));
  }
  for(const layout of ["L3","L4","L4w","L5","L6","K4"])assert.equal(board.ratios({layout}).length,+layout[1]);
  assert.throws(()=>board.autoGrid(9));
});
test("漫畫台：圖庫編號和輸入檔名分開處理",()=>{
  assert.equal(board.artURL(3),"/img/3");
  assert.equal(board.artURL("a b.png"),"/input/a%20b.png");
  assert.equal(board.artURL("../a"),"");
});
test("生成配方：保留提示詞與鎖定角色、換種子不影響原始配方",()=>{
  const orig={prompt:"海",negative:"x",seed:"42",locked:[],loras:[{name:"a",strength:1}]};
  const before={prompt:"山",negative:"y",locked:[{id:1}]};
  const f=recipe.compose(orig,before,"keep",true);
  assert.equal(f.prompt,"山");assert.equal(f.negative,"y");assert.equal(f.seed,"");
  assert.equal(f.locked[0].id,1);
  f.loras[0].strength=.25;
  assert.equal(orig.loras[0].strength,1);
  assert.deepEqual(recipe.compose(orig,before,"full",false),orig);
});
test("生成配方：舊設定以第一張參考圖還原，未指定種子與隨機種子分開顯示",()=>{
  const old=recipe.compose({refs:[{name:"old.png"}]},{},"full",false);
  assert.equal(old.init.name,"old.png");
  assert.equal(old.seed,undefined);
  const row=recipe.changes(old,{seed:""}).find(r=>r[0]==="種子");
  assert.notEqual(row[1],row[2]);
});

test("漫畫內部步驟不會觸發全站切頁",()=>{
  const html=readFileSync(join(__dirname,"../ui/index.html"),"utf8");
  const pages=new Set([...html.matchAll(/<main id="page-([^"]+)"/g)].map(m=>m[1]));
  const targets=[...html.matchAll(/data-page-target="([^"]+)"/g)].map(m=>m[1]);
  assert.ok(targets.includes("api"));
  for(const target of targets)assert.ok(pages.has(target));
  const main=readFileSync(join(__dirname,"../ui/js/main.js"),"utf8");
  assert.doesNotMatch(main,/closest\("button\[data-go\]"\)/);
});
test("切換配方選項時預覽採用實際套用的文字和種子",()=>{
  const before={prompt:"白天",seed:"21",negative:"雨",locked:[]};
  const data={prompt:"夜晚",seed:"14",negative:"雪"};
  const view=recipe.compose(data,before,"keep",true);
  assert.equal(view.prompt,"白天");
  assert.equal(view.negative,"雨");
  assert.equal(recipe.changes(before,view).find(r=>r[0]==="種子")[2],"隨機");
  assert.equal(data.seed,"14");
});
