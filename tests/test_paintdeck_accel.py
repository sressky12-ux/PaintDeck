import hashlib
import io
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch
import zipfile

a = runpy.run_path(str(Path(__file__).resolve().parents[1]/"resources/extras/paintdeck_accel.py"))


class Acceleration(unittest.TestCase):
    def test_matrix(self):
        for torch,caps,py,result in [
            ("2.14.1+cu130",[86],(3,13),"3.8"),("2.15.0+cu130",[120],(3,13),"3.9"),
            ("2.14.0+cpu",[86],(3,13),None),("2.14.0+cu130",[75,86],(3,13),None),
            ("2.14.1+rocm7.2",[86],(3,13),None),("2.13.0+cu126",[120],(3,13),None),
            ("2.14.1+cu130",[86],(3,14),None),("2.16.0+cu130",[86],(3,13),None),
            ("2.14.1+cu130",[],(3,13),None),("2.14.1+cu130",[61],(3,13),None),
        ]:
            self.assertEqual(a["pick"](torch,caps,py),result)

    def test_headers(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            (root/"python313._pth").touch()
            data=io.BytesIO()
            with zipfile.ZipFile(data,"w") as z:
                z.writestr("include/Python.h","header")
                z.writestr("libs/python313.lib","library")
            content=data.getvalue()
            fn=a["headers"]
            with patch("sys.executable",str(root/"python.exe")),patch("sys.version_info",(3,13)),patch("urllib.request.urlopen",return_value=io.BytesIO(content)):
                with self.assertRaises(RuntimeError):
                    fn()
                self.assertFalse((root/"include").exists())
                with patch.dict(fn.__globals__,SHA=hashlib.sha256(content).hexdigest()),patch("urllib.request.urlopen",return_value=io.BytesIO(content)) as fetch:
                    fn()
                    fn()
                    self.assertEqual(fetch.call_count,1)
                    self.assertEqual((root/"include/Python.h").read_text(),"header")

    def test_preserve_existing_packages(self):
        with patch('importlib.util.find_spec',return_value=True),patch.dict(a['opencv'].__globals__,run=lambda *args:"4.11",install=lambda spec:self.fail(spec)):
            self.assertEqual(a['opencv'](),'OpenCV 4.11')
        with patch("sys.platform","win32"),patch("sys.argv",["test","--cuda"]),patch("importlib.metadata.version",return_value="2.14.1+cu130"),patch("sys.version_info",(3,13)),patch("importlib.util.find_spec",return_value=True),patch.dict(a["triton"].__globals__,run=lambda args,*rest:"8.6" if args[0]=="nvidia-smi" else "3.7.0",install=lambda spec:self.fail(spec)):
            self.assertIn("保留",a["triton"]())


if __name__=="__main__":
    unittest.main()
