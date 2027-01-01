// Sample peaks in the same 48 kHz stereo format as the MP4 mix. Never change the source file.
export function headroom(peak, volume, ceiling) {
  if(![volume,ceiling].every(Number.isFinite) || volume<0 || volume>1 || ceiling>0 || ceiling< -30 ||
     (peak!==null && !Number.isFinite(peak))) throw Error("音量無效");
  if(peak===null || volume===0) return {volume,db:null};
  const db=peak+20*Math.log10(volume);
  const next=Math.floor(100*Math.pow(10,(ceiling-peak)/20))/100;
  return {volume:db>ceiling?Math.min(volume,next):volume,db};
}

export function clipLevels({shot,current,read,change}) {
  const get=id=>document.getElementById(id);
  const scan=get("peakScan"),apply=get("peakLower"),out=get("peakRead"),target=get("peakLimit");
  let memo=null,pending=null;
  const identity=()=>JSON.stringify([shot().asset,current().in,current().out]);
  const show=db=>db==null?"靜音":(db>0?"+":"")+db.toFixed(2)+" dBFS";
  function paint(){
    const c=current(),key=identity();
    if(pending && pending.key!==key){pending.ctrl.abort();pending=null}
    if(memo && memo.key!==key)memo=null;
    scan.disabled=!shot().asset || !!pending;
    apply.hidden=true;
    if(!memo){out.textContent=pending?"正在分析片段…":"";return}
    if(memo.error){out.textContent=memo.error;return}
    const result=headroom(memo.peak,c.volume,+target.value);
    out.textContent="原聲 "+show(memo.peak)+" · 目前 "+show(result.db);
    if(result.volume<c.volume){
      apply.textContent="降到 "+Math.round(result.volume*100)+"%";
      apply.hidden=false;
    }
  }
  target.onchange=paint;
  apply.onclick=()=>{
    if(!memo || memo.error || memo.key!==identity())return;
    const c=current(),result=headroom(memo.peak,c.volume,+target.value);
    if(result.volume<c.volume)change(()=>c.volume=result.volume);
  };
  scan.onclick=async()=>{
    const c=current(),asset=shot().asset,key=identity();
    if(!asset||pending)return;
    const n=c.out-c.in;
    if(n>7200){out.textContent="一次最多掃描 5 分鐘，請先裁切範圍。";return}
    const ctrl=new AbortController();
    pending={key,ctrl};memo=null;paint();
    try {
      const blob=await read(asset);
      if(!blob)throw Error("找不到片段原檔");
      const body=new FormData();body.append("file",blob,"media");
      const r=await fetch("/api/film/scan?audio=true&start="+c.in+"&frames="+n,{method:"POST",body,signal:ctrl.signal});
      if(!r.ok)throw Error((await r.json().catch(()=>null))?.error||"未能讀取聲音");
      if(!r.headers.get("content-type")?.includes("application/json"))throw Error("請先將繪匣後端更新至支援聲音掃描的版本");
      const result=await r.json();
      if(!Number.isFinite(result.peak_db) && !(result.peak_db===null && result.silent===true))throw Error("未能讀取聲音");
      if(!ctrl.signal.aborted && key===identity())memo={key,peak:result.peak_db};
    } catch(e) {
      if(!ctrl.signal.aborted && key===identity())memo={key,error:e.message};
    } finally {
      if(pending?.ctrl===ctrl){pending=null;paint()}
    }
  };
  return paint;
}
