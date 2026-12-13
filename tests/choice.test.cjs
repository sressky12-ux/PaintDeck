// node --test --test-isolation=none tests/choice.test.cjs
const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

function load(name, globals={}) {
  const source = fs.readFileSync(path.join(__dirname, "../ui/js/"+name+".js"), "utf8")
    .replace(/^import .*;\r?\n/gm, "").replace(/^export /gm, "");
  vm.runInNewContext(source, globals, {filename:name+".js"});
  return globals;
}
const { valuesOf, matches, selectLabels } = load("choice");
const plain = x => JSON.parse(JSON.stringify(x));

test("模型清單保留原名和順序，排除空白、重複和無效值", () => {
  const values = valuesOf([" A ",null,"A","a",22,"","測試/樹蔭","<img>"]);
  assert.deepEqual([...values],["A","a","測試/樹蔭","<img>"]);
  assert.equal(matches(values,"  "),values);
});

test("多關鍵字不分順序及英文字母大小寫，字串不當成正規表示式", () => {
  const data = ["qwen/9B","Qwen/local 35B","other/35b","[fast].1"];
  assert.deepEqual([...matches(data," 35b  QWeN ")],["Qwen/local 35B"]);
  assert.deepEqual([...matches(data,"[")],["[fast].1"]);
  assert.equal(matches(data,"abc").length,0);
});

test("原生選單排除停用、隱藏的項目和群組，同名選項可區分，保留空值預設", () => {
  const group = {tagName:"OPTGROUP",label:"插畫"};
  const a = {label:"Anima",value:"a",parentElement:group}, b = {...a,value:"b"};
  const options = [{label:"依模型預設",value:""},a,b,{...b,hidden:true},{...a,disabled:true},
    {...a,parentElement:{...group,hidden:true}},{...b,parentElement:{...group,disabled:true}}];
  const table = selectLabels(options);
  assert.equal(table.size,3);
  assert.equal(table.get("依模型預設").value,"");
  for (const opt of [a,b]) {
    const labels = matches([...table.keys()],"插畫 ·　"+opt.value);
    assert.equal(table.get(labels.find(x=>x.endsWith(opt.value))),opt);
  }
});

function setup(config={}) {
  const fields = {}, requests = [], dialogs = [];
  function field(id) {
    return fields[id] ||= Object.assign(new EventTarget(), {
      dataset:{}, value:"", children:[], setAttribute(k,v){this[k]=v;},
      replaceChildren(...nodes){this.children=nodes;}, getClientRects:()=>[{}],
      focus(){document.activeElement=this;}
    });
  }
  const document = {body:{},getElementById:field, querySelector:()=>null, querySelectorAll:()=>[]};
  document.activeElement=document.body;
  const api=(url,body)=>new Promise((resolve,reject)=>requests.push({url,payload:plain(body.json),resolve,reject}));
  const openChoices=(input,title,items,options)=>{
    const modal={input,title,items:[...items],options,close(){this.closed=true;}};
    dialogs.push(modal);return modal;
  };
  const { modelChoice } = load("modelchoice",{document,api,el:(_,props)=>props,valuesOf,openChoices});
  const url=field("url"), key=field("key"), provider=field("provider");
  const controls=modelChoice({prefix:"t",url,key,provider,...config});
  const {tModel:input,tFetch:button,tRefresh:refresh,tModelNote:note,tModels:list}=fields;
  url.value="http://test.invalid/v1";input.value="自訂名稱";
  return {controls,requests,dialogs,input,button,refresh,note,list,url,key,provider};
}

test("查詢不存檔，成功自動打開；取消重開不重抓、保留手填", async () => {
  const s=setup({profile:()=>"draft"});
  const pending=s.button.onclick();
  assert.equal(s.button.disabled,true);
  assert.equal(s.requests[0].url,"/api/llm/profile/models");
  assert.deepEqual(s.requests[0].payload,{url:s.url.value,id:"draft"});
  s.requests[0].resolve({models:["a","a","b"]});await pending;
  assert.deepEqual(s.dialogs[0].items,["a","b"]);assert.match(s.button.textContent,/2/);
  s.dialogs[0].close();s.button.onclick();
  assert.equal(s.dialogs.length,2);assert.equal(s.requests.length,1);
  assert.equal(s.input.value,"自訂名稱");
  s.provider.dispatchEvent(new Event("change"));
  assert.equal(s.dialogs[1].closed,true);assert.equal(s.list.children.length,0);
  assert.equal(s.refresh.hidden,true);
});

test("網址和金鑰變更即清空，較慢的舊請求不能改動新結果", async () => {
  const s=setup({source:"cloud",clearDash:true});
  s.key.value="-";const first=s.button.onclick();
  assert.deepEqual(s.requests[0].payload,{source:"cloud",url:s.url.value,key:""});
  s.url.value="http://other.invalid";s.url.dispatchEvent(new Event("input"));
  s.key.value="fixture";const last=s.button.onclick();
  assert.equal(s.requests[1].payload.key,"fixture");
  s.requests[1].resolve({models:["new"]});await last;
  s.requests[0].resolve({models:["stale"]});await first;
  assert.deepEqual(s.dialogs.map(x=>x.items),[["new"]]);
  s.key.dispatchEvent(new Event("input"));
  assert.equal(s.list.children.length,0);assert.equal(s.button.disabled,false);
});

test("手填、移往別處或儲存後，慢查詢不搶焦點", async () => {
  for (const move of [s=>s.input.dispatchEvent(new Event("input")),s=>s.url.focus(),s=>s.controls.saved()]) {
    const s=setup(), pending=s.button.onclick();
    move(s);s.requests[0].resolve({models:["a"]});await pending;
    assert.equal(s.dialogs.length,0);assert.equal(s.input.value,"自訂名稱");
    assert.equal(s.button.disabled,false);
  }
});

test("更新失敗仍保留清單，空結果能重試，無網址不送請求", async () => {
  const s=setup();
  let pending=s.button.onclick();s.requests[0].resolve({models:["a"]});await pending;
  s.dialogs[0].close();pending=s.refresh.onclick();s.requests[1].reject(Error("離線"));await pending;
  assert.match(s.note.textContent,/上次清單/);assert.equal(s.list.children.length,1);
  pending=s.refresh.onclick();s.requests[2].resolve({models:[]});await pending;
  assert.equal(s.list.children.length,0);assert.equal(s.note.dataset.state,"error");
  s.url.value="";s.url.dispatchEvent(new Event("input"));await s.button.onclick();
  assert.equal(s.requests.length,3);assert.match(s.note.textContent,/網址/);
});
