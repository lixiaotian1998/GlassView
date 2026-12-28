<div align="center">

<h1>GlassView · 琉璃看图</h1>

**ImageGlass can't annotate. FastStone looks dated. ShareX is overkill.** GlassView puts viewing and annotating images into one small, beautiful native Windows app: open it, mark it up, save it and go.

**English** | [简体中文](README.md)

[![Stars](https://img.shields.io/github/stars/lixiaotian1998/GlassView?color=0284c7&logo=github&logoColor=white)](https://github.com/lixiaotian1998/GlassView/stargazers)
[![Downloads](https://img.shields.io/github/downloads/lixiaotian1998/GlassView/total?color=0284c7&logo=github&logoColor=white)](https://github.com/lixiaotian1998/GlassView/releases)
[![License](https://img.shields.io/badge/license-MIT-0284c7)](LICENSE)
![version](https://img.shields.io/badge/version-0.3.3-0284c7)
![platform](https://img.shields.io/badge/platform-Windows%2010%2B%20x64-0284c7)
![built with](https://img.shields.io/badge/built%20with-Rust%20%2B%20Direct2D-0284c7)

[![Download Installer](https://img.shields.io/badge/%E2%AC%87%20Download%20Installer-v0.3.3%20%C2%B7%20exe-0284c7?style=for-the-badge&logo=windows11&logoColor=white)](https://github.com/lixiaotian1998/GlassView/releases/download/v0.3.3/GlassViewSetup-0.3.3-x64.exe)
[![Download Portable](https://img.shields.io/badge/%E2%AC%87%20Download%20Portable-v0.3.3%20%C2%B7%20zip-0f172a?style=for-the-badge)](https://github.com/lixiaotian1998/GlassView/releases/download/v0.3.3/GlassView-0.3.3-win64-portable.zip)

Latest **v0.3.3** · installer ≈ 3.3 MB · portable ≈ 1.4 MB · [all releases & notes](https://github.com/lixiaotian1998/GlassView/releases)

</div>

## Highlights

1. **Open and go** — flip through the images in a folder with `←` / `→`, with neighbours pre-decoded in the background so switching is near-instant; zoom, rotate, fit to window, play GIF and animated WebP frame by frame; `T` opens the thumbnail filmstrip, `I` shows dimensions, file size, format, color space, decode time, and EXIF details such as camera, lens, aperture, shutter, ISO, focal length and capture time. The context menu's "Sort by" orders the folder by natural name (`img2` before `img10`), modified time or file size, ascending or descending. From 800% zoom a 1px pixel grid appears automatically (`G` toggles it, also in Settings); `K` arms the canvas color eyedropper — cursor-following image coordinates, `#RRGGBB` / `RGBA` and a 7×7 pixel magnifier, left click copies the color; decodes longer than 120 ms show a "Decoding…" shimmer pill in the middle of the canvas.
2. **Annotate in place** — pen / highlighter, arrow, rectangle, text (Chinese IME supported), mosaic, numbered step badges and visual crop. Annotations are non-destructive, hidden while you browse, and fully undoable with `Ctrl+Z` / `Ctrl+Y`.
3. **Screenshot loop** — `Ctrl+V` pastes a clipboard screenshot straight into the editor, `Ctrl+C` copies the finished image (transparency preserved), `Ctrl+Shift+S` saves as PNG / JPEG (quality slider) / WebP with EXIF kept; undoing and redoing after a save now tracks the saved checkpoint accurately.
4. **Compare & print** — `V` compares the current image with the next one as a split wipe (drag the divider, `X` swaps A/B); the context menu's "Compare images" switches to side-by-side with synchronised zoom and pan; `Ctrl+P` opens the native Windows print dialog and prints the finished image (crop, rotation and annotations included) fitted proportionally and centred in the printable area.
5. **Original-size stitching** — open the stitch dialog from the welcome screen, context menu, multi-file open or by dropping several images; choose vertical/horizontal, white/transparent, reorder or remove, and append with drag-and-drop or `Ctrl+V`. Up to 20 images keep their exact pixel dimensions; animations use the first frame with an explicit label; the background composite opens straight in annotate mode without modifying sources.
6. **Immersive viewing** — `F11` borderless fullscreen (controls fade out when the mouse rests; exiting restores the exact window rect and maximized state); `F5` slideshow (2 / 3 / 5 s intervals, `Space` pauses and resumes, auto-pauses on dialogs, editing or compare).
7. **Broad format support** — built-in decoders for PNG / JPEG / WebP / GIF / SVG / PSD / TGA / QOI and more; HEIC / AVIF / RAW through system WIC extensions; ICC color management and tiled loading for huge images.
8. **Liquid glass UI** — real-time frosted-glass compositing inside the Direct2D canvas, dark / light themes with a one-click top-bar toggle, a 2-column settings center and 3-step first-run onboarding, and adjustable window opacity across every surface.
9. **Small and dependable** — the installer is about 3.3 MB with a native Liquid Glass single-window wizard that installs per-user with no admin rights and detects in-place upgrades; Windows 10 acrylic fallback, D3D11 WARP software-rendering fallback, and Stable/Beta dual-channel auto-update with resumable downloads and Ed25519 + SHA-256 verification.

## Screenshots

| Thumbnail filmstrip (light theme) | File info / EXIF overlay (dark theme) |
| --- | --- |
| <img src="docs/screenshots/01-filmstrip-light.png" width="360" alt="Filmstrip"> | <img src="docs/screenshots/02-exif-dark.png" width="360" alt="EXIF overlay"> |
| **Annotation editor & custom color picker** | **Canvas context menu** |
| <img src="docs/screenshots/03-annotate-light.png" width="360" alt="Annotation and color picker"> | <img src="docs/screenshots/04-context-menu-dark.png" width="360" alt="Context menu"> |
| **Split-wipe compare (v0.2)** | **Side-by-side compare (v0.2)** |
| <img src="docs/screenshots/05-compare-split-dark.png" width="360" alt="Split-wipe compare"> | <img src="docs/screenshots/06-compare-side-dark.png" width="360" alt="Side-by-side compare"> |
| **Canvas eyedropper with 7×7 magnifier (v0.2)** | **Settings: pixel grid / folder sort / slideshow (v0.2)** |
| <img src="docs/screenshots/07-eyedropper-dark.png" width="360" alt="Canvas eyedropper"> | <img src="docs/screenshots/08-settings-p3-dark.png" width="360" alt="Settings v0.2 cards"> |

## Install

### Installer (recommended)

1. Click **Download Installer** above, or open [Releases](https://github.com/lixiaotian1998/GlassView/releases/latest) and grab the latest `GlassViewSetup-<version>-x64.exe`;
2. Run the setup wizard (Chinese UI, light glass style). It installs per-user (`PrivilegesRequired=lowest`), **needs no admin rights**, and defaults to `%LOCALAPPDATA%\Programs\GlassView`;
3. Optional steps in the wizard: create a desktop shortcut, add the Explorer context-menu entry "Open with GlassView", register GlassView as the default Windows image viewer;
4. Silent install / in-place upgrade: `GlassViewSetup-<version>-x64.exe /VERYSILENT`.

### Portable

Click **Download Portable** to get `GlassView-<version>-win64-portable.zip`, extract it anywhere and run `glassview.exe` (the archive contains a `.portable` marker file that enables portable mode).

### Requirements

- Windows 10 1903 (build 18362) or later, or Windows 11, x64
- WebView2 Runtime (bundled with Windows 11; on Windows 10 a setup guide is shown at startup if it is missing)

## Usage & shortcuts

- Double-click an image file, drag images into the window, or run `glassview.exe <image path>`;
- On the welcome screen, click "`Ctrl+V` Paste image" to turn a clipboard screenshot into an image ready for annotation;
- The welcome screen, context menu's "Stitch images…", multi-file open or dropping several images opens the stitch dialog; keep adding, dropping or pressing `Ctrl+V`, reorder, and switch direction/background there;
- Canvas context menu: Open, Paste, Copy image, Stitch images, Annotate, Rotate 90° right, Fit to window / Actual size, Color eyedropper, Pixel grid, Sort by, Compare images, Image info, Thumbnail filmstrip, Slideshow, Fullscreen, Show in Explorer, Save as, Print, Move to Recycle Bin.
- In view mode `V` compares the current image with the next one as a split wipe (press again to leave) and `X` swaps A/B; `F5` runs the slideshow and `F11` toggles borderless fullscreen; `Ctrl+P` prints.

### Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+O` | Open image |
| `Ctrl+V` | Paste image from clipboard |
| `Ctrl+C` | Copy the finished image (transparency preserved) |
| `Ctrl+S` | Save (overwrite the original; clipboard images fall back to Save As) |
| `Ctrl+Shift+S` | Save as (PNG / JPEG / WebP) |
| `Ctrl+P` | Print the finished image (native Windows print dialog) |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |
| `Ctrl+,` | Open settings |
| `E` | Enter / exit annotation mode |
| `T` | Show / hide the thumbnail filmstrip (view mode) |
| `I` | Show / hide the file info (EXIF) overlay (view mode) |
| `K` | Toggle the canvas color eyedropper (view mode): hover for coordinates and color, left click copies `#RRGGBB` |
| `G` | Toggle the high-zoom pixel grid (1px pixel boundaries from 800%) |
| `V` | Start a split-wipe compare with the next image (press again to exit; view mode) |
| `X` | Swap A / B in the compare (compare mode) |
| `F5` | Start / stop the slideshow (view mode) |
| `F11` | Enter / exit borderless fullscreen (any mode) |
| `C` | Crop mode |
| `R` | Rotate 90° clockwise |
| `←` / `→` | Previous / next image (view mode) |
| `Space` | Play / pause animated images (view mode); pause / resume during a slideshow |
| `+` / `-` / `0` | Zoom in / zoom out / fit to window (100%) |
| `Del` | Annotation mode: delete the selected annotation; view mode: move the current image to the Recycle Bin (with confirmation; returns to the welcome screen when empty) |
| `Esc` | Close layer by layer: color eyedropper → overlays / menus → dual-image compare → slideshow → fullscreen → exit the current mode |

Annotation tool keys: `V` select, `P` pen, `A` arrow, `R` rectangle, `M` mosaic, `T` text, `B` numbered badge.

## Supported formats

| Category | Extensions | Notes |
| --- | --- | --- |
| Common bitmaps | `png` `jpg` `jpeg` `jfif` `bmp` `ico` `tif` `tiff` | Built-in decoding (WIC) |
| Modern formats | `gif` `webp` (incl. animation) | Built-in, frame-by-frame playback |
| Vector | `svg` `svgz` | Pure-Rust rasterizer (resvg) |
| Design / game assets | `psd` (composite preview) `tga` `qoi` `ppm` `pgm` | Built-in decoding |
| System extension formats | `heic` `heif` `avif` `wdp` `jxr` | Requires the matching WIC codecs installed (a hint is shown if missing) |
| Camera RAW | `dng` `cr2` `cr3` `nef` `arw` `rw2` | Requires the matching RAW codecs installed |

## Build from source

### Requirements

- Rust stable (MSVC toolchain, `x86_64-pc-windows-msvc`)
- Windows SDK (`rc.exe`, used to compile the icon and version resource; skipped if missing)
- [Inno Setup 6](https://jrsoftware.org/isinfo.php) (only needed to package the installer)

### Common commands

```powershell
cargo test                       # run unit / integration tests
cargo build --release            # builds target\release\glassview.exe
pwsh -File scripts\build_release.ps1   # tests → release build → target size guard → installer → portable zip → latest.json
pwsh -File scripts\build_release.ps1 -Offline   # local offline reproduction with cached Cargo dependencies
```

`build_release.ps1` reads the version from `Cargo.toml` and writes into `dist\`:

- `GlassViewSetup-<version>-x64.exe` (Inno Setup installer)
- `GlassView-<version>-win64-portable.zip` (portable edition)
- `latest.json` (auto-update manifest with installer and portable URLs, sizes, SHA-256 and Chinese release notes)
- `RELEASE_NOTES.md` (version notes read from `CHANGELOG.md`, used by GitHub Releases)
- `SHA256SUMS.txt` (checksums for the installer and portable ZIP)

Options: `-ReleaseNotesZh "notes"` overrides the notes read from `CHANGELOG.md`, `-BaseDownloadUrl <url>` overrides the download prefix (defaults to the version-pinned `releases/download/v<version>`).

See [docs/RELEASE.md](docs/RELEASE.md) for the standard release process, [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for architecture, [docs/TESTING.md](docs/TESTING.md) for tests, and [ROADMAP.md](ROADMAP.md) for upcoming releases.

### Project layout

```
src/
  app/        window, config, folder navigation, single instance
  decode/     PNG/JPEG/WIC/SVG/GIF/WebP/PSD/TGA/QOI/EXIF decoding and thumbnails
  editor/     non-destructive annotation document model, hit testing, undo/redo
  io/         clipboard, export (PNG/JPEG/WebP + EXIF), original-size stitching, Recycle Bin
  render/     D3D11 device and WARP fallback, Direct2D canvas, glass compositing, annotation rendering
  updater/    latest.json parsing, SHA-256 verification, silent overlay update
  webview/    WebView2 host and front-end/back-end message protocol
ui/           WebView2 UI (single-file index.html)
assets/       icon, manifest, version resource
installer/    Inno Setup script, Chinese language file, wizard images
scripts/      release build and size guard scripts
docs/         screenshots used in the README
```

### Configuration

User configuration lives in `%APPDATA%\GlassView\config.json` (theme, opacity, filmstrip toggle, export quality, update source, etc.).

## Why GlassView

On Windows, "view a picture, mark it up, send it" usually means juggling two or three tools:

- **ImageGlass** is a great viewer, but it only views — adding an arrow or blurring something means opening another editor;
- **FastStone** has all the features, but its UI belongs to a previous decade;
- **ShareX** is a powerful screenshot tool first and foremost: heavy, and not the window you reach for to browse images.

GlassView puts those jobs into a single window: **it opens fast, looks good, and whatever image is on screen you can annotate, crop, mosaic, and then save or copy right away**. No plugins, no account, and the installer is only about 3.8 MB. The liquid-glass surface is composited natively with Direct2D, the UI runs in the system WebView2, there is no admin prompt, and updates are silent.

## Technical details

### Real D2D frosted glass, composited in the canvas

Gaussian blur + film grain + edge highlights are all composited in real time inside the canvas (not a texture, not a CSS imitation) and react to the content behind them; dark and light themes included. The top bar, toolbar, popovers and context menu all use the frosted-glass material, and window opacity is adjustable.

### Rendering & system compatibility

- **D3D11 WARP software-rendering fallback**: when no hardware device is available, GlassView switches to WARP automatically and **rebuilds the device after device loss**.
- **Windows 10 acrylic fallback**: when the system cannot provide the effect, GlassView steps down to the best available translucency — no black window, no crash.
- **Missing WebView2 guide**: the WebView2 Runtime is checked at startup and setup instructions are shown if it is missing.
- **ICC color management**: decoding through WIC with ICC conversion (wide-gamut Display P3 → sRGB).
- **Tiled loading for huge images**: images larger than 16384 px are decoded and rendered in tiles, so they open even beyond the single-bitmap size limit.

### Annotation & export

- The annotation model is non-destructive with hit testing and undo / redo; annotations hide while viewing;
- Custom color picker (color wheel + hue slider + Hex input) and independent font size, so text size is not tied to stroke width;
- `Ctrl+C` copies the finished image with transparency preserved (PNG is written as standard straight alpha);
- Export to PNG / JPEG (with quality slider) / WebP, overwriting the original or saving as a new file; **EXIF is preserved** (the orientation tag is normalized to 1 on write-back to avoid double rotation);
- Before saving animated images (GIF / animated WebP) or SVG as another file, a **static-image warning** is shown so you don't accidentally flatten an animation.

### Viewing upgrades (v0.2)

- **Pixel grid**: 1px lines only inside the visible viewport, following the image pixel boundaries, picking a light or dark tone from the underlying luminance (semi-transparent, never hiding the picture); appears automatically at `zoom ≥ 800%`.
- **Eyedropper**: reads the decoded original frame (translucent pixels are un-premultiplied to straight alpha); the magnifier tag follows the cursor and flips to avoid the edges, dock and filmstrip.
- **Async decoding & pre-decode**: decoding runs on a worker thread; the shimmer pill only appears after 120 ms and stale results are dropped by sequence number. Neighbouring images are pre-decoded into a bounded LRU (5 images / 160 MB, 80 MB single-image cap) that is invalidated on save, delete and re-sort.
- **Dual-image compare**: both pictures are drawn inside the Direct2D canvas — split-wipe centres each picture on the viewport centre and hard-clips left/right halves, with a 2px divider and a draggable round handle; side-by-side gives each picture its own pane sharing zoom and pan. Mutually exclusive with annotate / crop / eyedropper / slideshow.
- **Native print**: `PrintDlgW` hands back the printer DC; the composite is fitted proportionally and centred inside the `HORZRES × VERTRES` printable area (never stretched), transparent pixels print as paper white.

### Auto-update

At startup the app reads `https://github.com/lixiaotian1998/GlassView/releases/latest/download/latest.json`; when a new version is found it verifies HTTPS, minimum Windows build, installer size and SHA-256, then completes a silent per-user overlay update without UAC. Before overwriting, sibling windows are probed and the update aborts if any has unsaved edits or a prompt. The update source can be changed in "Settings → Advanced → Update source". Portable installs open the matching portable ZIP instead of running an installer.

## Changelog

The full history lives in [CHANGELOG.md](CHANGELOG.md).

### 0.3.0

- Original-size multi-image stitching: vertical/horizontal, white/transparent, move up/down/remove, live output dimensions, multi-select/drop/`Ctrl+V` append
- Animations use the first frame with an explicit label; up to 20 images, a 120-million-pixel canvas, 512 MB output and 768 MB input+output working-memory budgets, header-only probing and background append
- Fixed PBGRA white-background compositing and first-save state for pathless stitched images; added translucent-pixel, memory-budget and real PNG round-trip tests

### 0.2.2

- Rendering borrows the current frame directly, eliminating per-frame `DecodedFrame` deep copies
- Decode, preload, thumbnails, SVG re-rasterization, compare, folder scans and update downloads now share bounded worker pools with stale-task eviction and cancellation hooks; a decoder panic no longer strands the lane
- Folder scans carry request sequence and directory checks; export/encoding paths enforce pixel/memory budgets and overflow checks, covered by long-image regression tests
- Full formatting and Clippy `-D warnings` clean; CI, Release and the local release script enforce fmt/clippy gates

### 0.2.1

- Save checkpoints, undo/redo and post-save copy fidelity fixes
- Clean saves skip rewriting; multi-page TIFF files are forced to Save As
- HTTPS-only updates with version, size, SHA-256 and minimum-build validation; portable installs use the portable ZIP
- Sibling windows are probed before overwrite updates; forced-close flag removed
- One version source in `Cargo.toml` feeds UI, manifests, resources and installer; CI, Release and Release Check workflows added

### 0.2.0

- Pixel grid: 1px pixel boundaries appear automatically from 800% zoom, adapting to the underlying brightness (`G` / context menu / settings switch)
- Canvas color eyedropper (`K` / context menu): 7×7 pixel magnifier + image coordinates + `#RRGGBB` / `RGBA`, left click copies the color
- Async decoding of large images with a "Decoding…" shimmer pill (only after 120 ms, so small images never flash)
- Background pre-decoding of neighbouring images (bounded LRU) — `←` `→` switches almost instantly
- Folder sorting: natural name / modified time / file size, ascending or descending, from the context menu or Settings
- `F11` borderless fullscreen and `F5` slideshow (2 / 3 / 5 s intervals, `Space` pauses and resumes, auto-pauses on dialogs, editing or compare)
- Dual-image compare: `V` split-wipe against the next image (draggable divider, `X` swaps A/B), side-by-side mode with synchronised zoom and pan
- `Ctrl+P` prints the finished image through the native Windows print dialog
- Finer `Esc` layering: eyedropper → overlays / menus → compare → slideshow → fullscreen → exit the current mode
- Stability fixes: dragging in fullscreen no longer moves the window off screen, a slideshow no longer pages behind native dialogs, the eyedropper yields to popovers, split-wipe shows pictures of different sizes on both sides, printing no longer adds the hardware margin offset, and fullscreen hides the controls immediately

### 0.1.3

- Real D2D frosted-glass compositing inside the canvas — a richer, more translucent look
- System-compatibility hardening: Windows 10 acrylic fallback, D3D11 WARP software-rendering fallback with device-loss recovery, missing-WebView2 guide, ICC color management, tiled loading for huge images
- New Ctrl+V paste loop: clipboard screenshots can be annotated and saved directly
- High-frequency viewing features: thumbnail filmstrip, `I` EXIF overlay, `Del` move to Recycle Bin, canvas context menu
- Annotation upgrades: numbered step badges, custom color picker, independent font size
- Export upgrades: WebP support, JPEG quality slider, EXIF preservation, static-image warning for animated images / SVG
- Setup wizard redesigned in a light glass style

## Feedback

Bug reports and feature requests are welcome in [Issues](https://github.com/lixiaotian1998/GlassView/issues) (use the [bug report](.github/ISSUE_TEMPLATE/bug_report.md) or [feature request](.github/ISSUE_TEMPLATE/feature_request.md) templates). If GlassView is useful to you, a Star is appreciated.

## License

[MIT](LICENSE) © 2026 lixiaotian1998
