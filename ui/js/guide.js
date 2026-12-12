import { courses } from "./guide-lessons.js";
import { animateMinerva } from "./minerva.js";
import { DEFAULT_PROMPT } from "./gen.js";
import { api, store, closeModal, galleryThumbUrl } from "./util.js";
import { current, tr } from "./i18n.js";
import { app } from "./state.js";
import { lightStudio } from "./guide-sky.js";

const $ = s => document.querySelector(s);
const t = (zh,en) => current()==="en" ? en : tr(zh);
const sample = "solo, adult woman, long silver hair, golden eyes, white bikini, looking back over shoulder, gentle smile, upper body, beach, moonlight, soft rim light";
const dress = sample.replace("white bikini", "white sundress");
const vacant = () => !$("#prompt").value.trim() || $("#prompt").value.trim()===DEFAULT_PROMPT.trim();
const key = "studioGuide1";
const mode = '#modeSeg [data-mode="txt2img"]';
const visible = node => node && node.getClientRects().length && getComputedStyle(node).visibility !== "hidden";
const button = (id,label,primary=false) => '<button type="button" data-act="'+id+'" class="'+(primary?"mg-gold":"")+'">'+label+'</button>';

export function initGuide() {
  const home = document.createElement("dialog"), card = document.createElement("aside"), ring = document.createElement("div");
  home.id = "mg-home";
  home.setAttribute("aria-labelledby","mg-title");
  card.id = "mg-card";
  card.setAttribute("aria-live","polite");
  home.translate = card.translate = false;
  ring.id = "mg-ring";
  ring.setAttribute("aria-hidden","true");
  card.hidden = ring.hidden = true;
  document.body.append(home,ring,card);
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  let still = store.get("studioStill",reduced.matches);
  let activePage = "", lessonEvents;
  const courseFor = id => courses(t).find(([, , , list])=>list.some(row=>row[0]===id));
  let state = store.get(key,null), step = "", stop = () => {}, timer, target, raf, lastFocus, epoch = 0;
  const save = s => { state = s; store.set(key,s); };
  const clear = () => {
    ++epoch;
    lessonEvents?.abort();
    activePage="";
    stop();
    stop = () => {};
    clearTimeout(timer);
    cancelAnimationFrame(raf);
    if (home.open) home.close();
    ring.hidden = card.hidden = true;
    observer.disconnect();
    observer.observe(card);
    target = null;
    step = "";
  };
  const exit = () => {
    clear();
    if (lastFocus?.isConnected) lastFocus.focus({preventScroll:true});
  };
  const name = () => t("密涅瓦","Minerva");
  function play(pose=0) {
    clear();
    const lines = [
      t("汝的目光，吾可是看得一清二楚。","I see where you’re looking."),
      t("想學哪一筆？靠近些，吾示範給汝看。","Come closer. I’ll show you the next brushstroke."),
      t("呵，原來汝也喜歡這片月色。","Ah, so you love this moonlight too.")
    ];
    home.className = "mg-play "+(still?"mg-still ":"")+"mg-pose"+pose;
    home.innerHTML = '<div class="mg-scene"><div class="mg-room"></div><canvas aria-hidden="true"></canvas><div class="mg-hero"></div><div class="mg-shade"></div></div>'+
      '<div class="mg-top"><span>✦　P A I N T D E C K</span>'+button("exit",t("關閉","Close")+"　×")+'</div>'+
      '<div class="mg-copy"><div class="mg-kicker">MINERVA　 /　 '+t("互動室","STUDIO")+'</div><h2 id="mg-title">'+name()+'</h2>'+
      '<p class="mg-quote">'+lines[pose]+'</p><div class="mg-actions">'+
      [t("凝望","Gaze"),t("指導","Teach"),t("輕笑","Smile")].map((label,i)=>button("pose"+i,label,i===pose)).join("")+
      '</div><p class="mg-hint">'+(still?t("開啟動畫後就能跟吾互動。","Enable motion to interact."):t("移動游標讓她看向你，點一下她，或按下方按鈕。","Move to catch her eye. Tap her portrait or use the button."))+'</p>'+
      button("greet",t("向她打招呼","Say hello"))+'</div>'+
      '<div class="mg-base">'+button("motion",still?t("開啟動畫","Play motion"):t("減少動畫","Reduce motion"))+button("home",t("回到教學","Tutorial"))+'</div>';
    home.showModal();
    home.querySelector(".mg-gold").focus({preventScroll:true});
    const actor=home.querySelector(".mg-hero");
    let taps=0;
    actor.onclick=()=>{
      home.querySelector(".mg-quote").textContent=[
        t("嗯？汝喚吾嗎？","Hm? Did you call me?"),
        t("再靠近一些，吾就看不見畫布了。","Any closer and I won’t see the canvas."),
        lines[pose]
      ][taps++%3];
    };
    runStage(pose);
  }
  function runStage(pose) {
    const sky=lightStudio(home.querySelector("canvas"),pose===2,still);
    const actor=still ? ()=>{} : animateMinerva(home.querySelector(".mg-hero"),pose);
    stop=()=>{actor();sky();};
  }
  function chapterMenu() {
    const list=courses(t);
    const resume=store.get("studioLesson","");
    return '<div class="mg-lessons">'+list.map(([n,,title,rows])=>{
      const keep=rows.find(([id])=>id===resume);
      return button(keep?keep[0]:rows[0][0],n+"　"+title+(keep?" · "+t("繼續","Resume"):""));
    }).join("")+button("home",t("回到首頁","Back"))+"</div>";
  }
  function studio(win=false,menu=false) {
    clear();
    if (!state) save({});
    const resume = ["model","prompt","draw","waiting"].includes(state.step);
    const hero = win ? t("首作完成","First light") : t("月下畫室","Moonlit Atelier");
    const line = win ? t("看，汝筆下的世界已有了光。吾替汝把這一刻收進了畫廊。","Your world has found its light. Your work is in the gallery.") :
      t("吾是密涅瓦。今晚，汝想畫誰？不妨借窗外的月光，替她的髮梢描一圈銀邊。","I’m Minerva. Who shall we paint tonight? Let the moonlight trace a silver edge along her hair.");
    home.className = (still?"mg-still ":"")+(win?"mg-win":"");
    home.innerHTML = '<div class="mg-scene"><div class="mg-room"></div><canvas aria-hidden="true"></canvas><div class="mg-hero"></div><div class="mg-shade"></div></div>'+
      '<div class="mg-top"><span>✦　P A I N T D E C K</span>'+button("exit",t("關閉","Close")+"　×")+'</div>'+
      '<div class="mg-copy"><div class="mg-kicker">'+(win?"✦　FINALE":"Ⅰ　 /　 PROLOGUE")+'</div><h2 id="mg-title">'+hero+'</h2>'+
      (win?'<img class="mg-proof" alt="'+t("剛完成的作品","Your result")+'" src="'+galleryThumbUrl(state.image)+'">':'')+
      '<div class="mg-name">'+name()+'　<span>MINERVA</span></div><p>'+line+'</p><div class="mg-actions">'+
      (win?button("gallery",t("前往畫廊","Gallery")+"　→",true):
        button("start",(resume?t("繼續上次進度","Resume"):t("畫第一張圖","First painting"))+"　→",true))+
      button("tune",t("認識參數","Explore controls"))+'</div></div>'+
      '<div class="mg-base">'+button("motion",still?t("開啟動畫","Play motion"):t("減少動畫","Reduce motion"))+
      button("play",t("密涅瓦互動室","Meet Minerva"))+
      button("exit",win?t("回到畫室","Back to canvas"):t("跳過教學","Skip tutorial"))+'</div>';
    if(menu) {
      home.classList.add("mg-index");
      home.querySelector(".mg-copy").innerHTML='<div class="mg-kicker">ATELIER　 /　 LESSONS</div><h2 id="mg-title">'+t("畫室課表","Workshops")+"</h2>"+chapterMenu();
    } else {
      home.querySelector(".mg-actions").insertAdjacentHTML("beforeend",button("lessons",t("更多課程","Workshops")));
    }
    home.showModal();
    home.querySelector(".mg-gold,.mg-lessons button").focus({preventScroll:true});
    runStage(win?2:menu?1:0);
  }

  // Take measurements after dock reflow. Keep the real control clickable.
  function position() {
    if (card.hidden) return;
    const w = innerWidth, h = innerHeight, cw = card.offsetWidth, ch = card.offsetHeight;
    const r = visible(target) && target.getBoundingClientRect();
    let x = (w-cw)/2, y = h-ch-18;
    ring.hidden = !r || r.bottom<0 || r.top>h || r.right<0 || r.left>w;
    if (!ring.hidden) {
      Object.assign(ring.style,{left:r.left-5+"px",top:r.top-5+"px",width:r.width+10+"px",height:r.height+10+"px"});
      y = r.top+(r.height-ch)/2;
      if (w-r.right>cw+36) x = r.right+23;
      else if (r.left>cw+36) x = r.left-cw-23;
      else y = h-r.bottom>r.top ? r.bottom+18 : r.top-ch-18;
    }
    card.style.left = Math.max(8,Math.min(w-cw-8,x))+"px";
    card.style.top = Math.max(8,Math.min(h-ch-8,y))+"px";
  }
  const schedule = () => { if (!card.hidden) { cancelAnimationFrame(raf); raf = requestAnimationFrame(position); } };
  const observer = new ResizeObserver(schedule);
  observer.observe(card);
  window.addEventListener("resize",schedule);
  window.addEventListener("scroll",schedule,true);

  function teach(id) {
    const previous = ring.hidden ? null : ring.getBoundingClientRect();
    clear();
    const course=courseFor(id);
    activePage=course?.[1] || "gen";
    if (app.page!==activePage) app.showPage(activePage);
    const rows=course?.[3] || [];
    const index=rows.findIndex(row=>row[0]===id);
    if (course) store.set("studioLesson",id);
    const basic = ["model","prompt","draw"].includes(id);
    if (basic && !$(mode).classList.contains("on")) id = "mode";
    if (id==="prompt" && !visible($("#prompt"))) $("#promptTabPos").click();
    if (id==="draw" && !$("#prompt").value.trim()) id="prompt";
    if (basic) save({step:id==="mode"?"model":id});
    step = id;
    const next = (a,label) => button(a,label||t("下一步","Next"),true);
    const hasModel = !!$("#model").value;
    const pages = {
      mode:[mode,0,t("切換到文生圖","Text to image"),t("請先點亮「文生圖」，再跟吾繼續。","Select Text to Image, then continue."),next("model")],
      model:["#model",1,t("挑一支畫筆","Choose a model"),hasModel?
        t("底模決定整幅畫的風格。第一次可以沿用目前的選擇。","The model shapes the whole painting. The current selection is a good starting point."):
        t("先選一個可用的模型。清單空的話，請到安裝助手下載，回來再繼續。","Pick an available model. If the list is empty, get one in Setup and return."),
        (hasModel?"":'<a href="/setup#models" target="_blank">'+t("安裝助手","Setup")+'</a>')+next("checkModel",t("用這個模型","Use selection"))],
      prompt:["#prompt",2,t("讓她回眸","A glance back"),t("先寫人物和穿搭，再寫動作、取景與光線。試試「銀髮金眸的成年女子，白色比基尼，回眸微笑，半身，海邊月光勾亮髮梢」。","Describe her look and outfit, then the pose, framing and light. Try a silver-haired adult woman in a white bikini, smiling over her shoulder, waist up on a moonlit beach."),
        button("sample",t("填入人像範例","Use portrait"))+next("checkPrompt")],
      draw:["#genBtn",3,t("讓畫面成形","Bring it to life"),'<span class="mg-count"></span>'+t("確認尺寸和張數後，親手按下發光處的「生成」。這會用目前的設定實際出圖。","Check size and count, then press Generate. This runs a real job with your current settings."),button("one",t("改為只畫 1 張","Set count to 1"))],
      waiting:["#queueInfo",4,t("等待顏料乾透","Waiting for the ink"),t("作品正在佇列中。點亮框看進度，或先暫停教學，生成會繼續。","Open the highlighted queue for progress. Pausing the tour keeps your job running."),button("exit",t("稍後回來","Pause"))],
      retry:["#queueInfo",4,t("這次尚未完成","No result yet"),t("請打開任務面板查看紀錄，確認模型和設定後再試。","Check the queue for details, then review the model and settings."),next("model",t("重新檢查","Review"))],
      tune:['#page-gen [data-cap="sampler"]',1,t("步數與引導","Steps & guidance"),t("點開取樣面板。步數越多通常越慢，CFG 越高越貼近文字，過高容易失真。先沿用底模預設。","Open sampling. More steps take longer. Higher CFG follows text more closely but may distort details. Start at the model defaults."),next("seed")],
      seed:["#seed",2,t("留住構圖","Repeat a composition"),t("種子留空，每次都有新變化。按「上一張」沿用種子，其他條件不變，只改一個詞，比較兩張圖。","Leave Seed empty for variety. Reuse the last seed and change one word to compare results."),next("lora")],
      lora:['#page-gen [data-cap="lora"]',3,t("疊一層畫風","Layer a style"),t("點開 LoRA 卡匣，插入與底模相容的 LoRA。先試一張卡，慢慢調整權重。","Open LoRA and insert one compatible with your model. Try a single card and adjust its weight gradually."),next("exit",t("自由創作","Finish"))]
    };
    if (course) {
      const [,selector,heading,line]=rows[index];
      const go=rows[index+1]?.[0];
      pages[id]=[selector,index+1,heading,line,next(go||"graduate",go?undefined:t("完成","Finish"))];
    }
    let [sel,num,title,body,actions] = pages[id];
    const intended=$(sel);
    target = intended;
    if (course && !visible(target)) {
      if (id==="sort") {
        $("#galFiltToggle").click();
      } else if (id==="source" && visible($("#initFromGallery"))) {
        target=$("#initFromGallery");
      } else if (id==="identity" || id==="references") {
        target=$("#asNew");
        body=t("先打開角色卡，或點「新增」並選角色分類。","Open a character card or create a character first. ")+body;
      } else if (id==="strength") {
        target=visible($("#refBox"))?$("#refBox"):$("#model");
        body=t("這個組合目前沒有重繪滑桿。用文字改圖的模型可直接描述要改的地方，例如「保留五官和姿勢，將海邊換成花園」。","No strength slider is available here. With instruction-based editing, try “Keep the face and pose, replace the beach with a garden.”");
      } else if (id==="crop" || id==="light") {
        $("#promptTabPos").click();
      } else if (id==="mask" || id==="source") {
        target=$(rows[index-1][1]);
        body=t("先切換亮框中的模式。","Select the highlighted mode first. ")+body;
      }
    }
    if (!visible(target) && id==="seed") {
      const chip = $('#page-gen [data-cap="sampler"]');
      if (visible(chip) && chip.getAttribute("aria-expanded")!=="true") chip.click();
      if (!visible(target)) target = chip;
    }
    if (!visible(target) && id==="lora") target = $("#addLora");
    if (!visible(target) && id==="tune") target = $('[data-for="steps"]');
    if (!visible(target) && id==="model") target = $('#page-gen [data-cap="source"]');
    const extra = ["tune","seed","lora"].includes(id);
    card.className = ring.className = still?"mg-still":"";
    card.innerHTML = '<div class="mg-head"><div class="mg-face"></div><div><div class="mg-name">'+name()+' · '+(course?.[0]||(extra?"Ⅱ":"Ⅰ"))+'　0'+num+' / 0'+(course?rows.length:extra?3:4)+'</div><h3>'+title+'</h3></div>'+button("exit",t("暫停","Pause")+" ×")+'</div>'+
      '<p>'+body+'</p><div class="mg-actions">'+button(course?"lessons":"home",t("目錄","Menu"))+
      (index>0?button(rows[index-1][0],t("上一步","Back")):"")+
      (["prompt","draw","seed","lora"].includes(id)?button(({prompt:"model",draw:"prompt",seed:"tune",lora:"seed"})[id],t("上一步","Back")):"")+actions+'</div>';
    card.hidden = false;
    if (!still) stop=animateMinerva(card.querySelector(".mg-face"),1,true);
    card.scrollTop = 0;
    if (id==="prompt") {
      card.querySelector("p").dataset.lesson = body;
      syncSample();
    }
    if (id==="draw") syncCount();
    if (course || id==="seed" || id==="tune") coach(id);
    if (course && intended && target!==intended) {
      const token=epoch;
      const reveal=new ResizeObserver(()=>{
        if (token===epoch && visible(intended)) teach(id);
      });
      reveal.observe(intended);
      lessonEvents.signal.addEventListener("abort",()=>reveal.disconnect());
    }
    if (target) observer.observe(target);
    target?.scrollIntoView({block:"nearest",inline:"nearest",behavior:"instant"});
    position();
    if (!still && previous && !ring.hidden && ring.animate) {
      const dest = ring.getBoundingClientRect();
      const dx = previous.left-dest.left+(previous.width-dest.width)/2;
      const dy = previous.top-dest.top+(previous.height-dest.height)/2;
      ring.animate([
        {transform:"translate("+dx+"px,"+dy+"px)",opacity:.28},
        {transform:"translate(0,0)",opacity:1}
      ],{duration:420,easing:"cubic-bezier(.18,.76,.23,1)"});
    }
    schedule();
    if (id==="waiting") poll(epoch);
  }

  function coach(id) {
    lessonEvents=new AbortController();
    const signal=lessonEvents.signal;
    const note=document.createElement("div");
    note.className="mg-readout";
    const samples={
      crop:["upper body","full body, barefoot, standing on sand"],
      light:["moonlight","sunset"]
    };
    if(samples[id]){
      const [a,b]=samples[id];
      const field=$("#prompt");
      const demo=document.createElement("button");
      demo.type="button";
      const ours=[sample,dress].flatMap(v=>[v,v.replace(...samples.crop)]).flatMap(v=>[v,v.replace(...samples.light)]);
      let swapped=ours.includes(field.value) && field.value.includes(b);
      const show=()=>{demo.textContent=(swapped?b:a)+"  →  "+(swapped?a:b);};
      show();
      demo.addEventListener("click",()=>{
        // Only modify a known lesson sample, otherwise instruct in the card.
        const before=swapped?b:a, after=swapped?a:b;
        if(ours.includes(field.value) && field.value.includes(before)){
          field.value=field.value.replace(before,after);
          field.dispatchEvent(new Event("input",{bubbles:true}));
          note.firstChild.textContent=t("已套用，按一下可換回","Applied. Tap again to revert");
        } else {
          note.firstChild.textContent=t("只做對照，已保留你的提示詞","Preview only. Your prompt was preserved.");
        }
        swapped=!swapped; show();
      });
      note.append(document.createTextNode(t("點此對照，僅套用至教學範例","Compare · applies to guide samples only")),demo);
    } else {
      const read=()=>{
        const w=Number($("#width").value), h=Number($("#height").value);
        const labels={
          frame: w+" × "+h+"　"+(w===h?t("方形","Square"):w<h?t("直幅","Portrait"):t("橫幅","Landscape")),
          tune:t("步數 ","Steps ")+$("#steps").value+"　CFG "+$("#cfg").value,
          seed:t("目前種子　","Seed　")+($("#seed").value||t("隨機","Random")),
          strength:visible($("#denoise"))?t("重繪幅度　","Strength　")+$("#denoise").value:"",
          search:$("#galTotal").textContent,
          chars:$("#asTotal").textContent,
          findLora:$("#loraTotal").textContent,
          family:$("#loraFamily").selectedOptions[0]?.textContent,
          sort:$("#galSort").selectedOptions[0]?.textContent
        };
        const text=labels[id]||"";
        if(note.textContent!==text) note.textContent=text;
      };
      read();
      for (const event of ["input","change","click"]) document.addEventListener(event,read,{signal});
      const counter=$(({search:"#galTotal",chars:"#asTotal",findLora:"#loraTotal"})[id]||"#mg-none");
      if(counter){
        const counterObserver=new MutationObserver(read);
        counterObserver.observe(counter,{childList:true,subtree:true,characterData:true});
        signal.addEventListener("abort",()=>counterObserver.disconnect());
      }
    }
    card.querySelector(".mg-actions").before(note);
  }
  function syncSample() {
    const btn = card.querySelector('[data-act="sample"]');
    if (!btn) return;
    const text = $("#prompt").value;
    const example = text===sample || text===dress;
    btn.hidden = !vacant() && !example;
    btn.textContent = !example ? t("填入人像範例","Use portrait") :
      text===sample ? t("換成白洋裝","Try a dress") : t("換成比基尼","Try a bikini");
    const hint = card.querySelector("p");
    if (!example) hint.textContent = hint.dataset.lesson;
    else hint.textContent = t(
      "「looking back」讓她回眸，「upper body」把鏡頭拉到半身。試著只換衣服，看看提示詞裡哪幾個字變了。",
      "“looking back” sets the pose. “upper body” frames the shot. Switch outfits and notice which words change.");

  }
  async function poll(token) {
    try {
      const jobs = (await api("/api/jobs?limit=80")).jobs;
      if (token!==epoch) return;
      const job = jobs.find(j=>j.id===state.job);
      const image = job?.images?.find(i=>i.id && !i.deleted);
      if (image) { save({image:image.id}); studio(true); return; }
      if (!job || !["queued","pending","running","starting"].includes(job.status)) {
        save({step:"model"});
        teach("retry");
        return;
      }
    } catch {
      if (token!==epoch) return;
      card.querySelector("p").textContent = t("正在重新連線，請稍候…","Reconnecting…");
    }
    timer = setTimeout(()=>poll(token),2200);
  }
  function act(e) {
    const a = e.target.closest("[data-act]")?.dataset.act;
    if (!a) return;
    switch(a) {
      case "lessons": studio(false,true); break;
      case "graduate": store.set("studioLesson",""); studio(false,true); break;
      case "play": play(); break;
      case "pose0": case "pose1": case "pose2": play(Number(a.slice(-1))); break;
      case "greet": home.querySelector(".mg-hero").click(); break;
      case "start": teach(state.step || "model"); break;
      case "home": studio(); break;
      case "motion":
        still = !still;
        store.set("studioStill",still);
        if(home.classList.contains("mg-play")) play(Number(home.querySelector(".mg-gold").dataset.act.slice(-1)));
        else studio(home.classList.contains("mg-win"),home.classList.contains("mg-index"));
        break;
      case "exit": exit(); break;
      case "gallery": clear(); app.showPage("gallery"); break;
      case "checkModel": teach($("#model").value?"prompt":"model"); break;
      case "one": {
        const count = $("#count");
        count.value = "1";
        for (const type of ["input","change"]) count.dispatchEvent(new Event(type,{bubbles:true}));
        teach("draw");
        break;
      }
      case "sample": {
        const field = $("#prompt");
        // Switch only between untouched examples. Never replace a custom prompt.
        if (vacant() || field.value===sample || field.value===dress) {
          field.value = field.value===sample ? dress : sample;
          field.dispatchEvent(new Event("input",{bubbles:true}));
        }
        field.focus();
        break;
      }
      case "checkPrompt":
        if ($("#prompt").value.trim()) teach("draw");
        else {
          card.querySelector("p").textContent = t("先寫下想畫的內容，或填入人像範例。","Write a prompt or use the example first.");
          $("#prompt").focus();
        }
        break;
      default: teach(a);
    }
  }
  home.addEventListener("click",act);
  card.addEventListener("click",act);
  home.addEventListener("cancel",e=>{e.preventDefault();exit();});
  function syncCount() {
    const count = $("#count").value;
    const btn = card.querySelector('[data-act="one"]');
    if (btn) btn.hidden = count==="1";
    card.querySelector(".mg-count").textContent = $("#width").value+" × "+$("#height").value+"  ·  "+count+t(" 張。"," image(s). ");
  }
  for (const id of ["width","height","count"]) $("#"+id).addEventListener("change",()=>{ if (step==="draw") syncCount(); });
  $("#prompt").addEventListener("input",()=>{if(step==="prompt") syncSample();});
  document.addEventListener("paintdeck:submitted",e=>{
    if (step==="draw" && app.page==="gen" && $(mode).classList.contains("on")) {
      save({step:"waiting",job:e.detail});
      teach("waiting");
    }
  });
  window.addEventListener("keydown",e=>{
    if (home.open || (e.key==="Escape" && step && !$(".modal:not([hidden]), .cap-pop:not([hidden])"))) {
      e.stopPropagation();
      if (e.key==="Escape") { e.preventDefault(); exit(); }
    }
  },true);
  document.querySelectorAll("[data-guide-open]").forEach(b=>b.addEventListener("click",()=>{
    if (!$("#helpModal").hidden) closeModal("#helpModal");
    lastFocus = visible(b)?b:$("#helpBtn");
    studio();
  }));
  const pageObserver=new MutationObserver(()=>{if(step && activePage!==app.page) clear();});
  for (const page of document.querySelectorAll("main.page")) pageObserver.observe(page,{attributes:true,attributeFilter:["class"]});
  if (new URLSearchParams(location.search).get("minerva")==="1") play();
  if (!state && !location.hash && !location.search) {
    const startEpoch = epoch;
    const interacted = () => { touched = true; };
    let touched = false;
    const input = new AbortController();
    for (const k of ["pointerdown","keydown","wheel"]) window.addEventListener(k,interacted,{signal:input.signal,passive:true});
    setTimeout(async()=>{
      try {
        if (touched || state || startEpoch!==epoch) return;
        const { jobs } = await api("/api/jobs?limit=1");
        if (touched || state || startEpoch!==epoch) return;
        if (jobs.length) { save({}); return; }
        if (app.page==="gen" && !location.hash && vacant() && !$(".modal:not([hidden]), dialog[open]")) studio();
      } catch { /* Never interrupt startup when offline. */ }
      finally { input.abort(); }
    },1600);
  }
}
