const {test} = require("node:test");
const A = require("node:assert/strict");
const load = () => import("../ui/js/film/pair-view.js");

test("版本比較從片頭同步，或將 39 格與 73 格的撞擊對在同一拍", async () => {
  const {overlap} = await load();
  A.deepEqual(overlap(39,73),{from:[0,0],at:0,count:39});
  A.deepEqual(overlap(39,73,17,32),{from:[0,15],at:17,count:39});
  A.deepEqual(overlap(73,39,32,17),{from:[15,0],at:17,count:39});
  A.deepEqual(overlap(39,73,0,72),{from:[0,72],at:0,count:1});
  A.deepEqual(overlap(39,73,38,72),{from:[0,34],at:38,count:39});
  for (const a of [39,40,-1,NaN,0.5]) {
    A.throws(()=>overlap(39,73,a,10), /首格/);
  }
  A.throws(()=>overlap(39,73,0,73));
  A.throws(()=>overlap(0,73));
});
test("窮舉短片對點，片段首尾都不超出任何一版",async()=>{
  const {overlap}=await load();
  for(let left=1;left<=16;left++)for(let right=1;right<=16;right++)
    for(let a=0;a<left;a++)for(let b=0;b<right;b++){
      const {from:[x,y],at,count}=overlap(left,right,a,b);
      A.equal(x+at,a);A.equal(y+at,b);A.equal(Math.min(x,y),0);
      A.equal(Math.min(left-x-count,right-y-count),0);
      A.ok(count>=1&&at>=0&&at<count);
    }
});
test("對齊中間幀讀成片姿勢，不能把接續時的 22 格、首尾或已停用的姿勢當打點", async () => {
  const {singlePose}=await load();
  const asset={length:56,recipe:{request:{pins:[39,77]},shot:{length:56,poses:[{at:0},{at:17},{at:22,off:true},{at:55}]}}};
  A.equal(singlePose(asset),17);
  A.equal(singlePose({...asset,length:39}),null);
  asset.recipe.shot.poses.push({at:22});
  A.equal(singlePose(asset),null);
  for(const poses of [null,[],{},[null,{at:"17"}],[{at:0},{at:55}]]){
    asset.recipe.shot.poses=poses;
    A.equal(singlePose(asset),null);
  }
  A.equal(singlePose({}),null);
});

test("單版對照只讀該版拍攝單的原片，排除目錄、衝突、多片、停用與不明時長",async()=>{
 const {comparisonSource}=await load();
 const f={name:'h3_a1_full.mp4',label:'原片.mp4',role:'video',frames:56,secs:2.54};
 const meta={items:[f]};
 const s={asset:'b',assets:[{id:"a"},{id:'b',recipe:{shot:{telaMedia:meta}}}],telaMedia:{items:[{...f,name:'h3_11_full.mp4'}]}};
 const before=structuredClone(s),x=comparisonSource(s);
 A.equal(x.url,'/input/h3_a1_full.mp4');A.equal(x.length,56);A.deepEqual(s,before);
 A.equal(comparisonSource({...s,asset:'a'}),null);
 A.equal(comparisonSource({...s,assets:[...s.assets,{id:x.id}]}),null);
 for (const items of [[f,f],[{...f,off:true}],[{...f,name:'../file.mp4'}],[{...f,role:'audio'}],[{...f,frames:null,secs:0}]]){
  meta.items=items;A.equal(comparisonSource(s),null);
 }
 meta.items=[{...f,frames:null,secs:2.3333,role:'canvas'}];A.equal(comparisonSource(s).length,56);
 meta.off=true; A.equal(comparisonSource(s),null);
});
