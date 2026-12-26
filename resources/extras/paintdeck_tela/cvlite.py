"""沒裝 opencv 的 ComfyUI 也能選格：只做選格台用到的那幾個 cv2 函式（numpy＋Pillow，ComfyUI 本來就有）。

對齊 cv2 的地方：灰階用同一組 14 位元定點係數；Sobel／Laplacian 用 3×3 核心、邊界 BORDER_REFLECT_101；
縮小用跟 cv2 INTER_AREA 一樣的部分覆蓋面積權重。LANCZOS 只用在放大參考圖，Pillow 是 3 瓣、cv2 是 4 瓣，看不出差別。
"""
import numpy as np
from PIL import Image

COLOR_RGB2GRAY = 7
CV_32F = 5
INTER_AREA = 3
INTER_LANCZOS4 = 4


def cvtColor(rgb, code):
    if code != COLOR_RGB2GRAY:
        raise ValueError("cvlite 只支援 RGB 轉灰階")
    r, g, b = (rgb[..., i].astype(np.uint32) for i in range(3))
    return ((r * 4899 + g * 9617 + b * 1868 + 8192) >> 14).astype(np.uint8)


def _pad(img):
    return np.pad(img.astype(np.float32), 1, mode="reflect")  # numpy 的 reflect＝cv2 的 REFLECT_101


def _conv3(img, k):
    p = _pad(img)
    h, w = img.shape
    out = np.zeros((h, w), np.float32)
    for y in range(3):
        for x in range(3):
            if k[y][x]:
                out += k[y][x] * p[y:y + h, x:x + w]
    return out


def Sobel(gray, depth, dx, dy):
    if (dx, dy) == (1, 0):
        return _conv3(gray, ((-1, 0, 1), (-2, 0, 2), (-1, 0, 1)))
    if (dx, dy) == (0, 1):
        return _conv3(gray, ((-1, -2, -1), (0, 0, 0), (1, 2, 1)))
    raise ValueError("cvlite 的 Sobel 只支援一階")


def Laplacian(gray, depth):
    return _conv3(gray, ((0, 1, 0), (1, -4, 1), (0, 1, 0)))


def _area(n_in, n_out):
    """cv2 INTER_AREA 縮小：每個輸出格吃到的輸入格比例（部分覆蓋照長度算）"""
    s = n_in / n_out
    w = np.zeros((n_out, n_in))
    for i in range(n_out):
        lo, hi = i * s, (i + 1) * s
        for j in range(int(lo), min(n_in, int(np.ceil(hi)))):
            w[i, j] = (min(hi, j + 1) - max(lo, j)) / s
    return w


def resize(img, size, interpolation=INTER_AREA):
    w, h = size
    ih, iw = img.shape[:2]
    if interpolation == INTER_AREA and w <= iw and h <= ih:
        out = np.tensordot(_area(ih, h), img.astype(np.float64), axes=(1, 0))  # 先縮高
        out = np.moveaxis(np.tensordot(out, _area(iw, w), axes=(1, 1)), -1, 1)  # 再縮寬
        if img.dtype == np.uint8:
            return np.clip(np.rint(out), 0, 255).astype(np.uint8)
        return out.astype(np.float32)
    mode = Image.BOX if interpolation == INTER_AREA else Image.LANCZOS
    if img.dtype == np.uint8:
        return np.asarray(Image.fromarray(img).resize((w, h), mode))
    if img.ndim == 2:
        return np.asarray(Image.fromarray(img.astype(np.float32), "F").resize((w, h), mode))
    return np.stack([resize(img[..., c], size, interpolation) for c in range(img.shape[2])], -1)


def addWeighted(a, wa, b, wb, gamma):
    return np.clip(np.rint(a.astype(np.float32) * wa + b.astype(np.float32) * wb + gamma), 0, 255).astype(np.uint8)
