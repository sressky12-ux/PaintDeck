const {test}=require("node:test");
const assert=require("node:assert/strict");
const src=require('node:fs').readFileSync(__dirname+'/../ui/js/loragroups.js','utf8');
const {snapshot,resolveStack}=Function(src.replace(/^import .*$/gm,'').replace(/^export /gm,'')+';return {snapshot,resolveStack}')();
test("卡匣保留順序、負值、停用、CLIP 零權重，不收進提示詞或種子",()=>{
 const rows=[{name:"B",strength:-.75,enabled:false,prompt:"x"},{name:"A",strength:0,strength_clip:0,seed:111}];
 const saved=snapshot(rows);rows[0].strength=.66;
 assert.deepEqual(saved,[{name:"B",strength:-.75,enabled:false},{name:"A",strength:0,strength_clip:0,enabled:true}]);
 assert.deepEqual(snapshot(resolveStack(saved,rows,()=>false)),saved);
});
test("組合缺檔、家族不合、重複、空資料或壞數值拒絕整組",()=>{
 const rows=[{name:"A",strength:.8},{name:"B",strength:.4}];
 assert.throws(()=>resolveStack(rows,rows.slice(0,1),()=>false),/缺少/);
 assert.throws(()=>resolveStack(rows,rows,x=>x.name==="B"),/不相容/);
 for(const value of [[],null,[rows[1],rows[1]],[{name:"X",strength:NaN}]])assert.throws(()=>snapshot(value));
});
