// 第一次啟動精靈（也是「安裝與修復」）：檢查電腦 → 資料與 ComfyUI 位置 → 生圖模型 → 安裝。後端是 src-tauri\src\setup.rs
import { $, $$, api as baseApi, store, fmtBytes, debounce } from "./util.js";
import {setupViewer} from "./setup-showcase.js";
import {cardIds,gallery,restorePlan,setupPackTitle} from "./setup-studio.js";
import { setIc, appIcon } from "./deck.js";
import * as i18n from "./i18n.js";
import { mountNet } from "./net.js";
import { reuseDefaults, locationRequest, samePath, cleanPath, addScanDir, scanRequest } from "./setup-reuse.js";

// 介面語言：設定頁選過簡中／英文，精靈也照著翻（先翻原始畫面，之後長出來的字由 i18n.js 的監看器接手）
await i18n.init();
setupViewer();

const F = (id) => $("#" + id);
// 精靈的 API 要帶這個標頭（後端用來擋別的網站送來的請求）
const api = (path, opts = {}) => baseApi(path, { ...opts, headers: { ...(opts.headers || {}), "X-Anima-Setup": "1" } });
let scan = null, chk = null, page = 0, poll = null, finished = false, usable = false;
// failedRun：這次安裝有失敗或被停止（按鈕變「重試」）；scanHint：第一頁「下一步」按不了的原因
let failedRun = false, scanHint = "正在檢查這台電腦…";
// /setup#models：主畫面的「下載模型…」「去下載模型」。位置照目前的設定自動填好，檢查過就直接跳到「要下載哪些模型」
const modelRoute = () => location.hash==="#models/tela-standard" ? "tela" : location.hash.startsWith("#models/") ? location.hash.slice(8) : "";
let requestedPack = modelRoute();
window.addEventListener("hashchange",()=>{
  if(page===3 || !location.hash.startsWith("#models/"))return;
  requestedPack=modelRoute();anonymousSelection="";
  pick.packs=null;routeProblem="";review=false;
  pick.triton=false;pick.maintain=false;pick.standardTela=false;pick.conflicts="keep";
  if(page===2 && chk)go(2);
  else jumpModels=true;
});
let jumpModels = location.hash === "#models" || !!requestedPack;
// packs：勾選的功能包（Set，第三頁第一次打開時預設基本版）；gpu、amd_gfx：第二頁的 ComfyUI 版本、A 卡架構（gpu.rs，存在 comfy.json）
const pick = { data: null, dataNew: "", dataManual: "", comfy: null, comfyNew: "", comfyManual: "", packs: null, gpu: "auto", amd_gfx: "", python: "", external: false };
const inMain = location.pathname === "/setup"; // 正式畫面裡打開的「安裝與修復」

// ---------------------------------------------------------------- 外觀、視窗按鈕
const theme = store.get("theme", "auto");
if (theme !== "auto") document.documentElement.setAttribute("data-theme", theme);
$$("[data-ic]").forEach((e) => setIc(e, e.dataset.ic));
$$("[data-app]").forEach((e) => (e.outerHTML = appIcon(+e.dataset.app)));
F("backHome").hidden = !inMain;
// 介面語言（跟設定頁同一個設定；換了會重新整理）
F("wizLang").innerHTML = Object.entries(i18n.LANGS).map(([k, v]) => `<option value="${k}"${k === i18n.current() ? " selected" : ""}>${v}</option>`).join("");
F("wizLang").onchange = () => i18n.choose(F("wizLang").value);
const tauri = window.__TAURI__;
if (tauri?.window) {
  document.documentElement.classList.add("app");
  F("wctl").hidden = false;
  const win = tauri.window.getCurrentWindow();
  // 結束前先確認一次（容易不小心關掉）；安裝跑到一半的話多講一句
  const quit = () => {
    const msg = poll && !finished
      ? "安裝還沒跑完：現在結束，這次的安裝會中斷，之後要再打開精靈按「開始安裝」。確定要結束嗎？"
      : "確定要結束生圖站嗎？";
    if (confirm(msg)) tauri.core.invoke("quit_app");
  };
  // 關閉鍵和 Alt+F4 同一套：正式畫面裡打開的照設定頁（選了結束程式才結束），第一次的精靈一律結束
  const close = () => (inMain && store.get("closeAct", "ask") !== "quit" ? tauri.core.invoke("hide_window") : quit());
  F("wctl").addEventListener("click", (e) => {
    const b = e.target.closest("[data-win]");
    if (!b) return;
    if (b.dataset.win === "min") win.minimize();
    else if (b.dataset.win === "max") win.toggleMaximize();
    else close();
  });
  tauri.event.listen("anima-close", close);
}

let guided=true,review=false,autoPlaces=false,record=null,checking=false,runSeq=0;
let verifyOnly=false, routeProblem="", autoStart=true, manualRetry=false;
function route(value){
  guided=value;
  document.body.classList.toggle("simple",guided);
  F("easy").setAttribute("aria-pressed",String(value));
  F("expert").setAttribute("aria-pressed",String(!value));
  if(page===0)F("nextBtn").textContent="選擇功能";
}
F("easy").onclick=()=>route(true);
F("expert").onclick=()=>route(false);
F("toggleRoute").onclick=()=>{
  route(!guided);pick.lite=guided;review=false;renderModels();
  if(!guided)showScope();
  F("body").scrollTop=0;
};
route(guided);
function lamp(n){
  $$(".step").forEach((s,i)=>{
    s.classList.toggle("on",i===n);s.classList.toggle("done",i<n);
    if(i===n)s.setAttribute("aria-current","step");else s.removeAttribute("aria-current");
  });
}
// ---------------------------------------------------------------- 換頁
function go(n, resume=false) {
  if (n > 0 && n < 3 && !scan) n = 0; // 檢查電腦還沒成功：後面幾頁沒有資料可以顯示
  page = n;
  if(n!==2)review=false;
  if(n!==1) {checkSeq++;autoPlaces=false;jumpModels=false}
  if(n!==3){runSeq++;clearInterval(poll);poll=null}
  F("totalChoice").textContent="";
  F("continueSetup").hidden=n!==0||!record;
  $$("[data-page]").forEach((p) => (p.hidden = +p.dataset.page !== n));
  lamp(n===3?2:review?1:0);
  F("settingsBtn").hidden=n===0||n===3;
  F("prevBtn").hidden=n===0||n===3;
  F("prevBtn").textContent=n===2&&!review?"安裝位置":"上一步";
  F("background").hidden=true;
  if(n!==3)verifyOnly=false;
  F("cancelBtn").hidden = true;
  F("skipBtn").hidden = true;
  // 第一頁：電腦還沒檢查完（或檢查失敗）之前不能按「下一步」，不然第二頁是空白的
  F("nextBtn").disabled = n === 0 && !scan;
  F("nextBtn").textContent = n === 2 ? "開始安裝" : "下一步";
  F("navHint").textContent = n === 0 && !scan ? scanHint : "";
  F("body").scrollTop = 0;
  if(n===0)route(guided);
  if(n===1){
    F("body").classList.toggle("autoPlaces",autoPlaces);
    renderPlaces();
    if(autoPlaces)F("navHint").textContent="確認安裝位置中…";
  }else F("body").classList.remove("autoPlaces");
  if (n === 2) {
    renderModels();
    if(!guided)showScope();
    F("purposeTitle").focus({preventScroll:true});
  }
  if (n === 3) startRun(resume);
}
F("prevBtn").onclick = () => {
  if(page===2&&review){review=false;go(2);return}
  if(page===3&&(!chk||!pick.packs)){go(scan?1:0);return}
  if(page===3){backToChoices();return;}
  go(page-1);
};
F("nextBtn").onclick = () => {
  if (page === 0 && !scan) return;
  if(page===0){
    autoPlaces=!!pick.data&&pick.data!=="manual"&&pick.comfy!=="manual"&&!(pick.data==="new"&&(scan.data.length||scan.current));
    go(1);return;
  }
  if(page===2){
    if(blocked())return;
    if(!review){review=true;go(2);return}
    if(!pick.packs.size && !chk.comfy.ok && !confirm("只準備繪圖環境，不下載繪圖模型。確定繼續？"))return;
  }
  if(page===1&&(!placesReady()||checking))return;
  if (page === 2 && pick.data === "new" && (scan.current || scan.data.length) &&
      !confirm("你選擇建立空白圖庫，舊資料不會搬移或刪除。確定要全新開始，而不是沿用原資料嗎？")) return;
  if (page === 3) {
    if (!finished) return;
    if(verifyOnly || manualRetry){backToChoices();return;}
    if (failedRun) retryPlan(); // 有失敗或停止：用剛才的選擇再跑一次（已經下載的不會重抓）
    else finish();
    return;
  }
  go(page + 1);
};
F("skipBtn").onclick = () => { if (finished && usable) finish(); };

// ---------------------------------------------------------------- 1. 檢查電腦
const gb = (n) => n == null ? "—" : !n ? "0 MB" : n < 1e6 ? Math.ceil(n/1e3)+" KB" : n < 1e9 ? Math.round(n/1e6)+" MB" : `${(n / 1e9).toFixed(n >= 1e11 ? 1 : 2)} GB`;
// RX 6000 這一族（gfx1030～1036）裝的是 gfx103X 專用 PyTorch，不是多架構 ROCm 10（gpu.rs gfx103_family）
const rx6000 = (gfx) => !!gfx && String(gfx).split(",").every((g) => g.trim().startsWith("gfx103"));
const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);

// 檢查失敗：講白話原因和怎麼辦，給「重試」鈕（技術細節留給回報用）
function scanFailed(e) {
  scan = null;
  const m = String(e?.message || "");
  const why = /超過|timeout/i.test(m) ? "檢查花的時間太久，沒有等到結果（電腦的硬碟很多、或有硬碟睡著了，會拖很久）。"
    : /Failed to fetch|NetworkError|Load failed/i.test(m) ? "連不到生圖站自己的後台（它可能剛好關掉了）。"
    : "檢查這台電腦的時候出了問題。";
  scanHint = "檢查失敗了，按「重試」再檢查一次";
  F("sysScreen").innerHTML = `<span class="r zh">${why}</span>`;
  F("sysWarn").innerHTML = `<div class="warnbox">${esc(why)}<div class="sm">按「重試」再檢查一次。一直失敗的話，先把生圖站完全結束（系統列的圖示也要按「結束」）再重新打開。</div>
    <div class="muted sm">技術細節（回報問題時請一起截圖）：<span translate="no">${esc(m || "沒有回應")}</span></div>
    <div style="margin-top:6px"><button class="akey sm go" type="button" id="scanRetry">重試</button></div></div>`;
  F("scanRetry").onclick = () => start();
  if (page === 0) { F("nextBtn").disabled = true; F("navHint").textContent = scanHint; }
}

async function loadScan(wide=false) {
  scan = null;
  scanHint = "正在檢查這台電腦…";
  F("sysScreen").textContent = "正在檢查這台電腦…";
  F("sysWarn").innerHTML = "";
  if (page === 0) { F("nextBtn").disabled = true; F("navHint").textContent = scanHint; }
  try {
    scan = await api("/api/setup/scan"+(wide?"?scope=all":""), {timeout:wide?240000:70000});
  } catch (e) {
    return scanFailed(e);
  }
  if (!scan || !Array.isArray(scan.gpus)) return scanFailed(new Error("掃描結果是空的"));
  const lines = [];
  // N 卡驅動沒裝好（nvidia-smi 看不到、WMI 才找到的）：不當成可用的卡，另外講「驅動沒裝好」
  const nvNoDriver = scan.gpus.filter((g) => g.vendor === "nvidia" && g.driver_missing);
  const gpus = scan.gpus.filter((g) => !(g.vendor === "nvidia" && g.driver_missing));
  if (gpus.length) for (const g of gpus) lines.push(`GPU  <span class="a">${esc(g.name)}</span>  VRAM <span class="a">${g.vram_mb ? (g.vram_mb / 1024).toFixed(0) + " GB" : "?"}</span>${g.driver ? `  DRV <span class="${g.driver_old ? "r" : "a"}">${esc(g.driver)}</span>` : ""}${g.gfx ? `  ARCH <span class="a">${esc(g.gfx)}</span>` : ""}`);
  else if (!scan.detected) lines.push(`<span class="r">GPU  <span class="zh">偵測不到顯示卡</span></span>`);
  else if (nvNoDriver.length) lines.push(`<span class="r">GPU  <span class="a">${esc(nvNoDriver[0].name)}</span>  <span class="zh">NVIDIA 顯示卡的驅動沒有裝好</span></span>`);
  else lines.push(`<span class="r">GPU  <span class="zh">找不到顯示卡</span></span>`);
  if (scan.lite?.ram) lines.push(`RAM  <span class="${scan.lite.tiny_ram ? "r" : "a"}">${gb(scan.lite.ram)}</span>`);
  if (!isLinux()) lines.push(scan.vcredist.ok ? `VC++ <span class="a">${esc(scan.vcredist.version)}</span>`
    : `<span class="r">VC++ <span class="zh">${scan.vcredist.version ? `${esc(scan.vcredist.version)} 太舊` : "沒有裝"}，安裝時會一起裝</span></span>`);
  for (const d of scan.disks) lines.push(`DISK ${esc(d.drive)}  <span class="zh">可用</span> <span class="a">${gb(d.free)}</span> / ${gb(d.total)}`);
  lines.push(`<span class="zh">找到舊版生圖站資料</span> <span class="a">${scan.data.length}</span>  <span class="zh">找到 ComfyUI</span> <span class="a">${scan.comfy.length}</span>`);
  F("sysScreen").innerHTML = lines.join("<br>");
  const warn = [];
  // 該裝哪一版（gpu.rs auto_plan）：N 卡照舊；A 卡、Intel Arc 實驗性；什麼都不能用的一開始就講清楚
  const auto = scan.auto, why = auto.why;
  const usableGpu = gpus.filter((g) => g.vendor === "nvidia" || (g.vendor === "amd" && g.route !== "old") || (g.vendor === "intel" && g.arc));
  if (nvNoDriver.length) warn.push({ html: `偵測到 NVIDIA 顯示卡（<span translate="no">${esc(nvNoDriver[0].name)}</span>），但驅動沒有裝好：請先到 <a href="https://www.nvidia.com/Download/index.aspx" target="_blank" rel="noopener">NVIDIA 官網</a>（或 NVIDIA App）裝最新的驅動，裝完重開機，再重新開啟這個精靈。` });
  else if (why === "nvidia" && !gpus.some((g) => g.vendor === "nvidia")) warn.push("沒有偵測到 NVIDIA 顯示卡。ComfyUI 的免安裝版需要 NVIDIA 顯示卡（顯存 8GB 以上）才能正常畫圖。");
  else if (usableGpu.length && usableGpu.every((g) => g.vram_mb && g.vram_mb < 7800)) warn.push("顯示卡的顯存不到 8GB，畫圖可能會很慢或失敗。");
  if (why === "amd_portable") warn.push({ html: `偵測到 AMD 顯示卡（架構 <span translate="no">${esc(auto.gfx)}</span>）：A 卡目前是實驗性支援。安裝時會改下載 ComfyUI 官方的 AMD 版免安裝包（PyTorch＋ROCm 7.2.1），AI 改寫改用 llama.cpp 的 Vulkan 版。請先裝好最新的 AMD Adrenalin 驅動（<a href="https://www.amd.com/en/support/download/drivers.html" target="_blank" rel="noopener">AMD 官網</a>）。生圖站作者手上沒有 A 卡，這條路還沒實際測過，遇到問題請回報。` });
  if (why === "amd_rocm10") warn.push({ html: `偵測到 AMD 顯示卡（架構 <span translate="no">${esc(auto.gfx)}</span>）：A 卡目前是實驗性支援。官方 AMD 版免安裝包沒有附這張卡的程式，安裝時會先下載它，再用 pip 從 AMD 官方的套件庫把 PyTorch 換成支援這張卡的${rx6000(auto.gfx) ? " RX 6000 專用版（gfx103X）" : " ROCm 10 版"}（多下載約 ${gb(auto.rocm10_bytes)}）。AI 改寫用 llama.cpp 的 Vulkan 版。請先裝好最新的 AMD Adrenalin 驅動（<a href="https://www.amd.com/en/support/download/drivers.html" target="_blank" rel="noopener">AMD 官網</a>）。這條路只在 N 卡電腦上試裝過（PyTorch 裝得起來），還沒在 A 卡上實際畫過圖，遇到問題請回報。` });
  if (why === "amd_unknown") warn.push({ html: `偵測到 AMD 顯示卡，但認不出是哪一代（<span translate="no">${esc(auto.card)}</span>）：會先照 AMD 版免安裝包裝；知道型號的話，可以在下一頁的「A 卡架構」手動選。A 卡目前是實驗性支援，還沒實際測過。` });
  if (why === "intel_arc") warn.push({ html: `偵測到 Intel Arc 顯示卡：Intel 目前是實驗性支援。安裝時會改下載 ComfyUI 官方的 Intel 版免安裝包（PyTorch XPU，解壓縮後約 5.3GB），AI 改寫用 llama.cpp 的 Vulkan 版。請先裝好最新的 Intel 顯示卡驅動（<a href="https://www.intel.com/content/www/us/en/download/785597/intel-arc-graphics-windows.html" target="_blank" rel="noopener">Intel 官網</a>）。還沒實際測過，遇到問題請回報。` });
  if (["none", "amd_old", "intel_old"].includes(why)) {
    const names = scan.gpus.map((g) => g.name).join("、");
    const head = why === "amd_old" ? `${names} 太舊了，AMD 沒有給它用的 PyTorch（要 RX 5000 以後的獨顯，或 680M、780M 以後的內顯）。`
      : why === "intel_old" ? `${names} 是 Intel 的 UHD／Iris Xe 內顯，Intel 版 ComfyUI 不支援（要 Arc 獨顯，或 Core Ultra 的 Arc 內顯）。`
      : "這台電腦沒有可以畫圖的顯示卡。";
    const own = why === "amd_old" ? `<div>已經在用 ZLUDA 版或 DirectML 版 ComfyUI（例如秋葉的 A 卡整合包）畫圖的，下一頁選那份 ComfyUI 就好，生圖站認得它們，不會改成 CPU。</div>` : "";
    warn.unshift({ html: `<b>${esc(head)}</b>${own}<div>生圖站照樣可以裝：圖庫、提示詞、預設組都能用；生圖助手可以改用「雲端顯卡」（租別人的顯示卡，按小時計費，在生圖助手的「雲端設定…」）。這種情況精靈會裝 ComfyUI，但讓它用 CPU 跑（畫一張要好幾分鐘，只適合試試看），生圖模型預設不下載，免得白下載好幾十 GB。</div>` });
  }
  if (scan.detect_timeout) warn.unshift("偵測顯示卡等了很久都沒有回應（顯示卡驅動可能卡住了）。重新開機後再開精靈通常就會好；也可以先繼續，到下一頁自己選 ComfyUI 版本。");
  if (why === "failed") warn.unshift("偵測不到這台電腦有什麼顯示卡（精簡版 Windows 沒有 PowerShell，或 WMI 壞掉）。下一頁請在「ComfyUI 版本」自己選：NVIDIA 顯示卡選 NVIDIA；AMD 選 AMD（實驗性）；Intel Arc 選 Intel（實驗性）；沒有獨立顯示卡選「用 CPU 跑」。");
  const amd = gpus.filter((g) => g.vendor === "amd");
  if (auto.variant === "amd" && amd.some((g) => g.driver_missing)) warn.push("AMD 顯示卡的驅動好像還沒裝（Windows 顯示成「基本顯示卡」）：先到 AMD 官網裝最新的 Adrenalin 驅動，重開機再回來。");
  // AMD、Intel 版 ComfyUI 官方只寫 Windows 11：只提醒、不擋
  if (["amd", "intel"].includes(auto.variant) && scan.windows_build && scan.windows_build < 22000)
    warn.push(auto.variant === "amd" ? "這台是 Windows 10：AMD 版 ComfyUI 官方只寫 Windows 11，Windows 10 沒驗證過，可能會開不起來。"
      : "這台是 Windows 10：Intel 版 ComfyUI 官方只寫 Windows 11，Windows 10 沒驗證過，可能會開不起來。");
  // 驅動太舊：ComfyUI 0.38 的 PyTorch 是 CUDA 13，要 R580 以上。驅動要自己裝（要重開機、要選版本），這裡只提醒
  const oldDrv = scan.gpus.find((g) => g.driver_old);
  if (oldDrv) warn.push({ html: `顯示卡驅動 ${esc(oldDrv.driver)} 太舊：ComfyUI 需要 ${scan.driver_min} 版以上，不然會用不了顯示卡。請到 <a href="https://www.nvidia.com/Download/index.aspx" target="_blank" rel="noopener">NVIDIA 官網</a>（或 NVIDIA App）更新驅動，更新完重開機再回來。` });
  // 找舊安裝有時間上限（setup.rs FIND_BUDGET）：沒掃完的硬碟講一聲，不擋
  if (scan.unscanned?.length) warn.push(`有幾顆硬碟太慢，沒在時間內找完舊的安裝（${scan.unscanned.join("、")}）：硬碟在休眠、檔案很多、或是掛載成磁碟的網盤都會這樣。可以直接繼續；舊的圖庫或 ComfyUI 要是放在那裡，下一頁用「自己指定舊資料」「自己指定 ComfyUI 資料夾」選它的位置。`);
  if (!scan.vcredist.ok) warn.push("這台電腦缺少（或太舊）Visual C++ 執行階段，ComfyUI 少了它會開不起來。安裝時精靈會從微軟官網下載（約 18MB）幫你裝，到時候會跳出系統確認視窗，請按「是」。");
  F("sysWarn").innerHTML = warn.map((w) => `<div class="warnbox">${w.html ?? esc(w)}</div>`).join("");
  presetPicks();
  F("checkTitle").textContent="電腦與網路";
  F("quickSystem").textContent=[gpus[0]?.name||"未找到可用顯示卡",gpus[0]?.vram_mb?Math.round(gpus[0].vram_mb/1024)+" GB 顯示記憶體":"",scan.lite?.ram?Math.round(scan.lite.ram/2**30)+" GB 記憶體":"",scan.current||scan.data.length?"偵測到已有圖庫":""].filter(Boolean).join("　·　");
  if (page === 0) { F("nextBtn").disabled = false; F("navHint").textContent = ""; } // 檢查完了才能按「下一步」
}
// 不在一開頁就連線測速。需要排除問題時再檢測。
mountNet(F("netBox"), { autoTest:false });
F("settingsBtn").onclick=()=>{go(0);F("machine").open=true;};
F("findOld").onclick=async()=>{
  if(!confirm("搜尋各硬碟上常見位置與三層內的舊安裝？不讀取圖片，也不會移動檔案。"))return;
  go(0);F("checkTitle").textContent="正在搜尋舊安裝…";
  await loadScan(true);
  if(scan)go(1);
};

// 原設定優先；沒有設定且找到多份資料時，必須自己選，不以圖片數決定。
function presetPicks() {
  Object.assign(pick, reuseDefaults(scan));
  pick.dataNew = scan.fresh.data_root;
  pick.comfyNew = scan.fresh.comfy_dir;
  pick.gpu = scan.prefs?.gpu || "auto";
  pick.amd_gfx = scan.prefs?.amd_gfx || "";
  pick.python = scan.prefs?.python || "";
  pick.external = !!scan.prefs?.external;
  renderReuse();
}

function renderReuse() {
  const box = F("reuseNotice");
  const installed = scan.installations || [];
  box.hidden = !(scan.current || scan.data.length || installed.some(x => x.legacy));
  if (box.hidden) return;
  const message = scan.current ? "已找到原設定，優先沿用原本的資料與 ComfyUI；若路徑失效，請在下一頁指定正確位置。"
    : scan.data.length === 1 && scan.data[0].valid ? "找到一份既有資料，已優先選取。下一頁確認位置後就能接續使用。"
    : scan.data.length ? "找到多份或待修復的資料，下一頁請選你原本使用的那份；不會用圖片數量替你決定。"
    : "找到舊版安裝紀錄，但還沒找到圖庫；下一頁可用「自己指定舊資料」找回原位置。";
  box.innerHTML = `<b>接續使用 Anima／PaintDeck 的既有資料</b><p>${message}</p>
    <p class="muted sm">改名不需要搬動圖庫或重下載模型；資料資料夾仍可叫 anima_data。</p>
    <details><summary>程式位置與舊版安裝紀錄</summary>
      <p>目前程式位置：<span class="path" translate="no">${esc(scan.program_dir || "—")}</span></p>
      ${installed.map(x => `<p>${esc(x.name)}：<span class="path" translate="no">${esc(x.path)}</span>${x.exists ? "" : "（位置已不存在）"}</p>`).join("")}
      <p class="muted sm">程式位置和資料位置是分開的。請勿同時啟動新舊版；若兩版裝在相同位置，先確認路徑再處理舊的解除安裝項目，避免移除新版。MCP 請到設定頁重新複製。</p>
    </details>`;
}

// ---------------------------------------------------------------- 2. 位置
function opt(name, value, checked, html) {
  const id = `${name}-${Math.random().toString(36).slice(2, 8)}`;
  return `<label class="opt" for="${id}"><input type="radio" name="${name}" id="${id}" value="${esc(value)}"${checked ? " checked" : ""}><div>${html}</div></label>`;
}

function renderPlaces() {
  if (!scan) return;
  const known = new Set(scan.data.map((d) => d.path));
  let h = "";
  if (scan.current && !known.has(scan.current.data_root))
    h += opt("data", scan.current.data_root, pick.data === scan.current.data_root, `<b>目前使用中</b><div class="path">${esc(scan.current.data_root)}</div>`);
  for (const d of scan.data)
    h += opt("data", d.path, pick.data === d.path,
      `<b>沿用這份資料</b><div class="path">${esc(d.path)}</div><div class="muted sm">圖庫 ${d.images ?? "?"} 張・最後使用 ${esc(d.modified || "—")}${d.comfy ? "・已找到對應 ComfyUI" : ""}</div>${d.problem ? `<div class="st-err sm">${esc(d.problem)}</div>` : ""}`);
  h += opt("data", "manual", pick.data === "manual", `<b>自己指定舊資料</b><div class="muted sm">選包含 data 資料夾的那一層；若選到裡面的 data，也會辨識並沿用外層，不另建空白圖庫。</div><div class="pickrow"><input type="text" id="dataManual" value="${esc(pick.dataManual)}" aria-label="舊資料位置" spellcheck="false"><button class="akey sm" type="button" data-pick="dataManual">選資料夾…</button></div>`);
  h += opt("data", "new", pick.data === "new", `<b>全新開始</b><div class="muted sm">建立新的資料夾（圖庫是空的）</div><div class="pickrow"><input type="text" id="dataNew" value="${esc(pick.dataNew)}" aria-label="新資料夾位置" spellcheck="false"><button class="akey sm" type="button" data-pick="dataNew">選資料夾…</button></div>`);
  F("dataOpts").innerHTML = h;

  const knownC = new Set(scan.comfy.map((c) => c.path));
  h = "";
  if (scan.current && !knownC.has(scan.current.comfy_dir))
    h += opt("comfy", scan.current.comfy_dir, pick.comfy === scan.current.comfy_dir, `<b>目前使用中</b><div class="path">${esc(scan.current.comfy_dir)}</div>`);
  for (const c of scan.comfy)
    h += opt("comfy", c.path, pick.comfy === c.path, `<b>沿用這個 ComfyUI</b>${c.version ? `（${esc(c.version)}）` : ""}<div class="path">${esc(c.path)}</div>`);
  // 掃描只看每顆硬碟往下三層（加上幾個啟動器的固定位置）：沒被找到的，自己貼路徑
  h += opt("comfy", "manual", pick.comfy === "manual",
    `<b>自己指定 ComfyUI 資料夾</b><div class="muted sm">選整包的最外層就好：官方免安裝版、秋葉整合包、StabilityMatrix、Pinokio、SwarmUI、自己 git clone 的（venv）都認得；官方桌面版選它的資料夾（有 .venv 和 models 的那個）。可以在檔案總管的網址列複製路徑貼上。</div><div class="pickrow"><input type="text" id="comfyManual" value="${esc(pick.comfyManual)}" placeholder="例如 ${isLinux() ? "/home/你的名字/ComfyUI" : "D:\\ComfyUI"}" aria-label="ComfyUI 資料夾位置" spellcheck="false"><button class="akey sm" type="button" data-pick="comfyManual">選資料夾…</button></div>` +
    `<div class="pickrow"><input type="text" id="comfyPy" value="${esc(pick.python)}" placeholder="Python 位置：找不到它的 Python 時才填（conda、放在外面的 venv…的 python.exe）" aria-label="Python 位置" spellcheck="false"></div>` +
    `<span class="check sm"><input type="checkbox" id="comfyExt"${pick.external ? " checked" : ""}> 我自己開這份 ComfyUI（用它自己的啟動器；生圖站只連過去，不找它的 Python）</span>`);
  h += opt("comfy", "new", pick.comfy === "new",
    `<b>自動下載 ComfyUI ${esc(scan.comfy_download.version)}</b><span id="dlNote">${dlNote(chk?.variant ?? scan.variant, chk?.comfy.download_size ?? scan.comfy_download.size, chk?.gpu.legacy ?? scan.comfy_download.legacy)}</span><div class="pickrow"><input type="text" id="comfyNew" value="${esc(pick.comfyNew)}" aria-label="ComfyUI 要放的位置" spellcheck="false"><button class="akey sm" type="button" data-pick="comfyNew">選資料夾…</button></div>`);
  F("comfyOpts").innerHTML = h;
  renderGpuPick();

  $$("input[name=data]").forEach((r) => (r.onchange = () => {
    pick.data = r.value;
    const sib = scan.data.find((d) => d.path === r.value)?.comfy;
    if (sib) pick.comfy = sib;
    else if (r.value === "new" && !scan.comfy.length) pick.comfy = "new";
    renderPlaces();
  }));
  $$("input[name=comfy]").forEach((r) => (r.onchange = () => { pick.comfy = r.value; recheck(); }));
  F("dataNew").oninput = (e) => { pick.dataNew = e.target.value; pick.data = "new"; $("input[name=data][value=new]").checked = true; recheck(); };
  F("dataManual").oninput = (e) => { pick.dataManual = e.target.value; pick.data = "manual"; $("input[name=data][value=manual]").checked = true; recheck(); };
  F("comfyNew").oninput = (e) => { pick.comfyNew = e.target.value; recheck(); };
  F("comfyManual").oninput = (e) => { pick.comfyManual = e.target.value.trim().replace(/^"(.*)"$/, "$1"); recheck(); };
  F("comfyPy").oninput = (e) => { pick.python = e.target.value.trim().replace(/^"(.*)"$/, "$1"); manualPick(); recheck(); };
  F("comfyExt").onchange = (e) => { pick.external = e.target.checked; manualPick(); recheck(); };
  $$("[data-pick]").forEach((b) => (b.onclick = (e) => { e.preventDefault(); pickInto(b.dataset.pick); }));
  F("comfyManual").onfocus = () => { if (pick.comfy !== "manual") { manualPick(); recheck(); } };
  recheck();
}

// 動到「自己指定」裡面的欄位：順便選起「自己指定」
function manualPick() {
  if (pick.comfy === "manual") return;
  pick.comfy = "manual";
  F("comfyManual").closest("label").querySelector("input[type=radio]").checked = true;
}

// Linux 版（setup.rs scan 的 os）：沒有 VC++、沒有 Windows 免安裝版，ComfyUI 由精靈用可攜式 Python＋pip 組
const isLinux = () => scan?.os === "linux";

// 「自動下載」那一項的說明：照要下載的版本（legacy＝N 卡舊卡版）
function dlNote(variant, size, legacy) {
  if (isLinux() && variant !== "unknown") {
    const torch = variant === "nvidia" ? (legacy ? "CUDA 12.6 舊卡版" : "CUDA 版") : variant === "amd" ? "ROCm 版（實驗性）" : variant === "intel" ? "XPU 版（實驗性）" : "CPU 版";
    return `（約 ${gb(size)}：可攜式 Python 3.12＋ComfyUI 原始碼，再用 pip 裝 PyTorch ${torch}，裝好後約 6～8GB）`;
  }
  if (variant === "nvidia" && legacy) return `（${gb(size)}，官方 Windows 免安裝版的舊卡版（CUDA 12.6，給 GTX 10 系列以前），解壓縮後約 5GB）`;
  if (variant === "amd") return `（${gb(size)}，官方 Windows 免安裝版的 AMD 版，實驗性，解壓縮後約 6GB）`;
  if (variant === "intel") return `（${gb(size)}，官方 Windows 免安裝版的 Intel 版，實驗性，解壓縮後約 5.3GB）`;
  if (variant === "cpu") return `（${gb(size)}，官方 Windows 免安裝版，用 CPU 跑，解壓縮後約 5GB）`;
  if (variant === "unknown") return `（要先在上面選 ComfyUI 版本）`;
  return `（${gb(size)}，官方 Windows 免安裝版，解壓縮後約 5GB）`;
}

// ComfyUI 版本（gpu.rs）：自動照偵測；偵測失敗、偵測錯、或想用自己的 ComfyUI 時手動選。A 卡另外可以手動選架構
const AUTO_TEXT = { nvidia: "NVIDIA", amd: "AMD（實驗性）", intel: "Intel Arc（實驗性）", cpu: "沒有能用的顯示卡，用 CPU 跑" };
function renderGpuPick() {
  const a = scan.auto;
  const auto = a.variant === "unknown" ? "自動（偵測失敗，請改選下面其中一項）" : `自動（偵測到：${a.variant === "nvidia" && a.legacy ? "NVIDIA 舊卡" : AUTO_TEXT[a.variant]}）`;
  const opts = [["auto", auto], ["nvidia", "NVIDIA 顯示卡（RTX 20 系列以後、GTX 16 系列）"], ["nvidia_legacy", "NVIDIA 舊卡（GTX 10 系列以前）"], ["amd", "AMD 顯示卡（實驗性）"], ["intel", "Intel Arc 顯示卡（實驗性）"],
    ["cpu", "沒有能用的顯示卡：用 CPU 跑（非常慢）"], ["own", "用我自己已經能跑的 ComfyUI（不下載、不檢查版本）"]];
  F("gpuSel").innerHTML = opts.map(([v, t]) => `<option value="${v}"${v === pick.gpu ? " selected" : ""}>${esc(t)}</option>`).join("");
  const detected = scan.gpus.find((g) => g.vendor === "amd" && g.gfx)?.gfx;
  F("gfxSel").innerHTML = `<option value="">${detected ? `照偵測（${esc(detected)}）` : "照偵測"}</option>`
    // 型號說明先查字典再接架構代號（整串「…系列（gfx1201）」字典查不到）
    + scan.amd_choices.map((c) => `<option value="${esc(c.gfx)}"${c.gfx === pick.amd_gfx ? " selected" : ""}>${esc(i18n.tr(c.label))}${i18n.current() === "en" ? ` (${esc(c.gfx)})` : `（${esc(c.gfx)}）`}</option>`).join("");
  F("gpuSel").onchange = () => { pick.gpu = F("gpuSel").value; recheck(); };
  F("gfxSel").onchange = () => { pick.amd_gfx = F("gfxSel").value; recheck(); };
}

// 第二頁「ComfyUI 版本」底下的說明（照檢查結果 chk.gpu）
function gpuNote(c) {
  const g = c.gpu;
  F("gfxRow").hidden = !(g.variant === "amd" && !g.own);
  if (g.own) return `<div class="muted sm">不會下載 ComfyUI，也不檢查它的 PyTorch 跟顯示卡合不合；上面要選「沿用」或「自己指定」你的 ComfyUI。</div>`;
  if (g.variant === "unknown") return `<div class="st-err sm">偵測不到顯示卡：請選一個 ComfyUI 版本，不然沒辦法自動下載 ComfyUI。</div>`;
  if (g.variant === "cpu") return `<div class="muted sm">用 CPU 畫圖非常慢（一張圖要好幾分鐘），只適合試試看；生圖助手可以改用「雲端顯卡」。</div>`;
  if (g.variant === "nvidia" && g.legacy) return `<div class="muted sm">比較舊的 N 卡（GTX 10 系列以前）：新版 PyTorch 不支援，會改下載官方給舊卡的版本（CUDA 12.6）。驅動要 ${esc(scan.driver_min_legacy || "")} 版以上；顯存小的卡畫 Qwen、MOSS 會很慢或不夠。</div>`;
  if (g.variant === "amd" && g.rocm10.length) return `<div class="muted sm">這張卡（<span translate="no">${esc(g.rocm10.join("、"))}</span>）官方 AMD 版沒有附：裝完 ComfyUI 會再用 pip 換成 AMD 官方的${rx6000(g.rocm10.join(",")) ? " RX 6000 專用版（gfx103X）" : " ROCm 10 版"} PyTorch，多下載約 ${gb(g.rocm10_bytes)}。</div>`;
  if (g.variant === "amd" && !g.gfx) return `<div class="muted sm">認不出這張 A 卡的架構，先照官方 AMD 版裝；知道型號的話，在右邊選架構。</div>`;
  return "";
}

// 「選資料夾…」：後端跳出 Windows 的選資料夾視窗（setup.rs pick_folder）。
// 新建的兩個（資料、下載 ComfyUI）選的是「放在哪裡」，名字自動接上；選到的本來就叫這個名字就不接
const PICK = {
  dataManual: { title: "選原本的生圖站資料資料夾", leaf: "", radio: ["data", "manual"] },
  dataNew: { title: "選資料要放在哪裡", leaf: "anima_data", radio: ["data", "new"] },
  comfyNew: { title: "選 ComfyUI 要下載到哪裡", leaf: "ComfyUI_windows_portable", radio: ["comfy", "new"] },
  comfyManual: { title: "選 ComfyUI 的資料夾", leaf: "", radio: ["comfy", "manual"] },
};
async function pickInto(id) {
  const c = PICK[id], box = F(id);
  let r;
  try { r = await api("/api/setup/pick_folder", { json: { title: i18n.tr(c.title), start: box.value }, timeout: 0 }); }
  catch (e) { F("navHint").textContent = e.message; return; }
  if (!r.path) return; // 按了取消
  let v = r.path.replace(/[\\/]+$/, "") || r.path;
  if (c.leaf && v.split(/[\\/]/).pop().toLowerCase() !== c.leaf.toLowerCase()) v += "\\" + c.leaf;
  box.value = v;
  box.dispatchEvent(new Event("input")); // 照打字一樣：記下來、重新檢查
  const radio = $(`input[name=${c.radio[0]}][value="${c.radio[1]}"]`);
  if (radio && !radio.checked) { radio.checked = true; radio.dispatchEvent(new Event("change")); }
}

const chosen = () => ({
  ...locationRequest(pick),
  gpu: pick.gpu,
  amd_gfx: pick.amd_gfx,
  // 沿用目前 ComfyUI 時保留自訂 Python／自行啟動設定。
  python: pick.comfy === "manual" || samePath(locationRequest(pick).comfy_dir, scan?.current?.comfy_dir) ? pick.python : "",
  external: pick.comfy === "manual" || samePath(locationRequest(pick).comfy_dir, scan?.current?.comfy_dir) ? pick.external : false,
});

// 只收最後一次檢查的結果：改了位置以後，晚回的舊檢查不能蓋掉新的（不然會拿舊位置的結果放行「下一步」）
let checkSeq = 0;
function recheck() {
  const seq = ++checkSeq;
  chk = null;
  F("nextBtn").disabled = true;
  F("checkOut").innerHTML = `<div class="muted sm">檢查中…</div>`;
  checkPlaces(seq, chosen());
}
const checkPlaces = debounce(async (seq, request) => {
  if(seq!==checkSeq)return;
  F("nextBtn").disabled = true;
  F("checkOut").innerHTML = `<div class="muted sm">檢查中…</div>`;
  let r;
  try {
    r = await api("/api/setup/check", { json: request });
  } catch (e) {
    if (seq !== checkSeq) return;
    F("body").classList.remove("autoPlaces");
    chk = null;
    F("checkOut").innerHTML = `<div class="warnbox">${esc(e.message)}</div>`;
    return;
  }
  if (seq !== checkSeq) return;
  chk = r;
  pick.conflicts="keep";pick.standardTela=false;
  F("body").classList.remove("autoPlaces");
  renderCheck();
  F("nextBtn").disabled = !placesReady();
  if (jumpModels || autoPlaces) {
    autoPlaces=false;
    jumpModels = false;
    if (placesReady()) go(2); // 位置有問題就停在這一頁，讓使用者看原因
  }
}, 250);

function placesReady() {
  if (!chk) return false;
  let why = "";
  if (!pick.data) why = "請先選擇要沿用哪份資料，或明確選擇全新開始";
  else if (chk.data.selection_problem) why = chk.data.selection_problem;
  else if (pick.data !== "new" && !chk.data.valid) why = chk.data.problem || "找不到可沿用的圖庫，請重新指定資料位置";
  else if (pick.comfy !== "new" && !chk.comfy.ok) why = "選的 ComfyUI 資料夾不能用，請換一個或選「自動下載」";
  else if (pick.comfy === "new" && !chk.comfy.ok && chk.comfy.exists) why = "要下載 ComfyUI 的位置已經有別的東西了，請換一個空的位置";
  else if (!chk.comfy.ok && chk.gpu.own) why = "選了「用我自己已經能跑的 ComfyUI」：請選你的 ComfyUI 資料夾，不要選「自動下載」";
  else if (!chk.comfy.ok && chk.variant === "unknown") why = "偵測不到顯示卡：請先選 ComfyUI 版本";
  F("navHint").textContent = why;
  return !why;
}

// 說明另外包一層：英文介面查字典時「●」不會黏在句子前面（「● 會下載約 1.2GB」整句查不到）
const yes = (b, okText = "已經有了", noText = "會自動安裝") => (b ? `<span class="st-ok">✓ <span>${okText}</span></span>` : `<span class="st-no">● <span>${noText}</span></span>`);

// 自己指定的是整包的最外層（StabilityMatrix、Pinokio、SwarmUI…），ComfyUI 在裡面：給一個按鈕換過去（不自動換：打字打到一半也會檢查）
const inner = () => pick.comfy === "manual" && chk.comfy.inner
  ? `<div><button class="akey sm" type="button" id="useInner">改用裡面的 ComfyUI</button> <span class="path">${esc(chk.comfy.inner)}</span></div>` : "";

// 選的 ComfyUI 是哪一種（gpu.rs comfy_backend）、跟這台的顯示卡合不合：NVIDIA 版裝在只有 A 卡的電腦、AMD 版裝在 N 卡電腦…。
// ZLUDA、DirectML（老手的 A 卡 ComfyUI）認得，照樣可以用；選了「用我自己的 ComfyUI」就不檢查
function torchNote(c) {
  const b = c.comfy.backend;
  if (b === "zluda") return `<div class="muted sm">ZLUDA 版（A 卡）：${c.comfy.zluda_exe ? "生圖站會照它的 bat 用 zluda.exe 開" : "要用它自己的啟動器開（例如绘世启动器），生圖站只連過去"}</div>`;
  if (b === "directml") return `<div class="muted sm">DirectML 版：生圖站開 ComfyUI 時會自動加 --directml（DirectML 很慢，ComfyUI 也已經不太維護它）</div>`;
  if (c.gpu.own) return "";
  if (b === "cuda" && c.variant === "amd") return `<div class="st-err sm">這份 ComfyUI 的 PyTorch 是 NVIDIA 版，A 卡用不了：建議改選「自動下載」裝 AMD 版（實驗性）</div>`;
  if (b === "cuda" && c.variant === "intel") return `<div class="st-err sm">這份 ComfyUI 的 PyTorch 是 NVIDIA 版，Intel 顯示卡用不了：建議改選「自動下載」裝 Intel 版（實驗性）</div>`;
  if (b === "rocm" && scan?.gpus.some((g) => g.vendor === "nvidia")) return `<div class="st-err sm">這份 ComfyUI 是 AMD 版（ROCm），NVIDIA 顯示卡用不了</div>`;
  if (b === "xpu" && scan?.gpus.some((g) => g.vendor === "nvidia")) return `<div class="st-err sm">這份 ComfyUI 是 Intel 版（XPU），NVIDIA 顯示卡用不了</div>`;
  if (c.rocm10.need) return `<div class="sm"><span class="st-no">● <span>會換成支援這張卡的 PyTorch（ROCm 10，約 ${gb(c.rocm10.bytes)}）</span></span></div>`;
  if (c.comfy.legacy_conflict) return `<div class="st-err sm">這張是比較舊的 N 卡（GTX 10 系列以前），這份 ComfyUI 的 PyTorch（CUDA 13）不支援它：建議改選「自動下載」裝舊卡版</div>`;
  return "";
}

// 沿用的 ComfyUI 比生圖站測過的版本舊：內建功能可能缺節點
// 可升級的官方免安裝版：只有使用者勾選維護時才在精靈升級。
const oldNote = (c) => c.comfy.upgrade_to
  ? `<div class="muted sm">勾選「維護繪圖環境」可把 ComfyUI 從 ${esc(c.comfy.version)} 升級到 ${esc(c.comfy.upgrade_to)}（包含 MiniMax H3 圖片支援；模型、圖片、外掛不動，換掉的檔會備份）</div>`
  : c.comfy.old
  ? `<div class="st-err sm">這份 ComfyUI 是 ${esc(c.comfy.version)} 版，比生圖站測過的 ${esc(c.comfy.min_version)} 舊，有些內建功能會缺節點：建議改選「自動下載」，或先把它更新到新版</div>` : "";

// 還沒有 ComfyUI、要下載的那一列
function comfyDownload(c) {
  if (c.gpu.own) return `<span class="st-err">✗ <span>選了「用我自己的 ComfyUI」：請在上面選你的 ComfyUI 資料夾</span></span>`;
  if (c.variant === "unknown") return `<span class="st-err">✗ <span>不知道該下載哪一版：請在上面選 ComfyUI 版本</span></span>`;
  const size = gb(c.comfy.download_size);
  const what = c.variant === "amd" ? `會下載 AMD 版 ${size}` : c.variant === "intel" ? `會下載 Intel 版 ${size}` : `會下載 ${size}`;
  const extra = c.rocm10.need ? `<div class="sm"><span class="st-no">● <span>裝完再換成支援這張卡的 PyTorch（ROCm 10，約 ${gb(c.rocm10.bytes)}）</span></span></div>` : "";
  return `<span class="st-no">● <span>${what}</span></span>${extra}`;
}

function renderCheck() {
  const c = chk;
  const vulkan = c.variant !== "nvidia"; // N 卡以外的 llama.cpp 是 Vulkan 版
  F("gpuNote").innerHTML = gpuNote(c);
  if (F("dlNote")) F("dlNote").innerHTML = dlNote(c.variant, c.comfy.download_size, c.gpu.legacy);
  const rows = [
    ["資料資料夾", `<div class="path" translate="no">${esc(c.data.path)}</div>` + (c.data.selection_problem ? `<span class="st-err">${esc(c.data.selection_problem)}</span>` : c.data.valid ? `<span class="st-ok">✓ 沿用</span>・圖庫 ${c.data.images ?? 0} 張` : `<span class="st-no">● 會新建</span>`) +
      (!samePath(c.data.path, chosen().data_root) ? `<div class="muted sm">已辨識內層 data，實際使用上方的外層資料夾。</div>` : "") +
      (pick.data === "new" && c.data.valid ? `<button class="akey sm" type="button" id="reuseSelected">改為沿用這份資料</button>` : "")],
    ["ComfyUI", c.comfy.ok ? `<span class="st-ok">✓ ${esc(c.comfy.version || "可以用")}</span>${c.comfy.portable === false ? `<div class="muted sm">整合包或自己安裝的 ComfyUI（用它自己的 Python 開）</div>` : ""}${c.comfy.external ? `<div class="muted sm">你自己開這份 ComfyUI，生圖站只連過去</div>` : ""}${oldNote(c)}${torchNote(c)}`
      : c.comfy.exists ? `<span class="st-err">✗ 這個資料夾不能用</span><div class="muted sm">${esc(c.comfy.problem || "")}</div>${inner()}`
      : comfyDownload(c)],
    ["AI 改寫節點", yes(c.node,"已在","選用本機助手時確認")],
    ["llama.cpp（AI 改寫用）", yes(c.llama, "已經有了", vulkan ? "勾「AI 改寫」會下載 Vulkan 版，約 40MB" : "勾「AI 改寫」會下載約 0.8GB")],
    ["圖片轉標籤", yes(c.tagger,"檔案已在","只有選擇 WD 反推才會下載")],
    isLinux() ? null : ["Visual C++ 執行階段", yes(c.vcredist, "已經有了", "會下載約 18MB 並安裝（會跳出系統確認視窗）")],
    ["影音工作台工具（Node.js、ffmpeg）", yes(c.studio_tools, "已經有了", "勾「影音工作台」會下載約 150MB")],
    ["ComfyUI 工作流程", yes(!c.workflows_missing, "已經有了", `建立或維護環境時補 ${c.workflows_missing} 個`)],
    c.loras_bundled ? ["程式附帶的畫風 LoRA", yes(!c.loras_missing, "已經有了", `建立或維護環境時補 ${c.loras_missing} 個`)] : null,
    ["Civitai API key", c.data.has_key ? `<span class="st-ok">✓ 已填</span>` : `<span class="muted">沒填（常用 LoRA 有些要它）</span>`],
    ["硬碟可用空間", `資料 ${gb(c.data.free)}・ComfyUI ${gb(c.comfy.free)}`],
  ];
  F("checkOut").innerHTML = `<table class="tbl">${rows.filter(Boolean).map(([a, b]) => `<tr><td>${a}</td><td>${b}</td></tr>`).join("")}</table>`;
  const reuse = F("reuseSelected");
  if (reuse) reuse.onclick = () => { pick.data = "manual"; pick.dataManual = c.data.path; renderPlaces(); };
  const use = F("useInner");
  if (use) use.onclick = () => { pick.comfyManual = F("comfyManual").value = c.comfy.inner; recheck(); };
}

// ---------------------------------------------------------------- 3. 模型（功能包打勾自選；每一包的內容在 setup.rs 的 PACKS）
// 已經齊全的包固定打勾、不能取消（取消也不會刪檔）。勾了要「先有」別包的，那包跟著勾；取消一包，靠它的也跟著取消
const packDone = (p) => p.id !== "moss_cut" && !p.missing.missing && p.tool && !p.nodes?.length;
const wanted = (p) => pick.packs.has(p.id);


// Only the server owns model paths. The wizard persists one whitelisted recipe ID.
function miniRecipes(check) {
  return check.packs.find(p => p.id==="mmimage")?.recipes || [];
}
function planPacks(check) {
  return check.packs.concat(miniRecipes(check));
}
function isMini(id) {
  return ["lite_h3image","mmimage","mmimage_hq"].includes(id) || id.startsWith("mmr_");
}
function chooseMini(picked, id) {
  for (const k of picked) if (isMini(k)) picked.delete(k);
  if (id==="mmimage_hq") picked.add("mmimage");
  if (id) picked.add(id);
}
function miniPanel(check, picked, lite, reviewing) {
  const root=F("miniPanel"), recipes=miniRecipes(check);
  if (!root) return;
  root.hidden=lite || reviewing || !recipes.length;
  if (root.hidden) return;
  const basic=check.packs.find(p=>p.id==="mmimage"), hq=check.packs.find(p=>p.id==="mmimage_hq");
  const current=recipes.find(r=>picked.has(r.id));
  const active=!!current || [...picked].some(isMini);
  const mode=!active?"":picked.has("mmimage_hq")?"offline":picked.has("lite_h3image")?"lite":"custom";
  const route=current || recipes[0], opt=route.recipe;
  const select=(id, choices, value)=>'<select id="'+id+'">'+choices.map(([key,text])=>'<option value="'+esc(key)+'"'+(key===value?' selected':'')+'>'+esc(text)+'</option>').join("")+'</select>';
  const options=[["","不安裝"],["custom","依配方補件"],["offline","完整離線套組"]];
  if(mode==="lite") options.push(["lite","沿用輕鬆模式選擇"]);
  const cost=ids=>{
    const all=new Set([...picked].filter(k=>!isMini(k)));
    const sum=set=>selectedPacks(check,set).reduce((n,x)=>n+x.missing.bytes,0);
    return sum(new Set([...all,...ids]))-sum(all);
  };
  const full=cost([basic.id,hq.id]), extra=cost(mode==="offline"?[basic.id,hq.id]:[route.id]);
  const choices=(k)=>[...new Set(recipes.map(r=>r.recipe[k]))].map(v=>[v,v.toUpperCase()]);
  const files=mode==="offline"?[basic,hq]:[route];
  const parts=files.flatMap(p=>p.missing.parts||[]);
  const saved=full-extra;
  root.innerHTML=`<div class="miniHead"><b>MiniMax H3 Image · 圖片生成</b><label>安裝方式 ${select("miniMode",options,mode)}</label></div>
    ${mode==="custom"?`<div class="miniChoices">
      <label>主模型 ${select("miniModel",choices("model"),opt.model)}</label>
      <label>文字編碼器 ${select("miniEncoder",choices("encoder"),opt.encoder)}</label>
      <label class="opt"><input type="checkbox" id="miniPe" ${opt.pe?"checked":""}>27B 提示詞擴寫器</label></div>`:""}
    <div class="sm" aria-live="polite">${active?`<b>${extra?"再下載 "+gb(extra):"不需額外下載"}</b>${saved>0?" · 比整套少 "+gb(saved):""}。`:"只裝會用到的精度，之後可以再補。"}
    </div><div class="muted sm">${mode==="offline"?"含各精度主模型、兩種編碼器與擴寫器。":mode==="custom"?"W4A8 與 NVFP4 較省空間。高精度需要更多記憶體。":""}</div>
    ${active&&parts.length?`<details class="sm"><summary>查看所需檔案（共用檔只計一次）</summary>${parts.map(([name,n])=>'<div translate="no">'+esc(name)+' · '+gb(n)+'</div>').join("")}</details>`:""}`;
  root.onchange=e=>{
    const mode=F("miniMode").value;
    const selected=e.target.id==="miniMode"?route:recipes.find(r=>r.recipe.model===F("miniModel").value&&r.recipe.encoder===F("miniEncoder").value&&r.recipe.pe===F("miniPe").checked);
    chooseMini(picked,mode==="offline"?hq.id:mode==="lite"?"lite_h3image":mode?selected.id:"");
    renderModels();
    F(e.target.id)?.focus({preventScroll:true});
  };
}

function packLine(p) {
  // 模型檔齊了不代表能畫：ComfyUI 的程式沒有 MOSS 支援時（setup.rs moss_support），卡片上直接講（2026-10-30 有人因此一直重下模型）
  if(p.reuse && !p.missing.bytes)return '<span class="sm">已有替代底模，可選擇另裝標準版。</span>';
  if (p.id==="moss_cut" && !p.missing.missing) return '<span class="sm">去背權重已在，仍可勾選檢查或補裝受管 Python 的 onnxruntime。</span>';
  if (p.id==="h3_hq" && !p.missing.missing) return '<span class="sm">放大權重已在，請到環境健檢確認二次取樣節點。</span>';
  const moss = ["moss","moss_v4"].includes(p.id) && chk.comfy.moss_problem ? `<div class="st-err sm">⚠ ${esc(chk.comfy.moss_problem)}</div>` : "";
  if (p.nodes?.length&&!p.missing.bytes)return "還需節點："+esc(p.nodes.join("、"));
  if (packDone(p)) return moss ? `<span class="st-ok">✓ 模型檔已經有了</span>${moss}` : `<span class="st-ok">✓ 檔案已在</span>`;
  return packMissing(p) + moss;
}

const usesLlama = p => ["pe","pe_35b","joy"].includes(p.id);
function engineRepairs(packs) {
  return packs.filter(p => usesLlama(p) && !p.tool && p.files > 0 && p.missing.missing === 0 && p.missing.tool_bytes > 0);
}

function packMissing(p) {
  const m = p.missing;
  const shared = usesLlama(p) && m.tool_bytes > 0;
  const bytes = Math.max(0, m.bytes - (shared ? m.tool_bytes : 0));
  let s = m.missing ? `缺 ${m.missing} 個模型檔，約 ${gb(bytes)}` : shared ? "✓ 模型檔已齊" : `工具尚需約 ${gb(bytes)}`;
  if (shared) s += `<br>${m.missing ? "另需" : "只需"}補裝或更新共用 llama.cpp（安裝約 ${gb(m.tool_bytes)}，多包合計一次）`;
  // Civitai 那段另外包一層：英文介面一段一段查字典比較準
  if (m.civitai) s += `<span>${(chk.data.has_key || F("wizCivitaiKey").value.trim()) ? `（其中 ${m.civitai} 個來自 Civitai）` : `（其中 ${m.civitai} 個來自 Civitai，部分需登入）`}</span>`;
  return s;
}

// 路由、兩種選單與確認頁共用同一份清單。自動加的相依會跟著主項移除。
const autoRequirements=new Set();
const variants=[["lite_anima","anima"],["lite_krea","krea2"],["lite_h3","h3"],["lite_moss9","moss"]];
function reconcile(){
  const selected=pick.packs, defs=planPacks(chk);
  const needed=new Set(defs.filter(p=>selected.has(p.id)&&p.requires).map(p=>p.requires));
  for(const req of autoRequirements)if(!needed.has(req)){selected.delete(req);autoRequirements.delete(req);}
  for(const req of needed)if(!selected.has(req)){selected.add(req);autoRequirements.add(req);}
}
function togglePack(id, on) {
  const selected=pick.packs;
  autoRequirements.delete(id);
  if(on){
    const group=variants.find(g=>g.includes(id));
    if(group)for(const key of group)selected.delete(key);
    if(id==="lite_qwen"){selected.delete("qwen");selected.delete("qwen_pose");}
    if(["qwen","qwen_pose"].includes(id))selected.delete("lite_qwen");
    if(["lite_moss4","lite_moss9"].includes(id)){
      pick.small=id==="lite_moss4";selected.delete(pick.small?"lite_moss9":"lite_moss4");
    }
    if(isMini(id))chooseMini(selected,id);
    else selected.add(id);
  }else{
    selected.delete(id);
    for(const p of planPacks(chk))if(p.requires===id)selected.delete(p.id);
  }
  routeProblem="";
  reconcile();
  renderModels();
}

function changeEnvironment(){
  const prefs=scan?.prefs||{}, q=chosen();
  return q.gpu!==(prefs.gpu||"auto")||q.amd_gfx!==(prefs.amd_gfx||"")||q.python!==(prefs.python||"")||q.external!==!!prefs.external;
}
function existingStation(){
  return chk.comfy.ok && samePath(chk.comfy.path,scan?.current?.comfy_dir)&&samePath(chk.data.path,scan?.current?.data_root);
}
function conflictConsent(){
  const local=chk.components?.filter(x=>x.action==="local")||[];
  if(!pick.maintain||!local.length||pick.conflicts==="keep")return {};
  if(pick.conflicts==="copy")return {conflicts:"copy"};
  return pick.conflicts==="update"?{conflicts:"update",approved:Object.fromEntries(local.map(x=>[x.id,x.digest]))}:{};
}
// Only the optional Civitai packs need this choice. Keep every other pack intact.
let anonymousSelection="";
function civSelection() {
  return chk.packs.filter(p=>pick.packs.has(p.id)&&p.missing?.civitai)
    .map(p=>p.id+":"+p.missing.civitai).sort().join("|");
}
function civKey() {return !!(chk.data.has_key || F("wizCivitaiKey").value.trim());}
function setupOptions(plan){
  const t=chk.packs.find(p=>p.id==="tela");
  const want=pick.packs.has("tela");
  const box=F("selectionOptions");
  const a=t?.alternative;
  const tags=[];
  if(plan.civ){
    const hasKey=civKey(), group=civSelection();
    if(group!==anonymousSelection || hasKey)anonymousSelection="";
    const consent=!hasKey&&review?'<label class="check"><input type="checkbox" id="tryAnonymous" '+(anonymousSelection?"checked":"")+'>先試免登入下載，受限檔案稍後再補</label>':"";
    tags.push(`<div class="warnbox"><b>${plan.civ} 個選配檔案來自 Civitai</b>
      <p>${hasKey?"使用已提供的金鑰，部分檔案仍需作者授權。":"部分檔案需要登入或作者授權，沒有備援來源。略過這些常用 LoRA 不影響主模型和加速包。"} </p>
      ${consent}<div class="row wrap"><button type="button" id="omitCiv">略過 Civitai 選配包</button><button type="button" id="authEdit">設定金鑰</button></div></div>`);
  }else anonymousSelection="";
  if(want && a)tags.push(`<div class="note"><b>找到本機 Tela 底模</b>
    <p class="path" translate="no">${esc(a.name)}</p><p>沿用本機版本，進入影片頁後確認相容性。</p>
    <label class="check"><input type="checkbox" id="standardTela" ${pick.standardTela?"checked":""}>另裝標準底模（${gb(a.bytes)}）</label></div>`);
  if(want)tags.push('<p class="muted sm">Tela 使用 BUSL-1.1 授權。下載前請確認 MiniMax H3 社群授權與使用條件。</p>');
  if(pick.packs.has("h3_hq"))tags.push('<p class="note">這裡只裝 H3 放大權重，還需要在環境健檢確認放大節點。</p>');
  const local=chk.components?.filter(x=>x.action==="local")||[];
  if(pick.maintain && local.length){
    tags.push(`<div class="note conflicts"><b>有 ${local.length} 個檔案和隨附版本不同</b>
    <details><summary>查看本機修改</summary>${local.map(x=>'<div class="path" translate="no">'+esc(x.id)+'</div>').join("")}</details>
    <label>處理方式 <select id="chooseConflict">
      <option value="keep">保留本機版</option>
      <option value="copy">保留本機版，另存新版</option>
      <option value="update">備份後換成隨附版</option>
    </select></label><p class="sm">${pick.conflicts==="update"?"舊版會備份到 ComfyUI 的「待刪除」。確認後才更新，Git 目錄、連結和模型不動。":pick.conflicts==="copy"?"另存到 ComfyUI 的「繪匣新版附檔」，不會自動載入。":"不覆蓋自己編輯過的檔案。"}</p></div>`);
  }
  box.innerHTML=tags.join("");
  if(F("chooseConflict")){
    F("chooseConflict").value=pick.conflicts||"keep";
    F("chooseConflict").onchange=e=>{pick.conflicts=e.target.value;renderModels();F("chooseConflict")?.focus({preventScroll:true});};
  }
  box.hidden=!tags.length;
  if(F("standardTela"))F("standardTela").onchange=e=>{pick.standardTela=e.target.checked;renderModels();};
  if(F("tryAnonymous"))F("tryAnonymous").onchange=e=>{
    anonymousSelection=e.target.checked?civSelection():"";updateActions();
  };
  if(F("omitCiv"))F("omitCiv").onclick=()=>{
    for(const p of chk.packs)if(p.missing.civitai && pick.packs.has(p.id)){
      pick.packs.delete(p.id);
      if(p.requires)autoRequirements.delete(p.requires);
    }
    F("wizCivitaiKey").value="";anonymousSelection="";
    reconcile();review=false;go(2);
  };
  if(F("authEdit"))F("authEdit").onclick=()=>{
    route(false);review=false;go(2);F("authBox").open=true;F("wizCivitaiKey").focus();
  };
}

function filterPacks(){
  const query=F("findPack").value.toLocaleLowerCase().trim();
  const selected=F("onlySelected").getAttribute("aria-pressed")==="true";
  const matches=p=>p && (!selected||pick.packs.has(p.id)) && (!query || [p.label,p.id,p.desc,...(p.assets||p.missing.parts||[]).map(f=>f[0])].join(" ").toLocaleLowerCase().includes(query));
  for(const legacy of $$("#modelOpts .legacy"))legacy.hidden=selected||!!query;
  let count=0;
  for(const r of $$("#modelOpts [data-entry]")){
    r.hidden=!matches(chk.packs.find(p=>p.id===r.dataset.entry));
    if(!r.hidden)count++;
  }
  for(const g of $$("#modelOpts .packGroup"))g.hidden=!g.querySelector("[data-entry]:not([hidden])");
  const mini=planPacks(chk).some(p=>isMini(p.id)&&matches(p));
  F("miniPanel").hidden=guided||review||!miniRecipes(chk).length||!mini;
  F("noMatch").hidden=count>0||!F("miniPanel").hidden;
}

function renderModels() {
  F("locationSummary").innerHTML = `<b>本次使用的位置</b><p>${chk.data.valid ? "沿用圖庫與設定" : "建立空白圖庫"}：<span class="path" translate="no">${esc(chk.data.path)}</span></p>
    <p>${chk.comfy.ok ? "沿用 ComfyUI 與模型" : "下載新的 ComfyUI"}：<span class="path" translate="no">${esc(chk.comfy.path)}</span></p>
    <p class="muted sm">資料留在原位置，下面只補勾選項目缺少的檔案；確認位置後再開始。</p>`;
  F("wizCivitaiSaved").textContent = chk.data.has_key ? "這個資料位置已儲存金鑰；留空即可沿用。" : "尚未儲存 Civitai 金鑰；沒有金鑰也可以繼續安裝其他項目。";
  F("wizCivitaiKey").oninput=()=>{setupOptions(buildPlan(chk,pick.packs));updateActions()};
  const packs = chk.packs.filter(p => !p.id.startsWith("lite_")).map(p=>displayPack(p)), basic = chk.basic_packs;
  // 沒有能用的顯示卡：預設全不選，免得白下載好幾十 GB（沿用老手的 ZLUDA／DirectML 版就照常：舊 A 卡靠它們也能畫）
  // 選「用我自己的 ComfyUI」也照常（生圖站不會替它加 --cpu）
  const cpu = chk.variant === "cpu" && !chk.gpu.own && !(chk.comfy.ok && ["zluda", "directml", "rocm", "xpu"].includes(chk.comfy.backend));
  // 低配（顯存 8GB 以下、記憶體 16GB 以下）：基本版裡的 Qwen、MOSS 模型很大，預設只裝動漫（Anima）
  // 只在首次進入時預選；改路徑、返回上頁或切換介面都沿用原選擇。
  const reuse = !!chk.data.valid;
  if (!pick.packs) {
    const target = planPacks(chk).find(p=>p.id===requestedPack);
    autoRequirements.clear();
    if(target){
      route(cardIds.has(target.id));
      pick.packs=new Set([target.id]);
      if(target.id==="tela"&&location.hash==="#models/tela-standard")pick.standardTela=true;
      if(target.id.startsWith("lite_moss"))pick.small=target.id==="lite_moss4";
    } else if(requestedPack){
      routeProblem=requestedPack==="moss_legacy"
        ?"PRE1 已停止提供。如需 v4，請選「多人與畫風參考」。未加入任何下載。"
        :"找不到指定功能，請重新選擇。未加入任何下載。";
      pick.packs=new Set();
    } else pick.packs=new Set(guided&&!cpu&&!inMain&&!reuse&&!chk.comfy.ok?["lite_anima"]:[]);
  }
  reconcile();
  const managed=chk.comfy.ok && !chosen().external && !chosen().python && !chk.comfy.desktop;
  if(!managed)pick.maintain=false;
  F("maintainRow").hidden=!managed;
  F("maintainNote").textContent=(chk.comfy.upgrade_to?"更新至 ComfyUI "+chk.comfy.upgrade_to+"，":"")+"補節點、範例與相依套件。自訂檔和 Git 管理的節點不覆寫。";
  F("maintain").checked=!!pick.maintain;
  F("maintain").onchange=e=>{pick.maintain=e.target.checked;pick.conflicts="keep";renderModels();};
  F("routeAlert").textContent=routeProblem;
  F("routeAlert").hidden=!routeProblem;
  pick.lite=guided;
  const repairs = engineRepairs(packs);
  if (repairs.length && !pick.lite) {
    const selected = packs.some(p => usesLlama(p) && pick.packs.has(p.id));
    F("locationSummary").insertAdjacentHTML("beforeend", `<p><b>模型已齊，只差共用引擎</b> · ${repairs.map(p => esc(p.label)).join("、")}<br>
      llama.cpp 約 ${gb(repairs[0].missing.tool_bytes)}，只安裝一次。其他勾選項目會保留。
      ${selected ? "✓ 已列入安裝清單" : '<button type="button" class="akey sm" id="repairLlama">加入引擎更新</button>'}</p>`);
    if (!selected) F("repairLlama").onclick = () => {
      for (const p of repairs) pick.packs.add(p.id);
      renderModels();
    };
  }
  // 沿用資料時不預先替使用者勾大包，讓他看得到僅缺配件的入門組合。
  if ((reuse || chk.comfy.ok) && !pick.lite) {
    for (const p of chk.packs) {
      const parts = p.missing.parts || [];
      if (!p.id.startsWith("lite_") || !parts.length || parts.some(([rel])=>rel.startsWith("diffusion_models/")) ||
          !parts.some(([rel])=>/^(text_encoders|vae|moss_encoder_adapters)\//.test(rel))) continue;
      const line=document.createElement("p");
      line.textContent=p.label+"：主模型已在，標準套件尚缺 "+parts.length+" 個檔案（"+gb(p.missing.bytes)+"）。若使用其他相容版本，可略過。";
      const button=document.createElement("button");
      button.type="button";button.className="akey sm";button.textContent="加入補裝";
      button.onclick=()=>{
        if(p.id.startsWith("lite_moss"))for(const id of pick.packs)if(id.startsWith("lite_moss"))pick.packs.delete(id);
        if(p.id.startsWith("lite_moss"))pick.small=p.id==="lite_moss4";
        if (isMini(p.id)) chooseMini(pick.packs,p.id); else pick.packs.add(p.id);
        renderModels();
      };
      line.append(button);
      F("locationSummary").append(line);
    }
  }
  const accelOk = !isLinux() && chk.variant==="nvidia" && !chk.gpu.legacy && !pick.external && !pick.python;
  if(!accelOk) pick.triton=false;
  renderStudio(cpu);
  miniPanel(chk,pick.packs,pick.lite,review);
  F("accelRow").hidden = !accelOk || (pick.lite && !pick.triton);
  F("maintainRow").previousElementSibling.hidden=F("accelRow").hidden && F("maintainRow").hidden;
  F("wantTriton").checked = !!pick.triton;
  F("wantTriton").onchange=e=>{pick.triton=e.target.checked;renderModels();};
  F("modelOpts").hidden = !!pick.lite;
  const label = Object.fromEntries(packs.map((p) => [p.id, p.label]));
  const detail = (p) => {
    const files = p.missing.parts || [];
    if (!files.length) return "";
    return `<details class="sm" style="margin:0 0 10px 2rem;overflow-wrap:anywhere"><summary>查看待下載的 ${files.length} 個檔案</summary>${files.map(([rel,bytes])=>`<div translate="no">${esc(rel)} · ${gb(bytes)}</div>`).join("")}</details>`;
  };
  const row=p=>`<div data-entry="${esc(p.id)}"><label class="opt"><input type="checkbox" data-pack="${esc(p.id)}"${wanted(p)?" checked":""}>
    <div><b>${esc(p.label)}</b>${p.total>0?' <span class="fullSize">整組 '+gb(p.total)+'</span>':""}${p.requires?` <span class="muted sm">需搭配 ${esc(label[p.requires])}</span>`:""}
    ${p.desc.length>92?"":`<div class="muted sm">${esc(p.desc)}</div>`}<div class="sm">${packLine(p)}</div></div></label>
    ${p.desc.length>92?`<details class="sm"><summary>用途與需求</summary>${esc(p.desc)}</details>`:""}${detail(p)}</div>`;
  const group=(title,list)=>list.length?`<section class="packGroup"><h3>${title}</h3>${list.map(row).join("")}</section>`:"";
  const by=id=>packs.find(p=>p.id===id);
  const special=["moss_4b","moss_cut","moss_loras","anima_loras","qwen_turbo_lora","qwen_loras"];
  const film=["tela","h3","h3_hq","studio"];
  const other=packs.filter(p=>!basic.includes(p.id)&&![...film,...special].includes(p.id)&&(!miniRecipes(chk).length||!isMini(p.id)));
  F("modelOpts").innerHTML=(cpu?'<div class="warnbox">將使用 CPU 繪圖，產生一張圖片可能要幾分鐘。</div>':"")+
    group("繪圖與編輯",basic.map(by).filter(Boolean))+
    group("影片與剪輯",film.map(by).filter(Boolean))+
    group("助手與其他工具",other)+group("編碼器、畫風與舊作相容",special.map(by).filter(Boolean))+
    legacyNote("ltx",chk.ltx_leftovers)+legacyNote("9b",chk.nine_b_leftovers);
  F("findPack").oninput=filterPacks;
  F("onlySelected").onclick=e=>{
    const btn=e.currentTarget;
    btn.setAttribute("aria-pressed",String(btn.getAttribute("aria-pressed")!=="true"));
    filterPacks();
  };
  filterPacks();
  if (F("ltxDel")) F("ltxDel").onclick = e=>removeLegacy(e.currentTarget,"ltx",chk.ltx_leftovers);
  if (F("nineDel")) F("nineDel").onclick = e=>removeLegacy(e.currentTarget,"9b",chk.nine_b_leftovers);
  $$("#modelOpts input[data-pack]").forEach(c=>c.onchange=()=>{
    togglePack(c.dataset.pack,c.checked);
    F("modelOpts").querySelector('[data-pack="'+c.dataset.pack+'"]')?.focus({preventScroll:true});
  });
  // 快速鈕：目前勾的剛好是哪一組就按下去（基本版都裝齊時「基本版」跟「全不選」一樣，只亮前面那顆）
  const ids = packs.filter((p) => !packDone(p)).map((p) => p.id);
  const now = ids.filter((id) => pick.packs.has(id)).sort().join();
  const sets = { basic: ids.filter((id) => basic.includes(id)), full: ids.filter(id => !packs.find(p => p.id === id).optional), none: [], anima: ids.filter((id) => id === "anima") };
  const lit = pick.lite ? "lite" : [...pick.packs].some(k=>k.startsWith("lite_")||k.startsWith("mmr_"))?"custom":ids.length ? ["basic", "full", "none", "anima"].find((k) => sets[k].sort().join() === now) : null;
  $$("#packQuick [data-set]").forEach((b) => { const on = b.dataset.set === (lit || "custom"); b.classList.toggle("on", on); b.setAttribute("aria-pressed", on); });
  // 「全不選的話…」只在什麼都沒勾時顯示；Civitai 那句只跟自訂清單的 LoRA 有關，量身精簡不顯示
  F("packNote").hidden = !!pick.lite;
  F("packNoteNone").hidden = pick.packs.size > 0;
  F("packNoteNone").textContent=chk.comfy.ok?"":"只準備環境仍需下載繪圖引擎。";
  F("packQuick").querySelector('[data-set="none"]').textContent=chk.comfy.ok?"清除選擇":"只準備環境";
  diskWarn();
  renderPlan();
  updateActions();
}

function renderStudio(cpu){
  const small=pick.small??(!!scan.lite?.lite||!scan.lite?.vram_mb);
  const chosen=pick.packs;
  const selected=planPacks(chk).filter(p=>chosen.has(p.id)).map(p=>displayPack(p));
  const cards=F("studioGallery"),summary=F("studioReview"),plan=buildPlan(chk,chosen);
  F("advancedTools").hidden=guided||review;
  cards.hidden=!guided||review;
  summary.hidden=!review;
  F("toggleRoute").hidden=review;
  F("toggleRoute").textContent=guided?"自訂安裝":"依用途選擇";
  F("verifyBtn").hidden=review || !chk.comfy.ok;
  F("verifyBtn").onclick=beginVerification;
  F("purposeTitle").textContent=review?"確認安裝內容":guided?"想用繪匣做什麼？":"自訂安裝";
  F("purposeNote").textContent=review?(chk.data.valid?"沿用現有圖庫，保留作品與設定。":"將建立新圖庫，不搬移舊作品。"):
    guided?(chk.comfy.ok?"可多選，只補缺少的檔案。想確認現有模型是否完整，請選「檢查檔案」。":"選擇一項或多項，之後隨時可以加裝。點圖片可預覽作品。"):
    "逐項選擇模型和工具。取消勾選不會移除電腦上的檔案。";
  F("planDetails").hidden=guided&&!review;
  F("diskWarn").hidden=review;
  F("liteOpts").hidden=true;
  const resume=F("continueSetup");
  F("resumeHere").append(resume);
  resume.hidden=review||!record?.packs;
  lamp(review?1:0);
  const retained=selected.filter(p=>guided?!cardIds.has(p.id)&&!autoRequirements.has(p.id):p.id.startsWith("lite_"));
  const direct=selected.find(p=>p.id===requestedPack);
  if(!review&&direct&&!retained.includes(direct))retained.unshift(direct);
  if(guided&&pick.maintain)retained.push({id:"_maintain",label:"維護繪圖環境"});
  if(guided&&pick.triton)retained.push({id:"_triton",label:"安裝 Triton 加速套件"});
  const kept=F("keptPacks");
  kept.hidden=!retained.length||review;
  kept.innerHTML="<b>已保留的選擇</b> "+retained.map(p=>`<button type="button" data-remove="${esc(p.id)}">${esc(p.label)} ×</button>`).join(" ");
  kept.onclick=e=>{
    const id=e.target.closest("[data-remove]")?.dataset.remove;
    if(id==="_maintain"){pick.maintain=false;pick.conflicts="keep";renderModels();}
    else if(id==="_triton"){pick.triton=false;renderModels();}
    else if(id)togglePack(id,false);
  };
  F("resumeHere").after(kept);
  if(!cards.hidden){
    cards.innerHTML=gallery(chk.packs.map(p=>displayPack(p)),chosen,small,gb,esc,F("moreTools")?.open);
    if(cpu||scan.lite?.tiny_ram||[...chosen].some(id=>["lite_h3","tela","pe"].includes(id))&&(!scan.lite?.ram||scan.lite.ram<30*2**30))
      cards.insertAdjacentHTML("afterbegin",`<div class="warnbox">${cpu?"目前只用處理器繪圖，速度較慢，建議先選動漫插畫。":"記憶體有限，建議先選輕量工具，影片與大型助手稍後再裝。"}</div>`);
    cards.onchange=e=>{
      const t=e.target;
      if(t.type!=="checkbox")return;
      if(t.id==="mossChoice") togglePack(t.checked?"lite_moss4":"lite_moss9",true);
      else togglePack(t.value,t.checked);
      cards.querySelector(t.id?"#mossChoice":'input[value="'+t.value+'"]')?.focus({preventScroll:true});
    };
  }
  setupOptions(plan);
  const options=F("selectionOptions");
  if(review){
    renderReview(summary,selected,plan);
    summary.querySelector(".budget").after(options);
  }else F("diskWarn").before(options);
}

function renderReview(summary, selected, plan) {
  const {disk}=plan;
  const managed=!chk.comfy.ok||pick.maintain;
  const details=selected.map(p=>{
    const cost=plan.install.find(x=>x.id===p.id)?.bytes;
    const state=p.reuse&&!cost?"沿用本機":packDone(p)?"保留並核對":cost?gb(cost):p.id==="moss_cut"?"檢查相依套件":p.nodes?.length?"補節點":"共用檔案";
    return `<div class="cost"><b>${esc(p.label)}${autoRequirements.has(p.id)?'<small>必要工具</small>':""}</b><span>${state}</span></div>`;
  }).join("");
  const location=(label,path)=>`<div class="dest"><span>${label}</span><span class="path" translate="no">${esc(path)}</span></div>`;
  const engineVersion=chk.comfy.ok?(pick.maintain&&chk.comfy.upgrade_to||chk.comfy.version):scan?.comfy_download?.version;
  const changes=plan.extras.filter(s=>!s.startsWith("下載 ComfyUI"));
  if(chk.comfy.ok && !managed && selected.some(p=>isMini(p.id)) && /^0\.(?:[0-9]|[1-3][0-9]|4[0-4])\./.test(chk.comfy.version||"")){
    changes.push("舊版 ComfyUI 可能缺少 MiniMax H3 圖片節點。"+(chk.comfy.upgrade_to?"可到自訂安裝勾選維護，升級到 "+chk.comfy.upgrade_to+"。":"請用原本的更新工具升級。"));
  }
  const warning=disk.short.length?'<div class="warnbox">磁碟空間吃緊，請預留解壓縮空間。</div>':"";
  summary.innerHTML=`<div class="receipt">
    <div class="budget">
      <div><span>預計下載</span><strong>${gb(disk.download)}</strong></div>
      <div><span>預留空間</span><strong>${gb(disk.total)}</strong></div>
      <div><span>保留現有模型</span><strong>${plan.keep.size} 個檔案</strong></div>
    </div>
    <div class="reviewCols"><div class="section"><h3>這次選擇</h3>
    ${details||"<p>只準備環境，不下載繪圖模型。</p>"}
    ${disk.archive?`<div class="cost"><b>繪圖引擎 ComfyUI</b><span>${gb(disk.archive)}</span></div>`:""}
    ${changes.length?"<ul>"+changes.map(t=>"<li>"+esc(t)+"</li>").join("")+"</ul>":""}
    ${!managed?'<p class="muted sm">不升級 ComfyUI，也不改寫範例工作流。</p>':""}
    ${changeEnvironment()?'<p class="warnbox">同時套用剛才選擇的引擎設定。</p>':""}
    </div><div class="section"><div class="routeHead"><h3>安裝位置</h3><button type="button" id="editPath" class="flat">變更</button></div>
    ${location("圖庫與設定",chk.data.path)}${location(engineVersion?"繪圖引擎 · ComfyUI "+engineVersion:"繪圖引擎",chk.comfy.path)}
    ${disk.checks.map(([label,need,free])=>`<p class="drive">${esc(label)}　需 ${gb(need)} ／ ${free==null?"無法取得剩餘空間":"可用 "+gb(free)}</p>
      ${free==null?"":`<meter min="0" max="${Math.max(1,free)}" value="${need}"></meter>`}`).join("")}
    ${warning}<p class="muted sm">共用檔案只算一次。容量包含安裝壓縮檔，實際用量可能略有差異。</p>
    </div></div></div>`;
  F("editPath").onclick=()=>go(1);
}
function blocked(){
  const plan=buildPlan(chk,pick.packs);
  if(routeProblem)return routeProblem;
  if(review&&plan.civ&&!civKey()&&(!anonymousSelection||anonymousSelection!==civSelection()))
    return "請略過 Civitai、設定金鑰或勾選先試免登入下載。";
  if(plan.blockers.length)return plan.blockers[0];
  if(plan.disk.short.some(([,need,free])=>need>free))return "空間不足，請變更位置或減少選擇。";
  if(!pick.packs.size && !pick.triton && !pick.maintain && !changeEnvironment()){
    if(guided)return "請先選一個用途";
    if(existingStation())return "請選擇要補裝的功能，或檢查現有檔案";
  }
  return "";
}
function updateActions(){
  if(page!==2)return;
  const why=blocked(),plan=buildPlan(chk,pick.packs);
  F("navHint").textContent=why;
  F("totalChoice").textContent=why?"":(pick.packs.size?"已選 "+pick.packs.size+" 項":"只準備環境")+"　"+(plan.disk.download?"下載約 "+gb(plan.disk.download):"不需下載模型");
  if(!why&&plan.disk.archive&&pick.packs.size){
    const engine=document.createElement("span");
    engine.className="muted";
    engine.textContent="（含繪圖引擎 "+gb(plan.disk.archive)+"）";
    F("totalChoice").append(engine);
  }
  F("nextBtn").disabled=!!why;
  F("nextBtn").textContent=review?(plan.disk.download?"開始安裝":pick.maintain||pick.triton||pick.packs.has("moss_cut")?"套用並檢查":"確認並檢查"):"下一步";
  if(why && (plan.blockers.length||plan.disk.short.length)&&!review){
    const b=document.createElement("button");b.className="akey sm";b.type="button";b.textContent="調整位置";b.onclick=()=>go(1);
    F("navHint").append(b);
  }
}

// 每個實體檔與工具只計一次。下載量、解壓後容量與暫存分開列。
function displayPack(p, standard = !!pick.standardTela) {
  const alt = p.alternative;
  if (!alt || standard || !p.missing.parts?.some(([rel])=>rel===alt.rel)) return p;
  const m=p.missing;
  return {...p, reuse:alt.name, missing:{...m, missing:Math.max(0,m.missing-1),
    bytes:Math.max(0,m.bytes-alt.bytes),parts:m.parts.filter(([rel])=>rel!==alt.rel)}};
}
function selectedPacks(chk, picked) {
  const seen = new Set();
  const once = key => !seen.has(key) && !!seen.add(key);
  return planPacks(chk).filter(p=>picked.has(p.id)).map(p=>displayPack(p)).filter(p=>!packDone(p)).map(p=>{
    const m=p.missing;
    if (!m.parts) return p;
    const parts=m.parts.filter(([k])=>once(k));
    // 舊版 /check 沒有 tools 時，仍要區別 Tela 與 llama.cpp。
    const tools=(p.tools || (!m.tool_bytes?[]:[{id:usesLlama(p)?"llama":p.id,label:usesLlama(p)?"llama.cpp":p.label,
      bytes:m.tool_bytes,expanded:0,volume:usesLlama(p)?"comfy":"data",legacy:true}]))
      .filter(t=>!t.ready && once("tool/"+t.id));
    const models=parts.reduce((n,[,size])=>n+size,0);
    const bytes=models+tools.reduce((n,t)=>n+t.bytes,0);
    return {...p,tools,models,missing:{...m,parts,bytes}};
  });
}

// 清理與補件分開。操作前再次列出舊檔；後端重新比對，拒絕清理已改變的清單。
function legacyNote(which, l) {
  if(!l?.files?.length)return "";
  const ltx=which==="ltx";
  return `<details class="legacy note"><summary>${ltx?"舊版 LTX 影片檔案":"舊版 Qwen 9B 檔案"} · ${gb(l.bytes)}</summary>
    <p>安裝時不會移除。其他程式可能也在使用，確定不再需要才清理。</p>
    <div class="sm path" translate="no">${l.files.map(esc).join("<br>")}</div>
    ${l.snapshot?'<button type="button" class="sm" id="'+(ltx?"ltxDel":"nineDel")+'">永久刪除上列檔案…</button>':"<p>無法確認檔案狀態，請重新檢查。</p>"}</details>`;
}
async function removeLegacy(button, which, l) {
  if(!l?.snapshot||!confirm("要永久刪除下列檔案嗎？不會進入資源回收筒。\n\n"+l.files.join("\n")))return;
  const location=chosen(),before=chk;
  button.disabled=true;
  try{
    const r=await api("/api/setup/ltx_remove",{json:{...location,which,snapshot:l.snapshot,confirmed:true}});
    if(r.fails?.length)alert("部分檔案無法刪除，請確認是否正在使用。\n"+r.fails.join("\n"));
  }catch(e){alert(e.message)}
  try{
    const refreshed=await api("/api/setup/check",{json:location});
    if(chk===before&&page===2){chk=refreshed;renderModels()}
  }catch(e){alert(e.message)}
}

$$("#packQuick [data-set]").forEach((b) => (b.onclick = () => {
  // 選配包（35B、影片）「完整版」也不勾，要自己勾
  const ids = chk.packs.filter((p) => !p.optional && !p.id.startsWith("lite_")).map((p) => p.id);
  const s = b.dataset.set;
  if(s==="custom"||s==="lite"){route(s==="lite");pick.lite=guided;renderModels();return}
  pick.lite = false;
  pick.triton = false; pick.maintain=false; routeProblem=""; autoRequirements.clear();
  pick.packs = new Set(s === "full" ? ids : s === "basic" ? chk.basic_packs : s === "anima" ? ["anima"] : []);
  renderModels();
}));

// 掃描這台電腦已有的模型（model_dirs.rs）：勾選的資料夾加進外部模型清單，再檢查一次「還缺幾個」
// 只在使用者按下掃描後執行。
// 掃描範圍（2026-11-20 網友回報：「它把我整部電腦在掃描要花很久，而我知道我的模型都放在哪」）：整台電腦，或只掃指定的資料夾。
// 選了什麼記在這台電腦（store），下次開精靈照用；選「只掃指定的資料夾」但還沒加資料夾時不自動掃
let scanTimer=null, scanRunning=false, scanAll=false;
let mdScope="dirs";
const savedDirs = store.get("setup_md_dirs", []);
let mdDirs = (Array.isArray(savedDirs) ? savedDirs : []).filter((x) => typeof x === "string").reduce(addScanDir, []);
function showScope() {
  renderScope();
  if(scanRunning)pollScan();
}
function saveScope() { store.set("setup_md_scope", mdScope); store.set("setup_md_dirs", mdDirs); }
function renderScope() {
  $$('input[name="mdScope"]').forEach((r) => (r.checked = r.value === mdScope));
  F("mdDirsBox").hidden = mdScope !== "dirs";
  F("mdDirList").innerHTML = mdDirs.length ? mdDirs.map((d, i) => `<div class="md-row"><span class="md-path" translate="no">${esc(d)}</span><button class="akey sm" type="button" data-rm="${i}">移除</button></div>`).join("")
    : `<div class="muted sm">還沒加資料夾。</div>`;
  $$("#mdDirList [data-rm]").forEach((b) => (b.onclick = () => { mdDirs = mdDirs.filter((_, i) => i !== +b.dataset.rm); saveScope(); renderScope(); }));
  F("mdScan").textContent = mdScope === "dirs" ? "掃描指定的資料夾" : "重新掃描這台電腦已有的模型";
}
function addDir(raw) {
  mdDirs = addScanDir(mdDirs, raw);
  saveScope(); renderScope();
}
$$('input[name="mdScope"]').forEach((r) => (r.onchange = () => {
  mdScope = r.value; saveScope(); renderScope();
  if (mdScope === "dirs" && scanRunning && scanAll) stopScan(); // 改成只掃指定的資料夾：正在掃整台電腦的那次不用等它掃完
}));
F("mdDirAdd").onclick = () => { if (cleanPath(F("mdDirPath").value)) { addDir(F("mdDirPath").value); F("mdDirPath").value = ""; } };
F("mdDirPath").onkeydown = (e) => { if (e.key === "Enter") F("mdDirAdd").onclick(); };
F("mdDirPick").onclick = async () => {
  let r;
  try { r = await api("/api/setup/pick_folder", { json: { title: i18n.tr("選要掃描的資料夾"), start: cleanPath(F("mdDirPath").value) || mdDirs.at(-1) || "" }, timeout: 0 }); }
  catch (e) { F("mdScanOut").hidden = false; F("mdScanOut").textContent = e.message; return; }
  if (r.path) addDir(r.path);
};
// 停掉正在跑的掃描，等它真的停了再回來（後端卡在很慢的硬碟上時要讀完那一層才停；最多等約 20 秒）
async function stopScan() {
  await api("/api/setup/model_scan/cancel", { method: "POST" }).catch(() => {});
  for (let i = 0; i < 40; i++) {
    const s = await api("/api/setup/model_scan/status", { json: chosen() }).catch(() => null);
    if (!s?.running) return;
    await new Promise((ok) => setTimeout(ok, 500));
  }
}
F("mdScan").onclick = async () => {
  if(mdScope==="all" && !confirm("要搜尋整台電腦的模型資料夾嗎？這可能需要幾分鐘，可隨時停止。"))return;
  const out = F("mdScanOut");
  out.hidden = false; // 自動掃的時候出錯也要看得到
  if (mdScope === "dirs" && !mdDirs.length) { out.textContent = "先加入要掃的資料夾（可以按「選資料夾…」）。"; return; }
  F("mdScan").disabled = true;
  if (scanRunning) { out.textContent = "先停掉正在跑的掃描…"; await stopScan(); }
  try { await api("/api/setup/model_scan", { json: scanRequest(mdScope, mdDirs) }); }
  catch (e) { if (!/已經在掃描/.test(e.message)) { F("mdScan").disabled = false; return out.replaceChildren(e.message); } }
  pollScan();
};

async function pollScan() {
  clearTimeout(scanTimer);
  const out = F("mdScanOut");
  let s;
  try { s = await api("/api/setup/model_scan/status", { json: chosen() }); } catch (e) { F("mdScan").disabled = false; out.textContent = e.message; return; }
  scanRunning = s.running;
  scanAll = !s.roots?.length;
  const where = scanAll ? "" : `（只掃指定的 ${s.roots.length} 個資料夾）`;
  if (s.running) {
    out.innerHTML = `<div>掃描中${where}…已看過 ${s.dirs.toLocaleString()} 個資料夾、${s.files.toLocaleString()} 個模型檔</div>
      <div class="muted sm md-path" translate="no">${esc(s.current || "")}</div><div><button class="akey sm" type="button" id="mdStop">停止</button></div>`;
    F("mdStop").onclick = () => api("/api/setup/model_scan/cancel", { method: "POST" }).catch(() => {});
    if (page === 2) scanTimer = setTimeout(pollScan, 1000);
    else F("mdScan").disabled = false;
    return;
  }
  F("mdScan").disabled = false;
  const head = `<div>${s.cancelled ? "已停止。" : "掃完了。"}${where}安裝清單裡的模型找到 ${s.found.length} 個${s.found.some((f) => f.used) ? `（${s.found.filter((f) => f.used).length} 個本來就在用）` : ""}。</div>`;
  if (!s.suggest.length) { out.innerHTML = head + `<div class="muted sm">沒有找到還沒在用的模型資料夾。</div>`; return; }
  const why = { manifest: "清單裡的模型", a1111: "A1111／Forge 的資料夾", yaml: "別的 ComfyUI 設定檔裡寫的", comfy: "別的 ComfyUI 的資料夾", picked: "你指定的資料夾" };
  out.innerHTML = head + `<div>勾選要原地使用的資料夾：</div><div class="md-list">${s.suggest.map((x, i) => `<label class="check md-row"><input type="checkbox" data-i="${i}" checked>
    <span class="md-kind">${esc(x.label)}</span><span class="md-path" translate="no">${esc(x.path)}</span>
    <span class="muted sm">${why[x.why.type] || why.comfy}${x.manifest_files ? `・清單模型 ${x.manifest_files} 個` : ""}${x.why.files ? `・${x.why.files} 個檔・${fmtBytes(x.why.bytes)}` : ""}</span></label>`).join("")}</div>
    <div><button class="akey sm go" type="button" id="mdApply">使用勾選的資料夾</button></div>`;
  F("mdApply").onclick = async () => {
    const dirs = $$("#mdScanOut input[data-i]").filter((c) => c.checked).map((c) => s.suggest[+c.dataset.i]).map((x) => ({ kind: x.kind, path: x.path }));
    if (!dirs.length) return;
    F("mdApply").disabled = true;
    try {
      await api("/api/setup/model_dirs", { json: { ...chosen(), dirs } });
      chk = await api("/api/setup/check", { json: chosen() });
      out.innerHTML = `<div class="st-ok">✓ 已加入 ${dirs.length} 個資料夾，下面的「還缺」已經扣掉找到的模型。</div>`;
      renderModels();
    } catch (e) { F("mdApply").disabled = false; out.insertAdjacentHTML("beforeend", `<div class="warnbox">${esc(e.message)}</div>`); }
  };
}

// 硬碟需求（純計算）：onPacks 是這次要補的包（已扣掉齊全的）
function diskPlan(chk, onPacks) {
  const gib=2**30, v=chk.variant, fresh=!chk.comfy.ok;
  const maintain=fresh||!!pick.maintain;
  const archive=fresh?chk.comfy.download_size||0:0;
  const rocm=maintain && chk.rocm10?.need ? chk.rocm10.bytes : 0;
  const vc=maintain && !isLinux() && chk.vcredist===false ? 18e6:0;
  // 安裝資料夾需另留小檔配置、初次啟動與快取空間。
  const reserve=isLinux()?8e9:(v==="amd"?5.8:v==="intel"?5.3:chk.gpu?.legacy?5.5:5)*gib;
  const unpack=fresh?Math.ceil(reserve):0;
  let dataNeed=archive+rocm+vc,comfyNeed=unpack+(rocm?Math.ceil(.6*gib):0);
  let download=archive+rocm+vc, telaNeed=0, retained=archive+rocm+vc;
  for(const p of onPacks){
    const m=p.missing;
    download+=m.bytes;
    if(p.models==null && ["studio","tagger"].includes(p.id))dataNeed+=m.bytes;
    else comfyNeed+=p.models??m.bytes;
    for(const t of p.tools||[]){
      if(t.legacy&&t.volume==="comfy"){
        comfyNeed+=t.bytes;
        dataNeed+=(v==="nvidia"?.8:.04)*gib;
        continue;
      }
      dataNeed+=t.bytes;
      if(t.expanded)retained+=t.bytes;
      if(t.volume==="comfy")comfyNeed+=t.expanded;
      else if(t.volume==="tela")telaNeed+=t.expanded;
      else dataNeed+=t.expanded;
    }
  }
  const drive=path=>/^(?:[a-z]:|\\\\[^\\]+\\[^\\]+)/i.exec(path||"")?.[0]?.toUpperCase();
  const dataDrive=drive(chk.data.path), comfyDrive=drive(chk.comfy.path);
  const same=!!dataDrive && dataDrive===comfyDrive;
  const extraTela=drive(chk.tela_root) && drive(chk.tela_root)!==dataDrive;
  if(!extraTela){dataNeed+=telaNeed;telaNeed=0;}
  else if(drive(chk.tela_root)===comfyDrive){comfyNeed+=telaNeed;telaNeed=0;}
  const total=dataNeed+comfyNeed+telaNeed;
  const checks=same
    ? [["資料與 ComfyUI",dataNeed+comfyNeed,chk.data.free]]
    : [["資料",dataNeed,chk.data.free],["ComfyUI",comfyNeed+archive,chk.comfy.free]];
  if(telaNeed)checks.push(["Tela",telaNeed,chk.tela_free]);
  return {dataNeed,comfyNeed,checks:checks.filter(([,n])=>n>0),total,download,retained,final:total-retained,vc,archive,rocm};
}

function diskWarn() {
  const on = selectedPacks(chk, pick.packs);
  const plan = diskPlan(chk, on, [...pick.packs].some(k=>k.startsWith("lite_")));
  const warnings = plan.checks.filter(([, need, free]) => free != null && need > free * 0.95)
    .map(([name, need, free]) => `<div class="warnbox">${name} 所在的硬碟可能不夠：大約需要 ${gb(need)}，只剩 ${gb(free)}。</div>`);
  F("diskWarn").innerHTML = warnings.join("");
  F("diskWarn").hidden=review||!warnings.length;
}

// 安裝計畫（純計算）：這次會裝什麼、跳過什麼、還要下載什麼、有沒有會擋住的問題
function buildPlan(chk, picked) {
  const on = selectedPacks(chk, picked);
  const lite = [...picked].some(id => id.startsWith("lite_"));
  const install = on.map((p) => ({ id: p.id, label: p.label, bytes: p.missing.bytes }));
  const visible = planPacks(chk).filter(p => lite ? picked.has(p.id) : !p.id.startsWith("lite_") && (picked.has(p.id) || (!p.recipe && !(isMini(p.id) && [...picked].some(isMini)))));
  const skip = visible.filter((p) => packDone(p)).map((p) => ({ id: p.id, label: p.label }));
  const notInstalled = visible.filter((p) => !packDone(p) && !picked.has(p.id)).map((p) => ({ id: p.id, label: p.label }));
  const extras = [];
  const maintain=!chk.comfy.ok||!!pick.maintain;
  const disk=diskPlan(chk,on);
  if (!chk.llama && ["pe","pe_35b","joy"].some(id => picked.has(id))) extras.push("llama.cpp");
  if (!chk.tagger && picked.has("tagger")) extras.push("WD 反推模型");
  if (disk.vc) extras.push("Visual C++ 執行階段（會跳出 Windows 確認視窗）");
  if (picked.has("studio") && !chk.studio_tools) extras.push("Node.js、ffmpeg");
  if (picked.has("tela") && !chk.packs.find(p=>p.id==="tela")?.tool) extras.push("Tela 影片引擎");
  if (!chk.comfy.ok && !chk.comfy.exists) extras.push(`下載 ComfyUI（約 ${gb(chk.comfy.download_size)}）`);
  if (maintain && chk.comfy.upgrade_to) extras.push("更新 ComfyUI 至 "+chk.comfy.upgrade_to);
  if (disk.rocm) extras.push("更新 AMD 顯示卡的 PyTorch");
  if (maintain) {
    extras.push("隨附節點與工作流程"+(chk.loras_bundled?"、內附 LoRA":"")+(pick.conflicts==="update"?"（本機修改會先備份）":pick.conflicts==="copy"?"（保留本機修改，另存新版）":"（保留自行修改的檔案）"));
    if (chk.comfy.ok) extras.push("檢查 MOSS 支援和相依套件，備份需替換的舊版");
  } else {
    const nodes=new Set(on.flatMap(p=>p.nodes||[]));
    if(nodes.size)extras.push((chk.comfy.external||pick.python?"需自行確認節點：":"補裝節點：")+[...nodes].join("、"));
  }
  if (picked.has("moss_cut") || pick.triton || maintain && on.some(p=>!["studio","tagger","tela","joy","pe","pe_35b","moss_v4","moss_4b","h3_hq"].includes(p.id)&&!p.id.endsWith("_loras")&&p.id!=="qwen_turbo_lora")) {
    const what=["OpenCV",picked.has("moss_cut")?"onnxruntime":"",pick.triton?"Triton":""].filter(Boolean).join("、");
    extras.push((chk.comfy.external||pick.python?"外部 Python 需自行確認：":"檢查並補裝 Python 套件（用量另計）：")+what);
  }
  const blockers = [];
  if (chk.data.selection_problem) blockers.push(chk.data.selection_problem);
  if (chk.comfy.exists && !chk.comfy.ok && chk.comfy.problem) blockers.push(chk.comfy.problem);
  if ([...picked].some(id=>["moss","moss_v4","lite_moss4","lite_moss9"].includes(id))) {
    if (chk.comfy.moss_problem && !(maintain&&chk.comfy.upgrade_to)) blockers.push(chk.comfy.moss_problem);
    if (chk.comfy.moss_patch && !maintain) blockers.push("這份舊引擎需要 MOSS 支援。請到自訂安裝勾選「維護繪圖環境」。");
  }
  if(on.some(p=>p.missing.no_source?.length)) blockers.push("部分檔案沒有下載來源，請改選其他功能。");
  disk.short = disk.checks.filter(([, need, free]) => free != null && need > free * 0.95);
  const civ=on.reduce((n,p)=>n+(p.missing.civitai||0),0);
  const files=on.flatMap(p=>p.missing.parts||[]);
  const tools=on.flatMap(p=>p.tools||[]);
  const keep=new Map();
  for(const p of planPacks(chk).filter(p=>picked.has(p.id))){
    const miss=new Set(p.missing.parts?.map(r=>r[0]));
    for(const [rel,size] of p.assets||[])if(!miss.has(rel))keep.set(rel,size);
  }
  return {install,skip,notInstalled,extras,blockers,disk,files,tools,civ,keep};
}

function renderPlan() {
  const plan=buildPlan(chk,pick.packs);
  const items=(arr)=>arr.map(([label,bytes])=>`<div class="cost"><span translate="no">${esc(label)}</span><b>${gb(bytes)}</b></div>`).join("");
  const parts=[...plan.files,...plan.tools.map(t=>[t.label,t.bytes])];
  if(plan.disk.archive)parts.push(["ComfyUI",plan.disk.archive]);
  if(plan.disk.vc)parts.push(["Visual C++",plan.disk.vc]);
  if(plan.disk.rocm)parts.push(["PyTorch · ROCm",plan.disk.rocm]);
  const content=[];
  if(parts.length) content.push(`<h3>需要下載 · ${parts.length} 個檔案</h3>`+items(parts));
  if(plan.keep.size)content.push(`<h3>保留並核對 · ${plan.keep.size} 個檔案</h3>`+items([...plan.keep]));
  if(plan.extras.length)content.push("<h3>工具與環境</h3><ul>"+plan.extras.map(s=>"<li>"+esc(s)+"</li>").join("")+"</ul>");
  if((!chk.comfy.ok||pick.maintain) && chk.components?.length){
    const note={add:"新增",update:"更新",protected:"保留",local:({copy:"另存",update:"備份後更新"})[pick.conflicts]||"保留"};
    content.push("<details><summary>隨附檔案 · "+chk.components.length+" 項</summary>"+
      chk.components.map(x=>'<div class="cost"><span translate="no">'+esc(x.id)+'</span><span>'+note[x.action]+'</span></div>').join("")+"</details>");
  }
  if(!chk.comfy.ok||pick.maintain)content.push("<p>範例工作流程：AI 改寫需要 Qwen 2.1 和本機助手；局部重繪請自備原圖與遮罩。Highres Boost 為選配，預設不啟用。</p>");
  if(plan.disk.retained)content.push(`<p>展開後約 ${gb(plan.disk.final)}，另有約 ${gb(plan.disk.retained)} 的安裝檔，使用後留在資料位置的「待刪除」。</p>`);
  if(plan.blockers.length)content.push(...plan.blockers.map(b=>`<div class="warnbox">${esc(b)}</div>`));
  F("installPlan").innerHTML=content.join("")||"<p>沒有新檔案需要下載。</p>";
}

// ---------------------------------------------------------------- 4. 安裝
async function backToChoices(){
  if(!scan || !pick.data){go(0);return;}
  F("nextBtn").disabled=true;
  F("prevBtn").disabled=true;
  try {
    chk=await api("/api/setup/check",{json:chosen()});
    if(pick.data==="new"&&chk.data?.valid){
      pick.data="manual";pick.dataManual=chk.data.path;
      chk=await api("/api/setup/check",{json:chosen()});
    }
    if(!placesReady()){go(1);return;}
    review=false;go(2);
  } catch(e){F("navHint").textContent=e.message;}
  finally{F("prevBtn").disabled=F("nextBtn").disabled=false;if(page===2)updateActions();}
}
function beginVerification(){
  if(!chk?.comfy.ok || !confirm("逐一核對這個位置已安裝的清單檔案。可能需要幾分鐘，不下載、不移動也不刪除檔案。開始檢查？"))return;
  verifyOnly=true;
  go(3);
}
function offerRepair(st) {
  for(const item of st.items.filter(i=>i.file&&i.rel)){
    const row=Array.from(F("items").children).find(r=>r.dataset.key===item.key);
    if(!row)continue;
    const box=document.createElement("div");
    box.className="fileAction row wrap";
    const copy=document.createElement("button");
    copy.type="button";copy.textContent="複製原檔位置";
    copy.onclick=async()=>{
      try{await navigator.clipboard.writeText(item.file);copy.textContent="已複製";}
      catch{copy.textContent="請選取上方路徑";}
    };
    box.append(copy);
    const info=document.createElement("details");
    const text=document.createElement("summary");text.textContent="查看路徑與核對結果";
    info.className="verificationNote";
    info.append(text,item.error||item.file);
    row.append(info);
    if(item.restore_bytes){
      const button=document.createElement("button");
      button.type="button";button.textContent="保留原檔並修復 · "+gb(item.restore_bytes);
      button.onclick=async()=>{
        if(!confirm("只修復這個檔案？\n"+item.file+"\n會下載 "+gb(item.restore_bytes)+"。核對成功才換入，原檔在同一資料夾保留為 .bak。請先停止使用這個模型。"))return;
        button.disabled=true;
        try{
          const target=st.request?.data_root?{data_root:st.request.data_root,comfy_dir:st.request.comfy_dir,data_mode:st.request.data_mode}:chosen();
          await api("/api/setup/run",{json:{...target,only:"restore",rel:item.rel,keep_original:true},timeout:0});
          verifyOnly=true;
          go(3,true);
          F("runTitle").textContent="修復單一檔案";
          F("runHint").textContent="新檔案核對成功後才會換入，原檔會保留。";
        }catch(e){F("navHint").textContent=e.message;button.disabled=false;}
      };
      box.append(button);
    }
    row.insertBefore(box,info);
  }
}
function showVerification(st){
  F("runPhase").hidden=true;
  const items=st.items.filter(i=>i.key.startsWith("verify/"));
  const passed=items.filter(i=>i.status==="verified").length;
  const invalid=items.filter(i=>i.status==="error");
  F("runTitle").textContent=st.cancelled?"已停止檢查":st.problems.length||invalid.length?"有檔案需要處理":passed?"檔案檢查完成":"找不到可核對的清單檔案";
  F("packResults").innerHTML=`<p>通過 ${passed} 個檔案，${invalid.length} 個待處理。沒有更動原檔。</p>`;
  F("runHint").textContent="只檢查已安裝的標準檔案，不判定自訂權重或節點能否使用。";
  F("nextBtn").disabled=false;
  F("nextBtn").textContent="回到功能選擇";
  F("prevBtn").hidden=true;
  F("navHint").textContent="";
  F("itemDetails").open=!!invalid.length;
  if(st.request?.only==="restore"){
    const file=st.items.find(i=>i.backup);
    F("runTitle").textContent=file?"單檔修復完成":st.cancelled?"已取消修復":"未完成修復";
    F("packResults").textContent=file?"原檔保留在："+file.backup:"尚未換入新檔案。";
    F("runHint").textContent="其他檔案沒有變更。";
    F("itemDetails").open=true;
  }
}
async function retryPlan(reviewOnly=false){
  if(checking)return;
  if(!record||!scan){
    go(0);F("navHint").textContent="找不到原安裝清單，請重新選擇用途。";return;
  }
  checking=true;
  const seq=++runSeq;
  F("prevBtn").disabled=F("nextBtn").disabled=true;
  F("navHint").textContent="重新確認原本的位置與下載清單…";
  try{
    const r=record;
    const request={...r};
    let result=await api("/api/setup/check",{json:request});
    if(seq!==runSeq)return;
    if(request.data_mode==="new"&&result.data.valid){
      request.data_mode="reuse";
      result=await api("/api/setup/check",{json:request});
    }
    if(seq!==runSeq)return;
    autoRequirements.clear();routeProblem="";pick.conflicts="keep";
    Object.assign(pick,restorePlan(request),{triton:request.triton===true});
    if(request.use_tela && request.use_tela!==result.packs.find(p=>p.id==="tela")?.alternative?.name) reviewOnly=true;
    if(!result.comfy.ok)pick.comfy="new";
    route(!!r.guided);
    chk=result;
    if(!placesReady()){go(1);return}
    const unknown=request.packs.filter(k=>!planPacks(result).some(p=>p.id===k));
    if(unknown.length){
      for(const k of unknown)pick.packs.delete(k);
      go(2);F("navHint").textContent="部分功能已改版，請重新確認選擇。";return;
    }
    if(reviewOnly||blocked()){review=!!reviewOnly&&!blocked();go(2);return}
    go(3);
  }catch(e){F("navHint").textContent=e.message}
  finally{checking=false;F("prevBtn").disabled=false;if(page===0||finished&&page===3)F("nextBtn").disabled=false}
}
async function startRun(resume=false) {
  finished = false;
  failedRun = false; manualRetry=false;
  F("itemDetails").open=true;
  F("items").replaceChildren();
  F("log").textContent="";
  F("overall").hidden=true;
  F("runPhase").hidden=false;
  F("runPhase").textContent="準備中…";
  F("runHint").textContent=verifyOnly?"逐一核對 SHA-256，原檔不會被改動。":"可暫停，已下載的部分會保留。";
  F("cancelBtn").textContent=verifyOnly?"停止檢查":"暫停安裝";
  usable = false;
  F("nextBtn").disabled = true;
  F("nextBtn").textContent = verifyOnly?"檢查中…":"安裝中…";
  F("cancelBtn").hidden = false;
  F("background").hidden=!tauri?.core;
  F("background").onclick=()=>tauri.core.invoke("hide_window");
  F("cancelBtn").disabled = false;
  F("skipBtn").hidden = true;
  F("prevBtn").hidden = true;
  F("navHint").textContent = "";
  F("runTitle").textContent = verifyOnly?"檢查已安裝的檔案":"正在安裝所選功能";
  // 正式畫面裡重新打開、安裝本來就在跑：scan 可能沒有（檢查失敗），不用再送一次，直接接著看進度
  ++runSeq;
  F("packResults").replaceChildren();
  F("problems").replaceChildren();
  if(!resume&&!verifyOnly&&(!scan||!pick.packs||!chk||blocked())){
    go(chk&&pick.packs?2:0);return;
  }
  if (scan && !resume) {
    try {
      if(verifyOnly){
        await api("/api/setup/run",{json:{...chosen(),only:"verify"},timeout:0});
      }else{
        const key=buildPlan(chk,pick.packs).civ ? F("wizCivitaiKey").value.trim() : "";
        const alt=pick.packs.has("tela")&&!pick.standardTela&&chk.packs.find(p=>p.id==="tela")?.alternative;
        const plan={...chosen(),packs:[...pick.packs],guided,triton:!!pick.triton,
          maintain:!!pick.maintain,change_environment:changeEnvironment(),...(alt?{use_tela:alt.name}:{})};
        record=plan;
        await api("/api/setup/run", { json: { ...plan, ...(pick.maintain?conflictConsent():{}), ...(key ? {civitai_key:key} : {}) },timeout:0 });
        store.set("installPending",plan);
        if (key && chk?.data) chk.data.has_key = true;
        F("wizCivitaiKey").value = "";
      }
    } catch (e) {
      if (!/已經在安裝/.test(e.message)) {
        F("background").hidden=true;
        // 送不出去（例如路徑填錯）：按鈕換成「重試」，上一步可以回去改
        F("runTitle").textContent = verifyOnly?"無法開始檢查":"安裝還沒完成";
        F("runPhase").innerHTML = `<span class="r zh">${esc(e.message)}</span>`;
        finished = true;
        failedRun = true;
        F("cancelBtn").hidden = true;
        F("prevBtn").hidden = false;
        F("nextBtn").disabled = false;
        F("nextBtn").textContent = verifyOnly?"回到功能選擇":"重試";
        F("navHint").textContent = "沒辦法開始安裝。看一下上面的原因，按「重試」再試一次，或按「上一步」回去改。";
        return;
      }
    }
  }
  clearInterval(poll);
  poll = setInterval(refresh, 1000);
  refresh();
}

F("cancelBtn").onclick = async () => {
  F("cancelBtn").disabled = true;
  try{await api("/api/setup/cancel", { method: "POST" });F("navHint").textContent="正在保存進度…"}
  catch(e){F("cancelBtn").disabled=false;F("navHint").textContent=e.message}
};

const STATUS = { wait:"等待", run:"進行中", done:"完成", existing:"沿用現有", preserved:"保留本機", verified:"核對通過", skip:"已略過", manual:"需確認", error:"失敗", stop:"已停止", warn:"需手動處理" };

// 剩下的時間：「不到 1 分鐘」「15 分鐘」「2 小時 5 分鐘」
function fmtRate(n) {
  if(n<1024)return Math.max(1,Math.round(n))+" B/s";
  if(n<1048576)return Math.round(n/1024)+" KB/s";
  return (n/1048576).toFixed(1)+" MB/s";
}
function fmtEta(s) {
  if (s < 60) return "不到 1 分鐘";
  const m = Math.round(s / 60);
  return m < 60 ? `${m} 分鐘` : `${Math.floor(m / 60)} 小時 ${m % 60} 分鐘`;
}

// 總進度：已下載／總共、速度、大約剩多久（解壓縮、安裝這些沒有大小的步驟不算在裡面）
function renderOverall(st) {
  const o = st.overall, box = F("overall");
  if (!o || !o.total) { box.hidden = true; return; }
  const pct = Math.min(100, (100 * o.done) / o.total);
  const bits = [`<b>總進度</b> <span>${fmtBytes(o.done)} / ${fmtBytes(o.total)}（${pct.toFixed(0)}%）</span>`];
  if (st.running && o.speed > 0) bits.push(`<span>速度</span> <span>${fmtRate(o.speed)}</span>`);
  if (st.running && o.eta != null) bits.push(`<span>大約還要</span> <span>${fmtEta(o.eta)}</span>`);
  box.hidden = false;
  F("overallText").innerHTML = bits.join("<span class=\"muted\">・</span>");
  F("overallBar").style.width = `${pct.toFixed(1)}%`;
}

// 保留同一筆下載的按鈕，避免每秒更新時吃掉點擊和鍵盤焦點。
function renderItems(items) {
  const list=F("items");
  const old=new Map(Array.from(list.children,row=>[row.dataset.key,row]));
  for(const [i,it] of items.entries()){
    const key=it.key||String(i);
    let row=old.get(key);
    if(!row){
      row=document.createElement("div");
      row.dataset.key=key;
      row.innerHTML='<span class="name"></span><span class="bar"><i></i></span><span class="num"></span><div class="route" hidden><span class="route-info"></span><div class="route-actions"></div></div><span class="hintmsg" hidden></span><span class="errmsg" hidden></span>';
    }
    old.delete(key);
    if(list.children[i]!==row)list.insertBefore(row,list.children[i]||null);
    const put=(sel,value)=>{const node=row.querySelector(sel);node.hidden=!value;if(node.textContent!==(value||""))node.textContent=value||"";};
    row.className="it "+it.status;
    put(".name",it.label);
    const active=it.status==="run";
    const pct=it.total?Math.min(100,100*it.done/it.total):active&&it.done?50:0;
    row.querySelector("i").style.width=pct.toFixed(1)+"%";
    const amount=it.unit==="%"?it.done+"%":it.total?fmtBytes(it.done)+" / "+fmtBytes(it.total):it.done?fmtBytes(it.done):"…";
    put(".num",active?amount:STATUS[it.status]||it.status);
    put(".hintmsg",active&&it.hint);
    put(".errmsg",it.file ? "內容或大小與標準版本不同，原檔已保留。" : it.error);
    const m=it.status==="error"&&it.manual;
    const previous=row.querySelector(".manual-model");
    if (!m) previous?.remove();
    else if (previous?.dataset.path!==m.path) {
      previous?.remove();
      const panel=document.createElement("details");
      panel.className="manual-model";panel.dataset.path=m.path;
      const summary=document.createElement("summary");
      summary.textContent="手動補這個檔案";
      const hint=document.createElement("div");
      hint.textContent="用下方網址下載同一版本，保留原檔。等安裝停止後，把副本存到指定位置（含 .part），再按「重試」。核對通過才會自動改名；不符會移除暫存副本。分片不能混用其他版本。";
      panel.append(summary,hint);
      for (const [label,value] of [["下載網址",m.url],["暫存完整路徑",m.path],["SHA256",m.sha256]]) {
        const line=document.createElement("div"),copy=document.createElement("button");
        copy.type="button";copy.className="akey sm";copy.textContent="複製"+label;
        copy.onclick=async()=>{
          try { await navigator.clipboard.writeText(value);copy.textContent="已複製"+label; }
          catch { copy.textContent="請選取右側文字複製"; }
        };
        line.append(copy,value);panel.append(line);
      }
      panel.append("檔案大小："+m.size+" 位元組");
      row.append(panel);
    }
    const route=row.querySelector(".route");
    route.hidden=!(active&&(it.source||it.source_note));
    if(route.hidden)continue;
    const details=[it.source,it.rate>0?fmtRate(it.rate):"",it.switch_to?"準備切換至 "+it.switch_to:it.source_note];
    if(it.rate>=1024&&it.total>it.done&&!it.source_note)details.push("約 "+fmtEta(Math.ceil((it.total-it.done)/it.rate)));
    put(".route-info",details.filter(Boolean).join(" · "));
    const actions=row.querySelector(".route-actions");
    const targets=(it.sources||[]).filter(host=>host!==it.source);
    const signature=JSON.stringify(targets);
    if(actions.dataset.hosts!==signature){
      actions.dataset.hosts=signature;
      actions.replaceChildren();
      for(const host of targets){
        const btn=document.createElement("button");
        btn.type="button";btn.className="akey sm";
        btn.textContent="改用 "+(host==="www.modelscope.cn"?"魔搭":host);
        btn.title="從 "+host+" 續傳這個檔案";
        btn.onclick=async()=>{
          btn.disabled=true;
          try{await api("/api/setup/source",{json:{key,host}});}
          catch(e){alert(e.message);}
          finally{btn.disabled=false;}
        };
        actions.append(btn);
      }
    }
    for(const b of actions.children)b.disabled=!!it.switch_to;
  }
  for(const row of old.values())row.remove();
}

// 只詢問相同站點已經在線的引擎；新安裝、改位置或斷線必須保留「待確認」。
async function checkLoaded(st){
  const checks={moss_v4:"moss",moss_cut:"moss",h3_hq:"h3"};
  if(!inMain||st.cancelled||!scan?.current||!samePath(st.request?.data_root,scan.current.data_root)
     ||!samePath(st.request?.comfy_dir,scan.current.comfy_dir))return;
  await Promise.all((st.checked_packs||[]).map(async p=>{
    if(!checks[p.id]||p.missing?.length)return;
    try {
      const r=await api("/api/models/dependencies",{json:{family:checks[p.id],pack:p.id},timeout:5000});
      if(!Array.isArray(r.issues)||r.issues.some(i=>i.status==="unknown"))return;
      if(!r.issues.length){
        if(!p.issues?.length)p.state="loaded";
        return;
      }
      const msg=r.issues.some(i=>i.status==="h3hq")?"缺少 H3 放大節點，請到環境健檢補裝。":
        r.issues.some(i=>i.status==="version")?"請更新 SnapRef Moss 節點並重開繪圖引擎。":
        r.issues.some(i=>i.rel==="matting/onnxruntime")?"去背需要 onnxruntime。請在繪圖引擎的 Python 環境補裝。":
        "目前的引擎尚未載入所需檔案或節點。請先重新啟動引擎，再到環境健檢確認。";
      p.next=msg;
      p.state="manual";
    }catch{ /* 首次安裝或引擎已離線：由主畫面接手。 */ }
  }));
}

async function refresh() {
  let st;
  const seq=runSeq;
  try { st = await api("/api/setup/status"); } catch { if(seq===runSeq)F("navHint").textContent="連線中斷，正在重新取得進度…";return; }
  if(seq!==runSeq||page!==3||finished)return;
  if(["verify","restore"].includes(st.request?.only))verifyOnly=true;
  else if(st.request)record=st.request;
  F("itemDetails").hidden=!st.items.length;
  F("itemSummary").textContent="逐項進度 · "+st.items.filter(i=>["done","verified","existing","preserved"].includes(i.status)).length+" / "+st.items.length;
  if(st.running)F("navHint").textContent="";
  F("runPhase").innerHTML = `<span class="zh">${esc(st.phase || (st.finished?"檢查安裝狀態":"準備下載"))}</span>`;
  renderOverall(st);
  renderItems(st.items);
  F("log").textContent = st.log.join("\n");
  F("problems").innerHTML = st.problems.filter(p=>!st.items.some(i=>i.file&&p.startsWith(i.rel+"："))).map((p) => `<div class="warnbox">${esc(p)}</div>`).join("");
  if (st.finished && !st.running) {
    clearInterval(poll);
    finished = true;
    F("cancelBtn").hidden = true;
    F("background").hidden=true;
    F("cancelBtn").disabled = false;
    offerRepair(st);
    if(verifyOnly){showVerification(st);return;}
    F("runPhase").textContent="正在確認引擎能否讀取…";
    await checkLoaded(st);
    if(seq!==runSeq||page!==3)return;
    F("runPhase").hidden=true;
    usable=st.can_enter??!st.problems.some(p=>/暫時不能開始使用/.test(p));
    const results=st.checked_packs||[];
    const unresolved=st.items.filter(i=>["error","warn","manual"].includes(i.status)||i.status==="skip"&&/未就緒|外部 Python|失敗/.test([i.error,i.label].join(" ")));
    const needsHelp=p=>p.state==="manual"||p.state==="incomplete"||p.missing?.length||p.issues?.length;
    const label=id=>setupPackTitle(id,chk&&planPacks(chk).find(p=>p.id===id)?.label);
    F("packResults").innerHTML=results.map(p=>{
      const state=p.missing?.length?"尚缺 "+p.missing.length+" 個檔案":p.state==="manual"?p.next:needsHelp(p)?"需要處理":p.state==="loaded"?"引擎已辨識":p.state==="checked"?"已核對":p.next||"檔案已備齊，待引擎確認";
      return `<div class="cost"><b>${esc(label(p.id))}</b><span>${esc(state)}</span></div>`;
    }).join("");
    if(!st.problems.length && unresolved.length){
      F("problems").innerHTML=unresolved.map(i=>`<div class="warnbox">${esc(i.error||i.label)}</div>`).join("");
    }
    failedRun=!usable || !!st.cancelled || st.problems.length>0 || !!unresolved.length || results.some(needsHelp);
    manualRetry=!st.cancelled && (unresolved.length>0||results.some(p=>p.state==="manual")) &&
      !results.some(p=>p.missing?.length) && unresolved.every(i=>i.status==="manual"||i.status==="warn");
    F("skipBtn").textContent="先進入繪匣";
    F("runTitle").textContent=st.cancelled?"安裝已暫停":failedRun?"還有項目需要處理":results.some(p=>!["checked","loaded"].includes(p.state))?"檔案已備齊，待引擎確認":"安裝與檢查完成";
    F("nextBtn").disabled=false;
    F("nextBtn").textContent=failedRun?(st.cancelled?"繼續安裝":manualRetry?"調整選項":"重試缺件"):"開啟繪匣";
    F("skipBtn").hidden=!(failedRun && usable);
    F("prevBtn").hidden=!failedRun||manualRetry;
    F("itemDetails").open=failedRun&&!manualRetry;
    if(manualRetry&&results.some(p=>p.state==="manual")&&!results.some(p=>p.missing?.length)){
      F("problems").innerHTML=st.problems.filter(msg=>!unresolved.some(i=>i.error===msg)).map(msg=>'<div class="warnbox">'+esc(msg)+'</div>').join("");
    }
    F("runHint").textContent=st.cancelled?"完成的檔案已保留。":failedRun?"已完成的項目會保留，不需要全部重裝。":"請在主畫面確認所選功能可用。";
    F("navHint").textContent=failedRun&&!usable?"繪圖環境尚未準備好。":"";
    F("body").scrollTop=0;
  }
}

async function finish() {
  F("nextBtn").disabled = true;
  const packs=record?.packs||[...(pick.packs||[])];
  store.set("verifyPacks",packs);
  if(!failedRun)store.set("installPending",null);
  let r;
  try {
    r = await api("/api/setup/finish", { method: "POST" });
  } catch (e) {
    F("navHint").textContent = e.message;
    F("nextBtn").disabled = false;
    return;
  }
  F("runTitle").textContent = r.action === "restart" ? "重新啟動中…" : "開啟主畫面中…";
  // 伺服器換成正式畫面要一兩秒：等 /api/state 回應再換頁
  for (let i = 0; i < 120; i++) {
    await new Promise((res) => setTimeout(res, 500));
    try {
      const x = await fetch("/api/state", { cache: "no-store" });
      if (x.ok) {
        const id=packs.includes("moss_v4")?"moss_v4":packs.find(k=>k.startsWith("lite_"));
        const recipe=chk && miniRecipes(chk).find(x=>packs.includes(x.id));
        if(!failedRun && recipe && !id && !store.get("form",{}).model)
          store.set("miniStarter",recipe.assets.map(([path])=>path.split("/").pop()));
        if(!failedRun && id && !store.get("form",{}).model && !chk?.data?.valid)store.set("starter",id);
        location.href = "/"; return;
      }
    } catch { /* 伺服器還在切換 */ }
  }
  F("navHint").textContent = "主畫面一直沒有開好，請關掉程式再開一次。";
}

// 正式畫面裡打開、而且已經在安裝中：直接跳到進度頁
function start() {
  return loadScan().then(async () => {
    const st = await api("/api/setup/status").catch(() => null);
    const saved=(st?.request?.packs?st.request:null)||st?.pending||(!st?.finished?store.get("installPending",null):null);
    if(saved?.data_root&&saved?.comfy_dir&&Array.isArray(saved.packs)){
      record=saved;
      F("continueSetup").hidden=false;
      F("continueSetup").textContent="接續上一次安裝 · "+saved.packs.length+" 項　→";
      F("continueSetup").onclick=()=>retryPlan(true);
    }
    if(st?.running){
      if(["verify","restore"].includes(st.request?.only))verifyOnly=true;
      else if(st.request)record=st.request;
      else if("request" in st)record=null;
      go(3,true);
    } else if(location.hash==="#resume"&&record&&scan){
      await retryPlan(true);
    } else if (scan && (jumpModels || autoStart)) {
      autoStart=false;
      if (!pick.data || pick.data==="manual" || pick.comfy==="manual") {jumpModels=false;go(1);return;}
      autoPlaces=true;
      go(1);
    }
  });
}
start();
