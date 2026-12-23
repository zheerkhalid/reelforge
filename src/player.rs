//! The Cut workspace's player: exact still frames for scrubbing and frame
//! stepping, smooth playback (picture and sound decoded by FFmpeg), and the
//! timeline's thumbnails and sound waveform.

use crate::engine::{ffmpeg_path, hidden_command};
use eframe::egui::ColorImage;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

/// Picture size for the player that keeps the source's shape (even numbers).
pub fn fit_size(w: u32, h: u32, max_w: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (max_w.max(2) & !1, (max_w * 9 / 16).max(2) & !1);
    }
    let tw = w.min(max_w).max(2);
    let th = ((h as u64 * tw as u64 / w as u64) as u32).max(2);
    (tw & !1, th & !1)
}

fn rgba(w: u32, h: u32, bytes: &[u8]) -> ColorImage {
    ColorImage::from_rgba_unmultiplied([w as usize, h as usize], bytes)
}

/// Sound counted from `start` on (a time stamp of the file), at `rate` samples a second.
fn sound_from(start: f64, rate: u32) -> String {
    format!("asetpts=PTS-({:.4}/TB),aresample={}:async=1:first_pts=0", start, rate)
}

/// How to open a file so that what is read begins exactly at a moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Opening {
    /// The `-ss` for the input, in file time.
    from: f64,
    /// The moment wanted, in file time.
    t: f64,
    /// The file's first time stamp, for files whose times are read as they are.
    file_start: f64,
    /// FFmpeg can go straight to `t`.
    indexed: bool,
}

impl Opening {
    /// MKV and MP4 have an index, so FFmpeg can go to `t` itself. In other
    /// files (.ts, .mpg, .flv…) it may land on the keyframe after `t` and leave
    /// out everything before that, so reading starts ahead of the keyframe
    /// before `t` and the rest is trimmed.
    pub fn at(format: &str, file_start: f64, keys: &[f64], t: f64) -> Opening {
        let t = t.max(0.0);
        let indexed = format.is_empty() || format.contains("matroska") || format.contains("mp4") || keys.is_empty();
        let from = if indexed { t } else { (crate::media::key_at_or_before(keys, t).unwrap_or(0.0) - 1.0).max(0.0) };
        Opening { from, t, file_start, indexed }
    }

    /// The options before `-i`; `early` seconds are added at the front.
    fn input(&self, early: f64) -> Vec<String> {
        let ss = ["-ss".to_string(), format!("{:.4}", (self.from - early).max(0.0))];
        if self.indexed {
            ss.to_vec()
        } else {
            std::iter::once("-copyts".to_string()).chain(ss).collect()
        }
    }

    /// Start of the filter chain for the picture.
    fn video_filter(&self, early: f64) -> String {
        if self.indexed {
            String::new()
        } else {
            format!("trim=start={:.4},", self.file_start + self.t - early)
        }
    }

    /// Start of the filter chain for the sound. Sound that begins later than
    /// the picture, or has gaps, is filled with silence so both stay together.
    fn audio_filter(&self, rate: u32) -> String {
        if self.indexed {
            return format!("aresample={}:async=1:first_pts=0", rate);
        }
        let abs = self.file_start + self.t;
        format!("atrim=start={:.4},{}", abs, sound_from(abs, rate))
    }
}

// ---------------------------------------------------------------- still frames

#[derive(Clone)]
struct FrameReq {
    path: PathBuf,
    at: Opening,
    w: u32,
    h: u32,
    gen: u64,
}

/// Decodes single exact frames in the background; a newer request replaces
/// one that has not started yet, so scrubbing never queues up.
pub struct FrameWorker {
    req: Arc<(Mutex<Option<FrameReq>>, Condvar)>,
    pub result: Arc<Mutex<Option<(u64, f64, ColorImage)>>>,
    gen: AtomicU64,
    pub busy: Arc<AtomicBool>,
}

impl FrameWorker {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let req: Arc<(Mutex<Option<FrameReq>>, Condvar)> = Arc::new((Mutex::new(None), Condvar::new()));
        let result = Arc::new(Mutex::new(None));
        let busy = Arc::new(AtomicBool::new(false));
        let (r2, res2, b2) = (req.clone(), result.clone(), busy.clone());
        std::thread::spawn(move || loop {
            let job = {
                let (m, cv) = &*r2;
                let mut g = m.lock().unwrap();
                while g.is_none() {
                    g = cv.wait(g).unwrap();
                }
                g.take().unwrap()
            };
            b2.store(true, Ordering::SeqCst);
            if let Some(img) = exact_frame(&job.path, job.at, job.w, job.h) {
                *res2.lock().unwrap() = Some((job.gen, job.at.t, img));
            }
            b2.store(false, Ordering::SeqCst);
            wake();
        });
        FrameWorker { req, result, gen: AtomicU64::new(0), busy }
    }

    /// Asks for the frame shown at a moment. Returns the request number.
    pub fn request(&self, path: &Path, at: Opening, w: u32, h: u32) -> u64 {
        let gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        let (m, cv) = &*self.req;
        *m.lock().unwrap() = Some(FrameReq { path: path.to_path_buf(), at, w, h, gen });
        cv.notify_one();
        gen
    }

    pub fn take(&self) -> Option<(u64, f64, ColorImage)> {
        self.result.lock().unwrap().take()
    }
}

/// Half a millisecond early, so the picture that starts exactly at a moment is kept.
const EARLY: f64 = 0.0005;

/// The exact frame on screen at a moment (FFmpeg decodes from the keyframe before
/// it and drops pictures that start earlier).
pub fn exact_frame(path: &Path, at: Opening, w: u32, h: u32) -> Option<ColorImage> {
    let ff = ffmpeg_path()?;
    let out = hidden_command(ff)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
        .args(at.input(EARLY))
        .arg("-i")
        .arg(path)
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf", &format!("{}scale={}:{}:flags=bilinear,format=rgba", at.video_filter(EARLY), w, h), "-f", "rawvideo", "-"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let need = (w * h * 4) as usize;
    if out.stdout.len() < need {
        return None;
    }
    Some(rgba(w, h, &out.stdout[..need]))
}

// ---------------------------------------------------------------- playback

/// Shared clock of a running playback, in seconds of the file.
pub struct Playback {
    pub start: f64,
    pub speed: f64,
    /// When the clock started: the first picture arrived (or the sound began).
    started: std::cell::Cell<Option<Instant>>,
    created: Instant,
    frames: Receiver<(f64, ColorImage)>,
    video: Option<Arc<Mutex<Option<Child>>>>,
    audio: Option<crate::player::audio::AudioOut>,
    stop: Arc<AtomicBool>,
    /// The next frame, read ahead and waiting for its time.
    pending: Option<(f64, ColorImage)>,
    pub ended: Arc<AtomicBool>,
}

impl Playback {
    /// Plays from a moment on. `frames` are the start times of every picture of
    /// the file (so the n-th decoded picture's time is known). `audio_track`
    /// is the position among the audio tracks.
    #[allow(clippy::too_many_arguments)]
    pub fn start(path: &Path, at: Opening, speed: f64, frames: &[f64], has_video: bool, w: u32, h: u32, audio_track: Option<usize>, wake: impl Fn() + Send + Clone + 'static) -> Option<Playback> {
        let ff = ffmpeg_path()?;
        let start = at.t;
        let stop = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(AtomicBool::new(false));
        let (tx, rx) = sync_channel::<(f64, ColorImage)>(6);
        let mut tx = Some(tx);
        let mut video = None;
        if has_video {
            let first = frames.partition_point(|f| *f < start - 0.0005);
            let times: Vec<f64> = frames[first.min(frames.len())..].to_vec();
            let child = hidden_command(&ff)
                .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
                .args(at.input(EARLY))
                .arg("-i")
                .arg(path)
                .args(["-map", "0:v:0", "-fps_mode", "passthrough", "-vf", &format!("{}scale={}:{}:flags=bilinear,format=rgba", at.video_filter(EARLY), w, h), "-f", "rawvideo", "-"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            let slot = Arc::new(Mutex::new(Some(child)));
            let out = slot.lock().unwrap().as_mut().and_then(|c| c.stdout.take());
            let (stop2, ended2, wake2) = (stop.clone(), ended.clone(), wake.clone());
            let tx = tx.take()?;
            std::thread::spawn(move || {
                let Some(mut out) = out else { return };
                let size = (w * h * 4) as usize;
                let mut buf = vec![0u8; size];
                let mut n = 0usize;
                while !stop2.load(Ordering::SeqCst) {
                    if out.read_exact(&mut buf).is_err() {
                        break;
                    }
                    let t = times.get(n).copied().unwrap_or_else(|| times.last().copied().unwrap_or(start) + 0.04 * (n + 1 - times.len().min(n + 1)) as f64);
                    n += 1;
                    if tx.send((t, rgba(w, h, &buf))).is_err() {
                        break;
                    }
                    wake2();
                }
                ended2.store(true, Ordering::SeqCst);
                wake2();
            });
            video = Some(slot);
        }
        let audio = audio_track.and_then(|a| audio::AudioOut::start(&ff, path, at, speed, a));
        drop(tx);
        Some(Playback { start, speed, started: std::cell::Cell::new(None), created: Instant::now(), frames: rx, video, audio, stop, pending: None, ended })
    }

    /// Where playback is now. The clock waits for the first picture (or the
    /// first sound), so nothing is skipped while FFmpeg starts.
    pub fn clock(&self) -> f64 {
        if let Some(a) = &self.audio {
            if let Some(t) = a.played_secs() {
                return self.start + t * self.speed;
            }
            // No sound yet: wait, unless the sound never comes (no device).
            if self.created.elapsed().as_secs_f64() < 1.5 {
                return self.start;
            }
        }
        match self.started.get() {
            Some(s) => self.start + s.elapsed().as_secs_f64() * self.speed,
            None => self.start,
        }
    }

    /// The newest picture that is due now, if a new one is.
    pub fn due_frame(&mut self) -> Option<(f64, ColorImage)> {
        if self.pending.is_none() {
            self.pending = self.frames.try_recv().ok();
        }
        if self.started.get().is_none() && (self.pending.is_some() || self.video.is_none()) {
            self.started.set(Some(Instant::now()));
        }
        let now = self.clock();
        let mut latest = None;
        loop {
            if self.pending.is_none() {
                self.pending = self.frames.try_recv().ok();
            }
            match &self.pending {
                Some((t, _)) if *t <= now + 0.005 => latest = self.pending.take(),
                _ => break,
            }
        }
        latest
    }

    pub fn has_audio(&self) -> bool {
        self.audio.is_some()
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(v) = &self.video {
            if let Some(c) = v.lock().unwrap().as_mut() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
        // Unblock the reader if it waits to hand over a picture.
        while self.frames.try_recv().is_ok() {}
        if let Some(a) = self.audio.take() {
            a.stop();
        }
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---------------------------------------------------------------- sound output

pub mod audio {
    use super::*;

    pub const RATE: u32 = 48_000;

    /// Sound played through Windows' wave output; `played_secs` is the clock.
    pub struct AudioOut {
        stop: Arc<AtomicBool>,
        /// Samples played so far (per channel); u64::MAX until it starts.
        played: Arc<AtomicU64>,
        /// When the sound ran out (it may be shorter than the picture).
        over: Arc<Mutex<Option<Instant>>>,
        child: Arc<Mutex<Option<Child>>>,
    }

    /// Seconds played: what the sound device says, and once the sound has run
    /// out the time since then on top, so the picture goes on without it.
    pub(super) fn clock_secs(played: u64, over_for: Option<f64>) -> Option<f64> {
        match (played, over_for) {
            (u64::MAX, None) => None,
            // Nothing was played at all: the clock starts when that was known.
            (u64::MAX, Some(s)) => Some(s),
            (n, s) => Some(n as f64 / RATE as f64 + s.unwrap_or(0.0)),
        }
    }

    /// The sound from a moment on, at `speed`.
    pub(super) fn sound_filter(at: &Opening, speed: f64) -> String {
        let mut af = at.audio_filter(RATE);
        let mut s = speed;
        while s > 2.0 + 1e-9 {
            af.push_str(",atempo=2.0");
            s /= 2.0;
        }
        while s < 0.5 - 1e-9 {
            af.push_str(",atempo=0.5");
            s /= 0.5;
        }
        if (s - 1.0).abs() > 1e-6 {
            af.push_str(&format!(",atempo={:.4}", s));
        }
        af
    }

    impl AudioOut {
        pub fn start(ff: &Path, path: &Path, at: Opening, speed: f64, track: usize) -> Option<AudioOut> {
            if !cfg!(windows) {
                return None;
            }
            let af = sound_filter(&at, speed);
            let mut child = hidden_command(ff)
                .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
                .args(at.input(0.0))
                .arg("-i")
                .arg(path)
                .args(["-map", &format!("0:a:{}", track), "-vn", "-af", &af, "-ac", "2", "-f", "s16le", "-acodec", "pcm_s16le", "-"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            let out = child.stdout.take()?;
            let stop = Arc::new(AtomicBool::new(false));
            let played = Arc::new(AtomicU64::new(u64::MAX));
            let over = Arc::new(Mutex::new(None));
            let (s2, p2, o2) = (stop.clone(), played.clone(), over.clone());
            std::thread::spawn(move || {
                #[cfg(windows)]
                wave::play(out, s2, p2);
                *o2.lock().unwrap() = Some(Instant::now());
                #[cfg(not(windows))]
                {
                    let _ = (out, s2, p2);
                }
            });
            Some(AudioOut { stop, played, over, child: Arc::new(Mutex::new(Some(child))) })
        }

        pub fn played_secs(&self) -> Option<f64> {
            clock_secs(self.played.load(Ordering::SeqCst), self.over.lock().unwrap().map(|t| t.elapsed().as_secs_f64()))
        }

        pub fn stop(self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(c) = self.child.lock().unwrap().as_mut() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    #[cfg(windows)]
    mod wave {
        use super::*;
        use windows::Win32::Media::Audio::*;
        use windows::Win32::Media::{MMTIME, TIME_SAMPLES};

        const BUFS: usize = 6;
        /// 40 ms of 16-bit stereo per buffer.
        const BUF_BYTES: usize = (RATE as usize / 25) * 4;

        pub fn play(mut src: std::process::ChildStdout, stop: Arc<AtomicBool>, played: Arc<AtomicU64>) {
            let fmt = WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 4, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };
            let mut hwo = HWAVEOUT::default();
            // SAFETY: plain Win32 calls with buffers that live until the device is closed below.
            unsafe {
                if waveOutOpen(Some(&mut hwo), WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL) != 0 {
                    return;
                }
                let mut data: Vec<Vec<u8>> = (0..BUFS).map(|_| vec![0u8; BUF_BYTES]).collect();
                let mut hdrs: Vec<WAVEHDR> = (0..BUFS).map(|_| WAVEHDR::default()).collect();
                let mut in_use = [false; BUFS];
                let hsize = std::mem::size_of::<WAVEHDR>() as u32;
                let mut finished_input = false;
                let mut started = false;
                'run: while !stop.load(Ordering::SeqCst) {
                    let mut idle = true;
                    for i in 0..BUFS {
                        if in_use[i] && (hdrs[i].dwFlags & WHDR_DONE) != 0 {
                            waveOutUnprepareHeader(hwo, &mut hdrs[i], hsize);
                            in_use[i] = false;
                        }
                        if !in_use[i] && !finished_input {
                            let mut filled = 0;
                            while filled < BUF_BYTES {
                                match src.read(&mut data[i][filled..]) {
                                    Ok(0) | Err(_) => {
                                        finished_input = true;
                                        break;
                                    }
                                    Ok(n) => filled += n,
                                }
                                if stop.load(Ordering::SeqCst) {
                                    break 'run;
                                }
                            }
                            filled -= filled % 4;
                            if filled > 0 {
                                hdrs[i] = WAVEHDR { lpData: windows::core::PSTR(data[i].as_mut_ptr()), dwBufferLength: filled as u32, ..Default::default() };
                                waveOutPrepareHeader(hwo, &mut hdrs[i], hsize);
                                waveOutWrite(hwo, &mut hdrs[i], hsize);
                                in_use[i] = true;
                                idle = false;
                                started = true;
                            }
                        }
                    }
                    if started {
                        let mut t = MMTIME { wType: TIME_SAMPLES, ..Default::default() };
                        if waveOutGetPosition(hwo, &mut t, std::mem::size_of::<MMTIME>() as u32) == 0 && t.wType == TIME_SAMPLES {
                            played.store(t.u.sample as u64, Ordering::SeqCst);
                        }
                    }
                    if finished_input && !in_use.iter().any(|u| *u) {
                        break;
                    }
                    if idle {
                        std::thread::sleep(std::time::Duration::from_millis(4));
                    }
                }
                waveOutReset(hwo);
                for i in 0..BUFS {
                    if in_use[i] {
                        waveOutUnprepareHeader(hwo, &mut hdrs[i], hsize);
                    }
                }
                waveOutClose(hwo);
            }
        }
    }
}

// ---------------------------------------------------------------- timeline pictures

/// A strip of small pictures across the whole file, as one image.
pub fn thumbnails(path: &Path, duration: f64, count: u32, h: u32, aspect: f32) -> Option<(ColorImage, u32)> {
    let ff = ffmpeg_path()?;
    if duration <= 0.0 || count == 0 {
        return None;
    }
    let w = (((h as f32 * aspect).round() as u32).max(2)) & !1;
    let every = duration / count as f64;
    // Keyframes only: fast even for long films.
    let vf = format!("fps=1/{:.4}:round=down,scale={}:{},tile={}x1", every.max(0.04), w, h, count);
    let out = hidden_command(ff)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-skip_frame", "nokey", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-an", "-sn", "-vf", &vf, "-frames:v", "1", "-pix_fmt", "rgba", "-f", "rawvideo", "-"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let need = (w * count * h * 4) as usize;
    if out.stdout.len() < need {
        return None;
    }
    Some((rgba(w * count, h, &out.stdout[..need]), w))
}

/// Loudness of the sound in `buckets` equal slices (0–1, peak per slice).
pub fn waveform(path: &Path, track: usize, file_start: f64, duration: f64, buckets: usize) -> Option<Vec<f32>> {
    let ff = ffmpeg_path()?;
    if duration <= 0.0 || buckets == 0 {
        return None;
    }
    let rate = 4000u32;
    let mut child = hidden_command(ff)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-copyts", "-i"])
        .arg(path)
        .args(["-map", &format!("0:a:{}", track), "-vn", "-af", &sound_from(file_start, rate), "-ac", "1", "-f", "s16le", "-acodec", "pcm_s16le", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let per = ((duration * rate as f64) / buckets as f64).max(1.0);
    let mut peaks = vec![0f32; buckets];
    let mut buf = vec![0u8; 64 * 1024];
    let mut n: u64 = 0;
    let mut carry: Option<u8> = None;
    loop {
        let got = match out.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(g) => g,
        };
        let mut i = 0;
        let mut sample = |lo: u8, hi: u8, n: &mut u64| {
            let v = (i16::from_le_bytes([lo, hi]) as f32 / 32768.0).abs();
            let b = ((*n as f64 / per) as usize).min(buckets - 1);
            if v > peaks[b] {
                peaks[b] = v;
            }
            *n += 1;
        };
        if let Some(lo) = carry.take() {
            sample(lo, buf[0], &mut n);
            i = 1;
        }
        while i + 1 < got {
            sample(buf[i], buf[i + 1], &mut n);
            i += 2;
        }
        if i < got {
            carry = Some(buf[i]);
        }
    }
    let _ = child.wait();
    if n == 0 {
        return None;
    }
    Some(peaks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cut::{test_dir, tests::sample};

    #[test]
    fn picture_sizes_keep_their_shape() {
        assert_eq!(fit_size(1920, 1080, 960), (960, 540));
        assert_eq!(fit_size(320, 240, 960), (320, 240));
        assert_eq!(fit_size(1080, 1920, 400), (400, 710));
        assert_eq!(fit_size(0, 0, 640), (640, 360));
    }

    #[test]
    fn frames_thumbnails_and_waveform_come_from_the_file() {
        let Some(src) = sample(&test_dir("player"), "sample.mkv") else { return };
        // testsrc2 shows a different picture on every frame: two neighbours differ,
        // and asking twice for one moment gives the same picture.
        let a = exact_frame(&src, Opening::at("", 0.0, &[], 2.40), 160, 120).unwrap();
        let b = exact_frame(&src, Opening::at("", 0.0, &[], 2.44), 160, 120).unwrap();
        let a2 = exact_frame(&src, Opening::at("", 0.0, &[], 2.40), 160, 120).unwrap();
        assert_eq!(a.size, [160, 120]);
        assert_ne!(a.pixels, b.pixels);
        assert_eq!(a.pixels, a2.pixels);
        let (strip, w) = thumbnails(&src, 10.0, 5, 40, 4.0 / 3.0).unwrap();
        assert_eq!(strip.size, [w as usize * 5, 40]);
        let wf = waveform(&src, 0, 0.0, 10.0, 100).unwrap();
        assert_eq!(wf.len(), 100);
        assert!(wf.iter().all(|v| *v > 0.05), "a steady tone fills every slice");
        // Playback hands out pictures in time order (no sound in tests).
        let idx = crate::media::scan_packets(&src, Some(0), 0.0);
        let mut pb = Playback::start(&src, Opening::at("", 0.0, &[], 1.0), 4.0, &idx.frames, true, 160, 120, None, || {}).unwrap();
        let mut seen = Vec::new();
        // One second of playing, counted from the first picture: on a busy PC
        // FFmpeg itself may need longer than that to start.
        let asked = Instant::now();
        let mut playing: Option<Instant> = None;
        while asked.elapsed().as_secs() < 30 && playing.map(|p| p.elapsed().as_secs_f64() < 1.0).unwrap_or(true) {
            if let Some((t, img)) = pb.due_frame() {
                playing.get_or_insert_with(Instant::now);
                assert_eq!(img.size, [160, 120]);
                seen.push(t);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        pb.stop();
        assert!(seen.len() > 10, "{} pictures", seen.len());
        assert!(seen.windows(2).all(|w| w[1] > w[0]));
        assert!(seen[0] >= 1.0 - 1e-6 && seen[0] < 1.1, "playback starts where asked: {}", seen[0]);
    }
}
