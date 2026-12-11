# Salt in games

Salt can run inside a game as its music engine. The game loads `.slt` songs (or audio exported
from them) and pulls audio from salt in its own audio callback; salt never opens the sound card.

There are two players:

- **`salt::game::GameMusic`**, the subject of this page: each section is rendered ahead, once per
  intensity layer, and mixed as the game asks. Sections are game states that switch on the beat,
  and intensity layers and stingers come in on top. Its output is **mono** (the same signal on
  every channel). Rust, C, C#, Unity, Godot and web games (Phaser or plain Web Audio) can use it.
- **`salt::realtime::Player`**: the song played note by note, in stereo, with live mute, solo,
  gain, speed, transpose and instrument changes, and edits that swap in at the next bar. Rust only.
  See [Two ways to play music in a game](../README.md#two-ways-to-play-music-in-a-game) for a
  comparison and its API.

The engine is the `salt` library of the `salt-lang` crate:

| Engine | How |
| --- | --- |
| Rust (Bevy, macroquad, your own) | depend on the crate (below), use `salt::game::GameMusic` |
| Unity | `bindings/csharp/SaltMusic.cs` + `SaltMusicUnity.cs`, native library in `Assets/Plugins` |
| Godot 4 (.NET) | `bindings/csharp/SaltMusic.cs` + `SaltMusicGodot.cs` |
| Web, Phaser 3 | `npm install salt-lang` (`bindings/web`): a Web Audio port of the player, a Phaser plugin, and `salt.wasm` to render songs in the browser ([its README](../bindings/web/README.md)) |
| C, C++, anything with a C FFI | `include/salt.h`, link `libsalt`; [`examples/c_smoke.c`](../examples/c_smoke.c) is a complete program |

A Rust game depends on the crate without its default `playback` feature (which would open the
sound card through cpal):

```toml
[dependencies]
salt-lang = { version = "1", default-features = false }
```

For the other engines, build the native library from this repository with
`cargo build --release --no-default-features`. That produces `target/release/libsalt.dylib`
(macOS), `libsalt.so` (Linux), `salt.dll` (Windows) and `libsalt.a` for static linking (iOS,
consoles).

## Writing a song for a game

- **Sections are states.** Write one section per game state (`explore`, `class`,
  `duel`, `victory`). A section repeats until the game moves on, so make each one
  loop well: a whole number of bars, ending where its start can follow.
- **`layer N` marks intensity.** Parts with `layer 1`, `layer 2` and so on come in when the
  game raises the intensity to that level. Untagged parts (layer 0) always play.
  `layer N` on its own line in a section applies to the lines after it.
- **Stingers** are short sections the game plays once on top (a fanfare when a
  spell lands). Keep them to a bar or two and in the song's key.
- **The `play` order** is what `play(song)` follows: an intro, then the states in
  a sensible order. Games mostly jump between sections with `go_to`.
- **Parameters** are the game's own numbers, from 0 to 1, that the music follows: `param
  underwater` with `ramp mix lowpass 20000 to 600 with underwater` muffles everything as the
  player dives; `ramp layer 2 volume 0 to 1 with danger` brings layer 2 in by how close the
  enemies are. The game calls `set_param("underwater", 0.7, 0.5)`. See
  [LANGUAGE.md](LANGUAGE.md#parameters).

```salt
@salt 1
key D minor

section explore
  harp    octave 3 e1 e5 e8 e5 e1 e5 e8 e5 |          // always
  strings layer 1 octave 3 p w1 & 3 & 5 |              // intensity 1: tension
  kick    layer 2 "x...x...|x...x..."                  // intensity 2: danger
  brass   layer 2 octave 3 mf h5 h7 |
end_section

section fanfare
  brass   octave 4 f q1 q3 h5 |
end_section

play explore
```

Try it before writing any game code:

```bash
salt-lang game music/school.slt
```

Type a section name to switch at the next bar, `i 2` to set the intensity, `p danger 0.8` to set
a parameter, `sting fanfare`,
`now duel` for an immediate crossfade, `end victory` to switch when the section ends.

### Songs from the composer

`salt::compose` writes songs in this shape (sections `focus`, `work` and `tension`, `layer N`
parts and a `done` stinger) in about a hundred genres, or a mix of them by part, from shippable
sounds only. Use one as a starting point (`compose_song` in the MCP, or `salt-lang mood --style
"celtic" --print --seed 3 > music/tavern.slt`), or write songs while the game runs:

```rust
use salt::compose::{compose, Brief};

let brief = Brief { style: Some("bossa nova verses with a rock chorus".into()), ..Brief::default() };
let song = compose(&brief, seed); // the same brief and seed write the same song
// song.source is salt; song.title, song.summary and song.genres say what it is.
```

`compose` always writes on the shippable set. `compose_song` and `salt-lang mood` do not when
you have a sound map (`salt-lang setup map`) or a linked SoundFont (`salt-lang setup soundfont`):
they move the song onto your own SoundFonts, whose files stay on your machine. For music a game
plays live, turn both off first: `salt-lang setup map none` and `salt-lang setup soundfont none`.

## The player

```rust
use salt::game::{GameMusic, When};

let music = GameMusic::new(48_000);                            // the game's mixer rate
music.load_song_file("school", "assets/music/school.slt")?;   // errors come back with line numbers
music.play("school")?;                                         // starts once rendering finishes

music.go_to("duel", When::NextBar, 0.1)?;                      // a section of the playing song
music.go_to("forest/night", When::SectionEnd, 0.0)?;           // or song/section
music.then("victory")?;                                        // queue: after the current section ends
music.set_intensity(2.0, 1.5);                                 // fade layers 1 and 2 in over 1.5 s
music.set_param("underwater", 0.8, 0.5)?;                      // a `param` the song declares, over 0.5 s
music.stinger("fanfare", When::NextBeat)?;
music.stop(2.0);

// audio thread (GameMusic is Clone; clones share one player):
music.fill(&mut interleaved_buffer, channels);                 // mono: every channel gets the same signal
```

- `When::Now` crossfades (0.5 s unless a fade is given). `NextBeat` and `NextBar` switch on
  the grid with a short fade of the old section. `SectionEnd` lets the old section finish,
  with its notes and reverb ringing into the new one.
- Loading compiles straight away, so mistakes in the song are reported from that
  call. Each section is then rendered once per layer on a background thread: about
  0.1 to 1.5 s per song with sampled instruments. `is_ready` and `wait_until_ready` tell
  when it is done. If rendering fails (a damaged sample file, say), `load_error` says why,
  `wait_until_ready` returns false straight away, and `play` returns that error, unless an
  earlier version of the song is still loaded, which goes on playing. Playing only mixes those buffers (about 30 ms of CPU per minute of
  48 kHz audio).
- `GameMusic::new` takes rates from 8000 to 192000 Hz; a rate outside that range is clamped
  to it (`sample_rate()` gives the rate in use).
- `set_param` moves a parameter the song declares and everything that follows it; the music
  looks at it every 32 samples and glides in between. It errs (naming the parameters there are)
  when no loaded song declares one of that name. Values are kept across songs and sections.
- `status()` returns the song, section, bar and beat, for syncing gameplay to the music. Beats
  are the time signature's (quarters in 4/4, eighths in 6/8 and 7/8), as `NextBeat` uses them.
- Memory, for songs loaded as scripts: a song is its sections rendered as 16-bit audio, one
  buffer per layer. `examples/songs/orchestral_great_hall.slt` (100 s of sections, VSCO
  orchestra) holds about 10 MB once rendered, and needs about 55 MB at the peak while it
  renders; the samples are released once a song is rendered. `unload_song` frees a song
  (C: `salt_music_unload`), so keep loaded only the songs a scene can switch to.
  `cargo run --release --no-default-features --example game_memory -- song.slt`
  reports these numbers for your songs (`--stream` for exported songs streamed from disk).

### C

```c
SaltMusic *music = salt_music_new(48000);                 /* NULL outside 8000-192000 Hz */
if (salt_music_load_file(music, "school", "assets/music/school.slt") != 0)
    fprintf(stderr, "%s\n", salt_music_last_error(music));
salt_music_play(music, "school");
salt_music_go_to(music, "duel", SALT_NEXT_BAR, 0);
salt_music_set_param(music, "underwater", 0.8f, 0.5f);
/* audio callback: */
salt_music_fill(music, out, frames, channels);
```

Functions returning `int` give 0 on success and -1 on failure (`salt_music_last_error` says
why), except `salt_music_is_ready`, which answers 1 when the song is ready and 0 while it
renders, or -1 when its rendering failed and no earlier version is loaded
(`salt_music_last_error` says why; loading it again retries). See [`include/salt.h`](../include/salt.h)
and [`examples/c_smoke.c`](../examples/c_smoke.c).

### Bevy

Bevy plays audio through its own mixer. There are two ways in:

1. Open an output stream next to Bevy's (with `cpal`, as `salt-lang game` does in
   `src/main.rs`) and call `music.fill` in its callback. This is the simplest, and the
   music stays independent of Bevy's audio settings.
2. Feed salt into Bevy's mixer: implement a `Decodable` asset whose decoder is an
   endless source that pulls blocks from `music.fill`. Then the music goes through
   Bevy's volume and spatial settings.

Keep the `GameMusic` in a `Resource` and call `go_to` and `set_intensity` from systems.

### Unity

Copy `SaltMusic.cs` and `SaltMusicUnity.cs` into the project, and the native library
into `Assets/Plugins`. Enable "Allow unsafe code". Add `SaltMusicPlayer` to a GameObject
with an `AudioSource` and list the songs (under `StreamingAssets`). From scripts:
`GetComponent<SaltMusicPlayer>().Music.GoTo("duel")`. Unity calls `OnAudioFilterRead`
on its audio thread, and the component fills it from salt.

Salt reads songs and samples as real files. `StreamingAssets` is a plain folder on desktop and
iOS, but on Android and WebGL it is packed inside the build: copy the files to
`Application.persistentDataPath` first, or read the song text yourself and call
`Music.Load(name, source, baseDir)`.

### Godot

With Godot .NET, use `SaltMusic.cs` and `SaltMusicGodot.cs`. The node streams through an
`AudioStreamGenerator`. GDScript-only projects need a GDExtension wrapper around the C
library; godot-rust can wrap `salt::game::GameMusic` directly. That wrapper does not exist yet.

A `res://` path is a real file only while the game runs from the editor. In an exported build
`res://` lives inside the `.pck`, which the native library cannot open. Point `SongFile` at a
`user://` path (copy the song and its samples there on first run) or at a folder shipped next to
the executable, or read the text yourself and call `Music.Load(name, source, baseDir)`. The same
goes for exported audio loaded with `LoadStreamed`.

### Web and Phaser

`bindings/web/salt-music.js` is the same player written for the Web Audio API, and
`salt-phaser.js` makes it a Phaser 3 global plugin that plays through Phaser's own sound output
(so Phaser's mute and volume apply). A web game loads an exported folder with
`loadRendered("battle", "music/battle/")`; that needs no wasm and keeps sampled instruments. To
render `.slt` songs in the browser instead (built-in sounds only), the npm package `salt-lang`
(or each release's `-web.zip`) includes `salt.wasm`: call `loadSong`. See
[bindings/web/README.md](../bindings/web/README.md) for the build, the API and the Phaser setup.

## Rules and events

A song with [rules](LANGUAGE.md#rules-music-that-answers-the-game) decides for itself what to
play: the game reports what happens and reads back what the song tells it.

```rust
music.set_param("danger", 0.8, 0.5)?;      // `choose` moves to combat once danger has held a bar
music.trigger("hit")?;                      // an `event` the song declares: its `on hit` rules run
for cue in music.take_cues() {              // `cue drop`: the song tells the game
    if cue.name == "drop" { /* shake the camera at cue.at on music.clock() */ }
}
music.set_counter("phase", 2)?;             // restore a checkpoint; music.counter("phase") reads it
music.set_rules(false);                     // a cutscene: only the game's own calls from here
music.set_rules(true);                      // back on: `choose` brings the right music back
music.reset_rules();                        // a new level: counters, timers and picks start over
```

- **Timing.** Every call (`go_to`, `set_param`, `trigger` and the rest) takes effect 50 ms after
  it is made, on the music's own clock, so what the rules do does not depend on the audio buffer
  size or how often the game calls. `set_input_latency(0.25)` matches the web player, for a game
  that ships on both; `set_input_latency(0.0)` makes each call take effect at the next `fill`.
- **The game still has the last word.** `go_to`, `then`, `stinger` and `stop` work as before.
  A rule never replaces a switch the game asked for to another song, and after `stop` the rules
  wait until the next `play` or `go_to`.
- **Cues** carry the song, section, bar and beat they were sent at, and `at`: when they are
  heard, on `clock()`. Treat a cue's name as data: match it against the cues the game expects.
  Up to 64 wait to be taken (`status().dropped_cues` counts the rest).
- **Seeds.** `pick` and `chance` draw from the song's `seed` (or one made from its name), so the
  same calls at the same times make the same music on every run. `set_seed` changes it for all
  songs, for a different run each play-through.
- **Debugging.** `status()` shows the counters, whether the rules are on, and `rules_error`
  (rules that fail turn themselves off rather than stop the music). `take_trace()` returns the
  last things the rules did and why: the rule's line, its cause, and what came of it.
- **Exported songs** keep their rules: `song.json` carries them, and `load_rendered` and
  `load_streamed` run them the same way.

**Try the rules without a game.** `salt-lang rules song.slt --inputs calls.txt` plays the song
with a list of calls, one per line, and prints what the rules did. With the example song from
[the rules section of LANGUAGE.md](LANGUAGE.md#rules-music-that-answers-the-game):

```text
0    play
1    param danger 0.8
6    event hit
6.1  event hit        // the same beat: `at most once per beat` skips it
10   counter alarm 0
12   rules off
```

```text
   1.000  > param danger 0.8
   3.000  day bar 1            go combat at bar             [beat, line 11]
          -- combat --
   4.000  combat bar 1         line 17 fires                [enter combat, line 17]
   4.000  combat bar 1         go searching at end          [enter combat, line 17]
   6.000  > event hit
   6.000  combat bar 1         line 15 fires                [event hit, line 15]
   6.000  combat bar 1         stinger thud at beat         [event hit, line 15]
   6.000  combat bar 1         alarm = 1                    [event hit, line 15]
          -- searching --
   6.100  > event hit
```

Each line is the time, where the music was, what happened, and why: what caused it and the rule's
line. A danger set at 1 s holds for a bar by 3 s, so `choose` sends the music to combat at the
next bar line; the second hit, in the same beat, is skipped.

The calls are `play`, `go <section> [now|beat|bar|end]`, `then`, `stinger`, `intensity`,
`param`, `event`, `counter`, `rules on|off`, `reset`, `seed` and `stop`. `--seconds` sets how
long it plays (by default until 8 s after the last call). In the MCP, `game_music` takes
`action: "event"`, and `game_status` shows the counters, the cues sent and what the rules did.
`salt-lang game song.slt` takes `e <event>` and `trace` too.

From C, C# and the other bindings: `salt_music_trigger`, `salt_music_set_rules`,
`salt_music_reset_rules`, `salt_music_set_counter`, `salt_music_counter`, `salt_music_set_seed`,
`salt_music_set_input_latency`, `salt_music_clock` and `salt_music_next_cue` (C#: `Trigger`,
`RulesEnabled`, `ResetRules`, `SetCounter`, `Counter`, `SetSeed`, `SetInputLatency`, `Clock`,
`TakeCues`). On the web, `SaltMusic` runs the same rules: `trigger`, `setRules`, `resetRules`,
`setCounter`, `counter`, `setSeed`, `setInputLatency`, `takeCues` and `takeTrace`
([bindings/web](../bindings/web/README.md#rules)).

## Shipping

There are two ways to ship music:

- **Scripts and samples.** Ship the `.slt` files and the sample files they use. The
  game renders at load time, and the music can change with every build or even at
  runtime. The sample files go inside the game, so use only libraries whose license
  allows that (`instrument_catalog` marks them `[ships]`): the shippable set (FreePats CC0,
  MuseScore_General MIT: put its license notice in the credits), VSCO 2 CE (CC0) and
  Salamander Grand Piano (CC BY 3.0: credit Alexander Holm). Songs with only salt's
  built-in sounds need no files at all. The same goes for `salt::realtime::Player`.
  See [Samples and licensing](../README.md#samples-and-licensing).
- **Rendered audio.** `salt-lang export song.slt -o assets/music/school --rate 48000`
  writes every section and layer as a 16-bit mono WAV, plus a `song.json` manifest. Load it
  with `load_streamed` (C: `salt_music_load_streamed`): the audio stays on disk and is
  read as it plays, about a second ahead, by one background thread. Only the first second
  of each section and layer is kept in memory, so any section can still start on the beat:
  under 1 MB for a two-minute orchestral song. Or use `load_rendered` to hold it all in
  memory (and to resample an export made at another rate). Everything dynamic still works:
  sections, layers, stingers, bar-accurate switching. `underruns()` counts samples that
  played as silence because the disk fell behind (it should stay 0). This is the route for
  libraries whose samples may not be redistributed (Logic Pro's and GarageBand's instruments,
  Sonatina, your own SoundFonts, most commercial libraries): their licenses generally cover
  music you make with them, not the sample files. Check each library's license.

Each stem is named `<section>-layer<N>.wav`. `song.json` (`"format": "salt-rendered-song"`,
`"version": 1`) holds the `sample_rate`, the song's `gain`, the `order` its sections play in,
and for each section its `name`, `bpm`, `bars`, `level`, its `body`, `bar` and `beat` lengths
in samples, and its `stems` (`layer` and `file`). A song with a `master` line also carries
`master`: its chain (`steps`), whether the limiter runs (`limiter`) and the gain after the
chain (`post`). The stems are not mastered: the player runs the master bus over the sections
as it mixes them, so the intensity layers come and go under one master. An engine that plays
the stems itself mixes them and then runs the chain.

An orchestral song of about 100 s exports to about 10 MB of WAV. `GameMusic` (and so the C and
C# libraries) reads the stems only as mono WAV files (`load_streamed` only as 16-bit ones). An
engine that plays the stems itself can convert them to its compressed format; the manifest
only names the files.

Never ship ripped game audio, in either form.
