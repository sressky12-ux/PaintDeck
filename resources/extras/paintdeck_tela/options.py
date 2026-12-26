"""Tela 逐次拍攝的額外參數：哪些 key 能從 ComfyUI 送、一行一個怎麼寫。純函式，不碰 ComfyUI。

清單對照 tela 0.5.26 原始碼（src/engine/options.cpp、src/models/h3/options.cpp 的 HttpPolicy，
apps/tela/render_spec.cpp 的 apply_spec_field）。不在清單上的先擋下來講清楚；新版 Tela 多出來的用「略過檢查」送。
"""
import difflib
import re

# 逐次拍攝可以改的
ALLOW = frozenset("""
spectral cfg prompt-neg sampler steps megapixels resume-step window-frames window-overlap window-rope window-blend
prefix-noise-aug audio knots shift guide-megapixels sheet-megapixels ref-tokens ref-vlm-drop remake pins keyframe-until
denoise diff-diffusion facefix guidance slg spark spark-warmup spark-min-rows spark-topk spark-tau spark-reblock-reuse
step-cache step-cache-thresh step-cache-alpha swiglu-quant reuse-schedule reuse reuse-blocks reuse-anchor ref-cache
frames crf pix-fmt video-codec video-preset
""".split())
# 只收裸檔名（可以帶 :強度 這類後綴），服務自己去模型資料夾找
BARE = frozenset(("model", "checkpoint", "lora", "dial", "upscaler", "controlnet", "refmod", "latent-upscaler"))
# 要上傳的素材
MEDIA = {"canvas": "上游的 Tela Inpaint / Canvas", "mask": "上游的 Tela Inpaint / Canvas",
         "first-frame": "拍攝節點的 first_frame", "last-frame": "拍攝節點的 last_frame",
         "extend": None, "dub": None, "control": None, "ref-mask": None}
# 拍攝節點每次都會送，而且排在額外參數後面套用，寫在這裡一定被蓋掉
TAKEN = {"prompt": "拍攝節點的 prompt", "size": "拍攝節點的 size", "width": "拍攝節點的 size", "height": "拍攝節點的 size",
         "seed": "拍攝節點的 seed", "seconds": "拍攝節點的 seconds，或在這裡改寫 frames=格數"}
# 開服務時才能決定的
SERVER = frozenset("""
text-encoder tokenizer act-scales hadamard device encode-cache preload-codecs strict-fastpath one-shot oneshot vram-budget
ram-budget gpu-limit preview residency quant cuda-graph video-vae video-vae-decode image-vae audio-vae dwd-adapter
plato-key refiner-residency qkv-chunk
""".split())
# 會寫檔、改模型根目錄，或只給命令列用的
NEVER = frozenset("""
reset preset models hessians capture-hessians format decode spill-dir prompt-refs stop-after-step stop-preview save-request
av-lambda keep-int8-blocks out name metadata from request shots guides
""".split())
REPEAT = frozenset(("lora", "dial", "refmod", "extend", "quant"))
BLENDS = ("", "warmup", "pin", "average", "auto")


def split_line(line):
    """key=value 或直接貼命令列的 --key value；回傳 (key, value)，沒有值時 value 是 None"""
    text = line.strip()
    cli = text.startswith("--")
    text = text[2:] if cli else text
    head = re.match(r"[A-Za-z][A-Za-z0-9_-]*", text)
    if not head:
        raise ValueError(f"看不懂這一行：{line.strip()}（要寫成 key=value，一行一個；# 開頭＝停用）")
    key, rest = head.group().lower().replace("_", "-"), text[head.end():]
    if key == "dials":
        key = "dial"
    if rest.lstrip().startswith("="):
        return key, rest.lstrip()[1:].strip()
    if not rest.strip():
        return key, None
    if cli and rest[0].isspace():
        return key, rest.strip()
    raise ValueError(f"看不懂這一行：{line.strip()}（要寫成 key=value，一行一個；# 開頭＝停用）")


def entries(text):
    """有效的行；空行和 # 開頭的略過"""
    return [split_line(s) for s in (text or "").splitlines() if s.strip() and not s.strip().startswith("#")]


def check(key, value):
    """這個 key 送得出去嗎；不行就講清楚該改填哪裡"""
    if key in ("ref", "refs", "image", "images", "video", "videos", "audios", "input-reference"):
        raise ValueError(f"{key}：參考素材請接「姿勢圖＋格號」或上游的 Tela References，不能寫在額外參數")
    if key in TAKEN:
        raise ValueError(f"{key}：請改{TAKEN[key]}；寫在這裡會被拍攝節點的欄位蓋掉")
    if key in SERVER:
        raise ValueError(f"{key}：開服務時才能決定，逐次拍攝不能改；請填到「Tela 本機服務」的欄位或它的 server_args")
    if key in NEVER:
        raise ValueError(f"{key}：會寫檔、改模型位置或只給命令列用，Tela 服務不收")
    if key in MEDIA:
        low = value.lower()
        if low in ("off", "none") or low.startswith("data:"):
            return
        where = f"請改接{MEDIA[key]}" if MEDIA[key] else ("要從本機路徑讀，請在「Tela 本機服務」的 server_args 加 allow-local-paths，"
                                                      "再把這裡的「略過檢查」打開")
        raise ValueError(f"{key}：Tela 服務預設不收檔案路徑；{where}")
    if key in BARE:
        base = value.split(":", 1)[0]
        if not base or re.search(r"[\\/]|\.\.", value) or re.match(r"[A-Za-z]:", value):
            raise ValueError(f"{key}：只能寫檔名、不能帶資料夾（Tela 會自己到模型資料夾和子資料夾找），收到 {value or '空白'}")
        return
    if key not in ALLOW:
        close = difflib.get_close_matches(key, sorted(ALLOW | BARE), 1)
        raise ValueError(f"{key}：Tela 0.5.26 沒有這個拍攝參數{f'，是不是要寫 {close[0]}' if close else ''}。"
                         "新版 Tela 才有的，把「略過檢查」打開就能送")


def merge(pairs):
    """同一個 key 寫兩次時後面的算；LoRA 這類可以重複的全部保留"""
    last = {k: i for i, (k, _) in enumerate(pairs)}
    return [(k, v) for i, (k, v) in enumerate(pairs) if k in REPEAT or last[k] == i]


def lines(pairs):
    return "\n".join(f"{k}={v}" for k, v in pairs)


def parse(text, skip_check=False):
    out, bad = [], []
    for key, value in entries(text):
        try:
            if value is None:
                raise ValueError(f"{key}：少了值，開關類請寫 {key}=on")
            if not skip_check:
                check(key, value)
            out.append((key, value))
        except ValueError as e:
            bad.append(str(e))
    if bad:
        raise ValueError("額外參數有問題：\n- " + "\n- ".join(bad))
    return out


def blend(mode, steps=0, carry=0):
    """warmup[:步數[:帶過去的格數]]、pin[:帶過去的格數]；0＝交給 Tela"""
    if mode not in BLENDS:
        raise ValueError(f"接窗方式請選 {'、'.join(b for b in BLENDS if b)}")
    if carry and carry < 5:
        raise ValueError("帶過去的格數至少 5（Tela 的下限），0＝交給 Tela")
    if mode == "warmup":
        return f"warmup:{steps or 'auto'}:{carry}" if carry else f"warmup:{steps}" if steps else "warmup"
    return f"pin:{carry}" if mode == "pin" and carry else mode
