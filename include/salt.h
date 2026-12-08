/*
 * salt.h: dynamic game music from salt songs (.slt).
 *
 * Build the library with:  cargo build --release --no-default-features
 * (target/release/libsalt.dylib / libsalt.so / salt.dll, or libsalt.a to link statically).
 * examples/c_smoke.c is a complete program using this header.
 *
 * The game owns the audio device: call salt_music_fill from its audio callback.
 * Control functions may be called from any thread while fill runs on the audio thread.
 * The output is mono: every channel gets the same signal.
 *
 * Functions returning int give 0 on success and -1 on failure (salt_music_last_error
 * then says why; mistakes in a song come with line numbers and a suggested fix),
 * except salt_music_is_ready, which answers 1 (ready), 0 (not yet, or no such song)
 * or -1 (rendering failed).
 *
 * Paths are real files on disk. Songs loaded as scripts (salt_music_load,
 * salt_music_load_file) carry their sample files into the game: use only samples whose
 * license allows that (see "Samples and licensing" in README.md), or ship rendered audio
 * from `salt-lang export` instead.
 */
#ifndef SALT_H
#define SALT_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct SaltMusic SaltMusic;

/* When a switch happens. */
enum {
    SALT_NOW = 0,         /* straight away, crossfading */
    SALT_NEXT_BEAT = 1,
    SALT_NEXT_BAR = 2,
    SALT_SECTION_END = 3  /* when the playing section ends */
};

/* A player producing audio at sample_rate, from 8000 to 192000 Hz: NULL outside that. */
SaltMusic *salt_music_new(uint32_t sample_rate);
/* Free the player. No other call on it may be running or follow, salt_music_fill on the
 * audio thread included: stop the audio callback first. */
void salt_music_free(SaltMusic *music);

/* Load or replace a song. base_dir (may be NULL): where sample paths in the song are
 * relative to. use_samples = 0: built-in sounds only. Renders in the background. */
int salt_music_load(SaltMusic *music, const char *name, const char *source, const char *base_dir, int use_samples);
/* The same, from a .slt file; sample paths in it are relative to its folder. */
int salt_music_load_file(SaltMusic *music, const char *name, const char *path);
/* Load a song exported with `salt-lang export song.slt -o dir`: rendered audio, so the
 * game ships no sample libraries or scripts. */
int salt_music_load_rendered(SaltMusic *music, const char *name, const char *dir);
/* The same, read from disk as it plays: about 100 KB in memory per section and layer.
 * Export at the player's rate (`salt-lang export song.slt -o dir --rate 48000`). */
int salt_music_load_streamed(SaltMusic *music, const char *name, const char *dir);
/* Samples that played as silence because the disk fell behind (0 when all is well). */
uint64_t salt_music_underruns(SaltMusic *music);
/* 1 once the song has finished rendering and can play without delay; 0 while it renders
 * (or when there is no such song; salt_music_last_error is not set); -1 when rendering
 * failed (a damaged sample file, say) and no earlier version is loaded: the song cannot
 * play, salt_music_last_error says why, and loading it again tries again. */
int salt_music_is_ready(SaltMusic *music, const char *song);
/* Free a song's rendered audio (it fades out if playing). */
void salt_music_unload(SaltMusic *music, const char *song);

/* Play a song from the start, following its `play` order (at the next bar line if
 * music is playing). If the song is still rendering, it starts when rendering finishes. */
int salt_music_play(SaltMusic *music, const char *song);
/* Switch to "section" (of the playing song) or "song/section", and repeat it.
 * fade_seconds 0 = default (0.5 s crossfade for SALT_NOW, a short fade otherwise). */
int salt_music_go_to(SaltMusic *music, const char *section, int when, float fade_seconds);
/* Play this section after the current one ends (queued; the last one repeats). */
int salt_music_then(SaltMusic *music, const char *section);
/* Play a section once, on top of the music. */
int salt_music_stinger(SaltMusic *music, const char *section, int when);
/* 0-9, fractions blend: parts tagged `layer N` play when the intensity is N or more. */
void salt_music_set_intensity(SaltMusic *music, float intensity, float seconds);
/* Move a parameter the song declares (`param danger`) to 0-1 over `seconds`: what follows
   it (`ramp layer 2 volume 0 to 1 with danger`, `ramp mix lowpass 20000 to 600 with
   underwater`) follows. -1 when no loaded song declares it. */
int salt_music_set_param(SaltMusic *music, const char *name, float value, float seconds);
void salt_music_set_volume(SaltMusic *music, float volume);
void salt_music_stop(SaltMusic *music, float fade_seconds);

/* Rules: the song decides what the music does as the game reports what happens.
 * Report an event the song declares (`event hit`): its `on hit` rules run. -1 when no
 * loaded song declares it; an event only another song listens for is dropped. */
int salt_music_trigger(SaltMusic *music, const char *event);
/* Turn the rules on (1) or off (0); back on, `choose` applies again. */
void salt_music_set_rules(SaltMusic *music, int on);
/* Counters back to where they start; timers, picks and waiting cues cleared. */
void salt_music_reset_rules(SaltMusic *music);
/* A counter the song declares (`counter phase 1`): set it (to restore a checkpoint), or
 * read it into *value. -1 when no loaded song declares it. */
int salt_music_set_counter(SaltMusic *music, const char *name, int32_t value);
int salt_music_counter(SaltMusic *music, const char *name, int32_t *value);
/* The seed of the rules' random choices (`pick`, `chance`). */
void salt_music_set_seed(SaltMusic *music, uint32_t seed);
/* Seconds from a call to when it takes effect: 0.05 by default (so the music does not
 * depend on the audio buffer size), 0 for the start of the next fill. A game that also
 * ships on the web sets 0.25, the web player's, for the same music on both. */
void salt_music_set_input_latency(SaltMusic *music, float seconds);
/* The player's clock: seconds of music heard so far. */
double salt_music_clock(SaltMusic *music);

/* A cue the song sent (`cue drop`). Names longer than 32 bytes are cut short; `at` is when
 * it is heard, on salt_music_clock's clock. Cues are untrusted data from the song (a mod's
 * song can send any cue it declares): match `name` against the ones the game expects. */
typedef struct SaltCue {
    char name[33];
    char song[33];
    char section[33];
    uint32_t bar;   /* from 1 */
    uint32_t beat;  /* from 1 */
    double at;
} SaltCue;
/* The next cue, oldest first, into *out: 1 when there was one, 0 when none, -1 on error. */
int salt_music_next_cue(SaltMusic *music, SaltCue *out);

/* Write frames * channels interleaved floats into out (mono: the same value on every
 * channel of a frame). Never fails; call it from the audio callback. */
void salt_music_fill(SaltMusic *music, float *out, size_t frames, uint32_t channels);

/* "song/section bar beat", or "" when stopped. Each thread gets its own string, valid
 * until that thread's next call to salt_music_status on this player. */
const char *salt_music_status(SaltMusic *music);
/* The last error of a call made on this thread (each thread keeps its own), valid until
 * that thread's next failing call on this player. */
const char *salt_music_last_error(SaltMusic *music);

#ifdef __cplusplus
}
#endif

#endif /* SALT_H */
