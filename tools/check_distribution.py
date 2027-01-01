"""Offline checks shared by release preflight and the public source export."""
import argparse
import hashlib
import json
import os
import posixpath
import re
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parents[1]
INDEX = "tools/public_inventory.json"
REQUIRED = {
    "ui/index.html", "ui/film.html", "ui/setup.html", "ui/js/main.js", "ui/js/asset-meta.js",
    "ui/js/model-center.js", "ui/js/model-shelf.js", "ui/js/tela-catalog.js", "ui/css/model-center.css",
    "ui/js/film/main.js", "ui/js/film/board.js", "ui/js/film/tela-options.js", "ui/js/film/generation.js",
    "src-tauri/src/tela_catalog.rs", "src-tauri/src/server/api_cloud/runpod.rs",
    "src-tauri/src/server/api_tela.rs", "src-tauri/src/setup/bundled_27_101_6.json",
    "resources/extras/paintdeck_tela/engine.py",
}
IMPORT = re.compile(r"""(?:\b(?:import|export)\s*(?:[^\n'";]*?\s+from\s*)?\(?\s*|\bfrom\s+|new\s+(?:Shared)?Worker\(\s*)["']((?:\.{1,2}/|/static/)[^"'$\s]+)["']""")
HTML = re.compile(r"""<(?:script|link)\b[^>]*?\b(?:src|href)\s*=\s*["']([^"']+)["']""", re.I)
CSS = re.compile(r"""@import\s+(?:url\(\s*)?["']([^"']+)["']""", re.I)
RUST = re.compile(r"""(?:include(?:_str|_bytes)?!\(\s*|#\[path\s*=\s*)"([^"]+)" """ .strip())
def require(ok, msg):
    if not ok:
        raise ValueError(msg)
def target(owner, ref):
    clean = unquote(re.split(r"[?#]", ref)[0])
    if clean.startswith("/static/"):
        path = "ui/" + clean[8:]
    elif not clean or clean.startswith(("/", "http:", "https:", "data:", "blob:", "//")):
        return None
    else:
        path = posixpath.join(posixpath.dirname(owner),clean)
    return posixpath.normpath(path)

def check_sources(source):
    errors = [f"Missing source: {f}" for f in sorted(REQUIRED - source.keys())]
    for name, data in source.items():
        if name.startswith("ui/") and not name.startswith("ui/vendor/"):
            pattern = {".js": IMPORT, ".mjs": IMPORT, ".html": HTML, ".css": CSS}.get(posixpath.splitext(name)[1])
        elif name.startswith("src-tauri/") and name.endswith(".rs"):
            pattern = RUST
        else:
            continue
        if not pattern:
            continue
        text = data.decode("utf-8-sig")
        for ref in pattern.findall(text):
            path = target(name,ref)
            if path and path not in source:
                errors.append(f"Missing dependency: {name} -> {path}")
    require(not errors,"\n".join(errors[:40]))

def snapshot(name,data):
    # Git may change line endings on checkout. Never normalize binary assets.
    if name.endswith((".rs",".js",".mjs",".cjs",".ts",".py",".html",".css",".json",".yml",".yaml",".md",".txt",".toml",".lock",".sh",".ps1",".nsh",".nsi")):
        data = data.replace(b"\r\n",b"\n")
    return hashlib.sha256(data).hexdigest()

def inventory(files):
    # Separate downloaded build dependencies (platform-specific) from distributable sources.
    hashes={k:snapshot(k,data) for k,data in sorted(files.items()) if not k.startswith("vendor/") and k!=INDEX}
    return (json.dumps({"schema":1,"files":hashes},indent=2,ensure_ascii=False)+"\n").encode()

def verify_public(root=ROOT):
    root=Path(root).resolve(strict=True)
    manifest=root/INDEX
    require(manifest.is_file() and manifest.resolve()==manifest, "Expected an exported public tree")
    record=json.loads(manifest.read_text("utf-8"))
    expected=record["files"]
    require(record.get("schema")==1 and isinstance(expected,dict),"Invalid public inventory")
    src={}
    for name,sha in expected.items():
        file=root/name
        require(name and "\\" not in name and ".." not in name.split("/") and ":" not in name and
                root in file.parents and file.resolve()==file and file.is_file(), f"Missing or redirected source: {name}")
        raw=file.read_bytes()
        require(snapshot(name,raw)==sha, f"Source changed after export: {name}")
        src[name]=raw
    for folder in ("ui","resources","src-tauri/src","src-tauri/icons","src-tauri/capabilities"):
        for base,dirs,files in os.walk(root/folder,followlinks=False):
            for entry in dirs+files:
                path=Path(base)/entry
                rel=path.relative_to(root).as_posix()
                require(not path.is_symlink() and path.resolve()==path, f"Redirected entry: {rel}")
                if entry in files:
                    require(rel in expected, f"Unreviewed release input: {rel}")
    check_sources(src)
    require(b'pub const CHANNEL: &str = "public";' in src["src-tauri/src/updater.rs"]
            and json.loads(src["src-tauri/tauri.conf.json"])["bundle"]["createUpdaterArtifacts"] is True,
            "Public updater configuration missing")
    return len(src)

if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("root",nargs="?",type=Path,default=ROOT)
    print("Verified public sources:",verify_public(cli.parse_args().root))
