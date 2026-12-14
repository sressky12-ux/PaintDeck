"""Offline Windows smoke test: two tiny apps, disposable signing key and a real Velopack update.
No official key, network, live configuration, registry installer or desktop shortcut.
"""
from pathlib import Path
import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
sys.path.insert(0,str(Path(__file__).resolve().parent))
import pack_windows as b

DUMMY = r'''#![windows_subsystem="windows"]
fn main() {
 use std::io::Write;
 let p=std::env::current_exe().unwrap();
 let out=p.parent().unwrap().parent().unwrap().join("launched.log");
 let mut f=std::fs::OpenOptions::new().create(true).append(true).open(out).unwrap();
 writeln!(f,"{} {} {:?}",env!("V"),p.display(),std::env::args().skip(1).collect::<Vec<_>>()).unwrap();
}'''

def wait_for(fn, reason, seconds=40):
    end=time.monotonic()+seconds
    while time.monotonic()<end:
        if fn():return
        time.sleep(.25)
    raise RuntimeError(reason)

def exercise(q,vpk):
    (q/'dummy.rs').write_text(DUMMY,encoding='utf-8')
    app=q/'舊版 程式'
    previous=None
    env={k:v for k,v in os.environ.items() if not k.startswith("TAURI_SIGNING_")}
    env.update(PAINTDECK_UPDATE_LAB=str(q),CARGO_NET_OFFLINE="true",RUST_TEST_THREADS="1",
        COMFY_ROOT=str(q/'mock'),ANIMA_ROOT=str(q/'root'),COMFY_URL='http://127.0.0.1:19149')
    for i in (0,1):
        ver=f'1.0.{i}'
        d=q/str(i)
        p=d/'payload'
        (p/'ui').mkdir(parents=True)
        b.run(['rustc','-C','strip=symbols','-C','opt-level=s',q/'dummy.rs','-o',d/'anima-app.exe'],env={**env,'V':ver})
        shutil.copy2(d/'anima-app.exe',p/'anima-app.exe')
        for filename in ('首頁.txt','file.txt'):
            (p/'ui'/filename).write_text(ver,encoding='utf-8')
        ix,previous,delta=b.pack(vpk,p,d/'vpk','PaintDeck',ver,previous)
        (d/'index.json').write_bytes(json.dumps(ix,separators=(',',':')).encode())
        if i==0:
            b.prepare_layout(d/'vpk/PaintDeck-win-Portable.zip',previous,p,app,'PaintDeck',[])
    b.check(delta is not None,"Expected delta")
    (app/'keep-me.txt').write_text('user-data',encoding='utf-8')
    launcher=app/'anima-app.exe'
    log=app/'launched.log'
    b.run([launcher],env=env,cwd=q)
    wait_for(lambda:log.is_file() and '1.0.0 ' in log.read_text("utf-8"),"Old launcher failed")
    # Create the shortcut before the update and reuse it afterwards.
    link=q/'PaintDeck test.lnk'
    ps='''$w=New-Object -ComObject WScript.Shell;$s=$w.CreateShortcut($env:LAB_LINK);$s.TargetPath=$env:LAB_EXE;$s.Save()'''
    b.run(['powershell.exe','-NoProfile','-NonInteractive','-Command',ps],
          env={**env,'LAB_LINK':str(link),'LAB_EXE':str(launcher)},creationflags=subprocess.CREATE_NO_WINDOW)
    os.startfile(link)
    wait_for(lambda:log.read_text('utf-8').count('1.0.0 ')>=2,'Original shortcut failed')
    key=q/'test-key'
    for args in (['generate','--ci','-p','','-w',key],
                 ['sign','--app-version','1.0.1','-f',key,'-p','',d/'index.json']):
        b.run(['cargo','tauri','signer',*args],env=env,cwd=b.SRC,stdout=subprocess.DEVNULL)
    b.run(['cargo','test','--locked','--lib','updater::velopack','--','--include-ignored'],env=env,cwd=b.SRC)
    def normal():
        return sum(l.startswith("1.0.1 ") and "--veloapp-" not in l for l in log.read_text('utf-8').splitlines())
    wait_for(lambda:normal()>=1,"Automatic restart failed")
    os.startfile(link)
    wait_for(lambda:normal()>=2,"Existing shortcut did not launch new version")
    b.check((app/'current/ui/首頁.txt').read_text("utf-8")=='1.0.1','Incorrect payload')
    b.check((app/'keep-me.txt').read_text("utf-8")=='user-data','Sentinel changed')
    print('PASS: signed delta, rejection, automatic restart, existing shortcut and unrelated data')
    time.sleep(1)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--vpk', default='vpk')
    parser.add_argument('--scratch',type=Path,required=True)
    args=parser.parse_args()
    args.scratch.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.scratch.resolve()) as path:
        exercise(Path(path),args.vpk)
