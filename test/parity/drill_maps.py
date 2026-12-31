#!/usr/bin/env python3
"""Drill maps in all five formats against KiCad's, byte for byte but for the creation date. A PDF is compared unpacked.

    KICAD_CLI=.../kicad-cli drill_maps.py CLI KICAD_SOURCE [--jobs N] [--formats ps,svg,...]

Every board of KiCad's demos and pcbnew tests. PostScript also with plated and other holes in files of their own.
"""
import os
import re
import subprocess
import sys
import tempfile
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

DATE = re.compile(rb"%%CreationDate: [^\r\n]*|(?<=TF.CreationDate,)[^*]*|(?<=\) date )[\d: -]+|(?<=/CreationDate \(D:)[^)]*"
                  rb"|(?<=<desc>)[^<]*(?=</desc>)|(?<=date )\d{4}[-/]\d\d[-/]\d\d[ T]\d\d:\d\d:\d\d")
STREAM = re.compile(rb"stream\r?\n(.*?)\nendstream", re.S)
FORMATS = {"ps": "ps", "svg": "svg", "dxf": "dxf", "gerberx2": "gbr", "pdf": "pdf"}
MOST = 12_000_000


def plain(data):
    """A PDF with its streams unpacked, without where things are in the file and how long they are."""
    def unpack(m):
        try: return b"stream\n" + zlib.decompressobj().decompress(m[1]) + b"\nendstream"
        except zlib.error: return m[0]
    data = STREAM.sub(unpack, data)
    return re.sub(rb"(?m)^\d{10} \d{5} [nf] *$|(?<=startxref\n)\d+|(?<=/Length )\d+|^\d+(?=\r?\nendobj)", b"", data)


def maps(cli, board, form, extra, out):
    out.mkdir()
    env = {k: v for k, v in os.environ.items() if k != "BLOOD_KICAD_BRIDGE"}
    r = subprocess.run([cli, "pcb", "export", "drill", "--generate-map", "--map-format", form, *extra, "-o", f"{out}/", board],
                       env=env, capture_output=True, timeout=300)
    read = lambda p: plain(p.read_bytes()) if form == "pdf" else p.read_bytes()
    return r.returncode, {p.name: DATE.sub(b"DATE", read(p)) for p in sorted(out.glob(f"*map*.{FORMATS[form]}"))}


def main():
    args = sys.argv[1:]
    jobs = int(args[args.index("--jobs") + 1]) if "--jobs" in args else 4
    forms = args[args.index("--formats") + 1].split(",") if "--formats" in args else list(FORMATS)
    ours, source = args[0], Path(args[1])
    theirs = os.environ["KICAD_CLI"]
    boards = sorted(p for d in ("demos", "qa/data/pcbnew") for p in (source / d).rglob("*.kicad_pcb") if p.stat().st_size < MOST)
    assert boards, source

    def one(job):
        board, form, extra = job
        with tempfile.TemporaryDirectory() as t:
            a, b = maps(theirs, board, form, extra, Path(t, "a")), maps(ours, board, form, extra, Path(t, "b"))
        if a[0] and b[0]: return "refused", ""
        if a == b: return ("same" if a[1] else "none"), ""
        if a[1].keys() != b[1].keys() or a[0] != b[0]: return "differ", f"files {a[0]} {sorted(a[1])} / {b[0]} {sorted(b[1])}"
        for name in a[1]:
            x, y = a[1][name].split(b"\n"), b[1][name].split(b"\n")
            for i, (p, q) in enumerate(zip(x, y)):
                if p != q: return "differ", f"{name}:{i + 1}: {p!r} / {q!r} ({len(x)} and {len(y)} lines)"
        return "differ", "length"

    todo = [(b, f, e) for b in boards for f in forms for e in ([], ["--excellon-separate-th"]) if f == "ps" or not e]
    count = {}
    with ThreadPoolExecutor(jobs) as pool:
        for (board, form, extra), (how, why) in zip(todo, pool.map(one, todo)):
            count[form, how] = count.get((form, how), 0) + 1
            if how == "differ": print(f"DIFFER {board.relative_to(source)} {form} {' '.join(extra)}: {why}")
    for form in forms: print(f"{form}: " + ", ".join(f"{n} {how}" for (f, how), n in sorted(count.items()) if f == form))
    print(f"{len(todo)} runs of {len(boards)} boards")
    return 1 if any(how in ("differ", "none") for _, how in count) or any(not count.get((f, "same")) for f in forms) else 0


sys.exit(main())
