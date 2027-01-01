const {test}=require('node:test'), A=require('node:assert/strict');
const draft=()=>({
  length:73, prompt:"暖色的舷燈保持在左邊。", character:"h3_e3.png", seed:598627,
  setup:{engine:"tela",size:"544x960",model:"test-int4.safetensors",steps:12},
  telaMedia:{mode:"swap",opening:"left",items:[{role:"video",name:"h3_aa_full.mp4",secs:2.54,frames:56,w:960,h:544,hasSound:true}]}
});
test("整段換角依原片視訊軌與比例，不延長到聲軌尾；保留原句、底模、種子、步數",async()=>{
 const {wholeSwap}=await import("../ui/js/film/tela-workflow.js");
 const {telaPlan}=await import("../ui/js/film/recipe.js");
 const s=draft(),before=structuredClone(s);
 const next=wholeSwap(s,s.prompt);
 A.deepEqual(s,before);
 A.equal(next.length,56); A.equal(next.setup.size,'960x544'); A.equal(next.setup.steps,12);
 A.equal(next.telaMedia.sound,"forced");
 A.ok(next.prompt.includes(s.prompt));A.match(next.prompt,/starts on the left/);
 A.match(next.prompt,/first frame to the last/);A.match(next.prompt,/attribute_transfer/);
 const q=telaPlan({...s,...next},"test",s.seed,null,[]);
 A.equal(q.checkpoint,s.setup.model);A.equal(q.seed,598627);
 A.match(q.prompt,/<Picture 1>/);A.match(q.prompt,/<Audio 1>/);
 A.equal(q.frames,56); A.equal(q.media.sound,'forced');
 A.deepEqual(q.media.items,[{role:'video',name:'h3_aa_full.mp4'}]);
});
test("沿用早期備份的秒數、可換右側、保留自訂靜音；不借不存在的聲軌",async()=>{
 const {sourceFrames,wholeSwap}=await import("../ui/js/film/tela-workflow.js");
 const s=draft(), video=s.telaMedia.items[0];
 delete video.frames;video.secs=107/24;
 s.telaMedia.opening="right";video.hasSound=false;
 A.equal(sourceFrames(video),107);
 let n=wholeSwap(s);
 A.match(n.prompt,/starts on the right/);
 A.ok(n.setup.silent);A.doesNotMatch(n.prompt,/<Audio 1>/);
 video.hasSound=true;s.setup.silent=true;
 n=wholeSwap(s);
 A.ok(n.setup.silent);A.equal(n.telaMedia.sound,"generate");A.doesNotMatch(n.prompt,/<Audio 1>/);
 A.throws(()=>sourceFrames({secs:0}),/格數/);
});
test("原稿、既有編排、排定的釘格和額外音軌不能被整段操作無聲覆蓋",async()=>{
 const {wholeSwap}=await import("../ui/js/film/tela-workflow.js");
 const s=draft();
 A.throws(()=>wholeSwap(s,"subject_definitions: Unchanged."),/原稿/);
 A.throws(()=>wholeSwap(s,"first || second"),/原稿/);
 for(const key of [{motion:true},{link:4},{beats:[{}]},{poses:[{file:"h3_1.png",at:14}]}])
   A.throws(()=>wholeSwap({...s,...key}),/接續/);
 A.throws(()=>wholeSwap({...s,character:null}),/人物圖/);
 s.telaMedia.items.push({role:'audio',name:'h3_10.wav'});
 A.throws(()=>wholeSwap(s),/其他影音/);
 s.telaMedia.items.at(-1).off=true;
 A.equal(wholeSwap(s).length,56);
});

test("同一段稿可換左右、改外貌、重按整段，不重複包稿或遺失手寫短句",async()=>{
 const {wholeSwap}=await import("../ui/js/film/tela-workflow.js");
 const {swapDirection,updateCast}=await import("../ui/js/film/tela-media.js");
 const s=draft(),original="The overhead light stays on.\nKeep the other fighter in focus.";
 Object.assign(s,updateCast(s,{castLook:"A man with gray hair"},original));
 Object.assign(s,wholeSwap(s,s.prompt));
 A.match(s.prompt,/<Subject 1> is .*@人物\. A man with gray hair\./);
 A.equal(swapDirection(s,s.prompt),original);
 A.deepEqual(wholeSwap(s,s.prompt).prompt,s.prompt);
 Object.assign(s,updateCast(s,{opening:"right"},s.prompt));
 A.match(s.prompt,/starts on the right/);A.doesNotMatch(s.prompt,/starts on the left/);
 Object.assign(s,updateCast(s,{castLook:"藍色西裝、濃眉"},s.prompt));
 A.match(s.prompt,/藍色西裝、濃眉/);A.doesNotMatch(s.prompt,/A man with gray hair/);
 A.equal(s.prompt.match(/subject_definitions:/g).length,1);
 A.equal(swapDirection(s,s.prompt),original);
 const edited=s.prompt.replace("ONLY","carefully");
 A.throws(()=>updateCast(s,{opening:"left"},edited),/原稿/);
 A.throws(()=>wholeSwap(s,edited),/原稿/);
 A.equal(s.telaMedia.opening,"right");
 for(const bad of ["@人物","<Audio 1>","x||y","a\nb","a".repeat(501)])
  A.throws(()=>updateCast(s,{castLook:bad},s.prompt),/特徵/);
});

test("靜音只改本鏡的拍攝單和自動稿；取消後能帶回原聲且不改手寫稿",async()=>{
 const {wholeSwap}=await import("../ui/js/film/tela-workflow.js");
 const {telaPlan}=await import("../ui/js/film/recipe.js");
 const {castWithSound}=await import("../ui/js/film/tela-media.js");
 const s=draft();
 Object.assign(s,wholeSwap(s,s.prompt));
 const script=s.prompt, custom=script.replace("ONLY","exclusively");
 A.equal(castWithSound({...s,prompt:custom},true),custom);
 s.prompt=castWithSound(s,true);s.setup.silent=true;
 const q=telaPlan(s,"test",s.seed,null,[]);
 A.equal(q.silent,true);A.equal(q.media.sound,"generate");A.equal(s.telaMedia.sound,"forced");
 A.doesNotMatch(q.prompt,/<Audio 1>|audio reuse/);
 A.match(q.prompt,/overall_soundscape: N\/A/);
 s.prompt=castWithSound(s,false);s.setup.silent=false;
 A.equal(s.prompt,script);
 const audible=telaPlan(s,"test",s.seed,null,[]);
 A.equal(audible.media.sound,"forced");A.match(audible.prompt,/<Audio 1>/);
});

test("不使用帶稿按鈕時，普通短句也會帶入開場目標和新人特徵，手寫影片指令不重複插入",async()=>{
 const {telaPlan}=await import("../ui/js/film/recipe.js");
 const s=draft();
 Object.assign(s.telaMedia,{opening:"middle",castLook:"黑色短捲髮、兩鬢花白。"});
 const q=telaPlan(s,"test",s.seed,null,[]);
 A.match(q.prompt,/starts in the center/); A.match(q.prompt,/黑色短捲髮、兩鬢花白。/);
 A.ok(q.prompt.endsWith(s.prompt)); A.match(q.prompt,/<Picture 1>/);
 const custom="Use <Video 1> and preserve the camera path.";
 A.equal(telaPlan({...s,prompt:custom},"test",s.seed,null,[]).prompt,custom);
});
