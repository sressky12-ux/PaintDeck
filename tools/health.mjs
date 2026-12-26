// Node 22.13+，從原始碼啟動。所有寫入測試使用一次性資料目錄，不開 GPU。
import {crc32} from 'node:zlib';
import {openEdge} from './ui_audit/cdp.mjs';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {setTimeout as wait} from 'node:timers/promises';
import {mkdirSync,mkdtempSync,readFileSync,writeFileSync,rmSync,cpSync,readdirSync,existsSync} from 'node:fs';
import path from 'node:path';
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {parseArgs} from 'node:util';
const {values:opt}=parseArgs({options:{live:{type:'boolean'},wide:{type:'boolean'},installed:{type:'boolean'},only:{type:'string'}}});
const root=path.resolve(import.meta.dirname,'..');
process.chdir(root);
const version=JSON.parse(readFileSync('src-tauri/tauri.conf.json')).version;
const report={version,started:new Date().toISOString(),mode:opt,checks:[]};
const out=path.resolve('work','health',report.started.replace(/[:.]/g,'-'));
mkdirSync(out,{recursive:true});
const read=f=>readFileSync(f,'utf8');
async function check(name,fn){
 const t=Date.now(),r={name};report.checks.push(r);
 console.log('▶ '+name);
 try{r.result=await fn();r.ok=true;}catch(e){r.ok=false;r.error=String(e.stack||e);process.exitCode=1;}
 r.ms=Date.now()-t;
 console.log(r.ok?'通過 '+JSON.stringify(r.result):'失敗 '+r.error);
 writeFileSync(path.join(out,'report.json'),JSON.stringify(report,null,2));
 const summary=report.checks.map(c=>'## '+(c.ok?'通過':'失敗')+'｜'+c.name+'\n\n'+(c.ok?JSON.stringify(c.result):'~~~\n'+c.error+'\n~~~')).join('\n\n');
 writeFileSync(path.join(out,'健檢.md'),'# 繪匣 '+version+'｜'+(opt.installed?'安裝版隔離驗收':opt.live?'工作樹隔離驗收':'開發健檢')+'\n\n'+report.started+' · 不執行實際推論、訓練或雲端付費工作。\n\n'+summary+'\n');
}
async function run(file,args,log,timeout=1800000){
 const p=spawn(file,args,{windowsHide:true,timeout,stdio:['ignore','pipe','pipe']});
 let text='';for(const stream of [p.stdout,p.stderr]){stream.setEncoding('utf8');stream.on('data',d=>text+=d);}
 const [code]=await once(p,'close');
 writeFileSync(path.join(out,log),text);
 if(code!==0)throw Error(log+' exit='+code+'\n'+text.slice(-1300));
 return text;
}
if(!opt.live&&!opt.installed){
 await check('前端、模型、工作流與公開匯出',async()=>{
 const files=readdirSync('tests').filter(f=>f.endsWith('.test.cjs')).map(f=>'tests/'+f);
 assert(files.length>0);
 const text=await run(process.execPath,['--test','--test-reporter=spec',...files],'node.log');
 return text.split('\n').filter(l=>/^ℹ /.test(l));
 });
 await check('Rust 後端與 HTTP 整合',async()=>{
 const text=await run('cargo',['test','--manifest-path','src-tauri/Cargo.toml','--locked','--offline','--no-fail-fast','-j','4','--','--test-threads=1'],'cargo.log');
 return [...text.matchAll(/test result: ok\. (\d+) passed; \d+ failed; (\d+) ignored/g)].reduce((a,m)=>({passed:a.passed+Number(m[1]),ignored:a.ignored+Number(m[2])}),{passed:0,ignored:0});
 });
}
const base='http://127.0.0.1:8193';
const env={...process.env};
delete env.ANIMA_SETUP_CONFIG;
for(const key of ['CIVITAI_TOKEN','RUNPOD_API_KEY'])delete env[key];
const home=opt.installed?path.resolve(process.env.PAINTDECK_HOME || 'missing-install-dir'):path.resolve('src-tauri/target/debug');
const ui=opt.installed?path.join(home,'ui'):'ui';
const exe=path.join(home,'anima-server'+(process.platform==='win32'?'.exe':''));
const tmp=mkdtempSync(path.join(out,'sandbox-')),web=path.join(tmp,'ui'),token=randomUUID();
const request=async(url,body)=>{
 if(!server?.pid || server.exitCode!==null)throw Error('隔離站不在執行');
 const r=await fetch(base+url,{redirect:'error',signal:AbortSignal.timeout(15000),...(body?{method:'POST',body:body instanceof FormData?body:JSON.stringify(body),headers:body instanceof FormData?{}:{'Content-Type':'application/json'}}:{})});
 if(!r.ok)throw Error(url+' '+r.status+' '+(await r.text()).slice(0,250));
 return r.json();
};
let server,closed,ready=false;
try{
 await check('隔離站身分與空圖庫',async()=>{
 assert(existsSync(exe),'未找到測試伺服器，請先跑完整健檢');
 cpSync(ui,web,{recursive:true});
 writeFileSync(path.join(web,'health.txt'),token);
 mkdirSync(path.join(tmp,'comfy','output'),{recursive:true});
 server=spawn(exe,[],{windowsHide:true,stdio:'ignore',env:{...env,ANIMA_ROOT:tmp,ANIMA_WEB:web,ANIMA_PORT:'8193',COMFY_ROOT:path.join(tmp,'comfy'),COMFY_URL:'http://127.0.0.1:9'}});
 closed=once(server,'close').catch(()=>{});
 for(let i=0;i<120;i++){
   if(server.exitCode!==null)throw Error('測試站啟動失敗，檢查 8193 是否被占用');
   const r=await fetch(base+'/static/health.txt',{redirect:'error',signal:AbortSignal.timeout(1500)}).catch(()=>null);
   if(r){assert.equal(await r.text(),token,'8193 不是本次測試站');ready=true;break;}
   await wait(250);
 }
 assert(ready,'啟動逾時');ready=false;
 assert.equal((await request('/api/gallery')).total,0);
 assert.equal((await request('/api/state')).version,version,'後端版本不符，請先建置');
 assert(read(path.join(web,'js/updates.js')).includes('UI_VERSION = "'+version+'"'));
 ready=true;return '獨立資料庫、假 ComfyUI';
 });
 if(ready){
 const params={prompt:"health orange",negative:"health blue",seed:1234,width:832,height:1216,steps:23,cfg:4};
 await check('匯入 → 去重 → 收藏保護 → 取消收藏 → 回收 → 還原',async()=>{
 const png=readFileSync(path.join(web,'guide/minerva.png'));
 const data=Buffer.from('tEXtanima_params\0'+JSON.stringify(params));
 const size=Buffer.alloc(4),crc=Buffer.alloc(4);
 size.writeUInt32BE(data.length-4);crc.writeUInt32BE(crc32(data));
 const probe=Buffer.concat([png.subarray(0,33),size,data,crc,png.subarray(33)]);
 const upload=()=>{const f=new FormData();f.append('files',new Blob([probe],{type:'image/png'}),'probe.png');return request('/api/gallery/import/upload',f);};
 const id=(await upload()).imported[0].id;assert(id);
 assert.equal((await upload()).dup[0].id,id);
 const action=async(action,n=1)=>assert.equal((await request('/api/images/batch',{action,ids:[id]})).count,n,action);
 await action('fav');assert.equal((await request('/api/gallery?fav=1')).total,1);
 await action('trash',0);await action('unfav');await action('trash');
 assert.equal((await request('/api/gallery')).total,0);
 await action('restore');assert.equal((await request('/api/gallery')).total,1);
 assert.equal((await request('/api/image/'+id)).id,id);
 return '原作品 ID 保留';
 });
 await check('還原作品 → 圖庫燈箱 → 重用參數 → 生成表單',async()=>{
 const browser=await openEdge({port:0});
 try{
  await browser.send('Page.addScriptToEvaluateOnNewDocument',{source:'localStorage.setItem("aw_studioGuide1","{}")'});
  await browser.navigate(base+'/');
  const actual=await browser.evaluate(`(async()=>{
    async function until(fn,label){
      for(let i=0;i<120;i++){const x=fn();if(x)return x;await new Promise(r=>setTimeout(r,80));}
      throw Error('等待逾時：'+label);
    }
    const q=s=>document.querySelector(s);
    await until(()=>q('[data-ic] svg'),'啟動');
    q('#tabs [data-page="gallery"]').click();
    const tile=await until(()=>q('#galGrid [data-id]'),'縮圖');
    tile.dispatchEvent(new MouseEvent('dblclick',{bubbles:true}));
    (await until(()=>q('#lightbox:not([hidden]) [data-act="reuse"]'),'重用按鈕')).click();
    await until(()=>q('#prompt').value==='health orange','回填');
    return Object.fromEntries(['prompt','negative','seed','width','height','steps','cfg'].map(k=>[k,q('#'+k).value]));
  })()`);
  for(const [key,value] of Object.entries(params))assert.equal(actual[key],String(value),key);
  return actual;
 }finally{await browser.close();}
 });
 await check('瀏覽器操作與深淺色排版',async()=>{
 const dir=path.join(tmp,'screens');
 let failure;
 try{await run(process.execPath,['tools/ui_audit/run.mjs','--base',base,'--out',dir,'--widths',opt.wide?'1920,1100':'1920',...(opt.only?['--only',opt.only]:[])],'browser.log',900000);}catch(e){failure=e;}
 if(!existsSync(path.join(dir,'report.json')))throw failure||Error('缺少畫面報告');
 const data=JSON.parse(read(path.join(dir,'report.json')));
 const hits=data.shots.filter(s=>s.defects.length);
 if(!failure&&opt.only)assert.equal(data.shots.length,opt.only.split(',').length*(opt.wide?4:2),'指定情境未全部完成');
 writeFileSync(path.join(out,'screens.json'),JSON.stringify(data,null,2));
 for(const s of hits)cpSync(path.join(dir,s.file),path.join(out,s.file));
 if(failure)throw failure;
 assert(data.shots.length>0);
 const hard=hits.filter(s=>s.defects.some(d=>d.kind!=='viewer-squeezed'));
 assert(!hard.length,hard.length+' 個畫面有排版或對比問題，見 screens.json');
 return {screens:data.shots.length,layoutWarnings:hits.map(s=>s.file),note:'預覽區低於半屏為比例提醒，不改停靠區大小；原始量測見 screens.json'};
 });
 }
}finally{
 if(server){server.kill();await closed;}
 if(path.dirname(tmp)===out&&path.basename(tmp).startsWith('sandbox-'))rmSync(tmp,{recursive:true,force:true,maxRetries:5});
 console.log('健檢報告：'+out);
}
