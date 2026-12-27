<div align="center">

<h1>GlassView · 琉璃看图</h1>

**ImageGlass can't annotate. FastStone looks dated. ShareX is overkill.** GlassView puts viewing and annotating images into one small, beautiful native Windows app: open it, mark it up, save it and go.

**English** | [简体中文](README.md)

[![Stars](https://img.shields.io/github/stars/lixiaotian1998/GlassView?color=0284c7&logo=github&logoColor=white)](https://github.com/lixiaotian1998/GlassView/stargazers)
[![Downloads](https://img.shields.io/github/downloads/lixiaotian1998/GlassView/total?color=0284c7&logo=github&logoColor=white)](https://github.com/lixiaotian1998/GlassView/releases)
[![License](https://img.shields.io/github/license/lixiaotian1998/GlassView?color=0284c7)](LICENSE)
![version](https://img.shields.io/badge/version-0.1.3-0284c7)
![platform](https://img.shields.io/badge/platform-Windows%2010%2B%20x64-0284c7)
![built with](https://img.shields.io/badge/built%20with-Rust%20%2B%20Direct2D-0284c7)

[![Download Installer](https://img.shields.io/badge/%E2%AC%87%20Download%20Installer-v0.1.3%20%C2%B7%20exe-0284c7?style=for-the-badge&logo=windows11&logoColor=white)](https://github.com/lixiaotian1998/GlassView/releases/latest/download/GlassViewSetup-0.1.3-x64.exe)
[![Download Portable](https://img.shields.io/badge/%E2%AC%87%20Download%20Portable-v0.1.3%20%C2%B7%20zip-0f172a?style=for-the-badge)](https://github.com/lixiaotian1998/GlassView/releases/latest/download/GlassView-0.1.3-win64-portable.zip)

Latest **v0.1.3** · installer ≈ 3.8 MB · portable ≈ 1.2 MB · [all releases & notes](https://github.com/lixiaotian1998/GlassView/releases)

</div>

## Highlights

1. **Open and go** — flip through the images in a folder with `←` / `→`, zoom, rotate, fit to window, play GIF and animated WebP frame by frame; `T` opens the thumbnail filmstrip, `I` shows dimensions, file size, format, color space, decode time, and EXIF details such as camera, lens, aperture, shutter, ISO, focal length and capture time.
2. **Annotate in place** — pen / highlighter, arrow, rectangle, text (Chinese IME supported), mosaic, numbered step badges and visual crop. Annotations are non-destructive, hidden while you browse, and fully undoable with `Ctrl+Z` / `Ctrl+Y`.
3. **Screenshot loop** — `Ctrl+V` pastes a clipboard screenshot straight into the editor, `Ctrl+C` copies the finished image (transparency preserved), `Ctrl+Shift+S` saves as PNG / JPEG (quality slider) / WebP with EXIF kept.
4. **Broad format support** — built-in decoders for PNG / JPEG / WebP / GIF / SVG / PSD / TGA / QOI and more; HEIC / AVIF / RAW through system WIC extensions; ICC color management and tiled loading for huge images.
5. **Liquid glass UI** — real-time frosted-glass compositing inside the Direct2D canvas, dark / light themes, adjustable window opacity; the top bar, toolbar, popovers and context menu share the same translucent look.
6. **Small and dependable** — the installer is about 3.8 MB and installs per-user with no admin rights; Windows 10 acrylic fallback, D3D11 WARP software-rendering fallback, and silent auto-update built in.

## Screenshots

| Thumbnail filmstrip (light theme) | File info / EXIF overlay (dark theme) |
| --- | --- |
| <img src="docs/screenshots/01-filmstrip-light.png" width="360" alt="Filmstrip"> | <img src="docs/screenshots/02-exif-dark.png" width="360" alt="EXIF overlay"> |
| **Annotation editor & custom color picker** | **Canvas context menu** |
| <img src="docs/screenshots/03-annotate-light.png" width="360" alt="Annotation and color picker"> | <img src="docs/screenshots/04-context-menu-dark.png" width="360" alt="Context menu"> |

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
- Canvas context menu: Open, Paste, Copy image, Annotate, Rotate, Fit to window, Image info, Thumbnail filmstrip, Show in Explorer, Save as, Move to Recycle Bin.

### Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+O` | Open image |
| `Ctrl+V` | Paste image from clipboard |
| `Ctrl+C` | Copy the finished image (transparency preserved) |
| `Ctrl+S` | Save (overwrite the original; clipboard images fall back to Save As) |
| `Ctrl+Shift+S` | Save as (PNG / JPEG / WebP) |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |
| `Ctrl+,` | Open settings |
| `E` | Enter / exit annotation mode |
| `T` | Show / hide the thumbnail filmstrip (view mode) |
| `I` | Show / hide the file info (EXIF) overlay (view mode) |
| `C` | Crop mode |
| `R` | Rotate 90° clockwise |
| `←` / `→` | Previous / next image (view mode) |
| `Space` | Play / pause animated images (view mode) |
| `+` / `-` / `0` | Zoom in / zoom out / fit to window (100%) |
| `Del` | Annotation mode: delete the selected annotation; view mode: move the current image to the Recycle Bin (with confirmation; returns to the welcome screen when empty) |
| `Esc` | Close overlays / menus layer by layer, or exit the current mode |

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
```

`build_release.ps1` reads the version from `Cargo.toml` and writes into `dist\`:

- `GlassViewSetup-<version>-x64.exe` (Inno Setup installer)
- `GlassView-<version>-win64-portable.zip` (portable edition)
- `latest.json` (auto-update manifest with installer URL, SHA-256, size and Chinese release notes)

Options: `-ReleaseNotesZh "notes"` sets the Chinese release notes, `-BaseDownloadUrl <url>` sets the download prefix in the manifest.

### Project layout

```
src/
  app/        window, config, folder navigation, single instance
  decode/     PNG/JPEG/WIC/SVG/GIF/WebP/PSD/TGA/QOI/EXIF decoding and thumbnails
  editor/     non-destructive annotation document model, hit testing, undo/redo
  io/         clipboard, export (PNG/JPEG/WebP + EXIF), Recycle Bin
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

### Auto-update

At startup the app reads `https://github.com/lixiaotian1998/GlassView/releases/latest/download/latest.json`; when a new version is found it downloads the installer, verifies SHA-256 and size, and completes a silent per-user overlay update without UAC. The update source can be changed in "Settings → Advanced → Update source".

## Changelog

### 0.1.3

- Real D2D frosted-glass compositing inside the canvas — a richer, more translucent look
- System-compatibility hardening: Windows 10 acrylic fallback, D3D11 WARP software-rendering fallback with device-loss recovery, missing-WebView2 guide, ICC color management, tiled loading for huge images
- New Ctrl+V paste loop: clipboard screenshots can be annotated and saved directly
- High-frequency viewing features: thumbnail filmstrip, `I` EXIF overlay, `Del` move to Recycle Bin, canvas context menu
- Annotation upgrades: numbered step badges, custom color picker, independent font size
- Export upgrades: WebP support, JPEG quality slider, EXIF preservation, static-image warning for animated images / SVG
- Setup wizard redesigned in a light glass style

## Feedback

Bug reports and feature requests are welcome in [Issues](https://github.com/lixiaotian1998/GlassView/issues) (there is a [bug report template](.github/ISSUE_TEMPLATE/bug_report.md) to get you started). If GlassView is useful to you, a Star is appreciated.

## License

[MIT](LICENSE) © 2026 lixiaotian1998
