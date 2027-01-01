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
const {drawRequest,renderPlan}=moduleFns("comicchat","drawRequest,renderPlan");
test("漫畫助手只接受當下的繪製要求，討論、只改文字與引用不送圖",()=>{
  for(const text of ["幫我畫這頁","請畫一頁漫畫","請畫出來","给我画一页漫画","照剛才說的畫出來","畫個雨夜的故事","請幫我畫這頁，不要文字","畫一張特別的海報","可以幫我畫這頁嗎？","能不能幫我畫這頁？","給我來一張海港夜景","帮我来一张海港夜景","畫這頁，只改背景"]){
    assert.equal(drawRequest(text)?.target,"page",text);
  }
  for(const text of ["先別畫這頁","請不要重畫第 2 格","這個畫風怎麼畫？","說明為什麼沒畫出來","只改劇本","台詞改為「畫這頁」","畫面要怎麼改","畫風換成藍色","先討論分鏡","先不要出圖","請別幫我重畫第2格","漫畫助手怎麼用","能不能畫這頁？","不要給我一張圖","请不要重绘第 2 格"]){
    assert.equal(drawRequest(text),null,text);
  }
  assert.equal(drawRequest("請畫這頁","script"),null);
  assert.equal(drawRequest("重畫第 2 格").direct,true);
  assert.equal(drawRequest("幫我畫漫畫").direct,true);
  assert.equal(drawRequest("幫我分析這張漫畫"),null);
  assert.equal(drawRequest("幫我重畫第二格，換成雨天").direct,false);
  assert.equal(drawRequest("重画第 3 格").index,3);
  assert.throws(()=>drawRequest("畫第1格和第2格"),/一次/);
  assert.throws(()=>drawRequest("重畫這格"),/格號/);
});
test("繪製只傳本次允許的草稿，不讓模型自選檔名、改其他格或偽造完成",()=>{
  const page={id:"p",panels:[{what:"a"},{what:"b"},{what:"c",locked:true}]};
  const q=drawRequest("重畫第 2 格，換成雨天");
  const r={draw:{target:"panel",index:2,model:"other"},panels:[{index:1,what:"unsolicited"},{index:2,what:"rain",pick:8,locked:true},{index:3,what:"locked"}]};
  const plan=renderPlan(page,q,r,proposal(page,r));
  assert.deepEqual(JSON.parse(JSON.stringify(plan)),{target:"panel",index:2,draft:[{index:2,what:"rain"}]});
  assert.equal(page.panels[1].what,"b");
  assert.equal(renderPlan(page,null,r,[]),null);
  assert.equal(renderPlan(page,q,{},[]),null);
  assert.throws(()=>renderPlan(page,q,{draw:{target:"page"}},[]),/範圍/);
  assert.throws(()=>renderPlan(page,q,{draw:{target:"panel",index:1}},[]),/範圍/);
  assert.throws(()=>renderPlan(page,drawRequest("重畫第3格"),{},[]),/鎖定/);
  assert.throws(()=>renderPlan(page,drawRequest("重畫第0格"),{},[]),/超出/);
  assert.throws(()=>renderPlan(page,drawRequest("重畫第9格"),{},[]),/超出/);
  assert.equal(renderPlan(page,drawRequest("畫這頁"),{},[]).draft.length,0);
  const blank={script:"雨夜",panels:[{}]};
  assert.equal(renderPlan(blank,drawRequest("畫這頁"),{},[],"畫這頁","Qwen.gguf").artist,"Qwen.gguf");
  const result={draw:{target:"page"},panels:[{index:1,what:"rain"}]};
  const newPage=renderPlan(blank,drawRequest("幫我畫一個故事"),result,proposal(blank,result));
  assert.equal(newPage.draft[0].what,"rain");
  assert.equal(blank.panels[0].what,undefined);
});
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
test("繪製側欄和上方共用本頁模型，取消、缺檔和重新整理都保留作品設定",()=>{
  const source=readFileSync(join(__dirname,"../ui/js/comic.js"),"utf8");
  const fns=moduleFns("comicmodels","PAGE_FAMS,identify,modelList,drawingModel");
  const option=(textContent,value)=>({textContent,value,cloneNode(){return {...this};}});
  const group=()=>({children:[],append(o){this.children.push(o);},cloneNode(){return {...this};}});
  const select=()=>({replaceChildren(...options){this.options=options;}});
  const side=select(), top=select(), status={classList:{toggle(){}}};
  const ui={cmModel:top,cmSideModel:side,cmFamilyTag:{...status},cmImgInfo:status,cmPanels:{dataset:{}}};
  const name="Anima\\turbo.GGUF";
  const both={unets:[disk,name],unet_family:{[disk]:"moss",[name]:"anima"}};
  const image={model:disk,family:"moss",steps:23,loras:[{name:"style"}]};
  const s={...fns,F:id=>ui[id],el:group,Option:function(t,v){return option(t,v);},P:{image},
    app:{state:{online:true,models:both}},running:false,confirm:()=>false,changed(){s.writes++;},writes:0,
    updateWords(){},artistInfo(){},renderLoras(){s.imgInfo();}};
  vm.runInNewContext(source.slice(source.indexOf("const drawsText ="),source.indexOf("const DEFAULT_SIZE =")),s);
  const same=v=>{assert.equal(side.value,v);assert.equal(top.value,v);};
  s.imgInfo();same(disk);
  side.value=name;s.selectModel(name);same(disk);assert.equal(s.P.image,image);
  s.confirm=()=>true;s.selectModel(name);same(name);assert.equal(s.P.image.steps,8);
  const saved=s.P.image, options=side.options;
  s.imgInfo();assert.equal(side.options,options);
  s.app.state.models=models;s.imgInfo();same(name);assert.equal(side.options.at(-1).disabled,true);
  assert.equal(s.P.image,saved);assert.equal(s.writes,1);
  s.app.state.models=both;s.imgInfo();same(name);assert.ok(!side.options.at(-1).disabled);
  s.selectModel("");same("");assert.equal(s.P.image,null);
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

function artistForm(){
  const source=readFileSync(join(__dirname,"../ui/js/comic.js"),"utf8");
  const fields={cmScriptBrain:{value:"local:35b"},cmInstructions:{value:"brief"},cmChatBrain:{selectedOptions:[{textContent:"Qwen4 35B"}],value:"Qwen4-35B.gguf"},
    cmArtistGo:{},cmArtistPick:{},cmArtistNote:{},cmScript:{value:"港口。"}};
  const state={F:key=>fields[key],P:{id:"page",updated:1},META:{artist:true,comic_api:true},running:false,fields,
    PAGE_FAMS:{moss:"MOSS-Image",anima:"Anima"},cmFamily:()=>state.P.image,
    status(){},toast(){},setRunning:v=>state.running=v,go:v=>state.view=v,reload(){},
    async save(){state.P.updated=2;return true;},
    async api(url,{json}){state.request={url,...json};}};
  vm.runInNewContext(source.slice(source.indexOf("const openWordCards"),source.indexOf("function panelWords"))+source.slice(source.indexOf("function artistInfo()"),source.indexOf("/** websocket：main.js")),state);
  state.artistInfo();
  return state;
}
test("試畫使用已存劇本的版本、本機畫家與單張，連按只送一次",async()=>{
  const s=artistForm();
  assert.equal(s.fields.cmArtistGo.disabled,false);
  let calls=0;const send=s.api;s.api=(...args)=>{calls++;return send(...args)};
  await Promise.all([s.tryArtist(),s.tryArtist()]);
  assert.equal(calls,1);
  assert.equal(s.P.script,"港口。");
  assert.deepEqual(s.request,{url:"/api/comic/run",id:"page",artist:"Qwen4-35B.gguf",revision:2,count:1,instructions:"brief"});
  assert.equal(s.view,"quick");
});
test("試畫擋下舊後端、空白劇本、不支援的家族及改稿中，存檔失敗保留草稿",async()=>{
  for(const change of [s=>s.META={},s=>s.fields.cmChatBrain.value="35b",s=>s.fields.cmScript.value="  ",s=>s.P.image={family:"sdxl"},s=>s.fields.cmChatBrain.disabled=true]){
    const s=artistForm();change(s);s.artistInfo();
    assert.equal(s.fields.cmArtistGo.disabled,true);await s.tryArtist();assert.equal(s.request,undefined);
  }
  const s=artistForm();s.P.image={family:"anima"};s.artistInfo();assert.equal(s.fields.cmArtistGo.disabled,false);
  s.save=async()=>false;await s.tryArtist();assert.equal(s.running,false);assert.equal(s.request,undefined);
  assert.equal(s.fields.cmScript.value,"港口。");
});

test("拆鏡綁定存好的版本，連按只送一次，保留填空模式",async()=>{
  const s=artistForm();
  s.visibleCards=()=>[{what:"",locked:false},{what:"有畫面"}];
  s.fields.cmScriptFill={checked:true};
  s.fields.cmScriptBrain={value:"35b"};
  let count=0;const send=s.api;s.api=(...args)=>{count++;return send(...args);};
  await Promise.all([s.splitScript(),s.splitScript()]);
  assert.equal(count,1);
  assert.deepEqual(s.request,{url:"/api/comic/script",id:"page",revision:2,story:"港口。",mode:"fill",brain:"35b"});
  assert.equal(s.view,"board");
});
test("只有鎖定格空白時略過拆鏡，整頁重寫會先提醒尚未繪製的手填權重",async()=>{
  const s=artistForm();
  s.fields.cmScriptFill={checked:true};
  s.visibleCards=()=>[{locked:true,what:""},{what:"完成"}];
  await s.splitScript();
  assert.equal(s.request,undefined);
  s.fields.cmScriptFill.checked=false;
  s.visibleCards=()=>[{what:"",hard_tags:"(jetski:1.20)"}];
  let warned=false;
  s.confirm=()=>{warned=true;return false;};
  await s.splitScript();
  assert.equal(warned,true);
  assert.equal(s.request,undefined);
});
test("存稿期間可取消，切換作品不會把舊的請求送給新作品",async()=>{
  const s=artistForm();
  const work=s.tryArtist();
  await s.stopCurrent();
  await work;
  assert.equal(s.running,false);
  assert.equal(s.request,undefined);
  s.save=async()=>{s.P={id:"new",updated:3};s.running=false;return true;};
  await s.tryArtist();
  assert.equal(s.request,undefined);
  assert.equal(s.view,undefined);
});
test("送出中按停止只中斷已受理的工作，版本衝突不會誤停其他視窗",async()=>{
  for(const rejected of [false,true]){
    const s=artistForm(),calls=[];
    s.api=async (url,{json})=>{
      calls.push([url,json.id]);
      if(url.endsWith("/run")){await s.stopCurrent();if(rejected)throw new Error("版本衝突");}
    };
    await s.tryArtist();
    assert.equal(s.view,undefined);
    assert.deepEqual(calls,rejected?[["/api/comic/run","page"]]:[["/api/comic/run","page"],["/api/comic/stop","page"]]);
    if(rejected)assert.equal(s.running,false);
  }
});

test("改畫面會暫停舊建議，手填和舊作品仍可用，只有標籤的格子也算有內容",()=>{
  const source=readFileSync(join(__dirname,"../ui/js/comic.js"),"utf8");
  const {staleWords,cardHasText}=vm.runInNewContext(source.slice(source.indexOf("const openWordCards"),source.indexOf("function panelWords"))+";({staleWords,cardHasText})");
  const c={what:"A tree",hard_tags:"port",word_source:{what:"A boat",hard_tags:"port"}};
  assert.ok(staleWords(c));assert.ok(!staleWords({...c,what:"A boat"}));
  assert.ok(!staleWords({...c,hard_tags:"forest"}));
  assert.ok(!staleWords({...c,word_source:undefined}));
  assert.ok(cardHasText({hard_tags:"jetski"}));assert.ok(cardHasText({soft_phrases:"mist"}));
  assert.ok(!cardHasText({what:"  "}));
});
test("逐格預覽丟棄晚到的舊回覆，只能複製本次內容，切頁後不再寫入",async()=>{
  const source=readFileSync(join(__dirname,"../ui/js/comic.js"),"utf8");
  const result=prompt=>({family:"anima",panel:{confirmed:["jet ski"],phrases:["foam"],replacements:["jetski → jet ski"],prompt}});
  const nodes=[],waiters=[];
  function el(tag,attrs={},...children){
    const n={tag,...attrs,children,isConnected:true,classList:{toggle(){}},addEventListener(name,f){this[name]=f;}};
    nodes.push(n);return n;
  }
  const card={what:"port",hard_tags:"jetski"};
  const s={el,running:false,serial:0,P:{panels:[card]},api:()=>new Promise(ok=>waiters.push(ok)),
    pageFam:()=>"anima",debounce:fn=>fn,payload:()=>s.P};
  vm.runInNewContext(source.slice(source.indexOf("const openWordCards"),source.indexOf("function updateWords")),s);
  const box=s.panelWords(card,0,()=>el("input")),txt=nodes.find(n=>n.class==="cm-final"),copy=box.children.at(-1);
  box.open=true;box.ontoggle();
  s.serial++;box["words-change"]();
  assert.equal(copy.disabled,true);assert.equal(waiters.length,2);
  waiters[1](result("new"));await Promise.resolve();
  waiters[0](result("old"));await new Promise(r=>setImmediate(r));
  assert.equal(txt.textContent,"new");assert.equal(copy.disabled,false);
  assert.match(nodes.find(n=>n.class==="sm cm-checked").textContent,/jetski → jet ski/);
  box["words-change"]();s.P={panels:[]};waiters[2](result("other"));await new Promise(r=>setImmediate(r));
  assert.notEqual(txt.textContent,"other");assert.equal(copy.disabled,true);
});

test("漫畫助手沒有 GGUF 時仍可選外接 API，重新整理保留明確選擇",()=>{
  const fields=new Proxy({}, {get:(o,k)=>o[k]??=( {
    classList:{toggle(){}},querySelectorAll:()=>[],addEventListener(){},setAttribute(){},
    replaceChildren(...opts){this.options=opts;},
    get selectedOptions(){return this.options.filter(o=>o.value===this.value);}
  })});
  const {mountAssistant}=moduleFns("comicchat","mountAssistant",{
    document:{getElementById:id=>fields[id]},innerWidth:1200,
    Option:class {constructor(label,value){this.label=label;this.value=value;}}
  });
  let files=[];
  const memory=new Map();
  const preferences={get:k=>memory.get(k),set:(k,v)=>memory.set(k,v)};
  const open=()=>mountAssistant({preferences,models:()=>files,layout(){}});
  const ui=open();
  ui.refreshBrains();
  const brain=fields.cmChatBrain;
  assert.equal(brain.value,"35b");
  assert.equal(brain.options.find(o=>o.value==="api").disabled,true);
  ui.setApiProfile({name:"First",model:"m",target_id:"first"});
  assert.equal(brain.value,"api");
  assert.equal(brain.selectedOptions[0].apiTarget,"first");
  files=[{name:"Qwen4-35B.gguf"}];
  ui.refreshBrains();
  assert.equal(brain.value,"api");
  ui.setApiProfile({name:"Second",model:"m",target_id:"second"});
  ui.refreshBrains();
  assert.equal(brain.selectedOptions[0].disabled,true);
  assert.equal(brain.value,"missing");
  brain.value="api";
  assert.equal(brain.selectedOptions[0].apiTarget,"second");
  const second={name:"Second",model:"m",target_id:"second"};
  brain.onchange();
  ui.setApiProfile(second,"api:b");
  assert.equal(brain.value,"api");
  brain.value=files[0].name;
  brain.onchange();
  brain.value="35b";
  const reopened=open();
  reopened.setApiProfile(second,"api:b");
  assert.equal(brain.value,files[0].name);
  files=[];
  reopened.refreshBrains();
  assert.equal(brain.value,"missing");
  brain.value="api";
  brain.onchange();
  brain.value="35b";
  open().setApiProfile({...second,target_id:"replaced"},"api:b");
  assert.equal(brain.value,"missing");
});

test("一句話試畫和聊天整頁試畫均使用明確選擇的 API",async()=>{
  const s=artistForm();
  s.fields.cmChatBrain.value="api";
  s.fields.cmChatBrain.selectedOptions[0].apiTarget="chosen";
  s.artistInfo();
  await s.tryArtist();
  assert.equal(s.request.artist,"api");
  assert.equal(s.request.api_target,"chosen");
  const p={script:"港口",panels:[{}]};
  assert.equal(renderPlan(p,{target:"page",direct:true},{},[],"畫這頁","api").artist,"api");
});

test("分鏡模型顯示漫畫台指定的連線，手動選擇不改全站，刪除後不偷換連線",async()=>{
  const source=readFileSync(join(__dirname,"../ui/js/comic.js"),"utf8");
  const picker={replaceChildren(...opts){this.options=opts;},get selectedOptions(){return this.options.filter(o=>o.value===this.value);}};
  const data={routes:{comic:{brain:"api:a"}},profiles:[{id:"a",name:"Work",model:"vision",ready:true,target_id:"a1"},{id:"b",name:"Other",model:"text",ready:true,target_id:"b1"}]};
  const ctx={comicChat:null,F:()=>picker,api:async()=>data,Option:class {constructor(textContent,value){Object.assign(this,{textContent,value});}}};
  const start=source.indexOf("let scriptRoute"), end=source.search(/^export (?:async )?function show\(\)/m);
  assert.ok(start!==-1 && end>start);
  vm.runInNewContext(source.slice(start,end),ctx);
  await ctx.refreshScriptModels();
  assert.equal(picker.value,"api:a");
  assert.match(picker.title,/Work.*vision/);
  picker.value="api:b";
  await ctx.refreshScriptModels();
  assert.equal(picker.value,"api:b");
  assert.equal(data.routes.comic.brain,"api:a");
  data.profiles.pop();
  await ctx.refreshScriptModels();
  assert.equal(picker.selectedOptions[0].disabled,true);
  data.routes.comic.brain="page";
  await ctx.refreshScriptModels();
  assert.equal(picker.value,"local:35b");
  picker.value="local:9b";
  picker.onchange({});
  data.routes.comic.brain="api:a";
  await ctx.refreshScriptModels();
  assert.equal(picker.value,"local:9b");
});

test("拆分鏡送出指定連線，失效選項不送出",async()=>{
  const s=artistForm();
  s.visibleCards=()=>[{}];
  s.fields.cmScriptFill={checked:true};
  const option={disabled:true,apiTarget:"chosen"};
  s.fields.cmScriptBrain={value:"api:test",selectedOptions:[option]};
  await s.splitScript();
  assert.equal(s.request,undefined);
  option.disabled=false;
  s.META.comic_api=false;
  await s.splitScript();
  assert.equal(s.request,undefined);
  s.META.comic_api=true;
  await s.splitScript();
  assert.equal(s.request.brain,"api:test");
  assert.equal(s.request.api_target,"chosen");
});
