// Unity component: add it to a GameObject with an AudioSource (no clip needed).
// Requires "Allow unsafe code" in Player Settings. Put the native library in Assets/Plugins.
//
// salt reads songs and samples as real files. StreamingAssets is a plain folder on
// desktop and iOS; on Android and WebGL it is packed inside the build, so copy the songs
// (and their samples, or an export from `salt-lang export`) to
// Application.persistentDataPath first, or load the text yourself with Music.Load.
// Unity calls OnAudioFilterRead on its audio thread; salt's music is mono, so every
// channel gets the same signal.
#if UNITY_5_3_OR_NEWER
using UnityEngine;

namespace Salt
{
    [RequireComponent(typeof(AudioSource))]
    public class SaltMusicPlayer : MonoBehaviour
    {
        [Tooltip("Songs to load: .slt files under StreamingAssets")]
        public string[] songFiles = { "school.slt" };
        public string playOnStart = "school";

        public SaltMusic Music { get; private set; }

        void Awake()
        {
            Music = new SaltMusic(AudioSettings.outputSampleRate);
            foreach (var file in songFiles)
            {
                var path = System.IO.Path.Combine(Application.streamingAssetsPath, file);
                try { Music.LoadFile(System.IO.Path.GetFileNameWithoutExtension(file), path); }
                catch (SaltException e) { Debug.LogError($"salt: {file}\n{e.Message}"); }
            }
            if (!string.IsNullOrEmpty(playOnStart)) Music.Play(playOnStart);
            GetComponent<AudioSource>().Play();
        }

        // Unity's audio thread asks for samples here.
        void OnAudioFilterRead(float[] data, int channels) => Music?.Fill(data, channels);

        void OnDestroy() => Music?.Dispose();
    }
}
#endif
