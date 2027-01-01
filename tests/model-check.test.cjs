const test=require("node:test"),assert=require("node:assert/strict"),vm=require("node:vm"),fs=require("node:fs");
function fixture(allow=true){
 const source=fs.readFileSync("ui/js/model-check.js","utf8").replace(/^import .*$/gm,"").replace(/^export /gm,"");
 const downloaded=[],log=[];
 const ctx=vm.createContext({confirm:()=>allow,toast:msg=>log.push(msg),
 api:async()=>({issues:downloaded.length?[]:[
 {rel:"text_encoders/qwen_3_06b_base.safetensors",size:1192135096,status:"missing"},
 {rel:"vae/v",status:"unloaded"},{rel:"vae/c",status:"partial"},{rel:"vae/d",status:"unknown"}]}),
 downloadListed:async rel=>downloaded.push(rel)});
 vm.runInContext(source,ctx);
 return {ctx,downloaded,log};
}
test("已停供的 PRE1 不再參與補件，v4 仍走 MOSS 檢查",()=>{
 const {ctx}=fixture();
 const checks=ctx.installedChecks(["moss_legacy","moss_v4"]);
 assert.equal(checks.length,1);
 assert.equal(checks[0].family,"moss");
 assert.equal(checks[0].pack,"moss_v4");
});
test("新手包和自訂工作流",async()=>{
 const {ctx}=fixture();
 assert.equal(ctx.installedChecks(["lite_anima","lite_moss4","lite_moss9","lite_qwen","lite_krea","lite_h3image","lite_h3","joy"]).length,7);
 assert.equal(ctx.installedChecks(["lite_moss4"])[0].moss_te,"4b");
 assert.equal((await ctx.inspectModels([{family:"custom"}])).length,0);
});
test("只下載確實缺少的檔、合併共用依賴、完成後複查",async()=>{
 const {ctx,downloaded,log}=fixture();let refreshed=0;
 await ctx.repairModels([{family:"anima"},{family:"krea2"}],()=>refreshed++);
 assert.deepEqual(downloaded,["text_encoders/qwen_3_06b_base.safetensors"]);
 assert.equal(refreshed,1);assert.match(log.at(-1),/複檢通過/);
});
test("取消不下載；清單讀不到、路徑和損壞分開",async()=>{
 const {ctx,downloaded}=fixture(false);
 await ctx.repairModels([{family:"anima"}],()=>assert.fail());
 assert.equal(downloaded.length,0);
 const message=ctx.describe(await ctx.inspectModels([{family:"anima"}]));
 for(const re of [/已在磁碟/,/大小或內容不符/,/無法讀取/])assert.match(message,re);
});test("生成前只描述需要的工具，不上傳控制圖或提示詞",()=>{
 const {ctx}=fixture();
 const q=ctx.featureRequest({family:"anima",control:[{image:"secret.png",type:"pose",enabled:true,preprocess:"pose"},{enabled:false,type:"depth",image:"ignored.png"}],snapref:{},prompt:"secret",loras:[{name:"sample.safetensors"}]});
 assert.equal(q.controls.length,1);assert.equal(q.reference,true);assert(!JSON.stringify(q).includes("secret"));
 assert(!ctx.featureRequest({snapref:{}},true).reference);
 assert(ctx.featureRequest({pose_control:{depth:"d"}}).pose);
 assert(ctx.featureRequest({moss_control:{enabled:true,image:"photo",depth:true}}).estimate_depth);
 assert(!ctx.featureRequest({moss_control:{enabled:true,image:"depth",depth:true,precomputed_depth:true}}).estimate_depth);
});
test("節點未載入與權重缺件分開，不會重複下載",async()=>{
 const {ctx,downloaded}=fixture();
 ctx.api=async()=>({issues:[{node:"SnapRefMoss",status:"node",rel:"snapref_moss/a"}]});
 const req=[{family:"moss"}];
 assert.match(ctx.describe(await ctx.inspectModels(req)),/未載入節點 SnapRefMoss/);
 await ctx.repairModels(req,()=>assert.fail());assert.equal(downloaded.length,0);
});

test("啟動時保留剛裝的精度，拒絕任意路徑與虛構配方",()=>{
  const {ctx}=fixture();
  const list=ctx.installedChecks(["mmr_bf16_int8_pe","mmr_int8_../file","mmr_fp32_nvfp4_plain"]);
  assert.equal(list.length,1);
  assert.equal(list[0].pack,"mmr_bf16_int8_pe");
  assert.equal(list[0].family,"mmimage");
});
