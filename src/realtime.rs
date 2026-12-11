//! Real-time playback: a song played note by note while it runs, so a game (or the
//! live player) can change it on the fly. Tracks can be muted, soloed and faded, the
//! song can speed up or slow down and move to another key, and a track can switch to
//! another of the song's instruments.
//!
//! The song's [`Plan`](crate::music::Plan) (every hit and note with its time, feel,
//! loudness and place in the stereo field) is played in blocks of [`BLOCK`] frames.
//! Each note is rendered when it starts, with the tempo, key and instrument in force at
//! that moment; drum hits are mixed as recorded. Then the mix goes through what the
//! offline render does to the whole song: the drum-bus compressor, the duck under the
//! kick, the hall (a streaming convolution with the same response, fed by what each line
//! sends it), the echo and the level the offline render would normalise to. With no changes the result matches the offline
//! render (the tests check it sample by sample, within rounding).
//!
//! [`Performance`] does the work, a block at a time, on whatever thread calls it.
//! [`Player`] runs a performance on its own thread and keeps a short queue of finished
//! audio for the sound card's callback ([`Player::fill`]): the callback only copies,
//! never waits and never allocates. Changes are heard after the queue (about 170 ms).
//!
//! Limits, for now:
//! - A note already sounding keeps the tempo, key and instrument it started with.
//! - A muted track's notes are skipped, not rendered silently: a track brought back in
//!   comes in with its next note.
//! - A line with effects (`drive`, `crush`, `lowpass`...) is rendered a section at a
//!   time, so changes reach it at its next pass.

use crate::automation::{Automation, Control, MixState, Param, ParamValues};
use crate::effects::{ChainRun, Echo, Effects, MixFilter};
use crate::music::{mix_into, render_played_note, HitSound, MusicEngine, NoteEvent, Played, RenderOptions, Routing, TimelineEntry};
use crate::sampler::SamplerRef;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

/// Frames mixed at a time.
pub const BLOCK: usize = 512;
/// Frames between two looks at the song's parameters (the mix glides in between).
const MIX_STEP: usize = 32;
/// How far ahead notes are rendered, so the notes of a bar line are ready before it.
const LOOKAHEAD_SECONDS: f64 = 1.0;
/// At most this many frames of notes are rendered ahead each block: a bar line's chord
/// is spread over the blocks before it instead of landing in one.
const PREPARE_FRAMES: usize = 16 * BLOCK;
/// A line with effects is rendered as one buffer (its chain hears the whole line), so it
/// is prepared well ahead, one line at a time: each block mixes up to `LINE_NOTE_FRAMES`
/// of its notes, then runs `LINE_CHAIN_FRAMES` of its chain.
const LINE_LOOKAHEAD_SECONDS: f64 = 30.0;
const LINE_NOTE_FRAMES: usize = 64 * BLOCK;
const LINE_CHAIN_FRAMES: usize = 256 * BLOCK;

/// The most `humanize` moves a note or hit ahead of the beat (seconds), with a margin.
const HUMANIZE_EARLY: f64 = 0.015;

/// What the offline render measured about a song's mix, so real-time playback sits at
/// the same level. Measuring renders the whole song once; a game can keep these
/// numbers and pass them in next time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    /// The drum-bus compressor's threshold and make-up gain.
    pub drum_threshold: f32,
    pub drum_makeup: f32,
    /// The gain the offline render normalises by (with a `master` line: the gain that
    /// brings the mix's peak to -1 dBFS going into the master bus).
    pub master_gain: f32,
    /// The master bus's gain after its chain, as the render measured it (1 without a
    /// `master` line; see [`crate::master::MasterReport::post`]).
    pub master_post: f32,
}

impl Levels {
    /// The levels of an offline render already made (with normalising on).
    pub fn of_render(render: &crate::music::RenderedSong) -> Levels {
        let peak = render.peak_before_normalize;
        Levels {
            drum_threshold: render.drum_bus.0,
            drum_makeup: render.drum_bus.1,
            master_gain: if peak > 1e-6 { 0.89 / peak } else { 1.0 },
            master_post: render.master.map_or(1.0, |m| m.post),
        }
    }

    /// Render the song offline once and read its levels.
    /// Measured at the rate the song will play at (see [`Performance::new`]).
    pub fn measure(engine: &MusicEngine, sample_rate: u32, looping: bool) -> Levels {
        let sample_rate = sample_rate.clamp(*crate::driver::SAMPLE_RATES.start(), *crate::driver::SAMPLE_RATES.end());
        Levels::of_render(&engine.render_with(sample_rate, &RenderOptions { seamless_loop: looping, ..RenderOptions::default() }))
    }
}

/// A note as planned (see [`Played::Note`]).
#[derive(Clone)]
struct PlannedNote {
    at: f64,
    held: f64,
    offset: f64,
    note: NoteEvent,
    glide: Vec<(f64, f64)>,
    swell: Option<(f32, f32)>,
    left: f32,
    right: f32,
}

enum Event {
    Hit {
        audio: Arc<Vec<f32>>,
        left: f32,
        right: f32,
    },
    Note(Box<PlannedNote>),
    /// A line with effects or ramps: its notes are mixed, then run through them together,
    /// following its ramps.
    Line {
        notes: Vec<PlannedNote>,
        effects: Arc<Effects>,
        left: f32,
        right: f32,
        automation: Option<Arc<Automation>>,
    },
    Kick,
}

struct Scheduled {
    at: f64,
    track: usize,
    /// Its intensity layer (`layer N`), which parameters can turn up or down.
    layer: u8,
    event: Event,
    /// How much goes to the hall's bus and to the echo.
    sends: (f32, f32),
}

/// A line with effects being prepared a little at a time.
struct LineJob {
    index: usize,
    generation: u64,
    /// Joined partway through once ready (the pass it plays in), instead of kept for its start.
    join: Option<u64>,
    buffer: Vec<f32>,
    next_note: usize,
    chain: ChainRun,
}

impl LineJob {
    fn new(index: usize, generation: u64) -> LineJob {
        LineJob { index, generation, join: None, buffer: Vec::new(), next_note: 0, chain: ChainRun::default() }
    }

    /// The finished line (None if it has no sound).
    fn audio(self) -> Option<Arc<Vec<f32>>> {
        (!self.buffer.is_empty()).then(|| Arc::new(self.buffer))
    }
}

/// A sound being played: mono audio placed in the stereo field.
struct Voice {
    data: Arc<Vec<f32>>,
    start: u64,
    left: f32,
    right: f32,
    track: usize,
    layer: u8,
    drums: bool,
    /// How much goes to the hall's bus and to the echo.
    sends: (f32, f32),
    /// Frames of `data` already gone by when it starts (a line joined partway through).
    skip: usize,
    /// A line with effects (one long sound, faded out when the song jumps).
    line: bool,
    /// Frames it fades in over (a line joined partway through).
    fade_in: usize,
    /// A line of the version played before an edit: it plays on until this version's
    /// line on its track has joined, then fades as that one fades in.
    waiting: bool,
    /// A line whose place or sends move (its ramps).
    moving: Option<VoiceMoving>,
}

/// A line's ramps as its voice reads them while mixing.
struct VoiceMoving {
    automation: Arc<Automation>,
    /// Seconds of the line per frame of its audio (it was made at the speed then).
    seconds_per_frame: f64,
    /// Frames of the line before the voice's audio (a line faded out partway).
    offset: usize,
}

impl Voice {
    /// The output frame after its last sample.
    fn end(&self) -> u64 {
        self.start + self.data.len().saturating_sub(self.skip) as u64
    }
}

/// How long a line with effects fades out when the song jumps away from it.
const LINE_FADE_SECONDS: f64 = 0.02;

/// A gain that glides to its target.
#[derive(Clone, Copy)]
struct Ramp {
    value: f32,
    target: f32,
    step: f32,
}

impl Ramp {
    fn new(value: f32) -> Ramp {
        Ramp { value, target: value, step: 0.0 }
    }

    /// Move to `target` over `frames` (at once if that is not a finite number).
    /// A target that is not a finite number is ignored.
    fn set(&mut self, target: f32, frames: f32) {
        if !target.is_finite() {
            return;
        }
        self.target = target;
        self.step = if frames.is_finite() && frames > 1.0 { (target - self.value).abs() / frames } else { f32::INFINITY };
    }

    fn next(&mut self) -> f32 {
        if self.value != self.target {
            if (self.target - self.value).abs() <= self.step {
                self.value = self.target;
            } else {
                self.value += self.step.copysign(self.target - self.value);
            }
        }
        self.value
    }

    fn silent(&self) -> bool {
        self.value == 0.0 && self.target == 0.0
    }
}

/// Uniformly partitioned overlap-save convolution: the hall, a block at a time, with
/// no added latency (the dry block is complete before its reverb is worked out).
struct Convolver {
    /// The response's partitions, as half spectra (bins 0..=BLOCK), left and right.
    parts: Vec<(Vec<(f64, f64)>, Vec<(f64, f64)>)>,
    /// Spectra of the last inputs, newest at `position`.
    history: Vec<Vec<(f64, f64)>>,
    position: usize,
    window: Vec<f64>,
    scratch: Vec<(f64, f64)>,
    sum: (Vec<(f64, f64)>, Vec<(f64, f64)>),
    /// The FFT's twiddle factors, both ways (the same every block).
    twiddles: (crate::reverb::Twiddles, crate::reverb::Twiddles),
}

impl Convolver {
    fn new(left: &[f32], right: &[f32]) -> Convolver {
        let size = BLOCK * 2;
        let count = left.len().max(right.len()).div_ceil(BLOCK).max(1);
        let spectrum = |ir: &[f32], p: usize| {
            let mut buffer = vec![(0.0f64, 0.0f64); size];
            for (i, h) in ir.iter().skip(p * BLOCK).take(BLOCK).enumerate() {
                buffer[i].0 = *h as f64;
            }
            crate::reverb::fft(&mut buffer, false);
            buffer.truncate(BLOCK + 1);
            buffer
        };
        Convolver {
            parts: (0..count).map(|p| (spectrum(left, p), spectrum(right, p))).collect(),
            history: vec![vec![(0.0, 0.0); BLOCK + 1]; count],
            position: 0,
            window: vec![0.0; size],
            scratch: vec![(0.0, 0.0); size],
            sum: (vec![(0.0, 0.0); BLOCK + 1], vec![(0.0, 0.0); BLOCK + 1]),
            twiddles: (crate::reverb::Twiddles::new(size, false), crate::reverb::Twiddles::new(size, true)),
        }
    }

    /// Add `wet` times the response to `mid` (one block) into `left` and `right`.
    fn process(&mut self, mid: &[f32], left: &mut [f32], right: &mut [f32], wet: f32) {
        let size = BLOCK * 2;
        self.window.copy_within(BLOCK.., 0);
        for (w, m) in self.window[BLOCK..].iter_mut().zip(mid) {
            *w = *m as f64;
        }
        for (s, w) in self.scratch.iter_mut().zip(&self.window) {
            *s = (*w, 0.0);
        }
        crate::reverb::fft_with(&mut self.scratch, &self.twiddles.0);
        self.position = (self.position + 1) % self.history.len();
        self.history[self.position].copy_from_slice(&self.scratch[..=BLOCK]);

        let count = self.parts.len();
        let (sum_l, sum_r) = (&mut self.sum.0, &mut self.sum.1);
        for (l, r) in sum_l.iter_mut().zip(sum_r.iter_mut()) {
            *l = (0.0, 0.0);
            *r = (0.0, 0.0);
        }
        for p in 0..count {
            let x = &self.history[(self.position + count - p) % count];
            let (hl, hr) = &self.parts[p];
            // Over slices, so the loop has no bounds checks (the same sums, bin by bin).
            for ((((l, r), &(a, b)), &(c, d)), &(e, f)) in sum_l.iter_mut().zip(sum_r.iter_mut()).zip(x).zip(hl).zip(hr) {
                l.0 += a * c - b * d;
                l.1 += a * d + b * c;
                r.0 += a * e - b * f;
                r.1 += a * f + b * e;
            }
        }
        for (sum, out) in [(&self.sum.0, left), (&self.sum.1, right)] {
            // The full spectrum of a real signal, then back; the last half is the output.
            self.scratch[..=BLOCK].copy_from_slice(&sum[..=BLOCK]);
            for (k, s) in sum.iter().enumerate().take(BLOCK).skip(1) {
                self.scratch[size - k] = (s.0, -s.1);
            }
            crate::reverb::fft_with(&mut self.scratch, &self.twiddles.1);
            for (o, y) in out.iter_mut().zip(&self.scratch[BLOCK..]) {
                *o += wet * y.0 as f32;
            }
        }
    }
}

/// How a track is asked to play.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackWish {
    pub gain: f32,
    /// Seconds the last gain change fades over.
    pub fade: f32,
    pub muted: bool,
    pub soloed: bool,
    /// Another of the song's instruments (None: its own).
    pub instrument: Option<String>,
}

impl Default for TrackWish {
    fn default() -> Self {
        TrackWish { gain: 1.0, fade: 0.0, muted: false, soloed: false, instrument: None }
    }
}

/// The changes a performance listens to (set from any thread, read once a block).
/// Tracks go by name, so the wishes carry over to a new version of the song.
#[derive(Clone)]
struct Wishes {
    speed: f64,
    transpose: i32,
    volume: (f32, f32),
    tracks: HashMap<String, TrackWish>,
    /// A jump (seconds) and which request it was (the same place can be asked twice).
    seek: Option<(f64, u64)>,
    /// Parameters asked for: value, seconds to get there, and which request it was.
    params: HashMap<String, (f32, f32, u64)>,
    changed: u64,
}

impl Default for Wishes {
    fn default() -> Self {
        Wishes { speed: 1.0, transpose: 0, volume: (1.0, 0.0), tracks: HashMap::new(), seek: None, params: HashMap::new(), changed: 0 }
    }
}

/// A song being played in real time. Call [`Performance::next_block`] for audio.
pub struct Performance {
    sample_rate: u32,
    events: Vec<Scheduled>,
    tracks: Vec<String>,
    drum_tracks: Vec<bool>,
    timeline: Vec<TimelineEntry>,
    seconds: f64,
    looping: bool,
    instruments: HashMap<String, SamplerRef>,

    // Where the song is: event `cursor` of pass `pass`, and how song time maps to frames.
    cursor: usize,
    pass: u64,
    frame: u64,
    anchor_frame: u64,
    anchor_time: f64,
    speed: f64,
    transpose: i32,
    overrides: Vec<Option<SamplerRef>>,
    gains: Vec<Ramp>,
    volume: Ramp,
    voices: Vec<Voice>,
    finished: bool,
    /// Notes rendered ahead of time, by event: (generation, audio).
    prepared: HashMap<usize, (u64, Arc<Vec<f32>>)>,
    /// The next event (index, pass) to render ahead.
    prepare_at: (usize, u64),
    /// Changes whenever the tempo, key or an instrument changes (renders made before are stale).
    generation: u64,
    /// The line with effects being prepared, and the next event to look at for one.
    line_job: Option<LineJob>,
    line_at: (usize, u64),
    /// Lines with effects to join partway through (the song jumped into them): event and pass.
    joining: Vec<(usize, u64)>,

    // The mix.
    levels: Levels,
    envelope: f32,
    attack: f32,
    release: f32,
    sidechain: f32,
    kicks: Vec<f64>,
    last_kick: Option<f64>,
    reverb: Option<(Convolver, f32)>,
    /// What the reverb is (amount, room), to tell whether a new version can keep its tail.
    reverb_kind: (u32, Option<String>),
    /// Seconds (heard, whatever the speed) the hall and the echo ring past the song's end.
    tail: f64,
    routing: Routing,
    echo: Option<Echo>,
    track_gain: Vec<Vec<f32>>,
    /// The song's parameters (`param danger`) and what follows them, where the game has
    /// them, and the mix they make: at the end of the last block, and across this one.
    params: Vec<Param>,
    controls: Vec<Control>,
    param_values: ParamValues,
    mix: MixState,
    mix_steps: Vec<MixState>,
    layer_gain: Vec<[f32; 10]>,
    mix_volume: Vec<f32>,
    mix_filter: [MixFilter; 2],
    /// The song's master bus (`master ...`), if it has one.
    master: Option<crate::master::MasterBus>,
    bus: [Vec<f32>; 4],
    /// What the drums and the music send to the hall and the echo, this block.
    send_bus: [Vec<f32>; 4],
}

impl Performance {
    /// Prepare a song for real-time playback (with levels measured offline: see [`Levels`]).
    ///
    /// `sample_rate` runs from 8000 to 192000 Hz ([`crate::driver::SAMPLE_RATES`]): a rate
    /// outside that is taken as the nearest one in it (see [`Player::sample_rate`]).
    pub fn new(engine: &MusicEngine, sample_rate: u32, levels: Levels, looping: bool) -> Performance {
        let sample_rate = sample_rate.clamp(*crate::driver::SAMPLE_RATES.start(), *crate::driver::SAMPLE_RATES.end());
        let plan = engine.plan(sample_rate, &RenderOptions::default());
        let mut tracks: Vec<String> = Vec::new();
        let mut drum_tracks: Vec<bool> = Vec::new();
        let mut track_of = |name: &str, drums: bool| match tracks.iter().position(|t| t == name) {
            Some(i) => i,
            None => {
                tracks.push(name.to_string());
                drum_tracks.push(drums);
                tracks.len() - 1
            }
        };
        let mut hit_cache: HashMap<(usize, u32), Arc<Vec<f32>>> = HashMap::new();
        let mut events: Vec<Scheduled> = Vec::new();
        let mut lines: HashMap<usize, Vec<PlannedNote>> = HashMap::new();
        let routing = engine.routing();
        for item in plan.played {
            let sends = item.sends();
            let sends = (if routing.custom { routing.reverb_gain(sends) } else { 0.0 }, sends.delay);
            match item {
                Played::Hit { at, track, sound, gain, left, right, layer, .. } => {
                    let audio = match sound {
                        HitSound::Rendered(audio) => audio,
                        HitSound::Recorded(audio, rate) => {
                            let key = (Arc::as_ptr(&audio) as usize, rate);
                            hit_cache.entry(key).or_insert_with(|| Arc::new(recorded_hit(&audio, rate, sample_rate))).clone()
                        }
                    };
                    let track = track_of(&track, true);
                    events.push(Scheduled { at, track, layer, event: Event::Hit { audio, left: gain * left, right: gain * right }, sends });
                }
                Played::Note { at, held, offset, note, glide, swell, line, left, right, track, layer } => {
                    let planned = PlannedNote { at, held, offset, note, glide, swell, left, right };
                    match line {
                        Some((id, _)) => lines.entry(id).or_default().push(planned),
                        None => {
                            let track = track_of(&track, false);
                            events.push(Scheduled { at, track, layer, event: Event::Note(Box::new(planned)), sends });
                        }
                    }
                }
                Played::Line { id, start, effects, left, right, track, automation, layer } => {
                    let notes = lines.remove(&id).unwrap_or_default();
                    if !notes.is_empty() {
                        let track = track_of(&track, false);
                        let event = Event::Line { notes, effects, left, right, automation };
                        events.push(Scheduled { at: start, track, layer, event, sends });
                    }
                }
            }
        }
        let kick_track = tracks.iter().position(|t| t == "kick").unwrap_or(usize::MAX);
        events.extend(plan.kicks.iter().map(|&at| Scheduled { at, track: kick_track, layer: 0, event: Event::Kick, sends: (0.0, 0.0) }));
        events.sort_by(|a, b| a.at.total_cmp(&b.at));

        let reverb_amount = routing.hall;
        let reverb = (reverb_amount > 0.0).then(|| {
            let (left, right, wet) = crate::reverb::responses(reverb_amount, engine.room.as_deref(), sample_rate);
            (Convolver::new(&left, &right), wet)
        });
        let sr = sample_rate as f32;
        let count = tracks.len();
        let instruments = engine.instruments.clone();
        let mut performance = Performance {
            sample_rate,
            events,
            tracks,
            drum_tracks,
            timeline: plan.timeline,
            seconds: plan.seconds,
            looping,
            instruments,
            cursor: 0,
            pass: 0,
            frame: 0,
            anchor_frame: 0,
            anchor_time: 0.0,
            speed: 1.0,
            transpose: 0,
            overrides: vec![None; count],
            gains: vec![Ramp::new(1.0); count],
            volume: Ramp::new(1.0),
            voices: Vec::new(),
            finished: false,
            prepared: HashMap::new(),
            prepare_at: (0, 0),
            generation: 0,
            line_job: None,
            line_at: (0, 0),
            joining: Vec::new(),
            levels,
            envelope: 0.0,
            attack: (-1.0 / (0.002 * sr)).exp(),
            release: (-1.0 / (0.08 * sr)).exp(),
            sidechain: engine.sidechain,
            kicks: Vec::new(),
            last_kick: None,
            reverb,
            reverb_kind: (reverb_amount.to_bits(), engine.room.as_ref().map(|r| r.name.clone())),
            tail: 4f64
                .max(if reverb_amount > 0.0 { crate::reverb::tail_for(reverb_amount, engine.room.as_deref()) } else { 0.0 })
                .max(routing.echo_beat.map_or(0.0, Echo::tail_seconds)),
            routing,
            echo: routing.echo_beat.map(|beat| Echo::new(beat, sample_rate)),
            track_gain: vec![vec![1.0; BLOCK]; count],
            params: engine.params.clone(),
            controls: engine.controls.clone(),
            param_values: ParamValues::default(),
            mix: ParamValues::default().mix(&engine.controls, &engine.params),
            mix_steps: vec![MixState::default(); BLOCK / MIX_STEP + 1],
            layer_gain: vec![[1.0; 10]; BLOCK],
            mix_volume: vec![1.0; BLOCK],
            mix_filter: Default::default(),
            master: (!engine.master.is_empty()).then(|| crate::master::MasterBus::new(&engine.master, levels.master_post, sample_rate)),
            bus: [vec![0.0; BLOCK], vec![0.0; BLOCK], vec![0.0; BLOCK], vec![0.0; BLOCK]],
            send_bus: [vec![0.0; BLOCK], vec![0.0; BLOCK], vec![0.0; BLOCK], vec![0.0; BLOCK]],
        };
        // The song's opening is rendered here, off the audio thread.
        performance.prepare(true);
        performance
    }

    /// A performance of nothing (a placeholder).
    fn empty(sample_rate: u32) -> Performance {
        Performance::new(
            &MusicEngine::new(),
            sample_rate,
            Levels { drum_threshold: 0.0, drum_makeup: 1.0, master_gain: 1.0, master_post: 1.0 },
            false,
        )
    }

    /// The song's tracks: its instrument lines (by name) and drums.
    pub fn tracks(&self) -> &[String] {
        &self.tracks
    }

    /// The sampled instruments the song declares (any track can switch to one).
    pub fn instruments(&self) -> Vec<String> {
        let mut names: Vec<String> = self.instruments.keys().cloned().collect();
        names.sort();
        names
    }

    pub fn timeline(&self) -> &[TimelineEntry] {
        &self.timeline
    }

    /// Length of the song, in seconds at its own tempo.
    pub fn seconds(&self) -> f64 {
        self.seconds
    }

    /// Where the song is, in seconds of the song (at its own tempo) from its start.
    pub fn position(&self) -> f64 {
        let t = self.time_at(self.frame as f64);
        if self.seconds > 0.0 {
            t.rem_euclid(self.seconds)
        } else {
            0.0
        }
    }

    /// Whether a song that does not loop has played to the end and rung out.
    pub fn finished(&self) -> bool {
        self.finished
    }

    fn track(&self, name: &str) -> Option<usize> {
        self.tracks.iter().position(|t| t == name)
    }

    /// Play faster or slower (1 is the song's own tempo). Notes start at the new pace
    /// straight away; drum hits keep their sound. A speed that is not a finite
    /// number is ignored.
    pub fn set_speed(&mut self, speed: f64) {
        if !speed.is_finite() {
            return;
        }
        let speed = speed.clamp(0.25, 4.0);
        self.anchor_time = self.time_at(self.frame as f64);
        self.anchor_frame = self.frame;
        if speed != self.speed {
            self.restart_preparing();
        }
        self.speed = speed;
    }

    /// Move every note up or down by semitones (drums stay where they are).
    pub fn set_transpose(&mut self, semitones: i32) {
        let semitones = semitones.clamp(-24, 24);
        if semitones != self.transpose {
            self.restart_preparing();
        }
        self.transpose = semitones;
    }

    /// Fade a track to a gain (1 as written, 0 silent) over `fade` seconds.
    pub fn set_gain(&mut self, track: &str, gain: f32, fade: f32) -> bool {
        let Some(i) = self.track(track) else { return false };
        self.gains[i].set(gain.max(0.0), fade * self.sample_rate as f32);
        true
    }

    /// The whole song's volume (1 as rendered).
    pub fn set_volume(&mut self, volume: f32, fade: f32) {
        self.volume.set(volume.max(0.0), fade * self.sample_rate as f32);
    }

    /// Play a track's notes on another of the song's instruments (None: its own).
    pub fn set_instrument(&mut self, track: &str, instrument: Option<&str>) -> Result<(), String> {
        let i = self.track(track).ok_or_else(|| format!("No track '{}'", track))?;
        if self.drum_tracks[i] {
            return Err(format!("'{}' is a drum; only instrument lines can change instrument", track));
        }
        self.overrides[i] = match instrument {
            None => None,
            Some(name) => Some(
                self.instruments
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("No instrument '{}' in this song (it has: {})", name, self.instruments().join(", ")))?,
            ),
        };
        self.restart_preparing();
        Ok(())
    }

    /// Forget the notes rendered ahead (the tempo, key or an instrument changed, or the
    /// song jumped): they are rendered again as they come up.
    fn restart_preparing(&mut self) {
        self.generation += 1;
        self.forget_prepared();
    }

    fn forget_prepared(&mut self) {
        self.prepared.clear();
        self.prepare_at = (self.cursor, self.pass);
        if let Some(pass) = self.line_job.as_ref().and_then(|job| job.join.map(|pass| (job.index, pass))) {
            self.joining.push(pass);
        }
        self.line_job = None;
        self.line_at = (self.cursor, self.pass);
    }

    /// Render ahead: the notes of the next [`LOOKAHEAD_SECONDS`] and the lines with effects of
    /// the next [`LINE_LOOKAHEAD_SECONDS`], a block's share of each (all of them when `all`).
    fn prepare(&mut self, all: bool) {
        let unlimited = |budget: usize| if all { usize::MAX } else { budget };
        self.prepare_notes(unlimited(PREPARE_FRAMES));
        self.prepare_lines(unlimited(LINE_NOTE_FRAMES), unlimited(LINE_CHAIN_FRAMES));
        self.release_waiting();
    }

    /// The event after `at` (index, pass), and where it sounds; None past the end of a song
    /// that does not loop.
    fn following(&self, at: (usize, u64)) -> Option<(usize, u64, f64)> {
        let (mut index, mut pass) = at;
        if index >= self.events.len() {
            if !self.looping || self.events.is_empty() || self.seconds <= 0.0 {
                return None;
            }
            index = 0;
            pass += 1;
        }
        Some((index, pass, self.frame_at(pass as f64 * self.seconds + self.events[index].at)))
    }

    /// Render the notes of the next [`LOOKAHEAD_SECONDS`], at most `budget` frames of them.
    fn prepare_notes(&mut self, budget: usize) {
        if (self.prepare_at.1, self.prepare_at.0) < (self.pass, self.cursor) {
            self.prepare_at = (self.cursor, self.pass);
        }
        let horizon = self.frame as f64 + LOOKAHEAD_SECONDS * self.sample_rate as f64;
        let mut spent = 0;
        while spent < budget {
            let Some((index, pass, at)) = self.following(self.prepare_at) else { return };
            if at >= horizon {
                return;
            }
            self.prepare_at = (index + 1, pass);
            let track = self.events[index].track;
            let note = matches!(self.events[index].event, Event::Note(_));
            if !note || self.gains[track].silent() || self.prepared.get(&index).is_some_and(|(g, _)| *g == self.generation) {
                continue;
            }
            if let Some(data) = self.render_event(index) {
                spent += data.len().max(1);
                self.prepared.insert(index, (self.generation, data));
            }
        }
    }

    /// A note's or a line's audio, as it will play now (None for drum hits and the kick).
    fn render_event(&self, index: usize) -> Option<Arc<Vec<f32>>> {
        let track = self.events[index].track;
        match &self.events[index].event {
            Event::Note(planned) => {
                let clock = crate::music::profiling().then(std::time::Instant::now);
                let data = self.render(planned, track);
                if let Some(clock) = clock.filter(|c| c.elapsed().as_secs_f64() > 0.01) {
                    eprintln!(
                        "slow note: {} at {:.2}s held {:.2}s -> {} frames in {:.1} ms",
                        self.tracks[track],
                        planned.at,
                        planned.held,
                        data.len(),
                        clock.elapsed().as_secs_f64() * 1000.0
                    );
                }
                Some(Arc::new(data))
            }
            Event::Line { .. } => {
                let mut job = LineJob::new(index, self.generation);
                self.advance_line(&mut job, usize::MAX, usize::MAX);
                job.audio()
            }
            Event::Hit { .. } | Event::Kick => None,
        }
    }

    /// Prepare the lines with effects of the next [`LINE_LOOKAHEAD_SECONDS`], one at a time,
    /// mixing at most `notes` frames of their notes and running `chain` frames of their chains.
    fn prepare_lines(&mut self, mut notes: usize, mut chain: usize) {
        if (self.line_at.1, self.line_at.0) < (self.pass, self.cursor) {
            self.line_at = (self.cursor, self.pass);
        }
        let horizon = self.frame as f64 + LINE_LOOKAHEAD_SECONDS * self.sample_rate as f64;
        while notes > 0 && chain > 0 {
            let mut job = match self.line_job.take() {
                Some(job) => job,
                None if !self.joining.is_empty() => {
                    let (index, pass) = self.joining.remove(0);
                    // Rendered ahead already (a new version prepares its opening): joined now.
                    if let Some((_, audio)) = self.prepared.get(&index).filter(|(g, _)| *g == self.generation) {
                        self.join_line(index, pass, audio.clone());
                        continue;
                    }
                    LineJob { join: Some(pass), ..LineJob::new(index, self.generation) }
                }
                None => {
                    let Some((index, pass, at)) = self.following(self.line_at) else { return };
                    if at >= horizon {
                        return;
                    }
                    self.line_at = (index + 1, pass);
                    let fresh = self.prepared.get(&index).is_some_and(|(g, _)| *g == self.generation);
                    if !matches!(self.events[index].event, Event::Line { .. }) || fresh || self.gains[self.events[index].track].silent() {
                        continue;
                    }
                    LineJob::new(index, self.generation)
                }
            };
            let (used_notes, used_chain, done) = self.advance_line(&mut job, notes, chain);
            notes = notes.saturating_sub(used_notes);
            chain = chain.saturating_sub(used_chain);
            if !done {
                self.line_job = Some(job);
                return;
            }
            let (index, generation, join) = (job.index, job.generation, job.join);
            let Some(audio) = job.audio() else { continue };
            match join {
                Some(pass) => self.join_line(index, pass, audio),
                None => {
                    self.prepared.insert(index, (generation, audio));
                }
            }
        }
    }

    /// Start a line that began before now partway through, in time with the song.
    fn join_line(&mut self, index: usize, pass: u64, data: Arc<Vec<f32>>) {
        let Event::Line { left, right, .. } = self.events[index].event else { return };
        let began = self.frame_at(pass as f64 * self.seconds + self.events[index].at);
        let skip = (self.frame as f64 - began).round().max(0.0) as usize;
        if skip >= data.len() {
            return;
        }
        let (track, sends) = (self.events[index].track, self.events[index].sends);
        let fade_in = (LINE_FADE_SECONDS * self.sample_rate as f64) as usize;
        let moving = self.voice_moving(index);
        self.voices.push(Voice {
            data,
            start: self.frame,
            left,
            right,
            track,
            layer: self.events[index].layer,
            drums: false,
            sends,
            skip,
            line: true,
            fade_in,
            waiting: false,
            moving,
        });
    }

    /// The ramps a line's voice reads while mixing (None when its place and sends stay put).
    fn voice_moving(&self, index: usize) -> Option<VoiceMoving> {
        let Event::Line { automation: Some(automation), .. } = &self.events[index].event else { return None };
        automation.places().then(|| VoiceMoving {
            automation: automation.clone(),
            seconds_per_frame: self.speed / self.sample_rate as f64,
            offset: 0,
        })
    }

    /// Fade out the lines with effects that are playing (the song jumps away from them).
    fn fade_lines(&mut self) {
        self.fade_voices(|_| true);
    }

    /// Fade out the lines with effects that `chosen` picks.
    fn fade_voices(&mut self, chosen: impl Fn(&Voice) -> bool) {
        let fade = (LINE_FADE_SECONDS * self.sample_rate as f64) as usize;
        for voice in self.voices.iter_mut().filter(|v| v.line && chosen(v)) {
            let from = self.frame.saturating_sub(voice.start) as usize;
            let tail = &voice.data[(from + voice.skip).min(voice.data.len())..(from + voice.skip + fade).min(voice.data.len())];
            let faded: Vec<f32> = tail
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let into = if from + i < voice.fade_in { (from + i) as f32 / voice.fade_in as f32 } else { 1.0 };
                    s * into * (1.0 - i as f32 / fade as f32)
                })
                .collect();
            let moving = voice.moving.take().map(|m| VoiceMoving { offset: m.offset + from + voice.skip, ..m });
            *voice = Voice {
                data: Arc::new(faded),
                start: self.frame.max(voice.start),
                skip: 0,
                line: false,
                fade_in: 0,
                waiting: false,
                moving,
                ..*voice
            };
        }
    }

    /// Fade the old version's lines whose track has no line of this version left to join.
    fn release_waiting(&mut self) {
        if !self.voices.iter().any(|v| v.waiting) {
            return;
        }
        let joining: Vec<usize> = self
            .joining
            .iter()
            .map(|&(index, _)| index)
            .chain(self.line_job.as_ref().filter(|job| job.join.is_some()).map(|job| job.index))
            .map(|index| self.events[index].track)
            .collect();
        self.fade_voices(|v| v.waiting && !joining.contains(&v.track));
    }

    /// The lines with effects sounding at `seconds` (in this pass) that start before it: they
    /// are joined partway through once prepared.
    fn join_lines_at(&mut self, seconds: f64) {
        self.joining.clear();
        for (index, event) in self.events.iter().enumerate().take(self.cursor) {
            let Event::Line { notes, .. } = &event.event else { continue };
            // Where its notes end, with room for their release.
            let end = notes.iter().map(|n| n.at + n.held).fold(f64::MIN, f64::max) + 2.0;
            if end > seconds && !self.gains[event.track].silent() {
                self.joining.push((index, self.pass));
            }
        }
    }

    /// Mix up to `notes` frames of a line's notes, then run up to `chain` frames of its chain.
    /// Returns the frames used of each, and whether the line is done.
    fn advance_line(&self, job: &mut LineJob, notes: usize, chain: usize) -> (usize, usize, bool) {
        let Event::Line { notes: planned, effects, automation, .. } = &self.events[job.index].event else {
            return (0, 0, true);
        };
        let track = self.events[job.index].track;
        let line_start = self.events[job.index].at;
        let sr = self.sample_rate as f64;
        let mut mixed = 0;
        while job.next_note < planned.len() {
            if mixed >= notes {
                return (mixed, 0, false);
            }
            let note = &planned[job.next_note];
            let data = self.render(note, track);
            let offset = if self.speed == 1.0 {
                ((note.at * sr).round() as usize).saturating_sub((line_start * sr).round() as usize)
            } else {
                ((note.at - line_start).max(0.0) / self.speed * sr).round() as usize
            };
            mix_into(&mut job.buffer, offset, &data, 1.0);
            mixed += data.len().max(1);
            job.next_note += 1;
        }
        if job.buffer.is_empty() {
            return (mixed, 0, true);
        }
        let moving = automation.as_deref().map(|a| crate::effects::Moving { automation: a, seconds_per_frame: self.speed / sr });
        let (done, used) = job.chain.step_moving(&mut job.buffer, &effects.chain, self.sample_rate, chain, moving);
        (mixed, used, done)
    }

    /// Jump to a point of the song (seconds at its own tempo). Sounds already playing ring on.
    /// A time that is not a finite number is ignored.
    pub fn seek(&mut self, seconds: f64) {
        if !seconds.is_finite() {
            return;
        }
        let seconds = seconds.clamp(0.0, self.seconds.max(0.0));
        let pass_start = self.pass as f64 * self.seconds;
        // `humanize` moves a downbeat up to 12 ms early: it still belongs to the place jumped to.
        self.cursor = self.events.partition_point(|e| e.at < seconds - HUMANIZE_EARLY);
        self.anchor_time = pass_start + seconds;
        self.anchor_frame = self.frame;
        self.last_kick = None;
        self.finished = false;
        self.joining.clear();
        self.forget_prepared();
        self.fade_lines();
        self.join_lines_at(seconds);
    }

    /// Song time (seconds, counting passes) at an output frame.
    fn time_at(&self, frame: f64) -> f64 {
        self.anchor_time + (frame - self.anchor_frame as f64) * self.speed / self.sample_rate as f64
    }

    /// Output frame (fractional) at a song time.
    fn frame_at(&self, time: f64) -> f64 {
        self.anchor_frame as f64 + (time - self.anchor_time) / self.speed * self.sample_rate as f64
    }

    /// Fill one block: `left` and `right` are [`BLOCK`] frames long.
    pub fn next_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        debug_assert!(left.len() == BLOCK && right.len() == BLOCK);
        let start = self.frame;
        let end = start + BLOCK as u64;
        self.schedule(end);

        // Each track's gain across the block; a solo or mute is just a gain.
        for (ramp, curve) in self.gains.iter_mut().zip(self.track_gain.iter_mut()) {
            for g in curve.iter_mut() {
                *g = ramp.next();
            }
        }
        let mixing = self.mix_block();
        let [music_l, music_r, drums_l, drums_r] = &mut self.bus;
        let [music_hall, drums_hall, music_echo, drums_echo] = &mut self.send_bus;
        let routing = &self.routing;
        let layer_gain = &self.layer_gain;
        for b in [
            &mut *music_l,
            &mut *music_r,
            &mut *drums_l,
            &mut *drums_r,
            &mut *music_hall,
            &mut *drums_hall,
            &mut *music_echo,
            &mut *drums_echo,
        ] {
            b.iter_mut().for_each(|s| *s = 0.0);
        }
        self.voices.retain(|voice| {
            let from = voice.start.max(start);
            let until = voice.end().min(end);
            let gains = self.track_gain.get(voice.track);
            let (l, r) = if voice.drums { (&mut *drums_l, &mut *drums_r) } else { (&mut *music_l, &mut *music_r) };
            let (hall, echo) = if voice.drums { (&mut *drums_hall, &mut *drums_echo) } else { (&mut *music_hall, &mut *music_echo) };
            let mid = 0.5 * (voice.left + voice.right);
            for f in from..until {
                let k = (f - voice.start) as usize;
                let s = voice.data[k + voice.skip];
                let s = if k < voice.fade_in { s * k as f32 / voice.fade_in as f32 } else { s };
                let i = (f - start) as usize;
                let g = gains.map_or(1.0, |g| g[i]);
                let g = if mixing { g * layer_gain[i][(voice.layer as usize).min(9)] } else { g };
                let (left, right, mid, sends) = match &voice.moving {
                    // A line whose place and sends move (as offline: see `MusicEngine::render_with`).
                    Some(m) => {
                        let seconds = (k + voice.skip + m.offset) as f64 * m.seconds_per_frame;
                        let (left, right, hall, echo) = m.automation.placement(seconds, voice.left, voice.right, voice.sends, routing);
                        (left, right, 0.5 * (left + right), (hall, echo))
                    }
                    None => (voice.left, voice.right, mid, voice.sends),
                };
                l[i] += s * left * g;
                r[i] += s * right * g;
                if sends.0 > 0.0 {
                    hall[i] += s * mid * g * sends.0;
                }
                if sends.1 > 0.0 {
                    echo[i] += s * mid * g * sends.1;
                }
            }
            voice.end() > end
        });
        // A sample that is not a number would stay in the compressor, the hall and the echo
        // for good: it plays as silence instead.
        for b in [
            &mut *music_l,
            &mut *music_r,
            &mut *drums_l,
            &mut *drums_r,
            &mut *music_hall,
            &mut *drums_hall,
            &mut *music_echo,
            &mut *drums_echo,
        ] {
            b.iter_mut().filter(|s| !s.is_finite()).for_each(|s| *s = 0.0);
        }

        // The drum-bus compressor (as offline, with the levels it measured).
        let (threshold, makeup) = (self.levels.drum_threshold, self.levels.drum_makeup);
        if threshold > 0.0 {
            for i in 0..BLOCK {
                let level = drums_l[i].abs().max(drums_r[i].abs());
                let coeff = if level > self.envelope { self.attack } else { self.release };
                self.envelope = coeff * self.envelope + (1.0 - coeff) * level;
                let gain =
                    if self.envelope > threshold { threshold * (self.envelope / threshold).powf(1.0 / 3.0) / self.envelope } else { 1.0 };
                drums_l[i] *= gain * makeup;
                drums_r[i] *= gain * makeup;
                drums_hall[i] *= gain * makeup;
                drums_echo[i] *= gain * makeup;
            }
        }

        // The music dips under each kick (less as the kick is faded out).
        if self.sidechain > 0.0 {
            let depth = self.sidechain.clamp(0.0, 1.0) * 0.75;
            let kick_gain = self.tracks.iter().position(|t| t == "kick").map(|k| &self.track_gain[k]);
            let sr = self.sample_rate as f64;
            let mut next = 0;
            for i in 0..BLOCK {
                let f = (start + i as u64) as f64;
                while next < self.kicks.len() && self.kicks[next] <= f {
                    self.last_kick = Some(self.kicks[next]);
                    next += 1;
                }
                if let Some(k) = self.last_kick {
                    let since = (f - k) / sr;
                    let shape = if since < 0.005 { since / 0.005 } else { (-(since - 0.005) / 0.05).exp() };
                    let d = depth * kick_gain.map_or(1.0, |g| g[i]).min(1.0);
                    let duck = 1.0 - d * shape as f32;
                    music_l[i] *= duck;
                    music_r[i] *= duck;
                    music_hall[i] *= duck;
                    music_echo[i] *= duck;
                }
            }
            self.kicks.drain(..next);
        }

        for i in 0..BLOCK {
            left[i] = music_l[i] + drums_l[i];
            right[i] = music_r[i] + drums_r[i];
        }
        if let Some((convolver, wet)) = &mut self.reverb {
            // Fed by what the lines send it, or by the whole mix when every line sends the same.
            let mid: Vec<f32> = if self.routing.custom {
                music_hall.iter().zip(drums_hall.iter()).map(|(m, d)| m + d).collect()
            } else {
                left.iter().zip(right.iter()).map(|(l, r)| 0.5 * (l + r)).collect()
            };
            convolver.process(&mid, left, right, *wet);
        }
        if let Some(echo) = &mut self.echo {
            let send: Vec<f32> = music_echo.iter().zip(drums_echo.iter()).map(|(m, d)| m + d).collect();
            echo.process(&send, left, right);
        }
        if let Some(bus) = &mut self.master {
            // At the render's level going in; the bus brings it to its own.
            let gain = self.levels.master_gain;
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                (*l, *r) = bus.frame(*l * gain, *r * gain);
            }
        }
        if mixing {
            // The parameters' filters and volume over the whole mix, retuned every MIX_STEP frames.
            for (k, step) in (0..BLOCK).step_by(MIX_STEP).enumerate() {
                let mix = self.mix_steps[k + 1];
                for (filter, channel) in self.mix_filter.iter_mut().zip([&mut *left, &mut *right]) {
                    filter.set(mix.lowpass, mix.highpass, self.sample_rate);
                    let volume = &self.mix_volume[step..step + MIX_STEP];
                    for (s, v) in channel[step..step + MIX_STEP].iter_mut().zip(volume) {
                        *s = filter.step(*s) * v;
                    }
                }
            }
        }
        let master = if self.master.is_some() { 1.0 } else { self.levels.master_gain };
        for i in 0..BLOCK {
            let g = master * self.volume.next();
            left[i] = limit(left[i] * g);
            right[i] = limit(right[i] * g);
        }
        self.frame = end;
        self.prepare(false);
        // (The tail is heard time: at four times the speed the song ends sooner, its hall does not.)
        let past_end = (end as f64 - self.frame_at(self.seconds)) / self.sample_rate as f64;
        if !self.looping && self.cursor >= self.events.len() && self.voices.is_empty() && past_end > self.tail {
            self.finished = true;
        }
    }

    /// Move the parameters on by a block and work out the mix they make across it
    /// (`layer_gain`, `mix_volume`, `mix_steps`). False when the song has none.
    fn mix_block(&mut self) -> bool {
        if self.controls.is_empty() {
            return false;
        }
        let seconds = MIX_STEP as f32 / self.sample_rate as f32;
        self.mix_steps[0] = self.mix;
        for k in 0..BLOCK / MIX_STEP {
            self.param_values.advance(seconds);
            self.mix_steps[k + 1] = self.param_values.mix(&self.controls, &self.params);
        }
        self.mix = self.mix_steps[BLOCK / MIX_STEP];
        // Gliding from one step to the next, frame by frame.
        for i in 0..BLOCK {
            let (from, to) = (&self.mix_steps[i / MIX_STEP], &self.mix_steps[i / MIX_STEP + 1]);
            let t = (i % MIX_STEP + 1) as f32 / MIX_STEP as f32;
            for layer in 0..10 {
                self.layer_gain[i][layer] = from.layers[layer] + (to.layers[layer] - from.layers[layer]) * t;
            }
            self.mix_volume[i] = from.volume + (to.volume - from.volume) * t;
        }
        true
    }

    /// Move a parameter the song declares to `value` (0-1) over `seconds`. False when
    /// the song does not declare it.
    pub fn set_param(&mut self, name: &str, value: f32, seconds: f32) -> bool {
        if !self.params.iter().any(|p| p.name == name) {
            return false;
        }
        if value.is_finite() {
            self.param_values.set(name, value, seconds, &self.params);
        }
        true
    }

    /// The song's parameters and where each is now.
    pub fn params(&self) -> Vec<(String, f32)> {
        self.params.iter().map(|p| (p.name.clone(), self.param_values.value(&p.name, &self.params))).collect()
    }

    /// Start every sound that begins before `end`.
    fn schedule(&mut self, end: u64) {
        loop {
            if self.cursor >= self.events.len() {
                if !self.looping || self.events.is_empty() || self.seconds <= 0.0 {
                    return;
                }
                self.cursor = 0;
                self.pass += 1;
            }
            let pass_start = self.pass as f64 * self.seconds;
            let at = pass_start + self.events[self.cursor].at;
            let position = self.frame_at(at);
            if position.round() >= end as f64 {
                return;
            }
            let start = (position.round().max(0.0) as u64).max(self.frame);
            let index = self.cursor;
            self.cursor += 1;
            let track = self.events[index].track;
            if let Event::Kick = self.events[index].event {
                if self.sidechain > 0.0 {
                    self.kicks.push(position.max(self.frame as f64));
                }
                continue;
            }
            if self.gains[track].silent() {
                continue;
            }
            let sends = self.events[index].sends;
            let layer = self.events[index].layer;
            if let Event::Hit { audio, left, right } = &self.events[index].event {
                self.voices.push(Voice {
                    data: audio.clone(),
                    start,
                    left: *left,
                    right: *right,
                    track,
                    layer,
                    drums: true,
                    sends,
                    skip: 0,
                    line: false,
                    fade_in: 0,
                    waiting: false,
                    moving: None,
                });
                continue;
            }
            // Rendered ahead, or (when it was not ready) now.
            let mut ready = self.prepared.remove(&index).filter(|(g, _)| *g == self.generation).map(|(_, data)| data);
            // A line still being prepared is finished now.
            if ready.is_none() && self.line_job.as_ref().is_some_and(|j| j.index == index && j.generation == self.generation) {
                let mut job = self.line_job.take().expect("checked");
                self.advance_line(&mut job, usize::MAX, usize::MAX);
                ready = job.audio();
                if ready.is_none() {
                    continue;
                }
            }
            let Some(data) = ready.or_else(|| self.render_event(index)) else { continue };
            let (left, right, line) = match &self.events[index].event {
                Event::Note(planned) => (planned.left, planned.right, false),
                Event::Line { left, right, .. } => (*left, *right, true),
                Event::Hit { .. } | Event::Kick => unreachable!(),
            };
            let moving = self.voice_moving(index);
            self.voices.push(Voice {
                data,
                start,
                left,
                right,
                track,
                layer,
                drums: false,
                sends,
                skip: 0,
                line,
                fade_in: 0,
                waiting: false,
                moving,
            });
        }
    }

    /// Render a note at the current tempo, in the current key, on the track's instrument.
    fn render(&self, planned: &PlannedNote, track: usize) -> Vec<f32> {
        let ratio = 2f64.powf(self.transpose as f64 / 12.0);
        let speed = self.speed;
        if ratio == 1.0 && speed == 1.0 && self.overrides[track].is_none() {
            return render_played_note(&planned.note, planned.held, planned.offset, &planned.glide, planned.swell, self.sample_rate);
        }
        let mut note = planned.note.clone();
        note.frequency *= ratio;
        if let Some(sampler) = &self.overrides[track] {
            note.sampler = Some(sampler.clone());
        }
        let glide: Vec<(f64, f64)> = planned.glide.iter().map(|(t, f)| (t / speed, f * ratio)).collect();
        render_played_note(&note, planned.held / speed, planned.offset, &glide, planned.swell, self.sample_rate)
    }

    fn apply(&mut self, wishes: &Wishes, seen: &mut Wishes) {
        if wishes.speed != seen.speed {
            self.set_speed(wishes.speed);
        }
        if wishes.transpose != seen.transpose {
            self.set_transpose(wishes.transpose);
        }
        if wishes.volume != seen.volume {
            self.set_volume(wishes.volume.0, wishes.volume.1);
        }
        let any_solo = wishes.tracks.values().any(|t| t.soloed);
        let any_solo_before = seen.tracks.values().any(|t| t.soloed);
        let sr = self.sample_rate as f32;
        for i in 0..self.tracks.len() {
            let name = self.tracks[i].clone();
            let want = wishes.tracks.get(&name).cloned().unwrap_or_default();
            let had = seen.tracks.get(&name).cloned().unwrap_or_default();
            if want.gain != had.gain || want.muted != had.muted || want.soloed != had.soloed || any_solo != any_solo_before {
                let audible = !want.muted && (!any_solo || want.soloed);
                // Mute and solo take 20 ms (no click); a gain change takes its own fade.
                let fade = if want.gain != had.gain { want.fade } else { 0.02 };
                self.gains[i].set(if audible { want.gain } else { 0.0 }, fade * sr);
            }
            if want.instrument != had.instrument {
                let _ = self.set_instrument(&name, want.instrument.as_deref());
            }
        }
        if let Some((at, request)) = wishes.seek {
            if seen.seek.map(|s| s.1) != Some(request) {
                self.seek(at);
            }
        }
        for (name, (value, seconds, request)) in &wishes.params {
            if seen.params.get(name).map(|p| p.2) != Some(*request) {
                self.set_param(name, *value, *seconds);
            }
        }
        *seen = wishes.clone();
    }

    /// The output frame (fractional) of the next bar line at or after `frame`.
    fn next_bar(&self, frame: f64) -> f64 {
        let now = self.time_at(frame);
        let position = if self.seconds > 0.0 { now.rem_euclid(self.seconds) } else { 0.0 };
        let base = now - position;
        let next = match self.timeline.iter().find(|e| position >= e.start && position < e.end) {
            Some(e) => {
                let bar = (e.end - e.start) / (e.bars * e.loops).max(1) as f64;
                (e.start + ((position - e.start) / bar - 1e-9).ceil() * bar).min(e.end)
            }
            None => position,
        };
        self.frame_at(base + next)
    }

    /// Take over from the version of the song playing before, at output frame `switch`
    /// (in the block about to be played): this version carries on from the same point
    /// of the song, at the same tempo, key and track levels; sounds already playing ring
    /// on, and so does the reverb (when the space has not changed).
    fn take_over(&mut self, mut old: Performance, switch: f64) {
        let sr = self.sample_rate as f64;
        let then = if old.seconds > 0.0 { old.time_at(switch).rem_euclid(old.seconds) } else { 0.0 };
        let position = same_place(&old.timeline, &self.timeline, then).unwrap_or(if then < self.seconds { then } else { 0.0 });
        self.frame = old.frame;
        self.speed = old.speed;
        self.transpose = old.transpose;
        self.volume = old.volume;
        self.anchor_frame = old.frame;
        self.anchor_time = position - (switch - old.frame as f64) * self.speed / sr;
        self.pass = 0;
        // Everything from the start of this block on (a downbeat played a touch early
        // still belongs to the new version; the old one has played up to here).
        let from = self.anchor_time;
        self.cursor = self.events.partition_point(|e| e.at < from - 1e-9);
        for (i, name) in self.tracks.iter().enumerate() {
            if let Some(j) = old.tracks.iter().position(|t| t == name) {
                self.gains[i] = old.gains[j];
            }
        }
        for mut voice in old.voices.drain(..) {
            voice.track = old.tracks.get(voice.track).and_then(|name| self.tracks.iter().position(|t| t == name)).unwrap_or(usize::MAX);
            self.voices.push(voice);
        }
        // What was rendered ahead before playing assumed the song's own tempo and key.
        if self.speed != 1.0 || self.transpose != 0 {
            self.restart_preparing();
        }
        // Parameters keep where the game has them (a new song's own start where it set none).
        self.param_values = std::mem::take(&mut old.param_values);
        if !self.controls.is_empty() {
            self.mix = self.param_values.mix(&self.controls, &self.params);
            self.mix_filter = std::mem::take(&mut old.mix_filter);
        }
        if self.master.is_none() && old.master.as_ref().is_some_and(|b| b.latency() > 0) {
            self.master = Some(crate::master::MasterBus::passthrough(self.sample_rate));
        }
        if let (Some(bus), Some(old_bus)) = (self.master.as_mut(), old.master.as_mut()) {
            bus.take_state(old_bus);
        }
        self.envelope = old.envelope;
        self.last_kick = old.last_kick;
        if self.reverb_kind == old.reverb_kind && self.reverb.is_some() {
            self.reverb = old.reverb.take();
        }
        if self.routing.echo_beat == old.routing.echo_beat && self.echo.is_some() {
            self.echo = old.echo.take();
        }
        self.finished = false;
        // A line with effects is one sound for its whole section: the old version's would
        // play on to its end. This version's joins partway, as after a jump; the old one
        // plays on until then (no gap while it is prepared), and fades as it comes in.
        for voice in self.voices.iter_mut().filter(|v| v.line) {
            voice.waiting = true;
        }
        self.join_lines_at(position);
        self.release_waiting();
    }
}

/// The time in the `new` version of a song at the same bar and beat as `at` in the
/// `old` one (the same pass of the same section), so an edited tempo or a longer
/// section keeps the music on the beat. None when the section is not in the new version.
pub(crate) fn same_place(old: &[TimelineEntry], new: &[TimelineEntry], at: f64) -> Option<f64> {
    let k = old.iter().position(|e| at >= e.start && at < e.end)?;
    let section = &old[k].section;
    // The same pass of that section (the second chorus stays the second chorus).
    let pass = old[..k].iter().filter(|e| e.section == *section).count();
    let e = new.iter().filter(|e| e.section == *section).nth(pass)?;
    let bar = |e: &TimelineEntry| (e.end - e.start) / (e.bars * e.loops).max(1) as f64;
    let bars_in = (at - old[k].start) / bar(&old[k]);
    let position = e.start + bars_in * bar(e);
    let total = new.last().map_or(0.0, |l| l.end);
    // A section that got shorter: carry on from its end.
    Some(if position < e.end {
        position
    } else if e.end < total {
        e.end
    } else {
        0.0
    })
}

/// A soft limiter: untouched below 0.9, rounding off toward 1 above it (silence for NaN).
fn limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.9 {
        x
    } else if a.is_nan() {
        0.0
    } else {
        (0.9 + 0.1 * ((a - 0.9) / 0.1).tanh()).copysign(x)
    }
}

/// A recorded hit as floats at the output rate (as the offline render mixes it).
fn recorded_hit(source: &[i16], from: u32, to: u32) -> Vec<f32> {
    let mut out = Vec::new();
    crate::music::mix_hit(&mut out, 0, source, from, to, 1.0);
    out
}

/// Finished stereo audio waiting for the sound card: one writer, one reader, no locks.
struct Queue {
    samples: Vec<AtomicU32>,
    read: AtomicUsize,
    write: AtomicUsize,
}

impl Queue {
    fn new(frames: usize) -> Queue {
        Queue { samples: (0..frames * 2).map(|_| AtomicU32::new(0)).collect(), read: AtomicUsize::new(0), write: AtomicUsize::new(0) }
    }

    fn queued(&self) -> usize {
        self.write.load(Ordering::Acquire).wrapping_sub(self.read.load(Ordering::Acquire))
    }

    fn free(&self) -> usize {
        self.samples.len() - self.queued()
    }

    fn push(&self, left: &[f32], right: &[f32]) {
        let mut w = self.write.load(Ordering::Relaxed);
        let n = self.samples.len();
        for (l, r) in left.iter().zip(right) {
            self.samples[w % n].store(l.to_bits(), Ordering::Relaxed);
            self.samples[(w + 1) % n].store(r.to_bits(), Ordering::Relaxed);
            w = w.wrapping_add(2);
        }
        self.write.store(w, Ordering::Release);
    }

    /// Next (left, right), or None when the queue has run dry.
    fn pop(&self, r: &mut usize, available: &mut usize) -> Option<(f32, f32)> {
        if *available < 2 {
            return None;
        }
        let n = self.samples.len();
        let pair = (
            f32::from_bits(self.samples[*r % n].load(Ordering::Relaxed)),
            f32::from_bits(self.samples[(*r + 1) % n].load(Ordering::Relaxed)),
        );
        *r = r.wrapping_add(2);
        *available -= 2;
        Some(pair)
    }
}

/// What a running [`Player`] reports.
#[derive(Debug, Clone, Default)]
pub struct PlayerStatus {
    /// Seconds into the song (at its own tempo).
    pub position: f64,
    pub section: Option<String>,
    pub speed: f64,
    pub transpose: i32,
    pub finished: bool,
    /// Times the sound card asked for audio that was not ready yet.
    pub underruns: usize,
}

/// What the song playing has: tracks, instruments and sections.
#[derive(Clone)]
struct SongInfo {
    tracks: Vec<String>,
    drum_tracks: Vec<bool>,
    instruments: Vec<String>,
    timeline: Vec<TimelineEntry>,
    seconds: f64,
    params: Vec<String>,
}

impl SongInfo {
    fn of(performance: &Performance) -> SongInfo {
        SongInfo {
            tracks: performance.tracks.clone(),
            drum_tracks: performance.drum_tracks.clone(),
            instruments: performance.instruments(),
            timeline: performance.timeline.clone(),
            seconds: performance.seconds,
            params: performance.params.iter().map(|p| p.name.clone()).collect(),
        }
    }
}

struct Shared {
    wishes: Mutex<Wishes>,
    /// A new version of the song, and whether to wait for a bar line to switch to it.
    pending: Mutex<Option<(Performance, bool)>>,
    info: Mutex<SongInfo>,
    status: Mutex<PlayerStatus>,
    /// Where each block still in the queue starts in the song, oldest first.
    marks: Mutex<VecDeque<Mark>>,
    queue: Queue,
    running: AtomicBool,
    paused: AtomicBool,
    finished: AtomicBool,
    underruns: AtomicUsize,
}

/// Where a block of the queue starts in the song: the position reported is worked out
/// from what the sound card has taken, so audio from before a jump or a new version of
/// the song, still queued, reports its own place.
#[derive(Debug, Clone, Copy)]
struct Mark {
    /// The queue's write count (samples) where the block starts.
    at: usize,
    /// Seconds into the song there, and seconds of song per frame from there.
    position: f64,
    step: f64,
    /// The length of the song the block belongs to.
    seconds: f64,
}

/// A [`Performance`] on its own thread, feeding the sound card through a short queue.
pub struct Player {
    shared: Arc<Shared>,
    sample_rate: u32,
    worker: Option<JoinHandle<()>>,
}

/// Frames of finished audio kept ready (about 170 ms at 48 kHz): how late a change is
/// heard, and how long the player can be held up (a busy machine) without a gap.
pub const QUEUE_FRAMES: usize = BLOCK * 16;

impl Player {
    /// Measure the song's levels (an offline render), then start playing it. Takes as
    /// long as rendering the song once; pass known levels to [`Player::with_levels`] to skip it.
    pub fn new(engine: &MusicEngine, sample_rate: u32, looping: bool) -> Player {
        let levels = Levels::measure(engine, sample_rate, looping);
        Player::with_levels(engine, sample_rate, levels, looping)
    }

    pub fn with_levels(engine: &MusicEngine, sample_rate: u32, levels: Levels, looping: bool) -> Player {
        Player::start(Performance::new(engine, sample_rate, levels, looping))
    }

    /// Play a prepared performance.
    pub fn start(performance: Performance) -> Player {
        let sample_rate = performance.sample_rate;
        let shared = Arc::new(Shared {
            wishes: Mutex::new(Wishes::default()),
            pending: Mutex::new(None),
            info: Mutex::new(SongInfo::of(&performance)),
            status: Mutex::new(PlayerStatus { speed: 1.0, ..PlayerStatus::default() }),
            marks: Mutex::new(VecDeque::with_capacity(QUEUE_FRAMES / BLOCK + 2)),
            queue: Queue::new(QUEUE_FRAMES),
            running: AtomicBool::new(true),
            paused: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            underruns: AtomicUsize::new(0),
        });
        let worker_shared = shared.clone();
        let worker = std::thread::Builder::new()
            .name("salt-realtime".to_string())
            .spawn(move || work(performance, worker_shared))
            .expect("cannot start the real-time player thread");
        Player { shared, sample_rate, worker: Some(worker) }
    }

    /// Switch to a new version of the song (an edit): at the next bar line, or straight
    /// away. It carries on from the same point, with the same controls.
    pub fn replace(&self, performance: Performance, at_bar: bool) {
        *self.shared.info.lock().unwrap_or_else(PoisonError::into_inner) = SongInfo::of(&performance);
        *self.shared.pending.lock().unwrap_or_else(PoisonError::into_inner) = Some((performance, at_bar));
    }

    /// Copy audio into the sound card's buffer (interleaved, any channel count). Never
    /// blocks: if the queue has run dry it plays silence and counts an underrun.
    pub fn fill(&self, out: &mut [f32], channels: usize) {
        let channels = channels.max(1);
        let queue = &self.shared.queue;
        let paused = self.shared.paused.load(Ordering::Relaxed);
        let mut r = queue.read.load(Ordering::Relaxed);
        let mut available = queue.queued();
        let mut ran_dry = false;
        for frame in out.chunks_mut(channels) {
            let (l, r_) = if paused {
                (0.0, 0.0)
            } else {
                match queue.pop(&mut r, &mut available) {
                    Some(pair) => pair,
                    None => {
                        ran_dry = true;
                        (0.0, 0.0)
                    }
                }
            };
            match frame.len() {
                1 => frame[0] = 0.5 * (l + r_),
                _ => {
                    frame[0] = l;
                    frame[1] = r_;
                    frame[2..].iter_mut().for_each(|s| *s = 0.5 * (l + r_));
                }
            }
        }
        queue.read.store(r, Ordering::Release);
        if ran_dry && !self.shared.finished.load(Ordering::Relaxed) {
            self.shared.underruns.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn wish(&self, change: impl FnOnce(&mut Wishes)) {
        let mut wishes = self.shared.wishes.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut wishes);
        wishes.changed += 1;
    }

    fn info(&self) -> SongInfo {
        self.shared.info.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn change_track(&self, track: &str, change: impl FnOnce(&mut TrackWish)) -> Result<(), String> {
        let info = self.info();
        if !info.tracks.iter().any(|t| t == track) {
            return Err(format!("No track '{}' (tracks: {})", track, info.tracks.join(", ")));
        }
        self.wish(|w| change(w.tracks.entry(track.to_string()).or_default()));
        Ok(())
    }

    /// The song's tracks: its instrument lines (by name) and drums.
    pub fn tracks(&self) -> Vec<String> {
        self.info().tracks
    }

    /// Whether a track is a drum (drums cannot change instrument).
    pub fn is_drum(&self, track: &str) -> bool {
        let info = self.info();
        info.tracks.iter().position(|t| t == track).is_some_and(|i| info.drum_tracks[i])
    }

    /// The sampled instruments the song declares (any instrument line can switch to one).
    pub fn instruments(&self) -> Vec<String> {
        self.info().instruments
    }

    pub fn timeline(&self) -> Vec<TimelineEntry> {
        self.info().timeline
    }

    /// Length of the song, in seconds at its own tempo.
    pub fn seconds(&self) -> f64 {
        self.info().seconds
    }

    /// The rate the music runs at: the one asked for, within 8000-192000 Hz.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Play faster or slower (1 is the song's own tempo). A speed that is not a
    /// finite number is ignored.
    pub fn set_speed(&self, speed: f64) {
        if !speed.is_finite() {
            return;
        }
        self.wish(|w| w.speed = speed.clamp(0.25, 4.0));
    }

    /// Move every note up or down by semitones.
    pub fn set_transpose(&self, semitones: i32) {
        self.wish(|w| w.transpose = semitones.clamp(-24, 24));
    }

    /// The whole song's volume (1 as rendered), faded over `fade` seconds. A volume
    /// that is not a finite number is ignored; so is a fade that is not (no fade).
    pub fn set_volume(&self, volume: f32, fade: f32) {
        if !volume.is_finite() {
            return;
        }
        let fade = if fade.is_finite() { fade.max(0.0) } else { 0.0 };
        self.wish(|w| w.volume = (volume.max(0.0), fade));
    }

    /// Move a parameter the song declares (`param danger`) to `value` (0-1) over
    /// `seconds`: what follows it (`ramp layer 2 volume 0 to 1 with danger`, `ramp mix
    /// lowpass 20000 to 600 with underwater`) follows. A value that is not a finite
    /// number is ignored.
    pub fn set_param(&self, name: &str, value: f32, seconds: f32) -> Result<(), String> {
        let info = self.info();
        if !info.params.iter().any(|p| p == name) {
            return Err(if info.params.is_empty() {
                format!("The song declares no parameters (a song declares one with: param {})", name)
            } else {
                format!("No parameter '{}' (the song declares: {})", name, info.params.join(", "))
            });
        }
        if value.is_finite() {
            let seconds = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
            self.wish(|w| {
                let request = w.changed;
                w.params.insert(name.to_string(), (value.clamp(0.0, 1.0), seconds, request));
            });
        }
        Ok(())
    }

    /// The parameters the song declares.
    pub fn params(&self) -> Vec<String> {
        self.info().params
    }

    /// Fade a track to a gain (1 as written) over `fade` seconds. Both must be
    /// finite numbers.
    pub fn set_gain(&self, track: &str, gain: f32, fade: f32) -> Result<(), String> {
        if !gain.is_finite() || !fade.is_finite() {
            return Err(format!("A gain and fade need finite numbers (got {} and {})", gain, fade));
        }
        self.change_track(track, |t| {
            t.gain = gain.max(0.0);
            t.fade = fade.max(0.0);
        })
    }

    pub fn mute(&self, track: &str, muted: bool) -> Result<(), String> {
        self.change_track(track, |t| t.muted = muted)
    }

    pub fn solo(&self, track: &str, soloed: bool) -> Result<(), String> {
        self.change_track(track, |t| t.soloed = soloed)
    }

    /// Play a track's notes on another of the song's instruments (None: its own).
    pub fn set_instrument(&self, track: &str, instrument: Option<&str>) -> Result<(), String> {
        let info = self.info();
        if self.is_drum(track) {
            return Err(format!("'{}' is a drum; only instrument lines can change instrument", track));
        }
        if let Some(name) = instrument {
            if !info.instruments.iter().any(|n| n == name) {
                return Err(format!("No instrument '{}' in this song (it has: {})", name, info.instruments.join(", ")));
            }
        }
        self.change_track(track, |t| t.instrument = instrument.map(str::to_string))
    }

    /// Jump to the first time a section plays.
    pub fn go_to(&self, section: &str) -> Result<(), String> {
        let at = self
            .info()
            .timeline
            .iter()
            .find(|e| e.section == section)
            .map(|e| e.start)
            .ok_or_else(|| format!("No section '{}'", section))?;
        self.seek(at);
        Ok(())
    }

    /// Jump to a point of the song (seconds at its own tempo). A time that is not a
    /// finite number is ignored.
    pub fn seek(&self, seconds: f64) {
        if !seconds.is_finite() {
            return;
        }
        self.wish(|w| w.seek = Some((seconds, w.changed)));
    }

    pub fn pause(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Release);
    }

    pub fn paused(&self) -> bool {
        self.shared.paused.load(Ordering::Acquire)
    }

    pub fn status(&self) -> PlayerStatus {
        let mut status = self.shared.status.lock().map(|s| s.clone()).unwrap_or_default();
        status.underruns = self.shared.underruns.load(Ordering::Relaxed);
        // Where the listener is: the block the sound card is taking from now.
        let heard = {
            let marks = self.shared.marks.lock().unwrap_or_else(PoisonError::into_inner);
            let read = self.shared.queue.read.load(Ordering::Acquire);
            let playing = marks.iter().rev().find(|m| read.wrapping_sub(m.at) as isize >= 0).or(marks.front());
            playing.map(|m| {
                let frames = (read.wrapping_sub(m.at) as isize).max(0) as f64 / 2.0;
                (m.position + frames * m.step).rem_euclid(m.seconds.max(1e-9))
            })
        };
        if let Some(position) = heard {
            status.position = position;
            status.section = self.info().timeline.iter().find(|e| position >= e.start && position < e.end).map(|e| e.section.clone());
        }
        status
    }

    /// Every track and how it is asked to play.
    pub fn track_settings(&self) -> Vec<(String, TrackWish)> {
        let tracks = self.tracks();
        let w = self.shared.wishes.lock().unwrap_or_else(PoisonError::into_inner);
        tracks
            .into_iter()
            .map(|t| {
                let wish = w.tracks.get(&t).cloned().unwrap_or_default();
                (t, wish)
            })
            .collect()
    }

    /// The tempo factor and transpose asked for.
    pub fn speed_and_transpose(&self) -> (f64, i32) {
        let w = self.shared.wishes.lock().unwrap_or_else(PoisonError::into_inner);
        (w.speed, w.transpose)
    }
}

/// The player's thread: keep the queue topped up, a block at a time.
fn work(mut performance: Performance, shared: Arc<Shared>) {
    let mut seen = Wishes::default();
    let (mut left, mut right) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
    while shared.running.load(Ordering::Acquire) {
        if shared.queue.free() < BLOCK * 2 || shared.paused.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        // A new version of the song takes over at its bar line (or now).
        let mut adopted = false;
        if let Ok(mut pending) = shared.pending.try_lock() {
            if let Some((_, at_bar)) = pending.as_ref() {
                let here = performance.frame as f64;
                let switch = if *at_bar { performance.next_bar(here) } else { here };
                if switch < here + BLOCK as f64 {
                    let (mut next, _) = pending.take().unwrap();
                    let old = std::mem::replace(&mut performance, Performance::empty(next.sample_rate));
                    next.take_over(old, switch.max(here));
                    performance = next;
                    adopted = true;
                }
            }
        }
        let latest = shared.wishes.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if adopted {
            // The new version hears every wish again (by track name).
            // (The volume and the last jump carried over are those the old version
            // applied: one asked for since, in the same block, still has to be heard.)
            let mut neutral = Wishes {
                speed: performance.speed,
                transpose: performance.transpose,
                volume: seen.volume,
                seek: seen.seek,
                params: seen.params.clone(),
                ..Wishes::default()
            };
            performance.apply(&latest, &mut neutral);
            seen = latest;
        } else if latest.changed != seen.changed {
            performance.apply(&latest, &mut seen);
        }
        let mark = Mark {
            at: shared.queue.write.load(Ordering::Relaxed),
            position: performance.position(),
            step: performance.speed / performance.sample_rate as f64,
            seconds: performance.seconds,
        };
        performance.next_block(&mut left, &mut right);
        {
            // Keep the marks of the blocks still queued (and of the one being played).
            let mut marks = shared.marks.lock().unwrap_or_else(PoisonError::into_inner);
            let read = shared.queue.read.load(Ordering::Acquire);
            while marks.len() > 1 && read.wrapping_sub(marks[1].at) as isize >= 0 {
                marks.pop_front();
            }
            marks.push_back(mark);
        }
        shared.queue.push(&left, &right);
        if let Ok(mut status) = shared.status.try_lock() {
            status.speed = performance.speed;
            status.transpose = performance.transpose;
            status.finished = performance.finished;
        }
        if performance.finished {
            shared.finished.store(true, Ordering::Release);
            // Let the queue drain, then stop working.
            while shared.running.load(Ordering::Acquire) && shared.queue.queued() > 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
            break;
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.running.store(false, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile(source: &str) -> MusicEngine {
        let compiled = crate::driver::compile_with(source, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        compiled.song
    }

    fn perform(performance: &mut Performance, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let (mut left, mut right) = (Vec::new(), Vec::new());
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        while left.len() < frames {
            performance.next_block(&mut l, &mut r);
            left.extend_from_slice(&l);
            right.extend_from_slice(&r);
        }
        left.truncate(frames);
        right.truncate(frames);
        (left, right)
    }

    const SONG: &str = "@salt 1\ntempo 120\nkey D minor\nreverb 0.3\nsidechain 0.5\nhumanize 0.3\nsection a\n  piano octave 4 qD4 qF4 qA4 qC5 | h{Dm7} h{Gm7} |\n  bass octave 2 hD2 hA1 | hG1 hA1 |\n  kick \"x...x...x...x...\"\n  snare \"....x.......x...\"\n  hihat \"x.x.x.x.x.x.x.x.\"\nend\nplay a\n";

    #[test]
    fn test_unchanged_performance_matches_the_offline_render() {
        let engine = compile(SONG);
        let rate = 22_050;
        let offline = engine.render_with(rate, &RenderOptions { seamless_loop: false, ..RenderOptions::default() });
        let levels = Levels::measure(&engine, rate, false);
        let mut performance = Performance::new(&engine, rate, levels, false);
        let frames = offline.left.len();
        let (left, right) = perform(&mut performance, frames);
        let worst =
            offline.left.iter().zip(&left).chain(offline.right.iter().zip(&right)).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        // The offline render fades out its last 50 ms; compare up to there.
        let fade = (rate as f64 * 0.05) as usize;
        let until = (offline.arrangement_seconds * rate as f64) as usize - fade;
        let worst_body = offline.left[..until].iter().zip(&left[..until]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(worst_body < 1e-4, "largest difference {} (whole song {})", worst_body, worst);
    }

    #[test]
    fn test_the_master_bus_matches_the_offline_render() {
        let song = SONG.replace("reverb 0.3\n", "reverb 0.3\nmaster eq low 60 -3 eq high 6000 2 compress 0.4 limit 4\n");
        let engine = compile(&song);
        let rate = 22_050;
        let offline = engine.render_with(rate, &RenderOptions { seamless_loop: false, ..RenderOptions::default() });
        assert!(offline.master.is_some());
        let mut performance = Performance::new(&engine, rate, Levels::of_render(&offline), false);
        // The real-time limiter is 5 ms late; the offline one is not.
        let late = (rate as f64 * 0.005).round() as usize;
        let fade = (rate as f64 * 0.05) as usize;
        let until = (offline.arrangement_seconds * rate as f64) as usize - fade;
        let (left, right) = perform(&mut performance, until + late);
        let worst = offline.left[..until]
            .iter()
            .zip(&left[late..])
            .chain(offline.right[..until].iter().zip(&right[late..]))
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 1e-3, "largest difference {}", worst);
    }

    #[test]
    fn test_line_effects_and_sends_match_the_offline_render() {
        // Lines with their own chains and sends, drums too, in a looping song.
        live_matches_render("@salt 1\ntempo 120\nkey D minor\nreverb 0.3\nsidechain 0.5\nsection a\n  piano reverb 0.7 delay 0.3 octave 4 qD4 qF4 qA4 qC5 | h{Dm7} h{Gm7} |\n  bass reverb 0 crush 0.4 lowpass 900 octave 2 hD2 hA1 | hG1 hA1 |\n  kick \"x...x...x...x...\"\n  snare reverb 0.8 volume 0.7 highpass 200 \"....x.......x...\"\n  hihat delay 0.2 \"x.x.x.x.x.x.x.x.\"\nend\nplay a\n");
    }

    #[test]
    fn test_ramps_match_the_offline_render() {
        // Every kind of ramp, on note lines and drum lines, over parts of a section and all of
        // it, in a section that plays twice.
        live_matches_render("@salt 1\ntempo 120\nkey D minor\nreverb 0.3\nsidechain 0.3\nsection a\n  piano delay 0.2 octave 4 qD4 qF4 qA4 qC5 | h{Dm7} h{Gm7} |\n  bass lowpass 900 octave 2 hD2 hA1 | hG1 hA1 |\n  pad octave 3 w{Dm} | w{Gm} |\n  kick \"x...x...x...x...\"\n  hihat \"x.x.x.x.x.x.x.x.\"\n  ramp piano pan -0.8 to 0.8\n  ramp piano reverb 0 to 0.8 bar 2\n  ramp piano delay 0.2 to 0 bar 2\n  ramp bass lowpass 200 to 4000\n  ramp bass drive 0 to 0.6 bar 2\n  ramp pad volume 0 to 1 bar 1\n  ramp pad highpass 20 to 600 bar 2\n  ramp pad crush 0.5 to 0\n  ramp hihat volume 0.2 to 1\n  ramp hihat lowpass 2000 to 12000\n  ramp hihat pan 0.6 to -0.6\nend\nplay a, a\n");
    }

    #[test]
    fn test_parameters_where_they_start_match_the_offline_render() {
        // Layers turned down, a filtered and quieter mix: notes, a line with effects, a line
        // whose place moves, and drums in a layer.
        live_matches_render("@salt 1\ntempo 120\nkey D minor\nreverb 0.3\nparam danger 0.4\nparam depth 0.5\nramp layer 1 volume 0 to 1 with danger\nramp mix lowpass 12000 to 800 with depth\nramp mix highpass 20 to 200 with depth\nramp mix volume 1 to 0.5 with danger\nsection a\n  piano octave 4 qD4 qF4 qA4 qC5 | h{Dm7} h{Gm7} |\n  layer 1\n  bass crush 0.3 octave 2 hD2 hA1 | hG1 hA1 |\n  pad octave 3 w{Dm} | w{Gm} |\n  ramp pad pan -0.6 to 0.6\n  hihat \"x.x.x.x.x.x.x.x.\"\nend\nplay a\n");
    }

    #[test]
    fn test_parameters_move_the_live_mix() {
        let engine = compile("@salt 1\ntempo 120\nparam danger\nramp layer 1 volume 0 to 1 with danger\nsection a\n  piano octave 4 w{Dm} | w{Dm} |\n  layer 1\n  saw octave 3 w1 & 5 | w1 & 5 |\nend\nplay a\n");
        let rate = 22_050;
        let mut performance = Performance::new(&engine, rate, Levels::measure(&engine, rate, true), true);
        let energy = |side: &[f32]| side.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
        let (quiet, _) = perform(&mut performance, rate as usize);
        assert!(performance.set_param("danger", 1.0, 0.1));
        assert!(!performance.set_param("dangr", 1.0, 0.1));
        let (_, _) = perform(&mut performance, rate as usize / 5);
        assert_eq!(performance.params(), vec![("danger".to_string(), 1.0)]);
        let (loud, _) = perform(&mut performance, rate as usize);
        assert!(energy(&loud) > 1.2 * energy(&quiet), "{} {}", energy(&quiet), energy(&loud));
    }

    #[test]
    fn test_ramps_keep_to_the_song_at_another_speed() {
        // Two bars panned from left to right: at double speed the line is right by the second
        // second, not halfway across.
        let engine = compile("@salt 1\ntempo 120\nsection a\n  saw octave 3 w1 & 5 | w1 & 5 |\n  ramp saw pan -1 to 1\nend\nplay a\n");
        let rate = 22_050;
        let mut performance = Performance::new(&engine, rate, Levels::measure(&engine, rate, false), false);
        performance.set_speed(2.0);
        let (left, right) = perform(&mut performance, 2 * rate as usize);
        let energy = |side: &[f32], from: f64, to: f64| {
            side[(from * rate as f64) as usize..(to * rate as f64) as usize].iter().map(|x| (*x as f64).powi(2)).sum::<f64>()
        };
        assert!(energy(&left, 0.05, 0.4) > 10.0 * energy(&right, 0.05, 0.4), "starts on the left");
        assert!(energy(&right, 1.6, 1.95) > 10.0 * energy(&left, 1.6, 1.95), "on the right by the end of its two bars");
    }

    #[test]
    fn test_eq_and_compress_match_the_offline_render() {
        // EQ bands and compressors on note lines and drum lines, mixed with the other effects.
        live_matches_render("@salt 1\ntempo 120\nkey D minor\nreverb 0.3\nsection a\n  piano eq 300 -4 eq high 6000 3 compress 0.6 reverb 0.5 octave 4 mp qD4 qF4 ff qA4 qC5 | h{Dm7} h{Gm7} |\n  bass compress 0.8 eq low 120 4 drive 0.3 octave 2 hD2 hA1 | hG1 hA1 |\n  kick eq 60 3 \"x...x...x...x...\"\n  snare compress 0.5 eq high 5000 -6 \"....x.......x...\"\nend\nplay a\n");
    }

    /// The live player plays `song` as the offline render does, once and looping.
    fn live_matches_render(song: &str) {
        let engine = compile(song);
        let rate = 22_050;
        for looping in [false, true] {
            let offline = engine.render_with(rate, &RenderOptions { seamless_loop: looping, ..RenderOptions::default() });
            let levels = Levels::measure(&engine, rate, looping);
            let mut performance = Performance::new(&engine, rate, levels, looping);
            let length = offline.left.len();
            if looping {
                // A loop is heard from its third pass on: the echoes ring longer than one
                // pass, so the first two have less coming round from before.
                let (left, right) = perform(&mut performance, 3 * length);
                let worst = offline
                    .left
                    .iter()
                    .zip(&left[2 * length..])
                    .chain(offline.right.iter().zip(&right[2 * length..]))
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0f32, f32::max);
                // Any looping song differs by about 0.015 where the loop comes round, effects
                // or not (the real-time mix carries its state across; the offline one folds).
                assert!(worst < 0.025, "third pass of the loop: largest difference {}", worst);
                continue;
            }
            let (left, right) = perform(&mut performance, length);
            // The offline render fades out its last 50 ms; compare up to there.
            let (from, until) = (0, (offline.arrangement_seconds * rate as f64) as usize - (rate as f64 * 0.05) as usize);
            let worst = offline.left[from..until]
                .iter()
                .zip(&left[from..until])
                .chain(offline.right[from..until].iter().zip(&right[from..until]))
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(worst < 1e-4, "largest difference {}", worst);
        }
    }

    #[test]
    fn test_notes_rendered_ahead_sound_the_same_as_on_time() {
        // Notes are rendered up to a second early, a little each block. A performance that
        // throws those away (so it renders every note as it starts) must sound the same,
        // through a change of key and of tempo halfway, and a line with effects.
        let song = "@salt 1\ntempo 120\nkey D minor\nreverb 0.3\nsection a\n  piano octave 4 qD4 qF4 qA4 qC5 | h{Dm7} h{Gm7} |\n  bass crush 0.3 octave 2 hD2 hA1 | hG1 hA1 |\n  kick \"x...x...x...x...\"\nend\nplay a\n";
        let engine = compile(song);
        let rate = 22_050;
        let levels = Levels::measure(&engine, rate, true);
        let mut ahead = Performance::new(&engine, rate, levels, true);
        let mut on_time = Performance::new(&engine, rate, levels, true);
        assert!(!ahead.prepared.is_empty(), "the opening is rendered before playing");
        let (mut l1, mut r1, mut l2, mut r2) = (vec![0.0; BLOCK], vec![0.0; BLOCK], vec![0.0; BLOCK], vec![0.0; BLOCK]);
        let blocks = 4 * rate as usize / BLOCK;
        for block in 0..blocks {
            if block == blocks / 3 {
                ahead.set_transpose(3);
                on_time.set_transpose(3);
            }
            if block == 2 * blocks / 3 {
                ahead.set_speed(1.25);
                on_time.set_speed(1.25);
            }
            on_time.prepared.clear();
            on_time.line_job = None;
            ahead.next_block(&mut l1, &mut r1);
            on_time.next_block(&mut l2, &mut r2);
            assert_eq!((&l1, &r1), (&l2, &r2), "block {}", block);
        }
    }

    #[test]
    fn test_a_long_line_with_effects_prepared_in_steps_sounds_the_same() {
        // A line with effects is prepared a slice per block, well before it starts. Here it
        // is still unfinished when it starts (so it is finished then); either way it must
        // sound exactly like the line rendered whole as it starts.
        let bar = "eE3 G3 B3 E4 D4 B3 G3 E3 |";
        let song = format!(
            "@salt 1\ntempo 120\nsection a\n  kick \"x...x...x...x...\"\nend\nsection b\n  square drive 0.6 crush 0.2 lowpass 3000 {}\nend\nplay a b\n",
            bar.repeat(40)
        );
        let engine = compile(&song);
        let rate = 22_050;
        let levels = Levels::measure(&engine, rate, true);
        let mut ahead = Performance::new(&engine, rate, levels, true);
        let mut on_time = Performance::new(&engine, rate, levels, true);
        ahead.forget_prepared();
        let (mut l1, mut r1, mut l2, mut r2) = (vec![0.0; BLOCK], vec![0.0; BLOCK], vec![0.0; BLOCK], vec![0.0; BLOCK]);
        let mut in_steps = false;
        let starts = 2 * rate as usize / BLOCK;
        for block in 0..4 * rate as usize / BLOCK {
            if block == starts {
                assert!(ahead.line_job.is_some(), "the line is still being prepared as it starts");
            }
            on_time.prepared.clear();
            on_time.line_job = None;
            ahead.next_block(&mut l1, &mut r1);
            on_time.next_block(&mut l2, &mut r2);
            in_steps |= ahead.line_job.as_ref().is_some_and(|job| job.next_note > 0);
            assert_eq!((&l1, &r1), (&l2, &r2), "block {}", block);
        }
        assert!(in_steps, "the line was prepared a slice at a time");
        assert!(l1.iter().any(|s| s.abs() > 0.01), "the line plays");
    }

    #[test]
    fn test_every_line_with_effects_is_ready_before_playing() {
        let engine = compile(
            "@salt 1\ntempo 120\nsection a\n  square crush 0.3 qE3 G3 B3 E4 |\n  saw lowpass 900 hE2 hB2 |\nend\nsection b\n  square drive 0.5 wE3 |\nend\nplay a b\n",
        );
        let rate = 22_050;
        let levels = Levels::measure(&engine, rate, false);
        let performance = Performance::new(&engine, rate, levels, false);
        let lines: Vec<usize> =
            performance.events.iter().enumerate().filter(|(_, e)| matches!(e.event, Event::Line { .. })).map(|(i, _)| i).collect();
        assert_eq!(lines.len(), 3);
        for line in lines {
            assert!(performance.prepared.get(&line).is_some_and(|(g, _)| *g == performance.generation), "line {}", line);
        }
    }

    #[test]
    fn test_a_jump_fades_a_line_with_effects_and_joins_the_one_it_lands_in() {
        // Section a: one long line with effects (8 s); section b: nothing but a kick.
        let bar = "qE3 G3 B3 E4 |";
        let song = format!(
            "@salt 1\ntempo 120\nsection a\n  square lowpass 3000 {}\nend\nsection b\n  kick \"x...\"\nend\nplay a b\n",
            bar.repeat(4)
        );
        let engine = compile(&song);
        let rate = 22_050;
        let levels = Levels::measure(&engine, rate, false);
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        let music = |p: &Performance| p.voices.iter().filter(|v| !v.drums).count();

        // Out of the line into section b: the line fades, nothing of it is left.
        let mut out = Performance::new(&engine, rate, levels, false);
        perform(&mut out, rate as usize);
        assert_eq!(music(&out), 1, "the line is playing");
        out.seek(8.0);
        for _ in 0..4 {
            out.next_block(&mut l, &mut r);
        }
        assert_eq!(music(&out), 0, "the line has faded out");

        // Into the middle of the line: it joins in time, as if played from the start.
        let mut straight = Performance::new(&engine, rate, levels, false);
        let mut jumped = Performance::new(&engine, rate, levels, false);
        for _ in 0..20 {
            jumped.next_block(&mut l, &mut r);
        }
        let to = 200 * BLOCK; // about 4.6 s, on a block of the straight performance
        jumped.seek(to as f64 / rate as f64);
        // Skip the 20 ms fade and the few blocks the line takes to prepare.
        for _ in 0..20 {
            jumped.next_block(&mut l, &mut r);
        }
        for _ in 0..220 {
            straight.next_block(&mut l, &mut r);
        }
        let (mut l2, mut r2) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        for block in 0..40 {
            straight.next_block(&mut l, &mut r);
            jumped.next_block(&mut l2, &mut r2);
            let worst = l.iter().zip(&l2).chain(r.iter().zip(&r2)).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert!(worst < 1e-4, "block {}: {}", block, worst);
        }
        assert!(l.iter().any(|s| s.abs() > 0.01), "the line plays");
    }

    #[test]
    fn test_a_new_version_does_not_keep_renders_made_in_the_old_key() {
        let engine = compile(SONG);
        let rate = 22_050;
        let levels = Levels::measure(&engine, rate, true);
        let mut playing = Performance::new(&engine, rate, levels, true);
        playing.set_transpose(5);
        perform(&mut playing, rate as usize / 2);
        let mut next = Performance::new(&engine, rate, levels, true);
        assert!(!next.prepared.is_empty());
        let here = playing.frame as f64;
        next.take_over(playing, here);
        assert_eq!(next.transpose, 5);
        assert!(next.prepared.values().all(|(g, _)| *g == next.generation) && next.generation > 0);
        assert!(next.prepared.is_empty(), "renders in the song's own key are dropped");
    }

    #[test]
    fn test_muting_a_track_takes_it_out() {
        let engine = compile(SONG);
        let rate = 22_050;
        let levels = Levels::measure(&engine, rate, true);
        let mut all = Performance::new(&engine, rate, levels, true);
        let mut no_bass = Performance::new(&engine, rate, levels, true);
        assert!(no_bass.tracks().iter().any(|t| t == "bass"), "{:?}", no_bass.tracks());
        no_bass.set_gain("bass", 0.0, 0.0);
        let (a, _) = perform(&mut all, rate as usize);
        let (b, _) = perform(&mut no_bass, rate as usize);
        let energy = |x: &[f32]| x.iter().map(|s| (*s as f64).powi(2)).sum::<f64>();
        assert!(energy(&b) < energy(&a) * 0.9, "{} vs {}", energy(&b), energy(&a));
    }

    #[test]
    fn test_transpose_raises_the_pitch() {
        let engine = compile("@salt 1\ntempo 120\nsection a\n  sine wA4 |\nend\nplay a\n");
        let rate = 22_050;
        let levels = Levels::measure(&engine, rate, false);
        let mut up = Performance::new(&engine, rate, levels, false);
        up.set_transpose(12);
        let (left, _) = perform(&mut up, rate as usize);
        // Count zero crossings over half a second in the middle of the note.
        let window = &left[rate as usize / 4..rate as usize * 3 / 4];
        let crossings = window.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        let hz = crossings as f64 / 2.0 / 0.5;
        assert!((hz - 880.0).abs() < 20.0, "{} Hz", hz);
    }

    #[test]
    fn test_faster_speed_reaches_later_notes_sooner() {
        let engine = compile(SONG);
        let rate = 22_050;
        let levels = Levels::measure(&engine, rate, true);
        let mut fast = Performance::new(&engine, rate, levels, true);
        fast.set_speed(2.0);
        perform(&mut fast, rate as usize);
        assert!((fast.position() - 2.0).abs() < 0.05, "{}", fast.position());
    }

    #[test]
    fn test_numbers_that_are_not_finite_change_nothing() {
        let engine = compile(SONG);
        let rate = 22_050;
        let levels = Levels::measure(&engine, rate, true);
        let mut performance = Performance::new(&engine, rate, levels, true);
        performance.set_speed(f64::NAN);
        performance.seek(f64::INFINITY);
        performance.set_volume(f32::NAN, 1.0);
        performance.set_volume(1.0, f32::NAN);
        performance.set_gain("bass", f32::INFINITY, f32::NAN);
        let (left, right) = perform(&mut performance, rate as usize);
        assert!(left.iter().chain(&right).all(|s| s.is_finite()) && left.iter().any(|s| s.abs() > 0.01));
        assert!((performance.position() - 1.0).abs() < 0.05, "{}", performance.position());
    }

    #[test]
    fn test_looping_comes_back_to_the_start() {
        let engine = compile(SONG);
        let rate = 22_050;
        let levels = Levels::measure(&engine, rate, true);
        let mut performance = Performance::new(&engine, rate, levels, true);
        let length = performance.seconds();
        perform(&mut performance, (rate as f64 * (length + 0.5)) as usize);
        assert!((performance.position() - 0.5).abs() < 0.05, "{}", performance.position());
        assert!(!performance.finished());
    }

    #[test]
    fn test_streaming_convolution_matches_the_offline_one() {
        let ir: Vec<f32> = (0..3000).map(|i| (i as f32 * 0.37).sin() * (-(i as f32) / 800.0).exp()).collect();
        let input: Vec<f32> = (0..BLOCK * 10).map(|i| ((i * 7919) % 13) as f32 / 13.0 - 0.5).collect();
        let mut expected = vec![0.0f32; input.len()];
        crate::reverb::convolve_add(&input, &ir, &mut expected, 0.5);
        let mut convolver = Convolver::new(&ir, &ir);
        let mut got = Vec::new();
        for block in input.chunks(BLOCK) {
            let (mut l, mut r) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
            convolver.process(block, &mut l, &mut r, 0.5);
            got.extend_from_slice(&l);
        }
        let worst = expected.iter().zip(&got).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(worst < 1e-4, "{}", worst);
    }

    #[test]
    fn test_a_new_version_takes_over_at_the_bar_line() {
        let rate = 22_050;
        let first = compile(SONG);
        let second = compile(&SONG.replace("qD4 qF4", "qE4 qG4"));
        let levels = Levels::measure(&first, rate, true);
        let mut playing = Performance::new(&first, rate, levels, true);
        playing.set_gain("bass", 0.5, 0.0);
        perform(&mut playing, rate as usize / 2);
        // A bar at 120 bpm is 2 seconds.
        let bar = playing.next_bar(playing.frame as f64);
        assert!((bar / rate as f64 - 2.0).abs() < 0.01, "{}", bar / rate as f64);
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        while bar >= (playing.frame + BLOCK as u64) as f64 {
            playing.next_block(&mut l, &mut r);
        }
        let ringing = playing.voices.len();
        let mut next = Performance::new(&second, rate, levels, true);
        next.take_over(playing, bar);
        assert!(ringing > 0 && next.voices.len() == ringing);
        assert!((next.time_at(bar) - 2.0).abs() < 1e-6);
        let bass = next.tracks().iter().position(|t| t == "bass").unwrap();
        assert_eq!(next.gains[bass].target, 0.5, "track levels carry over");
        // The new version's first notes of bar 2 start on the bar line.
        next.next_block(&mut l, &mut r);
        assert!(next.voices.iter().any(|v| (v.start as f64 - bar).abs() < rate as f64 * 0.01));
    }

    #[test]
    fn test_limiter_leaves_normal_levels_alone() {
        assert_eq!(limit(0.89), 0.89);
        assert!(limit(3.0) <= 1.0 && limit(-3.0) >= -1.0 && limit(0.95) < 0.95);
    }

    #[test]
    fn test_a_sample_with_bad_numbers_plays_as_silence() {
        let dir = std::env::temp_dir().join(format!("salt_realtime_nan_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::sampler::tests::write_float_wav(&dir.join("gong.wav"), f32::NAN);
        let song = "sample gong = \"gong.wav\"\nreverb 0.4\nsection a\n  sine q1 q3 q5 q8 |\n  gong delay 0.5 \"x...x...\"\n  kick \"x...x...\"\nend_section\n";
        let compiled = crate::driver::compile_with(song, Some(dir.clone()), false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let offline = compiled.song.render(8_000, false);
        assert!(offline.left.iter().chain(&offline.right).all(|s| s.is_finite()));
        assert!(offline.left.iter().any(|s| s.abs() > 0.01));
        let levels = Levels::measure(&compiled.song, 8_000, true);
        let mut performance = Performance::new(&compiled.song, 8_000, levels, true);
        let (left, right) = perform(&mut performance, 8_000 * 3);
        assert!(left.iter().chain(&right).all(|s| s.is_finite()) && left.iter().any(|s| s.abs() > 0.01));
        assert_eq!(limit(f32::NAN), 0.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_sample_rate_out_of_range_is_clamped() {
        let engine = compile(SONG);
        for (rate, expected) in [(0, 8_000), (1, 8_000), (u32::MAX, 192_000)] {
            let levels = Levels::measure(&engine, 8_000, true);
            let mut performance = Performance::new(&engine, rate, levels, true);
            assert_eq!(performance.sample_rate, expected);
            if rate < 8_000 {
                // At 0 Hz a looping song had no length and the block never finished.
                let (left, _) = perform(&mut performance, BLOCK);
                assert!(left.iter().all(|s| s.is_finite()));
            }
        }
    }

    #[test]
    fn test_jumping_to_a_section_keeps_its_humanized_downbeat() {
        let engine = compile(
            "@salt 1\nhumanize 1\nsection a\n  piano w_ |\nend\nsection b\n  piano wC4 |\n  strings wE4 |\n  organ wG4 |\n  bass wC2 |\n  flute wC5 |\n  brass wG3 |\n  kick \"x...\"\n  crash \"x...\"\nend\nplay a, b\n",
        );
        let rate = 22_050;
        let mut performance = Performance::new(&engine, rate, Levels::measure(&engine, rate, true), true);
        let start = performance.timeline().iter().find(|e| e.section == "b").unwrap().start;
        let near = |e: &&Scheduled| (e.at - start).abs() < 0.05 && !matches!(e.event, Event::Kick);
        let downbeat = performance.events.iter().filter(near).count();
        assert!(performance.events.iter().filter(near).any(|e| e.at < start), "humanize moves some of them early");
        performance.seek(start);
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        performance.next_block(&mut l, &mut r);
        assert_eq!(performance.voices.len(), downbeat);
    }

    #[test]
    fn test_a_tempo_edit_carries_on_at_the_same_bar() {
        let rate = 22_050;
        let song = |tempo: u32| compile(&format!("@salt 1\ntempo {}\nsection a\n  sine wA4 | wA4 | wA4 | wA4 |\nend\n", tempo));
        let (first, second) = (song(120), song(100));
        let levels = Levels::measure(&first, rate, true);
        let mut playing = Performance::new(&first, rate, levels, true);
        perform(&mut playing, rate as usize / 2);
        let bar = playing.next_bar(playing.frame as f64);
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        while bar >= (playing.frame + BLOCK as u64) as f64 {
            playing.next_block(&mut l, &mut r);
        }
        let mut next = Performance::new(&second, rate, levels, true);
        next.take_over(playing, bar);
        // Bar 2 starts at 2 s at 120 bpm, and at 2.4 s at 100 bpm.
        assert!((next.time_at(bar) - 2.4).abs() < 1e-6, "{}", next.time_at(bar));
        next.next_block(&mut l, &mut r);
        assert!(next.voices.iter().any(|v| (v.start as f64 - bar).abs() < rate as f64 * 0.01), "bar 2 starts on the bar line");
    }

    #[test]
    fn test_an_edit_to_a_line_with_effects_is_heard_at_the_swap() {
        let rate = 22_050;
        let song = |note: &str| {
            compile(&format!("@salt 1\ntempo 120\nsection a\n  sine lowpass 5000 w{n} | w{n} | w{n} | w{n} |\nend\n", n = note))
        };
        let (first, second) = (song("A4"), song("C5"));
        let levels = Levels::measure(&first, rate, true);
        let mut playing = Performance::new(&first, rate, levels, true);
        perform(&mut playing, rate as usize / 2);
        let bar = playing.next_bar(playing.frame as f64);
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        while bar >= (playing.frame + BLOCK as u64) as f64 {
            playing.next_block(&mut l, &mut r);
        }
        let mut next = Performance::new(&second, rate, levels, true);
        next.take_over(playing, bar);
        // Half a second past the swap, in bar 2: count the rises through zero.
        let (left, _) = perform(&mut next, rate as usize);
        let heard = &left[rate as usize / 2..];
        let rises = heard.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64;
        let hz = rises * rate as f64 / heard.len() as f64;
        assert!((hz - 523.25).abs() < 15.0, "the edited line plays C5 (523 Hz), heard {:.0} Hz", hz);
    }

    /// Swap `first` for `second` at a bar line 5 s in (in the key `transpose` semitones up),
    /// and return the level of each 20 ms from the swap to 2 s after it, with that of
    /// `first` played on without a swap.
    fn levels_across_a_swap(first: &str, second: &str, transpose: i32) -> Vec<(f64, f64)> {
        let rate = 22_050;
        let (first, second) = (compile(first), compile(second));
        let levels = Levels::measure(&first, rate, true);
        let mut playing = Performance::new(&first, rate, levels, true);
        let mut straight = Performance::new(&first, rate, levels, true);
        playing.set_transpose(transpose);
        straight.set_transpose(transpose);
        let mut heard = perform(&mut playing, rate as usize * 5).0;
        let bar = playing.next_bar(playing.frame as f64);
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        while bar >= (playing.frame + BLOCK as u64) as f64 {
            playing.next_block(&mut l, &mut r);
            heard.extend_from_slice(&l);
        }
        let swap = heard.len() + (bar - playing.frame as f64) as usize;
        let mut next = Performance::new(&second, rate, levels, true);
        next.take_over(playing, bar);
        heard.extend(perform(&mut next, rate as usize * 3).0);
        assert!(next.voices.iter().all(|v| !v.waiting), "the old version's lines have faded out");
        let unswapped = perform(&mut straight, heard.len()).0;
        let rms = |x: &[f32]| (x.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt();
        let window = rate as usize / 50;
        let span = swap..swap + rate as usize * 2;
        heard[span.clone()].chunks(window).map(rms).zip(unswapped[span].chunks(window).map(rms)).collect()
    }

    #[test]
    fn test_an_edit_leaves_no_gap_in_the_lines_with_effects() {
        // Six lines, each in a chain (the song-wide compressor), over eight bars.
        let song = |sine: &str| {
            let bars = |n: &str| format!("w{} | ", n).repeat(8);
            format!(
                "@salt 1\ntempo 120\ncompress 0.4\nsection a\n  sine {}\n  square octave 3 {b}\n  saw octave 3 {b}\n  piano {b}\n  strings {b}\n  pad {b}\nend\n",
                bars(sine),
                b = bars("1")
            )
        };
        // Unchanged, one line changed, and one changed in another key (rendered again as it plays).
        for (second, transpose) in [(song("1"), 0), (song("3"), 0), (song("3"), 2)] {
            let heard = levels_across_a_swap(&song("1"), &second, transpose);
            for (k, (swapped, straight)) in heard.into_iter().enumerate() {
                assert!(straight > 0.01, "the song plays");
                assert!(
                    swapped > 0.5 * straight,
                    "{} ms after the swap (transpose {}): {:.4} against {:.4}",
                    20 * k,
                    transpose,
                    swapped,
                    straight
                );
            }
        }
    }

    #[test]
    fn test_a_jump_asked_for_with_a_new_version_is_not_lost() {
        let rate = 22_050;
        let engine = compile("@salt 1\ntempo 120\nsection a\n  sine wA4 | wA4 | wA4 | wA4 |\nend\n");
        let levels = Levels::measure(&engine, rate, true);
        let player = Player::with_levels(&engine, rate, levels, true);
        // Listen for a while (the player renders ahead into its queue).
        let listen = |seconds: f64| {
            let mut out = vec![0.0f32; 512 * 2];
            let mut heard = 0usize;
            let deadline = std::time::Instant::now() + crate::test_limit(30.0);
            while heard < (seconds * rate as f64) as usize && std::time::Instant::now() < deadline {
                if player.shared.queue.queued() >= 512 {
                    player.fill(&mut out, 2);
                    heard += 512;
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
        };
        listen(3.0);
        player.replace(Performance::new(&engine, rate, levels, true), false);
        player.seek(0.0);
        listen(0.5);
        let position = player.status().position;
        assert!(position < 1.5, "the jump back to the start was heard: at {:.2} s", position);
    }

    #[test]
    fn test_the_position_is_where_the_listener_is() {
        let rate = 22_050;
        let engine = compile("@salt 1\ntempo 120\nsection a\n  sine wA4 | wA4 | wA4 | wA4 |\nend\n");
        let levels = Levels::measure(&engine, rate, true);
        let player = Player::with_levels(&engine, rate, levels, true);
        let deadline = std::time::Instant::now() + crate::test_limit(30.0);
        let mut out = vec![0.0f32; BLOCK * 2];
        // Take `frames` from the queue as the sound card would, waiting for the player.
        let take = |frames: usize, out: &mut Vec<f32>| {
            let mut taken = 0;
            while taken < frames && std::time::Instant::now() < deadline {
                if player.shared.queue.queued() >= BLOCK * 2 {
                    player.fill(out, 2);
                    taken += BLOCK;
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
            taken
        };
        // Wait until the player has filled its queue (as it has, playing along).
        let full = || {
            while player.shared.queue.queued() < (QUEUE_FRAMES - BLOCK) * 2 && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        let heard = take(rate as usize, &mut out);
        full();
        let at = heard as f64 / rate as f64;
        assert!((player.status().position - at).abs() < 0.01, "{} against {}", player.status().position, at);
        // A jump: the audio already queued is still heard first, and the position says so
        // (it used to count back from the new place and wrap round to the end of the loop).
        player.seek(0.0);
        let heard = heard + take(BLOCK * 2, &mut out);
        full();
        let at = heard as f64 / rate as f64;
        let position = player.status().position;
        assert!((position - at).abs() < 0.01, "before the jump is heard: {:.3} s against {:.3} s", position, at);
        // Once the queue has played through, the jump is heard.
        take(QUEUE_FRAMES, &mut out);
        let position = player.status().position;
        assert!(position < 0.1, "after the jump: {:.3} s", position);
    }

    #[test]
    fn test_a_song_that_ends_lets_its_echo_ring_out() {
        let rate = 8_000;
        // One bar at 60 bpm (4 s), its echo a second long: repeats ring for ten seconds more.
        let engine = compile("@salt 1\ntempo 60\nsection a\n  sine delay 1 qA4 q_ q_ q_ |\nend\nplay a\n");
        let mut performance = Performance::new(&engine, rate, Levels::measure(&engine, rate, false), false);
        perform(&mut performance, rate as usize * 9);
        assert!(!performance.finished(), "the echoes still ring 5 s after the end");
        // At four times the speed the bar takes a second, and its echoes as long as ever.
        let mut fast = Performance::new(&engine, rate, Levels::measure(&engine, rate, false), false);
        fast.set_speed(4.0);
        perform(&mut fast, rate as usize * 6);
        assert!(!fast.finished(), "5 s after a fast song's end its echoes still ring");
    }

    #[test]
    fn test_no_kicks_are_kept_without_a_sidechain() {
        let engine = compile("@salt 1\nsection a\n  kick \"x.x.x.x.\"\nend\n");
        let rate = 22_050;
        let mut performance = Performance::new(&engine, rate, Levels::measure(&engine, rate, true), true);
        perform(&mut performance, rate as usize * 5);
        assert!(performance.kicks.is_empty());
    }
}
