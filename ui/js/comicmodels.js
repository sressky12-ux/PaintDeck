// Comic projects created before the family field existed only have a model path.
export const PAGE_FAMS = { moss:"MOSS-Image", qwen21:"Qwen 2.1", krea2:"Krea 2", mmimage:"MiniMax H3 Image", anima:"Anima", sdxl:"SDXL" };
const canonical = name => String(name||"").replaceAll("\\","/").toLowerCase();
export function modelList(models={}) {
  const families=models?.unet_family||{};
  const items=[...new Set([...(models?.unets||[]),...Object.keys(families)])];
  return items.filter(name=>Object.hasOwn(PAGE_FAMS,families[name]))
    .map(name=>({name,family:families[name]}));
}
export function identify(image,models={}) {
  if(!image?.model) return null;
  const map=models?.unet_family||{};
  const path=canonical(image.model);
  const hits=Object.keys(map).filter(k=>canonical(k)===path);
  const key=Object.hasOwn(map,image.model)?image.model:hits.length===1?hits[0]:image.model;
  const family=map[key] && map[key]!=="other" ? map[key] : image.family;
  return Object.hasOwn(PAGE_FAMS,family)?{model:key,family}:null;
}
export function drawingModel(model,family) {
  if(!Object.hasOwn(PAGE_FAMS,family)||!model) return null;
  const turbo=/turbo/i.test(model);
  const fast=/lightning|hyper|turbo|dmd|lcm/i.test(model);
  const official=/qwen[_-]image[_-]2\.1[_-]turbo/i.test(model);
  const [steps,cfg,sampler="euler",scheduler="simple"]={
    moss:[25,3,"euler","sgm_uniform"],
    qwen21:turbo?[official?8:6,1]:[25,3],
    krea2:turbo?[8,1]:[30,4],
    mmimage:[6,1],
    anima:turbo?[8,1]:[30,4,"er_sde"],
    sdxl:fast?[8,1.5,"euler_ancestral","sgm_uniform"]:[28,5,"euler_ancestral","normal"]
  }[family];
  return {model,family,steps,cfg,sampler,scheduler,loras:[],turbo_lora:"",negative:"worst quality, bad anatomy, watermark, jpeg artifact"};
}
