# salt on the web

salt's game music player for the browser, on the Web Audio API. It is the same player as
`salt::game::GameMusic`: a song's sections are game states, `layer N` parts come in as the
intensity rises, switches land on the next beat, bar or section end, and stingers play on top.
Like `GameMusic`, its output is mono.

| File | What it is |
| --- | --- |
| `salt-music.js` | `SaltMusic`, the player (an ES module, no dependencies) |
| `salt-phaser.js` | `SaltMusicPlugin`, a Phaser 3 global plugin around `SaltMusic` |
| `salt-worker.js` + `salt.wasm` | salt itself, to render `.slt` songs in the browser (only for `loadSong`) |

## Two ways to load music

- **`loadRendered(name, url)`**: a folder written by `salt-lang export song.slt -o music/battle`
  (its `song.json` and one WAV per section and layer), fetched from the game's server. The
  song can use any instruments salt rendered it with, sampled ones too. This is the way to ship
  music: nothing renders at load time, and no wasm is needed.
- **`loadSong(name, sourceText)`**: renders a `.slt` song in a worker with `salt.wasm`. A
  browser has no sample libraries, so only salt's built-in sounds play; an `instrument x = "..."
  or flute` plays its fallback. A minute of music with two layers renders in about two seconds.
  This is for trying songs out, editors, and games that make music on the fly.

## Installing

From npm:

```
npm install salt-lang
```

```js
import { SaltMusic } from "salt-lang";
import { SaltMusicPlugin } from "salt-lang/phaser";
```

Or without a build step, from a CDN:

```js
import { SaltMusicPlugin } from "https://cdn.jsdelivr.net/npm/salt-lang@1/salt-phaser.js";
```

Or download `salt-lang-v<version>-web.zip` from a
[release](https://github.com/SaltyScientistStudios/salt/releases) and copy its files into the game.

`loadRendered` works from all of these. `loadSong` starts a worker, and a browser only starts
workers from the page's own site: from a CDN, or in a bundled game (Vite, webpack), copy
`salt-worker.js` and `salt.wasm` from the package into the folder the game serves as is (Vite's
`public/`), next to each other, and pass their address:

```js
const music = new SaltMusic({ workerUrl: "/salt/salt-worker.js" });
// Phaser: plugins: { global: [{ key: "SaltMusic", plugin: SaltMusicPlugin, start: true,
//   mapping: "music", data: { workerUrl: "/salt/salt-worker.js" } }] }
```

## Building salt.wasm

The npm package and the release zip include `salt.wasm`, built and tested by CI. To build it
yourself:

```
rustup target add wasm32-unknown-unknown
cargo build --lib --release --target wasm32-unknown-unknown --no-default-features
cp target/wasm32-unknown-unknown/release/salt.wasm bindings/web/
node examples/wasm_smoke.mjs bindings/web/salt.wasm
```

It is about 1 MB (about 320 KB with gzip, 250 KB with Brotli) and imports nothing.

The server must send `.wasm` files as `application/wasm` (the worker falls back to a slower load
otherwise). With a Content-Security-Policy, the worker's script needs `'wasm-unsafe-eval'`, and
the page needs `worker-src 'self'`.

## SaltMusic

```js
import { SaltMusic } from "./salt/salt-music.js";

const music = new SaltMusic(); // or { context, destination, workerUrl }
await music.loadRendered("battle", "music/battle/");
music.play("battle");                  // from the first section, following the song's play order
music.setIntensity(1, 2);              // layer 1 fades in over 2 seconds
music.setParam("underwater", 0.8, 0.5); // a `param` the song declares, over half a second
music.goTo("fight", "bar");            // at the next bar line, then repeats
music.then("victory");                 // after the playing section ends
music.stinger("victory", "beat");      // once, on top, at the next beat
music.stop(1);                         // fade out over a second
```

| Method | What it does |
| --- | --- |
| `loadSong(name, source)` | render `.slt` text in the browser; resolves with the song's info, rejects with salt's errors |
| `loadRendered(name, url)` | load an exported folder; resolves with the song's info |
| `isReady(name)`, `songInfo(name)`, `unloadSong(name)` | info is `{ name, sections: [{ name, layers, bpm, bars, seconds }], order, warnings }` |
| `play(name)` | start a song at its first section and follow its `play` order, starting over at the end |
| `goTo(section, when = "bar", fade = 0)` | switch at `"now"`, `"beat"`, `"bar"` or `"end"` (of the playing section) and repeat it. `section` may be `"song/section"` to change songs |
| `then(section)` | play `section` once the current one ends; queued sections play in turn, the last repeats |
| `stinger(section, when = "beat")` | play every layer of `section` once on top |
| `setIntensity(value, seconds = 1)` | 0 to 9; layer N plays from intensity N, fractions blend it in part way |
| `setParam(name, value, seconds = 0.5)` | 0 to 1: moves a parameter the song declares (`param danger`) and the layers and mix that follow it; throws when no loaded song declares it |
| `setVolume(value)`, `stop(seconds = 1)` | overall volume (1 is normal); fade out and stop |
| `status()` | `{ song, section, bar, beat, intensity, playing, params, counters, rules, rulesError, droppedInputs, droppedCues }` |
| `destroy()` | stop and let go of the audio nodes and the worker |

### Rules

A song's [rules](../../docs/LANGUAGE.md#rules-music-that-answers-the-game) (`choose`, `on`,
`when`, `every`) run here as they do in `GameMusic`: the same switches on the same beats, the same
`pick` and `chance` draws from the same seed.

```js
music.trigger("hit");          // an event the song declares (`event hit`): its `on hit` rules run
music.setCounter("phase", 2);  // a counter it declares, to restore a checkpoint, say
for (const cue of music.takeCues()) game.events.emit(cue.name); // `cue roar` in a rule
```

| Method | What it does |
| --- | --- |
| `trigger(event)` | report an event the song declares; throws for one no loaded song declares |
| `setRules(on)`, `resetRules()` | turn the rules off (the game alone moves the music) and back on; start them over (counters, timers, picks, waiting cues) |
| `setCounter(name, value)`, `counter(name)` | set or read a counter the song declares (whole numbers) |
| `setSeed(seed)` | the seed of `pick` and `chance`, for every song (by default one from the song's name) |
| `takeCues()` | the cues the song sent since the last call, oldest first: `{ name, song, section, bar, beat, at }`, `at` on `context.currentTime` |
| `takeTrace()` | what the rules did lately (up to 256 lines): `{ at, song, section, bar, line, cause, what, outcome }` |
| `setInputLatency(seconds)` | how far ahead calls take effect while rules are involved (see below) |

The music is decided a little ahead of what is heard (a quarter second; a second and a half in a
hidden tab). While a song with rules plays, or is about to, every call the game makes (`goTo`,
`setIntensity`, `trigger` and the rest) takes effect at that horizon, in the order made, so the
rules see the game's calls and the music's own bar lines and beats in one order, as `GameMusic`
does. `setInputLatency(0.25)` in a game that also ships with `GameMusic` keeps the two in step.
A song without rules works as before: calls take effect at once.

`examples/web_rules_check.mjs` runs the songs in `tests/rules` here and checks that what the rules
did reads exactly as `salt-lang rules` prints it.

Browsers start audio only after the player clicks or presses a key. Call
`music.context.resume()` from an input handler, or pass the game's own context (Phaser does this
for you).

## Phaser 3

```js
import { SaltMusicPlugin } from "./salt/salt-phaser.js";

new Phaser.Game({
  // ...
  plugins: { global: [{ key: "SaltMusic", plugin: SaltMusicPlugin, start: true, mapping: "music" }] },
  scene: {
    async create() {
      await this.music.loadRendered("battle", "music/battle/");
      this.music.play("battle");
    },
  },
});
```

Every `SaltMusic` method is on the plugin (`this.music` in a scene). The music plays through
Phaser's own audio context and output, so Phaser unlocks the audio, and `this.sound.mute` and
`this.sound.volume` apply to the music as well. When Phaser pauses its audio (the game loses
focus, with `pauseOnBlur` on), the music pauses too. Phaser must use Web Audio, its default; with
`audio.disableWebAudio` the plugin refuses to start. If `salt-worker.js` is not next to
`salt-phaser.js`, pass `data: { workerUrl }` in the plugin config.

## Notes

- Keep exported stems as WAV. Compressed formats can add a little silence at the start of a file,
  which shifts the loop and the bar lines; test any you try.
- In a background tab, browsers run timers once a second; the player then schedules 1.5 seconds
  ahead instead of 0.25, so the music keeps going.
- A song with a `master` line (EQ, a glue compressor and a limiter over the whole mix) plays
  through Web Audio's own filters and compressors, set from its song.json: close to what salt's
  other players make, not the same to the sample.
