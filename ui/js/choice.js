// 給能手填的欄位和長清單共用。搜尋另外開一格，取消時原值與自訂文字完全不動。
// 衣姿的 iframe 也用這個模組，勿引入主畫面的狀態或初始化程式。
export function valuesOf(items) {
  return [...new Set(Array.from(items, x => typeof x === "string" ? x.trim() : "").filter(Boolean))];
}

export function matches(items, query) {
  const parts = query.toLowerCase().trim().split(/\s+/).filter(Boolean);
  if (!parts.length) return items;
  return items.filter(x => {
    const name = x.toLowerCase();
    return parts.every(part => name.includes(part));
  });
}

function node(tag, cls, text) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text !== undefined) n.textContent = text;
  return n;
}

function rawText(value) {
  const n = node("span", "pick-raw", value);
  n.setAttribute("translate", "no");
  return n;
}

function button(cls, text, click) {
  const b = node("button", cls, text);
  b.type = "button";
  b.onclick = click;
  return b;
}

let serial = 0;
export function openChoices(input, title, items, { simple=false, onPick, manual=true, current=input.value, commit }={}) {
  if (!input.isConnected || input.disabled) return;
  const t = (tw, cn) => simple ? cn : tw;
  const id = "pick-list-" + (++serial);
  const values = valuesOf(items);
  const dlg = node("dialog", "pick-dialog");
  dlg.setAttribute("aria-labelledby", id+"-title");
  const head = node("div","pick-head");
  const heading = node("strong","",title);
  heading.id = id+"-title";
  const count = node("span","pick-count");
  count.setAttribute("role","status");
  const close = button("pick-close", "×", () => dlg.close());
  close.setAttribute("aria-label", t("關閉清單","关闭列表"));
  head.append(heading,count,close);
  const search = node("input","pick-search");
  search.type = "search";
  search.spellcheck = false;
  search.autocomplete = "off";
  search.placeholder = t("搜尋名稱，空格可分隔多個關鍵字","搜索名称，空格可分隔多个关键词");
  search.setAttribute("aria-label",t("搜尋清單","搜索列表"));
  search.setAttribute("role","combobox");
  search.setAttribute("aria-autocomplete","list");
  search.setAttribute("aria-expanded","true");
  search.setAttribute("aria-controls",id);
  const list = node("div","pick-list");
  list.id = id;
  list.setAttribute("role","listbox");
  list.setAttribute("aria-labelledby",heading.id);
  const empty = node("div","pick-empty");
  const foot = node("div","pick-foot");
  foot.append(node("span","pick-keys",t("↑ ↓ 移動　Enter 選取　Esc 關閉","↑ ↓ 移动　Enter 选取　Esc 关闭")));
  if (manual) foot.append(button("pick-manual",t("手動輸入","手动输入"),()=>{
    dlg.close();
    input.focus();
    input.select();
  }));
  foot.append(button("pick-cancel", "取消",()=>dlg.close()));
  dlg.append(head,search);
  if (current) {
    const chosen = node("div","pick-current", t("目前選擇　","当前选择　"));
    chosen.append(rawText(current));
    dlg.append(chosen);
  }
  dlg.append(list,empty,foot);

  let visible = [], active = -1;
  function select(value) {
    if (!dlg.open) return;
    dlg.close();
    if (!input.isConnected || input.disabled) return;
    const changed = commit ? commit(value) : input.value !== value;
    if (changed) {
      if (!commit) input.value = value;
      input.dispatchEvent(new Event("input", {bubbles:true}));
      input.dispatchEvent(new Event("change", {bubbles:true}));
    }
    onPick?.(value);
  }
  // 分段渲染，避免一次建立數千個節點；捲到底或鍵盤往下時繼續載入。
  function more() {
    const start = list.childElementCount;
    const block = document.createDocumentFragment();
    for (let i=start; i<Math.min(start+80,visible.length); i++) {
      const value = visible[i];
      const row = node("div","pick-option");
      row.id = id+"-"+i;
      row.setAttribute("role","option");
      row.setAttribute("aria-selected",String(current===value));
      row.setAttribute("aria-posinset",i+1);
      row.setAttribute("aria-setsize",visible.length);
      row.append(rawText(value));
      if (value===current) row.append(node("span","pick-tick","✓"));
      row.onmousedown = e => e.preventDefault();
      row.onclick = () => select(value);
      block.append(row);
    }
    list.append(block);
  }
  list.onscroll = () => {
    if (list.scrollTop+list.clientHeight+48>=list.scrollHeight && list.childElementCount<visible.length) more();
  };
  function move(index) {
    list.children[active]?.classList.remove("active");
    active = Math.max(0,Math.min(index,visible.length-1));
    if (active>=list.childElementCount) more();
    const row = list.children[active];
    if (!row) {search.removeAttribute("aria-activedescendant");active=-1;return;}
    row.classList.add("active");
    search.setAttribute("aria-activedescendant",row.id);
    row.scrollIntoView({block:"nearest"});
  }
  function filter() {
    visible = matches(values,search.value);
    count.textContent = visible.length===values.length ? String(values.length) : visible.length+" / "+values.length;
    empty.textContent = values.length ? t("找不到相符項目，請換個關鍵字。","找不到匹配项，请换个关键词。") :
      t("清單是空的，可以直接手動輸入。","列表为空，可以直接手动输入。");
    empty.hidden = visible.length>0;
    list.hidden = !visible.length;
    list.replaceChildren();
    list.scrollTop = 0;
    more();
    move(0);
  }
  search.oninput = filter;
  dlg.addEventListener("keydown", e=>{
    e.stopPropagation(); // 避免同時關掉下面的表單，或觸發繪圖快捷鍵。
    if (e.isComposing || e.keyCode===229) return;
    if (e.key==="Escape") { e.preventDefault(); dlg.close(); return; }
    if (e.target!==search || !visible.length) return;
    if (e.key==="ArrowDown" || e.key==="ArrowUp") {
      e.preventDefault();
      move(active+(e.key==="ArrowDown"?1:-1));
    } else if (e.key==="Enter" && active>=0) {
      e.preventDefault();
      select(visible[active]);
    }
  });
  dlg.addEventListener("close",()=>dlg.remove(),{once:true});
  dlg.addEventListener("click",e=>{
    if(e.target!==dlg)return;
    const r=dlg.getBoundingClientRect();
    if(e.clientX<r.left||e.clientX>r.right||e.clientY<r.top||e.clientY>r.bottom)dlg.close();
  });
  document.body.append(dlg);
  dlg.showModal();
  search.focus({preventScroll:true});
  filter();
  return dlg;
}

// 保留原生輸入建議、變更事件和手填能力，另提供不受欄內舊值過濾的完整清單。
export function choiceButton(input, title, { caption=title, simple=false, options, onPick }={}) {
  const pick = button("pick-button",caption,()=>{
    const values = options ? options() : Array.from(input.list?.options || [], opt=>opt.value);
    openChoices(input,title,values,{simple,onPick});
  });
  pick.setAttribute("aria-label",title);
  pick.setAttribute("aria-haspopup","dialog");
  pick.disabled = input.disabled;
  return pick;
}

// 在有較多候選項目的原生選單旁提供搜尋，短清單保持原來的寬度和鍵盤操作。
function available(opt) {
  const group = opt.parentElement;
  return !opt.hidden && !opt.disabled && (group?.tagName !== "OPTGROUP" || (!group.disabled && !group.hidden));
}

export function selectLabels(options) {
  const counts = new Map(), entries = [];
  for (const opt of options) {
    if (!available(opt)) continue;
    const group = opt.parentElement;
    const category = group?.tagName==="OPTGROUP" ? group.label.trim() : "";
    const name = opt.label.trim() || opt.value.trim();
    if (!name) continue;
    const base = category ? category+"　/　"+name : name;
    entries.push([base,opt]);
    counts.set(base, (counts.get(base) || 0)+1);
  }
  const table = new Map();
  for (const [base,opt] of entries) {
    const name = counts.get(base)>1 && opt.value ? base+"　·　"+opt.value : base;
    let label = name;
    for (let i=2; table.has(label); i++) label = name+" ("+i+")";
    table.set(label,opt);
  }
  return table;
}

function searchSelect(select, title) {
  const table = selectLabels(select.options);
  if (!table.size) return;
  const current = [...table.keys()].find(label=>table.get(label).selected) || "";
  openChoices(select, title, table.keys(), {
    manual:false, current,
    commit(label) {
      const opt = table.get(label);
      if (!opt || !select.contains(opt) || !available(opt) || opt.selected) return false;
      select.selectedIndex = opt.index;
      return true;
    }
  });
}

export function watchSelect(select, title) {
  if (!select || select.multiple) return;
  let box, pick;
  function update() {
    let n = 0;
    for (const opt of select.options) if (available(opt) && ++n>=8) break;
    if (n<8) {
      if (box) { box.replaceWith(select); box = null; }
      return;
    }
    if (!box) {
      box = node("span","pick-native");
      pick = button("akey sm pick-native-button","搜尋",()=>searchSelect(select,title));
      pick.setAttribute("aria-haspopup","dialog");
      pick.setAttribute("aria-label","搜尋"+title);
      pick.title = "搜尋"+title;
      select.before(box);
      box.append(select,pick);
    }
    pick.disabled = select.disabled;
  }
  // 只盯這個 select。選項由頁面非同步載入，重新整理時仍保留原本的節點與事件。
  new MutationObserver(update).observe(select,{
    childList:true, subtree:true, attributeFilter:["disabled","hidden"]
  });
  update();
}

export function mountModelSearch() {
  const titles = {
    model:"繪圖模型", turboLora:"加速 LoRA", upModel:"放大模型", hiresUpscaler:"放大模型",
    clipSel:"文字編碼器", clipSel2:"CLIP-G", vaeSel:"VAE", mossTe:"MOSS 文字編碼器", mmTe:"文字編碼器",
    peGeneral:"通用模型", peBrain:"AI 改寫連線", pePose:"姿勢", presetSel:"整套設定",
    galModel:"圖庫模型", galLora:"圖庫 LoRA", loraTag:"LoRA 標籤",
    agBModel:"助手繪圖模型", agBTurbo:"加速 LoRA", agPreset:"指令預設", cmModel:"漫畫繪圖模型", cmSideModel:"本頁繪圖模型",
    cmChatBrain:"漫畫助手模型", cmScriptBrain:"分鏡模型", cbBrain:"上色助手模型",
    h3Model:"影片模型", vidModel:"影片模型", h3LoraPack:"LoRA 組合包", h3Brain:"影片助手模型",
    lfProvider:"服務商", apProvider:"服務商", lpSel:"指令預設", setPeGeneral:"通用模型", csSpecBrain:"角色設定模型"
  };
  for (const [id,title] of Object.entries(titles)) watchSelect(document.getElementById(id),title);
}
