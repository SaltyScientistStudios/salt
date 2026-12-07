//! Instruments made for other samplers and DAWs, read by salt on every platform:
//!
//! - **Decent Sampler** presets (`.dspreset`): XML that maps WAV, AIFF or FLAC files
//!   to keys and velocities. Pianobook's free libraries and many others use it.
//! - **Ableton Live** Sampler and Simpler presets (`.adv`) and racks (`.adg`):
//!   gzipped XML whose sample parts point at the pack's audio files.
//!
//! Each becomes a list of [`Region`]s (a sample with its keys, velocities, root,
//! loop and level), which the sampler loads like an SFZ instrument. Libraries made
//! for Kontakt, HALion or Spitfire LABS keep their samples in locked formats that
//! nothing outside those players can open.

use crate::sampler::parse_note_name;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One sample of an instrument and where it plays.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    pub sample: PathBuf,
    /// The key the recording sounds at, and the keys and velocities it covers.
    pub root: i32,
    pub lo: i32,
    pub hi: i32,
    pub lovel: u8,
    pub hivel: u8,
    /// Frames of the file it plays (`end` exclusive; None: to the end).
    pub start: u64,
    pub end: Option<u64>,
    /// A sustain loop, in frames of the file.
    pub looping: Option<(u64, u64)>,
    /// Cents the recording is sharp (played that much lower).
    pub cents: f64,
    /// Linear gain.
    pub gain: f32,
    /// Seconds the note takes to fade after release (None: the default).
    pub release: Option<f32>,
}

// ---- Decent Sampler ----------------------------------------------------------------

/// The regions of a Decent Sampler preset (`.dspreset`). Settings on `<groups>` and
/// `<group>` apply to the samples inside unless a sample sets its own, except volumes,
/// which multiply, and `globalTuning`/`groupTuning`, which add; release-triggered and
/// disabled groups are left out.
pub fn decent_sampler(path: &Path) -> Result<Vec<Region>, String> {
    let bytes = crate::sampler::read_file(path, crate::sampler::MAX_PRESET_BYTES)?;
    let text =
        String::from_utf8(bytes).map_err(|_| format!("'{}' is not a valid Decent Sampler preset: not UTF-8 text", path.display()))?;
    let doc = roxmltree::Document::parse(&text).map_err(|e| format!("'{}' is not a valid Decent Sampler preset: {}", path.display(), e))?;
    let base = path.parent().unwrap_or(Path::new("."));
    let mut regions = Vec::new();
    for groups in doc.descendants().filter(|n| n.has_tag_name("groups")) {
        let outer_gain = level(groups.attribute("volume").or(groups.attribute("globalVolume")));
        let outer_tuning = semitones(groups.attribute("globalTuning"));
        let outer = settings(groups);
        for group in groups.children().filter(|n| n.has_tag_name("group")) {
            let own = settings(group);
            let inherited = Inherited { node: None, outer: [&own, &outer] };
            let group_gain = outer_gain * level(group.attribute("volume").or(group.attribute("groupVolume")));
            let group_tuning = outer_tuning + semitones(group.attribute("groupTuning"));
            if inherited.get("enabled").is_some_and(|v| v.eq_ignore_ascii_case("false")) {
                continue;
            }
            for node in group.children().filter(|n| n.has_tag_name("sample")) {
                let a = Inherited { node: Some(node), outer: [&own, &outer] };
                // Release samples and legato transitions are not part of a plain note.
                if a.get("trigger").is_some_and(|t| !t.eq_ignore_ascii_case("attack") && !t.eq_ignore_ascii_case("first")) {
                    continue;
                }
                let Some(file) = a.get("path") else { continue };
                let sample = base.join(file.replace('\\', "/"));
                if !sample.exists() {
                    return Err(format!("the sample '{}' was not found", sample.display()));
                }
                let note = |k: &str| a.get(k).and_then(parse_note_name);
                let number = |k: &str| a.get(k).and_then(|v| v.trim().parse::<f64>().ok());
                let root = note("rootNote").unwrap_or(60);
                // `loopEnd` is the loop's last frame; without loop points, the file's own loop.
                let looping = match (a.get("loopEnabled").map(|v| v.eq_ignore_ascii_case("true")), number("loopStart"), number("loopEnd")) {
                    (Some(true), Some(s), Some(e)) if e > s => Some((s as u64, e as u64 + 1)),
                    (Some(true), None, None) => wav_loop(&sample),
                    _ => None,
                };
                let start = number("start").unwrap_or(0.0).max(0.0) as u64;
                if regions.len() >= MAX_REGIONS {
                    return Err(too_many(path));
                }
                regions.push(Region {
                    sample,
                    root,
                    lo: note("loNote").unwrap_or(0),
                    hi: note("hiNote").unwrap_or(127),
                    lovel: number("loVel").unwrap_or(0.0).clamp(0.0, 127.0) as u8,
                    hivel: number("hiVel").unwrap_or(127.0).clamp(0.0, 127.0) as u8,
                    start,
                    // `end` is the last frame played (one before `start` is no end at all).
                    end: number("end").filter(|e| *e >= start as f64).map(|e| e as u64 + 1),
                    looping,
                    // `tuning` is in semitones: +0.1 plays it 10 cents higher.
                    cents: -100.0 * (number("tuning").unwrap_or(0.0) + group_tuning),
                    gain: group_gain * level(node.attribute("volume")),
                    release: number("release").map(|r| r as f32),
                });
            }
        }
    }
    if regions.is_empty() {
        return Err(format!("no samples found in '{}'", path.display()));
    }
    Ok(regions)
}

/// Most samples one preset may map: real ones have hundreds, a few thousands.
const MAX_REGIONS: usize = 50_000;

fn too_many(path: &Path) -> String {
    format!("'{}' maps more than {} samples, more than salt loads", path.display(), MAX_REGIONS)
}

/// An element's attributes by name.
type Settings<'a> = HashMap<&'a str, &'a str>;

fn settings<'a>(node: roxmltree::Node<'a, '_>) -> Settings<'a> {
    node.attributes().map(|a| (a.name(), a.value())).collect()
}

/// A node's own attributes over the ones it inherits, the settings of `<group>` and then of
/// `<groups>`, each made once: neither copied into each sample nor searched through for each
/// (a group with thousands of attributes and thousands of samples would cost their product).
struct Inherited<'m, 'a, 'input> {
    node: Option<roxmltree::Node<'a, 'input>>,
    outer: [&'m Settings<'a>; 2],
}

impl<'a> Inherited<'_, 'a, '_> {
    fn get(&self, name: &str) -> Option<&'a str> {
        self.node.and_then(|n| n.attribute(name)).or_else(|| self.outer.iter().find_map(|m| m.get(name).copied()))
    }
}

/// Semitones of a tuning attribute (0 when missing).
fn semitones(value: Option<&str>) -> f64 {
    value.and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(0.0)
}

/// The first loop stored in a WAV file's `smpl` chunk (start, one past the end), in frames.
pub(crate) fn wav_loop(path: &Path) -> Option<(u64, u64)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = crate::sampler::open_file(path, crate::sampler::MAX_MEDIA_BYTES).ok()?;
    let mut header = [0u8; 12];
    file.read_exact(&mut header).ok()?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return None;
    }
    let mut chunk = [0u8; 8];
    while file.read_exact(&mut chunk).is_ok() {
        let size = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]) as u64;
        if &chunk[0..4] == b"smpl" && size >= 60 {
            let mut data = vec![0u8; 60];
            file.read_exact(&mut data).ok()?;
            let word = |at: usize| u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as u64;
            // 36 bytes of header (loop count at 28), then each loop: id, type, start, end (inclusive).
            let (start, end) = (word(44), word(48));
            return (word(28) > 0 && end > start).then_some((start, end + 1));
        }
        file.seek(SeekFrom::Current((size + size % 2) as i64)).ok()?;
    }
    None
}

/// A Decent Sampler volume: `-6dB`, or a linear gain like `0.5`.
fn level(value: Option<&str>) -> f32 {
    let Some(v) = value.map(str::trim) else { return 1.0 };
    let lower = v.to_ascii_lowercase();
    match lower.strip_suffix("db") {
        Some(db) => db.trim().parse::<f32>().map_or(1.0, |db| 10f32.powf(db / 20.0)),
        None => lower.parse::<f32>().unwrap_or(1.0),
    }
}

// ---- Ableton Live -----------------------------------------------------------------------

/// The regions of an Ableton Live Sampler or Simpler preset (`.adv`), or of every
/// sampler in a rack (`.adg`).
pub fn ableton(path: &Path) -> Result<Vec<Region>, String> {
    let text = ableton_xml(path)?;
    if text.contains("<DrumBranch") {
        return Err(format!("'{}' is a Drum Rack: salt plays Ableton's Sampler and Simpler presets and Instrument Racks", path.display()));
    }
    let doc = roxmltree::Document::parse(&text).map_err(|e| format!("'{}' is not a valid Ableton Live preset: {}", path.display(), e))?;
    let value = |node: roxmltree::Node, name: &str| -> Option<f64> {
        node.children().find(|c| c.has_tag_name(name))?.attribute("Value")?.trim().parse::<f64>().ok()
    };
    let range = |node: roxmltree::Node, name: &str| -> Option<(f64, f64)> {
        let r = node.children().find(|c| c.has_tag_name(name))?;
        Some((value(r, "Min")?, value(r, "Max")?))
    };
    let mut regions = Vec::new();
    let mut packs = PackSamples::default();
    for (n, part) in doc.descendants().filter(|n| n.has_tag_name("MultiSamplePart")).enumerate() {
        if n >= MAX_REGIONS {
            return Err(too_many(path));
        }
        let Some(file) = part.descendants().find(|n| n.has_tag_name("FileRef")) else { continue };
        let sample = match resolve_ableton_sample(path, file, &mut packs) {
            Some(s) => s,
            None => {
                let name = ableton_file_name(file).unwrap_or_default();
                return Err(format!("the sample '{}' of '{}' was not found (is its Live Pack installed?)", name, path.display()));
            }
        };
        let (mut lo, mut hi) = range(part, "KeyRange").unwrap_or((0.0, 127.0));
        let (mut lovel, mut hivel) = range(part, "VelocityRange").unwrap_or((1.0, 127.0));
        // In an Instrument Rack, a chain plays only inside its own key and velocity zones.
        for branch in part.ancestors().filter(|n| n.has_tag_name("InstrumentBranchPreset") || n.has_tag_name("InstrumentBranch")) {
            let Some(zones) = branch.children().find(|c| c.has_tag_name("ZoneSettings")) else { continue };
            if let Some((a, b)) = range(zones, "KeyRange") {
                (lo, hi) = (lo.max(a), hi.min(b));
            }
            if let Some((a, b)) = range(zones, "VelocityRange") {
                (lovel, hivel) = (lovel.max(a), hivel.min(b));
            }
        }
        if lo > hi || lovel > hivel {
            continue;
        }
        let start = value(part, "SampleStart").unwrap_or(0.0).max(0.0) as u64;
        let end = value(part, "SampleEnd").filter(|e| *e > start as f64).map(|e| e as u64);
        // A sustain loop that is switched on (mode 0 is off).
        let looping = part.children().find(|c| c.has_tag_name("SustainLoop")).and_then(|l| {
            let (s, e, mode) = (value(l, "Start")?, value(l, "End")?, value(l, "Mode").unwrap_or(0.0));
            (mode > 0.0 && e > s).then_some((s as u64, e as u64))
        });
        regions.push(Region {
            sample,
            root: value(part, "RootKey").unwrap_or(60.0) as i32,
            lo: lo as i32,
            hi: hi as i32,
            lovel: lovel.clamp(0.0, 127.0) as u8,
            hivel: hivel.clamp(0.0, 127.0) as u8,
            start,
            end,
            looping,
            // `Detune` is in cents: +10 plays it 10 cents higher.
            cents: -value(part, "Detune").unwrap_or(0.0),
            gain: value(part, "Volume").unwrap_or(1.0).max(0.0) as f32,
            release: None,
        });
    }
    if regions.is_empty() {
        let device = doc.root_element().children().find(|c| c.is_element()).map(|c| c.tag_name().name().to_string());
        return Err(format!(
            "'{}' has no samples: salt plays Ableton's Sampler and Simpler presets{}",
            path.display(),
            device.map(|d| format!(", and this is a {} preset", d)).unwrap_or_default()
        ));
    }
    Ok(regions)
}

/// The XML of an Ableton Live preset (gzipped on disk).
fn ableton_xml(path: &Path) -> Result<String, String> {
    let bytes = crate::sampler::read_file(path, crate::sampler::MAX_PRESET_BYTES)?;
    if !bytes.starts_with(&[0x1f, 0x8b]) {
        return String::from_utf8(bytes).map_err(|_| format!("'{}' is not an Ableton Live preset", path.display()));
    }
    gunzip_text(&bytes, MAX_UNPACKED_PRESET).map_err(|e| format!("cannot unpack '{}': {}", path.display(), e))
}

/// Most text an Ableton preset may unpack to. Live's presets unpack to a few
/// megabytes at most (a big rack of Samplers to tens); a few kilobytes of gzip can
/// claim gigabytes, and instrument lists open every rack.
const MAX_UNPACKED_PRESET: u64 = 64 << 20;

/// Gunzip `bytes` as UTF-8 text, failing once it passes `limit` bytes.
fn gunzip_text(bytes: &[u8], limit: u64) -> Result<String, String> {
    use std::io::Read;
    let mut text = Vec::new();
    flate2::read::GzDecoder::new(bytes).take(limit + 1).read_to_end(&mut text).map_err(|e| e.to_string())?;
    if text.len() as u64 > limit {
        return Err(format!("it unpacks to more than {} MB", limit >> 20));
    }
    String::from_utf8(text).map_err(|_| "it is not UTF-8 text".to_string())
}

/// Whether an Ableton preset (a rack, say) has sample parts salt can play.
pub fn plays_samples(path: &Path) -> bool {
    ableton_xml(path).is_ok_and(|t| t.contains("<MultiSamplePart") && !t.contains("<DrumBranch"))
}

/// The sample's file name, from a Live 11+ `Path` or a Live 9/10 `Name`.
fn ableton_file_name(file: roxmltree::Node) -> Option<String> {
    let attr = |name: &str| file.children().find(|c| c.has_tag_name(name)).and_then(|c| c.attribute("Value")).filter(|v| !v.is_empty());
    let path = attr("Path").or_else(|| attr("RelativePath")).map(|p| p.replace('\\', "/"));
    path.and_then(|p| p.rsplit('/').next().map(String::from)).or_else(|| attr("Name").map(String::from))
}

/// Where a sample referred to by an Ableton `FileRef` is: its absolute path if that
/// exists, its relative path from the preset or the folders above it (a pack moved
/// to another place keeps its layout), else a file of that name in the pack's `Samples`.
fn resolve_ableton_sample(preset: &Path, file: roxmltree::Node, packs: &mut PackSamples) -> Option<PathBuf> {
    let attr = |name: &str| file.children().find(|c| c.has_tag_name(name)).and_then(|c| c.attribute("Value")).filter(|v| !v.is_empty());
    if let Some(p) = attr("Path") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    // Live 11+: `RelativePath Value="../../Samples/x.aif"`; Live 9/10: `RelativePath` holding
    // `RelativePathElement Dir=...`, and `Name` (the author's own folders, under `SearchHint`,
    // are left out).
    let relative: Option<String> = attr("RelativePath").map(|r| r.replace('\\', "/")).or_else(|| {
        let holder = file.children().find(|c| c.has_tag_name("RelativePath"))?;
        let elements: Vec<&str> =
            holder.children().filter(|n| n.has_tag_name("RelativePathElement")).filter_map(|n| n.attribute("Dir")).collect();
        let name = attr("Name")?;
        Some(elements.iter().map(|d| if d.is_empty() { ".." } else { d }).chain(std::iter::once(name)).collect::<Vec<_>>().join("/"))
    });
    let folders: Vec<&Path> = preset.ancestors().skip(1).take(8).collect();
    if let Some(rel) = &relative {
        let beside = folders.first().map(|d| d.join(rel));
        if let Some(found) = beside.filter(|p| p.is_file()) {
            return Some(found);
        }
        let inside = rel.trim_start_matches("../").trim_start_matches("./");
        if let Some(found) = folders.iter().map(|d| d.join(inside)).find(|p| p.is_file()) {
            return Some(found);
        }
    }
    // A pack (or the Core Library, or the User Library) keeps its audio in `Samples`. Of the
    // files with that name, the one in the folders the preset names (Marimba/C3.wav, not Vibes/C3.wav).
    let name = ableton_file_name(file)?;
    let samples = folders.iter().map(|d| d.join("Samples")).find(|d| d.is_dir())?;
    let mut found = packs.named(&samples, &name);
    found.sort();
    let wanted: Vec<&str> = relative.as_deref().unwrap_or("").split('/').rev().skip(1).filter(|d| !d.is_empty() && *d != "..").collect();
    let fits = |p: &PathBuf| {
        let dirs = p.parent().into_iter().flat_map(|d| d.components().rev()).map(|c| c.as_os_str().to_string_lossy().into_owned());
        dirs.zip(&wanted).take_while(|(d, w)| d.eq_ignore_ascii_case(w)).count()
    };
    let best = found.iter().map(fits).max()?;
    found.into_iter().find(|p| fits(p) == best)
}

/// The audio files in packs' `Samples` folders by name: each folder walked once (8 folders deep)
/// however many sample parts a preset has.
#[derive(Default)]
struct PackSamples(HashMap<PathBuf, HashMap<std::ffi::OsString, Vec<PathBuf>>>);

/// Most files of one name [`PackSamples`] keeps.
const MAX_SAME_NAME: usize = 256;

impl PackSamples {
    /// The files called `name` in `samples` or below (at most [`MAX_SAME_NAME`]).
    fn named(&mut self, samples: &Path, name: &str) -> Vec<PathBuf> {
        fn walk(dir: &Path, linked: bool, depth: usize, w: &mut crate::setup::Walk, out: &mut HashMap<std::ffi::OsString, Vec<PathBuf>>) {
            for (entry, folder, link) in w.entries(dir, linked) {
                if folder {
                    if depth > 0 {
                        walk(&entry.path(), link, depth - 1, w, out);
                    }
                } else {
                    // Packs hold a few files of one name (Marimba/C3.wav, Vibes/C3.wav); each sample
                    // part compares them all, so keep at most a few hundred.
                    let same = out.entry(entry.file_name()).or_default();
                    if same.len() < MAX_SAME_NAME {
                        same.push(entry.path());
                    }
                }
            }
        }
        let files = self.0.entry(samples.to_path_buf()).or_insert_with(|| {
            let mut files = HashMap::new();
            walk(samples, false, 8, &mut crate::setup::Walk::new(), &mut files);
            files
        });
        files.get(std::ffi::OsStr::new(name)).cloned().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("salt_daw_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"RIFF").unwrap();
    }

    #[test]
    fn test_decent_sampler_groups_pass_settings_down() {
        let dir = dir("ds");
        touch(&dir.join("Samples/Piano C4 soft.wav"));
        touch(&dir.join("Samples/Piano C4 loud.wav"));
        touch(&dir.join("Samples/Piano E4.flac"));
        touch(&dir.join("Samples/release.wav"));
        std::fs::write(
            dir.join("Piano.dspreset"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<DecentSampler minVersion="1.0.0">
  <ui><tab name="main"/></ui>
  <groups volume="-6dB" release="0.8">
    <group loVel="1" hiVel="70">
      <sample path="Samples/Piano C4 soft.wav" rootNote="60" loNote="58" hiNote="62" tuning="0.1"/>
    </group>
    <group loVel="71" hiVel="127" volume="0dB">
      <sample path="Samples/Piano C4 loud.wav" rootNote="60" loNote="58" hiNote="62"/>
      <sample path="Samples/Piano E4.flac" rootNote="E4" loNote="63" hiNote="66" loopEnabled="true" loopStart="100" loopEnd="900" start="10"/>
    </group>
    <group trigger="release"><sample path="Samples/release.wav" rootNote="60"/></group>
    <group enabled="false"><sample path="Samples/missing.wav" rootNote="60"/></group>
  </groups>
  <effects><effect type="reverb"/></effects>
</DecentSampler>"#,
        )
        .unwrap();
        let regions = decent_sampler(&dir.join("Piano.dspreset")).unwrap();
        assert_eq!(regions.len(), 3, "the release group and the disabled one are left out");
        let soft = &regions[0];
        assert_eq!((soft.root, soft.lo, soft.hi, soft.lovel, soft.hivel), (60, 58, 62, 1, 70));
        assert!((soft.gain - 0.501).abs() < 0.01, "-6 dB from <groups>: {}", soft.gain);
        assert!((soft.cents + 10.0).abs() < 1e-9 && soft.release == Some(0.8));
        assert!((regions[1].gain - 0.501).abs() < 0.01, "a group at 0 dB keeps the -6 dB of <groups>: {}", regions[1].gain);
        let e4 = &regions[2];
        assert_eq!((e4.root, e4.start, e4.looping), (64, 10, Some((100, 901))), "loopEnd is the loop's last frame");
        assert!(e4.sample.ends_with("Samples/Piano E4.flac"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_decent_sampler_volumes_multiply_and_tunings_add() {
        let dir = dir("ds_levels");
        // A WAV with a loop in its `smpl` chunk (frames 100 to 899).
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x44\xac\0\0\x88\x58\x01\0\x02\0\x10\0".to_vec();
        wav.extend(b"smpl");
        wav.extend(60u32.to_le_bytes());
        let mut smpl = [0u32; 15];
        smpl[7] = 1; // one loop
        (smpl[11], smpl[12]) = (100, 899);
        wav.extend(smpl.iter().flat_map(|w| w.to_le_bytes()));
        wav.extend(b"data\0\0\0\0");
        std::fs::write(dir.join("pad.wav"), &wav).unwrap();
        std::fs::write(
            dir.join("Pad.dspreset"),
            r#"<DecentSampler><groups volume="0.5" globalTuning="12">
  <group volume="0.5" groupTuning="-1">
    <sample path="pad.wav" rootNote="60" volume="0.5" loopEnabled="true" start="200" end="100"/>
  </group>
</groups></DecentSampler>"#,
        )
        .unwrap();
        let regions = decent_sampler(&dir.join("Pad.dspreset")).unwrap();
        let pad = &regions[0];
        assert!((pad.gain - 0.125).abs() < 1e-6, "{}", pad.gain);
        assert!((pad.cents + 1100.0).abs() < 1e-9, "{}", pad.cents);
        assert_eq!(pad.looping, Some((100, 900)), "the loop stored in the file");
        assert_eq!(pad.end, None, "an end before the start is no end");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn gzip(text: &str) -> Vec<u8> {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(text.as_bytes()).unwrap();
        encoder.finish().unwrap()
    }

    fn part(file_ref: &str, keys: (i32, i32), root: i32, extra: &str) -> String {
        format!(
            r#"<MultiSamplePart Id="0"><KeyRange><Min Value="{}"/><Max Value="{}"/></KeyRange><VelocityRange><Min Value="1"/><Max Value="127"/></VelocityRange><RootKey Value="{}"/><Detune Value="5"/><Volume Value="0.5"/><SampleStart Value="0"/><SampleEnd Value="44100"/>{}<SampleRef><FileRef>{}</FileRef></SampleRef></MultiSamplePart>"#,
            keys.0, keys.1, root, extra, file_ref
        )
    }

    #[test]
    fn test_ableton_presets_find_their_samples() {
        let pack = dir("ableton");
        touch(&pack.join("Samples/Keys/Rhodes C3.aif"));
        touch(&pack.join("Samples/Keys/Rhodes C4.aif"));
        touch(&pack.join("Samples/Keys/Rhodes C5.wav"));
        // Another file with the same name, in a folder that sorts first.
        touch(&pack.join("Samples/Alt/Rhodes C4.aif"));
        touch(&pack.join("Samples/Alt/Rhodes C3.aif"));
        let preset = pack.join("Presets/Instruments/Sampler/Keys/Rhodes.adv");
        std::fs::create_dir_all(preset.parent().unwrap()).unwrap();
        // Live 11+ writes a relative path from the preset; Live 9/10 path elements and a name;
        // a moved pack keeps only the file name findable.
        let live11 = part(
            r#"<RelativePath Value="../../../../Samples/Keys/Rhodes C3.aif"/><Path Value="/nowhere/Rhodes C3.aif"/>"#,
            (0, 54),
            48,
            "",
        );
        let live10 = part(
            r#"<RelativePathType Value="3"/><RelativePath><RelativePathElement Dir="Samples"/><RelativePathElement Dir="Keys"/></RelativePath><Name Value="Rhodes C4.aif"/><SearchHint><PathHint><RelativePathElement Dir="Users"/><RelativePathElement Dir="author"/></PathHint></SearchHint>"#,
            (55, 66),
            60,
            r#"<SustainLoop><Start Value="1000"/><End Value="20000"/><Mode Value="1"/></SustainLoop>"#,
        );
        let moved = part(r#"<Path Value="/Volumes/Old/Packs/Rhodes C5.wav"/>"#, (67, 127), 72, "");
        // Moved, and named only: the file in the folders its path names.
        let moved_named = part(r#"<RelativePath Value="../../Elsewhere/Samples/Keys/Rhodes C3.aif"/>"#, (0, 10), 48, "");
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Ableton MajorVersion="5"><MultiSampler><Player><MultiSampleMap><SampleParts>{}{}{}{}</SampleParts></MultiSampleMap></Player></MultiSampler></Ableton>"#,
            live11, live10, moved, moved_named
        );
        std::fs::write(&preset, gzip(&xml)).unwrap();
        let regions = ableton(&preset).unwrap();
        assert_eq!(regions.len(), 4);
        assert!(regions[3].sample.ends_with("Samples/Keys/Rhodes C3.aif"), "{:?}", regions[3].sample);
        assert!(regions[0].sample.ends_with("Samples/Keys/Rhodes C3.aif"));
        assert_eq!((regions[0].lo, regions[0].hi, regions[0].root), (0, 54, 48));
        assert_eq!((regions[0].cents, regions[0].gain, regions[0].end), (-5.0, 0.5, Some(44100)));
        assert!(regions[1].sample.ends_with("Samples/Keys/Rhodes C4.aif"));
        assert_eq!(regions[1].looping, Some((1000, 20000)));
        assert!(regions[2].sample.ends_with("Samples/Keys/Rhodes C5.wav"));

        // An Instrument Rack split across the keyboard: each chain only in its own keys.
        let chain = |keys: (i32, i32), sample: &str| {
            format!(
                r#"<InstrumentBranchPreset Id="0"><DevicePresets><AbletonDevicePreset><Device><MultiSampler><Player><MultiSampleMap><SampleParts>{}</SampleParts></MultiSampleMap></Player></MultiSampler></Device></AbletonDevicePreset></DevicePresets><ZoneSettings><KeyRange><Min Value="{}"/><Max Value="{}"/></KeyRange><VelocityRange><Min Value="1"/><Max Value="127"/></VelocityRange></ZoneSettings></InstrumentBranchPreset>"#,
                part(&format!(r#"<RelativePath Value="../../../../Samples/Keys/{}"/>"#, sample), (0, 127), 60, ""),
                keys.0,
                keys.1
            )
        };
        let rack = pack.join("Presets/Instruments/Instrument Rack/Split.adg");
        std::fs::create_dir_all(rack.parent().unwrap()).unwrap();
        let xml = format!(
            r#"<Ableton><GroupDevicePreset><BranchPresets>{}{}{}</BranchPresets></GroupDevicePreset></Ableton>"#,
            chain((0, 59), "Rhodes C3.aif"),
            chain((60, 127), "Rhodes C5.wav"),
            chain((200, 200), "Rhodes C4.aif")
        );
        std::fs::write(&rack, gzip(&xml)).unwrap();
        let regions = ableton(&rack).unwrap();
        let keys: Vec<(i32, i32)> = regions.iter().map(|r| (r.lo, r.hi)).collect();
        assert_eq!(keys, vec![(0, 59), (60, 127)], "a chain with no keys is left out");

        // A synth preset has no samples, and says what it is.
        let operator = pack.join("Presets/Instruments/Operator/Bell.adv");
        std::fs::create_dir_all(operator.parent().unwrap()).unwrap();
        std::fs::write(&operator, gzip(r#"<Ableton><Operator><Volume Value="1"/></Operator></Ableton>"#)).unwrap();
        let error = ableton(&operator).unwrap_err();
        assert!(error.contains("Operator preset"), "{}", error);
        let _ = std::fs::remove_dir_all(&pack);
    }

    /// A gzip stream of `size` bytes of XML-ish filler (it compresses to almost nothing).
    fn gzip_of(size: usize) -> Vec<u8> {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let chunk = vec![b'<'; 1 << 20];
        let mut left = size;
        while left > 0 {
            let n = left.min(chunk.len());
            encoder.write_all(&chunk[..n]).unwrap();
            left -= n;
        }
        encoder.finish().unwrap()
    }

    #[test]
    fn test_a_preset_that_unpacks_too_far_is_refused() {
        assert_eq!(gunzip_text(&gzip_of(1000), 1000).unwrap().len(), 1000);
        let error = gunzip_text(&gzip_of(1001), 1000).unwrap_err();
        assert!(error.contains("more than"), "{}", error);
        // The whole way, as listing instruments opens every rack: a few hundred
        // kilobytes on disk that would unpack past the limit.
        let dir = dir("bomb");
        let bomb = dir.join("Instrument Rack/bomb.adg");
        std::fs::create_dir_all(bomb.parent().unwrap()).unwrap();
        let packed = gzip_of(MAX_UNPACKED_PRESET as usize + 1);
        assert!(packed.len() < 1 << 20, "{} bytes", packed.len());
        std::fs::write(&bomb, &packed).unwrap();
        let error = ableton(&bomb).unwrap_err();
        assert!(error.contains("cannot unpack") && error.contains("more than 64 MB"), "{}", error);
        assert!(!plays_samples(&bomb));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_presets_must_be_regular_files() {
        let error = decent_sampler(Path::new("/dev/zero")).unwrap_err();
        assert!(error.contains("is not a regular file"), "{}", error);
        let error = ableton(Path::new("/dev/zero")).unwrap_err();
        assert!(error.contains("is not a regular file"), "{}", error);
    }

    #[test]
    fn test_large_presets_load_in_linear_time() {
        // <groups> with thousands of settings over thousands of samples: each sample looks
        // its settings up, nothing is copied per sample.
        let dir = dir("ds_large");
        touch(&dir.join("a.wav"));
        let many: String = (0..2000).map(|i| format!(" setting{}=\"{}\"", i, i)).collect();
        let samples: String = (0..20_000).map(|i| format!("<sample path=\"a.wav\" rootNote=\"{}\"/>", i % 128)).collect();
        let preset = dir.join("Big.dspreset");
        std::fs::write(
            &preset,
            format!(
                "<DecentSampler><groups{} release=\"0.5\"><group{} hiVel=\"90\">{}</group></groups></DecentSampler>",
                many, many, samples
            ),
        )
        .unwrap();
        let started = std::time::Instant::now();
        let regions = decent_sampler(&preset).unwrap();
        assert_eq!(regions.len(), 20_000);
        assert_eq!(regions[19_999].release, Some(0.5), "settings on <groups> still reach the samples");
        assert_eq!(regions[19_999].hivel, 90, "and on <group>");
        assert!(started.elapsed() < crate::test_limit(10.0), "{:?}", started.elapsed());
        // And there is a most.
        let samples = "<sample path=\"a.wav\"/>".repeat(MAX_REGIONS + 1);
        std::fs::write(&preset, format!("<DecentSampler><groups><group>{}</group></groups></DecentSampler>", samples)).unwrap();
        assert!(decent_sampler(&preset).unwrap_err().contains("more than 50000 samples"));

        // An Ableton preset naming thousands of samples in its pack's Samples folder: the
        // folder is walked once, not once per sample.
        let pack = dir.join("pack");
        for i in 0..2000 {
            touch(&pack.join(format!("Samples/d{}/n{}.wav", i % 20, i)));
        }
        let preset = pack.join("Presets/Instruments/Sampler/Big.adv");
        std::fs::create_dir_all(preset.parent().unwrap()).unwrap();
        let parts: String = (0..2000).map(|i| part(&format!(r#"<Path Value="/nowhere/n{}.wav"/>"#, i), (0, 127), 60, "")).collect();
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Ableton MajorVersion="5"><MultiSampler><Player><MultiSampleMap><SampleParts>{}</SampleParts></MultiSampleMap></Player></MultiSampler></Ableton>"#,
            parts
        );
        std::fs::write(&preset, gzip(&xml)).unwrap();
        let started = std::time::Instant::now();
        let regions = ableton(&preset).unwrap();
        assert_eq!(regions.len(), 2000);
        assert!(regions[1999].sample.ends_with("Samples/d19/n1999.wav"), "{:?}", regions[1999].sample);
        assert!(started.elapsed() < crate::test_limit(10.0), "{:?}", started.elapsed());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
