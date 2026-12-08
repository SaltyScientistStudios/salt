// salt's game music player for the web: the same player as salt::game::GameMusic (Rust) and
// SaltMusic (Unity, Godot), on the Web Audio API. A song's sections are the game's states;
// parts with `layer N` come in as the intensity rises; switches land on the next beat, bar
// or section end; stingers play on top.
//
//   import { SaltMusic } from "./salt-music.js";
//   const music = new SaltMusic();                         // or { context, destination }
//   await music.loadRendered("village", "music/village/"); // a folder from `salt-lang export`
//   music.play("village");
//   music.setIntensity(1, 2);                              // layer 1 fades in over 2 seconds
//   music.goTo("fight", "bar");                            // at the next bar line
//   music.stinger("victory");                              // on the next beat, on top
//   music.setParam("underwater", 1, 0.5);                  // a `param` the song declares
//
// `loadSong(name, sourceText)` renders a .slt song in the browser instead (salt-worker.js and
// salt.wasm next to this file), with salt's built-in sounds.
//
// Browsers start audio only after the player clicks or presses a key: call
// `music.context.resume()` from an input handler (Phaser does this for its own context).

const LOOKAHEAD = 0.25; // seconds of music scheduled ahead of the audio clock
const LOOKAHEAD_HIDDEN = 1.5; // timers run once a second in a background tab
const TICK_MS = 25;
const LATENCY = 0.03; // the soonest a change can be scheduled
const SWITCH_FADE = 0.08; // a switch at a beat or bar fades the old section this fast
const NOW_FADE = 0.5; // a switch "now" crossfades this long
const WHENS = ["now", "beat", "bar", "end"];
const BUTTERWORTH_Q_DB = -3.0103; // a Web Audio low- or high-pass's Q is in dB: 1/sqrt(2)
const PARAM_POINTS_PER_SECOND = 60; // a parameter's move, as a curve of this many points a second

export class SaltMusic {
  /**
   * @param {object} [options]
   * @param {AudioContext} [options.context] the game's audio context (one is made if absent)
   * @param {AudioNode} [options.destination] where the music goes (the context's output by default)
   * @param {string|URL} [options.workerUrl] salt-worker.js, for loadSong (next to this file by default)
   */
  constructor({ context, destination, workerUrl } = {}) {
    const ctx = (this.context = context || new (globalThis.AudioContext || globalThis.webkitAudioContext)());
    this.workerUrl = workerUrl || new URL("./salt-worker.js", import.meta.url);
    this.songs = new Map();
    this.loading = new Map();
    this.generation = 0;

    // Layers 0-9 -> each layer's parameter gain -> mix -> the parameters' low-pass, high-pass
    // and volume -> volume -> master (stop fades) -> soft clip -> out.
    this.mix = ctx.createGain();
    this.lowpass = ctx.createBiquadFilter();
    this.lowpass.type = "lowpass";
    this.highpass = ctx.createBiquadFilter();
    this.highpass.type = "highpass";
    for (const filter of [this.lowpass, this.highpass]) filter.Q.value = BUTTERWORTH_Q_DB;
    this.lowpass.frequency.value = ctx.sampleRate / 2;
    this.highpass.frequency.value = 0;
    this.paramVolume = ctx.createGain();
    this.volumeNode = ctx.createGain();
    this.masterNode = ctx.createGain();
    const halve = ctx.createGain();
    halve.gain.value = 0.5;
    this.clip = ctx.createWaveShaper();
    this.clip.curve = softClipCurve();
    this.mix.connect(this.lowpass).connect(this.highpass).connect(this.paramVolume).connect(this.volumeNode).connect(this.masterNode).connect(halve).connect(this.clip).connect(destination || ctx.destination);
    this.paramLayers = Array.from({ length: 10 }, () => {
      const gain = ctx.createGain();
      gain.connect(this.mix);
      return gain;
    });
    this.layers = Array.from({ length: 10 }, (_, layer) => {
      const gain = ctx.createGain();
      gain.gain.value = layer === 0 ? 1 : 0;
      gain.connect(this.paramLayers[layer]);
      return gain;
    });
    this.params = new Map(); // name -> { from, to, start, end } (seconds of the audio clock)
    this.mixSong = null; // the song whose parameters the mix follows

    this.intensity = 0;
    this.current = null; // the section instance the music is in (or will be, once scheduled)
    this.live = new Set(); // every instance still sounding, tails and stingers included
    this.pending = null; // { song, section, when, fade, flow }
    this.queue = []; // [song, section] to play next
    this.flow = "song"; // "song": follow the play order; "loop": repeat the section
    this.stingers = []; // [song, section, when]
    this.stopping = 0; // a stop fading out (its number, or 0)
    this.timer = setInterval(() => this.schedule(), TICK_MS);
  }

  // ---- loading ----

  /**
   * Render a salt song (its text) in the browser and load it as `name`. Resolves with its
   * info once it can play; rejects with salt's error messages.
   */
  async loadSong(name, source) {
    const generation = this.startLoading(name);
    try {
      return await this.renderSong(name, generation, source);
    } catch (error) {
      this.failLoading(name, generation);
      throw error;
    }
  }

  async renderSong(name, generation, source) {
    const { ok, report, stems } = await this.request({ game: true, source, sampleRate: clampRate(this.context.sampleRate) });
    if (!ok) throw new Error((report.errors || []).join("\n\n"));
    let next = 0;
    const song = this.parse(name, report.manifest, (stem) => {
      const samples = stems[next++];
      const rate = report.manifest.sample_rate;
      const buffer = this.context.createBuffer(1, Math.max(1, samples.length), rate);
      const channel = buffer.getChannelData(0);
      for (let i = 0; i < samples.length; i++) channel[i] = samples[i] / 32768;
      return buffer;
    });
    song.info.warnings = report.warnings || [];
    return this.finishLoading(name, generation, song);
  }

  /**
   * Load a song exported with `salt-lang export` (the folder's song.json and its stems) from
   * `url`, a folder on the game's server. Resolves with its info once it can play.
   */
  async loadRendered(name, url) {
    const generation = this.startLoading(name);
    try {
      return await this.fetchRendered(name, generation, url);
    } catch (error) {
      this.failLoading(name, generation);
      throw error;
    }
  }

  async fetchRendered(name, generation, url) {
    const base = new URL(String(url).endsWith("/") ? String(url) : `${url}/`, globalThis.location?.href);
    const response = await fetch(new URL("song.json", base));
    if (!response.ok) throw new Error(`Cannot read ${new URL("song.json", base)} (${response.status})`);
    const manifest = await response.json();
    const files = [];
    this.parse(name, manifest, (stem) => files.push(stem) && null);
    const buffers = await Promise.all(
      files.map(async (stem) => {
        const file = stem.file;
        if (typeof file !== "string" || !file || file.startsWith("/") || file.includes("..") || file.includes(":") || file.includes("\\")) {
          throw new Error(`song.json names a stem outside its folder: '${file}'`);
        }
        const r = await fetch(new URL(file, base));
        if (!r.ok) throw new Error(`Cannot read ${new URL(file, base)} (${r.status})`);
        return this.context.decodeAudioData(await r.arrayBuffer());
      })
    );
    let next = 0;
    const song = this.parse(name, manifest, () => buffers[next++]);
    return this.finishLoading(name, generation, song);
  }

  /** Whether a song is loaded and can play straight away. */
  isReady(name) {
    return this.songs.has(name) && !this.loading.has(name);
  }

  /** A loaded song's sections ({ name, layers, bpm, bars, seconds }), `play` order and warnings. */
  songInfo(name) {
    return this.songs.get(name)?.info;
  }

  /** Forget a song (it fades out if it is playing). */
  unloadSong(name) {
    if (this.current?.song === name) this.stop(0.3);
    this.forget(name);
    this.songs.delete(name);
    this.loading.delete(name);
  }

  // ---- playing ----

  /** Play a song from its first section, following its `play` order (starting over at the end). */
  play(name) {
    const info = this.songs.get(name)?.info;
    if (!info && !this.loading.has(name)) throw new Error(`No song called '${name}' is loaded`);
    this.wake();
    this.queue = [];
    this.pending = { song: name, section: info ? info.order[0] : null, when: this.current ? "bar" : "now", fade: SWITCH_FADE, flow: "song" };
  }

  /**
   * Switch to `section` (of the playing song, or "song/section") at `when` ("now", "beat",
   * "bar" or "end": the end of the playing section) and repeat it until told otherwise.
   * `fade` (seconds): the crossfade for "now", or how fast the old section fades.
   */
  goTo(section, when = "bar", fade = 0) {
    const [song, name] = this.resolve(section);
    this.wake();
    this.queue = [];
    const seconds = fade > 0 ? fade : when === "now" ? NOW_FADE : SWITCH_FADE;
    this.pending = { song, section: name, when: checkWhen(when), fade: seconds, flow: "loop" };
  }

  /** After the playing (or pending) section ends, play `section`. Queued sections play in turn; the last one repeats. */
  then(section) {
    this.queue.push(this.resolve(section));
    this.flow = "loop";
    // A switch still to come would set the flow back when it starts.
    if (this.pending) this.pending.flow = "loop";
  }

  /** Play `section` once on top of the music, starting at `when` (default the next beat). */
  stinger(section, when = "beat") {
    this.stingers.push([...this.resolve(section), checkWhen(when)]);
  }

  /** The intensity, 0 to 9 (fractions blend a layer in part way): parts in `layer N` play from N up. The change takes `seconds`. */
  setIntensity(intensity, seconds = 1) {
    if (!Number.isFinite(intensity)) return;
    this.intensity = Math.min(9, Math.max(0, intensity));
    const now = this.context.currentTime;
    const span = Number.isFinite(seconds) ? Math.max(0.005, seconds) : 0.005;
    this.layers.forEach((node, layer) => {
      const target = layer === 0 ? 1 : Math.min(1, Math.max(0, this.intensity - layer + 1));
      const from = node.gain.value;
      holdNow(node.gain, now);
      // A full step (0 to 1) takes `seconds`; a smaller one less, as in GameMusic.
      node.gain.linearRampToValueAtTime(target, now + Math.max(0.005, span * Math.abs(target - from)));
    });
  }

  /**
   * Move a parameter the song declares (`param danger`) to `value` (0-1) over `seconds`: what
   * follows it (`ramp layer 2 volume 0 to 1 with danger`, `ramp mix lowpass 20000 to 600 with
   * underwater`) follows. Songs that declare the same parameter share it.
   */
  setParam(name, value, seconds = 0.5) {
    const songs = [...this.songs.values()];
    if (!songs.some((song) => song.params.some((p) => p.name === name))) {
      const known = [...new Set(songs.flatMap((song) => song.params.map((p) => p.name)))].sort();
      throw new Error(known.length ? `No loaded song declares parameter '${name}'; they declare: ${known.join(", ")}` : `No loaded song declares parameter '${name}' (a song declares one with: param ${name})`);
    }
    if (!Number.isFinite(value)) return;
    const now = this.context.currentTime;
    const span = Number.isFinite(seconds) ? Math.max(0.02, seconds) : 0.02;
    this.params.set(name, { from: this.paramValue(name, now), to: Math.min(1, Math.max(0, value)), start: now, end: now + span });
    this.applyMix(span);
  }

  /** A parameter's value at `time` on the audio clock (its default until the game sets it). */
  paramValue(name, time = this.context.currentTime) {
    const p = this.params.get(name);
    if (p) return time >= p.end ? p.to : p.from + (p.to - p.from) * Math.max(0, (time - p.start) / (p.end - p.start));
    const song = this.songs.get(this.mixSong) ?? [...this.songs.values()].find((s) => s.params.some((q) => q.name === name));
    return song?.params.find((q) => q.name === name)?.default ?? 0;
  }

  /** Move the mix to what the playing song's parameters make, over the next `seconds`. */
  applyMix(seconds) {
    const ctx = this.context;
    this.mixSong = this.current?.song ?? this.pending?.song ?? null;
    const song = this.songs.get(this.mixSong);
    const controls = song?.controls ?? [];
    const now = ctx.currentTime;
    const points = Math.max(2, Math.min(512, Math.ceil(seconds * PARAM_POINTS_PER_SECOND) + 1));
    const curves = { volume: new Float32Array(points), lowpass: new Float32Array(points), highpass: new Float32Array(points), layers: Array.from({ length: 10 }, () => new Float32Array(points)) };
    for (let i = 0; i < points; i++) {
      const mix = mixOf(controls, (name) => this.paramValue(name, now + (seconds * i) / (points - 1)));
      curves.volume[i] = mix.volume;
      curves.lowpass[i] = mix.lowpass ?? ctx.sampleRate / 2;
      curves.highpass[i] = mix.highpass ?? 0;
      mix.layers.forEach((g, layer) => (curves.layers[layer][i] = g));
    }
    const follow = (param, curve) => {
      holdNow(param, now);
      param.setValueCurveAtTime(curve, now, seconds);
    };
    follow(this.paramVolume.gain, curves.volume);
    follow(this.lowpass.frequency, curves.lowpass);
    follow(this.highpass.frequency, curves.highpass);
    this.paramLayers.forEach((node, layer) => follow(node.gain, curves.layers[layer]));
  }

  /** The overall volume (1 is normal). */
  setVolume(volume) {
    if (!Number.isFinite(volume)) return;
    const now = this.context.currentTime;
    holdNow(this.volumeNode.gain, now);
    this.volumeNode.gain.linearRampToValueAtTime(Math.max(0, volume), now + 0.02);
  }

  /** Fade everything out over `seconds` and stop. */
  stop(seconds = 1) {
    const span = Number.isFinite(seconds) ? Math.max(0.005, seconds) : 0.005;
    const now = this.context.currentTime;
    this.pending = null;
    this.queue = [];
    this.stingers = [];
    const stop = ++this.generation;
    this.stopping = stop;
    holdNow(this.masterNode.gain, now);
    this.masterNode.gain.linearRampToValueAtTime(0, now + span);
    setTimeout(() => {
      if (this.stopping !== stop) return; // the music was started again meanwhile
      for (const instance of this.live) silence(instance, this.context.currentTime);
      this.live.clear();
      this.current = null;
      this.stopping = 0;
      holdNow(this.masterNode.gain, this.context.currentTime);
      this.masterNode.gain.setValueAtTime(1, this.context.currentTime + 0.01);
    }, span * 1000 + 30);
  }

  /** What is playing: { song, section, bar, beat, intensity, playing } (bar and beat count from 1). */
  status() {
    const now = this.context.currentTime;
    let instance = this.current;
    while (instance && instance.start > now) instance = instance.previous;
    if (instance && !this.stopping) {
      const s = instance.section;
      const pos = Math.max(0, now - instance.start);
      return { song: instance.song, section: s.name, bar: Math.floor(pos / s.bar) + 1, beat: Math.floor((pos % s.bar) / s.beat) + 1, intensity: this.intensity, playing: true, params: this.paramsOf(instance.song) };
    }
    if (this.pending) return { song: this.pending.song, section: this.pending.section, bar: 1, beat: 1, intensity: this.intensity, playing: true, params: this.paramsOf(this.pending.song) };
    return { song: null, section: null, bar: 0, beat: 0, intensity: this.intensity, playing: false, params: {} };
  }

  /** A song's parameters and where each is now. */
  paramsOf(name) {
    const song = this.songs.get(name);
    return Object.fromEntries((song?.params ?? []).map((p) => [p.name, this.paramValue(p.name)]));
  }

  /** Stop everything and let go of the audio nodes and the worker. */
  destroy() {
    clearInterval(this.timer);
    for (const instance of this.live) silence(instance, this.context.currentTime);
    this.live.clear();
    this.mix.disconnect();
    this.clip.disconnect();
    this.worker?.terminate();
    this.worker = null;
  }

  // ---- the scheduler: runs every 25 ms and commits what falls within the lookahead ----

  schedule() {
    const ctx = this.context;
    if (ctx.state !== "running") return;
    const horizon = ctx.currentTime + (globalThis.document?.hidden ? LOOKAHEAD_HIDDEN : LOOKAHEAD);
    // Another song took over: the mix follows its parameters.
    if ((this.current?.song ?? this.pending?.song ?? null) !== this.mixSong) this.applyMix(0.05);
    for (let guard = 0; guard < 16; guard++) {
      // A switch, once its song has loaded and its moment is near.
      const p = this.pending;
      if (p && this.isReady(p.song)) {
        if (p.section === null) p.section = this.songs.get(p.song).info.order[0];
        const at = this.moment(p.when);
        if (at <= horizon) {
          this.pending = null;
          this.flow = p.flow;
          const order = this.songs.get(p.song).info.order;
          this.begin(p.song, p.section, at, p.fade, p.when === "now", p.flow === "song" ? Math.max(0, order.indexOf(p.section)) : null);
          continue;
        }
      }
      // The section reaches its end: what comes next (the old one rings on as a tail).
      const c = this.current;
      if (c && !c.ended && c.start + c.section.body <= horizon && !(p && this.isReady(p.song))) {
        c.ended = true;
        let next = this.queue.shift();
        let index = null;
        if (!next && !this.songs.has(c.song)) continue; // unloaded: it rings out and nothing follows
        if (!next && this.flow === "song") {
          const order = this.songs.get(c.song).info.order;
          index = ((c.orderIndex ?? -1) + 1) % Math.max(1, order.length);
          next = [c.song, order[index]];
        }
        if (!next) next = [c.song, c.section.name];
        const instance = this.instance(next[0], next[1], c.start + c.section.body, 0, index);
        instance.previous = c;
        this.current = instance;
        continue;
      }
      break;
    }
    // Stingers waiting for their moment.
    this.stingers = this.stingers.filter(([song, section, when]) => {
      if (!this.isReady(song)) return true;
      const at = this.moment(when);
      if (at > horizon) return true;
      this.instance(song, section, at, 0, null, true);
      return false;
    });
    // Let go of what has finished.
    for (const instance of this.live) if (instance.finished <= ctx.currentTime) this.live.delete(instance);
  }

  /** When a change at `when` happens: the next beat or bar line of the section playing, its end, or now. */
  moment(when) {
    const earliest = this.context.currentTime + LATENCY;
    let c = this.current;
    if (!c || when === "now") return earliest;
    const end = c.start + c.section.body;
    if (when === "end") return Math.max(end, earliest);
    const step = when === "beat" ? c.section.beat : c.section.bar;
    const from = Math.max(earliest, c.start);
    const at = c.start + Math.ceil((from - c.start) / step - 1e-9) * step;
    return Math.min(at, end);
  }

  /** Start a section at `at`, fading out the one playing (as GameMusic's switch does). */
  begin(song, section, at, fade, crossfade, orderIndex) {
    let old = this.current;
    // A repeat scheduled to start right at the switch never plays: the switch replaces it.
    if (old && old.start >= at - 1e-6 && old.previous) {
      silence(old, this.context.currentTime);
      this.live.delete(old);
      old = old.previous;
      old.ended = false;
    }
    if (old && !old.ended) {
      for (const gain of old.gains) {
        hold(gain.gain, at);
        gain.gain.linearRampToValueAtTime(0, at + fade);
      }
      for (const source of old.sources) source.stop(at + fade + 0.01);
      old.finished = Math.min(old.finished, at + fade + 0.01);
    }
    if (old) old.ended = true;
    const instance = this.instance(song, section, at, crossfade ? fade : 0, orderIndex);
    instance.previous = old && old.start <= at ? old : null;
    this.current = instance;
  }

  /** Schedule one copy of a section at `at`: every layer's stem through its layer gain (a stinger plays every layer). */
  instance(songName, sectionName, at, fadeIn, orderIndex, stinger = false) {
    const ctx = this.context;
    const song = this.songs.get(songName);
    const section = song.sections.get(sectionName);
    const level = song.gain * section.level;
    const gains = [];
    const sources = [];
    let length = 0;
    for (const stem of section.stems) {
      const source = ctx.createBufferSource();
      source.buffer = stem.buffer;
      const gain = ctx.createGain();
      gain.gain.value = fadeIn > 0 ? 0 : level;
      gain.gain.setValueAtTime(fadeIn > 0 ? 0 : level, at);
      if (fadeIn > 0) gain.gain.linearRampToValueAtTime(level, at + fadeIn);
      source.connect(gain).connect(stinger ? this.mix : this.layers[stem.layer]);
      source.onended = () => {
        source.disconnect();
        gain.disconnect();
      };
      source.start(at);
      gains.push(gain);
      sources.push(source);
      length = Math.max(length, stem.buffer.duration);
    }
    const instance = { song: songName, section, start: at, level, gains, sources, ended: stinger, orderIndex, previous: null, finished: at + length };
    this.live.add(instance);
    return instance;
  }

  // ---- helpers ----

  /** Undo a stop that is still fading: new music plays at full level. */
  wake() {
    if (!this.stopping) return;
    this.stopping = 0;
    const now = this.context.currentTime;
    holdNow(this.masterNode.gain, now);
    this.masterNode.gain.linearRampToValueAtTime(1, now + 0.02);
  }

  resolve(target) {
    const slash = String(target).indexOf("/");
    let song;
    let section;
    if (slash >= 0) {
      song = target.slice(0, slash);
      section = target.slice(slash + 1);
    } else {
      section = String(target);
      song = this.current?.song ?? this.pending?.song ?? (this.songs.size === 1 ? [...this.songs.keys()][0] : null);
      if (!song) throw new Error(`Which song is '${target}' in? Write it as song/${target}`);
    }
    const info = this.songs.get(song)?.info;
    if (!info) throw new Error(`No song called '${song}' is loaded`);
    if (!info.sections.some((s) => s.name === section)) {
      throw new Error(`Song '${song}' has no section '${section}'. Sections: ${info.sections.map((s) => s.name).join(", ")}`);
    }
    return [song, section];
  }

  /** A song.json manifest as a song; `buffer(stem)` gives each stem's audio, in order. */
  parse(name, manifest, buffer) {
    const rate = manifest?.sample_rate;
    if (!(rate >= 1 && rate <= 1_000_000)) throw new Error("song.json needs a sample_rate from 1 to 1000000");
    const gain = manifest.gain ?? 1;
    if (!(gain >= 0)) throw new Error("song.json has a gain that is not a number of 0 or more");
    if (!Array.isArray(manifest.sections) || !manifest.sections.length) throw new Error("song.json has no sections");
    const sections = new Map();
    for (const s of manifest.sections) {
      if (typeof s.name !== "string") throw new Error("a section in song.json has no name");
      for (const key of ["body", "bar", "beat"]) {
        if (!(s[key] > 0)) throw new Error(`section '${s.name}' in song.json needs a positive "${key}" length`);
      }
      // As GameMusic: a shorter section would have the scheduler start copies without end.
      if (!(s.body / rate >= 0.01 && s.bar / rate >= 0.001 && s.beat / rate >= 0.001)) {
        throw new Error(`section '${s.name}' in song.json is too short (body at least 10 ms, bar and beat at least 1 ms)`);
      }
      const level = s.level ?? 1;
      if (!(level >= 0)) throw new Error(`section '${s.name}' in song.json needs a level of 0 or more`);
      const stems = (s.stems || []).map((stem) => ({ layer: Math.min(9, Math.max(0, stem.layer | 0)), file: stem.file }));
      for (const stem of stems) stem.buffer = buffer(stem);
      sections.set(s.name, { name: s.name, body: s.body / rate, bar: s.bar / rate, beat: s.beat / rate, level, bpm: s.bpm ?? 120, bars: s.bars ?? 1, stems });
    }
    const params = (manifest.params || []).map((p) => {
      const value = p.default ?? 0;
      if (typeof p.name !== "string" || !p.name || !(value >= 0 && value <= 1)) throw new Error("song.json has a parameter without a name, or with a default outside 0 to 1");
      return { name: p.name, default: value };
    });
    const controls = (manifest.controls || []).map((c) => {
      const ranges = { volume: [0, 2], lowpass: [20, 20000], highpass: [20, 20000] };
      const known = (c.target === "mix" && c.setting in ranges) || (c.target === "layer" && c.setting === "volume" && c.layer >= 0 && c.layer <= 9);
      if (!known || !Number.isFinite(c.from) || !Number.isFinite(c.to)) throw new Error(`song.json has a control salt does not know: ${JSON.stringify(c)}`);
      if (!params.some((p) => p.name === c.param)) throw new Error(`song.json has a control following parameter '${c.param}', which it does not declare`);
      const [low, high] = ranges[c.setting];
      const clamp = (v) => Math.min(high, Math.max(low, v));
      return { param: c.param, target: c.target, layer: c.layer | 0, setting: c.setting, from: clamp(c.from), to: clamp(c.to) };
    });
    let order = (manifest.order || []).filter((n) => sections.has(n));
    if (!order.length) order = [...sections.keys()];
    const info = {
      name,
      sections: [...sections.values()].map((s) => ({ name: s.name, layers: [...new Set(s.stems.map((t) => t.layer))].sort((a, b) => a - b), bpm: s.bpm, bars: s.bars, seconds: s.body })),
      order,
      warnings: [],
      params: params.map((p) => ({ ...p })),
    };
    return { name, gain, sections, info, params, controls };
  }

  startLoading(name) {
    const generation = ++this.generation;
    this.loading.set(name, generation);
    return generation;
  }

  /** A load that failed: an older version (if any) stays playable; with none, what waits for it is dropped. */
  failLoading(name, generation) {
    if (this.loading.get(name) !== generation) return;
    this.loading.delete(name);
    if (!this.songs.has(name)) this.forget(name);
  }

  /** Drop every switch, queued section and stinger of song `name`. */
  forget(name) {
    if (this.pending?.song === name) this.pending = null;
    this.queue = this.queue.filter(([song]) => song !== name);
    this.stingers = this.stingers.filter(([song]) => song !== name);
  }

  finishLoading(name, generation, song) {
    // A newer version of this song may have been loaded meanwhile.
    if (this.loading.get(name) === generation) {
      this.loading.delete(name);
      this.songs.set(name, song);
    }
    return song.info;
  }

  request(message) {
    if (!this.worker) {
      this.worker = new Worker(this.workerUrl);
      this.waiting = new Map();
      this.worker.onmessage = (e) => {
        const done = this.waiting.get(e.data.id);
        this.waiting.delete(e.data.id);
        if (e.data.crashed) {
          this.worker.terminate();
          this.worker = null;
        }
        done?.(e.data);
      };
    }
    const id = ++this.generation;
    return new Promise((resolve) => {
      this.waiting.set(id, resolve);
      this.worker.postMessage({ ...message, id });
    });
  }
}

/** Where `u` (0-1) of the way from `from` to `to` lands, as salt has it: frequencies evenly in pitch, volume evenly in loudness (easing in and out of silence). */
function between(setting, from, to, u) {
  u = Math.min(1, Math.max(0, u));
  if (setting === "lowpass" || setting === "highpass") {
    const [a, b] = [Math.max(1, from), Math.max(1, to)];
    return a * Math.pow(b / a, u);
  }
  if (from > 0 && to > 0) return from * Math.pow(to / from, u);
  if (from <= 0) return to * u * u;
  return from * (1 - u) * (1 - u);
}

/** The mix `controls` make with each parameter at `value(name)`: volumes multiply; of two filters, the one that cuts more wins. */
function mixOf(controls, value) {
  const mix = { volume: 1, lowpass: null, highpass: null, layers: new Array(10).fill(1) };
  for (const c of controls) {
    const v = between(c.setting, c.from, c.to, value(c.param));
    if (c.target === "layer") mix.layers[Math.min(9, c.layer)] *= v;
    else if (c.setting === "volume") mix.volume *= v;
    else if (c.setting === "lowpass") mix.lowpass = mix.lowpass === null ? v : Math.min(mix.lowpass, v);
    else if (c.setting === "highpass") mix.highpass = mix.highpass === null ? v : Math.max(mix.highpass, v);
  }
  return mix;
}

function checkWhen(when) {
  if (!WHENS.includes(when)) throw new Error(`when is now, beat, bar or end, not '${when}'`);
  return when;
}

/** Hold an automated value where it is at `time`, so a new ramp starts from there. */
function hold(param, time) {
  if (param.cancelAndHoldAtTime) param.cancelAndHoldAtTime(time);
  else {
    const value = param.value;
    param.cancelScheduledValues(time);
    param.setValueAtTime(value, time);
  }
}

/**
 * Hold a value where it is now. With nothing scheduled, cancelAndHoldAtTime leaves no event to
 * start a ramp from, and the ramp would run from the context's start: so set the value too.
 */
function holdNow(param, now) {
  hold(param, now);
  param.setValueAtTime(param.value, now);
}

function silence(instance, now) {
  for (const source of instance.sources) {
    try {
      source.stop(now);
    } catch (e) {
      // never started
    }
  }
}

/** salt renders at 8000 to 192000 Hz. */
function clampRate(rate) {
  return Math.min(192000, Math.max(8000, Math.round(rate)));
}

/**
 * GameMusic's soft clip: unchanged below 0.9, then a gentle knee towards 1. The shaper reads
 * -1..1, so the input is halved before it and this curve covers -2..2.
 */
function softClipCurve() {
  const n = 4097;
  const curve = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    const x = ((i / (n - 1)) * 2 - 1) * 2;
    const a = Math.abs(x);
    curve[i] = a <= 0.9 ? x : Math.sign(x) * (0.9 + 0.1 * Math.tanh((a - 0.9) / 0.1));
  }
  return curve;
}
