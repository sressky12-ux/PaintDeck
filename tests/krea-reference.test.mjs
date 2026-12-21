import {test} from "node:test";
import assert from "node:assert/strict";
import {modes,plan,prepare,template,insertCue,cues} from "../ui/js/krea-reference.js";
const p={model:"krea2_turbo_int8_convrot.safetensors",width:800,height:1024,prompt:"test message",seed:1234,steps:8,cfg:1,sampler:"euler",scheduler:"simple",init_image:"first.png",denoise:.6,hires:{},steppe:{}};
const refs=Array.from({length:6},(_,i)=>({name:"example"+i+".png",width:640,height:768}));
const opts={mode:"identity",power:1.5,px:768,blend:"auto",region:{file:refs[0].name,x:32,y:48,width:256,height:256}};
function stub(change=()=>{}){
 const jobs=[];
 const api=async(path,req)=>{
   if(req?.json){jobs.push(req.json);return {workflow:{id:req.json.name,modes:["multiref"]}}}
   if(path.includes("/fields?")){
    const fields=Object.entries(jobs.at(-1).graph).map(([node,o])=>({node,class:o.class_type,input:o.class_type==="LoraLoaderModelOnly"?"lora_name":"",missing:false}));
    change(fields);return {fields};
   }
   return {workflows:jobs.map(x=>({name:x.name,id:x.name,modes:[x.mode]}))};
 };
 return {api,jobs};
}
test("template links, weights, labels, and capacities",()=>{
 for(const [mode,[,labels]] of Object.entries(modes)){
  if(mode==="redraw")continue;
  assert.throws(()=>plan(mode,"auto",0));
  const max=mode==="compose"?6:mode==="angles"?3:mode==="sheet"?2:labels.length;
  assert.throws(()=>plan(mode,"auto",max+1));
  for(let n=labels.length;n<=max;n++)for(const blend of ["auto","general","identity","mix"]){
   const {graph}=template(mode,blend,n);
   assert.equal(Object.values(graph).filter(x=>x.class_type==="LoadImage").length,n);
   assert.equal(graph[10].inputs.latent_image[1],mode==="sheet"?3:8);
   for(let i=0;i<n;i++)assert(graph[20+i]._meta.title.endsWith("{{ref"+(i+1)+"}}"));
   assert.equal(Object.values(graph).reduce((a,b)=>a+(b.inputs.strength_model||0),0),1);
   for(const item of Object.values(graph))for(const content of Object.values(item.inputs))if(Array.isArray(content))assert(graph[content[0]]);
  }
 }
});
test("actual refs ordered, overrides scoped, prompts absent in stored templates",async()=>{
 const {api,jobs}=stub();
 const inputs=refs.slice(0,3),order=inputs.map(x=>x.name);
 const options={...opts,mode:"compose",clothes:.5,scene:1.5};
 const result=await prepare(api,p,options,inputs);await prepare(api,p,options,inputs);
 assert.equal(jobs.length,1);
 const g=jobs[0].graph;
 assert.deepEqual(g[9].inputs.identity,["31",0]);assert.deepEqual(g[31].inputs.image,["20",0]);
 assert.deepEqual(g[9].inputs.scene,["21",0]);assert.deepEqual(g[9].inputs.reference_1,["22",0]);
 assert.equal(result.wf_overrides["31.x"],32);assert.equal(result.wf_overrides["9.reference_1_strength"],.5);
 assert.equal(result.wf_overrides["9.scene_strength"],1.5);
 assert.equal(result.wf_overrides["4.width"],800);
 assert.equal(result.refs.map(r=>r.image).join(),order.join());assert.equal(result.seed,p.seed);
 assert.equal(result.denoise,undefined);assert.equal(result.init_image,undefined);
 assert.equal(result.hires,undefined);assert.equal(result.steppe,undefined);
 assert(!JSON.stringify(jobs).includes(p.prompt));assert(!JSON.stringify(jobs).includes(order[0]));
 assert.equal(p.init_image,"first.png");
});
test("bad region, missing modules, weights and stale crop",async()=>{
 const a=stub();const bad={...opts,region:{...opts.region,x:-1}};
 await assert.rejects(prepare(a.api,p,bad,refs.slice(0,1)),/框選/);
 const changed=await prepare(a.api,p,opts,refs.slice(1,2));assert(!changed.wf_overrides["31.width"]);
 const b=stub(fields=>fields.find(f=>f.node==="9").node_missing=true);
 await assert.rejects(prepare(b.api,p,opts,refs.slice(0,1)),/GG Krea2/);
 const c=stub(fields=>Object.assign(fields.find(f=>f.input==="lora_name"),{missing:true,value:"missing"}));
 await assert.rejects(prepare(c.api,p,opts,refs.slice(0,1)),/missing/);
});
test("guidance is opt-in and non-repeating",()=>{
 for(const key of Object.keys(cues)){
  const once=insertCue("my original",key);assert(once.startsWith("my original. "));
  assert.equal(insertCue(once,key),once);
 }
});
