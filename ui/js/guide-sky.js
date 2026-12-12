// Procedural brass orrery. Time is local to the open scene, never the generation queue.
export function lightStudio(canvas, finale, still) {
  const ctx = canvas.getContext("2d"), tau = Math.PI * 2;
  if (!ctx) return () => {};
  const stage = canvas.parentNode;
  const sparks = Array.from({length: 94}, () => [Math.random(), Math.random(), Math.random()]);
  let x = 0, y = 0, aim = 0, lift = 0, frame, last = 0, elapsed = 0;
  function point(e) {
    const r = canvas.getBoundingClientRect();
    aim = (e.clientX - r.left) / r.width - .5;
    lift = (e.clientY - r.top) / r.height - .5;
  }
  function star(u, v, size, alpha) {
    ctx.globalAlpha = alpha;
    ctx.beginPath();
    for (let i = 0; i < 8; ++i) {
      const a = i * tau / 8, d = i % 2 ? size * .22 : size;
      ctx.lineTo(u + Math.cos(a)*d, v + Math.sin(a)*d*1.36);
    }
    ctx.fill();
  }
  function draw(now) {
    if (!still) frame = requestAnimationFrame(draw);
    if (now - last < 31 && last) return;
    elapsed += Math.min(64, now - last) / 1000;
    last = now;
    const t = still ? 4 : elapsed, intro = Math.min(1, t / 1.35);
    const w = canvas.clientWidth, h = canvas.clientHeight, dpr = Math.min(2, devicePixelRatio);
    if (!w || !h) return;
    if (canvas.width !== Math.round(w*dpr) || canvas.height !== Math.round(h*dpr)) {
      canvas.width = Math.round(w*dpr);
      canvas.height = Math.round(h*dpr);
    }
    x += (aim-x)*.11;
    y += (lift-y)*.11;
    ctx.setTransform(dpr,0,0,dpr,0,0);
    ctx.clearRect(0,0,w,h);
    const narrow = w < 620, r = narrow ? Math.min(w*.41,h*.255) : Math.min(w*.226,h*.415);
    ctx.save();
    ctx.translate(w*(narrow ? .5 : .735)+x*18, (narrow ? r*.98 : h*.43)+y*11);
    const glow = ctx.createRadialGradient(0,0,0,0,0,r*1.4);
    glow.addColorStop(0, "#fff2c296");
    glow.addColorStop(.54, "#94bfff35");
    glow.addColorStop(1, "#93abff00");
    ctx.fillStyle = glow;
    ctx.fillRect(-2*r,-2*r,4*r,4*r);
    ctx.fillStyle = "#fff0bd";
    ctx.strokeStyle = "#ffda8b";
    for (let i=0;i<3;i++) {
      ctx.save();
      ctx.rotate((i%2 ? -1 : 1)*(t*.038*(i+1)+x*.36+(1-intro)**3*1.9));
      const radius = r*[1,.953,.794][i];
      ctx.lineWidth = i === 1 ? 1.25 : .7;
      ctx.globalAlpha = [.72,.5,.68][i];
      ctx.beginPath();
      ctx.arc(0,0,radius,-tau/4,tau*(1-(1-intro)**3)-tau/4);
      ctx.stroke();
      for (let j=0; j<120*intro; j++) {
        ctx.rotate(tau/120);
        if (i===1) {
          ctx.beginPath();
          ctx.moveTo(radius,0);
          ctx.lineTo(radius-r*(j%10===0?.12:j%5===0?.065:.024),0);
          ctx.stroke();
        } else if (j%15===0) {
          star(radius,0,r*(i?.024:.046),.93);
          ctx.globalAlpha = .35;
          ctx.beginPath();
          ctx.moveTo(radius,0);
          ctx.lineTo(-radius*.707,radius*.707);
          ctx.stroke();
        }
      }
      ctx.restore();
    }
    for (const [a,b,c] of sparks) {
      const phase = a*tau+t*(.03+c*.066);
      const distance = r*(finale && t<1.6 ? .73+2*(1-t/1.6)**3 : .73);
      const u = Math.cos(phase)*distance*(1+1.86*b);
      const v = Math.sin(phase)*distance*(1+.7*b);
      star(u,v,1+c**5*4,.55+.41*Math.sin(a*300+t*(1+3*b)));
    }
    ctx.restore();
  }
  const resize = new ResizeObserver(() => { if (still) draw(performance.now()+40); });
  if (still) resize.observe(canvas);
  else stage.addEventListener("pointermove",point);
  draw(performance.now());
  return () => {
    cancelAnimationFrame(frame);
    resize.disconnect();
    stage.removeEventListener("pointermove",point);
  };
}
