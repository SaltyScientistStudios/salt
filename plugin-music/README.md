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
- `/music off` (or **Turn off salt music** in the pane): music stops, the row above the prompt
  goes and nothing more is sent anywhere. `/music` turns it on again.

A row above the prompt shows the song and what Claude is doing, with **Pause**, **Next**, **Save**
and **✕** (turn it off).

## What you hear

Every song is new: salt's composer writes one in your style every few minutes (key, tempo,
harmony, instruments, grooves and tunes all vary), and the player moves to it at the end of a
section. Without a style of yours it drifts slowly: each song is a little calmer or busier,
darker or brighter than the last, and now and then it steps to a neighbouring genre (house to
deep house, boom bap to cool jazz). A style you named, or **keep**, holds it.

Changes morph instead of cutting. A new style, from `/music <words>`, a song brief or **Next**,
is reached through two or three songs in the genres between, a section or two each: celtic to
metal goes by way of folk and rock, with tempo, key, energy and instruments moving step by step.
When Claude gets much busier, the layers come in one at a time, a layer every two bars. Each song has three moods that follow Claude:

| Claude is...                         | The music                                   |
| ------------------------------------ | ------------------------------------------- |
| reading your message, reading files  | **focus**: calm                             |
| editing files                        | **work**: a groove, busier as edits pile up |
| running tests or a build             | **tension**: the relative minor             |
| tests failed                         | tension, louder with each failure in a row  |
| done                                 | a two-bar stinger, then quieter and quieter until your next message |

Moods change at the end of a section and parts fade in and out, so it moves slowly but surely.
Sounds: salt's shippable set only: its own synthesizer (supersaws, analog and glass pads, plucks,
bells, a Moog-style bass, saw leads) and FreePats and MuseScore_General samples where you have
them, with salt's built-in sounds where you do not. Every part plays through an effect chain that
fits the style: dusty filters and a bit crusher in lofi, echoes on leads, an amp on rock guitars.

Song briefs: at most every five minutes, and when you talk about music, the mod asks a small
model (Haiku, about 300 tokens) for a song that fits your taste, your latest message and what
Claude is doing (the names of files edited, the commands run, whether tests fail). That counts
toward the session's cost. Without an answer the player varies the last song by itself.

## Install

In Claude Code, in a terminal or the Code tab of the Claude desktop app:

1. salt 1.4 or later (it adds `salt-lang mood`): `cargo install salt-lang`. Optional, for the sampled
   instruments: `salt-lang setup download shippable` (140 MB).
2. `/plugin install salt-music --marketplace SaltyScientistStudios/salt`, then `/reload-plugins`
   (or start a new session).
3. `/music`.

Unlike the salt-lang plugin, this one runs code inside Claude Code: a hooks module
(`hooks/register.tsx`) that watches Claude's tool calls, draws the pane and talks to the player.

`/music salt /path/to/salt-lang` uses a particular salt build.

The music runs in a separate program, `salt-lang mood`, which answers on http://127.0.0.1:7879
(open it in a browser for the same buttons). It keeps playing while Claude Code reloads and stops
by itself 90 seconds after the last session stops asking for it. If music was on when you left,
it starts again in your next session.

Your own song works too: any salt song whose sections are `focus`, `work` and `tension` (8 bars or
longer) with `layer N` parts and a short `done` stinger. Run `salt-lang mood your_song.slt` before
starting Claude Code and the mod drives it.
