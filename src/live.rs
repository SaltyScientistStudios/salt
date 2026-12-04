//! Live player: keeps a song looping on the sound card and swaps in new
//! versions at the next bar line, so a song can be changed while it plays.
//!
//! The audio stream lives on its own thread (cpal streams are not `Send` on
//! every platform). The callback reads from shared state with `try_lock`, so
//! it never waits on a thread that is busy rendering a new version.

use crate::driver::{self, Compiled};
use crate::music::RenderedSong;
use crate::realtime::{Levels, Performance, Player};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

/// A rendered song ready for the audio callback.
struct Track {
    /// The song as 16-bit audio, interleaved when stereo (a third of the
    /// memory of keeping it as floats).
    pcm: Arc<Vec<i16>>,
    channels: usize,
    /// Sample index of every bar line (a safe place to switch versions).
    bar_starts: Vec<usize>,
    /// (section, start sample, end sample)
    sections: Vec<(String, usize, usize)>,
    /// When each section plays, to carry on at the same bar in a new version.
    timeline: Vec<crate::music::TimelineEntry>,
    sample_rate: u32,
}

impl Track {
    fn from_render(song: &RenderedSong, bar_seconds: &[(f64, f64, f64)]) -> Track {
        let sr = song.sample_rate as f64;
        let mut bar_starts = Vec::new();
        for &(start, end, bar) in bar_seconds {
            let mut t = start;
            while t < end - 1e-9 {
                bar_starts.push((t * sr).round() as usize);
                t += bar;
            }
        }
        let sections =
            song.timeline.iter().map(|e| (e.section.clone(), (e.start * sr).round() as usize, (e.end * sr).round() as usize)).collect();
        let to_i16 = |s: f32| (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        let stereo = !song.left.is_empty() && song.left.len() == song.right.len();
        let (pcm, channels) = if stereo {
            let mut pcm = Vec::with_capacity(song.left.len() * 2);
            for (l, r) in song.left.iter().zip(song.right.iter()) {
                pcm.push(to_i16(*l));
                pcm.push(to_i16(*r));
            }
            (pcm, 2)
        } else {
            (song.samples.iter().map(|s| to_i16(*s)).collect(), 1)
        };
        Track { pcm: Arc::new(pcm), channels, bar_starts, sections, timeline: song.timeline.clone(), sample_rate: song.sample_rate }
    }

    /// Length in frames.
    fn len(&self) -> usize {
        self.pcm.len() / self.channels.max(1)
    }

    /// The frame of `next` at the same bar and beat as `position` here (the same frame
    /// if that section is not in `next`).
    fn same_place_in(&self, next: &Track, position: usize) -> usize {
        let sr = self.sample_rate as f64;
        crate::realtime::same_place(&self.timeline, &next.timeline, position as f64 / sr).map_or(position, |s| (s * sr).round() as usize)
    }

    /// (left, right) at a frame.
    fn frame(&self, i: usize) -> (f32, f32) {
        let at = |k: usize| self.pcm.get(k).copied().unwrap_or(0) as f32 / 32768.0;
        if self.channels == 2 {
            (at(i * 2), at(i * 2 + 1))
        } else {
            let v = at(i);
            (v, v)
        }
    }
}

struct Transport {
    track: Option<Track>,
    pending: Option<Track>,
    /// Switch to `pending` immediately instead of at the next bar.
    swap_now: bool,
    position: usize,
    playing: bool,
    volume: f32,
    /// Short fade applied after a swap to avoid a click.
    fade_in: usize,
    /// Real-time mode: the song is played note by note (with live controls) instead of
    /// from the rendered buffer.
    realtime: Option<Arc<Player>>,
    /// The version the audio callback switched away from: freed by the next load or seek,
    /// on their thread (the callback never frees a song's audio).
    retired: Option<Track>,
}

/// The largest song file read when it changes (as for the first read, in `mcp`).
const MAX_SONG_BYTES: u64 = 4 << 20;

/// Information about the loaded song, for status reports and the web page.
#[derive(Clone, Default)]
pub struct SongInfo {
    pub source: String,
    pub path: Option<PathBuf>,
    pub version: u64,
    pub summary: String,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub output: Vec<String>,
    pub duration: f64,
    /// When the file was last read (for watching).
    modified: Option<SystemTime>,
}

pub struct Status {
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub section: Option<String>,
    pub sections: Vec<(String, f64, f64)>,
    pub info: SongInfo,
}

pub struct LivePlayer {
    transport: Arc<Mutex<Transport>>,
    info: Mutex<SongInfo>,
    sample_rate: u32,
    /// Use sample libraries (false: built-in sounds only).
    use_samples: Mutex<bool>,
    /// Play in real time (with live controls).
    realtime_on: Mutex<bool>,
}

impl LivePlayer {
    /// Open the default output device and start the (silent) audio stream.
    pub fn start() -> Result<Arc<LivePlayer>, String> {
        let transport = Arc::new(Mutex::new(Transport {
            track: None,
            pending: None,
            swap_now: false,
            position: 0,
            playing: false,
            volume: 1.0,
            fade_in: 0,
            realtime: None,
            retired: None,
        }));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32, String>>();
        let shared = transport.clone();
        std::thread::Builder::new()
            .name("salt-audio".into())
            .spawn(move || match open_stream(shared) {
                Ok((stream, rate)) => {
                    let _ = ready_tx.send(Ok(rate));
                    // Keep the stream alive for the life of the process.
                    let _keep = stream;
                    loop {
                        std::thread::park();
                    }
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            })
            .map_err(|e| e.to_string())?;
        let sample_rate =
            ready_rx.recv_timeout(Duration::from_secs(10)).map_err(|_| "Timed out opening the audio device".to_string())??;
        Ok(Arc::new(LivePlayer {
            transport,
            info: Mutex::new(SongInfo::default()),
            sample_rate,
            use_samples: Mutex::new(driver::samples_enabled()),
            realtime_on: Mutex::new(false),
        }))
    }

    /// Compile `source` and, if it has no errors, make it the playing song.
    /// With `immediately`, switch now instead of at the next bar line.
    /// Returns the compile result either way; on errors the old song keeps playing.
    pub fn load(&self, source: &str, path: Option<&Path>, immediately: bool) -> Compiled {
        let base_dir = path.and_then(|p| p.parent()).map(|p| p.to_path_buf());
        let file = path.map(|p| p.file_name().unwrap_or_default().to_string_lossy().to_string());
        let use_samples = *self.use_samples.lock().unwrap_or_else(PoisonError::into_inner);
        let compiled = driver::compile_with(source, base_dir, false, file, use_samples);
        let mut info = self.info.lock().unwrap_or_else(PoisonError::into_inner);
        info.source = source.to_string();
        info.path = path.map(|p| p.to_path_buf());
        info.modified = path.and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok());
        info.errors = compiled.errors.clone();
        info.warnings = compiled.warnings.clone();
        info.output = compiled.output.clone();
        if !compiled.ok() {
            return compiled;
        }

        let song = &compiled.song;
        let rendered = song.render(self.sample_rate, true);
        let bars: Vec<(f64, f64, f64)> =
            rendered.timeline.iter().map(|e| (e.start, e.end, (e.end - e.start) / (e.bars * e.loops).max(1) as f64)).collect();
        let track = Track::from_render(&rendered, &bars);
        let duration = rendered.duration_seconds();
        let levels = Levels::of_render(&rendered);
        drop(rendered);
        let realtime = *self.realtime_on.lock().unwrap_or_else(PoisonError::into_inner);
        if realtime {
            // Notes are rendered as they play: keep the samples in memory.
            let performance = Performance::new(song, self.sample_rate, levels, true);
            let existing = self.transport.lock().unwrap_or_else(PoisonError::into_inner).realtime.clone();
            match existing {
                Some(player) => player.replace(performance, !immediately),
                None => {
                    let player = Arc::new(Player::start(performance));
                    let mut t = self.transport.lock().unwrap_or_else(PoisonError::into_inner);
                    player.seek(t.position as f64 / self.sample_rate as f64);
                    player.pause(!t.playing);
                    t.realtime = Some(player);
                }
            }
        } else {
            // The samples are read again from disk when the next version renders: keep
            // only the rendered song in memory while it plays.
            crate::sampler::unload_cached();
        }

        info.version += 1;
        info.summary = driver::summary(song);
        info.duration = duration;
        drop(info);

        let mut t = self.transport.lock().unwrap_or_else(PoisonError::into_inner);
        // What this replaces is freed after the lock is let go (the callback skips a block
        // while the lock is held).
        let mut old = (t.retired.take(), None, None);
        if t.track.is_none() || !t.playing {
            old.1 = t.track.replace(track);
            old.2 = t.pending.take();
            if t.position >= t.track.as_ref().unwrap().len() {
                t.position = 0;
            }
        } else {
            old.2 = t.pending.replace(track);
            t.swap_now = immediately;
        }
        drop(t);
        drop(old);
        compiled
    }

    /// Reload the song from disk if its file changed. Returns true if it did.
    pub fn reload_if_changed(&self) -> bool {
        let (path, last) = {
            let info = self.info.lock().unwrap_or_else(PoisonError::into_inner);
            match &info.path {
                Some(p) => (p.clone(), info.modified),
                None => return false,
            }
        };
        let modified = std::fs::metadata(&path).ok().and_then(|m| m.modified().ok());
        if modified.is_none() || modified == last {
            return false;
        }
        // The file may have been swapped for one that is not a song (a FIFO, a device, a
        // huge file): read at most MAX_SONG_BYTES of a regular file, as the first read did.
        let read = crate::sampler::read_file(&path, MAX_SONG_BYTES)
            .and_then(|bytes| String::from_utf8(bytes).map_err(|_| format!("'{}' is not text", path.display())));
        match read {
            Ok(source) => {
                self.load(&source, Some(&path), false);
                true
            }
            Err(e) => {
                // The last good version plays on; the error shows until the file changes.
                let mut info = self.info.lock().unwrap_or_else(PoisonError::into_inner);
                info.modified = modified;
                info.errors = vec![format!("Cannot read the song: {}", e)];
                false
            }
        }
    }

    /// Watch the loaded file (if any) and reload it when it changes.
    pub fn watch(self: &Arc<Self>) {
        let player = self.clone();
        std::thread::Builder::new()
            .name("salt-watch".into())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_millis(400));
                player.reload_if_changed();
            })
            .ok();
    }

    /// Switch between the sampled and the samples-free version (takes effect on the next load).
    pub fn set_use_samples(&self, on: bool) {
        *self.use_samples.lock().unwrap_or_else(PoisonError::into_inner) = on;
    }

    pub fn play(&self) {
        let mut t = self.transport.lock().unwrap_or_else(PoisonError::into_inner);
        if t.track.is_some() {
            t.playing = true;
            t.fade_in = (self.sample_rate / 200) as usize;
        }
        if let Some(player) = &t.realtime {
            player.pause(false);
        }
    }

    pub fn stop(&self) {
        let mut t = self.transport.lock().unwrap_or_else(PoisonError::into_inner);
        t.playing = false;
        if let Some(player) = &t.realtime {
            player.pause(true);
        }
    }

    /// The real-time player, when real-time mode is on and the song is loaded.
    pub fn realtime(&self) -> Option<Arc<Player>> {
        self.transport.lock().unwrap_or_else(PoisonError::into_inner).realtime.clone()
    }

    pub fn realtime_on(&self) -> bool {
        *self.realtime_on.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Switch real-time mode on (the song is loaded again, which takes as long as a
    /// render) or off (back to the rendered song, from the same point).
    pub fn set_realtime(&self, on: bool) {
        *self.realtime_on.lock().unwrap_or_else(PoisonError::into_inner) = on;
        if on {
            let info = self.info();
            if !info.source.is_empty() {
                self.load(&info.source, info.path.as_deref(), true);
            }
        } else {
            let player = self.transport.lock().unwrap_or_else(PoisonError::into_inner).realtime.take();
            if let Some(player) = player {
                let at = player.status().position;
                drop(player);
                self.seek(at);
                crate::sampler::unload_cached();
            }
        }
    }

    pub fn restart(&self) {
        self.seek(0.0);
    }

    pub fn seek(&self, seconds: f64) {
        let mut t = self.transport.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(player) = &t.realtime {
            player.seek(seconds);
        }
        let mut old = (t.retired.take(), None);
        if let Some(p) = t.pending.take() {
            old.1 = t.track.replace(p);
        }
        let len = t.track.as_ref().map_or(0, |tr| tr.len());
        t.position = ((seconds.max(0.0) * self.sample_rate as f64) as usize).min(len.saturating_sub(1));
        t.fade_in = (self.sample_rate / 200) as usize;
        drop(t);
        drop(old);
    }

    /// Jump to the first time `section` plays.
    pub fn seek_section(&self, section: &str) -> bool {
        let start = {
            let t = self.transport.lock().unwrap_or_else(PoisonError::into_inner);
            let track = t.pending.as_ref().or(t.track.as_ref());
            track.and_then(|tr| tr.sections.iter().find(|(n, _, _)| n == section).map(|(_, s, _)| *s))
        };
        match start {
            Some(s) => {
                self.seek(s as f64 / self.sample_rate as f64);
                true
            }
            None => false,
        }
    }

    pub fn set_volume(&self, volume: f32) {
        self.transport.lock().unwrap_or_else(PoisonError::into_inner).volume = volume.clamp(0.0, 2.0);
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The loaded song's audio from `from` seconds, `seconds` long (less at the end):
    /// left, right and sample rate. None when nothing is loaded there.
    pub fn audio(&self, from: f64, seconds: f64) -> Option<(Vec<f32>, Vec<f32>, u32)> {
        let (pcm, channels, rate) = {
            let t = self.transport.lock().unwrap_or_else(PoisonError::into_inner);
            let track = t.track.as_ref()?;
            (track.pcm.clone(), track.channels, track.sample_rate)
        };
        let track = Track { pcm, channels, bar_starts: Vec::new(), sections: Vec::new(), timeline: Vec::new(), sample_rate: rate };
        let sr = rate as f64;
        let (a, b) = ((from.max(0.0) * sr) as usize, (((from + seconds).max(0.0) * sr) as usize).min(track.len()));
        if a >= b {
            return None;
        }
        let (left, right) = (a..b).map(|i| track.frame(i)).unzip();
        Some((left, right, rate))
    }

    pub fn info(&self) -> SongInfo {
        self.info.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn status(&self) -> Status {
        let info = self.info();
        let t = self.transport.lock().unwrap_or_else(PoisonError::into_inner);
        let sr = self.sample_rate as f64;
        if let Some(player) = &t.realtime {
            let status = player.status();
            let sections = player.timeline().iter().map(|e| (e.section.clone(), e.start, e.end)).collect();
            return Status {
                playing: t.playing,
                position: status.position,
                duration: player.seconds(),
                section: status.section,
                sections,
                info,
            };
        }
        let (sections, section) = match &t.track {
            Some(track) => {
                let current = track.sections.iter().find(|(_, s, e)| t.position >= *s && t.position < *e).map(|(n, _, _)| n.clone());
                let list = track.sections.iter().map(|(n, s, e)| (n.clone(), *s as f64 / sr, *e as f64 / sr)).collect();
                (list, current)
            }
            None => (Vec::new(), None),
        };
        Status {
            playing: t.playing,
            position: t.position as f64 / sr,
            duration: t.track.as_ref().map_or(0.0, |tr| tr.len() as f64 / sr),
            section,
            sections,
            info,
        }
    }
}

fn open_stream(transport: Arc<Mutex<Transport>>) -> Result<(cpal::Stream, u32), String> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("No audio output device available")?;
    let config = device.default_output_config().map_err(|e| format!("No usable audio output config: {}", e))?;
    if config.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!("Audio device uses {:?} samples; only f32 output is supported", config.sample_format()));
    }
    let channels = config.channels() as usize;
    let rate = config.sample_rate().0;
    let fade_len = (rate / 200).max(1) as f32;

    let stream = device
        .build_output_stream(
            &config.into(),
            move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                let Ok(mut t) = transport.try_lock() else {
                    out.iter_mut().for_each(|s| *s = 0.0);
                    return;
                };
                if let Some(player) = &t.realtime {
                    player.fill(out, channels);
                    let volume = t.volume;
                    out.iter_mut().for_each(|s| *s *= volume);
                    return;
                }
                for frame in out.chunks_mut(channels) {
                    let mut value = 0.0;
                    let mut value_right = None;
                    if t.playing && t.track.is_some() {
                        // Switch to a new version on a bar line (or right away).
                        if t.pending.is_some() {
                            let on_bar = t.track.as_ref().unwrap().bar_starts.binary_search(&t.position).is_ok();
                            if t.swap_now || on_bar {
                                let next = t.pending.take().unwrap();
                                t.position = t.track.as_ref().unwrap().same_place_in(&next, t.position);
                                if t.position >= next.len() {
                                    t.position = 0;
                                }
                                // Freed later by `load` or `seek`, not here on the audio thread.
                                t.retired = t.track.replace(next);
                                t.swap_now = false;
                                t.fade_in = fade_len as usize;
                            }
                        }
                        let position = t.position;
                        let track = t.track.as_ref().unwrap();
                        let len = track.len();
                        if len > 0 {
                            let (l, r) = track.frame(position.min(len - 1));
                            value = l * t.volume;
                            let mut right = (track.channels == 2).then_some(r * t.volume);
                            if t.fade_in > 0 {
                                let fade = 1.0 - t.fade_in as f32 / fade_len;
                                value *= fade;
                                right = right.map(|r| r * fade);
                                t.fade_in -= 1;
                            }
                            value_right = right;
                            t.position = if position + 1 >= len { 0 } else { position + 1 };
                        }
                    }
                    match (value_right, frame.len()) {
                        (Some(right), n) if n >= 2 => {
                            frame[0] = value;
                            frame[1] = right;
                            frame[2..].iter_mut().for_each(|s| *s = 0.5 * (value + right));
                        }
                        (Some(right), _) => frame.iter_mut().for_each(|s| *s = 0.5 * (value + right)),
                        (None, _) => frame.iter_mut().for_each(|s| *s = value),
                    }
                }
            },
            |err| eprintln!("Audio error: {}", err),
            None,
        )
        .map_err(|e| format!("Failed to open audio stream: {}", e))?;
    stream.play().map_err(|e| format!("Failed to start audio: {}", e))?;
    Ok((stream, rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A player with no audio device behind it (nothing is played).
    fn silent_player() -> LivePlayer {
        let transport = Transport {
            track: None,
            pending: None,
            swap_now: false,
            position: 0,
            playing: false,
            volume: 1.0,
            fade_in: 0,
            realtime: None,
            retired: None,
        };
        LivePlayer {
            transport: Arc::new(Mutex::new(transport)),
            info: Mutex::new(SongInfo::default()),
            sample_rate: 8_000,
            use_samples: Mutex::new(false),
            realtime_on: Mutex::new(false),
        }
    }

    #[test]
    fn test_a_watched_file_swapped_for_a_non_song_keeps_the_last_version() {
        let dir = std::env::temp_dir().join(format!("salt_live_watch_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("song.slt");
        let touch = |seconds: u64| {
            let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + seconds);
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(when).unwrap();
        };
        let song = "section a\n  piano q1 q3 q5 q8 |\nend_section\n";
        std::fs::write(&path, song).unwrap();
        let player = silent_player();
        assert!(player.load(song, Some(&path), false).ok());
        let version = player.info.lock().unwrap().version;

        // Larger than a song can be: refused, the error shown, the old version kept.
        std::fs::write(&path, vec![b' '; (MAX_SONG_BYTES + 1) as usize]).unwrap();
        touch(1);
        assert!(!player.reload_if_changed());
        let info = player.info.lock().unwrap().clone();
        assert!(info.errors.len() == 1 && info.errors[0].contains("larger than"), "{:?}", info.errors);
        assert_eq!(info.version, version);
        assert!(player.transport.lock().unwrap().track.is_some());
        assert!(!player.reload_if_changed(), "not read again until it changes");

        // A FIFO in its place is not opened for reading (that would wait for a writer).
        // Unix only: Windows has no FIFOs (Git's msys mkfifo makes none at this path).
        std::fs::remove_file(&path).unwrap();
        if cfg!(unix) && std::process::Command::new("mkfifo").arg(&path).status().is_ok_and(|s| s.success()) {
            assert!(!player.reload_if_changed());
            assert!(player.info.lock().unwrap().errors[0].contains("Cannot read the song"));
            std::fs::remove_file(&path).unwrap();
        }

        // A song again: it loads, and the error goes.
        std::fs::write(&path, song.replace("q8", "q7")).unwrap();
        touch(2);
        assert!(player.reload_if_changed());
        let info = player.info.lock().unwrap().clone();
        assert!(info.errors.is_empty() && info.version == version + 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
