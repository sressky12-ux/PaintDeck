const {test} = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const read = name => fs.readFileSync(__dirname + "/../ui/js/film/" + name + ".js", "utf8");
function element() {
  return {
    children: [], value: "", get childElementCount(){ return this.children.length; }, get options(){ return this.children.flatMap(n => n.children || [n]); },
    append(...nodes) { this.children.push(...nodes); },
    replaceChildren(...nodes) { this.children = nodes; }
  };
}
test("Tela removes only the managed INT4 after confirmation and offers reinstall", async () => {
  const model = "eros-v1-int4.safetensors";
  const state = {model:"mine-int8.safetensors", builtin:model, available:true, managed_int4:true, missing:[], engine:{installed:true}, busy:true};
  let agree = false, calls = 0;
  const ctx = vm.createContext({
    document:{createElement:element}, confirm:()=>agree,
    async api(url, opts) {
      if (opts) {
        calls++;
        assert.equal(opts.json.action, "remove_int4");
        assert.equal(opts.json.confirm, model);
        state.managed_int4 = false;
        state.missing = [model];
      }
      return state;
    }
  });
  vm.runInContext(read("tela-setup").replace(/^import .*$/gm,"").replace("export function","function"), ctx);
  const box = element(), status = element();
  const button = label => box.children.find(b => b.textContent === label);
  await ctx.showTela(status,box);
  assert.ok(!button("移除 INT4 主模型"));
  state.busy = false;
  await ctx.showTela(status,box);
  await button("移除 INT4 主模型").onclick();
  assert.equal(calls,0);
  agree = true;
  await button("移除 INT4 主模型").onclick();
  assert.equal(calls,1);
  assert.ok(button("一鍵安裝 Tela"));
  assert.ok(!button("移除 INT4 主模型"));
});
test("H3 and Tela keep the backend's exact LoRA names across engine switches", async () => {
  let engine = "tela";
  const nodes = {loraPick:element(), filmLoraSearch:element(), loraHint:element()};
  const path = "other/minimax_h3/style.safetensors";
  const ctx = vm.createContext({
    document:{createElement:element}, $:key=>nodes[key],
    Option: function(label,value){this.value=value;},
    endpoint:"/api/film/tela", settings:()=>({engine}), shot:()=>({}),
    api: async url => url.endsWith("/catalog") ? {loras:[path]} :
      {local:{online:true, loras:[path.replaceAll("/", "\\")]}}
  });
  const src = read("shoot");
  vm.runInContext(src.slice(src.indexOf("const loraKey"),src.indexOf("export function createFilmShoot")) +
    src.slice(src.indexOf("  let loraCatalog"),src.indexOf("  function paintLoraList")),ctx);
  await ctx.loadLoras();
  const picked = () => nodes.loraPick.children[1].children[0].value;
  assert.equal(picked(),path);
  engine = "comfy";
  await ctx.loadLoras();
  assert.equal(picked(),path.replaceAll("/", "\\"));
});

test("local H3 maps saved LoRAs to ComfyUI names on first send without changing the shot", async () => {
  const {localRequest} = await import("../ui/js/film/local.js");
  const win = "h3\\sub\\DetailSlider-V1.safetensors";
  const posix = win.replaceAll("\\", "/");
  const send = (stored, catalog) => {
    const shot = {setup:{loras:stored.map(name=>({name,strength:-0.35}))}};
    const body = localRequest({segments:[{secs:5,text:"test"}]},catalog,"ticket",false,shot);
    assert.deepEqual(shot.setup.loras.map(x=>x.name),stored);
    return body.params.loras;
  };
  assert.deepEqual(send([posix],{loras:[win]}),[{name:win,strength:-0.35}]);
  assert.deepEqual(send([win],{h3_loras:[posix]}),[{name:posix,strength:-0.35}]);
  assert.deepEqual(send([posix,win],{loras:[win]}),[{name:win,strength:-0.35}]);
  assert.equal(send([posix],{loras:[win,posix]})[0].name,posix);
  assert.equal(send([posix],{loras:["other\\DetailSlider-V1.safetensors"]})[0].name,posix);
  assert.equal(send([posix],{})[0].name,posix);
});
