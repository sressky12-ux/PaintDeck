// 字幕時間碼轉成最近的 24fps 剪點，結尾不包含該格。
const stamp = (f) => {
  const n = Math.round((f * 1000) / 24);
  return (
    [Math.floor(n / 3600000), Math.floor(n / 60000) % 60, Math.floor(n / 1000) % 60]
      .map((x) => String(x).padStart(2, "0"))
      .join(":") +
    "," +
    String(n % 1000).padStart(3, "0")
  );
};
function parse(s) {
  const m = /^(?:(\d{1,2}):)?([0-5]\d):([0-5]\d)[,.](\d{3})$/.exec(s);
  if (!m) throw Error("時間碼格式應為 00:00:01,000");
  return Math.round(((+m[1] || 0) * 3600 + +m[2] * 60 + +m[3] + +m[4] / 1000) * 24);
}
export function checkSubtitles(rows, total) {
  if (!Array.isArray(rows) || rows.length > 128) throw Error("字幕最多 128 段");
  let until = 0;
  for (const { start, frames, text } of rows) {
    if (
      !Number.isSafeInteger(start) ||
      !Number.isSafeInteger(frames) ||
      frames < 1 ||
      start < until ||
      start + frames > total
    )
      throw Error("字幕不得重疊或超出時間軸，請先修改字幕時間");
    if (
      typeof text !== "string" ||
      !text.trim() ||
      text.split("\n").length > 2 ||
      text.split("\n").some((s) => !s.trim() || Array.from(s).length > 80 || s.includes("\r"))
    )
      throw Error("每段字幕限一至兩行，每行最多 80 字");
    until = start + frames;
  }
  return rows;
}
export function decodeSubtitles(input, total) {
  const body = input
    .replace(/\r\n?/g, "\n")
    .trim()
    .replace(/^WEBVTT[^\n]*(?:\n|$)/, "")
    .trim();
  if (!body) return [];
  const rows = body.split(/\n[ \t]*\n+/).map((block, i) => {
    const lines = block.split("\n");
    if (!lines[0].includes("-->")) lines.shift();
    const range = lines
      .shift()
      ?.trim()
      .split(/\s+-->\s+/);
    if (range?.length !== 2) throw Error("請檢查第 " + (i + 1) + " 段字幕的起訖時間");
    const start = parse(range[0]);
    return { start, frames: parse(range[1]) - start, text: lines.join("\n") };
  });
  return checkSubtitles(
    rows.sort((a, b) => a.start - b.start),
    total,
  );
}
export function encodeSubtitles(rows) {
  return rows
    .map(({ start, frames, text }, i) => [i + 1, stamp(start) + " --> " + stamp(start + frames), text].join("\n"))
    .join("\n\n");
}
export const neutral = { brightness: 1, contrast: 1, saturation: 1 };
export function filter(g) {
  if (g === undefined) return "none";
  for (const k of Object.keys(neutral)) {
    if (!Number.isFinite(g?.[k]) || Math.abs(g[k] - 1) > (k === "saturation" ? 1 : 0.5))
      throw Error("主片調色超出範圍");
  }
  return "brightness(" + g.brightness + ") contrast(" + g.contrast + ") saturate(" + g.saturation + ")";
}
export function finishPanel({ project, clip, time, duration, change, stop }) {
  const $ = (k) => document.getElementById(k);
  const grade = () => Object.fromEntries(Object.keys(neutral).map((k) => [k, +$(k).value / 100]));
  function render() {
    for (const k of Object.keys(neutral)) {
      $(k).value = Math.round(100 * (clip().grade || neutral)[k]);
      $(k + "Val").textContent = $(k).value + "%";
    }
    $("subtitleEdit").textContent = "字幕軌 · " + (project().subtitles?.length || 0);
  }
  for (const k of Object.keys(neutral)) {
    $(k).oninput = () => {
      $("movie").style.filter = filter(grade());
      $(k + "Val").textContent = $(k).value + "%";
    };
    $(k).onchange = () =>
      change(() => {
        clip().grade = grade();
      });
  }
  $("neutral").onclick = () =>
    change(() => {
      delete clip().grade;
    });
  $("gradeAll").onclick = () =>
    change(() => {
      for (const c of project().clips) c.grade = grade();
    });
  const d = $("subtitleDialog"),
    box = $("subtitleText"),
    err = $("subtitleError");
  const rows = () => decodeSubtitles(box.value, duration(project()));
  $("subtitleEdit").onclick = () => {
    stop();
    box.value = encodeSubtitles(project().subtitles || []);
    err.textContent = "";
    d.showModal();
  };
  $("subtitleLoad").onchange = async (e) => {
    const file = e.target.files[0];
    if (!file) return;
    e.target.value = "";
    try {
      if (file.size > 524288) throw Error("字幕檔最多 512 KiB");
      const data = decodeSubtitles(await file.text(), duration(project()));
      if (!data.length) throw Error("沒有可用字幕");
      box.value = encodeSubtitles(data);
      err.textContent = "";
    } catch (e) {
      err.textContent = e.message;
    }
  };
  $("subtitleHere").onclick = () => {
    try {
      const a = rows(),
        start = time(),
        end = Math.min(start + 48, duration(project()), a.find((r) => r.start > start)?.start ?? Infinity);
      a.push({ start, frames: end - start, text: "新字幕" });
      box.value = encodeSubtitles(
        checkSubtitles(
          a.sort((a, b) => a.start - b.start),
          duration(project()),
        ),
      );
      const pos = box.value.indexOf(stamp(start) + " --> ");
      box.focus();
      const n = box.value.indexOf("新字幕", pos);
      box.setSelectionRange(n, n + 3);
      err.textContent = "";
    } catch (e) {
      err.textContent = e.message;
    }
  };
  $("subtitleSave").onclick = () => {
    try {
      const a = document.createElement("a");
      a.href = URL.createObjectURL(new Blob([encodeSubtitles(rows())], { type: "text/plain;charset=utf-8" }));
      a.download = project().title + ".srt";
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 2000);
    } catch (e) {
      err.textContent = e.message;
    }
  };
  $("subtitleCancel").onclick = () => d.close();
  $("subtitleApply").onclick = () => {
    try {
      const data = rows();
      d.close();
      change(() => {
        project().subtitles = data;
      });
    } catch (e) {
      err.textContent = e.message;
    }
  };
  return render;
}
