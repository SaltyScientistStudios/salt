# Getting a good sound

Salt plays every song with its own synthesized sounds when no samples are set up. Real sampled
instruments sound far better, and setting them up takes a few minutes. Do it once on each machine.
The [MCP tool](MCP.md) `setup_samples` does each step below too, and asks you before it chooses,
downloads or links anything.

## 1. See what is here

```bash
salt-lang setup
```

This lists what salt found on the machine: Logic Pro's or GarageBand's library, Ableton Live's
Sampler and Simpler presets, Decent Sampler instruments, your own SoundFonts and SFZ files, and
the free libraries it can download. For each, it says whether salt uses it and whether its samples
may go inside a game.

## 2. Start with the shippable set

```bash
salt-lang setup download shippable
salt-lang setup use shippable
```

The shippable set is FreePats and MuseScore_General, about 140 MB. It covers a whole General MIDI
band and drum kits, and in listening tests it sounded as good as Logic's library. It is also the
set compose and the mood player (salt-music's `/music`) write for. Its samples may ship inside a
game.

For more, add the orchestra (`vsco`, 3.2 GB) or the grand piano (`salamander`, 0.75 GB):
`salt-lang setup download vsco,salamander`.

## 3. Add the libraries you own

Logic Pro, GarageBand, Ableton Live and Decent Sampler libraries are found where their apps put
them. Name the ones to use, together with the free libraries you chose:

```bash
salt-lang setup use shippable,logic
```

A source you leave out is not offered by `salt-lang catalog` or `salt-lang instruments`. A song
that names one of its files still plays it.

## 4. Bring your own instruments

Put your own instruments in one of these folders:

| Platform | Folders |
| --- | --- |
| Any | `~/Music/Samples`, `~/Samples`, `~/Documents/soundfonts` |
| macOS | `~/Library/Audio/Sounds/Banks` |
| Linux | `/usr/share/sounds/sf2`, `/usr/share/soundfonts`, `/usr/share/sounds/sfz`, `/usr/local/share/soundfonts`, `~/.local/share/soundfonts`, `~/.local/share/sounds/sf2`, `~/.sfz` |
| Windows | `C:/soundfonts` |

Salt reads these formats:

- SoundFonts (`.sf2`, `.sf3`): one preset per instrument, as `"file.sf2#Preset name"` or
  `"file.sf2#bank:program"`.
- SFZ files (`.sfz`) and Logic's `.exs` instruments.
- Decent Sampler presets (`.dspreset`) and Ableton presets (`.adv`, `.adg`).
- A folder of WAV, AIFF, FLAC or Ogg files named by note (`Pad C3.wav`, `Pad C4.wav`). Salt
  plays the folder as one instrument and fills the notes in between.

Then turn the `own` source on and look for what you added:

```bash
salt-lang setup use shippable,own
salt-lang instruments harp              # every instrument whose name has "harp"
salt-lang instruments harp --check      # load each one, to catch broken files
```

A song declares an instrument with a built-in fallback, which plays wherever the file is missing:

```salt
instrument harp = "~/Documents/soundfonts/Orchestra.sf2#Harp" or harp
```

Kontakt, HALion, Spitfire LABS and Native Instruments' libraries lock their samples, and
synthesizers (Alchemy, Wavetable, any VST synth) have no samples to read. To use one of those
sounds, record a note every few semitones into WAV files named by note, and use the folder.

## 5. Voice composed music with your own SoundFonts

`compose_song`, `salt-lang mood` and salt-music's `/music` write songs for the shippable set. To hear
them on a General MIDI SoundFont of yours instead, link it:

```bash
salt-lang setup soundfont ~/Documents/soundfonts/MyGM.sf2
```

Each instrument the font has (by its General MIDI program number: 0 a piano, 24 a nylon guitar, 73
a flute) and its drum kit then come from it. The rest still come from the shippable set. Salt
reports which instruments the font covers. A font that numbers its presets its own way links, but
it sounds wrong, so listen to a song or two. `salt-lang setup soundfont none` unlinks it.

### Many SoundFonts: the sound map

With many fonts, some of them whole General MIDI banks and others one instrument each, let salt
match them to instruments:

```bash
salt-lang setup map                     # scan the own folders above and the linked SoundFont
salt-lang setup map ~/Music/MyFonts     # or scan one folder
```

The scan reads every font in the folders, finds the instruments compose writes by preset and file
name (a font named `Harp.sf2`, or a preset named `Pan Flute`), and measures each sound's tuning
and range. It groups the sounds into palettes: one General MIDI bank, or one folder of single
instruments. It prints the palettes and the instruments none of your fonts plays. The map goes in
`sounds.json`, next to salt's `config.json`.

Each composed song then picks one palette, so its instruments sound like they belong together. The
instruments the palette lacks come from your other fonts, and the rest from the shippable set. A
sound measured off pitch gets the `tune` that corrects it.

To steer it, edit `sounds.json`:

- `"pins": {"harp": "~/Documents/soundfonts/Harp.sf2#0:0"}` always plays that sound for the harp.
- `"bans": ["~/Documents/soundfonts/Bad.sf2#0:0", "kingdom_hearts/KH2"]` leaves out a sound, or a
  whole palette by the name the scan printed or the shorter one songs show (`KH2`).

`salt-lang setup map` again rescans and keeps your pins and bans; if `sounds.json` no longer reads
as JSON, it refuses until you fix or remove the file, so they are not lost. `salt-lang setup map
none` removes the map. While there is a map that reads, it is used in place of the linked SoundFont.
Fonts whose path holds a `"` are left out: a song cannot name them.

Songs written with your fonts play only on your machine. Never put them inside a game.

## 6. Check how it sounds

```bash
salt-lang catalog                 # recommended instruments that are installed, measured and ready to copy
salt-lang tuning <instrument>     # how far an instrument is from A440
salt-lang analyze song.slt        # out-of-tune instruments, muddy bass, clashing parts
salt-lang levels song.slt         # each part's loudness, and which ones are buried
```

Some libraries are recorded off pitch. When `analyze` says an instrument plays flat or sharp, add
the `tune` it suggests to its line: `instrument strings = "..." or strings tune +63`.

## When something sounds wrong

| You hear | What to do |
| --- | --- |
| A synth where a sampled instrument should be | The file is missing or does not load. `salt-lang check song.slt` says which; `salt-lang instruments <name> --check` tests the file. |
| No drums from your kit | The kit has no sound for that drum. `check` names it, and salt synthesizes it. |
| An instrument out of tune with the others | `salt-lang analyze song.slt`, then add the `tune` it suggests. |
| One part too quiet or too loud | `salt-lang levels song.slt`, then change its `volume`. |
| Only synthesized sounds at all | `salt-lang setup` shows `builtin` alone in use, or `--no-samples` or `SALT_NO_SAMPLES` is set. |

## What may go inside a game

Music a game plays live (`GameMusic` loading `.slt` files, or `salt::realtime::Player`) carries the
sample files inside the game. It may use only sources `salt-lang setup` marks as "may ship" (the
shippable set, VSCO and Salamander) and salt's built-in sounds. Everything else, your own
SoundFonts included, is for music rendered to audio with `salt-lang render` or `salt-lang export`.
Never use ripped game audio in anything you share. The README's
[Samples and licensing](../README.md#samples-and-licensing) table lists each source's license.
