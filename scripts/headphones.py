#!/usr/bin/env python3
"""Rebuild crates/core/assets/headphones.tsv.gz from AutoEq's recommended results.

    python3 scripts/headphones.py

Clones https://github.com/jaakkopasanen/AutoEq (MIT, see THIRD-PARTY-NOTICES.md) without its file
contents, a few MB, then fetches the one small file it needs for each headphone. A line is the
headphone's name, a tab, and its filters as `Hz,gain x 10,Q x 100`, the shelves marked `l` and `h`.
"""

import gzip
import re
import subprocess
import tempfile
import unicodedata
from pathlib import Path
from urllib.parse import unquote

REPO = "https://github.com/jaakkopasanen/AutoEq.git"
OUT = Path(__file__).parent.parent / "crates/core/assets/headphones.tsv.gz"
KINDS = {"LSC": "l", "PK": "", "HSC": "h"}
FILTER = re.compile(r"Filter \d+: ON (\w+) Fc ([\d.]+) Hz Gain ([-\d.]+) dB Q ([\d.]+)")


def main():
    with tempfile.TemporaryDirectory() as dir:

        def git(*args, stdin=None):
            return subprocess.run(
                ["git", "-C", dir, *args], input=stdin, stdout=subprocess.PIPE, check=True
            ).stdout

        git("clone", "-q", "--depth=1", "--filter=blob:none", "--no-checkout", REPO, ".")
        # The list and the tree spell accents differently.
        nfc = lambda s: unicodedata.normalize("NFC", s)
        blobs = {}
        for entry in git("ls-tree", "-r", "-z", "HEAD").split(b"\0")[:-1]:
            meta, path = entry.split(b"\t", 1)
            blobs[nfc(path.decode())] = meta.split()[2].decode()
        wanted = {}
        for line in git("show", "HEAD:results/README.md").decode().splitlines():
            if m := re.match(r"- \[.*\]\(\./(.*)\)\s*$", line):
                path = nfc(unquote(m[1]))
                name = path.rsplit("/", 1)[1]
                blob = blobs.get(f"results/{path}/{name} ParametricEQ.txt")
                if blob:
                    wanted.setdefault(name, blob)
                else:
                    print("no filters for", name)
        ids = "".join(f"{b}\n" for b in sorted(set(wanted.values()))).encode()
        # All at once: git would otherwise fetch them one by one.
        git(
            *("-c", "fetch.negotiationAlgorithm=noop", "fetch", "-q", "origin", "--no-tags"),
            *("--no-write-fetch-head", "--filter=blob:none", "--stdin"),
            stdin=ids,
        )
        rows = []
        for name, blob in sorted(wanted.items(), key=lambda w: w[0].casefold()):
            found = FILTER.findall(git("cat-file", "blob", blob).decode())
            assert found, name
            bands = (
                f"{KINDS[k]}{float(hz):.0f},{float(gain) * 10:.0f},{float(q) * 100:.0f}"
                for k, hz, gain, q in found
            )
            rows.append(f"{name}\t{' '.join(bands)}\n")
    OUT.parent.mkdir(exist_ok=True)
    # No time in the header, so the same data gives the same file.
    OUT.write_bytes(gzip.compress("".join(rows).encode(), 9, mtime=0))
    print(len(rows), "headphones,", OUT.stat().st_size, "bytes")


if __name__ == "__main__":
    main()
