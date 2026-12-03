// Renders through salt.wasm the way bindings/web/salt-worker.js does, and fails loudly if it can't.
//
//   cargo build --lib --release --target wasm32-unknown-unknown --no-default-features
//   node examples/wasm_smoke.mjs [target/wasm32-unknown-unknown/release/salt.wasm]

import { readFileSync } from "node:fs";

const path = process.argv[2] || "target/wasm32-unknown-unknown/release/salt.wasm";
const { instance } = await WebAssembly.instantiate(readFileSync(path), {});
const salt = instance.exports;
const decoder = new TextDecoder();
const text = (pointer, length) => decoder.decode(new Uint8Array(salt.memory.buffer, pointer, length));

function fail(message) {
  console.error(`wasm smoke test: ${message}`);
  process.exit(1);
}

function render(fn, source) {
  const bytes = new TextEncoder().encode(source);
  const pointer = salt.salt_alloc(bytes.length);
  new Uint8Array(salt.memory.buffer, pointer, bytes.length).set(bytes);
  const ok = fn(pointer, bytes.length, 44100) === 1;
  salt.salt_free(pointer, bytes.length);
  return { ok, report: JSON.parse(text(salt.salt_report(), salt.salt_report_len())) };
}

const song = `bpm 120
section calm
  sine q1 q3 h5 |
  square layer 1 h5 h3 |
end_section
section fight
  saw w1 |
end_section
play calm fight`;

// A seamless stereo loop.
const loop = render(salt.salt_render, song);
if (!loop.ok) fail(`the loop did not render: ${loop.report.errors.join("\n")}`);
const frames = salt.salt_frames();
const left = new Float32Array(salt.memory.buffer, salt.salt_left(), frames);
if (Math.abs(frames / 44100 - loop.report.seconds) > 0.01) fail(`${frames} frames for ${loop.report.seconds} s`);
if (!left.some((x) => x !== 0)) fail("the loop is silent");

// Game stems: calm has layers 0 and 1, fight has layer 0.
const game = render(salt.salt_render_game, song);
if (!game.ok) fail(`the game render failed: ${game.report.errors.join("\n")}`);
if (salt.salt_stem_count() !== 3) fail(`${salt.salt_stem_count()} stems, expected 3`);
if (game.report.manifest.format !== "salt-rendered-song") fail("the manifest has the wrong format");

// Errors come back as a report, not a crash.
const broken = render(salt.salt_render, "section a\n  nosuchsound q1\nend_section");
if (broken.ok || !broken.report.errors.length) fail("a broken song rendered");

// The words an editor offers.
const words = JSON.parse(text(salt.salt_words(), salt.salt_words_len()));
for (const list of ["sounds", "drums", "modes", "catalog"]) {
  if (!words[list]?.length) fail(`no ${list} in salt_words`);
}

console.log(`wasm smoke test passed: ${loop.report.seconds} s loop, 3 stems, errors reported`);
