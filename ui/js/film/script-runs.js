import { api, el, galleryImgUrl } from "../util.js";
import { renderTakePanel } from "../film-takes.js";
import { pickTail } from "../video-review.js";

const names = { todo: "待拍", running: "拍攝中", stopped: "已停", error: "失敗", done: "完成", review: "待審" };
const places = { local: "本機", runpod: "雲端顯卡", runninghub: "RunningHub" };
const link = (id, name) => "/api/h3/chain/" + encodeURIComponent(id) + "/file/" + encodeURIComponent(name);
const projectPath = (chain, id) => "/api/" + (chain ? "h3/chain/" : "director/project/") + encodeURIComponent(id);

export function createRuns(ui) {
  const { page, project, focusIndex, button, select, check, row, note, post, optional, say, details, run } = ui;
  let list, data, chain, timer, info, hub, mod, catalog, models, config, previous;
  let cursor = 0, skip = true, join = true, review = true;
  const stopPolling = () => clearTimeout(timer);
  const route = () => chain ? "h3/chain/" : "director/";
  const place = () => chain ? data.where || "runpod" : data.settings?.h3_where === "cloud" ? "runpod" : "local";
  function readiness(where) {
    if (where === "runninghub") {
      if (data.sheet?.refmod) return "RunningHub 不支援 RefMod 鎖臉，請改用本機或雲端顯卡。";
      if (!hub?.has_key) return "請先到設定填入 RunningHub 金鑰，再重新整理。";
    }
    const h3 = chain || data.segments.some(s => ["h3", "ltx", "ltx23"].includes(s.engine || data.settings?.video_engine || catalog?.engine || "h3"));
    const local = info?.local;
    if ((!chain || where === "local") && !local?.online) return "請先連線本機 ComfyUI，再重新整理。";
    if (where === "runpod" && (!info?.cloud_packs?.h3 || info.cloud?.phase !== "ready"))
      return "請先在雲端設定開啟已安裝 H3 的顯卡，再重新整理。";
    if (where === "local" && h3) {
      if (!local.nodes || !local.models?.length) return "本機缺少 H3 節點或模型，請在安裝頁補齊後重新整理。";
      if (data.sheet?.refmod && !mod?.loaded) return "請先在素材板檢查 RefMod，完成安裝並重開 ComfyUI。";
    }
    return "";
  }
  function setData(p, reset) {
    data = p;
    if (reset) {
      const i = p.segments.findIndex(s => s.pending_take || s.status !== "done");
      cursor = i < 0 ? 0 : i;
      review = p.settings?.review ?? true;
      skip = join = true;
    }
    config = chain ? { where: place(), review: !!p.review, ref_dit: p.ref_dit !== false } : null;
    paint();
    stopPolling();
    if (p.running && ui.modal.open) timer = setTimeout(() => run(() => refresh()), 3000);
  }
  async function refresh(reset = false) {
    const p = await api(projectPath(chain, data.id));
    setData(p, reset);
  }
  async function openItem(item) {
    stopPolling();
    const p = await api(projectPath(item.chain, item.id));
    chain = item.chain;
    previous = item;
    setData(p, true);
  }
  async function show(source) {
    const owner = project.shots.find(s => s.id === project.clips[focusIndex].id);
    const target = source || previous || (owner.job?.chainLocal ? { id: owner.job.id, chain: true }
      : project.origin ? { id: project.origin.id, chain: project.origin.type === "chain" } : null);
    const [d, h, caps, rh, rm, wf, st] = await Promise.all(["director/projects", "h3/chains", "h3/info",
      "runninghub", "refmod/status", "video/workflows", "state"].map(optional));
    info = caps; hub = rh; mod = rm; catalog = wf;
    models = Object.entries(st?.models?.unet_family || {}).filter(([, f]) => ["anima","qwen21","moss","mmimg"].includes(f)).map(([name]) => name);
    list = [...(d?.projects || []).map(p => ({ ...p, chain: false })), ...(h?.chains || []).map(p => ({ ...p, chain: true }))];
    data = null;
    paint();
    if (!h || !d) say("有一份清單暫時無法讀取，請重新整理。");
    if (target && list.some(p => p.id === target.id && p.chain === target.chain)) await openItem(target);
  }
  async function unchanged() {
    const current = await api(projectPath(chain, data.id));
    if (current.updated !== data.updated || current.running !== data.running) {
      setData(current, true);
      throw Error("這份存檔已變更，已重新載入。請確認後再操作。");
    }
  }
  async function act(op, extra, message) {
    if (message && !confirm(message)) return;
    if (op !== "stop") await unchanged();
    await post(route() + op, { id: data.id, ...extra });
    await refresh();
    say(op === "stop" ? "已請求停止，請等候狀態更新。" : op === "take/select" ? "已採用這版。" : "已送出，請查看各段狀態。");
  }
  function adopt(i, take_id) {
    const seg = data.segments[i];
    const version = seg.takes.find(t => t.id === take_id);
    if (i && (chain || seg.continue) && version?.source_take && version.source_take !== data.segments[i - 1].selected_take)
      throw Error("這版接的是不同的上一鏡。請先還原相符的上一鏡，或重新拍攝。");
    return act("take/select", chain ? { seg: i, take_id } : { index: i, take_id },
      "採用第 " + (i + 1) + " 段的這個版本？相依後段與合片可能失效，歷史版本保留。" +
      (chain ? "會恢復這版的接續資料。" : "") + "不會開拍。");
  }
  function segment(seg, i) {
    const title = "第 " + (i + 1) + " 段 · " + (names[seg.status] || "待拍") + (seg.title ? "　" + seg.title : "");
    const takes = renderTakePanel({ seg, disabled: data.running, onSelect: id => run(() => adopt(i, id)),
      ...(chain ? { media: t => t.result?.files?.end ? { src: link(data.id, t.result.files.end) } : null } : {}) });
    const src = chain ? seg.files?.end && link(data.id, seg.files.end) : seg.video_id && galleryImgUrl(seg.video_id);
    const box = details(title, seg.error ? el("div", { class: "sd-error" }, seg.error) : null,
      note(chain ? seg.text : seg.video || seg.summary || "尚未寫稿"),
      !takes && src ? el("video", { controls: true, preload: "none", src }) : null,
      chain && seg.files ? note(place() === "runninghub" ? "接續來源：上一段影片" : "接續資料：" + (seg.files.lat || "沒有記錄")) : null,
      takes,
      !chain && seg.video_id && seg.selected_take ? button("選片尾裁點", () => pickTail({ id: data.id, seg: i,
        onError: say, onDone: () => run(() => refresh()) }), { disabled: data.running }) : null);
    box.open = !!(seg.pending_take || seg.error || seg.status === "running") && !data.running;
    return box;
  }
  function directorOptions() {
    const len = data.segments.length;
    const busy = data.running;
    const confirmWrite = "將用目前設定的 AI 重新寫入原專案，會覆蓋原稿，外部服務可能計費。";
    let model = data.settings?.image?.model || "";
    const settings = details("首幀設定與自動寫稿", note("目前生首幀模型：" + (model || "未設定") + "。指定了首幀或使用純文生影片工作流時可留空。"),
      row(select("生首幀", [["", "請選擇模型"], ...models.map(m => [m, m])], model, v => { model = v; }),
        button("套用首幀模型", async () => {
          if (!model) throw Error("請先選擇模型。");
          if (!confirm("用這個模型取代原專案的首幀生成設定？")) return;
          await unchanged();
          await post("director/project", { id: data.id, settings: { ...data.settings, image: { model } } });
          await refresh();
        }, { disabled: busy || !models.length })),
      row(button("AI 重新分鏡", () => act("write", { what: "plan" }, confirmWrite + "會重建全部段落，可能移除原拍攝版本。確定？"),
        { disabled: busy || !data.story?.trim() }),
        button("AI 寫所有鏡頭", () => act("write", { what: "shots" }, confirmWrite + "改寫全部鏡頭？"), { disabled: busy || !len }),
        button("AI 寫所選鏡頭", () => act("write", { what: "shot", index: cursor }, confirmWrite + "改寫第 " + (cursor + 1) + " 段？"), { disabled: busy || !len })));
    return [settings, row(check("略過已完成", skip, v => { skip = v; }), check("拍完合片", join, v => { join = v; }, review),
      check("逐鏡審片", review, v => { review = v; paint(); })),
      review && note("逐鏡審片會在每一鏡後暫停，選版後再繼續，最後請另按合片。")].filter(Boolean);
  }
  function chainOptions() {
    const disabled = data.running;
    const locked = disabled || data.size_locked;
    return [details("長片設定 · 儲存後生效",
      row(select("拍攝位置", Object.entries(places).filter(([k]) => !locked || k === place()), config.where,
        v => { config.where = v; paint(); }),
      check("逐鏡審片", config.review, v => { config.review = v; paint(); }, disabled),
      config.where !== "runninghub" && check("參考圖也送進影片模型", config.ref_dit, v => { config.ref_dit = v; paint(); }, disabled)),
      locked ? note("拍攝中或已有版本，不能更換位置。") : null,
      row(button("儲存長片設定", async () => {
        if (!confirm("更新原長片設定？僅儲存，不會開拍。")) return;
        await unchanged();
        await post("h3/chain/save", { chain: { ...data, ...config } });
        await refresh();
        say("已儲存長片設定。");
      }, { disabled }), button("移到待刪除", async () => {
        if (!confirm("將「" + data.title + "」整條長片和歷史版本移到待刪除？這會中斷對原檔的引用。")) return;
        await unchanged();
        await post("h3/chain/delete", { id: data.id });
        previous = null;
        await show();
        say("已移到待刪除。");
      }, { disabled })))];
  }
  function paint() {
    const scroll = page.scrollTop;
    const keepOpen = [...page.querySelectorAll("details[open]")].map(d => d.firstChild.textContent);
    const controls = row(select("原始存檔", [["", "請選擇"], ...list.map((p, i) => [i, (p.chain ? "H3 · " : "導演 · ") + p.title])],
      data ? list.findIndex(p => p.id === data.id && p.chain === chain) : "", v => {
        if (v === "") { stopPolling(); previous = data = null; paint(); }
        else run(async () => { try { await openItem(list[+v]); } catch (e) { paint(); throw e; } });
      }), button("重新整理", () => show()));
    page.replaceChildren(controls, note("以下直接操作獨立存檔，不會改動目前作品。要複製回時間軸，請用作品清單的「匯入舊案」。"));
    if (!data) {
      if (!list.length) page.append(note("尚無導演專案或 H3 長片，請先從拍攝單另存。"));
      return;
    }
    const segs = data.segments;
    const done = segs.filter(s => s.status === "done" && !s.stale).length;
    const pending = segs.some(s => s.pending_take);
    const cost = { local: "會佔用本機顯卡。", runpod: "會使用雲端顯卡並計費。", runninghub: "會扣除 RunningHub 的幣。" }[place()];
    const dirty = chain && (config.where !== place() || config.review !== !!data.review || config.ref_dit !== (data.ref_dit !== false));
    const why = dirty ? "有未儲存的設定，請先儲存或重新整理。" : readiness(place());
    const disabled = !!(why || !segs.length || pending || data.running);
    const busy = data.running;
    page.append(row(el("b", {}, data.title + " · " + places[place()] + " · " + done + " / " + segs.length + " 段完成"),
      busy ? button("停止", () => act("stop", {}, "停止此案正在執行的工作？已使用的運算費用不會退回。")) : null,
      data.sheet?.segments?.length ? button("載回拍攝單", () => {
        if (confirm("用這個存檔的拍攝單覆蓋目前作品的拍攝單草稿？不會改動時間軸。")) return ui.open("sheet", data.sheet);
      }) : null),
      note(busy ? "執行中，每 3 秒更新。" : pending ? "有待審候選，請先選版。" : why || cost),
      row(select("選段", segs.map((s, i) => [i, "第 " + (i + 1) + " 段"]), cursor, v => { cursor = +v; })),
      ...(chain ? chainOptions() : directorOptions()),
      row(chain ? button("從未完成處續拍", () => act("run", {}, "從首個未完成段落續拍？" + cost), { disabled: disabled || done === segs.length, class: "hot" })
        : button("從所選段開拍", () => act("run", { from: cursor, skip_done: skip, concat: !review && join, review },
          "從第 " + (cursor + 1) + " 段開拍？" + (skip ? "略過已完成。" : "已完成鏡頭也重拍，後續採用版可能失效。") + cost), { disabled, class: "hot" }),
      chain ? button("從所選段重拍", () => act("run", { from: cursor }, "從第 " + (cursor + 1) + " 段重拍？這段和後面各段的採用版及合片將作廢，歷史版本保留。" + cost), { disabled })
        : button("只拍所選段", () => act("run", { only: cursor, concat: false, review }, "只拍第 " + (cursor + 1) + " 段？重拍會影響後續接續。" + cost), { disabled }),
      button("只合片", () => act(chain ? "join" : "concat", {}, "重新合片並更新成片？不會生成新鏡頭。"),
        { disabled: busy || pending || !done || done !== segs.length || dirty })),
      ...segs.map(segment));
    if (data.final?.id) page.append(details("播放成片", el("video", { src: galleryImgUrl(data.final.id), controls: true, preload: "none" })));
    for (const d of page.querySelectorAll("details")) if (keepOpen.includes(d.firstChild.textContent)) d.open = true;
    page.scrollTop = scroll;
  }
  return { show, stopPolling };
}
