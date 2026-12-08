---
name: salt
description: Write, play, check and render music with salt, a text music language and audio engine for games. Use when the user wants a song, game music (themes, loops, battle or menu music, adaptive layers), a jingle or sound for an app, or wants to edit, analyse, balance or export a .slt file.
---

# Writing music with salt

Salt songs are text (`.slt` files). You cannot hear them, so salt gives you tools that listen for you.
They come from the `salt-lang` program, which the user installs with `cargo install salt-lang`
(Rust's installer; see https://rustup.rs if they don't have it).

Run `salt-lang` with the commands below. Check first with `salt-lang --help`; if it is missing,
tell the user how to install it and stop. If salt's tools (`salt_reference`, `check_song`,
`play_song` and the rest) are already available in this session, you may use them instead: each
does the same as the command beside it.

| Step | Tool, if available | Command line |
| --- | --- | --- |
| Samples | `setup_samples` | `salt-lang setup`, `salt-lang setup use <sources>`, `salt-lang setup download <libraries>`, `salt-lang setup soundfont <file.sf2>`, `salt-lang setup map [folder]` |
| Language | `salt_reference` | `salt-lang reference` |
| Examples | `song_examples` | `salt-lang examples`, then `salt-lang examples <name> > song.slt` |
| Plan | `plan_song` | `salt-lang plan "<the user's words>"` |
| Instruments | `instrument_catalog`, `find_instruments` | `salt-lang catalog`, `salt-lang instruments <query>` |
| Check | `check_song` | `salt-lang check song.slt` |
| Listen | `analyze_song`, `mix_levels`, `show_notes` | `salt-lang analyze song.slt`, `salt-lang levels song.slt`, `salt-lang notes song.slt <section>` |
| Tuning | `check_tuning` | `salt-lang tuning <instrument file>` |
| Play | `play_song` | `salt-lang live song.slt` (run it in the background; it reloads when the file is saved and prints the player's URL) |
| Export | `render_song` | `salt-lang render song.slt -o song.wav [--loop]` |
| Game music | `game_music` | `salt-lang game song.slt` (type `i 2` for intensity, a section name to switch, `sting <section>`) |
| Export for a game | `export_song` | `salt-lang export song.slt -o <folder>` |
| MIDI out | `export_midi` | `salt-lang score song.slt -o song.mid` |
| MIDI in | `import_midi` | `salt-lang import song.mid -o song.slt` (then name the parts, pick instruments, check it) |
| Hum a melody | `record_melody` | (the live player's page records it; with `play_along` the song plays while they hum) |
| From a recording | `listen_audio` | `salt-lang listen song.wav -o sketch.slt`; one voice (a hum): `salt-lang listen hum.m4a --melody --bpm 100` |

## Workflow

1. **Samples, once.** Look at what is set up (`setup_samples` or `salt-lang setup`). If nothing is
   chosen, tell the user what was found (Logic Pro or GarageBand libraries, Ableton Live and Decent
   Sampler instruments, the free libraries salt can download, their own SoundFonts) and ask which
   to use. Download only with their OK, and say the size. Built-in synthesized sounds always work.
   A user with a General MIDI SoundFont of their own can link it for composed music
   (`setup_samples` action `soundfont`, or `salt-lang setup soundfont <file.sf2>`), or map all their
   SoundFonts to instruments (action `map`, or `salt-lang setup map`; the map is used in place of a
   linked font, and `none` undoes either); ask first, and keep songs on them out of games.
   docs/SOUNDS.md in the salt repository is the step-by-step guide.
2. **Learn the language.** Read the reference once, and the example closest to the request (game
   themes: adventure, village, battle; or lofi, rock, orchestral, chiptune, trap, funk, jazz) as a
   template.
3. **Choose instruments** from the catalog (measured tuning, a declaration line to copy). Give every
   sampled instrument a built-in fallback: `instrument flute = "..." or flute`.
4. **Plan, then write.** When the user describes the song in words, plan it into a brief first (the
   plan step above): their words kept in `brief "..."`, what they asked for in lines, and what you
   chose marked `// chosen`. Show them the brief before writing notes. Then form, chords per section,
   one short motif the song develops. Write the song to a `.slt` file in the user's project, the
   brief at the top.
5. **Check** until there are no errors, no "Arrangement:" notes and no `!` in BRIEF.
6. **Listen through the tools.** Analyze after every significant change: compare its chords with what
   you meant, fix clashes and sour melody notes, keep the loudest section late, give the melody rests.
   Balance with the levels report and `volume` on lines until the tune leads. Show the notes of bars
   that look wrong.
7. **Let the user hear it.** Start the live player once and give the user its URL; it swaps each saved
   version in at the next bar line.
8. **Export.** Render to WAV: `--loop` (or `loop: true`) for seamless background music, without it for
   a version that rings out.

## Game music

- Sections are game states that loop until the game switches; `layer N` parts come in as intensity
  rises. Write sections as whole-bar loops with a calm, complete layer 0.
- Music a game plays live (`salt::realtime::Player`) ships its raw samples inside the game. Use only
  instruments the catalog marks **[ships]** (the `ship_*` set, VSCO, Salamander), built-in sounds or
  synth patches.
  Logic, GarageBand, Ableton, Decent Sampler libraries, Sonatina and the user's own SoundFonts are for
  music rendered to WAV. Never use ripped game audio.
- `snes 1` gives any song the sound of the Super Nintendo's sound chip.
- For electronic sounds, write a synth patch (`patch name`, `osc`, `unison`, `filter`,
  `filter_envelope`, `envelope`, `pitch_envelope`, `lfo`, `drive`, `end_patch`; the reference has the
  words). Salt makes the sound itself, so a patch needs no samples and ships in any game.
- Each line can carry its own effects after the instrument (or a drum, before its pattern), run in the
  order written: `drive`, `crush`, `snes`, `lowpass`, `highpass`, `eq` (`eq 300 -4`, `eq low 120 3`,
  `eq high 8000 -2`), `compress`, then the sends `reverb N` (how much
  of the line goes to the song's hall; `reverb 0` keeps it dry) and `delay N` (a beat-long echo):
  `piano reverb 0.5 volume 1.6 mf ...`, `bass reverb 0 lowpass 900 ...`, `snare reverb 0.7 "..."`.
- `ramp` moves a line's setting over a section, as automation does in a DAW: `ramp pad lowpass 300 to
  9000`, `ramp hihat volume 0 to 1 bars 1-4`, `ramp pad pan -0.8 to 0.8 bar 8` (volume, pan, reverb,
  delay, lowpass, highpass, drive, crush). Builds, fade-ins and sweeps come from ramps.
- For game music that follows the game's own numbers, declare a parameter outside the sections
  (`param danger`, `param underwater 0.2`) and ramps that follow it: `ramp layer 2 volume 0 to 1 with
  danger`, `ramp mix lowpass 20000 to 600 with underwater`. The game calls `set_param`.
- When the music should decide for itself, write rules outside the sections instead of asking the
  game to switch: `choose` picks the section from the game's state (`combat if danger at least 0.6
  held 1 bar`), `on hit: stinger thud` answers an `event` the game triggers, `counter`s count,
  and `cue drop` tells the game something. `salt-lang rules song.slt --inputs calls.txt` shows
  what the rules do with a list of game calls; check that before calling the song done.
- Hear it as the game will before calling it done: play it as game music at intensity 0 (is layer 0
  complete on its own?), raise the intensity, switch sections at the next bar and at the section's
  end, and fire the stingers. Then export the stems and `song.json` for the game.
