//! C interface to [`crate::game::GameMusic`], for Unity, Godot and other engines.
//! See `include/salt.h` for the declarations and `bindings/` for wrappers.
//!
//! Strings are UTF-8 and NUL-terminated. Functions that can fail return 0 on
//! success and -1 on failure; `salt_music_last_error` then explains why (with
//! line numbers for mistakes in a song). The player is thread-safe: control
//! functions may be called from the game thread while `salt_music_fill` runs on
//! the audio thread.

use crate::game::{GameMusic, When};
use std::collections::HashMap;
use std::ffi::{c_char, c_float, c_int, CStr, CString};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// A player for C callers: a [`GameMusic`] plus the text it hands back across the
/// C interface (the last error, the status line). Create one with
/// [`salt_music_new`] and free it with [`salt_music_free`].
pub struct SaltMusic {
    music: GameMusic,
    last_error: Texts,
    status_text: Texts,
    /// Cues taken from the player, handed out one at a time by `salt_music_next_cue`.
    cues: std::sync::Mutex<std::collections::VecDeque<crate::game::Cue>>,
}

/// A cue the song sent (`cue drop`), filled in by `salt_music_next_cue`. Names longer than
/// 32 bytes are cut short; `at` is on the player's clock (`salt_music_clock`), in seconds.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SaltCue {
    pub name: [c_char; 33],
    pub song: [c_char; 33],
    pub section: [c_char; 33],
    pub bar: u32,
    pub beat: u32,
    pub at: f64,
}

/// `text` into a fixed, NUL-terminated field (cut at 32 bytes, on a character boundary).
fn fixed(text: &str) -> [c_char; 33] {
    let mut out = [0 as c_char; 33];
    let mut end = text.len().min(32);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    for (o, b) in out.iter_mut().zip(text[..end].bytes()) {
        *o = b as c_char;
    }
    out
}

/// Text handed to C, one string per calling thread: a pointer one thread holds stays valid
/// while other threads fail or ask for the status, until that thread's next call. The
/// strings live in each thread's own storage, so they go when the thread ends (a game's
/// short-lived worker threads leave nothing behind).
struct Texts(u64);

thread_local! {
    static TEXTS: std::cell::RefCell<HashMap<u64, CString>> = std::cell::RefCell::new(HashMap::new());
}

impl Default for Texts {
    fn default() -> Texts {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Texts(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl Texts {
    fn set(&self, text: String) -> *const c_char {
        TEXTS.with(|texts| {
            let mut texts = texts.borrow_mut();
            let slot = texts.entry(self.0).or_default();
            *slot = CString::new(text.replace('\0', " ")).unwrap_or_default();
            slot.as_ptr()
        })
    }

    fn get(&self) -> *const c_char {
        TEXTS.with(|texts| texts.borrow_mut().entry(self.0).or_default().as_ptr())
    }
}

impl Drop for Texts {
    fn drop(&mut self) {
        // This thread's copy (other threads' go when they end).
        let _ = TEXTS.try_with(|texts| texts.borrow_mut().remove(&self.0));
    }
}

impl SaltMusic {
    fn fail(&self, message: String) -> c_int {
        self.last_error.set(message);
        -1
    }

    fn result(&self, r: Result<(), String>) -> c_int {
        match r {
            Ok(()) => 0,
            Err(e) => self.fail(e),
        }
    }

    /// Fail unless `value` is a finite number.
    fn finite(&self, function: &str, what: &str, value: c_float) -> Result<f32, c_int> {
        if value.is_finite() {
            Ok(value)
        } else {
            Err(self.fail(format!("{} needs a finite {} (got {})", function, what, value)))
        }
    }
}

unsafe fn text<'a>(s: *const c_char) -> Option<&'a str> {
    if s.is_null() {
        None
    } else {
        CStr::from_ptr(s).to_str().ok()
    }
}

unsafe fn player<'a>(m: *mut SaltMusic) -> Option<&'a SaltMusic> {
    m.as_ref()
}

/// Run `f`, returning `fallback` if it panics: a panic must not unwind into C.
fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// Run `f` on the player (-1 for a NULL player). A panic returns -1 and is
/// reported by `salt_music_last_error`.
unsafe fn with_player(m: *mut SaltMusic, f: impl FnOnce(&SaltMusic) -> c_int) -> c_int {
    let Some(p) = player(m) else { return -1 };
    match std::panic::catch_unwind(AssertUnwindSafe(|| f(p))) {
        Ok(result) => result,
        Err(panic) => {
            let message = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned());
            guard(-1, || p.fail(format!("salt: internal error: {}", message.unwrap_or_default())))
        }
    }
}

/// Create a player producing audio at `sample_rate` (8000 to 192000 Hz). Free it with
/// `salt_music_free`. NULL if it could not be created (a rate outside that range).
#[no_mangle]
pub extern "C" fn salt_music_new(sample_rate: u32) -> *mut SaltMusic {
    if !crate::driver::SAMPLE_RATES.contains(&sample_rate) {
        return std::ptr::null_mut();
    }
    guard(std::ptr::null_mut(), || {
        Box::into_raw(Box::new(SaltMusic {
            music: GameMusic::new(sample_rate),
            last_error: Texts::default(),
            status_text: Texts::default(),
            cues: Default::default(),
        }))
    })
}

/// # Safety
/// `m` must come from `salt_music_new` and not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn salt_music_free(m: *mut SaltMusic) {
    if !m.is_null() {
        guard((), || drop(Box::from_raw(m)));
    }
}

/// Load (or replace) a song from source text. `base_dir` (may be NULL) is where
/// sample paths in the song are relative to. `use_samples` 0 plays only salt's
/// built-in sounds. Rendering continues in the background; see `salt_music_is_ready`.
///
/// # Safety
/// Pointers must be valid NUL-terminated strings (or NULL where allowed).
#[no_mangle]
pub unsafe extern "C" fn salt_music_load(
    m: *mut SaltMusic,
    name: *const c_char,
    source: *const c_char,
    base_dir: *const c_char,
    use_samples: c_int,
) -> c_int {
    with_player(m, |p| {
        let (Some(name), Some(source)) = (text(name), text(source)) else {
            return p.fail("salt_music_load needs a name and the song's text".to_string());
        };
        let base = text(base_dir).map(PathBuf::from);
        p.result(p.music.load_song_with(name, source, base, use_samples != 0).map(|_| ()))
    })
}

/// Load (or replace) a song from a `.slt` file.
///
/// # Safety
/// Pointers must be valid NUL-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn salt_music_load_file(m: *mut SaltMusic, name: *const c_char, path: *const c_char) -> c_int {
    with_player(m, |p| {
        let (Some(name), Some(path)) = (text(name), text(path)) else {
            return p.fail("salt_music_load_file needs a name and a path".to_string());
        };
        p.result(p.music.load_song_file(name, path).map(|_| ()))
    })
}

/// Load a song exported with `salt-lang export` (a folder with song.json and WAVs).
///
/// # Safety
/// Pointers must be valid NUL-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn salt_music_load_rendered(m: *mut SaltMusic, name: *const c_char, dir: *const c_char) -> c_int {
    with_player(m, |p| {
        let (Some(name), Some(dir)) = (text(name), text(dir)) else {
            return p.fail("salt_music_load_rendered needs a name and a folder".to_string());
        };
        p.result(p.music.load_rendered(name, dir).map(|_| ()))
    })
}

/// Like `salt_music_load_rendered`, but the audio is read from disk as it plays
/// (about 100 KB in memory per section and layer). The export must be at the
/// player's sample rate.
///
/// # Safety
/// Pointers must be valid NUL-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn salt_music_load_streamed(m: *mut SaltMusic, name: *const c_char, dir: *const c_char) -> c_int {
    with_player(m, |p| {
        let (Some(name), Some(dir)) = (text(name), text(dir)) else {
            return p.fail("salt_music_load_streamed needs a name and a folder".to_string());
        };
        p.result(p.music.load_streamed(name, dir).map(|_| ()))
    })
}

/// Samples played as silence because streaming from disk fell behind.
///
/// # Safety
/// `m` must come from `salt_music_new`.
#[no_mangle]
pub unsafe extern "C" fn salt_music_underruns(m: *mut SaltMusic) -> u64 {
    guard(0, || player(m).map_or(0, |p| p.music.underruns()))
}

/// Free a song's rendered audio (it fades out if playing).
///
/// # Safety
/// `song` must be a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn salt_music_unload(m: *mut SaltMusic, song: *const c_char) {
    if let (Some(p), Some(song)) = (player(m), text(song)) {
        guard((), || p.music.unload_song(song));
    }
}

/// 1 when the song has finished rendering, 0 while it renders (or when there is no such
/// song), -1 when rendering failed and no earlier version is loaded (`salt_music_last_error`
/// says why; loading the song again tries again).
///
/// # Safety
/// `song` must be a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn salt_music_is_ready(m: *mut SaltMusic, song: *const c_char) -> c_int {
    match (player(m), text(song)) {
        (Some(p), Some(song)) => guard(0, || {
            if p.music.is_ready(song) {
                return 1;
            }
            match p.music.load_error(song) {
                Some(why) if p.music.song_info(song).is_some() => p.fail(why),
                _ => 0,
            }
        }),
        _ => 0,
    }
}

/// Play a song from the start, following its `play` order.
///
/// # Safety
/// `song` must be a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn salt_music_play(m: *mut SaltMusic, song: *const c_char) -> c_int {
    with_player(m, |p| {
        let Some(song) = text(song) else { return p.fail("salt_music_play needs a song name".to_string()) };
        p.result(p.music.play(song))
    })
}

/// Switch to a section (`"section"` or `"song/section"`) and repeat it.
/// `when`: 0 now (crossfade), 1 next beat, 2 next bar, 3 end of the section.
/// `fade_seconds`: 0 for the default.
///
/// # Safety
/// `section` must be a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn salt_music_go_to(m: *mut SaltMusic, section: *const c_char, when: c_int, fade_seconds: c_float) -> c_int {
    with_player(m, |p| {
        let Some(section) = text(section) else { return p.fail("salt_music_go_to needs a section".to_string()) };
        let fade = match p.finite("salt_music_go_to", "fade time", fade_seconds) {
            Ok(f) => f,
            Err(e) => return e,
        };
        p.result(p.music.go_to(section, When::from_index(when), fade))
    })
}

/// Queue a section to play after the current one ends.
///
/// # Safety
/// `section` must be a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn salt_music_then(m: *mut SaltMusic, section: *const c_char) -> c_int {
    with_player(m, |p| {
        let Some(section) = text(section) else { return p.fail("salt_music_then needs a section".to_string()) };
        p.result(p.music.then(section))
    })
}

/// Play a section once on top of the music (`when` as in `salt_music_go_to`).
///
/// # Safety
/// `section` must be a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn salt_music_stinger(m: *mut SaltMusic, section: *const c_char, when: c_int) -> c_int {
    with_player(m, |p| {
        let Some(section) = text(section) else { return p.fail("salt_music_stinger needs a section".to_string()) };
        p.result(p.music.stinger(section, When::from_index(when)))
    })
}

/// Intensity 0-9 (fractions blend); parts tagged `layer N` play from N up.
/// A call with a value that is not finite (NaN, infinity) is ignored and
/// reported by `salt_music_last_error`.
///
/// # Safety
/// `m` must come from `salt_music_new`.
#[no_mangle]
pub unsafe extern "C" fn salt_music_set_intensity(m: *mut SaltMusic, intensity: c_float, seconds: c_float) {
    with_player(m, |p| {
        let values = p
            .finite("salt_music_set_intensity", "intensity", intensity)
            .and_then(|_| p.finite("salt_music_set_intensity", "time", seconds));
        match values {
            Ok(_) => {
                p.music.set_intensity(intensity, seconds);
                0
            }
            Err(e) => e,
        }
    });
}

/// Move a parameter the song declares (`param danger`) to `value` (0-1) over `seconds`.
/// Returns 0, or -1 when no loaded song declares it (see `salt_music_last_error`).
///
/// # Safety
/// `m` must come from `salt_music_new`; `name` must be a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn salt_music_set_param(m: *mut SaltMusic, name: *const c_char, value: c_float, seconds: c_float) -> c_int {
    with_player(m, |p| {
        let Some(name) = text(name) else { return p.fail("salt_music_set_param needs a parameter's name".to_string()) };
        let values = p.finite("salt_music_set_param", "value", value).and_then(|_| p.finite("salt_music_set_param", "time", seconds));
        match values {
            Ok(_) => p.result(p.music.set_param(name, value, seconds)),
            Err(e) => e,
        }
    })
}

/// Report an event the song declares (`event hit`): its `on hit` rules run. Returns 0, or
/// -1 when no loaded song declares it (see `salt_music_last_error`).
///
/// # Safety
/// `m` must come from `salt_music_new`; `event` must be a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn salt_music_trigger(m: *mut SaltMusic, event: *const c_char) -> c_int {
    with_player(m, |p| {
        let Some(event) = text(event) else { return p.fail("salt_music_trigger needs an event's name".to_string()) };
        p.result(p.music.trigger(event))
    })
}

/// Turn the song's rules on (1) or off (0).
///
/// # Safety
/// `m` must come from `salt_music_new`.
#[no_mangle]
pub unsafe extern "C" fn salt_music_set_rules(m: *mut SaltMusic, on: c_int) {
    with_player(m, |p| {
        p.music.set_rules(on != 0);
        0
    });
}

/// Start the rules over: counters back to where they start, timers and picks cleared.
///
/// # Safety
/// `m` must come from `salt_music_new`.
#[no_mangle]
pub unsafe extern "C" fn salt_music_reset_rules(m: *mut SaltMusic) {
    with_player(m, |p| {
        p.music.reset_rules();
        if let Ok(mut cues) = p.cues.lock() {
            cues.clear();
        }
        0
    });
}

/// Set a counter the song declares (`counter phase 1`), to restore a checkpoint. Returns
/// 0, or -1 when no loaded song declares it.
///
/// # Safety
/// `m` must come from `salt_music_new`; `name` must be a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn salt_music_set_counter(m: *mut SaltMusic, name: *const c_char, value: i32) -> c_int {
    with_player(m, |p| {
        let Some(name) = text(name) else { return p.fail("salt_music_set_counter needs a counter's name".to_string()) };
        p.result(p.music.set_counter(name, value))
    })
}

/// A counter's value into `*value`. Returns 0, or -1 when no loaded song declares it.
///
/// # Safety
/// `m` must come from `salt_music_new`; `name` must be a valid NUL-terminated string and
/// `value` a valid pointer.
#[no_mangle]
pub unsafe extern "C" fn salt_music_counter(m: *mut SaltMusic, name: *const c_char, value: *mut i32) -> c_int {
    with_player(m, |p| {
        let Some(name) = text(name) else { return p.fail("salt_music_counter needs a counter's name".to_string()) };
        match (p.music.counter(name), value.as_mut()) {
            (Some(v), Some(out)) => {
                *out = v;
                0
            }
            (None, _) => p.fail(format!("No loaded song declares counter '{}'", name)),
            (_, None) => p.fail("salt_music_counter needs somewhere to put the value".to_string()),
        }
    })
}

/// The seed of the rules' random choices (`pick`, `chance`).
///
/// # Safety
/// `m` must come from `salt_music_new`.
#[no_mangle]
pub unsafe extern "C" fn salt_music_set_seed(m: *mut SaltMusic, seed: u32) {
    with_player(m, |p| {
        p.music.set_seed(seed);
        0
    });
}

/// Seconds from a call to when it takes effect (0.05 by default; 0 for the start of the
/// next fill). A value that is not finite is ignored.
///
/// # Safety
/// `m` must come from `salt_music_new`.
#[no_mangle]
pub unsafe extern "C" fn salt_music_set_input_latency(m: *mut SaltMusic, seconds: c_float) {
    with_player(m, |p| match p.finite("salt_music_set_input_latency", "time", seconds) {
        Ok(v) => {
            p.music.set_input_latency(v as f64);
            0
        }
        Err(e) => e,
    });
}

/// The player's clock: seconds of music heard so far. A cue's `at` is on this clock.
///
/// # Safety
/// `m` must come from `salt_music_new`.
#[no_mangle]
pub unsafe extern "C" fn salt_music_clock(m: *mut SaltMusic) -> f64 {
    match player(m) {
        Some(p) => guard(0.0, || p.music.clock()),
        None => 0.0,
    }
}

/// The next cue the song sent, oldest first, into `*out`: 1 when there was one, 0 when
/// there is none, -1 on an error (a NULL `out`).
///
/// # Safety
/// `m` must come from `salt_music_new`; `out` must point to a `SaltCue`.
#[no_mangle]
pub unsafe extern "C" fn salt_music_next_cue(m: *mut SaltMusic, out: *mut SaltCue) -> c_int {
    with_player(m, |p| {
        let Some(out) = out.as_mut() else { return p.fail("salt_music_next_cue needs a SaltCue to fill".to_string()) };
        let mut cues = p.cues.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        cues.extend(p.music.take_cues());
        match cues.pop_front() {
            Some(cue) => {
                *out = SaltCue {
                    name: fixed(&cue.name),
                    song: fixed(&cue.song),
                    section: fixed(cue.section.as_deref().unwrap_or("")),
                    bar: cue.bar.min(u32::MAX as usize) as u32,
                    beat: cue.beat.min(u32::MAX as usize) as u32,
                    at: cue.at,
                };
                1
            }
            None => 0,
        }
    })
}

/// Overall volume (0-1 and up). A value that is not finite is ignored and
/// reported by `salt_music_last_error`.
///
/// # Safety
/// `m` must come from `salt_music_new`.
#[no_mangle]
pub unsafe extern "C" fn salt_music_set_volume(m: *mut SaltMusic, volume: c_float) {
    with_player(m, |p| match p.finite("salt_music_set_volume", "volume", volume) {
        Ok(v) => {
            p.music.set_volume(v);
            0
        }
        Err(e) => e,
    });
}

/// Fade out over `seconds` and stop. A time that is not finite is ignored and
/// reported by `salt_music_last_error`.
///
/// # Safety
/// `m` must come from `salt_music_new`.
#[no_mangle]
pub unsafe extern "C" fn salt_music_stop(m: *mut SaltMusic, seconds: c_float) {
    with_player(m, |p| match p.finite("salt_music_stop", "fade time", seconds) {
        Ok(s) => {
            p.music.stop(s);
            0
        }
        Err(e) => e,
    });
}

/// Write `frames` frames of interleaved audio with `channels` channels into `out`
/// (`frames * channels` floats). Call from the audio callback. Writes silence
/// when there is no player (or if something goes wrong).
///
/// # Safety
/// `out` must point to at least `frames * channels` floats.
#[no_mangle]
pub unsafe extern "C" fn salt_music_fill(m: *mut SaltMusic, out: *mut c_float, frames: usize, channels: u32) {
    let Some(len) = frames.checked_mul(channels as usize) else { return };
    if out.is_null() || len == 0 || len > isize::MAX as usize / std::mem::size_of::<c_float>() {
        return;
    }
    let filled = guard(false, || {
        let buffer = std::slice::from_raw_parts_mut(out, len);
        match player(m) {
            Some(p) => p.music.fill(buffer, channels as usize),
            None => buffer.fill(0.0),
        }
        true
    });
    if !filled {
        std::slice::from_raw_parts_mut(out, len).fill(0.0);
    }
}

/// What is playing, as `song/section bar beat` (e.g. `school/duel 3 2`), or an
/// empty string when stopped. Valid until this thread's next call on this player.
/// NULL for a NULL player.
///
/// # Safety
/// `m` must come from `salt_music_new`.
#[no_mangle]
pub unsafe extern "C" fn salt_music_status(m: *mut SaltMusic) -> *const c_char {
    let Some(p) = player(m) else { return std::ptr::null() };
    guard(std::ptr::null(), || {
        let s = p.music.status();
        let text = match (s.song, s.section) {
            (Some(song), Some(section)) => format!("{}/{} {} {}", song, section, s.bar, s.beat),
            _ => String::new(),
        };
        p.status_text.set(text)
    })
}

/// The last error of a call this thread made (empty if none). Valid until this thread's next
/// failing call on this player.
///
/// # Safety
/// `m` must come from `salt_music_new`.
#[no_mangle]
pub unsafe extern "C" fn salt_music_last_error(m: *mut SaltMusic) -> *const c_char {
    match player(m) {
        Some(p) => guard(c"salt: internal error".as_ptr(), || p.last_error.get()),
        None => c"salt: no player (NULL)".as_ptr(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_c_interface_round_trip() {
        unsafe {
            let m = salt_music_new(8_000);
            let song = c"section a\n  piano q1 q3 q5 q8 |\nend_section\nsection b\n  bell h8 h5 |\nend_section\nplay a, b\n";
            assert_eq!(salt_music_load(m, c"s".as_ptr(), song.as_ptr(), std::ptr::null(), 0), 0);
            assert!((*m).music.wait_until_ready("s", crate::TEST_WAIT), "{:?}", (*m).music.load_error("s"));
            assert_eq!(salt_music_play(m, c"s".as_ptr()), 0);
            let mut out = vec![0.0f32; 4000 * 2];
            salt_music_fill(m, out.as_mut_ptr(), 4000, 2);
            assert!(out.iter().any(|s| s.abs() > 0.01));
            assert_eq!(out[100], out[101], "both channels carry the same signal");
            let status = CStr::from_ptr(salt_music_status(m)).to_str().unwrap().to_string();
            assert_eq!(status, "s/a 1 2", "half a second in: bar 1, beat 2");

            assert_eq!(salt_music_go_to(m, c"nowhere".as_ptr(), 2, 0.0), -1);
            let error = CStr::from_ptr(salt_music_last_error(m)).to_str().unwrap();
            assert!(error.contains("no section 'nowhere'"), "{}", error);
            assert_eq!(salt_music_load(m, c"bad".as_ptr(), c"section a\n piano q9q\nend_section".as_ptr(), std::ptr::null(), 0), -1);
            assert_eq!(salt_music_set_param(m, c"danger".as_ptr(), 1.0, 0.5), -1);
            let error = CStr::from_ptr(salt_music_last_error(m)).to_str().unwrap();
            assert!(error.contains("parameter 'danger'"), "{}", error);
            assert_eq!(salt_music_set_param(m, std::ptr::null(), 1.0, 0.5), -1);

            assert_eq!(salt_music_trigger(m, c"hit".as_ptr()), -1, "the song declares no events");
            let mut cue = SaltCue { name: [0; 33], song: [0; 33], section: [0; 33], bar: 0, beat: 0, at: 0.0 };
            assert_eq!(salt_music_next_cue(m, &mut cue), 0);
            assert_eq!(salt_music_next_cue(m, std::ptr::null_mut()), -1);

            // Numbers that are not finite are refused, and the music plays on.
            assert_eq!(salt_music_go_to(m, c"b".as_ptr(), 0, f32::NAN), -1);
            salt_music_set_intensity(m, f32::INFINITY, 1.0);
            let error = CStr::from_ptr(salt_music_last_error(m)).to_str().unwrap();
            assert!(error.contains("finite intensity"), "{}", error);
            salt_music_set_volume(m, f32::NAN);
            salt_music_stop(m, f32::NEG_INFINITY);
            salt_music_fill(m, out.as_mut_ptr(), 4000, 2);
            assert!(out.iter().all(|s| s.is_finite()) && out.iter().any(|s| s.abs() > 0.01));
            // No channels, or a size that overflows: nothing is written.
            salt_music_fill(m, out.as_mut_ptr(), 4000, 0);
            salt_music_fill(m, out.as_mut_ptr(), usize::MAX, 2);
            salt_music_free(m);

            // A NULL player: errors, silence, no crash.
            let null = std::ptr::null_mut();
            assert_eq!(salt_music_play(null, c"s".as_ptr()), -1);
            out.fill(1.0);
            salt_music_fill(null, out.as_mut_ptr(), 4000, 2);
            assert!(out.iter().all(|s| *s == 0.0));
            assert!(salt_music_status(null).is_null());
        }
    }

    #[test]
    fn test_c_interface_failures() {
        unsafe {
            // A rate salt does not play at: no player.
            assert!(salt_music_new(0).is_null());
            assert!(salt_music_new(1_000_000).is_null());
            let m = salt_music_new(8_000);
            let song = c"section a\n  piano q1 q3 q5 q8 |\nend_section\n";
            assert_eq!(salt_music_load(m, c"s".as_ptr(), song.as_ptr(), std::ptr::null(), 0), 0);
            assert!((*m).music.wait_until_ready("s", crate::TEST_WAIT), "{:?}", (*m).music.load_error("s"));
            assert_eq!(salt_music_is_ready(m, c"s".as_ptr()), 1);
            assert_eq!(salt_music_is_ready(m, c"nothing".as_ptr()), 0);
            // A render that fails: -1, and the last error says why.
            (*m).music.load_failing("broken", "s", "a damaged sample file");
            let mut ready = 0;
            let start = std::time::Instant::now();
            while start.elapsed() < crate::TEST_WAIT {
                ready = salt_music_is_ready(m, c"broken".as_ptr());
                if ready != 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(ready, -1);
            let error = CStr::from_ptr(salt_music_last_error(m)).to_str().unwrap().to_string();
            assert!(error.contains("a damaged sample file"), "{}", error);
            // Each thread has its own last error: one thread failing leaves another's text alone.
            let held = salt_music_last_error(m);
            let address = m as usize;
            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(move || {
                        let m = address as *mut SaltMusic;
                        assert_eq!(salt_music_play(m, c"elsewhere".as_ptr()), -1);
                        assert!(CStr::from_ptr(salt_music_last_error(m)).to_str().unwrap().contains("elsewhere"));
                    });
                }
            });
            assert_eq!(CStr::from_ptr(held).to_str().unwrap(), error);
            salt_music_free(m);
        }
    }
}
