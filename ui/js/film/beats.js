export const tracks = {action:"人物動作",expression:"表情視線",camera:"鏡頭",light:"光影",sound:"現場聲",music:"配樂"};
export function checkBeats(s) {
  if(s.beats==null)return;
  if(!Array.isArray(s.beats)||s.beats.length>80)throw Error("每鏡最多 80 段提示");
  for(const b of s.beats) {
    if(!b || !Object.hasOwn(tracks,b.track) || !Number.isInteger(b.start)||!Number.isInteger(b.end)||
      b.start<0||b.end<=b.start||b.end>s.length||typeof b.text!=="string"||!b.text.trim()||
      typeof b.enabled!=="boolean"||typeof b.locked!=="boolean")
      throw Error("請檢查分時提示內容與起訖格數，縮短前請先調整超出的段落");
  }
}
function stamp(frame) {
  const ms=Math.round(frame*1000/24);
  return "00:"+String(Math.floor(ms/1000)).padStart(2,"0")+"."+String(ms%1000).padStart(3,"0");
}
export function compose(s) {
  checkBeats(s);
  const cues=(s.beats||[]).filter(b=>b.enabled).sort((a,b)=>a.start-b.start);
  let prompt=s.prompt;
  const labels={action:"Action",expression:"Expression",camera:"Camera",light:"Lighting",sound:"Sound",music:"Music"};
  for(const [field,rows] of [
    ["visual",cues.filter(b=>!["sound","music"].includes(b.track))],
    ["overall_soundscape",cues.filter(b=>b.track==="sound")],
    ["non_diegetic_music",cues.filter(b=>b.track==="music")],
  ]) {
    if(!rows.length)continue;
    const lines=rows.map(b=>"From "+stamp(b.start)+" to "+stamp(b.end)+", "+labels[b.track]+": "+b.text.trim()).join("\n");
    const marker=field==="visual"?/\n+(?:overall_soundscape|non_diegetic_music):/i:field==="overall_soundscape"?/\n+non_diegetic_music:/i:null;
    const at=marker?prompt.search(marker):-1;
    let section=at<0?prompt:prompt.slice(0,at);
    if(field!=="visual"&&!section.includes(field+":"))section+="\n\n"+field+":";
    if(field!=="visual"&&section.trimEnd().endsWith(field+": None."))section=section.trimEnd().slice(0,-6);
    prompt=section+"\n"+lines+(at<0?"":prompt.slice(at));
  }
  return prompt;
}
export function editBeats(dialog,s,onSave) {
  const rows=structuredClone(s.beats||[]),get=id=>dialog.querySelector("#"+id);
  function paint(){
    get("cueList").replaceChildren();
    for(const b of rows) {
      const line=document.createElement("div");line.className="cueLine";
      const field=(tag,label)=>{const e=document.createElement(tag);e.setAttribute("aria-label",label);line.append(e);return e};
      const enabled=field("input","啟用");enabled.type="checkbox";enabled.checked=b.enabled;enabled.onchange=()=>{b.enabled=enabled.checked;paint()};
      const track=field("select","類別");
      for(const [k,v] of Object.entries(tracks))track.add(new Option(v,k));
      track.value=b.track;track.disabled=b.locked;track.onchange=()=>{b.track=track.value;paint()};
      for(const k of ["start","end"]) {
        const x=field("input",k==="start"?"起格":"終格");x.type="number";x.min=0;x.max=s.length;x.value=b[k];x.disabled=b.locked;
        x.onchange=()=>{b[k]=x.valueAsNumber;paint()};
      }
      const text=field("textarea","提示詞");text.value=b.text;text.disabled=b.locked;text.oninput=()=>{b.text=text.value;preview()};
      const lock=field("button","鎖定");lock.textContent=b.locked?"解鎖":"鎖定";lock.onclick=()=>{b.locked=!b.locked;paint()};
      const del=field("button","刪除");del.textContent="移除";del.disabled=b.locked;del.onclick=()=>{rows.splice(rows.indexOf(b),1);paint()};
      const bar=field("div","時間位置");bar.className="cueBar";
      const mark=document.createElement("div");
      mark.style.left=100*b.start/s.length+"%";mark.style.width=100*(b.end-b.start)/s.length+"%";
      mark.style.opacity=b.enabled?1:.3;bar.append(mark);
      if(!b.locked)mark.onpointerdown=e=>{
        const start=b.start,len=b.end-start,origin=e.clientX;
        mark.setPointerCapture(e.pointerId);
        mark.onpointermove=ev=>{
          b.start=Math.max(0,Math.min(s.length-len,start+Math.round((ev.clientX-origin)*s.length/bar.clientWidth)));
          b.end=b.start+len;mark.style.left=100*b.start/s.length+"%";preview();
        };
        mark.onlostpointercapture=()=>paint();
      };
      get("cueList").append(line);
    }
    preview();
  }
  function preview(){
    try{get("cuePreview").textContent=compose({...s,beats:rows});get("cueSave").disabled=false}
    catch(e){get("cuePreview").textContent=e.message;get("cueSave").disabled=true}
  }
  get("cueAdd").onclick=()=>{rows.push({track:"action",start:0,end:s.length,text:"",enabled:true,locked:false});paint()};
  get("cueSave").onclick=()=>{checkBeats({...s,beats:rows});dialog.close();onSave(rows)};
  get("cueTitle").textContent=s.title+" · "+s.length+" 格";
  paint();dialog.showModal();
}
