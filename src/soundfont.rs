//! SoundFont 2 (`.sf2`) instruments.
//!
//! A SoundFont holds many presets (sounds), each built from instruments, each
//! made of zones that map a sample to a range of keys and velocities, with
//! tuning, loop points, volume and envelope settings ("generators"). Salt picks
//! one preset per instrument: `file.sf2#Name` (part of a name, any case) or
//! `file.sf2#bank:program`; with no `#`, the first preset.
//!
//! Sample data stays in the file and is read when a note needs it.

use crate::sampler::{Shape, Zone, ZoneAudio};
use std::path::{Path, PathBuf};

/// A preset: (bank, program, name).
#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    pub bank: u16,
    pub program: u16,
    pub name: String,
}

struct SoundFont {
    /// Byte offset of the 16-bit sample data in the file.
    smpl: u64,
    smpl_frames: u64,
    presets: Vec<(Preset, usize)>,
    /// One past the last preset: bag index where the terminal record points.
    preset_end_bag: usize,
    pbag: Vec<usize>,
    pgen: Vec<(u16, [u8; 2])>,
    inst: Vec<(String, usize)>,
    ibag: Vec<usize>,
    igen: Vec<(u16, [u8; 2])>,
    samples: Vec<SampleHeader>,
}

#[derive(Debug, Clone)]
struct SampleHeader {
    start: u32,
    end: u32,
    loop_start: u32,
    loop_end: u32,
    rate: u32,
    original_pitch: u8,
    correction: i8,
    kind: u16,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn name_at(b: &[u8], o: usize) -> String {
    let raw = &b[o..o + 20];
    let end = raw.iter().position(|c| *c == 0).unwrap_or(20);
    raw[..end].iter().map(|c| *c as char).collect::<String>().trim().to_string()
}

/// Read the structure of a SoundFont. The sample data (most of the file) is only
/// located, not read: big SoundFonts list their presets quickly.
fn parse(path: &Path) -> Result<SoundFont, String> {
    use std::io::{Read, Seek, SeekFrom};
    let fail = |e: std::io::Error| format!("cannot read '{}': {}", path.display(), e);
    let mut file = crate::sampler::open_file(path, crate::sampler::MAX_MEDIA_BYTES)?;
    let length = file.metadata().map_err(fail)?.len();
    let mut header = [0u8; 12];
    file.read_exact(&mut header).map_err(|_| format!("'{}' is not a SoundFont 2 file", path.display()))?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"sfbk" {
        return Err(format!("'{}' is not a SoundFont 2 file", path.display()));
    }
    // Top-level LISTs: INFO, sdta (the samples) and pdta (presets, instruments, headers).
    let (mut smpl, mut pdta) = (None, None);
    let mut at = 12u64;
    while at + 12 <= length {
        let mut head = [0u8; 12];
        file.seek(SeekFrom::Start(at)).map_err(fail)?;
        file.read_exact(&mut head).map_err(fail)?;
        let size = u32_at(&head, 4) as u64;
        if &head[0..4] == b"LIST" && &head[8..12] == b"sdta" {
            let mut sub = at + 12;
            while sub + 8 <= (at + 8 + size).min(length) {
                let mut h = [0u8; 8];
                file.seek(SeekFrom::Start(sub)).map_err(fail)?;
                file.read_exact(&mut h).map_err(fail)?;
                let n = u32_at(&h, 4) as u64;
                if &h[0..4] == b"smpl" {
                    smpl = Some((sub + 8, n.min(length.saturating_sub(sub + 8))));
                }
                sub += 8 + n + (n & 1);
            }
        } else if &head[0..4] == b"LIST" && &head[8..12] == b"pdta" {
            let n = size.saturating_sub(4).min(length.saturating_sub(at + 12)).min(256 << 20);
            let mut body = vec![0u8; n as usize];
            file.read_exact(&mut body).map_err(fail)?;
            pdta = Some(body);
        }
        at += 8 + size + (size & 1);
    }
    let (smpl, smpl_size) = smpl.ok_or_else(|| format!("'{}' has no sample data (damaged SoundFont?)", path.display()))?;
    let b = pdta.ok_or_else(|| format!("'{}' has no preset data (damaged SoundFont?)", path.display()))?;
    let mut chunks: std::collections::HashMap<String, (usize, usize)> = std::collections::HashMap::new();
    let mut o = 0;
    while o + 8 <= b.len() {
        let size = u32_at(&b, o + 4) as usize;
        chunks.insert(String::from_utf8_lossy(&b[o..o + 4]).to_string(), (o + 8, size.min(b.len() - o - 8)));
        o += 8 + size + (size & 1);
    }
    let get = |id: &str| chunks.get(id).copied().ok_or_else(|| format!("'{}' has no {} chunk (damaged SoundFont?)", path.display(), id));
    let records = |id: &str, size: usize| -> Result<Vec<usize>, String> {
        let (o, len) = get(id)?;
        Ok((0..len / size).map(|i| o + i * size).collect())
    };
    let phdr = records("phdr", 38)?;
    if phdr.len() < 2 {
        return Err(format!("'{}' has no presets", path.display()));
    }
    let presets: Vec<(Preset, usize)> = phdr[..phdr.len() - 1]
        .iter()
        .map(|&o| (Preset { name: name_at(&b, o), program: u16_at(&b, o + 20), bank: u16_at(&b, o + 22) }, u16_at(&b, o + 24) as usize))
        .collect();
    let preset_end_bag = u16_at(&b, phdr[phdr.len() - 1] + 24) as usize;
    let gens = |id: &str| -> Result<Vec<(u16, [u8; 2])>, String> {
        Ok(records(id, 4)?.iter().map(|&o| (u16_at(&b, o), [b[o + 2], b[o + 3]])).collect())
    };
    let bags = |id: &str| -> Result<Vec<usize>, String> { Ok(records(id, 4)?.iter().map(|&o| u16_at(&b, o) as usize).collect()) };
    let inst = records("inst", 22)?.iter().map(|&o| (name_at(&b, o), u16_at(&b, o + 20) as usize)).collect();
    let samples = records("shdr", 46)?
        .iter()
        .map(|&o| SampleHeader {
            start: u32_at(&b, o + 20),
            end: u32_at(&b, o + 24),
            loop_start: u32_at(&b, o + 28),
            loop_end: u32_at(&b, o + 32),
            rate: u32_at(&b, o + 36),
            original_pitch: b[o + 40],
            correction: b[o + 41] as i8,
            kind: u16_at(&b, o + 44),
        })
        .collect();
    Ok(SoundFont {
        smpl,
        smpl_frames: smpl_size / 2,
        presets,
        preset_end_bag,
        pbag: bags("pbag")?,
        pgen: gens("pgen")?,
        inst,
        ibag: bags("ibag")?,
        igen: gens("igen")?,
        samples,
    })
}

/// The presets in a SoundFont, in file order.
pub fn presets(path: &Path) -> Result<Vec<Preset>, String> {
    Ok(parse(path)?.presets.into_iter().map(|(p, _)| p).collect())
}

/// Split `file.sf2#Preset` into the file and the preset part.
pub fn split(path: &Path) -> (PathBuf, Option<String>) {
    let text = path.to_string_lossy();
    let lower = text.to_ascii_lowercase();
    match lower.rfind(".sf2#").or_else(|| lower.rfind(".sf3#")) {
        Some(i) => (PathBuf::from(&text[..i + 4]), Some(text[i + 5..].to_string())),
        None => (path.to_path_buf(), None),
    }
}

fn choose(font: &SoundFont, wanted: Option<&str>, path: &Path) -> Result<usize, String> {
    let Some(wanted) = wanted.map(str::trim).filter(|w| !w.is_empty()) else { return Ok(0) };
    if let Some((bank, program)) = wanted.split_once(':') {
        if let (Ok(bank), Ok(program)) = (bank.trim().parse::<u16>(), program.trim().parse::<u16>()) {
            return font
                .presets
                .iter()
                .position(|(p, _)| p.bank == bank && p.program == program)
                .ok_or_else(|| format!("'{}' has no preset {}:{}", path.display(), bank, program));
        }
    }
    let w = wanted.to_ascii_lowercase();
    font.presets
        .iter()
        .position(|(p, _)| p.name.to_ascii_lowercase() == w)
        .or_else(|| font.presets.iter().position(|(p, _)| p.name.to_ascii_lowercase().contains(&w)))
        .ok_or_else(|| {
            let names: Vec<String> = font.presets.iter().take(40).map(|(p, _)| p.name.clone()).collect();
            format!("'{}' has no preset named '{}'. Presets: {}", path.display(), wanted, names.join(", "))
        })
}

/// Generator numbers used here (SoundFont 2.04, section 8.1.2).
mod generator {
    pub const START_OFFSET: u16 = 0;
    pub const END_OFFSET: u16 = 1;
    pub const LOOP_START_OFFSET: u16 = 2;
    pub const LOOP_END_OFFSET: u16 = 3;
    pub const START_COARSE: u16 = 4;
    pub const END_COARSE: u16 = 12;
    pub const ATTACK: u16 = 34;
    pub const HOLD: u16 = 35;
    pub const DECAY: u16 = 36;
    pub const SUSTAIN: u16 = 37;
    pub const RELEASE: u16 = 38;
    pub const INSTRUMENT: u16 = 41;
    pub const KEY_RANGE: u16 = 43;
    pub const VEL_RANGE: u16 = 44;
    pub const LOOP_START_COARSE: u16 = 45;
    pub const ATTENUATION: u16 = 48;
    pub const LOOP_END_COARSE: u16 = 50;
    pub const COARSE_TUNE: u16 = 51;
    pub const FINE_TUNE: u16 = 52;
    pub const SAMPLE: u16 = 53;
    pub const SAMPLE_MODES: u16 = 54;
    pub const SCALE_TUNING: u16 = 56;
    pub const ROOT_KEY: u16 = 58;
}

/// One zone's generators, with a zone's values overriding its global zone's.
#[derive(Default, Clone)]
struct Gens(std::collections::HashMap<u16, [u8; 2]>);

impl Gens {
    fn signed(&self, g: u16) -> Option<i32> {
        self.0.get(&g).map(|v| i16::from_le_bytes(*v) as i32)
    }
    fn range(&self, g: u16) -> Option<(u8, u8)> {
        self.0.get(&g).map(|v| (v[0], v[1]))
    }
    fn index(&self, g: u16) -> Option<usize> {
        self.0.get(&g).map(|v| u16::from_le_bytes(*v) as usize)
    }
}

/// The most zones one preset may have: real ones have tens to a few thousand (a large
/// General MIDI font's piano has a few hundred), while a damaged or hostile file of a
/// few hundred kilobytes can multiply its preset and instrument zones into millions.
const MAX_ZONES: usize = 16_384;
/// The most (preset zone, instrument zone) pairs looked at while loading one preset.
const MAX_ZONES_CONSIDERED: usize = 1 << 20;

/// Zones of bags `from..to`: the generators of each, with any global zone (the
/// first one, without the terminal generator) applied underneath.
fn zones_of(bags: &[usize], gens: &[(u16, [u8; 2])], from: usize, to: usize, terminal: u16) -> Vec<Gens> {
    let mut out = Vec::new();
    let mut global = Gens::default();
    for bag in from..to.min(bags.len().saturating_sub(1)) {
        let (g0, g1) = (bags[bag], bags[bag + 1].min(gens.len()));
        let mut zone = global.clone();
        let mut has_terminal = false;
        for (oper, amount) in &gens[g0.min(g1)..g1] {
            zone.0.insert(*oper, *amount);
            has_terminal |= *oper == terminal;
        }
        if has_terminal {
            out.push(zone);
        } else if bag == from {
            global = zone;
        }
    }
    out
}

fn intersect(a: (u8, u8), b: (u8, u8)) -> Option<(u8, u8)> {
    let (lo, hi) = (a.0.max(b.0), a.1.min(b.1));
    (lo <= hi).then_some((lo, hi))
}

/// The zones of one preset as salt zones. `velocities` picks the velocity layers
/// to keep (as for other instruments); `keys`, when given, only zones covering them.
pub fn load(path: &Path, velocities: &[u8], keys: Option<&[i32]>) -> Result<Vec<Zone>, String> {
    let (file, wanted) = split(path);
    let font = parse(&file)?;
    let index = choose(&font, wanted.as_deref(), &file)?;
    let first_bag = font.presets[index].1;
    let last_bag = font.presets.get(index + 1).map_or(font.preset_end_bag, |p| p.1);
    let mut zones = Vec::new();
    // Each instrument's zones, worked out once however many preset zones use it, and
    // whether it has a stereo pair's left half (then its right halves are left out).
    let mut instruments: std::collections::HashMap<usize, (Vec<Gens>, bool)> = std::collections::HashMap::new();
    // Preset zones times instrument zones: a small file can multiply out to millions.
    let mut considered = 0usize;
    let too_many = || {
        format!(
            "preset '{}' of '{}' has more zones than salt plays (at most {}); the file may be damaged",
            font.presets[index].0.name,
            file.display(),
            MAX_ZONES
        )
    };
    for preset_zone in zones_of(&font.pbag, &font.pgen, first_bag, last_bag, generator::INSTRUMENT) {
        let Some(inst) = preset_zone.index(generator::INSTRUMENT) else { continue };
        let Some((_, inst_first)) = font.inst.get(inst) else { continue };
        let inst_last = font.inst.get(inst + 1).map_or(font.ibag.len().saturating_sub(1), |i| i.1);
        let p_keys = preset_zone.range(generator::KEY_RANGE).unwrap_or((0, 127));
        let p_vels = preset_zone.range(generator::VEL_RANGE).unwrap_or((0, 127));
        // Preset-level tuning and attenuation add to the instrument's (tuning within the
        // SoundFont's ranges: ±120 semitones, ±99 cents).
        let p_cents = preset_zone.signed(generator::COARSE_TUNE).unwrap_or(0).clamp(-120, 120) * 100
            + preset_zone.signed(generator::FINE_TUNE).unwrap_or(0).clamp(-99, 99);
        let p_atten = preset_zone.signed(generator::ATTENUATION).unwrap_or(0);
        let (inst_zones, has_left) = instruments.entry(inst).or_insert_with(|| {
            let inst_zones = zones_of(&font.ibag, &font.igen, *inst_first, inst_last, generator::SAMPLE);
            let has_left =
                inst_zones.iter().any(|o| o.index(generator::SAMPLE).and_then(|i| font.samples.get(i)).is_some_and(|o| o.kind & 4 != 0));
            (inst_zones, has_left)
        });
        for z in inst_zones.iter() {
            considered += 1;
            if considered > MAX_ZONES_CONSIDERED {
                return Err(too_many());
            }
            let Some(sample_index) = z.index(generator::SAMPLE) else { continue };
            let Some(s) = font.samples.get(sample_index) else { continue };
            // ROM samples (bit 15) are not in the file; a stereo pair's right half
            // repeats the left (salt mixes in mono and places instruments itself).
            if s.kind & 0x8000 != 0 || (s.kind & 2 != 0 && *has_left) {
                continue;
            }
            let Some((lo, hi)) = intersect(p_keys, z.range(generator::KEY_RANGE).unwrap_or((0, 127))) else { continue };
            let Some((lovel, hivel)) = intersect(p_vels, z.range(generator::VEL_RANGE).unwrap_or((0, 127))) else { continue };
            if !velocities.iter().any(|v| (lovel..=hivel).contains(v)) {
                continue;
            }
            if let Some(keys) = keys {
                if !keys.iter().any(|k| (lo as i32..=hi as i32).contains(k)) {
                    continue;
                }
            }
            let offset = |fine: u16, coarse: u16| z.signed(fine).unwrap_or(0) as i64 + 32_768 * z.signed(coarse).unwrap_or(0) as i64;
            let modes = z.signed(generator::SAMPLE_MODES).unwrap_or(0);
            // SF3: the sample is an Ogg Vorbis stream (start and end are byte offsets in
            // the sample data) and its loop points count from the sample's own start.
            let compressed = s.kind & 0x10 != 0;
            let (data, looping) = if compressed {
                if s.end <= s.start.saturating_add(4) || s.end as u64 > font.smpl_frames * 2 {
                    continue;
                }
                let looping =
                    (modes & 1 == 1 && s.loop_end > s.loop_start.saturating_add(4)).then_some((s.loop_start as usize, s.loop_end as usize));
                (ZoneAudio::ogg(file.clone(), font.smpl + s.start as u64, (s.end - s.start) as u64), looping)
            } else {
                let start = (s.start as i64 + offset(generator::START_OFFSET, generator::START_COARSE)).max(0) as u64;
                let end =
                    ((s.end as i64 + offset(generator::END_OFFSET, generator::END_COARSE)).max(start as i64) as u64).min(font.smpl_frames);
                if end <= start + 1 {
                    continue;
                }
                let loop_start = (s.loop_start as i64 + offset(generator::LOOP_START_OFFSET, generator::LOOP_START_COARSE)).max(0) as u64;
                let loop_end = (s.loop_end as i64 + offset(generator::LOOP_END_OFFSET, generator::LOOP_END_COARSE)).max(0) as u64;
                let looping = (modes & 1 == 1 && loop_start >= start && loop_end > loop_start + 4 && loop_end <= end)
                    .then(|| ((loop_start - start) as usize, (loop_end - start) as usize));
                (ZoneAudio::raw16(file.clone(), font.smpl, start, end, s.rate.max(1)), looping)
            };
            let root = z.signed(generator::ROOT_KEY).filter(|r| (0..=127).contains(r)).unwrap_or(if s.original_pitch <= 127 {
                s.original_pitch as i32
            } else {
                60
            });
            let cents = z.signed(generator::COARSE_TUNE).unwrap_or(0).clamp(-120, 120) * 100
                + z.signed(generator::FINE_TUNE).unwrap_or(0).clamp(-99, 99)
                + s.correction as i32
                + p_cents;
            let attenuation = (z.signed(generator::ATTENUATION).unwrap_or(0) + p_atten).max(0);
            let release = z.signed(generator::RELEASE).map(|tc| 2f32.powf(tc as f32 / 1200.0).clamp(0.005, 10.0));
            // The volume envelope (times in timecents; preset values add to the instrument's).
            let timecents = |g: u16| z.signed(g).map(|v| v + preset_zone.signed(g).unwrap_or(0));
            let seconds = |g: u16| 2f32.powf(timecents(g).unwrap_or(-12_000) as f32 / 1200.0).clamp(0.0, 100.0);
            let shaped = [generator::ATTACK, generator::HOLD, generator::DECAY, generator::SUSTAIN].iter().any(|g| timecents(*g).is_some());
            let shape = shaped.then(|| Shape {
                attack: seconds(generator::ATTACK),
                hold: seconds(generator::HOLD),
                decay: seconds(generator::DECAY),
                // Sustain is an attenuation in centibels below full level.
                sustain: 10f32.powf(-(timecents(generator::SUSTAIN).unwrap_or(0).clamp(0, 1440) as f32) / 200.0),
            });
            let pitched = z.signed(generator::SCALE_TUNING) != Some(0);
            zones.push(Zone {
                root,
                lo: lo as i32,
                hi: hi as i32,
                // A zone tuned up by N cents plays N cents higher: like a sample N cents flat.
                fine_cents: -(cents as f64),
                gain: 10f32.powf(-(attenuation as f32) / 200.0),
                data,
                looping,
                pitched,
                lovel,
                hivel,
                release,
                shape,
            });
            if zones.len() > MAX_ZONES {
                return Err(too_many());
            }
        }
    }
    if zones.is_empty() {
        return Err(format!("preset '{}' of '{}' has no playable samples", font.presets[index].0.name, file.display()));
    }
    Ok(zones)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A tiny SoundFont: one preset, one instrument, one looped 440 Hz sample.
    pub fn tiny_soundfont(path: &Path) {
        let rate = 22_050u32;
        let frames = 4000u32;
        let mut smpl = Vec::new();
        for i in 0..frames + 46 {
            let v = if i < frames { ((2.0 * std::f64::consts::PI * 440.0 * i as f64 / rate as f64).sin() * 12_000.0) as i16 } else { 0 };
            smpl.extend_from_slice(&v.to_le_bytes());
        }
        soundfont_file(path, &smpl, [0, frames, 1000, 3000, rate], 1);
    }

    /// A SoundFont with one preset ("Test Lead", program 5) playing one looped
    /// sample: `smpl` is the sample data, `header` the sample's start, end, loop
    /// start, loop end and rate, `kind` its type (0x10 set: Ogg Vorbis, as in SF3).
    fn soundfont_file(path: &Path, smpl: &[u8], header: [u32; 5], kind: u16) {
        fn chunk(id: &[u8], body: &[u8]) -> Vec<u8> {
            let mut v = id.to_vec();
            v.extend_from_slice(&(body.len() as u32).to_le_bytes());
            v.extend_from_slice(body);
            if body.len() % 2 == 1 {
                v.push(0);
            }
            v
        }
        fn list(kind: &[u8], parts: &[Vec<u8>]) -> Vec<u8> {
            let mut body = kind.to_vec();
            for p in parts {
                body.extend_from_slice(p);
            }
            chunk(b"LIST", &body)
        }
        fn name(n: &str) -> Vec<u8> {
            let mut v = n.as_bytes().to_vec();
            v.resize(20, 0);
            v
        }
        let info = list(b"INFO", &[chunk(b"ifil", &[2, 0, 4, 0]), chunk(b"INAM", b"tiny\0\0")]);
        let sdta = list(b"sdta", &[chunk(b"smpl", smpl)]);
        let mut phdr = name("Test Lead");
        phdr.extend_from_slice(&[5, 0, 0, 0, 0, 0]); // program 5, bank 0, bag 0
        phdr.extend_from_slice(&[0; 12]);
        phdr.extend(name("EOP"));
        phdr.extend_from_slice(&[0, 0, 0, 0, 1, 0]);
        phdr.extend_from_slice(&[0; 12]);
        let pbag = [0u8, 0, 0, 0, 1, 0, 0, 0].to_vec();
        let pgen = [41u8, 0, 0, 0, 0, 0, 0, 0].to_vec(); // instrument 0, terminal
        let mut inst = name("Lead");
        inst.extend_from_slice(&[0, 0]);
        inst.extend(name("EOI"));
        inst.extend_from_slice(&[1, 0]);
        let ibag = [0u8, 0, 0, 0, 3, 0, 0, 0].to_vec();
        // keyRange 0-127, sampleModes 1 (loop), sampleID 0
        let igen = [43u8, 0, 0, 127, 54, 0, 1, 0, 53, 0, 0, 0, 0, 0, 0, 0].to_vec();
        let mut shdr = name("A440");
        for v in header {
            shdr.extend_from_slice(&v.to_le_bytes());
        }
        shdr.extend_from_slice(&[69, 0, 0, 0]);
        shdr.extend_from_slice(&kind.to_le_bytes());
        shdr.extend(name("EOS"));
        shdr.extend_from_slice(&[0; 26]);
        let pdta = list(
            b"pdta",
            &[
                chunk(b"phdr", &phdr),
                chunk(b"pbag", &pbag),
                chunk(b"pmod", &[0; 10]),
                chunk(b"pgen", &pgen),
                chunk(b"inst", &inst),
                chunk(b"ibag", &ibag),
                chunk(b"imod", &[0; 10]),
                chunk(b"igen", &igen),
                chunk(b"shdr", &shdr),
            ],
        );
        let mut body = b"sfbk".to_vec();
        body.extend(info);
        body.extend(sdta);
        body.extend(pdta);
        std::fs::write(path, chunk(b"RIFF", &body)).unwrap();
    }

    /// A SoundFont whose one preset has `preset_zones` zones, each playing the same
    /// instrument of `inst_zones` zones (all one silent sample of type `kind`): the
    /// shape of a damaged or hostile file that multiplies into millions of zones.
    fn many_zones_soundfont(path: &Path, preset_zones: u16, inst_zones: u16, kind: u16) {
        fn chunk(id: &[u8], body: &[u8]) -> Vec<u8> {
            let mut v = id.to_vec();
            v.extend_from_slice(&(body.len() as u32).to_le_bytes());
            v.extend_from_slice(body);
            v
        }
        fn name(n: &str) -> Vec<u8> {
            let mut v = n.as_bytes().to_vec();
            v.resize(20, 0);
            v
        }
        let words = |w: &[u16]| w.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        let mut phdr = name("Many");
        phdr.extend(words(&[0, 0, 0]));
        phdr.extend_from_slice(&[0; 12]);
        phdr.extend(name("EOP"));
        phdr.extend(words(&[0, 0, preset_zones]));
        phdr.extend_from_slice(&[0; 12]);
        let pbag: Vec<u8> = (0..=preset_zones).flat_map(|i| words(&[i, 0])).collect();
        let mut pgen: Vec<u8> = (0..preset_zones).flat_map(|_| words(&[41, 0])).collect();
        pgen.extend_from_slice(&[0; 4]);
        let mut inst = name("Lead");
        inst.extend(words(&[0]));
        inst.extend(name("EOI"));
        inst.extend(words(&[inst_zones]));
        let ibag: Vec<u8> = (0..=inst_zones).flat_map(|i| words(&[i, 0])).collect();
        let mut igen: Vec<u8> = (0..inst_zones).flat_map(|_| words(&[53, 0])).collect();
        igen.extend_from_slice(&[0; 4]);
        let mut shdr = name("S");
        for v in [0u32, 900, 0, 0, 22_050] {
            shdr.extend_from_slice(&v.to_le_bytes());
        }
        shdr.extend_from_slice(&[60, 0]);
        shdr.extend(words(&[0, kind]));
        shdr.extend(name("EOS"));
        shdr.extend_from_slice(&[0; 26]);
        let mut pdta = b"pdta".to_vec();
        for (id, body) in [
            (b"phdr", phdr),
            (b"pbag", pbag),
            (b"pmod", vec![0; 10]),
            (b"pgen", pgen),
            (b"inst", inst),
            (b"ibag", ibag),
            (b"imod", vec![0; 10]),
            (b"igen", igen),
            (b"shdr", shdr),
        ] {
            pdta.extend(chunk(id, &body));
        }
        let mut sdta = b"sdta".to_vec();
        sdta.extend(chunk(b"smpl", &[0; 2000]));
        let mut body = b"sfbk".to_vec();
        body.extend(chunk(b"LIST", &sdta));
        body.extend(chunk(b"LIST", &pdta));
        std::fs::write(path, chunk(b"RIFF", &body)).unwrap();
    }

    #[test]
    fn test_zones_that_multiply_out_are_refused() {
        let dir = std::env::temp_dir().join(format!("salt_sf2_many_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("many.sf2");
        // 4 preset zones of 4000 instrument zones: 16,000 zones, as a large real font may have.
        many_zones_soundfont(&path, 4, 4000, 1);
        assert_eq!(load(&path, &[80], None).unwrap().len(), 16_000);
        // 200 x 100 multiplies past the limit: an error, not 20,000 zones.
        many_zones_soundfont(&path, 200, 100, 1);
        let error = load(&path, &[80], None).unwrap_err();
        assert!(error.contains("more zones than salt plays"), "{}", error);
        // Zones outside the keys asked for are not kept, but are still counted.
        many_zones_soundfont(&path, 2000, 1000, 1);
        let start = std::time::Instant::now();
        assert!(load(&path, &[80], Some(&[200])).is_err());
        // Right halves of stereo pairs (with no left half, so they play) in one big
        // instrument: whether it has a left half is worked out once, not per zone.
        many_zones_soundfont(&path, 1, 16_000, 2);
        assert_eq!(load(&path, &[80], None).unwrap().len(), 16_000);
        assert!(start.elapsed() < crate::test_limit(20.0), "{:?}", start.elapsed());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_soundfont_presets_and_zones() {
        let dir = std::env::temp_dir().join(format!("salt_sf2_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tiny.sf2");
        tiny_soundfont(&path);
        assert_eq!(presets(&path).unwrap(), vec![Preset { bank: 0, program: 5, name: "Test Lead".to_string() }]);
        for chosen in ["tiny.sf2#lead", "tiny.sf2#0:5", "tiny.sf2"] {
            let zones = load(&dir.join(chosen), &[80], None).unwrap();
            assert_eq!(zones.len(), 1);
            assert_eq!((zones[0].root, zones[0].lo, zones[0].hi), (69, 0, 127));
            assert_eq!(zones[0].looping, Some((1000, 3000)));
            let (audio, rate) = zones[0].data.all();
            assert_eq!((audio.len(), rate), (4000, 22_050));
        }
        let missing = load(&dir.join("tiny.sf2#piano"), &[80], None).unwrap_err();
        assert!(missing.contains("no preset named 'piano'") && missing.contains("Test Lead"), "{}", missing);
        assert!(load(&dir.join("tiny.sf2#3:3"), &[80], None).unwrap_err().contains("no preset 3:3"));
        // As a hit, a looped recording plays on through its loop and fades (not cut
        // off after its 4000 recorded frames).
        let zones = load(&dir.join("tiny.sf2"), &[80], None).unwrap();
        let (hit, rate) = zones[0].hit(4.0);
        assert!(hit.len() > 22_050, "{} frames", hit.len());
        let rms = |a: &[f32]| (a.iter().map(|x| x * x).sum::<f32>() / a.len() as f32).sqrt();
        assert!(rms(&hit[(1.2 * rate as f64) as usize..]) < 0.3 * rms(&hit[..rate as usize]));
        // As an instrument (pitched, in tune at A4) and as a drum kit.
        let sampler = crate::sampler::Sampler::load(&dir.join("tiny.sf2#Test Lead")).unwrap();
        assert!(sampler.zones[0].pitched && sampler.zones[0].fine_cents == 0.0);
        let kit = crate::sampler::load_kit(&dir.join("tiny.sf2#0:5"), &[36, 38]).unwrap();
        assert!(kit.contains_key(&36) && kit.contains_key(&38));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A valid Ogg Vorbis stream of `frames` frames of silence, written bit by bit
    /// (only short blocks, every floor unused), so the SF3 path can be tested
    /// without an encoder or a sample file.
    pub fn silent_ogg_vorbis(channels: u8, rate: u32, frames: u64) -> Vec<u8> {
        #[derive(Default)]
        struct Bits(Vec<u8>, usize);
        impl Bits {
            fn put(&mut self, value: u64, count: usize) {
                for i in 0..count {
                    if self.1.is_multiple_of(8) {
                        self.0.push(0);
                    }
                    if (value >> i) & 1 == 1 {
                        *self.0.last_mut().unwrap() |= 1 << (self.1 % 8);
                    }
                    self.1 += 1;
                }
            }
            fn header(kind: u8) -> Bits {
                let mut b = Bits::default();
                for byte in [kind].iter().chain(b"vorbis") {
                    b.put(*byte as u64, 8);
                }
                b
            }
        }
        // Version, channels, rate, three bitrates, block sizes 256 and 256, framing.
        let mut ident = Bits::header(1);
        for (value, bits) in [(0, 32), (channels as u64, 8), (rate as u64, 32), (0, 32), (0, 32), (0, 32), (8, 4), (8, 4), (1, 8)] {
            ident.put(value, bits);
        }
        // No vendor, no comments, framing.
        let mut comment = Bits::header(3);
        for (value, bits) in [(0, 32), (0, 32), (1, 8)] {
            comment.put(value, bits);
        }
        let mut setup = Bits::header(5);
        #[rustfmt::skip]
        let fields: [(u64, usize); 37] = [
            // One codebook: 1 dimension, 2 entries of length 1, no lookup.
            (0, 8), (0x564342, 24), (1, 16), (2, 24), (0, 1), (0, 1), (0, 5), (0, 5), (0, 4),
            // One time-domain placeholder.
            (0, 6), (0, 16),
            // One floor: type 1, no partitions, multiplier 1, range bits 4.
            (0, 6), (1, 16), (0, 5), (0, 2), (4, 4),
            // One residue: type 0, empty, one classification with no books.
            (0, 6), (0, 16), (0, 24), (0, 24), (0, 24), (0, 6), (0, 8), (0, 3), (0, 1),
            // One mapping: one submap (floor 0, residue 0), no coupling.
            (0, 6), (0, 16), (0, 1), (0, 1), (0, 2), (0, 24),
            // One mode: short blocks, mapping 0. Then the framing bit.
            (0, 6), (0, 1), (0, 16), (0, 16), (0, 8), (1, 1),
        ];
        for (value, bits) in fields {
            setup.put(value, bits);
        }
        fn crc(data: &[u8]) -> u32 {
            let mut c = 0u32;
            for &b in data {
                c ^= (b as u32) << 24;
                for _ in 0..8 {
                    c = if c & 0x8000_0000 != 0 { (c << 1) ^ 0x04c1_1db7 } else { c << 1 };
                }
            }
            c
        }
        let page = |packets: &[Vec<u8>], granule: u64, sequence: u32, flags: u8| {
            let mut v = b"OggS".to_vec();
            v.push(0);
            v.push(flags);
            v.extend_from_slice(&granule.to_le_bytes());
            v.extend_from_slice(&7u32.to_le_bytes());
            v.extend_from_slice(&sequence.to_le_bytes());
            v.extend_from_slice(&[0; 4]);
            v.push(packets.len() as u8);
            v.extend(packets.iter().map(|p| p.len() as u8));
            for p in packets {
                v.extend_from_slice(p);
            }
            let sum = crc(&v);
            v[22..26].copy_from_slice(&sum.to_le_bytes());
            v
        };
        let mut out = page(&[ident.0], 0, 0, 0x02);
        out.extend(page(&[comment.0, setup.0], 0, 1, 0));
        // Each audio packet after the first adds half a block (128 frames); the
        // last page's granule position cuts the end to `frames`.
        let mut audio = Bits::default();
        audio.put(0, 1 + channels as usize);
        let packets = vec![audio.0; frames.div_ceil(128) as usize + 1];
        let pages: Vec<&[Vec<u8>]> = packets.chunks(16).collect();
        let mut decoded = 0u64;
        for (i, chunk) in pages.iter().enumerate() {
            decoded += 128 * chunk.len() as u64 - if i == 0 { 128 } else { 0 };
            let last = i + 1 == pages.len();
            out.extend(page(chunk, if last { frames } else { decoded }, i as u32 + 2, if last { 0x04 } else { 0 }));
        }
        out
    }

    #[test]
    fn test_ogg_vorbis_decodes_in_memory() {
        let stream = silent_ogg_vorbis(1, 22_050, 4000);
        let (audio, rate, ended) = crate::sampler::decode_ogg_vorbis(&stream, 10.0).unwrap();
        assert_eq!((audio.len(), rate, ended), (4000, 22_050, true));
        assert!(audio.iter().all(|s| *s == 0.0));
        // Stereo is mixed to mono.
        let (audio, rate, _) = crate::sampler::decode_ogg_vorbis(&silent_ogg_vorbis(2, 44_100, 1000), 10.0).unwrap();
        assert_eq!((audio.len(), rate), (1000, 44_100));
        // Decoding stops once enough is decoded.
        let (audio, _, ended) = crate::sampler::decode_ogg_vorbis(&stream, 0.05).unwrap();
        assert!(!ended && audio.len() >= 1103 && audio.len() < 4000, "{} frames", audio.len());
        // Damaged or foreign data is an error, not a panic.
        assert!(crate::sampler::decode_ogg_vorbis(b"RIFF....WAVE", 1.0).is_err());
        assert!(crate::sampler::decode_ogg_vorbis(&stream[..40], 1.0).is_err());
        assert!(crate::sampler::decode_ogg_vorbis(&[], 1.0).is_err());
    }

    #[test]
    fn test_sf3_samples_decode_on_every_platform() {
        let dir = std::env::temp_dir().join(format!("salt_sf3_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tiny.sf3");
        // The stream need not start the sample data.
        let mut smpl = vec![0u8; 6];
        let stream = silent_ogg_vorbis(1, 22_050, 4000);
        smpl.extend_from_slice(&stream);
        // SF3: start and end are byte offsets, the loop counts from the sample's start.
        soundfont_file(&path, &smpl, [6, 6 + stream.len() as u32, 1000, 3000, 22_050], 0x11);
        let zones = load(&dir.join("tiny.sf3#Test Lead"), &[80], None).unwrap();
        assert_eq!(zones.len(), 1);
        assert_eq!(zones[0].looping, Some((1000, 3000)));
        let (audio, rate) = zones[0].data.all();
        assert_eq!((audio.len(), rate), (4000, 22_050));
        let sampler = crate::sampler::Sampler::load(&dir.join("tiny.sf3#Test Lead")).unwrap();
        assert!(sampler.zones[0].pitched);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// MuseScore_General.sf3, in the samples folder's `shippable` folder (skipped
    /// when it is not there): its Ogg Vorbis samples decode, at their full
    /// length, past their loop ends.
    #[test]
    fn test_musescore_general_sf3_decodes_when_installed() {
        let font = crate::setup::samples_root().join("shippable/MuseScore_General/MuseScore_General.sf3");
        if !font.is_file() {
            return;
        }
        for preset in ["Flute", "Choir Aahs", "Brush"] {
            let zones = load(Path::new(&format!("{}#{}", font.display(), preset)), &[100], None).unwrap();
            assert!(!zones.is_empty(), "{}", preset);
            for zone in zones.iter().take(4) {
                let (audio, rate) = zone.data.all();
                assert!(rate >= 8000 && audio.len() > rate as usize / 20, "{}: {} frames at {} Hz", preset, audio.len(), rate);
                let rms = (audio.iter().map(|s| (*s as f64 / 32768.0).powi(2)).sum::<f64>() / audio.len() as f64).sqrt();
                assert!(rms > 0.005, "{}: rms {}", preset, rms);
                if let Some((start, end)) = zone.looping {
                    assert!(start < end && end <= audio.len(), "{}: loop {}..{} in {} frames", preset, start, end, audio.len());
                }
            }
        }
    }

    #[test]
    fn test_shape_fades_in_decibels() {
        // A piano-like fade: 100 dB over 6 s to silence, after a 0.01 s attack.
        let shape = Shape { attack: 0.01, hold: 0.0, decay: 6.0, sustain: 0.0 };
        assert_eq!(shape.level(0.005), 1.0);
        let db = |t: f64| 20.0 * (shape.level(t) as f64).log10();
        assert!((db(0.01 + 0.6) + 10.0).abs() < 0.01, "{}", db(0.61));
        assert!((db(0.01 + 3.0) + 50.0).abs() < 0.01);
        // A sustain level stops the fall.
        let organ = Shape { sustain: 0.5, ..shape };
        assert_eq!(organ.level(100.0), 0.5);
    }
}
