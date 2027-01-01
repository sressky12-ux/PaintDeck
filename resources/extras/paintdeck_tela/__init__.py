"""繪匣 · Tela 影片節點（可攜版）：本機服務、拍攝規格、分窗動作、試拍選格、構圖檢查、影片 LoRA、姿勢格號、額外參數、成片。

接上游 Tela 節點（tela-comfyui，原封不動）使用。節點代號沿用 Codex 4070 版，舊工作流照樣能開。
2026-12-25：從 paintdeck_tela4070＋paintdeck_keyframes 合併；拿掉寫死的路徑（見 engine.py）、底模可選、
沒有 opencv 也能跑（cvlite.py，八支試片選格與 cv2 完全相同）。
2026-12-25：張數、尺寸、片長、LoRA、門檻全部開放。舊工作流的 widgets_values 是照順序對的，
所以既有欄位的順序與預設不能動，新欄位一律加在最後而且有預設。
"""
import base64
import io as bytes_io
import json
import logging
from pathlib import Path

import av
import numpy as np
import torch
from PIL import Image

import folder_paths
from comfy import model_management as mm
from comfy_api.latest import ComfyExtension, InputImpl, io

from . import engine, options, shot, fit as sizing
from .selection import compare, select

try:
    import cv2
except ImportError:  # 免安裝版 ComfyUI 沒帶 opencv
    from . import cvlite as cv2

CATEGORY = "tela/PaintDeck"
SIZE = (672, 1200)
BUDGETS = ["auto", "6gb", "8gb", "10240mb", "12gb", "16gb", "24gb"]
FIT_TIP = "auto：比例接近就直接縮放，差太多就照原圖比例；crop 置中裁切；pad 補黑邊；stretch 硬拉"
CHAIN_TIP = "接另一個節點輸出的 Tela 選項，全部疊在一起；同一項寫兩次時後面的算，LoRA 全部保留"
Server = io.Custom("TELA_SERVER")
Refs = io.Custom("TELA_REFS")


class LocalServer(io.ComfyNode):
    @classmethod
    def define_schema(cls):
        names = engine.checkpoints()
        return io.Schema(node_id="PDTelaLocal4070", display_name="繪匣 · Tela 本機服務",
                         category=CATEGORY,
                         description="要用時才在本機開 tela serve，閒置就卸載顯存。清單每次重新整理都會重掃（按 R）。"
                                     "同一張工作流可以放好幾個不同設定的服務。",
                         inputs=[io.Combo.Input("checkpoint", options=names, default=names[0], optional=True),
                                 io.Combo.Input("vram_budget", options=BUDGETS, default="auto", optional=True,
                                                tooltip="12GB 卡實測 10240mb 最穩；auto 交給 tela 自己算"),
                                 io.String.Input("vram_custom", default="", optional=True,
                                                 tooltip="自己填顯存上限，例如 9500mb、20gb，只寫數字當 MB；留空＝用上面選的"),
                                 io.Combo.Input("text_encoder", options=engine.text_encoders(), default="auto", optional=True),
                                 io.Combo.Input("video_vae", options=engine.video_vaes(), default="auto", optional=True,
                                                tooltip="影片 VAE 解碼器；auto＝MiniMax H3 INT8"),
                                 io.Combo.Input("dit_quant", options=["auto", "int8", "w4a8", "w4a4", "nvfp4", "nvfp4a8", "bf16"],
                                                default="auto", optional=True, tooltip="auto＝看底模檔名"),
                                 io.Combo.Input("text_quant", default="auto", optional=True,
                                                options=["auto", "w4a8", "int8", "int4", "w4a16", "nvfp4", "nvfp4a8", "bf16"],
                                                tooltip="auto＝內建編碼器用 w4a8，自己選的交給 Tela 判斷"),
                                 io.Combo.Input("vae_quant", options=["auto", "int8", "int8:bf16", "int4", "fp16"],
                                                default="auto", optional=True, tooltip="auto＝檔名有 fp16 用 fp16，其他 int8"),
                                 io.Int.Input("idle_seconds", default=30, min=0, max=31536000, optional=True,
                                              tooltip="閒置幾秒就卸載顯存；0＝一直留著"),
                                 io.String.Input("server_args", default="", multiline=True, optional=True,
                                                 tooltip="伺服器層級的其他參數，一行一個 key=value（也可以直接貼 --key value），# 開頭＝停用。"
                                                         "例如 ram-budget=24gb、max-body-mb=1024、quant=attn=fp8")],
                         outputs=[Server.Output(display_name="server")],
                         hidden=[io.Hidden.prompt])

    @classmethod
    def fingerprint_inputs(cls, **kwargs):
        return float("nan")

    @classmethod
    def execute(cls, checkpoint=None, vram_budget=None, vram_custom="", text_encoder="auto", video_vae="auto", dit_quant="auto",
                text_quant="auto", vae_quant="auto", idle_seconds=30, server_args=""):
        nodes = (cls.hidden.prompt or {}) if cls.hidden else {}
        keep = sum(n.get("class_type") == "PDTelaLocal4070" for n in nodes.values())
        url = engine.start(checkpoint or engine.default_checkpoint(), vram_custom.strip() or vram_budget or "auto", max(1, keep),
                           text_encoder=text_encoder, video_vae=video_vae, dit=dit_quant, text=text_quant, vae_dec=vae_quant,
                           idle=idle_seconds, extra=server_args)
        return io.NodeOutput({"server_url": url})


class InputClip(io.ComfyNode):
    @classmethod
    def define_schema(cls):
        return io.Schema(node_id="PDTelaInputClip", display_name="繪匣 · 參考影片／底片", category=CATEGORY,
                         description="讀取同機繪匣上傳的本機 MP4，接官方 Tela Refs 的 video_path 或 Tela Inpaint 的 canvas_video_path。JSON 只記檔名。",
                         inputs=[io.String.Input("filename", default="")],
                         outputs=[io.String.Output(display_name="video_path")])

    @classmethod
    def execute(cls, filename):
        return io.NodeOutput(engine.input_clip(filename))


class ReleaseLocal(io.ComfyNode):
    @classmethod
    def define_schema(cls):
        return io.Schema(node_id="PDTelaReleaseLocal", display_name="繪匣 · 拍完釋放本機 Tela", category=CATEGORY,
                         description="server 接繪匣本機服務，after_video 接同一個 Tela Video Render 的 video_path。僅限單服務單鏡。連拍時可關閉。",
                         inputs=[Server.Input("server"), io.String.Input("after_video", force_input=True),
                                 io.Boolean.Input("release", default=True, optional=True)],
                         outputs=[io.String.Output(display_name="status")],
                         hidden=[io.Hidden.prompt, io.Hidden.unique_id], is_output_node=True)

    @classmethod
    def execute(cls, server, after_video, release=True):
        if not release:
            return io.NodeOutput("已保留本機服務")
        if after_video and cls.hidden and engine.release_rendered(server, cls.hidden.prompt, cls.hidden.unique_id):
            return io.NodeOutput("已釋放本機服務")
        return io.NodeOutput("保留服務：限本機單鏡、直接接線的工作流")


class ShotSpec(io.ComfyNode):
    @classmethod
    def define_schema(cls):
        return io.Schema(node_id="PDTelaShot", display_name="繪匣 · 拍攝規格（尺寸、片長、分窗）", category=CATEGORY,
                         description="一個地方改尺寸和片長。frames 用接線送進拍攝節點，就沒有上游欄位 1024 格、120 秒的上限。",
                         inputs=[io.Int.Input("width", default=448, min=32, max=8192, step=32),
                                 io.Int.Input("height", default=800, min=32, max=8192, step=32),
                                 io.Float.Input("seconds", default=8, min=0.04, max=shot.FRAME_MAX / shot.FPS, step=0.5, round=0.001),
                                 io.Int.Input("frames", default=0, min=0, max=shot.FRAME_MAX, optional=True,
                                              tooltip="直接指定格數（24 fps）；0＝照秒數算"),
                                 io.Int.Input("window_frames", default=362, min=0, max=shot.FRAME_MAX, optional=True,
                                              tooltip="片子比這個長才分窗；0＝不指定，交給 Tela 看顯存決定"),
                                 io.Int.Input("window_overlap", default=90, min=0, max=shot.FRAME_MAX, optional=True),
                                 io.String.Input("window_blend", default="warmup:4:22", optional=True,
                                                 tooltip="warmup[:步數[:帶過去的格數]]、pin[:格數]、average、auto"),
                                 io.Combo.Input("window_rope", options=["local", "global"], default="local", optional=True)],
                         outputs=[io.String.Output(display_name="size"), io.Int.Output(display_name="frames"),
                                  io.Int.Output(display_name="windows"), io.String.Output(display_name="options"),
                                  io.String.Output(display_name="info")])

    @classmethod
    def execute(cls, width, height, seconds, frames=0, window_frames=362, window_overlap=90, window_blend="warmup:4:22",
                window_rope="local"):
        if width % 32 or height % 32:
            raise ValueError(f"Tela 的寬高必須是 32 的倍數；{width}×{height} 最接近的是 "
                             f"{max(32, round(width / 32) * 32)}×{max(32, round(height / 32) * 32)}。")
        frames = frames or max(1, round(seconds * shot.FPS))
        count = shot.windows(frames, window_frames, window_overlap)
        opts = [] if count == 1 else [("window-frames", window_frames), ("window-overlap", window_overlap),
                                      ("window-blend", window_blend.strip() or "auto"), ("window-rope", window_rope)]
        info = (f"{width}×{height}，成片 {frames} 格（{frames / shot.FPS:.2f} 秒），Tela 實拍 {shot.round_up(frames)} 格，"
                + (f"分 {count} 窗" if count > 1 else "不分窗"))
        return io.NodeOutput(f"{width}x{height}", frames, count, options.lines(opts), info)


def probe(path):
    """（格數, 每秒格數, 有沒有聲音）；有些容器沒寫格數，就數封包"""
    with av.open(str(path)) as source:
        if not source.streams.video:
            raise ValueError(f"{path.name} 裡面沒有影像。")
        stream = source.streams.video[0]
        rate, sound = stream.average_rate or stream.guessed_rate, bool(source.streams.audio)
        count = stream.frames or sum(p.size > 0 for p in source.demux(stream))
    if not rate or not count:
        raise ValueError(f"{path.name} 讀不出格數或每秒格數，檔案可能不完整。")
    return count, rate, sound


def mute(path):
    """只複製影像軌到 ComfyUI 暫存資料夾，不重新編碼，原檔不動"""
    folder = Path(folder_paths.get_temp_directory())
    folder.mkdir(parents=True, exist_ok=True)
    st = path.stat()
    out = folder / f"{path.stem}-{st.st_mtime_ns:x}-mute{path.suffix}"
    with av.open(str(path)) as source, av.open(str(out), "w") as sink:
        stream = source.streams.video[0]
        copy = sink.add_stream_from_template(stream)
        for packet in source.demux(stream):
            if packet.dts is not None:
                packet.stream = copy
                sink.mux(packet)
    return out


class SilentClip(io.ComfyNode):
    @classmethod
    def define_schema(cls):
        return io.Schema(node_id="PDTelaSilentClip", display_name="繪匣 · Tela 成片（裁尾、聲音可留）",
                         category=CATEGORY,
                         description="Tela 只能拍 17k+5 格，常比你要的多幾格；這裡從片尾裁到 keep_frames。多幾格都能裁，格數不夠才會停下來。",
                         inputs=[io.String.Input("video_path", force_input=True),
                                 io.Int.Input("keep_frames", default=1440, min=0, max=shot.FRAME_MAX,
                                              tooltip="成片格數，多的從片尾裁掉；0＝整支都留"),
                                 io.Combo.Input("audio", options=["keep", "remove"], default="keep", optional=True,
                                                tooltip="keep：有聲音就留著（本來就無聲的照樣無聲）；remove：拿掉聲音")],
                         outputs=[io.Video.Output()])

    @classmethod
    def execute(cls, video_path, keep_frames, audio="keep"):
        path = Path(video_path).resolve(strict=True)
        count, rate, sound = probe(path)
        if keep_frames > count:
            raise ValueError(f"影片只有 {count} 格，留不了 {keep_frames} 格；把 keep_frames 改小，或填 0 整支都留。")
        if sound and audio == "remove":
            path = mute(path)
        clip = InputImpl.VideoFromFile(str(path))
        if keep_frames and count != keep_frames:
            logging.info("Tela 成片：原片 %d 格，留 %d 格，片尾裁掉 %d 格", count, keep_frames, count - keep_frames)
            clip = clip.as_trimmed(0, float(keep_frames / rate))
            if clip is None:
                raise ValueError("Tela 輸出短於指定長度。")
        return io.NodeOutput(clip)


def gpu_handoff():
    device = mm.get_torch_device()
    if device.type == "cuda":
        # 12GB 卡維持原本的 10752MB；顯存更大的卡照比例多讓一些給 Tela
        mm.free_memory(max(10752 * 1024 * 1024, mm.get_total_memory(device) * 7 // 8), device)
        mm.soft_empty_cache()


def to_tensor(image):
    return torch.from_numpy(image).float().div_(255).unsqueeze(0)


def frames_rgb(batches):
    """清單裡每一批的每一張都攤平成單張"""
    return [(im[:, :, :3].detach().cpu().numpy().clip(0, 1) * 255).round().astype(np.uint8)
            for batch in batches if batch is not None for im in (batch if batch.ndim == 4 else batch[None])]


class ShotPlan(io.ComfyNode):
    @classmethod
    def define_schema(cls):
        return io.Schema(node_id="PD4070ShotPlan", category=CATEGORY, display_name="01 · 試拍與分窗動作",
                         description="用 || 分段，幾段都可以。填片長或接 windows 就會算需要幾段，結果看 hint。",
                         inputs=[io.String.Input("motion", multiline=True),
                                 io.Float.Input("seconds", default=0, min=0, max=shot.FRAME_MAX / shot.FPS, step=0.5, round=0.001,
                                                optional=True, tooltip="片長，用來算需要幾段；0＝不算"),
                                 io.Int.Input("window_frames", default=362, min=0, max=shot.FRAME_MAX, optional=True),
                                 io.Int.Input("window_overlap", default=90, min=0, max=shot.FRAME_MAX, optional=True),
                                 io.Combo.Input("beat_mode", options=["照填", "平均攤到每一窗"], default="照填", optional=True,
                                                tooltip="段數跟窗數不同時：照填＝原封送出；平均攤＝段數少就連續重複，段數多就併進同一窗"),
                                 io.Int.Input("windows", optional=True, force_input=True, tooltip="接「拍攝規格」的 windows，就不用再填片長")],
                         outputs=[io.String.Output(display_name="pilot"),io.String.Output(display_name="long"),
                                  io.Int.Output(display_name="windows"), io.String.Output(display_name="hint")])

    @classmethod
    def execute(cls, motion, seconds=0, window_frames=362, window_overlap=90, beat_mode="照填", windows=None):
        parts = shot.beats(motion)
        count = windows or (shot.windows(round(seconds * shot.FPS), window_frames, window_overlap) if seconds else 0)
        hint = shot.advice(len(parts), count) if count else f"{len(parts)} 段。填片長或接 windows 就會算需要幾段。"
        sent = parts
        if count and beat_mode != "照填":
            sent = shot.spread(parts, count)
            if len(parts) != count:
                hint = f"{count} 窗、{len(parts)} 段：已經平均攤到每一窗。"
        logging.info("Tela 動作腳本：%s", hint)
        gpu_handoff()
        return io.NodeOutput(parts[0], "\n\n||\n\n".join(sent), count or len(parts), hint)


class Pick(io.ComfyNode):
    @classmethod
    def define_schema(cls):
        return io.Schema(node_id="PD4070Pick", category=CATEGORY, display_name="02 · 時序選格",
                         inputs=[io.Video.Input("pilot"),
                                 io.String.Input("free_report", force_input=True, optional=True,
                                                 tooltip="接 Tela Free VRAM，確定試拍的顯存放掉才選格；試片是現成影片時可以不接"),
                                 io.Image.Input("reference", optional=True),
                                 io.Int.Input("count", default=9, min=1, max=4096, optional=True, tooltip="選幾張"),
                                 io.Int.Input("width", default=448, min=0, max=8192, optional=True,
                                              tooltip="輸出寬；寬高都填 0＝沿用原片，只填一邊＝另一邊照比例"),
                                 io.Int.Input("height", default=800, min=0, max=8192, optional=True),
                                 io.Combo.Input("fit", options=list(sizing.FITS), default="auto", optional=True, tooltip=FIT_TIP),
                                 io.Float.Input("identity_scale", default=1.5, min=0.1, max=16, step=0.05, optional=True,
                                                tooltip="identity 輸出是姿勢圖尺寸的幾倍（448×800 的 1.5 倍＝672×1200）"),
                                 io.Boolean.Input("stop_if_static", default=True, optional=True,
                                                  tooltip="試片幾乎沒動時停下來；關掉就照樣選")],
                         outputs=[io.Image.Output(display_name="poses", is_output_list=True),
                                  io.String.Output(display_name="selection"),
                                  io.Image.Output(display_name="identity")])

    @classmethod
    def execute(cls, pilot, free_report=None, reference=None, count=9, width=448, height=800, fit="auto", identity_scale=1.5,
                stop_if_static=True):
        if free_report is not None:
            release = json.loads(free_report)
            if not isinstance(release, dict) or release.get("ok") is not True:
                raise ValueError("缺少 Tela 釋放顯存的回覆。")
        getter = getattr(pilot, "get_stream_source", None)
        if getter is None:
            raise ValueError("請使用 LoadVideo 或 Tela 成片的檔案來源。")
        window = getattr(pilot, "get_active_trim_window", None)
        images, report = select(getter(), count, window() if window else (0, 0), not stop_if_static)
        size = sizing.target(images[0].shape[1], images[0].shape[0], width, height, fit)
        images = [to_tensor(sizing.conform(cv2.resize, im, size, fit, cv2.INTER_AREA)) for im in images]
        # Build the identity image here so SnapRef cannot encode it while Tela is rendering.
        identity = None
        if reference is not None:
            big = tuple(max(8, round(v * identity_scale / 8) * 8) for v in size)
            identity = torch.cat([to_tensor(sizing.conform(cv2.resize, im, big, fit, cv2.INTER_LANCZOS4))
                                  for im in frames_rgb([reference])])
        return io.NodeOutput(images, json.dumps(report), identity)


CHECKS = ["檢查後決定", "全部用重繪", "全部用原圖"]


class ReferenceBatch(io.ComfyNode):
    @classmethod
    def define_schema(cls):
        return io.Schema(node_id="PD4070Review", category=CATEGORY, display_name="04 · 構圖檢查與參考圖",
                         description="首圖＋任意張姿勢併成一批參考圖。沒接重繪、或選「全部用原圖」時，重繪那一段不會執行。",
                         is_input_list=True,
                         inputs=[io.Image.Input("first"),io.Image.Input("poses"),
                                 io.Image.Input("redrawn", optional=True, lazy=True),
                                 io.String.Input("selection", force_input=True, optional=True),
                                 io.Float.Input("mix", default=0.7, min=0, max=1, step=0.05, optional=True),
                                 io.Combo.Input("check", options=CHECKS, default=CHECKS[0], optional=True,
                                                tooltip="檢查後決定：重繪跑掉的那張退回原圖；另外兩個＝不檢查"),
                                 io.Float.Input("structure", default=9, min=0, max=255, step=0.5, optional=True,
                                                tooltip="構圖差超過這個就退回原圖；越大越寬鬆"),
                                 io.Float.Input("color", default=7, min=0, max=255, step=0.5, optional=True,
                                                tooltip="整體顏色差超過這個就退回原圖；越大越寬鬆"),
                                 io.Float.Input("detail_min", default=0.97, min=0, max=100, step=0.01, optional=True,
                                                tooltip="重繪後的細節至少要有原圖的幾倍"),
                                 io.Float.Input("detail_max", default=1.65, min=0, max=100, step=0.01, optional=True,
                                                tooltip="重繪後的細節最多是原圖的幾倍，太高通常是雜訊"),
                                 io.Int.Input("width", default=672, min=0, max=8192, optional=True,
                                              tooltip="輸出寬；寬高都填 0＝沿用重繪圖的尺寸（沒接重繪就用姿勢圖的）"),
                                 io.Int.Input("height", default=1200, min=0, max=8192, optional=True),
                                 io.Combo.Input("fit", options=list(sizing.FITS), default="auto", optional=True, tooltip=FIT_TIP),
                                 io.Boolean.Input("include_first", default=True, optional=True, tooltip="首圖要不要排在最前面一起輸出")],
                         outputs=[io.Image.Output(display_name="references"),
                                  io.String.Output(display_name="report")])

    @classmethod
    def check_lazy_status(cls, check=None, redrawn=(), **kwargs):
        # 沒接線時根本不會有這個參數；接了還沒算的是 (None,)
        waiting = len(redrawn) == 1 and redrawn[0] is None
        return ["redrawn"] if waiting and (check or CHECKS)[0] != CHECKS[2] else []

    @classmethod
    def execute(cls, first, poses, redrawn=None, selection=None, mix=(0.7,), check=(CHECKS[0],), structure=(9,), color=(7,),
                detail_min=(0.97,), detail_max=(1.65,), width=(SIZE[0],), height=(SIZE[1],), fit=("auto",),
                include_first=(True,)):
        how, mode = fit[0], check[0]
        limits = dict(structure=structure[0], color=color[0], detail_min=detail_min[0], detail_max=detail_max[0])
        raws = frames_rgb(poses)
        news = [] if mode == CHECKS[2] else frames_rgb(redrawn or [])
        if not raws:
            raise ValueError("沒有姿勢圖。")
        if news and len(news) != len(raws):
            raise ValueError(f"姿勢圖 {len(raws)} 張、重繪 {len(news)} 張，要一樣多。")
        if mode == CHECKS[1] and not news:
            raise ValueError("選了「全部用重繪」，但沒有接重繪圖。")
        report = json.loads(selection[0]) if selection and selection[0] and selection[0].strip() else [{} for _ in raws]
        if len(report) != len(raws):
            raise ValueError(f"選格報告有 {len(report)} 筆、姿勢圖有 {len(raws)} 張，要來自同一個選格節點；自己準備的圖就不要接 selection。")
        if width[0] or height[0]:
            size = sizing.target(raws[0].shape[1], raws[0].shape[0], width[0], height[0], how)
        else:
            size = (news or raws)[0].shape[1::-1]
        frames = [sizing.conform(cv2.resize, im, size, how, cv2.INTER_LANCZOS4) for im in (frames_rgb(first) if include_first[0] else [])]
        for i, raw in enumerate(raws):
            base = sizing.conform(cv2.resize, raw, size, how, cv2.INTER_LANCZOS4)
            if not news:
                report[i]["decision"] = "original"
                frames.append(base)
                continue
            new = news[i]
            if new.shape != base.shape:
                new = sizing.conform(cv2.resize, new, size, how, cv2.INTER_AREA)
            result = cv2.addWeighted(new, mix[0], base, 1 - mix[0], 0)
            if mode == CHECKS[1]:
                report[i]["decision"] = "redrawn"
                frames.append(result)
                continue
            # 有裁切或補邊時，原圖要先裁成一樣的範圍才能比
            report[i].update(compare(raw if sizing.direct(raw, size, how) else base, base, result, **limits))
            frames.append(result if report[i]["decision"] == "keep" else base)
        data = json.dumps(report, separators=(",", ":"))
        logging.info("PD4070 review %s", data)
        batch = torch.from_numpy(np.stack(frames)).float().div_(255)
        gpu_handoff()
        return io.NodeOutput(batch, data, ui={"text":[data]})


MOTION = {"off": None, "anime": "MiniMax-H3-I2V-Anime-Motion-LoRA-1400",
          "repair": "Motion_Repair_V2", "stable": "MMH3-LOCKSTAB-MORE", "slow": "Smooth_Slow_Sync"}


class MotionOptions(io.ComfyNode):
    @classmethod
    def define_schema(cls):
        return io.Schema(node_id="PD4070Motion", category=CATEGORY, display_name="影片 · 動作與細節 LoRA（可串接）",
                         description="選快捷，或清單裡 ComfyUI 找得到的任何影片 LoRA。要疊幾顆就串幾個節點：上一個的輸出接到 previous。",
                         inputs=[io.Combo.Input("motion_profile", options=[*MOTION, *engine.loras()],default="anime"),
                                 io.Float.Input("motion_strength",default=0.35,min=-10,max=10,step=0.05),
                                 io.Float.Input("detail_strength",default=0,min=-10,max=10,step=0.05,
                                                tooltip="順便疊 DetailSlider-V1；0＝不疊"),
                                 io.Combo.Input("mode", options=["branch", "fold", "ref"], default="branch", optional=True,
                                                tooltip="branch：任何底模都能用；fold：融進底模比較快，只有 INT8／BF16 能用；ref：參考圖壓縮專用的 LoRA"),
                                 io.Boolean.Input("enabled", default=True, optional=True, tooltip="關掉＝這個節點的 LoRA 都不送，串接照舊"),
                                 io.String.Input("previous", optional=True, force_input=True, tooltip=CHAIN_TIP)],
                         outputs=[io.String.Output(display_name="pilot"),io.String.Output(display_name="long")])

    @classmethod
    def execute(cls, motion_profile, motion_strength, detail_strength, mode="branch", enabled=True, previous=""):
        before = options.parse(previous, skip_check=True)
        opts = []
        chosen = MOTION[motion_profile] + ".safetensors" if MOTION.get(motion_profile) else \
            None if motion_profile in MOTION else Path(motion_profile).name
        for name, strength in ((chosen,motion_strength),("DetailSlider-V1.safetensors",detail_strength)):
            if enabled and name and strength:
                # 預設 branch：INT4 預量化底模不能 fold；裸檔名：tela serve 不收路徑，它自己會往 loras 子資料夾找
                opts.append(("lora", f"{engine.lora_name(name)}:{strength:g}:{mode}"))
        blend = [] if any(k == "window-blend" for k, _ in before) else [("window-blend", "warmup:4:22")]
        return io.NodeOutput(options.lines(options.merge(before + opts)), options.lines(options.merge(before + blend + opts)))


class ExtraOptions(io.ComfyNode):
    @classmethod
    def define_schema(cls):
        return io.Schema(node_id="PDTelaOptions", category=CATEGORY, display_name="繪匣 · Tela 額外參數（可串接）",
                         description="輸出接上游 Tela Advanced Options 的 extra_options。寫錯或 Tela 服務不收的參數，這裡就會講清楚。",
                         inputs=[io.String.Input("text", multiline=True, default="",
                                                 tooltip="一行一個 key=value（也可以直接貼 --key value），# 開頭＝停用"),
                                 io.Int.Input("window_frames", default=0, min=0, max=shot.FRAME_MAX, optional=True,
                                              tooltip="一窗幾格；0＝不寫。拍攝節點自己的 window 欄位有填時以它為準"),
                                 io.Int.Input("window_overlap", default=0, min=0, max=shot.FRAME_MAX, optional=True),
                                 io.Combo.Input("window_blend", options=list(options.BLENDS), default="", optional=True),
                                 io.Int.Input("blend_steps", default=0, min=0, max=200, optional=True,
                                              tooltip="warmup 先逐窗跑幾步；0＝交給 Tela"),
                                 io.Int.Input("blend_carry", default=0, min=0, max=shot.FRAME_MAX, optional=True,
                                              tooltip="warmup／pin 帶到下一窗的格數，至少 5；0＝交給 Tela"),
                                 io.Combo.Input("window_rope", options=["", "local", "global"], default="", optional=True),
                                 io.Boolean.Input("skip_check", default=False, optional=True,
                                                  tooltip="略過檢查：新版 Tela 才有的參數，或伺服器開了 allow-local-paths 要給檔案路徑時用"),
                                 io.String.Input("previous", optional=True, force_input=True, tooltip=CHAIN_TIP)],
                         outputs=[io.String.Output(display_name="options")])

    @classmethod
    def execute(cls, text, window_frames=0, window_overlap=0, window_blend="", blend_steps=0, blend_carry=0, window_rope="",
                skip_check=False, previous=""):
        fields = [("window-frames", window_frames), ("window-overlap", window_overlap),
                  ("window-blend", options.blend(window_blend, blend_steps, blend_carry)), ("window-rope", window_rope)]
        pairs = options.parse(previous, skip_check) + [(k, v) for k, v in fields if v] + options.parse(text, skip_check)
        return io.NodeOutput(options.lines(options.merge(pairs)))


def data_uri(image):
    buf = bytes_io.BytesIO()
    Image.fromarray(image).save(buf, format="PNG")
    return "data:image/png;base64," + base64.b64encode(buf.getvalue()).decode("ascii")


class PoseRefs(io.ComfyNode):
    @classmethod
    def define_schema(cls):
        return io.Schema(node_id="PDTelaPoses", category=CATEGORY, display_name="繪匣 · 姿勢圖＋格號",
                         description="幾張圖都可以。refs 和 pins 接到拍攝節點的同名欄位。格號一行一個（或用逗號隔開），照圖的順序：\n"
                                     "170＝第 170 格、7.08s 或 1:05＝時間、last＝最後一格、留空＝只當參考、#170 或 off＝這張先停用。",
                         is_input_list=True,
                         inputs=[io.Image.Input("images", optional=True),
                                 io.Image.Input("more_images", optional=True, tooltip="排在 images 後面，例如試拍選出來的姿勢"),
                                 io.String.Input("pins", multiline=True, default="", optional=True),
                                 io.Combo.Input("unit", options=["格", "秒"], default="格", optional=True, tooltip="只寫數字時當成格還是秒"),
                                 io.Combo.Input("blank", options=["只當參考", "平均分配"], default="只當參考", optional=True,
                                                tooltip="留空的格號怎麼辦；平均分配會照順序補在前後兩個格號中間，頭尾是第 0 格和最後一格"),
                                 io.Int.Input("frames", default=0, min=0, max=shot.FRAME_MAX, optional=True,
                                              tooltip="成片格數，用來平均分配和檢查有沒有超出；0＝不檢查"),
                                 io.String.Input("image_size", default="match", optional=True,
                                                 tooltip="參考圖送進 Tela 的大小：match＝跟成片一樣、max＝盡量大，或 0.92mp、672x1200"),
                                 io.String.Input("window", default="", optional=True, tooltip="只給哪幾窗看，例如 0、0-2、0,2；留空＝全部"),
                                 Refs.Input("previous_refs", optional=True, tooltip="接上一個姿勢節點或上游 Tela References"),
                                 io.String.Input("previous_pins", optional=True, force_input=True)],
                         outputs=[Refs.Output(display_name="refs"), io.String.Output(display_name="pins"),
                                  io.Int.Output(display_name="count"), io.String.Output(display_name="info")])

    @classmethod
    def execute(cls, images=None, more_images=None, pins=("",), unit=("格",), blank=("只當參考",), frames=(0,), image_size=("match",),
                window=("",), previous_refs=None, previous_pins=None):
        pictures = frames_rgb([*(images or []), *(more_images or [])])
        places = shot.pins(pins[0], len(pictures), frames[0], unit[0], blank[0] == "平均分配")
        old = (previous_refs or [None])[0] or {}
        refs = {k: list(old.get(k, [])) for k in ("refs", "videos", "audios", "refmod")}
        earlier = (previous_pins or [""])[0]
        held = shot.pins(earlier, len(refs["refs"])) if earlier.strip() else [None] * len(refs["refs"])
        if any(v is False for v in held):  # 第 0 格也等於 False，不能用 in
            raise ValueError("previous_pins 請接上一個姿勢節點的 pins；停用的圖要在上一個節點停用。")
        for picture, place in zip(pictures, places):
            if place is False:
                continue
            item = {"data": data_uri(picture)}
            if image_size[0].strip():
                item["size"] = image_size[0].strip()
            if window[0].strip():
                item["window"] = window[0].strip()
            refs["refs"].append(item)
            held.append(place)
        taken = [v for v in held if v is not None]
        if len(set(taken)) != len(taken):
            raise ValueError("跟上一個姿勢節點釘在同一格：" + "、".join(str(v) for v in sorted({v for v in taken if taken.count(v) > 1})))
        info = "、".join("參考" if v is None else f"第 {v} 格（{v / shot.FPS:.2f} 秒）" for v in held) or "沒有參考圖"
        return io.NodeOutput(refs, shot.pin_text(held), len(held), info)


class PaintDeckTela(ComfyExtension):
    async def get_node_list(self):
        return [LocalServer, ShotSpec, SilentClip, ShotPlan, Pick, ReferenceBatch, MotionOptions, ExtraOptions, PoseRefs, ReleaseLocal, InputClip]


async def comfy_entrypoint():
    return PaintDeckTela()
