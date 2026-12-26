"""把任何長寬比的圖放進指定尺寸。auto：比例接近就直接縮放（448×800 收 0.50～0.65，跟舊版同一個範圍），差太多就照原圖比例。"""
import math

import numpy as np

FITS = ("auto", "crop", "pad", "stretch")


def close(w, h, tw, th):
    return 0.50 / 0.56 - 1e-9 <= (w / h) / (tw / th) <= 0.65 / 0.56 + 1e-9


def target(w, h, tw, th, fit):
    """輸出尺寸。寬高都 0＝沿用；只填一邊＝另一邊照比例；auto 遇到差太多的比例就換成同樣像素量、照原圖比例的尺寸"""
    if not tw and not th:
        return w, h
    if not tw or not th:
        return (tw or max(2, round(th * w / h / 2) * 2)), (th or max(2, round(tw * h / w / 2) * 2))
    if fit == "auto" and not close(w, h, tw, th):
        s = math.sqrt(tw * th / (w * h))
        return max(16, round(w * s / 16) * 16), max(16, round(h * s / 16) * 16)
    return tw, th


def direct(im, size, fit):
    return fit == "stretch" or (fit == "auto" and close(im.shape[1], im.shape[0], *size))


def conform(resize, im, size, fit, interpolation):
    """resize＝cv2.resize 或 cvlite.resize"""
    if fit not in FITS:
        raise ValueError(f"放進尺寸的方式請選 {'、'.join(FITS)}")
    tw, th = size
    h, w = im.shape[:2]
    if direct(im, size, fit):
        return resize(im, size, interpolation=interpolation)
    if fit == "pad":
        s = min(tw / w, th / h)
        iw, ih = min(tw, max(1, round(w * s))), min(th, max(1, round(h * s)))
        out = np.zeros((th, tw, im.shape[2]), im.dtype)
        x, y = (tw - iw) // 2, (th - ih) // 2
        out[y:y + ih, x:x + iw] = resize(im, (iw, ih), interpolation=interpolation)
        return out
    cw, ch = (min(w, max(1, round(h * tw / th))), h) if w * th > h * tw else (w, min(h, max(1, round(w * th / tw))))
    x, y = (w - cw) // 2, (h - ch) // 2
    return resize(np.ascontiguousarray(im[y:y + ch, x:x + cw]), size, interpolation=interpolation)
