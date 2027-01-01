const test=require("node:test");
const assert=require("node:assert/strict");
const shelf=import("../ui/js/model-shelf.js");
const shared=import("../ui/js/tela-catalog.js");
const standard="eros-v1-int4.safetensors",custom="動作庫/模型.safetensors";
const data={default:custom,catalog:{preference:custom,entries:[
  {name:custom,state:"ready",source:"tela",precision:"bf16",duplicates:1},
  {name:standard,state:"download",source:"standard",precision:"int4"},
  {name:"empty.safetensors",state:"incompatible",source:"tela",precision:"auto"},
  {name:"inspect.safetensors",state:"review",source:"legacy",precision:"auto"},
]}};
test("影片：本鏡、預設、可下載和相容性互相獨立",async()=>{
  const {filmChoices,filterModels}=await shelf,{modelUsable,selectedModel,modelSummary}=await shared;
  const rows=filmChoices(data,{local:{models:[custom]}},{mode:"comfy",name:custom});
  assert.equal(rows.length,5);
  assert.deepEqual(rows.filter(x=>x.active).map(x=>x.mode),["comfy"]);
  assert.equal(rows.filter(x=>x.pinned)[0].mode,"tela");
  assert.equal(filterModels(rows,"selected","").length,2);
  assert.equal(filterModels(rows,"download","int4")[0].name,standard);
  assert.equal(filterModels(rows,"ready","bf16 動作庫")[0].name,custom);
  assert.equal(rows.filter(modelUsable).length,3);
  assert.match(modelSummary(selectedModel(data,"")),/同名檔/);
  assert.match(modelSummary(selectedModel(data,"moved.safetensors")),/沒有/);
});
test("助手：不將失效的指定檔顯示為已安裝，也不把文字模型標為能看圖",async()=>{
  const {assistantChoices}=await shelf;
  const rows=assistantChoices({settings:{pe_general:"old.gguf"},pe:{general_models:[{name:"new.gguf",vision:false,qwen:true}]}});
  assert.equal(rows[0].state,"review");assert.equal(rows[0].active,true);
  assert.match(rows[1].reason,/mmproj/);assert.equal(rows[1].active,false);
});
test("子資料夾識別碼能存入拍攝設定及 ComfyUI 節點，不接受任意檔案路徑",async()=>{
  const {safeCheckpoint}=await shared,{settings}=await import("../ui/js/film/recipe.js"),{comfyShot}=await import("../ui/js/film/tela-comfy.js");
  const shot={frames:39,seed:5,size:"960x544",steps:8,prompt:"Test."};
  const exp=checkpoint=>comfyShot({...shot,checkpoint},{choices:[checkpoint]});
  assert.equal(settings({setup:{model:custom}}).model,custom);
  assert.equal(exp(custom)["1"].inputs.checkpoint,custom);
  for(const name of ["../bad.safetensors","a/../b.safetensors","a\\b.safetensors","C:/a.safetensors","/a.safetensors","a//b.safetensors","-x.safetensors",".tmp/a.safetensors","a*/b.safetensors","a/".repeat(9)+"x.safetensors","a.bin"]){
    assert.equal(safeCheckpoint(name),false,name);
    assert.throws(()=>exp(name));
    assert.throws(()=>settings({setup:{model:name}}));
  }
});
test("缺件：指定底模與文字編碼器，拒絕不同模型、格式錯誤和不完整回應",async()=>{
  const {requirements,requiredFiles}=await shared;
  const enc="custom-encoder.safetensors";
  const plan={missing:[{name:standard,size:20}],checkpoint:standard,text_encoder:enc,engine:40,ffmpeg:true};
  const api=async (path,{json})=>{assert.equal(path,"/api/film/tela/requirements");assert.deepEqual(json,{mode:"fast",checkpoint:standard,text_encoder:enc});return plan;};
  const r=await requirements(api,standard,enc);
  assert.equal(r.bytes,114768136);assert.deepEqual(r.names,[standard,"Tela","FFmpeg"]);
  for(const patch of [{missing:undefined},{engine:-1},{ffmpeg:0},{checkpoint:""},{missing:[{size:-5,name:"bad"}]}])
    assert.throws(()=>requiredFiles({...plan,...patch}));
  await assert.rejects(requirements(async()=>plan,custom),/變更/);
  await assert.rejects(requirements(async()=>plan,standard,"changed.safetensors"),/變更/);
});
test("動作控制以實際精度為準；改名和父資料夾不得影響結果",async()=>{
  const {controlProblem}=await import("../ui/js/film/tela-media.js");
  assert.equal(controlProblem("int4/raw.safetensors","","bf16"),"");
  assert.equal(controlProblem(standard,"","int8"),"");
  assert.match(controlProblem("old-bf16.safetensors","int8","int4"),/4 位元/);
});
