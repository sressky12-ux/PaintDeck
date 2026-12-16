const fs=require('node:fs'),assert=require('node:assert/strict'),test=require('node:test');
const api=require('../resources/extras/fablecut/anima-tools.js');
const skill=fs.readFileSync(__dirname+'/../resources/extras/fablecut/paintdeck/SKILL.md','utf8');
test('MCP 可按名稱讀取可攜技能，舊說明仍按章節提供',async()=>{
  assert.equal(await api.call('anima_docs',{section:'PaintDeck'}),skill);
  assert.match(api.docs(),/PaintDeck 使用技能/);
  assert.match(api.docs('生成'),/txt2img/);
  assert.doesNotMatch(skill,/\b[a-z]:[\\/]|\/Users\/|\.dispatch_deck|\.safetensors\b|\{\{ANIMA_URL\}\}/i);
});
test('技能範例可解析，工具、端點與內建模型對得上',()=>{
  const read=p=>fs.readFileSync(__dirname+'/../src-tauri/src/'+p,'utf8');
  const fam=read('families.rs');
  for(const constant of fam.match(/pub const BUILTIN:[^=]+= \[([^\]]+)\]/)[1].split(/,\s*/)){
    const id=fam.match(new RegExp('pub const '+constant+': &str = "([^"]+)"'))[1];
    assert(skill.includes('· '+id));
  }
  const routes=read('server/mod.rs');
  for(const [p] of skill.matchAll(/\/api\/[\w/-]+/g))assert(routes.includes('"'+p+'"'),p);
  for(const [name] of skill.matchAll(/\banima_\w+/g))assert(api.TOOLS.some(t=>t.name===name),name);
  const [moss,image,info,preview]=[...skill.matchAll(/~~~json\r?\n([^~]+)~~~/g)].map(m=>JSON.parse(m[1]));
  for(const {box:[l,t,r,b]} of moss.layout)assert(0<=l&&l<r&&r<=1&&0<=t&&t<b&&b<=1);
  assert.equal(image.count,1);
  assert.equal(image.params.mode,'txt2img');
  assert.equal(info.method,'GET');
  assert.equal(preview.path,'/api/h3/preview-graph');
  assert.equal(preview.body.where,'local');
  assert.equal(preview.body.params.h3_mode,'board');
});
test('官方文件只認固定代號，離線說明不連網，檔案不符便停止',async t=>{
  const ids=api.TOOLS.find(x=>x.name==='anima_official_guide').inputSchema.properties.id.enum;
  const urls=[];
  t.mock.method(globalThis,'fetch',async (url,opts)=>{
    assert.equal(opts.redirect,'error');
    assert.equal(opts.body,undefined);
    urls.push(url);
    return new Response('incorrect');
  });
  assert.equal(await api.call('anima_docs',{section:'paintdeck'}),skill);
  await assert.rejects(api.call('anima_official_guide',{id:'https://example.org'}),/代號/);
  assert.equal(urls.length,0);
  assert.equal(ids.length,10);
  for(const id of ids){
    await assert.rejects(api.call('anima_official_guide',{id}),/校驗失敗/);
    const url=urls.at(-1);
    assert.match(url,/^https:\/\/raw\.githubusercontent\.com\/(OpenMOSS|QwenLM|MiniMax-AI)\/[^/]+\/[a-f0-9]{40}\/[^?#]+\.(md|txt)$/);
    const link=url.replace('raw.githubusercontent.com','github.com').replace(/\/([a-f0-9]{40})\//,'/blob/$1/');
    assert(skill.includes('['+id+']('+link+')'));
  }
  assert.equal(new Set(urls).size,10);
});
