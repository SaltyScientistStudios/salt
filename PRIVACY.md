# Privacy policy

Last updated: 7 December 2026

salt (the `salt-lang` program, its MCP server, the Rust crate and the Claude Code plugins) is
made by Salty Scientist Studios, a trade name of Scientific Insights in the Netherlands.

## What salt collects

Nothing. salt has no accounts, analytics, telemetry or crash reporting. It sends nothing about
you, your machine or your songs to us or to anyone else.

## What salt does on your machine

- It reads the song files (`.slt`) and sample libraries you point it to, and writes the WAV
  files and exports you ask for.
- `play_song` and `salt-lang live` start a small web page for the live player at
  `http://127.0.0.1:7878` (or the next free port). It listens on this computer only, and it
  refuses requests from other websites.
- `salt-lang mood` listens on `http://127.0.0.1:7879`, on this computer only, and refuses
  requests from other websites. Saving a song writes it to `~/Music/salt` (or the folder you
  name with `--save-dir`).
- It plays audio through your sound card.
- The live player's page has a Record button. It records only when you press it: your browser
  asks you for the microphone, and the take goes to salt on this computer. `record_melody` opens
  the page in your browser if it is not open, and saves the take as a WAV file: the one you
  name, or else one in a private temporary folder.
- It remembers which sample libraries you chose, and the SoundFont you linked, in
  `~/.config/salt/config.json`. The sound map (`salt-lang setup map`) is kept in `sounds.json`
  beside it.

## The salt-music plugin for Claude Code

To pick songs that fit the work, the plugin now and then (at most every five minutes, and when
you talk about music) asks a small Claude model for a song brief, through Claude Code's own
connection to Anthropic, like any other request in your session. It sends the music style you
asked for, the first 300 characters of your latest message, the names (not the contents) of
files Claude edited, the first line of commands it ran, whether tests fail, and the titles of
recent songs; when Claude finishes, the first 400 characters of its answer. Nothing goes to Salty
Scientist Studios. `/music off` stops it.

## When salt uses the internet

Only when you ask it to download free sample libraries (`setup_samples` with a download, or
`salt-lang setup download`). It then downloads them over https from:

- freepats.zenvoid.org (FreePats instruments)
- ftp.osuosl.org (MuseScore_General)
- github.com (VSCO 2, Salamander Grand Piano, Sonatina Symphonic Orchestra)

into `~/Music/salt-samples`. Those sites see an ordinary download request from your computer;
their own privacy policies apply. salt makes no other network connections.

Installing salt with `cargo install salt-lang` downloads it from crates.io, and downloading a
release binary uses GitHub. Their privacy policies apply to those downloads.

## Contact

Questions about this policy: contact@salty-scientist-studios.com, or open an issue at
<https://github.com/SaltyScientistStudios/salt/issues>.
