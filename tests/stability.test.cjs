const {test}=require("node:test");
const assert=require("node:assert/strict");
const vm=require("node:vm");
const fs=require("node:fs");
const path=require("node:path");

function fromFile(name,names){
 const src=fs.readFileSync(path.join(__dirname,"../ui/js",name),"utf8")
 .replace(/^import .*;\r?\n/gm,"").replace(/^export /gm,"");
 return vm.runInNewContext(src+"\n({"+names+"})");
}
test("健檢報告只輸出狀態與計數，不抄連線資料或錯誤內容",()=>{
 const {checkupText}=fromFile("health.js","checkupText");
 const secret="DO_NOT_EXPORT";
 const report=checkupText({
  api_key:secret,version:"26.1214.5",install_dir:"C:\\Users\\"+secret,
  comfy_url:"https://"+secret,negative:secret,model:secret,
  memory_policy:secret,last_failure:secret,python:secret,pytorch:secret,
  last_plan:{reason:secret},pe:{last:{prompt:secret}},vram_free_gib:secret,
  cuda:true,online:true,stats:true,vram_gib:8,ram_gib:32
 },{packs:[{id:"pe",label:secret,missing:{missing:0},files:1,tool:true}]},
 {online:true,steppe:{loaded:true,path:secret}});
 assert.doesNotMatch(report,/DO_NOT_EXPORT|C:\\Users|https:\/\//);
 assert.match(report,/26\.1214\.5/);
 assert.match(report,/低記憶體/);
 assert.match(report,/套件齊全 1/);
});
test("環境資訊缺失不可被誤報為正常，未知值仍能匯出",()=>{
 const {checkupText}=fromFile("health.js","checkupText");
 const text=checkupText({online:false,install_match:false,last_failure:"disk",memory_policy:"fast"},null,null);
 assert.match(text,/未取得/);assert.match(text,/檢查設定/);assert.match(text,/原捷徑/);
 assert.match(text,/磁碟空間不足/);assert.match(text,/極速/);
 assert.doesNotMatch(text,/NaN|undefined/);
});
