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


def input_clip(name):
    """Expose only normalized local PaintDeck inputs. No arbitrary file, directory or URL in a graph."""
    if not isinstance(name, str) or not re.fullmatch(r"h3_[0-9a-f]{1,128}(?:_full|_t[0-9]{1,10})?\.mp4", name):
        raise ValueError("請用繪匣上傳的 h3_ 影片檔名，不要填路徑")
    root = Path(folder_paths.get_input_directory()).resolve()
    src = root / name
    if not src.is_file() or src.is_symlink() or src.resolve().parent != root:
        raise ValueError("找不到影片。請先在同機繪匣加入相同素材，再重新匯出")
    # The upstream video_path field reads the entire file into a data URI.
    if not 0 < src.stat().st_size <= 64 * 1024 * 1024:
        raise ValueError("影片為空或超過 64 MiB，請裁成較短的片段或在繪匣拍攝")
    return str(src)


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


def _model_key(name):
    """A root-relative identifier, never a path supplied by a workflow."""
    if not isinstance(name, str):
        return ""
    name = name.replace("\\", "/")
    parts = name.split("/")
    if len(name.encode("utf-8")) > 512 or len(parts) > 9 or len(parts[-1].encode("utf-8")) > 260:
        return ""
    if any(not s or s != s.strip() or s.startswith((".", "-")) or s.endswith(".") or
           re.search(r'[:*?"<>|\x00-\x1f\x7f-\x9f]', s) for s in parts):
        return ""
    return name if name.lower().endswith(EXT) else ""


def find(kind, name):
    key = _model_key(name)
    if not key:
        return None
    for root in model_roots():
        folder = root / kind
        file = folder / key
        if file.is_file():
            return file if folder.resolve() in file.resolve().parents else None
    known = next((n for n in comfy_files(kind) if _model_key(n) == key), None)
    full = folder_paths.get_full_path(kind, known) if known else None
    return Path(full) if full else None


def tela_files(kind):
    """Include nested checkpoints, not shortcuts or directory junctions."""
    names = set()
    for root in model_roots():
        folder = root / kind
        if not folder.is_dir():
            continue
        for base, children, items in os.walk(folder, followlinks=False):
            rel = Path(base).relative_to(folder)
            children[:] = [n for n in children if not n.startswith(".")
                           and not Path(base, n).is_symlink()
                           and not getattr(os.path, "isjunction", lambda _: False)(os.path.join(base, n))]
            if kind != "diffusion_models" or len(rel.parts) >= 8:
                children.clear()
            for item in items:
                name = _model_key((rel / item).as_posix())
                if name and not Path(base, item).is_symlink():
                    names.add(name)
    return sorted(names, key=str.lower)


_probed = {}


def _precision(file):
    """Mirror tela_catalog.rs. A short file, adapter or unknown dtype cannot start a render."""
    with open(file, "rb") as f:
        size = struct.unpack("<Q", f.read(8))[0]
        total = os.fstat(f.fileno()).st_size - 8 - size
        if size < 2 or size > 32 << 20 or total <= 0:
            return None
        tensors = json.loads(f.read(size))
    if not isinstance(tensors, dict):
        return None
    meta = tensors.pop("__metadata__", {})
    fmt = meta.get("format", "").lower()
    if (meta.get("tela.role", "dit").lower() not in ("", "dit") or
            meta.get("tela.family", "h3").lower() not in ("", "h3") or
            any(n in fmt for n in ("controlnet", "relayvsr", "qwen3vl"))):
        return None
    widths = {"BOOL": 8, "U8": 8, "I8": 8, "F8_E4M3": 8, "F8_E5M2": 8, "F8_E8M0": 8,
              "BF16": 16, "F16": 16, "I16": 16, "U16": 16, "F32": 32, "I32": 32, "U32": 32,
              "F64": 64, "I64": 64, "U64": 64, "F4": 4, "I4": 4, "U4": 4}
    offsets = []
    for key, val in tensors.items():
        if "controlnet_blocks." in key or key.endswith((".lora_A.weight", ".lora_down.weight")):
            return None
        start, end = val["data_offsets"]
        width = widths[val["dtype"]]
        if not all(type(j) is int and 0 <= j <= total for j in (start, end)):
            return None
        for n in val["shape"]:
            if type(n) is not int or n < 0 or width * n > 8 * total:
                return None
            width *= n
        if width != (end - start) * 8:
            return None
        offsets.append((start, end))
    pos = 0
    for start, end in sorted(offsets):
        if start != pos:
            return None
        pos = end
    if pos != total:
        return None

    def get(key):
        return tensors.get(key) or tensors.get("model.diffusion_model." + key) or tensors.get("diffusion_model." + key)

    video, audio = get("video_patch_proj.weight"), get("audio_patch_proj.weight")
    if not (audio and video and get("condition_proj.weight") and get("final_layer.video_out.weight")):
        return None
    if not video["shape"][0] or audio["shape"][0] != video["shape"][0]:
        return None
    raw, quant = get("blocks.0.attn.qkv_proj.weight"), get("blocks.0.attn.qkv_proj.q_weight")
    if not (raw or quant or meta.get("tela.role") == "dit"):
        return None
    if "fp4" in fmt:
        return "nvfp4"
    if "w4a" in fmt or "int4" in fmt:
        return "w4a8"
    if "w8a" in fmt or "int8" in fmt:
        return "int8"
    if raw and not quant:
        return {"BF16": "bf16", "F32": "fp32", "F16": "fp16", "I8": "int8"}.get(raw["dtype"])
    return None

def _probe(path, refresh=False):
    if not path:
        return None
    try:
        st = os.stat(path)
        key = (str(path), st.st_size, st.st_mtime_ns)
        if refresh or key not in _probed:
            if len(_probed) >= 512:
                _probed.clear()
            _probed[key] = _precision(path)
        return _probed[key]
    except (OSError, ValueError, KeyError, TypeError, AttributeError, IndexError, RecursionError, struct.error):
        return None


def installed():
    names = {_model_key(n) for n in tela_files("diffusion_models") + comfy_files("diffusion_models")}
    valid = [name for name in names if name and _probe(find("diffusion_models", name))]
    return sorted(valid, key=lambda n: (n != DEFAULT, n.lower()))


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


def dit_quant(precision):
    return ["--quant", f"dit={precision}"] if precision in ("int8", "w4a8") else []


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
    precision = _probe(ck, refresh=True)
    if not precision:
        raise ValueError("請選用完整的 H3 影音底模，這份檔案不相容或無法辨識")
    if precision in ("w4a8", "nvfp4") and dit in ("bf16", "int8", "fp16", "fp32"):
        raise ValueError("4 位元底模無法還原精度，請改用自動或換模型")
    # 直接放在 <根>\diffusion_models 的用檔名就找得到；子資料夾裡的要給完整路徑
    plain = ck.parent.name == "diffusion_models" and ck.name == checkpoint
    root = ck.parent.parent if plain else next(iter(model_roots()), ck.parent)
    env = dict(os.environ, TELA_MODELS=str(root), COMFYUI_MODELS=str(vae))
    args = [str(tela), "serve", "--checkpoint", checkpoint if plain else str(ck),
            "--text-encoder", te.name if te.parent == root / "text_encoders" else str(te), "--lora", "none",
            *(dit_quant(precision) if dit == AUTO else ["--quant", f"dit={dit}"])]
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


def release_rendered(server, nodes, node_id):
    """Only close a node-owned child after its single render has returned. Never call arbitrary URLs."""
    if not isinstance(nodes, dict) or not isinstance(server, dict):
        return False
    local = [str(k) for k,v in nodes.items() if v.get("class_type") == "PDTelaLocal4070"]
    if len(local) != 1:
        return False
    edge = [local[0], 0]
    own_inputs = nodes.get(str(node_id), {}).get("inputs", {})
    after = own_inputs.get("after_video")
    if own_inputs.get("server") != edge or not isinstance(after, (list, tuple)) or len(after) != 2 or after[1] != 0:
        return False
    render = nodes.get(str(after[0]), {})
    if render.get("class_type") != "TelaVideoRender" or render.get("inputs", {}).get("server") != edge:
        return False
    # Do not free under another render or an indirect server consumer in a branched workflow.
    for key, entry in nodes.items():
        if str(key) not in {str(node_id), str(after[0])} and edge in entry.get("inputs", {}).values():
            return False
    with LOCK:
        key = next((k for k, (proc, port) in _services.items()
                    if proc.poll() is None and server.get("server_url") == f"http://127.0.0.1:{port}"), None)
        if key is None:
            return False
        _stop(key)
    logging.info("Tela 已結束本次節點的本機服務，釋放顯存與系統記憶體")
    return True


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
