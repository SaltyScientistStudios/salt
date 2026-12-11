// salt's game music player for the web: the same player as salt::game::GameMusic (Rust) and
// SaltMusic (Unity, Godot), on the Web Audio API. A song's sections are the game's states;
// parts with `layer N` come in as the intensity rises; switches land on the next beat, bar
// or section end; stingers play on top; a song's rules (`choose`, `on hit: ...`) decide what
// to play from what the game reports.
//
//   import { SaltMusic } from "./salt-music.js";
//   const music = new SaltMusic();                         // or { context, destination }
//   await music.loadRendered("village", "music/village/"); // a folder from `salt-lang export`
//   music.play("village");
//   music.setIntensity(1, 2);                              // layer 1 fades in over 2 seconds
//   music.goTo("fight", "bar");                            // at the next bar line
//   music.stinger("victory");                              // on the next beat, on top
//   music.setParam("underwater", 1, 0.5);                  // a `param` the song declares
//   music.trigger("hit");                                  // an `event` the song's rules answer
//   for (const cue of music.takeCues()) { ... }            // what the song tells the game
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
const CEILING_DB = 20 * Math.log10(0.89); // where the master bus holds the peaks: -1 dBFS
const PARAM_POINTS_PER_SECOND = 60; // a parameter's move, as a curve of this many points a second
const MAX_INPUTS = 1024; // game calls waiting for their time
const MAX_STINGERS = 8; // stingers waiting for their moment
const MAX_CUES = 64; // cues waiting for the game to take them
const MAX_TRACE = 256; // what the rules did, kept for takeTrace
const MAX_QUEUE = 16; // sections a rule may queue

export class SaltMusic {
  /**
   * @param {object} [options]
   * @param {AudioContext} [options.context] the game's audio context (one is made if absent)
   * @param {AudioNode} [options.destination] where the music goes (the context's output by default)
   * @param {string|URL} [options.workerUrl] salt-worker.js, for loadSong (next to this file by default)
   * @param {number} [options.lookahead] seconds of music decided ahead (0.25, or 1.5 in a hidden tab)
   */
  constructor({ context, destination, workerUrl, lookahead } = {}) {
    const ctx = (this.context = context || new (globalThis.AudioContext || globalThis.webkitAudioContext)());
    this.workerUrl = workerUrl || new URL("./salt-worker.js", import.meta.url);
    this.lookahead = Number.isFinite(lookahead) && lookahead >= 0 ? lookahead : null;
    this.songs = new Map();
    this.loading = new Map();
    this.generation = 0;

    // Layers 0-9 -> each layer's parameter gain -> mix -> the song's master bus (`master ...`)
    // -> the parameters' low-pass, high-pass and volume -> volume -> master (stop fades) -> soft
    // clip -> out.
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
    this.masterIn = ctx.createGain();
    this.masterOut = ctx.createGain();
    this.masterIn.connect(this.masterOut);
    this.masterNodes = [];
    this.masterBuilt = null; // the master bus the chain is built for
    this.mix.connect(this.masterIn);
    this.masterOut.connect(this.lowpass).connect(this.highpass).connect(this.paramVolume).connect(this.volumeNode).connect(this.masterNode).connect(halve).connect(this.clip).connect(destination || ctx.destination);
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
    this.layerTargets = this.layers.map((_, layer) => (layer === 0 ? 1 : 0));
    this.params = new Map(); // name -> { from, to, start, end, before } (seconds of the audio clock)
    this.mixSong = null; // the song whose parameters the mix follows

    this.intensity = 0;
    this.current = null; // the section instance the music is in (or will be, once scheduled)
    this.live = new Set(); // every instance still sounding, tails and stingers included
    this.pending = null; // { song, section, when, fade, flow, rule, from }
    this.queue = []; // [song, section] to play next
    this.flow = "song"; // "song": follow the play order; "loop": repeat the section
    this.stingers = []; // [song, section, when, from]
    this.stopping = 0; // a stop fading out (its number, or 0)
    this.stopEnd = 0;

    // Game calls wait here for their time while rules are involved, so the rules see them in
    // order with the music's own moments: { at, input }.
    this.inputs = [];
    this.lastStamp = 0;
    this.inputLatency = null;
    this.decided = 0; // the music is decided up to here, on the audio clock
    // The rules.
    this.rulesOn = true;
    this.rulesStopped = false; // after a stop, until the next play or goTo
    this.rulesError = null;
    this.active = null; // { song, engine }: the rules running
    this.engines = new Map(); // songs' engines while another song plays
    this.counters = new Map(); // counters by name, as the songs left them
    this.seed = null;
    this.cues = [];
    this.trace = [];
    this.droppedInputs = 0;
    this.droppedCues = 0;
    this.barsPassed = 0; // the grid `at most once per` counts on
    this.beatsPassed = 0;
    this.countedAt = null;
    this.switchedAt = null;
    this.pendingStop = null; // { when, seconds, from }: a rule's stop waiting for its moment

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


  /** A loaded song's sections ({ name, layers, bpm, bars, seconds }), `play` order, warnings, parameters, and its rules' events, counters and cues. */
  songInfo(name) {
    return this.songs.get(name)?.info;
  }

  /** Forget a song (it fades out if it is playing). */
  unloadSong(name) {
    if (this.current?.song === name) this.stop(0.3);
    this.forget(name);
    this.songs.delete(name);
    this.loading.delete(name);
    this.inputs = this.inputs.filter(({ input }) => input.song !== name);
    this.engines.delete(name);
    if (this.active?.song === name) this.active = null;
  }

  // ---- playing ----

  /** Play a song from its first section, following its `play` order (starting over at the end). */
  play(name) {
    if (!this.songs.has(name) && !this.loading.has(name)) throw new Error(`No song called '${name}' is loaded`);
    this.send({ type: "play", song: name }, name);
  }

  /**
   * Switch to `section` (of the playing song, or "song/section") at `when` ("now", "beat",
   * "bar" or "end": the end of the playing section) and repeat it until told otherwise.
   * `fade` (seconds): the crossfade for "now", or how fast the old section fades.
   */
  goTo(section, when = "bar", fade = 0) {
    const [song, name] = this.resolve(section);
    const seconds = fade > 0 ? fade : when === "now" ? NOW_FADE : SWITCH_FADE;
    this.send({ type: "go", song, section: name, when: checkWhen(when), fade: seconds }, song);
  }

  /** After the playing (or pending) section ends, play `section`. Queued sections play in turn; the last one repeats. */
  then(section) {
    const [song, name] = this.resolve(section);
    this.send({ type: "then", song, section: name }, song);
  }

  /** Play `section` once on top of the music, starting at `when` (default the next beat). */
  stinger(section, when = "beat") {
    const [song, name] = this.resolve(section);
    this.send({ type: "stinger", song, section: name, when: checkWhen(when) }, song);
  }

  /** The intensity, 0 to 9 (fractions blend a layer in part way): parts in `layer N` play from N up. The change takes `seconds`. */
  setIntensity(intensity, seconds = 1) {
    if (!Number.isFinite(intensity)) return;
    this.send({ type: "intensity", value: intensity, seconds });
  }

  /**
   * Move a parameter the song declares (`param danger`) to `value` (0-1) over `seconds`: what
   * follows it (`ramp layer 2 volume 0 to 1 with danger`, `ramp mix lowpass 20000 to 600 with
   * underwater`) follows, and so do the rules that read it. Songs that declare the same
   * parameter share it.
   */
  setParam(name, value, seconds = 0.5) {
    const songs = [...this.songs.values()];
    if (!songs.some((song) => song.params.some((p) => p.name === name))) {
      const known = [...new Set(songs.flatMap((song) => song.params.map((p) => p.name)))].sort();
      throw new Error(known.length ? `No loaded song declares parameter '${name}'; they declare: ${known.join(", ")}` : `No loaded song declares parameter '${name}' (a song declares one with: param ${name})`);
    }
    if (!Number.isFinite(value)) return;
    this.send({ type: "param", name, value, seconds });
  }

  /** A parameter's value at `time` on the audio clock (its default until the game sets it). */
  paramValue(name, time = this.context.currentTime) {
    let p = this.params.get(name);
    while (p && time < p.start && p.before) p = p.before;
    if (p) return time >= p.end ? p.to : p.from + (p.to - p.from) * Math.max(0, (time - p.start) / (p.end - p.start));
    const song = this.songs.get(this.mixSong) ?? [...this.songs.values()].find((s) => s.params.some((q) => q.name === name));
    return song?.params.find((q) => q.name === name)?.default ?? 0;
  }

  /**
   * Run a song's master bus (`master eq high 8000 2 compress 0.3 limit 3`; null: none): its EQ,
   * filters and glue compressor, its level, and a limiter at -1 dBFS. Web Audio's own filters and
   * compressors make it, so it sounds close to salt's other players, not the same to the sample.
   */
  applyMaster(master) {
    if (master === this.masterBuilt) return;
    const ctx = this.context;
    this.masterIn.disconnect();
    for (const node of this.masterNodes) node.disconnect();
    this.masterNodes = [];
    let last = this.masterIn;
    const add = (node) => {
      last.connect(node);
      this.masterNodes.push(node);
      last = node;
    };
    // A compressor node adds its own make-up gain; salt's level already counts it in.
    let makeup = 1;
    const compressor = (thresholdDb, ratio, attack, release) => {
      const node = ctx.createDynamicsCompressor();
      node.threshold.value = thresholdDb;
      node.knee.value = 0;
      node.ratio.value = ratio;
      node.attack.value = attack;
      node.release.value = release;
      // The Web Audio spec's make-up: (1 / the curve's gain at 0 dBFS) ^ 0.6.
      makeup *= Math.pow(10, (-0.6 * Math.min(0, thresholdDb) * (1 - 1 / ratio)) / 20);
      return node;
    };
    if (master) {
      for (const step of master.steps) {
        if (step.compress != null) {
          const a = step.compress;
          add(compressor(CEILING_DB - (2 + 14 * a), 1.5 + 2.5 * a, 0.01, 0.15));
          continue;
        }
        const filter = ctx.createBiquadFilter();
        if (step.eq != null) {
          filter.type = { bell: "peaking", low: "lowshelf", high: "highshelf" }[step.eq];
          filter.frequency.value = step.hz;
          filter.gain.value = step.db;
          filter.Q.value = 1;
        } else {
          filter.type = step.lowpass != null ? "lowpass" : "highpass";
          filter.frequency.value = step.lowpass ?? step.highpass;
          filter.Q.value = BUTTERWORTH_Q_DB;
        }
        add(filter);
      }
      const level = ctx.createGain();
      level.gain.value = master.post / makeup;
      add(level);
      if (master.limiter) {
        // Its own make-up comes off after it, so its peaks stay at -1 dBFS.
        makeup = 1;
        add(compressor(CEILING_DB, 20, 0.001, 0.08));
        const after = ctx.createGain();
        after.gain.value = 1 / makeup;
        add(after);
      }
    }
    last.connect(this.masterOut);
    this.masterBuilt = master;
  }

  /** Move the mix to what the playing song's parameters make, over the next `seconds`. */
  applyMix(seconds) {
    const ctx = this.context;
    this.mixSong = this.current?.song ?? this.pending?.song ?? null;
    const song = this.songs.get(this.mixSong);
    if (song) this.applyMaster(song.master);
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
    this.send({ type: "stop", seconds });
  }

  // ---- rules ----

  /** Report an event the song declares (`event hit`): its `on hit` rules run. Throws when no loaded song declares it. */
  trigger(event) {
    const known = [...new Set([...this.songs.values()].flatMap((s) => s.rules?.events ?? []))].sort();
    if (!known.includes(event)) {
      throw new Error(known.length ? `No loaded song declares event '${event}'; they declare: ${known.join(", ")}` : `No loaded song declares event '${event}' (a song declares one with: event ${event})`);
    }
    this.send({ type: "event", name: event }, null, true);
  }

  /** Turn the rules on or off (they are on). Off, the music does only what the game asks; back on, `choose` applies again. */
  setRules(on) {
    this.send({ type: "rules", on: !!on }, null, true);
  }

  /** Start the rules over: counters back to where they start; timers, picks and waiting cues cleared. */
  resetRules() {
    this.cues = [];
    this.send({ type: "reset" }, null, true);
  }

  /** Set a counter the song declares (`counter phase 1`), to restore a checkpoint, say. */
  setCounter(name, value) {
    if (![...this.songs.values()].some((s) => s.rules?.counters.some((c) => c.name === name))) throw new Error(`No loaded song declares counter '${name}'`);
    if (!Number.isInteger(value) || Math.abs(value) > RULE_LIMITS.counter) throw new Error(`A counter holds whole numbers from -${RULE_LIMITS.counter} to ${RULE_LIMITS.counter}`);
    this.send({ type: "counter", name, value }, null, true);
  }

  /** A counter's value (undefined if no loaded song declares it). */
  counter(name) {
    const i = this.active?.engine.counterIndex(name);
    if (i != null) return this.active.engine.counters[i];
    if (this.counters.has(name)) return this.counters.get(name);
    for (const song of this.songs.values()) {
      const c = song.rules?.counters.find((x) => x.name === name);
      if (c) return c.start;
    }
    return undefined;
  }

  /** The seed of the rules' random choices (`pick`, `chance`), for every song: the same calls at the same times make the same music. */
  setSeed(seed) {
    this.send({ type: "seed", seed: Number(seed) >>> 0 }, null, true);
  }

  /**
   * Seconds from a call to when it takes effect while rules are involved (by default the
   * lookahead: 0.25, or 1.5 in a hidden tab). It is never less than the music already decided.
   */
  setInputLatency(seconds) {
    this.inputLatency = Number.isFinite(seconds) && seconds >= 0 ? seconds : null;
  }

  /** The cues the song sent since the last call, oldest first: { name, song, section, bar, beat, at } (`at` on context.currentTime). */
  takeCues() {
    const cues = this.cues;
    this.cues = [];
    return cues;
  }

  /** The last things the rules did (up to 256), oldest first: { at, song, section, bar, line, cause, what, outcome }. */
  takeTrace() {
    const trace = this.trace;
    this.trace = [];
    return trace;
  }

  /** What is playing: { song, section, bar, beat, intensity, playing, params, counters, rules, rulesError, droppedInputs, droppedCues }. */
  status() {
    const now = this.context.currentTime;
    const rules = { counters: this.countersOf(), rules: !!this.active && this.rulesOn && !this.rulesStopped, rulesError: this.rulesError, droppedInputs: this.droppedInputs, droppedCues: this.droppedCues };
    let instance = this.current;
    while (instance && instance.start > now) instance = instance.previous;
    if (instance && !this.stopping) {
      const s = instance.section;
      const pos = Math.max(0, now - instance.start);
      return { song: instance.song, section: s.name, bar: Math.floor(pos / s.bar) + 1, beat: Math.floor((pos % s.bar) / s.beat) + 1, intensity: this.intensity, playing: true, params: this.paramsOf(instance.song), ...rules };
    }
    const waiting = this.pending ?? [...this.inputs].reverse().map(({ input }) => input).find((i) => i.type === "play" || i.type === "go");
    if (waiting) {
      const section = waiting.section ?? this.songs.get(waiting.song)?.info.order[0] ?? null;
      return { song: waiting.song, section, bar: 1, beat: 1, intensity: this.intensity, playing: true, params: this.paramsOf(waiting.song), ...rules };
    }
    return { song: null, section: null, bar: 0, beat: 0, intensity: this.intensity, playing: false, params: {}, ...rules };
  }

  /** A song's parameters and where each is now. */
  paramsOf(name) {
    const song = this.songs.get(name);
    return Object.fromEntries((song?.params ?? []).map((p) => [p.name, this.paramValue(p.name)]));
  }

  /** The counters of the rules running. */
  countersOf() {
    const engine = this.active?.engine;
    return engine ? Object.fromEntries(engine.set.counters.map((c, i) => [c.name, engine.counters[i]])) : {};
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

  // ---- game calls: straight away, or (while rules are involved) in order at their time ----

  lookaheadNow() {
    return this.lookahead ?? (globalThis.document?.hidden ? LOOKAHEAD_HIDDEN : LOOKAHEAD);
  }

  /**
   * A game call. While a song with rules plays (or is asked for), calls wait until their
   * time, after the music already decided, so the rules take them in order with the bar
   * lines and beats; otherwise they apply now, as soon as the audio clock allows.
   */
  send(input, song = null, rulesCall = false) {
    const involved = (s) => s != null && !!this.songs.get(s)?.rules;
    const queue = this.inputs.length > 0 || rulesCall || (this.rulesOn && (involved(this.current?.song) || involved(this.pending?.song) || involved(song)));
    if (!queue) {
      this.apply(input, null);
      return;
    }
    if (this.inputs.length >= MAX_INPUTS) {
      this.droppedInputs++;
      return;
    }
    const at = Math.max(this.context.currentTime + (this.inputLatency ?? this.lookaheadNow()), this.decided, this.lastStamp);
    this.lastStamp = at;
    this.inputs.push({ at, input });
  }

  /** Carry out a game call at `T` on the audio clock (null: now), then a step of the rules. */
  apply(input, T) {
    let cause = { kind: "input" };
    switch (input.type) {
      case "play": {
        const info = this.songs.get(input.song)?.info;
        this.resume(T);
        this.queue = [];
        this.pending = { song: input.song, section: info ? info.order[0] : null, when: this.current ? "bar" : "now", fade: SWITCH_FADE, flow: "song", rule: null, from: T };
        break;
      }
      case "go":
        this.resume(T);
        this.queue = [];
        this.pending = { song: input.song, section: input.section, when: input.when, fade: input.fade, flow: "loop", rule: null, from: T };
        break;
      case "then":
        this.queue.push([input.song, input.section]);
        this.flow = "loop";
        // A switch still to come would set the flow back when it starts.
        if (this.pending) this.pending.flow = "loop";
        break;
      case "stinger":
        this.addStinger(input.song, input.section, input.when, T);
        break;
      case "intensity":
        this.intensityAt(input.value, input.seconds, T);
        break;
      case "param":
        this.paramAt(input.name, input.value, input.seconds, T);
        break;
      case "stop":
        this.beginStop(T, input.seconds);
        break;
      case "event": {
        this.syncActive(T);
        const event = this.active?.engine.eventIndex(input.name);
        if (event == null) {
          this.droppedInputs++;
          return;
        }
        cause = { kind: "event", event };
        break;
      }
      case "rules":
        this.rulesOn = input.on;
        if (input.on) this.rulesError = null;
        break;
      case "reset":
        this.active = null;
        this.engines.clear();
        this.counters.clear();
        break;
      case "counter": {
        this.counters.set(input.name, input.value);
        const i = this.active?.engine.counterIndex(input.name);
        if (i != null) this.active.engine.counters[i] = input.value;
        break;
      }
      case "seed":
        this.seed = input.seed;
        this.engines.clear();
        if (this.active) this.active.engine.seed = input.seed;
        break;
    }
    if (T !== null) this.ruleStep(cause, T);
  }

  /** The game asked for music: a stop's fade is taken back, and the rules run again. */
  resume(T) {
    this.rulesStopped = false;
    this.pendingStop = null;
    this.wake(T);
  }

  intensityAt(intensity, seconds, T) {
    if (!Number.isFinite(intensity)) return;
    this.intensity = Math.min(9, Math.max(0, intensity));
    const now = this.context.currentTime;
    const at = T === null ? now : Math.max(T, now);
    const span = Number.isFinite(seconds) ? Math.max(0.005, seconds) : 0.005;
    this.layers.forEach((node, layer) => {
      const target = layer === 0 ? 1 : Math.min(1, Math.max(0, this.intensity - layer + 1));
      const from = this.layerTargets[layer];
      this.layerTargets[layer] = target;
      if (T === null) holdNow(node.gain, now);
      else hold(node.gain, at);
      // A full step (0 to 1) takes `seconds`; a smaller one less, as in GameMusic.
      node.gain.linearRampToValueAtTime(target, at + Math.max(0.005, span * Math.abs(target - from)));
    });
  }

  paramAt(name, value, seconds, T) {
    const now = this.context.currentTime;
    const at = T === null ? now : Math.max(T, now);
    const span = Number.isFinite(seconds) ? Math.max(0.02, seconds) : 0.02;
    const before = this.params.get(name);
    if (before) before.before = null; // one glide back is enough
    this.params.set(name, { from: this.paramValue(name, at), to: Math.min(1, Math.max(0, value)), start: at, end: at + span, before });
    this.applyMix(at + span - now);
  }

  /** Fade everything out over `seconds` from `T` (null: now) and stop; the rules wait for the next play or goTo. */
  beginStop(T, seconds) {
    const span = Number.isFinite(seconds) ? Math.max(0.005, seconds) : 0.005;
    const now = this.context.currentTime;
    const at = T === null ? now : Math.max(T, now);
    this.pending = null;
    this.pendingStop = null;
    this.queue = [];
    this.stingers = [];
    this.rulesStopped = true;
    this.stopping = ++this.generation;
    this.stopEnd = at + span;
    if (T === null) holdNow(this.masterNode.gain, now);
    else hold(this.masterNode.gain, at);
    this.masterNode.gain.linearRampToValueAtTime(0, at + span);
  }

  /** A stop has faded out: let go of what sounds. */
  finishStop() {
    const now = this.context.currentTime;
    for (const instance of this.live) silence(instance, now);
    this.live.clear();
    this.current = null;
    this.stopping = 0;
    holdNow(this.masterNode.gain, now);
    this.masterNode.gain.setValueAtTime(1, now + 0.01);
  }

  /** A stinger to play at its moment: at most 8 wait, and the same one twice for one moment counts once. */
  addStinger(song, section, when, T) {
    if (this.stingers.some(([a, b, w]) => a === song && b === section && w === when)) return "nothing to do: the same stinger is waiting for that moment";
    if (this.stingers.length >= MAX_STINGERS) {
      this.droppedInputs++;
      return "dropped: 8 stingers are waiting";
    }
    this.stingers.push([song, section, when, T]);
    return "done";
  }

  // ---- the scheduler: runs every 25 ms and decides the music up to the lookahead ----

  /**
   * Everything that happens up to the horizon, in time order: game calls at their time, bar
   * lines and beats, switches, stingers and section ends, and the rules' moments. At each
   * moment the order is GameMusic's: the bar line or beat is counted, the calls stamped there
   * are carried out, the rules see the moment, then a stop, the switch waiting, stingers, and
   * the section's end.
   */
  schedule() {
    const ctx = this.context;
    if (ctx.state !== "running") return;
    const now = ctx.currentTime;
    const horizon = now + this.lookaheadNow();
    // Another song took over: the mix follows its parameters.
    if ((this.current?.song ?? this.pending?.song ?? null) !== this.mixSong) this.applyMix(0.05);
    for (let guard = 0; guard < 4096; guard++) {
      const t = this.nextMoment();
      if (!(t < horizon)) break;
      this.moment(t);
    }
    this.decided = Math.max(this.decided, horizon);
    if (this.stopping && now >= this.stopEnd + 0.03) this.finishStop();
    // Let go of what has finished.
    for (const instance of this.live) if (instance.finished <= now) this.live.delete(instance);
  }

  /** When the next thing happens. */
  nextMoment() {
    let t = this.inputs.length ? this.inputs[0].at : Infinity;
    const c = this.current;
    if (c && !c.ended) t = Math.min(t, c.start + nextGrid(c) / c.section.rate);
    t = Math.min(t, this.switchAt());
    for (const [song, , when, from] of this.stingers) if (this.isReady(song)) t = Math.min(t, this.pointAt(when, from));
    if (this.pendingStop) t = Math.min(t, this.pointAt(this.pendingStop.when, this.pendingStop.from));
    if (this.active) t = Math.min(t, this.active.engine.deadline);
    return t;
  }

  moment(T) {
    // The bar line or beat here, counted before the calls stamped here (so `at most once
    // per beat` puts them in the beat that starts).
    let grid = null;
    const c = this.current;
    if (c && !c.ended) {
      const s = c.section;
      const pos = nextGrid(c);
      if (c.start + pos / s.rate <= T + EPS) {
        c.gridPos = pos;
        // The section's end is a bar line too (the next one starts there).
        const onBar = pos % s.barN === 0 || pos >= s.bodyN;
        this.barsPassed += onBar ? 1 : 0;
        this.beatsPassed += 1;
        if (onBar) this.countedAt = T;
        // At the end, the next section's start is the moment the rules see.
        if (pos < s.bodyN) grid = { kind: "grid", bar: onBar ? Math.floor(pos / s.barN) + 1 : null, beat: true };
      }
    }
    // Game calls whose time has come, in order.
    while (this.inputs.length && this.inputs[0].at <= T + EPS) this.apply(this.inputs.shift().input, T);
    // The moment, for the rules: the bar line or beat (unless a switch lands here: then the
    // next section's start is the moment), or a `held` or `within` time running out.
    if (this.active) {
      if (grid && !this.switchLands(T)) this.ruleStep(grid, T);
      else if (this.active?.engine.deadline <= T + EPS) this.ruleStep({ kind: "timer" }, T);
    }
    // A stop waiting for its moment.
    if (this.pendingStop && this.pointAt(this.pendingStop.when, this.pendingStop.from) <= T + EPS) this.beginStop(T, this.pendingStop.seconds);
    // The switch waiting, if this is its moment.
    if (this.switchLands(T)) {
      const p = this.pending;
      this.pending = null;
      const song = this.songs.get(p.song);
      if (p.section === null) p.section = song.info.order[0];
      if (song.sections.has(p.section)) {
        this.flow = p.flow;
        const prev = this.current ? [this.current.song, this.current.section.index] : null;
        this.begin(p.song, p.section, T, p.fade, p.when === "now", p.flow === "song" ? Math.max(0, song.info.order.indexOf(p.section)) : null);
        this.started(prev, T);
      }
    }
    // Stingers waiting for this moment.
    this.stingers = this.stingers.filter(([song, section, when, from]) => {
      if (!this.isReady(song) || this.pointAt(when, from) > T + EPS) return true;
      if (this.songs.get(song).sections.has(section)) this.instance(song, section, T, 0, null, true);
      return false;
    });
    // The section reaches its end: what comes next (the old one rings on as a tail).
    const e = this.current;
    if (e && !e.ended && e.start + e.section.body <= T + EPS) {
      e.ended = true;
      // A queued section that is not there (its song unloaded) is dropped, not waited for.
      while (this.queue.length && !this.songs.get(this.queue[0][0])?.sections.has(this.queue[0][1])) this.queue.shift();
      let next = this.queue.shift();
      let index = null;
      if (!next && !this.songs.has(e.song)) return; // unloaded: it rings out and nothing follows
      if (!next && this.flow === "song") {
        const order = this.songs.get(e.song).info.order;
        index = ((e.orderIndex ?? -1) + 1) % Math.max(1, order.length);
        next = [e.song, order[index]];
      }
      if (!next || !this.songs.get(next[0]).sections.has(next[1])) next = [e.song, e.section.name];
      if (!this.songs.get(next[0]).sections.has(next[1])) return; // reloaded without it
      const instance = this.instance(next[0], next[1], T, 0, index);
      instance.previous = e;
      this.current = instance;
      this.started([e.song, e.section.index], T);
    }
  }

  /** When the switch waiting lands (Infinity: none, or its song is still loading). */
  switchAt() {
    const p = this.pending;
    if (!p || !this.isReady(p.song)) return Infinity;
    let at = this.pointAt(p.when, p.from);
    // One switch per moment: a second waits for the next one.
    if (this.switchedAt !== null && Math.abs(at - this.switchedAt) < EPS) at = this.pointAt(p.when, this.switchedAt + 1 / (this.current?.section.rate ?? this.context.sampleRate));
    return at;
  }

  switchLands(T) {
    return this.switchAt() <= T + EPS;
  }

  /**
   * When a change at `when` happens, from `from` on (null: as soon as the audio clock allows):
   * the next beat or bar line of the section playing (`from` itself if it is on one), its
   * end, or `from`.
   */
  pointAt(when, from) {
    const earliest = from ?? this.context.currentTime + LATENCY;
    const c = this.current;
    if (!c || when === "now") return earliest;
    const end = c.start + c.section.body;
    if (when === "end") return Math.max(end, earliest);
    const step = when === "beat" ? c.section.beat : c.section.bar;
    const since = Math.max(earliest, c.start) - c.start;
    const at = c.start + Math.ceil(since / step - 1e-6) * step;
    return Math.min(at, end);
  }

  /** A section started (after `prev`, [song, section index] of what sounded before): `on leave`, then `on enter`, `on bar 1`, `every`. */
  started(prev, T) {
    // A start on a bar line was counted with it; one between them is a bar line of its own.
    if (this.countedAt === null || Math.abs(this.countedAt - T) > EPS) {
      this.barsPassed += 1;
      this.beatsPassed += 1;
    }
    this.switchedAt = T;
    const c = this.current;
    if (!c || (!this.active && !this.songs.get(c.song)?.rules)) return;
    let before = null;
    if (prev && prev[0] !== c.song) {
      // Leaving another song: its rules see the section go.
      if (this.active?.song === prev[0]) this.ruleStep({ kind: "leave", section: prev[1] }, T);
    } else if (prev) before = prev[1];
    this.ruleStep({ kind: "start", prev: before, section: c.section.index, pass: before === c.section.index }, T);
  }

  // ---- the rules, in the player ----

  /** The song whose rules run: that of the section sounding, else of the switch waiting; none while rules are off or after a stop. */
  syncActive(T) {
    const want = !this.rulesOn || this.rulesStopped ? null : (this.current?.song ?? this.pending?.song ?? null);
    const set = want !== null ? (this.songs.get(want)?.rules ?? null) : null;
    const a = this.active;
    if ((a && set && a.song === want && a.engine.set === set) || (!a && !set)) return;
    if (a) {
      a.engine.set.counters.forEach((c, i) => this.counters.set(c.name, a.engine.counters[i]));
      this.engines.set(a.song, a.engine);
      this.active = null;
    }
    if (!set) return;
    const seed = this.seed ?? set.seed ?? fnv1a(want);
    let engine = this.engines.get(want);
    this.engines.delete(want);
    if (!engine || engine.set !== set) engine = new RuleEngine(set, seed);
    engine.seed = seed >>> 0;
    set.counters.forEach((c, i) => {
      if (this.counters.has(c.name)) engine.counters[i] = this.counters.get(c.name);
    });
    this.refresh(engine);
    engine.activate(this.ruleCtx(want, T));
    this.active = { song: want, engine };
  }

  /** The engine sees the parameters as the game asked for them, and the intensity. */
  refresh(engine) {
    engine.set.params.forEach((p, i) => (engine.params[i] = Math.fround(this.params.get(p.name)?.to ?? p.default)));
    engine.intensity = Math.fround(this.intensity);
  }

  ruleCtx(song, T) {
    const c = this.current;
    const s = c?.section;
    return { now: T, section: c && c.song === song ? s.index : null, bar: s ? s.bar : 2, beat: s ? s.beat : 0.5, bars: this.barsPassed, beats: this.beatsPassed };
  }

  /** A step of the playing song's rules, and what they ask of the music. */
  ruleStep(cause, T) {
    // Leaving a song is its rules' last step.
    if (cause.kind !== "leave") this.syncActive(T);
    const a = this.active;
    if (!a) return;
    this.refresh(a.engine);
    const effects = [];
    try {
      a.engine.step(cause, this.ruleCtx(a.song, T), effects);
    } catch (error) {
      // A fault in the rules turns them off; the music plays on.
      this.rulesOn = false;
      this.active = null;
      this.rulesError = `The rules of song '${a.song}' failed and were turned off`;
      return;
    }
    for (const effect of effects) {
      const outcome = this.carryOut(a, effect, T);
      const set = a.engine.set;
      const c = this.current;
      const here = c && c.song === a.song;
      this.trace.push({
        at: T,
        song: a.song,
        section: here ? c.section.name : null,
        bar: here ? place(c, T)[0] : 0,
        line: effect.kind === "fired" ? (set.rules[effect.rule]?.line ?? 0) : effect.line,
        cause: describeCause(set, cause),
        what: describeEffect(set, effect),
        outcome,
      });
      if (this.trace.length > MAX_TRACE) this.trace.shift();
    }
  }

  /** Do what a rule asks; says how it went. */
  carryOut(a, e, T) {
    const set = a.engine.set;
    const song = a.song;
    const name = (i) => set.sections[i];
    switch (e.kind) {
      case "go": {
        const outcome = this.ruleGo(song, name(e.target), e.at, e.fade, e.restart, e.line, T);
        const failed = outcome.startsWith("refused") || outcome.startsWith("dropped");
        if (e.choose && failed) this.active?.engine.forgetChosen();
        if (e.then !== null && !failed) this.ruleThen(song, name(e.then));
        return outcome;
      }
      case "then":
        return this.ruleThen(song, name(e.target));
      case "stinger":
        if (!this.songs.get(song)?.sections.has(name(e.target))) return "dropped: its section is not loaded";
        return this.addStinger(song, name(e.target), e.at, T);
      case "intensity":
        this.intensityAt(e.value, e.seconds, T);
        return "done";
      case "stop":
        if (e.at === "now") this.beginStop(T, e.seconds);
        else {
          this.pendingStop = { when: e.at, seconds: e.seconds, from: T };
          this.rulesStopped = true;
        }
        return "done";
      case "cue": {
        if (this.cues.length >= MAX_CUES) {
          this.droppedCues++;
          return "dropped: the game has not taken 64 cues";
        }
        const c = this.current;
        const here = c && c.song === song;
        const [bar, beat] = here ? place(c, T) : [1, 1];
        this.cues.push({ name: set.cues[e.cue], song, section: here ? c.section.name : null, bar, beat, at: T });
        return "done";
      }
      default:
        return "done";
    }
  }

  /** A rule's `go`: never a restart by accident, and never over the game's own switch to another song. */
  ruleGo(song, section, when, fade, restart, line, T) {
    if (!this.songs.get(song)?.sections.has(section)) return "dropped: its section is not loaded";
    const p = this.pending;
    if (p && p.rule === null && p.song !== song) return "refused: the game's switch to another song is waiting";
    const c = this.current;
    const sounding = c && c.song === song && c.section.name === section && !c.ended;
    if (!restart) {
      // Either way the section now repeats (a rule's go stops the song's play order).
      if (p && p.song === song && p.section === section) {
        p.flow = "loop";
        return "nothing to do: it is on its way already";
      }
      if (sounding) {
        if (!this.queue.length) this.flow = "loop";
        if (p) {
          this.pending = null;
          return "nothing to do: it is playing: the switch waiting is called off";
        }
        return "nothing to do: it is playing";
      }
    }
    const seconds = fade > 0 ? Math.min(fade, RULE_LIMITS.fade) : when === "now" ? NOW_FADE : SWITCH_FADE;
    const replaces = p?.rule ?? null;
    this.pending = { song, section, when, fade: seconds, flow: "loop", rule: line, from: T };
    return replaces !== null && replaces !== line ? `replaces line ${replaces}'s switch` : "done";
  }

  /** A rule's `then`: queued after what plays, unless it is last in the queue already. */
  ruleThen(song, section) {
    if (!this.songs.get(song)?.sections.has(section)) return "dropped: its section is not loaded";
    if (this.queue.length >= MAX_QUEUE) return "dropped: 16 sections are queued";
    const last = this.queue[this.queue.length - 1];
    if (last && last[0] === song && last[1] === section) return "nothing to do: it is queued last already";
    this.queue.push([song, section]);
    this.flow = "loop";
    if (this.pending) this.pending.flow = "loop";
    return "done";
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
    const instance = { song: songName, section, start: at, level, gains, sources, ended: stinger, orderIndex, previous: null, finished: at + length, gridPos: 0 };
    this.live.add(instance);
    return instance;
  }

  // ---- helpers ----

  /** Undo a stop that is still fading, at `T` (null: now): new music plays at full level. */
  wake(T) {
    if (!this.stopping) return;
    this.stopping = 0;
    const now = this.context.currentTime;
    const at = T === null ? now : Math.max(T, now);
    if (T === null) holdNow(this.masterNode.gain, now);
    else hold(this.masterNode.gain, at);
    this.masterNode.gain.linearRampToValueAtTime(1, at + 0.02);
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
      if (sections.has(s.name)) throw new Error(`song.json has two sections called '${s.name}'`);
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
      // Lengths in samples too: bar lines and beats are counted on them, as GameMusic counts.
      const index = sections.size;
      sections.set(s.name, { name: s.name, index, rate, bodyN: s.body, barN: s.bar, beatN: s.beat, body: s.body / rate, bar: s.bar / rate, beat: s.beat / rate, level, bpm: s.bpm ?? 120, bars: s.bars ?? 1, stems });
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
    // The rules, checked against the song as the compiler checks them.
    let rules = null;
    if (manifest.rules != null) {
      rules = linkRules(manifest.rules, [...sections.values()].map((s) => ({ name: s.name, bars: s.bars })), params);
      if (!rules.rules.length && !rules.choose) rules = rules.events.length || rules.counters.length || rules.cues.length ? rules : null;
      for (const s of rules ? sections.values() : []) {
        if (!(s.bar >= 0.1 && s.beat >= 0.05)) throw new Error(`section '${s.name}' in song.json is too fast for rules (a bar at least 100 ms, a beat at least 50 ms)`);
      }
    }
    let order = (manifest.order || []).filter((n) => sections.has(n));
    if (!order.length) order = [...sections.keys()];
    const info = {
      name,
      sections: [...sections.values()].map((s) => ({ name: s.name, layers: [...new Set(s.stems.map((t) => t.layer))].sort((a, b) => a - b), bpm: s.bpm, bars: s.bars, seconds: s.body })),
      order,
      warnings: [],
      params: params.map((p) => ({ ...p })),
      events: rules ? [...rules.events] : [],
      counters: rules ? rules.counters.map((c) => c.name) : [],
      cues: rules ? [...rules.cues] : [],
    };
    const master = manifest.master == null ? null : parseMaster(manifest.master);
    return { name, gain, sections, info, params, controls, rules, master };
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
/** A song.json's master bus, checked as salt checks it: { steps, limiter, post }. */
function parseMaster(m) {
  const bad = () => new Error("song.json has a master bus salt does not know");
  const num = (v, low, high) => {
    if (typeof v !== "number" || !Number.isFinite(v) || v < low || v > high) throw bad();
    return v;
  };
  if (!m || !Array.isArray(m.steps) || typeof m.limiter !== "boolean") throw bad();
  const steps = m.steps.slice(0, 64).map((step) => {
    if (step?.eq != null) {
      if (!["bell", "low", "high"].includes(step.eq)) throw bad();
      return { eq: step.eq, hz: num(step.hz, 20, 20000), db: num(step.db, -24, 24) };
    }
    if (step?.lowpass != null) return { lowpass: num(step.lowpass, 20, 20000) };
    if (step?.highpass != null) return { highpass: num(step.highpass, 20, 20000) };
    return { compress: num(step?.compress, 0, 1) };
  });
  return { steps, limiter: m.limiter, post: num(m.post, 0, 1e6) };
}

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

/** The next bar line or beat of an instance after the last one counted, in samples from its start (its end is the last). */
function nextGrid(c) {
  const { barN, beatN, bodyN } = c.section;
  const inBar = c.gridPos % barN;
  const barStart = c.gridPos - inBar;
  const beat = barStart + (Math.floor(inBar / beatN) + 1) * beatN;
  return Math.min(beat, barStart + barN, bodyN);
}

/** The bar and beat (from 1) an instance is in at `T`; its last sample counts as its last beat. */
function place(c, T) {
  const s = c.section;
  const pos = Math.max(0, Math.min(Math.round((T - c.start) * s.rate), s.bodyN - 1));
  return [Math.floor(pos / s.barN) + 1, Math.floor((pos % s.barN) / s.beatN) + 1];
}

// ---- rules: a song's own logic (`choose`, `on`, `when`, `every`), as salt's src/rules.rs ----
//
// The rules come in song.json as names (`manifest.rules`); `linkRules` checks them against the
// song's sections and parameters, and a RuleEngine runs them: one step per moment (a game
// call, a bar line or beat, a section starting, a `held` or `within` time running out), and
// what they ask of the music comes back as effects for the player to carry out.

const RULE_LIMITS = { rules: 256, events: 64, counters: 64, cues: 32, groups: 32, chooseLines: 16, parts: 8, actions: 16, list: 64, name: 32, counter: 1_000_000, bars: 1024, seconds: 600, fade: 30 };
const COMPARISONS = ["above", "below", "at least", "at most", "is"];
const EPS = 1e-6; // seconds: two moments this close are one

function rulesError(what) {
  return new Error(`song.json's rules: ${what}`);
}

function trimNumber(v) {
  return String(v);
}

function compare(cmp, value, against) {
  if (cmp === "above") return value > against;
  if (cmp === "below") return value < against;
  if (cmp === "at least") return value >= against;
  if (cmp === "at most") return value <= against;
  return value === against;
}

function validName(name) {
  return typeof name === "string" && name.length <= RULE_LIMITS.name && /^[A-Za-z][A-Za-z0-9_]*$/.test(name);
}

const readName = (v, what) => {
  if (typeof v !== "string") throw rulesError(`${what} should be a name`);
  return v;
};
const readNumber = (v, what, low, high) => {
  if (!(typeof v === "number" && Number.isFinite(v) && v >= low && v <= high)) throw rulesError(`${what} should be a number from ${low} to ${high}`);
  return v;
};
const readWhole = (v, what, low, high) => {
  if (!(Number.isInteger(v) && v >= low && v <= high)) throw rulesError(`${what} should be a whole number from ${low} to ${high}`);
  return v;
};
function readTime(v) {
  if (!Array.isArray(v) || !(typeof v[0] === "number" && Number.isFinite(v[0]))) throw rulesError("a time should be [amount, unit]");
  const unit = v[1];
  if (unit !== "bars" && unit !== "beats" && unit !== "s") throw rulesError("a time's unit should be bars, beats or s");
  const [limit, what] = unit === "s" ? [RULE_LIMITS.seconds, "seconds"] : [RULE_LIMITS.bars, unit];
  if (v[0] < 0 || v[0] > limit) throw rulesError(`A time runs from 0 to ${limit} ${what}, not ${trimNumber(v[0])}`);
  return { amount: v[0], unit };
}
const readOptionalTime = (v) => (v == null ? null : readTime(v));
function readAt(v) {
  if (!WHENS.includes(v)) throw rulesError("'at' should be now, beat, bar or end");
  return v;
}
function readCmp(v) {
  if (!COMPARISONS.includes(v)) throw rulesError("a comparison should be above, below, at least, at most or is");
  return v;
}
const lineOf = (v) => (Number.isInteger(v) && v > 0 ? v : 0);

/**
 * Check a song's rules (song.json's `rules`) against its sections ([{ name, bars }], in
 * song.json's order) and parameters ([{ name, default }]): every name found, every limit
 * kept. Throws with what is wrong.
 */
export function linkRules(json, sections, params) {
  if (json === null || typeof json !== "object" || Array.isArray(json)) throw rulesError("should be an object");
  const list = (key, max) => {
    const v = json[key];
    if (v == null) return [];
    if (!Array.isArray(v) || v.length > max) throw rulesError(`"${key}" should be a list of at most ${max}`);
    return v;
  };
  const set = {
    sections: sections.map((s) => s.name),
    bars: sections.map((s) => s.bars),
    params: params.map((p) => ({ name: p.name, default: p.default })),
    events: [],
    counters: [],
    cues: [],
    groups: [],
    seed: null,
    choose: null,
    rules: [],
    windows: [],
  };
  const problems = [];
  const problem = (line, message) => problems.push([line, message]);
  const taken = new Map();
  for (const s of set.sections) if (!taken.has(s)) taken.set(s, "a section");
  for (const p of set.params) if (!taken.has(p.name)) taken.set(p.name, "a parameter");
  const declare = (name, what, line) => {
    if (!validName(name)) problem(line, `'${name}' cannot name ${what}: use a letter, then letters, digits or _ (at most ${RULE_LIMITS.name} characters)`);
    else if (taken.has(name)) problem(line, `'${name}' is ${taken.get(name)} already: ${what} needs a name of its own`);
    if (!taken.has(name)) taken.set(name, what);
  };
  const missing = (line, what, name, known) => problem(line, `No ${what} '${name}'${known.length ? ` (the song has: ${known.join(", ")})` : ""}`);
  const section = (name, line) => {
    const i = set.sections.indexOf(name);
    if (i < 0) missing(line, "section", name, set.sections);
    return i;
  };
  const target = (v, line) => {
    if (typeof v === "string") return { one: section(v, line) };
    const picks = v && typeof v === "object" ? v.pick : null;
    if (!Array.isArray(picks) || !picks.length || picks.length > RULE_LIMITS.list) throw rulesError(`a target should be a section or {"pick": [1 to ${RULE_LIMITS.list} sections]}`);
    const names = [...new Set(picks.map((p) => readName(p, "a picked section")))];
    return { pick: names.map((n) => section(n, line)) };
  };
  const scope = (v, line) => {
    const name = readName(v, "a section or group");
    const g = set.groups.findIndex((x) => x.name === name);
    return g >= 0 ? { group: true, index: g, name } : { group: false, index: section(name, line), name };
  };
  const event = (name, line) => {
    const i = set.events.indexOf(name);
    if (i < 0) missing(line, "event", name, set.events);
    return i;
  };
  const counter = (name, line) => {
    const i = set.counters.findIndex((c) => c.name === name);
    if (i < 0) missing(line, "counter", name, set.counters.map((c) => c.name));
    return i;
  };
  const fadeTime = (t, line) => {
    if (t && t.unit === "s" && t.amount > RULE_LIMITS.fade) problem(line, `A fade lasts at most ${RULE_LIMITS.fade} s`);
    return t;
  };
  const cond = (v, line, allowChance, allowHeld) => {
    if (v == null) return { terms: [], held: null };
    const terms = v.all;
    if (!Array.isArray(terms)) throw rulesError('a condition should have "all"');
    if (terms.length > RULE_LIMITS.parts) throw rulesError(`a condition has at most ${RULE_LIMITS.parts} parts`);
    const held = readOptionalTime(v.held);
    if (held && !allowHeld) problem(line, "'held' is for 'when' rules and 'choose' lines");
    const out = terms.map((t) => {
      let part;
      if (t.in != null) part = { kind: "in", scope: scope(t.in, line) };
      else if (t.intensity != null) part = { kind: "intensity", cmp: readCmp(t.intensity), value: readNumber(t.value, "an intensity", 0, 9) };
      else if (t.within != null) {
        part = { kind: "within", slot: set.windows.length };
        set.windows.push({ event: event(readName(t.event, "an event"), line), span: readTime(t.within) });
      } else if (t.chance != null) {
        part = { kind: "chance", p: readNumber(t.chance, "a chance", 0, 1) };
        if (!allowChance) problem(line, "'chance' is for rules that happen at a moment (on, every, on bar), not 'when' or 'choose'");
      } else {
        const name = readName(t.name, "a parameter or counter");
        const cmp = readCmp(t.cmp);
        const value = readNumber(t.value, "a compared value", -RULE_LIMITS.counter, RULE_LIMITS.counter);
        const p = set.params.findIndex((x) => x.name === name);
        const c = set.counters.findIndex((x) => x.name === name);
        if (p >= 0) {
          if (cmp === "is") problem(line, `'${name}' is a parameter: compare it with above, below, at least or at most`);
          if (!(value >= 0 && value <= 1)) problem(line, `Parameter '${name}' runs from 0 to 1, not ${trimNumber(value)}`);
          part = { kind: "param", index: p, cmp, value };
        } else if (c >= 0) {
          if (!Number.isInteger(value)) problem(line, `Counter '${name}' holds whole numbers, not ${trimNumber(value)}`);
          part = { kind: "counter", index: c, cmp, value };
        } else {
          missing(line, "parameter or counter", name, [...set.params.map((x) => x.name), ...set.counters.map((x) => x.name)]);
          part = { kind: "counter", index: -1, cmp, value };
        }
      }
      return { not: t.not === true, part };
    });
    return { terms: out, held };
  };
  const action = (v, line) => {
    const limit = RULE_LIMITS.counter;
    if (!v || typeof v !== "object") throw rulesError("an action should be an object");
    if (v.go != null) {
      return { kind: "go", target: target(v.go, line), at: readAt(v.at), fade: fadeTime(readOptionalTime(v.fade), line), then: v.then == null ? null : target(v.then, line), restart: v.restart === true };
    }
    if (v.then != null) return { kind: "then", target: target(v.then, line) };
    if (v.stinger != null) return { kind: "stinger", target: target(v.stinger, line), at: readAt(v.at) };
    if (v.intensity != null) return { kind: "intensity", value: readNumber(v.intensity, "an intensity", 0, 9), over: fadeTime(readOptionalTime(v.over), line) };
    if (v.stop != null) return { kind: "stop", at: readAt(v.stop), over: fadeTime(readOptionalTime(v.over), line) };
    if (v.set != null) return { kind: "set", counter: counter(readName(v.set, "a counter"), line), value: readWhole(v.value, "a counter's value", -limit, limit) };
    if (v.add != null) return { kind: "add", counter: counter(readName(v.add, "a counter"), line), value: readWhole(v.value, "a counter's step", -limit, limit) };
    if (v.cue != null) {
      const name = readName(v.cue, "a cue");
      const i = set.cues.indexOf(name);
      if (i < 0) missing(line, "cue", name, set.cues);
      return { kind: "cue", index: i };
    }
    throw rulesError(`an action salt does not know: ${JSON.stringify(v)}`);
  };

  for (const e of list("events", RULE_LIMITS.events)) {
    declare(readName(e, "an event"), "an event", 0);
    set.events.push(e);
  }
  for (const c of list("counters", RULE_LIMITS.counters)) {
    const name = readName(c?.name, "a counter");
    const start = c.start == null ? 0 : readWhole(c.start, "a counter's start", -RULE_LIMITS.counter, RULE_LIMITS.counter);
    declare(name, "a counter", 0);
    set.counters.push({ name, start });
  }
  for (const c of list("cues", RULE_LIMITS.cues)) {
    declare(readName(c, "a cue"), "a cue", 0);
    set.cues.push(c);
  }
  for (const g of list("groups", RULE_LIMITS.groups)) {
    const name = readName(g?.name, "a group");
    const members = g.sections;
    if (!Array.isArray(members) || members.length > RULE_LIMITS.list) throw rulesError("a group's sections should be a list");
    declare(name, "a group", 0);
    const indices = [];
    for (const m of members) {
      const i = section(readName(m, "a group's section"), 0);
      if (i >= 0 && !indices.includes(i)) indices.push(i);
    }
    set.groups.push({ name, members: indices });
  }
  if (json.seed != null) set.seed = readWhole(json.seed, "the seed", 0, 4294967295);
  if (json.choose != null) {
    const c = json.choose;
    const lines = c.lines;
    if (!Array.isArray(lines) || !lines.length || lines.length > RULE_LIMITS.chooseLines) throw rulesError(`choose needs 1 to ${RULE_LIMITS.chooseLines} lines`);
    const line = lineOf(c.line);
    set.choose = {
      at: readAt(c.at),
      fade: fadeTime(readOptionalTime(c.fade), line),
      line,
      lines: lines.map((l, i) => {
        const at = lineOf(l.line);
        const out = { target: target(l.target, at), cond: cond(l.if, at, false, true), line: at };
        if (!out.cond.terms.length && i < lines.length - 1) problem(at, "Only the last line of choose goes without 'if': the lines below this one could never win");
        return out;
      }),
    };
  }
  for (const r of list("rules", RULE_LIMITS.rules)) {
    const line = lineOf(r?.line);
    const t = r.trigger || {};
    let trigger;
    if (t.when === true) trigger = { kind: "when" };
    else if (t.on != null) trigger = { kind: "on", event: event(readName(t.on, "an event"), line) };
    else if (t.enter != null) trigger = { kind: "enter", scope: scope(t.enter, line) };
    else if (t.leave != null) trigger = { kind: "leave", scope: scope(t.leave, line) };
    else if (t.bar != null) {
      trigger = { kind: "bar", bar: readWhole(t.bar, "a bar", 1, RULE_LIMITS.bars), scope: scope(t.in, line) };
      const s = trigger.scope;
      const longest = s.group ? Math.max(0, ...(set.groups[s.index]?.members ?? []).map((i) => set.bars[i] ?? 0)) : (set.bars[s.index] ?? Infinity);
      if (s.index >= 0 && trigger.bar > longest) problem(line, `'${s.name}' has ${longest} bar${longest === 1 ? "" : "s"}, so bar ${trigger.bar} never comes`);
    } else if (t.every != null) {
      if (t.unit !== "bars" && t.unit !== "beats") throw rulesError("every's unit should be bars or beats");
      trigger = { kind: "every", n: readWhole(t.every, "every", 1, RULE_LIMITS.bars), beats: t.unit === "beats", scope: t.in == null ? null : scope(t.in, line) };
    } else throw rulesError(`a trigger salt does not know: ${JSON.stringify(t)}`);
    let limit = null;
    if (r.limit === "beat") limit = "beat";
    else if (r.limit != null) limit = readWhole(r.limit, "a limit", 1, RULE_LIMITS.bars);
    const actions = r.do;
    if (!Array.isArray(actions) || !actions.length || actions.length > RULE_LIMITS.actions) throw rulesError(`a rule needs 1 to ${RULE_LIMITS.actions} actions`);
    const when = trigger.kind === "when";
    const c = cond(r.if, line, !when, when);
    if (when && !c.terms.length) throw rulesError("a 'when' rule needs a condition");
    set.rules.push({ trigger, cond: c, limit, actions: actions.map((a) => action(a, line)), line });
  }
  if (problems.length) {
    problems.sort((a, b) => a[0] - b[0]);
    throw rulesError(problems.map(([line, m]) => (line ? `line ${line}: ${m}` : m)).join("; "));
  }
  return set;
}

/** Whether `scope` holds section number `section`. */
function contains(set, scope, section) {
  if (section == null || section < 0) return false;
  return scope.group ? (set.groups[scope.index]?.members.includes(section) ?? false) : scope.index === section;
}

/** murmur3's finaliser. */
function fmix32(h) {
  h ^= h >>> 16;
  h = Math.imul(h, 0x85ebca6b);
  h ^= h >>> 13;
  h = Math.imul(h, 0xc2b2ae35);
  h ^= h >>> 16;
  return h >>> 0;
}

/** The `n`-th draw of a rule's `count`-th try (the same numbers as salt's Rust engine). */
export function draw(seed, rule, count, n) {
  let h = fmix32((seed ^ 0x9e3779b9) >>> 0);
  for (const w of [rule, count, n]) h = fmix32((h ^ ((Math.imul(w >>> 0, 0x85ebca77) + 0x27d4eb2f) >>> 0)) >>> 0);
  return h;
}

/** A draw below `k`, without modulo bias, from draw number `counter.n` on. */
function drawBelow(seed, rule, count, counter, k) {
  k = Math.max(1, k);
  const zone = Math.floor(4294967296 / k) * k;
  for (;;) {
    const x = draw(seed, rule, count, counter.n);
    counter.n = (counter.n + 1) >>> 0;
    if (x < zone) return x % k;
  }
}

/** FNV-1a, 32-bit, of the text's UTF-8: the seed of a song that names none, from its name. */
export function fnv1a(text) {
  let h = 0x811c9dc5;
  for (const b of new TextEncoder().encode(text)) h = Math.imul(h ^ b, 0x01000193) >>> 0;
  return h >>> 0;
}

/** Seconds in a time, where the music is (`ctx.bar` and `ctx.beat` in seconds). */
function secondsOf(t, ctx) {
  return Math.max(0, t.amount * (t.unit === "bars" ? ctx.bar : t.unit === "beats" ? ctx.beat : 1));
}

/** One song's rules, running. Steps take a ctx: { now, section, bar, beat, bars, beats }. */
export class RuleEngine {
  constructor(set, seed) {
    const rules = set.rules.length;
    const lines = set.choose?.lines.length ?? 0;
    this.set = set;
    this.seed = seed >>> 0;
    this.params = set.params.map((p) => Math.fround(p.default));
    this.counters = set.counters.map((c) => c.start);
    this.intensity = 0;
    this.last = new Array(rules).fill(false);
    this.held = new Array(rules + lines).fill(null);
    this.slots = new Array(rules).fill(-1);
    this.tries = new Array(rules + lines).fill(0);
    this.picked = new Array(rules + lines).fill(-1);
    this.windows = new Array(set.windows.length).fill(-Infinity);
    this.every = new Array(rules).fill(0);
    this.gridAt = null; // when the last bar line or beat was counted
    this.chosen = null;
    this.deadline = Infinity;
  }

  eventIndex(name) {
    const i = this.set.events.indexOf(name);
    return i < 0 ? null : i;
  }

  counterIndex(name) {
    const i = this.set.counters.findIndex((c) => c.name === name);
    return i < 0 ? null : i;
  }

  /** The rules (re)start silently: `when` rules take in where things stand without firing. */
  activate(ctx) {
    this.windows.fill(-Infinity);
    this.set.rules.forEach((rule, i) => {
      if (rule.trigger.kind !== "when") return;
      const raw = this.holds(rule.cond, ctx, i);
      this.last[i] = raw;
      this.held[i] = raw && rule.cond.held ? ctx.now : null;
    });
    const base = this.set.rules.length;
    this.set.choose?.lines.forEach((line, k) => {
      const raw = this.holds(line.cond, ctx, base + k);
      this.held[base + k] = raw && line.cond.held ? ctx.now : null;
    });
    this.chosen = null;
    this.deadline = this.nextDeadline(ctx.now);
  }

  forgetChosen() {
    this.chosen = null;
  }

  holds(cond, ctx, slot) {
    return cond.terms.every(({ not, part }) => {
      let v;
      if (part.kind === "param") v = compare(part.cmp, this.params[part.index], part.value);
      else if (part.kind === "counter") v = part.index >= 0 && compare(part.cmp, this.counters[part.index], part.value);
      else if (part.kind === "in") v = contains(this.set, part.scope, ctx.section);
      else if (part.kind === "intensity") v = compare(part.cmp, this.intensity, part.value);
      else if (part.kind === "within") v = ctx.now < this.windows[part.slot] - EPS;
      else v = draw(this.seed, slot, this.tries[slot] ?? 0, 0) / 4294967296 < part.p;
      return v !== not;
    });
  }

  holdsHeld(cond, ctx, slot) {
    const raw = this.holds(cond, ctx, slot);
    if (!cond.held) return raw;
    if (!raw) {
      this.held[slot] = null;
      return false;
    }
    if (this.held[slot] === null) this.held[slot] = ctx.now + secondsOf(cond.held, ctx);
    return ctx.now >= this.held[slot] - EPS;
  }

  nextDeadline(now) {
    let next = Infinity;
    for (const t of [...this.held, ...this.windows]) if (t !== null && t > now + EPS && t < next) next = t;
    return next;
  }

  pick(target, slot, ctx, counter) {
    let chosen;
    if (target.one !== undefined) chosen = target.one;
    else {
      const last = this.picked[slot];
      const sounding = ctx.section ?? -1;
      let options = target.pick.filter((i) => i !== last && i !== sounding);
      if (!options.length) options = target.pick.filter((i) => i !== last);
      if (!options.length) options = target.pick.slice();
      chosen = options[drawBelow(this.seed, slot, this.tries[slot], counter, options.length)];
    }
    this.picked[slot] = chosen;
    return chosen;
  }

  run(i, ctx, out) {
    const rule = this.set.rules[i];
    out.push({ kind: "fired", rule: i });
    const line = rule.line;
    const counter = { n: 1 };
    for (const a of rule.actions) {
      if (a.kind === "go") {
        const target = this.pick(a.target, i, ctx, counter);
        const then = a.then ? this.pick(a.then, i, ctx, counter) : null;
        const fade = a.fade ? Math.min(secondsOf(a.fade, ctx), RULE_LIMITS.fade) : null;
        out.push({ kind: "go", target, at: a.at, fade, then, restart: a.restart, line, choose: false });
      } else if (a.kind === "then") out.push({ kind: "then", target: this.pick(a.target, i, ctx, counter), line });
      else if (a.kind === "stinger") out.push({ kind: "stinger", target: this.pick(a.target, i, ctx, counter), at: a.at, line });
      else if (a.kind === "intensity") {
        this.intensity = Math.fround(a.value);
        out.push({ kind: "intensity", value: Math.fround(a.value), seconds: a.over ? Math.min(secondsOf(a.over, ctx), RULE_LIMITS.fade) : 0, line });
      } else if (a.kind === "stop") out.push({ kind: "stop", at: a.at, seconds: a.over ? Math.min(secondsOf(a.over, ctx), RULE_LIMITS.fade) : 1, line });
      else if (a.kind === "set" || a.kind === "add") {
        const value = a.kind === "set" ? a.value : this.counters[a.counter] + a.value;
        this.counters[a.counter] = Math.min(RULE_LIMITS.counter, Math.max(-RULE_LIMITS.counter, value));
        out.push({ kind: "counter", counter: a.counter, value: this.counters[a.counter], line });
      } else if (a.kind === "cue") out.push({ kind: "cue", cue: a.index, line });
    }
  }

  consider(i, ctx, out) {
    this.tries[i] = (this.tries[i] + 1) >>> 0;
    const rule = this.set.rules[i];
    if (!this.holds(rule.cond, ctx, i) || !this.allowed(i, rule.limit, ctx)) return;
    this.run(i, ctx, out);
  }

  allowed(i, limit, ctx) {
    if (limit === null) return true;
    const slot = limit === "beat" ? ctx.beats : Math.floor(ctx.bars / Math.max(1, limit));
    if (this.slots[i] === slot) return false;
    this.slots[i] = slot;
    return true;
  }

  count(i, n, reset) {
    if (reset) {
      this.every[i] = 0;
      return false;
    }
    this.every[i] += 1;
    return this.every[i] % Math.max(1, n) === 0;
  }

  /** One step: the cause, then `when` rounds, then `choose`. Effects go to `out`. */
  step(cause, ctx, out) {
    const set = this.set;
    if (cause.kind === "leave") {
      set.rules.forEach((rule, i) => {
        if (rule.trigger.kind === "leave" && contains(set, rule.trigger.scope, cause.section)) this.consider(i, ctx, out);
      });
      return;
    }
    if (cause.kind === "event") {
      set.windows.forEach((w, slot) => {
        if (w.event === cause.event) this.windows[slot] = ctx.now + secondsOf(w.span, ctx);
      });
      set.rules.forEach((rule, i) => {
        if (rule.trigger.kind === "on" && rule.trigger.event === cause.event) this.consider(i, ctx, out);
      });
    } else if (cause.kind === "start") {
      const { prev, section, pass } = cause;
      set.rules.forEach((rule, i) => {
        const t = rule.trigger;
        if (t.kind === "leave" && !pass && contains(set, t.scope, prev) && !contains(set, t.scope, section)) this.consider(i, ctx, out);
      });
      set.rules.forEach((rule, i) => {
        const t = rule.trigger;
        let fire = false;
        if (t.kind === "enter") fire = !pass && contains(set, t.scope, section) && !contains(set, t.scope, prev);
        else if (t.kind === "bar") fire = t.bar === 1 && contains(set, t.scope, section);
        else if (t.kind === "every") {
          // From silence (or another song) the count starts again. A section that starts on
          // the beat just counted (a rule's switch made there) does not count it again.
          let reset = null;
          if (!t.scope) reset = prev == null && !pass;
          else if (contains(set, t.scope, section)) reset = !pass && !contains(set, t.scope, prev);
          if (reset !== null && (reset || this.gridAt !== ctx.now)) fire = this.count(i, t.n, reset);
        }
        if (fire) this.consider(i, ctx, out);
      });
    } else if (cause.kind === "grid") {
      this.gridAt = ctx.now;
      set.rules.forEach((rule, i) => {
        const t = rule.trigger;
        let fire = false;
        if (t.kind === "bar") fire = cause.bar === t.bar && contains(set, t.scope, ctx.section);
        else if (t.kind === "every") {
          const counts = t.beats ? cause.beat : cause.bar !== null;
          const here = !t.scope || contains(set, t.scope, ctx.section);
          fire = counts && here && this.count(i, t.n, false);
        }
        if (fire) this.consider(i, ctx, out);
      });
    }
    this.rounds(ctx, out);
    this.choose(ctx, out);
    this.deadline = this.nextDeadline(ctx.now);
  }

  /** `when` rules: each round against the state it starts with, until none fires. */
  rounds(ctx, out) {
    const done = new Array(this.set.rules.length).fill(false);
    for (;;) {
      const fire = [];
      this.set.rules.forEach((rule, i) => {
        if (rule.trigger.kind !== "when") return;
        const truth = this.holdsHeld(rule.cond, ctx, i);
        if (truth && !this.last[i] && !done[i]) fire.push(i);
        this.last[i] = truth;
      });
      if (!fire.length) return;
      for (const i of fire) {
        done[i] = true;
        this.tries[i] = (this.tries[i] + 1) >>> 0;
        if (this.allowed(i, this.set.rules[i].limit, ctx)) this.run(i, ctx, out);
      }
    }
  }

  choose(ctx, out) {
    const choose = this.set.choose;
    if (!choose) return;
    const base = this.set.rules.length;
    let winner = null;
    choose.lines.forEach((line, k) => {
      if (this.holdsHeld(line.cond, ctx, base + k) && winner === null) winner = k;
    });
    if (winner === null) {
      this.chosen = null;
      return;
    }
    if (this.chosen === winner) return;
    this.chosen = winner;
    const slot = base + winner;
    this.tries[slot] = (this.tries[slot] + 1) >>> 0;
    const target = this.pick(choose.lines[winner].target, slot, ctx, { n: 1 });
    const fade = choose.fade ? Math.min(secondsOf(choose.fade, ctx), RULE_LIMITS.fade) : null;
    out.push({ kind: "go", target, at: choose.at, fade, then: null, restart: false, line: choose.lines[winner].line, choose: true });
  }
}

/** How an effect reads in a trace (as salt's Rust trace has it). */
function describeEffect(set, e) {
  const section = (i) => set.sections[i] ?? "?";
  const seconds = (s) => trimNumber(Math.round(s * 1000) / 1000);
  switch (e.kind) {
    case "fired":
      return `line ${set.rules[e.rule]?.line ?? 0} fires`;
    case "go":
      return `go ${section(e.target)} at ${e.at}${e.fade !== null ? ` fade ${seconds(e.fade)} s` : ""}${e.then !== null ? ` then ${section(e.then)}` : ""}${e.restart ? " restart" : ""}`;
    case "then":
      return `then ${section(e.target)}`;
    case "stinger":
      return `stinger ${section(e.target)} at ${e.at}`;
    case "intensity":
      return `intensity ${trimNumber(e.value)} over ${seconds(e.seconds)} s`;
    case "stop":
      return `stop at ${e.at} over ${seconds(e.seconds)} s`;
    case "counter":
      return `${set.counters[e.counter]?.name ?? "?"} = ${e.value}`;
    default:
      return `cue ${set.cues[e.cue] ?? "?"}`;
  }
}

function describeCause(set, c) {
  const section = (i) => set.sections[i] ?? "";
  if (c.kind === "input") return "a game call";
  if (c.kind === "event") return `event ${set.events[c.event] ?? "?"}`;
  if (c.kind === "start") return c.pass ? `${section(c.section)} starts again` : `enter ${section(c.section)}`;
  if (c.kind === "leave") return `leave ${section(c.section)}`;
  if (c.kind === "grid") return c.bar !== null ? `bar ${c.bar}` : "beat";
  return "time";
}
