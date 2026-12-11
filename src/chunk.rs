//! Bytecode representation.
//!
//! Every operand is a 24-bit index (big-endian, three bytes) into either the
//! numeric `constants` table or the `strings` table. The original encoding
//! used one byte per operand and stored every character of every name as a
//! separate numeric constant, so any program with more than 256 constants
//! silently wrapped around and read garbage.

/// Bytes per operand (a 24-bit index: room for 16 million constants).
pub const OPERAND_BYTES: usize = 3;
const MAX_INDEX: usize = (1 << 24) - 1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OpCode {
    OpConstant = 0x00,
    OpReturn = 0x01,
    OpNegate = 0x10,
    OpAdd = 0x20,
    OpSubtract = 0x21,
    OpMultiply = 0x22,
    OpDivide = 0x23,
    // Print and variable opcodes
    OpPrint = 0x24,
    OpDefineGlobal = 0x25,
    OpGetGlobal = 0x26,
    OpString = 0x27,
    OpPrintMany = 0x28,
    // Music opcodes
    OpBpm = 0x30,
    OpKickAt = 0x31,
    OpBpmFromStack = 0x32,
    OpSectionBpmFromStack = 0x33,
    // Enhanced music opcodes
    OpSection = 0x40,
    OpEndSection = 0x41,
    OpPlaySection = 0x42,
    OpKick = 0x43,
    OpSnare = 0x44,
    OpHiHat = 0x45,
    OpLoopAmount = 0x46,
    OpBeat = 0x47,
    OpTimeSignature = 0x48,
    OpLoop = 0x49,
    OpSectionTimeSignature = 0x50,
    OpSectionBpm = 0x51,
    OpDivision = 0x52,
    OpSectionDivision = 0x53,
    OpHit = 0x54,
    // Sample opcodes
    OpDefineSample = 0x60,
    OpGetSample = 0x61,
    // Note opcodes
    OpNote = 0x70,
    OpScale = 0x71,
    OpChordNote = 0x72,
    OpOctave = 0x73,
    OpWave = 0x74,
    OpVolume = 0x75,
    OpReverb = 0x76,
    OpSwing = 0x77,
    OpInstrument = 0x78,
    OpDrumKit = 0x79,
    OpSidechain = 0x7a,
    /// A dynamic mark in a note line (velocity).
    OpDynamic = 0x7b,
    /// A hairpin starts: the notes until the next dynamic mark change gradually.
    OpHairpin = 0x7c,
    OpHumanize = 0x7d,
    /// Line settings: attack and release times in seconds.
    OpAttack = 0x7e,
    OpRelease = 0x7f,
    /// `layer N`: the intensity layer of the following parts.
    OpLayer = 0x80,
    /// `kick layer N "..."`: the layer of one drum line's hits (-1: back to the voice's).
    OpHitLayer = 0x81,
    /// `drive N`: run the line through an amp (distortion and speaker cabinet).
    OpDrive = 0x82,
    /// `pan N`: the line's place from left (-1) to right (1).
    OpPan = 0x83,
    /// `room "..."`: a recorded space (impulse response) for the reverb.
    OpRoom = 0x84,
    /// `transpose N`: move every note of the line (or section, or song) N semitones.
    OpTranspose = 0x85,
    /// `snes N`: the SNES sound chip's character on the following notes.
    OpSnes = 0x86,
    /// A drum line's pattern lasts N bars, silent ones included: the line repeats over them.
    OpPatternBars = 0x87,
    /// `crush N`: a bit crusher on the line (in the order written with its other effects).
    OpCrush = 0x88,
    /// `lowpass N` / `highpass N`: a filter at N Hz on the line.
    OpLowPass = 0x89,
    OpHighPass = 0x8a,
    /// `delay N`: how much of the line goes to the echo.
    OpDelay = 0x8b,
    /// A drum line with its own settings starts (1) or ends (0): `snare reverb 0.5 "..."`.
    OpHitLine = 0x8c,
    /// `patch name ... end_patch`: a synth sound, its name and lines in one string.
    OpPatch = 0x8d,
    /// `eq 300 -4`, `eq low 120 3`, `eq high 8000 -2`: an EQ band on the line (shape, Hz, dB).
    OpEq = 0x8e,
    /// `compress N`: a compressor on the line.
    OpCompress = 0x8f,
    /// `ramp pad lowpass 400 to 8000 bars 5-8`: a line's setting moving over bars of the
    /// section (the line's name, then setting, from, to, first bar and last bar; the bars
    /// are -1 for the whole section).
    OpRamp = 0x90,
    /// `param danger 0.3`: a value the game sets (its name, then its starting value).
    OpParam = 0x91,
    /// `ramp layer 2 volume 0 to 1 with danger`: the mix or a layer following a parameter
    /// (the parameter's name, then the target (-1 the mix, else a layer), setting, from and to).
    OpControl = 0x92,
    /// `master eq high 8000 2 compress 0.3 limit 3`: one step of the master bus (its kind,
    /// then three values: 0 `eq`, 1 `lowpass`, 2 `highpass`, 3 `compress`, 4 `limit`, 5 `loudness`).
    OpMaster = 0x93,
}

impl OpCode {
    /// Number of 16-bit operands that follow this opcode.
    pub fn operand_count(byte: u8) -> usize {
        match byte {
            0x01 | 0x10 | 0x20..=0x24 | 0x32 | 0x33 | 0x41 => 0,
            0x54 | 0x60 | 0x87 | 0x90..=0x92 => 2,
            0x78 => 4,
            _ => 1,
        }
    }
}

#[derive(Debug)]
pub struct Chunk {
    code: Vec<u8>,
    pub constants: Vec<f64>,
    pub strings: Vec<String>,
    lines: Vec<u64>,
    /// More than 16 million constants were written: the song is too large to run.
    pub too_large: bool,
    /// Where each string is in `strings`, so interning stays quick in long songs.
    string_index: std::collections::HashMap<String, usize>,
    /// Code ranges written by a phrase's notes, with the phrase's name, in order.
    phrase_uses: Vec<(usize, usize, String)>,
}

impl Chunk {
    pub fn new() -> Chunk {
        Chunk {
            code: Vec::new(),
            constants: Vec::new(),
            strings: Vec::new(),
            lines: Vec::new(),
            too_large: false,
            string_index: std::collections::HashMap::new(),
            phrase_uses: Vec::new(),
        }
    }

    // ---- low level -------------------------------------------------------

    pub fn count(&self) -> usize {
        self.code.len()
    }
    pub fn free(&mut self) {
        self.code.clear();
        self.lines.clear();
        self.phrase_uses.clear();
    }
    pub fn write(&mut self, byte: u8, line: u64) {
        // Past the limit the song is refused anyway: stop growing.
        if self.too_large {
            return;
        }
        self.code.push(byte);
        self.lines.push(line);
    }
    pub fn write_opcode(&mut self, op: OpCode, line: u64) {
        self.write(u8::from(op), line);
    }
    fn write_index(&mut self, index: usize, line: u64) {
        // Past the limit the program is wrong anyway: the parser reports it as an error.
        let index = if index > MAX_INDEX {
            self.too_large = true;
            0
        } else {
            index
        };
        self.write((index >> 16) as u8, line);
        self.write((index >> 8 & 0xff) as u8, line);
        self.write((index & 0xff) as u8, line);
    }
    fn push_constant(&mut self, value: f64) -> usize {
        if self.too_large {
            return 0;
        }
        self.constants.push(value);
        self.constants.len() - 1
    }
    fn intern(&mut self, s: &str) -> usize {
        if let Some(&i) = self.string_index.get(s) {
            return i;
        }
        if self.too_large {
            return 0;
        }
        self.strings.push(s.to_string());
        self.string_index.insert(s.to_string(), self.strings.len() - 1);
        self.strings.len() - 1
    }
    /// Emit `op` followed by a single numeric constant operand.
    fn op_with_number(&mut self, op: OpCode, value: f64, line: u64) -> usize {
        self.write_opcode(op, line);
        let index = self.push_constant(value);
        self.write_index(index, line);
        index
    }
    /// Emit `op` followed by a single string operand.
    fn op_with_string(&mut self, op: OpCode, s: &str, line: u64) -> usize {
        self.write_opcode(op, line);
        let index = self.intern(s);
        self.write_index(index, line);
        index
    }
    /// Emit `op` followed by an index to `values.len()` consecutive constants.
    fn op_with_numbers(&mut self, op: OpCode, values: &[f64], line: u64) -> usize {
        self.write_opcode(op, line);
        let first = self.constants.len();
        if !self.too_large {
            self.constants.extend_from_slice(values);
        }
        self.write_index(first, line);
        first
    }

    pub fn get_code_length(&self) -> usize {
        self.code.len()
    }
    pub fn get_byte_at(&self, offset: usize) -> u8 {
        self.code[offset]
    }
    /// Read the operand starting at `offset`.
    pub fn read_index(&self, offset: usize) -> usize {
        ((self.code[offset] as usize) << 16) | ((self.code[offset + 1] as usize) << 8) | self.code[offset + 2] as usize
    }
    /// The code written from `offset` on is the notes of phrase `name`, used on source
    /// line `line`: those bytes belong to that line, so the VM's messages point there.
    pub fn mark_phrase_use(&mut self, offset: usize, line: u64, name: &str) {
        if let Some(lines) = self.lines.get_mut(offset..) {
            lines.fill(line);
        }
        if offset < self.code.len() {
            self.phrase_uses.push((offset, self.code.len(), name.to_string()));
        }
    }
    /// The phrase whose notes the byte at `offset` came from, if any.
    pub fn phrase_at(&self, offset: usize) -> Option<&str> {
        let k = self.phrase_uses.partition_point(|(start, _, _)| *start <= offset);
        let (start, end, name) = self.phrase_uses.get(k.checked_sub(1)?)?;
        (*start <= offset && offset < *end).then_some(name.as_str())
    }
    pub fn get_line(&self, offset: usize) -> u64 {
        self.lines.get(offset).copied().unwrap_or(0)
    }
    pub fn get_code(&self) -> &Vec<u8> {
        &self.code
    }

    /// Walk the instruction stream and return `(offset, opcode)` pairs.
    pub fn instructions(&self) -> Vec<(usize, u8)> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.code.len() {
            let op = self.code[i];
            out.push((i, op));
            i += 1 + OPERAND_BYTES * OpCode::operand_count(op);
        }
        out
    }

    /// Names of all sections passed to `OpPlaySection`, in order.
    pub fn play_order(&self) -> Vec<String> {
        self.instructions()
            .into_iter()
            .filter(|(_, op)| *op == OpCode::OpPlaySection as u8)
            .map(|(offset, _)| self.strings[self.read_index(offset + 1)].clone())
            .collect()
    }

    // ---- emitters ----------------------------------------------------------

    pub fn add_constant(&mut self, value: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpConstant, value, line)
    }

    pub fn add_return(&mut self, line: u64) {
        self.write_opcode(OpCode::OpReturn, line);
    }

    pub fn add_addition(&mut self, line: u64) {
        self.write_opcode(OpCode::OpAdd, line);
    }

    pub fn add_print(&mut self, line: u64) {
        self.write_opcode(OpCode::OpPrint, line);
    }

    pub fn add_print_many(&mut self, count: usize, line: u64) -> usize {
        self.op_with_number(OpCode::OpPrintMany, count as f64, line)
    }

    /// Push a string value onto the VM stack.
    pub fn add_string(&mut self, string: &str, line: u64) -> usize {
        self.op_with_string(OpCode::OpString, string, line)
    }

    pub fn add_define_global(&mut self, name: &str, line: u64) -> usize {
        self.op_with_string(OpCode::OpDefineGlobal, name, line)
    }

    pub fn add_get_global(&mut self, name: &str, line: u64) -> usize {
        self.op_with_string(OpCode::OpGetGlobal, name, line)
    }

    pub fn add_bpm(&mut self, bpm: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpBpm, bpm, line)
    }

    /// Set the global BPM from the value on top of the stack.
    pub fn add_bpm_from_stack(&mut self, line: u64) {
        self.write_opcode(OpCode::OpBpmFromStack, line);
    }

    /// Set the current section's BPM from the value on top of the stack.
    pub fn add_section_bpm_from_stack(&mut self, line: u64) {
        self.write_opcode(OpCode::OpSectionBpmFromStack, line);
    }

    pub fn add_section(&mut self, name: &str, line: u64) -> usize {
        self.op_with_string(OpCode::OpSection, name, line)
    }

    pub fn add_end_section(&mut self, line: u64) {
        self.write_opcode(OpCode::OpEndSection, line);
    }

    pub fn add_play_section(&mut self, name: &str, line: u64) -> usize {
        self.op_with_string(OpCode::OpPlaySection, name, line)
    }

    pub fn add_loop_amount(&mut self, amount: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpLoopAmount, amount, line)
    }

    fn parse_time_signature(time_signature: &str) -> [f64; 2] {
        let mut parts = time_signature.split('/');
        let numerator = parts.next().and_then(|p| p.trim().parse().ok()).unwrap_or(4.0);
        let denominator = parts.next().and_then(|p| p.trim().parse().ok()).unwrap_or(4.0);
        [numerator, denominator]
    }

    pub fn add_beat(&mut self, time_signature: &str, line: u64) -> usize {
        let values = Self::parse_time_signature(time_signature);
        self.op_with_numbers(OpCode::OpBeat, &values, line)
    }

    pub fn add_time_signature(&mut self, time_signature: &str, line: u64) -> usize {
        let values = Self::parse_time_signature(time_signature);
        self.op_with_numbers(OpCode::OpTimeSignature, &values, line)
    }

    pub fn add_loop(&mut self, amount: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpLoop, amount, line)
    }

    pub fn add_kick(&mut self, beat: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpKick, beat, line)
    }

    pub fn add_snare(&mut self, beat: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpSnare, beat, line)
    }

    pub fn add_hihat(&mut self, beat: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpHiHat, beat, line)
    }

    /// A hit on any instrument (built-in drum or sample).
    pub fn add_hit(&mut self, instrument: &str, beat: f64, line: u64) -> usize {
        self.add_hit_full(instrument, beat, None, 1.0, line)
    }

    /// A hit with an explicit step division (steps per bar) and loudness.
    /// Operands: instrument name, then constants [beat, division or -1, gain].
    pub fn add_hit_full(&mut self, instrument: &str, beat: f64, division: Option<f64>, gain: f64, line: u64) -> usize {
        self.write_opcode(OpCode::OpHit, line);
        let name = self.intern(instrument);
        self.write_index(name, line);
        let first = self.constants.len();
        if !self.too_large {
            self.constants.extend_from_slice(&[beat, division.unwrap_or(-1.0), gain]);
        }
        self.write_index(first, line);
        first
    }

    /// How many bars a drum line's pattern lasts. Operands: instrument name, then the bars.
    pub fn add_pattern_bars(&mut self, instrument: &str, bars: usize, line: u64) -> usize {
        self.write_opcode(OpCode::OpPatternBars, line);
        let name = self.intern(instrument);
        self.write_index(name, line);
        let index = self.push_constant(bars as f64);
        self.write_index(index, line);
        index
    }

    pub fn add_section_time_signature(&mut self, time_signature: &str, line: u64) -> usize {
        let values = Self::parse_time_signature(time_signature);
        self.op_with_numbers(OpCode::OpSectionTimeSignature, &values, line)
    }

    pub fn add_section_bpm(&mut self, bpm: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpSectionBpm, bpm, line)
    }

    pub fn add_division(&mut self, division: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpDivision, division, line)
    }

    pub fn add_section_division(&mut self, division: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpSectionDivision, division, line)
    }

    pub fn add_define_sample(&mut self, name: &str, filename: &str, line: u64) -> usize {
        self.write_opcode(OpCode::OpDefineSample, line);
        let name_index = self.intern(name);
        self.write_index(name_index, line);
        let file_index = self.intern(filename);
        self.write_index(file_index, line);
        name_index
    }

    pub fn add_get_sample(&mut self, name: &str, line: u64) -> usize {
        self.op_with_string(OpCode::OpGetSample, name, line)
    }

    pub fn add_note(&mut self, note_type: u8, is_dotted: bool, is_rest: bool, scale_degree: Option<u8>, line: u64) -> usize {
        self.add_note_full(note_type, is_dotted, is_rest, scale_degree.map(|d| d as i32), 0, line)
    }

    /// A note; `accidental` is +1 (sharp) or -1 (flat) semitones.
    /// Constants: [type, dotted, rest, degree or -1, accidental].
    pub fn add_note_full(
        &mut self,
        note_type: u8,
        is_dotted: bool,
        is_rest: bool,
        scale_degree: Option<i32>,
        accidental: i8,
        line: u64,
    ) -> usize {
        self.add_note_glide(note_type, is_dotted, is_rest, scale_degree, accidental, false, line)
    }

    /// A note; with `glide`, the previous note slides into it instead of a new
    /// note starting. Constants: [type, dotted, rest, degree, accidental, glide].
    #[allow(clippy::too_many_arguments)]
    pub fn add_note_glide(
        &mut self,
        note_type: u8,
        is_dotted: bool,
        is_rest: bool,
        scale_degree: Option<i32>,
        accidental: i8,
        glide: bool,
        line: u64,
    ) -> usize {
        // Degrees may be below 0 once a phrase is moved down (0 is the step
        // below the root, -1 the one below that); rests use their own flag.
        let values = [
            note_type as f64,
            if is_dotted { 1.0 } else { 0.0 },
            if is_rest { 1.0 } else { 0.0 },
            scale_degree.map(|d| d as f64).unwrap_or(0.0),
            accidental as f64,
            if glide { 1.0 } else { 0.0 },
        ];
        self.op_with_numbers(OpCode::OpNote, &values, line)
    }

    /// A note with every detail. `mode` says what `value` is: 0 a scale degree (with
    /// `accidental`), 1 an absolute MIDI note, 2 semitones above C of the line's octave
    /// (a chord symbol's tones). `shift` moves an absolute note that many steps along
    /// the scale (a phrase used with `+N`). `origin` is the source token + 1 (0: none),
    /// so a tool can see which pitches each written note produced.
    #[allow(clippy::too_many_arguments)]
    pub fn add_note_ex(
        &mut self,
        note_type: u8,
        is_dotted: bool,
        is_rest: bool,
        value: i32,
        accidental: i8,
        glide: bool,
        mode: u8,
        shift: i32,
        origin: usize,
        line: u64,
    ) -> usize {
        let values = [
            note_type as f64,
            if is_dotted { 1.0 } else { 0.0 },
            if is_rest { 1.0 } else { 0.0 },
            value as f64,
            accidental as f64,
            if glide { 1.0 } else { 0.0 },
            mode as f64,
            shift as f64,
            origin as f64,
        ];
        self.op_with_numbers(OpCode::OpNote, &values, line)
    }

    /// A chord tone with every detail (see `add_note_ex`).
    pub fn add_chord_note_ex(&mut self, value: i32, accidental: i8, mode: u8, shift: i32, origin: usize, line: u64) -> usize {
        self.op_with_numbers(OpCode::OpChordNote, &[value as f64, accidental as f64, mode as f64, shift as f64, origin as f64], line)
    }

    /// An extra chord tone played together with the previous note.
    pub fn add_chord_note(&mut self, scale_degree: f64, line: u64) -> usize {
        self.add_chord_note_full(scale_degree, 0, line)
    }

    /// Constants: [degree, accidental].
    pub fn add_chord_note_full(&mut self, scale_degree: f64, accidental: i8, line: u64) -> usize {
        self.op_with_numbers(OpCode::OpChordNote, &[scale_degree, accidental as f64], line)
    }

    pub fn add_scale(&mut self, name: &str, line: u64) -> usize {
        self.op_with_string(OpCode::OpScale, name, line)
    }

    pub fn add_octave(&mut self, octave: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpOctave, octave, line)
    }

    pub fn add_wave(&mut self, wave: &str, line: u64) -> usize {
        self.op_with_string(OpCode::OpWave, wave, line)
    }

    pub fn add_volume(&mut self, volume: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpVolume, volume, line)
    }

    /// `instrument name = "path" [or builtin]`: a sampled instrument with an
    /// optional built-in fallback ("" for none).
    pub fn add_instrument(&mut self, name: &str, path: &str, fallback: &str, tune_cents: f64, line: u64) -> usize {
        self.write_opcode(OpCode::OpInstrument, line);
        let name_index = self.intern(name);
        self.write_index(name_index, line);
        let path_index = self.intern(path);
        self.write_index(path_index, line);
        let fallback_index = self.intern(fallback);
        self.write_index(fallback_index, line);
        let tune_index = self.push_constant(tune_cents);
        self.write_index(tune_index, line);
        name_index
    }

    /// `drumkit "path"`: replace the built-in drums with a sampled kit.
    /// A synth patch: its name, then each of its lines as "source line<TAB>text".
    pub fn add_patch(&mut self, name: &str, lines: &[(u64, String)], line: u64) -> usize {
        let mut text = name.to_string();
        for (n, l) in lines {
            text.push_str(&format!("\n{}\t{}", n, l));
        }
        self.op_with_string(OpCode::OpPatch, &text, line)
    }

    pub fn add_drumkit(&mut self, path: &str, line: u64) -> usize {
        self.op_with_string(OpCode::OpDrumKit, path, line)
    }

    pub fn add_swing(&mut self, swing: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpSwing, swing, line)
    }

    pub fn add_sidechain(&mut self, amount: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpSidechain, amount, line)
    }

    pub fn add_dynamic(&mut self, velocity: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpDynamic, velocity, line)
    }

    /// `<` (direction 1) or `>` (direction -1).
    pub fn add_hairpin(&mut self, direction: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpHairpin, direction, line)
    }

    pub fn add_attack(&mut self, seconds: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpAttack, seconds, line)
    }

    pub fn add_release(&mut self, seconds: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpRelease, seconds, line)
    }

    pub fn add_layer(&mut self, layer: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpLayer, layer, line)
    }

    pub fn add_hit_layer(&mut self, layer: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpHitLayer, layer, line)
    }

    pub fn add_room(&mut self, room: &str, line: u64) -> usize {
        self.op_with_string(OpCode::OpRoom, room, line)
    }

    pub fn add_transpose(&mut self, semitones: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpTranspose, semitones, line)
    }

    pub fn add_pan(&mut self, pan: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpPan, pan, line)
    }

    pub fn add_snes(&mut self, amount: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpSnes, amount, line)
    }

    pub fn add_drive(&mut self, amount: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpDrive, amount, line)
    }

    pub fn add_humanize(&mut self, amount: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpHumanize, amount, line)
    }

    pub fn add_reverb(&mut self, amount: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpReverb, amount, line)
    }

    pub fn add_crush(&mut self, amount: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpCrush, amount, line)
    }

    pub fn add_lowpass(&mut self, hz: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpLowPass, hz, line)
    }

    pub fn add_highpass(&mut self, hz: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpHighPass, hz, line)
    }

    pub fn add_eq(&mut self, shape: crate::effects::EqShape, hz: f64, db: f64, line: u64) -> usize {
        self.op_with_numbers(OpCode::OpEq, &[shape.code(), hz, db], line)
    }

    pub fn add_master(&mut self, code: [f64; 4], line: u64) -> usize {
        self.op_with_numbers(OpCode::OpMaster, &code, line)
    }

    pub fn add_compress(&mut self, amount: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpCompress, amount, line)
    }

    pub fn add_delay(&mut self, amount: f64, line: u64) -> usize {
        self.op_with_number(OpCode::OpDelay, amount, line)
    }

    pub fn add_ramp(&mut self, ramp: &crate::automation::RampSpec, line: u64) -> usize {
        self.write_opcode(OpCode::OpRamp, line);
        let name = self.intern(&ramp.track);
        self.write_index(name, line);
        let first = self.constants.len();
        let (from_bar, to_bar) = ramp.bars.unwrap_or((-1.0, -1.0));
        if !self.too_large {
            self.constants.extend_from_slice(&[ramp.setting.code(), ramp.from as f64, ramp.to as f64, from_bar, to_bar]);
        }
        self.write_index(first, line);
        first
    }

    pub fn add_param(&mut self, param: &crate::automation::Param, line: u64) -> usize {
        self.op_with_string_and_numbers(OpCode::OpParam, &param.name, &[param.default as f64], line)
    }

    pub fn add_control(&mut self, control: &crate::automation::Control, line: u64) -> usize {
        let target = match control.target {
            crate::automation::ControlTarget::Mix => -1.0,
            crate::automation::ControlTarget::Layer(layer) => layer as f64,
        };
        let values = [target, control.setting.code(), control.from as f64, control.to as f64];
        self.op_with_string_and_numbers(OpCode::OpControl, &control.param, &values, line)
    }

    /// Emit `op`, a string operand, then an index to `values.len()` consecutive constants.
    fn op_with_string_and_numbers(&mut self, op: OpCode, s: &str, values: &[f64], line: u64) -> usize {
        self.write_opcode(op, line);
        let name = self.intern(s);
        self.write_index(name, line);
        let first = self.constants.len();
        if !self.too_large {
            self.constants.extend_from_slice(values);
        }
        self.write_index(first, line);
        first
    }

    pub fn add_hit_line(&mut self, open: bool, line: u64) -> usize {
        self.op_with_number(OpCode::OpHitLine, if open { 1.0 } else { 0.0 }, line)
    }
}

impl Default for Chunk {
    fn default() -> Self {
        Self::new()
    }
}

/// A listing of a chunk's instructions, one per line, for debugging.
#[cfg(test)]
pub(crate) fn disassemble_chunk(chunk: &Chunk) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for (offset, op) in chunk.instructions() {
        let operands: Vec<usize> = (0..OpCode::operand_count(op)).map(|k| chunk.read_index(offset + 1 + OPERAND_BYTES * k)).collect();
        let _ = writeln!(out, "{:04} line {:>3}  op 0x{:02x} operands {:?}", offset, chunk.get_line(offset), op, operands);
    }
    out
}

impl From<OpCode> for u8 {
    fn from(opcode: OpCode) -> u8 {
        opcode as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_phrase_use_relabels_its_code() {
        let mut chunk = Chunk::new();
        chunk.add_constant(1.0, 1);
        let start = chunk.get_code_length();
        chunk.add_constant(2.0, 9);
        chunk.add_constant(3.0, 9);
        chunk.mark_phrase_use(start, 4, "riff");
        chunk.add_constant(4.0, 5);
        assert_eq!(chunk.get_line(0), 1);
        assert_eq!((chunk.get_line(start), chunk.get_line(start + 4)), (4, 4));
        assert_eq!(chunk.phrase_at(start + 4), Some("riff"));
        assert_eq!(chunk.phrase_at(0), None);
        assert_eq!(chunk.phrase_at(chunk.get_code_length() - 1), None);
    }

    #[test]
    fn test_a_chunk_too_large_stops_growing() {
        let mut chunk = Chunk::new();
        chunk.add_string("a", 1);
        chunk.too_large = true;
        let size = chunk.get_code_length();
        chunk.add_string("b", 1);
        chunk.add_constant(1.0, 1);
        assert_eq!(chunk.get_code_length(), size);
        assert_eq!(chunk.strings.len(), 1);
    }

    #[test]
    fn test_chunk_assignment() {
        let mut _chunk = Chunk::new();
        assert_eq!(_chunk.count(), 0);
        _chunk.write(0000, 123);
        assert_eq!(_chunk.count(), 1);
        _chunk.free();
        assert_eq!(_chunk.count(), 0);
        disassemble_chunk(&_chunk);
    }

    #[test]
    fn test_constant_and_return_writes_the_correct_line_info() {
        let mut _chunk = Chunk::new();
        _chunk.add_constant(128.0, 123);
        _chunk.add_return(123);
        assert_eq!(_chunk.lines, vec![123; 5]);
        disassemble_chunk(&_chunk);
    }

    #[test]
    fn test_constant_and_return_writes_the_correct_constant_info() {
        let mut _chunk = Chunk::new();
        _chunk.add_constant(128.0, 123);
        _chunk.add_constant(132.0, 128);
        assert_eq!(_chunk.constants, vec![128.0, 132.0]);
        disassemble_chunk(&_chunk);
    }

    #[test]
    fn test_add_constant() {
        let mut _chunk = Chunk::new();
        _chunk.add_constant(128.0, 123);
        _chunk.add_addition(123);
        _chunk.add_constant(132.0, 128);
        _chunk.add_return(123);
        assert_eq!(_chunk.code.len(), 10);
        disassemble_chunk(&_chunk);
    }

    #[test]
    fn test_more_than_256_constants_round_trip() {
        // Regression: operands used to be a single byte, so index 256 read index 0.
        // 70,000 is also past the 16-bit limit a long song could hit.
        let mut chunk = Chunk::new();
        for i in 0..70_000 {
            chunk.add_kick(i as f64, 1);
        }
        let last = chunk.instructions().last().unwrap().0;
        let index = chunk.read_index(last + 1);
        assert_eq!(chunk.constants[index], 69_999.0);
    }

    #[test]
    fn test_strings_are_interned() {
        let mut chunk = Chunk::new();
        chunk.add_section("intro", 1);
        chunk.add_play_section("intro", 2);
        chunk.add_play_section("intro", 3);
        assert_eq!(chunk.strings, vec!["intro".to_string()]);
        assert_eq!(chunk.play_order(), vec!["intro", "intro"]);
    }
}
