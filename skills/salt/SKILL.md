---
name: salt
description: Write, play, check and render music with salt, a text music language and audio engine for games. Use when the user wants a song, game music (themes, loops, battle or menu music, adaptive layers), a jingle or sound for an app, or wants to edit, analyse, balance or export a .slt file.
---

# Writing music with salt

Salt songs are text (`.slt` files). You cannot hear them, so salt gives you tools that listen for you.
The `salt` MCP server provides them; it runs the `salt-lang` program, installed with
`cargo install salt-lang`. If the tools are missing, tell the user to install it and restart the session.

## Workflow

1. **Samples, once.** Call `setup_samples`. If nothing is chosen yet, tell the user what it found
   (Logic Pro or GarageBand libraries, the free libraries salt can download, their own SoundFonts) and
   ask which to use. Download only with their OK, and say the size. Built-in synthesized sounds always work.
2. **Learn the language.** Call `salt_reference` once, and `song_examples` with the closest genre
   (game themes: adventure, village, battle; or lofi, rock, orchestral, chiptune, trap, funk, jazz)
   for a complete template.
3. **Choose instruments** with `instrument_catalog` (measured tuning, a declaration line to copy).
   Give every sampled instrument a built-in fallback: `instrument flute = "..." or flute`.
4. **Plan, then write.** Form (intro, A, B, A', bridge, climax, ending), chords per section, one short
   motif the song develops. Write the song to a `.slt` file in the user's project.
5. **Check** with `check_song` until there are no errors and no "Arrangement:" notes.
6. **Listen through the tools.** `analyze_song` after every significant change: compare its chords
   with what you meant, fix clashes and sour melody notes, keep the loudest section late, give the
   melody rests. Balance with `mix_levels` and `volume` on lines until the tune leads. Use
   `show_notes` on bars that look wrong.
7. **Let the user hear it.** `play_song` with the file `path` opens a live player page (URL in the
   result) and swaps each new version in at the next bar line, so call it after every edit.
8. **Export.** `render_song` with no source renders exactly what is playing: `loop: true` for seamless
   background music, `false` for a version that rings out.

## Game music

- Sections are game states that loop until the game switches; `layer N` parts come in as intensity
  rises. Write sections as whole-bar loops with a calm, complete layer 0.
- Music a game plays live (`salt::realtime::Player`) ships its raw samples inside the game. Use only
  instruments `instrument_catalog` marks **[ships]** (the `ship_*` set, VSCO, Salamander) or built-in
  sounds. Logic, GarageBand, Sonatina and the user's own SoundFonts are for music rendered to WAV.
  Never use ripped game audio.
- `snes 1` gives any song the sound of the Super Nintendo's sound chip.
