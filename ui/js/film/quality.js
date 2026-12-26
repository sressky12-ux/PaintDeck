// 成片驗收的純計算：只看相鄰畫面差多少，不碰 DOM。實驗室的 film_check.py 照這份逐條翻寫，
// 改門檻或規則時兩邊要一起改；tests/fixtures/film_quality.json 會抓到走樣。
export const SIZE = 64 * 36 * 3;
const BANDS = 4;
// 絕對下限（0～255 的平均色差）擋掉壓縮雜訊；倍數讓動作戲與文戲各用自己的標準。
export const RULES = { cut: 10, flash: 6, times: 3, back: 0.35, calm: 0.3, still: 0.5, drift: 10, shortDrift: 16 };

const round = (n) => Math.floor(n + 0.5);
const rank = (values, share) => {
  if (!values.length) return 0;
  const sorted = Float64Array.from(values).sort();
  return sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * share))];
};

/** 逐塊餵畫面，只留最後三格；長片因此不必把整片縮圖放在記憶體裡。 */
export function meter(size = SIZE) {
  if (!Number.isInteger(size) || size < BANDS * 3 || size % 3) throw Error("縮圖大小無效");
  const pixels = size / 3,
    edges = Array.from({ length: BANDS + 1 }, (_, i) => Math.floor((i * pixels) / BANDS)),
    lags = [[], [], []],
    tones = [];
  let recent = [],
    frames = 0;
  return {
    get frames() {
      return frames;
    },
    get last() {
      return recent.at(-1);
    },
    push(rgb) {
      if (rgb.length % size) throw Error("掃描結果不完整");
      for (let at = 0; at < rgb.length; at += size) {
        const now = rgb.subarray(at, at + size);
        for (let lag = 1; lag <= 3; lag++) {
          const old = recent[recent.length - lag];
          let total = 0;
          if (old) for (let i = 0; i < size; i++) total += Math.abs(now[i] - old[i]);
          lags[lag - 1].push(total / size);
        }
        for (let b = 0; b < BANDS; b++) {
          const sum = [0, 0, 0];
          for (let i = edges[b] * 3; i < edges[b + 1] * 3; i += 3) {
            sum[0] += now[i];
            sum[1] += now[i + 1];
            sum[2] += now[i + 2];
          }
          tones.push(...sum);
        }
        recent.push(now);
        if (recent.length > 3) recent.shift();
        frames++;
      }
      // 傳進來的大緩衝區用完就能回收，不被最後三格的檢視綁住。
      recent = recent.map((x) => x.slice());
    },
    finish: (options = {}) => judge({ frames, lags, tones, edges, ...options }),
  };
}

function judge({ frames, lags, tones, edges, fps = 24, pins = [] }) {
  const [one, two, three] = lags,
    span = Math.max(6, round(fps / 2)),
    moves = one.slice(1),
    lively = rank(moves, 0.8),
    still = lively < RULES.still;
  const around = (from, to) => [
    ...one.slice(Math.max(1, from - span), from),
    ...one.slice(to + 1, to + 1 + span),
  ];
  const pinAt = (from, to = from) => pins.find((p) => p !== null && p >= from - 2 && p <= to + 2) ?? null;

  const flashes = [],
    used = new Set();
  for (let i = 1; i < frames; i++) {
    if (one[i] < RULES.flash) continue;
    for (const length of [1, 2]) {
      const end = i + length;
      if (end >= frames) break;
      const score = Math.min(one[i], one[end]),
        gap = (length === 1 ? two : three)[end];
      if (score < RULES.flash || gap > score * RULES.back) continue;
      // 連續閃爍會把第 80 百分位也墊高，單格閃用中位數才抓得到；兩格閃則可能是一拍二的循環動作，標準要嚴。
      const base = rank(around(i, end), length === 1 ? 0.5 : 0.8);
      if (score < base * RULES.times) continue;
      flashes.push({ frame: i, length, score, ratio: score / Math.max(base, 1), pin: pinAt(i, end - 1) });
      for (let k = i; k <= end; k++) used.add(k);
      i = end;
      break;
    }
  }

  const cuts = [];
  for (let i = 1; i < frames; i++) {
    const score = one[i];
    if (used.has(i) || score < RULES.cut) continue;
    // 動畫常一拍二、一拍三，中位數會剛好落在沒動的格；第 80 百分位才是「有在動時」的幅度。
    const base = rank(around(i, i), 0.8);
    if (score < base * RULES.times) continue;
    const side = [i - 2, i - 1, i + 1, i + 2].map((k) => (k > 0 && k < frames && !used.has(k) ? one[k] : 0));
    // 剪接只有一格突起（壓縮最多糊到隔壁一格）；快速動作會連著好幾格都高。
    if (side[1] >= score || side[0] >= score || side[2] > score || side[3] > score) continue;
    if (side.sort((a, b) => b - a)[1] > score / 2) continue;
    cuts.push({ frame: i, score, ratio: score / Math.max(base, 1), pin: pinAt(i) });
  }

  const freezes = [],
    calm = Math.min(RULES.calm, lively * 0.1),
    least = Math.max(6, round(fps / 3));
  if (!still)
    for (let i = 1; i < frames; i++) {
      if (one[i] > calm) continue;
      const start = i;
      while (i + 1 < frames && one[i + 1] <= calm) i++;
      const length = i - start + 1;
      if (length < least) continue;
      let creep = 0;
      for (let k = start + 2; k <= i; k++) creep += three[k];
      // 很慢的推鏡每格也幾乎不動，但隔三格就看得出累積位移。
      if (creep / (length - 2) > calm * 1.5) continue;
      const last = freezes.at(-1);
      // 停格中的關鍵影格會讓畫面輕輕一跳，兩側都是停格就當同一段。
      if (last && start - (last.start + last.length) === 1 && one[start - 1] <= 1) last.length = start + length - last.start;
      else freezes.push({ start, length });
    }

  const drift = drifting({ frames, tones, edges, fps, cuts });
  return {
    frames,
    median: rank(moves, 0.5),
    changes: Float32Array.from(one),
    cuts,
    flashes,
    freezes,
    drift,
    still,
    ok: !(cuts.length || flashes.length || freezes.length || drift.hit),
  };
}

function drifting({ frames, tones, edges, fps, cuts }) {
  const width = BANDS * 3,
    sums = new Float64Array((frames + 1) * width);
  for (let i = 0; i < frames * width; i++) sums[i + width] = sums[i] + tones[i];
  const tone = (from, to, k) =>
    (sums[to * width + k] - sums[from * width + k]) / (to - from) / (edges[((k / 3) | 0) + 1] - edges[(k / 3) | 0]);
  const color = (from, to) =>
    [0, 1, 2].map((c) => {
      let total = 0;
      for (let b = 0; b < BANDS; b++) total += sums[to * width + b * 3 + c] - sums[from * width + b * 3 + c];
      return round((total / (to - from) / edges[BANDS]) * 10) / 10;
    });
  // 人走動只改到局部；整體染色才會讓上下四帶一起往同一邊偏，所以只算四帶共有的偏移。
  const shift = (a, b, c, d) => {
    let square = 0;
    for (let k = 0; k < 3; k++) {
      let low = Infinity,
        high = -Infinity;
      for (let band = 0; band < BANDS; band++) {
        const v = tone(c, d, band * 3 + k) - tone(a, b, band * 3 + k);
        low = Math.min(low, v);
        high = Math.max(high, v);
      }
      const shared = low > 0 ? low : high < 0 ? high : 0;
      square += shared * shared;
    }
    return Math.sqrt(square / 3);
  };
  const second = round(fps);
  let rate = 0,
    hit = false,
    best = { score: 0, from: color(0, Math.min(frames, second)), to: color(Math.max(0, frames - second), frames), worst: 0 };
  const marks = [0, ...cuts.map((x) => x.frame), frames];
  for (let m = 1; m < marks.length; m++) {
    const start = marks[m - 1],
      end = marks[m],
      length = end - start;
    if (length < second * 3) continue;
    const back = Math.max(second, Math.floor(length / 4));
    let score = 0,
      at = start;
    for (let t = start + Math.floor(length / 2); t + back <= end; t++) {
      const value = shift(start, start + second, t, t + back);
      if (value > score) {
        score = value;
        at = t;
      }
    }
    // 短鏡頭只要運鏡取到別的背景，平均色就會變；長鏡頭平均下來才看得出真正的染色。
    const limit = length < fps * 15 ? RULES.shortDrift : RULES.drift;
    if (score / limit <= rate) continue;
    // 溶接、開燈是短時間換過去；漂移是慢慢累積。切八等分，相鄰兩步就走完七成的不算漂移。
    const mean = (from, to, c) => {
      let total = 0;
      for (let b = 0; b < BANDS; b++) total += tone(from, to, b * 3 + c);
      return total / BANDS;
    };
    const steps = Array.from({ length: 8 }, (_, i) =>
      [0, 1, 2].map((c) => mean(start + Math.floor((i * length) / 8), start + Math.floor(((i + 1) * length) / 8), c)),
    );
    const way = [0, 1, 2].map((c) => mean(at, at + back, c) - mean(start, start + second, c)),
      whole = way[0] * way[0] + way[1] * way[1] + way[2] * way[2];
    let jump = 0;
    for (let i = 0; i < 6; i++) {
      let part = 0;
      for (let c = 0; c < 3; c++) part += way[c] * (steps[i + 2][c] - steps[i][c]);
      jump = Math.max(jump, part / whole);
    }
    if (jump > 0.7) continue;
    rate = score / limit;
    hit = rate >= 1;
    best = { score, from: color(start, start + second), to: color(at, at + back), worst: at + Math.floor(back / 2) };
  }
  return { ...best, hit };
}

/** 一次給整段資料；長片請改用 meter 分塊餵，中間才能讓出畫面。 */
export function analyze(rgb, { frames, size = SIZE, fps = 24, pins = [] } = {}) {
  if (frames !== undefined && rgb.length !== frames * size) throw Error("掃描結果不完整");
  const m = meter(size);
  m.push(rgb);
  return m.finish({ fps, pins });
}

const stamp = (frame, fps) => {
  const minutes = Math.floor(frame / fps / 60);
  return (minutes ? minutes + " 分 " : "") + (frame / fps - minutes * 60).toFixed(2) + " 秒";
};
/** 可疑處依時間排好，畫面與文字報告共用。pair 是最能看出問題的前後兩格。 */
export function findings(r, fps = 24) {
  const pinned = (x) => (x.pin === null ? "" : "，緊貼姿勢釘格 " + x.pin);
  const strength = (x) => "變化 " + x.score.toFixed(1) + "，鄰近的 " + x.ratio.toFixed(1) + " 倍" + pinned(x);
  return [
    ...r.cuts.map((x) => ({ type: "硬切", frame: x.frame, pair: [x.frame - 1, x.frame], detail: strength(x) })),
    ...r.flashes.map((x) => ({
      type: "閃格",
      frame: x.frame,
      pair: [x.frame - 1, x.frame],
      detail: x.length + " 格後回來；" + strength(x),
    })),
    ...r.freezes.map((x) => ({
      type: "停格",
      frame: x.start,
      pair: [x.start - 1, x.start + x.length - 1],
      detail: "連續 " + x.length + " 格沒動（" + (x.length / fps).toFixed(2) + " 秒）",
    })),
    ...(r.drift.hit
      ? [
          {
            type: "色調漂移",
            frame: r.drift.worst,
            pair: [r.cuts.reduce((n, x) => (x.frame <= r.drift.worst ? x.frame : n), 0), r.drift.worst],
            detail: "整體色差 " + r.drift.score.toFixed(1) + "，RGB " + r.drift.from.join("/") + " → " + r.drift.to.join("/") + "；若是刻意換光可略過",
          },
        ]
      : []),
  ]
    .sort((a, b) => a.frame - b.frame)
    .map((x) => ({ ...x, time: stamp(x.frame, fps) }));
}
export const UNSEEN = "沒檢查：手指與臉的變形、文字、口型、聲音、劇情連貫，這些要人眼與耳朵確認。";
export function report(r, { title = "", fps = 24 } = {}) {
  const rows = findings(r, fps);
  return [
    "成片驗收" + (title ? "｜" + title : ""),
    r.frames + " 格，" + stamp(r.frames, fps) + "；每格變化中位數 " + r.median.toFixed(2) + "（格號從 0 起算）",
    "已檢查：硬切、閃格、停格、色調漂移。",
    ...(r.still ? ["整段本來就近乎靜止，所以不判停格。"] : []),
    ...(rows.length
      ? ["可疑 " + rows.length + " 處：", ...rows.map((x) => "・" + x.type + "｜第 " + x.frame + " 格（" + x.time + "）｜" + x.detail)]
      : ["以上四項都沒有發現問題。"]),
    UNSEEN,
  ].join("\n");
}
