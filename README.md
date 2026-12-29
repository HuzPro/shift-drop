# ShiftDrop

Drag files, tap **Shift**, drop them on a petal. ShiftDrop turns any file drag on Windows 11 into a
glass radial menu of conversions and tools. The result appears next to the original, which is never
changed. Everything runs on your PC; nothing is uploaded.

## Install

Run `ShiftDrop-Setup-<version>.exe`. It installs for your user only (no admin prompt) into
`%LOCALAPPDATA%\Programs\ShiftDrop`, adds a Start menu entry and, if you leave the boxes ticked,
starts with Windows and adds "ShiftDrop…" to the Explorer right-click menu. Uninstall from
Settings › Apps like any other app.

Build the installer yourself (needs Rust and Inno Setup 6):

```powershell
winget install JRSoftware.InnoSetup
pwsh -File scripts\build-installer.ps1
```

`scripts\fetch-deps.ps1` downloads the bundled helpers (pinned versions, SHA-256 checked) into
`vendor\`; the installer script runs it when they are missing.

## Use

| Do this | To get |
|---|---|
| Start dragging files, tap **Shift** | the **Convert** wheel: JPG, PNG, MP4, PDF… |
| Start dragging, tap **Ctrl** | the **Tools** wheel: compress, crop, trim, redact, remove background… |
| Start dragging, tap **Alt** | the **Actions** wheel: share, shelf, copy, move, copy path, Terminal, ZIP |
| Drop on a petal | run it; the result lands beside the original |
| Drop in the middle, or press **Esc** | cancel |
| Release the mouse outside the wheel | a normal drop where the pointer is |
| Tap another key while the wheel is open | swap to that wheel |
| Select files in Explorer, press **Ctrl+Alt+Space** | the same wheel, then click a petal (arrow keys and Enter work too) |
| Right-click files › Show more options › **ShiftDrop…** | the same wheel |

After a drop a small glass card shows progress, then **Show** (select the new files in Explorer) and
**Undo** (send them to the Recycle Bin). The tray icon's menu has Settings, Pause, Undo for the last
job, and Quit.

Naming: `Page 001.pdf` › `Page 001.jpg`. If that name is taken you get `Page 001 (2).jpg`; nothing
is ever overwritten. Tools add a word (`photo Compressed.jpg`, `clip Trimmed.mp4`). Jobs that make
many files (PDF pages, split video) put them in a new folder beside the original. If the folder is
read-only, results go to `Downloads\ShiftDrop`.

## What each wheel offers

**Convert** (only formats that make sense for the dragged files)

| From | To |
|---|---|
| Images (JPG, PNG, WebP, HEIC, AVIF, TIFF, BMP, ICO, camera RAW) | JPG, PNG, WebP, AVIF, HEIC*, TIFF, BMP, ICO, PDF |
| SVG | PNG, JPG, WebP, PDF, ICO |
| Video (MP4, MOV, MKV, WebM, AVI, WMV…) | MP4, MOV, MKV, WebM, AVI, WMV, GIF, MP3 |
| GIF | MP4, MOV, MKV, WebM, AVI, animated WebP |
| Audio (MP3, M4A, WAV, FLAC, OGG, Opus, AIFF, WMA…) | any of the others |
| PDF | JPG, PNG, WebP (every page), TXT, Markdown |
| Word, RTF, ODT | PDF, DOCX, ODT, RTF, TXT, HTML, Markdown** |
| Excel, ODS / CSV, TSV | XLSX, ODS, CSV, TSV, PDF** |
| PowerPoint, ODP | PDF, PPTX, PNG, JPG** |
| Markdown, HTML, TXT | PDF, HTML, Markdown, TXT, DOCX** |
| SRT, VTT subtitles | SRT, VTT, TXT |
| ZIP, TAR, GZ, 7z, RAR / folders | ZIP, TAR, TAR.GZ |

\* needs the HEIF and HEVC extensions from the Microsoft Store. \** needs Microsoft Office (or
LibreOffice); without it those petals are hidden.

**Tools**

| Files | Tools |
|---|---|
| One image | Compress, Crop and rotate, Edit (exposure, colour, clarity…), Annotate (arrows, shapes, text, callouts, magnifier), Redact (boxes, find faces, find text), Cut out (remove background), Metadata |
| Several images | Compress, Create PDF, Collage, Cut out, Metadata |
| Video | Compress, Trim, Crop, Speed, Remove audio, Save frames, Split, Redact, Metadata; several: Join |
| Audio | Compress, Trim (and trim silence), Normalize loudness, Channels, Visualizer video, Bleep, Metadata; several: Join |
| PDF | Compress, Split, Organize pages, Redact (true redaction), Metadata; several: Merge |
| Archives | Extract |

Quick tools (Remove audio, Split PDF, Extract, Create PDF, Cut out) run straight away; the others open
an editor window first.

**Actions**: Share (Windows share sheet), Float (keep files on a glass shelf at the screen edge and
drag them out later), Copy, Move to…, Copy path, Open in Terminal, Compress to ZIP.

## Settings

Tray icon › Settings: start with Windows, right-click menu, sound, show new files, pause, where results
go, which key opens which wheel, the selection hotkey, light/dark/system theme and six colourways
(including your Windows accent colour), quality defaults, GPU video encoding, and which petals each
wheel shows. Settings live in `%APPDATA%\ShiftDrop\settings.json`; the log is `shiftdrop.log` next to it.

## How it works

- Rust, Windows only. A tray process listens to raw keyboard input. When Shift/Ctrl/Alt is tapped while
  OLE drag-and-drop is in progress (OLE's tracking window holds the mouse capture), it shows a
  topmost window under the pointer that is itself a drop target, so the drag lands on ShiftDrop and
  never on the folder underneath. It always reports "copy", so Shift's usual "move" can't delete the
  original.
- The wheel, card and shelf are drawn with Direct2D into per-pixel-alpha windows: a frosted, lens-bent
  copy of the screen behind them, glass petals with light rims, spring animations. Editors and
  settings are WebView2 pages on Windows 11 acrylic.
- Conversions: FFmpeg (video, audio, GIF), Windows Imaging Component (images), PDFium (PDF), your
  installed Office through COM (documents), ONNX Runtime with DirectML on the GPU (background
  removal), Windows OCR and face detection (redaction).

## Tests

```powershell
$env:SHIFTDROP_BIN = "$PWD\vendor\bin"
cargo test
```

Tests run without a GUI and use generated files with odd names, unicode paths, collisions, corrupt
inputs and batches. Office tests skip when Office isn't installed.

## Third-party components

Bundled as separate files under `bin\` and `models\`; licences in `THIRD-PARTY.txt`:
FFmpeg 8.1.3 (LGPL 3.0, run as a separate program), PDFium (BSD-3/Apache-2.0), ONNX Runtime (MIT),
DirectML (Microsoft redistributable), BiRefNet lite (MIT). Rust crates are permissively licensed
(MIT, Apache-2.0, BSD, Zlib, Unicode-3.0).

## License

ShiftDrop is licensed under the [MIT License](LICENSE).
