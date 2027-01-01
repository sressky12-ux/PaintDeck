"""Build the signed NSIS bridge plus Velopack full/delta packages. No publishing.
Run from a public export for releases. --trial is strictly private.
"""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

sys.path.insert(0,str(Path(__file__).resolve().parent))
import make_update_manifest
import check_distribution

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "src-tauri"
VPK = "1.2.161"
CACHE = "paintdeck-packages"
APP = "anima-app"
VERSION = re.compile(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)")
def check(cond, msg):
    if not cond:
        raise ValueError(msg)

def check_film_payload(payload):
    for item in ("SKILL.md", "scripts/official.cjs"):
        check((payload / "resources/extras/fablecut/paintdeck" / item).is_file(), "Missing PaintDeck skill: " + item)
    for item in ("paintdeck_tela/__init__.py", "paintdeck_tela/engine.py", "paintdeck_tela/selection.py", "paintdeck_tela/cvlite.py", "paintdeck_tela/options.py", "paintdeck_tela/shot.py", "paintdeck_tela/fit.py", "paintdeck_tela/workflows/繪匣 Tela 萬用.json",
                 "tela-comfyui/__init__.py", "tela-comfyui/tela_nodes.py", "tela-comfyui/LICENSE"):
        check((payload / "resources/extras" / item).is_file(), "Missing Tela node: " + item)
    ui = payload / "ui"
    for item in sorted(check_distribution.REQUIRED):
        if item.startswith(("ui/","resources/")):
            check((payload/item).is_file(),"Missing packaged feature: "+item)
    for old in ("director", "shotsheet", "h3", "h3chain", "videostage"):
        check(not (ui / "js" / (old + ".js")).exists(), "Obsolete film interface: " + old)
    for name in ("film.html", "css/film.css", "js/film/main.js", "js/film/shoot.js", "js/film/tracks.js", "js/film/finish.js", "js/film/directing.js", "js/film/retakes.js", "js/film/workspace.js", "css/workspace.css", "css/director.css", "js/film/multitrack.js",
                 "js/film/track-view.js", "js/film/track-math.js", "js/film/track-media.js", "css/track-view.css", "js/film/recipe.js",
                 "js/film/beats.js", "js/film/local.js", "js/film/project.js", "js/film/archive.js", "js/film/tela-setup.js",
                 "js/film/pair-view.js", "js/film/tela-workflow.js", "js/film/tela-media.js", "js/film/tela-media-ui.js",
                 "js/film/tela-comfy.js", "js/film/film-levels.js", "js/film/generation.js", "css/film-generate.css",
                 "js/film/poses.js", "js/film/pose-desk.js", "js/film/tela-options.js", "js/film/h3-options.js", "js/film/quality.js", "js/film/film-check.js", "js/film/enlarge.js", "css/pose-desk.css", "css/film-check.css",
                 "js/gallery/grid.js", "js/gallery/cull.js", "js/gallery/survey.js", "js/gallery/sidebar.js", "js/gallery/inspector.js",
                 "posewear/canvas.js", "posewear/compare.js", "posewear/board-export.js", "posewear/studio-styles.webp"):
        check((ui / name).is_file(), "Missing film workspace resource: " + name)
    check('id="filmWorkspace"' in (ui / "index.html").read_text("utf-8-sig")
          and 'id="filmWindow"' in (ui / "index.html").read_text("utf-8-sig")
          and 'F("filmWindow")' in (ui / "js/studio.js").read_text("utf-8-sig"),
          "Missing film workspace entry point")

def digest(data):
    return hashlib.sha256(data).hexdigest()

def version(v):
    check(VERSION.fullmatch(v), "A stable x.y.z version is required")
    return tuple(map(int, v.split(".")))

def tree_hash(package):
    with zipfile.ZipFile(package) as z:
        files = {}
        for f in z.infolist():
            if f.is_dir():
                continue
            n = f.filename
            check(n not in files and not any(x in n for x in ('\\', ':', '\r', '\n'))
                  and all(x not in ('..', '', '.') for x in n.split('/')), "Unsafe package entry")
            files[n] = digest(z.read(f))
    return digest("".join(f"{files[k]}  {k}\n" for k in sorted(files)).encode())

def info(p):
    return {"size":p.stat().st_size, "sha256":digest(p.read_bytes())}

def run(cmd, **kw):
    return subprocess.run([str(x) for x in cmd], check=True, **kw)

def unpack(installer, dst):
    seven = shutil.which("7z") or Path(os.environ["ProgramFiles"]) / "7-Zip/7z.exe"
    run([seven, "x", installer.resolve(), "-o"+str(dst), "-xr!$PLUGINSDIR", "-y"], stdout=subprocess.DEVNULL)
    check((dst / "anima-app.exe").is_file() and not (dst/"$PLUGINSDIR").exists(), "Invalid NSIS payload")
    return dst

def hashes(folder):
    return {p.relative_to(folder).as_posix():digest(p.read_bytes())
            for p in folder.rglob("*") if p.is_file()}

def prepare_layout(archive, full, payload, out, app_id, old_folders):
    with zipfile.ZipFile(archive) as z:
        z.extractall(out)
    check((out/".portable").exists() and (out/"Update.exe").is_file()
          and (out/"anima-app.exe").is_file(), "Velopack portable layout changed")
    installed = hashes(out/"current")
    installed.pop("sq.version")
    check(installed == hashes(payload), "Velopack changed payload files")
    # Recreate the first delta base locally instead of shipping the full package twice.
    seed = {}
    with zipfile.ZipFile(full) as z:
        for f in z.infolist():
            if f.is_dir():
                continue
            n = f.filename
            if n.startswith('lib/app/'):
                path = n[len('lib/app/'):]
                target = {"Squirrel.exe":out/"Update.exe",
                          "anima-app_ExecutionStub.exe":out/"anima-app.exe"}.get(path,out/"current"/path)
                check(target.read_bytes()==z.read(f), "Base mismatch "+n)
                seed[n]=""
            else:
                seed[n]=base64.b64encode(z.read(f)).decode()
    cache=out/CACHE
    cache.mkdir()
    (cache/"seed.json").write_text(json.dumps(seed,ensure_ascii=False), encoding="utf-8")
    (out/".paintdeck-managed").write_text(app_id,encoding="ascii")
    known={}
    for folder in [payload,*old_folders]:
        for name,h in hashes(folder).items():
            if name!="anima-app.exe":
                known.setdefault(name,set()).add(h)
    (cache/"legacy.json").write_text(json.dumps({k:sorted(v) for k,v in known.items()},ensure_ascii=False),encoding="utf-8")

def pack(vpk, payload, dest, app_id, ver, previous=None):
    version(ver)
    dest.mkdir()
    reported = run([vpk, "--help"],capture_output=True).stdout.decode(errors="replace")
    check(re.search(r"\b1\.2\.161\b", reported), "Use vpk "+VPK)
    old=None
    if previous:
        check(previous.name.startswith(app_id+"-") and previous.name.endswith("-full.nupkg"), "Wrong base channel")
        old=previous.name[len(app_id)+1:-len("-full.nupkg")]
        check(version(old)<version(ver),"Base must be older")
        shutil.copy2(previous,dest/previous.name)
    run([vpk,"pack","--packId",app_id,"--packVersion",ver,"--packDir",payload,"--outputDir",dest,
         "--icon",SRC/"icons/icon.ico","--mainExe",APP+".exe","--packTitle",APP,
         "--shortcuts","None","--runtime","win-x64","--delta","BestSpeed","-y"])
    full=dest/f"{app_id}-{ver}-full.nupkg"
    delta=dest/f"{app_id}-{ver}-delta.nupkg"
    ix={"id":app_id,"version":ver,"tree":tree_hash(full),"full":info(full)}
    if old:
        check(delta.is_file(),"Velopack did not create the expected delta")
        if delta.stat().st_size<full.stat().st_size:
            ix['delta']={"from":old,**info(delta)}
    return ix,full,delta if 'delta' in ix else None

def replace_once(text, old, new):
    check(text.count(old)==1,"NSIS template changed: "+old)
    return text.replace(old,new)

def nsis_text(template, layout, installer, app_id):
    """Use Tauri's generated translations, registry, WebView and /P /R behaviour."""
    text=template.read_text(encoding="utf-8-sig")
    check('!define MAINBINARYNAME "anima-app"' in text and '!define INSTALLMODE "currentUser"' in text, "unexpected install mode")
    check(not any(c in str(layout)+str(installer) for c in '$"\r\n'),"Unsupported build path")
    text=replace_once(text,'!define OUTFILE "nsis-output.exe"',f'!define OUTFILE "{installer}"')
    start=text.index('  ; Copy main executable')
    end=text.index('  ; Create file associations',start)
    install=(ROOT/"tools/windows_bridge.nsh").read_text("utf-8").replace("@LAYOUT@",str(layout)).replace("@CHANNEL@",app_id)
    text=text[:start]+install+'\n'+text[end:]
    start=text.index('  ; Delete the app directory and its content from disk')
    end=text.index('  ; Remove shortcuts if not updating',start)
    # No recursive removal of the install root. Only the framework owns current.
    remove=(ROOT/"tools/windows_uninstall.nsh").read_text("utf-8").replace("@CHANNEL@",app_id)
    text=text[:start]+remove+'\n'+text[end:]
    # Keep the standard uninstall dialogue with the real executable, not the launcher.
    hooks=(SRC/"nsis/hooks.nsh").read_text("utf-8-sig").replace(r'$INSTDIR\${'+'MAINBINARYNAME}',r'$INSTDIR\current\${'+'MAINBINARYNAME}')
    hook_path=str(SRC/"nsis/hooks.nsh")
    text=replace_once(text,'!include "'+hook_path+'"',hooks)
    return text

def compile_bridge(script, template, path):
    path.write_text(script,encoding='utf-8-sig')
    # Tauri CLI 2.13 stores the compiler under a versioned directory.
    cache = Path(os.environ["LOCALAPPDATA"]) / "tauri"
    nsis = cache / "NSIS-3.13/makensis.exe"
    if not nsis.is_file():
        nsis = cache / "NSIS/makensis.exe"
    check(nsis.is_file(), "NSIS compiler missing; run Tauri bundle first")
    run([nsis,"/V2","/NOCD","/INPUTCHARSET","UTF8",path], cwd=template.parent,
        env={**os.environ,"NSISDIR":str(nsis.parent)})

def sign(path, ver):
    run(["cargo","tauri","signer","sign","--app-version",ver,path],cwd=SRC,stdout=subprocess.DEVNULL)
    return Path(str(path)+".sig").read_text("utf-8").strip()

def main():
    a=argparse.ArgumentParser(description=__doc__)
    a.add_argument("--trial",action="store_true")
    a.add_argument("--built",action="store_true",help="Reuse a validated private trial build")
    a.add_argument("--vpk",default="vpk")
    a.add_argument("--previous",type=Path,help="Previous full .nupkg of the same channel")
    a.add_argument("--legacy",action="append",default=[],type=Path,help="Previous original signed NSIS for exact-match cleanup")
    a.add_argument("--notes-file",type=Path)
    a.add_argument("--output",required=True,type=Path)
    args=a.parse_args()
    cfg=json.loads((SRC/"tauri.conf.json").read_text('utf-8'))
    ver=cfg["version"]
    version(ver)
    channel="private" if args.trial else "public"
    check(f'pub const CHANNEL: &str = "{channel}";' in (SRC/"src/updater.rs").read_text("utf-8")
          and cfg["bundle"]["createUpdaterArtifacts"] is (not args.trial), "Channel mismatch")
    if not args.trial:
        check_distribution.verify_public(ROOT)
    check(args.trial or (not args.built and args.notes_file and args.notes_file.is_file()), "Public builds require fresh binaries and notes")
    app_id="PaintDeckPrivate" if args.trial else "PaintDeck"
    out=args.output.resolve()
    check(not out.exists(),"Use a fresh output path")
    out.parent.mkdir(parents=True,exist_ok=True)
    target=Path(os.environ.get("CARGO_TARGET_DIR",SRC/"target"))
    check(target.is_absolute(),"Use an absolute CARGO_TARGET_DIR")
    work=target/("trial" if args.trial else "release")
    if not args.built:
        # Tauri build reads the signing path via PRIVATE_KEY. Standalone signer
        # expects file paths via PRIVATE_KEY_PATH. Keep the conversion local to build.
        build_env=os.environ.copy()
        if not args.trial and build_env.get("TAURI_SIGNING_PRIVATE_KEY_PATH"):
            check(not build_env.get("TAURI_SIGNING_PRIVATE_KEY"),"Provide one signing source")
            build_env["TAURI_SIGNING_PRIVATE_KEY"]=str(Path(build_env.pop("TAURI_SIGNING_PRIVATE_KEY_PATH")).resolve(strict=True))
        run(["cargo","tauri","build","--ci","--",*(["--profile","trial"] if args.trial else []),"--locked"],cwd=SRC,env=build_env)
    template=work/"nsis/x64/installer.nsi"
    check(f'!define VERSION "{ver}"' in template.read_text("utf-8-sig"),"Stale installer template")
    source=work/f"bundle/nsis/繪匣 PaintDeck_{ver}_x64-setup.exe"
    with tempfile.TemporaryDirectory(dir=out.parent,prefix="pd-build-") as scratch:
        d=Path(scratch)
        payload=unpack(source,d/"payload")
        check_film_payload(payload)
        for name in ("ui","resources"):
            check(hashes(payload/name)==hashes(ROOT/name), "Stale package resources: "+name)
        old=[unpack(f,d/("legacy"+str(i))) for i,f in enumerate(args.legacy)]
        ix,full,delta=pack(args.vpk,payload,d/"vpk",app_id,ver,args.previous)
        layout=d/"layout"
        prepare_layout(d/f"vpk/{app_id}-win-Portable.zip",full,payload,layout,app_id,old)
        installer=d/f"PaintDeck_{ver}_x64-setup.exe"
        compile_bridge(nsis_text(template,layout,installer,app_id),template,d/"bridge.nsi")
        release=d/"release"
        release.mkdir()
        shutil.copy2(full,release/full.name)
        if delta:shutil.copy2(delta,release/delta.name)
        index=release/"paintdeck-index.json"
        index.write_bytes(json.dumps(ix,separators=(",",":")).encode())
        if args.trial:
            shutil.copy2(installer,release/f"繪匣 PaintDeck_{ver}_x64-setup_試玩.exe")
        else:
            sign(installer,ver)
            signature=sign(index,ver)
            *_,latest=make_update_manifest.prepare(ROOT,installer,args.notes_file.read_text("utf-8"),release)
            data=json.loads(latest.read_text("utf-8"))
            data["paintdeck"]={"index":index.read_text("utf-8"),"signature":signature}
            latest.write_text(json.dumps(data,ensure_ascii=False,indent=2)+"\n",encoding="utf-8")
        lines=[f"{digest(f.read_bytes())}  {f.name}" for f in sorted(release.iterdir())]
        (release/"SHA256SUMS.txt").write_bytes(("\n".join(lines)+"\n").encode())
        release.rename(out)
    print("Built",channel,ver,out)

if __name__=="__main__":
    main()
