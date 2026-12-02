# salt for Claude Code

salt is a music language and audio engine for games, made for AI to write in. Songs are plain
text, so Claude can write them, and salt tells Claude what a song sounds like: the chords, the
notes that clash, the part that drowns out the tune. It plays songs live while Claude edits them,
renders them to WAV, and plays them in a game with music that changes as the game does.

This plugin adds a skill that teaches Claude the workflow: write the song, check it, listen through
salt's analysis, let you hear it in the live player, and export it.

## What you need

The skill drives the `salt-lang` program, which you install yourself with Rust's package manager:
`cargo install salt-lang`. If you don't have Rust, see https://rustup.rs. Ready-made programs for
macOS, Linux and Windows are on the [releases page](https://github.com/SaltyScientistStudios/salt/releases).

For salt's tools inside Claude (instead of Claude running the command line), also add its MCP server:
`claude mcp add --transport stdio salt --scope user -- salt-lang mcp`.

## What it runs and connects to

The plugin itself contains only text: this README, the skill, and its manifest. It runs nothing on
its own. Claude runs `salt-lang` when you ask for music, and salt then:

- reads the songs and sample libraries you name, and writes the WAV files you ask for;
- serves the live player page at `http://127.0.0.1:7878` (or the next free port), reachable from
  this computer only;
- goes online only when you ask for the free sample libraries: it asks first, then downloads them
  over https from freepats.zenvoid.org, ftp.osuosl.org and github.com into `~/Music/salt-samples`.

salt collects nothing: no accounts, analytics, telemetry or crash reports. See the
[privacy policy](https://github.com/SaltyScientistStudios/salt/blob/main/PRIVACY.md).

## More

The language, the game engine API and the MCP tools are documented in the
[salt repository](https://github.com/SaltyScientistStudios/salt). Questions and bug reports:
[issues](https://github.com/SaltyScientistStudios/salt/issues) or contact@salty-scientist-studios.com.

salt is free and open source under the MIT or Apache-2.0 license, at your option.
