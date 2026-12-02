# Privacy policy

Last updated: 2 December 2026

salt (the `salt-lang` program, its MCP server, the Rust crate and the Claude Code plugin) is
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
- It plays audio through your sound card.
- It remembers which sample libraries you chose in `~/.config/salt/config.json`.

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
