// Expand instances separately. Ports -10 and -20 are the subgraph input/output boundaries.
export function expand(w) {
  const groups=w.definitions?.subgraphs || [];
  if(!Array.isArray(groups)||groups.some(g=>!g?.id))throw Error("子圖定義格式異常");
  const defs = new Map(groups.map(g => [g.id,g]));
  if(defs.size!==groups.length)throw Error("子圖編號重複");
  const nodes=[], links=[], seen=new Map(), notes=[];
  let count=0, edges=0;
  function visit(g, inputs, trail, disabled) {
    if (trail.length>32 || !Array.isArray(g.nodes) || !Array.isArray(g.links)) throw Error("子圖深度或格式異常");
    const ends=new Map(), paths=new Map(), children=new Map();
    for(const link of g.links){
      const [,from,slot,to,index,kind]=Array.isArray(link)?link:[link.id,link.origin_id,link.origin_slot,link.target_id,link.target_slot,link.type];
      if(++edges>250000||from==null||to==null||!Number.isInteger(slot)||slot<0||!Number.isInteger(index)||index<0)
        throw Error("連線過多或插槽格式異常");
      const key=to+":"+index;
      if(ends.has(key))throw Error("同一輸入插槽有重複連線："+key);
      ends.set(key,{from,slot,kind});
    }
    for (const n of g.nodes){
      if(++count>50000 || n?.id==null || typeof n.type!=="string" || paths.has(n.id)||children.has(n.id)) throw Error("圖形過大、節點無效或編號重複");
      if(defs.has(n.type)){
        if(trail.includes(n.type))throw Error("子圖循環引用");
        const widgets=(n.inputs||[]).filter(p=>p.widget);
        const sub=visit(defs.get(n.type),(i,stack)=>resolve(ends.get(n.id+":"+i),stack),[...trail,n.type],disabled||n.mode===2);
        if(widgets.length===1&&widgets[0].name==="encoder_preset"&&widgets[0].link==null){
          const value=n.widgets_values?.[0];
          if(typeof value==="string")sub.preset(value);
        }
        children.set(n.id,sub);
        continue;
      }
      const copy={...n,id:nodes.length+1,inputs:(n.inputs||[]).map(x=>({...x,link:null})),outputs:(n.outputs||[]).map(x=>({...x,links:[]}))};
      if(disabled)copy.mode=2;
      nodes.push(copy);paths.set(n.id,copy);
    }
    function resolve(e,stack=new Set()){
      if(!e)return null;
      if(stack.has(e))throw Error("子圖接線循環");
      stack.add(e);
      if(e.from===-10)return inputs(e.slot,stack);
      if(children.has(e.from))return children.get(e.from).out(e.slot,stack);
      return paths.has(e.from)?{node:paths.get(e.from),slot:e.slot}:null;
    }
    return {preset(value){
      for(const n of paths.values())if(n.type==="CustomCombo"&&Array.isArray(n.widgets_values))n.widgets_values=[value,...n.widgets_values.slice(1)];
    },out:(i,stack)=>resolve(ends.get("-20:"+i),stack),wire(){
      for(const sub of children.values())sub.wire();
      for(const [id,n] of paths) n.inputs.forEach((pin,i)=>{
        const e=ends.get(id+":"+i),s=resolve(e);
        if(!s){
          if(e)notes.push("無法解析輸入連線 #"+id+" · "+pin.name);
          return;
        }
        const port=s.node.outputs[s.slot];
        if(!port){notes.push("缺少輸出插槽 #"+s.node.id);return}
        const key=links.length+1;
        port.links.push(key);pin.link=key;
        links.push([key,s.node.id,s.slot,n.id,i,e.kind||pin.type]);
        seen.set(key,s.node);
      });
    }};
  }
  visit(w,()=>null,[],false).wire();
  return {nodes,links,seen,notes,subgraphs:defs.size};
}
function apiGraph(raw){
  const wrapped=raw?.prompt;
  const api=wrapped && typeof wrapped==="object" && !wrapped.class_type ? wrapped : raw;
  if(api&&Object.keys(api).length>50000)throw Error("節點過多，請分開匯入");
  if(!api||Array.isArray(api)||!Object.keys(api).length||!Object.values(api).every(n=>typeof n?.class_type==="string"&&n.inputs&&!Array.isArray(n.inputs)&&typeof n.inputs==="object"))throw Error("請選擇 ComfyUI 畫布或 API 工作流");
  const nodes=Object.entries(api).map(([id,n])=>({id,type:n.class_type,inputs:[],widgets_values:n.inputs}));
  const map=new Map(nodes.map(n=>[n.id,n])),seen=new Map();
  for(const n of nodes)for(const [name,v] of Object.entries(n.widgets_values)){
    if(Array.isArray(v)&&v.length===2&&Number.isInteger(v[1])&&v[1]>=0&&map.has(String(v[0]))){const link=seen.size+1;seen.set(link,map.get(String(v[0])));n.inputs.push({name,link})}
  }
  return {nodes,seen,notes:[],subgraphs:0,api};
}
function unwrap(raw){
  if(raw?.workflow && Array.isArray(raw.workflow.nodes) && !raw.prompt && !raw.nodes)return raw.workflow;
  return raw;
}
export function inspect(raw){
  raw=unwrap(raw);
  const ui=Array.isArray(raw?.nodes);
  const g=ui?expand(raw):apiGraph(raw);
  const {nodes,seen,notes}=g;
  const models=[],loras=[],ext=new Set(),active=new Set(),controls={};
  const pin=(n,name)=>seen.get(n.inputs.find(p=>p.name===name)?.link);
  const val=(n,k,i=0)=>Array.isArray(n.widgets_values)?n.widgets_values[i]:n.widgets_values?.[k];
  const toggle=n=>{const b=pin(n,"switch");return b?.type==="PrimitiveBoolean"?val(b,"value"):val(n,"switch")};
  function visit(n){
    const pending=[n];
    while(pending.length){
    const n=pending.pop();
    if(!n||active.has(n)||n.mode===2)continue;
    active.add(n);
    for(const p of n.inputs){
      if(n.type==="ComfySwitchNode"&&typeof toggle(n)==="boolean"&&p.name===(toggle(n)?"on_false":"on_true"))continue;
      if(n.mode===4&&!(n.outputs||[]).some(o=>o.type===p.type))continue;
      pending.push(seen.get(p.link));
    }
    }
  }
  const outputs=nodes.filter(n=>/^(SaveVideo|VHS_VideoCombine|SaveWEBM|SaveAnimatedWEBP|SaveImage|PreviewImage)$/.test(n.type)&&!n.mode);
  outputs.forEach(visit);
  if(!outputs.length){notes.push("未找到已知輸出，只列宣告");nodes.forEach(visit)}
  if(outputs.length>1)notes.push("多個輸出合併盤點，請核對分支");
  const keys={UNETLoader:"unet_name",UnetLoaderGGUF:"unet_name",CLIPLoader:"clip_name",CheckpointLoaderSimple:"ckpt_name",VAELoader:"vae_name",MinimaxH3LatentUpscalerNode2D:"upscale_model",UpscaleModelLoader:"model_name"};
  function add(n,file,w,on){
    if(typeof file!=="string"||!file||file==="None")return;
    loras.push({name:file,strength:typeof w==="number"?w:null,on:on!==false&&w!==0&&active.has(n)&&!n.mode});
  }
  for(const n of nodes){
    const t=n.type,p=n.properties||{},live=active.has(n)&&!n.mode;
    if(t==="H3PowerLoraStack"||/^Power Lora Loader \(rgthree\)$/i.test(t)){
      const widgets=Object.values(n.widgets_values||{}).filter(x=>x&&typeof x==="object"&&"lora" in x);
      for(const r of widgets.length?widgets:p.h3Rows||[])add(n,r.lora,r.strength,r.on);
    }else if(t==="LoraLoaderModelOnly"||t==="LoraLoader")add(n,val(n,"lora_name"),val(n,"strength_model",1),true);
    else if(/lora/i.test(t))notes.push("其他 LoRA 節點請核對："+t);
    if(!live)continue;
    const pkg=p.aux_id||p.cnr_id;if(pkg&&pkg!=="comfy-core")ext.add(String(pkg));
    if(Object.hasOwn(keys,t)||t==="ModelPreviewOverrideKJ"){
      const file=val(n,keys[t],t==="ModelPreviewOverrideKJ"?5:0);
      if(typeof file==="string")models.push({file,type:t});
    }
    if(!Object.hasOwn(keys,t)&&!/lora/i.test(t)){
      const named=Object.entries(n.widgets_values||{}).filter(([key,file])=>
        /^(?:model|ckpt|unet|clip|vae|control_net|upscale_model|style_model)_name$/.test(key)
        &&typeof file==="string"&&/\.(?:safetensors|gguf|pt|pth|bin|ckpt)$/i.test(file));
      for(const [,file] of named)models.push({file,type:t});
      if(named.length)notes.push("請核對第三方載入節點："+t);
    }
    if(t==="KSamplerSelect"||t==="KSampler")controls.sampler=val(n,"sampler_name",t==="KSampler"?4:0);
    if(t==="BasicScheduler"&&val(n,"scheduler")==="simple")controls.steps=val(n,"steps",1);
    if(t==="KSampler")controls.steps=val(n,"steps",2);
    if(t==="ResolutionSelector")controls.ratio=String(val(n,"aspect_ratio")).split(" ")[0];
    if(t==="MiniMaxH3ReferenceToVideo"){
      const source=pin(n,"prompt"),prompt=source?val(source,"value"):val(n,"prompt");
      if(typeof prompt==="string"&&prompt!=="<Prompt>")controls.prompt=prompt;
    }
    if(t==="ComfyMathExpression"&&String(val(n,"expression")).includes("* 24")){
      const v=pin(n,"values.a");if(v?.type==="PrimitiveFloat")controls.duration=val(v,"value");
    }
  }
  const h3=nodes.some(n=>active.has(n)&&/minimaxh3|^h3power/i.test(n.type));
  const two=nodes.some(n=>active.has(n)&&!n.mode&&n.type==="MinimaxH3LatentUpscalerNode2D");
  const first=nodes.some(n=>active.has(n)&&!n.mode&&n.type==="MiniMaxH3AddGuide");
  if(loras.length>8)notes.push("收藏全部列，只計算啟用的 LoRA");
  if(two)notes.push("原圖 2D 二次取樣與 Tela 放大不同");
  if(!h3)notes.push("未確認 H3，只能匯入原流程或查看清單");
  return {format:ui?"畫布":"API",models,loras,ext:[...ext],active:active.size,expanded:nodes.length,total:nodes.length+g.subgraphs,subgraphs:g.subgraphs,controls,h3,two,first,notes};
}
export function flattened(raw){
  raw=unwrap(raw);
  if(!Array.isArray(raw?.nodes))return apiGraph(raw).api;
  const {nodes,links,seen,notes}=expand(raw);
  if(notes.length)throw Error("有無法還原的接線，請先修復原工作流："+notes[0]);
  for(const n of nodes){
    if(n.type!=="MiniMaxH3ReferenceToVideo")continue;
    const prompt=seen.get(n.inputs.find(p=>p.name==="prompt")?.link);
    if(prompt?.type==="PrimitiveStringMultiline"&&prompt.widgets_values?.[0]==="<Prompt>")prompt.widgets_values=["{{prompt}}"];
  }
  return {version:0.4,last_node_id:nodes.length,last_link_id:links.length,nodes,links,groups:[],extra:{}};
}
