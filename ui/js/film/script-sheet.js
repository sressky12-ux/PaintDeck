import { api, el, fileB64 } from "../util.js";
import { enabledRefs, resolveMentions } from "./continuity.js";
import { activeBoard, castSheet } from "./h3-board.js";

const languages = [["zh", "中文主稿"], ["en", "英文主稿"]];
const beat = (secs, action = "") => ({ from: 0, to: secs, action });
const segment = () => ({ secs: 6, beats: [beat(6)], ref_off: [] });
const destinations = [["local", "本機"], ["runpod", "雲端顯卡（計費）"], ["runninghub", "RunningHub（扣幣）"]];

export function fromTimeline(project, only) {
  const shots = (only == null ? project.clips : [project.clips[only]]).map(c => project.shots.find(s => s.id === c.id));
  const refs = [...new Set(shots.flatMap(enabledRefs))];
  if (shots.length > 30 || refs.length > 8) throw Error("拍攝單最多 30 段、8 張不同參考圖。請改用目前鏡頭。");
  const actors = castSheet(shots[0]);
  if (actors?.cast.length > 4) throw Error("拍攝單最多 4 位角色，請先精簡素材板。");
  return {
    v: 1, title: project.title, engine: "h3", lang: "zh", early: true,
    cast: (actors?.cast || []).map((c, i) => ({ ...c, asset_id: activeBoard(shots[0]).cast[i].id })),
    refmod: !!actors?.refmod, scene: {}, sound: {}, first: { file: shots[0].first || null },
    refs: { on: !!refs.length, items: refs.map(file => ({ file })) },
    segments: shots.map(s => {
      const secs = Math.min(15, Math.max(5, s.length / 24));
      const list = enabledRefs(s);
      const action = resolveMentions(s.prompt, s, refs.filter(name => list.includes(name)));
      const beats = (s.beats || []).filter(b => b.enabled).map(b => ({
        from: b.start / 24, to: b.end / 24, [b.track === "sound" ? "sfx" : "action"]: b.text,
      }));
      if (action || !beats.length) beats.unshift(beat(secs, action));
      if (beats.length > 40 || beats.some(b => b.action?.length > 1000 || b.sfx?.length > 300))
        throw Error("單段上限 40 個動作、每個動作 1000 字、音效 300 字。請先分段。");
      return { secs, ref_off: refs.filter(name => !list.includes(name)), beats };
    }),
  };
}

export function sheetChain(sheet, options) {
  const refs = sheet.refs.on ? sheet.refs.items.map(r => r.file).filter(Boolean) : [];
  return {
    ...options, title: sheet.title, sheet, first: sheet.first.file || null, refs,
    segments: sheet.segments.map(s => ({
      secs: s.secs, text: s.prompt, lines: [], entry: s.entry, exit: s.exit, inherit_entry: s.inherit_entry,
      ...(s.ref_off?.length ? { refs: refs.filter(f => !s.ref_off.includes(f)) } : {}),
    })),
  };
}

export function createSheet(ui) {
  const { project, focusIndex, page, button, select, check, row, details, note, post, optional, say, run } = ui;
  const key = "film:sheet:" + project.id;
  let state, meta, workflows, models, pe, sheet, pos = 0, estimate = [], issues = null, warning = "";
  const save = () => {
    try { localStorage.setItem(key, JSON.stringify({ ...state, sheet, pos })); }
    catch { say("瀏覽器空間不足，拍攝單未保存；請先另存長片或範本。"); }
  };
  const changed = () => {
    issues = null;
    estimate = [];
    page.querySelector(".sd-report")?.replaceChildren();
    save();
  };
  const repaint = () => { changed(); paint(); };
  function field(label, obj, name, maxlength, multiline = false, manual = false) {
    const input = el(multiline ? "textarea" : "input", { "aria-label": label, maxlength,
      oninput: () => { obj[name] = input.value; if (manual) obj.manual = true; changed(); } });
    input.value = obj[name] || "";
    return el("label", { class: multiline ? "sd-wide" : "sd-fill" }, label, input);
  }
  function number(label, obj, k, min, max) {
    const input = el("input", { type: "number", min, max, step: "any", required: true, value: obj[k], "aria-label": label,
      oninput: () => { if (input.checkValidity()) { obj[k] = input.valueAsNumber; changed(); } },
      onchange: () => { if (!input.checkValidity()) { input.value = obj[k]; say(label + "須在 " + min + " 到 " + max + " 之間，已保留原值。"); } } });
    return el("label", {}, label, input);
  }
  function replace(value, i = 0) {
    sheet = value;
    pos = Math.max(0, Math.min(i, value.segments.length - 1));
    sheet.first ||= {};
    sheet.refs ||= { on: false, items: [] };
    sheet.sound ||= {};
    sheet.scene ||= {};
    sheet.cast ||= [];
    for (const s of sheet.segments) {
      s.ref_off ||= [];
      s.beats ||= [];
    }
    repaint();
  }
  function importShots(only) {
    if (!confirm("依待拍原鏡重建拍攝單？會覆蓋這份草稿，不改時間軸。取第一鏡的首幀與角色；長度限制 5～15 秒。")) return;
    replace(fromTimeline(project, only), only == null ? focusIndex : 0);
  }
  async function compose(force = false) {
    if (force && sheet.segments.some(s => s.manual) && !confirm("重新組稿會覆蓋所有手改與潤飾的雙語稿，確定？")) return;
    const data = await post("shotsheet/compose", { sheet });
    const next = data.sheet;
    next.segments.forEach((s, i) => {
      const r = data.segments[i];
      if (s.manual && s.prompt?.trim() && !force) {
        s.prompt = r.kept ?? s.prompt;
        s.mirror = r.kept_mirror ?? s.mirror;
      } else Object.assign(s, { prompt: r.prompt, mirror: r.mirror, manual: false });
    });
    sheet = next;
    estimate = data.estimate || [];
    issues = null;
    save();
    paint();
    const prompts = sheet.segments.map(s => s.prompt);
    issues = (await post("shotsheet/check", { sheet, prompts })).issues;
    paint();
    say("檢查完成 · " + (issues.length ? issues.length + " 項提醒" : "未發現問題") + (sheet.segments.some(s => s.manual) ? " · 已保留手改稿" : ""));
    return prompts;
  }
  async function create(chain) {
    const prompts = await compose();
    if (prompts.some(p => !p.trim())) throw Error("有段落沒有主稿，請先補上。");
    if (issues.length && !confirm("檢查有 " + issues.length + " 項提醒，仍要另存？不會開拍。")) return;
    if (chain && sheet.refmod && state.where === "runninghub") throw Error("RunningHub 不支援 RefMod，請改用本機或雲端顯卡。");
    const result = chain
      ? await post("h3/chain/save", { chain: sheetChain(sheet, { where: state.where, ref_dit: state.ref_dit, review: state.review,
        aspect: state.aspect, quality: state.quality }) })
      : await post("director/from_sheet", { sheet, prompts, engine: sheet.engine, ...(state.image ? { image: { model: state.image } } : {}) });
    await ui.open("runs", { chain, id: result.id });
    say("已另存「" + result.title + "」，尚未開拍。");
  }
  async function write(polish) {
    const s = sheet.segments[pos];
    const idea = s.prompt?.trim() || s.beats.map(b => [b.action, b.line, b.sfx].filter(Boolean).join(" ")).join("\n").trim();
    if (!idea && !polish) throw Error("請先寫下動作或主稿。");
    if (!confirm("將依模型設定傳送本段內容，雲端或外部服務可能計費。結果會覆蓋本段主稿和對照稿，繼續？")) return;
    const refs = sheet.refs.on ? sheet.refs.items.filter(r => r.file && !s.ref_off.includes(r.file)) : [];
    const first = !pos && sheet.first.file;
    const r = polish
      ? await post("shotsheet/polish", { sheet, seg: pos, prompt: s.prompt || "", brain: state.brain })
      : await post("h3/write", { idea, seconds: s.secs, brain: state.brain, mode: first ? "i2v" : refs.length ? "ref" : "t2v",
        media: [...(first ? ["首幀"] : []), ...refs.map(r => r.who || "參考圖")].map((role, i) => ({ label: "<Picture " + (i + 1) + ">", role })) });
    if (!r.prompt) throw Error("沒有收到有效主稿。");
    Object.assign(s, { prompt: r.prompt, mirror: r.mirror || "", manual: true });
    repaint();
    say(polish ? "已潤飾本段雙語稿。" : "已寫好本段主稿，可再用雙語潤飾補上對照。");
  }
  function reminders() {
    const words = el("textarea", { "aria-label": "提醒字，每行一個" }, meta.rules.danger_user.join("\n"));
    return details("鏡位小抄與提醒字", ...["view", "move"].map(k =>
      row(...(meta.cheat?.[k] || []).map(([label, zh, en]) => button(label, () => {
        sheet.camera = [sheet.camera, sheet.lang === "en" ? en : zh].filter(Boolean).join("、");
        repaint();
      }, { title: zh + " / " + en })))),
      note("內建：" + meta.rules.danger.join("、")), el("label", {}, "自訂提醒字，每行一個，最多 200 個", words),
      button("更新共用提醒字", async () => {
        const list = [...new Set(words.value.split(/\r?\n/).map(w => w.trim()).filter(Boolean))];
        if (list.length > 200 || list.some(w => [...w].length > 60)) throw Error("最多 200 個提醒字，每個 60 字以內。");
        if (!confirm("用這份清單取代所有拍攝單共用的自訂提醒字？")) return;
        const r = await post("shotsheet/danger", { words: list });
        meta.rules.danger_user = r.words;
        words.value = r.words.join("\n");
        changed();
        say("已更新 " + r.words.length + " 個自訂提醒字。");
      }));
  }
  function attachments(s) {
    const items = sheet.refs.items;
    const upload = (first) => {
      const input = el("input", { type: "file", accept: "image/png,image/jpeg,image/webp",
        onchange: () => run(async () => {
          const file = input.files[0];
          if (!file || (first && sheet.first.file && !confirm("更換這份拍攝單的首幀？"))) return;
          const data = await post("h3/media", { file_name: file.name, data_b64: await fileB64(file) });
          if (data.kind !== "image") throw Error("請選圖片。");
          if (first) sheet.first = { file: data.name };
          else if (!items.some(r => r.file === data.name)) { items.push({ file: data.name }); sheet.refs.on = true; }
          repaint();
        }) });
      return button(first ? "選首幀" : "加參考圖", () => input.click(), { disabled: !first && items.length >= 8 });
    };
    const thumb = (file) => el("img", { src: "/input/" + encodeURIComponent(file), alt: "參考圖", loading: "lazy" });
    return details("首幀與參考圖 · 本段選用", row(upload(true), sheet.first.file && thumb(sheet.first.file),
      sheet.first.file && button("取消首幀", () => { sheet.first = {}; repaint(); }),
      upload(false), check("使用參考圖", sheet.refs.on, v => { sheet.refs.on = v; repaint(); })),
      note("勾選只影響本段。角色的圖片全關時，組稿會略過該角色。"),
      ...items.map((r, i) => row(r.file ? thumb(r.file) : note("範本未帶圖片"),
        check("本段用圖 " + (i + 1), r.file && !s.ref_off.includes(r.file), v => {
          s.ref_off = v ? s.ref_off.filter(f => f !== r.file) : [...s.ref_off, r.file]; changed();
        }, !sheet.refs.on || !r.file),
        select("角色", [["", "未指定"], ...sheet.cast.map(c => [c.speaker, c.name || c.speaker])], r.who || "", v => { r.who = v; changed(); }),
        button("移出整張單", () => {
          if (!confirm("所有段落都移除這張參考圖？原圖不會刪除。")) return;
          items.splice(i, 1);
          for (const seg of sheet.segments) seg.ref_off = seg.ref_off.filter(f => f !== r.file);
          repaint();
        }))));
  }
  function extras() {
    return details("作品與範本", row(button("從整部作品重建", () => importShots(null)), button("只取目前鏡頭", () => importShots(focusIndex)),
      button("另存無素材範本", async () => {
        const name = prompt("範本名稱（只保留時間軸與資產連結，不含圖片或成稿）", sheet.title)?.trim();
        if (!name) return;
        await post("shotsheet/template", { name, sheet });
        say("已存入資產庫：「" + name + "」。");
      }), button("選用範本", async () => {
        const items = (await api("/api/lib")).filter(x => x.kind === "shot");
        if (!items.length) throw Error("資產庫還沒有拍攝單範本。");
        const box = page.querySelector(".sd-templates");
        box.replaceChildren(...items.map(x => button(x.name, () => {
          if (confirm("覆蓋目前拍攝單？範本不含圖片，請重新選擇首幀及參考圖。")) replace(structuredClone(x.data));
        })));
      })), el("div", { class: "sd-row sd-templates" }),
      note("取原鏡提示、分時提示、啟用的參考圖與第一鏡的首幀和角色。不沿用剪點、尾幀、釘格或取樣設定。"));
  }
  function paint() {
    const s = sheet.segments[pos], h3 = sheet.engine === "h3";
    const index = el("div", { class: "sd-report" },
      estimate.length ? note("雲端試算，非報價 · " + estimate.map(x => x.gpu + " 約 " + Math.ceil(x.secs / 60) + " 分鐘／US$" + x.usd).join("、")) : null,
      ...(issues || []).map(x => button("第 " + (x.seg + 1) + " 段 · 規則 " + x.rule + "　" + x.word + "　" + x.msg,
        () => { pos = x.seg; save(); paint(); }, { class: x.level === "error" ? "sd-error" : "" })));
    const pref = k => v => { state[k] = v; save(); };
    const options = [["h3", "MiniMax H3"], ...workflows.filter(w => !w.error && w.id !== "h3").map(w => [w.id, w.name || w.id])];
    const missing = !options.some(([id]) => id === sheet.engine);
    if (missing) options.push([sheet.engine, "工作流已移除，請重新選擇"]);
    const actorOptions = [["", "不指定"], ...sheet.cast.map(c => [c.speaker, c.name || c.speaker])];
    const opened = [...page.querySelectorAll("details[open]")].map(e => e.firstChild.textContent);
    const scroll = page.scrollTop;
    const contents = [
      note("草稿保存在此瀏覽器，與時間軸分開。每段 5～15 秒。", warning),
      extras(),
      row(field("片名", sheet, "title", 100), select("引擎", options, sheet.engine, v => { sheet.engine = v; repaint(); }),
        select("語言", languages, sheet.lang, v => { sheet.lang = v; repaint(); })),
      row(field("場景", sheet.scene, "text", 2000), field("風格", sheet, "style", 1000), field("鏡位與運鏡", sheet, "camera", 1000)),
      row(field("現場聲", sheet.sound, "ambient", 1000), field("配樂", sheet.sound, "music", 1000),
        h3 && check("動作提早 1 秒", sheet.early, v => { sheet.early = v; changed(); })),
      meta ? reminders() : note("讀不到鏡位與提醒字，請確認服務後重開。"),
      row(select("段落", sheet.segments.map((_, i) => [i, "第 " + (i + 1) + " 段"]), pos, v => { pos = +v; save(); paint(); }),
        number("段長（秒）", s, "secs", 5, 15),
        button("新增一段", () => { pos = sheet.segments.push(segment()) - 1; repaint(); }, { disabled: sheet.segments.length >= 30 }),
        button("刪除此段", () => {
          if (!confirm("刪除本段的時間軸和雙語稿？")) return;
          sheet.segments.splice(pos, 1); pos = Math.min(pos, sheet.segments.length - 1); repaint();
        }, { disabled: sheet.segments.length < 2 })),
      h3 && sheet.segments.length > 1 && note("接續段開頭留 1.6 秒，非末段的結尾留 0.7 秒交棒。"),
      attachments(s),
      ...s.beats.map((b, i) => el("div", { class: "sd-beat" },
        row(number("起秒", b, "from", 0, 150), number("迄秒", b, "to", 0, 150), field("動作 " + (i + 1), b, "action", 1000),
          button("刪除動作", () => { if (confirm("刪除這個時間點的動作、台詞和音效？")) { s.beats.splice(i, 1); repaint(); } })),
        row(select("說話者", actorOptions, b.who || "", v => { b.who = v; changed(); }), field("台詞", b, "line", 500), field("語言", b, "lang", 30), field("音效", b, "sfx", 300)))),
      row(button("新增動作", () => { s.beats.push(beat(s.secs)); repaint(); }, { disabled: s.beats.length >= 40 }),
        button("組稿、試算與檢查", () => compose(), { class: "hot" }),
        button("重組所有手改稿", () => compose(true))),
      index,
      row(field("本段主稿", s, "prompt", 20000, true, true), field("另一語言對照", s, "mirror", 20000, true, true)),
      row(select("寫手", [["35b", "35B"], ["9b", "9B"], ["cloud", "雲端"], ["api", "外部服務"]], state.brain, pref("brain")),
        button("雙語潤飾本段", () => write(true)), h3 && button("H3 代寫主稿", () => write(false))),
      !pe?.available?.server && note("未偵測到本機寫手，請在設定安裝或選已設定的外部服務。"),
      details("另存導演專案", note("使用本機逐鏡拍攝。H3 需要首幀圖或生首幀的模型；純文生影片工作流可留空。參考圖與接續資料請另存 H3 長片。"),
        row(select("首幀模型", [["", "不指定"], ...models.map(m => [m, m])], state.image, pref("image")),
          button("建立導演專案", () => create(false), { disabled: missing }))),
      h3 && details("另存 H3 長片", row(select("拍攝位置", destinations, state.where, v => { pref("where")(v); paint(); }),
        select("比例", ["16:9", "9:16", "1:1", "4:3", "3:4"].map(v => [v,v]), state.aspect, pref("aspect")),
        select("畫質", [["std","標準"],["fast","快速"],["high","高畫質"]], state.quality, pref("quality")),
        check("逐鏡審片", state.review, pref("review")),
        state.where !== "runninghub" && check("參考圖也送進影片模型", state.ref_dit, pref("ref_dit")),
        button("另存長片，不開拍", () => create(true))))];
    page.replaceChildren(...contents.filter(Boolean));
    for (const d of page.querySelectorAll("details")) d.open = opened.includes(d.firstChild.textContent);
    page.scrollTop = scroll;
  }
  return { async show(source) {
    if (!state) {
      [meta, workflows, models, pe] = await Promise.all(["shotsheet/meta", "video/workflows", "state", "pe/status"].map(optional));
      workflows = workflows?.workflows || [];
      models = Object.entries(models?.models?.unet_family || {}).filter(([,f]) => ["anima", "qwen21", "moss", "mmimg"].includes(f)).map(([name]) => name);
      let cached;
      try { cached = JSON.parse(localStorage.getItem(key)); } catch {}
      state = { where: "local", ref_dit: true, review: false, quality: "std", aspect: "16:9", brain: "35b", image: "", ...cached };
      if (!models.includes(state.image)) state.image = "";
      sheet = state.sheet; pos = state.pos || 0;
      if (!sheet) {
        try { sheet = fromTimeline(project); pos = focusIndex; }
        catch (e) {
          warning = "　" + e.message;
          sheet = fromTimeline({ title: project.title, clips: [{id: 0}], shots: [{id: 0, length: 144, prompt: ""}] });
          pos = 0;
        }
      }
    }
    if (source) replace(structuredClone(source));
    else paint();
  } };
}
