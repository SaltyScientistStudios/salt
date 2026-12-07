//! Which samples salt uses: a one-time setup.
//!
//! Salt never ships samples. It can play instruments from libraries already on the
//! machine (Logic Pro's or GarageBand's), from free libraries it can download, and
//! from the user's own SFZ files or folders of samples. [`status`] reports what is
//! here; [`choose`] saves which sources to use (in `~/.config/salt/config.json`,
//! or `$SALT_CONFIG`); [`download`] fetches free libraries in the background.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

/// Where a free library comes from.
pub enum Fetch {
    /// A git repository at a tag or commit (fetched without its history).
    Git { repo: &'static str, git_ref: &'static str },
    /// Files, each saved into a subfolder; archives (.7z, .tar.xz, .zip) are unpacked there.
    Files(&'static [(&'static str, &'static str)]),
}

/// A free library salt can download.
pub struct FreeLibrary {
    pub id: &'static str,
    pub name: &'static str,
    pub folder: &'static str,
    pub fetch: Fetch,
    pub bytes: u64,
    pub license: &'static str,
    pub covers: &'static str,
    /// Whether its samples may go inside a game (played live by `salt::realtime`),
    /// not only into rendered music.
    pub ships: bool,
}

pub const FREE_LIBRARIES: [FreeLibrary; 4] = [
    FreeLibrary {
        id: "shippable",
        name: "the shippable set: FreePats and MuseScore_General",
        folder: "shippable",
        fetch: Fetch::Files(&[
            ("https://freepats.zenvoid.org/Piano/UprightPianoKW/UprightPianoKW-SF2-20220221.7z", "UprightPianoKW"),
            ("https://freepats.zenvoid.org/OrchestralStrings/ConcertHarp/ConcertHarp-SF2-20200702.tar.xz", "ConcertHarp"),
            ("https://freepats.zenvoid.org/Reed/Clarinet1/Clarinet-SF2-20190818.tar.xz", "Clarinet"),
            ("https://freepats.zenvoid.org/Guitar/SpanishClassicalGuitar/SpanishClassicalGuitar-SF2-20190618.7z", "SpanishClassicalGuitar"),
            ("https://ftp.osuosl.org/pub/musescore/soundfont/MuseScore_General/MuseScore_General.sf3", "MuseScore_General"),
            ("https://ftp.osuosl.org/pub/musescore/soundfont/MuseScore_General/MuseScore_General_License.md", "MuseScore_General"),
        ]),
        bytes: 140_000_000,
        license: "FreePats CC0; MuseScore_General MIT (put its license notice in the game's credits)",
        covers: "an upright piano, concert harp, clarinet and nylon guitar (FreePats), and a whole General MIDI set (strings, winds, brass, mallets, keys, basses, synths, drum kits) in 40 MB",
        ships: true,
    },
    FreeLibrary {
        id: "vsco",
        name: "VSCO 2 Community Edition",
        folder: "VSCO-2-CE",
        // Tag 1.1.0, pinned to its commit so the tag cannot be moved under salt.
        fetch: Fetch::Git { repo: "sgossner/VSCO-2-CE", git_ref: "28092772094b2d9f1148d84cea97f4545b8c687d" },
        bytes: 3_200_000_000,
        license: "CC0 (no conditions)",
        covers: "orchestra: string sections, woodwinds, brass, harp, timpani, mallets, percussion",
        ships: true,
    },
    FreeLibrary {
        id: "salamander",
        name: "Salamander Grand Piano",
        folder: "SalamanderGrandPiano",
        fetch: Fetch::Git { repo: "sfzinstruments/SalamanderGrandPiano", git_ref: "3382bf9496bba2486f5ab0de55a264d1dfc38404" },
        bytes: 750_000_000,
        license: "CC BY 3.0 (credit Alexander Holm)",
        covers: "a Yamaha grand piano, 16 velocity layers",
        ships: true,
    },
    FreeLibrary {
        id: "sonatina",
        name: "Sonatina Symphonic Orchestra",
        folder: "Sonatina",
        // Tag v4.0, pinned to its commit.
        fetch: Fetch::Git { repo: "peastman/sso", git_ref: "64a66eda18c5cc1039a56c902d0555df56742300" },
        bytes: 1_500_000_000,
        license: "CC Sampling Plus 1.0 (use in music freely; do not redistribute the samples commercially)",
        covers: "solo violin, viola and cello, choir, celesta, alto flute, more orchestra",
        ships: false,
    },
];

/// Where the free libraries live.
pub fn samples_root() -> PathBuf {
    std::env::var_os("SALT_SAMPLES").map(PathBuf::from).unwrap_or_else(|| home().join("Music/salt-samples"))
}

/// The user's home folder: `HOME`, or `USERPROFILE` on Windows (empty if neither is set).
pub(crate) fn home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}

/// `path` with the home folder shown as `~/`, the rest joined with `/` on every system,
/// so [`expand_home`] reads it back.
pub(crate) fn tilde(path: &Path) -> String {
    let home = home();
    match path.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => {
            let parts: Vec<String> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            format!("~/{}", parts.join("/"))
        }
        _ => path.to_string_lossy().into_owned(),
    }
}

/// `path` with a leading `~/` (on Windows also `~\`) taken as the home folder; a `~`
/// elsewhere is part of a name.
pub(crate) fn expand_home(path: &str) -> PathBuf {
    let rest = path.strip_prefix("~/").or_else(|| if cfg!(windows) { path.strip_prefix("~\\") } else { None });
    match rest {
        Some(rest) => home().join(rest),
        None => PathBuf::from(path),
    }
}

/// Whether a song can name `path` in quotes: no `"` and no line break in it.
pub(crate) fn nameable(path: &str) -> bool {
    !path.contains(['"', '\n', '\r'])
}

/// Write `text` to `path` whole or not at all: into a file beside it, then renamed into place.
pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {}", dir.display(), e))?;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // Each writer its own file: another thread or process may be writing the same one.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = path.with_file_name(format!(".{}.{}.{}.tmp", name, std::process::id(), n));
    let written = std::fs::write(&temp, text).and_then(|()| std::fs::rename(&temp, path));
    written.map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("Cannot write {}: {}", path.display(), e)
    })
}

pub(crate) fn config_path() -> PathBuf {
    std::env::var_os("SALT_CONFIG").map(PathBuf::from).unwrap_or_else(|| home().join(".config/salt/config.json"))
}

/// The user's own instrument catalog (`catalog.json` beside the config).
pub fn catalog_path() -> PathBuf {
    config_path().with_file_name("catalog.json")
}

/// Logic Pro's sound library bundles: Logic 11 keeps its library in
/// `~/Music/Logic Pro Library.bundle`, and it can be moved to another drive
/// (`$SALT_LOGIC_LIBRARY` names one anywhere).
pub fn logic_bundles() -> Vec<PathBuf> {
    let mut bundles: Vec<PathBuf> = std::env::var_os("SALT_LOGIC_LIBRARY").map(PathBuf::from).into_iter().collect();
    bundles.push(home().join("Music/Logic Pro Library.bundle"));
    if let Ok(volumes) = std::fs::read_dir("/Volumes") {
        for volume in volumes.flatten() {
            bundles.push(volume.path().join("Logic Pro Library.bundle"));
        }
    }
    bundles.retain(|b| b.is_dir());
    bundles
}

/// Folders of Logic Sampler instruments (.exs).
pub fn logic_folders() -> Vec<PathBuf> {
    let mut folders = vec![
        PathBuf::from("/Library/Application Support/Logic/Sampler Instruments"),
        home().join("Music/Audio Music Apps/Sampler Instruments"),
    ];
    folders.extend(logic_bundles().into_iter().map(|b| b.join("Plug-In Settings/Sampler")));
    folders
}

/// Folders where Logic keeps the samples its instruments play.
pub fn logic_sample_folders() -> Vec<PathBuf> {
    let mut folders =
        vec![PathBuf::from("/Library/Application Support/Logic/EXS Factory Samples"), home().join("Music/Audio Music Apps/Samples")];
    folders.extend(logic_bundles().into_iter().map(|b| b.join("Samples")));
    folders
}

/// Most entries one walk through folders of instruments or samples looks at: a link to `/`
/// inside a sample folder must not walk the whole disk. Logic's full library is well under this.
pub(crate) const WALK_BUDGET: usize = 1_000_000;

/// A walk through folders of instruments and samples, which are often downloaded, cloned or
/// unpacked from someone else's archive. Links are followed, to folders as well as files (a
/// library moved to another drive is often linked back), but a folder reached through a link
/// is not entered again once seen: a link to `.` or to a parent folder would otherwise loop,
/// each level multiplying the work. And a walk looks at no more than [`WALK_BUDGET`] entries.
pub(crate) struct Walk {
    seen: std::collections::HashSet<String>,
    left: usize,
}

impl Walk {
    pub(crate) fn new() -> Walk {
        Walk { seen: std::collections::HashSet::new(), left: WALK_BUDGET }
    }

    /// The entries of `dir`, each with whether it is a folder to walk into (following a link)
    /// and whether it is a link. `linked`: `dir` itself was reached through a link, so it is
    /// skipped if it was seen before. A folder is entered once more only by its own path (a
    /// real folder tree cannot loop), so a depth limit never hides what a link reached first.
    pub(crate) fn entries(&mut self, dir: &Path, linked: bool) -> Vec<(std::fs::DirEntry, bool, bool)> {
        let new = self.seen.insert(crate::sampler::folder_identity(dir));
        if self.left == 0 || (linked && !new) {
            return Vec::new();
        }
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            if self.left == 0 {
                break;
            }
            self.left -= 1;
            let (folder, link) = match entry.file_type() {
                // Only Unix tells folders apart by device and inode, which is how a loop is seen.
                Ok(t) if t.is_symlink() => (cfg!(unix) && entry.path().is_dir(), true),
                Ok(t) => (t.is_dir(), false),
                Err(_) => (false, false),
            };
            out.push((entry, folder, link));
        }
        out
    }
}

/// Logic's recorded rooms and halls (Space Designer impulse responses), for `room`.
pub fn logic_rooms() -> Vec<PathBuf> {
    let mut rooms = Vec::new();
    fn walk(dir: &Path, linked: bool, out: &mut Vec<PathBuf>, depth: usize, w: &mut Walk) {
        for (e, folder, link) in w.entries(dir, linked) {
            let p = e.path();
            if folder {
                if depth > 0 {
                    walk(&p, link, out, depth - 1, w);
                }
            } else if p
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| x.eq_ignore_ascii_case("sdir") || x.eq_ignore_ascii_case("aif") || x.eq_ignore_ascii_case("wav"))
            {
                out.push(p);
            }
        }
    }
    let mut w = Walk::new();
    for bundle in logic_bundles() {
        walk(&bundle.join("Impulse Responses"), false, &mut rooms, 4, &mut w);
    }
    rooms.sort();
    rooms
}

pub fn garageband_folders() -> Vec<PathBuf> {
    vec![PathBuf::from("/Library/Application Support/GarageBand/Instrument Library/Sampler/Sampler Instruments")]
}

/// Folders searched for the user's own instruments: SFZ files, folders of samples
/// and SoundFonts (macOS keeps SoundFonts in ~/Library/Audio/Sounds/Banks; Linux
/// distributions install them in /usr/share/sounds/sf2 or /usr/share/soundfonts).
pub fn own_folders() -> Vec<PathBuf> {
    let home = home();
    let mut folders = vec![
        home.join("Music/Samples"),
        home.join("Samples"),
        home.join("Documents/soundfonts"),
        home.join("Documents/SoundFonts"),
        home.join("Library/Audio/Sounds/Banks"),
    ];
    if cfg!(target_os = "linux") {
        folders.extend(
            ["/usr/share/sounds/sf2", "/usr/share/soundfonts", "/usr/share/sounds/sfz", "/usr/local/share/soundfonts"].map(PathBuf::from),
        );
        folders.extend([home.join(".local/share/soundfonts"), home.join(".local/share/sounds/sf2"), home.join(".sfz")]);
    }
    if cfg!(windows) {
        folders.push(PathBuf::from("C:/soundfonts"));
    }
    distinct(folders)
}

/// Each folder once (on a case-insensitive disk, ~/Documents/soundfonts and
/// ~/Documents/SoundFonts are one folder).
fn distinct(folders: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    folders.into_iter().filter(|p| seen.insert(crate::sampler::folder_identity(p))).collect()
}

/// Ableton Live's libraries: the User Library, installed Packs, and the Core Library
/// inside the app. Salt plays the Sampler and Simpler presets in them.
pub fn ableton_folders() -> Vec<PathBuf> {
    let home = home();
    let mut folders = Vec::new();
    for base in [home.join("Music/Ableton"), home.join("Documents/Ableton")] {
        folders.push(base.join("User Library"));
        folders.push(base.join("Factory Packs"));
    }
    // Live's own Core Library, in each installed version (looked up once: this is asked for
    // every instrument found).
    static INSTALLS: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    let installs = INSTALLS.get_or_init(|| {
        let resources: Vec<PathBuf> = if cfg!(windows) {
            std::fs::read_dir("C:/ProgramData/Ableton").into_iter().flatten().flatten().map(|e| e.path().join("Resources")).collect()
        } else {
            std::fs::read_dir("/Applications")
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("Ableton Live"))
                .map(|e| e.path().join("Contents/App-Resources"))
                .collect()
        };
        resources.into_iter().map(|r| r.join("Core Library")).collect()
    });
    folders.extend(installs.iter().cloned());
    distinct(folders)
}

/// Where Decent Sampler libraries usually are (Pianobook's and others' free instruments).
pub fn decent_sampler_folders() -> Vec<PathBuf> {
    let home = home();
    distinct(
        [
            "Documents/Decent Sampler",
            "Documents/Decent Sampler Libraries",
            "Music/Decent Sampler",
            "Music/Decent Sampler Libraries",
            "Documents/Pianobook",
        ]
        .into_iter()
        .map(|f| home.join(f))
        .collect(),
    )
}

/// The saved choice: which sources to use ("logic", "garageband", a free library
/// id, "own", or only "builtin").
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub sources: Vec<String>,
}

pub fn config() -> Option<Config> {
    let settings = settings_in(&config_path()).ok()??;
    let sources = settings.get("sources")?.as_array()?.iter().filter_map(|v| v.as_str().map(String::from)).collect();
    Some(Config { sources })
}

/// The settings in a config file: `None` when there is no file (or it is empty), an error
/// when it is not a JSON object.
fn settings_in(path: &Path) -> Result<Option<serde_json::Map<String, serde_json::Value>>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Cannot read {}: {}", path.display(), e)),
    };
    if text.trim().is_empty() {
        return Ok(None);
    }
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(serde_json::Value::Object(settings)) => Ok(Some(settings)),
        Ok(_) => Err(format!("{} is not a JSON object", path.display())),
        Err(e) => Err(format!("{} is not valid JSON ({})", path.display(), e)),
    }
}

/// Whether a source is in use: chosen, or (before any setup) installed.
pub fn uses(source: &str) -> bool {
    match config() {
        Some(c) => c.sources.iter().any(|s| s == source),
        None => true,
    }
}

/// Whether sampled instruments are wanted at all (false when only built-in sounds were chosen).
pub fn samples_wanted() -> bool {
    config().is_none_or(|c| c.sources.iter().any(|s| s != "builtin"))
}

/// Which source an instrument file comes from.
pub fn source_of(path: &Path) -> &'static str {
    let text = path.to_string_lossy().replace('\\', "/");
    let ext = crate::soundfont::split(path).0.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "adv" || ext == "adg" || ableton_folders().iter().any(|f| path.starts_with(f)) {
        return "ableton";
    }
    if ext == "dspreset" || decent_sampler_folders().iter().any(|f| path.starts_with(f)) {
        return "decentsampler";
    }
    if logic_folders().iter().any(|f| path.starts_with(f)) || text.contains("/Logic/") || text.contains("Logic Pro Library.bundle") {
        return "logic";
    }
    if garageband_folders().iter().any(|f| path.starts_with(f)) || text.contains("/GarageBand/") {
        return "garageband";
    }
    let root = samples_root();
    for lib in FREE_LIBRARIES.iter() {
        if path.starts_with(root.join(lib.folder)) || text.contains(&format!("/{}/", lib.folder)) {
            return lib.id;
        }
    }
    "own"
}

/// Whether an instrument file may go inside a game (its library's license allows
/// handing out the samples themselves, not only music made with them).
pub fn ships(path: &Path) -> bool {
    let source = source_of(path);
    FREE_LIBRARIES.iter().any(|l| l.id == source && l.ships)
}

struct Found {
    instruments: usize,
    bytes: u64,
}

fn scan(folders: &[PathBuf], extensions: &[&str]) -> Found {
    let mut found = Found { instruments: 0, bytes: 0 };
    fn walk(dir: &Path, linked: bool, extensions: &[&str], found: &mut Found, depth: usize, w: &mut Walk) {
        for (entry, folder, link) in w.entries(dir, linked) {
            let path = entry.path();
            if folder {
                if depth > 0 {
                    walk(&path, link, extensions, found, depth - 1, w);
                }
            } else {
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                if extensions.contains(&ext.as_str()) {
                    found.instruments += 1;
                }
                found.bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    let mut w = Walk::new();
    for folder in folders {
        walk(folder, false, extensions, &mut found, 8, &mut w);
    }
    found
}

fn reason_installed() -> bool {
    let apps = std::fs::read_dir("/Applications")
        .map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("Reason")))
        .unwrap_or(false);
    apps || ["/Library/Application Support/Reason Studios", "/Library/Application Support/Propellerhead Software"]
        .iter()
        .any(|p| Path::new(p).exists())
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

fn gb(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else {
        format!("{:.0} MB", bytes as f64 / 1e6)
    }
}

/// What is installed, what is in use, and what can be downloaded.
pub fn status() -> String {
    let config = config();
    let in_use = |id: &str| match &config {
        Some(c) => {
            if c.sources.iter().any(|s| s == id) {
                "in use"
            } else {
                "not in use"
            }
        }
        None => "not chosen yet",
    };
    let mut out = String::new();
    match &config {
        Some(c) => out.push_str(&format!("Sample sources in use: {}\n\n", c.sources.join(", "))),
        None => out.push_str("Samples are not set up yet. Ask the user which of these to use (and whether to download the free libraries), then call setup_samples with action \"choose\".\n\n"),
    }

    let logic = scan(&logic_folders(), &["exs"]);
    let logic_bytes = scan(&logic_sample_folders(), &[]).bytes + logic.bytes;
    if logic.instruments > 0 {
        out.push_str(&format!(
            "- logic: Logic Pro's library, {} instruments ({} of samples), {}.\n",
            logic.instruments,
            gb(logic_bytes),
            in_use("logic")
        ));
        out.push_str("    Logic's browser lists thousands of patches, but most are its synthesizers and modelled instruments\n    (Alchemy, Retro Synth, ES2, Sculpture, the B3 organ, Mellotron, Studio Bass) and stacks of them: those\n    run only inside Logic. Salt plays Logic's Sampler instruments (.exs), the sampled pianos, guitars,\n    basses, mallets, orchestra and drum kits. A favourite Logic sound can be recorded into a Sampler\n    instrument with Logic's Auto Sampler; salt finds it in ~/Music/Audio Music Apps/Sampler Instruments.\n");
        let rooms = logic_rooms().len();
        if rooms > 0 {
            out.push_str(&format!("    Also {} recorded rooms (halls, churches, chambers, plates) for `room \"name\"`.\n", rooms));
        }
        if logic.instruments < 300 {
            out.push_str("    Only Logic's essential sounds are installed. The full library is free with Logic Pro and much richer\n    (orchestra, pianos, guitars, basses): in Logic, Settings > Sound Library > Download All Available Sounds\n    (about 72 GB), or pick packs there. Salt finds them automatically afterwards.\n");
        }
    } else {
        out.push_str(
            "- logic: Logic Pro's library is not installed (Logic Pro owners can use it: it stays on this Mac, salt never ships it).\n",
        );
    }
    let garageband = scan(&garageband_folders(), &["exs"]);
    let garageband_bytes =
        scan(&[PathBuf::from("/Library/Application Support/GarageBand/Instrument Library/Sampler/Sampler Files")], &[]).bytes;
    if garageband.instruments > 0 {
        out.push_str(&format!(
            "- garageband: GarageBand's library, {} instruments ({} of samples), {}. Logic's library covers these.\n",
            garageband.instruments,
            gb(garageband_bytes),
            in_use("garageband")
        ));
    }
    if reason_installed() {
        out.push_str("- reason: Reason is installed, but its sounds are packed in ReFills (.rfl), a format salt cannot open.\n    Samples exported from Reason as WAV files (one per note, named like \"Cello C3.wav\") work as a folder instrument.\n");
    }
    let root = samples_root();
    let downloads = downloads();
    for lib in FREE_LIBRARIES.iter() {
        let folder = root.join(lib.folder);
        let done = folder.join(".salt-fetched").exists() || (folder.exists() && !downloads.contains_key(lib.id));
        let state = match downloads.get(lib.id) {
            Some(Download::Running) => {
                let have = scan(std::slice::from_ref(&folder), &[]).bytes;
                format!("downloading, {} of about {}", gb(have), gb(lib.bytes))
            }
            Some(Download::Failed(e)) => format!("download failed: {}", e),
            Some(Download::Done) => format!("downloaded, {}", in_use(lib.id)),
            None if done => format!("installed, {}", in_use(lib.id)),
            None => format!("not downloaded (about {})", gb(lib.bytes)),
        };
        let ships = if lib.ships { "may ship inside a game" } else { "rendered music only, never inside a game" };
        out.push_str(&format!("- {}: {}, free ({}; {}): {}. {}.\n", lib.id, lib.name, lib.license, ships, lib.covers, capitalize(&state)));
    }
    // Presets kept in your own folders count with their sampler, so they are listed here too.
    let with_own = |folders: Vec<PathBuf>, source: &str| -> Vec<PathBuf> {
        let mut found = crate::sampler::instruments_in(&[folders, own_folders()].concat());
        found.retain(|p| source_of(p) == source);
        found.sort();
        found.dedup();
        found
    };
    let ableton = with_own(ableton_folders(), "ableton");
    if !ableton.is_empty() {
        out.push_str(&format!(
            "- ableton: Ableton Live's libraries, {} Sampler and Simpler instruments, {}.\n    Live's synths (Wavetable, Operator, Drift) and Drum Racks run only inside Live.\n",
            ableton.len(),
            in_use("ableton")
        ));
    }
    let decent = with_own(decent_sampler_folders(), "decentsampler");
    if !decent.is_empty() {
        out.push_str(&format!("- decentsampler: {} Decent Sampler instruments (.dspreset), {}.\n", decent.len(), in_use("decentsampler")));
    }
    let own = scan(&own_folders(), &["sfz", "exs", "sf2", "sf3"]);
    if own.instruments > 0 {
        let folders: Vec<String> = own_folders().iter().filter(|f| f.is_dir()).map(|f| tilde(f)).collect();
        out.push_str(&format!(
            "- own: {} SFZ/EXS instruments and SoundFonts (.sf2) in {}, {}.\n",
            own.instruments,
            folders.join(", "),
            in_use("own")
        ));
        if let Some(c) = config.as_ref().filter(|c| !c.sources.iter().any(|s| s == "own")) {
            let with: Vec<&str> = c.sources.iter().map(String::as_str).filter(|s| *s != "builtin").chain(["own"]).collect();
            out.push_str(&format!("    To offer them in the catalog and searches: `salt-lang setup use {}`.\n", with.join(",")));
        }
    } else {
        out.push_str("- own: put your own .sfz instruments, SoundFonts (.sf2) or folders of samples named by note (\"Piano C4.wav\"), in ~/Music/Samples or ~/Documents/soundfonts.\n");
    }
    let map_file = crate::soundmap::map_path();
    let map = crate::soundmap::read_at(&map_file);
    match &map {
        Ok(Some(map)) => out.push_str(&format!(
            "- map: composed music plays on your SoundFonts, one palette per song ({}). {} `salt-lang setup map` rescans.\n",
            tilde(&map_file),
            map.summary().replace('\n', " ").trim_end()
        )),
        Err(e) => out.push_str(&format!("- map: {}, so composed music does not use it: fix it, or remove it and rescan with `salt-lang setup map`.\n", e)),
        Ok(None) if own.instruments > 0 => out.push_str("- map: `salt-lang setup map` matches all your SoundFonts to the instruments composed music plays (compose_song, salt-lang mood), one palette per song.\n"),
        Ok(None) => {}
    }
    let mapped = matches!(map, Ok(Some(_)));
    match soundfont() {
        Some(font) if mapped => out.push_str(&format!(
            "- soundfont: {} is linked, but the sound map is used in place of it (the scan took its sounds in). `salt-lang setup map none` goes back to the font alone.\n",
            tilde(&font)
        )),
        Some(font) => {
            let (found, drums) = crate::soundfont::presets(&font).map(|p| crate::compose::fonts::coverage(&p)).unwrap_or_default();
            out.push_str(&format!("- soundfont: composed music plays on {}, linked. {}\n", tilde(&font), soundfont_report(&found, drums)));
        }
        None if mapped => {}
        None => out.push_str(
            "- soundfont: composed music (compose_song, salt-lang mood) plays on the shippable set. To hear it on a General MIDI SoundFont of your own, link it: `salt-lang setup soundfont <file.sf2>`.\n",
        ),
    }
    out.push_str("- builtin: salt's own synthesized sounds, always available (songs fall back to them when a sample is missing).\n");
    out.push_str("\nMusic a game plays live (salt::realtime::Player) carries its samples inside the game, so it may use only\nsources marked \"may ship\" (\"shippable\" is the small set made for this). Logic's and GarageBand's libraries,\nSonatina, sample CDs and your own SoundFonts stay on this machine: use them for music rendered to WAV,\nsuch as a menu theme. Never ship ripped game audio.\n");
    out.push_str("\nChoose with action \"choose\" and `sources`, e.g. [\"shippable\", \"logic\"]; download with action \"download\" and `sources` (ask the user first, saying the size).");
    out
}

/// Save which sources to use. Unknown names are an error; sources that are not
/// installed are allowed (they are being downloaded, or will be).
pub fn choose(sources: &[String]) -> Result<String, String> {
    let known: Vec<&str> = ["logic", "garageband", "ableton", "decentsampler", "own", "builtin"]
        .into_iter()
        .chain(FREE_LIBRARIES.iter().map(|l| l.id))
        .collect();
    if sources.is_empty() {
        return Err(format!("Name at least one source: {}", known.join(", ")));
    }
    for s in sources {
        if !known.contains(&s.as_str()) {
            return Err(format!("Unknown sample source '{}'. Sources: {}", s, known.join(", ")));
        }
    }
    let path = save_config(&config_path(), "sources", Some(serde_json::json!(sources)))?;
    Ok(format!("Saved to {}. Sample sources in use: {}.", path.display(), sources.join(", ")))
}

/// Set one setting in the config file (or remove it, with `None`), keeping the others.
/// A config file that does not read is refused, not replaced: it may hold other settings.
fn save_config(path: &Path, key: &str, value: Option<serde_json::Value>) -> Result<PathBuf, String> {
    let mut settings =
        settings_in(path).map_err(|e| format!("{}: fix or remove it first, so the settings in it are not lost", e))?.unwrap_or_default();
    match value {
        Some(v) => settings.insert(key.to_string(), v),
        None => settings.remove(key),
    };
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(settings)).unwrap();
    write_atomic(path, &text)?;
    Ok(path.to_path_buf())
}

/// The General MIDI SoundFont linked for composed music ([`link_soundfont`]), if it is
/// still there.
pub fn soundfont() -> Option<PathBuf> {
    soundfont_in(&config_path())
}

fn soundfont_in(config: &Path) -> Option<PathBuf> {
    let settings = settings_in(config).ok()??;
    let path = expand_home(settings.get("soundfont")?.as_str()?);
    path.is_file().then_some(path)
}

/// Play composed music (compose_song, `salt-lang mood`, the salt-music plugin) on a
/// General MIDI SoundFont of the user's: each instrument the font has comes from it,
/// the rest from the shippable set. "none" unlinks it. The font stays on this machine.
pub fn link_soundfont(path: &str) -> Result<String, String> {
    link_soundfont_in(&config_path(), path)
}

fn link_soundfont_in(config: &Path, path: &str) -> Result<String, String> {
    let path = path.trim();
    // The sound map lies beside the config, and wins over a linked font when it loads.
    let mapped = crate::soundmap::load_at(&crate::soundmap::map_beside(config)).is_some();
    if ["", "none", "off"].contains(&path) {
        let file = save_config(config, "soundfont", None)?;
        let now = if mapped { "the sound map" } else { "the shippable set" };
        return Ok(format!("Unlinked ({}): composed music plays on {}.", file.display(), now));
    }
    let font = expand_home(path);
    let font = std::path::absolute(&font).unwrap_or(font);
    let ext = font.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext != "sf2" && ext != "sf3" {
        return Err(format!("{} is not a SoundFont: link a .sf2 or .sf3 file", font.display()));
    }
    if !font.is_file() {
        return Err(format!("{} is not here", font.display()));
    }
    if !nameable(&font.to_string_lossy()) {
        return Err(format!(
            "{}: a song cannot name a path with a \" or a line break in it; rename the file or its folder",
            font.display()
        ));
    }
    let presets = crate::soundfont::presets(&font)?;
    let (found, drums) = crate::compose::fonts::coverage(&presets);
    if found.is_empty() && !drums {
        return Err(format!(
            "{} has no General MIDI presets (bank 0, programs 0 to 127, or drum kits in bank 128): composed songs could not use it",
            font.display()
        ));
    }
    let file = save_config(config, "soundfont", Some(serde_json::json!(tilde(&font))))?;
    let map = if mapped {
        "\nWhile there is a sound map it is used in place of this font: `salt-lang setup map` rescans to take the font in, `salt-lang setup map none` plays the font alone."
    } else {
        ""
    };
    Ok(format!("Linked {} ({}).\n{}{}", tilde(&font), file.display(), soundfont_report(&found, drums), map))
}

/// What a linked font plays in composed songs.
fn soundfont_report(found: &[(&str, String)], drums: bool) -> String {
    let total = crate::compose::fonts::PROGRAMS.len();
    let mut shown: Vec<String> = Vec::new();
    for (name, preset) in found {
        // Instruments sharing a program play the same preset: show it once.
        if !shown.iter().any(|s| s.ends_with(&format!("\"{}\"", preset))) {
            shown.push(format!("{} \"{}\"", name, preset));
        }
    }
    let shown = if shown.len() > 12 { format!("{}, ...", shown[..12].join(", ")) } else { shown.join(", ") };
    format!(
        "Composed music (compose_song, salt-lang mood) takes {} of its {} instruments{} from it: {}. The rest come from the shippable set.\n\
         Check that the presets are numbered as General MIDI (program 0 a piano, 24 a nylon guitar, 73 a flute): a font numbered its own way sounds wrong. \
         Songs on it play only on this machine: never put them inside a game.",
        found.len(),
        total,
        if drums { " and its drums" } else { "" },
        if shown.is_empty() { "drums only".to_string() } else { shown }
    )
}

#[derive(Debug, Clone)]
enum Download {
    Running,
    Done,
    Failed(String),
}

fn download_states() -> &'static Mutex<HashMap<String, Download>> {
    static STATES: OnceLock<Mutex<HashMap<String, Download>>> = OnceLock::new();
    STATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn downloads() -> HashMap<String, Download> {
    download_states().lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Start downloading free libraries in the background (with git); `status`
/// shows progress. Already installed libraries are skipped.
pub fn download(ids: &[String]) -> Result<String, String> {
    let mut started = Vec::new();
    let mut skipped = Vec::new();
    for id in ids {
        let lib = FREE_LIBRARIES.iter().find(|l| l.id == id).ok_or_else(|| {
            format!(
                "'{}' is not a free library salt can download. Free libraries: {}",
                id,
                FREE_LIBRARIES.iter().map(|l| l.id).collect::<Vec<_>>().join(", ")
            )
        })?;
        let folder = samples_root().join(lib.folder);
        if folder.join(".salt-fetched").exists() {
            skipped.push(lib.id);
            continue;
        }
        if matches!(download_states().lock().unwrap_or_else(PoisonError::into_inner).get(lib.id), Some(Download::Running)) {
            skipped.push(lib.id);
            continue;
        }
        if matches!(lib.fetch, Fetch::Git { .. }) && std::process::Command::new("git").arg("--version").output().is_err() {
            return Err("Downloading needs git, which is not installed (on a Mac: xcode-select --install)".to_string());
        }
        download_states().lock().unwrap_or_else(PoisonError::into_inner).insert(lib.id.to_string(), Download::Running);
        let id = lib.id.to_string();
        let fetch_from: &'static Fetch = &lib.fetch;
        std::thread::spawn(move || {
            let result = match fetch_from {
                Fetch::Git { repo, git_ref } => fetch(repo, git_ref, &folder),
                Fetch::Files(files) => fetch_files(files, &folder),
            };
            let state = match result {
                Ok(()) => Download::Done,
                Err(e) => Download::Failed(e),
            };
            download_states().lock().unwrap_or_else(PoisonError::into_inner).insert(id, state);
        });
        started.push(lib.id);
    }
    let mut out = String::new();
    if !started.is_empty() {
        out.push_str(&format!(
            "Downloading {} into {} in the background; setup_samples with action \"status\" shows progress.",
            started.join(", "),
            samples_root().display()
        ));
    }
    if !skipped.is_empty() {
        out.push_str(&format!(" Already installed or downloading: {}.", skipped.join(", ")));
    }
    Ok(out.trim().to_string())
}

fn fetch(repo: &str, git_ref: &str, folder: &Path) -> Result<(), String> {
    if let Some(parent) = folder.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if folder.exists() {
        // Not salt's (salt's own carry .salt-fetched): never delete what someone put there.
        return Err(format!("{} already exists; move it away to download it again", folder.display()));
    }
    // Clone beside the folder and move it into place when complete, so a failed attempt
    // leaves only salt's own leftovers behind.
    let partial = folder.with_extension("partial");
    if partial.exists() {
        std::fs::remove_dir_all(&partial).map_err(|e| format!("Cannot clear {}: {}", partial.display(), e))?;
    }
    // Fetching one ref works for a tag and for a commit, so a library can be pinned exactly.
    std::fs::create_dir_all(&partial).map_err(|e| e.to_string())?;
    let url = format!("https://github.com/{}.git", repo);
    for args in
        [vec!["init", "--quiet"], vec!["fetch", "--quiet", "--depth", "1", &url, git_ref], vec!["checkout", "--quiet", "FETCH_HEAD"]]
    {
        let output = std::process::Command::new("git").arg("-C").arg(&partial).args(&args).output().map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
    }
    // A library pinned to a commit must be exactly that commit (git checks every file
    // against it); a tag is taken as the server gives it.
    if git_ref.len() == 40 && git_ref.bytes().all(|b| b.is_ascii_hexdigit()) {
        let output =
            std::process::Command::new("git").arg("-C").arg(&partial).args(["rev-parse", "HEAD"]).output().map_err(|e| e.to_string())?;
        let got = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if got != git_ref {
            let _ = std::fs::remove_dir_all(&partial);
            return Err(format!("{} came back as commit {} instead of {}; salt did not keep it", repo, got, git_ref));
        }
    }
    // Keep only the samples: the git history would double the disk space.
    let _ = std::fs::remove_dir_all(partial.join(".git"));
    std::fs::write(partial.join(".salt-fetched"), format!("{} {}\n", repo, git_ref)).map_err(|e| e.to_string())?;
    std::fs::rename(&partial, folder).map_err(|e| format!("Cannot move {} into place: {}", partial.display(), e))
}

/// The SHA-256 of every file salt downloads, taken when it was added: a file that
/// changed on its server (or on the way) is not unpacked or used.
const DOWNLOAD_SHA256: &[(&str, &str)] = &[
    (
        "https://freepats.zenvoid.org/Piano/UprightPianoKW/UprightPianoKW-SF2-20220221.7z",
        "17c084c6e4205233dc49b34e4bc44a9b2d7c7a2c02b04729ecda77079b07c826",
    ),
    (
        "https://freepats.zenvoid.org/OrchestralStrings/ConcertHarp/ConcertHarp-SF2-20200702.tar.xz",
        "a328faa1996369154f20f960dde2e255b96e823574d5cf80eb9e7f00aed6a150",
    ),
    (
        "https://freepats.zenvoid.org/Reed/Clarinet1/Clarinet-SF2-20190818.tar.xz",
        "3f06aa4747cf52fb595d5778b147070a2a0213bcea331005e319d8b11d606a5e",
    ),
    (
        "https://freepats.zenvoid.org/Guitar/SpanishClassicalGuitar/SpanishClassicalGuitar-SF2-20190618.7z",
        "8c192f1fc640a553199a4a43a17ae12354a6a05e3d6aad79bd43b5d29314ff51",
    ),
    (
        "https://ftp.osuosl.org/pub/musescore/soundfont/MuseScore_General/MuseScore_General.sf3",
        "5b85b6c2c61d10b2b91cddd41efcce7b25cd31c8271d511c73afafbef20b6fa3",
    ),
    (
        "https://ftp.osuosl.org/pub/musescore/soundfont/MuseScore_General/MuseScore_General_License.md",
        "5ad8d737e13c7f01f5b9674872a82a92b4ba253603e8ed14b9db12293550b4b9",
    ),
];

/// Checks a downloaded file against its pinned SHA-256, and removes it if it differs.
/// Only local `file://` downloads (the tests) may go unpinned.
fn check_download(url: &str, file: &Path) -> Result<(), String> {
    let expected = DOWNLOAD_SHA256.iter().find(|(u, _)| *u == url).map(|(_, h)| *h);
    let Some(expected) = expected else {
        if url.starts_with("file://") {
            return Ok(());
        }
        let _ = std::fs::remove_file(file);
        return Err(format!("{} has no known checksum; salt downloads only files it can check", url));
    };
    let got = sha256_file(file).map_err(|e| format!("Cannot read {}: {}", file.display(), e))?;
    if got != expected {
        let _ = std::fs::remove_file(file);
        return Err(format!(
            "{} is not the file salt expects (SHA-256 {} instead of {}): it may have changed on the server; salt did not keep it",
            url, got, expected
        ));
    }
    Ok(())
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher.finish().iter().map(|b| format!("{:02x}", b)).collect())
}

/// SHA-256 (FIPS 180-4), small and dependency-free.
struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    filled: usize,
    length: u64,
}

impl Sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be,
        0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa,
        0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85,
        0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3,
        0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f,
        0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    fn new() -> Sha256 {
        Sha256 {
            state: [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19],
            block: [0; 64],
            filled: 0,
            length: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.length = self.length.wrapping_add(data.len() as u64);
        while !data.is_empty() {
            let take = (64 - self.filled).min(data.len());
            self.block[self.filled..self.filled + take].copy_from_slice(&data[..take]);
            self.filled += take;
            data = &data[take..];
            if self.filled == 64 {
                self.compress();
                self.filled = 0;
            }
        }
    }

    fn compress(&mut self) {
        let mut w = [0u32; 64];
        for (w, word) in w.iter_mut().zip(self.block.as_chunks::<4>().0) {
            *w = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for (k, w) in Self::K.iter().zip(w) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(*k).wrapping_add(w);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (s, v) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *s = s.wrapping_add(v);
        }
    }

    fn finish(mut self) -> [u8; 32] {
        let bits = self.length.wrapping_mul(8);
        self.update(&[0x80]);
        while self.filled != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_be_bytes());
        let mut out = [0u8; 32];
        for (chunk, s) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.state) {
            *chunk = s.to_be_bytes();
        }
        out
    }
}

/// What a program on the PATH is, for unpacking: libarchive's `bsdtar` (macOS's `tar`), GNU tar,
/// 7-Zip, or nothing by that name.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Unpacker {
    Bsdtar,
    OtherTar,
    SevenZip,
    Missing,
}

fn on_path(program: &str) -> Unpacker {
    let run = |arg: &str| std::process::Command::new(program).arg(arg).output().ok();
    if program.contains("tar") {
        match run("--version") {
            Some(o) if String::from_utf8_lossy(&o.stdout).contains("bsdtar") => Unpacker::Bsdtar,
            Some(_) => Unpacker::OtherTar,
            None => Unpacker::Missing,
        }
    } else {
        // `7z i` lists what 7-Zip supports.
        match run("i") {
            Some(o) if o.status.success() => Unpacker::SevenZip,
            _ => Unpacker::Missing,
        }
    }
}

/// The command that unpacks `file` into `dir`. Every `tar` reads .tar.xz and .tar.gz, but only
/// libarchive's bsdtar (macOS's `tar`) also reads .7z and .zip; GNU tar, the usual `tar` on
/// Linux, does not, so for those `bsdtar` or 7-Zip is used when the PATH has one. `find` says
/// what a program on the PATH is.
fn unpack_command(file: &Path, dir: &Path, find: &dyn Fn(&str) -> Unpacker) -> Result<std::process::Command, String> {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tarball = name.ends_with(".tar.xz") || name.ends_with(".tar.gz");
    let tar = |program: &str| {
        let mut c = std::process::Command::new(program);
        c.arg("-xf").arg(file).arg("-C").arg(dir);
        c
    };
    match find("tar") {
        Unpacker::Bsdtar => return Ok(tar("tar")),
        Unpacker::OtherTar if tarball => return Ok(tar("tar")),
        _ => {}
    }
    if find("bsdtar") == Unpacker::Bsdtar {
        return Ok(tar("bsdtar"));
    }
    for seven in ["7zz", "7z", "7za"] {
        if find(seven) == Unpacker::SevenZip {
            let mut out = std::ffi::OsString::from("-o");
            out.push(dir);
            let mut c = std::process::Command::new(seven);
            c.arg("x").arg("-y").arg(out).arg(file);
            return Ok(c);
        }
    }
    if tarball {
        return Err(format!("Cannot unpack {}: it needs tar, which is not on the PATH", name));
    }
    Err(format!(
        "Cannot unpack {}: .7z and .zip archives need libarchive's bsdtar or 7-Zip, and the tar here (GNU tar, \
         the usual one on Linux) cannot read them. Install one (Debian and Ubuntu: sudo apt install libarchive-tools \
         or 7zip; Fedora: sudo dnf install bsdtar or p7zip) and try again.",
        name
    ))
}

/// Download files into subfolders of `folder` (with curl), checking each against its
/// pinned SHA-256 and unpacking archives (see [`unpack_command`]).
fn fetch_files(files: &[(&str, &str)], folder: &Path) -> Result<(), String> {
    for (url, subfolder) in files {
        let dir = folder.join(subfolder);
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {}", dir.display(), e))?;
        let name = url.rsplit('/').next().unwrap_or("download");
        let file = dir.join(name);
        // Before downloading: whether an archive can be unpacked here.
        let archive = [".7z", ".tar.xz", ".tar.gz", ".zip"].iter().any(|ext| name.ends_with(ext));
        let unpack = if archive { Some(unpack_command(&file, &dir, &on_path)?) } else { None };
        let output = std::process::Command::new("curl")
            // First, so the user's ~/.curlrc cannot add options to these.
            .arg("-q")
            // The largest library is a few hundred MB: 2 GB stops a runaway download.
            .args(["--silent", "--show-error", "--fail", "--location", "--max-time", "900", "--max-filesize", "2147483648"])
            // https only, redirects included (the tests serve local files).
            .args(["--proto", if url.starts_with("file://") { "=file" } else { "=https" }, "--proto-redir", "=https", "--output"])
            .arg(&file)
            .arg(url)
            .output()
            .map_err(|e| format!("Downloading needs curl: {}", e))?;
        if !output.status.success() {
            return Err(format!("{}: {}", url, String::from_utf8_lossy(&output.stderr).trim()));
        }
        check_download(url, &file)?;
        if let Some(mut unpack) = unpack {
            let output = unpack.output().map_err(|e| format!("Cannot unpack {}: {}", name, e))?;
            if !output.status.success() {
                return Err(format!("Cannot unpack {}: {}", name, String::from_utf8_lossy(&output.stderr).trim()));
            }
            let _ = std::fs::remove_file(&file);
        }
    }
    let list = files.iter().map(|(url, _)| *url).collect::<Vec<_>>().join("\n");
    std::fs::write(folder.join(".salt-fetched"), format!("{}\n", list)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_choose_and_read_back() {
        let dir = std::env::temp_dir().join(format!("salt_setup_test_{}", std::process::id()));
        let path = dir.join("config.json");
        // Other tests run in parallel, so this one does not touch the real config:
        // it checks the format, and that bad choices are refused before anything is written.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, r#"{"sources": ["logic", "vsco"]}"#).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["sources"][1], "vsco");
        assert!(choose(&["nonsense".to_string()]).unwrap_err().contains("Unknown sample source"));
        assert!(choose(&[]).unwrap_err().contains("at least one"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_path_under_home_reads_back() {
        let home = home();
        if home.as_os_str().is_empty() {
            return;
        }
        let path = home.join("Documents").join("sound fonts").join("Kit~2").join("Harp.sf2");
        let shown = tilde(&path);
        assert_eq!(shown, "~/Documents/sound fonts/Kit~2/Harp.sf2", "the same on every system");
        assert_eq!(expand_home(&shown), path);
        assert_eq!(expand_home("/a/~/b.sf2"), PathBuf::from("/a/~/b.sf2"), "only a leading ~ is home");
        assert_eq!(expand_home(&tilde(&home)), home);
    }

    #[test]
    fn test_a_config_that_does_not_read_is_not_replaced() {
        let dir = std::env::temp_dir().join(format!("salt_setup_broken_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.json");
        std::fs::write(&config, r#"{"sources": ["logic"],"#).unwrap();
        let err = save_config(&config, "soundfont", None).unwrap_err();
        assert!(err.contains("not valid JSON") && err.contains("fix or remove"), "{}", err);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), r#"{"sources": ["logic"],"#);
        // A new one is written whole, and nothing is left beside it.
        let fresh = dir.join("new/config.json");
        save_config(&fresh, "sources", Some(serde_json::json!(["shippable"]))).unwrap();
        save_config(&fresh, "soundfont", Some(serde_json::json!("~/a.sf2"))).unwrap();
        let value: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&fresh).unwrap()).unwrap();
        assert_eq!(value["sources"][0], "shippable");
        assert_eq!(std::fs::read_dir(dir.join("new")).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_soundfont_is_linked_beside_the_sources_and_unlinked() {
        let dir = std::env::temp_dir().join(format!("salt_setup_font_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.json");
        std::fs::write(&config, r#"{"sources": ["shippable"]}"#).unwrap();
        let font = dir.join("My GM.sf2");
        crate::soundfont::tests::tiny_soundfont(&font);
        // Its one preset is program 5, General MIDI's FM electric piano.
        let said = link_soundfont_in(&config, font.to_str().unwrap()).unwrap();
        assert!(said.contains("1 of its") && said.contains("fmep \"Test Lead\""), "{}", said);
        assert_eq!(soundfont_in(&config), Some(font.clone()));
        let value: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
        assert_eq!(value["sources"][0], "shippable", "the sources stay");
        // Not a SoundFont, not there, or no General MIDI preset: refused, nothing written.
        let wav = dir.join("a.wav");
        std::fs::write(&wav, b"RIFF").unwrap();
        assert!(link_soundfont_in(&config, wav.to_str().unwrap()).unwrap_err().contains("not a SoundFont"));
        assert!(link_soundfont_in(&config, dir.join("gone.sf2").to_str().unwrap()).unwrap_err().contains("not here"));
        assert_eq!(soundfont_in(&config), Some(font.clone()));
        // A font moved away is no longer used.
        let moved = dir.join("Moved.sf2");
        std::fs::rename(&font, &moved).unwrap();
        assert_eq!(soundfont_in(&config), None);
        link_soundfont_in(&config, moved.to_str().unwrap()).unwrap();
        assert!(link_soundfont_in(&config, "none").unwrap().contains("plays on the shippable set"));
        // With a sound map beside the config, the map wins, and both messages say so.
        std::fs::write(dir.join("sounds.json"), "{}").unwrap();
        let said = link_soundfont_in(&config, moved.to_str().unwrap()).unwrap();
        assert!(said.contains("used in place of this font"), "{}", said);
        assert!(link_soundfont_in(&config, "none").unwrap().contains("plays on the sound map"));
        assert_eq!(soundfont_in(&config), None);
        // A map that does not read is not used, and the messages do not say it is.
        std::fs::write(dir.join("sounds.json"), "{").unwrap();
        let said = link_soundfont_in(&config, moved.to_str().unwrap()).unwrap();
        assert!(!said.contains("used in place of this font"), "{}", said);
        assert!(link_soundfont_in(&config, "none").unwrap().contains("plays on the shippable set"));
        let value: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
        assert_eq!(value["sources"][0], "shippable");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_sources_are_recognised_from_paths() {
        assert_eq!(source_of(Path::new("/Library/Application Support/Logic/Sampler Instruments/08 Guitars/Vintage Strat.exs")), "logic");
        assert_eq!(source_of(&samples_root().join("VSCO-2-CE/Harp.sfz")), "vsco");
        assert_eq!(source_of(&samples_root().join("Sonatina/Sonatina Symphonic Orchestra/Percussion/Celeste.sfz")), "sonatina");
        assert_eq!(source_of(Path::new("/Users/someone/Music/Samples/Pad.sfz")), "own");
        assert_eq!(source_of(&samples_root().join("shippable/MuseScore_General/MuseScore_General.sf3")), "shippable");
        assert!(ships(&samples_root().join("shippable/MuseScore_General/MuseScore_General.sf3")));
        assert!(!ships(Path::new("/Library/Application Support/Logic/Sampler Instruments/08 Guitars/Vintage Strat.exs")));
        assert!(!ships(&samples_root().join("Sonatina/Celeste.sfz")));
        // Other samplers' presets, wherever they are; Windows paths too.
        assert_eq!(source_of(Path::new("/Users/someone/Music/Samples/Felt Piano/Felt Piano.dspreset")), "decentsampler");
        assert_eq!(source_of(Path::new("/Users/someone/Music/Ableton/User Library/Presets/Instruments/Simpler/Pad.adv")), "ableton");
        assert_eq!(source_of(&home().join("Music/Ableton/Factory Packs/Grand Piano/Samples/C3.wav")), "ableton");
        assert!(!ships(Path::new("/Users/someone/Music/Samples/Felt Piano/Felt Piano.dspreset")));
        assert_eq!(source_of(Path::new(r"C:\Users\someone\Music\salt-samples\VSCO-2-CE\Harp.sfz")), "vsco");
    }

    #[test]
    fn test_status_lists_every_source() {
        let text = status();
        for id in ["shippable", "logic", "vsco", "salamander", "sonatina", "own", "builtin"] {
            assert!(text.contains(&format!("- {}:", id)), "{}", text);
        }
    }

    #[test]
    #[cfg(unix)]
    fn test_fetch_files_saves_and_unpacks() {
        let dir = std::env::temp_dir().join(format!("salt_fetch_test_{}", std::process::id()));
        let source = dir.join("source");
        std::fs::create_dir_all(source.join("Font")).unwrap();
        std::fs::write(source.join("Font/font.sf2"), b"sf2").unwrap();
        std::fs::write(source.join("notice.md"), b"MIT").unwrap();
        let status = std::process::Command::new("tar")
            .arg("-cJf")
            .arg(source.join("Font.tar.xz"))
            .arg("-C")
            .arg(&source)
            .arg("Font")
            .status()
            .unwrap();
        assert!(status.success());
        let archive = format!("file://{}", source.join("Font.tar.xz").display());
        let notice = format!("file://{}", source.join("notice.md").display());
        let files: Vec<(&str, &str)> = vec![(archive.as_str(), "Piano"), (notice.as_str(), "Piano")];
        let target = dir.join("library");
        fetch_files(&files, &target).unwrap();
        assert_eq!(std::fs::read(target.join("Piano/Font/font.sf2")).unwrap(), b"sf2");
        assert_eq!(std::fs::read(target.join("Piano/notice.md")).unwrap(), b"MIT");
        assert!(!target.join("Piano/Font.tar.xz").exists(), "the archive is removed after unpacking");
        assert!(target.join(".salt-fetched").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_sha256_matches_the_standard() {
        let hex = |data: &[u8]| {
            let mut h = Sha256::new();
            h.update(data);
            h.finish().iter().map(|b| format!("{:02x}", b)).collect::<String>()
        };
        assert_eq!(hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // Fed in uneven pieces, a million 'a's.
        let mut h = Sha256::new();
        let piece = [b'a'; 997];
        let mut left = 1_000_000;
        while left > 0 {
            let n = left.min(piece.len());
            h.update(&piece[..n]);
            left -= n;
        }
        let million: String = h.finish().iter().map(|b| format!("{:02x}", b)).collect();
        assert_eq!(million, "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }

    #[test]
    fn test_every_download_is_pinned_and_a_changed_file_is_refused() {
        for lib in &FREE_LIBRARIES {
            if let Fetch::Files(files) = lib.fetch {
                for (url, _) in files {
                    let pin = DOWNLOAD_SHA256.iter().find(|(u, _)| u == url).map(|(_, h)| *h);
                    assert!(pin.is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())), "{}", url);
                }
            }
            if let Fetch::Git { git_ref, .. } = lib.fetch {
                assert!(git_ref.len() == 40 && git_ref.bytes().all(|b| b.is_ascii_hexdigit()), "{} is pinned to a commit", lib.id);
            }
        }
        let dir = std::env::temp_dir().join(format!("salt_pin_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("MuseScore_General_License.md");
        std::fs::write(&file, "not the license").unwrap();
        let url = "https://ftp.osuosl.org/pub/musescore/soundfont/MuseScore_General/MuseScore_General_License.md";
        assert!(check_download(url, &file).unwrap_err().contains("not the file salt expects"));
        assert!(!file.exists(), "a file that does not match is removed");
        std::fs::write(&file, "x").unwrap();
        assert!(check_download("https://example.com/other.sf2", &file).unwrap_err().contains("no known checksum"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_download_rejects_unknown_libraries() {
        assert!(download(&["logic".to_string()]).unwrap_err().contains("not a free library"));
    }

    #[test]
    fn test_archives_are_unpacked_by_a_program_that_reads_them() {
        let (file, dir) = (Path::new("/d/Piano.7z"), Path::new("/d"));
        let program = |c: &std::process::Command| c.get_program().to_string_lossy().into_owned();
        // macOS: tar is bsdtar, which reads everything.
        let mac = |p: &str| if p == "tar" { Unpacker::Bsdtar } else { Unpacker::Missing };
        assert_eq!(program(&unpack_command(file, dir, &mac).unwrap()), "tar");
        // Linux: GNU tar reads tarballs; a .7z needs bsdtar or 7-Zip if there is one.
        let gnu = |p: &str| if p == "tar" { Unpacker::OtherTar } else { Unpacker::Missing };
        assert_eq!(program(&unpack_command(Path::new("/d/Font.tar.xz"), dir, &gnu).unwrap()), "tar");
        let error = unpack_command(file, dir, &gnu).unwrap_err();
        assert!(error.contains("libarchive-tools") && error.contains("7zip"), "{}", error);
        let with_bsdtar = |p: &str| match p {
            "tar" => Unpacker::OtherTar,
            "bsdtar" => Unpacker::Bsdtar,
            _ => Unpacker::Missing,
        };
        assert_eq!(program(&unpack_command(file, dir, &with_bsdtar).unwrap()), "bsdtar");
        let with_7z = |p: &str| match p {
            "tar" => Unpacker::OtherTar,
            "7z" => Unpacker::SevenZip,
            _ => Unpacker::Missing,
        };
        let seven = unpack_command(file, dir, &with_7z).unwrap();
        assert_eq!(program(&seven), "7z");
        let args: Vec<String> = seven.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["x", "-y", "-o/d", "/d/Piano.7z"]);
        let nothing = |_: &str| Unpacker::Missing;
        assert!(unpack_command(Path::new("/d/Font.tar.xz"), dir, &nothing).unwrap_err().contains("needs tar"));
    }

    #[cfg(unix)]
    #[test]
    fn test_scans_follow_links_but_not_loops() {
        let dir = std::env::temp_dir().join(format!("salt_scan_loops_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lib/sub")).unwrap();
        std::fs::write(dir.join("lib/a.sfz"), "x").unwrap();
        std::fs::create_dir_all(dir.join("elsewhere")).unwrap();
        std::fs::write(dir.join("elsewhere/b.sfz"), "x").unwrap();
        // Links back up would loop, each level multiplying the work; a file link and a
        // library on another disk are followed.
        for i in 0..12 {
            std::os::unix::fs::symlink(".", dir.join(format!("lib/again{}", i))).unwrap();
            std::os::unix::fs::symlink("..", dir.join(format!("lib/sub/up{}", i))).unwrap();
        }
        std::os::unix::fs::symlink("a.sfz", dir.join("lib/c.sfz")).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("lib/linked")).unwrap();
        let started = std::time::Instant::now();
        let found = scan(&[dir.join("lib")], &["sfz"]);
        assert_eq!(found.instruments, 3, "a.sfz, c.sfz and linked/b.sfz");
        assert!(started.elapsed() < crate::test_limit(5.0), "{:?}", started.elapsed());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
