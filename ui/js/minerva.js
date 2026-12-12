// Minerva — jointed portrait in the original 512 × 1024 pose coordinates.
// Head, shoulder girdle and pendant locks have separate pivots. Lids, iris,
// mouth, reflected light and the fine locks in front are drawn at runtime.
const art = new Image();

const poses = [
  {eye:[305,175], lip:[276,243], ear:[353,214], chin:279},
  {eye:[298,175], lip:[265,245], ear:[345,214], chin:269},
  {eye:[295,174], lip:[265,241], ear:[343,214], chin:266}
];
const clamp = v=>Math.max(-1,Math.min(1,v));
const tau = Math.PI*2;

function ellipse(c,x,y,w,h,fill) {
  c.beginPath(); c.ellipse(x,y,w,h,0,0,tau); c.fillStyle=fill; c.fill();
}
function paint(c,path,fill,stroke,width=1) {
  const p = new Path2D(path);
  if(fill) { c.fillStyle=fill; c.fill(p); }
  if(stroke) { c.lineWidth=width; c.strokeStyle=stroke; c.stroke(p); }
}
function veil(c,x,y,w,h,skin) {
  c.save(); c.translate(x,y); c.scale(w,h);
  const g=c.createRadialGradient(0,0,0,0,0,1);
  g.addColorStop(0,skin);g.addColorStop(.72,skin);g.addColorStop(1,skin+"00");
  ellipse(c,0,0,1,1,g);c.restore();
}
function eye(c,open,gx,gy) {
  c.rotate(-.195);
  veil(c,0,0,35,14,"#ffded1");
  const top=8-25*open, bottom=9+4*open;
  const arch="M-26 3 Q-12 "+top+" 25 -4";
  const rim=arch+" Q13 "+bottom+" -26 3Z";
  c.save();
  c.clip(new Path2D(rim));
  const white=c.createLinearGradient(0,-6,0,9);
  white.addColorStop(0,"#ad8076");white.addColorStop(.58,"#fff1df");white.addColorStop(1,"#fffdf6");
  ellipse(c,0,0,30,15,white);
  c.translate(-1+gx*5,gy*2.6-1);
  const amber=c.createLinearGradient(0,-8,0,10);
  amber.addColorStop(0,"#341829");amber.addColorStop(.5,"#a85426");amber.addColorStop(.84,"#ffc654");amber.addColorStop(1,"#fff2ad");
  ellipse(c,0,0,11,11,"#572b2e");ellipse(c,0,0,10,10,amber);
  ellipse(c,0,-1,3,5,"#331423");
  ellipse(c,-5,-3,2.6,1.9,"#fff");ellipse(c,5,5,1.4,1,"#fffddd");
  c.restore();
  paint(c,"M-22 5 Q13 "+bottom+" 24 -4",null,"#894f46",.85);
  paint(c,arch+" L33 -7 L24 -7 Q-12 "+(top-5)+" -26 3Z","#331921");
  paint(c,"M10 "+(1-5*open)+" Q24 -5 28 -11 Q26 -5 22 -4 L32 -4 L22 -2Z","#351722");
  paint(c,"M-21 -4 Q-10 "+(top-7)+" 17 -10",null,"#bb7663",.85);
}
function mouth(c,openness,pose) {
  c.rotate(-.21);
  veil(c,0,0,pose===1?18:28,pose===0?10:17,"#ffe0d3");
  const d=openness*10, w=pose===1?11:18;
  c.scale(w/18,1);
  if(d>1){
    c.save();
    const path="M-18 -1 Q0 "+(-d*.4)+" 18 -2 Q0 "+(d*1.8+2)+" -18 -1Z";
    paint(c,path,"#692f31","#6e3530",.9);
    c.clip(new Path2D(path));
    ellipse(c,1,d*.93,14,d*.61,"#ef9284");
    ellipse(c,0,-d*.3,16,d*.35,"#fff8ec");
    c.restore();
  } else paint(c,"M-18 -1 Q-2 4 17 -2",null,"#88493f",1.2);
  ellipse(c,-1,d+4,4,.9,"#fff8ef");
}
function lock(c,bend,light) {
  const tip=30+bend;
  paint(c,"M0 0 C-5 76 "+(tip+52)+" 143 "+tip+" 207 Q"+(tip+33)+" 160 "+(tip+1)+" 109 Q2 54 0 0Z",
    "#ebd5d2be","#a8848259",.8);
  paint(c,"M2 18 C8 82 "+(tip+44)+" 140 "+(tip+7)+" 192",null,light,1.25);
  paint(c,"M5 42 C26 107 "+(tip+54)+" 179 "+(tip+16)+" 188",null,"#ffead9ae",.85);
}

export function animateMinerva(host,pose=0,small=false) {
  if (!host) return ()=>{};
  if (!art.src) art.src = new URL("../guide/minerva.png",import.meta.url).href;
  const layer=document.createElement("canvas"), c=layer.getContext("2d");
  if (!c) return ()=>{};
  layer.className="mg-actor";
  layer.setAttribute("aria-hidden","true");
  layer.width=small?164:768; layer.height=small?164:1260;
  const p=poses[pose], start=performance.now();
  const head=document.createElement("canvas");
  head.width=512;head.height=322;
  let x=0,y=0,tx=0,ty=0,velocity=0,swing=0,last=0,frame=0,closed=false;
  let nextBlink=1.2, blink=-5, talk=2.45, reaction=-5, lastMove=0;
  const root=host.closest("dialog")||host;
  function follow(e){
    const r=host.getBoundingClientRect();
    tx=clamp((e.clientX-r.left-r.width*.55)/(r.width*.75));
    ty=clamp((e.clientY-r.top-r.width*.34)/(r.width*.65));
    lastMove=performance.now();
  }
  function react(){
    const t=(performance.now()-start)/1000;
    reaction=t; blink=t+.08; nextBlink=t+2.8; talk=t+1.65;
  }
  function tick(now){
    if(closed) return;
    frame=requestAnimationFrame(tick);
    if(now-last<(small?52:30) || document.hidden) return;
    const dt=Math.min(.06,(now-last)/1000), t=(now-start)/1000;
    last=now;
    if(now-lastMove>2500) {tx=.22*Math.sin(t*1.7)-.14;ty=.13*Math.cos(t);}
    const old=x;
    x+=(tx-x)*(1-Math.exp(-dt*7));y+=(ty-y)*(1-Math.exp(-dt*7));
    velocity+=(-31*swing-6*velocity)*dt+(x-old)*10;
    swing+=velocity*dt;
    if(t>=nextBlink) {blink=t; nextBlink=t+2.5+Math.random()*2.7;}
    const age=t-blink, since=t-reaction;
    const open=age<0?1:Math.max(0,Math.min(1,age<.1?1-age/.095:(age-.125)/.165));
    const voice=t<talk?(.1+.9*Math.abs(Math.sin(t*12)))*Math.min(1,(talk-t)*6)*(.72+.28*Math.cos(t*8)):0;
    const nod=since>0?Math.sin(since*5.1)*Math.exp(-since*2.15):0;
    const breath=Math.sin(t*1.63-.8);
    c.setTransform(1,0,0,1,0,0); c.clearRect(0,0,layer.width,layer.height);
    if(small) c.setTransform(.55,0,0,.55,-65,-4);
    else c.setTransform(1.5,0,0,1.5,0,0);
    c.save();
    c.translate(253,670-breath*3.2+nod*3);
    c.rotate(.009*Math.sin(t*1.1)+x*.013);
    c.translate(-253,-670);
    c.drawImage(art,pose*512,300,512,540,0,300,512,540);
    c.translate(p.chin,306);
    c.rotate(.043*x+.014*Math.sin(t*1.5)+nod*.098);
    c.translate(-p.chin,-306+y*2+nod*7);
    c.drawImage(head,0,0);
    if(pose!==2){
      c.save();c.translate(...p.eye);eye(c,open,x,y);c.restore();
    }
    c.save();c.translate(...p.lip);mouth(c,voice*(pose===2?.5:1)+(pose===2?.48:0),pose);c.restore();
    if(since<3.8){
      // Soft, asymmetric cheek colour. Keep the patch, lash line and nose clear.
      const a=Math.max(0,Math.min(1,(since-.2)/.84));
      const b=Math.max(0,Math.min(1,(3.8-since)/2.5));
      const warmth=a*a*(3-2*a)*b*b*(3-2*b);
      const blush=(x,y,w,h,strength,angle)=>{
        c.save(); c.translate(x,y);c.rotate(angle);c.scale(w,h);
        c.globalAlpha=warmth*strength;
        const tint=c.createRadialGradient(0,0,0,0,0,1);
        tint.addColorStop(0,"#e78079");
        tint.addColorStop(.42,"#ed9184a6");
        tint.addColorStop(.74,"#f59b8c42");
        tint.addColorStop(1,"#f8b49800");
        ellipse(c,0,0,1,1,tint);c.restore();
      };
      blush(p.eye[0]+2,207,32,15,.18,-.23);
      blush(pose===0?235:227,225,16,8,.105,-.25);
    }
    c.save();c.translate(...p.ear);
    c.rotate(.12*swing+.07*Math.sin(t*2.8));
    paint(c,"M0 2 L3 19 L0 35 L-3 19Z","#74677c","#f9e2cc",.7);
    const glow=1+Math.pow(.5+.5*Math.sin(t*2.4),14)*6;
    c.translate(0,20); c.scale(glow,glow);
    paint(c,"M0 -1.4 L.19 -.2 L1 0 L.19 .2 L0 1.4 L-.19 .2 L-1 0 L-.19 -.2Z","#fffbd8");
    c.restore();
    if(!small){
      const wind=7*Math.sin(t*1.85)+3*Math.sin(t*3.3)+swing*17;
      c.save();c.translate(p.ear[0]+8,224);lock(c,wind,"#fff3e7");c.restore();
      c.save();c.translate(159,150);c.scale(-.84,.88);lock(c,-wind*.78,"#fff5dc");c.restore();
    }
    c.restore();
  }
  const ready=()=>{
    if(closed || !art.naturalWidth) return;
    const neck=head.getContext("2d");
    neck.drawImage(art,pose*512,0,512,322,0,0,512,322);
    neck.globalCompositeOperation="destination-out";
    const joint=neck.createLinearGradient(0,310,0,322);
    joint.addColorStop(0,"transparent"); joint.addColorStop(1,"black");
    neck.fillStyle=joint;neck.fillRect(0,310,512,12);
    host.append(layer); host.classList.add("mg-live");
    if(!small) root.addEventListener("pointermove",follow);
    host.addEventListener("click",react);
    tick(performance.now());
  };
  if(art.complete) ready(); else art.addEventListener("load",ready,{once:true});
  return ()=>{
    closed=true;cancelAnimationFrame(frame);
    art.removeEventListener("load",ready);root.removeEventListener("pointermove",follow);
    host.removeEventListener("click",react);
    layer.remove();host.classList.remove("mg-live");
  };
}
