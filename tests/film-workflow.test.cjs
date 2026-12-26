const test=require("node:test"),assert=require("node:assert/strict");
const mod=import("../ui/js/film/workflow.js");
test("同一子圖的兩個實例使用獨立連線",async()=>{
 const {inspect,flattened}=await mod;
 const wire=(id,from,to)=>[id,from,0,to,0,"MODEL"];
 const sub={id:"sub",nodes:[{id:4,type:"LoraLoaderModelOnly",inputs:[{name:"model"}],outputs:[{type:"MODEL"}],widgets_values:["x.safetensors",-0.5]}],links:[wire(1,-10,4),wire(2,4,-20)]};
 const base=id=>({id,type:"UNETLoader",outputs:[{type:"MODEL"}],widgets_values:[id+".safetensors"]});
 const w={nodes:[base(1),base(2),{id:3,type:"sub"},{id:4,type:"sub"},{id:5,type:"SaveVideo",inputs:[{name:"video"}]}],links:[wire(3,1,3),wire(4,2,4),wire(5,4,5)],definitions:{subgraphs:[sub]}};
 const v=inspect(w);assert.deepEqual(v.models.map(x=>x.file),["2.safetensors"]);assert.equal(v.loras.filter(x=>x.on).length,1);assert.equal(v.loras[1].strength,-.5);
 assert.equal(flattened(w).nodes.length,5);
 sub.nodes.push({id:6,type:"sub"});assert.throws(()=>inspect(w),/循環/);
});
test("API 包裝與停用權重不混入啟用數",async()=>{
 const {inspect}=await mod;
 const v=inspect({prompt:{1:{class_type:"H3PowerLoraStack",inputs:{lora_1:{on:false,lora:"off",strength:1},lora_2:{on:true,lora:"zero",strength:0},lora_3:{on:true,lora:"on",strength:-1}}},2:{class_type:"SaveVideo",inputs:{video:["1",0]}}}});
 assert.equal(v.loras.length,3);assert.deepEqual(v.loras.filter(x=>x.on).map(x=>x.name),["on"]);assert.throws(()=>inspect({x:1}));
});
test("新版直式尺寸及舊專案預設",async()=>{
 const {settings}=await import("../ui/js/film/recipe.js");assert.equal(settings({}).size,"704x1280");
 for(const size of ["352x608","448x800","640x480"])assert.equal(settings({setup:{size}}).size,size);
});

test("第三方載入器、rgthree 配方、API 中名為 prompt 的節點",async()=>{
 const {inspect,flattened}=await mod;
 const graph={prompt:{class_type:"OtherLoader",inputs:{unet_name:"m.gguf"}},
  a:{class_type:"Power Lora Loader (rgthree)",inputs:{model:["prompt",0],lora_1:{on:true,lora:"style.safetensors",strength:0.6}}},
  b:{class_type:"SaveVideo",inputs:{video:["a",0]}}};
 const r=inspect(graph);
 assert.equal(r.models[0].file,"m.gguf");
 assert.equal(r.loras[0].strength,0.6);
 assert.equal(flattened(graph),graph);
 assert.throws(()=>inspect({1:{class_type:"SaveVideo",inputs:[]}}));
});
test("包裝畫布支援物件連線，斷線不能無聲轉換",async()=>{
 const {inspect,flattened}=await mod;
 const wire={origin_id:1,origin_slot:0,target_id:2,target_slot:0};
 const workflow={nodes:[{id:1,type:"VAELoader",widgets_values:["v.pt"],outputs:[{}]},
 {id:2,type:"SaveVideo",inputs:[{name:"video"}]}],links:[wire]};
 assert.equal(inspect({workflow}).models[0].file,"v.pt");
 assert.equal(flattened({workflow}).links.length,1);
 wire.origin_id=9;
 assert.throws(()=>flattened(workflow),/接線/);
 workflow.links.push(wire);
 assert.throws(()=>inspect(workflow),/重複/);
});
