"""Temporal selection, not a face detector. All distances are measured on the CPU."""
import av
import numpy as np

try:
    import cv2
except ImportError:  # 免安裝版 ComfyUI 沒帶 opencv
    from . import cvlite as cv2


def luma(rgb):
    return cv2.cvtColor(rgb, cv2.COLOR_RGB2GRAY)


def upright(gray, w, h):
    """描述子的格子是照直幅定的；橫幅就把長短邊對調，才不會壓扁成另一種比例"""
    return (h, w) if gray.shape[1] > gray.shape[0] else (w, h)


def detail(gray):
    edges = cv2.Sobel(gray, cv2.CV_32F, 1, 0)**2 + cv2.Sobel(gray, cv2.CV_32F, 0, 1)**2
    energy = cv2.Laplacian(gray, cv2.CV_32F)**2
    cells = upright(gray, 8, 14)
    gradient = cv2.resize(edges, cells, interpolation=cv2.INTER_AREA)
    high = cv2.resize(energy, cells, interpolation=cv2.INTER_AREA)
    return float(np.median(np.sqrt(high / (gradient + 1))[gradient >= np.percentile(gradient, 60)]))


def plane(gray):
    return cv2.resize(gray, upright(gray, 32, 48), interpolation=cv2.INTER_AREA).astype(np.float32)


def robust(values):
    lo, hi = np.percentile(values, [10, 90])
    return np.clip((values - lo) / max(hi - lo, 1e-5), 0, 1)


def decoded(media, stream, trim):
    """trim＝(起點秒, 長度秒)；LoadVideo 之後有人先剪過，就只看剪過的那段"""
    start, length = trim
    for i, frame in enumerate(media.decode(stream)):
        if start or length:
            t = float(frame.time or 0)
            if t < start - 1e-4:
                continue
            if length and t >= start + length - 1e-4:
                return
        yield i, frame


def select(source, count=9, trim=(0, 0), allow_static=False):
    if count < 1:
        raise ValueError("至少要選 1 張。")
    # Keep only small descriptors until the candidate indices have been chosen.
    planes, sharp, clipped, numbers = [], [], [], []
    with av.open(source) as media:
        stream = media.streams.video[0]
        for number, frame in decoded(media, stream, trim):
            gray = frame.to_ndarray(format="gray")
            h, w = gray.shape
            crop = gray[h//16:h-h//16, w//10:w-w//10]
            if crop.size == 0:
                raise ValueError("影片尺寸過小。")
            numbers.append(number)
            planes.append(plane(crop))
            scaled = cv2.resize(crop, upright(crop, 288, 448), interpolation=cv2.INTER_AREA)
            sharp.append(detail(scaled))
            clipped.append(float(np.mean((scaled < 5) | (scaled > 250))))
    total = len(planes)
    if total <= count:
        raise ValueError(f"試片只有 {total} 格，選不出 {count} 張（第 0 格留給首圖）；請換長一點的試片或少選幾張。")
    planes = np.stack(planes)
    motion = np.mean(np.abs(np.diff(planes, axis=0)), axis=(1, 2))
    jumps = np.maximum(np.r_[0, motion], np.r_[motion, 0])
    clipped = np.array(clipped)
    quality = robust(np.asarray(sharp)) - 0.36 * robust(jumps) - 1.5 * clipped
    quality[jumps > max(28, 5 * np.median(motion))] -= 2
    selected, report = [], []
    # Chronological bins prevent the picker from spending every slot on one sharp pose.
    for group in np.array_split(np.arange(1, total), count):
        previous = np.asarray([0] + selected)
        novelty = np.full(len(group), np.inf)
        for p in previous:
            novelty = np.minimum(novelty, np.abs(planes[group] - planes[p]).mean(axis=(1, 2)))
        gaps = group - previous[-1]
        scores = quality[group] + 0.63 * np.clip(novelty/14, 0, 1)
        scores -= (novelty < 1.1) * 0.8 + (gaps < max(2, total//24)) * 1.4
        scores -= 0.15 * np.abs(group - group.mean()) / len(group)
        offset = int(np.argmax(scores))
        index = int(group[offset])
        selected.append(index)
        report.append(dict(frame=index, detail=round(sharp[index], 4),
                           change=round(float(novelty[offset]), 2), near_duplicate=bool(novelty[offset] < 1.1)))
    if all(item["near_duplicate"] for item in report) and not allow_static:
        raise ValueError(f"試片幾乎靜止，找不到 {count} 個有變化的動作。請換一段試片，或把「靜止就停」關掉照樣選。")
    if hasattr(source, "seek"):
        source.seek(0)
    chosen = []
    with av.open(source) as media:
        for number, frame in decoded(media, media.streams.video[0], trim):
            if number == numbers[selected[len(chosen)]]:
                chosen.append(frame.to_ndarray(format="rgb24"))
                if len(chosen) == len(selected):
                    break
    if len(chosen) != count:
        raise ValueError("試片兩次解碼的格數不一致。")
    return chosen, report


def compare(raw, baseline, proposal, structure=9, color=7, detail_min=0.97, detail_max=1.65):
    h,w = raw.shape[:2]
    test = cv2.resize(proposal, (w,h), interpolation=cv2.INTER_AREA)
    reference = cv2.resize(baseline, (w,h), interpolation=cv2.INTER_AREA)
    change = float(np.abs(plane(luma(raw)) - plane(luma(test))).mean())
    ratio = detail(luma(test)) / max(1e-5, detail(luma(reference)))
    distance = np.max(np.abs(raw.mean(axis=(0,1)) - test.mean(axis=(0,1))))
    reason = ("structure" if change > structure else "color" if distance > color else
              "detail" if ratio < detail_min or ratio > detail_max else "keep")
    return dict(decision=reason, detail_ratio=round(ratio, 4), delta=round(change, 2))
