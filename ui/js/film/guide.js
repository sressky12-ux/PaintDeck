import { lessons } from "./guide-lessons.js";
import { examples, modes, modelText, guideFrames } from "./guide-examples.js";
import { fps } from "./project.js";
import { enabledRefs } from "./continuity.js";
import { tr } from "../i18n.js";

const $ = id => document.getElementById(id);
function node(tag, text, style) {
  const el = document.createElement(tag);
  el.textContent = text;
  if (style) el.className = style;
  return el;
}

function sources() {
  const row = node("div", "依據 MiniMax H3 官方指南 · 2026-12-20 核對", "guideSources");
  for (const [label, file] of [["基礎與首尾幀", "base-en"], ["全參考", "ref-en"]]) {
    const link = node("a", label + " ↗");
    link.href = "https://github.com/MiniMax-AI/MiniMax-H3/blob/main/skills/h3-prompt-writing/references/" + file + ".txt";
    link.target = "_blank";
    link.rel = "noopener noreferrer";
    row.append(link);
  }
  return row;
}

function materialNote(shot, mode) {
  const refs = enabledRefs(shot);
  if (shot.motion || shot.link) return "本鏡有接續設定，請按上一鏡的動作與結尾改寫。";
  if (mode === "Ref2VA") {
    if (shot.first || shot.last || refs.length !== 2 || refs[0] !== shot.character || refs[1] !== shot.scene ||
        shot.characterOff || shot.sceneOff || (shot.prop && !shot.propOff))
      return "請只啟用人物圖一、場景圖二，首尾幀留空。";
  } else {
    const expected = shot.first ? (shot.last ? "FL2VA" : "I2VA") : (shot.last ? "L2VA" : "T2VA");
    if (refs.length || mode !== expected) return "素材和案例不同，拍攝前請核對首尾幀與參考圖。";
  }
  return "帶入後仍須按自己的畫面修改。";
}

export function openGuide(shot, draft, apply) {
  const dialog = $("filmGuide"), menu = $("guideMenu"), page = $("guidePage");
  const copy = $("guideCopy"), use = $("guideUse"), status = $("guideStatus");
  const valid = !shot.asset && shot.length > 0 && (shot.setup?.engine === "tela" ||
    (shot.length % fps === 0 && shot.length >= 5 * fps && shot.length <= 15 * fps));
  const frames = valid ? guideFrames(shot) : guideFrames({length: 5 * fps});
  const length = frames / fps;
  const info = (valid ? "本鏡 " : "示範 ") + frames + " 格 · " + length.toFixed(2) + " 秒" +
    (valid && frames !== shot.length ? "（依 H3 補格）" : "");
  const hasBeats = shot.beats?.some(b => b.enabled);
  let revision = 0;

  function read(entry, button) {
    const token = ++revision;
    button.scrollIntoView({ block: "nearest", inline: "nearest" });
    for (const item of menu.querySelectorAll("button")) item.setAttribute("aria-current", String(item === button));
    page.replaceChildren(
      node("div", entry.mode ? entry.mode + "  /  " + modes[entry.mode] + "  ·  " + info : "寫作方法  /  " + info, "guideKicker"),
      node("h2", entry.title),
      node("p", entry.lead, "guideLead")
    );
    copy.hidden = use.hidden = !entry.mode;
    if (!entry.mode) {
      for (const [title, ...paragraphs] of entry.parts) {
        page.append(node("h4", title), ...paragraphs.map(p => node("p", p)));
      }
      status.textContent = "選擇範例可複製完整模型稿，或帶入專注編寫。";
    } else {
      const text = modelText(entry, length);
      const prompt = node("pre", text);
      prompt.translate = false;
      page.append(node("h4", "素材與構圖"), node("p", entry.setup),
        node("h4", "逐段拆解"), node("p", entry.reasoning),
        node("h4", "完整模型稿"), prompt,
        node("h4", "失敗時先改哪裡"), node("p", entry.revision));
      status.textContent = materialNote(shot, entry.mode) + (hasBeats ? "分時編排仍會生效。" : "") +
        (length < 5 ? "短鏡請精簡動作與台詞。" : "");
      copy.onclick = async () => {
        try {
          await navigator.clipboard.writeText(text);
          if (token === revision) status.textContent = "已複製完整模型稿。";
        } catch {
          if (token !== revision || !dialog.open) return;
          window.getSelection().selectAllChildren(prompt);
          prompt.scrollIntoView({ block: "nearest" });
          status.textContent = "已選取模型稿，請按 Ctrl+C 複製。";
        }
      };
      use.textContent = draft.trim() ? "取代草稿…" : "帶入草稿";
      use.onclick = () => {
        if (draft.trim() && !window.confirm(tr("要用這篇完整模型稿取代編輯中的文字嗎？按「套用提示詞」才會寫入本鏡。"))) return;
        dialog.close();
        apply(text);
      };
    }
    page.append(sources());
    page.scrollTop = 0;
  }

  menu.replaceChildren();
  for (const [label, entries] of [["方法與實驗", lessons], ["完整範例", examples]]) {
    menu.append(node("div", label, "guideLabel"));
    for (const entry of entries) {
      const item = node("button", entry.title);
      if (entry.mode) item.append(node("small", modes[entry.mode]));
      item.onclick = () => read(entry, item);
      menu.append(item);
    }
  }
  $("guideClose").onclick = () => dialog.close();
  dialog.onclose = () => {
    revision++;
    menu.replaceChildren();
    page.replaceChildren();
    copy.onclick = use.onclick = null;
  };
  read(lessons[0], menu.querySelector("button"));
  dialog.showModal();
  menu.scrollTop = menu.scrollLeft = 0;
}
