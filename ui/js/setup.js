// 第一次啟動精靈（也是「安裝與修復」）：檢查電腦 → 資料與 ComfyUI 位置 → 生圖模型 → 安裝。後端是 src-tauri\src\setup.rs
import { $, $$, api as baseApi, store, fmtBytes, debounce } from "./util.js";
import {setupViewer} from "./setup-showcase.js";
import {gallery,restorePlan} from "./setup-studio.js";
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
const requestedPack = location.hash.startsWith("#models/") ? location.hash.slice(8) : "";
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

let guided=!inMain,review=false,autoPlaces=false,record=null,checking=false,runSeq=0;
function route(value){
  guided=value;
  document.body.classList.toggle("simple",guided);
  F("easy").setAttribute("aria-pressed",String(value));
  F("expert").setAttribute("aria-pressed",String(!value));
  F("machine").open=!guided;
  const labels=guided?["開始","創作用途","確認安裝","安裝與驗收"]:["檢查電腦","位置與環境","選擇模型","安裝與驗收"];
  $$(".step").forEach((n,i)=>{n.lastChild.textContent=labels[i]});
  if(page===0)F("nextBtn").textContent=guided?"選擇創作用途 →":"設定安裝位置 →";
}
F("easy").onclick=()=>route(true);
F("expert").onclick=()=>route(false);
F("toggleRoute").onclick=()=>{
  route(!guided);pick.lite=guided;review=false;renderModels();
  if(!guided)autoScan();
  F("body").scrollTop=0;
};
route(guided);
function lamp(n){
  $$(".step").forEach((s,i)=>{s.classList.toggle("on",i===n);s.classList.toggle("done",i<n)});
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
  $$(".step").forEach((s) => {
    s.classList.toggle("on", +s.dataset.s === n);
    s.classList.toggle("done", +s.dataset.s < n);
  });
  F("prevBtn").hidden = n === 0 || n === 3;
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
  if (n === 2) { renderModels(); if(!guided)autoScan(); }
  if (n === 3) startRun(resume);
}
F("prevBtn").onclick = () => {
  if(page===2&&review){review=false;go(2);return}
  if(page===3&&(!chk||!pick.packs)){go(scan?1:0);return}
  go(page===2&&guided?0:page-1);
};
F("nextBtn").onclick = () => {
  if (page === 0 && !scan) return;
  if(page===0&&guided){
    autoPlaces=!!pick.data&&pick.data!=="manual"&&pick.comfy!=="manual"&&!(pick.data==="new"&&(scan.data.length||scan.current));
    go(1);return;
  }
  if(page===2){
    if(blocked())return;
    if(!review){review=true;go(2);return}
    if(!pick.packs.size&&!confirm("這次只安裝環境，不下載繪圖模型。確定繼續？"))return;
  }
  if(page===1&&(!placesReady()||checking))return;
  if (page === 2 && pick.data === "new" && (scan.current || scan.data.length) &&
      !confirm("你選擇建立空白圖庫，舊資料不會搬移或刪除。確定要全新開始，而不是沿用原資料嗎？")) return;
  if (page === 3) {
    if (!finished) return;
    if (failedRun) retryPlan(); // 有失敗或停止：用剛才的選擇再跑一次（已經下載的不會重抓）
    else finish();
    return;
  }
  go(page + 1);
};
F("skipBtn").onclick = () => { if (finished && usable) finish(); };

// ---------------------------------------------------------------- 1. 檢查電腦
const gb = (n) => n == null ? "—" : n > 0 && n < 1e8 ? fmtBytes(n) : `${(n / 1e9).toFixed(n >= 1e11 ? 1 : 2)} GB`;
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

async function loadScan() {
  scan = null;
  scanHint = "正在檢查這台電腦…";
  F("sysScreen").textContent = "正在檢查這台電腦…";
  F("sysWarn").innerHTML = "";
  if (page === 0) { F("nextBtn").disabled = true; F("navHint").textContent = scanHint; }
  try {
    scan = await api("/api/setup/scan", { timeout: 240000 }); // 會掃每顆硬碟找舊的安裝，硬碟大時可能很久（最多等 4 分鐘）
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
  F("quickSystem").textContent=[gpus[0]?.name||"未找到可用顯示卡",gpus[0]?.vram_mb?Math.round(gpus[0].vram_mb/1024)+" GB 顯示記憶體":"",scan.lite?.ram?Math.round(scan.lite.ram/2**30)+" GB 記憶體":"",scan.current||scan.data.length?"偵測到已有圖庫":""].filter(Boolean).join("　·　");
  if (page === 0) { F("nextBtn").disabled = false; F("navHint").textContent = ""; } // 檢查完了才能按「下一步」
}
// 網路（net.js）：一打開就測一次，連不上的來源先講清楚（大陸使用者要開梯子）
mountNet(F("netBox"), { autoTest: true });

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
// 官方免安裝版比生圖站要的新版舊（setup.rs comfy_upgradable）：安裝時會自動升級
const oldNote = (c) => c.comfy.upgrade_to
  ? `<div class="muted sm">⬆ 開始安裝時會把這份 ComfyUI 從 ${esc(c.comfy.version)} 升級到 ${esc(c.comfy.upgrade_to)}（包含 MiniMax H3 圖片支援；模型、圖片、外掛不動，換掉的檔會備份）</div>`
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
    ["AI 改寫節點", yes(c.node)],
    ["llama.cpp（AI 改寫用）", yes(c.llama, "已經有了", vulkan ? "勾「AI 改寫」會下載 Vulkan 版，約 40MB" : "勾「AI 改寫」會下載約 0.8GB")],
    ["反推模型", yes(c.tagger, "已經有了", "會下載約 1.2GB")],
    isLinux() ? null : ["Visual C++ 執行階段", yes(c.vcredist, "已經有了", "會下載約 18MB 並安裝（會跳出系統確認視窗）")],
    ["影音工作台工具（Node.js、ffmpeg）", yes(c.studio_tools, "已經有了", "勾「影音工作台」會下載約 150MB")],
    ["ComfyUI 工作流程", yes(!c.workflows_missing, "已經有了", `會放入 ${c.workflows_missing} 個`)],
    c.loras_bundled ? ["程式附帶的畫風 LoRA", yes(!c.loras_missing, "已經有了", `會放入 ${c.loras_missing} 個`)] : null,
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
const packDone = (p) => p.id !== "moss_cut" && !p.missing.missing && p.tool;
const wanted = (p) => packDone(p) || pick.packs.has(p.id);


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
  if (p.id==="moss_cut" && !p.missing.missing) return '<span class="sm">去背權重已在，仍可勾選檢查或補裝受管 Python 的 onnxruntime。</span>';
  if (p.id==="h3_hq" && packDone(p)) return '<span class="sm">放大權重已在，請到環境健檢確認二次取樣節點。</span>';
  const moss = ["moss","moss_v4"].includes(p.id) && chk.comfy.moss_problem ? `<div class="st-err sm">⚠ ${esc(chk.comfy.moss_problem)}</div>` : "";
  if (packDone(p)) return moss ? `<span class="st-ok">✓ 模型檔已經有了</span>${moss}` : `<span class="st-ok">✓ 已經有了</span>`;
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
  if (m.civitai) s += `<span>${(chk.data.has_key || F("wizCivitaiKey").value.trim()) ? `（其中 ${m.civitai} 個來自 Civitai）` : `（其中 ${m.civitai} 個來自 Civitai，要先填 API key）`}</span>`;
  return s;
}

function renderModels() {
  F("locationSummary").innerHTML = `<b>本次使用的位置</b><p>${chk.data.valid ? "沿用圖庫與設定" : "建立空白圖庫"}：<span class="path" translate="no">${esc(chk.data.path)}</span></p>
    <p>${chk.comfy.ok ? "沿用 ComfyUI 與模型" : "下載新的 ComfyUI"}：<span class="path" translate="no">${esc(chk.comfy.path)}</span></p>
    <p class="muted sm">資料留在原位置，下面只補勾選項目缺少的檔案；確認位置後再開始。</p>`;
  F("wizCivitaiSaved").textContent = chk.data.has_key ? "這個資料位置已儲存金鑰；留空即可沿用。" : "尚未儲存 Civitai 金鑰；沒有金鑰也可以繼續安裝其他項目。";
  F("wizCivitaiKey").oninput = renderModels;
  const packs = chk.packs.filter(p => !p.id.startsWith("lite_")), basic = chk.basic_packs;
  // 沒有能用的顯示卡：預設全不選，免得白下載好幾十 GB（沿用老手的 ZLUDA／DirectML 版就照常：舊 A 卡靠它們也能畫）
  // 選「用我自己的 ComfyUI」也照常（生圖站不會替它加 --cpu）
  const cpu = chk.variant === "cpu" && !chk.gpu.own && !(chk.comfy.ok && ["zluda", "directml", "rocm", "xpu"].includes(chk.comfy.backend));
  // 低配（顯存 8GB 以下、記憶體 16GB 以下）：基本版裡的 Qwen、MOSS 模型很大，預設只裝動漫（Anima）
  // 只在首次進入時預選；改路徑、返回上頁或切換介面都沿用原選擇。
  const reuse = !!chk.data.valid;
  if (!pick.packs) {
    const target = [...packs,...miniRecipes(chk)].find(p => p.id === requestedPack);
    pick.lite = guided && !target;
    pick.packs = new Set(target ? [target.id, target.requires].filter(Boolean) : pick.lite&&!cpu ? ["lite_anima"] : []);
  }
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
  renderStudio(cpu);
  miniPanel(chk,pick.packs,pick.lite,review);
  const accelOk = !isLinux() && chk.variant==="nvidia" && !chk.gpu.legacy && !pick.external && !pick.python;
  if(!accelOk) pick.triton=false;
  F("accelRow").hidden = !accelOk || (pick.lite && !pick.triton);
  F("wantTriton").checked = !!pick.triton;
  F("wantTriton").onchange=e=>{pick.triton=e.target.checked;renderModels();};
  F("modelOpts").hidden = !!pick.lite;
  const label = Object.fromEntries(packs.map((p) => [p.id, p.label]));
  const detail = (p) => {
    const files = p.missing.parts || [];
    if (!files.length) return "";
    return `<details class="sm" style="margin:0 0 10px 2rem;overflow-wrap:anywhere"><summary>查看待下載的 ${files.length} 個檔案</summary>${files.map(([rel,bytes])=>`<div translate="no">${esc(rel)} · ${gb(bytes)}</div>`).join("")}</details>`;
  };
  const row = (p) => `<label class="opt"><input type="checkbox" data-pack="${esc(p.id)}"${wanted(p) ? " checked" : ""}${packDone(p) ? " disabled" : ""}>
    <div><b>${esc(p.label)}</b>${p.requires ? ` <span class="muted sm">要先有：</span><span class="muted sm">${esc(label[p.requires])}</span>` : ""}
    <div class="muted sm">${esc(p.desc)}</div><div class="sm">${packLine(p)}</div></div></label>${detail(p)}`;
  F("modelOpts").innerHTML = (cpu ? `<div class="warnbox">這台電腦沒有能用的顯示卡（ComfyUI 會用 CPU 跑）：生圖模型預設全不選，免得白下載好幾十 GB。想試試 CPU 畫圖可以自己勾，畫一張要好幾分鐘。</div>` : "") +
    ltxNote() + nineNote() +
    `<div class="lbl">基本版：三種畫風的生圖功能</div>` + packs.filter((p) => basic.includes(p.id)).map(row).join("") +
    `<div class="lbl" style="margin-top:6px">其他功能與選配</div>` + packs.filter((p) => !basic.includes(p.id) && (!miniRecipes(chk).length || !isMini(p.id))).map(row).join("");
  if (F("ltxDel")) F("ltxDel").onclick = removeLtx;
  if (F("nineDel")) F("nineDel").onclick = removeNine;
  $$("#modelOpts input[data-pack]").forEach((c) => (c.onchange = () => {
    const id = c.dataset.pack;
    if (c.checked) {
      pick.packs.add(id);
      const req = packs.find((p) => p.id === id).requires;
      if (req) pick.packs.add(req);
    } else {
      pick.packs.delete(id);
      for (const p of packs) if (p.requires === id) pick.packs.delete(p.id);
    }
    renderModels();
  }));
  // 快速鈕：目前勾的剛好是哪一組就按下去（基本版都裝齊時「基本版」跟「全不選」一樣，只亮前面那顆）
  const ids = packs.filter((p) => !packDone(p)).map((p) => p.id);
  const now = ids.filter((id) => pick.packs.has(id)).sort().join();
  const sets = { basic: ids.filter((id) => basic.includes(id)), full: ids.filter(id => !packs.find(p => p.id === id).optional), none: [], anima: ids.filter((id) => id === "anima") };
  const lit = pick.lite ? "lite" : [...pick.packs].some(k=>k.startsWith("lite_")||k.startsWith("mmr_"))?"custom":ids.length ? ["basic", "full", "none", "anima"].find((k) => sets[k].sort().join() === now) : null;
  $$("#packQuick [data-set]").forEach((b) => { const on = b.dataset.set === (lit || "custom"); b.classList.toggle("on", on); b.setAttribute("aria-pressed", on); });
  // 「全不選的話…」只在什麼都沒勾時顯示；Civitai 那句只跟自訂清單的 LoRA 有關，量身精簡不顯示
  F("packNote").hidden = !!pick.lite;
  F("packNoteNone").hidden = pick.packs.size > 0;
  diskWarn();
  renderPlan();
  updateActions();
}

function renderStudio(cpu){
  const small=pick.small??(!!scan.lite?.lite||!scan.lite?.vram_mb);
  const chosen=pick.packs;
  const selected=planPacks(chk).filter(p=>chosen.has(p.id));
  const cards=F("studioGallery"),summary=F("studioReview");
  F("advancedTools").hidden=guided||review;
  cards.hidden=!guided||review;
  summary.hidden=!review;
  F("toggleRoute").hidden=review;
  F("toggleRoute").textContent=guided?"進階設定":"回到輕鬆模式";
  F("purposeTitle").textContent=review?"確認你的創作工具":guided?"想用繪匣做什麼？":"自訂安裝";
  F("planDetails").open=!guided&&!review;
  F("planDetails").hidden=guided&&!review;
  F("diskWarn").hidden=guided||review;
  F("liteOpts").hidden=true;
  lamp(review?2:guided?1:2);
  const retained=selected.filter(p=>guided?!p.id.startsWith("lite_")&&!["joy","pe"].includes(p.id):p.id.startsWith("lite_"));
  const kept=F("keptPacks");
  kept.hidden=!retained.length||review;
  kept.innerHTML="<b>已保留的選擇</b> "+retained.map(p=>`<button type="button" class="akey sm" data-remove="${esc(p.id)}">${esc(p.label)} ×</button>`).join(" ");
  kept.onclick=e=>{
    const id=e.target.closest("[data-remove]")?.dataset.remove;
    if(!id)return;
    chosen.delete(id);for(const p of selected)if(p.requires===id)chosen.delete(p.id);
    renderModels();
  };
  if(guided)cards.after(kept);else F("modelOpts").before(kept);
  if(!cards.hidden){
    cards.innerHTML=gallery(chk.packs,chosen,small,gb,esc);
    if(cpu||scan.lite?.tiny_ram||[...chosen].some(id=>id.startsWith("lite_h3"))&&(!scan.lite?.ram||scan.lite.ram<30*2**30))
      cards.insertAdjacentHTML("afterbegin",`<div class="warnbox">${cpu?"目前只用處理器繪圖，速度較慢，建議先選動漫與插畫。":"記憶體有限，建議先選輕量工具，影片與大型助手稍後再裝。"}</div>`);
    cards.onchange=e=>{
      const t=e.target;
      if(t.type!=="checkbox")return;
      if(t.id==="mossChoice"){
        pick.small=t.checked;
        chosen.delete(t.checked?"lite_moss9":"lite_moss4");
        chosen.add(t.checked?"lite_moss4":"lite_moss9");
      }else if(t.checked&&isMini(t.value))chooseMini(chosen,t.value);
      else if(t.checked)chosen.add(t.value);
      else chosen.delete(t.value);
      renderModels();
      cards.querySelector(t.id?"#mossChoice":'input[value="'+t.value+'"]')?.focus({preventScroll:true});
    };
  }
  if(review){
    const plan=buildPlan(chk,chosen);
    summary.innerHTML=`<div class="receipt"><h3>這次選擇</h3>${selected.map(p=>`<div class="cost"><b>${esc(p.label)}</b><span>${packDone(p)?"已備齊":gb(plan.install.find(x=>x.id===p.id)?.bytes||0)}</span></div>`).join("")||"<p>只安裝環境，不含繪圖模型。</p>"}
    ${pick.triton?"<p>選配：檢查並補裝 Triton（容量另計）</p>":""}
    <h3>安裝位置</h3><p>圖庫與設定　${esc(chk.data.path)}</p><p>繪圖引擎　${esc(chk.comfy.path)}</p>
    ${chk.comfy.upgrade_to?oldNote(chk):selected.some(p=>isMini(p.id))&&chk.comfy.ok&&/^0\.(?:[0-9]|[1-3][0-9]|4[0-4])\./.test(chk.comfy.version||"")?'<div class="warnbox">這份舊版 ComfyUI 可能缺少 MiniMax H3 圖片功能。請用原本的更新工具升級，或變更位置並選自動下載。已裝模型不用重抓。</div>':""}
    <button type="button" id="editPath" class="akey sm">變更位置</button>
    <h3>可用空間</h3>${plan.disk.checks.map(([label,need,free])=>`<p>${esc(label)}　需 ${gb(need)} ／ 可用 ${gb(free)}</p><meter min="0" max="${Math.max(1,free||need)}" value="${need}"></meter>`).join("")}
    <p>共用檔案只計一次，已有的會略過。安裝後會先驗檔，再進入主畫面確認引擎能讀取。</p></div>`;
    F("editPath").onclick=()=>go(1);
  }
}
function blocked(){
  const plan=buildPlan(chk,pick.packs);
  return plan.blockers[0]|| (plan.disk.short.some(([,need,free])=>need>free)?"空間不足，請變更位置或減少選擇。":"") ||
    (guided&&!pick.packs.size?"請選一項用途，或到進階設定只裝環境。":"");
}
function updateActions(){
  if(page!==2)return;
  const why=blocked(),plan=buildPlan(chk,pick.packs);
  F("navHint").textContent=why;
  F("totalChoice").textContent=why?"":pick.packs.size+" 項　約 "+gb(plan.disk.total);
  F("nextBtn").disabled=!!why;
  F("nextBtn").textContent=review?"開始安裝":"確認安裝 →";
  if(why&&!review){
    const b=document.createElement("button");b.className="akey sm";b.type="button";b.textContent="調整安裝位置";b.onclick=()=>go(1);
    F("navHint").append(b);
  }
}

// 每個實體檔與工具只計一次，與後端 missing_in 一致。
function selectedPacks(chk, picked) {
  const seen = new Set();
  return planPacks(chk).filter(p => picked.has(p.id) && !packDone(p)).map(p => {
    if (!p.missing.parts) return p;
    const parts = [...p.missing.parts, [p.id === "studio" ? ":studio" : ":llama", p.missing.tool_bytes]];
    let bytes = 0;
    for (const [key, n] of parts) if (n && !seen.has(key)) { seen.add(key); bytes += n; }
    return {...p, missing:{...p.missing,bytes}};
  });
}

// 2026-10-30 LTX-2.3 退場：以前「影片」包下載的檔還在硬碟上就提醒，按了才刪（伺服器自己重新找，只認那三個檔名）
function ltxNote() {
  const l = chk?.ltx_leftovers;
  if (!l?.files?.length) return "";
  return `<div class="warnbox"><b>舊的 LTX-2.3 影片模型已經不用了</b>：內建影片改成 MiniMax H3（下面的「H3 影片」包）。這台電腦還留著以前下載的 ${l.files.length} 個 LTX 檔，約 ${gb(l.bytes)}：
    <div class="sm muted" translate="no">${l.files.map(esc).join("<br>")}</div>
    <button type="button" class="akey sm" id="ltxDel">刪掉這些舊檔（空出 ${gb(l.bytes)}）</button></div>`;
}
async function removeLtx() {
  const b = F("ltxDel");
  if (!confirm("確定刪掉舊的 LTX-2.3 影片模型？刪掉的檔不會進資源回收筒。")) return;
  b.disabled = true;
  try {
    const r = await api("/api/setup/ltx_remove", { json: chosen() });
    if (r.fails?.length) alert(`有幾個檔刪不掉（可能 ComfyUI 正開著它）：\n${r.fails.join("\n")}`);
    chk = await api("/api/setup/check", { json: chosen() });
    renderModels();
  } catch (e) { b.disabled = false; alert(e.message); }
}

// 2026-12-12 Qwen3.5 9B 退場（使用者：長期有不少負反饋，建議直接刪）：以前下載的 9B 還在就提醒，按了才刪（伺服器只認 setup.rs NINE_B_LEFTOVERS 那幾個檔名）
function nineNote() {
  const l = chk?.nine_b_leftovers;
  if (!l?.files?.length) return "";
  return `<div class="warnbox"><b>舊的 Qwen3.5 9B 語言模型已經停止提供</b>：AI 改寫、生圖助手、漫畫台改用 Qwen4 35B（「AI 改寫、生圖助手」包）。建議把以前下載的 ${l.files.length} 個 9B 檔刪掉，約 ${gb(l.bytes)}；刪掉後沒有 35B 的話，要先勾那一包下載，或在 API 頁接外部模型。
    <div class="sm muted" translate="no">${l.files.map(esc).join("<br>")}</div>
    <button type="button" class="akey sm" id="nineDel">刪掉舊的 9B（空出 ${gb(l.bytes)}）</button></div>`;
}
async function removeNine() {
  const b = F("nineDel");
  if (!confirm("確定刪掉舊的 Qwen3.5 9B？刪掉的檔不會進資源回收筒。")) return;
  b.disabled = true;
  try {
    const r = await api("/api/setup/ltx_remove", { json: { ...chosen(), which: "9b" } });
    if (r.fails?.length) alert(`有幾個檔刪不掉（可能 AI 改寫正載著它：先到生成頁關掉 AI 改寫，或關掉繪匣再刪）：\n${r.fails.join("\n")}`);
    chk = await api("/api/setup/check", { json: chosen() });
    renderModels();
  } catch (e) { b.disabled = false; alert(e.message); }
}

$$("#packQuick [data-set]").forEach((b) => (b.onclick = () => {
  // 選配包（35B、影片）「完整版」也不勾，要自己勾
  const ids = chk.packs.filter((p) => !p.optional && !p.id.startsWith("lite_")).map((p) => p.id);
  const s = b.dataset.set;
  if(s==="custom"||s==="lite"){route(s==="lite");pick.lite=guided;renderModels();return}
  pick.lite = false;
  pick.triton = false;
  pick.packs = new Set(s === "full" ? ids : s === "basic" ? chk.basic_packs : s === "anima" ? ["anima"] : []);
  renderModels();
}));

// 掃描這台電腦已有的模型（model_dirs.rs）：勾選的資料夾加進外部模型清單，再檢查一次「還缺幾個」
// 第一次進到這頁就自動掃（不用自己按）；之後要再掃按按鈕。
// 掃描範圍（2026-11-20 網友回報：「它把我整部電腦在掃描要花很久，而我知道我的模型都放在哪」）：整台電腦，或只掃指定的資料夾。
// 選了什麼記在這台電腦（store），下次開精靈照用；選「只掃指定的資料夾」但還沒加資料夾時不自動掃
let scanTimer = null, scanned = false, scanRunning = false, scanAll = false;
let mdScope = store.get("setup_md_scope", "all") === "dirs" ? "dirs" : "all";
const savedDirs = store.get("setup_md_dirs", []);
let mdDirs = (Array.isArray(savedDirs) ? savedDirs : []).filter((x) => typeof x === "string").reduce(addScanDir, []);
function autoScan() {
  renderScope();
  if (!scanned) { if (mdScope === "all" || mdDirs.length) F("mdScan").onclick(); }
  else if (scanRunning) pollScan(); // 掃到一半跑去上一頁又回來：接著顯示進度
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
  scanned = true;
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
function diskPlan(chk, onPacks, lite = false) {
  const gib = 2 ** 30;
  // 勾選的包還缺多少：後端已經把 llama.cpp 解開後的大小算進「AI 改寫」、Node.js＋ffmpeg 算進「影音工作台」
  const on = onPacks;
  const has = (id) => on.some((p) => p.id === id);
  // N 卡以外：llama.cpp 是 Vulkan 版（壓縮檔約 33MB）；ComfyUI 的 AMD 版解開約 5.8GB、Intel 版約 5.3GB；
  // A 卡換 ROCm 10 PyTorch：下載的檔（約 1.1GB 以上）裝完搬到資料的「待刪除」，ComfyUI 那邊多約 0.6GB
  const v = chk.variant, rocm = chk.rocm10.need ? chk.rocm10.bytes : 0;
  const dataNeed = (chk.tagger || lite ? 0 : 1.3 * gib) + (chk.llama || !["pe","pe_35b","joy"].some(has) ? 0 : (v === "nvidia" ? 0.8 : 0.04) * gib) // llama.cpp 的壓縮檔
    + on.filter((p) => p.id === "studio").reduce((a, p) => a + p.missing.bytes, 0) // 影音工具放在資料資料夾
    + (chk.comfy.ok ? 0 : chk.comfy.download_size) + rocm; // 壓縮檔安裝後搬到資料的「待刪除」
  const comfyNeed = on.filter((p) => p.id !== "studio").reduce((a, p) => a + p.missing.bytes, 0)
    + (chk.comfy.ok ? 0 : (v === "amd" ? 5.8 : v === "intel" ? 5.3 : 5.5) * gib) + (rocm ? 0.6 * gib : 0);
  const drive = (path) => /^[a-z]:/i.exec(path || "")?.[0]?.toUpperCase();
  const sameDisk = drive(chk.data.path) && drive(chk.data.path) === drive(chk.comfy.path);
  const checks = sameDisk
    ? [["資料與 ComfyUI", dataNeed + comfyNeed, chk.data.free]]
    : [["資料", dataNeed, chk.data.free], ["ComfyUI", comfyNeed, chk.comfy.free]];
  return { dataNeed, comfyNeed, checks, total: dataNeed + comfyNeed };
}

function diskWarn() {
  const on = selectedPacks(chk, pick.packs);
  const plan = diskPlan(chk, on, [...pick.packs].some(k=>k.startsWith("lite_")));
  const warnings = plan.checks.filter(([, need, free]) => free != null && need > free * 0.95)
    .map(([name, need, free]) => `<div class="warnbox">${name} 所在的硬碟可能不夠：大約需要 ${gb(need)}，只剩 ${gb(free)}。</div>`);
  F("diskWarn").innerHTML = warnings.join("") || (plan.total
    ? `<div class="muted sm">這次大約會用掉 ${gb(plan.total)} 的硬碟空間。</div>` : "");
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
  if (!chk.llama && ["pe","pe_35b","joy"].some(id => picked.has(id))) extras.push("llama.cpp");
  if (!chk.tagger && !lite) extras.push("反推模型（約 1.2GB）");
  if (!isLinux() && !chk.vcredist) extras.push("Visual C++ 執行階段");
  if (picked.has("studio") && !chk.studio_tools) extras.push("Node.js、ffmpeg");
  if (chk.workflows_missing > 0) extras.push(`ComfyUI 工作流程 ${chk.workflows_missing} 個`);
  if (!chk.comfy.ok && !chk.comfy.exists) extras.push(`下載 ComfyUI（約 ${gb(chk.comfy.download_size)}）`);
  const blockers = [];
  if (chk.data.selection_problem) blockers.push(chk.data.selection_problem);
  if (chk.comfy.exists && !chk.comfy.ok && chk.comfy.problem) blockers.push(chk.comfy.problem);
  if ([...picked].some(id => id.includes("moss")) && chk.comfy.moss_problem) blockers.push(chk.comfy.moss_problem);
  const disk = diskPlan(chk, on, lite);
  disk.short = disk.checks.filter(([, need, free]) => free != null && need > free * 0.95);
  return { install, skip, notInstalled, extras, blockers, disk };
}

function renderPlan() {
  const plan = buildPlan(chk, pick.packs);
  const list = (items, fmt) => `<ul>${items.map(fmt).join("")}</ul>`;
  const sec = [];
  if (plan.install.length) sec.push(`<div class="lbl">會安裝</div>` + list(plan.install, (p) => `<li>${esc(p.label)}（${p.bytes ? "約 " + gb(p.bytes) : "共用檔案已計入，不另占空間"}）</li>`));
  if (plan.extras.length) sec.push(`<div class="lbl">其他會下載</div>` + list(plan.extras, (s) => `<li>${esc(s)}</li>`));
  if (plan.skip.length) sec.push(`<div class="lbl">已經有了（略過）</div>` + list(plan.skip, (p) => `<li>${esc(p.label)}</li>`));
  if (plan.notInstalled.length) sec.push(`<div class="lbl">這次不裝</div>` + list(plan.notInstalled, (p) => `<li>${esc(p.label)}</li>`));
  const disk = [];
  if (plan.disk.total) disk.push(`<div>這次大約會用掉 ${gb(plan.disk.total)} 的硬碟空間。</div>`);
  for (const [name, need, free] of plan.disk.short) disk.push(`<div class="st-err">${esc(name)} 所在的硬碟可能不夠：大約需要 ${gb(need)}，只剩 ${gb(free)}。</div>`);
  if (disk.length) sec.push(`<div class="lbl">硬碟</div>` + disk.join(""));
  if (plan.blockers.length) sec.push(`<div class="lbl">會擋住安裝的問題</div>` + list(plan.blockers, (s) => `<li>${esc(s)}</li>`));
  const top = plan.blockers.length ? `<div class="st-err">下面的問題要先解決，否則安裝會失敗</div>` : "";
  F("installPlan").innerHTML = top + (sec.length ? `<div class="lbl">安裝計畫</div>${sec.join("")}` : "");
}

// ---------------------------------------------------------------- 4. 安裝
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
    Object.assign(pick,restorePlan(request),{triton:request.triton===true});
    if(!result.comfy.ok)pick.comfy="new";
    route(!!r.guided);
    chk=result;
    if(!placesReady()){go(1);return}
    const unknown=request.packs.filter(k=>!planPacks(result).some(p=>p.id===k));
    if(unknown.length){
      for(const k of unknown)pick.packs.delete(k);
      go(2);F("navHint").textContent="部分功能已改版，請重新確認選擇。";return;
    }
    if(reviewOnly||blocked()){go(2);return}
    go(3);
  }catch(e){F("navHint").textContent=e.message}
  finally{checking=false;F("prevBtn").disabled=false;if(page===0||finished&&page===3)F("nextBtn").disabled=false}
}
async function startRun(resume=false) {
  finished = false;
  failedRun = false;
  usable = false;
  F("nextBtn").disabled = true;
  F("nextBtn").textContent = "安裝中…";
  F("cancelBtn").hidden = false;
  F("background").hidden=!tauri?.core;
  F("background").onclick=()=>tauri.core.invoke("hide_window");
  F("cancelBtn").disabled = false;
  F("skipBtn").hidden = true;
  F("prevBtn").hidden = true;
  F("navHint").textContent = "";
  F("runTitle").textContent = "正在準備你的創作工具";
  // 正式畫面裡重新打開、安裝本來就在跑：scan 可能沒有（檢查失敗），不用再送一次，直接接著看進度
  ++runSeq;
  F("packResults").replaceChildren();
  F("problems").replaceChildren();
  if(!resume&&(!scan||!pick.packs||!chk||blocked())){
    go(chk&&pick.packs?2:0);return;
  }
  if (scan && !resume) {
    try {
      const key = F("wizCivitaiKey").value.trim();
      const plan={...chosen(),packs:[...pick.packs],guided,triton:!!pick.triton};
      record=plan;
      await api("/api/setup/run", { json: { ...plan, ...(key ? {civitai_key:key} : {}) },timeout:0 });
      store.set("installPending",plan);
      if (key && chk?.data) chk.data.has_key = true;
      F("wizCivitaiKey").value = "";
    } catch (e) {
      if (!/已經在安裝/.test(e.message)) {
        F("background").hidden=true;
        // 送不出去（例如路徑填錯）：按鈕換成「重試」，上一步可以回去改
        F("runTitle").textContent = "安裝還沒完成";
        F("runPhase").innerHTML = `<span class="r zh">${esc(e.message)}</span>`;
        finished = true;
        failedRun = true;
        F("cancelBtn").hidden = true;
        F("prevBtn").hidden = false;
        F("nextBtn").disabled = false;
        F("nextBtn").textContent = "重試";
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

const STATUS = { wait: "等待", run: "進行中", done: "完成", skip: "已經有了", error: "失敗", stop: "已停止", warn: "要手動處理" };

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
    put(".errmsg",it.error);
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

async function refresh() {
  let st;
  const seq=runSeq;
  try { st = await api("/api/setup/status"); } catch { if(seq===runSeq)F("navHint").textContent="連線中斷，正在重新取得進度…";return; }
  if(seq!==runSeq||page!==3||finished)return;
  if(st.request)record=st.request;
  if(st.running)F("navHint").textContent="";
  F("runPhase").innerHTML = `<span class="zh">${esc(st.phase || (st.finished?"檢查安裝狀態":"準備下載"))}</span>`;
  renderOverall(st);
  renderItems(st.items);
  F("log").textContent = st.log.join("\n");
  F("problems").innerHTML = st.problems.map((p) => `<div class="warnbox">${esc(p)}</div>`).join("");
  if (st.finished && !st.running) {
    clearInterval(poll);
    finished = true;
    F("cancelBtn").hidden = true;
    F("background").hidden=true;
    F("cancelBtn").disabled = false;
    usable=st.can_enter??!st.problems.some(p=>/暫時不能開始使用/.test(p));
    const results=st.checked_packs||[];
    const label=id=>(chk && planPacks(chk).find(p=>p.id===id)?.label)||({lite_anima:"動漫與插畫",lite_krea:"美感與攝影",lite_moss4:"MOSS 全能創作 · 4B",lite_moss9:"MOSS 全能創作 · 9B",lite_qwen:"千問改圖",lite_h3image:"進階圖片編輯",lite_h3:"有聲短片",pe:"AI 創作助手",joy:"看圖寫描述"})[id]||id;
    F("packResults").innerHTML=results.map(p=>`<div class="cost"><b>${esc(label(p.id))}</b><span>${p.missing.length?"尚缺 "+p.missing.length+" 個檔案":"檔案已備齊"}</span></div>`).join("");
    // 有失敗或被停止：標題、按鈕、說明都講「還沒完成」，主按鈕是「重試」（直接用剛才的選擇再跑一次）
    failedRun = !usable || !!st.cancelled || st.problems.length > 0 || results.some(p=>p.missing.length);
    F("skipBtn").textContent="先進圖庫（尚未完成）";
    F("runTitle").textContent = st.cancelled?"安裝已暫停":failedRun ? "還有項目需要處理" : "安裝完成，接著檢查繪圖引擎";
    F("nextBtn").disabled = false;
    F("nextBtn").textContent = failedRun ? (st.cancelled?"繼續安裝":"重試缺件") : "開啟並檢查";
    F("skipBtn").hidden = !(failedRun && usable);
    F("prevBtn").hidden = false;
    F("navHint").textContent = !failedRun ? ""
      : st.cancelled ? "安裝已經停止。按「重試」會接著安裝，已經下載的部分不會重抓。"
      : usable ? "尚未備齊的功能可能無法生成。建議先補齊；也可以先進圖庫。"
      : "有幾項沒裝好，現在還不能開始使用。按「重試」再試一次，或按「上一步」回去改位置。";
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
        const id=packs.find(k=>k.startsWith("lite_"));
        const recipe=chk && miniRecipes(chk).find(x=>packs.includes(x.id));
        if(!failedRun && recipe && !id && !store.get("form",{}).model)
          store.set("miniStarter",recipe.assets.map(([path])=>path.split("/").pop()));
        if (!failedRun && (id || (pick.packs?.has("moss_4b") && !pick.packs.has("moss")))) store.set("starter", id || "lite_moss4");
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
    const saved=st?.request||st?.pending||(!st?.finished?store.get("installPending",null):null);
    if(saved?.data_root&&saved?.comfy_dir&&Array.isArray(saved.packs)){
      record=saved;
      F("continueSetup").hidden=false;
      F("continueSetup").textContent="接續上一次安裝 · "+saved.packs.length+" 項　→";
      F("continueSetup").onclick=()=>retryPlan(true);
    }
    if(st?.running){
      if(st.request)record=st.request;
      else if("request" in st)record=null;
      go(3,true);
    } else if(location.hash==="#resume"&&record&&scan){
      await retryPlan(true);
    } else if (jumpModels && scan) {
      go(1);
    }
  });
}
start();
