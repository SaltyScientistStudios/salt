#!/usr/bin/env python3
"""Assemble the playground site (GitHub Pages) into a folder:

    cargo build --lib --release --target wasm32-unknown-unknown --no-default-features
    python3 site/build.py target/wasm32-unknown-unknown/release/salt.wasm _site

The songs are examples/songs/*.slt plus the hello song from the README; each one's title and
description come from its first comment line ("// Title: what it is").
"""
import json, pathlib, re, shutil, sys

root = pathlib.Path(__file__).resolve().parent.parent
wasm, out = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
shutil.rmtree(out, ignore_errors=True)
(out / "songs").mkdir(parents=True)
shutil.copy(root / "site/index.html", out)
for name in ("salt-music.js", "salt-worker.js"):
    shutil.copy(root / "bindings/web" / name, out)
shutil.copy(wasm, out / "salt.wasm")

readme = (root / "README.md").read_text()
hello = re.search(r"```salt\n(.*?)```", readme, re.S).group(1)
(out / "songs/hello.slt").write_text(hello)
songs = [{"file": "hello.slt", "title": "hello.slt", "about": "the song from the README"}]
first = ["theme_adventure", "theme_battle_snes", "theme_village", "chiptune_megabolt_stage"]
paths = sorted((root / "examples/songs").glob("*.slt"),
               key=lambda p: (first.index(p.stem) if p.stem in first else len(first), p.stem))
for path in paths:
    shutil.copy(path, out / "songs")
    lines = path.read_text().splitlines()
    start = next(i for i, l in enumerate(lines) if l.startswith("//"))
    comment = ""
    for l in lines[start:]:
        if not l.startswith("//"):
            break
        comment += " " + l[2:].strip()
    title, _, about = comment.strip().partition(": ")
    about = re.split(r"(?<=[a-z0-9)])\. ", about)[0].rstrip(".")
    about = re.sub(r" \(`[^`]*`\)|, free samples only|, on the free .*", "", about)
    songs.append({"file": path.name, "title": title, "about": about})
(out / "songs/songs.json").write_text(json.dumps(songs, indent=1))
(out / ".nojekyll").write_text("")
print(f"{out}: {len(songs)} songs")
