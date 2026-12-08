// C# wrapper for salt's game music player (Unity, Godot .NET, or any .NET game).
// Put the native library next to it: salt.dll (Windows), libsalt.dylib (macOS),
// libsalt.so (Linux), built with `cargo build --release --no-default-features`.
// It wraps include/salt.h: methods throw SaltException where the C call returns -1.
// Paths must be real files on disk (not inside a Unity or Godot package).
using System;
using System.Runtime.InteropServices;
using System.Threading;

namespace Salt
{
    public enum When { Now = 0, NextBeat = 1, NextBar = 2, SectionEnd = 3 }

    /// <summary>A signal the song sent (`cue drop`): match Name against the cues the game expects.</summary>
    public struct Cue
    {
        public string Name, Song, Section;
        public int Bar, Beat;
        /// <summary>When it is heard, on the player's Clock, in seconds.</summary>
        public double At;
    }

    [StructLayout(LayoutKind.Sequential)]
    unsafe struct NativeCue
    {
        public fixed byte name[33];
        public fixed byte song[33];
        public fixed byte section[33];
        public uint bar, beat;
        public double at;
    }

    public class SaltException : Exception
    {
        public SaltException(string message) : base(message) { }
    }

    /// <summary>
    /// Dynamic music from salt songs. Load songs, then call Play / GoTo / SetIntensity /
    /// Stinger from game code, and Fill from the audio thread. Thread-safe.
    /// </summary>
    public sealed class SaltMusic : IDisposable
    {
        const string Lib = "salt";

        [DllImport(Lib)] static extern IntPtr salt_music_new(uint sampleRate);
        [DllImport(Lib)] static extern void salt_music_free(IntPtr m);
        [DllImport(Lib)] static extern int salt_music_load(IntPtr m, byte[] name, byte[] source, byte[] baseDir, int useSamples);
        [DllImport(Lib)] static extern int salt_music_load_file(IntPtr m, byte[] name, byte[] path);
        [DllImport(Lib)] static extern int salt_music_load_rendered(IntPtr m, byte[] name, byte[] dir);
        [DllImport(Lib)] static extern int salt_music_load_streamed(IntPtr m, byte[] name, byte[] dir);
        [DllImport(Lib)] static extern ulong salt_music_underruns(IntPtr m);
        [DllImport(Lib)] static extern int salt_music_is_ready(IntPtr m, byte[] song);
        [DllImport(Lib)] static extern void salt_music_unload(IntPtr m, byte[] song);
        [DllImport(Lib)] static extern int salt_music_play(IntPtr m, byte[] song);
        [DllImport(Lib)] static extern int salt_music_go_to(IntPtr m, byte[] section, int when, float fadeSeconds);
        [DllImport(Lib)] static extern int salt_music_then(IntPtr m, byte[] section);
        [DllImport(Lib)] static extern int salt_music_stinger(IntPtr m, byte[] section, int when);
        [DllImport(Lib)] static extern void salt_music_set_intensity(IntPtr m, float intensity, float seconds);
        [DllImport(Lib)] static extern int salt_music_set_param(IntPtr m, byte[] name, float value, float seconds);
        [DllImport(Lib)] static extern void salt_music_set_volume(IntPtr m, float volume);
        [DllImport(Lib)] static extern void salt_music_stop(IntPtr m, float fadeSeconds);
        [DllImport(Lib)] static extern unsafe void salt_music_fill(IntPtr m, float* output, UIntPtr frames, uint channels);
        [DllImport(Lib)] static extern IntPtr salt_music_status(IntPtr m);
        [DllImport(Lib)] static extern int salt_music_trigger(IntPtr m, byte[] eventName);
        [DllImport(Lib)] static extern void salt_music_set_rules(IntPtr m, int on);
        [DllImport(Lib)] static extern void salt_music_reset_rules(IntPtr m);
        [DllImport(Lib)] static extern int salt_music_set_counter(IntPtr m, byte[] name, int value);
        [DllImport(Lib)] static extern unsafe int salt_music_counter(IntPtr m, byte[] name, int* value);
        [DllImport(Lib)] static extern void salt_music_set_seed(IntPtr m, uint seed);
        [DllImport(Lib)] static extern void salt_music_set_input_latency(IntPtr m, float seconds);
        [DllImport(Lib)] static extern double salt_music_clock(IntPtr m);
        [DllImport(Lib)] static extern unsafe int salt_music_next_cue(IntPtr m, NativeCue* cue);
        [DllImport(Lib)] static extern IntPtr salt_music_last_error(IntPtr m);

        IntPtr handle;
        // Every call holds this for reading; Dispose holds it for writing, so the player is
        // never freed while another thread (the audio thread, a loading thread) is using it.
        readonly ReaderWriterLockSlim gate = new ReaderWriterLockSlim();

        /// <summary>A player making audio at sampleRate (8000 to 192000 Hz).</summary>
        public SaltMusic(int sampleRate)
        {
            if (sampleRate < 8000 || sampleRate > 192000)
                throw new SaltException($"salt plays at 8000 to 192000 Hz, not {sampleRate}");
            handle = salt_music_new((uint)sampleRate);
            if (handle == IntPtr.Zero) throw new SaltException("salt could not make a player");
        }

        static byte[] Utf8(string s) => s == null ? null : System.Text.Encoding.UTF8.GetBytes(s + "\0");

        static string Text(IntPtr p)
        {
            if (p == IntPtr.Zero) return "";
            int n = 0;
            while (Marshal.ReadByte(p, n) != 0) n++;
            var bytes = new byte[n];
            Marshal.Copy(p, bytes, 0, n);
            return System.Text.Encoding.UTF8.GetString(bytes);
        }

        /// <summary>Run a call on the player (IntPtr.Zero once disposed, which the C calls ignore).</summary>
        T Use<T>(Func<IntPtr, T> call)
        {
            gate.EnterReadLock();
            try { return call(handle); }
            finally { gate.ExitReadLock(); }
        }

        void Use(Action<IntPtr> call) => Use(h => { call(h); return 0; });

        /// <summary>Run a call that returns 0 or -1, throwing with salt's message on -1.</summary>
        void Check(Func<IntPtr, int> call) => Use(h =>
        {
            if (call(h) != 0) throw new SaltException(h == IntPtr.Zero ? "the player was disposed" : Text(salt_music_last_error(h)));
            return 0;
        });

        /// <summary>Load or replace a song from its text. Throws with the song's errors (line numbers, fixes).</summary>
        public void Load(string name, string source, string baseDir = null, bool useSamples = true) =>
            Check(h => salt_music_load(h, Utf8(name), Utf8(source), Utf8(baseDir), useSamples ? 1 : 0));

        /// <summary>Load a song from a .slt file on disk; sample paths in it are relative to its folder.</summary>
        public void LoadFile(string name, string path) => Check(h => salt_music_load_file(h, Utf8(name), Utf8(path)));
        /// <summary>Load a song exported with `salt-lang export` (rendered audio, no samples needed).</summary>
        public void LoadRendered(string name, string dir) => Check(h => salt_music_load_rendered(h, Utf8(name), Utf8(dir)));
        /// <summary>Free a song's rendered audio (it fades out if playing).</summary>
        public void Unload(string song) => Use(h => salt_music_unload(h, Utf8(song)));
        /// <summary>Like LoadRendered, but read from disk as it plays (about 100 KB per section and layer in memory).</summary>
        public void LoadStreamed(string name, string dir) => Check(h => salt_music_load_streamed(h, Utf8(name), Utf8(dir)));
        /// <summary>Samples played as silence because streaming fell behind (0 when all is well).</summary>
        public ulong Underruns => Use(h => salt_music_underruns(h));
        /// <summary>
        /// Whether the song has finished rendering. Throws if its rendering failed and no
        /// earlier version is loaded (a damaged sample file, say); loading it again retries.
        /// </summary>
        public bool IsReady(string song) => Use(h =>
        {
            int ready = salt_music_is_ready(h, Utf8(song));
            if (ready < 0) throw new SaltException(Text(salt_music_last_error(h)));
            return ready == 1;
        });
        public void Play(string song) => Check(h => salt_music_play(h, Utf8(song)));
        /// <summary>Switch to "section" or "song/section" and repeat it.</summary>
        public void GoTo(string section, When when = When.NextBar, float fadeSeconds = 0) =>
            Check(h => salt_music_go_to(h, Utf8(section), (int)when, fadeSeconds));
        public void Then(string section) => Check(h => salt_music_then(h, Utf8(section)));
        public void Stinger(string section, When when = When.NextBeat) => Check(h => salt_music_stinger(h, Utf8(section), (int)when));
        /// <summary>0-9; parts tagged `layer N` in the song play when the intensity is N or more.</summary>
        public void SetIntensity(float intensity, float seconds = 2f) => Use(h => salt_music_set_intensity(h, intensity, seconds));
        /// <summary>Move a parameter the song declares (`param danger`) to 0-1 over `seconds`; what follows it follows.</summary>
        public void SetParam(string name, float value, float seconds = 0.5f) => Check(h => salt_music_set_param(h, Utf8(name), value, seconds));
        /// <summary>Report an event the song declares (`event hit`): its `on hit` rules run.</summary>
        public void Trigger(string eventName) => Check(h => salt_music_trigger(h, Utf8(eventName)));
        /// <summary>Whether the song's rules run (they do); back on, `choose` applies again.</summary>
        public bool RulesEnabled { set => Use(h => salt_music_set_rules(h, value ? 1 : 0)); }
        /// <summary>Counters back to where they start; timers, picks and waiting cues cleared.</summary>
        public void ResetRules() => Use(h => salt_music_reset_rules(h));
        /// <summary>Set a counter the song declares (`counter phase 1`), to restore a checkpoint.</summary>
        public void SetCounter(string name, int value) => Check(h => salt_music_set_counter(h, Utf8(name), value));
        /// <summary>A counter's value.</summary>
        public unsafe int Counter(string name) => Use(h =>
        {
            int value;
            if (salt_music_counter(h, Utf8(name), &value) != 0) throw new SaltException(Text(salt_music_last_error(h)));
            return value;
        });
        /// <summary>The seed of the rules' random choices (`pick`, `chance`).</summary>
        public void SetSeed(uint seed) => Use(h => salt_music_set_seed(h, seed));
        /// <summary>Seconds from a call to when it takes effect (0.05 by default; 0.25 matches the web player).</summary>
        public void SetInputLatency(float seconds) => Use(h => salt_music_set_input_latency(h, seconds));
        /// <summary>The player's clock: seconds of music heard so far (a cue's At is on it).</summary>
        public double Clock => Use(h => salt_music_clock(h));
        /// <summary>The cues the song sent since the last call, oldest first.</summary>
        public unsafe Cue[] TakeCues() => Use(h =>
        {
            var cues = new System.Collections.Generic.List<Cue>();
            NativeCue native;
            while (salt_music_next_cue(h, &native) == 1)
            {
                cues.Add(new Cue
                {
                    Name = Field(native.name), Song = Field(native.song), Section = Field(native.section),
                    Bar = (int)native.bar, Beat = (int)native.beat, At = native.at,
                });
            }
            return cues.ToArray();
        });

        static unsafe string Field(byte* text)
        {
            int n = 0;
            while (n < 33 && text[n] != 0) n++;
            return System.Text.Encoding.UTF8.GetString(text, n);
        }
        public void SetVolume(float volume) => Use(h => salt_music_set_volume(h, volume));
        public void Stop(float fadeSeconds = 1f) => Use(h => salt_music_stop(h, fadeSeconds));
        /// <summary>"song/section bar beat", or "" when stopped.</summary>
        public string Status => Use(h => Text(salt_music_status(h)));

        /// <summary>Fill an interleaved buffer (call from the audio thread). Mono: every channel gets the same signal.</summary>
        public unsafe void Fill(float[] data, int channels)
        {
            if (channels <= 0) throw new ArgumentOutOfRangeException(nameof(channels));
            // The audio thread never waits: while the player is being disposed it plays silence.
            if (!gate.TryEnterReadLock(0)) { Array.Clear(data, 0, data.Length); return; }
            try
            {
                if (handle == IntPtr.Zero) { Array.Clear(data, 0, data.Length); return; }
                fixed (float* p = data) salt_music_fill(handle, p, (UIntPtr)(data.Length / channels), (uint)channels);
            }
            finally { gate.ExitReadLock(); }
        }

        /// <summary>Free the player. It waits for calls on other threads to finish; later calls do nothing (or throw).</summary>
        public void Dispose()
        {
            gate.EnterWriteLock();
            try
            {
                if (handle != IntPtr.Zero) { salt_music_free(handle); handle = IntPtr.Zero; }
            }
            finally { gate.ExitWriteLock(); }
            GC.SuppressFinalize(this);
        }

        ~SaltMusic() { Dispose(); }
    }
}
