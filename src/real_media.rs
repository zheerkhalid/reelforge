//! Tests with media made on the spot. Every picture of the test films carries
//! its own number (ten black or white columns) and the sound beeps once a
//! second, so a test can say which pictures a file really holds and whether
//! picture and sound still belong together.

use crate::cut::{self, test_dir, CutMode, ExportOptions, Joining, Segment, Source};
use crate::engine::{self, ffmpeg_path, hidden_command};
use crate::media::{self, Container, Details, Kind, PacketIndex};
use crate::mux::{self, Chapters, Input, MuxJob, SplitBy};
use crate::ops::{run_now, Op, OpState, OpStatus};
use std::path::{Path, PathBuf};

fn ff(args: &[&str]) {
    let o = hidden_command(ffmpeg_path().unwrap()).args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]).args(args).output().unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

fn s(p: &Path) -> String {
    p.to_string_lossy().to_string()
}

const NUMBERED: &str = "format=yuv420p,geq=lum='if(mod(floor(N/pow(2,floor(X/32))),2),220,30)':cb=128:cr=128";
const BEEPS: &str = "aevalsrc='if(lt(mod(t,1),0.06),0.8*sin(2*PI*1000*t),0)':s=48000";

/// A numbered film with beeps. `extra` are encoder options for the output.
fn film(name: &str, rate: &str, secs: f64, extra: &[&str]) -> Option<PathBuf> {
    static MAKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ffmpeg_path()?;
    let _one_at_a_time = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    let dir = test_dir("real");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(name);
    if !out.is_file() {
        let tmp = dir.join(format!("making-{}", name));
        let v = format!("color=s=320x240:r={rate}:d={secs},{NUMBERED}");
        let a = format!("{BEEPS}:d={secs}");
        let mut args = vec!["-f", "lavfi", "-i", &v, "-f", "lavfi", "-i", &a];
        args.extend(extra);
        let t = s(&tmp);
        args.push(&t);
        ff(&args);
        std::fs::rename(&tmp, &out).unwrap();
    }
    Some(out)
}

const X264: [&str; 14] = ["-c:v", "libx264", "-preset", "veryfast", "-crf", "14", "-x264-params", "keyint=25:min-keyint=25:scenecut=0", "-bf", "2", "-pix_fmt", "yuv420p", "-c:a", "aac"];

/// The numbers of the pictures in display order, with their times.
pub fn pictures(p: &Path) -> Vec<(f64, u32)> {
    let o = hidden_command(ffmpeg_path().unwrap())
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(p)
        .args(["-map", "0:v:0", "-fps_mode", "passthrough", "-vf", "scale=320:240,format=gray,scale=10:1:flags=area", "-f", "rawvideo", "-"])
        .output()
        .unwrap();
    let d = media::inspect(p);
    let o2 = hidden_command(engine::ffprobe_path().unwrap()).args(["-v", "error", "-select_streams", "v:0", "-show_entries", "frame=pts_time", "-of", "csv=p=0"]).arg(p).output().unwrap();
    let times: Vec<f64> = String::from_utf8_lossy(&o2.stdout).lines().filter_map(|l| l.trim().trim_end_matches(',').parse::<f64>().ok()).map(|t| t - d.start).collect();
    let nums: Vec<u32> = o.stdout.as_chunks::<10>().0.iter().map(|c| c.iter().enumerate().map(|(i, v)| if *v > 125 { 1 << i } else { 0 }).sum()).collect();
    assert_eq!(nums.len(), times.len(), "{}", p.display());
    times.into_iter().zip(nums).collect()
}

/// When the beeps start.
pub fn beeps(p: &Path) -> Vec<f64> {
    let start = media::inspect(p).start;
    let o = hidden_command(ffmpeg_path().unwrap())
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-copyts", "-i"])
        .arg(p)
        .args(["-map", "0:a:0", "-af", &format!("asetpts=PTS-({start:.4}/TB),aresample=8000:async=1:first_pts=0"), "-ac", "1", "-f", "s16le", "-"])
        .output()
        .unwrap();
    let mut out = Vec::new();
    let mut quiet = 8000;
    for (i, b) in o.stdout.as_chunks::<2>().0.iter().enumerate() {
        if (i16::from_le_bytes([b[0], b[1]]) as i32).abs() > 6000 {
            if quiet > 1600 {
                out.push(i as f64 / 8000.0);
            }
            quiet = 0;
        } else {
            quiet += 1;
        }
    }
    out
}

/// The joined pictures are the wanted ones. With open GOPs (`open`) the
/// decoder shows up to four wrong or missing pictures where parts meet: the
/// app says so before the export.
fn assert_joined(got: &[u32], want: &[u32], open: bool, joints: usize, what: &str) {
    if !open {
        assert_eq!(got, want, "{what}");
        return;
    }
    assert!(got.len().abs_diff(want.len()) <= 2 * joints, "{what}: {} of {} pictures", got.len(), want.len());
    let right = want.iter().filter(|w| got.contains(w)).count();
    assert!(right + 4 * joints >= want.len(), "{what}: {right} of {} pictures are right: {got:?}", want.len());
}

/// Every beep sounds while a picture whose number is a whole second is shown.
fn assert_in_step(p: &Path, fps: f64, slack: f64) {
    let pics = pictures(p);
    let beeps = beeps(p);
    let mut checked = 0;
    for (i, (t, n)) in pics.iter().enumerate() {
        let sec = (*n as f64 / fps).round();
        // Not right at a cut: there the beep itself may be cut.
        let whole = i > 2 && pics[i - 3].1 + 3 == *n;
        if ((sec * fps).ceil() as u32) == *n && whole {
            let near = beeps.iter().map(|b| b - t).min_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(99.0);
            assert!(near.abs() < slack, "{}: picture {n} at {t:.3} has its beep {near:.3} s away; beeps {beeps:?}", p.display());
            checked += 1;
        }
    }
    assert!(checked > 0, "{}: no whole second in it", p.display());
}

fn load(p: &Path) -> (Details, PacketIndex) {
    let d = media::inspect(p);
    assert!(d.ok, "{}: {}", p.display(), d.error);
    let idx = media::scan_packets(p, d.video().map(|v| v.index), d.start);
    (d, idx)
}

fn fresh(name: &str) -> PathBuf {
    let d = test_dir("real-out").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn done(op: &Op) -> OpState {
    let st = run_now(op);
    assert_eq!(st.status, OpStatus::Done, "{:?}\n{}", st.error, st.log.join("\n"));
    st
}

fn export(src: &Path, segs: &[Segment], mode: CutMode, joining: Joining, out: &Path, c: Option<Container>) -> OpState {
    let (d, idx) = load(src);
    let o = ExportOptions {
        mode,
        joining,
        container: c,
        sound_ext: cut::sound_type(&d, src),
        streams: d.streams.iter().filter(|s| s.kind != Kind::Data && !s.cover).map(|s| s.index).collect(),
        out_dir: out.to_path_buf(),
        stem: "film".into(),
        replace: true,
        chapters: true,
    };
    let plan = cut::plan_export(&Source { path: src, details: &d, index: &idx }, segs, &o, None).unwrap();
    done(&plan.ops[0])
}

/// Where a part really starts and ends without re-encoding: starts on its
/// keyframe, ends at most two pictures (B-frames) from the mark.
fn real_part(sg: &Segment, d: &Details, idx: &PacketIndex, fps: f64) -> (f64, f64) {
    let from = cut::real_start(&idx.keyframes, sg.start);
    let to = if sg.end >= d.duration - 0.001 { d.duration + 1.0 } else { cut::real_end(&idx.ends, from, sg.end) };
    assert!(to > d.duration || (to - sg.end).abs() < 2.5 / fps, "{} ends at {to}", sg.name);
    (from, to)
}

fn numbers(p: &Path) -> Vec<u32> {
    pictures(p).into_iter().map(|x| x.1).collect()
}

fn sources() -> Vec<(PathBuf, f64)> {
    let mut v = Vec::new();
    for ext in ["mkv", "mp4", "mov", "ts"] {
        v.extend(film(&format!("bf2.{ext}"), "25", 12.0, &X264).map(|p| (p, 25.0)));
    }
    let open = ["-c:v", "libx264", "-preset", "veryfast", "-crf", "14", "-x264-params", "keyint=30:open-gop=1:bframes=3:b-pyramid=normal:scenecut=0:b-adapt=0", "-c:a", "aac"];
    v.extend(film("open-gop.mp4", "30000/1001", 12.0, &open).map(|p| (p, 30000.0 / 1001.0)));
    v.extend(film("open-gop.mkv", "30000/1001", 12.0, &open).map(|p| (p, 30000.0 / 1001.0)));
    let hevc = ["-c:v", "libx265", "-preset", "ultrafast", "-crf", "14", "-x265-params", "keyint=25:min-keyint=25:bframes=3:open-gop=0:log-level=error", "-c:a", "aac"];
    v.extend(film("hevc.mp4", "25", 12.0, &hevc).map(|p| (p, 25.0)));
    let vp9 = ["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-b:v", "2M", "-g", "25", "-c:a", "libopus"];
    v.extend(film("vp9.webm", "25", 12.0, &vp9).map(|p| (p, 25.0)));
    v
}

#[test]
fn lossless_parts_hold_exactly_the_marked_pictures() {
    for (src, fps) in sources() {
        let name = src.file_name().unwrap().to_string_lossy().to_string();
        let out = fresh(&format!("lossless-{name}"));
        let (d, idx) = load(&src);
        let all = pictures(&src);
        assert!((d.duration - 12.0).abs() < 0.2);
        assert_eq!(idx.open_gop, name.starts_with("open"), "{name}");
        let segs = [Segment::new(2.4, 5.0, "a"), Segment::new(6.52, 9.04, "b"), Segment::new(10.2, d.duration, "c")];
        let st = export(&src, &segs, CutMode::Keyframe, Joining::PerPart, &out, None);
        for (p, sg) in st.outputs.iter().zip(&segs) {
            let (from, to) = real_part(sg, &d, &idx, fps);
            let want: Vec<u32> = all.iter().filter(|(t, _)| *t >= from - 0.002 && *t < to - 0.002).map(|x| x.1).collect();
            let got = numbers(p);
            assert_eq!((got.first(), got.last()), (want.first(), want.last()), "{name} part {}", sg.name);
            assert_eq!(got, want, "{name} part {}", sg.name);
            assert_in_step(p, fps, 0.03);
        }
        let st = export(&src, &segs, CutMode::Keyframe, Joining::OneFile, &out, None);
        let want: Vec<u32> = segs
            .iter()
            .flat_map(|sg| {
                let (from, to) = real_part(sg, &d, &idx, fps);
                all.iter().filter(move |(t, _)| *t >= from - 0.002 && *t < to - 0.002).map(|x| x.1)
            })
            .collect();
        assert_joined(&numbers(&st.outputs[0]), &want, name.starts_with("open"), 2, &name);
        assert_in_step(&st.outputs[0], fps, if name.starts_with("open") { 0.1 } else { 0.03 });
    }
}

#[test]
fn smart_parts_hold_exactly_the_marked_pictures() {
    for (src, fps) in sources() {
        let name = src.file_name().unwrap().to_string_lossy().to_string();
        let (d, idx) = load(&src);
        if !cut::smart_cut_possible(&d, &idx) {
            continue;
        }
        let out = fresh(&format!("smart-{name}"));
        let all = pictures(&src);
        let at = |t: f64| media::frame_at(&all.iter().map(|x| x.0).collect::<Vec<_>>(), t).unwrap();
        let segs = [Segment::new(at(2.44), at(5.0), "a"), Segment::new(at(6.52), at(9.12), "b"), Segment::new(idx.keyframes[4], at(6.2), "on a keyframe"), Segment::new(at(10.24), d.duration, "c")];
        for joining in [Joining::PerPart, Joining::OneFile] {
            let st = export(&src, &segs, CutMode::Smart, joining, &out, None);
            let want: Vec<Vec<u32>> = segs
                .iter()
                .map(|sg| {
                    let (_, to) = real_part(sg, &d, &idx, fps);
                    all.iter().filter(|(t, _)| *t >= sg.start - 0.002 && *t < to - 0.002).map(|x| x.1).collect()
                })
                .collect();
            if joining == Joining::PerPart {
                for (p, w) in st.outputs.iter().zip(&want) {
                    assert_eq!(&numbers(p), w, "{name}");
                    assert_in_step(p, fps, 0.03);
                }
            } else {
                assert_joined(&numbers(&st.outputs[0]), &want.concat(), name.starts_with("open"), 6, &name);
                assert_in_step(&st.outputs[0], fps, 0.03);
            }
        }
    }
}

#[test]
fn very_short_parts_can_be_exported() {
    let Some(src) = film("bf2.mkv", "25", 12.0, &X264) else { return };
    let out = fresh("short");
    for mode in [CutMode::Keyframe, CutMode::Smart] {
        for (a, b) in [(2.0, 2.2), (2.0, 2.08), (3.8, 4.08), (3.8, 4.2), (5.4, 5.48), (11.8, 12.0)] {
            let st = export(&src, &[Segment::new(a, b, "x")], mode, Joining::OneFile, &out, None);
            let got = numbers(&st.outputs[0]);
            let first = if mode == CutMode::Keyframe { a.floor() * 25.0 } else { a * 25.0 };
            assert_eq!(got[0], first.round() as u32, "{mode:?} {a} to {b}: {got:?}");
            assert!(got.windows(2).all(|w| w[1] == w[0] + 1), "{mode:?} {a} to {b}: {got:?}");
            let past = *got.last().unwrap() as i64 + 1 - (b * 25.0_f64).round() as i64;
            assert!(past.abs() <= 2, "{mode:?} {a} to {b}: {got:?}");
        }
    }
}

#[test]
fn the_still_picture_is_the_one_at_the_playhead() {
    for (src, _) in sources() {
        let all = pictures(&src);
        let (d, idx) = load(&src);
        for k in [0usize, 1, 60, 130, all.len() - 1] {
            let img = crate::player::exact_frame(&src, crate::player::Opening::at(&d.format, d.start, &idx.keyframes, all[k].0), 320, 240).unwrap_or_else(|| panic!("{} picture {k}", src.display()));
            let n: u32 = (0..10).map(|i| if img.pixels[120 * 320 + 16 + 32 * i].r() > 125 { 1 << i } else { 0 }).sum();
            assert_eq!(n, all[k].1, "{} at {:.3}", src.display(), all[k].0);
        }
    }
}

#[test]
fn a_file_splits_and_joins_back_to_the_same_pictures() {
    for (src, fps) in sources() {
        let name = src.file_name().unwrap().to_string_lossy().to_string();
        let out = fresh(&format!("split-{name}"));
        let (d, idx) = load(&src);
        let all = numbers(&src);
        let c = Container::from_path(&src).unwrap_or(Container::Mkv);
        // The pictures just before an open-GOP keyframe need the part before to be
        // decoded, so there only the joined file can be compared.
        let open = name.starts_with("open");
        // Straight at keyframes: every part must start on the asked one.
        let times = [idx.keyframes[3], idx.keyframes[5], idx.keyframes[8]];
        let (op, _) = mux::plan_split(&src, &d, &times, &idx.keyframes, c, &out, true).unwrap();
        let st = done(&op);
        assert_eq!(st.outputs.len(), 4, "{name}");
        let pics = pictures(&src);
        for (p, t) in st.outputs[1..].iter().zip(times) {
            let want = pics.iter().find(|x| (x.0 - t).abs() < 0.002).unwrap().1;
            if open {
                continue;
            }
            assert_eq!(numbers(p)[0], want, "{name}");
        }
        if !open {
            let back: Vec<u32> = st.outputs.iter().flat_map(|p| numbers(p)).collect();
            assert_eq!(back, all, "{name}: nothing lost or doubled");
        }
        let files: Vec<(PathBuf, Details)> = st.outputs.iter().map(|p| (p.clone(), media::inspect_for_join(p))).collect();
        assert!(mux::join_problems(&files).is_empty(), "{:?}", mux::join_problems(&files));
        let joined = out.join(format!("again.{}", c.ext()));
        let (op, _) = mux::plan_join(&files, c, &joined, true).unwrap();
        done(&op);
        assert_joined(&numbers(&joined), &all, open, 3, &name);
        assert_in_step(&joined, fps, if open { 0.1 } else { 0.03 });
    }
}

#[test]
fn parts_never_pass_the_size_limit() {
    let big = ["-c:v", "libx264", "-preset", "ultrafast", "-b:v", "6M", "-x264-params", "keyint=12:scenecut=0", "-c:a", "aac", "-vf", "noise=alls=60:allf=t"];
    for ext in ["mkv", "mp4", "ts"] {
        let Some(src) = film(&format!("big.{ext}"), "30000/1001", 12.0, &big) else { return };
        let name = format!("big.{ext}");
        let out = fresh(&format!("size-{name}"));
        let (d, idx) = load(&src);
        let limit = 1_500_000;
        let times = mux::split_times(&SplitBy::Size(limit), &d, &idx);
        let c = Container::from_path(&src).unwrap_or(Container::Mkv);
        let (op, _) = mux::plan_split(&src, &d, &times, &idx.keyframes, c, &out, true).unwrap();
        let st = done(&op);
        assert_eq!(st.outputs.len(), mux::land_on_keyframes(&times, &idx.keyframes).len() + 1);
        for p in st.outputs {
            let len = std::fs::metadata(&p).unwrap().len();
            assert!(len <= limit, "{name}: {len} bytes, limit {limit}");
        }
    }
}

#[test]
fn every_container_change_keeps_picture_and_sound_together() {
    for (src, fps) in sources() {
        let name = src.file_name().unwrap().to_string_lossy().to_string();
        let out = fresh(&format!("mux-{name}"));
        let (d, _) = load(&src);
        let all = numbers(&src);
        for c in media::CONTAINERS {
            let output = out.join(format!("new.{}", c.ext()));
            let job = MuxJob {
                inputs: vec![Input { path: src.clone(), details: d.clone(), delay: 0.0 }],
                tracks: mux::tracks_of(0, &d),
                attach: vec![],
                chapters: Chapters::Keep,
                container: c,
                output: output.clone(),
            };
            if !mux::check(&job).0.is_empty() {
                continue;
            }
            done(&mux::plan_mux(&job, true).unwrap());
            assert_eq!(numbers(&output), all, "{name} to {c:?}");
            assert_in_step(&output, fps, 0.03);
        }
        // Take it apart and put it together again.
        let ids: Vec<usize> = d.streams.iter().map(|s| s.index).collect();
        let st = done(&mux::plan_extract(&src, &d, &ids, false, &out, true).unwrap());
        let inputs: Vec<Input> = st.outputs.iter().map(|p| Input { path: p.clone(), details: media::inspect(p), delay: 0.0 }).collect();
        let tracks = inputs.iter().enumerate().flat_map(|(i, x)| mux::tracks_of(i, &x.details)).collect();
        let output = out.join("together.mkv");
        let job = MuxJob { inputs, tracks, attach: vec![], chapters: Chapters::Keep, container: Container::Mkv, output: output.clone() };
        done(&mux::plan_mux(&job, true).unwrap());
        assert_eq!(numbers(&output), all, "{name} taken apart and put together");
        assert_in_step(&output, fps, 0.03);
    }
}

#[test]
fn a_turned_phone_video_stays_turned() {
    let Some(flat) = film("bf2.mp4", "25", 12.0, &X264) else { return };
    let src = test_dir("real").join("turned.mp4");
    ff(&["-display_rotation", "90", "-i", &s(&flat), "-c", "copy", &s(&src)]);
    let turn = |p: &Path| {
        let o =
            hidden_command(engine::ffprobe_path().unwrap()).args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream_side_data=rotation", "-of", "csv=p=0"]).arg(p).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim().trim_matches(',').to_string()
    };
    assert_eq!(turn(&src), "90");
    let out = fresh("turned");
    for mode in [CutMode::Keyframe, CutMode::Smart] {
        for joining in [Joining::PerPart, Joining::OneFile] {
            for c in [Container::Mp4, Container::Mkv] {
                let st = export(&src, &[Segment::new(2.4, 5.0, "a"), Segment::new(7.4, 9.0, "b")], mode, joining, &out, Some(c));
                for p in &st.outputs {
                    assert_eq!(turn(p), "90", "{mode:?} {joining:?} {c:?}");
                    let d = media::inspect(p);
                    let v = d.video().unwrap();
                    assert_eq!((v.width, v.height), (320, 240));
                    assert!(cut::tests::decodes_cleanly(p));
                }
            }
        }
    }
}

#[test]
fn awkward_names_work_everywhere() {
    let Some(plain) = film("bf2.mkv", "25", 12.0, &X264) else { return };
    let dir = fresh("100% کوردی 'n [x], (y); #1");
    let src = dir.join("it's 100%d ڤیدیۆ [a], b;c #2.mkv");
    std::fs::copy(&plain, &src).unwrap();
    let all = numbers(&plain);
    let (d, idx) = load(&src);
    let st = export(&src, &[Segment::new(2.0, 4.0, "100% بەش 'a'"), Segment::new(6.0, 7.0, "b")], CutMode::Keyframe, Joining::PerPart, &dir, None);
    assert_eq!(numbers(&st.outputs[0]), all[50..100]);
    export(&src, &[Segment::new(2.2, 4.0, "a"), Segment::new(6.0, 7.0, "b")], CutMode::Smart, Joining::OneFile, &dir, None);
    let (op, _) = mux::plan_split(&src, &d, &[idx.keyframes[4]], &idx.keyframes, Container::Mkv, &dir, true).unwrap();
    let st = done(&op);
    assert_eq!(st.outputs.len(), 2, "{:?}", st.outputs);
    let files: Vec<(PathBuf, Details)> = st.outputs.iter().map(|p| (p.clone(), media::inspect_for_join(p))).collect();
    let (op, _) = mux::plan_join(&files, Container::Mkv, &dir.join("joined 100%.mkv"), true).unwrap();
    assert_eq!(numbers(&done(&op).outputs[0]), all);
}

#[test]
fn sound_that_begins_late_stays_where_it_is() {
    let Some(plain) = film("bf2.mkv", "25", 12.0, &X264) else { return };
    let out = fresh("late");
    for (ext, sound) in [("mkv", "aac"), ("mp4", "aac"), ("ts", "aac"), ("mkv", "ac3")] {
        // The film's sound without its first 1.5 seconds, in its right place.
        let src = out.join(format!("late-{sound}.{ext}"));
        ff(&["-i", &s(&plain), "-ss", "1.5", "-itsoffset", "1.5", "-i", &s(&plain), "-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", sound, &s(&src)]);
        assert_in_step(&src, 25.0, 0.03);
        let (d, _) = load(&src);
        // Taken apart and put together again.
        let st = done(&mux::plan_extract(&src, &d, &[0, 1], false, &out, true).unwrap());
        if sound == "ac3" {
            assert!(st.outputs[1].to_string_lossy().contains("(starts 1."), "{:?}", st.outputs[1]);
        } else {
            let inputs: Vec<Input> = st.outputs.iter().map(|p| Input { path: p.clone(), details: media::inspect(p), delay: 0.0 }).collect();
            let tracks = inputs.iter().enumerate().flat_map(|(i, x)| mux::tracks_of(i, &x.details)).collect();
            let output = out.join("together.mkv");
            let job = MuxJob { inputs, tracks, attach: vec![], chapters: Chapters::Keep, container: Container::Mkv, output: output.clone() };
            done(&mux::plan_mux(&job, true).unwrap());
            assert_in_step(&output, 25.0, 0.03);
        }
        // Cut where there is no sound yet.
        for mode in [CutMode::Keyframe, CutMode::Smart] {
            let st = export(&src, &[Segment::new(0.44, 4.2, "a")], mode, Joining::OneFile, &out, Some(Container::Mkv));
            assert_in_step(&st.outputs[0], 25.0, 0.03);
        }
    }
}

#[test]
fn sound_files_are_cut_in_their_own_type() {
    if ffmpeg_path().is_none() {
        return;
    }
    let out = fresh("sound");
    for (ext, enc) in [("mp3", "libmp3lame"), ("m4a", "aac"), ("flac", "flac"), ("wav", "pcm_s16le"), ("ogg", "libvorbis"), ("opus", "libopus"), ("ac3", "ac3")] {
        let src = out.join(format!("song.{ext}"));
        ff(&["-f", "lavfi", "-i", &format!("{BEEPS}:d=12"), "-metadata", "title=Song", "-c:a", enc, &s(&src)]);
        let first = beeps(&src)[0];
        for joining in [Joining::PerPart, Joining::OneFile] {
            let st = export(&src, &[Segment::new(1.5, 4.5, "a"), Segment::new(8.5, 10.5, "b")], CutMode::Keyframe, joining, &out, None);
            let lens: &[f64] = if joining == Joining::OneFile { &[5.0] } else { &[3.0, 2.0] };
            assert_eq!(st.outputs.len(), lens.len());
            for (p, want) in st.outputs.iter().zip(lens) {
                assert_eq!(p.extension().unwrap(), ext);
                let d = media::inspect(p);
                assert!((d.duration - want).abs() < 0.12, "{}: {} s, wanted {want}", p.display(), d.duration);
                let b = beeps(p);
                assert_eq!(b.len(), *want as usize, "{}: {b:?}", p.display());
                for (i, t) in b.iter().enumerate() {
                    assert!((t - first - 0.5 - i as f64).abs() < 0.12, "{}: beeps {b:?}, first of the song {first}", p.display());
                }
            }
        }
    }
}

#[test]
fn hevc_files_with_different_settings_join_cleanly() {
    let mk = |name: &str, x265: &str| film(name, "25", 4.0, &["-c:v", "libx265", "-x265-params", x265, "-c:a", "aac"]);
    let (Some(a), Some(b)) = (mk("set-a.mp4", "log-level=0:keyint=25:open-gop=0"), mk("set-b.mp4", "log-level=0:keyint=50:open-gop=0:ref=1:no-sao=1:ctu=16:bframes=0")) else { return };
    let out = fresh("hevc-settings");
    let files: Vec<(PathBuf, Details)> = [&a, &b].iter().map(|p| (p.to_path_buf(), media::inspect_for_join(p))).collect();
    assert_ne!(files[0].1.video().unwrap().setup, files[1].1.video().unwrap().setup);
    assert!(mux::join_problems(&files).is_empty(), "{:?}", mux::join_problems(&files));
    let want: Vec<u32> = [&a, &b].iter().flat_map(|p| numbers(p)).collect();
    for c in [Container::Mp4, Container::Mkv] {
        let joined = out.join(format!("joined.{}", c.ext()));
        done(&mux::plan_join(&files, c, &joined, true).unwrap().0);
        assert_eq!(numbers(&joined), want, "{c:?}");
        assert_eq!(media::inspect(&joined).count(Kind::Audio), 1);
    }
}

#[test]
fn files_that_would_join_badly_are_named() {
    let Some(src) = sources().into_iter().find(|s| s.0.extension().is_some_and(|e| e == "mp4")) else { return };
    let a = media::inspect(&src.0);
    let with = |change: &dyn Fn(&mut Details)| {
        let mut b = a.clone();
        change(&mut b);
        mux::join_problems(&[("a.mp4".into(), a.clone()), ("b.mp4".into(), b)])
    };
    assert!(with(&|_| {}).is_empty());
    assert!(with(&|d| d.streams[0].rotation = 90)[0].contains("turned"));
    assert!(with(&|d| {
        for s in d.streams.iter_mut() {
            s.index += 1;
        }
    })[0]
        .contains("another order"));
    assert!(with(&|d| d.streams.iter_mut().filter(|s| s.kind == Kind::Audio).for_each(|s| s.profile = "HE-AAC".into()))[0].contains("sound"));
}

#[test]
fn converting_a_trimmed_file_starts_on_the_marked_picture() {
    for (src, fps) in sources() {
        let ext = src.extension().unwrap().to_string_lossy().to_string();
        if !["ts", "mp4"].contains(&ext.as_str()) || src.file_stem().unwrap() != "bf2" {
            continue;
        }
        let dir = fresh(&format!("convert-{ext}"));
        let all = pictures(&src);
        let edits = engine::Edits { trim_start: 2.4, trim_end: 4.4, ..Default::default() };
        let one = engine::JobInput { path: src.clone(), info: engine::probe(&src), edits, audio_track: 0, subtitle: engine::SubChoice::None, forced_only: false, sub_size: 0 };
        let profile = crate::profiles::library().into_iter().find(|p| p.name == "MP4 – H.264").unwrap();
        for n in 1..=2usize {
            let out = dir.join(format!("{n}.mp4"));
            let spec = engine::JobSpec { inputs: vec![one.clone(); n], profile: profile.clone(), output: out.clone(), hw_encoder: None, hw_decode: None, threads: 0, split_minutes: 0.0 };
            let job = engine::start_job(spec, eframe::egui::Context::default());
            while !job.state.lock().unwrap().finished {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert!(job.state.lock().unwrap().ok);
            let got = numbers(&out);
            let first = all.iter().find(|x| x.0 >= 2.4 - 0.001).unwrap().1;
            assert!((got[0] as i64 - first as i64).abs() <= 1, "{ext}: starts on {} instead of {first}", got[0]);
            assert!((got.len() as f64 - 2.0 * fps * n as f64).abs() <= 2.0, "{ext}: {} pictures", got.len());
            // Beeps are on whole seconds of the source.
            assert_in_step(&out, fps, 0.05);
        }
    }
}

#[test]
fn attachments_of_one_name_and_big_endian_sound_are_saved() {
    let Some(src) = film("bf2.mp4", "25", 12.0, &X264) else { return };
    let dir = fresh("save");
    for (n, text) in [("1", "first"), ("2", "second")] {
        std::fs::write(dir.join(n), text).unwrap();
    }
    let (mkv, mov) = (dir.join("two.mkv"), dir.join("be.mov"));
    let (one, two) = (s(&dir.join("1")), s(&dir.join("2")));
    ff(&[
        "-i",
        &s(&src),
        "-t",
        "1",
        "-c",
        "copy",
        "-attach",
        &one,
        "-metadata:s:t:0",
        "filename=font.ttf",
        "-metadata:s:t:0",
        "mimetype=font/ttf",
        "-attach",
        &two,
        "-metadata:s:t:1",
        "filename=font.ttf",
        "-metadata:s:t:1",
        "mimetype=font/ttf",
        &s(&mkv),
    ]);
    let d = media::inspect(&mkv);
    let st = done(&mux::plan_extract(&mkv, &d, &[2, 3], false, &dir, true).unwrap());
    let texts: Vec<String> = st.outputs.iter().map(|p| std::fs::read_to_string(p).unwrap()).collect();
    assert_eq!(texts, ["first", "second"]);
    ff(&["-i", &s(&src), "-t", "2", "-vn", "-c:a", "pcm_s24be", &s(&mov)]);
    let st = done(&mux::plan_extract(&mov, &media::inspect(&mov), &[0], false, &dir, true).unwrap());
    let d = media::inspect(&st.outputs[0]);
    assert_eq!(d.streams[0].codec, "pcm_s24le");
    assert!((d.duration - 2.0).abs() < 0.05);
}
