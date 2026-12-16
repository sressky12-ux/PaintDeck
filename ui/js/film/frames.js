import { api } from "../util.js";
import { fps } from "./project.js";

export async function grab(url, frame) {
  if (!url) throw Error("這個位置還沒有影片");
  const v = document.createElement("video");
  try {
    await new Promise((resolve, reject) => {
      const timeout = setTimeout(() => reject(Error("擷取畫面逾時")), 15000);
      v.onerror = () => {
        clearTimeout(timeout);
        reject(Error("影片無法解碼"));
      };
      v.onloadedmetadata = () => (v.currentTime = (frame + 0.5) / fps);
      v.onseeked = () => {
        clearTimeout(timeout);
        resolve();
      };
      v.src = url;
    });
    const canvas = document.createElement("canvas");
    canvas.width = v.videoWidth;
    canvas.height = v.videoHeight;
    canvas.getContext("2d").drawImage(v, 0, 0);
    return canvas;
  } finally {
    v.removeAttribute("src");
    v.load();
  }
}
export async function reference(canvas) {
  const r = await api("/api/h3/media", {
    json: {
      file_name: "film-frame.png",
      data_b64: canvas.toDataURL().split(",")[1],
    },
    timeout: 300000,
  });
  if (r.kind !== "image" || !r.name) throw Error("未取得參考圖");
  return r.name;
}
