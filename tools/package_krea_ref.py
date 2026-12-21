"""Build a small Windows installer kit, never bundle GPU weights or node source."""
from pathlib import Path
from zipfile import ZipFile, ZIP_DEFLATED
root=Path(__file__).resolve().parents[1]
launch=r"""@echo off
setlocal DisableDelayedExpansion
chcp 65001 >nul
cd /d "%~dp0"
echo PaintDeck - Krea 2 reference installer
echo V2 weights are for personal non-commercial use. Commercial use requires a separate license.
echo https://huggingface.co/conradlocke/krea2-identity-edit/blob/main/LICENSE_V2.md
echo Downloads GG Krea2 and two R64 files, plus the portrait models, about 980 MB. No existing files will be replaced.
set "TARGET=%~1"
if not defined TARGET set /p "TARGET=Drag the ComfyUI folder here and press Enter: "
if not defined TARGET exit /b 1
set "TARGET=%TARGET:"=%"
if exist "%TARGET%\ComfyUI\main.py" set "TARGET=%TARGET%\ComfyUI"
if exist "%TARGET%\..\python_embeded\python.exe" (
 "%TARGET%\..\python_embeded\python.exe" -s "%~dp0install_krea_ref.py" "%TARGET%\."
) else (
 py -3 "%~dp0install_krea_ref.py" "%TARGET%\."
)
if errorlevel 1 echo Setup failed. See the message above.
pause
"""
with ZipFile(root/"ui"/"paintdeck-krea-reference.zip","w",compression=ZIP_DEFLATED) as z:
 z.writestr("Install.cmd",launch.replace("\n","\r\n"))
 z.write(root/"tools"/"install_krea_ref.py","install_krea_ref.py")
 for file in ("vision.py","__init__.py"):
  z.write(root/"tools"/"paintdeck_portrait"/file,"paintdeck_portrait/"+file)
 z.write(root/"ui"/"krea-reference.html","README.html")
