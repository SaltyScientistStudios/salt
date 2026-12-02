#!/usr/bin/env python3
"""Encode a rendered song to Ogg Vorbis for a game to ship, keeping its loop seamless.

    salt-lang render song.slt -o song.wav --loop
    python3 scripts/encode-ogg.py song.wav song.ogg

A rendered loop is about 10 MB a minute as a WAV; as Ogg Vorbis at the quality here
(about 160 kbit/s) it is about a tenth of that, and every game engine plays it (Bevy's
default `vorbis` feature, Unity, Godot). Vorbis keeps the exact length (the end of the
stream says where the last sample is), so the end still runs straight into the start:
the script reads the file back to check it is as long as the WAV, and prints how hard
the step from the last frame to the first is beside an ordinary one. (MP3 pads the
start and end with silence, which is heard as a gap at the seam: use Ogg for loops.)

Needs the Python package soundfile, which brings libsndfile and its Vorbis encoder;
in a venv of its own:

    python3 -m venv /tmp/salt-ogg && /tmp/salt-ogg/bin/pip install soundfile
    /tmp/salt-ogg/bin/python scripts/encode-ogg.py song.wav song.ogg

"""

import sys

import numpy as np
import soundfile as sf

# 0 is the best Vorbis makes, 1 the smallest; 0.4 is about 160 kbit/s.
COMPRESSION = 0.4


def main(source: str, out: str) -> None:
    data, rate = sf.read(source, dtype="float32", always_2d=True)
    # (written a block at a time: libsndfile 1.2.2 crashed writing 163 s at once)
    with sf.SoundFile(out, "w", rate, data.shape[1], format="OGG", subtype="VORBIS", compression_level=COMPRESSION) as f:
        for i in range(0, len(data), 4096):
            f.write(data[i : i + 4096])
    back, _ = sf.read(out, dtype="float32", always_2d=True)
    assert len(back) == len(data), f"{len(back)} frames back for {len(data)}: the loop would not be the same length"
    step = float(np.abs(np.diff(back, axis=0)).mean())
    seam = float(np.abs(back[0] - back[-1]).mean())
    print(f"{out}: {len(back) / rate:.1f} s, {len(back)} frames; the step from end to start {seam:.4f}, an ordinary step {step:.4f}")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(sys.argv[1], sys.argv[2])
