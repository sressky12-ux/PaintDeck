"""paintdeck_tela 節點測試：舊工作流相容、選格逐位不變、任意張數／尺寸／片長、額外參數檢查。不用顯卡、不開 Tela。

跑法：<ComfyUI 的 python> tests/paintdeck_tela_nodes.py（ComfyUI 不在預設位置時設 COMFYUI_DIR）
fixtures/paintdeck_tela_legacy.json＝2026-12-25 改版前的 schema 與八份「Tela 4070」工作流的 PD* 欄位值（動作文字已換成中性內容）。
"""
import hashlib
import importlib.util
import inspect
import json
import os
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
PACK = HERE.parent / "resources/extras/paintdeck_tela"
COMFY = Path(os.environ.get("COMFYUI_DIR", str(HERE.parent.parent / "ComfyUI")))
LEGACY = json.loads((HERE / "fixtures/paintdeck_tela_legacy.json").read_text(encoding="utf-8"))
WORKFLOWS = COMFY / "user/default/workflows/PaintDeck Tela 4070"
SOCKETS = ("IMAGE", "VIDEO", "TELA_SERVER", "TELA_REFS")

if not (COMFY / "comfy_api").is_dir():
    raise SystemExit(f"找不到 ComfyUI：{COMFY}（設 COMFYUI_DIR）")
ARGS, sys.argv = sys.argv, [sys.argv[0], "--cpu"]
sys.path.insert(0, str(COMFY))
import comfy.options  # noqa: E402
comfy.options.enable_args_parsing()
import av  # noqa: E402
import folder_paths  # noqa: E402
import numpy as np  # noqa: E402
import torch  # noqa: E402
from comfy_api.latest import InputImpl  # noqa: E402
sys.argv = ARGS


def load(name):
    spec = importlib.util.spec_from_file_location(name, PACK / "__init__.py", submodule_search_locations=[str(PACK)])
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


nodes = load("pd_tela")
engine, shot, options, sizing = nodes.engine, nodes.shot, nodes.options, nodes.sizing
CLASSES = {c.define_schema().node_id: c for c in (nodes.LocalServer, nodes.ShotSpec, nodes.SilentClip, nodes.ShotPlan, nodes.Pick,
                                                  nodes.ReferenceBatch, nodes.MotionOptions, nodes.ExtraOptions, nodes.PoseRefs)}


def schema(node):
    """前端看到的欄位順序：[名字, 型別, 預設, 是不是插槽]"""
    kinds, out = CLASSES[node].INPUT_TYPES(), []
    for part in ("required", "optional"):
        for name, spec in kinds.get(part, {}).items():
            extra = spec[1] if len(spec) > 1 else {}
            kind = "COMBO" if isinstance(spec[0], list) else spec[0]
            out.append((name, kind, extra.get("default"), bool(extra.get("forceInput")) or kind in SOCKETS))
    return out


def widgets(fields, values):
    """前端的規則：widgets_values 照欄位順序對，不夠的用預設"""
    named = [f for f in fields if not f[3]]
    values = values or []
    assert len(values) <= len(named)
    return {f[0]: values[i] if i < len(values) else f[2] for i, f in enumerate(named)}


def movie(path, width, height, count, rate=24, sound=False):
    rng = np.random.default_rng(7)
    base = rng.integers(0, 255, (height // 8, width // 8, 3), np.uint8).repeat(8, 0).repeat(8, 1)
    with av.open(str(path), "w") as out:
        stream = out.add_stream("ffv1", rate=rate)
        stream.width, stream.height, stream.pix_fmt = width, height, "bgr0"
        voice = out.add_stream("pcm_s16le", rate=24000, layout="mono") if sound else None
        for i in range(count):
            image = np.roll(base, (int(30 * np.sin(i / 9)), i * 2), (0, 1)).copy()
            top = i * 3 % (height - 60)
            image[top:top + 60, 20:90] = (255, i % 255, 0)
            out.mux(stream.encode(av.VideoFrame.from_ndarray(image, format="rgb24")))
        out.mux(stream.encode())
        if voice:
            frame = av.AudioFrame.from_ndarray(np.zeros((1, 24000 * count // int(rate)), np.int16), format="s16", layout="mono")
            frame.sample_rate = 24000
            out.mux(voice.encode(frame))
            out.mux(voice.encode())
    return path


def digest(*tensors):
    return hashlib.sha256(b"".join(t.numpy().tobytes() for t in tensors)).hexdigest()[:16]


class Case(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.hold = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.tmp = Path(cls.hold.name)

    @classmethod
    def tearDownClass(cls):
        cls.hold.cleanup()


class Compatible(Case):
    def test_old_fields_keep_place_type_and_default(self):
        for node, old in LEGACY["schema"].items():
            now = schema(node)
            with self.subTest(node):
                for i, (name, kind, default, socket) in enumerate(old["inputs"]):
                    self.assertEqual((now[i][0], now[i][1], now[i][3]), (name, kind, socket))
                    if default is not None:
                        self.assertEqual(now[i][2], default)
                optional = CLASSES[node].INPUT_TYPES()["optional"]
                for name, kind, default, socket in now[len(old["inputs"]):]:
                    self.assertIn(name, optional)
                    self.assertTrue(socket or default is not None, f"{node}.{name} 沒有預設")
                out = CLASSES[node].define_schema().outputs
                self.assertEqual([o.get_io_type() for o in out][:len(old["outputs"])], old["outputs"])

    def test_old_ranges_still_accepted(self):
        def field(node, name):
            kinds = CLASSES[node].INPUT_TYPES()
            return {**kinds.get("required", {}), **kinds.get("optional", {})}[name][1]
        for node, name, low, high in (("PDTelaSilentClip", "keep_frames", 1, 2880), ("PD4070Motion", "motion_strength", 0, 1),
                                      ("PD4070Motion", "detail_strength", 0, 1), ("PD4070Review", "mix", 0, 1)):
            self.assertLessEqual(field(node, name)["min"], low)
            self.assertGreaterEqual(field(node, name)["max"], high)
        self.assertEqual(field("PDTelaLocal4070", "vram_budget")["options"][:7], ["auto", "6gb", "8gb", "10240mb", "12gb", "16gb", "24gb"])
        self.assertEqual(field("PD4070Motion", "motion_profile")["options"][:5], ["off", "anime", "repair", "stable", "slow"])

    def check_rows(self, rows):
        seen = 0
        for _, node, values, wired in rows:
            old, now = LEGACY["schema"][node]["inputs"], schema(node)
            before, after = widgets(old, values), widgets(now, values)
            for name, value in before.items():
                if name != "checkpoint":  # 底模選單看電腦裝了什麼，由 Models 測
                    self.assertEqual(after[name], value, (node, name))
            fresh = {f[0]: f[2] for f in now if not f[3]}
            for name in after.keys() - before.keys():
                self.assertEqual(after[name], fresh[name], (node, name))
            self.assertLessEqual(set(wired), {f[0] for f in now})
            seen += 1
        return seen

    def test_eight_workflows(self):
        self.assertEqual(len(LEGACY["workflows"]), 8)
        self.assertEqual(sum(self.check_rows(rows) for rows in LEGACY["workflows"].values()), 35)

    @unittest.skipUnless(WORKFLOWS.is_dir(), "這台電腦沒有那八份工作流")
    def test_eight_workflows_on_disk(self):
        total = 0
        for path in WORKFLOWS.glob("*.json"):
            graph = json.loads(path.read_text(encoding="utf-8"))
            total += self.check_rows([(n["id"], n["type"], n.get("widgets_values"), [i["name"] for i in n.get("inputs", []) if i.get("link")])
                                      for n in graph["nodes"] if n["type"] in LEGACY["schema"]])
        self.assertGreaterEqual(total, 35)

    def test_python_defaults_match_fields(self):
        """舊的 API 請求不會帶新欄位，execute 自己的預設要跟畫面上的一樣"""
        for node, cls in CLASSES.items():
            params = inspect.signature(cls.execute).parameters
            for name, _, default, socket in schema(node):
                value = params[name].default
                if socket or value is inspect.Parameter.empty or value is None:
                    continue
                self.assertEqual(value[0] if isinstance(value, tuple) else value, default, (node, name))


class Selecting(Case):
    # 改版前的程式對同一支合成影片算出來的（cv2 與 cvlite 分開記）
    GOLDEN = json.loads((HERE / "fixtures/paintdeck_tela_golden.json").read_text(encoding="utf-8"))

    def test_default_pick_and_review_are_bit_identical(self):
        golden = self.GOLDEN["cv2" if nodes.cv2.__name__ == "cv2" else "cvlite"]
        clip = InputImpl.VideoFromFile(str(movie(self.tmp / "tall.mkv", 448, 800, 96)))
        reference = torch.linspace(0, 1, 90 * 50 * 3).reshape(1, 90, 50, 3)
        poses, report, identity = nodes.Pick.execute(clip, '{"ok":true}', reference).args
        self.assertEqual([r["frame"] for r in json.loads(report)], golden["frames"])
        self.assertEqual((digest(*poses), digest(identity)), (golden["poses"], golden["identity"]))
        redrawn = [(p * (1 - i / 50)) for i, p in enumerate(poses)]
        batch, review = nodes.ReferenceBatch.execute([reference], poses, redrawn, [report], [0.7]).args
        self.assertEqual(tuple(batch.shape), (10, 1200, 672, 3))
        self.assertEqual([r["decision"] for r in json.loads(review)], golden["decisions"])
        self.assertEqual(digest(batch), golden["batch"])

    def test_any_count_size_and_ratio(self):
        clip = InputImpl.VideoFromFile(str(movie(self.tmp / "wide.mkv", 640, 360, 60)))
        poses, report, _ = nodes.Pick.execute(clip, count=3).args
        self.assertEqual(len(poses), 3)
        h, w = poses[0].shape[1:3]
        self.assertAlmostEqual(w / h, 16 / 9, delta=0.06)
        poses, report, identity = nodes.Pick.execute(clip, None, torch.zeros(1, 90, 160, 3), 14, 0, 0).args
        self.assertEqual((len(poses), tuple(poses[0].shape[1:3])), (14, (360, 640)))
        self.assertEqual(tuple(identity.shape[1:3]), (544, 960))
        frames = [r["frame"] for r in json.loads(report)]
        self.assertEqual(frames, sorted(set(frames)))
        self.assertEqual(tuple(nodes.Pick.execute(clip, count=2, width=320, height=0).args[0][0].shape[1:3]), (180, 320))
        for how in ("crop", "pad", "stretch"):
            self.assertEqual(tuple(nodes.Pick.execute(clip, count=2, width=300, height=300, fit=how).args[0][0].shape[1:3]), (300, 300))
        with self.assertRaisesRegex(ValueError, "只有 60 格"):
            nodes.Pick.execute(clip, count=60)

    def test_long_pilot_trim_and_static(self):
        clip = InputImpl.VideoFromFile(str(movie(self.tmp / "long.mkv", 64, 112, 720)))
        self.assertEqual(len(nodes.Pick.execute(clip).args[0]), 9)
        half = clip.as_trimmed(10, 5)
        frames = [r["frame"] for r in json.loads(nodes.Pick.execute(half).args[1])]
        self.assertLess(max(frames), 120)
        still = torch.full((60, 112, 64, 3), 0.5)
        from comfy_api.latest import Types
        from fractions import Fraction
        flat = InputImpl.VideoFromComponents(Types.VideoComponents(images=still, audio=None, frame_rate=Fraction(24)))
        with self.assertRaisesRegex(ValueError, "幾乎靜止"):
            nodes.Pick.execute(flat)
        self.assertEqual(len(nodes.Pick.execute(flat, stop_if_static=False).args[0]), 9)

    def test_review_modes_and_limits(self):
        first = [torch.zeros(1, 80, 45, 3)]
        poses = [torch.rand(1, 160, 96, 3) for _ in range(3)]
        dark = [p * 0.2 for p in poses]
        run = lambda redrawn=None, **kw: nodes.ReferenceBatch.execute(first, poses, redrawn, **{k: [v] for k, v in kw.items()}).args
        decisions = lambda out: {r["decision"] for r in json.loads(out[1])}
        batch, _ = run()
        self.assertEqual(tuple(batch.shape), (4, 1200, 672, 3))
        self.assertEqual(decisions(run()), {"original"})
        self.assertNotIn("keep", decisions(run(dark)))
        loose = dict(structure=255, color=255, detail_min=0, detail_max=100)
        self.assertEqual(decisions(run(dark, **loose)), {"keep"})
        forced = run(dark, check="全部用重繪", width=0, height=0, mix=1.0, include_first=False)
        self.assertEqual((tuple(forced[0].shape), decisions(forced)), ((3, 160, 96, 3), {"redrawn"}))
        self.assertLess(float((forced[0] - torch.cat(dark)).abs().max()), 0.01)
        with self.assertRaisesRegex(ValueError, "要一樣多"):
            run(dark[:2])

    def test_redraw_is_skipped_when_unused(self):
        ask = nodes.ReferenceBatch.check_lazy_status
        self.assertEqual(ask(redrawn=(None,), check=["檢查後決定"]), ["redrawn"])
        self.assertEqual(ask(redrawn=(None,)), ["redrawn"])
        self.assertEqual(ask(redrawn=(None,), check=["全部用原圖"]), [])
        self.assertEqual(ask(), [])


class Clip(Case):
    def test_keeps_or_removes_sound_and_trims_any_surplus(self):
        path = movie(self.tmp / "sound.mkv", 64, 64, 90, sound=True)
        run = lambda *a: nodes.SilentClip.execute(str(path), *a).args[0].get_components()
        kept = run(48)
        self.assertEqual(len(kept.images), 48)
        self.assertIsNotNone(kept.audio)
        with patch.object(folder_paths, "get_temp_directory", lambda: str(self.tmp / "temp")):
            silent = run(0, "remove")
        self.assertEqual((len(silent.images), silent.audio), (90, None))
        with self.assertRaisesRegex(ValueError, "只有 90 格"):
            run(91)

    def test_other_frame_rates(self):
        from fractions import Fraction
        path = movie(self.tmp / "ntsc.mkv", 64, 64, 60, Fraction(30000, 1001))
        for keep in (1, 29, 59, 60):
            self.assertEqual(len(nodes.SilentClip.execute(str(path), keep).args[0].get_components().images), keep)


class Planning(unittest.TestCase):
    def test_windows_follow_tela(self):
        for frames, win, overlap, count in ((1440, 362, 90, 5), (1450, 362, 90, 5), (2266, 362, 90, 8), (2164, 362, 90, 8),
                                            (362, 362, 90, 1), (363, 362, 90, 2), (192, 362, 90, 1), (5000, 0, 90, 1), (226, 124, 22, 2)):
            self.assertEqual(shot.windows(frames, win, overlap), count, (frames, win, overlap))
        self.assertEqual([shot.round_up(n) for n in (1, 5, 6, 1440, 2160)], [5, 5, 22, 1450, 2164])

    def test_any_number_of_beats(self):
        pilot, long, count, _ = nodes.ShotPlan.execute("甲 || 乙||丙").args
        self.assertEqual((pilot, long, count), ("甲", "甲\n\n||\n\n乙\n\n||\n\n丙", 3))
        self.assertEqual(nodes.ShotPlan.execute("甲").args[:2], ("甲", "甲"))
        self.assertIn("補到 5 段", nodes.ShotPlan.execute("甲||乙", 60).args[3])
        self.assertIn("直接丟掉", nodes.ShotPlan.execute("甲||乙||丙", 8).args[3])
        self.assertEqual(shot.spread(list("abc"), 5), ["a", "a", "b", "b", "c"])
        self.assertEqual(shot.spread(list("abcde"), 2), ["a\nb", "c\nd\ne"])
        with self.assertRaisesRegex(ValueError, "空的"):
            nodes.ShotPlan.execute(" || ")

    def test_shot_spec(self):
        size, frames, count, opts, _ = nodes.ShotSpec.execute(1280, 736, 600).args
        self.assertEqual((size, frames), ("1280x736", 14400))
        self.assertGreater(count, 40)
        self.assertEqual(opts, "window-frames=362\nwindow-overlap=90\nwindow-blend=warmup:4:22\nwindow-rope=local")
        self.assertEqual(nodes.ShotSpec.execute(448, 800, 8).args[1:4], (192, 1, ""))
        with self.assertRaisesRegex(ValueError, "448×800"):
            nodes.ShotSpec.execute(450, 800, 8)


class Pins(unittest.TestCase):
    def test_formats(self):
        self.assertEqual(shot.pins("0, 7.08s\n0:05.5\n\nlast\n#170\noff", 8, 1440), [0, 170, 132, None, 1439, False, False, None])
        self.assertEqual(shot.pins("2.5,3格", 2, unit="秒"), [60, 3])
        for text, count, length, why in (("5,5", 2, 0, "同一格"), ("1450", 1, 1440, "超出片長"), ("1,2", 1, 0, "只有 1 張"),
                                         ("abc", 1, 0, "看不懂"), ("1.5", 1, 0, "1.5s"), ("last", 1, 0, "先填片長")):
            with self.subTest(text), self.assertRaisesRegex(ValueError, why):
                shot.pins(text, count, length)

    def test_spread_blanks(self):
        self.assertEqual(shot.pins("", 5, 1441, even=True), [0, 360, 720, 1080, 1440])
        self.assertEqual(shot.pins(",,100", 4, 301, even=True), [0, 50, 100, 300])
        self.assertEqual(shot.pins(",none,off,", 4, 101, even=True), [0, None, False, 100])
        self.assertEqual(shot.pins("", 1, 192, even=True), [0])

    def test_refs_for_upstream(self):
        a, b = torch.zeros(2, 32, 48, 3), torch.ones(1, 64, 16, 4)
        refs, pins, count, _ = nodes.PoseRefs.execute([a, b], None, ["0\noff\n"]).args
        self.assertEqual((pins, count, len(refs["refs"])), ("0,none", 2, 2))
        self.assertTrue(refs["refs"][0]["data"].startswith("data:image/png;base64,"))
        self.assertEqual(refs["refs"][0]["size"], "match")
        more, pins, count, _ = nodes.PoseRefs.execute([b], pins=["170"], previous_refs=[refs], previous_pins=[pins]).args
        self.assertEqual((pins, count, set(more)), ("0,none,170", 3, {"refs", "videos", "audios", "refmod"}))
        self.assertEqual(nodes.PoseRefs.execute([a]).args[1], "")  # Tela 不收「全部都不釘」的 pins
        self.assertEqual(nodes.PoseRefs.execute().args[1:3], ("", 0))
        with self.assertRaisesRegex(ValueError, "上一個姿勢節點"):
            nodes.PoseRefs.execute([b], pins=["0"], previous_refs=[refs], previous_pins=["0,none"])


class Options(unittest.TestCase):
    def test_lines_fields_and_chain(self):
        run = lambda *a, **k: nodes.ExtraOptions.execute(*a, **k).args[0]
        self.assertEqual(run("# spark=off\n spark_topk = 0.3 \n\n--ref-tokens full"), "spark-topk=0.3\nref-tokens=full")
        self.assertEqual(run("", 362, 90, "warmup", 4, 22, "local"),
                         "window-frames=362\nwindow-overlap=90\nwindow-blend=warmup:4:22\nwindow-rope=local")
        self.assertEqual([options.blend(*a) for a in (("warmup", 0, 0), ("warmup", 4, 0), ("warmup", 0, 22), ("pin", 9, 22), ("average", 4, 22), ("",))],
                         ["warmup", "warmup:4", "warmup:auto:22", "pin:22", "average", ""])
        self.assertEqual(run("shift=9/3\nlora=b.safetensors:1", previous="lora=a.safetensors:0.5:branch\nshift=12/2"),
                         "lora=a.safetensors:0.5:branch\nshift=9/3\nlora=b.safetensors:1")

    def test_unsupported_keys_explain_themselves(self):
        for line, why in (("vram-budget=9gb", "server_args"), ("quant=dit=int8", "server_args"), ("save-request=x", "不收"),
                          ("size=1x1", "拍攝節點的 size"), ("seconds=9", "frames="), ("spark-topkk=1", "是不是要寫 spark-topk"),
                          ("ref=a.png", "姿勢圖"), ("lora=h3/a.safetensors:1", "只能寫檔名"), (r"lora=C:\a.safetensors", "只能寫檔名"),
                          ("extend=D:/a.mp4", "allow-local-paths"), ("spark", "spark=on"), ("你好", "key=value")):
            with self.subTest(line), self.assertRaisesRegex(ValueError, why):
                nodes.ExtraOptions.execute(line)
        self.assertEqual(nodes.ExtraOptions.execute("brand-new=1", skip_check=True).args[0], "brand-new=1")

    def test_messages_survive_a_cp950_console(self):
        """ComfyUI 印 traceback 會連原始碼那行一起印；主控台編不出來的字會讓它連 stderr 都掛掉"""
        for path in PACK.glob("*.py"):
            path.read_text(encoding="utf-8").encode("cp950")


class Models(Case):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp(dir=self.tmp)) / "models"
        self.put("vae", engine.VAE)
        self.put("tela/text_encoders", engine.TEXT)
        paths = {k: ([str(self.root / k)], {".safetensors"}) for k in ("diffusion_models", "text_encoders", "vae", "loras")}
        for k in paths:
            (self.root / k).mkdir(parents=True, exist_ok=True)
        exe = self.root / "tela.exe"
        exe.touch()
        for p in (patch.dict(folder_paths.folder_names_and_paths, paths), patch.object(folder_paths, "models_dir", str(self.root)),
                  patch.dict(folder_paths.filename_list_cache, clear=True),
                  patch.dict(os.environ, {"PAINTDECK_TELA_EXE": str(exe), "PAINTDECK_TELA_ROOT": "", "TELA_MODELS": ""})):
            p.start()
            self.addCleanup(p.stop)

    def put(self, folder, name, keys=()):
        path = self.root / folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        data = {}
        if "diffusion_models" in folder and not keys:
            keys = ("audio_patch_proj.weight", "video_patch_proj.weight", "condition_proj.weight",
                    "final_layer.video_out.weight", "blocks.0.attn.qkv_proj.weight")
        if name == engine.DEFAULT:
            data["__metadata__"] = {"format": "tela_w4a4_v1"}
        if name.startswith("relayvsr"):
            data["__metadata__"] = {"format": "relayvsr-wan-x2-v1"}
        width = 1 if "int8" in name else 2
        for i, k in enumerate(keys):
            data[k] = {"shape": [1], "dtype": "I8" if width == 1 else "BF16", "data_offsets": [width*i,width*(i+1)]}
        head = json.dumps(data).encode()
        path.write_bytes(struct.pack("<Q", len(head)) + head + bytes(len(keys)*width))
        return path

    def menu(self, node, name):
        return {**CLASSES[node].INPUT_TYPES().get("required", {}), **CLASSES[node].INPUT_TYPES().get("optional", {})}[name][1]

    def test_default_follows_what_is_installed_and_menu_rescans(self):
        self.put("tela/diffusion_models", "relayvsr_x2.safetensors")
        self.put("tela/diffusion_models", "other-int8.safetensors")
        self.assertEqual(self.menu("PDTelaLocal4070", "checkpoint")["default"], "other-int8.safetensors")
        self.assertEqual(engine.checkpoints(), ["other-int8.safetensors"])
        self.put("diffusion_models/h3", "mine.safetensors")
        self.put("diffusion_models/h3", "partial.safetensors", ("audio_patch_proj.weight","video_patch_proj.weight"))
        self.put("diffusion_models", "picture.safetensors", ("x.weight",))
        self.put("tela/diffusion_models", engine.DEFAULT)
        folder_paths.filename_list_cache.clear()
        menu = self.menu("PDTelaLocal4070", "checkpoint")
        self.assertEqual((menu["default"], len(menu["options"])), (engine.DEFAULT, 3))
        nested = next(n for n in menu["options"] if n.endswith("mine.safetensors"))
        args, _ = engine.plan(nested)
        self.assertEqual(Path(args[args.index("--checkpoint") + 1]), self.root / "diffusion_models/h3/mine.safetensors")

    def test_plan_is_unchanged_by_default(self):
        self.put("tela/diffusion_models", engine.DEFAULT)
        args, env = engine.plan(engine.DEFAULT, "10240mb")
        self.assertEqual(args[1:], ["serve", "--checkpoint", engine.DEFAULT, "--text-encoder", engine.TEXT, "--lora", "none",
                                    "--quant", "dit=w4a8", "--quant", "text=w4a8", "--quant", "vae-video-dec=int8", "--vram-budget", "10240mb",
                                    "--start-free", "--idle-unload-seconds", "30", "--offline"])
        self.assertEqual((env["TELA_MODELS"], env["COMFYUI_MODELS"]), (str(self.root / "tela"), str(self.root)))

    def test_renamed_nested_and_broken_checkpoints(self):
        file = self.put("tela/diffusion_models/int4", "雨夜.safetensors")
        rel = "int4/雨夜.safetensors"
        self.assertIn(rel, engine.checkpoints())
        args, _ = engine.plan(rel)
        self.assertIn(str(file), args)
        self.assertFalse(any(x.startswith("dit=") for x in args))
        file.write_bytes(file.read_bytes()[:-1])
        self.assertNotIn(rel, engine.installed())
        with self.assertRaisesRegex(ValueError, "H3"):
            engine.plan(rel)
        for bad in ("a/../ok.safetensors", "/test.safetensors", "D:/x.safetensors", "-flag.safetensors"):
            self.assertIsNone(engine.find("diffusion_models", bad))
        self.put("tela/diffusion_models", engine.DEFAULT)
        with self.assertRaisesRegex(ValueError, "4 位元"):
            engine.plan(engine.DEFAULT, dit="int8")

    def test_every_server_choice(self):
        self.put("tela/diffusion_models", "raw.safetensors")
        self.put("text_encoders", "mine.safetensors")
        self.put("vae", "video_fp16.safetensors")
        args, _ = engine.plan("raw.safetensors", "9500", "mine.safetensors", "video_fp16.safetensors", "bf16", idle=0,
                              extra="# device=1\nram-budget=24gb\n--quant attn=fp8\nallow-local-paths")
        line = " ".join(args)
        for part in ("--quant dit=bf16", "--quant text=auto", "--quant vae-video-dec=fp16", "--vram-budget 9500mb", "--idle-unload-seconds 0",
                     "--ram-budget 24gb", "--quant attn=fp8", "--allow-local-paths", str(self.root / "text_encoders" / "mine.safetensors")):
            self.assertIn(part, line)
        self.assertLess(line.index("--video-vae-decode"), line.index("vae-video-dec=fp16"))  # 換解碼器會重設精度，順序不能反
        self.assertNotIn("device", line)
        for extra in ("listen=0.0.0.0:1", "work-dir=C:/x", "api-key=x", "models=C:/x"):
            with self.subTest(extra), self.assertRaisesRegex(ValueError, "server_args 不能寫"):
                engine.server_flags(extra)
        with self.assertRaisesRegex(ValueError, "看不懂"):
            engine.budget_text("很多")

    def test_any_lora_any_number(self):
        for name in ("h3/a.safetensors", "b.safetensors", "MiniMax-H3-I2V-Anime-Motion-LoRA-1400.safetensors", "DetailSlider-V1.safetensors"):
            self.put("loras", name)
        run = lambda *a, **k: nodes.MotionOptions.execute(*a, **k).args
        self.assertIn(str(Path("h3/a.safetensors")), self.menu("PD4070Motion", "motion_profile")["options"])
        old = "lora=MiniMax-H3-I2V-Anime-Motion-LoRA-1400.safetensors:0.35:branch"
        self.assertEqual(run("anime", 0.35, 0), (old, "window-blend=warmup:4:22\n" + old))
        chain = run("anime", 0.35, 0)[0]
        chain = run(str(Path("h3/a.safetensors")), -1.5, 0, "fold", previous=chain)[0]
        self.assertEqual(run("b.safetensors", 9, 0.2, enabled=False, previous=chain)[0], chain)
        chain = run("b.safetensors", 2, 0.2, "ref", previous=chain)[0]
        self.assertEqual(chain.splitlines(), [old, "lora=a.safetensors:-1.5:fold", "lora=b.safetensors:2:ref", "lora=DetailSlider-V1.safetensors:0.2:ref"])
        self.assertEqual(run("off", 1, 0, previous="window-blend=pin")[1], "window-blend=pin")
        with self.assertRaisesRegex(RuntimeError, "找不到影片 LoRA"):
            run("slow", 1, 0)


class Universal(unittest.TestCase):
    def test_example_workflow(self):
        """範本的每個 PD* 欄位都對得上現在的節點，而且不寫死底模"""
        files = list((PACK / "workflows").glob("*.json"))
        self.assertTrue(files)
        for path in files:
            graph = json.loads(path.read_text(encoding="utf-8"))
            byid = {n["id"]: n for n in graph["nodes"]}
            for n in graph["nodes"]:
                if n["type"] not in CLASSES:
                    continue
                fields = [f for f in schema(n["type"]) if not f[3]]
                values = n.get("widgets_values") or []
                self.assertIn(len(values), (0, len(fields)), n["type"])
                self.assertLessEqual({i["name"] for i in n.get("inputs", [])}, {f[0] for f in schema(n["type"])})
            server = next(n for n in graph["nodes"] if n["type"] == "PDTelaLocal4070")
            self.assertFalse(server.get("widgets_values") or server.get("widgets_values_named"))
            for _, src, out, dst, slot, _ in graph["links"]:
                self.assertLess(out, len(byid[src]["outputs"]))
                self.assertLess(slot, len(byid[dst]["inputs"]))


class InputClipTests(unittest.TestCase):
    def test_name_and_root(self):
        self.assertEqual(nodes.InputClip.define_schema().node_id, "PDTelaInputClip")
        with tempfile.TemporaryDirectory() as home, patch.object(nodes.folder_paths, "get_input_directory", return_value=home):
            src=Path(home)/"h3_abc1_full.mp4"
            src.write_bytes(b"test")
            self.assertEqual(Path(nodes.InputClip.execute(src.name).args[0]), src)
            for bad in ("../"+src.name, str(src), "http://invalid/h3_a.mp4", "file:/h3_a.mp4",
                        "h3_m.mp4", "h3_aaaaa.png", "h3_abc1_full.mp4:abc", "h3_a_t13.mp4"):
                with self.assertRaises(ValueError):
                    nodes.InputClip.execute(bad)
            src.write_bytes(b"")
            with self.assertRaises(ValueError):
                nodes.InputClip.execute(src.name)


class ReleaseAfterRender(unittest.TestCase):
    def test_schema_and_off(self):
        node=nodes.ReleaseLocal
        self.assertTrue(node.define_schema().is_output_node)
        self.assertIn("保留",node.execute({}, "clip.mp4", False).args[0])

    def test_release_only_the_exact_local_child(self):
        from unittest.mock import Mock
        child=Mock()
        child.poll.return_value=None
        graph={"1":{"class_type":"PDTelaLocal4070","inputs":{}},
               "3":{"class_type":"TelaVideoRender","inputs":{"server":["1",0]}},
               "7":{"class_type":"PDTelaReleaseLocal","inputs":{"server":["1",0],"after_video":["3",0]}}}
        local={"server_url":"http://127.0.0.1:9019"}
        with patch.dict(nodes.engine._services,{"owned":(child,9019)},clear=True):
            release=nodes.engine.release_rendered
            self.assertFalse(release({"server_url":"http://127.0.0.1:9020"},graph,"7"))
            self.assertFalse(release(local,{**graph,"2":{"class_type":"PDTelaLocal4070"}},"7"))
            self.assertFalse(release(local,{**graph,"2":{"class_type":"Other","inputs":{"server":["1",0]}}},"7"))
            self.assertFalse(release(local,graph,"5"))
            self.assertFalse(release(local,{**graph,"3":{"class_type":"SomethingElse"}},"7"))
            child.terminate.assert_not_called()
            self.assertTrue(release(local,graph,"7"))
            child.terminate.assert_called_once()
            self.assertFalse(release(local,graph,"7"))


if __name__ == "__main__":
    unittest.main()
