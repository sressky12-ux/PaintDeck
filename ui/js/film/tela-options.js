// 片場的自由設定：尺寸、秒數、底模、取樣、分窗、自訂旗標與設定組。
// 清單一律問後端和 Tela 本身，這裡不養白名單，引擎更新後新選項直接能用。
import { paintTelaKnobs } from "./tela-media-ui.js";
import { fillCheckpoints, modelSummary, modelUsable, requirements, missingLabel } from "../tela-catalog.js";
import { api } from "../util.js";
import { autoWindow, normalizeTune, presetTune, settings, sizes, spectralBlock, storedSetup, telaLayout } from "./recipe.js";

const $ = (id) => document.getElementById(id);
const fps = 24;
const say = (n) => String(+n.toFixed(3));
export const orient = (v) => {
  const [w, h] = v.split("x").map(Number);
  return v + (w === h ? " · 方形" : w < h ? " · 直式" : " · 橫式");
};
/** 換引擎前後要保留的東西：設定組只收「怎麼拍」，不收「拍什麼」。 */
export function presetOf(setup) {
  return structuredClone(storedSetup(settings({ setup })));
}

export function mountTelaOptions({ shot, change, notify, setSetup, resize, locked, assets }) {
  let checkKey="", probeId=0;
  let models = null, loading = null, flags = [], presets = { items: [], default: null };

  const tune = (patch) => change(() => {
    const s = shot(), now = settings(s).tune;
    setSetup(s, "tune", normalizeTune({ ...now, ...patch }));
  });
  $("telaAssist").addEventListener("tela-catalog",()=>paintTelaKnobs(settings(shot()).tune.extra,assets(),extra=>tune({extra}),flags));
  const size = (w, h) => change(() => setSetup(shot(), "size", w + "x" + h));
  // 32 倍數是模型的硬規定，直接幫使用者靠到最近的，不用自己算。
  const snap = (v) => Math.max(128, Math.min(8192, Math.round((+v || 0) / 32) * 32));
  $("sizeW").onchange = $("sizeH").onchange = () => size(snap($("sizeW").value), snap($("sizeH").value));
  $("sizeSwap").onclick = () => size($("sizeH").value, $("sizeW").value);
  $("nativeSize").replaceChildren(new Option("選一個…", ""), ...sizes.map((v) => new Option(orient(v) + (v === "704x1280" || v === "1280x704" ? " · 建議" : ""), v)));
  $("boardSizes").replaceChildren(...sizes.map((v) => new Option("", v)));
  $("nativeSize").onchange = (e) => { if (e.target.value) size(...e.target.value.split("x")); };
  $("telaSecs").onchange = (e) => resize(Math.round(+e.target.value * fps));
  $("totalFrames").onchange = (e) => resize(+e.target.value);

  for (const [id, key] of [["tuneSampler","sampler"],["tuneShift","shift"],["tuneQuant","quant"],["tuneText","text_encoder"],["tuneSpectral","spectral"]])
    $(id).onchange = (e) => tune({ [key]: (key === "shift" ? e.target.value.replace(/\s/g, "") : e.target.value.trim()) || (key === "sampler" || key === "shift" ? presetTune[key] : "") });
  $("spectralPins").onchange = (e) => tune({ spectral_pins: e.target.checked });
  $("telaDevice").onchange = (e) => change(() => setSetup(shot(), "device", e.target.value === "" ? null : +e.target.value));
  $("tuneCfg").onchange = (e) => tune({ cfg: e.target.value === "" ? 1 : +e.target.value });
  $("tuneCrf").onchange = (e) => tune({ crf: e.target.value === "" ? presetTune.crf : +e.target.value });
  $("tuneNegative").onchange = (e) => tune({ negative: e.target.value });

  const windowNow = () => ({ ...autoWindow, ...settings(shot()).tune.window });
  $("windowMode").onchange = (e) => tune({ window: e.target.value === "auto" ? null : e.target.value === "off" ? { ...autoWindow, frames: 0, overlap: 0 } : { ...autoWindow } });
  $("windowFrames").onchange = (e) => tune({ window: { ...windowNow(), frames: +e.target.value } });
  $("windowOverlap").onchange = (e) => tune({ window: { ...windowNow(), overlap: +e.target.value } });
  $("windowBlend").onchange = (e) => tune({ window: { ...windowNow(), blend: e.target.value.trim() || autoWindow.blend } });
  $("windowRope").onchange = (e) => tune({ window: { ...windowNow(), rope: e.target.value } });

  // 還沒填旗標名稱的空白列只存在畫面上，填了才寫進鏡頭。
  let blank = 0;
  $("extraAdd").onclick = () => { blank++; paintExtra(settings(shot()).tune.extra, locked(shot())); $("extraList").lastElementChild?.querySelector("input[list]")?.focus(); };
  function paintExtra(list, lock) {
    const rows = [...list, ...Array.from({ length: blank }, () => ({ flag: "", value: "" }))];
    $("extraCount").textContent = list.length ? list.filter((x) => !x.off).length + " 項啟用" : "未使用";
    const old = [...$("extraList").children], at = old.findIndex((r) => r.contains(document.activeElement));
    const col = at < 0 ? -1 : [...old[at].children].indexOf(document.activeElement);
    $("extraList").replaceChildren(...rows.map((x, i) => {
      const row = document.createElement("div");
      row.className = "extra-row";
      const field = (props) => Object.assign(document.createElement("input"), { disabled: lock }, props);
      const on = field({ type: "checkbox", checked: !x.off, title: "啟用這一項" });
      const flag = field({ value: x.flag, placeholder: "--旗標" });
      flag.setAttribute("list", "telaFlags");
      const value = field({ value: x.value, placeholder: "值，可留空" });
      const drop = Object.assign(document.createElement("button"), { type: "button", textContent: "✕", title: "移除這一項", disabled: lock });
      on.ariaLabel = "啟用 " + (x.flag || "新參數"); flag.ariaLabel = "旗標名稱"; value.ariaLabel = (x.flag || "新參數") + " 的值";
      const write = () => {
        const name = flag.value.trim();
        if (!name) return;
        const next = structuredClone(settings(shot()).tune.extra);
        next[i] = { flag: name.startsWith("--") ? name : "--" + name.replace(/^-+/, ""), value: value.value, ...(on.checked ? {} : { off: true }) };
        if (i >= list.length) blank--;
        if (flags.length && !flags.includes(next[i].flag)) notify("目前的 Tela 沒有 " + next[i].flag + "，拍攝時會報錯");
        // 等焦點移到下一格再重畫，paintExtra 會把它放回去。
        setTimeout(() => tune({ extra: next.filter(Boolean) }));
      };
      on.onchange = flag.onchange = value.onchange = write;
      drop.onclick = () => {
        if (i >= list.length) { blank--; paintExtra(list, lock); } else tune({ extra: list.filter((_, n) => n !== i) });
      };
      row.append(on, flag, value, drop);
      return row;
    }));
    if (col >= 0) $("extraList").children[at]?.children[col]?.focus();
  }

  async function loadModels(force) {
    if (loading && force) await loading;
    if (loading || (models && !force)) return loading;
    checkKey=""; probeId++;
    loading = api("/api/film/tela").then((r) => {
      models = r;
      flags = r.flags || [];
      $("telaFlags").replaceChildren(...flags.map((f) => new Option("", f)));
      paintModels(settings(shot()));
      paintTelaKnobs(settings(shot()).tune.extra,assets(),extra=>tune({extra}),flags);
    }).catch(() => {
      models=null;
      $("telaModelHint").textContent = "讀不到底模清單，請按重新掃描。";
      if(settings(shot()).engine==="tela")$("genModelState").textContent=$("telaModelHint").textContent;
    }).finally(() => { loading = null; });
    return loading;
  }
  function pick(el, list, value, empty) {
    el.replaceChildren(new Option(empty, ""), ...list.map((n) => new Option(n, n)));
    if (value && !list.includes(value)) el.add(new Option(value + " · 這台沒有", value));
    el.value = value;
  }
  function paintModels(cfg) {
    const entry = fillCheckpoints($("telaModel"), models, cfg.model);
    pick($("tuneText"), models?.text_encoders || [], cfg.tune.text_encoder, "自動");
    $("modelDefault").disabled = !cfg.model || entry?.state !== "ready" || cfg.model === models?.catalog?.preference;
    if (cfg.engine==="tela") $("genModelName").textContent=cfg.model||models?.default||"跟著預設";
    const report=(text,alert=false)=>{
      if(settings(shot()).engine!=="tela")return;
      $("genModelState").textContent=(cfg.model?"指定":"跟著預設")+" · "+text;
      $("genShotModel").dataset.alert=String(alert);
    };
    if (!models) {report("讀取中…");return;}
    const key = JSON.stringify([cfg.model, cfg.tune.text_encoder, models.default, cfg.engine]);
    if (key===checkKey) return;
    checkKey=key;
    const id=++probeId, hint=$("telaModelHint"), base=modelSummary(entry);
    hint.textContent=base;
    $("modelNeeds").hidden=true;
    if (cfg.engine!=="tela" || !modelUsable(entry)) {report(base,true);return;}
    report("檢查中…");
    requirements(api,cfg.model,cfg.tune.text_encoder).then(plan=>{
      if (id!==probeId) return;
      hint.textContent=base+"。"+missingLabel(plan);
      $("modelNeeds").hidden=!plan.names.length;
      report(plan.names.length?"缺 "+plan.names.length+" 項 · 查看缺件":"套件齊全 · 變更底模",!!plan.names.length);
    }).catch(e=>{ if(id===probeId){ hint.textContent=base+"。"+e.message;report(e.message,true); } });
  }
  $("modelNeeds").onclick=()=>$("openLab").click();
  window.addEventListener("paintdeck-models-changed",()=>loadModels(true));
  $("telaModel").onchange = (e) => change(() => setSetup(shot(), "model", e.target.value));
  $("modelRefresh").onclick = () => loadModels(true);
  $("modelDefault").onclick = async () => {
    const name = settings(shot()).model;
    if(!name)return;
    try {
      await api("/api/film/tela/engine", { json: { action: "model", name } });
      await loadModels(true);
      notify("跟著預設的鏡頭將使用 " + name);
    } catch (e) { notify(e.message); }
  };

  // ---- 設定組：存在繪匣資料夾，換瀏覽器、更新繪匣都還在 ----
  // 存檔前一定重讀。開頁時讀失敗、或別的分頁剛存過，直接寫回會蓋掉別人的設定組。
  const putPresets = async (edit) => {
    const next = edit(await api("/api/film/presets"));
    await api("/api/film/presets", { method: "PUT", json: next });
    presets = next;
    paintPresets();
  };
  function paintPresets() {
    const el = $("presetPick"), keep = el.value;
    el.replaceChildren(new Option(presets.items.length ? "選一組…" : "還沒有設定組", ""), ...presets.items.map((x) => new Option(x.name + (x.name === presets.default ? " ★" : ""), x.name)));
    el.value = presets.items.some((x) => x.name === keep) ? keep : "";
    paintPresetButtons();
  }
  function paintPresetButtons() {
    const name = $("presetPick").value;
    $("presetApply").disabled = !name || locked(shot());
    $("presetDrop").disabled = $("presetStar").disabled = !name;
    $("presetStar").textContent = name && name === presets.default ? "取消新作品預設" : "設為新作品預設";
  }
  $("presetPick").onchange = paintPresetButtons;
  const attempt = (fn) => async () => { try { await fn(); } catch (e) { notify(e.message); } };
  $("presetApply").onclick = attempt(() => {
    const item = presets.items.find((x) => x.name === $("presetPick").value);
    if (!item) return;
    change(() => { const s = shot(); setSetup(s, "engine", settings({ setup: item.setup }).engine); s.setup = presetOf(item.setup); });
    notify("已套用「" + item.name + "」，提示詞和圖片沒有變動。");
  });
  $("presetSave").onclick = attempt(async () => {
    const name = prompt("設定組名稱", $("presetPick").value || "")?.trim().slice(0, 60);
    if (!name) return;
    presets = await api("/api/film/presets");
    if (presets.items.some((x) => x.name === name) && !confirm("覆蓋「" + name + "」？")) return;
    const setup = presetOf(shot().setup);
    await putPresets((p) => ({ ...p, items: [...p.items.filter((x) => x.name !== name), { name, setup }] }));
    $("presetPick").value = name;
    paintPresetButtons();
    notify("已存成「" + name + "」");
  });
  $("presetStar").onclick = attempt(async () => {
    const name = $("presetPick").value;
    await putPresets((p) => ({ ...p, default: p.default === name ? null : name }));
  });
  $("presetDrop").onclick = attempt(async () => {
    const name = $("presetPick").value;
    if (!name || !confirm("刪除設定組「" + name + "」？")) return;
    await putPresets((p) => ({ items: p.items.filter((x) => x.name !== name), default: p.default === name ? null : p.default }));
  });
  const ready = api("/api/film/presets").then((r) => {
    // Never replace the fallback with a partial response: first launch has no
    // existing project to fall back to, and must still open without a preset.
    if (!Array.isArray(r?.items) || r.items.some(p=>!p || typeof p.name!=="string" || !p.setup)) {
      throw Error("設定組格式不完整，先使用內建設定。");
    }
    presets = r; paintPresets();
  }).catch((e) => { $("presetHint").textContent = "設定組讀取失敗：" + e.message; });

  function paint(s, cfg) {
    const t = cfg.tune, lock = locked(s), [w, h] = cfg.size.split("x"), plan = telaLayout(s);
    $("sizeW").value = w; $("sizeH").value = h;
    $("nativeSize").value = sizes.includes(cfg.size) ? cfg.size : "";
    $("telaSecs").value = say(s.length / fps);
    $("totalFrames").value = s.length;
    $("telaSecs").disabled = $("totalFrames").disabled = lock;
    const spare = plan.frames - (s.motion ? 22 : 0) - s.length;
    $("netFrames").textContent = "實拍 " + plan.frames + " 格" + (s.motion ? "，含前鏡 22 格" : "") + (spare ? "，裁掉片尾 " + spare + " 格" : "") +
      (plan.windows.length > 1 ? "；分 " + plan.windows.length + " 窗，提示詞 " + plan.beats.length + " 段" : "");
    const scale=t.extra.find(x=>!x.off && x.flag==="--latent-upscaler")?.value;
    if(scale && !["off","none"].includes(scale)) {
      const exact=scale.match(/:size=(\d+)x(\d+)(?:$|:)/),times=scale.match(/:x(\d+)(?:$|:)/);
      $("netFrames").textContent+=exact?"；放大至 "+exact[1]+"×"+exact[2]:times?"；放大至 "+w*times[1]+"×"+h*times[1]:"；已啟用潛空間放大";
    }
    $("tuneSampler").value = t.sampler; $("tuneShift").value = t.shift; $("tuneCfg").value = t.cfg; $("tuneCrf").value = t.crf;
    $("tuneNegative").value = t.negative; $("tuneQuant").value = t.quant; $("tuneSpectral").value = t.spectral;
    const why = spectralBlock(s);
    $("spectralHint").hidden = !why && !t.spectral_pins;
    $("spectralWhy").textContent = why ? "這一鏡有" + why + "，會自動不開加速。" : "已選擇有釘格時也開，圖可能會消失。";
    $("spectralPins").parentElement.hidden = why ? why !== "釘格的圖" : false;
    $("spectralPins").checked = t.spectral_pins;
    const cards = $("telaDevice"), card = cfg.device ?? "";
    if (![...cards.options].some((x) => x.value === String(card))) cards.add(new Option("GPU " + card, card));
    cards.value = card;
    const mode = !t.window ? "auto" : t.window.frames ? "custom" : "off", win = { ...autoWindow, ...t.window };
    $("windowMode").value = mode;
    $("windowFields").hidden = mode !== "custom";
    $("windowLabel").textContent = plan.windows.length > 1 ? plan.windows.length + " 窗" : "不分窗";
    $("windowFrames").value = win.frames; $("windowOverlap").value = win.overlap; $("windowBlend").value = win.blend; $("windowRope").value = win.rope;
    paintExtra(t.extra, lock);
    paintTelaKnobs(t.extra,assets(),extra=>tune({extra}),flags);
    paintModels(cfg);
    void loadModels();
  }
  return { paint, hide(){checkKey="";probeId++;}, paintPresets: paintPresetButtons, ready, starter: () => {
    const item = presets.items.find((x) => x.name === presets.default);
    return item ? presetOf(item.setup) : null;
  } };
}
