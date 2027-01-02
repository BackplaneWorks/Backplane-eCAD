#!/usr/bin/env python3
"""Makes libraries of other programs for foreign_library_diff.py out of KiCad's own test designs, whole, changed and damaged.
usage: more_libraries.py FOLDER [COPIES] [SEED]   then: foreign_library_diff.py CLI FOLDER
old KiCad footprints (.mod, .emp): the footprints of every board from before KiCad 4, as they stand there and put back to zero."""
import os, random, re, sys
from pathlib import Path

OUT = Path(sys.argv[1]); COPIES = int((sys.argv[2:] or ["4"])[0]); SEED = int((sys.argv[3:] or ["1"])[0])
SRC = Path(os.environ.get("KICAD_SRC") or Path(__file__).resolve().parents[2] / ".ref/Backplane_KiCad")
WORDS = [b"", b"0", b"-1", b"1", b"99999999999", b"0.5", b"~", b"\"", b"15", b"21", b"28", b"N", b"I", b"e5", b"-32768", b"0x10", b"\xe9"]


def damaged(data, rng):
    """One to four changes: a word, a line lost or doubled, a byte, the end cut off."""
    for _ in range(rng.randint(1, 4)):
        lines = data.split(b"\n")
        n = rng.randrange(len(lines))
        how = rng.randrange(6)
        if how < 2:
            words = lines[n].split(b" ")
            words[rng.randrange(len(words))] = rng.choice(WORDS)
            lines[n] = b" ".join(words)
        elif how == 2: del lines[n]
        elif how == 3: lines.insert(n, lines[rng.randrange(len(lines))])
        elif how == 4 and rng.random() < .3: lines = lines[:n]
        elif lines[n]: k = rng.randrange(len(lines[n])); lines[n] = lines[n][:k] + bytes([rng.randrange(256)]) + lines[n][k + 1:]
        data = b"\n".join(lines) or b"\n"
    return data


def old_kicad(rng):
    boards = sorted(p for p in SRC.rglob("*.brd") if p.read_bytes()[:12] == b"PCBNEW-BOARD")
    for p in boards:
        data = p.read_bytes(); parts = re.findall(rb"^\$MODULE .*?^\$EndMODULE[^\n]*\n", data, re.M | re.S); mm = b"Units mm\n" if re.search(rb"^Units mm", data, re.M) else b""
        names = b"".join(x[8:x.index(b"\n")] + b"\n" for x in parts)
        for home in (False, True):
            body = b"".join(re.sub(rb"^Po \S+ \S+ \S+ \d+ ", b"Po 0 0 0 15 ", x, count=1, flags=re.M) if home else x for x in parts)
            lib = b"PCBNEW-LibModule-V1  Sun 01 Jan 2012 00:00:00\n# encoding utf-8\n" + mm + b"$INDEX\n" + names + b"$EndINDEX\n" + body + b"$EndLIBRARY\n"
            yield f"{p.parent.name}-{p.stem}{'-home' if home else ''}".replace(" ", "_"), lib
            # Each damaged copy has a few of the parts, or most would end at the first fault.
            for i in range(COPIES):
                some = b"".join(re.findall(rb"^\$MODULE .*?^\$EndMODULE[^\n]*\n", body, re.M | re.S)[k] for k in rng.sample(range(len(parts)), min(2, len(parts))))
                yield f"{p.parent.name}-{p.stem}{'-home' if home else ''}-{i}".replace(" ", "_"), damaged(b"PCBNEW-LibModule-V1\n" + mm + b"$INDEX\nA\n$EndINDEX\n" + some + b"$EndLIBRARY\n", rng)


if __name__ == "__main__":
    rng = random.Random(SEED); OUT.mkdir(parents=True, exist_ok=True); n = 0
    for name, data in old_kicad(rng):
        n += 1; (OUT / f"{name}.{'emp' if n % 7 == 0 else 'mod'}").write_bytes(data)
    print(n, "libraries in", OUT)
