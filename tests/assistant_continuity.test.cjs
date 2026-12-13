const {test}=require("node:test");
const assert=require("node:assert/strict");
const {readFileSync}=require("node:fs");
const {join}=require("node:path");
const vm=require("node:vm");
function pageScript(file,keys,env={}) {
  const source=readFileSync(join(__dirname,"../ui/js/"+file+".js"),"utf8")
    .replace(/^import .*;\r?\n/gm,"").replace(/^export /gm,"");
  return vm.runInNewContext(source+"\n;({"+keys+"})",env);
}
test("漫畫同頁完整帶回第一句與改稿，長劇本、長台詞、角色名和最後一格都在",()=>{
  const {chatHistory,pageText,proposal}=pageScript("comicchat","chatHistory,pageText,proposal");
  const long="雨".repeat(4100)+"窗邊有一隻貓";
  const messages=[{role:"user",text:long,draft:"私下備註"}];
  for(let i=0;i<30;i++)messages.push({role:i%2?"user":"assistant",text:"第"+i+"句"});
  messages.push({role:"error",text:"連線中斷"});
  const sent=chatHistory(messages);
  assert.equal(sent.length,31);
  assert.equal(sent[0].text,long);
  assert.equal(sent[1].role,"assistant");
  assert(!JSON.stringify(sent).includes("私下備註"));
  const p={script:long,chars:[{name:long,refs:["private"]}],panels:[{what:long,line:long,sfx:long,pick:"private"}]};
  const data=pageText(p);
  assert.equal(data.script,long);
  assert.equal(data.characters[0],long);
  assert.equal(data.panels[0].line,long);
  assert(!JSON.stringify(data).includes("private"));
  assert.equal(proposal(p,{script:"新稿"})[0].before,long);
});
