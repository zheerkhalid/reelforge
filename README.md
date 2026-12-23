<div align="center">

<img src="docs/assets/reelforge-icon.png" alt="ReelForge logo" width="128" height="128" />

# ReelForge

### Convert, cut and edit the tracks of any video. Your graphics card does the heavy lifting.

A friendly, native video and audio tool for Windows, written in **Rust**.
**Convert** with one of **409 ready-made profiles**, **Cut** parts out of a video without re-encoding,
and change its **Tracks**: languages, titles, subtitles, chapters, split and join.

<p>
  <img alt="Platform" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?style=for-the-badge&logo=windows11&logoColor=white" />
  <img alt="Rust" src="https://img.shields.io/badge/Rust-stable-B7410E?style=for-the-badge&logo=rust&logoColor=white" />
  <img alt="License" src="https://img.shields.io/badge/License-MIT-E02F7A?style=for-the-badge" />
  <img alt="Profiles" src="https://img.shields.io/badge/profiles-409-FF8A3D?style=for-the-badge" />
  <img alt="Tests" src="https://img.shields.io/badge/tests-97%20passing-2EA44F?style=for-the-badge" />
</p>

<p>
  <img alt="NVIDIA NVENC" src="https://img.shields.io/badge/NVIDIA-NVENC-76B900?style=flat-square&logo=nvidia&logoColor=white" />
  <img alt="AMD AMF" src="https://img.shields.io/badge/AMD-AMF-ED1C24?style=flat-square&logo=amd&logoColor=white" />
  <img alt="Intel Quick Sync" src="https://img.shields.io/badge/Intel-Quick%20Sync-0071C5?style=flat-square&logo=intel&logoColor=white" />
  <img alt="Powered by FFmpeg" src="https://img.shields.io/badge/engine-FFmpeg-007808?style=flat-square&logo=ffmpeg&logoColor=white" />
  <img alt="egui" src="https://img.shields.io/badge/UI-egui-4F6BFF?style=flat-square" />
  <img alt="Made by Zheer Khalid" src="https://img.shields.io/badge/made%20by-Zheer%20Khalid-E02F7A?style=flat-square" />
</p>

[**Features**](#-features) ·
[**Cut**](#%EF%B8%8F-cut-lossless-cutting) ·
[**Tracks**](#-tracks-mux-split-and-join) ·
[**Screenshots**](#%EF%B8%8F-screenshots) ·
[**Download**](#-download) ·
[**Profiles**](#-profile-library) ·
[**Build**](#%EF%B8%8F-build-from-source) ·
[**Changelog**](CHANGELOG.md) ·
[**Developer**](#-developer)

<img src="docs/screenshots/main.png" alt="ReelForge main window" width="860" />

</div>

---

## ✨ Features

<table>
<tr>
<td width="50%" valign="top">

### ⚡ GPU acceleration
- Finds every graphics card Windows reports and **proves each hardware encoder works** with a tiny test encode, so it only offers what actually runs
- **NVIDIA NVENC**, **AMD AMF** and **Intel Quick Sync** for H.264, HEVC and AV1
- **HEVC (H.265)** one click away: about half the size of H.264 at the same quality
- Discrete (external) cards are preferred over integrated ones
- GPU decoding as well as encoding, with automatic fallback to the processor

</td>
<td width="50%" valign="top">

### 🎯 Easy to use
- Drag and drop files, whole folders, a DVD / Blu-ray folder, or a subtitle file onto its video
- One searchable picker: *"iPhone"*, *"4K"*, *"MP3"*, *"YouTube"*…
- Plain-language profile names and descriptions
- **Expected output size** before you convert
- Recent and favourite profiles, plus your own saved profiles
- Right-click menu and keyboard shortcuts for the file list
- Kurdish and Arabic names shown joined and in reading order, as in File Explorer

</td>
</tr>
<tr>
<td valign="top">

### ✂️ Edit before converting
- Trim (drag or type a time such as `1:30`), crop, rotate and flip
- Brightness, contrast and saturation, deinterlace
- Volume and loudness normalising
- Text watermark with position and size
- Subtitles: burn in tracks from the file (text or picture) or load `.srt` / `.ass` / `.ssa` files, with right-to-left script support (Arabic, Kurdish Sorani)

</td>
<td valign="top">

### 🧰 Batch power tools
- Parallel conversions, with a set number of jobs at once
- **Merge** several files into one, or **split** by time
- **Remux** (change container) in seconds with no quality loss
- Pick the audio track, extract audio, take snapshots
- Live progress, speed, time left and the exact FFmpeg command log; progress shows on the taskbar
- *Convert* carries on where it stopped: after a stop or a failed file only the rest is done
- The finish line tells how much space was saved
- A stopped or failed conversion leaves no broken file behind
- *Shut down when done* for long overnight batches

</td>
</tr>
</table>

## ✂️ Cut: lossless cutting

<img src="docs/screenshots/cut.png" alt="The Cut workspace: player, timeline with pictures and sound, and three marked parts" width="860" />

Open a video in **Cut**, mark the parts you want, and export them in seconds without losing any quality.

- **Frame-accurate player**: play, `J` `K` `L` for slower / pause / faster, step one frame with `←` `→` or one keyframe with `Shift+←` `→`
- **Zoomable timeline** with picture thumbnails, the sound wave, keyframe ticks and every part in its own colour; drag a part's edge to change it (hold `Shift` to snap to a keyframe)
- **Many parts**: mark with `I` and `O`, split at the playhead with `S`, name, reorder, untick, undo and redo; **Cut marked parts out** keeps everything else instead
- **Preview** a single part or **play only the parts**, one after another (`P`)
- **Export** as one joined file (with a chapter for each part) or one file per part, in MKV, MP4, MOV or WebM, with the tracks you choose
- Three ways to cut:
  - **Lossless**: copies the streams, so a part can only start on a keyframe. ReelForge shows exactly where each part will really start (*Lossless starts at 00:15.680, 0.52 s earlier*) and can snap the starts to keyframes for you
  - **Smart cut** (beta): re-encodes only the few frames from your start to the next keyframe and copies the rest, so the start is exact and it is still almost lossless (H.264 and HEVC)
  - **Re-encode exactly**: frame-exact with the selected Convert profile and your graphics card
- **Your parts are remembered**: open the same file again and the marked parts are back (kept on this PC only, *Options → General* switches it off)
- **Sound files** too: MP3, M4A, FLAC, WAV, Opus… are cut in their own file type
- **Convert the parts…** sends the parts to Convert as trimmed files for any of the 409 profiles

<img src="docs/screenshots/cut-light.png" alt="The Cut workspace in the light look" width="860" />

## 🎞 Tracks: mux, split and join

<img src="docs/screenshots/tracks.png" alt="The Tracks workspace listing video, three sound tracks, two subtitles, a cover and an attachment" width="860" />

- **Every track** of a file with codec, details, language, title, default and forced
- **Keep, remove and reorder** tracks; **edit language** (with a list of languages), **title**, **default** and **forced**
- **Add tracks from other files**: sound tracks, `.srt` / `.ass` / `.ssa` / `.vtt` subtitles (non-UTF-8 files are converted), with a delay for each
- **Chapters**: keep, remove, or load from a file (FFmpeg metadata, `00:00:00.000 Title` lines, OGM or MKV XML); **attachments** such as fonts and covers
- **Save any track on its own** (demux), or all of them at once
- **Change the container** (MKV ↔ MP4 ↔ MOV ↔ WebM); tracks that cannot go into the new container are flagged, and text subtitles are converted for MP4 when needed
- **Split** by size (with *FAT32*, *Email 25 MB* and other presets), by length, into equal parts, at chapters or at times you type, always on keyframes and with a preview of the parts
- **Join** files end to end without re-encoding when their tracks match; if they don't, ReelForge says why and can join them by converting instead

<table>
<tr>
<td align="center"><img src="docs/screenshots/split.png" alt="Split by size with a preview of the parts" /><br/><sub><b>Split</b>: by size, length, parts, chapters or times</sub></td>
<td align="center"><img src="docs/screenshots/join.png" alt="Joining three files" /><br/><sub><b>Join</b>: checks the files match before joining</sub></td>
</tr>
<tr>
<td align="center" colspan="2"><img src="docs/screenshots/tracks-light.png" alt="The Tracks workspace in the light look" width="640" /></td>
</tr>
</table>

**Nothing is ever written over.** Every Cut and Tracks job makes new files (next to the original unless you choose a folder). If a file with the same name exists, ReelForge asks first: save with a new name, replace, or cancel. Jobs run one after another in the job list at the bottom, where they can be stopped; a stopped or failed job leaves nothing behind.

## 🖼️ Screenshots

<table>
<tr>
<td align="center"><img src="docs/screenshots/formats.png" alt="Format picker" /><br/><sub><b>Format picker</b>: 409 profiles in 20 categories, searchable</sub></td>
</tr>
<tr>
<td align="center"><img src="docs/screenshots/customize.png" alt="Customize format" /><br/><sub><b>Customize</b>: codec, size, frame rate, quality and audio, with a before/after table and the expected size</sub></td>
</tr>
<tr>
<td align="center"><img src="docs/screenshots/subtitles.png" alt="Burning in Kurdish subtitles" /><br/><sub><b>Edit</b>: subtitles burned in exactly as previewed; Kurdish and Arabic names and titles are drawn joined, in reading order</sub></td>
</tr>
</table>

## ⌨️ Shortcuts

| Key | What it does |
|---|---|
| `Ctrl+O` | Add files |
| `↑` `↓` | Select the previous / next file |
| `Enter` or double-click | Edit the selected file |
| `Delete` | Remove the selected file from the list |
| `Ctrl+A` | Tick all files |
| `Esc` | Close the open window |
| Right-click a file | Menu: edit, play, show in folder, conversion log, remove |

In **Cut**:

| Key | What it does |
|---|---|
| `Space` | Play / pause |
| `J` `K` `L` | Play slower or backwards / pause / faster |
| `←` `→` | One frame back / forward |
| `Shift+←` `→` | Previous / next keyframe |
| `Ctrl+←` `→` | One second back / forward |
| `Home` `End` | Start / end of the video |
| `I` `O` | Mark the start / end of a part |
| `S` | Split the part under the playhead |
| `P` | Play only the parts |
| `↑` `↓` | Previous / next part |
| `Delete` | Remove the selected part |
| `Ctrl+Z` `Ctrl+Y` | Undo / redo |
| `+` `-` `0` | Zoom the timeline in / out / whole file |
| `Ctrl+E` | Export |
| `Ctrl+O` | Open a video |

## 📥 Download

Get it from the [**latest release**](https://github.com/zheerkhalid/reelforge/releases/latest):

| File | What it is |
|---|---|
| `ReelForge-Setup.exe` | Installer with Start Menu and desktop shortcuts and an uninstaller |
| `ReelForge-x.y.z-portable-x64.zip` | Portable: unzip and run, nothing is installed |
| `ReelForge.exe` | The bare EXE |

ReelForge uses **[FFmpeg](https://ffmpeg.org)** as its conversion engine. FFmpeg is not bundled. Install it with one of these:

```powershell
winget install Gyan.FFmpeg
```

or put `ffmpeg.exe` and `ffprobe.exe` next to `ReelForge.exe` (in a `bin\` or `ffmpeg\bin\` subfolder works too).

## 📚 Profile library

| Category | Profiles | Category | Profiles |
|---|---:|---|---:|
| ⭐ Recommended | 12 | 🗄️ Lossless & Archive | 7 |
| 🎬 Common Video | 40 | ⚡ Remux (no quality loss) | 12 |
| 🎵 Common Audio | 43 | 👓 3D Video (side-by-side, anaglyph) | 21 |
| 📺 HD & 4K / 8K | 65 | 💿 DVD, VCD & Blu-ray | 11 |
| 🌐 Social & Web | 38 | 📼 DV & Interlaced | 7 |
| 📱 Apple | 23 | 🖥️ Windows & Office | 7 |
| 📱 Android | 29 | 📟 Older Phones & Players | 10 |
| 📺 TV & Media Players | 26 | 🕸️ Flash & Legacy Web | 5 |
| 🎮 Game Consoles | 13 | 🎧 Audio for Devices | 12 |
| ✂️ Editing Software (ProRes, DNxHR) | 18 | 📷 Cameras & Drones | 10 |

Formats include MP4, MKV, MOV, WebM, AVI, WMV, MPEG-2 / DVD, 3GP, GIF, ProRes, DNxHR, and H.264, HEVC (8- and 10-bit), AV1 and VP9 video; MP3, AAC, FLAC, Opus, WAV, ALAC and more for audio. Any profile can be customized and saved to **My Profiles**.

## 🏗️ Build from source

Requires Rust (stable, MSVC toolchain) on Windows.

```powershell
git clone https://github.com/zheerkhalid/reelforge
cd reelforge
cargo build --release
# -> target\release\ReelForge.exe
```

The icon is drawn in code at build time (`build.rs`, using tiny-skia) and embedded with version info. The C runtime is linked statically, so the EXE runs on a clean Windows install.

`cargo test` runs 97 tests: the FFmpeg command for every kind of job, output naming, the size estimate, Kurdish text drawing, the whole window drawn without a screen in every state (with simulated key presses), and real conversions with awkward file names, stops and failures. The Cut and Tracks tests make small sample videos with FFmpeg (several sound and subtitle tracks, chapters) and check the results: where lossless cuts land, exact frame counts for smart cut and exact re-encoding, joined parts with chapters, edited and added tracks, demux and rebuild, split and join back. Some films carry a number in every picture and a beep every second, in MKV, MP4, MOV and TS, with H.264, HEVC and VP9, so the tests know exactly which pictures a cut holds and whether sound and picture stay together. Tests that need FFmpeg are skipped when it is not installed; set `REELFORGE_TEST_DIR` to choose where their files go.

`ReelForge.exe --demo` opens Cut and Tracks with generated sample files (made in `%TEMP%\ReelForge-demo`, or `REELFORGE_DEMO_DIR`). `--screenshot <png> [--view convert|cut|tracks|split|join] [--light]` saves a picture of the window; `--help` lists everything.

`ReelForge.exe --selftest <folder>` runs an end-to-end conversion check across the main profiles (CPU and GPU) with FFmpeg.

`scripts\package.ps1` builds the release EXE, the portable ZIP and the installer into `dist\` (it honours `CARGO_TARGET_DIR`).

```
src/
  main.rs       entry point, window, command line
  app.rs        the Convert UI: file list, preview, picker, customize, edit, options
  app/cut_view.rs     the Cut workspace: player, timeline, parts, export
  app/tracks_view.rs  the Tracks workspace: tracks, split, join
  app/jobs_view.rs    the job list and the "file exists" question
  cut.rs        parts (undo, invert, keyframes) and the lossless / smart / exact cut commands
  mux.rs        track editing, demux, split and join commands
  media.rs      ffprobe details, keyframe index, containers, languages, chapters
  ops.rs        the job queue: runs FFmpeg steps in a hidden folder, never overwrites
  player.rs     frames, playback with sound (waveOut), thumbnails and the sound wave
  demo.rs       sample files for --demo
  memory.rs     the marked parts remembered for each file
  engine.rs     probing (ffprobe), FFmpeg command building, job queue and progress
  gpu.rs        graphics-card detection and hardware-encoder verification
  profiles.rs   the profile library, generated in code
  settings.rs   JSON settings in %APPDATA%\ReelForge (or REELFORGE_DATA_DIR)
  real_media.rs tests with numbered pictures and beeps
  bidi.rs       Kurdish / Arabic / Hebrew text drawn by Windows (GDI), cached as textures
  text.rs       fallback fonts for scripts the built-in font lacks
  selftest.rs   end-to-end conversion test
```

## ⚠️ Known limits

- Windows only. FFmpeg is needed and is not bundled.
- While you are typing in a text box (output folder, watermark text), Kurdish and Arabic letters appear unjoined; they are shown correctly as soon as you leave the box. Window title bars show such names inside the window instead.
- Protected (encrypted) DVDs and Blu-rays cannot be read.
- Lossless cuts start on the keyframe at or before the mark (the Cut view shows where). In videos with B-frames a copied part can end a picture or two from the mark. Smart cut works for H.264 and HEVC only, not for videos with open GOPs (common on discs and in broadcasts), and is marked beta: the re-encoded frames are checked in tests with FFmpeg, not on every player.
- Joining lossless parts of a video with open GOPs can show a few damaged pictures where the parts meet; ReelForge warns about it. Re-encode, or save one file per part, for a clean result.
- When a lossless part ends, its sound may stop a few hundredths of a second before its picture.
- The player plays sound through the Windows sound output; playing backwards (`J`) shows pictures only.
- The expected size is an estimate. Lossless formats and GIF cannot be estimated.
- The right-click menu, double-click and the *Cancel shutdown* button were not clicked through by hand for this release, and *Shut down when done* has never been run to an actual shutdown. `Ctrl+O` is not part of the automated key tests (it opens a system dialog).

## 📝 Changelog

See [CHANGELOG.md](CHANGELOG.md) for what was added, changed and fixed in each version.

## 👨‍💻 Developer

<table>
<tr>
<td align="center" width="140">
  <a href="https://zheer.dev">
    <img src="docs/assets/zheer-logo.png" alt="Zheer Khalid logo" width="110" />
  </a>
</td>
<td>

**Designed and developed by [Zheer Khalid](https://zheer.dev)**

🌐 Website: **[zheer.dev](https://zheer.dev)**  
🐙 GitHub: **[@zheerkhalid](https://github.com/zheerkhalid)**  
🧩 Also by Zheer: **[SnapForge](https://github.com/zheerkhalid/snapforge)**, a fast screen capture and recording tool

If ReelForge saves you time, a ⭐ on the repo is appreciated.

</td>
</tr>
</table>

## 📄 License

MIT © 2026 [Zheer Khalid](https://zheer.dev). See [`LICENSE`](LICENSE).

FFmpeg is a separate project under its own (LGPL/GPL) license and is not distributed with ReelForge.

<div align="center">
<sub>Built with 🦀 Rust and ❤️ by <a href="https://zheer.dev">zheer.dev</a></sub>
</div>
