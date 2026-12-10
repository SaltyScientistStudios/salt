"""Make a README card for a rendered salt song: piano roll from the MIDI export,
waveform strip from the WAV, title and a play button. The cards in docs/media were made with:

    salt-lang render song.slt -o song.wav --no-samples
    salt-lang score song.slt -o song.mid --no-samples
    python3 scripts/readme-card.py song.mid song.wav docs/media/name.png "Title" "subtitle"
    ffmpeg -i song.wav -codec:a libmp3lame -b:a 128k docs/media/name.mp3

Needs the mido, numpy, soundfile and matplotlib Python packages.
"""
import sys
import mido
import numpy as np
import soundfile as sf
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.patches import Rectangle, Circle, Polygon, FancyBboxPatch

mid, wav, out, title, sub = sys.argv[1:6]
PALETTE = ["#7dd3fc", "#f9a8d4", "#fcd34d", "#86efac", "#c4b5fd", "#fdba74", "#5eead4", "#f87171"]
BG, FG, DIM = "#0f1419", "#e6edf3", "#8b949e"

m = mido.MidiFile(mid)
tracks = []  # (name, is_drum, [(start_s, end_s, pitch, vel)])
for t in m.tracks:
    notes, on, now, tempo_map = [], {}, 0, None
    abs_ticks = 0
    for msg in t:
        abs_ticks += msg.time
        if msg.type == "note_on" and msg.velocity > 0:
            on[(msg.channel, msg.note)] = (abs_ticks, msg.velocity, msg.channel)
        elif msg.type in ("note_off", "note_on"):
            k = (msg.channel, msg.note)
            if k in on:
                s, v, ch = on.pop(k)
                notes.append((s, abs_ticks, msg.note, v, ch))
    if notes:
        tracks.append((t.name, notes[0][4] == 9, notes))

# ticks -> seconds through the tempo map (first track)
tempos = [(0, 500000)]
tick = 0
for msg in m.tracks[0]:
    tick += msg.time
    if msg.type == "set_tempo":
        tempos.append((tick, msg.tempo))
tempos.sort()
def secs(t):
    s, last_t, last_tempo = 0.0, 0, tempos[0][1]
    for tt, tp in tempos[1:]:
        if tt >= t:
            break
        s += (tt - last_t) * last_tempo / m.ticks_per_beat / 1e6
        last_t, last_tempo = tt, tp
    return s + (t - last_t) * last_tempo / m.ticks_per_beat / 1e6

audio, rate = sf.read(wav)
if audio.ndim > 1:
    audio = audio.mean(axis=1)
dur = len(audio) / rate

fig = plt.figure(figsize=(8, 3.6), dpi=200, facecolor=BG)
ax = fig.add_axes([0, 0, 1, 1]); ax.set_xlim(0, 1); ax.set_ylim(0, 1); ax.axis("off")
ax.add_patch(FancyBboxPatch((0.004, 0.01), 0.992, 0.98, boxstyle="round,pad=0,rounding_size=0.03",
                            fc="#161b22", ec="#30363d", lw=1.2, mutation_aspect=8 / 3.6))

# piano roll
roll = fig.add_axes([0.03, 0.30, 0.94, 0.48]); roll.set_facecolor("#161b22"); roll.axis("off")
pitched = [tr for tr in tracks if not tr[1]]
allp = [n[2] for tr in pitched for n in tr[2]]
lo, hi = (min(allp) - 1, max(allp) + 1) if allp else (40, 80)
for i, (name, drum, notes) in enumerate(pitched):
    c = PALETTE[i % len(PALETTE)]
    for s, e, p, v, ch in notes:
        a, b = secs(s), secs(e)
        roll.add_patch(Rectangle((a, p - 0.4), max(b - a, dur / 900), 0.8, fc=c, ec="none",
                                 alpha=0.45 + 0.55 * v / 127))
roll.set_xlim(0, dur); roll.set_ylim(lo, hi)

# drums as ticks, waveform underneath
wf = fig.add_axes([0.03, 0.06, 0.94, 0.20]); wf.set_facecolor("#161b22"); wf.axis("off")
n = 900
env = np.array([np.abs(c).max() for c in np.array_split(audio, n)])
xs = np.linspace(0, dur, n)
wf.fill_between(xs, -env, env, color="#3b82f6", alpha=0.55, lw=0)
for name, drum, notes in tracks:
    if drum:
        hits = sorted(set(round(secs(s), 2) for s, *_ in notes))
        wf.vlines(hits, -1.05, -0.92, color=DIM, lw=0.3, alpha=0.6)
wf.set_xlim(0, dur); wf.set_ylim(-1.08, 1.05)

# title, subtitle, play button, legend
fig.text(0.115, 0.885, title, color=FG, fontsize=15, fontweight="bold", va="center")
fig.text(0.115, 0.805, sub, color=DIM, fontsize=9, va="center")
pb = fig.add_axes([0.03, 0.78, 0.07, 0.07 * 8 / 3.6 * 1.0]); pb.axis("off"); pb.set_xlim(0, 1); pb.set_ylim(0, 1)
pb.add_patch(Circle((0.5, 0.5), 0.48, fc="#3b82f6", ec="none"))
pb.add_patch(Polygon([(0.38, 0.28), (0.38, 0.72), (0.74, 0.5)], fc="white", ec="none"))
x = 0.97
labels = [(tr[0].rstrip("_"), PALETTE[i % len(PALETTE)]) for i, tr in enumerate(pitched)]
for name, c in reversed(labels[:6]):
    t = fig.text(x, 0.885, name, color=c, fontsize=8, ha="right", va="center", family="monospace")
    fig.canvas.draw()
    bb = t.get_window_extent().transformed(fig.transFigure.inverted())
    x = bb.x0 - 0.015
mm, ss = divmod(int(round(dur)), 60)
fig.text(0.97, 0.805, f"{mm}:{ss:02d}", color=DIM, fontsize=9, ha="right", va="center", family="monospace")
fig.savefig(out, facecolor=BG)
