// Godot 4 (.NET) node: streams salt music through an AudioStreamGenerator.
// Add it to the scene, set SongFile, and call Music.GoTo(...) from game code.
//
// salt reads songs and samples as real files. A res:// path is one only while running
// from the editor: in an exported build res:// lives inside the .pck, and the native
// library cannot open it. For exported games, set SongFile to a user:// path (copy the
// .slt file and its samples there on first run, e.g. with FileAccess) or to an absolute
// path of a folder shipped next to the executable, or load the text yourself and call
// Music.Load(name, source, baseDir). Shipping rendered audio from `salt-lang export`
// (Music.LoadStreamed) works the same way: the export folder must be on disk.
// The music is mono: the node pushes the same value to both channels.
#if GODOT
using Godot;

namespace Salt
{
    public partial class SaltMusicNode : AudioStreamPlayer
    {
        // res:// works in the editor only; use user:// or an absolute path in exported builds (see above).
        [Export] public string SongFile = "res://music/school.slt";
        [Export] public string SongName = "school";

        public SaltMusic Music { get; private set; }
        AudioStreamGeneratorPlayback playback;
        float[] buffer = new float[0];

        public override void _Ready()
        {
            var generator = new AudioStreamGenerator { MixRate = AudioServer.GetMixRate(), BufferLength = 0.1f };
            Stream = generator;
            Music = new SaltMusic((int)generator.MixRate);
            Music.LoadFile(SongName, ProjectSettings.GlobalizePath(SongFile));
            Music.Play(SongName);
            Play();
            playback = (AudioStreamGeneratorPlayback)GetStreamPlayback();
        }

        public override void _Process(double delta)
        {
            int frames = playback.GetFramesAvailable();
            if (frames <= 0) return;
            if (buffer.Length != frames) buffer = new float[frames];
            Music.Fill(buffer, 1);
            for (int i = 0; i < frames; i++) playback.PushFrame(new Vector2(buffer[i], buffer[i]));
        }

        public override void _ExitTree() => Music?.Dispose();
    }
}
#endif
