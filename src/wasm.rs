//! Salt in a web page: compile and render a song to a seamless stereo loop from
//! JavaScript, with salt's built-in sounds (a browser has no sample libraries).
//!
//! Plain exports, no bindings generator. The page copies the song's UTF-8 text into
//! memory from `salt_alloc`, calls `salt_render`, then reads the two channels
//! (`salt_left`, `salt_right`, `salt_frames` floats each) and a JSON report
//! (`salt_report`, `salt_report_len` bytes):
//!
//! ```json
//! {"ok": true, "errors": [], "warnings": [], "printed": [], "seconds": 30.0,
//!  "sample_rate": 44100, "sections": [{"name": "a", "start": 0.0, "end": 7.5, "bar": 1.875}],
//!  "hits": {"kick": [0.0, 0.94], "snare": [0.47]}}
//! ```
//!
//! `hits` are the seconds at which the kick, snare and clap play, for a page that moves
//! with the beat.
//!
//! For game music, `salt_render_game` renders what `salt-lang export` writes: the report's
//! `manifest` is the song.json (lengths in samples), and the stems are 16-bit mono, one per
//! section and layer in the order the manifest lists them (`salt_stem_count`, `salt_stem(i)`,
//! `salt_stem_len(i)`).
//!
//! The pointers stay valid until the next render.

use std::sync::Mutex;

/// The longest song a page renders, so a typo like `play a*1000` cannot take the tab down.
pub const MAX_SECONDS: f64 = 180.0;

#[derive(Default)]
struct Output {
    ok: bool,
    left: Vec<f32>,
    right: Vec<f32>,
    stems: Vec<std::sync::Arc<Vec<i16>>>,
    report: String,
}

static OUTPUT: Mutex<Option<Output>> = Mutex::new(None);

/// `len` bytes for the page to write into (the song's text).
#[no_mangle]
pub extern "C" fn salt_alloc(len: usize) -> *mut u8 {
    let mut buffer = Vec::<u8>::with_capacity(len.max(1));
    let pointer = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    pointer
}

/// Give back memory from [`salt_alloc`].
///
/// # Safety
/// `pointer` and `len` must come from one `salt_alloc` call, freed once.
#[no_mangle]
pub unsafe extern "C" fn salt_free(pointer: *mut u8, len: usize) {
    if !pointer.is_null() {
        drop(Vec::from_raw_parts(pointer, 0, len.max(1)));
    }
}

/// Compile and render the song in `len` bytes at `pointer` as a seamless loop.
/// Returns 1 when it rendered, 0 when it did not (the report says why).
///
/// # Safety
/// `pointer` must point at `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn salt_render(pointer: *const u8, len: usize, sample_rate: u32) -> i32 {
    let bytes = if pointer.is_null() { &[][..] } else { std::slice::from_raw_parts(pointer, len) };
    let source = String::from_utf8_lossy(bytes);
    let output = render(&source, sample_rate);
    let ok = output.ok;
    *OUTPUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(output);
    ok as i32
}

/// Compile the song in `len` bytes at `pointer` and render it for a game: every section once,
/// one stem per intensity layer, and the song.json manifest in the report.
/// Returns 1 when it rendered, 0 when it did not (the report says why).
///
/// # Safety
/// `pointer` must point at `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn salt_render_game(pointer: *const u8, len: usize, sample_rate: u32) -> i32 {
    let bytes = if pointer.is_null() { &[][..] } else { std::slice::from_raw_parts(pointer, len) };
    let source = String::from_utf8_lossy(bytes);
    let output = render_game(&source, sample_rate);
    let ok = output.ok;
    *OUTPUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(output);
    ok as i32
}

fn render_game(source: &str, sample_rate: u32) -> Output {
    let sample_rate = match crate::driver::sample_rate(sample_rate as u64) {
        Ok(rate) => rate,
        Err(e) => return failed(vec![e], Vec::new()),
    };
    let compiled = crate::driver::compile_with(source, None, false, Some("song".to_string()), false);
    if !compiled.ok() {
        return failed(compiled.errors, compiled.warnings);
    }
    let song = &compiled.song;
    let sections: Vec<&String> = song.section_order.iter().filter(|n| song.sections.get(*n).is_some_and(|s| s.parent.is_none())).collect();
    let seconds: f64 = sections.iter().filter_map(|n| song.section_timing(n)).map(|t| t.seconds()).sum();
    if seconds > MAX_SECONDS {
        let message = format!("The sections last {:.0} seconds together; here they can be at most {:.0}.", seconds, MAX_SECONDS);
        return failed(vec![message], compiled.warnings);
    }
    if sections.is_empty() {
        return failed(vec!["The song has no sections yet.".to_string()], compiled.warnings);
    }
    let (manifest, stems) = crate::game::export_data(song, sample_rate);
    let report =
        serde_json::json!({"ok": true, "errors": [], "warnings": compiled.warnings, "printed": compiled.output, "manifest": manifest});
    Output { ok: true, stems, report: report.to_string(), ..Output::default() }
}

/// How many stems the last game render made.
#[no_mangle]
pub extern "C" fn salt_stem_count() -> usize {
    with_output(|o| o.stems.len(), 0)
}

/// Stem `index` of the last game render: `salt_stem_len(index)` 16-bit samples.
#[no_mangle]
pub extern "C" fn salt_stem(index: usize) -> *const i16 {
    with_output(|o| o.stems.get(index).map_or(std::ptr::null(), |s| s.as_ptr()), std::ptr::null())
}

#[no_mangle]
pub extern "C" fn salt_stem_len(index: usize) -> usize {
    with_output(|o| o.stems.get(index).map_or(0, |s| s.len()), 0)
}

fn render(source: &str, sample_rate: u32) -> Output {
    let sample_rate = match crate::driver::sample_rate(sample_rate as u64) {
        Ok(rate) => rate,
        Err(e) => return failed(vec![e], Vec::new()),
    };
    let compiled = crate::driver::compile_with(source, None, false, Some("song".to_string()), false);
    if !compiled.ok() {
        return failed(compiled.errors, compiled.warnings);
    }
    let seconds = compiled.song.duration_seconds();
    if seconds > MAX_SECONDS {
        let message =
            format!("The song is {:.0} seconds long; here it can be at most {:.0}. Play fewer sections or repeats.", seconds, MAX_SECONDS);
        return failed(vec![message], compiled.warnings);
    }
    if seconds <= 0.0 {
        return failed(vec!["The song plays nothing yet: add `play` with a section.".to_string()], compiled.warnings);
    }
    let hits = drum_hits(&compiled.song, sample_rate);
    let rendered = compiled.song.render(sample_rate, true);
    let sections: Vec<serde_json::Value> = rendered
        .timeline
        .iter()
        .map(|e| {
            let bars = (e.bars * e.loops).max(1) as f64;
            serde_json::json!({"name": e.section, "start": e.start, "end": e.end, "bar": (e.end - e.start) / bars})
        })
        .collect();
    let report = serde_json::json!({
        "ok": true,
        "errors": [],
        "warnings": compiled.warnings,
        "printed": compiled.output,
        "seconds": rendered.duration_seconds(),
        "sample_rate": sample_rate,
        "sections": sections,
        "hits": hits,
    });
    let (left, right) = if rendered.channels() == 2 {
        (rendered.left, rendered.right)
    } else {
        let mono = rendered.mono();
        (mono.clone(), mono)
    };
    Output { ok: true, left, right, report: report.to_string(), ..Output::default() }
}

/// When the kick, snare and clap play (seconds, to the millisecond), drum by drum.
fn drum_hits(song: &crate::music::MusicEngine, sample_rate: u32) -> serde_json::Value {
    const DRUMS: [&str; 3] = ["kick", "snare", "clap"];
    let plan = song.plan(sample_rate, &crate::music::RenderOptions::default());
    let mut hits = serde_json::Map::new();
    for played in &plan.played {
        if let crate::music::Played::Hit { at, track, .. } = played {
            if DRUMS.contains(&track.as_str()) {
                let list = hits.entry(track.clone()).or_insert_with(|| serde_json::Value::Array(Vec::new()));
                if let serde_json::Value::Array(times) = list {
                    times.push(serde_json::json!((at * 1000.0).round() / 1000.0));
                }
            }
        }
    }
    serde_json::Value::Object(hits)
}

fn failed(errors: Vec<String>, warnings: Vec<String>) -> Output {
    let report = serde_json::json!({"ok": false, "errors": errors, "warnings": warnings});
    Output { report: report.to_string(), ..Output::default() }
}

fn with_output<T>(read: impl FnOnce(&Output) -> T, none: T) -> T {
    OUTPUT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(none, read)
}

/// The left channel of the last render.
#[no_mangle]
pub extern "C" fn salt_left() -> *const f32 {
    with_output(|o| o.left.as_ptr(), std::ptr::null())
}

/// The right channel of the last render.
#[no_mangle]
pub extern "C" fn salt_right() -> *const f32 {
    with_output(|o| o.right.as_ptr(), std::ptr::null())
}

/// Frames in each channel of the last render (0 when it failed).
#[no_mangle]
pub extern "C" fn salt_frames() -> usize {
    with_output(|o| o.left.len(), 0)
}

/// The JSON report of the last render.
#[no_mangle]
pub extern "C" fn salt_report() -> *const u8 {
    with_output(|o| o.report.as_ptr(), std::ptr::null())
}

#[no_mangle]
pub extern "C" fn salt_report_len() -> usize {
    with_output(|o| o.report.len(), 0)
}

static WORDS: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The names an editor can offer, as JSON: `sounds` (built-in instruments), `drums`,
/// `modes` (scales, as in `key F dorian`) and `catalog` ({ name, about, plays }: sampled
/// instruments by name; in a browser each `plays` its built-in fallback).
#[no_mangle]
pub extern "C" fn salt_words() -> *const u8 {
    words().as_ptr()
}

#[no_mangle]
pub extern "C" fn salt_words_len() -> usize {
    words().len()
}

fn words() -> &'static str {
    WORDS.get_or_init(|| {
        let catalog: Vec<serde_json::Value> = crate::analysis::catalog_entries()
            .into_iter()
            .map(|(name, about, plays)| serde_json::json!({"name": name, "about": about, "plays": plays}))
            .collect();
        serde_json::json!({
            "sounds": crate::music::Wave::names(),
            "drums": crate::music::drum_names(),
            "modes": crate::music::Scale::mode_names(),
            "catalog": catalog,
        })
        .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_page_gets_a_loop_or_the_errors() {
        let song = "section a\n  sine octave 4 q1 q3 h5 |\nend_section\nplay a*2";
        let out = render(song, 44100);
        assert!(out.ok, "{}", out.report);
        assert_eq!(out.left.len(), out.right.len());
        let report: serde_json::Value = serde_json::from_str(&out.report).unwrap();
        assert_eq!(report["sections"].as_array().unwrap().len(), 2, "{}", report);
        assert!(report["hits"].as_object().unwrap().is_empty(), "no drums, no hits: {}", report);
        // A seamless loop is exactly as long as the arrangement.
        let seconds = report["seconds"].as_f64().unwrap();
        assert!((out.left.len() as f64 / 44100.0 - seconds).abs() < 0.01, "{} frames for {}s", out.left.len(), seconds);

        let broken = render("section a\n  nosuchsound q1\nend_section", 44100);
        let report: serde_json::Value = serde_json::from_str(&broken.report).unwrap();
        assert_eq!(report["ok"], false);
        assert!(!report["errors"].as_array().unwrap().is_empty());
        assert!(broken.left.is_empty());

        let words: serde_json::Value = serde_json::from_str(words()).unwrap();
        for list in ["sounds", "drums", "modes", "catalog"] {
            assert!(!words[list].as_array().unwrap().is_empty(), "{}", list);
        }
        assert!(words["catalog"].as_array().unwrap().iter().any(|c| c["name"] == "ship_flute" && c["plays"] == "flute"));

        let game = render_game(
            "section calm\n  sine q1 q3 h5 |\n  square layer 1 h5 h3 |\nend_section\nsection fight\n  saw w1 |\nend_section",
            48000,
        );
        assert!(game.ok, "{}", game.report);
        let report: serde_json::Value = serde_json::from_str(&game.report).unwrap();
        let manifest = &report["manifest"];
        assert_eq!(manifest["format"], "salt-rendered-song");
        let stems: usize = manifest["sections"].as_array().unwrap().iter().map(|s| s["stems"].as_array().unwrap().len()).sum();
        assert_eq!(stems, 3, "calm has layers 0 and 1, fight has 0: {}", manifest);
        assert_eq!(game.stems.len(), 3);
        assert!(manifest["sections"][0]["body"].as_u64().unwrap() > 0);

        let drums = render("bpm 120\nsection a\n  kick \"x...x...\"\n  snare \"..x...x.\"\nend_section", 44100);
        let report: serde_json::Value = serde_json::from_str(&drums.report).unwrap();
        let kicks: Vec<f64> = report["hits"]["kick"].as_array().unwrap().iter().map(|t| t.as_f64().unwrap()).collect();
        assert_eq!(kicks, vec![0.0, 1.0], "{}", report);
        assert_eq!(report["hits"]["snare"].as_array().unwrap().len(), 2, "{}", report);

        let long = render("section a\n  sine q1 q1 q1 q1 |\nend_section\nplay a*100", 44100);
        assert!(long.report.contains("at most"), "{}", long.report);
    }
}
