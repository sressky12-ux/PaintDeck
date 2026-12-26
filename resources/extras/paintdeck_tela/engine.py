"""繪匣 · Tela 本機服務：要用時才開一個 tela serve，閒置自己卸載顯存；import 時不找模型、不開服務。

去哪裡找（都找不到就在節點上講清楚缺什麼）：
- tela 執行檔：PAINTDECK_TELA_EXE → PAINTDECK_TELA_ROOT\\bin\\bin\\tela.exe（繪匣開 ComfyUI 時會設）→ PATH 上的 tela
- 主模型、文字編碼器：ComfyUI 各模型資料夾旁邊的 tela\\diffusion_models、tela\\text_encoders（含 extra_model_paths 設的外部資料夾）
  → PAINTDECK_TELA_ROOT\\models → TELA_MODELS → ComfyUI 自己的 diffusion_models、text_encoders（連子資料夾）
- VAE：ComfyUI 的 vae 資料夾（tela 從 COMFYUI_MODELS\\vae 讀）
"""
import atexit
import http.client
import json
import logging
import os
import re
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time
from pathlib import Path

import folder_paths

from . import options

TEXT = "qwen3vl_32b_minimax_h3_int4.safetensors"
VAE = "minimax_h3_video_vae_int8_convrot.safetensors"
DEFAULT = "eros-v1-int4.safetensors"
AUTO = "auto"
EXT = (".safetensors", ".sft")
# 會寫檔、改模型根目錄、對外開門，或這個節點自己要用的旗標
MANAGED = frozenset("""
listen port models work-dir spill-dir capture-hessians save-request stop-preview stop-after-step out name metadata from request
cors-origin api-key api-key-file checkpoint text-encoder video-vae-decode vram-budget idle-unload-seconds start-free offline
""".split())
LOCK = threading.Lock()
_services = {}  # 設定 → (行程, 埠)；最近用的排最後
_probed = {}


def tela_root():
    v = os.environ.get("PAINTDECK_TELA_ROOT", "").strip()
    return Path(v) if v else None


def exe():
    v = os.environ.get("PAINTDECK_TELA_EXE", "").strip()
    name = "tela.exe" if sys.platform == "win32" else "tela"
    found = [Path(v)] if v else []
    root = tela_root()
    if root:
        found += [root / "bin" / "bin" / name, root / "bin" / name]
    hit = shutil.which("tela")
    if hit:
        found.append(Path(hit))
    return next((p for p in found if p.is_file()), None)


def model_roots():
    """會放 tela 模型的資料夾（底下有 diffusion_models、text_encoders），照優先順序、不重複"""
    out = [Path(folder_paths.models_dir) / "tela"]
    for kind in ("diffusion_models", "text_encoders", "vae", "loras"):
        try:
            out += [Path(p).parent / "tela" for p in folder_paths.get_folder_paths(kind)]
        except KeyError:
            pass
    root = tela_root()
    if root:
        out.append(root / "models")
    if os.environ.get("TELA_MODELS"):
        out.append(Path(os.environ["TELA_MODELS"]))
    seen, uniq = set(), []
    for p in out:
        k = os.path.normcase(str(p))
        if k not in seen and p.is_dir():
            seen.add(k)
            uniq.append(p)
    return uniq


def comfy_files(kind):
    """ComfyUI 自己認得的檔（含子資料夾）；清單由 ComfyUI 依資料夾修改時間更新，新放的檔不用重開"""
    try:
        return [n for n in folder_paths.get_filename_list(kind) if n.lower().endswith(EXT)]
    except KeyError:
        return []


def find(kind, name):
    hit = next((r / kind / name for r in model_roots() if (r / kind / name).is_file()), None)
    if hit is None and name in comfy_files(kind):
        full = folder_paths.get_full_path(kind, name)
        hit = Path(full) if full else None
    return hit


def tela_files(kind):
    """tela 專用資料夾裡的檔，照名字排"""
    names = []
    for r in model_roots():
        d = r / kind
        for f in sorted(d.iterdir()) if d.is_dir() else []:
            if f.suffix.lower() in EXT and f.is_file() and f.name not in names:
                names.append(f.name)
    return sorted(names, key=str.lower)


def is_h3_video(path):
    """ComfyUI 的 diffusion_models 什麼模型都有，看檔頭認出 H3 影片模型（同時有影像與聲音的輸入層）"""
    try:
        st = os.stat(path)
        key = (str(path), st.st_size, st.st_mtime_ns)
        if key not in _probed:
            with open(path, "rb") as f:
                size = struct.unpack("<Q", f.read(8))[0]
                keys = json.loads(f.read(size)) if size < 64 << 20 else {}
            _probed[key] = all(any(k.endswith(part) for k in keys)
                               for part in ("audio_patch_proj.weight", "video_patch_proj.weight"))
        return _probed[key]
    except (OSError, ValueError, struct.error):
        return False


def installed():
    """能當底模的檔；RelayVSR 放大器放在同一個資料夾，但不能當底模"""
    names = [n for n in tela_files("diffusion_models") if not n.lower().startswith("relayvsr")]
    names += [n for n in comfy_files("diffusion_models")
              if n not in names and is_h3_video(folder_paths.get_full_path("diffusion_models", n) or n)]
    return sorted(names, key=lambda n: (n != DEFAULT, n.lower()))


def default_checkpoint():
    return (installed() or [DEFAULT])[0]


def checkpoints():
    """選單用：第一個就是預設。一個都沒有就只列預設名，執行時再講缺什麼"""
    return installed() or [DEFAULT]


def text_encoders():
    names = tela_files("text_encoders")
    return [AUTO, *names, *(n for n in comfy_files("text_encoders") if n not in names)]


def video_vaes():
    return [AUTO, *comfy_files("vae")]


def loras():
    """圖片和影片的 LoRA 都在同一個資料夾；放在 h3 子資料夾或檔名有 h3 的排前面"""
    return sorted(comfy_files("loras"), key=lambda n: ("h3" not in n.lower(), n.lower()))


def dit_quant(name):
    """量化跟著檔名走（跟繪匣片場同一套）：nvfp4 自帶格式、int8 → int8、其他（INT4 預量化）→ w4a8"""
    low = name.lower()
    if "nvfp4" in low:
        return []
    return ["--quant", "dit=int8" if "int8" in low else "dit=w4a8"]


def vae_root(name=VAE):
    for p in folder_paths.get_folder_paths("vae"):
        if (Path(p) / name).is_file():
            return Path(p).parent
    return None


def budget_text(text):
    """顯存上限：auto、10gb、10240mb，只寫數字當 MB"""
    low = str(text).strip().lower().replace(" ", "")
    if low in ("", AUTO):
        return AUTO
    hit = re.fullmatch(r"(\d+(?:\.\d+)?)(mb|mib|gb|gib|)", low)
    if not hit or float(hit[1]) <= 0:
        raise ValueError(f"顯存上限「{text}」看不懂；可寫 auto、10gb、10240mb，只寫數字當 MB")
    return low if hit[2] else f"{low}mb"


def server_flags(text):
    """伺服器層級的額外參數：一行一個 key=value，或直接貼 --key value；沒有值＝純開關"""
    out = []
    for key, value in options.entries(text):
        if key in MANAGED:
            raise ValueError(f"server_args 不能寫 {key}：這個由節點欄位管理，或是會寫檔、改模型位置、對外開放")
        out += [f"--{key}"] if value is None else [f"--{key}", value]
    return out


def lora_name(name):
    """影片 LoRA 只能給裸檔名（tela serve 不收含路徑的 options）。tela 會在 TELA_MODELS\\loras 和
    COMFYUI_MODELS\\loras（含子資料夾，例如 loras\\h3）找；這裡先確認放的位置它找得到，找不到就講清楚"""
    try:
        listed = folder_paths.get_filename_list("loras")
    except KeyError:
        listed = []
    found = [Path(p) for p in (folder_paths.get_full_path("loras", r) for r in listed if Path(r).name == name) if p]
    found += [r / "loras" / name for r in model_roots() if (r / "loras" / name).is_file()]
    if not found:
        raise RuntimeError(f"找不到影片 LoRA：{name}（請放進 ComfyUI 的 loras 資料夾，子資料夾也可以）")
    vae = vae_root()
    seen = [p / "loras" for p in model_roots()] + ([vae / "loras"] if vae else [])
    reachable = [f for f in found if any(_inside(f, d) for d in seen)]
    if len({f.stat().st_size for f in reachable}) > 1:
        logging.warning("有好幾個不同的 %s，Tela 只認檔名，會用它先找到的那個：%s", name, "、".join(map(str, reachable)))
    if reachable:
        return name
    raise RuntimeError(f"{name} 在 {found[0].parent}，Tela 找不到那裡；請搬到 "
                       + "、".join(str(d) for d in seen) + " 其中一個（子資料夾也可以），"
                       + "或在「Tela 本機服務」的 server_args 寫 lora=完整路徑:強度:branch")


def _inside(path, folder):
    try:
        Path(os.path.normcase(os.path.abspath(path))).relative_to(os.path.normcase(os.path.abspath(folder)))
        return True
    except ValueError:
        return False


def plan(checkpoint, budget=AUTO, text_encoder=AUTO, video_vae=AUTO, dit=AUTO, text=AUTO, vae_dec=AUTO, idle=30, extra=""):
    """組 serve 指令與環境；缺東西就丟出看得懂的錯"""
    missing = []
    tela = exe()
    if tela is None:
        missing.append("Tela 執行檔（繪匣：設定 → 影片引擎安裝 Tela；或設 PAINTDECK_TELA_EXE）")
    ck = find("diffusion_models", checkpoint)
    if ck is None:
        missing.append(f"主模型 {checkpoint}（放 ComfyUI models\\tela\\diffusion_models）")
    if text_encoder == AUTO:
        encoder = next((n for n in (TEXT, *tela_files("text_encoders")) if find("text_encoders", n)), TEXT)
    else:
        encoder = text_encoder
    te = find("text_encoders", encoder)
    if te is None:
        missing.append(f"文字編碼器 {encoder}（放 ComfyUI models\\tela\\text_encoders）")
    decoder = VAE if video_vae == AUTO else video_vae
    vae = vae_root(decoder)
    if vae is None:
        missing.append(f"影片 VAE {decoder}（放 ComfyUI models\\vae）")
    if missing:
        raise RuntimeError("Tela 本機服務還缺：\n- " + "\n- ".join(missing))
    # 直接放在 <根>\diffusion_models 的用檔名就找得到；子資料夾裡的要給完整路徑
    plain = ck.parent.name == "diffusion_models"
    root = ck.parent.parent if plain else next(iter(model_roots()), ck.parent)
    env = dict(os.environ, TELA_MODELS=str(root), COMFYUI_MODELS=str(vae))
    args = [str(tela), "serve", "--checkpoint", checkpoint if plain else str(ck),
            "--text-encoder", te.name if te.parent == root / "text_encoders" else str(te), "--lora", "none",
            *(dit_quant(checkpoint) if dit == AUTO else ["--quant", f"dit={dit}"])]
    if text == AUTO:
        text = "w4a8" if encoder == TEXT else "auto"
    args += ["--quant", f"text={text}"]
    if video_vae != AUTO:
        args += ["--video-vae-decode", str(folder_paths.get_full_path("vae", decoder))]
    if vae_dec == AUTO:
        vae_dec = "fp16" if "fp16" in decoder.lower() else "int8"
    args += ["--quant", f"vae-video-dec={vae_dec}", "--vram-budget", budget_text(budget),
             "--start-free", "--idle-unload-seconds", str(idle), "--offline", *server_flags(extra)]
    return args, env


def live(port):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
    try:
        conn.request("GET", "/livez")
        return conn.getresponse().status == 200
    except (OSError, http.client.HTTPException):
        return False
    finally:
        conn.close()


def logs():
    d = Path(folder_paths.get_user_directory()) / "tela-logs"
    d.mkdir(parents=True, exist_ok=True)
    return d


def tail(log, count=12):
    try:
        return "\n".join(log.read_text(encoding="utf-8", errors="replace").splitlines()[-count:])
    except OSError:
        return ""


def start(checkpoint, budget=AUTO, keep=1, **settings):
    """回傳服務網址；同一組設定重複用同一個服務。keep＝這次工作流裡有幾個服務節點：不同設定可以同時留著，超出的關掉"""
    with LOCK:
        args, env = plan(checkpoint, budget, **settings)
        key = (tuple(args), env["TELA_MODELS"], env["COMFYUI_MODELS"])
        for k in [k for k, (child, _) in _services.items() if child.poll() is not None]:
            del _services[k]
        if key in _services:
            child, port = _services[key] = _services.pop(key)
            if not live(port):
                raise RuntimeError("這次開的 Tela 服務沒有回應，請看 ComfyUI 的 user\\tela-logs 紀錄。")
            _trim(keep)
            return f"http://127.0.0.1:{port}"
        _trim(keep - 1)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        args[2:2] = ["--listen", f"127.0.0.1:{port}"]
        log = logs() / f"serve-{time.strftime('%Y%m%d-%H%M%S')}-{port}.log"
        flags = subprocess.CREATE_NO_WINDOW if sys.platform == "win32" else 0
        with log.open("xb") as out:
            child = subprocess.Popen(args, cwd=log.parent, env=env, stdin=subprocess.DEVNULL,
                                     stdout=out, stderr=subprocess.STDOUT, creationflags=flags)
        _services[key] = child, port
        logging.info("Tela 本機服務 %s：%s", port, " ".join(args[4:]))
        deadline = time.monotonic() + 120
        while child.poll() is None and time.monotonic() < deadline:
            if live(port):
                return f"http://127.0.0.1:{port}"
            time.sleep(0.4)
        _stop(key)
        raise RuntimeError(f"Tela 本機服務沒開起來，請看 {log}\n{tail(log)}")


def _trim(keep):
    while len(_services) > max(0, keep):
        _stop(next(iter(_services)))


def _stop(key):
    child, _ = _services.pop(key)
    if child.poll() is None:
        child.terminate()
        try:
            child.wait(timeout=10)
        except subprocess.TimeoutExpired:
            child.kill()


@atexit.register
def stop():
    with LOCK:
        _trim(0)
