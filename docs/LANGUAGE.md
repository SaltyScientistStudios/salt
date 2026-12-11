# The salt language

A salt song is a text file (`.slt`). It starts with `@salt 1`, sets the tempo and key, defines
sections of music, and ends with the order to play them in. `//` starts a comment, and every
statement sits on its own line.

AI agents get the same reference, tuned for writing songs, from the MCP tool `salt_reference`,
and complete songs from `song_examples` (also in [`examples/songs/`](../examples/songs/)).

- [Song settings](#song-settings)
- [Versions](#versions)
- [Sections and arrangement](#sections-and-arrangement)
- [Melody](#melody)
- [Expression](#expression)
- [Phrases](#phrases)
- [Synth patches](#synth-patches)
- [Sampled instruments](#sampled-instruments)
- [Drums](#drums)
- [Game music: layers and stingers](#game-music-layers-and-stingers)
- [Leave space](#leave-space)
- [Scales](#scales)
- [Errors](#errors)
- [Limits](#limits)
- [Other statements](#other-statements)

## Song settings

```salt
@salt 1                // the language version the song is written in: the first line
tempo 92               // quarter notes per minute (10-1000); `bpm 92` is the same
time_signature 6/8     // a bar holds N*4/M quarter notes: 4/4 = 4, 3/4 = 3, 6/8 = 3, 7/8 = 3.5
key A minor            // the key: spelling, scale degrees, the analysis (`scale A_minor` is the same)
transpose 3            // move every note up 3 semitones (also per section or per line, -48..48)
swing 0.66             // 0.5 is straight, 0.66 triplet swing, 0.8 the most (also per section)
reverb 0.3             // 0..1, the song's hall; each line sends this much unless it sets its own
master compress 0.3 limit 3  // the master bus over the whole mix (see "The master bus")
loop 2                 // outside a section: repeat the whole song

section a
  piano h.A4 | h.E4 |
end
```

## Versions

The language has a version (`salt::scanner::LANGUAGE_VERSION`, now 1), and every song says
which one it is written in with `@salt 1` as its first line. A song for a newer version is refused
with a message saying so. When the syntax changes, the new version is gated on that line and
`salt-lang upgrade` moves songs forward: today it rewrites scale-degree notes as note names and
adds the `@salt` line, then compiles both and compares them note for note, refusing an upgrade that
would change a note.

## Sections and arrangement

```salt
@salt 1
section intro
  strings h{C} h{G} |
end

section verse
  tempo 100            // tempo, time_signature, key, division and `loop N` here apply to this section only
  piano q{F} q{F} h{G} |
end_section            // `end` and `end_section` are the same

play intro, verse*2, intro    // without `play`, sections play in the order written
```

A section lasts as many whole bars as its longest line, silent bars at the end included. Shorter drum
patterns repeat to fill it, each over the bars it was written in; melodic lines do not repeat, so write them out to the full length (with `then`, wrapped lines or phrases).

## Melody

A note is a length, an optional `.` (dotted, ×1.5), then a note name or `_` (rest):

| | `w` | `h` | `q` | `e` | `s` |
|---|---|---|---|---|---|
| beats | 4 | 2 | 1 | ½ | ¼ |

- Note names: a letter, an optional `#` or `b`, an octave: `C4` is middle C, `A4` 440 Hz, `F#3`, `Bb2`.
  Notes go from C0 to C9.
  They are absolute: changing `key` does not move them. To play a song in another key,
  use `transpose N` (D minor to F minor is `transpose 3`).
- Write the length only when it changes: in `q.A4 eD5 _ F5 qE5` the `_` and `F5` are eighths.
  A line (and a phrase) gives its first note a length.
- Chords: `q{Dm7}` is a chord symbol, its root in the line's `octave` and its tones above (`{C/E}`
  puts the E below); `h[F3 A3 C4 E4]` is an exact voicing; `qD5 & F5 & A5` stacks tones on a note.
  Chord kinds: m, 5, 7, maj7, m7, mmaj7, m7b5, dim, dim7, aug, sus2, sus4, 7sus4, 6, m6, 6/9, m6/9,
  add9, madd9, 9, m9, maj9, 11, m11, 13, m13, maj13, 7b9, 7#9, 7#11, maj7#11, 7b13. The usual other
  spellings work too (`min`, `-`, `M7`, `o`, `o7`, `ø`, `+`, `sus`).
- Scale degrees still work and suit phrases you move around: `q5` is the key's 5th degree in the
  line's `octave` (1 the root, 8 the root an octave up, 0 the step below; `q7b` flat, `e4s` sharp).
  `hook+2` moves a phrase two steps up the key, written in degrees or in note names.
- `|` is a bar line. Each bar a `|` closes (the first one on a line too) is checked against the
  time signature.
- Each instrument line starts at the top of the section, so lines play together.
- `then ...` continues the previous instrument line on a new line. A long line can also wrap:
  a line of notes indented further than the instrument's name carries on the line above it.
  The wrapped line may start with anything a note line can (a note, `|`, a phrase, a dynamic
  mark); a tab counts as reaching the next multiple of four columns.
  ```salt
  acid octave 2 eA2 A2 A3 A2 C3 A2 G3 A2 | eA2 A2 E3 A2 C4 A2 G3 E3 |
                eA2 A2 A3 A2 C3 A2 G3 A2 | eF2 F2 F3 F2 G2 G2 G3 G2 |
  ```
- `~` between two notes slides from one into the other: `qA4 ~ hA5`.
- Dynamic marks read as labels: `mf: hook hook+2`.

```salt
@salt 1
time_signature 3/4
key A minor

section a
  celesta eA5 C6 E6 A6 E6 C6 | h.E6 | eA5 C6 E6 A6 E6 C6 | h.A5 |
  strings octave 3 volume 0.6 h.{Am} | h.{E7} |
  then    h.{Dm} | h.{Am} |
end
```

Melodic instruments: piano, epiano, guitar, overdrive, upright, sax, harpsichord, vibes, marimba,
bass, sub, 808, lead, pad, strings, brass, flute, harp, pluck, celesta, bell, organ, choir, saw, square,
sine, triangle. Settings after the instrument name apply to that line: `octave N` (0-8),
`volume N` (0-2). Each instrument has a natural default octave (bass 2, guitar 3, celesta 5, …).
The statements `scale`, `octave`, `transpose`, `wave <instrument>` and `volume` set the default for
the lines after them (inside a section until `end_section`, outside for the whole song). `wave` is
what a plain `synth q1 q3` line plays (piano by default), and what a line of bare notes with no
instrument name plays; bare note lines carry on where the bare line before them ended.
`synth flute q1 q3` is the same as `flute q1 q3`.

## Expression

```salt
@salt 1
key C major
humanize 0.3                                   // notes drift a little off the grid, like a player

section a
  strings octave 4 pp < w1 & 3 & 5 ff |        // a swell inside one held chord
  flute   octave 5 p q5 q3 < q5 q8 f |         // dynamics last until the next mark
  harp    release 0.05 e1 e5 e8 e5 h1 |        // damped: short release
  choir   octave 3 attack 0.4 w1 & 5 |         // slow fade-in
end_section
```

- Dynamic marks `ppp pp p mp mf f ff fff` set how hard the following notes are played; each line
  starts at `mf`. Sampled instruments switch to their recorded soft or loud layer.
- `<` and `>` are hairpins: the notes up to the next mark get gradually louder or softer.
  That mark goes on the same line, and is louder than where `<` starts (softer for `>`).
- `attack N` and `release N` (seconds, 0-4) go after the instrument, like `octave` and `volume`.
  Without them, sampled notes ring on with the library's own release.
- `humanize N` (0 to 1) varies timing and touch slightly; song-wide or per section.
- Songs render in stereo. Instruments sit where they usually do (violins left, cellos
  and basses right, harp left, horns slightly left, trumpets and trombones right, hats and
  ride right); `pan N` (-1 left to 1 right) after an instrument places a line yourself.
- Notes that follow straight on from each other in a sustained line (strings, winds,
  brass, choir) play legato: the next note skips its attack and the two overlap, so a
  melody connects instead of restarting on every note.
- `reverb N` (0 to 1) is a concert hall: early reflections and a long tail that darkens
  as it fades, different on each side. 0.3 is a studio, 0.5 a hall, 0.8 a cathedral.
  Outside sections it sets the hall for the whole song; after an instrument or drum it sets
  how much of that line goes into it (see [Effects on a line](#effects-on-a-line)).
- `room "Prince Hall"` puts the song in a recorded space instead: any impulse response
  (.wav, .aif, Logic's .SDIR) by path, or, on a Mac with Logic Pro's library, part of a name
  from it (halls, churches, chambers, plates). `reverb` then sets how much of the room is heard.
- `drive N` (0 to 1) after an instrument runs the whole line through a guitar amp
  (soft clipping and a speaker cabinet): 0.6 for power chords, 0.4 for a singing lead.
  Chords distort together, as on a real amp. It suits a sampled clean guitar best:
  ```salt
  @salt 1
  tempo 140
  instrument strat = "/Library/Application Support/Logic/Sampler Instruments/08 Guitars/Vintage Strat.exs" or guitar

  section riff
    strat drive 0.6 eE3 & B3 E3 & B3 G3 & D4 G3 & D4 A3 & E4 A3 & E4 G3 & D4 F#3 & C#4 |
  end
  ```
- `snes N` (0 to 1) gives a line the Super Nintendo's sound chip: played at 32 kHz,
  stored as BRR samples (a gritty edge on quiet tails) and read through the chip's
  gaussian interpolation (soft, rounded highs). Set for the whole song (`snes 1` at the
  top) it reaches the drums too. Any free sample comes out sounding like a cartridge,
  with no game's recordings involved.

### Effects on a line

After an instrument (or a drum, before its pattern), a line can carry its own effects, like
`volume` and `pan`:

```salt
@salt 1
tempo 100
reverb 0.3                                         // the hall, and what every line sends it

section a
  piano   reverb 0.5 volume 1.6 mf q1 q3 q5 q3 |   // the melody further into the hall
  epiano  delay 0.25 h{Dm7} h{G7} |                // an echo a beat later, left then right
  bass    reverb 0 lowpass 900 hD2 hG1 |           // dry and dark
  pad     eq 300 -4 eq high 8000 -2 h{Dm7} h{G7} | // less mud, softer highs
  lead    compress 0.5 q1 q3 q5 q3 |               // its quiet notes come up
  guitar  crush 0.3 drive 0.6 e1 & 5 e1 & 5 q_ h_ | // bit-crushed, then through the amp
  snare   reverb 0.7 volume 0.8 "....x.......x..."  // a drum line takes them too
  hihat   highpass 6000 pan 0.4 "x.x.x.x.x.x.x.x."
end
```

| Setting | What it does |
| --- | --- |
| `drive N` (0-1) | A guitar amp: soft clipping and a speaker cabinet |
| `crush N` (0-1) | A bit crusher: fewer bits and a lower sample rate (1 is 4 bits at about 2.8 kHz) |
| `snes N` (0-1) | The Super Nintendo's sound chip |
| `lowpass N` (20-20000 Hz) | Cuts what is above N: darker, further away |
| `highpass N` (20-20000 Hz) | Cuts what is below N: thinner, out of the bass's way |
| `eq N dB` (20-20000 Hz, -24 to 24 dB) | Louder or softer around N, about an octave and a half wide: `eq 300 -4` takes out mud, `eq 3000 2` brings a tune forward |
| `eq low N dB`, `eq high N dB` | Louder or softer below N (`eq low 120 3`: more weight) or above it (`eq high 8000 -2`: less fizz) |
| `compress N` (0-1) | Evens the line out at the same overall loudness: the loud parts go down and the quiet notes come forward. More is a lower threshold and a higher ratio |
| `reverb N` (0-1) | How much of the line goes to the song's hall (0: dry) |
| `delay N` (0-1) | How much goes to the echo: one beat later on the left, then softer and darker repeats right and left |

- **The order you write is the signal path.** `crush 0.3 drive 0.6` crushes the guitar and then
  distorts the result; `drive 0.6 crush 0.3` crushes the distorted sound. The notes of a line
  are mixed first and go through the chain together, so a chord distorts as one.
- `volume` is the line's level going in; `pan` places what comes out.
- `reverb` and `delay` are sends, after the chain: one hall and one echo run over everything
  the lines send them. A line without `reverb` sends the song's amount; with no song-wide
  `reverb`, only the lines that ask for it are in the hall. The echoes themselves stay dry.
- The echo is one beat long at the tempo the song opens with.
- `snes` first on a line plays the chip on each note, as the console does; after another
  effect, it runs at that point of the chain.
- Each effect appears once in a chain: written again, it moves to the end with its new amount,
  and `drive 0`, `crush 0`, `snes 0` or `compress 0` take it out (so a line can undo a song-wide
  setting). EQ bands are the exception: a line can carry several, and a band written again with
  the same shape and frequency replaces the old one (`eq 300 0` takes it out).
- `compress` measures against the line's own peak, so a quiet line is evened out as much as a
  loud one. On a drum line it runs on each hit, like the other effects, and brings up the hit's
  body and tail: `snare compress 0.5 "..."` is a fuller snare.
- Outside sections, `drive`, `crush`, `lowpass`, `highpass`, `eq`, `compress` and `delay` start
  every instrument line's chain; drum lines keep their own.
- Game stems and the real-time player use the same chains and sends: an exported stem
  carries its lines' reverb and echo.

### The master bus

A `master` line (outside sections) runs a chain over the whole mix, after every line, the hall
and the echo, as a mastering engineer would:

```salt
@salt 1
tempo 100
master eq low 30 -6 eq high 8000 2 compress 0.3 loudness -16

section a
  piano mf q1 q3 q5 q8 | h5 h3 |
  bass hD2 hA1 | hG1 hA1 |
end
play a
```

| Setting | What it does |
| --- | --- |
| `eq N dB`, `eq low N dB`, `eq high N dB` | A band or a shelf over the whole mix, as on a line |
| `lowpass N`, `highpass N` (20-20000 Hz) | `highpass 30` takes out rumble no speaker plays |
| `compress N` (0-1) | The glue compressor: both channels together, from 2 dB under the peaks at 0 to 16 dB at 1, at 1.5:1 up to 4:1; it lets each hit's first 10 ms through and recovers over 150 ms |
| `limit N` (0-24 dB) | N dB louder, into a limiter that holds every peak at -1 dBFS |
| `loudness N` (-40 to -5 LUFS) | The level to reach: the integrated loudness of EBU R128, with the limiter holding the peaks |

- The bands, filters and compressor run in the order written; then the mix is set to its level
  and goes through the limiter. Several `master` lines add to one chain, in order.
- Without `limit` or `loudness` the mix's peak is brought back to -1 dBFS after the chain, as
  every render is. A song sets its level once: `limit` or `loudness`, not both.
- `loudness -14` is the level of streaming services; game music sits lower so that effects and
  voices stay clear, around -18 to -23. The render reports where the song landed and how much
  the limiter took off: a few dB is transparent; much more flattens the music.
- `limit` and `loudness` without `compress` change only the level and the loudest peaks.
- The real-time player and the game player run the same master bus, at the level the render
  measured (the limiter makes them 5 ms late). The web player builds it from Web Audio's own
  filters and compressors: close, not the same to the sample.
- The mix parameters (`ramp mix lowpass ... with underwater`) act after the master bus, on the
  finished music.

### Ramps

A ramp moves one of a line's settings over a section, the way automation does in a DAW: a filter
that opens, a part that fades in, a pad that drifts from left to right.

```salt
@salt 1
tempo 124
reverb 0.3

section build
  pad    w{Am} | w{F} | w{C} | w{G} | w{Am} | w{F} | w{C} | w{G} |
  bass   octave 2 hA1 hA1 | hF1 hF1 | hC2 hC2 | hG1 hG1 | hA1 hA1 | hF1 hF1 | hC2 hC2 | hG1 hG1 |
  hihat  "x.x.x.x.x.x.x.x."
  ramp pad lowpass 300 to 9000          // across the whole section
  ramp pad pan -0.8 to 0.8 bars 5-8     // over bars 5 to 8
  ramp hihat volume 0 to 1 bars 1-4     // fades in, then holds
  ramp bass drive 0 to 0.6 bar 8        // one bar
end
```

- `ramp <line> <setting> <from> to <to>`, then `bars A-B` (or `bars A to B`), `bar A`, or nothing
  for the whole section. Bars count from 1, from the start of the first to the end of the last.
- It moves `volume`, `pan`, `reverb`, `delay`, `lowpass`, `highpass`, `drive` or `crush`, over the
  values the line setting of the same name takes.
- The line is named as it is written: an instrument line's instrument (`pad`, `strat`), a drum
  (`hihat`, `kick`) or a `sample`. Every line of that name in the section follows the ramp.
- Before its ramp starts, a setting holds the ramp's first value; after it ends, its last. Several
  ramps on one setting take turns (`bars 1-4`, then `bars 5-8`); two over the same bars are an
  error. In that section the ramp replaces what the line sets (`pad lowpass 900 ...` plays the
  ramp's values instead), and an effect the line does not have joins the end of its chain.
- Filters move evenly in pitch (300 to 9000 Hz passes 1640 Hz halfway), volume evenly in
  loudness (a fade from 0 comes in gently), the rest in a straight line. `drive` and `crush`
  ramped to 0 fade the effect out.
- A section that plays again ramps again. A drum line's ramps are read at each hit.
- The live player, the game's stems and `perform` play ramps as the render does. A MIDI file
  (`salt-lang score song.slt -o song.mid`) carries volume and pan ramps as controller curves.

### Parameters

A parameter is a number from 0 to 1 that the game sets while the music plays: how much danger
the player is in, how deep underwater, how close to the boss. Ramps written outside the sections
follow it instead of the bars.

```salt
@salt 1
tempo 100
param danger                                  // starts at 0
param underwater 0.2                          // starts at 0.2
ramp layer 2 volume 0 to 1 with danger        // layer 2 comes in as danger rises
ramp mix lowpass 20000 to 600 with underwater // the whole mix goes dark and muffled
ramp mix volume 1 to 0.6 with underwater

section explore
  harp octave 3 e1 e5 e8 e5 e1 e5 e8 e5 |
  layer 2
  strings octave 3 w1 & 3 & 5 |
end
```

- `param <name>` declares one, starting at 0; `param <name> 0.3` starts it at 0.3. Declare
  parameters outside the sections, with the song's settings.
- `ramp mix <setting> <from> to <to> with <param>` moves the whole mix: `volume`, `lowpass` or
  `highpass`. `ramp layer <N> volume <from> to <to> with <param>` turns an intensity layer (0-9)
  up or down. At the parameter's 0 the setting is `from`, at its 1 `to`, and between them it
  moves as a ramp does (filters evenly in pitch, volume evenly in loudness).
- Several ramps on one volume multiply; of two on one filter, the one that cuts more wins. A
  layer's ramp works with the intensity: a layer plays at its intensity gain times its ramp's.
- The game sets a parameter with `set_param("danger", 0.8, 0.5)` (the value, and the seconds it
  glides there): [GAMES.md](GAMES.md). Songs that declare the same parameter share its value.
- The render plays the song with every parameter where it starts; so does the live player, until
  it is told otherwise. Stingers play through the mix's filters and volume, not the layers'.

## Phrases

Write a motif once, then reuse, repeat, move and harmonise it:

```salt
@salt 1
key D minor
phrase hook = q5 e5 e8 q7 q5 | q6 e5 e3 h1 |
phrase beat = "x.....x.x......."
phrase fill = "....x...x.x.xxxx"

section chorus
  lead hook hook+2                         // +N / -N move it by scale degrees
  lead octave 4 volume 0.4 hook-2 hook     // a harmony line a third below
  kick beat*3 fill                         // drum patterns chain bar after bar
end_section
```

## Synth patches
Salt's synthesizer makes a sound from oscillators, a filter and envelopes, with no samples, so it ships
in games like the built-in sounds. Declare a patch before the sections, then play it by name like any
instrument (`acid octave 2 e1 e1 e8 e1`; also in `then` lines and phrases):
```salt
patch acid
  osc saw                                   // sine, triangle, saw, square, pulse or noise
  osc square octave -1 level 0.4            // octave, semitones, cents, level (0-4), width (pulse, 0.05-0.95)
  unison 5 detune 20                        // voices per oscillator (1-9), cents between the outer two
  filter lowpass 400 resonance 0.75 slope 24 keytrack 0.3   // lowpass, highpass or bandpass at Hz; slope 12 or 24
  filter_envelope amount 3500 decay 0.18 sustain 0 velocity 0.6   // Hz it opens by; attack, decay, sustain, release
  envelope attack 0.002 decay 0.3 sustain 0.6 release 0.08        // the level (a line's attack/release still win)
  pitch_envelope semitones 12 decay 0.05    // starts that far off and falls into the note (kicks, zaps)
  lfo cutoff rate 0.25 depth 900 shape triangle   // pitch (cents), cutoff (Hz), volume (0-1) or width; delay N
  drive 0.35                                // saturation after the filter, 0-1
end_patch
```
An lfo's shape is sine, triangle, square, saw or random; its rate is in Hz (at 120 bpm, 2 Hz is once a
beat). Starting points: a supersaw is `osc saw`, `unison 7 detune 35`, `envelope attack 0.15 sustain 0.85
release 0.6` and `filter lowpass 2500`; a pluck is `envelope attack 0 decay 0.2 sustain 0` with
`filter_envelope amount 3000 decay 0.15`; a wobble bass is `filter lowpass 300 resonance 0.5` with
`lfo cutoff rate 2 depth 1200`; a laser is `osc pulse width 0.25` with `pitch_envelope semitones 24 decay 0.12`.
A note rings out for at most 10 seconds after it is let go, whatever the release. A song may ask for
100,000 voice-seconds of synth work at most (oscillators × unison voices × the seconds each note is held
and rings), room for hours of ordinary playing; past that it does not compile and says what to trim.

## Sampled instruments

Salt plays sampled instruments from libraries on your machine; nothing is bundled or copied.
See [Samples and licensing](../README.md#samples-and-licensing) for where they come from and
which may ship inside a game.

```salt
@salt 1
instrument grand = "/Library/Application Support/Logic/Sampler Instruments/01 Acoustic Pianos/Steinway Grand Piano 2.exs" or piano tune -12
instrument pad   = "~/Samples/Pad.sfz" or pad
instrument harp  = "~/Documents/soundfonts/Font.sf2#Harp" or harp
instrument flute = "~/Music/salt-samples/shippable/MuseScore_General/MuseScore_General.sf3#Flute" or flute volume 0.8
drumkit "~/Music/salt-samples/shippable/MuseScore_General/MuseScore_General.sf3#128:0"

section a
  grand q{C} h.G4 |
  flute qE5 G5 hC6 |
  kick  "x...x..."
end
```

`instrument` loads:

- a Logic Pro / EXS24 instrument (`.exs`, including Logic's consolidated `.caf` sample files);
- an SFZ file;
- a SoundFont preset, `.sf2` or compressed `.sf3` (such as MuseScore_General): `Font.sf2#Harp`
  by name or part of one, `Font.sf2#0:46` by bank and program, or the first preset without `#`.
  `salt-lang instruments Font.sf2` lists a SoundFont's presets. Its key and velocity ranges,
  root keys, tuning, loops, volume and release are used; its filters, modulators and effects are not;
- a Decent Sampler preset (`.dspreset`), such as Pianobook's free instruments. Its samples' keys,
  velocities, root notes, tuning, volume, loops and release are used; its effects and controls are not;
- an Ableton Live Sampler or Simpler preset (`.adv`), or an Instrument Rack holding them (`.adg`).
  Salt finds the samples in the preset's Pack, the User Library or the Core Library, and uses their
  key and velocity zones, root keys, detune, volume and sustain loops. Drum Racks and Live's synths
  (Wavetable, Operator, Drift) are not samplers and do not load;
- a folder of samples named by note (`Piano C4.wav`, `60.wav`);
- a single audio file.

`sample snare = "Font.sf2#Snare"` takes one drum sound from a preset, and `drumkit "Font.sf2#128:0"`
uses a General MIDI SoundFont's kit. `drumkit` replaces the built-in drums with a kit mapped the
General MIDI way (kick 36, snare 38, hats 42/46, toms 43/47/48, crash 49, ride 51); a second
`drumkit` line fills in drums the first one lacks.

**Catalog names.** A name from the catalog (`salt-lang catalog`, the MCP's `instrument_catalog`,
and your own `~/.config/salt/catalog.json`) stands for its path, built-in fallback and measured
`tune`: `instrument flute = ship_flute volume 0.8`. Settings written after it, or after a path's
`or` and `tune` (`volume`, `octave`, `transpose`, `attack`, `release`, `pan`, `layer`, and the line
effects `drive`, `crush`, `snes`, `lowpass`, `highpass`, `eq`, `compress`, `reverb`, `delay`),
start every line of that instrument, so the lines themselves hold only music. A name that is not in
the catalog is an error, and so is one from your own `catalog.json` whose file is missing. One of
salt's own catalog instruments that is not installed plays its built-in fallback, with a warning.

**Audio formats.** WAV, AIFF, uncompressed CAF, FLAC and Ogg Vorbis are read by salt itself on every
platform, as are `.sf3` SoundFonts. On macOS, other compressed files (ALAC CAF, AAC, MP3) are
decoded a slice at a time through AudioToolbox, so Logic 11's Studio instruments, which
keep hours of ALAC in one file, read only the notes a song plays; `afconvert` is the fallback.
Logic's Studio Bass lays each string out an octave or more from its pitch: salt measures each
string's block and moves it to where it sounds, and leaves out the attack-only layers, slides,
hammer-ons, harmonics and fret noises that Logic's own engine adds.

Only the slices a song uses are loaded (one velocity layer, sustain pedal up), and loaded
instruments are cached, so live editing stays fast.

**Tuning.** Some libraries are not tuned to A440 (Logic's Steinway is about 12 cents sharp, the
Salamander piano 7 cents sharp, the VSCO harp 10 cents flat). `tune N` retunes an instrument by
N cents (-100 to 100) so it sits in tune with salt's own instruments; `salt-lang tuning <file>`
measures it. It goes after `or <builtin>` and before the other settings.

**Fallbacks.** Sample libraries are always optional. `or <builtin>` names the built-in instrument
to use when the samples are not there (with a warning instead of an error), and `--no-samples`
(or `SALT_NO_SAMPLES=1`, or `samples: false` in the MCP) renders the samples-free version of any
song: every instrument plays its fallback and `drumkit` is skipped. A missing drum kit is only a
warning, since the built-in kit is always there.

## Drums

Kit: kick, snare, rim, clap, hihat, open_hat, tom_high, tom_mid, tom_low, crash, ride, ride_bell,
shaker, tambourine, cowbell (aliases such as `tom1`, `floor_tom`, `hi_hat`, `openhat` work too).

```salt
@salt 1
section groove
  kick   "x...x...|x..xx..."     // pattern: one character per step; | between bars
  snare  "....X.......X..o"      // x hit, X accent, o ghost note, . rest (- and _ rest too)
  division 16                    // steps per bar for following @ lines
  hihat  @ 1:16                  // or beat numbers; ranges with :, lists with , or &
end
```

A pattern's steps divide its bar evenly: 8 characters are eighth notes in 4/4, 12 are triplets,
16 are sixteenths, 6 are eighths in 6/8. `@` beats count the time signature's beat (quarters in
4/4, eighths in 6/8) unless `division` says otherwise.

Your own sounds: `sample gong = "/path/to/gong.wav"`, then `gong @ 1` or `gong "x..."`.
Built-in drum names can be overridden the same way, e.g. `sample kick = "kick-1.wav"`. Missing
files for built-in drums fall back to the synthesized kit with a warning; a sound of your own whose
file is missing is an error.

`sidechain 0.2` (0 to 1, outside sections: it is song-wide) ducks the rest of the music under the
kick, so the kick and bass stay clear.
With a sampled `drumkit`, `X` and `o` play the kit's own loud and soft recordings.

## Game music: layers and stingers

`layer N` (0-9) after an instrument or drum name marks a part that plays only when the game raises
the intensity to N; a bare `layer N` line tags the lines after it. Sections are game states and
short sections can be stingers. [Parameters](#parameters) let the game move layers and the whole
mix by its own numbers, and [rules](#rules-music-that-answers-the-game) let the song decide
for itself what to play. See [GAMES.md](GAMES.md).

## Rules: music that answers the game

Rules move the music's logic out of game code and into the song: which section fits the game's
state, what to play when something happens, what to count, and when to tell the game something.
The game only reports what happens (`set_param`, `trigger`); the song decides what that sounds
like. Everything here is written outside the sections, with the song's settings.

```salt
@salt 1
tempo 120
param danger                          // a number 0-1 the game sets
event hit                             // something the game reports: trigger("hit")
event spotted
counter alarm                         // a whole number the song keeps (starts at 0)
cue drop                              // something the song tells the game
group calm = day, day_b               // a name for several sections

choose at bar                         // the state: the first line that holds wins
  combat if danger at least 0.6 held 1 bar
  pick day, day_b
end

on hit at most once per beat: stinger thud, add alarm 1
when alarm at least 3: cue drop, intensity 2 over 1 bar
when not spotted within 4 bars and in combat: go searching at end
every 2 bars in calm if chance 0.5: stinger thud at bar

section day
  piano q1 q3 q5 q8 |
end
...
```

**Declarations**

| Statement | Meaning |
|---|---|
| `event <name>` | something the game reports with `trigger("name")` |
| `counter <name> [start]` | a whole number from -1,000,000 to 1,000,000; starts at 0 unless given |
| `cue <name>` | a signal the song can send the game |
| `group <name> = <section>, ...` | a set of sections, usable wherever a section is named in a rule |
| `seed <n>` | the seed of the random choices (by default one made from the song's name) |

Names are a letter, then letters, digits or `_`, at most 32 characters. Songs that declare the
same counter share its value, as they share parameters.

**`choose`: the state the music is in.** One per song, at most 16 lines:

```salt
choose [at now|beat|bar|end] [fade <time>]
  <section> if <condition>
  pick <a>, <b> if <condition>
  <section>                          // the last line may have no condition
end
```

After everything that happens, the player finds the first line that holds. When that is not the
line it chose last time, the music goes there, at the moment given (`at bar` by default). It is a
level, not an edge: when the rules are turned back on or the song starts again, the state the
game is in brings the right section back. `held` on a line gives it hysteresis.

**Rules.** A rule is a trigger, an optional condition and limit, then its actions: on one line
after `:`, separated by `,`, or on the lines below it, closed by `end`.

| Trigger | Runs |
|---|---|
| `when <condition>` | each time the condition turns from false to true |
| `on <event>` | each time the game triggers the event |
| `on enter <section>`, `on leave <section>` | when a section starts or stops sounding |
| `on bar <n> in <section>` | at bar n of each pass through the section |
| `every <n> bars\|beats [in <section>]` | on every n-th bar line or beat since the section began |

After the trigger: `if <condition>`, then `at most once per beat` (or `per bar`, or
`per 4 bars`). A limit counts the grid's beats and bars, not a sliding window, and skips the
whole rule, counter changes included (`check` warns when a limited rule changes a counter).

**Conditions** are parts joined by `and` (at most 8), each one optionally after `not`:

- `<param> above|below|at least|at most <x>`, x from 0 to 1. It reads the value the game set,
  not its glide.
- `<counter> is|above|below|at least|at most <n>`
- `in <section or group>`, `intensity above|below <x>`
- `<event> within <n> bars|beats|seconds`: the event came in that span.
- `chance <p>`, p from 0 to 1: on `on`, `every` and `on bar` rules only.
- `held <time>` at the end: the condition has held that long. On `when` rules and `choose` lines.

There is no `or`: write two rules, or two `choose` lines.

**Actions**

| Action | Meaning |
|---|---|
| `go <section> [at now\|beat\|bar\|end] [fade <time>] [then <section>] [restart]` | switch, `at bar` by default |
| `then <section>` | play this after the current section ends |
| `stinger <section> [at now\|beat\|bar\|end]` | play a section once on top, `at beat` by default |
| `pick <a>, <b>, ...` | in place of a section: one at random, never the one this rule picked last |
| `intensity <x> [over <time>]` | as the game's `set_intensity` |
| `stop [at ...] [over <time>]` | as the game's `stop` |
| `set <counter> <n>`, `add <counter> <n>` | change a counter (n may be negative) |
| `cue <name>` | tell the game: it reads cues with `take_cues` |

- Times take units: `2 bars`, `1 beat`, `1.5 s`. A bare number is seconds.
- `go X` while X is playing does nothing (and cancels another switch on its way); `restart`
  plays it from bar 1 again. A rule's `go` never replaces a switch the game asked for to another
  song.
- Rules only name their own song's sections. A song's rules run while it plays.
- Each `when` rule fires at most once per moment, and which rules fire does not depend on the
  order they are written in. Random choices come from the seed, so the same song and the same
  calls at the same times make the same music on every run.

`salt-lang rules song.slt --inputs calls.txt` plays the song with a list of game calls and prints
what the rules did and why, line by line ([GAMES.md](GAMES.md#rules-and-events)). `check` lists
the rules and warns about ones that fight (two rules sending the music to different sections at
the same moment).

## Briefs: what the song is meant to be

A `brief` block at the top of a song keeps what the song is for: the words someone used to ask for
it, and what they asked for in lines salt can check. The music ignores it; `check` and `analyze`
(and the MCP's `check_song` and `analyze_song`) check the song against it and print `BRIEF`, a line
each: `ok` met, `!` missed, `?` not measurable (mood, character), for the writer to judge.

```
brief "a calm loop for a rainy village, a bit like an old RPG"
  mood calm, wistful
  for game                 // game: sections loop and every sound must ship; or: for track
  tempo 72-84              // a range, or one number
  key dorian               // a mode, or a root and mode (D dorian); the song's key line must match
  time 3/4
  length 1:30-2:30         // a range, or one target (met within a tenth)
  form intro a b a         // the sections in the order they play
  climax b                 // the loudest section (measured; analyze only)
  quiet intro              // quieter than most of the song (measured; analyze only)
  lead flute               // carries the tune in at least half the sections that have one
  parts flute harp bass    // instruments, patches, built-in sounds or drums that must play
  avoid bell               // ones that must not
  layers 2                 // the highest intensity layer
  character "a bar of plucks like rain before each return of the tune"   // chosen
end_brief
```

Every line is optional, and each appears once except `character`. A line ending in `// chosen` was
decided by the writer rather than asked for; the report marks it `[chosen]`, so the person can see
which is which. `salt-lang plan "<words>"` (the MCP's `plan_song`) turns a description into a
draft brief, with what salt read from the words.

## Leave space

`check` and the MCP's `check_song` print `Arrangement:` notes when a section is crowded: six or more
parts at once, two parts below C3 together, two parts fighting in one register, a melody that never
rests for a beat in eight bars, or every section using the same instruments. Write the kick and bass
first, lock the bass to the kick, and add parts only where they have room.

## Scales

A root (C D E F G A B), optionally `b` (flat) or `s` (sharp), then a mode, with or without `_`:
`CMajor`, `AMinor`, `Fs_minor`, `Bb_dorian`, `D_harmonic_minor`. `key A minor` is the same as
`scale A_minor`.
Modes: major, minor, harmonic_minor, dorian, phrygian, lydian, mixolydian, locrian, pentatonic,
minor_pentatonic, blues.

## Errors

Mistakes are reported the way modern compilers do it: file, line and column, the problem
underlined, and how to fix it.

```text
error: Bar 1 is 2.5 beats long, but a 3/4 bar is 3 beats (counting quarter notes)
  --> songs/waltz.slt:10:8
   |
10 |   harp e1 e3 e5 e8 e5 | h.1 |
   |        ^^^^^^^^^^^^^^^^ 2.5 beats
   |
   = help: Add 0.5 beats to this bar. Lengths: w=4, h=2, q=1, e=0.5, s=0.25 beats; a '.' adds half
```

After a likely typo (`time_singature`, `celeste`, `end_secton`) salt reports it and carries on
as if you had written the suggestion, so the errors after it are real ones, not fallout.
[`txt/error_showcase.slt`](../txt/error_showcase.slt) shows a dozen typical mistakes. In a
terminal the output is coloured (set `NO_COLOR` to turn that off).

## Limits

Songs are at most 30 minutes. `loop N` and `play name*N` repeat at most 1000 times, and a song
plays at most 10,000 sections in all (its play list times its `loop`). A phrase (`riff*N`) or drum
pattern (`"x..."*N`) repeats at most 64 times. A beat range (`kick @ 1:16`) spans at most 4096
beats, a hit is at most a million beats in, and the drum lines of a song add up to at most a million
steps and hits. Every statement sits on its own line.

## Other statements

```salt
@salt 1
var speed = 96
bpm speed
print "hello" and speed

section a
  piano w{C} |
end
```
