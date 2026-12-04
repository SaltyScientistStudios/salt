// Checks SaltMusic's scheduler (bindings/web/salt-music.js) on a stand-in for Web Audio,
// with no browser, wasm or sound: `node examples/web_player_smoke.mjs`.
import assert from "node:assert/strict";

class Param {
  constructor(value) {
    this.value = value;
  }
  setValueAtTime() {}
  linearRampToValueAtTime() {}
  cancelAndHoldAtTime() {}
  cancelScheduledValues() {}
}
class Node {
  connect(node) {
    return node;
  }
  disconnect() {}
}
class Gain extends Node {
  gain = new Param(1);
}
class Source extends Node {
  start() {}
  stop() {}
}
class Context {
  currentTime = 0;
  state = "running";
  sampleRate = 48000;
  destination = new Node();
  createGain() {
    return new Gain();
  }
  createWaveShaper() {
    return new Node();
  }
  createBufferSource() {
    return new Source();
  }
  createBuffer(channels, length, rate) {
    return { duration: length / rate, getChannelData: () => new Float32Array(length) };
  }
}

globalThis.setInterval = () => 0;
globalThis.clearInterval = () => {};
const { SaltMusic } = await import("../bindings/web/salt-music.js");

const rate = 1000;
const section = (name, body = 2000) => ({ name, body, bar: 2000, beat: 500, stems: [{ layer: 0, file: `${name}.wav` }] });
const manifest = { sample_rate: rate, order: ["a", "b"], sections: [section("a"), section("b"), section("c")] };
const good = () => ({ ok: true, report: { manifest, warnings: [] }, stems: [0, 1, 2].map(() => new Int16Array(2500)) });

function player(context) {
  const music = new SaltMusic({ context, workerUrl: "unused" });
  music.reply = good();
  music.request = async () => music.reply;
  return music;
}
function run(music, context, from, to) {
  const seen = [];
  for (let t = from; t < to; t += 0.025) {
    context.currentTime = t;
    music.schedule();
    const name = music.current && `${music.current.song}/${music.current.section.name}`;
    if (name && seen[seen.length - 1] !== name) seen.push(name);
  }
  return seen;
}

// A reload that fails leaves the older version playable.
{
  const context = new Context();
  const music = player(context);
  await music.loadSong("s", "...");
  music.reply = { ok: false, report: { errors: ["line 3: oops"] } };
  await assert.rejects(music.loadSong("s", "bad"), /oops/);
  assert.equal(music.isReady("s"), true, "a failed reload keeps the old version ready");
  music.play("s");
  assert.deepEqual(run(music, context, 0, 1), ["s/a"]);
}

// A first load that fails drops the play waiting for it.
{
  const context = new Context();
  const music = player(context);
  music.reply = { ok: false, report: { errors: ["nope"] } };
  const loading = music.loadSong("s", "bad");
  music.play("s");
  await assert.rejects(loading, /nope/);
  assert.equal(music.pending, null);
  assert.equal(music.isReady("s"), false);
}

// then() right after play(): the queued section plays next and repeats.
{
  const context = new Context();
  const music = player(context);
  await music.loadSong("s", "...");
  music.play("s");
  music.then("c");
  assert.deepEqual(run(music, context, 0, 9), ["s/a", "s/c"]);
}

// Unloading a song that is queued (or waiting as a stinger) leaves the playing one alone.
{
  const context = new Context();
  const music = player(context);
  await music.loadSong("s", "...");
  await music.loadSong("t", "...");
  music.play("s");
  music.then("t/c");
  music.stinger("t/b", "end");
  run(music, context, 0, 1);
  music.unloadSong("t");
  assert.deepEqual(music.queue, []);
  assert.deepEqual(music.stingers, []);
  assert.deepEqual(run(music, context, 1, 6), ["s/a"]);
}

// Unloading the playing song while its stop fades out schedules nothing more from it.
{
  const context = new Context();
  const music = player(context);
  await music.loadSong("s", "...");
  music.play("s");
  run(music, context, 0, 1.9);
  music.unloadSong("s");
  run(music, context, 1.9, 3);
}

// A section shorter than 10 ms is refused.
{
  const context = new Context();
  const music = player(context);
  music.reply = { ok: true, report: { manifest: { sample_rate: rate, sections: [section("tiny", 1)] } }, stems: [new Int16Array(1)] };
  await assert.rejects(music.loadSong("tiny", "..."), /too short/);
  assert.equal(music.loading.size, 0);
}

console.log("web player smoke test passed");
