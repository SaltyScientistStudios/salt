//! Recording what the mood player plays to a WAV file.
//!
//! The audio callback must not wait or allocate, so it copies each buffer it plays into one of a
//! fixed pool of buffers made in advance and hands it to a writer thread over a bounded channel.
//! The writer turns the buffers into 16-bit stereo WAV and hands them back. If the writer falls
//! behind and the pool runs dry, the callback counts the frames it could not copy and the writer
//! puts silence in their place, so the recording keeps the music's timing.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How many buffers the callback can hand over before the writer takes one.
const POOL: usize = 128;
/// Samples each pool buffer holds without growing: more than a callback asks for in practice.
const BUFFER_SAMPLES: usize = 8192;
/// The longest recording, in seconds.
pub const MAX_SECONDS: f32 = 600.0;

/// The callback's end: moved into the audio callback.
pub struct Tap {
    on: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    channels: usize,
    full: SyncSender<Vec<f32>>,
    empty: Receiver<Vec<f32>>,
}

impl Tap {
    /// Copies what was just played, if a recording is being made. Never blocks or allocates
    /// (unless a callback is longer than `BUFFER_SAMPLES`).
    pub fn copy(&self, out: &[f32]) {
        if !self.on.load(Ordering::Acquire) {
            return;
        }
        match self.empty.try_recv() {
            Ok(mut buffer) => {
                buffer.clear();
                buffer.extend_from_slice(out);
                // There are never more buffers than the channel holds, so this cannot be full.
                let _ = self.full.try_send(buffer);
            }
            Err(_) => {
                self.dropped.fetch_add((out.len() / self.channels.max(1)) as u64, Ordering::Relaxed);
            }
        }
    }
}

/// A recording being made, or the last one made.
#[derive(Clone, Debug)]
pub struct Take {
    pub path: PathBuf,
    pub active: bool,
    /// Seconds written so far.
    pub seconds: f32,
    /// Seconds asked for.
    pub length: f32,
    pub error: Option<String>,
}

impl Take {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "path": self.path.display().to_string(),
            "active": self.active,
            "seconds": (self.seconds as f64 * 10.0).round() / 10.0,
            "length": self.length,
            "error": self.error,
        })
    }
}

/// Buffers played, and the way back to the pool.
type Ends = (Receiver<Vec<f32>>, SyncSender<Vec<f32>>);

/// The writer's end, shared with the request threads.
pub struct Recorder {
    rate: u32,
    channels: usize,
    on: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    stop: AtomicBool,
    ends: Mutex<Ends>,
    take: Mutex<Option<Take>>,
}

impl Recorder {
    /// A recorder for audio of `channels` interleaved channels at `rate`, and the tap to give the
    /// audio callback.
    pub fn new(rate: u32, channels: usize) -> (Arc<Recorder>, Tap) {
        let (full_tx, full_rx) = sync_channel(POOL);
        let (empty_tx, empty_rx) = sync_channel(POOL);
        for _ in 0..POOL {
            let _ = empty_tx.try_send(Vec::with_capacity(BUFFER_SAMPLES));
        }
        let on = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));
        let tap = Tap { on: on.clone(), dropped: dropped.clone(), channels, full: full_tx, empty: empty_rx };
        let recorder = Recorder {
            rate: rate.max(1),
            channels: channels.max(1),
            on,
            dropped,
            stop: AtomicBool::new(false),
            ends: Mutex::new((full_rx, empty_tx)),
            take: Mutex::new(None),
        };
        (Arc::new(recorder), tap)
    }

    /// The recording being made, or the last one.
    pub fn take(&self) -> Option<Take> {
        self.take.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Starts recording `seconds` of what plays to a new `<stem>_recording.wav` in `dir`, and
    /// answers its path. One recording at a time.
    pub fn start(self: &Arc<Self>, dir: &Path, stem: &str, seconds: f32) -> Result<PathBuf, String> {
        if !seconds.is_finite() || !(1.0..=MAX_SECONDS).contains(&seconds) {
            return Err(format!("A recording is 1 to {} seconds long", MAX_SECONDS));
        }
        let mut take = self.take.lock().unwrap_or_else(PoisonError::into_inner);
        if take.as_ref().is_some_and(|t| t.active) {
            return Err("Already recording".into());
        }
        let (path, file) = new_file(dir, stem)?;
        let spec = hound::WavSpec { channels: 2, sample_rate: self.rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let writer = hound::WavWriter::new(BufWriter::new(file), spec).map_err(|e| format!("Cannot write {}: {}", path.display(), e))?;
        *take = Some(Take { path: path.clone(), active: true, seconds: 0.0, length: seconds, error: None });
        self.stop.store(false, Ordering::Release);
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("salt-mood-record".into()).spawn(move || me.write(writer, seconds));
        if let Err(e) = spawned {
            *take = None;
            let _ = std::fs::remove_file(&path);
            return Err(format!("Cannot record: {}", e));
        }
        Ok(path)
    }

    /// Ends the recording early. It keeps what was recorded.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    /// Ends the recording and waits up to `wait` for its file to be finished: before quitting.
    pub fn finish(&self, wait: Duration) {
        self.stop();
        let start = Instant::now();
        while self.take().is_some_and(|t| t.active) && start.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn write(&self, mut writer: hound::WavWriter<BufWriter<File>>, seconds: f32) {
        let ends = self.ends.lock().unwrap_or_else(PoisonError::into_inner);
        let (full, empty) = &*ends;
        // Buffers left from a recording that ended go back to the pool.
        while let Ok(buffer) = full.try_recv() {
            let _ = empty.try_send(buffer);
        }
        self.dropped.store(0, Ordering::Relaxed);
        self.on.store(true, Ordering::Release);

        let total = (seconds * self.rate as f32) as u64;
        let mut written = 0u64;
        let mut error = None;
        let frame = |writer: &mut hound::WavWriter<BufWriter<File>>, left: f32, right: f32| -> Result<(), hound::Error> {
            writer.write_sample(to_i16(left))?;
            writer.write_sample(to_i16(right))
        };
        let mut last_report = Instant::now();
        'record: while written < total && !self.stop.load(Ordering::Acquire) {
            // Frames the callback could not copy become silence, in about the right place.
            let gap = self.dropped.swap(0, Ordering::Relaxed).min(total - written);
            for _ in 0..gap {
                if let Err(e) = frame(&mut writer, 0.0, 0.0) {
                    error = Some(e.to_string());
                    break 'record;
                }
            }
            written += gap;
            match full.recv_timeout(Duration::from_millis(100)) {
                Ok(buffer) => {
                    for f in buffer.chunks(self.channels) {
                        if written >= total {
                            break;
                        }
                        let left = f[0];
                        let right = if f.len() > 1 { f[1] } else { left };
                        if let Err(e) = frame(&mut writer, left, right) {
                            error = Some(e.to_string());
                            break 'record;
                        }
                        written += 1;
                    }
                    let _ = empty.try_send(buffer);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if last_report.elapsed() > Duration::from_millis(250) {
                last_report = Instant::now();
                self.report(written, None, true);
            }
        }
        self.on.store(false, Ordering::Release);
        if let Err(e) = writer.finalize() {
            error.get_or_insert(e.to_string());
        }
        self.report(written, error, false);
    }

    fn report(&self, written: u64, error: Option<String>, active: bool) {
        let mut take = self.take.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(t) = take.as_mut() {
            t.seconds = written as f32 / self.rate as f32;
            t.active = active;
            if !active {
                match &error {
                    Some(e) => eprintln!("Recording {} failed: {}", t.path.display(), e),
                    None => eprintln!("Recorded {} ({:.1} s)", t.path.display(), t.seconds),
                }
                t.error = error;
            }
        }
    }
}

fn to_i16(x: f32) -> i16 {
    let x = if x.is_finite() { x.clamp(-1.0, 1.0) } else { 0.0 };
    (x * i16::MAX as f32).round() as i16
}

/// A new file `<stem>_recording.wav` in `dir` (or `_2`, `_3`, ...), never over another file.
fn new_file(dir: &Path, stem: &str) -> Result<(PathBuf, File), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot make {}: {}", dir.display(), e))?;
    for n in 1..1000 {
        let name = if n == 1 { format!("{}_recording.wav", stem) } else { format!("{}_recording_{}.wav", stem, n) };
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Cannot write {}: {}", path.display(), e)),
        }
    }
    Err(format!("{} has too many recordings called {}", dir.display(), stem))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How long a test waits for the writer thread: long, for slow CI runners.
    const TEST_WAIT: Duration = Duration::from_secs(120);

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("salt-record-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn wait(recorder: &Recorder) -> Take {
        let start = Instant::now();
        while recorder.take().is_some_and(|t| t.active) {
            assert!(start.elapsed() < TEST_WAIT, "the recording never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        recorder.take().unwrap()
    }

    /// Plays buffers into the tap until the recording ends, as the audio callback would.
    fn play(recorder: &Recorder, tap: &Tap, buffer: &[f32]) {
        let start = Instant::now();
        while !recorder.on.load(Ordering::Acquire) {
            assert!(start.elapsed() < TEST_WAIT, "the recording never started");
            std::thread::sleep(Duration::from_millis(1));
        }
        while recorder.take().is_some_and(|t| t.active) {
            tap.copy(buffer);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn records_what_plays_as_stereo_for_as_long_as_asked() {
        let d = dir("mono");
        // A mono output: each sample becomes both sides.
        let (recorder, tap) = Recorder::new(1000, 1);
        let path = recorder.start(&d, "quiet_study", 1.0).unwrap();
        assert_eq!(path.file_name().unwrap(), "quiet_study_recording.wav");
        assert!(recorder.start(&d, "quiet_study", 1.0).unwrap_err().contains("Already"));
        play(&recorder, &tap, &[0.5; 64]);
        let take = wait(&recorder);
        assert_eq!(take.error, None);
        assert_eq!(take.seconds, 1.0);
        let mut reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.spec().channels, 2);
        assert_eq!(reader.spec().sample_rate, 1000);
        let samples: Vec<i16> = reader.samples::<i16>().map(Result::unwrap).collect();
        assert_eq!(samples.len(), 2000);
        assert!(samples.iter().all(|s| (*s as i32 - i16::MAX as i32 / 2).abs() <= 1), "{:?}", &samples[..4]);

        // The next recording gets a new file.
        let second = recorder.start(&d, "quiet_study", 1.0).unwrap();
        assert_eq!(second.file_name().unwrap(), "quiet_study_recording_2.wav");
        recorder.finish(TEST_WAIT);
        assert!(!recorder.take().unwrap().active);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn stopping_early_keeps_a_whole_file() {
        let d = dir("stop");
        let (recorder, tap) = Recorder::new(1000, 2);
        let path = recorder.start(&d, "song", 60.0).unwrap();
        let start = Instant::now();
        while !recorder.on.load(Ordering::Acquire) {
            assert!(start.elapsed() < TEST_WAIT);
            std::thread::sleep(Duration::from_millis(1));
        }
        // 100 stereo frames, then the stop.
        tap.copy(&[0.25, -0.25].repeat(100));
        let start = Instant::now();
        while recorder.take().unwrap().seconds < 0.1 {
            assert!(start.elapsed() < TEST_WAIT, "{:?}", recorder.take());
            std::thread::sleep(Duration::from_millis(5));
        }
        recorder.stop();
        let take = wait(&recorder);
        assert_eq!(take.seconds, 0.1);
        let reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.len(), 200);
        let samples: Vec<i16> = reader.into_samples::<i16>().map(Result::unwrap).collect();
        assert!(samples[0] > 0 && samples[1] < 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_writer_that_falls_behind_leaves_silence_not_a_shorter_song() {
        let d = dir("gap");
        let (recorder, tap) = Recorder::new(1000, 2);
        // Hold the writer's end so nothing is written while the callback plays on.
        let ends = recorder.ends.lock().unwrap();
        recorder.on.store(true, Ordering::Release);
        for _ in 0..POOL + 10 {
            tap.copy(&[0.5; 2]);
        }
        // The pool ran dry after POOL buffers: the last 10 frames were not copied.
        assert_eq!(recorder.dropped.load(Ordering::Relaxed), 10);
        drop(ends);
        recorder.on.store(false, Ordering::Release);
        // A new recording forgets them.
        let path = recorder.start(&d, "song", 1.0).unwrap();
        play(&recorder, &tap, &[0.5; 20]);
        wait(&recorder);
        let samples: Vec<i16> = hound::WavReader::open(&path).unwrap().into_samples::<i16>().map(Result::unwrap).collect();
        assert_eq!(samples.len(), 2000);
        assert!(samples.iter().all(|s| *s > 0), "the old buffers or the old gap got in");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn lengths_out_of_range_are_refused() {
        let d = dir("range");
        let (recorder, _tap) = Recorder::new(1000, 2);
        for seconds in [0.0, 0.5, 601.0, f32::NAN, f32::INFINITY] {
            assert!(recorder.start(&d, "song", seconds).is_err(), "{}", seconds);
        }
        assert!(!d.exists());
    }

    #[test]
    fn samples_become_16_bit_without_wrapping() {
        assert_eq!(to_i16(2.0), i16::MAX);
        assert_eq!(to_i16(-2.0), -i16::MAX);
        assert_eq!(to_i16(f32::NAN), 0);
    }
}
