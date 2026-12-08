// Checks the web player's rules (bindings/web/salt-music.js) against salt's own: each song in
// tests/rules is run with its calls, as `salt-lang rules song.slt --inputs song.calls` runs it,
// and what the rules did must read exactly as the Rust player's dry run (song.out). The songs'
// timings and rules come from song.json (the Rust test writes it). No browser or sound:
// `node examples/web_rules_check.mjs`.
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";

class Param {
  constructor(value) {
    this.value = value;
  }
  setValueAtTime() {}
  linearRampToValueAtTime() {}
  cancelAndHoldAtTime() {}
  cancelScheduledValues() {}
  setValueCurveAtTime() {}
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
  createBiquadFilter() {
    return Object.assign(new Node(), { frequency: new Param(350), Q: new Param(1) });
  }
  createBufferSource() {
    return new Source();
  }
}

globalThis.setInterval = () => 0;
globalThis.clearInterval = () => {};
const { SaltMusic, draw, fnv1a } = await import("../bindings/web/salt-music.js");

// The random draws are the Rust engine's (src/rules.rs `draw` and `fnv1a`).
assert.equal(fnv1a("song"), 0x115d7a14);
assert.equal(fnv1a("café"), 0xa82b5049);
assert.equal(draw(0, 0, 0, 0), 0x7fbd07fc);
assert.equal(draw(7, 3, 12, 1), 0xd878b5a5);
assert.equal(draw(0xffffffff, 255, 0xffffffff, 9), 0xc768ea21);

const RATE = 8000; // the dry run's rate: calls land on these samples

/** The dry run of `salt-lang rules`, on the web player: the same text, line for line. */
function dryRun(manifest, timeline) {
  const calls = [];
  timeline.split("\n").forEach((raw, i) => {
    const text = raw.split("//")[0].trim();
    if (!text) return;
    const words = text.split(/\s+/);
    calls.push([Number(words[0].replace(/s+$/, "")), i + 1, words.slice(1)]);
  });
  calls.sort((a, b) => a[0] - b[0]);
  const context = new Context();
  const music = new SaltMusic({ context, workerUrl: "unused", lookahead: 0 });
  music.setInputLatency(0);
  music.songs.set("song", music.parse("song", manifest, () => null));
  const info = music.songInfo("song");
  if (!calls.some((c) => c[2][0] === "play" || c[2][0] === "go")) calls.unshift([0, 0, ["play"]]);
  const end = Math.min(3600, Math.max(0, calls.length ? calls[calls.length - 1][0] + 8 : 8));
  let out = "";
  let made = 0;
  let heard = null;
  const fixed = (x) => x.toFixed(3).padStart(8);
  const report = () => {
    for (const t of music.takeTrace()) {
      if (t.section !== null && t.section !== heard) {
        out += `          -- ${t.section} --\n`;
        heard = t.section;
      }
      const place = t.section !== null ? `${t.section} bar ${t.bar}` : "-";
      const outcome = t.outcome === "done" ? "" : `  (${t.outcome})`;
      out += `${fixed(t.at)}  ${place.padEnd(20)} ${t.what.padEnd(28)} [${t.cause}, line ${t.line}]${outcome}\n`;
    }
    for (const c of music.takeCues()) out += `${fixed(c.at)}  cue ${c.name} to the game (${c.section ?? ""} bar ${c.bar} beat ${c.beat})\n`;
    const status = music.status();
    const now = status.playing ? status.section : null;
    if (now !== heard) {
      out += `          -- ${now ?? "silence"} --\n`;
      heard = now;
    }
  };
  const fillTo = (until) => {
    const target = Math.round(until * RATE);
    while (made < target) {
      made += Math.min(target - made, 400);
      context.currentTime = made / RATE;
      music.schedule();
      report();
    }
  };
  const when = (w, fallback) => w ?? fallback;
  for (const [at, line, w] of calls) {
    fillTo(Math.min(at, end));
    if (at > end) break;
    const n = (i) => Number(w[i]);
    switch (w[0]) {
      case "play":
        music.play(w[1] ?? "song");
        break;
      case "go":
        music.goTo(w[1], when(w[2], "bar"), 0);
        break;
      case "then":
        music.then(w[1]);
        break;
      case "stinger":
        music.stinger(w[1], when(w[2], "beat"));
        break;
      case "intensity":
        music.setIntensity(n(1), 2);
        break;
      case "param":
        music.setParam(w[1], n(2), 0);
        break;
      case "event":
        music.trigger(w[1]);
        break;
      case "counter":
        music.setCounter(w[1], Math.trunc(n(2)));
        break;
      case "rules":
        music.setRules(w[1] !== "off");
        break;
      case "reset":
        music.resetRules();
        break;
      case "seed":
        music.setSeed(n(1));
        break;
      case "stop":
        music.stop(w[1] === undefined ? 1 : n(1));
        break;
      default:
        throw new Error(`line ${line}: '${w[0]}' is not a call`);
    }
    if (line > 0) out += `${fixed(at)}  > ${w.join(" ")}\n`;
  }
  fillTo(end);
  if (!info.events.length && !info.counters.length && !out.includes("fires")) out += "(The song has no rules.)\n";
  return out;
}

const dir = new URL("../tests/rules/", import.meta.url);
const songs = readdirSync(dir).filter((f) => f.endsWith(".slt")).sort();
assert.ok(songs.length, "no songs in tests/rules");
let failed = 0;
for (const file of songs) {
  const name = file.slice(0, -4);
  const manifest = JSON.parse(readFileSync(new URL(`${name}.json`, dir), "utf8"));
  const timeline = readFileSync(new URL(`${name}.calls`, dir), "utf8");
  const expected = readFileSync(new URL(`${name}.out`, dir), "utf8");
  const got = dryRun(manifest, timeline);
  if (got === expected) continue;
  failed++;
  const [a, b] = [expected.split("\n"), got.split("\n")];
  const at = a.findIndex((line, i) => line !== b[i]);
  console.error(`tests/rules/${name}: the web player's rules differ from salt's, from line ${at + 1}:`);
  console.error(`  salt: ${a.slice(at, at + 4).join("\n        ")}`);
  console.error(`  web:  ${b.slice(at, at + 4).join("\n        ")}`);
}
if (failed) process.exit(1);
console.log(`web rules check passed (${songs.length} songs)`);
