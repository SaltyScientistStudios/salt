# salt music

Background music for working with Claude Code, written by salt as you work and played on your
machine. A fun extra: it is off until you start it, and one button turns it off again.

## Use

- `/music` opens the pane beside the chat and starts the music.
- `/music lofi and chill`, `/music jazz`, `/music metal while we bang code out`: say what you like.
  Saying it to Claude works too ("start a jazz song while we work"). About a hundred genres in
  twelve families: rock, metal, pop, hip-hop and R&B, electronic, jazz and blues, soul and funk,
  country and folk, classical, Latin, Caribbean and African, and flamenco, fado, filmi and
  qawwali. Mix them within one song: `/music bossa nova verses with a rock chorus`,
  `/music cool jazz with a metal bridge` (verses are the calm part, the chorus the groove, the
  bridge the tension).
- `/music next` (or **Next**): skip to a different kind of song. When you named a style it stays
  in that style; otherwise it moves to another family.
- `/music save` (or **Save**): keep the playing song as a `.slt` file in `~/Music/salt`. Play it again
  with `salt-lang mood ~/Music/salt/<song>.slt`, or open it in any salt editor.
- `/music keep`: hold this song; `/music vary`: new songs again.
- `/music pause`, `/music play`, `/music louder`, `/music softer`, `/music volume 40`.
- `/music sounds`: what the songs play on, and the steps to make them sound better.
- `/music soundfont ~/Documents/soundfonts/MyGM.sf2`: play the songs on a General MIDI SoundFont
  of yours, for every instrument it has (salt 1.5.4 or later). `/music soundfont none` undoes it.
  Songs on your font stay on your machine.
- Many SoundFonts? Run `salt-lang setup map` in a terminal (salt 1.5.4 or later): it matches all
  of them to the instruments the songs play, and each song then takes one font, or one folder of
  fonts, as its palette. `salt-lang setup map none` undoes it. While there is a map, it is used in
  place of a font linked with `/music soundfont`.
- `/music off` (or **Turn off salt music** in the pane): music stops, the row above the prompt
  goes and nothing more is sent anywhere. `/music` turns it on again.

A row above the prompt shows the song and what Claude is doing, with **Pause**, **Why?**,
**Next**, **Save** and **✕** (turn it off). **Why?** shows the details, which the pane always
shows: what Claude is doing (edits so far, failed test runs in a row), the mood and its intensity,
why the music sounds that way ("tense while the tests run, tenser for each failed run"), and why
this song was picked.

In the pane, type the kind of music you like into **Your taste** and press Enter: it changes the
music without a message to Claude. **Sounds** says what the songs play on and the next step to a
better sound.

`/music` works while Claude works: it takes effect at once, and Claude carries on.

## What you hear

Every song is new: salt's composer writes one in your style every few minutes (key, tempo,
harmony, instruments, grooves and tunes all vary), and the player moves to it at the end of a
section. Without a style of yours it drifts slowly: each song is a little calmer or busier,
darker or brighter than the last, and now and then it steps to a neighbouring genre (house to
deep house, boom bap to cool jazz). A style you named, or **keep**, holds it.

Changes morph instead of cutting. A new style, from `/music <words>`, a song brief or **Next**,
is reached through two or three songs in the genres between, a section or two each: celtic to
metal goes by way of folk and rock, with tempo, key, energy and instruments moving step by step.
When Claude gets much busier, the layers come in one at a time, a layer every two bars.

Moods are **focus** (calm: chords, a pad, a sparse tune), **work** (a groove: bass, drums, a
busier tune) and **tension** (the relative minor, a dark pulse), each with three layers that come
in as the intensity rises. The row above the prompt says what is going on.

| What happens                                   | The music                                                    |
| ---------------------------------------------- | ------------------------------------------------------------ |
| Claude reads your message or files            | focus                                                        |
| Claude looks things up on the web              | focus                                                        |
| Claude asks you a question                     | focus, quiet                                                 |
| a permission prompt waits for your OK          | focus, quiet                                                 |
| Claude tidies up the conversation (compacting) | focus, quiet                                                 |
| Claude plans                                   | focus, a little fuller                                       |
| Claude edits files                             | work, busier as edits pile up                                |
| Claude installs packages                       | work, lightly                                                |
| Claude pulls the latest code or formats code   | work, lightly                                                |
| Claude hands work to helpers (subagents)       | work                                                         |
| Claude builds                                  | work, everything in                                          |
| Claude runs tests                              | tension, low                                                 |
| tests pass                                     | back to work                                                 |
| tests fail                                     | tension, louder with each failure in a row                   |
| a build, a push, CI or a merge fails           | tension (a merge conflict, red CI or a failed release: full) |
| Claude commits, pushes or opens a pull request | work, building up                                            |
| Claude waits for CI                            | tension, low                                                 |
| CI passes                                      | back to work                                                 |
| Claude merges, or a release goes out           | work, everything in, and the done stinger                    |
| Claude deploys                                 | tension while it runs, then work and the done stinger        |
| a rebase hits a conflict, or a deploy fails    | tension, full                                                |
| commands keep failing                          | tension, low                                                 |
| Claude finishes                                | the done stinger and a new song about what was done, then quieter and quieter until your next message |
| Claude finishes with something still broken    | no stinger: it waits on a tense note                         |
| you stop Claude                                | no stinger, it winds down                                    |
| an API error ends the turn                     | a short tense moment, then it winds down                     |

While something is broken the music stays tense, through reading and editing too, until the same
kind of work succeeds again.

Moods change at the end of a section and parts fade in and out, so it moves slowly but surely.
Sounds: salt's shippable set: its own synthesizer (supersaws, analog and glass pads, plucks,
bells, a Moog-style bass, saw leads) and FreePats and MuseScore_General samples where you have
them, with salt's built-in sounds where you do not. A SoundFont you link with `/music soundfont`
plays every instrument it has. With a sound map (`salt-lang setup map`), each new song picks one
palette from your SoundFonts for the instruments it has; the rest come from your other fonts, then
the shippable set. The setup guide, from downloading the shippable set to using your
own libraries, is [docs/SOUNDS.md](https://github.com/SaltyScientistStudios/salt/blob/main/docs/SOUNDS.md). Every part plays through an effect chain that
fits the style: dusty filters and a bit crusher in lofi, echoes on leads, an amp on rock guitars.

Song briefs: at most every five minutes, and when you talk about music, the mod asks a small
model (Haiku, about a thousand tokens) for a song that fits your taste, your latest message and what
Claude is doing (the names of files edited, the commands run, whether tests fail). That counts
toward the session's cost. Without an answer the player varies the last song by itself.

## Install

In Claude Code, in a terminal or the Code tab of the Claude desktop app:

1. salt 1.4 or later (it adds `salt-lang mood`): `cargo install salt-lang`. Then, for real
   instruments instead of synthesized ones: `salt-lang setup download shippable` (140 MB). It is
   optional, but it makes the biggest difference to how the music sounds.
2. `/plugin install salt-music --marketplace SaltyScientistStudios/salt`, then `/reload-plugins`
   (or start a new session).
3. `/music`.

Unlike the salt-lang plugin, this one runs code inside Claude Code: a hooks module
(`hooks/register.tsx`) that watches Claude's tool calls, draws the pane and talks to the player.

`/music salt /path/to/salt-lang` uses a particular salt build: the full path to a program called
`salt-lang`.

The music runs in a separate program, `salt-lang mood`, which answers on http://127.0.0.1:7879
(open it in a browser for the same buttons). It keeps playing while Claude Code reloads and stops
by itself 90 seconds after the last session stops asking for it. If music was on when you left,
it starts again in your next session.

Several sessions share the one player. The music follows the session that started work last;
when it finishes while another session still works, the music carries on for that one instead of
winding down. The mod talks only to salt's mood player: if another
program answers on that port, it says so and starts nothing.

Your own song works too: any salt song whose sections are `focus`, `work` and `tension` (8 bars or
longer) with `layer N` parts and a short `done` stinger. Run `salt-lang mood your_song.slt` before
starting Claude Code and the mod drives it. It plays as you wrote it, not on the sound map.
