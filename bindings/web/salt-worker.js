// salt in a web page: renders songs off the main thread with salt.wasm (built with
// `cargo build --lib --release --target wasm32-unknown-unknown --no-default-features`),
// which must sit next to this file.
//
//   const worker = new Worker("salt-worker.js");
//   worker.postMessage({ id: 1, source: songText, sampleRate: 44100 });
//   worker.onmessage = (e) => { const { id, ok, report, left, right } = e.data; ... };
//
// Post { id, game: true, source, sampleRate } to render it as a game plays it (salt-music.js
// does this): `report.manifest` is the song.json `salt-lang export` writes, and `stems` are
// Int16Arrays, one per section and layer in the order the manifest lists them.
//
// Post { words: true } to get { words } back: the names salt knows (built-in `sounds`, `drums`,
// scale `modes` and the sampled-instrument `catalog`, each { name, about, plays }), for an editor.
//
// `left` and `right` are Float32Arrays: the song as a seamless stereo loop. `report` holds
// `errors` and `warnings` (strings, with line numbers), `seconds`, `sample_rate` and
// `sections` ({ name, start, end, bar } in seconds, in the order they play) and `hits` (the
// seconds at which the kick, snare and clap play: { kick: [...], ... }). On errors `ok`
// is false and there is no audio. When `crashed` is true the engine stopped: start a new worker.
//
// salt in a browser plays its built-in sounds; sampled instruments play their fallback.

"use strict";

const engine = (async () => {
  const url = new URL("salt.wasm", self.location.href);
  const response = await fetch(url);
  if (!response.ok) throw new Error(`could not load ${url.pathname} (${response.status})`);
  const { instance } = WebAssembly.instantiateStreaming
    ? await WebAssembly.instantiateStreaming(response, {}).catch(async () => WebAssembly.instantiate(await (await fetch(url)).arrayBuffer(), {}))
    : await WebAssembly.instantiate(await response.arrayBuffer(), {});
  return instance.exports;
})();

const encoder = new TextEncoder();
const decoder = new TextDecoder();

// Text in the engine's memory. Take `memory.buffer` only after the calls that gave the
// pointer: a call that allocates can grow the memory, which replaces the buffer.
function read(salt, pointer, length) {
  return decoder.decode(new Uint8Array(salt.memory.buffer, pointer, length));
}

self.onmessage = async (event) => {
  const { id, source = "", sampleRate = 44100, words, game } = event.data || {};
  let salt;
  try {
    salt = await engine;
  } catch (error) {
    self.postMessage({ id, ok: false, crashed: true, report: { ok: false, errors: [`salt could not start: ${error.message}`], warnings: [] } });
    return;
  }
  if (words) {
    try {
      const text = read(salt, salt.salt_words(), salt.salt_words_len());
      self.postMessage({ id, words: JSON.parse(text) });
    } catch (error) {
      self.postMessage({ id, words: null, error: `salt could not list its words: ${error.message}` });
    }
    return;
  }
  try {
    const bytes = encoder.encode(source);
    const pointer = salt.salt_alloc(bytes.length);
    new Uint8Array(salt.memory.buffer, pointer, bytes.length).set(bytes);
    const ok = (game ? salt.salt_render_game : salt.salt_render)(pointer, bytes.length, sampleRate) === 1;
    salt.salt_free(pointer, bytes.length);
    const report = JSON.parse(read(salt, salt.salt_report(), salt.salt_report_len()));
    if (!ok) {
      self.postMessage({ id, ok: false, report });
      return;
    }
    if (game) {
      const stems = [];
      for (let i = 0; i < salt.salt_stem_count(); i++) {
        const at = salt.salt_stem(i);
        const length = salt.salt_stem_len(i);
        stems.push(new Int16Array(salt.memory.buffer, at, length).slice());
      }
      self.postMessage({ id, ok: true, report, stems }, stems.map((s) => s.buffer));
      return;
    }
    const frames = salt.salt_frames();
    const leftAt = salt.salt_left();
    const rightAt = salt.salt_right();
    // Copies: the engine's memory is reused by the next render.
    const left = new Float32Array(salt.memory.buffer, leftAt, frames).slice();
    const right = new Float32Array(salt.memory.buffer, rightAt, frames).slice();
    self.postMessage({ id, ok: true, report, left, right }, [left.buffer, right.buffer]);
  } catch (error) {
    // A trap leaves the engine in an unknown state.
    self.postMessage({ id, ok: false, crashed: true, report: { ok: false, errors: [`salt hit an internal error: ${error.message}`], warnings: [] } });
  }
};
