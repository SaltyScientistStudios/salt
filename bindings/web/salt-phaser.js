// salt's game music in Phaser 3: a global plugin around SaltMusic (salt-music.js). It plays
// through Phaser's own Web Audio context and sound output, so the game's volume, mute and
// audio unlock apply to the music too.
//
//   import { SaltMusicPlugin } from "./salt/salt-phaser.js";
//
//   new Phaser.Game({
//     plugins: { global: [{ key: "SaltMusic", plugin: SaltMusicPlugin, start: true, mapping: "music" }] },
//     scene: { async create() {
//       await this.music.loadRendered("village", "music/village/"); // from `salt-lang export`
//       this.music.play("village");
//       this.music.setIntensity(1, 2);   // as the player gets closer to danger
//       this.music.goTo("fight", "bar"); // when a fight starts
//     } },
//   });
//
// Every SaltMusic method is on the plugin: loadSong, loadRendered, isReady, songInfo,
// unloadSong, play, goTo, then, stinger, setIntensity, setParam, setVolume, stop, status, and
// for songs with rules trigger, setRules, resetRules, setCounter, counter, setSeed,
// setInputLatency, takeCues, takeTrace.
// Phaser must use Web Audio (the default), not HTML5 Audio.

import { SaltMusic } from "./salt-music.js";

const METHODS = ["loadSong", "loadRendered", "isReady", "songInfo", "unloadSong", "play", "goTo", "then", "stinger", "setIntensity", "setParam", "setVolume", "stop", "status", "trigger", "setRules", "resetRules", "setCounter", "counter", "setSeed", "setInputLatency", "takeCues", "takeTrace"];

export class SaltMusicPlugin {
  /** Phaser makes the plugin with its plugin manager. */
  constructor(pluginManager) {
    this.pluginManager = pluginManager;
    this.game = pluginManager.game;
    this.options = {};
    this.music = null;
  }

  /** `data` from the plugin config: { workerUrl } for loadSong, if salt-worker.js is elsewhere. */
  init(data) {
    this.options = data || {};
  }

  start() {
    if (this.music) return;
    const sound = this.game.sound;
    if (!sound || !sound.context) {
      throw new Error("salt plays through Phaser's Web Audio sound manager: leave audio.disableWebAudio off");
    }
    this.music = new SaltMusic({ context: sound.context, destination: sound.destination, workerUrl: this.options.workerUrl });
  }

  stop() {
    this.music?.stop(0.2);
  }

  destroy() {
    this.music?.destroy();
    this.music = null;
    this.game = null;
    this.pluginManager = null;
  }
}

for (const name of METHODS) {
  SaltMusicPlugin.prototype[name] = function (...args) {
    if (!this.music) this.start();
    return this.music[name](...args);
  };
}
