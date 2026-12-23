//! `--demo`: an invented sample clip for the Cut and Tracks workspaces, made
//! with FFmpeg's own test sources in a temporary folder. Nothing of the
//! person's own files is read or shown.

use crate::engine::{ffmpeg_path, hidden_command};
use std::path::{Path, PathBuf};

/// Folder for the demo files (`REELFORGE_DEMO_DIR` overrides it).
pub fn demo_dir() -> PathBuf {
    std::env::var_os("REELFORGE_DEMO_DIR").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("ReelForge-demo"))
}

/// Makes (once) and returns the demo clip, the demo file with many tracks,
/// and the clip in three parts (for joining).
pub fn files() -> Option<(PathBuf, PathBuf, Vec<PathBuf>)> {
    let dir = demo_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let clip = dir.join("Harbour at dusk.mp4");
    let tracks = dir.join("Harbour at dusk – festival cut.mkv");
    if !clip.is_file() {
        make_clip(&clip)?;
    }
    if !tracks.is_file() {
        make_tracks(&dir, &clip, &tracks)?;
    }
    let parts: Vec<PathBuf> = (1..=3).map(|n| dir.join(format!("Harbour at dusk – camera {}.mp4", n))).collect();
    for (i, part) in parts.iter().enumerate() {
        if !part.is_file() {
            let start = format!("{}", i * 16);
            run(&[s("-ss"), start, s("-t"), s("16"), s("-i"), clip.to_string_lossy().to_string(), s("-c"), s("copy"), s("-avoid_negative_ts"), s("make_zero"), part.to_string_lossy().to_string()])?;
        }
    }
    Some((clip, tracks, parts))
}

fn run(args: &[String]) -> Option<()> {
    let ff = ffmpeg_path()?;
    let st = hidden_command(ff).args(["-hide_banner", "-loglevel", "error", "-y"]).args(args).status().ok()?;
    st.success().then_some(())
}

fn s(v: &str) -> String {
    v.to_string()
}

/// 48 s of moving colour scenes with a sound track that rises and falls.
fn make_clip(out: &Path) -> Option<()> {
    let scenes = [("0x16324f", "0xe8a87c", "0xc38d9e", 1), ("0x0b3c5d", "0x328cc1", "0xd9b310", 2), ("0x2d1e2f", "0xff8a3d", "0xe02f7a", 3), ("0x0f3b2e", "0x7ac74f", "0xe8e288", 4)];
    let mut a: Vec<String> = Vec::new();
    for (c0, c1, c2, seed) in scenes {
        a.extend([s("-f"), s("lavfi"), s("-i"), format!("gradients=s=1280x720:r=25:d=12:speed=0.012:n=3:c0={}:c1={}:c2={}:seed={}", c0, c1, c2, seed)]);
    }
    let sound = "0.55*sin(2*PI*196*t)*pow(abs(sin(2*PI*0.21*t)),2)*(0.55+0.45*sin(2*PI*0.037*t))+0.25*sin(2*PI*392*t)*gt(sin(2*PI*0.9*t),0.55)*abs(sin(2*PI*0.13*t))";
    a.extend([s("-f"), s("lavfi"), s("-i"), format!("aevalsrc='{}|{}':s=48000:d=48", sound, sound)]);
    a.extend([s("-filter_complex"), s("[0:v][1:v][2:v][3:v]concat=n=4:v=1:a=0,vignette=PI/5[v]"), s("-map"), s("[v]"), s("-map"), s("4:a")]);
    a.extend([s("-c:v"), s("libx264"), s("-preset"), s("veryfast"), s("-crf"), s("23"), s("-g"), s("50"), s("-pix_fmt"), s("yuv420p"), s("-c:a"), s("aac"), s("-b:a"), s("128k")]);
    a.extend([s("-metadata"), s("title=Harbour at dusk"), s("-movflags"), s("+faststart")]);
    a.push(out.to_string_lossy().to_string());
    run(&a)
}

/// The clip with three sound tracks, two subtitle tracks, chapters, a cover
/// picture and a notes file, as a festival copy might have.
fn make_tracks(dir: &Path, clip: &Path, out: &Path) -> Option<()> {
    let en = dir.join("demo-en.srt");
    std::fs::write(&en, "1\n00:00:02,000 --> 00:00:05,000\nThe boats come in before dark.\n\n2\n00:00:14,000 --> 00:00:17,500\nListen: the bells.\n").ok()?;
    let ku = dir.join("demo-ckb.srt");
    std::fs::write(&ku, "1\n00:00:02,000 --> 00:00:05,000\nبەلەمەکان پێش تاریکی دەگەڕێنەوە.\n\n2\n00:00:14,000 --> 00:00:17,500\nگوێ بگرە: زەنگەکان.\n").ok()?;
    let ch = dir.join("demo-chapters.txt");
    std::fs::write(
        &ch,
        ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=12000\ntitle=Arrival\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=12000\nEND=24000\ntitle=The harbour\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=24000\nEND=36000\ntitle=Lights\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=36000\nEND=48000\ntitle=Night\n",
    )
    .ok()?;
    let notes = dir.join("festival-notes.txt");
    std::fs::write(&notes, "Invented demo file made by ReelForge --demo.\n").ok()?;
    let cover = dir.join("cover.jpg");
    run(&[s("-ss"), s("20"), s("-i"), clip.to_string_lossy().to_string(), s("-frames:v"), s("1"), s("-vf"), s("scale=600:-2"), cover.to_string_lossy().to_string()])?;
    let p = |x: &Path| x.to_string_lossy().to_string();
    let mut a: Vec<String> = vec![s("-i"), p(clip), s("-i"), p(clip), s("-i"), p(&en), s("-i"), p(&ku), s("-i"), p(&ch)];
    a.extend([s("-filter_complex"), s("[1:a]asetrate=48000*0.94,aresample=48000,volume=0.8[dub];[0:a]lowpass=f=1200,volume=0.7[com]")]);
    a.extend([s("-map"), s("0:v"), s("-map"), s("0:a"), s("-map"), s("[dub]"), s("-map"), s("[com]"), s("-map"), s("2:s"), s("-map"), s("3:s"), s("-map_chapters"), s("4")]);
    a.extend([s("-c:v"), s("copy"), s("-c:a:0"), s("copy"), s("-c:a:1"), s("ac3"), s("-b:a:1"), s("192k"), s("-c:a:2"), s("libopus"), s("-b:a:2"), s("64k"), s("-c:s"), s("srt")]);
    a.extend([s("-metadata:s:a:0"), s("language=eng"), s("-metadata:s:a:0"), s("title=Original"), s("-metadata:s:a:1"), s("language=ckb"), s("-metadata:s:a:1"), s("title=Kurdish dub")]);
    a.extend([
        s("-metadata:s:a:2"),
        s("language=eng"),
        s("-metadata:s:a:2"),
        s("title=Director's commentary"),
        s("-metadata:s:s:0"),
        s("language=eng"),
        s("-metadata:s:s:1"),
        s("language=ckb"),
        s("-metadata:s:s:1"),
        s("title=کوردی"),
    ]);
    a.extend([s("-disposition:a:0"), s("default"), s("-disposition:a:1"), s("0"), s("-disposition:a:2"), s("0"), s("-disposition:s:0"), s("0"), s("-disposition:s:1"), s("forced")]);
    a.extend([s("-attach"), p(&cover), s("-metadata:s:t:0"), s("mimetype=image/jpeg"), s("-metadata:s:t:0"), s("filename=cover.jpg")]);
    a.extend([s("-attach"), p(&notes), s("-metadata:s:t:1"), s("mimetype=text/plain"), s("-metadata:s:t:1"), s("filename=festival-notes.txt")]);
    a.extend([s("-metadata"), s("title=Harbour at dusk – festival cut")]);
    a.push(p(out));
    run(&a)
}
