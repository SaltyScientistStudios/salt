//! The sound map: which of the user's own SoundFonts can play each instrument that
//! compose writes, so composed music (compose_song, `salt-lang mood`, salt-music)
//! plays on them.
//!
//! [`scan`] looks through the user's SoundFont folders once. A General MIDI bank gives
//! every instrument it has by program number, and its drum kits; any other font gives
//! the instruments its presets, or its file name, are named after ("Harp (Cave of
//! Remembrance).sf2"). Each candidate is loaded and measured: one that does not load,
//! or covers under two octaves, is left out, and one that plays off pitch gets the
//! `tune` that fixes it. The map is saved as `sounds.json` beside the config, where
//! the user may pin an instrument to a sound or ban one.
//!
//! [`dress`] then plays a composed song on the map. Each song takes one palette, a
//! collection (a folder of fonts, or one General MIDI bank), for every instrument the
//! palette has; the rest come from a General MIDI bank, then any font, then stay on the
//! shippable set. The next song may take another palette.
//!
//! Songs on the map play only on this machine: the samples are the user's.

use crate::soundfont::Preset;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Each instrument compose writes, with words a preset or file name holding it says
/// (most specific first: "honky" before "piano", "muted trumpet" before "trumpet").
const WORDS: &[(&str, &[&str])] = &[
    ("honkytonk", &["honky"]),
    ("rhodes", &["rhodes", "e. piano", "e.piano", "electric piano", "epiano", "elec piano"]),
    ("fmep", &["fm piano", "fm e"]),
    ("harpsichord", &["harpsichord"]),
    ("clavinet", &["clav"]),
    ("grand", &["grand piano", "bright piano", "concert piano"]),
    ("piano", &["piano"]),
    ("celesta", &["celesta", "celeste"]),
    ("glock", &["glock"]),
    ("musicbox", &["music box"]),
    ("vibes", &["vibra"]),
    ("marimba", &["marimba", "xylo"]),
    ("kalimba", &["kalimba"]),
    ("dulcimer", &["dulcimer", "santur", "cimbalom"]),
    ("steeldrums", &["steel drum"]),
    ("churchorgan", &["church organ", "pipe organ"]),
    ("harmonium", &["harmonium", "reed organ"]),
    ("organ", &["organ"]),
    ("bandoneon", &["bandoneon"]),
    ("accordion", &["accordion"]),
    ("harmonica", &["harmonica"]),
    ("melodica", &["melodica"]),
    ("muted", &["muted guitar", "mute guitar", "palm mute"]),
    ("dgtr", &["distortion", "dist. gu", "dist gu"]),
    ("overdrive", &["overdrive"]),
    ("jazzgtr", &["jazz gu"]),
    ("funkgtr", &["funk gu"]),
    ("slidegtr", &["slide gu", "hawaiian", "steel pedal", "pedal steel"]),
    ("cleangtr", &["clean gu", "electric gu", "elec. gu"]),
    ("steelgtr", &["steel gu", "acoustic gu", "steel-string", "steel string"]),
    ("ukulele", &["ukulele"]),
    ("mandolin", &["mandolin"]),
    ("banjo", &["banjo"]),
    ("sitar", &["sitar"]),
    // Before the guitar: "Bass Guitar" is a bass.
    ("fretless", &["fretless"]),
    ("slapbass", &["slap"]),
    ("synthbass", &["synth bass", "synbass"]),
    ("upright", &["acoustic bass", "wood bass", "upright", "jazz bass"]),
    ("contrabass", &["contrabass", "double bass"]),
    ("pickbass", &["picked bass", "pick bass"]),
    ("fbass", &["finger bass", "fingered bass", "electric bass", "elec. bass", "bass guitar"]),
    ("guitar", &["nylon", "guitar", "gtr"]),
    ("harp", &["harp"]),
    ("faststrings", &["staccato strings", "stacc. strings", "fast strings", "strings fast"]),
    ("celli", &["celli"]),
    ("strings", &["strings", "string ens"]),
    ("fiddle", &["fiddle"]),
    ("violin", &["violin"]),
    ("cello", &["cello"]),
    ("oohs", &["ooh"]),
    ("choir", &["choir", "aah"]),
    ("solovox", &["solo vox", "voice", "vocal"]),
    ("mutetrumpet", &["muted trumpet", "mute trumpet", "harmon"]),
    ("trumpet", &["trumpet"]),
    ("trombone", &["trombone"]),
    // Before the horns: an English horn is a low oboe.
    ("oboe", &["oboe", "english horn", "cor anglais"]),
    ("horns", &["french horn", "horns", "horn"]),
    ("brass", &["brass"]),
    ("altosax", &["alto sax"]),
    ("tenorsax", &["tenor sax"]),
    ("sopsax", &["soprano sax"]),
    ("shenai", &["shenai", "shehnai"]),
    ("clarinet", &["clarinet"]),
    ("panflute", &["pan flute", "panflute", "pan pipe"]),
    ("recorder", &["recorder"]),
    ("ocarina", &["ocarina"]),
    ("whistle", &["whistle"]),
    ("flute", &["flute"]),
    ("bagpipe", &["bagpipe"]),
    ("timpani", &["timpani"]),
    ("warmpad", &["warm pad", "pad"]),
    ("polysynth", &["polysynth", "poly synth"]),
    ("square", &["square"]),
];

/// Names that hold a phrase or effect rather than notes to play: a drum break, an
/// arpeggio, sound effects. Each is the start of a word ("Pizzicato", but not "Harpsichord").
/// Plucked strings ("Pizz. Strings") cannot hold the long notes compose writes for strings.
const NOT_AN_INSTRUMENT: &[&str] = &["arpeggio", "break", "sfx", "fx", "loop", "riff", "phrase", "chord", "noise", "hit", "pizz"];

/// The instrument compose writes that a preset or file name holds, if any.
pub fn instrument_for(name: &str) -> Option<&'static str> {
    let n = format!(" {}", name.to_ascii_lowercase());
    let mut words = n.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty());
    if words.any(|w| NOT_AN_INSTRUMENT.iter().any(|x| w.starts_with(x))) {
        return None;
    }
    // Two instruments layered in one preset ("Bassoon+Strings") are neither; "Strings+ 2"
    // is a variant of one.
    if n.split('+').skip(1).any(|after| after.starts_with(|c: char| c.is_ascii_alphabetic())) {
        return None;
    }
    WORDS.iter().find(|(_, words)| words.iter().any(|w| n.contains(w))).map(|(inst, _)| *inst)
}

/// Whether a font is a General MIDI bank: most of a few well-known programs are where
/// General MIDI puts them (0 a piano, 24 a guitar, 73 a flute...).
fn is_gm_bank(presets: &[Preset]) -> bool {
    const CHECK: [(u16, &[&str]); 10] = [
        (0, &["piano"]),
        (24, &["guitar", "nylon", "gtr"]),
        (33, &["bass"]),
        (40, &["violin"]),
        (48, &["string", "ens"]),
        (56, &["trumpet", "tpt"]),
        (73, &["flute"]),
        (19, &["organ"]),
        (11, &["vib"]),
        (52, &["choir", "aah"]),
    ];
    let named = |program: u16| presets.iter().find(|p| p.bank == 0 && p.program == program).map(|p| p.name.to_ascii_lowercase());
    let bank0 = presets.iter().filter(|p| p.bank == 0).count();
    let matches = CHECK.iter().filter(|(program, words)| named(*program).is_some_and(|n| words.iter().any(|w| n.contains(w)))).count();
    bank0 >= 16 && matches >= 4
}

/// A sound the map offers for an instrument.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Candidate {
    /// `file.sf2#bank:program`, with the home folder as `~`.
    pub path: String,
    /// The palette it belongs to: a game's folder of fonts, or a General MIDI bank's name.
    pub collection: String,
    /// From a General MIDI bank.
    pub gm: bool,
    /// Cents to retune it by (its measured error, turned around).
    pub tune: i32,
    /// How many notes it was sampled at: more sound better across the keyboard.
    pub roots: usize,
}

/// A drum kit the map offers: from a General MIDI bank, so its keys are where compose
/// plays its drums.
#[derive(Debug, Clone, PartialEq)]
pub struct Kit {
    pub path: String,
    pub collection: String,
    pub program: u16,
}

/// The saved map, with the user's pins (an instrument always played by one sound) and bans.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundMap {
    pub instruments: BTreeMap<String, Vec<Candidate>>,
    pub kits: Vec<Kit>,
    pub pins: BTreeMap<String, String>,
    pub bans: Vec<String>,
    /// The folders scanned.
    pub folders: Vec<String>,
}

/// Where the map is kept: `sounds.json` beside the config.
pub fn map_path() -> PathBuf {
    map_beside(&crate::setup::config_path())
}

/// The sound map that goes with the config file `config`.
pub(crate) fn map_beside(config: &Path) -> PathBuf {
    config.with_file_name("sounds.json")
}

/// The palette a font belongs to: the folder of fonts under a scanned folder (two
/// levels down when the first only groups games, as "Archive/KH2"), or the font's own
/// name when it lies loose in the scanned folder.
fn collection_of(root: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(root).unwrap_or(file);
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    match parts.len() {
        0 | 1 => stem(file),
        2 => parts[0].clone(),
        _ => format!("{}/{}", parts[0], parts[1]),
    }
}

/// A file's name without its extension.
pub(crate) fn stem(file: &Path) -> String {
    file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A palette's name to show: its last folder, with underscores as spaces ("KH2",
/// "Ultimate Earthbound Soundfont REMAKE").
pub fn display_name(collection: &str) -> String {
    let last = collection.rsplit('/').next().unwrap_or(collection);
    let words: Vec<&str> = last.split(['_', ' ']).filter(|w| !w.is_empty()).collect();
    let words = if words.first().is_some_and(|w| w.eq_ignore_ascii_case("the")) { &words[1..] } else { &words[..] };
    words.join(" ")
}

/// The SoundFonts under `roots`, each with the root it was found under.
fn fonts_in(roots: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    fn walk(root: &Path, dir: &Path, linked: bool, depth: usize, w: &mut crate::setup::Walk, out: &mut Vec<(PathBuf, PathBuf)>) {
        for (entry, folder, link) in w.entries(dir, linked) {
            let p = entry.path();
            if folder {
                if depth > 0 {
                    walk(root, &p, link, depth - 1, w, out);
                }
            } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sf2") || e.eq_ignore_ascii_case("sf3")) {
                out.push((root.to_path_buf(), p));
            }
        }
    }
    let mut walker = crate::setup::Walk::new();
    let mut out = Vec::new();
    for root in roots {
        if root.is_file() {
            let parent = root.parent().map(Path::to_path_buf).unwrap_or_default();
            out.push((parent, root.clone()));
        } else {
            walk(root, root, false, 8, &mut walker, &mut out);
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out.dedup_by(|a, b| a.1 == b.1);
    out
}

/// A font saved twice, as it came and repaired ("(Original)" and "(Fixed)"): only the
/// repaired one counts.
fn superseded(file: &Path) -> bool {
    let name = file.to_string_lossy();
    name.contains("(Original)") && Path::new(&name.replace("(Original)", "(Fixed)")).exists()
}

/// What one font offers, before measuring: (instrument, candidate) pairs, and its kits.
fn offers(root: &Path, file: &Path) -> (Vec<(&'static str, Candidate)>, Vec<Kit>) {
    let shown = crate::setup::tilde(file);
    // A song names a sound in quotes, on one line.
    if !crate::setup::nameable(&shown) {
        return (Vec::new(), Vec::new());
    }
    let Ok(presets) = crate::soundfont::presets(file) else { return (Vec::new(), Vec::new()) };
    let at = |p: &Preset| format!("{}#{}:{}", shown, p.bank, p.program);
    let mut found = Vec::new();
    let mut kits = Vec::new();
    if is_gm_bank(&presets) {
        let collection = stem(file);
        for (name, program) in crate::compose::fonts::PROGRAMS.iter() {
            if let Some(p) = presets.iter().find(|p| p.bank == 0 && p.program == *program) {
                found.push((*name, Candidate { path: at(p), collection: collection.clone(), gm: true, tune: 0, roots: 0 }));
            }
        }
        for p in presets.iter().filter(|p| p.bank == 128) {
            kits.push(Kit { path: at(p), collection: collection.clone(), program: p.program });
        }
        return (found, kits);
    }
    let collection = collection_of(root, file);
    // A font of one or a few presets is often named for what it holds, its presets not.
    let by_file = stem(file);
    let by_file = by_file.split('(').next().unwrap_or("").trim().to_string();
    for p in &presets {
        let inst = instrument_for(&p.name).or_else(|| if presets.len() <= 3 { instrument_for(&by_file) } else { None });
        if let Some(inst) = inst {
            found.push((inst, Candidate { path: at(p), collection: collection.clone(), gm: false, tune: 0, roots: 0 }));
        }
    }
    (found, kits)
}

/// Fewest keys a sound must cover to play compose's parts: two octaves.
const MIN_KEYS: i32 = 24;

/// Look through `roots` (folders, or single fonts) and make the map; `progress` hears
/// (done, total) as the candidates are measured.
pub fn scan(roots: &[PathBuf], progress: &(dyn Fn(usize, usize) + Sync)) -> SoundMap {
    let mut pending: Vec<(&'static str, Candidate)> = Vec::new();
    let mut kits = Vec::new();
    for (root, file) in fonts_in(roots) {
        if superseded(&file) {
            continue;
        }
        let (found, k) = offers(&root, &file);
        pending.extend(found);
        kits.extend(k);
    }
    // Measure on every core: a few thousand small fonts take a second or two.
    let total = pending.len();
    let done = std::sync::atomic::AtomicUsize::new(0);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(16);
    let measured: Vec<Option<(usize, i32)>> = {
        let results = std::sync::Mutex::new(vec![None; total]);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= total {
                        break;
                    }
                    let path = crate::setup::expand_home(&pending[i].1.path);
                    let result = crate::analysis::measure_instrument(&path).ok().filter(|m| m.hi - m.lo + 1 >= MIN_KEYS).map(|m| {
                        // Off by more than a few cents: retune it, within what `tune` takes.
                        let tune = m.cents.filter(|c| c.abs() >= 6.0).map(|c| (-c).round().clamp(-100.0, 100.0) as i32).unwrap_or(0);
                        (m.roots, tune)
                    });
                    results.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[i] = result;
                    let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                    progress(n, total);
                });
            }
        });
        results.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let mut map = SoundMap { kits, folders: roots.iter().map(|r| crate::setup::tilde(r)).collect(), ..SoundMap::default() };
    for ((inst, mut candidate), result) in pending.into_iter().zip(measured) {
        if let Some((roots, tune)) = result {
            candidate.roots = roots;
            candidate.tune = tune;
            map.instruments.entry(inst.to_string()).or_default().push(candidate);
        }
    }
    for list in map.instruments.values_mut() {
        list.sort_by(|a, b| b.roots.cmp(&a.roots).then_with(|| a.path.cmp(&b.path)));
    }
    map
}

impl SoundMap {
    pub fn to_json(&self) -> Value {
        let instruments: serde_json::Map<String, Value> = self
            .instruments
            .iter()
            .map(|(name, list)| {
                let list: Vec<Value> = list
                    .iter()
                    .map(|c| json!({"path": c.path, "collection": c.collection, "gm": c.gm, "tune": c.tune, "roots": c.roots}))
                    .collect();
                (name.clone(), Value::Array(list))
            })
            .collect();
        let kits: Vec<Value> =
            self.kits.iter().map(|k| json!({"path": k.path, "collection": k.collection, "program": k.program})).collect();
        json!({
            "about": "salt's sound map: which of your SoundFonts play each instrument in composed music. \
                      Pin an instrument to one sound in \"pins\" ({\"harp\": \"~/path/Harp.sf2#0:0\"}), \
                      or leave sounds out with \"bans\" (paths, or collection names). `salt-lang setup map` rescans and keeps both.",
            "folders": self.folders,
            "pins": self.pins,
            "bans": self.bans,
            "instruments": instruments,
            "kits": kits,
        })
    }

    pub fn from_json(v: &Value) -> SoundMap {
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        let instruments = v["instruments"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(name, list)| {
                        let list = list
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter(|c| c["path"].is_string())
                                    .map(|c| Candidate {
                                        path: s(&c["path"]),
                                        collection: s(&c["collection"]),
                                        gm: c["gm"].as_bool().unwrap_or(false),
                                        tune: c["tune"].as_i64().unwrap_or(0).clamp(-100, 100) as i32,
                                        roots: c["roots"].as_u64().unwrap_or(0) as usize,
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        (name.clone(), list)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let kits = v["kits"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|k| k["path"].is_string())
                    .map(|k| Kit {
                        path: s(&k["path"]),
                        collection: s(&k["collection"]),
                        program: k["program"].as_u64().unwrap_or(0) as u16,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let pins = v["pins"]
            .as_object()
            .map(|o| o.iter().filter(|(_, p)| p.is_string()).map(|(k, p)| (k.clone(), s(p))).collect())
            .unwrap_or_default();
        let bans = v["bans"].as_array().map(|a| a.iter().filter_map(|b| b.as_str().map(String::from)).collect()).unwrap_or_default();
        let folders = v["folders"].as_array().map(|a| a.iter().filter_map(|b| b.as_str().map(String::from)).collect()).unwrap_or_default();
        SoundMap { instruments, kits, pins, bans, folders }
    }

    /// The palettes, each with how many instruments it plays, most first.
    pub fn collections(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> =
            per_collection(self.instruments.values()).into_iter().map(|(c, n)| (c.to_string(), n)).collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out
    }

    /// What the map holds, in a few lines.
    pub fn summary(&self) -> String {
        let total = crate::compose::fonts::PROGRAMS.len();
        let sounds: usize = self.instruments.values().map(Vec::len).sum();
        let missing: Vec<&str> =
            crate::compose::fonts::PROGRAMS.iter().map(|(n, _)| *n).filter(|n| !self.instruments.contains_key(*n)).collect();
        let collections = self.collections();
        let shown: Vec<String> = collections.iter().take(12).map(|(c, n)| format!("{} ({})", c, n)).collect();
        let mut out = format!(
            "{} sounds for {} of the {} instruments compose writes, and {} drum kits, in {} palettes.\n",
            sounds,
            self.instruments.len(),
            total,
            self.kits.len(),
            collections.len()
        );
        out.push_str(&format!(
            "Palettes, by instruments they play: {}{}.\n",
            shown.join(", "),
            if collections.len() > 12 { ", ..." } else { "" }
        ));
        if !missing.is_empty() {
            out.push_str(&format!("None of your fonts plays: {} (the shippable set plays those).\n", missing.join(", ")));
        }
        out
    }

    /// Whether a sound (its path and palette) is banned: by its path, or its palette's
    /// name as the scan prints it or as songs show it.
    fn banned(&self, path: &str, collection: &str) -> bool {
        self.bans.iter().any(|b| *b == path || *b == collection || *b == display_name(collection))
    }
}

/// Each palette with how many of `lists` (one per instrument) have a sound in it.
fn per_collection<'a>(lists: impl IntoIterator<Item = impl IntoIterator<Item = &'a Candidate>>) -> BTreeMap<&'a str, usize> {
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for list in lists {
        let mut seen: Vec<&str> = list.into_iter().map(|c| c.collection.as_str()).collect();
        seen.sort_unstable();
        seen.dedup();
        for c in seen {
            *count.entry(c).or_default() += 1;
        }
    }
    count
}

/// The saved map, if there is one and it reads.
pub fn load() -> Option<SoundMap> {
    load_at(&map_path())
}

/// The map saved at `file`, if there is one and it reads.
pub(crate) fn load_at(file: &Path) -> Option<SoundMap> {
    read_at(file).ok().flatten()
}

/// The map saved at `file`: `None` when there is none, an error when it does not read.
pub(crate) fn read_at(file: &Path) -> Result<Option<SoundMap>, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("The sound map {} cannot be read ({})", file.display(), e)),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(v) if v.is_object() => Ok(Some(SoundMap::from_json(&v))),
        Ok(_) => Err(format!("The sound map {} is not a JSON object", file.display())),
        Err(e) => Err(format!("The sound map {} is not valid JSON ({})", file.display(), e)),
    }
}

/// Scan the user's SoundFont folders (and the SoundFont linked in setup) and save the
/// map, keeping the pins and bans of the last one. "none" deletes the map.
pub fn make(arg: Option<&str>, progress: &(dyn Fn(usize, usize) + Sync)) -> Result<String, String> {
    make_at(&map_path(), arg, crate::setup::soundfont(), progress)
}

/// [`make`] saving to `file`, with `linked` (the linked SoundFont) scanned too.
fn make_at(file: &Path, arg: Option<&str>, linked: Option<PathBuf>, progress: &(dyn Fn(usize, usize) + Sync)) -> Result<String, String> {
    if matches!(arg.map(str::trim), Some("none" | "off")) {
        return match std::fs::remove_file(file) {
            Ok(()) => Ok(format!("Removed the sound map ({}): composed music plays on the shippable set again.", file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("There is no sound map.".to_string()),
            Err(e) => Err(format!("Cannot remove {}: {}", file.display(), e)),
        };
    }
    // A map that does not read holds pins and bans a rescan would lose.
    let old = read_at(file).map_err(|e| format!("{}: fix or remove it before rescanning, so its pins and bans are not lost", e))?;
    let mut roots: Vec<PathBuf> = match arg.map(str::trim).filter(|a| !a.is_empty()) {
        Some(folder) => {
            let folder = crate::setup::expand_home(folder);
            let folder = std::path::absolute(&folder).unwrap_or(folder);
            if !folder.exists() {
                return Err(format!("{} is not here: name a folder of SoundFonts, or one .sf2 or .sf3", folder.display()));
            }
            vec![folder]
        }
        None => crate::setup::own_folders().into_iter().filter(|f| f.exists()).collect(),
    };
    if let Some(font) = linked {
        if !roots.iter().any(|r| font.starts_with(r)) {
            roots.push(font);
        }
    }
    if roots.is_empty() {
        return Err("No SoundFont folders here: put your .sf2 files in ~/Documents/soundfonts or ~/Music/Samples, or name a folder".into());
    }
    let mut map = scan(&roots, progress);
    if map.instruments.is_empty() && map.kits.is_empty() {
        return Err(format!(
            "None of the SoundFonts in {} plays an instrument compose writes (by General MIDI program or by name)",
            map.folders.join(", ")
        ));
    }
    if let Some(old) = old {
        map.pins = old.pins;
        map.bans = old.bans;
    }
    let text = serde_json::to_string_pretty(&map.to_json()).unwrap_or_default();
    crate::setup::write_atomic(file, &text)?;
    Ok(format!(
        "Saved the sound map to {}.\n{}Each composed song takes one palette for the instruments it has. Pin or ban sounds in that file; \
         `salt-lang setup map` again after adding fonts. Songs on it play only on this machine: never put them inside a game.",
        file.display(),
        map.summary()
    ))
}

/// A small seeded generator, so a song's palette follows from its seed.
struct Pick(u64);

impl Pick {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n.max(1) as u64) as usize
    }
}

/// How a song was dressed: the palette it took, and which instruments came from where.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dressed {
    pub source: String,
    pub palette: Option<String>,
    /// Instruments (and "drums") the palette plays.
    pub from_palette: Vec<String>,
    /// Instruments the user pinned to a sound.
    pub pinned: Vec<String>,
    /// Instruments other fonts play.
    pub from_others: Vec<String>,
}

/// `source`, a composed song, played on the map: one palette, chosen by `seed` among
/// those that play the song's instruments (the more they play, the likelier), for every
/// instrument it has; then a General MIDI bank; then any font; else the line stays.
/// Drums come from the palette's bank, else any bank's kit. A pinned instrument plays
/// its pin.
pub fn dress(source: &str, map: &SoundMap, seed: u64) -> Dressed {
    use crate::compose::fonts::{declared, Declared};
    let names: Vec<&str> = source
        .lines()
        .filter_map(|l| match declared(l)? {
            Declared::Instrument { name, .. } => Some(name),
            Declared::Drumkit { .. } => None,
        })
        .collect();
    let nameable = crate::setup::nameable;
    let usable = |inst: &str| -> Vec<&Candidate> {
        map.instruments
            .get(inst)
            .map(|l| l.iter().filter(|c| !map.banned(&c.path, &c.collection) && nameable(&c.path)).collect())
            .unwrap_or_default()
    };
    // Palettes and how many of this song's instruments each plays.
    let cover = per_collection(names.iter().map(|name| usable(name)));
    let mut pick = Pick(seed ^ 0x5A17_5A17);
    let weights: Vec<(&str, usize)> = cover.into_iter().collect();
    let total: usize = weights.iter().map(|(_, w)| w).sum();
    let palette = (total > 0).then(|| {
        let mut at = pick.below(total);
        weights
            .iter()
            .find(|(_, w)| {
                if at < *w {
                    true
                } else {
                    at -= w;
                    false
                }
            })
            .map(|(c, _)| c.to_string())
            .unwrap_or_default()
    });
    let mut out = Dressed { palette: palette.clone(), ..Dressed::default() };
    let mut text = String::with_capacity(source.len());
    for line in source.split_inclusive('\n') {
        let replaced = declared(line).and_then(|d| match d {
            Declared::Instrument { name, rest } => {
                // A pin a song cannot name (a `"` or a line break in it) is left alone.
                if let Some(pin) = map.pins.get(name).filter(|p| nameable(p)) {
                    out.pinned.push(name.to_string());
                    return Some(format!("instrument {:<11} = \"{}\"{}", name, pin, with_tune(rest, 0)));
                }
                let list = usable(name);
                let in_palette: Vec<&&Candidate> = list.iter().filter(|c| Some(&c.collection) == palette.as_ref()).collect();
                let (c, ours) = if in_palette.is_empty() {
                    (*list.iter().find(|c| c.gm).or(list.first())?, false)
                } else {
                    // Among the palette's best few, so one game's many harps all get heard.
                    let best = in_palette.len().min(3);
                    (*in_palette[pick.below(best)], true)
                };
                if ours {
                    out.from_palette.push(name.to_string());
                } else {
                    out.from_others.push(name.to_string());
                }
                Some(format!("instrument {:<11} = \"{}\"{}", name, c.path, with_tune(rest, c.tune)))
            }
            Declared::Drumkit { path, rest } => {
                let kit_name = path.rsplit_once('#').map(|(_, k)| k).unwrap_or("");
                let wanted = crate::compose::fonts::gm_kit(kit_name).unwrap_or(0);
                let kits: Vec<&Kit> = map.kits.iter().filter(|k| !map.banned(&k.path, &k.collection) && nameable(&k.path)).collect();
                let best = |from: &[&Kit]| -> Option<Kit> {
                    from.iter()
                        .find(|k| k.program == wanted)
                        .or_else(|| from.iter().find(|k| k.program == 0))
                        .or(from.first())
                        .map(|k| (*k).clone())
                };
                let own: Vec<&Kit> = kits.iter().copied().filter(|k| Some(&k.collection) == palette.as_ref()).collect();
                let (kit, ours) = match best(&own) {
                    Some(k) => (k, true),
                    None => (best(&kits)?, false),
                };
                if ours {
                    out.from_palette.push("drums".to_string());
                } else {
                    out.from_others.push("drums".to_string());
                }
                Some(format!("drumkit \"{}\"{}", kit.path, rest))
            }
        });
        text.push_str(&replaced.unwrap_or_else(|| line.to_string()));
    }
    out.source = text;
    out
}

/// `or fallback ...` with `tune N` after the fallback (replacing a tune already there).
fn with_tune(after: &str, tune: i32) -> String {
    let (body, line_end) = match after.strip_suffix('\n') {
        Some(b) => (b, "\n"),
        None => (after, ""),
    };
    let mut words: Vec<&str> = body.split(' ').collect();
    // Drop a tune already given: the sound is new.
    if let Some(i) = words.iter().position(|w| *w == "tune") {
        words.drain(i..(i + 2).min(words.len()));
    }
    let text = format!("tune {:+}", tune);
    if tune != 0 {
        // After `or fallback` when there is one, so the line still reads as salt.
        let at = words.iter().position(|w| *w == "or").map(|i| (i + 2).min(words.len())).unwrap_or(words.len());
        words.insert(at, &text);
    }
    format!("{}{}", words.join(" "), line_end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_find_the_instrument_they_hold() {
        assert_eq!(instrument_for("Harp (Cave of Remembrance)"), Some("harp"));
        assert_eq!(instrument_for("Honky-Tonk Piano"), Some("honkytonk"));
        assert_eq!(instrument_for("Grand Piano"), Some("grand"));
        assert_eq!(instrument_for("Pizz. Strings"), None);
        assert_eq!(instrument_for("Bassoon+Strings"), None);
        assert_eq!(instrument_for("Strings+ 2"), Some("strings"));
        assert_eq!(instrument_for("Staccato Strings B"), Some("faststrings"));
        assert_eq!(instrument_for("Muted Trumpet"), Some("mutetrumpet"));
        assert_eq!(instrument_for("French Horn"), Some("horns"));
        assert_eq!(instrument_for("Choir Aah"), Some("choir"));
        // Phrases and effects are not instruments to play.
        assert_eq!(instrument_for("Harp Arpeggio"), None);
        assert_eq!(instrument_for("Drum Break A [128 BPM]"), None);
        assert_eq!(instrument_for("SFX Set A"), None);
        assert_eq!(instrument_for("Snare"), None);
        assert_eq!(instrument_for("Pizzicato Strings"), None);
        assert_eq!(instrument_for("Chord Pad"), None);
        // An exclusion starts a word: "chord" is no reason to leave out a harpsichord.
        assert_eq!(instrument_for("Harpsichord"), Some("harpsichord"));
        // A bass guitar is a bass.
        assert_eq!(instrument_for("Bass Guitar"), Some("fbass"));
        assert_eq!(instrument_for("Electric Bass Guitar"), Some("fbass"));
        assert_eq!(instrument_for("Fretless Bass Guitar"), Some("fretless"));
        assert_eq!(instrument_for("Acoustic Bass Guitar"), Some("upright"));
        assert_eq!(instrument_for("Nylon Guitar"), Some("guitar"));
        // An English horn is a reed, the oboe's kin, not a brass horn.
        assert_eq!(instrument_for("English Horn"), Some("oboe"));
    }

    #[test]
    fn a_palette_is_a_game_folder_or_a_loose_font() {
        let root = Path::new("/fonts");
        assert_eq!(collection_of(root, Path::new("/fonts/Archive/KH2/Kingdom Hearts II/Song/Harp (Song).sf2")), "Archive/KH2");
        assert_eq!(collection_of(root, Path::new("/fonts/dkc/Donkey Kong Country 2012.sf2")), "dkc");
        assert_eq!(collection_of(root, Path::new("/fonts/Earthbound.sf2")), "Earthbound");
        assert_eq!(display_name("Kingdom Hearts Font & MIDI Archive/KH2"), "KH2");
        assert_eq!(display_name("The_Ultimate_Earthbound_Soundfont__REMAKE_"), "Ultimate Earthbound Soundfont REMAKE");
    }

    fn candidate(path: &str, collection: &str, gm: bool, roots: usize, tune: i32) -> Candidate {
        Candidate { path: path.into(), collection: collection.into(), gm, tune, roots }
    }

    fn map() -> SoundMap {
        let mut m = SoundMap::default();
        m.instruments
            .insert("harp".into(), vec![candidate("~/kh/Harp.sf2#0:0", "KH2", false, 4, 13), candidate("~/gm.sf2#0:46", "GM", true, 8, 0)]);
        m.instruments.insert("flute".into(), vec![candidate("~/gm.sf2#0:73", "GM", true, 6, 0)]);
        m.kits.push(Kit { path: "~/gm.sf2#128:0".into(), collection: "GM".into(), program: 0 });
        m
    }

    const SONG: &str = "@salt 1\n\
                        instrument harp        = \"~/MSG.sf3#Harp\" or harp volume 0.8\n\
                        instrument flute       = \"~/MSG.sf3#Flute\" or flute\n\
                        instrument oboe        = \"~/MSG.sf3#Oboe\" or flute\n\
                        drumkit \"~/MSG.sf3#Jazz\"\n";

    #[test]
    fn a_song_takes_one_palette_and_fills_from_a_general_midi_bank() {
        let m = map();
        // Over many seeds both palettes come up; whichever it is, the song is consistent.
        let mut palettes = std::collections::BTreeSet::new();
        for seed in 0..40 {
            let d = dress(SONG, &m, seed);
            let palette = d.palette.clone().unwrap();
            palettes.insert(palette.clone());
            if palette == "KH2" {
                assert!(d.source.contains("instrument harp        = \"~/kh/Harp.sf2#0:0\" or harp tune +13 volume 0.8\n"), "{}", d.source);
                assert_eq!(d.from_palette, ["harp"]);
                assert_eq!(d.from_others, ["flute", "drums"]);
            } else {
                assert!(d.source.contains("instrument harp        = \"~/gm.sf2#0:46\" or harp volume 0.8\n"), "{}", d.source);
                assert_eq!(d.from_palette, ["harp", "flute", "drums"]);
            }
            // No font plays an oboe: it stays on the shippable set.
            assert!(d.source.contains("instrument oboe        = \"~/MSG.sf3#Oboe\" or flute\n"));
            assert!(d.source.contains("drumkit \"~/gm.sf2#128:0\"\n"));
        }
        assert_eq!(palettes.len(), 2, "{:?}", palettes);
    }

    #[test]
    fn pins_and_bans_are_kept() {
        let mut m = map();
        m.bans.push("GM".into());
        let d = dress(SONG, &m, 1);
        assert_eq!(d.palette.as_deref(), Some("KH2"));
        assert!(d.source.contains("instrument flute       = \"~/MSG.sf3#Flute\" or flute\n"), "{}", d.source);
        assert!(d.source.contains("drumkit \"~/MSG.sf3#Jazz\""), "a banned bank's kit is not used");
        m.pins.insert("flute".into(), "~/my/Flute.sf2#0:0".into());
        let d = dress(SONG, &m, 1);
        assert!(d.source.contains("instrument flute       = \"~/my/Flute.sf2#0:0\" or flute\n"), "{}", d.source);
        // A pin is told apart from the palette.
        assert_eq!(d.from_palette, ["harp"]);
        assert_eq!(d.pinned, ["flute"]);
        // A palette is banned by the name songs show for it too.
        let mut m = map();
        m.bans.push("KH2".into());
        m.instruments.get_mut("harp").unwrap()[0].collection = "Archive/KH2".into();
        for seed in 0..10 {
            assert_eq!(dress(SONG, &m, seed).palette.as_deref(), Some("GM"));
        }
    }

    #[test]
    fn a_pin_a_song_cannot_name_is_left_alone() {
        let mut m = SoundMap::default();
        m.pins.insert("flute".into(), "~/my \"best\" Flute.sf2#0:0".into());
        m.pins.insert("harp".into(), "~/my\nHarp.sf2#0:0".into());
        let d = dress(SONG, &m, 1);
        assert!(d.source.contains("instrument flute       = \"~/MSG.sf3#Flute\" or flute\n"), "{}", d.source);
        assert!(d.source.contains("instrument harp        = \"~/MSG.sf3#Harp\" or harp volume 0.8\n"), "{}", d.source);
        assert!(d.pinned.is_empty());
    }

    #[test]
    fn songs_on_pins_alone_say_so() {
        let mut m = SoundMap::default();
        m.pins.insert("flute".into(), "~/my/Flute.sf2#0:0".into());
        let d = dress(SONG, &m, 1);
        assert_eq!(d.palette, None);
        let local = crate::compose::LocalSounds {
            palette: None,
            from_palette: d.from_palette,
            pinned: d.pinned,
            from_others: d.from_others,
            mapped: true,
        };
        assert!(local.any());
        assert_eq!(local.describe(), "your pinned sounds for flute");
    }

    #[test]
    fn a_map_reads_back_as_it_was_saved() {
        let mut m = map();
        m.pins.insert("harp".into(), "~/x.sf2#0:0".into());
        m.bans.push("~/kh/Harp.sf2#0:0".into());
        m.folders.push("~/Documents/soundfonts".into());
        assert_eq!(SoundMap::from_json(&m.to_json()), m);
    }

    #[test]
    fn tune_goes_after_the_fallback() {
        assert_eq!(with_tune(" or harp volume 0.8\n", 13), " or harp tune +13 volume 0.8\n");
        assert_eq!(with_tune(" or harp tune -7\n", -20), " or harp tune -20\n");
        assert_eq!(with_tune(" or harp tune -7\n", 0), " or harp\n");
        assert_eq!(with_tune("\n", 5), " tune +5\n");
    }

    #[test]
    fn a_scan_finds_fonts_by_name_measures_them_and_keeps_pins() {
        let dir = std::env::temp_dir().join(format!("salt_soundmap_{}", std::process::id()));
        let game = dir.join("Archive/Game One/Song");
        std::fs::create_dir_all(&game).unwrap();
        // Its one preset is "Test Lead": the file name says what it holds.
        crate::soundfont::tests::tiny_soundfont(&game.join("Harp (Song).sf2"));
        crate::soundfont::tests::tiny_soundfont(&game.join("Flute (Original).sf2"));
        crate::soundfont::tests::tiny_soundfont(&game.join("Flute (Fixed).sf2"));
        crate::soundfont::tests::tiny_soundfont(&game.join("Drum Break (Song).sf2"));
        let file = dir.join("sounds.json");
        std::fs::write(&file, r#"{"pins": {"harp": "~/mine.sf2#0:0"}, "bans": ["X"]}"#).unwrap();
        // A font a song cannot name (a `"` in its path) is left out. Windows names hold no `"`.
        if cfg!(unix) {
            crate::soundfont::tests::tiny_soundfont(&game.join("Flute \"Bad\" (Song).sf2"));
        }
        // No linked font is taken in: the test does not depend on this machine's setup.
        let said = make_at(&file, Some(dir.to_str().unwrap()), None, &|_, _| {}).unwrap();
        assert!(said.contains("Saved the sound map"), "{}", said);
        let map = SoundMap::from_json(&serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap());
        let harp = &map.instruments["harp"];
        assert_eq!(harp.len(), 1);
        assert_eq!(harp[0].collection, "Archive/Game One");
        assert!(harp[0].path.ends_with("Harp (Song).sf2#0:5"), "{}", harp[0].path);
        let flute = &map.instruments["flute"];
        assert_eq!(flute.len(), 1, "the original is left for the fixed one");
        assert!(flute[0].path.contains("(Fixed)"));
        assert_eq!(map.instruments.len(), 2, "a drum break is no instrument");
        assert_eq!(map.pins["harp"], "~/mine.sf2#0:0");
        assert_eq!(map.bans, ["X"]);
        assert!(flute.iter().chain(harp).all(|c| !c.path.contains('"')));
        // A map that does not read is not scanned over: its pins and bans would be lost.
        std::fs::write(&file, r#"{"pins": {"harp": "~/mine.sf2#0:0"},"#).unwrap();
        let err = make_at(&file, Some(dir.to_str().unwrap()), None, &|_, _| {}).unwrap_err();
        assert!(err.contains("not valid JSON") && err.contains("pins and bans"), "{}", err);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), r#"{"pins": {"harp": "~/mine.sf2#0:0"},"#);
        assert!(load_at(&file).is_none());
        assert!(make_at(&file, Some("none"), None, &|_, _| {}).unwrap().contains("Removed"));
        assert!(!file.exists());
        // A folder that is not there is named, not scanned.
        let err = make_at(&file, Some(dir.join("gone").to_str().unwrap()), None, &|_, _| {}).unwrap_err();
        assert!(err.contains("is not here"), "{}", err);
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn a_folder_named_from_here_is_kept_by_its_full_path() {
        let dir = std::env::temp_dir().join(format!("salt_soundmap_rel_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("fonts")).unwrap();
        crate::soundfont::tests::tiny_soundfont(&dir.join("fonts/Harp.sf2"));
        // The same folder, named from the current folder.
        let here = std::env::current_dir().unwrap();
        let up = "../".repeat(here.components().count() - 1);
        let relative = format!("{}{}", up, dir.join("fonts").to_str().unwrap().trim_start_matches('/'));
        let file = dir.join("sounds.json");
        make_at(&file, Some(&relative), None, &|_, _| {}).unwrap();
        let map = load_at(&file).unwrap();
        let full = |p: &str| p.starts_with('/') || p.starts_with("~/");
        assert!(map.folders.iter().all(|f| full(f)), "{:?}", map.folders);
        assert!(map.instruments["harp"].iter().all(|c| full(&c.path)), "{:?}", map.instruments);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
