const test=require("node:test"),assert=require("node:assert/strict");
const mod=import("../ui/js/film/recipe.js");
function sample(items,options={}) {
 return {prompt:"A train arrives.",length:90,setup:{engine:"tela"},telaMedia:{items:items.map(([role,name])=>({role,name})),...options}};
}
const movie=["video","h3_d_full.mp4"],audio=["audio","h3_1a_t800.wav"],canvas=["canvas","h3_af.png"],mask=["mask","h3_ef.png"];
async function run(s){return (await mod).telaPlan(s,"ticket",1,null,[])}
test("影音參考、外掛聲軌與保留原音",async()=>{
 const s=sample([movie,audio],{sound:"track"});
 assert.equal((await run(s)).media.sound,"track");
 s.telaMedia.sound="forced";await assert.rejects(run(s),/原聲/);
 s.telaMedia.items[1].off=true;
 assert.equal((await run(s)).media.items.length,1);
 s.telaMedia.items[0].hasSound=false;await assert.rejects(run(s),/原聲/);
});
test("停用不送；換人要新圖和原片",async()=>{
 const s=sample([movie],{swap:true});
 await assert.rejects(run(s),/換角色/);s.character="h3_fa.png";
 assert.match((await run(s)).prompt,/<Video 1>.*<Picture 1>/);
 s.telaMedia.off=true;assert.equal((await run(s)).media,undefined);
});
test("局部重繪與原片補聲排除不相容輸入",async()=>{
 await assert.rejects(run(sample([mask])),/底片/);
 assert.equal((await run(sample([canvas,mask],{feather:9}))).media.feather,9);
 await assert.rejects(run(sample([["dub",movie[1]],audio])),/補聲/);
});
test("純聲音、路徑與多餘的標籤",async()=>{
 const s=sample([audio]);s.setup.silent=true;await assert.rejects(run(s),/靜音|聲音/);
 await assert.rejects(run(sample([["video","../h3_f.mp4"]])),/名稱|格式/);
 const v=sample([movie]);v.prompt="Copy <Video 2>";await assert.rejects(run(v),/對應/);
});
test("取樣、快取與引導需要完整設定",async()=>{
 for(const [flag,value] of [["--guidance","apg"],["--step-cache","liteca"],["--ref-tokens","codec"]]){
  const s=sample([]);s.setup.tune={extra:[{flag,value}]};await assert.rejects(run(s));
 }
});
test("備份往返帶入影音和重拍記錄",async()=>{
 const {pack,unpack}=await import("../ui/js/film/archive.js");
 const {create}=await import("../ui/js/film/project.js");
 const p=create("片");Object.assign(p.shots[0],sample([movie,audio]),{length:p.shots[0].length});
 const blob=await pack(p,()=>{},key=>new Blob([key]));
 const names=[];const r=await unpack(blob,async name=>{names.push(name);return name.replace("h3_","h3_a")});
 assert.equal(names.length,2);
 const q=r.project||r.p;
 assert.equal(q.shots[0].telaMedia.items[0].name,"h3_ad_full.mp4");
})

test("還原舊版影片時採用實際視訊軌，聲音尾端和錯誤舊屬性不得延長原片或改變剪點",async()=>{
 const {pack,unpack}=await import("../ui/js/film/archive.js");
 const {create}=await import("../ui/js/film/project.js");
 const {sourceFrames}=await import("../ui/js/film/tela-workflow.js");
 const p=create("舊版影片"),s=p.shots[0];
 s.telaMedia={mode:"swap",items:[{role:movie[0],name:movie[1],secs:2.54,w:544,h:960,hasSound:false}]};
 const blob=await pack(p,null,n=>new Blob([n]));
 const checked={kind:"video",name:"h3_ad_full.mp4",preserved:true,frames:56,w:960,h:544,audio:true};
 const {project:r}=await unpack(blob,()=>checked);
 const clip=r.shots[0].telaMedia.items[0];
 assert.equal(sourceFrames(clip),56);
 assert.deepEqual(clip,{name:checked.name,role:"video",frames:56,w:960,h:544,hasSound:true,secs:56/24});
 assert.equal(r.shots[0].length,s.length);assert.equal(r.clips[0].out,p.clips[0].out);
 assert.equal(s.telaMedia.items[0].secs,2.54);
 for(const patch of [{preserved:false},{frames:0},{frames:3.25},{audio:null},{w:"960"}])
  await assert.rejects(unpack(blob,()=>({...checked,...patch})),/格式/);
});
