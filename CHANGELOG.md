# Changelog

All notable changes to ReelForge are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the version numbers follow [Semantic Versioning](https://semver.org/).

## [2.1.0] - 2026-12-23

### Added
- **Cut remembers the marked parts of each file.** Open the file again, even after closing ReelForge, and they are back. The list stays on this PC; it can be switched off in *Options → General*.
- **Cut works on sound files too**: MP3, M4A, FLAC, WAV, Opus and others are cut in their own file type instead of being put into an MKV.
- Closing the window while files are being written asks first, and unfinished files are cleaned up.
- Chapters saved as XML by MKV tools can be loaded in Tracks.

### Fixed
- **Convert, data loss**: with *Overwrite* on, a stopped or failed conversion destroyed the older file. The new file now takes its place only when it is complete. A split conversion also overwrote older parts without asking.
- **Lossless cuts**: in videos with B-frames (most H.264 and HEVC files) the last pictures of a part could be missing or wrong. A part now ends where a clean end is possible, at most a picture or two from the mark.
- **Smart cut** failed, or gave wrong pictures, for short parts and starts close to a keyframe; sound and picture could be out of step. It is now refused for videos where it cannot work (open GOP) instead of giving damaged pictures.
- **.ts, .mpg and .flv files**: still pictures, cuts, splits and trimmed conversions could be off by up to a whole keyframe distance.
- **Join**: the files are now placed exactly behind each other; folder names with `#` or `%` work; HEVC files made with different settings no longer turn into garbage after the first one; files whose tracks are in another order, turned another way or made with other sound settings are named instead of joined badly.
- **Join by converting without re-encoding** ignored the trims of the files.
- **Split by size** could make parts larger than the limit.
- Tracks that begin late (common in recordings) moved to the start when the container was changed or the track was saved or added elsewhere.
- Videos filmed upright with a phone were shown and cut lying on their side in Cut, and sized wrongly in Convert.
- Sound went silent or the picture stopped in the player when the sound track was shorter than the video.
- *Play the parts* went wrong when the parts were reordered or overlapped.
- Changing an MP4 to MKV in Convert failed when it had subtitles or a camera's time code track.
- Burnt-in subtitles failed for files with an apostrophe in the name; a watermark with `%` could fail to appear.
- Saving all attachments kept only one of two with the same name; big-endian and Blu-ray PCM sound could not be saved.
- Undo after renaming a part went back one letter at a time; `Ctrl+Shift+Z` did not redo.
- A damaged settings file was silently replaced by an empty one, losing your own profiles. It is now kept as `settings.json.damaged`.
- In the light look, the chosen button was dark blue on blue and hard to read.
- Opening another file in Tracks while one was still being read could mix up the two.

## [2.0.0] - 2026-12-21

### Added
- **Cut workspace**: open a video, mark many parts and export them without re-encoding.
  - Frame-accurate player with sound: `Space`, `J` `K` `L`, frame steps (`←` `→`), keyframe steps (`Shift+←` `→`), one-second steps (`Ctrl+←` `→`).
  - Zoomable timeline with picture thumbnails, the sound wave, keyframe ticks and coloured parts; drag a part's edge to change it (`Shift` snaps to keyframes).
  - Parts: mark with `I` / `O`, split with `S`, name, reorder, untick, remove, undo / redo, sort, snap starts to keyframes, and *Cut marked parts out* (keep the rest).
  - Preview a part, or play only the parts (`P`).
  - Export as one joined file (with chapters named after the parts) or one file per part, in MKV, MP4, MOV or WebM, with a choice of tracks.
  - **Lossless** cutting shows where each part really starts (the keyframe before the mark); **Smart cut** (beta) re-encodes only the frames up to the next keyframe for an exact start; **Re-encode exactly** uses the selected Convert profile and the graphics card.
  - *Convert the parts…* sends the parts to Convert as trimmed files.
- **Tracks workspace**:
  - Every track with codec, details, language, title, default and forced; keep, remove, reorder and edit them.
  - Add sound and subtitle tracks from other files (with a delay), chapters from a file, and attachments (fonts, covers).
  - Save any track, or every track, as its own file.
  - Change the container (MKV, MP4, MOV, WebM), with a warning for each track that does not fit.
  - **Split** by size, length, number of parts, chapters or typed times, on keyframes, with a preview of the parts.
  - **Join** files end to end without re-encoding, after checking their tracks match; otherwise join them by converting.
- **Job list** for Cut and Tracks jobs with progress, stop, log, show and play. Jobs never overwrite: when a file exists, ReelForge asks to save with a new name, replace it, or cancel.
- `--demo`, `--view`, `--light`, `--help` and `--version` on the command line.

### Changed
- The window has three workspaces: **Convert** (unchanged), **Cut** and **Tracks**.

## [1.1.1] - 2026-12-19

### Changed
- Updated dependencies: security fixes (egui/eframe 0.32, serde_json, url, quick-xml; yanked crates replaced). No change in how ReelForge works.

## [1.1.0] - 2026-11-24

### Added
- **Drop a subtitle file on the window** (`.srt`, `.ass`, `.ssa`, `.vtt`) and it is burned into the video with the same name, or into the selected video. Subtitle files can also be picked together with the videos in *Add files*.
- **Size saved in the finish line**: "Finished: 3 converted in 01:20 · 1.2 GB → 410 MB (66% smaller)".
- **Time left** for the whole conversion next to the progress bar, and the **progress in the window title**, so it shows on the taskbar while ReelForge is in the background.
- **Right-click a file** for a menu: Edit, Play the original, Show the original in its folder, Show the converted file, Conversion log, Remove from the list. **Double-click** a file to edit it.
- **Keyboard shortcuts**: `Ctrl+O` add files, `↑` `↓` select, `Enter` edit, `Delete` remove, `Ctrl+A` tick all, `Esc` close the open window.
- **Clear done** button: takes the converted files off the list and keeps the rest.
- **Cancel shutdown** button after a conversion that ends with *Shut down when done*.
- **Type a time** in the trim boxes: `1:30`, `0:01:30.5` or `90`. Times that are not whole seconds now show their tenths.
- The file list shows which files have subtitles switched on.

### Changed
- **Kurdish and Arabic text is now drawn by Windows itself**, the way File Explorer draws it. File names, track titles, subtitle names, folders, messages and the conversion log are joined and ordered correctly, including the Kurdish letters ڕ ڵ ە ێ, which used to stand apart.
- **Convert carries on where it stopped.** After a stop or a failed file, pressing Convert again only does the files that are not done yet. When every ticked file is already done, it converts them all again as before.
- Files are read four at a time when you add them, so adding a folder with hundreds of files no longer starts hundreds of background programs at once.
- Long file names are cut with "…" instead of running into the status on the right.
- The overall progress bar counts only the files of the conversion that is running, weighed by their length after trimming.
- *Clear* is greyed out while converting instead of silently doing nothing.
- The About window shows the real version number and lists the shortcuts.
- `scripts\package.ps1` builds into `CARGO_TARGET_DIR` when it is set.

### Fixed
- **Two files with the same name** (from different folders) converted at the same time were written to the same output file. Each now gets its own name.
- **The original could be overwritten** when "Next to the original" and "Overwrite" were both on and the name differed only in upper/lower case (for example `CLIP.MP4` → `clip.mp4`). The original is never written over now.
- **Stop no longer shuts the computer down.** With *Shut down when done* ticked, pressing Stop after at least one file had finished still turned the computer off, and still opened the output folder.
- **No more broken half-files.** A stopped or failed conversion left an unplayable partial file behind. It is now removed (a file that was there before the conversion is never deleted).
- With "Next to the original", the folder opened at the end is the one the files really went to, a merged file is saved next to the first original, and the unused output folder is no longer created.
- The finish line counted files converted in earlier runs as well.

## [1.0.1] - 2026-11-15

### Added
- Installer (`ReelForge-Setup.exe`) and portable ZIP.

### Changed
- The HEVC (H.265) choices in *Recommended* are labelled clearly: smaller file at the same quality, or very small file.

## [1.0.0] - 2026-11-15

### Added
- First release: video and audio converter with 409 ready-made profiles in 20 categories.
- Graphics-card acceleration (NVIDIA NVENC, AMD AMF, Intel Quick Sync), each encoder tested before it is offered, with automatic fallback to the processor.
- Trim, crop, rotate, colour adjustments, text watermark, volume and loudness normalising.
- Subtitles burned in from tracks inside the file or from subtitle files.
- Merge, split, remux, snapshots, parallel conversions, expected output size, custom profiles.

[1.1.0]: https://github.com/zheerkhalid/reelforge/releases/tag/v1.1.0
[1.0.1]: https://github.com/zheerkhalid/reelforge/releases/tag/v1.0.1
[1.0.0]: https://github.com/zheerkhalid/reelforge/releases/tag/v1.0.0
