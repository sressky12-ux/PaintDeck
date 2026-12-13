const {test}=require("node:test");
const assert=require("node:assert/strict");
const {readFileSync}=require("node:fs");
const load=(name,fields)=>Function(readFileSync(__dirname+"/../ui/js/"+name+".js","utf8")
  .replace(/^import .*$/gm,"").replace(/^export /gm,"")+"\nreturn {"+fields+"}")();
const {completePage,visualRefs}=load("comicchat","completePage,visualRefs");
const {speech}=load("comicboard","speech");
const page=()=>({id:1,chars:[{name:"白",refs:["ref.jpg","coat.jpg"]}],
  panels:[{locked:true,pick:1},{pick:"local.png",takes:[{id:3},{id:"local.png"}]},{}]});
test("看圖來源、選圖、其他候選與純文字分流",()=>{
  const p=page();
  assert.deepEqual(visualRefs(p).map(x=>x.id),["ref.jpg",1,"local.png"]);
  assert.deepEqual(visualRefs(p,"all").map(x=>x.id),["ref.jpg","coat.jpg",1,"local.png",3]);
  assert.deepEqual(visualRefs(p,"off"),[]);
  assert.equal(visualRefs({panels:[],runs:[{page:9,fix:10},{page:2}]})[0].id,10);
});
function rig(){
  let p=page(),seq=10;
  const draws=[],stages=[];
  return {draws,stages,project:()=>p,rounds:1,progress(){},check(){},
    ask:async stage=>{
      stages.push(stage);
      return {panels:stage==="plan"?[{index:1,what:"locked"},{index:2,what:"b",line:"Hi",lettering:"plain"},{index:3,what:"c"}]:
        [{index:2,what:"fix",line:"do not overwrite"}]};
    },
    paint:async(cards,ix)=>{draws.push(ix);for(const i of ix)cards[i].pick=++seq;p={...p,panels:cards};}
  };
}
test("分鏡、繪圖、只修問題格、再校對，不覆蓋鎖定格及原台詞",async()=>{
  const r=rig();await completePage(r);
  assert.deepEqual(r.draws,[[1,2],[1]]);
  assert.deepEqual(r.stages,["plan","review","review"]);
  const [a,b]=r.project().panels;
  assert.deepEqual(a,{locked:true,pick:1});assert.equal(b.line,"Hi");assert.equal(b.letter.plain,true);
});
test("只看不重畫、換頁、取消與繪圖未成功",async()=>{
  const r=rig();await completePage({...r,rounds:0});assert.deepEqual(r.draws,[[1,2]]);
  const q=rig();await assert.rejects(completePage({...q,ask:async()=>{q.project().id++;return {}}}),/作品已改動/);
  await assert.rejects(completePage({...rig(),check(){throw Error("stop")}}),/stop/);
  await assert.rejects(completePage({...rig(),paint:async()=>{}}),/未取得新圖/);
});
test("純文字保留換行和白字，畫布不繪製底色或框線",()=>{
  const ink=[];
  const ctx={measureText:s=>({width:s.length*15}),fillText(s){ink.push([s,this.fillStyle])}};
  assert.equal(speech(ctx,{line:"一\n二",letter:{plain:true,white:true}},300,400,1),false);
  assert.deepEqual(ink,[["一","#fff"],["二","#fff"]]);
});

test("校對格號越界、重複、鎖定或缺描述時保留已畫好的頁面",async()=>{
  for(const panels of [[{index:4,what:"x"}],[{index:2,what:"x"},{index:2,what:"y"}],[{index:1,what:"x"}],[{index:2,what:" "}]]) {
    const r=rig();
    await assert.rejects(completePage({...r,ask:stage=>stage==="plan"?r.ask(stage):{panels}}),/無效|重複|鎖定|缺少/);
    assert.deepEqual(r.draws,[[1,2]]);
    assert.equal(r.project().panels[1].pick,11);
  }
});
