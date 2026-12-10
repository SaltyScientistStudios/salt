# salt

```text
███████╗ █████╗ ██╗  ████████╗    │──────────────│───│─────────●────────││
██╔════╝██╔══██╗██║  ╚══██╔══╝    │─────────│────│───│────●───│─────●──•││
███████╗███████║██║     ██║       │────│────│───●────│───│────│────│────││
╚════██║██╔══██║██║     ██║       │────│───●─────────│───│─────────│───•││
███████║██║  ██║███████╗██║       │───●──────────────│──────────────────││
╚══════╝╚═╝  ╚═╝╚══════╝╚═╝
   a dynamic music engine
```

**Music you write like code, hear on the next bar, and ship inside your game.**

A salt song is a text file. Get a note wrong and salt points at it with a compiler-style error,
line and column. Fix it, save, and the live player swaps your edit in at the next bar without
stopping. Put the same file in your game and the music follows the player: quiet in the village,
a second layer when enemies close in, a stinger when the boss goes down.

AI agents can write it too. Claude Code, Codex and Claude Desktop get an MCP server that writes,
checks and renders songs, plus an "ears" tool (`analyze_song`) that tells the agent what its song
sounds like, since it can't listen.

**[▶ Try it in your browser](https://saltyscientiststudios.github.io/salt/)**, nothing to install.

Here is a whole song:

```salt
@salt 1
tempo 96
key A minor
reverb 0.3

section verse
  flute  q.A5 eC6 qE6 D6 | hC6 B5 | q.A5 eC6 qE6 G6 | wA5 |
  piano  p h{Am} h{F} | h{C} h{G} | h{Am} h{F} | w{Am} |
  bass   hA2 F2 | hC3 G2 | hA2 F2 | wA2 |
  kick   "x.......x.x....."
  snare  "....x.......x..."
  hihat  "x.x.x.x.x.x.x.x."
end

play verse*2
```

Save it as `hello.slt`, then:

```bash
salt-lang play hello.slt     # play it once
salt-lang live hello.slt     # loop it with a web player at http://127.0.0.1:7878/; every save swaps in at the next bar
salt-lang render hello.slt   # write hello.wav
```

Here's what you'll hear ([open it in the playground](https://saltyscientiststudios.github.io/salt/?song=hello) and change a note, or grab [the MP3](docs/media/hello.mp3)):

<a href="https://saltyscientiststudios.github.io/salt/?song=hello"><img src="docs/media/hello.png" width="600" alt="hello.slt rendered: piano roll and waveform"></a>

The same verse, drawn out sixteenth by sixteenth. Each line of the song is a lane:

```text
             bar 1            bar 2            bar 3            bar 4
chords      |Am      F       |C       G       |Am      F       |Am              |
flute   G6  |................|................|............o===|................|
        E6  |........o===....|................|........o===....|................|
        D6  |............o===|................|................|................|
        C6  |......o=........|o=======........|......o=........|................|
        B5  |................|........o=======|................|................|
        A5  |o=====..........|................|o=====..........|o===============|
bass    C3  |................|o=======........|................|................|
        A2  |o=======........|................|o=======........|o===============|
        G2  |................|........o=======|................|................|
        F2  |........o=======|................|........o=======|................|
kick        |x.......x.x.....|x.......x.x.....|x.......x.x.....|x.......x.x.....|
snare       |....x.......x...|....x.......x...|....x.......x...|....x.......x...|
hihat       |x.x.x.x.x.x.x.x.|x.x.x.x.x.x.x.x.|x.x.x.x.x.x.x.x.|x.x.x.x.x.x.x.x.|
```

**Make your own sounds.** Salt has a synthesizer built in: oscillators, a filter with its own
envelope, LFOs, detuned unison. A [patch](docs/LANGUAGE.md#synth-patches) plays everywhere salt
does, games included, with no sample files.

**Move things over time.** `ramp pad lowpass 300 to 9000` opens a filter across a section, the way
automation does in a DAW. Every line has its own effect chain and sends, and
[ramps](docs/LANGUAGE.md#ramps) can move any of them.

**Let the game steer.** `ramp mix lowpass 20000 to 600 with underwater` muffles the whole mix as the
game's `underwater` [parameter](docs/LANGUAGE.md#parameters) goes up. Dive, and the band sounds like
it's behind a wall of water.

**Put the logic in the song.** [Rules](docs/LANGUAGE.md#rules-music-that-answers-the-game) let the
music answer the game by itself: `on hit: stinger thud` reacts to an event, `choose` picks the next
section from the game's state, and `cue drop` tells the game the moment the music gets there, so the
screen shake can land on the downbeat.

No sample libraries? Every instrument falls back to a synthesized version, and the song still plays.
Install the free ones and the same file plays sampled piano, strings and drum kits
([Samples and licensing](#samples-and-licensing)). Eleven complete songs live in
[`examples/songs/`](examples/songs/): three game themes, lo-fi, rock, an orchestral waltz, chiptune,
trap, funk, jazz, and the background music for `salt-lang mood`. The whole language is one page:
[docs/LANGUAGE.md](docs/LANGUAGE.md).

## Listen

Every sound below comes from salt's built-in synth: no sample libraries, only the `.slt` file
(`salt-lang render song.slt --no-samples`). Click a card to open the song in the
[playground](https://saltyscientiststudios.github.io/salt/). Change a note and hear it, or switch to **Game** and push the intensity up
yourself. The piano roll shows the notes; the strip under it is the audio.

<table>
<tr>
<td width="50%" valign="top">
<a href="https://saltyscientiststudios.github.io/salt/?song=theme_battle_snes"><img src="docs/media/iron_gate.png" width="400" alt="Iron Gate: a battle theme"></a><br>
<a href="examples/songs/theme_battle_snes.slt"><code>theme_battle_snes.slt</code></a>: a string ostinato drives a trumpet tune; it loops for the whole fight, with a victory stinger (<a href="https://saltyscientiststudios.github.io/salt/?song=theme_battle_snes">play and edit</a> · <a href="docs/media/iron_gate.mp3">MP3</a>)
</td>
<td width="50%" valign="top">
<a href="https://saltyscientiststudios.github.io/salt/?song=theme_village"><img src="docs/media/willow_lane.png" width="400" alt="Willow Lane: a village loop"></a><br>
<a href="examples/songs/theme_village.slt"><code>theme_village.slt</code></a>: a calm loop in 3/4; a second layer comes in as the game's intensity rises (<a href="https://saltyscientiststudios.github.io/salt/?song=theme_village">play and edit</a> · <a href="docs/media/willow_lane.mp3">MP3</a>)
</td>
</tr>
<tr>
<td width="50%" valign="top">
<a href="https://saltyscientiststudios.github.io/salt/?song=theme_adventure"><img src="docs/media/wide_horizon.png" width="400" alt="Wide Horizon: a game main theme"></a><br>
<a href="examples/songs/theme_adventure.slt"><code>theme_adventure.slt</code></a>: a main theme that builds from solo piano to the full band, then goes up a step (<a href="https://saltyscientiststudios.github.io/salt/?song=theme_adventure">play and edit</a> · <a href="docs/media/wide_horizon.mp3">MP3</a>)
</td>
<td width="50%" valign="top">
<a href="https://saltyscientiststudios.github.io/salt/?song=funk_slick_shoes"><img src="docs/media/slick_shoes.png" width="400" alt="Slick Shoes: a funk vamp"></a><br>
<a href="examples/songs/funk_slick_shoes.slt"><code>funk_slick_shoes.slt</code></a>: sixteenth-note funk where the bass and horns answer each other (<a href="https://saltyscientiststudios.github.io/salt/?song=funk_slick_shoes">play and edit</a> · <a href="docs/media/slick_shoes.mp3">MP3</a>)
</td>
</tr>
<tr>
<td width="50%" valign="top">
<a href="https://saltyscientiststudios.github.io/salt/?song=chiptune_megabolt_stage"><img src="docs/media/megabolt_stage.png" width="400" alt="Megabolt Stage: chiptune"></a><br>
<a href="examples/songs/chiptune_megabolt_stage.slt"><code>chiptune_megabolt_stage.slt</code></a>: a square-wave lead over a triangle bass (<a href="https://saltyscientiststudios.github.io/salt/?song=chiptune_megabolt_stage">play and edit</a> · <a href="docs/media/megabolt_stage.mp3">MP3</a>)
</td>
<td width="50%" valign="top">
With the free sample libraries installed (<code>salt-lang setup download shippable</code>), the same files play sampled guitar, harp, clarinet, strings and drum kits instead.
</td>
</tr>
</table>

## Contents

- [Listen](#listen)
- [Requirements and platforms](#requirements-and-platforms)
- [Install](#install)
- [Use it from an AI agent](#use-it-from-an-ai-agent)
- [Music while you work](#music-while-you-work)
- [What salt runs and connects to](#what-salt-runs-and-connects-to)
- [Two ways to play music in a game](#two-ways-to-play-music-in-a-game)
- [Samples and licensing](#samples-and-licensing)
- [Command line](#command-line)
- [Environment variables](#environment-variables)
- [Performance](#performance)
- [Architecture](#architecture)
- [Contributing](#contributing)
- [License](#license)

## Requirements and platforms

- **Rust 1.88 or later** to build.
- **macOS, Linux and Windows.** The `playback` feature (sound output, used by the CLI, the live
  player and the MCP server) goes through [cpal](https://crates.io/crates/cpal): on Linux it needs
  the ALSA development headers and `pkg-config` (`sudo apt install libasound2-dev pkg-config` on
  Debian and Ubuntu, `sudo dnf install alsa-lib-devel pkgconf-pkg-config` on Fedora). A game built
  with `default-features = false` needs neither.
- **Everywhere:** salt reads WAV, AIFF, uncompressed CAF, FLAC and Ogg Vorbis audio, SFZ files,
  `.sf2` and `.sf3` SoundFonts, Decent Sampler presets and Ableton Live's Sampler and Simpler
  presets itself, and finds SoundFonts where Linux distributions install them
  (`/usr/share/sounds/sf2`, `/usr/share/soundfonts`, `~/.local/share/soundfonts`).
- **macOS only:** reading Logic Pro's and GarageBand's sample libraries and Logic's recorded rooms
  (`room "Prince Hall"`), and decoding ALAC CAF, AAC and MP3 through AudioToolbox, with `afconvert`
  as the fallback. On Linux and Windows, convert those to WAV or FLAC.
- **For `salt-lang setup download`:** `git` (VSCO 2, Salamander, Sonatina), `curl`, and for the
  `.7z` archives of the shippable set, libarchive's `bsdtar` (the `tar` of macOS) or 7-Zip. GNU tar,
  the usual `tar` on Linux, cannot unpack `.7z`; salt then uses `bsdtar` or `7z` from the PATH, so
  install one (Debian and Ubuntu: `sudo apt install libarchive-tools` or `7zip`; Fedora:
  `sudo dnf install bsdtar` or `p7zip`).


## Install

The command line tool, with the live player and the MCP server:

```bash
cargo install salt-lang
```

As a library in a game (the crate is `salt-lang`, the library is `salt`):

```toml
[dependencies]
salt-lang = { version = "1", default-features = false }
```

```rust
use salt::game::{GameMusic, When};
```

The `playback` feature (on by default) opens the sound card through cpal. Games feed salt's audio
into their own mixer instead, so they turn it off with `default-features = false`: then salt never
touches the audio device and needs no system audio libraries. For Unity, Godot and C, build the
native library from this repository with `cargo build --release --no-default-features`
(see [docs/GAMES.md](docs/GAMES.md)).

In a web game (plain Web Audio or Phaser 3), from npm:

```bash
npm install salt-lang
```

```js
import { SaltMusicPlugin } from "salt-lang/phaser";
```

See [bindings/web/README.md](bindings/web/README.md).

## Use it from an AI agent

`salt-lang mcp` is an MCP server over stdio. Install `salt-lang` first (`cargo install salt-lang`),
then add it to your agent:

| Agent | How |
| --- | --- |
| Claude Code (music while you work) | `/plugin install salt-music --marketplace SaltyScientistStudios/salt`, then `/music` (needs salt-lang 1.4) |
| Claude Code (plugin) | `/plugin install salt-lang --marketplace SaltyScientistStudios/salt` (Claude Code 2.1.275 or later). On older versions: `/plugin marketplace add SaltyScientistStudios/salt`, then `/plugin install salt-lang@salt` |
| Claude Code (MCP only) | `claude mcp add --transport stdio salt --scope user -- salt-lang mcp` |
| OpenAI Codex | `codex mcp add salt -- salt-lang mcp`, or in `~/.codex/config.toml`: `[mcp_servers.salt]` with `command = "salt-lang"` and `args = ["mcp"]` |
| Claude Desktop | in `claude_desktop_config.json`: `{"mcpServers":{"salt":{"command":"salt-lang","args":["mcp"]}}}` |

The Claude Code plugin adds a skill that teaches the agent the workflow: write, check, analyze,
play, render. It uses the MCP tools when the server is added (the line below it in the table), and
otherwise runs `salt-lang` on your PATH directly.

Then ask for music: "write a calm exploration theme for my game, with a tense layer for when
enemies are near". The agent's tools:

| Tool | What it does |
| --- | --- |
| `salt_reference` | The language reference, with advice on writing songs that sound good |
| `song_examples` | Complete example songs by genre, to use as templates |
| `setup_samples` | Which sample libraries are here and in use; choose them, download the free ones, link your own General MIDI SoundFont for composed music, or map all your SoundFonts to its instruments (asks you first) |
| `instrument_catalog` | Recommended sampled instruments that are installed, with roles, measured tuning, a declaration to copy, and which may ship in a game |
| `find_instruments` | Every sampled instrument on this machine (Logic `.exs`, `.sfz`, SoundFont presets, Decent Sampler and Ableton presets) |
| `plan_song` | Turn your description of a song into a brief the song is then checked against |
| `compose_song` | Write a whole song in a genre, or a mix by part ("bossa nova verses with a rock chorus"), to start from |
| `check_song` | Compile without playing: errors with suggestions, or the arrangement, and the brief's lines it meets |
| `analyze_song` | The "ears": the loudness arc, the chords that sound in each bar, clashes, sour melody notes, the melody's shape, tuning, grating sounds and the balance of the mix |
| `show_notes` | One section bar by bar: every part's notes by name, with the chord |
| `mix_levels` | How loud each part is in each section, and what buries the tune |
| `check_tuning` | How far an instrument is from A440, and the `tune` that fixes it |
| `play_song` | Play in the live player; call again after each edit to hot-swap it at the next bar |
| `control_player` | Stop, resume, restart, jump to a section, volume |
| `player_status` | Position, section, version, errors from the latest edit |
| `render_song` | Write a WAV; with no song given, renders exactly what is playing; or one section or layer |
| `game_music` | Play it as the game will: intensity, section switches, stingers |
| `export_song` | Write the per-section, per-layer stems and `song.json` a game loads |
| `export_midi` | Write the notes and drums as a MIDI file for a DAW |
| `import_midi` | Read a MIDI file into a salt song to edit |
| `listen_audio` | Hear a recording and write a salt sketch of it: a song's tempo, key, chords, drums, parts, lead and bass, or one voice (a hum, a sung line, a solo) note by note |
| `record_melody` | Let someone hum a melody into the microphone (along with the song, if they like) and write it down |

What the "ears" tell an agent about the `hello.slt` song at the top (`salt-lang analyze hello.slt`, shortened):

```text
SECTION verse (4 bars, 96 bpm, drums: hihat kick snare)
  sounds in A minor
  flute      built-in flute             A5-G6 (mostly C6)  2.8 notes/bar  line  velocity 80-80  <- melody
  piano      built-in piano             C4-E5 (mostly A4)  5.2 notes/bar  chords  velocity 49-49
  bass       built-in bass              F2-C3 (mostly A2)  1.8 notes/bar  line  velocity 80-80
  chords: Am Fmaj7(3) | C G(3) | Am Fmaj7(3) | Am
  melody (flute): A5-G6 (10 semitones), 40% steps, largest leap 10 semitones, longest rest 0.0 beats; no figure repeats (hard to remember)

SONG
  ! no melodic figure returns across sections: a theme that comes back (varied) makes a song memorable

BALANCE (each part measured on its own, against the section's melody)
  the melody leads in every section; no part is buried
```

mcp-name: io.github.SaltyScientistStudios/salt

More in [docs/MCP.md](docs/MCP.md): Codex and Claude Desktop setup, the workflow, and adding your
own instruments to the catalog.

## Music while you work

`salt-lang mood` plays background music that changes with what you are doing: each song has
three moods (focus, work, tension), `layer N` parts that come in as the intensity rises, and a
`done` stinger. It writes a new song every few minutes and moves to it at the end of a section.
The songs come from salt's composer (`salt::compose`): about a hundred genres in twelve families,
from thrash metal and drum and bass to bossa nova, fado and qawwali, each with its own grooves,
harmony, bass lines, shippable instruments and effect chains. Words pick them, also mixed within
one song (`--style "bossa nova verses with a rock chorus"`). Left to itself it drifts: each song
moves energy and brightness a little and now and then steps to a neighbouring genre; a style you
named stays. Changes morph rather than cut: a new style is reached through two or three songs
in the genres between (celtic, folk, rock, metal), and the intensity climbs a layer at a time. Anything can steer it over HTTP on 127.0.0.1:7879; `/api/save` keeps the playing
song as a `.slt` file.

The **salt-music** plugin for Claude Code drives it from Claude's work: calm while Claude reads,
a groove while it edits, tension while tests run, a stinger when it is done, then quieter until
you type again. `/music lofi and chill` to start; see [plugin-music/README.md](plugin-music/README.md).

## What salt runs and connects to

The Claude Code plugin contains only text (its skill); the agent runs `salt-lang`, which you install
yourself with `cargo install salt-lang`, as `salt-lang mcp` or as plain commands.
salt collects nothing: no accounts, analytics, telemetry or crash reports.

- **Files:** the tools read the songs and sample libraries you name and write the WAV files you ask for.
- **Live player:** `play_song` serves a web page at `http://127.0.0.1:7878` (or the next free
  port), reachable from this computer only, and refuses requests from other websites.
- **Internet:** only when you ask for the free sample libraries. salt asks first, then downloads
  them over https from freepats.zenvoid.org, ftp.osuosl.org and github.com into
  `~/Music/salt-samples`, and checks each against the version salt was tested with (a SHA-256
  for each file, a fixed commit for each git library). Nothing else goes over the network.

The full [privacy policy](PRIVACY.md). Questions: contact@salty-scientist-studios.com or
[an issue](https://github.com/SaltyScientistStudios/salt/issues).

## Two ways to play music in a game

| | `salt::game::GameMusic` | `salt::realtime::Player` |
| --- | --- | --- |
| How | Each section is rendered ahead, once per intensity layer (stems), then mixed | The song is played note by note as it runs |
| Changes during play | Switch sections on the next beat, bar or section end; intensity layers fade in and out; stingers on top | Mute, solo and gain per track, speed, transpose, switch a line to another instrument, jump to a section; an edited song swaps in at the next bar |
| Output | Mono (every channel gets the same signal) | Stereo |
| Cost | About 30 ms of CPU per minute of audio; rendered sections in memory, or streamed from disk | About 3% of one core (orchestral song with hall reverb, Apple M-series); the song's samples in memory |
| What ships | `.slt` files and samples that may ship, or audio exported with `salt-lang export` (any library) | `.slt` files and the raw samples, so only libraries that may ship |
| Languages | Rust, C (`include/salt.h`), C# for Unity and Godot (`bindings/csharp`), JavaScript for the web and Phaser (`bindings/web`) | Rust |

`GameMusic` is described in [docs/GAMES.md](docs/GAMES.md). `Player` in a Rust game:

```rust
use salt::realtime::{Levels, Performance, Player};
use std::sync::Arc;

let source = std::fs::read_to_string("assets/music/theme.slt")?;
let compiled = salt::driver::compile_with(&source, Some("assets/music".into()), false, Some("theme.slt".into()), true);
if !compiled.ok() {
    return Err(compiled.errors.join("\n\n").into());
}
let levels = Levels::measure(&compiled.song, 48_000, true); // renders once: keep these numbers
let player = Arc::new(Player::with_levels(&compiled.song, 48_000, levels, true)); // or Player::new(&song, rate, looping)

// In the audio callback (never blocks or allocates): interleaved, any channel count.
player.fill(&mut buffer, 2);

// From game code, any thread:
player.go_to("battle")?;                 // jump to a section
player.set_speed(1.1);                   // 10% faster
player.set_transpose(2);                 // up a whole step
player.set_gain("strings", 0.0, 1.5)?;   // fade a line out over 1.5 s
player.mute("snare", true)?;             // drums are tracks named per drum: kick, snare, hihat, ...
player.set_instrument("melody", Some("oboe"))?; // another instrument the song declares

// A new version of the song (an edit, or a variation) swaps in at the next bar:
let edited = salt::driver::compile_with(&new_source, Some("assets/music".into()), false, None, true);
player.replace(Performance::new(&edited.song, 48_000, levels, true), true);
```

Tracks are the song's instrument lines by name, plus one per drum (`player.tracks()` lists them).
Changes are heard after the player's queue, about 170 ms.

## Samples and licensing

Salt ships no samples. It plays sampled instruments from libraries you have or download, and falls
back to its own synthesized sounds for anything missing. Choose once:

```bash
salt-lang setup                              # what is on this machine, and what is in use
salt-lang setup use shippable,vsco,logic     # choose the sources (builtin: synthesized only)
salt-lang setup download shippable,vsco      # fetch free libraries into ~/Music/salt-samples
salt-lang setup soundfont ~/Documents/soundfonts/MyGM.sf2   # voice composed music with your own General MIDI SoundFont
salt-lang setup map                          # or match all your SoundFonts to instruments, a palette per song
```

The MCP tool `setup_samples` does the same, and asks you before choosing, downloading, linking or
mapping anything. [docs/SOUNDS.md](docs/SOUNDS.md) walks through the setup step by step: where to put your
own instruments, linking a SoundFont or mapping all of them, checking tuning and levels, and what to do when something
sounds wrong.

| Source | What it is | License | May ship inside a game |
| --- | --- | --- | --- |
| `shippable` | The shippable set: FreePats (upright piano, concert harp, clarinet, nylon guitar) and MuseScore_General (a whole General MIDI set with drum kits), about 140 MB. In listening tests as good as Logic's library. | FreePats CC0; MuseScore_General MIT | Yes: put MuseScore_General's license notice in the game's credits |
| `vsco` | VSCO 2 Community Edition: an orchestra, about 3.2 GB | CC0 | Yes |
| `salamander` | Salamander Grand Piano, about 0.75 GB | CC BY 3.0 | Yes: credit Alexander Holm |
| `sonatina` | Sonatina Symphonic Orchestra: solo strings, choir, celesta, about 1.5 GB | CC Sampling Plus 1.0 | No: rendered music only |
| `logic` | Logic Pro's library (macOS, if you own Logic). Logic 11's `Logic Pro Library.bundle` is found in `~/Music` or on another drive (or set `SALT_LOGIC_LIBRARY`); Settings > Sound Library downloads the full library, about 72 GB. | Apple's license | No: rendered music only |
| `garageband` | GarageBand's smaller library (macOS; Logic's covers it) | Apple's license | No: rendered music only |
| `ableton` | Ableton Live's Sampler and Simpler presets (`.adv`) and the Instrument Racks built on them (`.adg`), in the User Library, installed Packs and the Core Library (macOS and Windows) | Ableton's license | No: rendered music only |
| `decentsampler` | Decent Sampler instruments (`.dspreset`), such as Pianobook's free libraries, in `~/Documents/Decent Sampler`, `~/Music/Decent Sampler` or your own sample folders | Each library's own | No: rendered music only |
| `own` | Your own `.sfz` files, SoundFonts (`.sf2`, `.sf3`) or folders of samples named by note, in `~/Music/Samples`, `~/Samples`, `~/Documents/soundfonts`, `~/Library/Audio/Sounds/Banks` (macOS), `/usr/share/sounds/sf2`, `/usr/share/soundfonts`, `/usr/share/sounds/sfz`, `/usr/local/share/soundfonts`, `~/.local/share/soundfonts`, `~/.local/share/sounds/sf2` and `~/.sfz` (Linux), or `C:/soundfonts` (Windows) | Yours to check | No: rendered music only |
| `builtin` | Salt's synthesized sounds | Part of salt | Yes |

The rule: **music a game plays live ships the raw samples.** A game that plays songs as scripts
(`GameMusic` loading `.slt` files, or `realtime::Player`) carries the sample files inside it, so it
may use only libraries marked "may ship" (`instrument_catalog` marks their instruments `[ships]`)
and built-in sounds. Everything else is for music rendered to audio (`salt-lang render`,
`salt-lang export`): the rendered music is yours to ship, the samples are not. Put the
MuseScore_General license notice and the Salamander credit in the game's credits when you use them.
Never use ripped game audio. Check each library's license yourself; this table is a guide, not
legal advice.

Some sounds stay inside the program that made them. Reason's come packed in ReFills, and Kontakt,
HALion, Spitfire LABS and Native Instruments' libraries keep their samples in locked formats, which
salt cannot open. Synthesizers (Ableton's Wavetable and Operator, Logic's Alchemy, any VST synth)
make their sound as they play and have no samples to read. To use one of those sounds, record it
into a sampler: export a note every few semitones as WAV files named by note (`Pad C3.wav`,
`Pad C4.wav`) and use the folder as an instrument, or let Logic's Auto Sampler or Ableton's
Sampler build the instrument.

## Command line

```text
salt-lang <song.slt>                         play a song once
salt-lang play <song.slt> [--loop]           play once, or loop until Ctrl-C
salt-lang live <song.slt> [--port N]         live player with a web page; reloads when the file is saved
salt-lang render <song.slt> [-o out.wav] [--loop] [--rate 44100] [--profile]
                                             write a WAV (--loop: exact-length seamless loop for games;
                                             --profile: where time and memory go)
salt-lang check <song.slt>                   report errors and show the arrangement
salt-lang analyze <song.slt>                 what the song sounds like: arc, chords, clashes, melody, tuning
salt-lang notes <song.slt> <section> [from] [to]   a section's notes by name, bar by bar, with chords
salt-lang levels <song.slt>                  how loud each part is in each section, and what buries the tune
salt-lang score <song.slt> [-o song.musicxml]  sheet music to open in MuseScore (drums left out)
salt-lang score <song.slt> -o song.mid       the notes and drums as a MIDI file, for a DAW
salt-lang import <song.mid> [-o song.slt]    read a MIDI file into a salt song to edit
salt-lang upgrade <song.slt> [-o out.slt | --in-place]
                                             bring a song up to the current language, checked to play the same
salt-lang game <song.slt>                    try a song as game music: switch sections, intensity, stingers
salt-lang rules <song.slt> [--inputs calls.txt] [--seconds N]
                                             play a song's rules with a list of game calls and show what they do
salt-lang perform <song.slt> [--bench]       play in real time and change it as it plays:
                                             mute, solo, gain, speed, transpose, instrument
salt-lang export <song.slt> [-o dir] [--rate 48000]
                                             render each section and layer for a game to ship
salt-lang tuning <instrument file>           measure how far an instrument is from A440
salt-lang listen <audio> [--lines] [-o sketch.slt] [--from S] [--to S]
                                             hear a recording (tempo, key, chords, drums, parts) and sketch it in salt
                                             (--lines: the lead, bass and chords bar for bar)
salt-lang listen <audio> --melody [--bpm N] [--instrument name] [-o tune.slt]
                                             follow one voice (a hum, a sung line, a solo, a vocal stem) note by note
salt-lang instruments [query] [--check]      list sampled instruments; --check loads each
salt-lang catalog                            recommended sampled instruments that are installed
salt-lang reference                          the language reference, with advice on writing songs that sound good
salt-lang examples [name]                    example songs by genre; with a name, the song itself
salt-lang plan <words>                       turn a description of a song into a brief to start from
salt-lang setup                              which sample libraries are here and in use
salt-lang setup use <sources>                choose the sample sources (builtin: none)
salt-lang setup download <libraries>         download free libraries
salt-lang setup soundfont <file.sf2>         voice composed music with your own General MIDI SoundFont (none: unlink)
salt-lang setup map [folder]                 match your SoundFonts to instruments for composed music (none: remove)
salt-lang mood [song.slt] [--style WORDS] [--port 7879]
                                             background music with moods (focus, work, tension), switched over HTTP;
                                             `salt-lang mood --help` for the controls
salt-lang mcp                                run the MCP server (stdio) with the live player
salt-lang --version                          which version this is
salt-lang                                    interactive prompt (a blank line plays what you typed)
```

`--no-samples` on any command uses only salt's built-in sounds (each sampled instrument plays its
`or <builtin>` fallback; `drumkit` is skipped).

The live player's page has play/stop, a section timeline you can click to jump, the source with an
Apply button (Ctrl/⌘+Enter) and any errors. An edit with errors is not applied; the previous version
keeps playing. Tick **Live controls** to play the song in real time with per-track mute, solo, level
and instrument, and speed and key changes, heard within about 0.2 s.

`python3 scripts/encode-ogg.py song.wav song.ogg` (needs the `soundfile` Python package) encodes a
render to Ogg Vorbis at a tenth of the size, still looping seamlessly.

## Environment variables

| Variable | What it does |
| --- | --- |
| `SALT_SAMPLES` | Where free libraries are downloaded and found. Default `~/Music/salt-samples` |
| `SALT_CONFIG` | The config file (the chosen sample sources and the linked SoundFont). Default `~/.config/salt/config.json`; your own `catalog.json` and the sound map `sounds.json` sit beside it |
| `SALT_NO_SAMPLES` | Set (to anything but empty or `0`) for the samples-free version, like `--no-samples` |
| `SALT_PROFILE` | Set to print where render time goes (`render --profile` sets it) |
| `SALT_LOGIC_LIBRARY` | A Logic Pro library bundle somewhere other than `~/Music` or the root of a drive (macOS) |
| `SALT_PORT` | The live player's port. Default 7878 |
| `SALT_NO_BROWSER` | Set to keep `record_melody` from opening the player page in your browser |
| `NO_COLOR` | Turn off coloured error messages |

The defaults are under your home folder: `HOME`, or `USERPROFILE` on Windows when `HOME` is not set.

## Performance

Release build on an Apple M-series Mac, with the samples the songs name installed:

| Song | Audio | Offline render | Peak memory |
| --- | --- | --- | --- |
| `orchestral_great_hall` (VSCO orchestra, Salamander piano) | 102 s | 0.6 s | 100 MB |
| `lofi_rainy_window` (Salamander, VSCO, Logic drum kit) | 140 s | 2.2 s | 162 MB |
| `rock_gravel_road` (Logic bass and drum kit) | 84 s | 0.8 s | 85 MB |
| `chiptune_megabolt_stage` (built-in sounds) | 78 s | 0.2 s | 91 MB |

Samples are read when a note first needs them, only as far as the notes play, and kept as 16-bit;
a drum kit loads only the drums the song uses. Most of the peak is the whole-song mix buffers of
an offline render. In a game, `GameMusic` holds `orchestral_great_hall` in about 10 MB once it is
rendered (55 MB at the peak while rendering), or under 1 MB streamed from disk;
`cargo run --release --no-default-features --example game_memory -- song.slt` measures your songs.

## Architecture

The `salt` library (`src/lib.rs`) and the `salt-lang` binary (`src/main.rs`):

| Module | What it does |
| --- | --- |
| `scanner` | Source text to tokens; the language version |
| `parser` | Tokens to bytecode, with error messages and suggestions |
| `chunk` | The bytecode (16-bit operands, string table) |
| `vm` | Runs the bytecode and builds the song |
| `driver` | The compile pipeline shared by the CLI, the MCP server and games |
| `error` | Compiler-style error reports |
| `music` | Song model, instruments, drum synthesis, the offline renderer, WAV output |
| `sampler` | Sampled instruments (EXS, SFZ, folders) and audio file reading |
| `soundfont` | SoundFonts (`.sf2`, `.sf3`) |
| `daw` | Other samplers' instruments: Decent Sampler (`.dspreset`) and Ableton Live (`.adv`, `.adg`) presets |
| `ext_audio` | Compressed audio through macOS AudioToolbox (macOS only) |
| `reverb` | The hall reverb and recorded rooms (impulse responses) |
| `effects` | A line's effect chain (`drive`, `crush`, `lowpass`, `highpass`, `eq`, `compress`) and its sends to the hall and the echo (`reverb`, `delay`) |
| `automation` | Ramps (`ramp pad lowpass 300 to 9000 bars 5-8`): a line's settings moving over a section; parameters the game sets, and the mix they make |
| `snes` | The Super Nintendo sound chip (`snes N`) |
| `realtime` | Note-by-note playback with live changes (`Player`, `Performance`) |
| `game` | The game music player (`GameMusic`): sections, layers, stingers, rules, export and streaming |
| `rules` | A song's rules and events (`choose`, `on`, `when`, `every`): parsing, checking, and the engine that runs them |
| `ffi` | The C API behind `include/salt.h` |
| `analysis` | `analyze_song`, `mix_levels`, tuning, the instrument catalog |
| `brief` | A song's brief: a description in words turned into what the song should be, and the check against it |
| `compose` | Writes whole songs from a brief, in about a hundred genres (`compose_song`, `salt-lang mood`) |
| `listen` | Hears recordings (tempo, key, chords, drums, a hummed melody) and writes them down as a salt sketch |
| `score` | MusicXML sheet music |
| `midi` | Standard MIDI files: a song out to a DAW, and a MIDI file in as a salt song |
| `synth` | Synth patches: oscillators with unison, a filter and its envelope, envelopes and LFOs |
| `upgrade` | Moves songs to the current language version |
| `setup` | Sample sources, the config file, the linked SoundFont and downloads |
| `soundmap` | The sound map: your SoundFonts matched to the instruments compose writes (`salt-lang setup map`) |
| `wasm` | Salt in a web page (`bindings/web`): compile and render with the built-in sounds |
| `live` | The looping live player with hot swapping (`playback` feature) |
| `web` | The live player's web page (`playback` feature) |
| `mcp` | The MCP server (`playback` feature) |
| `mood` | `salt-lang mood`, background music that follows what you are doing (in the binary) |

## Contributing

Bug reports and ideas are welcome as issues at <https://github.com/SaltyScientistStudios/salt/issues>.
The repository does not take pull requests.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT)
at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
salt by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any
additional terms or conditions.
