// C# wrapper for salt's game music player (Unity, Godot .NET, or any .NET game).
// Put the native library next to it: salt.dll (Windows), libsalt.dylib (macOS),
// libsalt.so (Linux), built with `cargo build --release --no-default-features`.
// It wraps include/salt.h: methods throw SaltException where the C call returns -1.
// Paths must be real files on disk (not inside a Unity or Godot package).
using System;
using System.Runtime.InteropServices;

namespace Salt
{
    public enum When { Now = 0, NextBeat = 1, NextBar = 2, SectionEnd = 3 }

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
        [DllImport(Lib)] static extern void salt_music_set_volume(IntPtr m, float volume);
        [DllImport(Lib)] static extern void salt_music_stop(IntPtr m, float fadeSeconds);
        [DllImport(Lib)] static extern unsafe void salt_music_fill(IntPtr m, float* output, UIntPtr frames, uint channels);
        [DllImport(Lib)] static extern IntPtr salt_music_status(IntPtr m);
        [DllImport(Lib)] static extern IntPtr salt_music_last_error(IntPtr m);

        IntPtr handle;
        readonly object gate = new object();

        public SaltMusic(int sampleRate) { handle = salt_music_new((uint)sampleRate); }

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

        void Check(int result)
        {
            if (result != 0) throw new SaltException(Text(salt_music_last_error(handle)));
        }

        /// <summary>Load or replace a song from its text. Throws with the song's errors (line numbers, fixes).</summary>
        public void Load(string name, string source, string baseDir = null, bool useSamples = true) =>
            Check(salt_music_load(handle, Utf8(name), Utf8(source), Utf8(baseDir), useSamples ? 1 : 0));

        /// <summary>Load a song from a .slt file on disk; sample paths in it are relative to its folder.</summary>
        public void LoadFile(string name, string path) => Check(salt_music_load_file(handle, Utf8(name), Utf8(path)));
        /// <summary>Load a song exported with `salt-lang export` (rendered audio, no samples needed).</summary>
        public void LoadRendered(string name, string dir) => Check(salt_music_load_rendered(handle, Utf8(name), Utf8(dir)));
        /// <summary>Free a song's rendered audio (it fades out if playing).</summary>
        public void Unload(string song) => salt_music_unload(handle, Utf8(song));
        /// <summary>Like LoadRendered, but read from disk as it plays (about 100 KB per section and layer in memory).</summary>
        public void LoadStreamed(string name, string dir) => Check(salt_music_load_streamed(handle, Utf8(name), Utf8(dir)));
        /// <summary>Samples played as silence because streaming fell behind (0 when all is well).</summary>
        public ulong Underruns => salt_music_underruns(handle);
        /// <summary>Whether the song has finished rendering (salt_music_is_ready returns 1 or 0, not an error code).</summary>
        public bool IsReady(string song) => salt_music_is_ready(handle, Utf8(song)) == 1;
        public void Play(string song) => Check(salt_music_play(handle, Utf8(song)));
        /// <summary>Switch to "section" or "song/section" and repeat it.</summary>
        public void GoTo(string section, When when = When.NextBar, float fadeSeconds = 0) =>
            Check(salt_music_go_to(handle, Utf8(section), (int)when, fadeSeconds));
        public void Then(string section) => Check(salt_music_then(handle, Utf8(section)));
        public void Stinger(string section, When when = When.NextBeat) => Check(salt_music_stinger(handle, Utf8(section), (int)when));
        /// <summary>0-9; parts tagged `layer N` in the song play when the intensity is N or more.</summary>
        public void SetIntensity(float intensity, float seconds = 2f) => salt_music_set_intensity(handle, intensity, seconds);
        public void SetVolume(float volume) => salt_music_set_volume(handle, volume);
        public void Stop(float fadeSeconds = 1f) => salt_music_stop(handle, fadeSeconds);
        /// <summary>"song/section bar beat", or "" when stopped.</summary>
        public string Status => Text(salt_music_status(handle));

        /// <summary>Fill an interleaved buffer (call from the audio thread). Mono: every channel gets the same signal.</summary>
        public unsafe void Fill(float[] data, int channels)
        {
            if (channels <= 0) throw new ArgumentOutOfRangeException(nameof(channels));
            // The audio thread fills while the game thread may dispose: never free the player under a fill.
            lock (gate)
            {
                if (handle == IntPtr.Zero) { Array.Clear(data, 0, data.Length); return; }
                fixed (float* p = data) salt_music_fill(handle, p, (UIntPtr)(data.Length / channels), (uint)channels);
            }
        }

        public void Dispose()
        {
            lock (gate)
            {
                if (handle != IntPtr.Zero) { salt_music_free(handle); handle = IntPtr.Zero; }
            }
            GC.SuppressFinalize(this);
        }

        ~SaltMusic() { Dispose(); }
    }
}
