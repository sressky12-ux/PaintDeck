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
const {identify,modelList,drawingModel}=moduleFns("comicmodels","identify,modelList,drawingModel");
const {proposal,applyChanges,pageText,scopedItems,fingerprint}=moduleFns("comicchat","proposal,applyChanges,pageText,scopedItems,fingerprint");
const old={model:"MOSS\\moss_image_base_int8_convrot.safetensors",steps:25};
const disk="moss/moss_image_base_int8_convrot.safetensors";
const models={unets:[disk,"unknown","sam"],unet_family:{[disk]:"moss",unknown:"other",sam:"segment"}};
test("漫畫台舊作品從路徑辨識家族，已知檔案優先於殘留設定",()=>{
  assert.equal(identify(old,models).model,disk);
  assert.equal(identify({...old,family:"anima"},models).family,"moss");
  assert.equal(identify(old),null);
  assert.equal(modelList(models).length,1);
  assert.equal(identify({model:"x",family:"custom"},models),null);
});
test("切換繪圖模型重設取樣及編碼器，不攜帶上一個底模的 LoRA",()=>{
  for(const [name,family,steps] of [["qwen_image_2.1_turbo","qwen21",8],["base","moss",25],
      ["raw","krea2",30],["h3","mmimage",6],["base","anima",30],["xl","sdxl",28]]){
    const p=drawingModel(name,family);
    assert.equal(p.steps,steps);assert.equal(p.loras.length,0);assert.equal(p.clip_name,undefined);
  }
  assert.equal(drawingModel("unknown","other"),null);
});
const page=()=>({id:"p",script:"原稿",chars:[{name:"林",image:"private"}],panels:[
  {what:"車站",line:"早",pick:"private",locked:true},{what:"雨中",line:"你好"}]});
const response={script:"新版",panels:[{index:1,what:"不可改"},{index:2,line:"晚安",what:"夜色",pick:"x"},
  {index:2,line:"重複"},{index:0,line:"越界"},{index:9,line:"越界"},{index:1.5},{index:"2"},null]};
test("助手只發文字與鎖定狀態，無圖片或選圖路徑",()=>{
  const text=pageText(page());
  assert.equal(text.panels[0].locked,true);assert.ok(!JSON.stringify(text).includes("private"));
});
test("改稿跳過鎖格、重複、越界及非文字欄位。可僅套用台詞與復原",()=>{
  const p=page(),items=proposal(p,response);assert.equal(items.length,3);
  const lines=scopedItems(items,"line");assert.equal(lines.length,1);
  assert.equal(applyChanges(p,lines),true);assert.equal(p.panels[1].line,"晚安");assert.equal(p.script,"原稿");
  assert.equal(applyChanges(p,lines,true),true);assert.deepEqual(p,page());
});
test("未回覆時鎖格、手改或換頁均使舊預覽失效，不會半套用",()=>{
  const p=page(),items=proposal(p,response),before=fingerprint(p);
  p.panels[1].locked=true;assert.equal(applyChanges(p,items),false);assert.equal(p.script,"原稿");
  delete p.panels[1].locked;p.panels[1].line="手改";
  assert.equal(applyChanges(p,items),false);assert.equal(p.script,"原稿");
  assert.notEqual(fingerprint(p),before);assert.notEqual(fingerprint({...page(),id:"p2"}),before);
});
