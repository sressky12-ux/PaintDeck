// 只讀同包作品。每個編輯案例的第三欄是實際輸入，不是另一張同提示詞的圖。
const reels={
 lite_anima:["Anima Turbo 1.1",["a1","楓火城"],["a5","林間盟誓"],["a2","逐風郵差"],["a8","星海漂流"],["a3","月下游鱗"]],
 lite_krea:["Krea 2 Turbo",["k2","潮汐之舞"],["k7","沉沒的聖堂"],["k1","風雪馴鷹人"],["k8","幕啟"],["k5","睡蓮溫室"],["k4","山城雨歇"],["k6","鹽湖追日"]],
 lite_qwen:["Qwen Image 2.1 Turbo",["q2","霓虹追逐","k6"],["q1","雪夜燈會","k4"],["q3","黃銅獵鷹","k1"],["q6","書中桃源","k4"],["q4","星河巨鯨","k7"],["q5","霜華","k5"]],
 moss:["MOSS Image SFT · 9B",["m1","問天"],["m2","青花航行者"],["m8","緋紅艦長"],["m3","百羽"],["m4","鯨上之城"],["m6","九尾之森"],["m7","山海"]],
 lite_h3image:["MiniMax H3 Image",["h1","蝶翼","k2"],["h2","雪鴞","k1"],["h3","雙月沙海","k6"],["h4","花雨春山","k4"],["h5","日輪","k5"]],
 lite_h3:["H3 Video · 10Eros Compact",["v1","霓虹之約"]]
};
const url=id=>"/static/guide/showcase/"+id+".webp";
export function still(key){
 const [,first,...rest]=reels[key], [id,name,source]=first;
 return `<button type="button" class="still" data-reel="${key}" aria-label="放大欣賞：${name}"><img src="${url(id)}" alt="${name}" class="shot-${id}"><span>${key==="lite_h3"?"▶ 播放 15 秒":source?"改圖對照":"＋ 作品"}${rest.length?" · "+(rest.length+1):""}</span></button>`;
}
export function setupViewer(){
 const dlg=document.createElement("dialog");dlg.className="setupReel";dlg.setAttribute("aria-label","模型作品展示");
 dlg.innerHTML=`<div class="reelTop"><strong></strong><span></span><button type="button" class="akey" data-close>關閉 ×</button></div>
 <div class="reelFrame"></div>
 <div class="reelFoot"><button type="button" class="akey" data-prev>‹ 上一張</button><div class="compare"><label>改前<input type="range" min="0" max="100" value="45" aria-label="左右移動比較原圖和改圖">改後</label><small>拖曳畫面比較 · 原圖由 Krea 2 生成</small></div><b aria-live="polite"></b><button type="button" class="akey" data-next>下一張 ›</button></div>`;
 document.body.append(dlg);
 const get=s=>dlg.querySelector(s),frame=get(".reelFrame"),slider=get("input");
 let index=0,series=[];
 const slide=()=>frame.style.setProperty("--cut",slider.value+"%");
 slider.oninput=slide;
 function move(e){
   const rect=frame.getBoundingClientRect();
   slider.value=Math.round((e.clientX-rect.left)*100/rect.width);slide();
 }
 frame.onpointerdown=e=>{
   if(e.button!==0||!e.isPrimary||get(".compare").hidden)return;
   frame.setPointerCapture(e.pointerId);move(e);
 };
 frame.onpointermove=e=>{if(frame.hasPointerCapture(e.pointerId))move(e)};
 frame.ondragstart=e=>e.preventDefault();
 function draw(delta){
   index=(index+delta+series.length)%series.length;
   const [id,title,before]=series[index];
   const video=id==="v1";
   get(".reelTop span").textContent=title;
   get(".reelFoot b").textContent=video?"影片實測片段 · 非預設權重":(index+1)+" / "+series.length;
   get("[data-prev]").hidden=get("[data-next]").hidden=series.length===1;
   get(".compare").hidden=!before;
   slider.value=45;slide();
   frame.innerHTML=video?`<video controls playsinline preload="metadata" poster="${url(id)}" src="/static/guide/showcase/preview.webm"></video>`:
    `<div class="reelPair"><img src="${url(id)}" alt="${title}">${before?`<img class="before" src="${url(before)}" alt="編輯前"><i></i>`:""}</div>`;
 }
 get("[data-prev]").onclick=()=>draw(-1);
 get("[data-next]").onclick=()=>draw(1);
 get("[data-close]").onclick=()=>dlg.close();
 dlg.onclose=()=>frame.replaceChildren();
 dlg.onclick=e=>{if(e.target===dlg)dlg.close()};
 dlg.onkeydown=e=>{
  if(e.target===slider||series.length<2)return;
  if(e.key==="ArrowRight"||e.key==="ArrowLeft"){e.preventDefault();draw(e.key==="ArrowRight"?1:-1)}
 };
 document.addEventListener("click",e=>{
   const key=e.target.closest("[data-reel]")?.dataset.reel;
   if(!Object.hasOwn(reels,key))return;
   const [model,...entries]=reels[key];
   get("strong").textContent=model;index=0;series=entries;draw(0);dlg.showModal();
 });
}