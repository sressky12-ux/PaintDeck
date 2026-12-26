"""片長、分窗、動作段落、姿勢格號的算法。純函式，不碰 ComfyUI。分窗照 tela 0.5.26 的 plan_windows 逐式搬過來。"""
import re

FPS = 24
FRAME_MAX = 144000  # 100 分鐘；只防欄位溢位，跑不跑得完由機器決定


def round_up(frames):
    """Tela 實際會拍的格數：往上補到 17k+5"""
    return frames + (5 - frames) % 17


def windows(frames, win, overlap):
    """這個片長會切成幾窗。win=0＝不指定（當一窗算）"""
    if frames <= 0 or win <= 0:
        return 1
    n = round_up(frames)
    total = 2 if n <= 5 else (n - 5) // 17 * 5 + 2
    size = 5 * max(2, (win + 3) // 17) + 2
    if total < 12 or total <= size:
        return 1
    if overlap > 0:
        want = min(max(round(overlap * 5 / 17), 5), size - 5)
        stride = min(max((size - want + 2) // 5 * 5, 5), size - 5)
    else:
        stride = size - 12 if size >= 27 else 15 if size == 22 else max(5, (size - 7) // 5 * 5)
    return 1 + -(-(total - size) // stride)


def beats(text):
    found = [s.strip() for s in text.split("||")]
    found = [s for s in found if s]
    if not found:
        raise ValueError("動作腳本是空的：至少寫一段；要讓每一窗做不同動作，用 || 分段，幾段都可以。")
    return found


def spread(parts, count):
    """把段落平均攤到 count 窗：段數少就連續重複，段數多就把相鄰幾段併進同一窗"""
    n = len(parts)
    if n <= count:
        return [parts[i * n // count] for i in range(count)]
    return ["\n".join(parts[i * n // count:(i + 1) * n // count]) for i in range(count)]


def advice(n, count):
    if n == count:
        return f"{count} 窗、{n} 段：一窗一段，剛好。"
    if n == 1:
        return f"{count} 窗、1 段：每一窗都用同一段。想分段的話寫 {count} 段。"
    if n < count:
        return f"{count} 窗、{n} 段：Tela 會讓最後一段重複 {count - n + 1} 窗；補到 {count} 段，或選「平均攤到每一窗」。"
    return f"{count} 窗、{n} 段：多出來的 {n - count} 段 Tela 會直接丟掉；刪到 {count} 段、加長片子，或選「平均攤到每一窗」。"


def _frame(token, last, unit):
    low = token.lower()
    if low in ("last", "end", "最後"):
        if last is None:
            raise ValueError("寫 last 要先填片長（frames）")
        return last
    clock = re.fullmatch(r"(\d+):(\d{1,2}(?:\.\d+)?)", low)
    if clock:
        return round((int(clock[1]) * 60 + float(clock[2])) * FPS)
    number = re.fullmatch(r"(\d+(?:\.\d+)?)\s*(s|sec|秒|f|格)?", low)
    if not number:
        raise ValueError(f"看不懂格號「{token}」：可寫 170、7.08s、1:05、last，留空＝只當參考，#170 或 off＝停用這張")
    kind = {"s": "秒", "sec": "秒", "秒": "秒", "f": "格", "格": "格"}.get(number[2], unit)
    if kind == "秒":
        return round(float(number[1]) * FPS)
    if "." in number[1]:
        raise ValueError(f"格號「{token}」不是整數；要用秒請寫 {number[1]}s")
    return int(number[1])


def pins(text, count, length=0, unit="格", even=False):
    """每張圖一個位置，回傳長度＝count 的清單：整數＝釘在那一格、None＝只當參考、False＝停用"""
    text = text.rstrip()
    tokens = [t.strip() for t in re.split(r"[ \t]*(?:[,，、;；][ \t]*\n?|\n)", text)] if text else []
    extra = [t for t in tokens[count:] if t]
    if extra:
        raise ValueError(f"只有 {count} 張圖，格號卻多了 {len(extra)} 個：{'、'.join(extra)}")
    tokens = (tokens + [""] * count)[:count]
    last = length - 1 if length > 0 else None
    out, blank = [], []
    for i, token in enumerate(tokens):
        if token.startswith("#") or token.lower() in ("off", "停用"):
            out.append(False)
        elif token.lower() in ("none", "-", "參考"):
            out.append(None)
        elif token:
            out.append(_frame(token, last, unit))
        else:
            out.append(None)
            blank.append(i)
    if even and blank:
        if last is None:
            raise ValueError("平均分配要知道片長：請填 frames，或從「拍攝規格」接過來。")
        slots = [i for i, v in enumerate(out) if i in blank or (v is not None and v is not False)]
        for edge, value in ((slots[-1], last if len(slots) > 1 else 0), (slots[0], 0)):
            if edge in blank:
                out[edge] = value
        known = [k for k, i in enumerate(slots) if out[i] is not None]
        for a, b in zip(known, known[1:]):
            lo, hi = out[slots[a]], out[slots[b]]
            for k in range(a + 1, b):
                out[slots[k]] = lo + round((hi - lo) * (k - a) / (b - a))
    used = [v for v in out if v is not None and v is not False]
    limit = round_up(length) if length > 0 else None
    over = [v for v in used if limit is not None and v >= limit]
    if over:
        raise ValueError(f"格號 {'、'.join(map(str, over))} 超出片長（Tela 這次拍 {limit} 格，最後一格是 {limit - 1}）")
    if len(set(used)) != len(used):
        raise ValueError("有兩張圖釘在同一格：" + "、".join(str(v) for v in sorted({v for v in used if used.count(v) > 1})))
    return out


def pin_text(values):
    """上游 pins 欄位的格式；全部都不釘時 Tela 要求整欄留空"""
    return ",".join("none" if v is None else str(v) for v in values) if any(v is not None for v in values) else ""
