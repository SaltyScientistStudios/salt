//! Salt: an AI-friendly music language and audio engine for games.
//!
//! A salt song is plain text (a `.slt` file): tempo and key, sections of melody,
//! chords and drum patterns, and the order to play them in. This crate compiles songs
//! (with compiler-style errors: line, column and a suggested fix), renders them to
//! audio, and plays them inside games. The `salt-lang` binary adds a live player and
//! an MCP server through which AI agents write, check, analyse and render music.
//! The language is described in `docs/LANGUAGE.md` and the game players in
//! `docs/GAMES.md` of the [repository](https://github.com/SaltyScientistStudios/salt).
//!
//! ```text
//! @salt 1
//! tempo 96
//! key A minor
//!
//! section explore
//!   flute   q.A5 eC6 qE6 D6 | hC6 B5 |
//!   strings layer 1 p h{Am} h{F} | h{C} h{G} |
//!   kick    "x.......x.x....."
//! end
//! ```
//!
//! # Two players for games
//!
//! - [`game::GameMusic`] renders each section ahead, once per intensity layer, and
//!   mixes those stems as the game asks: sections are game states that switch on the
//!   next beat, bar or section end, parts tagged `layer N` fade in with the intensity,
//!   and stingers play on top. Its output is mono (the same signal on every channel).
//!   Songs can also be exported to audio (`salt-lang export`) and streamed from disk.
//!   The same player is available to C, C#, Unity and Godot through [`ffi`]
//!   (`include/salt.h`, `bindings/csharp`).
//! - [`realtime::Player`] plays a song note by note in stereo, so a game can mute,
//!   solo and fade tracks, change speed, key and instruments while it plays, jump to a
//!   section, and swap in an edited song at the next bar. Rust only.
//!
//! Both are fed from the game's own audio callback with `fill`; salt never opens the
//! sound card itself unless the `playback` feature asks it to.
//!
//! # Features
//!
//! - `playback` (default): sound output through `cpal`, used by the `salt-lang` binary
//!   (the CLI, the live player and the MCP server). Games feed salt's audio into their own
//!   mixer, so they depend on the crate without it:
//!
//! ```toml
//! [dependencies]
//! salt-lang = { version = "1", default-features = false }
//! ```
//!
//! # Example
//!
//! ```no_run
//! use salt::game::{GameMusic, When};
//! use salt::realtime::{Levels, Player};
//!
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     // Dynamic music from rendered stems: sections, intensity layers, stingers.
//!     let music = GameMusic::new(48_000);
//!     music.load_song_file("school", "assets/music/school.slt")?; // errors carry line numbers
//!     music.play("school")?;
//!     music.go_to("duel", When::NextBar, 0.1)?;
//!     music.set_intensity(2.0, 1.5);
//!
//!     // Or note by note, with live changes.
//!     let source = std::fs::read_to_string("assets/music/theme.slt")?;
//!     let compiled = salt::driver::compile_with(&source, Some("assets/music".into()), false, Some("theme.slt".into()), true);
//!     if !compiled.ok() {
//!         return Err(compiled.errors.join("\n\n").into());
//!     }
//!     let levels = Levels::measure(&compiled.song, 48_000, true); // one offline render; keep the numbers
//!     let player = Player::with_levels(&compiled.song, 48_000, levels, true);
//!     player.go_to("battle")?;
//!     player.set_speed(1.1);
//!     player.set_transpose(2);
//!     player.set_gain("strings", 0.0, 1.5)?;
//!     player.mute("snare", true)?; // drums are tracks named per drum
//!
//!     // In the audio callback: interleaved frames, any channel count.
//!     let mut buffer = vec![0.0f32; 512 * 2];
//!     music.fill(&mut buffer, 2);
//!     player.fill(&mut buffer, 2);
//!     Ok(())
//! }
//! ```
//!
//! # Modules
//!
//! - [`driver`] compiles a song into a [`music::MusicEngine`]; [`music::MusicEngine::render`]
//!   renders it offline.
//! - [`scanner`], [`parser`], [`chunk`], [`vm`] and [`error`] are the compiler.
//! - [`sampler`], [`soundfont`] and [`daw`] load sampled instruments (EXS, SFZ, `.sf2` and
//!   `.sf3` SoundFonts, Decent Sampler and Ableton Live presets, folders of samples).
//! - [`reverb`], [`snes`] and [`effects`] (a line's chain: drive, crush, filters, and its
//!   sends to the reverb and echo) are effects.
//! - [`compose`] writes songs from a brief: a genre from a dozen families (or a mix of them,
//!   "bossa nova verses with a rock chorus"), a key, a tempo, how bright and how busy.
//! - [`analysis`] describes how a song sounds, for writers who cannot hear it; [`listen`]
//!   describes a recording and writes a salt sketch of it.
//! - [`setup`] chooses and downloads sample libraries; [`score`] writes MusicXML;
//!   [`upgrade`] moves songs to the current language version.

#![allow(clippy::type_complexity)]

// The engine: what games and tools build on.
pub mod analysis;
pub mod automation;
pub mod brief;
pub mod compose;
pub mod daw;
pub mod driver;
pub mod effects;
// The C library for Unity, Godot and other engines (a web page uses `wasm` instead).
#[cfg(not(target_arch = "wasm32"))]
pub mod ffi;
pub mod game;
pub mod listen;
pub mod master;
pub mod midi;
pub mod music;
pub mod realtime;
pub mod reverb;
pub mod rules;
pub mod sampler;
pub mod setup;
pub mod snes;
pub mod soundfont;
pub mod soundmap;
pub mod synth;

// The compiler's stages and the CLI's tools. Public so the `salt-lang` binary
// can use them, but not a stable interface: use `driver` to compile songs.
#[doc(hidden)]
pub mod chunk;
#[doc(hidden)]
pub mod error;
#[cfg(feature = "playback")]
#[doc(hidden)]
pub mod live;
#[cfg(feature = "playback")]
#[doc(hidden)]
pub mod mcp;
#[doc(hidden)]
pub mod parser;
#[doc(hidden)]
pub mod scanner;
#[doc(hidden)]
pub mod score;
#[doc(hidden)]
pub mod upgrade;
#[doc(hidden)]
pub mod vm;
#[cfg(feature = "playback")]
#[doc(hidden)]
pub mod web;

// Salt in a web page (WebAssembly).
/// A time limit for a test: `seconds` in an optimized build, six times that unoptimized,
/// where shared CI runners (Windows especially) run several renders at once.
#[cfg(test)]
pub(crate) fn test_limit(seconds: f64) -> std::time::Duration {
    std::time::Duration::from_secs_f64(if cfg!(debug_assertions) { seconds * 6.0 } else { seconds })
}

/// How long a test waits for a song to render: it returns as soon as the song is ready.
#[cfg(test)]
pub(crate) const TEST_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

#[cfg(any(target_arch = "wasm32", test))]
pub mod wasm;

#[cfg(target_os = "macos")]
mod ext_audio;
