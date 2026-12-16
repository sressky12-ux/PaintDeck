import { effects, musicAt } from "./effects.js";
import { fps, len, sum } from "./project.js";

// 即時 WebM 預覽輸出，與精準離線輸出分開。
export async function record(project, videos, progress, signal) {
  if (!globalThis.MediaRecorder || !MediaRecorder.isTypeSupported("video/webm"))
    throw Error("此瀏覽器不支援 WebM 錄製");
  const urls = project.clips.map((c) => videos.get(project.shots.find((s) => s.id === c.id).asset));
  if (urls.some((u) => !u)) throw Error("還有待拍的片段，請先加入影片版本");
  const canvas = document.createElement("canvas");
  canvas.width = 1280;
  canvas.height = 720;
  const g = canvas.getContext("2d"),
    audio = new AudioContext(),
    dest = audio.createMediaStreamDestination();
  const stream = canvas.captureStream(fps);
  stream.addTrack(dest.stream.getAudioTracks()[0]);
  const chunks = [],
    rec = new MediaRecorder(stream, { mimeType: "video/webm" });
  const v = document.createElement("video");
  const node = audio.createMediaElementSource(v),
    gain = audio.createGain();
  node.connect(gain).connect(dest);
  const m = project.music,
    bgm = new Audio(),
    musicGain = audio.createGain();
  if (m) {
    bgm.src = videos.get(m.id);
    audio.createMediaElementSource(bgm).connect(musicGain).connect(dest);
  }
  let failure;
  rec.ondataavailable = (e) => {
    if (e.data.size) chunks.push(e.data);
  };
  rec.onerror = (e) => {
    failure = e.error || Error("錄製失敗");
  };
  const stopped = new Promise((resolve) => (rec.onstop = resolve));
  function check() {
    signal.throwIfAborted();
    if (document.hidden) throw Error("請將匯出頁面保持在前景");
    if (failure) throw failure;
    if (v.error) throw Error("影片解碼失敗");
  }
  async function until(ok) {
    const start = performance.now();
    while (!ok()) {
      check();
      if (performance.now() - start > 15000) throw Error("讀取影片逾時");
      await new Promise((r) => setTimeout(r, 12));
    }
  }
  try {
    await Promise.race([
      audio.resume(),
      new Promise((_, reject) => setTimeout(() => reject(Error("請直接點擊匯出以啟用音訊")), 5000)),
    ]);
    if (m) await until(() => bgm.readyState >= 2);
    let done = 0;
    const total = sum(project.clips);
    for (const [i, c] of project.clips.entries()) {
      check();
      if (v.src !== urls[i]) {
        v.src = urls[i];
        await until(() => v.readyState >= 2);
      }
      v.currentTime = c.in / fps;
      await until(() => !v.seeking && v.readyState >= 2);
      gain.gain.value = c.volume;
      const k = Math.min(1280 / v.videoWidth, 720 / v.videoHeight),
        w = v.videoWidth * k,
        h = v.videoHeight * k;
      const paint = () => {
        g.fillStyle = "black";
        g.fillRect(0, 0, 1280, 720);
        const fx = effects(c, Math.floor(v.currentTime * fps) - c.in);
        const dw = w * fx.scale,
          dh = h * fx.scale;
        g.globalAlpha = fx.opacity;
        g.drawImage(v, (1280 - dw) / 2, (720 - dh) / 2, dw, dh);
        g.globalAlpha = 1;
        if (c.caption) {
          g.textAlign = "center";
          g.font = "bold 44px sans-serif";
          g.lineWidth = 6;
          g.strokeStyle = "black";
          g.strokeText(c.caption, 640, 660, 1200);
          g.fillStyle = "white";
          g.fillText(c.caption, 640, 660, 1200);
        }
      };
      paint();
      if (i) rec.resume();
      else rec.start(1000);
      await v.play();
      let last = performance.now(),
        time = -1;
      while (!v.ended && v.currentTime < c.out / fps) {
        check();
        paint();
        const at = musicAt(m, done + v.currentTime * fps - c.in);
        if (at) {
          musicGain.gain.value = at.volume;
          if (bgm.paused) {
            bgm.currentTime = at.time;
            await bgm.play();
          }
        } else bgm.pause();
        if (v.currentTime !== time) {
          last = performance.now();
          time = v.currentTime;
        }
        if (performance.now() - last > 10000) throw Error("影片播放停滯");
        progress(Math.floor(((done + v.currentTime * fps - c.in) * 100) / total));
        await new Promise((r) => setTimeout(r, 16));
      }
      bgm.pause();
      v.pause();
      done += len(c);
      if (i + 1 < urls.length) rec.pause();
    }
    rec.stop();
    await stopped;
    check();
    if (!chunks.length) throw Error("錄製沒有產生資料");
    return new Blob(chunks, { type: "video/webm" });
  } finally {
    bgm.pause();
    v.pause();
    if (rec.state !== "inactive") rec.stop();
    stream.getTracks().forEach((t) => t.stop());
    await audio.close();
  }
}
