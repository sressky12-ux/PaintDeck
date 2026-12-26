# Tela ComfyUI Thin Custom Nodes

Zero-dependency ComfyUI custom nodes (`urllib` stdlib only) that talk to a local or remote `tela serve` process over OpenAI-compatible `/v1/*` endpoints.

## Install

```bash
ln -s /path/to/tela/comfyui /path/to/ComfyUI/custom_nodes/tela-comfyui
```

No `pip install` step is needed.

## Run `tela serve`

```bash
tela serve \
  --checkpoint minimax-h3-ref2va-int4.safetensors \
  --quant dit=w4a8 --quant vae-video-dec=int8 \
  --lora pika_h3_flex_ref2va_v1_bf16.safetensors:1.0:branch \
  --port 8080
```

## Nodes

- **`TelaServerConfig`**: Shared server URL, optional model override, and optional Bearer API key (`TELA_SERVER`).
- **`TelaRefs`**: Composable reference bundle (`TELA_REFS`) supporting image tensors (with `size`, `window`, `prompt_only`), video file paths (`videos[]`), audio waveforms (`audios[]`), and `refmod` bundles.
- **`TelaInpaint`**: Composable inpainting / video-edit bundle (`TELA_INPAINT`) for `canvas`, `inpaint_mask`, `mask_invert`, `mask_grow`, `mask_feather`, `denoise`, and `diff_diffusion`.
- **`TelaAdvancedOptions`**: Composable sampler/Spark/cache options bundle (`TELA_OPTS`).
- **`TelaFreeVRAM`**: Calls `POST /free` to park/unload server VRAM without stopping `tela serve`.
- **`TelaRefModList`**: Lists available refmods via `GET /v1/refmods` for use in `TelaRefs`.
- **`TelaImageRender`**: Calls `POST /v1/images/generations` (or `POST /v1/images/edits` when `ref_image` / `inpaint` is connected) and returns a ComfyUI `IMAGE` tensor.
- **`TelaVideoRender`**: Submits an async job to `POST /v1/videos`, polls `GET /v1/videos/{id}`, downloads the finished MP4 from `GET /v1/videos/{id}/content`, deletes the remote temporary job via `DELETE /v1/videos/{id}`, and outputs `(video_path, images, audio)`.

Load `example_workflow.json` in ComfyUI for a ready-to-run image + I2V graph.
