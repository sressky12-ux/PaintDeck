"""Optional local ComfyUI runtime dependencies. Executed inside the selected Python."""
import hashlib
import importlib.metadata as md
import importlib.util
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request
import zipfile

HEADERS = "https://github.com/woct0rdho/triton-windows/releases/download/v3.0.0-windows.post1/python_3.13.2_include_libs.zip"
SHA = "e3e8c3abb17ea8de1cd2cd264ad15aae3de5eb7dc61ab37cb1a3d07f9c86238d"
TRITON = {7:3, 8:4, 9:5, 10:6, 11:6, 12:7, 13:7, 14:8, 15:9}


def run(args, seconds=240):
    try:
        p = subprocess.run(args, capture_output=True, timeout=seconds, text=True, encoding="utf8",
                           errors="replace", creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    except subprocess.TimeoutExpired:
        action = "安裝逾時，請檢查網路後重試" if "pip" in args else "載入測試逾時，請稍後重試"
        raise RuntimeError(f"{action}（{seconds} 秒）") from None
    if p.returncode:
        raise RuntimeError((p.stderr or p.stdout or "執行失敗").strip().splitlines()[-1][:240])
    return p.stdout.strip()


def install(spec):
    run([sys.executable, "-s", "-m", "pip", "install", "--only-binary=:all:", "--no-input",
         "--disable-pip-version-check", "--timeout", "35", "--retries", "2", "--no-deps", spec])


def opencv():
    if not importlib.util.find_spec("cv2"):
        if any(dist.metadata.get("Name","").lower().startswith("opencv-") for dist in md.distributions()):
            raise RuntimeError("原有 OpenCV 不完整，未疊裝其他版本")
        spec = "5.0.0.93" if int(md.version("numpy").split(".")[0]) >= 2 else "4.11.0.86"
        install("opencv-python-headless==" + spec)
    v = run([sys.executable, "-s", "-c", "import cv2,numpy as n; assert cv2.resize(n.zeros((4,4)),(2,2)).shape==(2,2); print(cv2.__version__)"])
    return "OpenCV " + v


def pick(torch, caps, py):
    m = re.fullmatch(r"2\.(\d+)\.\d+\+cu(\d+)",torch)
    if not m or py not in [(3,11),(3,12),(3,13)] or not caps:
        return None
    minor = TRITON.get(int(m[1]))
    cuda = int(m[2])
    if not minor or cuda < 120 or any(c < 80 or c >= 130 for c in caps):
        return None
    if max(caps) >= 100 and cuda < 128:
        return None
    return "3."+str(minor)


def headers():
    root=Path(sys.executable).parent
    if not list(root.glob("python*._pth")):
        return
    lib="python%d%d.lib"%sys.version_info[:2]
    missing=[name for name,entry in (("include","Python.h"),("libs",lib)) if not (root/name/entry).is_file()]
    if not missing:
        return
    if sys.version_info[:2]!=(3,13) or any((root/name).exists() for name in missing):
        raise RuntimeError("內嵌 Python 缺少對應的編譯檔，未覆寫既有目錄")
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        archive=Path(tmp)/"headers.zip"
        with urllib.request.urlopen(HEADERS,timeout=45) as response, archive.open("xb") as f:
            shutil.copyfileobj(response,f)
        if hashlib.sha256(archive.read_bytes()).hexdigest()!=SHA:
            raise RuntimeError("Python 編譯檔核對失敗")
        with zipfile.ZipFile(archive) as z:
            z.extractall(tmp)
        for name in missing:
            (Path(tmp)/name).rename(root/name)


def triton():
    if sys.platform!="win32" or sys.maxsize<2**32 or "--cuda" not in sys.argv:
        return "略過 Triton（非 Windows NVIDIA 環境）"
    try:
        listing=run(["nvidia-smi","--query-gpu=compute_cap","--format=csv,noheader,nounits"],15)
        caps=[int(line.strip().replace(".","")) for line in listing.splitlines()]
    except (OSError,ValueError,RuntimeError,subprocess.TimeoutExpired):
        return "略過 Triton（無法確認顯示卡算力）"
    target=pick(md.version("torch"),caps,sys.version_info[:2])
    if not target:
        return "略過 Triton（顯卡或 Python、PyTorch 版本不符）"
    present=importlib.util.find_spec("triton")
    if present:
        version=run([sys.executable,"-s","-c","import triton; print(triton.__version__)"])
        if not version.startswith(target+"."):
            return "保留既有 Triton "+version+"（建議 "+target+"）"
    headers()
    if not present:
        install("triton-windows=="+("3.8.0.post29" if target=="3.8" else target+".*"))
    v=run([sys.executable,"-s","-c","import triton,triton.language; print(triton.__version__)"])
    return "Triton "+v


def moss_background():
    if not importlib.util.find_spec("onnxruntime"):
        run([sys.executable, "-s", "-m", "pip", "install", "--only-binary=:all:", "--no-input",
             "--disable-pip-version-check", "--timeout", "35", "--retries", "2", "onnxruntime"])
    return "onnxruntime " + run([sys.executable, "-s", "-c", "import onnxruntime; print(onnxruntime.__version__)"])


if __name__=="__main__":
    import os
    result=[]
    tasks = [opencv]
    if "--cuda" in sys.argv:
        tasks.append(triton)
    if os.getenv("PAINTDECK_ONNX") == "1":
        tasks.append(moss_background)
    for fn in tasks:
        try:
            result.append(fn())
        except Exception as exc:
            result.append(fn.__name__+" 未就緒："+str(exc)[:240])
    print(json.dumps(result,ensure_ascii=True))
