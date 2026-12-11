use crate::chunk::{Chunk, OpCode, OPERAND_BYTES};
use crate::effects::{Effect, Effects};
use crate::music::{drum_name, midi_to_frequency, synthesize_drum, HitLine, MusicEngine, NoteEvent, Scale, Wave, DEFAULT_SAMPLE_RATE};
use crate::sampler::{Sampler, SamplerRef, GM_DRUM_KEYS};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq)]
pub enum InterpretResult {
    OK,
    CompileErr,
    RuntimeErr,
}

/// A value on the VM stack.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Number(f64),
    Str(String),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Number(n) => write!(f, "{}", n),
            Value::Str(s) => write!(f, "{}", s),
        }
    }
}

/// How melodic notes sound: set with `scale`, `octave`, `wave` and `volume`.
#[derive(Debug, Clone)]
struct Voice {
    scale: Scale,
    /// None: the instrument's own default octave.
    octave: Option<i32>,
    wave: Wave,
    volume: f32,
    /// A sampled instrument chosen by name; overrides `wave`.
    sampler: Option<SamplerRef>,
    /// A synth patch chosen by name (`patch name ... end_patch`); overrides `wave`.
    synth: Option<std::sync::Arc<crate::synth::Patch>>,
    /// `wave` stands in for a sampled instrument, so it keeps that
    /// instrument's default octave (both versions play the same notes).
    stand_in: bool,
    /// Velocity from the last dynamic mark (80 = mf).
    velocity: f32,
    /// `attack` and `release` settings in seconds (None: the instrument's own).
    attack: Option<f32>,
    release: Option<f32>,
    /// Intensity layer (`layer N`).
    layer: u8,
    /// The line's effects (`drive`, `crush`, `lowpass`... in the order written) and sends
    /// (`reverb`, `delay`).
    effects: std::sync::Arc<Effects>,
    /// The SNES sound chip on each note (`snes N` before any other effect), 0 for none.
    snes: f32,
    /// Stereo place (`pan N`); None: where the instrument usually sits.
    pan: Option<f32>,
    /// Semitones every note moves (`transpose N`).
    transpose: i32,
}

/// A hairpin in progress: notes from `first` on (in `section`), starting at
/// `start` beats, change gradually from `from` to the next dynamic mark.
#[derive(Debug, Clone)]
struct Hairpin {
    section: String,
    first: usize,
    start: f64,
    from: f32,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            scale: Scale::c_major(),
            octave: None,
            wave: Wave::Piano,
            volume: 1.0,
            sampler: None,
            synth: None,
            stand_in: false,
            velocity: 80.0,
            attack: None,
            release: None,
            layer: 0,
            effects: Default::default(),
            snes: 0.0,
            pan: None,
            transpose: 0,
        }
    }
}

pub struct VM {
    music_engine: MusicEngine,
    variables: HashMap<String, f64>,
    samples: HashMap<String, Vec<f32>>,
    sample_rates: HashMap<String, u32>,
    stack: Vec<Value>,
    /// Beat position of the next melody note, per section.
    cursors: HashMap<String, f64>,
    /// Parent sections of the synth voice being filled in.
    section_stack: Vec<Option<String>>,
    /// Voice settings to restore when a synth line ends.
    voice_stack: Vec<Voice>,
    /// Each synth line's own voice, so `then` can continue it.
    line_voices: HashMap<String, Voice>,
    hairpin: Option<Hairpin>,
    /// A drum line's own `layer` (None: the voice's).
    hit_layer: Option<u8>,
    /// A drum line's own settings (volume, pan, effects) while it is read.
    hit_line: Option<HitLine>,
    /// Whether a `key` or `scale` was set outside any section, and the sections that
    /// set their own (for [`MusicEngine::declared_keys`]).
    key_declared: bool,
    keyed_sections: std::collections::HashSet<String>,
    /// Voice settings made outside any section (the song defaults).
    global_voice: Voice,
    /// Voice settings in effect right now.
    voice: Voice,
    /// (start, duration) of the last note, for chord tones.
    last_note: Option<(f64, f64)>,
    /// Which pitches each written note produced, by source token (for `salt-lang upgrade`).
    pub pitch_origins: HashMap<usize, std::collections::BTreeSet<(i32, i32)>>,
    /// Directory relative sample paths are resolved against.
    base_dir: Option<PathBuf>,
    /// Sampled instruments declared with `instrument name = "path"`.
    instruments: HashMap<String, SamplerRef>,
    /// Synth patches declared with `patch name ... end_patch`.
    patches: HashMap<String, std::sync::Arc<crate::synth::Patch>>,
    /// Instruments playing their built-in fallback (samples missing or turned off).
    fallbacks: HashMap<String, Wave>,
    /// Drums already provided by a drum kit (later kits only fill gaps).
    kit_drums: std::collections::HashSet<String>,
    /// Drums the song plays anywhere (a kit loads only these).
    drums_used: std::collections::HashSet<String>,
    /// Load sample libraries (false: play every instrument's built-in fallback).
    use_samples: bool,
    /// Echo `print` output to stdout as it happens.
    echo: bool,
    /// Source line of the instruction being run.
    line: u64,
    /// Text produced by `print` statements.
    pub output: Vec<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<crate::error::Error>,
}

impl VM {
    pub fn new() -> Self {
        Self {
            music_engine: MusicEngine::new(),
            variables: HashMap::new(),
            samples: HashMap::new(),
            sample_rates: HashMap::new(),
            stack: Vec::new(),
            cursors: HashMap::new(),
            section_stack: Vec::new(),
            voice_stack: Vec::new(),
            line_voices: HashMap::new(),
            hairpin: None,
            hit_layer: None,
            hit_line: None,
            key_declared: false,
            keyed_sections: std::collections::HashSet::new(),
            global_voice: Voice::default(),
            voice: Voice::default(),
            last_note: None,
            pitch_origins: HashMap::new(),
            base_dir: None,
            instruments: HashMap::new(),
            patches: HashMap::new(),
            fallbacks: HashMap::new(),
            kit_drums: std::collections::HashSet::new(),
            drums_used: std::collections::HashSet::new(),
            use_samples: true,
            echo: true,
            line: 0,
            output: Vec::new(),
            warnings: Vec::new(),
            errors: Vec::new(),
        }
    }

    /// Resolve relative sample paths against this directory (usually the
    /// directory of the .slt file).
    pub fn with_base_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.base_dir = dir;
        self
    }

    /// With `false`, sampled instruments play their built-in fallbacks and
    /// `drumkit` is ignored: the song uses no sample libraries at all.
    pub fn with_samples(mut self, use_samples: bool) -> Self {
        self.use_samples = use_samples;
        self
    }

    pub fn with_echo(mut self, echo: bool) -> Self {
        self.echo = echo;
        self
    }

    /// Process the bytecode and then play the song through the speakers.
    #[cfg(feature = "playback")]
    pub fn interpret(&mut self, chunk: &Chunk) -> InterpretResult {
        let result = self.process(chunk);
        if result == InterpretResult::OK && !self.music_engine.sections.is_empty() {
            if let Err(e) = self.song().play() {
                self.errors.push(crate::error::Error::new(0, e));
                return InterpretResult::RuntimeErr;
            }
        }
        result
    }

    /// Process the bytecode without starting music playback.
    pub fn process(&mut self, chunk: &Chunk) -> InterpretResult {
        // Which drums play anywhere in the song, so a drum kit loads only those.
        for (at, op) in chunk.instructions() {
            let name = match op {
                x if x == OpCode::OpKick as u8 || x == OpCode::OpKickAt as u8 => Some("kick".to_string()),
                x if x == OpCode::OpSnare as u8 => Some("snare".to_string()),
                x if x == OpCode::OpHiHat as u8 => Some("hihat".to_string()),
                x if x == OpCode::OpHit as u8 => Some(Self::string(chunk, at + 1)),
                _ => None,
            };
            if let Some(name) = name {
                self.drums_used.insert(drum_name(&name).map(|d| d.to_string()).unwrap_or(name));
            }
        }
        self.run(chunk);
        // With a sampled kit loaded, say which drums the song uses that no kit provides.
        if !self.kit_drums.is_empty() {
            let mut synthesized: Vec<String> = self
                .music_engine
                .sections
                .values()
                .flat_map(|s| s.instrument_events.keys().cloned())
                .filter(|d| drum_name(d).is_some() && !self.kit_drums.contains(d))
                .collect();
            synthesized.sort();
            synthesized.dedup();
            if !synthesized.is_empty() {
                self.warn(format!("No drum kit has {}; synthesized instead (another drumkit line can supply it)", synthesized.join(", ")));
            }
        }
        if self.errors.is_empty() {
            InterpretResult::OK
        } else {
            InterpretResult::RuntimeErr
        }
    }

    /// The finished song, with all loaded samples attached, ready to render.
    pub fn song(&self) -> MusicEngine {
        let mut engine = self.music_engine.clone();
        engine.instruments = self.instruments.clone();
        for (name, data) in &self.samples {
            let rate = self.sample_rates.get(name).copied().unwrap_or(DEFAULT_SAMPLE_RATE);
            engine.set_sample_with_rate(name, data.clone(), rate);
        }
        engine
    }

    pub fn get_music_engine(&self) -> &MusicEngine {
        &self.music_engine
    }

    pub fn get_variables(&self) -> &HashMap<String, f64> {
        &self.variables
    }

    pub fn get_samples(&self) -> &HashMap<String, Vec<f32>> {
        &self.samples
    }

    fn warn(&mut self, message: String) {
        if !self.warnings.contains(&message) {
            self.warnings.push(message);
        }
    }

    // ---- samples ------------------------------------------------------------

    fn sample_candidates(&self, filename: &str) -> Vec<PathBuf> {
        let path = Path::new(filename);
        if path.is_absolute() {
            return vec![path.to_path_buf()];
        }
        let category = ["hihat", "kick", "snare"]
            .iter()
            .find(|c| filename.starts_with(*c))
            .map(|c| c.to_string())
            .or_else(|| filename.starts_with("piano").then(|| "synth".to_string()));

        let mut roots: Vec<PathBuf> = Vec::new();
        if let Some(dir) = &self.base_dir {
            roots.push(dir.clone());
        }
        roots.push(PathBuf::from("."));
        roots.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));

        let mut out = Vec::new();
        for root in roots {
            out.push(root.join(filename));
            if let Some(c) = &category {
                out.push(root.join("samples").join(c).join(filename));
            }
            out.push(root.join("samples").join(filename));
        }
        out
    }

    /// Expand `~` and resolve a relative path against the song's folder.
    /// A room by path, or by (part of) its name in Logic's library.
    fn find_room(&self, wanted: &str) -> Option<PathBuf> {
        let path = self.resolve_path(wanted);
        if path.is_file() {
            return Some(path);
        }
        let want = wanted.to_ascii_lowercase();
        let rooms = crate::setup::logic_rooms();
        rooms
            .iter()
            .find(|p| p.file_stem().is_some_and(|s| room_label(&s.to_string_lossy()).to_ascii_lowercase() == want))
            .or_else(|| rooms.iter().find(|p| p.file_stem().is_some_and(|s| s.to_string_lossy().to_ascii_lowercase().contains(&want))))
            .cloned()
    }

    fn resolve_path(&self, path: &str) -> PathBuf {
        let expanded = crate::setup::expand_home(path);
        if expanded.is_absolute() {
            return expanded;
        }
        match &self.base_dir {
            // `file.sf2#Preset` names a preset inside the file.
            Some(dir) if dir.join(crate::soundfont::split(&expanded).0).exists() => dir.join(&expanded),
            _ => expanded,
        }
    }

    fn load_sample(&mut self, filename: &str) -> Result<(Vec<f32>, u32), String> {
        // Sampled instruments (.exs, .sfz, .sf2 presets, folders) give a one-shot from their middle zone.
        let ext = crate::soundfont::split(Path::new(filename)).0.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let resolved = self.resolve_path(filename);
        if ext == "exs" || ext == "sfz" || ext == "sf2" || ext == "sf3" || resolved.is_dir() {
            let sampler = Sampler::load(&resolved)?;
            let zone = &sampler.zones[sampler.zones.len() / 2];
            let (mut audio, rate) = zone.hit(4.0);
            // A drum hit peaks near full scale, like the built-in and kit drums.
            let peak = audio.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            if peak > 1e-6 {
                audio.iter_mut().for_each(|s| *s *= 0.9 / peak);
            }
            return Ok((audio, rate));
        }
        if resolved.is_file() && !matches!(ext.as_str(), "wav") {
            return crate::sampler::read_audio(&resolved, 0, None);
        }
        let path = self
            .sample_candidates(filename)
            .into_iter()
            .find(|p| p.is_file())
            .ok_or_else(|| format!("sample file '{}' not found", filename))?;

        let head = crate::sampler::read_file(&path, crate::sampler::MAX_MEDIA_BYTES)?;
        if head.starts_with(b"version https://git-lfs") {
            return Err(format!("{} is a Git LFS pointer, not audio (run `git lfs pull` to download it)", path.display()));
        }

        let mut reader =
            hound::WavReader::new(std::io::Cursor::new(head)).map_err(|e| format!("failed to open WAV file {}: {}", path.display(), e))?;
        let spec = reader.spec();
        let samples: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Int => {
                let max = (1i64 << (spec.bits_per_sample - 1)) as f32;
                reader.samples::<i32>().filter_map(Result::ok).map(|s| s as f32 / max).collect()
            }
            // NaN or infinity (a damaged file) plays as silence instead of spreading through the mix.
            hound::SampleFormat::Float => {
                reader.samples::<f32>().filter_map(Result::ok).map(|s| if s.is_finite() { s } else { 0.0 }).collect()
            }
        };
        let channels = spec.channels.max(1) as usize;
        let mono = if channels > 1 { samples.chunks(channels).map(|c| c.iter().sum::<f32>() / channels as f32).collect() } else { samples };
        Ok((mono, spec.sample_rate))
    }

    fn store_sample(&mut self, name: &str, data: Vec<f32>, rate: u32) {
        self.samples.insert(name.to_string(), data);
        self.sample_rates.insert(name.to_string(), rate);
    }

    /// Load a sample file for `name`. Built-in drums fall back to a
    /// synthesized sound (with a warning) if the file cannot be used.
    fn define_sample(&mut self, name: &str, filename: &str) -> Result<(), String> {
        match self.load_sample(filename) {
            Ok((data, rate)) => {
                self.store_sample(name, data, rate);
                Ok(())
            }
            Err(e) if is_builtin_drum(name) => {
                self.warn(format!("{}; using a synthesized {} instead", e, name));
                self.store_sample(name, synthesize_drum(drum_kind(name), DEFAULT_SAMPLE_RATE), DEFAULT_SAMPLE_RATE);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    fn get_sample(&self, name: &str) -> Option<&Vec<f32>> {
        self.samples.get(name)
    }

    /// Make sure a built-in drum has a sound: its default sample file if it
    /// is available, otherwise a synthesized drum.
    fn ensure_instrument_has_sample(&mut self, instrument: &str) {
        if self.samples.contains_key(instrument) || !is_builtin_drum(instrument) {
            return;
        }
        let default_file = format!("{}-1.wav", drum_kind(instrument));
        match self.load_sample(&default_file) {
            Ok((data, rate)) => self.store_sample(instrument, data, rate),
            Err(_) => {
                // Synthesized drums are the normal path when no samples are installed.
                let data = synthesize_drum(drum_kind(instrument), DEFAULT_SAMPLE_RATE);
                self.store_sample(instrument, data, DEFAULT_SAMPLE_RATE);
            }
        }
    }

    // ---- execution ----------------------------------------------------------

    fn number(chunk: &Chunk, at: usize) -> f64 {
        chunk.constants[chunk.read_index(at)]
    }

    fn string(chunk: &Chunk, at: usize) -> String {
        chunk.strings[chunk.read_index(at)].clone()
    }

    /// `N` constants from `at` on (0 past the end of the table).
    fn operands<const N: usize>(chunk: &Chunk, at: usize) -> [f64; N] {
        std::array::from_fn(|k| chunk.constants.get(at + k).copied().unwrap_or(0.0))
    }

    fn pop_number(&mut self, line: u64, what: &str) -> Option<f64> {
        match self.stack.pop() {
            Some(Value::Number(n)) => Some(n),
            Some(Value::Str(s)) => {
                self.errors.push(crate::error::Error::new(line as usize, format!("{} must be a number, got \"{}\"", what, s)));
                None
            }
            None => None, // an earlier error (e.g. undefined variable) was already reported
        }
    }

    fn run(&mut self, chunk: &Chunk) {
        let (mut checked, mut last_offset) = (self.errors.len(), 0);
        for (offset, op) in chunk.instructions() {
            self.name_phrase_errors(chunk, &mut checked, last_offset);
            last_offset = offset;
            let arg = offset + 1;
            let line = chunk.get_line(offset);
            self.line = line;
            match op {
                x if x == OpCode::OpConstant as u8 => {
                    self.stack.push(Value::Number(Self::number(chunk, arg)));
                }
                x if x == OpCode::OpString as u8 => {
                    self.stack.push(Value::Str(Self::string(chunk, arg)));
                }
                x if x == OpCode::OpPrint as u8 => {
                    if let Some(value) = self.stack.pop() {
                        self.emit(value.to_string());
                    }
                }
                x if x == OpCode::OpPrintMany as u8 => {
                    let count = Self::number(chunk, arg) as usize;
                    let start = self.stack.len().saturating_sub(count);
                    let values: Vec<String> = self.stack.drain(start..).map(|v| v.to_string()).collect();
                    self.emit(values.join(" "));
                }
                x if x == OpCode::OpDefineGlobal as u8 => {
                    let name = Self::string(chunk, arg);
                    if let Some(value) = self.pop_number(line, &format!("variable '{}'", name)) {
                        self.variables.insert(name, value);
                    }
                }
                x if x == OpCode::OpGetGlobal as u8 => {
                    let name = Self::string(chunk, arg);
                    match self.variables.get(&name) {
                        Some(value) => self.stack.push(Value::Number(*value)),
                        None => self.errors.push(crate::error::Error::new(line as usize, format!("Undefined variable '{}'", name))),
                    }
                }
                x if x == OpCode::OpBpm as u8 => self.music_engine.set_bpm(Self::number(chunk, arg)),
                x if x == OpCode::OpBpmFromStack as u8 => {
                    if let Some(bpm) = self.pop_number(line, "bpm").and_then(|bpm| self.valid_bpm(bpm, line)) {
                        self.music_engine.set_bpm(bpm);
                    }
                }
                x if x == OpCode::OpSectionBpm as u8 => {
                    self.music_engine.set_current_section_bpm(Self::number(chunk, arg));
                }
                x if x == OpCode::OpSectionBpmFromStack as u8 => {
                    if let Some(bpm) = self.pop_number(line, "bpm").and_then(|bpm| self.valid_bpm(bpm, line)) {
                        self.music_engine.set_current_section_bpm(bpm);
                    }
                }
                x if x == OpCode::OpBeat as u8 || x == OpCode::OpTimeSignature as u8 => {
                    let i = chunk.read_index(arg);
                    self.music_engine.set_time_signature(chunk.constants[i], chunk.constants[i + 1]);
                }
                x if x == OpCode::OpSectionTimeSignature as u8 => {
                    let i = chunk.read_index(arg);
                    self.music_engine.set_current_section_time_signature(chunk.constants[i], chunk.constants[i + 1]);
                }
                x if x == OpCode::OpDivision as u8 => self.music_engine.set_division(Self::number(chunk, arg)),
                x if x == OpCode::OpSectionDivision as u8 => {
                    self.music_engine.set_current_section_division(Self::number(chunk, arg));
                }
                x if x == OpCode::OpLoopAmount as u8 => self.music_engine.set_loop_amount(Self::number(chunk, arg)),
                x if x == OpCode::OpLoop as u8 => self.music_engine.set_current_section_loop(Self::number(chunk, arg)),
                x if x == OpCode::OpSection as u8 => self.begin_section(Self::string(chunk, arg)),
                x if x == OpCode::OpEndSection as u8 => self.end_section(),
                x if x == OpCode::OpPlaySection as u8 => {
                    let name = Self::string(chunk, arg);
                    if self.music_engine.sections.contains_key(&name) {
                        self.music_engine.play_section(&name);
                    } else {
                        self.errors.push(crate::error::Error::new(line as usize, format!("Undefined section '{}'", name)));
                    }
                }
                x if x == OpCode::OpKick as u8 || x == OpCode::OpKickAt as u8 => self.hit("kick", Self::number(chunk, arg), line),
                x if x == OpCode::OpSnare as u8 => self.hit("snare", Self::number(chunk, arg), line),
                x if x == OpCode::OpHiHat as u8 => self.hit("hihat", Self::number(chunk, arg), line),
                x if x == OpCode::OpHit as u8 => {
                    let instrument = Self::string(chunk, arg);
                    let i = chunk.read_index(arg + OPERAND_BYTES);
                    let c = &chunk.constants;
                    let division = if c[i + 1] > 0.0 { Some(c[i + 1]) } else { None };
                    self.hit_full(&instrument, c[i], division, c[i + 2] as f32, line);
                }
                x if x == OpCode::OpPatternBars as u8 => {
                    let instrument = Self::string(chunk, arg);
                    let bars = chunk.constants[chunk.read_index(arg + OPERAND_BYTES)];
                    self.music_engine.set_pattern_bars(&instrument, line, bars as usize);
                }
                x if x == OpCode::OpDefineSample as u8 => {
                    let name = Self::string(chunk, arg);
                    let file = Self::string(chunk, arg + OPERAND_BYTES);
                    // An explicit sample replaces whatever a drum kit gave this drum.
                    self.music_engine.drum_layers.remove(&name);
                    if let Err(e) = self.define_sample(&name, &file) {
                        self.errors.push(crate::error::Error::new(line as usize, format!("Cannot load sample '{}': {}", name, e)));
                    }
                }
                x if x == OpCode::OpGetSample as u8 => {
                    let name = Self::string(chunk, arg);
                    if self.get_sample(&name).is_none() {
                        self.warn(format!("Sample '{}' not found", name));
                    }
                }
                x if x == OpCode::OpNote as u8 => {
                    // The note's nine operands, copied out (not the whole constant table, which
                    // grows with the song: copying it per note made long songs quadratic).
                    let c = Self::operands::<9>(chunk, chunk.read_index(arg));
                    let is_rest = c[2] != 0.0;
                    let glide = c[5] != 0.0;
                    let pitch = if is_rest {
                        None
                    } else {
                        let midi = self.resolve_pitch(c[6] as u8, c[3] as i32, c[4] as i32, c[7] as i32);
                        self.record_origin(c[8] as usize, midi, c[7] as i32);
                        Some(midi)
                    };
                    self.process_note(c[0] as u8, c[1] != 0.0, pitch, glide, line);
                }
                x if x == OpCode::OpChordNote as u8 => {
                    let c = Self::operands::<5>(chunk, chunk.read_index(arg));
                    let midi = self.resolve_pitch(c[2] as u8, c[0] as i32, c[1] as i32, c[3] as i32);
                    self.record_origin(c[4] as usize, midi, c[3] as i32);
                    self.process_chord_note(midi, c[0] as i32, line);
                }
                x if x == OpCode::OpScale as u8 => {
                    let name = Self::string(chunk, arg);
                    match Scale::parse(&name) {
                        Some(scale) => {
                            self.declare_key(&scale);
                            self.set_voice(|v| v.scale = scale.clone())
                        }
                        None => self.errors.push(crate::error::Error::new(line as usize, format!("Unknown scale '{}'", name))),
                    }
                }
                x if x == OpCode::OpOctave as u8 => {
                    let octave = Self::number(chunk, arg) as i32;
                    self.set_voice(|v| v.octave = Some(octave));
                }
                x if x == OpCode::OpWave as u8 => {
                    let name = Self::string(chunk, arg);
                    if let Some(current) = self.music_engine.current_section.clone() {
                        if let Some(section) = self.music_engine.sections.get_mut(&current) {
                            if section.parent.is_some() && section.label.is_none() {
                                section.label = Some(name.clone());
                            }
                        }
                    }
                    if let Some(patch) = self.patches.get(&name).cloned() {
                        self.set_voice(|v| {
                            v.wave = patch.wave();
                            v.synth = Some(patch.clone());
                            v.sampler = None;
                            v.stand_in = false;
                        });
                    } else if let Some(sampler) = self.instruments.get(&name).cloned() {
                        self.set_voice(|v| {
                            v.sampler = Some(sampler.clone());
                            v.synth = None;
                        });
                    } else if let Some(wave) = self.fallbacks.get(&name).copied() {
                        self.set_voice(|v| {
                            v.wave = wave;
                            v.sampler = None;
                            v.synth = None;
                            v.stand_in = true;
                        });
                    } else if let Some(wave) = Wave::parse(&name) {
                        self.set_voice(|v| {
                            v.wave = wave;
                            v.sampler = None;
                            v.synth = None;
                            v.stand_in = false;
                        });
                    }
                }
                x if x == OpCode::OpInstrument as u8 => {
                    let name = Self::string(chunk, arg);
                    let path = self.resolve_path(&Self::string(chunk, arg + OPERAND_BYTES));
                    let fallback = Wave::parse(&Self::string(chunk, arg + 2 * OPERAND_BYTES));
                    let tune = Self::number(chunk, arg + 3 * OPERAND_BYTES);
                    if !self.use_samples {
                        // The samples-free version: every instrument plays its stand-in.
                        self.fallbacks.insert(name, fallback.unwrap_or(Wave::Piano));
                        continue;
                    }
                    match (Sampler::load(&path), fallback) {
                        (Ok(sampler), _) => {
                            self.instruments.insert(name, SamplerRef(sampler, tune));
                        }
                        (Err(e), Some(wave)) => {
                            self.warn(format!("Instrument '{}' uses the built-in {}: {}", name, wave.name(), e));
                            self.fallbacks.insert(name, wave);
                        }
                        (Err(e), None) => self.errors.push(
                            crate::error::Error::new(line as usize, format!("Cannot load instrument '{}': {}", name, e)).with_suggestion(
                                format!(
                                    "Give it a built-in fallback so the song plays without the samples: instrument {} = \"...\" or piano",
                                    name
                                ),
                            ),
                        ),
                    }
                }
                x if x == OpCode::OpPatch as u8 => {
                    let text = Self::string(chunk, arg);
                    let mut parts = text.split('\n');
                    let name = parts.next().unwrap_or_default().to_string();
                    let lines: Vec<(u64, String)> =
                        parts.filter_map(|l| l.split_once('\t')).map(|(n, l)| (n.parse().unwrap_or(line), l.to_string())).collect();
                    // The parser has reported any mistakes already.
                    if let Ok(patch) = crate::synth::Patch::parse(&name, &lines) {
                        self.patches.insert(name, std::sync::Arc::new(patch));
                    }
                }
                x if x == OpCode::OpDrumKit as u8 => {
                    if !self.use_samples {
                        continue;
                    }
                    let path = self.resolve_path(&Self::string(chunk, arg));
                    let keys: Vec<i32> = GM_DRUM_KEYS
                        .iter()
                        .filter(|(drum, _)| self.drums_used.contains(*drum) && !self.kit_drums.contains(*drum))
                        .flat_map(|(_, k)| k.iter().copied())
                        .collect();
                    if keys.is_empty() {
                        continue;
                    }
                    match crate::sampler::load_kit(&path, &keys) {
                        Ok(kit) => {
                            for (drum, keys) in GM_DRUM_KEYS {
                                // A second kit only fills the drums the first one lacked.
                                if self.kit_drums.contains(drum) {
                                    continue;
                                }
                                let found = keys
                                    .iter()
                                    .find_map(|k| kit.get(k).filter(|l| !(l.soft.is_empty() && l.normal.is_empty() && l.hard.is_empty())));
                                if let Some(layers) = found {
                                    // The kit's recordings play from drum_layers; no second copy.
                                    self.music_engine.drum_layers.insert(drum.to_string(), layers.clone());
                                    self.kit_drums.insert(drum.to_string());
                                }
                            }
                        }
                        // The built-in kit is always there to fall back on.
                        Err(e) => self.warn(format!("Using the built-in drums: cannot load the drum kit ({})", e)),
                    }
                }
                x if x == OpCode::OpVolume as u8 => {
                    let volume = Self::number(chunk, arg) as f32;
                    match &mut self.hit_line {
                        Some(hit_line) => hit_line.volume = volume,
                        None => self.set_voice(|v| v.volume = volume),
                    }
                }
                x if x == OpCode::OpSwing as u8 => {
                    self.music_engine.set_swing(Self::number(chunk, arg));
                }
                x if x == OpCode::OpDynamic as u8 => {
                    let velocity = Self::number(chunk, arg) as f32;
                    self.dynamic(velocity);
                }
                x if x == OpCode::OpHairpin as u8 => {
                    if let Some(section) = self.music_engine.current_section.clone() {
                        let first = self.music_engine.sections.get(&section).map_or(0, |s| s.notes.len());
                        let start = self.cursors.get(&section).copied().unwrap_or(0.0);
                        self.hairpin = Some(Hairpin { section, first, start, from: self.voice.velocity });
                    }
                }
                x if x == OpCode::OpAttack as u8 => {
                    let seconds = Self::number(chunk, arg) as f32;
                    self.set_voice(|v| v.attack = Some(seconds));
                }
                x if x == OpCode::OpRelease as u8 => {
                    let seconds = Self::number(chunk, arg) as f32;
                    self.set_voice(|v| v.release = Some(seconds));
                }
                x if x == OpCode::OpTranspose as u8 => {
                    let semitones = Self::number(chunk, arg).round().clamp(-48.0, 48.0) as i32;
                    self.set_voice(|v| v.transpose = semitones);
                }
                x if x == OpCode::OpSnes as u8 => {
                    let amount = Self::number(chunk, arg).clamp(0.0, 1.0) as f32;
                    if let Some(hit_line) = &mut self.hit_line {
                        hit_line.own_snes = true;
                        self.add_effect(Effect::Snes(amount));
                        continue;
                    }
                    // For the whole song, it reaches the drums too.
                    if self.music_engine.current_section.is_none() {
                        self.music_engine.snes = amount;
                    }
                    // First on a line, the chip plays each note (as on the console); after
                    // another effect, it runs on the line at that point of the chain.
                    self.set_voice(|v| {
                        if v.effects.chain.is_empty() {
                            v.snes = amount;
                        } else {
                            v.snes = 0.0;
                            std::sync::Arc::make_mut(&mut v.effects).add(Effect::Snes(amount));
                        }
                    });
                }
                x if x == OpCode::OpPan as u8 => {
                    let pan = Self::number(chunk, arg).clamp(-1.0, 1.0) as f32;
                    match &mut self.hit_line {
                        Some(hit_line) => hit_line.pan = Some(pan),
                        None => self.set_voice(|v| v.pan = Some(pan)),
                    }
                }
                x if x == OpCode::OpDrive as u8 => {
                    let drive = Self::number(chunk, arg).clamp(0.0, 1.0) as f32;
                    self.add_effect(Effect::Drive(drive));
                }
                x if x == OpCode::OpCrush as u8 => {
                    let amount = Self::number(chunk, arg).clamp(0.0, 1.0) as f32;
                    self.add_effect(Effect::Crush(amount));
                }
                x if x == OpCode::OpLowPass as u8 => {
                    let hz = Self::number(chunk, arg).clamp(20.0, 20_000.0) as f32;
                    self.add_effect(Effect::LowPass(hz));
                }
                x if x == OpCode::OpHighPass as u8 => {
                    let hz = Self::number(chunk, arg).clamp(20.0, 20_000.0) as f32;
                    self.add_effect(Effect::HighPass(hz));
                }
                x if x == OpCode::OpEq as u8 => {
                    let [shape, hz, db] = Self::operands::<3>(chunk, chunk.read_index(arg));
                    let shape = crate::effects::EqShape::from_code(shape);
                    self.add_effect(Effect::Equalizer { shape, hz: hz.clamp(20.0, 20_000.0) as f32, db: db.clamp(-24.0, 24.0) as f32 });
                }
                x if x == OpCode::OpCompress as u8 => {
                    let amount = Self::number(chunk, arg).clamp(0.0, 1.0) as f32;
                    self.add_effect(Effect::Compress(amount));
                }
                x if x == OpCode::OpDelay as u8 => {
                    let amount = Self::number(chunk, arg).clamp(0.0, 1.0) as f32;
                    self.change_effects(|e| e.delay = amount);
                }
                x if x == OpCode::OpRamp as u8 => {
                    let track = Self::string(chunk, arg);
                    let [setting, from, to, first, last] = Self::operands::<5>(chunk, chunk.read_index(arg + OPERAND_BYTES));
                    let setting = crate::automation::Setting::from_code(setting);
                    let (low, high) = setting.range();
                    let ramp = crate::automation::RampSpec {
                        track,
                        setting,
                        from: from.clamp(low, high) as f32,
                        to: to.clamp(low, high) as f32,
                        bars: (first >= 0.0 && last > first).then_some((first, last)),
                        line,
                    };
                    let section = self.music_engine.current_section.clone();
                    match section.and_then(|name| self.music_engine.sections.get_mut(&name)) {
                        Some(section) => section.ramps.push(ramp),
                        None => self.errors.push(crate::error::Error::new(line as usize, "'ramp' must be inside a section".to_string())),
                    }
                }
                x if x == OpCode::OpParam as u8 => {
                    let name = Self::string(chunk, arg);
                    let [default] = Self::operands::<1>(chunk, chunk.read_index(arg + OPERAND_BYTES));
                    let param = crate::automation::Param { name, default: default.clamp(0.0, 1.0) as f32 };
                    self.music_engine.params.push(param);
                }
                x if x == OpCode::OpControl as u8 => {
                    use crate::automation::{Control, ControlTarget, Setting};
                    let param = Self::string(chunk, arg);
                    let [target, setting, from, to] = Self::operands::<4>(chunk, chunk.read_index(arg + OPERAND_BYTES));
                    let setting = Setting::from_code(setting);
                    let (low, high) = setting.range();
                    let target = if target < 0.0 { ControlTarget::Mix } else { ControlTarget::Layer(target.min(9.0) as u8) };
                    self.music_engine.controls.push(Control {
                        param,
                        target,
                        setting,
                        from: from.clamp(low, high) as f32,
                        to: to.clamp(low, high) as f32,
                        line,
                    });
                }
                x if x == OpCode::OpMaster as u8 => {
                    let code = Self::operands::<4>(chunk, chunk.read_index(arg));
                    self.music_engine.master.add_code(code);
                }
                x if x == OpCode::OpHitLine as u8 => {
                    self.hit_line = (Self::number(chunk, arg) > 0.0).then(HitLine::default);
                }
                x if x == OpCode::OpLayer as u8 => {
                    let layer = Self::number(chunk, arg).clamp(0.0, 9.0) as u8;
                    self.set_voice(|v| v.layer = layer);
                }
                x if x == OpCode::OpHitLayer as u8 => {
                    let layer = Self::number(chunk, arg);
                    self.hit_layer = (layer >= 0.0).then(|| layer.clamp(0.0, 9.0) as u8);
                }
                x if x == OpCode::OpHumanize as u8 => {
                    self.music_engine.set_humanize(Self::number(chunk, arg));
                }
                x if x == OpCode::OpSidechain as u8 => {
                    self.music_engine.sidechain = Self::number(chunk, arg).clamp(0.0, 1.0) as f32;
                }
                x if x == OpCode::OpRoom as u8 => {
                    let wanted = Self::string(chunk, arg);
                    if !self.use_samples {
                        continue;
                    }
                    match self.find_room(&wanted) {
                        Some(path) => match crate::sampler::read_audio_stereo(&path) {
                            Ok((left, right, rate)) => {
                                let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                                self.music_engine.room =
                                    Some(std::sync::Arc::new(crate::reverb::Room { name, left, right, sample_rate: rate }));
                            }
                            Err(e) => self.warn(format!("Cannot read the room '{}' ({}); using the built-in hall", wanted, e)),
                        },
                        None => {
                            let names: Vec<String> = crate::setup::logic_rooms()
                                .iter()
                                .filter(|p| {
                                    p.to_string_lossy().contains("Hall")
                                        || p.to_string_lossy().contains("Church")
                                        || p.to_string_lossy().contains("Chamber")
                                })
                                .filter_map(|p| p.file_stem().map(|s| room_label(&s.to_string_lossy())))
                                .take(8)
                                .collect();
                            self.warn(format!(
                                "No room '{}' found; using the built-in hall.{}",
                                wanted,
                                if names.is_empty() {
                                    String::new()
                                } else {
                                    format!(" Rooms in Logic's library include: {}", names.join(", "))
                                }
                            ));
                        }
                    }
                }
                x if x == OpCode::OpReverb as u8 => {
                    let amount = Self::number(chunk, arg).clamp(0.0, 1.0) as f32;
                    // Outside sections, the song's hall; after an instrument or drum, that line's send.
                    if self.music_engine.current_section.is_none() {
                        self.music_engine.reverb = amount;
                    } else {
                        self.change_effects(|e| e.reverb = Some(amount));
                    }
                }
                _ => {} // OpReturn and arithmetic opcodes are not used by the language yet
            }
        }
        self.name_phrase_errors(chunk, &mut checked, last_offset);
    }

    /// A tempo from a variable, held to the same range as a written one.
    fn valid_bpm(&mut self, bpm: f64, line: u64) -> Option<f64> {
        use crate::parser::{MAX_BPM, MIN_BPM};
        if (MIN_BPM..=MAX_BPM).contains(&bpm) {
            return Some(bpm);
        }
        self.errors.push(crate::error::Error::new(
            line as usize,
            format!(
                "Invalid BPM {}: use a number from {} to {}",
                if bpm.abs() < 1e9 { bpm.to_string() } else { format!("{:e}", bpm) },
                MIN_BPM,
                MAX_BPM
            ),
        ));
        None
    }

    /// Errors the op at `offset` raised while playing a phrase's notes say which phrase.
    fn name_phrase_errors(&mut self, chunk: &Chunk, checked: &mut usize, offset: usize) {
        if self.errors.len() > *checked {
            if let Some(name) = chunk.phrase_at(offset) {
                for error in &mut self.errors[*checked..] {
                    error.message = format!("{} (in phrase '{}')", error.message, name);
                }
            }
        }
        *checked = self.errors.len();
    }

    fn emit(&mut self, text: String) {
        if self.echo {
            println!("{}", text);
        }
        self.output.push(text);
    }

    /// Change the voice; outside a section this also changes the song default.
    fn set_voice(&mut self, change: impl Fn(&mut Voice)) {
        change(&mut self.voice);
        if self.music_engine.current_section.is_none() {
            change(&mut self.global_voice);
        }
    }

    /// Change the effects of the drum line being read, or else of the voice.
    fn change_effects(&mut self, change: impl Fn(&mut Effects)) {
        match &mut self.hit_line {
            Some(hit_line) => change(std::sync::Arc::make_mut(&mut hit_line.effects)),
            None => self.set_voice(|v| change(std::sync::Arc::make_mut(&mut v.effects))),
        }
    }

    /// An insert at the end of the line's chain (see [`Effects::add`]).
    fn add_effect(&mut self, effect: Effect) {
        self.change_effects(|e| e.add(effect));
    }

    /// A dynamic mark: notes from here play at `velocity`; an open hairpin in
    /// this line ends here, and its notes change gradually up to it.
    fn dynamic(&mut self, velocity: f32) {
        if let Some(h) = self.hairpin.take() {
            if Some(&h.section) == self.music_engine.current_section.as_ref() {
                let end = self.cursors.get(&h.section).copied().unwrap_or(h.start);
                if let Some(section) = self.music_engine.sections.get_mut(&h.section) {
                    let span = (end - h.start).max(1e-9);
                    let at = |beat: f64| h.from + (velocity - h.from) * (((beat - h.start) / span).clamp(0.0, 1.0) as f32);
                    for note in section.notes.iter_mut().skip(h.first) {
                        note.velocity = at(note.start);
                        note.velocity_end = at(note.start + note.duration);
                    }
                }
            }
        }
        self.voice.velocity = velocity;
    }

    /// Note a `key` or `scale` for [`MusicEngine::declared_keys`]: outside a section it
    /// is the key of the sections that follow; inside one, the first sets its key.
    fn declare_key(&mut self, scale: &Scale) {
        let Some(mut top) = self.music_engine.current_section.clone() else {
            self.key_declared = true;
            return;
        };
        while let Some(parent) = self.music_engine.sections.get(&top).and_then(|s| s.parent.clone()) {
            top = parent;
        }
        if self.keyed_sections.insert(top.clone()) {
            self.music_engine.declared_keys.insert(top, scale.clone());
        }
    }

    fn begin_section(&mut self, name: String) {
        self.hairpin = None;
        if name.contains('~') {
            // A synth voice inside the current section.
            let parent = self.music_engine.current_section.clone();
            self.section_stack.push(parent.clone());
            self.voice_stack.push(self.voice.clone());
            if self.music_engine.sections.contains_key(&name) {
                // `then`: continue this line with its own voice and position
                self.music_engine.current_section = Some(name.clone());
                if let Some(voice) = self.line_voices.get(&name) {
                    self.voice = voice.clone();
                }
                self.last_note = None;
                return;
            }
            match parent {
                Some(p) => self.music_engine.add_child_section(name.clone(), &p),
                None => self.music_engine.add_section(name.clone()),
            }
        } else {
            self.music_engine.add_section(name.clone());
            self.voice = self.global_voice.clone();
            self.keyed_sections.remove(&name);
            if self.key_declared {
                self.music_engine.declared_keys.insert(name.clone(), self.global_voice.scale.clone());
            }
        }
        self.cursors.insert(name, 0.0);
        self.last_note = None;
    }

    fn end_section(&mut self) {
        let is_synth = self.music_engine.current_section.as_ref().is_some_and(|s| s.contains('~'));
        if is_synth {
            if let Some(name) = self.music_engine.current_section.clone() {
                self.line_voices.insert(name, self.voice.clone());
            }
            // Back to the parent section, so later lines still land in it.
            self.music_engine.current_section = self.section_stack.pop().flatten();
            if let Some(voice) = self.voice_stack.pop() {
                self.voice = voice;
            }
        } else {
            self.music_engine.current_section = None;
            self.voice = self.global_voice.clone();
        }
        self.last_note = None;
    }

    fn hit(&mut self, instrument: &str, beat: f64, line: u64) {
        self.hit_full(instrument, beat, None, 1.0, line);
    }

    fn hit_full(&mut self, instrument: &str, beat: f64, division: Option<f64>, gain: f32, line: u64) {
        if self.music_engine.current_section.is_none() {
            self.errors.push(crate::error::Error::new(line as usize, format!("'{}' used outside a section", instrument)));
            return;
        }
        self.ensure_instrument_has_sample(instrument);
        if !self.samples.contains_key(instrument) {
            self.warn(format!("Instrument '{}' has no sample; its hits are silent", instrument));
        }
        let layer = self.hit_layer.unwrap_or(self.voice.layer);
        self.music_engine.add_hit_in_layer(instrument, beat, division, gain, layer, line);
        if let Some(hit_line) = &self.hit_line {
            self.music_engine.set_hit_line(instrument, line, hit_line);
        }
    }

    #[allow(clippy::too_many_arguments)]
    /// The MIDI note a written note asks for: `mode` 0 is a scale degree (in the line's
    /// octave and scale), 1 an absolute MIDI note, 2 semitones above C of the line's
    /// octave; an absolute note is then moved `shift` steps along the scale. None
    /// (reported) when it falls outside C0-C9.
    fn resolve_pitch(&mut self, mode: u8, value: i32, accidental: i32, shift: i32) -> Option<i32> {
        let octave = self.voice.octave.unwrap_or_else(|| {
            if self.voice.sampler.is_some() || self.voice.stand_in {
                4
            } else {
                self.voice.wave.default_octave()
            }
        });
        let midi = match mode {
            1 => value,
            2 => (octave + 1) * 12 + value,
            _ => return self.midi_for(value, accidental),
        };
        let midi = midi + self.voice.transpose;
        let midi = if shift != 0 { self.step_along_scale(midi, shift) } else { midi };
        if (12..=120).contains(&midi) {
            return Some(midi);
        }
        self.errors.push(
            crate::error::Error::new(
                self.line as usize,
                format!("Note {} is out of range (about {:.0} Hz)", midi, midi_to_frequency(midi)),
            )
            .with_suggestion("Notes must stay between C0 and C9".to_string()),
        );
        None
    }

    /// A note moved `steps` along the current scale (a note outside the scale moves
    /// with the scale note just below it).
    fn step_along_scale(&self, midi: i32, steps: i32) -> i32 {
        let scale = &self.voice.scale;
        for (accidental, target) in [(0, midi), (1, midi - 1), (2, midi - 2)] {
            if let Some(degree) = (-90..=150).find(|d| scale.degree_to_midi(*d, 4) == target) {
                return scale.degree_to_midi(degree + steps, 4) + accidental;
            }
        }
        midi
    }

    /// Remember which pitch a written note produced, and the phrase shift it was played
    /// with (for `salt-lang upgrade`).
    fn record_origin(&mut self, origin: usize, midi: Option<i32>, shift: i32) {
        if let (true, Some(midi)) = (origin > 0, midi) {
            // The pitch as written: `transpose` moves note names too.
            let written = midi - self.voice.transpose;
            self.pitch_origins.entry(origin - 1).or_default().insert((written, shift));
        }
    }

    fn process_note(&mut self, note_type: u8, is_dotted: bool, pitch: Option<Option<i32>>, glide: bool, line: u64) {
        let Some(section) = self.music_engine.current_section.clone() else {
            self.errors.push(crate::error::Error::new(line as usize, "note outside a section".to_string()));
            return;
        };
        let base = match note_type {
            0 => 1.0,  // quarter
            1 => 2.0,  // half
            2 => 4.0,  // whole
            3 => 0.5,  // eighth
            4 => 0.25, // sixteenth
            _ => 1.0,
        };
        let duration = if is_dotted { base * 1.5 } else { base };
        let cursor = self.cursors.entry(section).or_insert(0.0);
        let start = *cursor;
        *cursor += duration;
        let written = *cursor;
        self.music_engine.extend_written(written);

        match pitch {
            Some(Some(midi)) if glide && self.slide_into(start, duration, midi) => {
                self.last_note = Some((start, duration));
            }
            Some(Some(midi)) => {
                self.add_note(start, duration, midi);
                self.last_note = Some((start, duration));
            }
            // A note out of range: reported; chord tones still attach to its time.
            Some(None) => self.last_note = Some((start, duration)),
            None => self.last_note = None,
        }
    }

    /// Extend the previous note of this line so it glides to the new pitch.
    /// Returns false (play a normal note) if there is no note to slide from.
    fn slide_into(&mut self, start: f64, duration: f64, midi: i32) -> bool {
        let Some(section) = self.music_engine.current_section.clone() else { return false };
        let Some(notes) = self.music_engine.sections.get_mut(&section).map(|s| &mut s.notes) else { return false };
        // The previous note is the last one of this line that ended where this one starts.
        let Some(previous) = notes.iter_mut().rev().find(|n| (n.start + n.duration - start).abs() < 1e-9) else {
            return false;
        };
        previous.glide.push((start - previous.start, midi_to_frequency(midi)));
        previous.duration = start + duration - previous.start;
        true
    }

    /// The MIDI note for a degree in the current voice, or None (reported) if out of range.
    fn midi_for(&mut self, degree: i32, accidental: i32) -> Option<i32> {
        let octave = self.voice.octave.unwrap_or_else(|| {
            if self.voice.sampler.is_some() || self.voice.stand_in {
                4
            } else {
                self.voice.wave.default_octave()
            }
        });
        let midi = self.voice.scale.degree_to_midi(degree, octave) + accidental + self.voice.transpose;
        if (12..=120).contains(&midi) {
            return Some(midi);
        }
        // Below C0 or above C9: inaudible, or garbage once it passes the sample rate.
        self.errors.push(
            crate::error::Error::new(
                self.line as usize,
                format!("Degree {} in octave {} is out of range (about {:.0} Hz)", degree, octave, midi_to_frequency(midi)),
            )
            .with_suggestion("Lower the degree or the octave; notes must stay between C0 and C9".to_string()),
        );
        None
    }

    fn process_chord_note(&mut self, midi: Option<i32>, written: i32, line: u64) {
        match (self.last_note, midi) {
            (Some((start, duration)), Some(midi)) => self.add_note(start, duration, midi),
            (Some(_), None) => {}
            (None, _) => {
                self.errors.push(crate::error::Error::new(line as usize, format!("chord tone '& {}' has no note before it", written)))
            }
        }
    }

    fn add_note(&mut self, start: f64, duration: f64, midi: i32) {
        self.music_engine.add_note(NoteEvent {
            start,
            duration,
            frequency: midi_to_frequency(midi),
            wave: self.voice.wave,
            volume: self.voice.volume,
            sampler: self.voice.sampler.clone(),
            synth: self.voice.synth.clone(),
            glide: Vec::new(),
            velocity: self.voice.velocity,
            velocity_end: self.voice.velocity,
            attack: self.voice.attack,
            release: self.voice.release,
            layer: self.voice.layer,
            effects: self.voice.effects.clone(),
            snes: self.voice.snes,
            pan: self.voice.pan,
        });
    }
}

impl Default for VM {
    fn default() -> Self {
        Self::new()
    }
}

/// "2.5s_Soft Hall" and "03.9s Prince Hall One-OST" -> "Soft Hall", "Prince Hall One".
pub fn room_label(stem: &str) -> String {
    let without_time = stem.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == 's').trim_start_matches(['_', ' ']);
    without_time.trim_end_matches("-OST").to_string()
}

fn is_builtin_drum(name: &str) -> bool {
    drum_name(name).is_some()
}

fn drum_kind(name: &str) -> &'static str {
    drum_name(name).unwrap_or("kick")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::Chunk;

    /// MIDI notes of every note in a section, in order.
    fn midis(source: &str, section: &str) -> Vec<i32> {
        let compiled = crate::driver::compile_with(source, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        compiled
            .song
            .section_members(section)
            .iter()
            .flat_map(|m| m.notes.iter())
            .map(|n| (12.0 * (n.frequency / 440.0).log2() + 69.0).round() as i32)
            .collect()
    }

    #[test]
    fn test_transpose_moves_note_names_chords_and_degrees() {
        let song = "@salt 1\nkey D minor\ntranspose 3\nsection a\n  piano octave 4 qD4 qF4 q{Dm} q1 |\nend\nplay a\n";
        // D minor up 3 is F minor: D4 -> F4, F4 -> Ab4, {Dm} -> F Ab C, degree 1 (D4) -> F4.
        assert_eq!(midis(song, "a"), vec![65, 68, 65, 68, 72, 65]);
    }

    #[test]
    fn test_transpose_per_section_and_line() {
        let song = "@salt 1\ntranspose 3\nsection a\n  transpose 0\n  piano wD4 |\n  bass transpose 12 wD2 |\nend\nsection b\n  piano wD4 |\nend\nplay a, b\n";
        assert_eq!(midis(song, "a"), vec![62, 50]);
        assert_eq!(midis(song, "b"), vec![65]);
    }

    #[test]
    fn test_master_line_builds_the_master_bus() {
        use crate::effects::EqShape;
        use crate::master::MasterStep;
        let compiled = crate::driver::compile_with(
            "@salt 1\nmaster eq low 40 -6 highpass 25 compress 0.3\nmaster eq high 8000 +2 loudness -14\nsection a\n  piano wD4 |\nend\nplay a\n",
            None,
            false,
            None,
            false,
        );
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let master = &compiled.song.master;
        assert_eq!(
            master.steps,
            vec![
                MasterStep::Eq { shape: EqShape::Low, hz: 40.0, db: -6.0 },
                MasterStep::HighPass(25.0),
                MasterStep::Compress(0.3),
                MasterStep::Eq { shape: EqShape::High, hz: 8000.0, db: 2.0 },
            ]
        );
        assert_eq!((master.limit, master.loudness), (None, Some(-14.0)));
        // Without a master line there is none.
        let plain = crate::driver::compile_with("@salt 1\nsection a\n  piano wD4 |\nend\nplay a\n", None, false, None, false);
        assert!(plain.song.master.is_empty());
    }

    #[test]
    fn test_master_line_mistakes_explain_themselves() {
        let errors = |line: &str| {
            let source = format!("@salt 1\n{}\nsection a\n  piano wD4 |\nend\nplay a\n", line);
            crate::driver::compile_with(&source, None, false, None, false).errors.join("\n")
        };
        assert!(errors("master").contains("Expected settings after 'master'"));
        assert!(errors("master reverb 0.3").contains("'reverb' is not a master setting"));
        assert!(errors("master limit 30").contains("Expected dB from 0 to 24"));
        assert!(errors("master loudness -50").contains("LUFS from -40 to -5"));
        assert!(errors("master eq 300").contains("Expected a frequency in Hz (20 to 20000) and a change in dB"));
        assert!(errors("master compress 2").contains("from 0 to 1"));
        assert!(errors("master limit 3 loudness -14").contains("set once"));
        assert!(errors("master limit 3\nmaster limit 4").contains("line 2 sets it"));
        let inside =
            crate::driver::compile_with("@salt 1\nsection a\n  master limit 3\n  piano wD4 |\nend\nplay a\n", None, false, None, false);
        assert!(inside.errors.join("\n").contains("outside section 'a'"), "{:?}", inside.errors);
        // An instrument named `master` still plays.
        let named = crate::driver::compile_with(
            "@salt 1\ninstrument master = \"nowhere.sfz\" or piano\nsection a\n  master wD4 |\nend\nplay a\n",
            None,
            false,
            None,
            false,
        );
        assert!(named.ok(), "{:?}", named.errors);
        assert!(named.song.master.is_empty());
    }

    #[test]
    fn test_eq_and_compress_join_the_chain_in_the_order_written() {
        use crate::effects::{Effect, EqShape};
        let compiled = crate::driver::compile_with(
            "@salt 1\nsection a\n  pad eq 300 -4 eq low 120 +3 compress 0.5 eq high 8000 - 2 wD4 |\n  snare compress 0.4 eq 200 6 \"x...\"\nend\nplay a\n",
            None,
            false,
            None,
            false,
        );
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let members = compiled.song.section_members("a");
        let pad = members.iter().find(|m| m.label.as_deref() == Some("pad")).unwrap().notes[0].effects.clone();
        assert_eq!(
            pad.chain,
            vec![
                Effect::Equalizer { shape: EqShape::Bell, hz: 300.0, db: -4.0 },
                Effect::Equalizer { shape: EqShape::Low, hz: 120.0, db: 3.0 },
                Effect::Compress(0.5),
                Effect::Equalizer { shape: EqShape::High, hz: 8000.0, db: -2.0 },
            ]
        );
        let snare = compiled.song.sections["a"].hit_lines.values().next().unwrap().effects.clone();
        assert_eq!(snare.chain, vec![Effect::Compress(0.4), Effect::Equalizer { shape: EqShape::Bell, hz: 200.0, db: 6.0 }]);
    }

    #[test]
    fn test_line_effects_run_in_the_order_written() {
        use crate::effects::Effect;
        let compile = |source: &str| {
            let compiled = crate::driver::compile_with(source, None, false, None, false);
            assert!(compiled.ok(), "{:?}", compiled.errors);
            compiled.song
        };
        let song = compile(
            "@salt 1\nreverb 0.3\nsection a\n  piano reverb 0.5 crush 0.3 drive 0.6 wD4 |\n  guitar drive 0.6 crush 0.3 delay 0.2 wD3 |\n  bass wD2 |\nend\nplay a\n",
        );
        let effects = |name: &str| {
            let members = song.section_members("a");
            members.iter().find(|m| m.label.as_deref() == Some(name)).unwrap().notes[0].effects.clone()
        };
        assert_eq!(effects("piano").chain, vec![Effect::Crush(0.3), Effect::Drive(0.6)]);
        assert_eq!(effects("piano").reverb, Some(0.5));
        assert_eq!(effects("guitar").chain, vec![Effect::Drive(0.6), Effect::Crush(0.3)]);
        assert_eq!((effects("guitar").reverb, effects("guitar").delay), (None, 0.2), "the song's reverb, and an echo");
        assert!(effects("bass").chain.is_empty() && effects("bass").reverb.is_none());
        // `snes` first plays on each note (as before); after another effect it joins the chain.
        let chip = compile("@salt 1\nsection a\n  piano snes 1 drive 0.5 wD4 |\n  organ drive 0.5 snes 1 wD4 |\nend\nplay a\n");
        let members = chip.section_members("a");
        let first = |name: &str| members.iter().find(|m| m.label.as_deref() == Some(name)).unwrap().notes[0].clone();
        let (piano, organ) = (first("piano"), first("organ"));
        assert_eq!((piano.snes, piano.effects.chain.clone()), (1.0, vec![Effect::Drive(0.5)]));
        assert_eq!((organ.snes, organ.effects.chain.clone()), (0.0, vec![Effect::Drive(0.5), Effect::Snes(1.0)]));
        // A drum line keeps its own settings; the next line does not inherit them.
        let drums = compile(
            "@salt 1\nsection a\n  snare volume 0.5 pan 0.3 crush 0.2 reverb 0 \"x...\"\n  kick \"x...\"\n  piano wD4 |\nend\nplay a\n",
        );
        let section = &drums.sections["a"];
        assert_eq!(section.hit_lines.len(), 1, "{:?}", section.hit_lines.keys());
        let snare = section.hit_lines.values().next().unwrap();
        assert_eq!((snare.volume, snare.pan, snare.effects.reverb), (0.5, Some(0.3), Some(0.0)));
        assert_eq!(snare.effects.chain, vec![Effect::Crush(0.2)]);
        let piano = &drums.section_members("a").iter().find(|m| m.label.as_deref() == Some("piano")).unwrap().notes[0];
        assert!(piano.effects.chain.is_empty() && piano.volume == 1.0 && piano.pan.is_none());
    }

    #[test]
    fn test_snes_for_the_song_reaches_drums_and_for_a_line_only_that_line() {
        let compile = |source: &str| {
            let compiled = crate::driver::compile_with(source, None, false, None, false);
            assert!(compiled.ok(), "{:?}", compiled.errors);
            compiled.song
        };
        let song = compile("@salt 1\nsnes 1\nsection a\n  piano wD4 |\n  kick \"x...\"\nend\nplay a\n");
        assert_eq!(song.snes, 1.0);
        assert!(song.section_members("a").iter().flat_map(|m| m.notes.iter()).all(|n| n.snes == 1.0));
        let line = compile("@salt 1\nsection a\n  piano snes 0.5 wD4 |\n  bass wD2 |\nend\nplay a\n");
        assert_eq!(line.snes, 0.0, "a line's setting leaves the drums alone");
        let amounts: Vec<f32> = line.section_members("a").iter().flat_map(|m| m.notes.iter()).map(|n| n.snes).collect();
        assert_eq!(amounts, vec![0.5, 0.0]);
        let refused = crate::driver::compile_with("@salt 1\nsnes 2\nsection a\n  piano wD4 |\nend\nplay a\n", None, false, None, false);
        assert!(!refused.ok());
    }

    #[test]
    fn test_transpose_is_refused_out_of_range() {
        let compiled =
            crate::driver::compile_with("@salt 1\ntranspose 60\nsection a\n  piano wD4 |\nend\nplay a\n", None, false, None, false);
        assert!(!compiled.ok());
    }

    #[test]
    fn test_vm_return_chunk() {
        let mut chunk = Chunk::new();
        chunk.add_return(123);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);
    }

    #[test]
    fn test_process_without_playback() {
        let mut chunk = Chunk::new();
        chunk.add_bpm(120.0, 1);
        chunk.add_time_signature("4/4", 2);
        chunk.add_section("test", 3);
        chunk.add_kick(1.0, 4);
        chunk.add_snare(3.0, 5);
        chunk.add_hihat(2.0, 6);
        chunk.add_end_section(7);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        // Verify the music engine was updated correctly
        let music_engine = vm.get_music_engine();
        assert_eq!(music_engine.bpm, 120.0);
        assert_eq!(music_engine.time_signature, (4.0, 4.0));
        assert!(music_engine.sections.contains_key("test"));

        let section = &music_engine.sections["test"];
        assert_eq!(section.instrument_events.get("kick").unwrap_or(&vec![]), &vec![(1.0, 4.0)]);
        assert_eq!(section.instrument_events.get("snare").unwrap_or(&vec![]), &vec![(3.0, 4.0)]);
        assert_eq!(section.instrument_events.get("hihat").unwrap_or(&vec![]), &vec![(2.0, 4.0)]);
    }

    #[test]
    fn test_op_bpm_processing() {
        let mut chunk = Chunk::new();
        chunk.add_bpm(140.0, 1); // BPM opcode with constant value

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);
        assert_eq!(vm.get_music_engine().bpm, 140.0);
    }

    #[test]
    fn test_op_time_signature_processing() {
        let mut chunk = Chunk::new();
        chunk.add_time_signature("3/4", 1);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);
        assert_eq!(vm.get_music_engine().time_signature, (3.0, 4.0));
    }

    #[test]
    fn test_op_section_processing() {
        let mut chunk = Chunk::new();
        chunk.add_section("intro", 1);
        chunk.add_end_section(2);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let music_engine = vm.get_music_engine();
        assert!(music_engine.sections.contains_key("intro"));
        assert_eq!(music_engine.current_section, None); // Should be None after end_section
    }

    #[test]
    fn test_op_kick_processing() {
        let mut chunk = Chunk::new();
        chunk.add_section("test", 1);
        chunk.add_kick(1.5, 2);
        chunk.add_end_section(3);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let section = &vm.get_music_engine().sections["test"];
        assert_eq!(section.instrument_events.get("kick").unwrap_or(&vec![]), &vec![(1.5, 4.0)]);
    }

    #[test]
    fn test_op_snare_processing() {
        let mut chunk = Chunk::new();
        chunk.add_section("test", 1);
        chunk.add_snare(2.0, 2);
        chunk.add_end_section(3);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let section = &vm.get_music_engine().sections["test"];
        assert_eq!(section.instrument_events.get("snare").unwrap_or(&vec![]), &vec![(2.0, 4.0)]);
    }

    #[test]
    fn test_op_hihat_processing() {
        let mut chunk = Chunk::new();
        chunk.add_section("test", 1);
        chunk.add_hihat(0.5, 2);
        chunk.add_end_section(3);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let section = &vm.get_music_engine().sections["test"];
        assert_eq!(section.instrument_events.get("hihat").unwrap_or(&vec![]), &vec![(0.5, 4.0)]);
    }

    #[test]
    fn test_op_loop_amount_processing() {
        let mut chunk = Chunk::new();
        chunk.add_loop_amount(3.0, 1);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);
        assert_eq!(vm.get_music_engine().loop_amount, 3);
    }

    #[test]
    fn test_op_loop_processing() {
        let mut chunk = Chunk::new();
        chunk.add_section("test", 1);
        chunk.add_loop(2.0, 2);
        chunk.add_end_section(3);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let section = &vm.get_music_engine().sections["test"];
        assert_eq!(section.loop_amount, 2);
    }

    #[test]
    fn test_op_section_time_signature_processing() {
        let mut chunk = Chunk::new();
        chunk.add_section("test", 1);
        chunk.add_section_time_signature("6/8", 2);
        chunk.add_end_section(3);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let section = &vm.get_music_engine().sections["test"];
        assert_eq!(section.time_signature, (6.0, 8.0));
    }

    #[test]
    fn test_op_section_bpm_processing() {
        let mut chunk = Chunk::new();
        chunk.add_section("test", 1);
        chunk.add_section_bpm(160.0, 2);
        chunk.add_end_section(3);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let section = &vm.get_music_engine().sections["test"];
        assert_eq!(section.bpm, 160.0);
    }

    #[test]
    fn test_op_play_section_processing() {
        let mut chunk = Chunk::new();
        chunk.add_section("intro", 1);
        chunk.add_end_section(2);
        chunk.add_play_section("intro", 3);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let music_engine = vm.get_music_engine();
        assert_eq!(music_engine.play_order, vec!["intro"]);
    }

    #[test]
    fn test_multiple_sections_with_different_instruments() {
        let mut chunk = Chunk::new();

        // First section
        chunk.add_section("verse", 1);
        chunk.add_kick(1.0, 2);
        chunk.add_kick(3.0, 3);
        chunk.add_snare(2.0, 4);
        chunk.add_snare(4.0, 5);
        chunk.add_end_section(6);

        // Second section
        chunk.add_section("chorus", 7);
        chunk.add_hihat(1.0, 8);
        chunk.add_hihat(2.0, 9);
        chunk.add_hihat(3.0, 10);
        chunk.add_hihat(4.0, 11);
        chunk.add_kick(1.0, 12);
        chunk.add_snare(3.0, 13);
        chunk.add_end_section(14);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let music_engine = vm.get_music_engine();
        assert!(music_engine.sections.contains_key("verse"));
        assert!(music_engine.sections.contains_key("chorus"));

        let verse = &music_engine.sections["verse"];
        assert_eq!(verse.instrument_events.get("kick").unwrap_or(&vec![]), &vec![(1.0, 4.0), (3.0, 4.0)]);
        assert_eq!(verse.instrument_events.get("snare").unwrap_or(&vec![]), &vec![(2.0, 4.0), (4.0, 4.0)]);
        assert_eq!(verse.instrument_events.get("hihat").unwrap_or(&vec![]), &vec![]);

        let chorus = &music_engine.sections["chorus"];
        assert_eq!(chorus.instrument_events.get("kick").unwrap_or(&vec![]), &vec![(1.0, 4.0)]);
        assert_eq!(chorus.instrument_events.get("snare").unwrap_or(&vec![]), &vec![(3.0, 4.0)]);
        assert_eq!(chorus.instrument_events.get("hihat").unwrap_or(&vec![]), &vec![(1.0, 4.0), (2.0, 4.0), (3.0, 4.0), (4.0, 4.0)]);
    }

    #[test]
    fn test_unknown_opcode_handling() {
        let mut chunk = Chunk::new();
        chunk.add_return(1);
        // Manually add an unknown opcode
        chunk.write(0xFF, 2); // Unknown opcode

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK); // Should still return OK
    }

    #[test]
    fn test_debug_section_processing() {
        let mut chunk = Chunk::new();
        chunk.add_section("test", 1);
        chunk.add_end_section(2);

        assert!(crate::chunk::disassemble_chunk(&chunk).contains("line   1"));

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let music_engine = vm.get_music_engine();
        assert!(music_engine.sections.contains_key("test"));
    }

    #[test]
    fn test_debug_failing_test() {
        let mut chunk = Chunk::new();
        chunk.add_bpm(120.0, 1);
        chunk.add_time_signature("4/4", 2);
        chunk.add_section("test", 3);
        chunk.add_kick(1.0, 4);
        chunk.add_snare(3.0, 5);
        chunk.add_hihat(2.0, 6);
        chunk.add_end_section(7);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let music_engine = vm.get_music_engine();
        assert!(music_engine.sections.contains_key("test"));
        let section = &music_engine.sections["test"];
        assert_eq!(section.instrument_events.get("kick").unwrap_or(&vec![]), &vec![(1.0, 4.0)]);
        assert_eq!(section.instrument_events.get("snare").unwrap_or(&vec![]), &vec![(3.0, 4.0)]);
        assert_eq!(section.instrument_events.get("hihat").unwrap_or(&vec![]), &vec![(2.0, 4.0)]);
    }

    #[test]
    fn test_sample_loading_and_management() {
        let mut vm = VM::new();

        let result = vm.define_sample("kick", "kick-1.wav");
        assert!(result.is_ok());

        let sample = vm.get_sample("kick");
        assert!(sample.is_some());

        let sample = vm.get_sample("nonexistent");
        assert!(sample.is_none());
    }

    #[test]
    fn test_ensure_instrument_has_sample() {
        let mut vm = VM::new();

        vm.ensure_instrument_has_sample("kick");
        assert!(vm.samples.contains_key("kick"));

        vm.ensure_instrument_has_sample("snare");
        assert!(vm.samples.contains_key("snare"));

        vm.ensure_instrument_has_sample("hihat");
        assert!(vm.samples.contains_key("hihat"));

        vm.ensure_instrument_has_sample("hi_hat");
        assert!(vm.samples.contains_key("hi_hat"));

        // An unknown instrument gets no sample (and does not panic).
        vm.ensure_instrument_has_sample("unknown");
        assert!(!vm.samples.contains_key("unknown"));
    }

    #[test]
    fn test_sample_opcode_processing() {
        let mut chunk = Chunk::new();
        chunk.add_define_sample("kick", "kick-1.wav", 1);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        // Should have loaded the sample
        assert!(vm.samples.contains_key("kick"));
    }

    #[test]
    fn test_get_sample_opcode_processing() {
        let mut chunk = Chunk::new();
        chunk.add_define_sample("kick", "kick-1.wav", 1);
        chunk.add_get_sample("kick", 2);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);
    }

    #[test]
    fn test_variable_operations() {
        let mut chunk = Chunk::new();
        chunk.add_constant(42.0, 1);
        chunk.add_define_global("x", 2);
        chunk.add_constant(10.0, 3);
        chunk.add_get_global("x", 4);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        // Check that variable was defined
        assert_eq!(vm.variables.get("x"), Some(&42.0));
    }

    #[test]
    fn test_print_operations() {
        let mut chunk = Chunk::new();
        chunk.add_string("hello world", 1);
        chunk.add_print(2);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);
    }

    #[test]
    fn test_empty_chunk_processing() {
        let chunk = Chunk::new();
        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);
    }

    #[test]
    fn test_stack_operations() {
        let mut vm = VM::new();

        vm.stack.push(Value::Number(1.0));
        vm.stack.push(Value::Number(2.0));
        vm.stack.push(Value::Number(3.0));

        assert_eq!(vm.stack.len(), 3);
        assert_eq!(vm.stack.pop().unwrap(), Value::Number(3.0));
        assert_eq!(vm.stack.pop().unwrap(), Value::Number(2.0));
        assert_eq!(vm.stack.pop().unwrap(), Value::Number(1.0));
        assert!(vm.stack.is_empty());
    }

    #[test]
    fn test_multiple_sample_definitions() {
        let mut vm = VM::new();

        // Define multiple samples
        vm.define_sample("kick", "kick-1.wav").unwrap();
        vm.define_sample("snare", "snare-1.wav").unwrap();
        vm.define_sample("hihat", "hihat-1.wav").unwrap();

        assert_eq!(vm.samples.len(), 3);
        assert!(vm.samples.contains_key("kick"));
        assert!(vm.samples.contains_key("snare"));
        assert!(vm.samples.contains_key("hihat"));
    }

    #[test]
    fn test_instrument_events_with_samples() {
        let mut chunk = Chunk::new();
        chunk.add_section("test", 1);
        chunk.add_kick(1.0, 2);
        chunk.add_snare(3.0, 3);
        chunk.add_hihat(2.0, 4);
        chunk.add_end_section(5);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        // Should have auto-loaded samples for instruments
        assert!(vm.samples.contains_key("kick"));
        assert!(vm.samples.contains_key("snare"));
        assert!(vm.samples.contains_key("hihat"));

        let music_engine = vm.get_music_engine();
        let section = &music_engine.sections["test"];
        assert_eq!(section.instrument_events.get("kick").unwrap_or(&vec![]), &vec![(1.0, 4.0)]);
        assert_eq!(section.instrument_events.get("snare").unwrap_or(&vec![]), &vec![(3.0, 4.0)]);
        assert_eq!(section.instrument_events.get("hihat").unwrap_or(&vec![]), &vec![(2.0, 4.0)]);
    }

    #[test]
    fn test_play_order_with_multiple_sections() {
        let mut chunk = Chunk::new();
        chunk.add_section("intro", 1);
        chunk.add_end_section(2);
        chunk.add_section("verse", 3);
        chunk.add_end_section(4);
        chunk.add_play_section("intro", 5);
        chunk.add_play_section("verse", 6);
        chunk.add_play_section("intro", 7);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let music_engine = vm.get_music_engine();
        assert_eq!(music_engine.play_order, vec!["intro", "verse", "intro"]);
    }

    #[test]
    fn test_section_with_custom_bpm_and_time_signature() {
        let mut chunk = Chunk::new();
        chunk.add_section("test", 1);
        chunk.add_section_bpm(160.0, 2);
        chunk.add_section_time_signature("6/8", 3);
        chunk.add_end_section(4);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let music_engine = vm.get_music_engine();
        let section = &music_engine.sections["test"];
        assert_eq!(section.bpm, 160.0);
        assert_eq!(section.time_signature, (6.0, 8.0));
    }

    #[test]
    fn test_loop_amount_processing() {
        let mut chunk = Chunk::new();
        chunk.add_section("test", 1);
        chunk.add_loop(5.0, 2);
        chunk.add_end_section(3);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let music_engine = vm.get_music_engine();
        let section = &music_engine.sections["test"];
        assert_eq!(section.loop_amount, 5);
    }

    #[test]
    fn test_vm_getters() {
        let vm = VM::new();

        let music_engine = vm.get_music_engine();
        assert_eq!(music_engine.bpm, 120.0);

        let variables = vm.get_variables();
        assert!(variables.is_empty());

        let samples = vm.get_samples();
        assert!(samples.is_empty());
    }

    #[test]
    fn test_vm_with_complex_music_structure() {
        let mut chunk = Chunk::new();

        // Global settings
        chunk.add_bpm(140.0, 1);
        chunk.add_time_signature("3/4", 2);

        // Sample definitions
        chunk.add_define_sample("kick", "kick-1.wav", 3);
        chunk.add_define_sample("snare", "snare-1.wav", 4);

        // First section
        chunk.add_section("intro", 5);
        chunk.add_section_bpm(120.0, 6);
        chunk.add_kick(1.0, 7);
        chunk.add_snare(2.0, 8);
        chunk.add_loop(2.0, 9);
        chunk.add_end_section(10);

        // Second section
        chunk.add_section("verse", 11);
        chunk.add_section_bpm(160.0, 12);
        chunk.add_kick(1.0, 13);
        chunk.add_kick(3.0, 14);
        chunk.add_snare(2.0, 15);
        chunk.add_end_section(16);

        // Play order
        chunk.add_play_section("intro", 17);
        chunk.add_play_section("verse", 18);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        let music_engine = vm.get_music_engine();

        // Check global settings
        assert_eq!(music_engine.bpm, 140.0);
        assert_eq!(music_engine.time_signature, (3.0, 4.0));

        // Check samples
        assert!(vm.samples.contains_key("kick"));
        assert!(vm.samples.contains_key("snare"));

        // Check sections
        assert_eq!(music_engine.sections.len(), 2);

        let intro = &music_engine.sections["intro"];
        assert_eq!(intro.bpm, 120.0);
        assert_eq!(intro.loop_amount, 2);
        // The song is in 3/4, so drum beats default to 3 steps per bar.
        assert_eq!(intro.instrument_events.get("kick").unwrap(), &vec![(1.0, 3.0)]);
        assert_eq!(intro.instrument_events.get("snare").unwrap(), &vec![(2.0, 3.0)]);

        let verse = &music_engine.sections["verse"];
        assert_eq!(verse.bpm, 160.0);
        assert_eq!(verse.loop_amount, 1);
        assert_eq!(verse.instrument_events.get("kick").unwrap(), &vec![(1.0, 3.0), (3.0, 3.0)]);
        assert_eq!(verse.instrument_events.get("snare").unwrap(), &vec![(2.0, 3.0)]);

        // Check play order
        assert_eq!(music_engine.play_order, vec!["intro", "verse"]);
    }

    #[test]
    fn test_sample_loading_error_handling() {
        let mut vm = VM::new();

        let result = vm.define_sample("nonexistent", "nonexistent.wav");
        assert!(result.is_err());

        // A failed load adds nothing.
        assert!(!vm.samples.contains_key("nonexistent"));
    }

    #[test]
    fn test_instrument_events_without_section() {
        let mut chunk = Chunk::new();
        // Add instrument events without being in a section
        chunk.add_kick(1.0, 1);
        chunk.add_snare(2.0, 2);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        // Drum hits outside a section are reported, not silently dropped
        assert_eq!(result, InterpretResult::RuntimeErr);

        // Should not panic, and no events should be added
        let music_engine = vm.get_music_engine();
        assert!(music_engine.sections.is_empty());
    }

    #[test]
    fn test_section_operations_outside_section() {
        let mut chunk = Chunk::new();
        // Add section-specific operations outside of a section
        chunk.add_section_bpm(160.0, 1);
        chunk.add_section_time_signature("6/8", 2);
        chunk.add_loop(3.0, 3);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        // Should not panic, but no effect since no current section
        let music_engine = vm.get_music_engine();
        assert!(music_engine.sections.is_empty());
    }

    #[test]
    fn test_play_nonexistent_section() {
        let mut chunk = Chunk::new();
        chunk.add_play_section("nonexistent", 1);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        // Playing an undefined section is reported as an error
        assert_eq!(result, InterpretResult::RuntimeErr);

        // Should not panic, but section won't be found
        let music_engine = vm.get_music_engine();
        assert!(music_engine.play_order.is_empty());
    }

    #[test]
    fn test_multiple_end_sections() {
        let mut chunk = Chunk::new();
        chunk.add_section("test", 1);
        chunk.add_end_section(2);
        chunk.add_end_section(3); // Second end_section

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        // Should handle gracefully
        let music_engine = vm.get_music_engine();
        assert!(music_engine.sections.contains_key("test"));
    }

    #[test]
    fn test_variable_redefinition() {
        let mut chunk = Chunk::new();
        chunk.add_constant(42.0, 1);
        chunk.add_define_global("x", 2);
        chunk.add_constant(100.0, 3);
        chunk.add_define_global("x", 4); // Redefine x

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        // Should use the last value
        assert_eq!(vm.variables.get("x"), Some(&100.0));
    }

    #[test]
    fn test_stack_underflow_protection() {
        let mut chunk = Chunk::new();
        chunk.add_addition(1); // Try to add with empty stack

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        // Should handle gracefully (though this might cause a runtime error in practice)
        assert_eq!(result, InterpretResult::OK);
    }

    #[test]
    fn test_large_numbers() {
        let mut chunk = Chunk::new();
        chunk.add_constant(1e6, 1); // Large number
        chunk.add_constant(1e-6, 2); // Small number

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        assert_eq!(vm.stack.pop().unwrap(), Value::Number(1e-6));
        assert_eq!(vm.stack.pop().unwrap(), Value::Number(1e6));
    }

    #[test]
    fn test_string_operations() {
        let mut chunk = Chunk::new();
        chunk.add_string("test string", 1);
        chunk.add_string("", 2); // Empty string

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        // Should handle strings correctly
        assert_eq!(vm.stack.len(), 2);
    }

    #[test]
    fn test_time_signature_edge_cases() {
        let mut chunk = Chunk::new();
        chunk.add_time_signature("1/1", 1);
        chunk.add_time_signature("16/16", 2);

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        // Should handle various time signatures
        let music_engine = vm.get_music_engine();
        assert_eq!(music_engine.time_signature, (16.0, 16.0)); // Last one wins
    }

    #[test]
    fn test_bpm_edge_cases() {
        let mut chunk = Chunk::new();
        chunk.add_bpm(1.0, 1); // Very slow
        chunk.add_bpm(300.0, 2); // Very fast

        let mut vm = VM::new();
        let result = vm.process(&chunk);
        assert_eq!(result, InterpretResult::OK);

        // Should handle extreme BPM values
        let music_engine = vm.get_music_engine();
        assert_eq!(music_engine.bpm, 300.0); // Last one wins
    }

    fn run_source(source: &str) -> VM {
        let tokens = crate::scanner::scan_tokens(source);
        let mut parser = crate::parser::Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();
        assert!(parser.errors().is_empty(), "{:?}", parser.errors());
        let mut vm = VM::new().with_echo(false);
        vm.process(&chunk);
        vm
    }

    #[test]
    fn test_global_bpm_literal_is_applied() {
        // Regression: `bpm 140` at top level used to set the BPM to 0.
        let vm = run_source("bpm 140");
        assert_eq!(vm.get_music_engine().bpm, 140.0);
    }

    #[test]
    fn test_bpm_from_variable() {
        let vm = run_source("var tempo = 96\nbpm tempo\nsection a\nvar slow = 60\nbpm slow\nkick @ 1\nend_section");
        assert_eq!(vm.get_music_engine().bpm, 96.0);
        assert_eq!(vm.get_music_engine().sections["a"].bpm, 60.0);
    }

    #[test]
    fn test_print_string_prints_once() {
        // Regression: printing a string also printed its length.
        let vm = run_source("print \"hello world\"\nvar x = 1\nvar y = 2\nprint x and y");
        assert_eq!(vm.output, vec!["hello world", "1 2"]);
    }

    #[test]
    fn test_undefined_variable_is_a_runtime_error() {
        let tokens = crate::scanner::scan_tokens("print nope");
        let mut parser = crate::parser::Parser::new(&tokens.token_list, "print nope");
        let chunk = parser.parse();
        let mut vm = VM::new().with_echo(false);
        assert_eq!(vm.process(&chunk), InterpretResult::RuntimeErr);
        assert!(vm.errors[0].message.contains("Undefined variable 'nope'"));
    }

    #[test]
    fn test_drums_after_synth_line_stay_in_section() {
        // Regression: after a synth line, drum hits went to a hard-coded "major_scale" section.
        let vm = run_source("section groove\nsynth q1, q3\nkick @ 1, 3\nend_section");
        let engine = vm.get_music_engine();
        assert_eq!(engine.sections["groove"].instrument_events["kick"], vec![(1.0, 4.0), (3.0, 4.0)]);
        assert!(!engine.sections.contains_key("major_scale"));
        assert_eq!(engine.sections["groove~1"].parent.as_deref(), Some("groove"));
    }

    #[test]
    fn test_division_change_applies_to_following_lines_only() {
        // Regression: drum events were emitted at end_section, so all got the last division.
        let vm = run_source("division 8\nsection a\nsnare @ 1\ndivision 16\nkick @ 2\nend_section");
        let section = &vm.get_music_engine().sections["a"];
        assert_eq!(section.instrument_events["snare"], vec![(1.0, 8.0)]);
        assert_eq!(section.instrument_events["kick"], vec![(2.0, 16.0)]);
    }

    #[test]
    fn test_melody_lines_continue_and_synth_lines_start_together() {
        let vm = run_source("section m\nq1 q2\nsynth h5\nq3\nend_section");
        let engine = vm.get_music_engine();
        let starts: Vec<f64> = engine.sections["m"].notes.iter().map(|n| n.start).collect();
        assert_eq!(starts, vec![0.0, 1.0, 2.0]);
        assert_eq!(engine.sections["m~1"].notes[0].start, 0.0);
    }

    #[test]
    fn test_scale_octave_and_chords() {
        let vm = run_source("scale AMinor\nsection m\noctave 3\nwave bell\nh1 & 3 & 5\nend_section");
        let notes = &vm.get_music_engine().sections["m"].notes;
        let freqs: Vec<i64> = notes.iter().map(|n| n.frequency.round() as i64).collect();
        assert_eq!(freqs, vec![220, 262, 330]); // A3, C4, E4
        assert!(notes.iter().all(|n| n.start == 0.0 && n.duration == 2.0 && n.wave == Wave::Bell));
    }

    #[test]
    fn test_section_voice_settings_reset_between_sections() {
        let vm = run_source("section a\noctave 2\nq1\nend_section\nsection b\nq1\nend_section");
        let engine = vm.get_music_engine();
        assert_eq!(engine.sections["a"].notes[0].frequency.round(), 65.0); // C2
        assert_eq!(engine.sections["b"].notes[0].frequency.round(), 262.0); // C4
    }

    #[test]
    fn test_then_continues_an_instrument_line() {
        let vm = run_source("section m\nbell octave 6 q1 q2\nkick @ 1\nthen h3\nend_section");
        let engine = vm.get_music_engine();
        let line = &engine.sections["m~1"];
        let starts: Vec<f64> = line.notes.iter().map(|n| n.start).collect();
        assert_eq!(starts, vec![0.0, 1.0, 2.0]);
        assert!(line.notes.iter().all(|n| n.wave == Wave::Bell));
        assert_eq!(line.notes[2].frequency.round(), 1319.0); // E6: octave 6 kept
        assert_eq!(engine.sections["m"].instrument_events["kick"], vec![(1.0, 4.0)]);
    }

    #[test]
    fn test_a_wrapped_line_carries_on_the_instrument_line_above() {
        // Indented past the instrument's name: the same line, bar 2 after bar 1.
        let vm = run_source("section m\n  bell octave 6 q1 q2 h3 |\n       q4 q5 h6 |\n         q1 h.2 |\n  kick \"x...\"\nend_section");
        let engine = vm.get_music_engine();
        let line = &engine.sections["m~1"];
        let starts: Vec<f64> = line.notes.iter().map(|n| n.start).collect();
        assert_eq!(starts, vec![0.0, 1.0, 2.0, 4.0, 5.0, 6.0, 8.0, 9.0]);
        assert!(line.notes.iter().all(|n| n.wave == Wave::Bell));
        assert!(!engine.sections.contains_key("m~2"), "no second part: {:?}", engine.sections.keys().collect::<Vec<_>>());

        // At the names' own column, or after another line, notes are a part of their own as before.
        for source in [
            "section m\n  bell octave 6 q1 q2 h3 |\n  q4 q5 h6 |\nend_section",
            "section m\n  bell octave 6 q1 q2 h3 |\n  kick \"x...\"\n       q4 q5 h6 |\nend_section",
        ] {
            let vm = run_source(source);
            let engine = vm.get_music_engine();
            assert_eq!(engine.sections["m~1"].notes.len(), 3, "{}", source);
        }
    }

    #[test]
    fn test_a_wrapped_line_may_start_with_any_note_item() {
        // A phrase, a dynamic, a slide, or tabs for the indent: still the line above, carried on.
        for wrapped in ["       hook |", "       mf q4 q5 h6 |", "       mf: q4 q5 h6 |", "\t\tq4 q5 h6 |"] {
            let source = format!("phrase hook = q4 q5 h6 |\nsection m\n    bell octave 6 q1 q2 h3 |\n{}\nend_section", wrapped);
            let compiled = crate::driver::compile(&source, None, false);
            assert!(compiled.ok(), "{:?}: {:?}", wrapped, compiled.errors);
            let line = &compiled.song.sections["m~1"];
            assert_eq!(line.notes.len(), 6, "{:?}", wrapped);
            assert_eq!(line.notes[3].start, 4.0, "{:?}", wrapped);
            assert!(!compiled.song.sections.contains_key("m~2"), "{:?}", wrapped);
        }
    }

    #[test]
    fn test_phrases_that_multiply_stop_with_an_error() {
        // Each level repeats the one below twenty times: 20^8 bars if nothing stopped it.
        let mut source = format!("phrase p0 = {}\n", "| ".repeat(20));
        for level in 1..8 {
            source.push_str(&format!("phrase p{} = {}\n", level, format!("p{} ", level - 1).repeat(20)));
        }
        source.push_str("section a\n  piano p7\nend_section\n");
        let started = std::time::Instant::now();
        let compiled = crate::driver::compile(&source, None, false);
        assert!(compiled.errors.iter().any(|e| e.contains("too many notes")), "{:?}", compiled.errors);
        assert!(started.elapsed() < crate::test_limit(10.0), "{:?}", started.elapsed());
    }

    #[test]
    fn test_a_phrase_named_like_a_setting_does_not_wrap() {
        let source = "phrase octave = q1 q2 q3 q4 |\nsection a\n  piano q1 q2 q3 q4 |\n    octave 5\nend_section\n";
        let compiled = crate::driver::compile(source, None, false);
        assert!(!compiled.errors.iter().any(|e| e.contains("Unexpected '5'")), "{:?}", compiled.errors);
    }

    // ---- sample libraries are optional ------------------------------------------

    #[test]
    fn test_missing_instrument_falls_back_with_a_warning() {
        let source = "instrument grand = \"/nowhere/Piano.sfz\" or piano\nsection a\ngrand q1\nend_section";
        let compiled = crate::driver::compile_with(source, None, false, None, true);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        assert!(compiled.warnings.iter().any(|w| w.contains("uses the built-in piano")), "{:?}", compiled.warnings);
        let note = &compiled.song.sections["a~1"].notes[0];
        assert_eq!(note.wave, Wave::Piano);
        assert!(note.sampler.is_none());
        assert_eq!(note.frequency.round(), 262.0, "C4: same default octave as the sampled version");
    }

    #[test]
    fn test_missing_instrument_without_fallback_is_an_error_with_help() {
        let source = "instrument grand = \"/nowhere/Piano.sfz\"\nsection a\ngrand q1\nend_section";
        let compiled = crate::driver::compile_with(source, None, false, None, true);
        assert_eq!(compiled.errors.len(), 1);
        assert!(compiled.errors[0].contains("or piano"), "{}", compiled.errors[0]);
    }

    #[test]
    fn test_samples_free_mode_uses_fallbacks_and_built_in_drums() {
        let source = "instrument strings_ = \"/nowhere/Strings.sfz\" or strings\ninstrument lute = \"/nowhere/Lute.sfz\"\ndrumkit \"/nowhere/Kit.sfz\"\nsection a\nstrings_ octave 3 q1\nlute q1\nkick @ 1\nend_section";
        let compiled = crate::driver::compile_with(source, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        assert!(compiled.warnings.is_empty(), "nothing is looked up, so nothing to warn about: {:?}", compiled.warnings);
        assert_eq!(compiled.song.sections["a~1"].notes[0].wave, Wave::Strings);
        assert_eq!(compiled.song.sections["a~2"].notes[0].wave, Wave::Piano, "no fallback given: piano");
    }

    #[test]
    fn test_missing_drum_kit_is_only_a_warning() {
        let source = "drumkit \"/nowhere/Kit.exs\"\nsection a\nkick @ 1\nend_section";
        let compiled = crate::driver::compile_with(source, None, false, None, true);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        assert!(compiled.warnings.iter().any(|w| w.contains("built-in drums")), "{:?}", compiled.warnings);
    }

    #[test]
    fn test_instrument_tune_reaches_the_notes() {
        let dir = std::env::temp_dir().join(format!("salt_tune_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let spec = hound::WavSpec { channels: 1, sample_rate: 22_050, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(dir.join("tone A4.wav"), spec).unwrap();
        for i in 0..22_050 {
            w.write_sample(((2.0 * std::f64::consts::PI * 440.0 * i as f64 / 22_050.0).sin() * 16000.0) as i16).unwrap();
        }
        w.finalize().unwrap();
        let source = format!("instrument t = \"{}\" or piano tune -12\nsection a\nt q1\nend_section", dir.display());
        let compiled = crate::driver::compile_with(&source, None, false, None, true);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let note = &compiled.song.sections["a~1"].notes[0];
        assert_eq!(note.sampler.as_ref().map(|s| s.1), Some(-12.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_slides_merge_into_one_note() {
        let vm = run_source("section a\nsine q1 ~ q5 ~ h8 q3\nend_section");
        let notes = &vm.get_music_engine().sections["a~1"].notes;
        assert_eq!(notes.len(), 2, "the slide chain is one note, then q3");
        assert_eq!(notes[0].duration, 4.0);
        assert_eq!(notes[0].glide.len(), 2);
        assert_eq!(notes[0].glide[0].0, 1.0);
        assert_eq!(notes[0].glide[1].0, 2.0);
        assert_eq!(notes[1].start, 4.0);
    }

    #[test]
    fn test_dynamics_and_hairpins_set_note_velocities() {
        let vm = run_source("section a\npiano p q1 q1 < q1 q1 f q1\nend_section");
        let engine = vm.get_music_engine();
        let line = engine.sections.values().find(|s| s.parent.is_some()).unwrap();
        let v: Vec<(f32, f32)> = line.notes.iter().map(|n| (n.velocity, n.velocity_end)).collect();
        assert_eq!(v[0], (49.0, 49.0));
        assert_eq!(v[1], (49.0, 49.0));
        // The crescendo runs over beats 2-4, from p (49) to f (96).
        assert!((v[2].0 - 49.0).abs() < 1e-3 && (v[2].1 - 72.5).abs() < 1e-3, "{:?}", v[2]);
        assert!((v[3].0 - 72.5).abs() < 1e-3 && (v[3].1 - 96.0).abs() < 1e-3, "{:?}", v[3]);
        assert_eq!(v[4], (96.0, 96.0));
    }

    #[test]
    fn test_swell_on_one_note_and_line_scoped_dynamics() {
        let vm = run_source("section a\nstrings pp < w1 & 3 & 5 ff\npiano q1\nend_section");
        let engine = vm.get_music_engine();
        let mut lines: Vec<_> = engine.sections.values().filter(|s| s.parent.is_some()).collect();
        lines.sort_by_key(|s| s.name.clone());
        assert!(lines[0].notes.iter().all(|n| n.velocity == 33.0 && n.velocity_end == 112.0));
        // The next line starts at mf again.
        assert_eq!(lines[1].notes[0].velocity, 80.0);
    }

    #[test]
    fn test_attack_and_release_settings_reach_notes() {
        let vm = run_source("section a\nstrings attack 0.5 release 1.2 w1\npiano q1\nend_section");
        let engine = vm.get_music_engine();
        let mut lines: Vec<_> = engine.sections.values().filter(|s| s.parent.is_some()).collect();
        lines.sort_by_key(|s| s.name.clone());
        assert_eq!((lines[0].notes[0].attack, lines[0].notes[0].release), (Some(0.5), Some(1.2)));
        assert_eq!((lines[1].notes[0].attack, lines[1].notes[0].release), (None, None));
    }

    #[test]
    fn test_room_labels_and_missing_rooms() {
        assert_eq!(room_label("2.5s_Soft Hall"), "Soft Hall");
        assert_eq!(room_label("03.9s Prince Hall One-OST"), "Prince Hall One");
        let vm = run_source("room \"No Such Room Anywhere\"\nsection a\n  piano w1 |\nend_section");
        assert!(vm.warnings.iter().any(|w| w.contains("No room 'No Such Room Anywhere'")), "{:?}", vm.warnings);
        assert!(vm.get_music_engine().room.is_none());
    }

    #[test]
    fn test_room_from_an_impulse_response_file() {
        let dir = std::env::temp_dir().join(format!("salt_room_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tiny hall.wav");
        let spec = hound::WavSpec { channels: 2, sample_rate: 8000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..4000 {
            let v = ((4000 - i) as f32 / 4000.0 * 8000.0 * if i % 7 < 3 { 1.0 } else { -1.0 }) as i16;
            w.write_sample(v).unwrap();
            w.write_sample(-v).unwrap();
        }
        w.finalize().unwrap();
        let source = format!("room \"{}\"\nsection a\n  piano w1 |\nend_section", path.display());
        let vm = run_source(&source);
        let room = vm.get_music_engine().room.clone().expect("the room loads");
        assert_eq!(room.name, "tiny hall");
        assert_eq!(room.left.len(), 4000);
        assert!(room.left[10] != room.right[10], "two channels kept apart");
        let song = vm.get_music_engine().render(8000, false);
        assert!(song.left.len() as f64 > 1.4 * 8000.0, "the room rings on after the note");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
