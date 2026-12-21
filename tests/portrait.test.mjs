import {test} from "node:test";
import assert from "node:assert/strict";
import {inferRoles,profile,best,variations,recovery,config} from "../ui/js/portrait.js";
import {template,smartGraph,prepare} from "../ui/js/krea-reference.js";
import fs from "node:fs";
test("reference order preserves all labelled inputs and rejects ambiguity",()=>{
 const a={role:"scene"},b={role:"person"},c={role:"outfit"};
 assert.deepEqual(inferRoles([c,a,b]).items,[b,a,c]);
 assert.equal(inferRoles([a,a,b]),null);
 assert.equal(inferRoles([b,b]).mode,"angles");
 assert.equal(inferRoles([]),null);
});
test("same Krea model and conditions are wired into the optional masked repair",()=>{
 for(const curve of ["free","steady","balanced"])for(const mode of ["identity","angles","scene","outfit","compose"]){
 const n=mode==="identity"?1:mode==="compose"?6:2;
 const wf=smartGraph(template(mode,"auto",n,true),{mode,review:true,repair:true,curve,autoFace:true,cutout:true});
 const g=wf.graph;
 assert.deepEqual(g[44].inputs.model,g[10].inputs.model);
 assert.deepEqual(g[44].inputs.positive,g[10].inputs.positive);
 assert.deepEqual(g[44].inputs.negative,g[10].inputs.negative);
 assert.deepEqual(g[40].inputs.image,["31",0]);
 assert.equal(g[12].inputs.images[0],"44");
 assert.equal(Object.values(g).filter(x=>x.class_type==="UNETLoader").length,1);
 if(mode==="angles")assert.deepEqual(g[9].inputs.reference_1,["41",0]);
 }
 const code=fs.readFileSync("tools/paintdeck_portrait/__init__.py","utf8");
 assert.doesNotMatch(code,/UNETLoader|CLIPLoader|VAELoader|anima|load_unet/i);
 assert.match(code,/noise_mask/);assert.match(code,/torch.lerp/);
});
test("old workflow remains unmodified with all portrait features disabled",()=>{
 const wf=template("identity","auto",1);
 const before=structuredClone(wf);
 assert.deepEqual(smartGraph(wf,config()),before);
 assert.equal(config({repair:true}).review,true);
 assert.equal(profile({retry:true}).retry,false);
});
test("unreliable matches never win and retry stays bounded",()=>{
 const rows=[{report:{score:99,face:null}},{report:{score:67,face:58}}];
 assert.equal(best(rows),rows[1]);assert.equal(best(rows.slice(0,1)),undefined);
 const run={rows,total:2,retry:true,request:{krea_reference:{power:1},wf_overrides:{}},threshold:70};
 assert.equal(recovery(run),null);
 rows[0].report.face=44;
 assert.equal(recovery(run).krea_reference.retry,false);
 assert.equal(recovery({...run,tried:true}),null);assert.equal(recovery({...run,manual:true}),null);
 assert.equal(recovery({...run,threshold:50}),null);
});
test("series respects chosen count, distinct prompts, independent score keys",()=>{
 const q={prompt:"portrait",seed:12,wf_overrides:{"44.ticket":"one"},krea_reference:{sequence:"views"}};
 const a=variations(q,4);assert.equal(a.length,4);assert.equal(a[3].seed,15);
 assert.equal(new Set(a.map(x=>x.prompt)).size,4);assert.equal(new Set(a.map(x=>x.wf_overrides["44.ticket"])).size,4);
 assert.equal(q.prompt,"portrait");
});
test("no report cross-contamination, auto crop yields to manual selection",async()=>{
 const options={mode:"angles",blend:"auto",review:true,autoFace:true,repair:true,curve:"balanced",power:1,px:512,region:{x:0,y:0,width:256,height:256,file:"a"}};
 let wf;
 async function api(path,opts){
  if(opts?.json){wf=opts.json;return {workflow:{id:wf.name,modes:["multiref"]}}}
  if(path.includes("fields"))return {fields:Object.entries(wf.graph).map(([node,o])=>({node,class:o.class_type}))};
  return {workflows:[]};
 }
 const result=await prepare(api,{model:"krea2.safetensors"},options,[{name:"a"},{name:"b"}]);
 assert.equal(result.wf_overrides["40.crop"],false);
 assert.equal(result.wf_overrides["41.crop"],true);
 assert.equal(result.wf_overrides["44.repair"],"krea");
 assert.match(result.wf_overrides["44.ticket"],/^[a-f0-9]{32}$/);
});
