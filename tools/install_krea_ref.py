"""PaintDeck Krea 2 reference add-on installer, Python 3.9+, standard library."""
import argparse
import hashlib
from pathlib import Path
import shutil
import tempfile
import urllib.request
import zipfile

GG="e6457864efe6a5f225093fedc48dac2c010a682d"
HF="f33b26291c640e8ec50b0da420bfee3c9a660daa"
REPO="https://huggingface.co/conradlocke/krea2-identity-edit"
ARCHIVE="dde52cf06c33377b6e42dff4702de64bd123b22691188a4d74cb035db2dcb9b6"
FILES={
    "LICENSE_V2.md":"39808056e41033e22916e486ec52120790e6eb13d42fc7a8fce0632c86becd32",
    "LICENSE.pdf":"b82a2805162bde714a4eb27b9063c4fc3345d08a30be055134a6160e5430ba74",
    "NOTICE":"375bf24f07bc12f48d365ecd79390e6dffc5546ed55352cbf1ef35f0ccfcf381",
    "krea2_identity_edit_v2_r64.safetensors":"2b35d52aec027fa627fd0b98adff405ee030edecbb816608ed7fc445a69a756b",
    "krea2_general_edit_v2_r64.safetensors":"9d784bd3669388c9ae0069ad42fadac1302740fbab4cfe27b62a5565478a6aa4"
}

def digest(path):
    h=hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda:stream.read(1048576),b""):
            h.update(chunk)
    return h.hexdigest()

def fetch(url,path,expected):
    if path.exists():
        if digest(path)!=expected:
            raise ValueError(f"Existing file differs; not overwritten: {path}")
        print("OK",path.name)
        return
    path.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as temp:
        output=Path(temp)/"download"
        for tries in range(3):
            try:
                with urllib.request.urlopen(url,timeout=120) as response,output.open("wb") as dest:
                    for i,chunk in enumerate(iter(lambda:response.read(1048576),b"")):
                        dest.write(chunk)
                        if i%32==0:print(path.name,i,"MiB",flush=True)
                if digest(output)!=expected:raise ValueError("SHA-256 mismatch: "+path.name)
                if path.exists():raise ValueError("Destination changed: "+path.name)
                output.rename(path)
                return
            except OSError:
                if tries==2:raise

ZOO="https://media.githubusercontent.com/media/opencv/opencv_zoo/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/"
PORTRAIT={
 "yunet.onnx":(ZOO+"face_detection_yunet/face_detection_yunet_2023mar.onnx","8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4"),
 "sface.onnx":(ZOO+"face_recognition_sface/face_recognition_sface_2021dec.onnx","0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79"),
 "u2netp.onnx":("https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2netp.onnx","309c8469258dda742793dce0ebea8e6dd393174f89934733ecc8b14c76f4ddd8"),
}

def install_portrait(root,check):
    node=root/"custom_nodes"/"paintdeck_portrait"
    source=Path(__file__).resolve().parent/"paintdeck_portrait"
    for name in ("__init__.py","vision.py"):
        src=source/name
        if not src.is_file():raise ValueError("Extract the complete installer kit.")
        dst=node/name
        if dst.exists() and digest(dst)!=digest(src):raise ValueError(f"Existing node differs: {dst}. Back it up before upgrading.")
        if check and not dst.exists():raise ValueError("Missing "+str(dst))
    for name,(url,sha) in PORTRAIT.items():
        target=node/"weights"/name
        if check and not target.is_file():raise ValueError("Missing "+name)
        fetch(url,target,sha)
    if not check:
        for name in ("vision.py","__init__.py"):
            dest=node/name
            if not dest.exists():shutil.copy2(source/name,dest)
    print("PaintDeck Portrait ready. Requires OpenCV 4.8+ with DNN in ComfyUI Python.")

def install(root,check=False):
    if (root/"ComfyUI"/"main.py").is_file():root=root/"ComfyUI"
    if not (root/"main.py").is_file() or not (root/"custom_nodes").is_dir():
        raise ValueError("Select the ComfyUI folder that contains main.py and custom_nodes.")
    plugin=root/"custom_nodes"/"comfyui-gg-krea2"
    loras=root/"models"/"loras"
    for name,sha in FILES.items():
        target=(loras if name.endswith(".safetensors") else loras/"Krea2_Edit_Notices")/name
        if check and not target.is_file():raise ValueError("Missing "+str(target))
        fetch(f"{REPO}/resolve/{HF}/{name}",target,sha)
    if plugin.exists():
        for name,sha in NODE_FILES.items():
            if digest(plugin/name)!=sha:raise ValueError(f"Check existing GG Krea2 version at {plugin}; no files overwritten.")
    elif check:raise ValueError("Missing GG Krea2")
    else:
        with tempfile.TemporaryDirectory(dir=root) as temp:
            path=Path(temp)/"gg.zip"
            fetch("https://codeload.github.com/xducer/comfyui-gg-krea2/zip/"+GG,path,ARCHIVE)
            with zipfile.ZipFile(path) as z:z.extractall(temp)
            unpacked=Path(temp)/("comfyui-gg-krea2-"+GG)
            for name,sha in NODE_FILES.items():
                if digest(unpacked/name)!=sha:raise ValueError("Invalid node source")
            shutil.move(str(unpacked),str(plugin))
    install_portrait(root,check)
    print("GG Krea2 0.6.1 + V2 R64 ready. Restart ComfyUI when idle.")

NODE_FILES={
    "__init__.py": "3cef5fd3c912b0aa5e800b8a3935bb8510992b04a4769e53ad271974a813b588",
    "engine.py": "7c36b28963597b6e230127b9f578267421f0db578af1d48ffa7eb6d1ad3f3a4d",
    "web/character_sheet.js": "7a9d641ff6611d2e054c123112805e591b9dc1a5cffad4df11fd421da7623aed",
    "web/compose.js": "4f8c507d85266661829db0059b40efe0edf8c8120d9b42eae7535a47e593b049"
}
if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root",type=Path)
    parser.add_argument("--check",action="store_true")
    args=parser.parse_args()
    print(REPO+"/blob/main/LICENSE_V2.md")
    try:install(args.root.resolve(),args.check)
    except (OSError,ValueError,zipfile.BadZipFile) as e:
        raise SystemExit("Installation failed: "+str(e))
