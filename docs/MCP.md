# salt for AI agents (MCP server)

`salt-lang mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server over stdio.
It lets an AI coding agent write music in salt, compile it, look at how it sounds, play it on your
speakers while you listen, and render it to WAV.

Salt suits agents because a song is plain text that compiles with precise errors (line, column,
the problem underlined and a suggested fix), and because the agent can "hear" through
`analyze_song`: it reports the arc, the chords that actually sound, clashes, sour notes, the
melody's shape, tuning and the balance of the mix in words and numbers.

## Install

First install the command line tool (see the [README](../README.md#install)) so `salt-lang` is on
your PATH:

```bash
cargo install salt-lang
```

### Claude Code

Plugin (Claude Code 2.1.275 or later):

```text
/plugin install salt-lang --marketplace SaltyScientistStudios/salt
```

On older versions, in two steps:

```text
/plugin marketplace add SaltyScientistStudios/salt
/plugin install salt-lang@salt
```

The plugin adds a skill that teaches the workflow below (write, check, analyze, play, render). With
the MCP server added (next), the agent uses its tools; without it, it runs `salt-lang` on your PATH.

Or add only the MCP server:

```bash
claude mcp add --transport stdio salt --scope user -- salt-lang mcp
```

### OpenAI Codex

```bash
codex mcp add salt -- salt-lang mcp
```

or in `~/.codex/config.toml`:

```toml
[mcp_servers.salt]
command = "salt-lang"
args = ["mcp"]
```

### Claude Desktop

In `claude_desktop_config.json`:

```json
{"mcpServers": {"salt": {"command": "salt-lang", "args": ["mcp"]}}}
```

If the client cannot find `salt-lang`, give the absolute path (`~/.cargo/bin/salt-lang` after
`cargo install`).

### Other clients

Any MCP client that starts a stdio server works: the command is `salt-lang` with the argument `mcp`.
`python3 scripts/mcp-call.py <tool> '<json>'` calls one tool over stdio the way a client would,
for testing the server or for agents that cannot load MCP servers.

## Tools

| Tool | What it does |
| --- | --- |
| `salt_reference` | The language reference, with advice on writing songs that sound good. Read it first. |
| `song_examples` | Complete example songs to use as templates: game themes (adventure, village, battle) and genres (lofi, rock, orchestral, chiptune, trap, funk, jazz). |
| `setup_samples` | Which sample libraries are on this machine and in use; choose them, download the free ones, link the user's own General MIDI SoundFont for composed music (`soundfont`), or match all their SoundFonts to instruments in a sound map (`map`), so each composed song takes one palette (a folder of fonts, or a General MIDI bank). It asks the user first. The map wins over a linked font, and composed songs on either stay on this machine. See [SOUNDS.md](SOUNDS.md). |
| `instrument_catalog` | Recommended sampled instruments that are installed, grouped by role, with measured tuning, a declaration to copy, and `[ships]` on those whose license lets them go inside a game. |
| `find_instruments` | Every sampled instrument on this machine (Logic `.exs`, `.sfz`, SoundFont presets, Decent Sampler presets, Ableton Live Sampler and Simpler presets), filtered by a query. |
| `plan_song` | Turn the user's description of a song into a brief: their words, what they asked for (tempo, key, form, climax, lead, parts, length, game or track) and what the agent chose, for the top of the song. Also what salt read from the words: a matching example, and the composer's genres part by part. |
| `compose_song` | salt's composer writes a whole song in a genre (about a hundred, in twelve families) or a mix of genres by part ("bossa nova verses with a rock chorus"): its own grooves, harmony, bass lines, shippable instruments and effects, in focus, work and tension sections with `layer N` parts and a `done` stinger. A starting point to edit; the same words and `seed` write the same song. With a sound map or a linked SoundFont (`setup_samples`) it plays on the user's own fonts, and the song stays on this machine. |
| `check_song` | Compile without playing: errors with line numbers and suggestions, or the arrangement and length, and which lines of the song's brief it meets. |
| `analyze_song` | How the song sounds, for writers who cannot hear it: loudness of each section (the arc), the key and the chords that sound in each bar, semitone clashes, sour melody notes, the melody's range, steps, rests and recurring figures, registers, measured tuning, built-in sounds that listening tests rated grating, and the balance of the mix. |
| `show_notes` | One section bar by bar: every part's notes by name with beat and length, and the chord. |
| `mix_levels` | How loud each part is in each section (each rendered alone), and what buries the tune or cannot be heard. |
| `check_tuning` | How far a sampled instrument is from A440, and the `tune` value that fixes it. |
| `play_song` | Play a song in the live player, looping. Call it again after each edit: the new version swaps in at the next bar. Returns the player page's URL. |
| `control_player` | Stop, resume, restart, jump to a section, or set the volume. |
| `player_status` | Position, section, version, and errors from the latest edit. |
| `render_song` | Write a WAV. With no song given, renders exactly what is playing; `loop: true` for a seamless game loop. `sections` and `layer` render part of the song: one section, or one intensity layer's stem. It writes over a WAV it rendered earlier in the session, and over any other only with `overwrite: true`. |
| `game_music` | Play the song the way a game plays it: start at an intensity, raise it so `layer N` parts come in, switch sections at the next beat, bar or section end, queue one, fire a stinger, and hear each transition. |
| `listen_audio` | Hear a recording and write a salt sketch to start from. `mode: "song"` (default): the tempo and bar lines, key, the chord in each half bar, kick, snare and hi-hat patterns, each bar's loudness, the parts (with parts that sound alike named alike), and the lead line and bass line note by note. The lead from a full mix is a first draft: where another part is louder it follows that part, so check it against the recording, or have the person hum it with `record_melody`. `mode: "melody"`: one voice (a hum, a sung line, a solo, a vocal stem) note by note, named after allowing for a voice that is out of tune. |
| `record_melody` | Let the person hum, sing or whistle into their microphone on the live player's page, and write it down as notes and a salt sketch. With `play_along` the song plays while they record, and the notes land on its bars, key and beat. The take is kept as a WAV for `listen_audio`. |
| `export_song` | Write what a game ships: one WAV per section and layer, and `song.json`. `GameMusic::load_rendered` (Rust) or `SaltMusic.LoadRendered` (Unity, Godot) plays it without sample libraries. It writes over an earlier export (a folder whose `song.json` salt wrote), never over WAV files in another folder. |
| `export_midi` | Write a standard MIDI file for a DAW or notation program: a tempo track with the meter, key and section markers, a track per instrument line (General MIDI program guessed from the sound, volume and pan as controllers), the drums on channel 10. Swing and dynamics are kept; effects and samples are not. It writes over a MIDI file salt wrote earlier, and over any other only with `overwrite: true`. |
| `import_midi` | Read a MIDI file (format 0 or 1) into a salt song: notes on a sixteenth grid with ties and chords, dynamics from velocities, channel 10 as drum patterns, 8-bar sections written once when they repeat, the key from the file or guessed from the notes. Returns the song and a report; `path` also writes the `.slt` (never over an existing file). |

Songs can be passed as `source` text, as a `path` to a `.slt` file, or both (the source is
written to the file, which the player then watches, so you can edit it too). A `path` on its own
is read only if it is a `.slt` file of at most 4 MB that reads as salt: errors quote the faulty
lines of a song, never the lines of some other file named like one. Every tool that takes a song
also takes `samples: false` for the samples-free version. salt never writes through a symbolic
link: a `path` or `output` that is one is refused, so a link named like a song cannot replace
another file.

The same checks are on the command line: `salt-lang check`, `analyze`, `levels`, `notes`,
`tuning` and `catalog`.

## The workflow

1. **Samples, once.** `setup_samples` reports what is installed. The agent asks you which
   sources to use and whether to download the free libraries (sizes included), and only then
   chooses or downloads.
2. **Learn.** `salt_reference`, then `song_examples` for the genre.
3. **Plan.** When you describe the song in words, the agent calls `plan_song` and shows you a brief
   (see [LANGUAGE.md](LANGUAGE.md#briefs-what-the-song-is-meant-to-be)) before writing notes: what
   you asked for, and what it chose, marked `// chosen`. Change any line you like.
4. **Write and check.** Write the `.slt` file, brief at the top, and call `check_song` until there
   are no errors, no `Arrangement:` notes and no `!` in `BRIEF`.
5. **Listen through the analysis.** `analyze_song` after every significant change; fix the clashes,
   sour notes, tuning and balance it flags. `show_notes` and `mix_levels` look closer.
6. **Play.** `play_song` opens the live player at `http://127.0.0.1:7878/`, or the next free port
   (set `SALT_PORT` for another one): play/stop, a section timeline, the source with an Apply
   button, and errors. Each edit swaps in at the next bar line; an edit with errors is not applied
   and the previous version keeps playing.
7. **Render.** When you are happy, `render_song` with no source exports exactly what is playing.
8. **For a game,** `game_music` plays the song as the game will: start it at intensity 0, raise the
   intensity, switch sections and fire stingers, and listen to each change. `export_song` then writes
   the stems and `song.json` the game loads.

## Your own instruments in the catalog

Your own instruments (SoundFont presets, sample folders) can join the catalog: list them in
`~/.config/salt/catalog.json` (beside the config file, see `SALT_CONFIG`) with a role, the measured
`tune` and a note, and `instrument_catalog` shows the ones whose files exist:

```json
[{"group": "My SoundFonts", "name": "harp_", "path": "~/Documents/soundfonts/Font.sf2#Harp",
  "role": "harp: arpeggios", "tune": 13, "fallback": "harp", "note": "soft"}]
```

A role starting `DRUMKIT` gives a `drumkit` line, one starting `DRUM ` a `sample` line.
`"avoid": "why"` marks a sound you do not want used (with `"avoid_as": "lead"` to allow it
outside the melody): the catalog shows it as AVOID and `analyze_song` warns when a song uses it.
