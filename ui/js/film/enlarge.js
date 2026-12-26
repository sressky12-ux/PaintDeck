// 「放大這支」：把已經拍好的片送去 RelayVSR，做出新版本，原片留著。
const LIMIT = 8192;

export function enlargePlan(width, height, scale) {
  if (!(width > 0 && height > 0)) throw Error("還讀不到影片尺寸");
  if (!(scale > 1 && scale <= 4)) throw Error("倍率要大於 1，最多 4 倍");
  const size = [width, height].map((n) => Math.round((n * scale) / 2) * 2);
  if (Math.max(...size) > LIMIT) throw Error("放大後會超過 " + LIMIT + "，請選小一點的倍率");
  return size;
}

/** 放大只會讓輪廓變銳利。小片裡已經糊掉的臉，放大後會糊得更清楚。 */
export const enlargeHint = (width, height) =>
  Math.min(width, height) < 512 ? "原片偏小。近景可以放大，遠處的臉如果已經糊掉，建議直接用大尺寸重拍。" : "原片會留著，隨時能換回來。";

/** send 收 {scale, detail}，送出成功後由呼叫端關閉視窗。 */
export function enlargePanel({ url, send, signal }) {
  const host = document.createElement("div"),
    probe = document.createElement("video");
  host.className = "fc-enlarge";
  host.innerHTML = `<div class="fc-enlarge-row"><b>放大這支</b><label>倍率<input name="scale" type="number" min="1.1" max="4" step="any" value="2" /></label><label>細節 0～1<input name="detail" type="number" min="0" max="1" step="any" placeholder="預設" /></label><span class="fc-enlarge-size"></span><button type="button">開始放大</button></div><p class="fc-note" role="status"></p>`;
  const [scale, detail] = host.querySelectorAll("input"),
    size = host.querySelector("span"),
    go = host.querySelector("button"),
    note = host.querySelector("p");
  let busy = false;
  function paint() {
    go.disabled = true;
    if (!probe.videoWidth) return (size.textContent = "讀取尺寸…");
    try {
      if (!detail.checkValidity()) throw Error("細節要填 0～1，留空用預設");
      const to = enlargePlan(probe.videoWidth, probe.videoHeight, +scale.value);
      size.textContent = probe.videoWidth + "×" + probe.videoHeight + " → " + to.join("×") + (+scale.value > 2 ? " · 放大兩輪" : "");
      go.disabled = busy;
    } catch (e) {
      size.textContent = e.message;
    }
  }
  scale.oninput = detail.oninput = paint;
  probe.onloadedmetadata = () => {
    note.textContent = enlargeHint(probe.videoWidth, probe.videoHeight);
    paint();
  };
  probe.onerror = () => (size.textContent = "讀不到影片尺寸");
  signal.addEventListener("abort", () => {
    probe.removeAttribute("src");
    probe.load();
  });
  go.onclick = async () => {
    busy = true;
    paint();
    note.textContent = "正在送出…";
    try {
      if (await send({ scale: +scale.value, detail: detail.value === "" ? null : +detail.value }) === false) note.textContent = "已取消，沒有送出放大任務";
    } catch (e) {
      note.textContent = e.message;
    } finally {
      busy = false;
      paint();
    }
  };
  paint();
  probe.preload = "metadata";
  probe.src = url;
  return host;
}
