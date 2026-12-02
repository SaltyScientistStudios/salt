#!/bin/sh
# Download the free sample libraries salt songs can use, OUTSIDE this repository.
# Nothing here is bundled with salt: songs fall back to built-in sounds without them.
#
#   sh scripts/fetch-samples.sh            # into ~/Music/salt-samples
#   SALT_SAMPLES=/some/dir sh scripts/fetch-samples.sh
#
# Libraries (about 5.5 GB in total):
#   VSCO 2 Community Edition 1.1.0     Versilian Studios        CC0 1.0           3.2 GB
#     https://github.com/sgossner/VSCO-2-CE
#   Salamander Grand Piano v3 (SFZ)    Alexander Holm           CC BY 3.0         0.75 GB
#     https://github.com/sfzinstruments/SalamanderGrandPiano
#   Sonatina Symphonic Orchestra 4.0   Mattias Westlund, Peter Eastman
#                                                               CC Sampling Plus 1.0  1.5 GB
#     https://github.com/peastman/sso
set -eu

DEST="${SALT_SAMPLES:-$HOME/Music/salt-samples}"
mkdir -p "$DEST"

fetch() {
    name="$1"; repo="$2"; ref="$3"
    if [ -f "$DEST/$name/.salt-fetched" ] || [ -d "$DEST/$name/.git" ]; then
        echo "== $name: already downloaded ($DEST/$name)"
        return
    fi
    echo "== $name: downloading $repo ($ref)"
    git clone --depth 1 --branch "$ref" "https://github.com/$repo.git" "$DEST/$name"
    # Keep only the samples: the git history would double the disk space.
    rm -rf "$DEST/$name/.git"
    echo "$repo $ref" > "$DEST/$name/.salt-fetched"
}

fetch VSCO-2-CE         sgossner/VSCO-2-CE               1.1.0
fetch SalamanderGrandPiano sfzinstruments/SalamanderGrandPiano master
fetch Sonatina          peastman/sso                     v4.0

cat > "$DEST/SOURCES.md" <<'EOF'
# Sample libraries used by salt songs

These are downloaded by `scripts/fetch-samples.sh` and are not part of salt.

| Library | Author | License | Source |
| --- | --- | --- | --- |
| VSCO 2 Community Edition 1.1.0 | Versilian Studios | CC0 1.0 | https://github.com/sgossner/VSCO-2-CE |
| Salamander Grand Piano v3 | Alexander Holm | CC BY 3.0 | https://github.com/sfzinstruments/SalamanderGrandPiano |
| Sonatina Symphonic Orchestra 4.0 | Mattias Westlund, Peter Eastman | CC Sampling Plus 1.0 | https://github.com/peastman/sso |

Attribution: music rendered with the Salamander Grand Piano should credit
"Salamander Grand Piano by Alexander Holm (CC BY 3.0)".
EOF
echo "== done: $DEST"
du -sh "$DEST"/* 2>/dev/null || true
