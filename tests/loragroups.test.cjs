const {test}=require("node:test");
const assert=require("node:assert/strict");
const src=require('node:fs').readFileSync(__dirname+'/../ui/js/loragroups.js','utf8');
const {snapshot,resolveStack,writeGroup,isGroup,changes}=Function(src.replace(/^import .*$/gm,'').replace(/^export /gm,'')+';return {snapshot,resolveStack,writeGroup,isGroup,changes}')();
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

test("舊版只在明確拒絕組合類型後改用標記格式，升級後沿用同一筆",async()=>{
 const data={loras:snapshot([.65,.7,.45,1.4,.55,1.2].map((strength,i)=>({name:"L"+i,strength})))};
 const body={name:"too_high",kind:"lora_group",family:"anima",data};
 const calls=[];
 const old=await writeGroup(body,async b=>{
   calls.push(b);
   if(b.kind==="lora_group")throw {status:400,data:{error:"不認得的類型"}};
   return {...b,id:11};
 });
 assert.equal(calls.length,2);
 assert.equal(isGroup(old),true);
 assert.deepEqual(old.data.loras,data.loras);
 assert.equal(isGroup({...body,kind:"set"}),false);
 assert.equal(data.paintdeck_lora_group,undefined);
 const upgraded=await writeGroup({...body,id:old.id},async b=>b);
 assert.equal(upgraded.kind,"lora_group");
 assert.equal(upgraded.id,11);
});
test("斷線、資料錯誤與伺服器故障不會重複送出",async()=>{
 for(const e of [Error("timeout"),{status:400,data:{error:"缺少內容"}},{status:500,data:{error:"不認得的類型"}}]){
   let n=0;
   await assert.rejects(writeGroup({},async()=>{n++;throw e}),error=>error===e);
   assert.equal(n,1);
 }
});

test("組合覆寫比對辨識路徑、排序、增減與 CLIP 零值",()=>{
 const a=snapshot([{name:"a/X",strength:1},{name:"b/X",strength:.3},{name:"C",strength:1}]);
 const b=snapshot([{name:"b/X",strength:.2,enabled:false,strength_clip:0},{name:"a/X",strength:1},{name:"D",strength:1}]);
 const diff=changes(a,b);
 assert.deepEqual(changes(a,a),[]);
 assert.match(diff[0],/b\/X.*#2 → #1.*0.3 → 0.2.*CLIP — → 0.*改為停用/);
 assert.match(diff[1],/a\/X.*#1 → #2/);
 assert.deepEqual(diff.slice(2),["＋ D","− C"]);
});
