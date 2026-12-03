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
/// `<group>` apply to the samples inside unless a sample sets its own; release-triggered
/// and disabled groups are left out.
pub fn decent_sampler(path: &Path) -> Result<Vec<Region>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read '{}': {}", path.display(), e))?;
    let doc = roxmltree::Document::parse(&text).map_err(|e| format!("'{}' is not a valid Decent Sampler preset: {}", path.display(), e))?;
    let base = path.parent().unwrap_or(Path::new("."));
    let mut regions = Vec::new();
    for groups in doc.descendants().filter(|n| n.has_tag_name("groups")) {
        let outer = attributes(groups, &HashMap::new());
        for group in groups.children().filter(|n| n.has_tag_name("group")) {
            let inherited = attributes(group, &outer);
            if inherited.get("enabled").is_some_and(|v| v.eq_ignore_ascii_case("false")) {
                continue;
            }
            for sample in group.children().filter(|n| n.has_tag_name("sample")) {
                let a = attributes(sample, &inherited);
                // Release samples and legato transitions are not part of a plain note.
                if a.get("trigger").is_some_and(|t| !t.eq_ignore_ascii_case("attack") && !t.eq_ignore_ascii_case("first")) {
                    continue;
                }
                let Some(file) = a.get("path") else { continue };
                let sample = base.join(file.replace('\\', "/"));
                if !sample.exists() {
                    return Err(format!("the sample '{}' was not found", sample.display()));
                }
                let note = |k: &str| a.get(k).and_then(|v| parse_note_name(v));
                let number = |k: &str| a.get(k).and_then(|v| v.trim().parse::<f64>().ok());
                let root = note("rootNote").unwrap_or(60);
                let looping = match (a.get("loopEnabled").map(|v| v.eq_ignore_ascii_case("true")), number("loopStart"), number("loopEnd")) {
                    (Some(true), Some(s), Some(e)) if e > s => Some((s as u64, e as u64)),
                    _ => None,
                };
                regions.push(Region {
                    sample,
                    root,
                    lo: note("loNote").unwrap_or(0),
                    hi: note("hiNote").unwrap_or(127),
                    lovel: number("loVel").unwrap_or(0.0).clamp(0.0, 127.0) as u8,
                    hivel: number("hiVel").unwrap_or(127.0).clamp(0.0, 127.0) as u8,
                    start: number("start").unwrap_or(0.0).max(0.0) as u64,
                    end: number("end").filter(|e| *e > 0.0).map(|e| e as u64 + 1),
                    looping,
                    // `tuning` is in semitones: +0.1 plays it 10 cents higher.
                    cents: -100.0 * number("tuning").unwrap_or(0.0),
                    gain: level(a.get("volume").map(String::as_str)),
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

/// A node's attributes over the ones it inherits.
fn attributes(node: roxmltree::Node, inherited: &HashMap<String, String>) -> HashMap<String, String> {
    let mut out = inherited.clone();
    for a in node.attributes() {
        out.insert(a.name().to_string(), a.value().to_string());
    }
    out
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
    for part in doc.descendants().filter(|n| n.has_tag_name("MultiSamplePart")) {
        let Some(file) = part.descendants().find(|n| n.has_tag_name("FileRef")) else { continue };
        let sample = match resolve_ableton_sample(path, file) {
            Some(s) => s,
            None => {
                let name = ableton_file_name(file).unwrap_or_default();
                return Err(format!("the sample '{}' of '{}' was not found (is its Live Pack installed?)", name, path.display()));
            }
        };
        let (lo, hi) = range(part, "KeyRange").unwrap_or((0.0, 127.0));
        let (lovel, hivel) = range(part, "VelocityRange").unwrap_or((1.0, 127.0));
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
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read '{}': {}", path.display(), e))?;
    if !bytes.starts_with(&[0x1f, 0x8b]) {
        return String::from_utf8(bytes).map_err(|_| format!("'{}' is not an Ableton Live preset", path.display()));
    }
    use std::io::Read;
    let mut text = String::new();
    flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut text).map_err(|e| format!("cannot unpack '{}': {}", path.display(), e))?;
    Ok(text)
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
fn resolve_ableton_sample(preset: &Path, file: roxmltree::Node) -> Option<PathBuf> {
    let attr = |name: &str| file.children().find(|c| c.has_tag_name(name)).and_then(|c| c.attribute("Value")).filter(|v| !v.is_empty());
    if let Some(p) = attr("Path") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    // Live 11+: `RelativePath Value="../../Samples/x.aif"`; Live 9/10: `RelativePathElement Dir=...` and `Name`.
    let relative: Option<String> = attr("RelativePath").map(|r| r.replace('\\', "/")).or_else(|| {
        let elements: Vec<&str> =
            file.descendants().filter(|n| n.has_tag_name("RelativePathElement")).filter_map(|n| n.attribute("Dir")).collect();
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
    // A pack (or the Core Library, or the User Library) keeps its audio in `Samples`.
    let name = ableton_file_name(file)?;
    let samples = folders.iter().map(|d| d.join("Samples")).find(|d| d.is_dir())?;
    find_named(&samples, &name, 8)
}

fn find_named(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            subdirs.push(p);
        } else if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
    }
    if depth == 0 {
        return None;
    }
    subdirs.iter().find_map(|d| find_named(d, name, depth - 1))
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
        assert_eq!(regions[1].gain, 1.0, "the group's 0 dB wins");
        let e4 = &regions[2];
        assert_eq!((e4.root, e4.start, e4.looping), (64, 10, Some((100, 900))));
        assert!(e4.sample.ends_with("Samples/Piano E4.flac"));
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
            r#"<RelativePathType Value="3"/><RelativePath><RelativePathElement Dir="Samples"/><RelativePathElement Dir="Keys"/></RelativePath><Name Value="Rhodes C4.aif"/>"#,
            (55, 66),
            60,
            r#"<SustainLoop><Start Value="1000"/><End Value="20000"/><Mode Value="1"/></SustainLoop>"#,
        );
        let moved = part(r#"<Path Value="/Volumes/Old/Packs/Rhodes C5.wav"/>"#, (67, 127), 72, "");
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Ableton MajorVersion="5"><MultiSampler><Player><MultiSampleMap><SampleParts>{}{}{}</SampleParts></MultiSampleMap></Player></MultiSampler></Ableton>"#,
            live11, live10, moved
        );
        std::fs::write(&preset, gzip(&xml)).unwrap();
        let regions = ableton(&preset).unwrap();
        assert_eq!(regions.len(), 3);
        assert!(regions[0].sample.ends_with("Samples/Keys/Rhodes C3.aif"));
        assert_eq!((regions[0].lo, regions[0].hi, regions[0].root), (0, 54, 48));
        assert_eq!((regions[0].cents, regions[0].gain, regions[0].end), (-5.0, 0.5, Some(44100)));
        assert!(regions[1].sample.ends_with("Samples/Keys/Rhodes C4.aif"));
        assert_eq!(regions[1].looping, Some((1000, 20000)));
        assert!(regions[2].sample.ends_with("Samples/Keys/Rhodes C5.wav"));

        // A synth preset has no samples, and says what it is.
        let operator = pack.join("Presets/Instruments/Operator/Bell.adv");
        std::fs::create_dir_all(operator.parent().unwrap()).unwrap();
        std::fs::write(&operator, gzip(r#"<Ableton><Operator><Volume Value="1"/></Operator></Ableton>"#)).unwrap();
        let error = ableton(&operator).unwrap_err();
        assert!(error.contains("Operator preset"), "{}", error);
        let _ = std::fs::remove_dir_all(&pack);
    }
}
