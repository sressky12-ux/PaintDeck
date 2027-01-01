import { api, toast } from "./util.js";
import { downloadListed } from "./feature-install.js";

const starter = {moss_v4:"moss",moss_cut:"moss",h3_hq:"h3",anima:"anima",qwen:"qwen21",krea2:"krea2",moss:"moss",moss_4b:"moss",mmimage:"mmimage",h3:"h3",
  lite_anima:"anima",lite_krea:"krea2",lite_moss4:"moss",lite_moss9:"moss",lite_qwen:"qwen21",lite_h3image:"mmimage",lite_h3:"h3"};
export function installedChecks(packs) {
  return packs.filter(p=>Object.hasOwn(starter,p)||/^mmr_(w4a8|int8|bf16)_(nvfp4|int8)_(pe|plain)$/.test(p)).map(pack=>({family:starter[pack]||"mmimage",pack,moss_te:["lite_moss4","moss_4b"].includes(pack)?"4b":""}));
}
export function featureRequest(p,hasAdapter=false){
  const ctrl=Array.isArray(p.control)?p.control:[p.control];
  const controls=ctrl.filter(c=>c?.enabled&&c.image).map(({type,preprocess})=>({type,preprocess}));
  const mc=p.moss_control,pose=!!(p.pose_control?.depth||p.pose_control?.pose);
  if(pose&&p.family==="anima")for(const type of ["pose","depth"])if(p.pose_control[type])controls.push({type});
  if(p.mode==="upscale"&&!p.upscale?.refine)return {upscaler:p.upscale?.upscaler};
  return {...(/snapref_moss_v4/i.test(p.snapref?.adapter||"")||p.snapref&&!p.snapref.adapter&&/moss_image_base/i.test(p.model||"")?{moss_v4:true}:{}),controls,pose,steppe:!!p.steppe?.enabled,artist_mixer:!!p.artist_mixer?.enabled,
    upscaler:p.upscale?.upscaler,refine:!!p.upscale?.refine,reference:!!p.snapref&&!p.snapref.adapter&&!hasAdapter,
    ...(p.mm_pe?{mm_pe:p.mm_pe}:{}),edit:!!p.moss_edit,moss_control:!!(mc?.enabled&&mc.image),
    ...(mc?.adapter ? {moss_adapter:mc.adapter} : {}), estimate_depth:!!mc?.depth&&!mc.precomputed_depth,
    loras:[...(p.loras||[]).map(l=>l.name),p.turbo_lora].filter(n=>typeof n==="string"&&n)};
}
const labels={loras:"LoRA 外掛",snapref_moss:"MOSS 多圖參考",model_patches:"構圖控制",geometry_estimation:"深度估算",checkpoints:"辨識模型",text_encoders:"文字編碼器",vae:"VAE",moss_encoder_adapters:"轉接器",diffusion_models:"主模型"};
const reasons={partial:"大小或內容不符，請到安裝與修復檢查，原檔不會被覆寫",unloaded:"已在磁碟，請核對模型路徑並重開 ComfyUI",custom:"找不到指定檔，請重新選擇",missing:"尚未安裝"};
export function describe(issues) {
  return issues.map(i=>i.status==="version"?"SnapRef Moss 節點過舊，請更新至 4.1.0 並重開 ComfyUI":i.status==="matting"?"去背缺少 "+(i.rel.endsWith("model")?"isnetis.onnx":"onnxruntime")+"，請從安裝精靈補裝 MOSS 自動去背景":i.status==="h3hq"?"請到環境健檢補裝 H3 二次取樣節點":i.status==="node"&&/^(Steppe|AnimaArtist)/.test(i.node)?"尚未載入 "+i.node+"，請使用功能旁的安裝鍵裝好外掛，重開 ComfyUI 後重查":i.status==="node"?"未載入節點 "+i.node+"，請執行安裝與修復並重開 ComfyUI，不必反覆下載權重":i.status==="unknown"?"無法讀取 "+(i.node||"ComfyUI")+" 清單，請檢查連線或節點後重查":
    (labels[i.rel.split("/")[0]]||"模型")+" "+i.rel.split("/").pop()+"："+reasons[i.status]).join("；");
}
export async function inspectModels(requests) {
  const issues=new Map();
  for(const json of requests){
    if(!Object.values(starter).includes(json.family)&&json.family!=="sdxl")continue;
    let r;
    try{r=await api("/api/models/dependencies",{json,timeout:30000})}
    catch(e){
      // 靜態頁可能由較早的試用版伺服器載入，交還原有後端生成檢查。
      if(e.status===404||e.status===405)continue;
      throw e;
    }
    for(const i of r.issues)issues.set(i.status==="node"?"node:"+i.node:i.rel,i);
  }
  return [...issues.values()];
}
let installing;
export async function repairModels(requests,refresh) {
  if(installing)return;
  installing=true;
  try{
    const missing=(await inspectModels(requests)).filter(i=>i.status==="missing");
    if(!missing.length)return;
    const size=(missing.reduce((sum,i)=>sum+i.size,0)/1e9).toFixed(2);
    if(!confirm("只補下載以下缺件，共 "+size+" GB：\n"+missing.map(i=>i.rel).join("\n")+"\n\n現在下載嗎？"))return;
    toast("正在補下載，可在設定查看進度。","ok");
    for(const i of missing)await downloadListed(i.rel);
    await refresh();
    const left=await inspectModels(requests);
    toast(left.length?describe(left):"複檢通過，可以生成了。",left.length?"err":"ok");
  }finally{installing=false}
}
