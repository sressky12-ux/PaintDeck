# PaintDeck

[繁體中文](README.md) · **English** · [Download](https://github.com/sressky12-ux/PaintDeck/releases/latest) · [Report an issue](https://github.com/sressky12-ux/PaintDeck/issues)

PaintDeck is a Windows and Linux workspace for creating images, comics and videos with [ComfyUI](https://github.com/comfyanonymous/ComfyUI). Start with the setup wizard or point it to an existing installation. You can keep character references, generation settings and finished work together, then reuse them across projects.

![Minerva introduces the interactive tutorial in Moonlit Atelier](docs/screenshots/atelier.jpg)

[Installation](#installation) · [First image](#your-first-image) · [Workshops](#workshops) · [Tools](#creative-tools) · [Troubleshooting](#troubleshooting) · [Build](#build-from-source)

## Installation

On the [latest release](https://github.com/sressky12-ux/PaintDeck/releases/latest), expand **Assets** and choose the file for your system. Model weights are downloaded separately. The wizard estimates how much data you still need to download.

| Platform | File | How to start |
|---|---|---|
| Windows 10 or 11, x64 | `PaintDeck_<version>_x64-setup.exe` | Run the installer, then open PaintDeck. |
| Linux desktop, x86_64 | `.AppImage` or `.deb` | Make the AppImage executable, or install the local package with `sudo apt install ./<filename>.deb`. |
| Linux server, x86_64 | `paintdeck-server-<version>-linux-x64.tar.gz` | Extract the archive, run `./anima-server` and open the address it prints. |

Use **Settings** to change the interface language. Some newer controls and the illustrated manual are in Traditional Chinese. Look for **導覽** (Guide) or **?** to open the tutorial.

### Hardware and storage

- An NVIDIA GPU with at least 8 GB of VRAM is a practical starting point. Allow 16 GB of system RAM for images and 32 GB or more for video. Larger models and higher resolutions may need more memory.
- AMD and Intel Arc support is experimental. CPU generation can be very slow. You can also connect a remote worker.
- On Linux, target glibc 2.35 or newer, such as Ubuntu 22.04 or Debian 12. For NVIDIA, check that `nvidia-smi` works. Use a recent driver (570 or newer). Install FFmpeg for video and a desktop file picker such as Zenity for the desktop app.
- Leave extra disk space for temporary files, extracted models and output. Start with one model family. Some Civitai downloads require an API key.

### Updates and existing installations

Windows public builds support **Settings → App updates**. On Linux, download the new build from Releases. Check the environment under **Settings → System** after updating. Optional model packs are selected separately from the application update.

If you still use the former Windows application **Anima 生圖站**, exit it from the system tray. Back up your data, uninstall the old application **without deleting application data**, then install PaintDeck. The applications share settings and ports. Avoid running both at once and refresh your MCP client configuration after migrating.

## What’s in 27.102.2

- Model Manager & Tela video: Model Manager groups choices by Image, Video, Assistant, and File Management. Override a video model for one shot without changing defaults. Place H3 video checkpoints under `models/tela/diffusion_models` (nested folders supported) and rescan; precision and missing dependencies are checked per shot. New installs use Tela 0.6.3 while preserving working 0.5.25+ environments.
- Asset Library & Character Workshop: Browse as cards or a list with cross-field search and usage filters. Character gender now stays synced across the workshop, storage, and casting (use Ctrl+K to find characters with unspecified gender from earlier versions).
- Setup Wizard & Cloud: Streamlined to Choose Tasks → Review → Install using the silver and graphite studio themes. MOSS group/style reference uses Base + SnapRef v4, with background removal and Civitai LoRA packs optional. Adds local assistant file-lock retries and per-file SHA-256 checks; cloud assistant and training now use RunPod API v2.
- Model Hub & Missing LoRA Auto-Search: Adds Anima Turbo, Qwen 2.1 Turbo, and MOSS Image Turbo base-model variants. Fixes keyword cleanup and premature early-stopping in missing LoRA search, adds a per-family local Civitai filename index cache (24h TTL with incremental newest refresh), and shows filename collisions across distinct models as candidate choices instead of blind auto-downloads.

## What’s in 26.1226.3

- Shoot first, review, then upscale a separate copy in Tela. Adds a pose timeline and protects unfinished drafts.
- MOSS Base prefers SnapRef v4 when available. Missing components link directly to setup.
- Fixes queue races and cached jobs, improves AMD training guidance and adds a contrast and layout inspector in Settings.

## What’s in 26.1224.2

- In Advanced Setup, install only the MiniMax H3 Image model, encoder and optional 27B prompt expander you select. Shared and existing files count only once. The complete offline kit remains available. Triton is optional.
- Choose reference or redraw for one image, use SnapRef v4 with MOSS Base, control LazyCache and specify a custom assistant canvas.
- The film workspace now has one sampler path selector for standard, SelfLift or two-pass upscaling. Existing shots retain their effective settings.

## What’s in 26.1224.1

- Compare models with real examples in setup. Check for missing models, nodes and extras before generating, and install them on demand.
- Try official ComfyUI updates, switch back to an earlier version, check optional acceleration and free VRAM.

## What’s in 26.1222.1

New light and dark studio layouts, image comparison and local drafts. Krea 2 supports identity, scene, outfit and multi-view references. This release fixes Windows H3 LoRA paths, Tela INT4 adapters and installer retries.

## What’s in 26.1221.1

- The comic assistant and quick sketch can use an external API. Select a Comics connection on the API page. If the route follows the page and no local assistant is installed, the default API is selected. Check the destination and attachments before sending. Storyboarding has its own model picker.
- The director adds local video settings, workflow inspection, side-by-side comparisons, downloads for known dependencies and an H3 guide with eight examples. Balanced mode keeps a draft for separate upscaling retries. Models and engines are separate downloads. Third-party nodes may require additional dependencies.
- Video jobs retry uncertain ComfyUI queue checks and remember cancellations across restarts. Fixed the gallery close control and startup on Windows with reserved ports.

## What’s in 26.1219.1

- The video workspace now has a searchable, sortable project menu with thumbnails. Rename, duplicate, back up or delete other projects without leaving your edit.
- Restored the progress and stop controls for automatic Tela retakes.
- LoRA groups show weights, CLIP strengths, missing files and changes before replacement. Older servers can save groups in a compatible format when they reject the new type.
- Added web/server version mismatch alerts and a read-only `linux_check.sh` diagnostic for the Linux x86_64 headless package.

## What’s in 26.1218.4

- **Director Video LoRA Picker (ComfyUI H3 + Tela)**: Added a video LoRA selector inside the Director workspace right-panel shoot settings. Automatically groups H3 video LoRAs and other local LoRAs (including offline disk scan for Tela), deduplicates cross-platform paths, supports stacking up to 8 LoRAs with per-item strength (`-2` to `2`), and reflects active LoRAs in the shoot plan inspector.
- **Character Sheet Workshop**: Refined the male turnaround sheet prompt for cleaner, well-proportioned anatomy and clean back-view alignment (recommended with Qwen 2.1).
- Updated [PaintDeck skill](resources/extras/fablecut/paintdeck/SKILL.md) and [skill package](https://github.com/sressky12-ux/PaintDeck/releases/download/v26.1218.4/paintdeck.zip).

## What’s in 26.1218.3

- **Gallery 2.0**: Favorited (★) images are automatically deletion-protected across single, batch, and album actions. Rebuilt as a three-pane workspace with horizontal date-grouped strips, batch stacks with side-by-side picker, modal-free keyboard culling (`F`/`X`/`Space`), 15-second `Ctrl+Z` undo, drag-to-album organization, cleanup wizard, FTS5 search, and derivative lineage (with automatic pre-migration database backup).
- **PoseWear v1.6+**: Renamed from "衣姿" to **PoseWear** with Infinite Spatial Canvas, Compare Studio, dedicated hair/scene/prop reference slots, cross-origin PNG moodboard export, and upgraded one-click handoff into local multi-reference workflows (including portrait + pose without requiring an outfit).
- **Image metadata & workflow import**: Reads ComfyUI custom/concatenated/wildcard text nodes and WebUI/Civitai hashes; missing checkpoints, LoRAs, or VAEs can be searched across Civitai and ModelScope and downloaded inline.
- **Optional Tela video engine**: One-click setup in the wizard and Director workspace (official GitHub binaries + 10Eros v1 INT4 + text encoder + VAE, with license confirmation), automatic upstream update checks, and automatic rollback on render failure.
- Updated [PaintDeck skill](resources/extras/fablecut/paintdeck/SKILL.md) and [skill package](https://github.com/sressky12-ux/PaintDeck/releases/download/v26.1218.3/paintdeck.zip).

## What’s in 26.1216.1

- The new Director workspace includes expandable prompts, timed cues, reference media, take comparisons, multitrack editing, subtitles, MP4 export and .pdFilm backups. Keep original projects before importing. Optional Tela weights are separate.
- Download the [PaintDeck skill](resources/extras/fablecut/paintdeck/SKILL.md) from Settings or get the [skill package](https://github.com/sressky12-ux/PaintDeck/releases/download/v26.1216.1/paintdeck.zip). Offline examples are included. The optional MCP tool anima_official_guide fetches pinned official guides from GitHub.
- Improved SnapRef reconnection and training status refresh.

## What’s in 26.1214.5

- The assistant skips the final image review by default unless explicitly requested. You can ask it to review the latest batch afterwards, save per-LoRA trigger rules, and compare the submitted prompt with the draft.
- In Settings, choose a local memory policy and export a privacy-filtered checkup summary. The generation view can use the full width of the browser.

## What’s in 26.1214.4

- Windows setup migrates the original app shortcut to a stable launcher. Use the same install folder and keep your models and data outside `current`.
- Public builds verify signed update metadata, try a compatible delta, and fall back to the full package. Check the installation folder under Settings → App updates.

## What’s in 26.1214.3

- In Assistant → Generation settings, pick individual LoRA tags or one outfit group. Your text stays fixed by default while the assistant adds the scene. Choose verbatim text or a rewritable reference, or place `{{prompt}}` where the assistant should write.
- Optional review pauses before each round so you can edit both prompts, approve, or cancel. It starts off.

## What’s in 26.1214.2

- Set reasoning effort per feature in API settings. Auto adapts to each task. Manual selections persist across restarts.

## What’s in 26.1214.1

- Local Strata connections can now unload the selected model before generation while keeping the server running. This is enabled by default on new Strata connections. Open API settings and use the OpenAI URL from Strata.

## What's in 26.1213.2

- Save the current LoRA stack or the weights used in a gallery image. Click a group to apply it or undo the change.

- Manage references in one area with model-specific SnapRef strength or native image roles. Search, preview and pick assets.
- The comic assistant can plan and draw a page, inspect the results and redraw selected panels. Configure a vision model for review. Lettering supports text without a background.
- Improved gallery filters, prompt saves, model search retries and drafts in settings. The image assistant skips duplicate images when inspecting results.

## What's in 26.1212.11

- **Generation workspace** — Drag the dividers to resize panels, focus on the canvas and press Esc to return. Browse results in the filmstrip.
- **Image editing** — Drop multiple references at once or keep adding them after the second image. Each thumbnail now has separate role and remove controls. Qwen 2.1 supports up to 10 images and MiniMax H3 Image up to 16.
- **Comics** — Choose a drawing model in the comic workspace. Assigning an API connection to Comics selects it in the assistant. Follow-page mode prefers a local model and uses the default API if no local model is installed. Manual choices are remembered for the same route. The service receives the script, chat and selected images. Use text-only mode to omit images. Page review requires vision. Quick sketches use the same assistant to plan the page and ComfyUI to draw it. The storyboard model picker starts with the Comics route (local 35B when following the page). Choosing a local model, cloud or named API connection here affects only AI storyboarding.
- **Setup** — Compare download speeds and use verified ModelScope alternatives for 40 model files. Other downloads depend on their original providers.

[Release notes and checksums](https://github.com/sressky12-ux/PaintDeck/releases/tag/v26.1212.11)

## Your first image

1. Choose what to do, review downloads and storage, then install. Use MOSS Base with SnapRef v4 for multiple people and styles, or SFT for edits and lettering. New installations use ComfyUI 0.50.0. Setup no longer downloads PRE1. Existing local weights still work with legacy projects. Custom setup lets you pick an existing library, scan selected directories or maintain an engine. File checks are read-only. Confirm individual repairs to keep the original as a .bak file.
2. Open **Generate → Text to Image** and choose an installed model. For a guided session, choose **Guide → First painting**.
3. Try a portrait prompt such as `adult woman, silver hair, looking back, upper body, seaside, moonlight, soft rim light`. Set the batch count to one for a quick test.
4. Press **Generate** or **Ctrl+Enter**. Follow the job in the queue. The result appears in the gallery. Pausing the tutorial leaves the job running.
5. Save a recipe to reuse the settings later. Preview the differences before applying a recipe to another image.

## Workshops

The first two lessons are on the welcome screen. Choose **Workshops** for the remaining five. Each step highlights the real control in your workspace.

| Lesson | Exercise |
|---|---|
| First painting | Select a model, change the example outfit and send a single job. |
| Sampling | Read steps and CFG. Hold the seed constant while changing one word. |
| Framing | Swap width and height, compare upper-body and full-body shots, then change moonlight to sunset. The comparison buttons preserve custom prompts. |
| Retouching | Start from a reference, compare denoising strengths, then mask a small accessory. |
| LoRA library | Match the base family, check trigger words and filter favorites. |
| Character cards | Store recurring features and separate portrait references from outfits. |
| Gallery | Search by prompt or seed, filter results and sort favorites first. |

Choose **Meet Minerva** to try three poses, move the pointer or tap the portrait. The animation runs locally. Choose **Reduce motion** for a still portrait. If the app is running on its default port, [open the interactive room](http://127.0.0.1:8190/?minerva=1).

## Creative tools

![PaintDeck generation workspace](docs/screenshots/hero.webp)

| Goal | Where to start |
|---|---|
| Generate or edit an image | Try Anima or SDXL for illustrations, MOSS-Image for lettering, or a compatible editing model such as Qwen-Image 2.1 or MiniMax H3 Image. Available controls depend on the model. |
| Refine a result | Use image-to-image, inpainting, outpainting, upscaling or multiple references. Check the selected model's input requirements. |
| Reuse a look | Save recipes and prompt fragments. Store characters, scenes and references in Assets. Compare LoRAs individually with a fixed seed. |
| Make comics | Arrange panels, work on one panel at a time, and use character references or coloring tools. |
| Produce a video | Plan shots in Director, render clips with H3 or an imported workflow, inspect frames and edit in FableCut. External tools may require separate installation. |
| Train a LoRA | Prepare a dataset and captions in Training. Review the target architecture and memory budget before a local or remote run. |
| Connect an assistant | Configure a local model or an external API. The MCP panel provides client settings. An A1111-compatible API is available for clients such as SillyTavern. |

For advanced generation, open the sampling controls and expand the model settings. The available CLIP, VAE, sampler and scheduler choices depend on the active worker and model. Matching filenames alone do not guarantee compatibility. Return to the model defaults if a manual selection fails.

### Danbooru and connected services

For offline tags, start PaintDeck and reconnect your MCP client after updating. Ask it to use `anima_danbooru` in `tags` mode. For online results, check the source plugin and run the Danbooru connection test under the online gallery account settings. Use `search` and `detail` for online posts. Keep credentials in settings, out of prompts.

Local generation uses your own engine. Online galleries, external APIs and remote jobs communicate with the services you select. On Linux, protect the data directory because stored keys do not use Windows DPAPI. For a remote headless installation, forward the local port with `ssh -N -L 8190:127.0.0.1:8190 user@host` and open `http://127.0.0.1:8190/`. Keep the server off the public internet.

## Troubleshooting

For slow downloads, check the active proxy in Setup or Settings → Network. Connection tests check reachability, not throughput. Hugging Face can switch to hf-mirror.com and Node.js can fall back to npmmirror. Setup also has a separate speed comparison for model downloads with verified alternatives. There is no general ModelScope fallback for GitHub installers, ComfyUI, llama.cpp, FFmpeg or Civitai. Report the filename, host and observed speed without sharing credentials.

| Symptom | What to check |
|---|---|
| Models are missing | Wait for ComfyUI to finish starting. Verify the active worker and model directories. Run the setup scan before downloading again. |
| Captioning or prompt rewriting fails | Run the environment check in Settings. Review missing files and the shared engine status, then use the repair action if offered. |
| The gallery looks empty | Clear the search, date and model filters. On a migrated installation, verify the data directory. |
| A tool is hard to find | Press **Ctrl+K** to search pages and controls, or **?** for shortcuts. |
| Generation runs out of memory | Try one smaller image, disable optional passes and check other GPU workloads. |

When reporting a problem, include the version, OS, GPU, model family and steps to reproduce. Review diagnostic files for personal information before sharing them.

## Build from source

Install stable Rust, the Tauri 2 prerequisites for your platform and the Tauri CLI. Windows builds need WebView2 and the MSVC build tools. From the repository root on Windows:

```powershell
cargo install tauri-cli --version "^2" --locked
./tools/fetch_vendor.ps1
node --test --test-isolation=none "tests/*.test.cjs"
cd src-tauri
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cd ..
```

See [Windows packaging](tools/WINDOWS_UPDATE.md) for signed setup and Velopack releases.

The vendor script downloads and verifies the required Windows binaries. Use a recent Node.js version for the UI tests. For Linux build commands and dependencies see the [Linux workflow](.github/workflows/linux.yml). The UI is in `ui/`, the Rust application and HTTP server are in `src-tauri/`, and bundled resources are in `resources/`.

## Content and licensing

Some optional models and templates are intended for adults only. Check each model's license before using or sharing its output. Models are distributed by their respective providers and are not bundled with the source code.

PaintDeck is licensed under [GPL-3.0](LICENSE). See [third-party notices](THIRD_PARTY_NOTICES.md) for bundled components and data.
