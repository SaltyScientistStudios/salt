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
  setValueCurveAtTime(curve) {
    this.curve = curve;
  }
}
class Node {
  outputs = [];
  connect(node) {
    this.outputs.push(node);
    return node;
  }
  disconnect() {
    this.outputs = [];
  }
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
  createBiquadFilter() {
    return Object.assign(new Node(), { type: "lowpass", frequency: new Param(350), Q: new Param(1), gain: new Param(0) });
  }
  createDynamicsCompressor() {
    const params = { threshold: -24, knee: 30, ratio: 12, attack: 0.003, release: 0.25 };
    return Object.assign(new Node(), Object.fromEntries(Object.entries(params).map(([k, v]) => [k, new Param(v)])));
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

// Parameters: a layer and the mix's low-pass follow them; their starts hold until set.
{
  const context = new Context();
  const music = player(context);
  const params = [{ name: "danger", default: 0 }, { name: "underwater", default: 0.5 }];
  const controls = [
    { param: "danger", target: "layer", layer: 1, setting: "volume", from: 0, to: 1 },
    { param: "underwater", target: "mix", setting: "lowpass", from: 20000, to: 500 },
  ];
  music.reply = { ...good(), report: { manifest: { ...manifest, params, controls }, warnings: [] } };
  const info = await music.loadSong("s", "...");
  assert.deepEqual(info.params, params);
  music.play("s");
  run(music, context, 0, 0.1);
  const last = (param) => param.curve[param.curve.length - 1];
  assert.equal(last(music.paramLayers[1].gain), 0, "danger starts at 0");
  assert.ok(Math.abs(last(music.lowpass.frequency) - 3162.3) < 1, "halfway from 20000 to 500 Hz in pitch");
  music.setParam("danger", 1, 1);
  assert.equal(last(music.paramLayers[1].gain), 1);
  context.currentTime += 0.5;
  assert.ok(Math.abs(music.status().params.danger - 0.5) < 1e-9);
  assert.throws(() => music.setParam("dangr", 1), /danger, underwater/);
  music.reply = { ...good(), report: { manifest: { ...manifest, params, controls: [{ ...controls[0], param: "nobody" }] }, warnings: [] } };
  await assert.rejects(music.loadSong("t", "..."), /nobody/);
}

// The master bus: the playing song's chain runs between the mix and the parameters' filters.
{
  const context = new Context();
  const music = player(context);
  const master = { steps: [{ eq: "high", hz: 8000, db: 2 }, { compress: 0.3 }], limiter: true, post: 1.5 };
  music.reply = { ...good(), report: { manifest: { ...manifest, master }, warnings: [] } };
  await music.loadSong("s", "...");
  music.play("s");
  run(music, context, 0, 0.1);
  const chain = [];
  for (let node = music.masterIn; node !== music.masterOut; node = node.outputs[0]) chain.push(node);
  const [, shelf, glue, level, limiter, after] = chain;
  assert.equal(chain.length, 6);
  assert.equal(shelf.type, "highshelf");
  assert.equal(shelf.gain.value, 2);
  assert.ok(Math.abs(glue.threshold.value - (20 * Math.log10(0.89) - 6.2)) < 1e-9);
  assert.ok(level.gain.value < 1.5, "the glue compressor's own make-up comes off");
  assert.equal(limiter.ratio.value, 20);
  assert.ok(after.gain.value < 1, "and the limiter's after it");
  assert.deepEqual(music.masterOut.outputs, [music.lowpass]);
  music.reply = { ...good(), report: { manifest: { ...manifest, master: { ...master, post: "loud" } }, warnings: [] } };
  await assert.rejects(music.loadSong("t", "..."), /master bus/);
}

console.log("web player smoke test passed");
