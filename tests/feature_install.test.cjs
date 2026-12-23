const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const path = require("node:path");
const code = fs.readFileSync(path.join(__dirname,"../ui/js/feature-install.js"),"utf8")
  .replace(/^import .*$/gm,"").replace(/^export /gm,"");
function fixture(files, allow=true, status="done") {
  const calls=[], notices=[];
  let refresh=0;
  const ctx = vm.createContext({
    confirm: msg => {notices.push(msg);return allow;},
    toast: msg => notices.push(msg),
    app:{refreshState:async()=>refresh++},
    setTimeout:fn=>fn(),
    api:async (url,options)=>{
      calls.push(options?.json || url);
      if(options?.json.check_pack) return {files:calls.some(c=>c.rel) && status==="done" ? [] : files};
      if(options?.json.rel) return {id:17};
      return {downloads:[{id:17,status}]};
    },
  });
  vm.runInContext(code,ctx);
  return {calls,notices,refresh:()=>refresh,ensure:()=>ctx.ensureFeature("joy","JoyCaption")};
}
const files=[{rel:"LLM/a",size:4900000000},{rel:"LLM/b",size:900000000}];
test("補裝只列缺檔，已有或拒絕時不發下載請求",async()=>{
  const a=fixture([]),b=fixture(files,false);
  assert.equal(await a.ensure(),true);
  assert.equal(a.notices.length,0);
  assert.equal(await b.ensure(),false);
  assert.equal(b.calls.length,1);
  assert.match(b.notices[0],/5\.80 GB/);
});
test("同一功能同時觸發只下載一次，兩個檔案齊全才重新整理",async()=>{
  const a=fixture(files);
  assert.deepEqual(await Promise.all([a.ensure(),a.ensure()]),[true,true]);
  assert.deepEqual(a.calls.filter(c=>c.rel).map(c=>c.rel),["LLM/a","LLM/b"]);
  assert.equal(a.refresh(),1);
});
test("中斷時停止後續檔案，保留重新補裝入口",async()=>{
  const a=fixture(files,true,"cancelled");
  assert.equal(await a.ensure(),false);
  assert.equal(await a.ensure(),false);
  assert.deepEqual(a.calls.filter(c=>c.rel).map(c=>c.rel),["LLM/a","LLM/a"]);
  assert.equal(a.refresh(),0);
});

test("下載已結束但實體檔複檢失敗，不續跑原功能",async()=>{
  const ctx = vm.createContext({
    confirm:()=>true, toast(){}, setTimeout:fn=>fn(),
    app:{refreshState:async()=>assert.fail('不應繼續')},
    api:async(url,opts)=>opts?.json?.check_pack ? {files} :
      opts?.json?.rel ? {id:8} : {downloads:[{id:8,status:"done"}]}
  });
  vm.runInContext(code,ctx);
  assert.equal(await ctx.ensureFeature("joy","JoyCaption"),false);
});

// 2026-12-22 回報：H3 圖片選 H3 Image，只有主模型、缺 VAE 和文字編碼器
function mmFixture({missing, allow=true, offline=false}) {
  const calls=[], notices=[], have=new Set();
  const pack=["diffusion_models/minimax_h3_image_pruned_w4a8.safetensors","vae/minimax_h3_image_vae_fp16.safetensors",
    "text_encoders/qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors"].map(rel=>({rel,size:1e9}));
  const ctx = vm.createContext({
    confirm: msg => {notices.push(msg);return allow;}, toast: msg => notices.push(msg),
    app:{refreshState:async()=>{}}, setTimeout:fn=>fn(),
    api:async (url,options)=>{
      const b=options?.json;
      if(url.startsWith("/api/play/models")) { if(offline) throw Error("offline"); calls.push(url); return {mmimage_missing:missing}; }
      if(b?.check_pack) return {files:pack.filter(f=>!have.has(f.rel))};
      if(b?.rel) {have.add(b.rel);calls.push(b.rel);return {id:1};}
      return {downloads:[{id:1,status:"done"}]};
    },
  });
  vm.runInContext(code,ctx);
  return {calls,notices,ctx,downloads:()=>calls.filter(c=>!c.startsWith("/api"))};
}
const mmFiles=["vae/minimax_h3_image_vae_fp16.safetensors","text_encoders/qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors"];
test("H3 Image 只補真的缺的檔，不重下別的主模型",async()=>{
  const a=mmFixture({missing:mmFiles});
  assert.equal(await a.ctx.ensureMmimage(true),true);
  assert.deepEqual(a.downloads(),mmFiles);
  assert.match(a.notices[0],/圖片，不是影片/);
  assert.match(a.notices[0],/2 個模型檔/);
});
test("H3 Image 裝齊不打擾；拒絕就不送出；查不到清單不擋",async()=>{
  const full=mmFixture({missing:[]}), no=mmFixture({missing:mmFiles,allow:false}), off=mmFixture({offline:true});
  assert.equal(await full.ctx.ensureMmimage(true,"a b"),true);
  assert.equal(full.notices.length,0);
  assert.equal(full.calls[0],"/api/play/models?te=a%20b");
  assert.equal(await no.ctx.ensureMmimage(true),false);
  assert.deepEqual(no.downloads(),[]);
  assert.equal(await off.ctx.ensureMmimage(true),true);
});
test("連主模型都沒有時一起補",async()=>{
  const a=mmFixture({missing:mmFiles});
  assert.equal(await a.ctx.ensureMmimage(false),true);
  assert.equal(a.downloads().length,3);
});
