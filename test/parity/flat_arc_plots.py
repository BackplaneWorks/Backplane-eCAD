#!/usr/bin/env python3
"""Arcs so flat that their centre is a metre or more away on a board, or a hundred metres on a sheet, plotted by kicad-cli and by ours.
KiCad draws those within its range of numbers as arcs and the others as lines.

    flat_arc_plots.py OURS KICAD [SEEDS] [SEED] [--show]

Each seed is a board (drawings, tracks and a footprint, as Gerber, SVG, DXF and PDF) and a sheet with a symbol, some with pins that count as one number (SVG, DXF and PDF), by exit
code and the whole file but for its dates. PDF is compared with its streams unpacked. The bridge is off.
On boards the arcs stay below 1.07 m: larger ones KiCad draws up to metres away from where they are, and ours in their place. FAR_BOARDS=1 takes
those as well, to look at the difference."""
import concurrent.futures as cf, difflib, os, random, re, subprocess, sys, tempfile, zlib
from pathlib import Path

WORDS = [a for a in sys.argv[1:] if a != "--show"]
OURS, KICAD = map(os.path.abspath, WORDS[:2])
SEEDS, SEED = int(WORDS[2]) if len(WORDS) > 2 else 6, int(WORDS[3]) if len(WORDS) > 3 else 1
SHOW = "--show" in sys.argv
FAR_BOARDS = os.environ.get("FAR_BOARDS") == "1"


def arcs(r, count, places, width, room, far=True):
    """Points of arcs whose centres are 0.3 to 4 thousand million units away, and a few more bent or straight ones."""
    for _ in range(count):
        w = r.randrange(width // 4, width) // 2 * 2
        away = r.choice([r.uniform(0.3e9, 1.05e9), 1e7, 1e18] + ([r.uniform(1.0e9, 2.3e9)] * 3 if far else []))
        bend = round(w * w / 8 / away) * r.choice([-1, 1])
        x, y = (r.randrange(room // 10, room) for _ in "xy")
        points = [(x, y), (x + w // 2, y + bend), (x + w, y)]
        if r.random() < .5: points = [(b, a) for a, b in points]
        if r.random() < .5: points.reverse()
        text = lambda v: f"{'-' if v < 0 else ''}{abs(v) // 10**places}.{abs(v) % 10**places:0{places}d}"
        yield " ".join(f"({n} {text(a)} {text(b)})" for n, (a, b) in zip(("start", "mid", "end"), points))


def uid(n): return f'(uuid "00000000-0000-4000-8000-{n:012d}")'


def board(r):
    n, rows = iter(range(1, 999)), []
    for a in arcs(r, 30, 6, 100_000_000, 90_000_000, FAR_BOARDS): rows.append(f'(gr_arc {a} (stroke (width 0.2) (type {r.choice(["solid", "solid", "dash"])})) (layer "F.Cu") {uid(next(n))})')
    for a in arcs(r, 30, 6, 100_000_000, 90_000_000, FAR_BOARDS): rows.append(f'(arc {a} (width 0.2) (layer "F.Cu") (net "A") {uid(next(n))})')
    inside = "\n".join(f'(fp_arc {a} (stroke (width 0.2) (type solid)) (layer "F.Cu") {uid(next(n))})' for a in arcs(r, 20, 6, 100_000_000, 90_000_000, FAR_BOARDS))
    return f'''(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6) (legacy_teardrops no)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
(footprint "L:P" (layer "F.Cu") {uid(998)} (at 20 20 {r.choice([0, 90, 30])}) {inside} (embedded_fonts no))
{chr(10).join(rows)} (embedded_fonts no))'''


def sheet(r):
    pins = "".join(f'(pin passive line (at {r.randint(-60, 60)} {y} 0) (length 2.54) (name "n{y}" (effects (font (size 1.27 1.27)))) (number "{r.choice(["", "0", "00"])}{r.randint(1, 6)}" (effects (font (size 1.27 1.27)))))' for y in r.sample(range(-60, 60), r.choice([0, 8, 24])))
    look = lambda: f'(stroke (width 0.2) (type {r.choice(["default", "default", "dash"])})) (fill (type {r.choice(["none", "none", "background"])}))'
    outside = "\n".join(f"(arc {a} {look()} {uid(n)})" for n, a in enumerate(arcs(r, 40, 4, 1_500_000, 1_000_000), 1))
    inside = "\n".join(f"(arc {a} {look()})" for a in arcs(r, 20, 4, 1_500_000, 1_000_000))
    field = lambda name, value: f'(property "{name}" "{value}" (at 9 9 0) (effects (font (size 1.27 1.27))))'
    fields = f'{field("Reference", "U1")} {field("Value", "A")} {field("Footprint", "")} {field("Datasheet", "")}'
    return f'''(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") {uid(900)} (paper "A3")
(lib_symbols (symbol "L:A" (in_bom yes) (on_board yes) {fields} (symbol "A_0_1" {inside}) (symbol "A_1_1" {pins})))
{outside}
(symbol (lib_id "L:A") (at 50 200 {r.choice([0, 90, 180])}) (unit 1) (in_bom yes) (on_board yes) (dnp no) {uid(901)} {fields} (instances (project "a" (path "/{uid(900)[7:-2]}" (reference "U1") (unit 1)))))
(sheet_instances (path "/" (page "1"))))'''


JOBS = [("board", ["pcb", "export", "gerbers", "--layers", "F.Cu"], ""), ("board", ["pcb", "export", "svg", "--layers", "F.Cu", "--mode-single"], "svg"), ("board", ["pcb", "export", "dxf", "--layers", "F.Cu"], "dxf"),
        ("board", ["pcb", "export", "pdf", "--layers", "F.Cu", "--mode-single"], "pdf"), ("sheet", ["sch", "export", "svg"], ""), ("sheet", ["sch", "export", "dxf"], ""), ("sheet", ["sch", "export", "pdf"], "pdf")]


def unpacked(data):
    if not data.startswith(b"%PDF"): return data.decode("utf-8", "replace")
    parts = []
    for m in re.finditer(rb"stream\r?\n(.*?)endstream", data, re.S):
        try: parts.append(zlib.decompress(m[1]).decode("latin-1"))
        except zlib.error: pass
    # Each letter shape is an object of its own, in any order.
    return "\n".join(sorted(map(drawn, parts)))


def drawn(part):
    """Colour, width and dash count where something is drawn with them, not how often they are set."""
    out, look = [], {"RG": "", "w": "", "d": "[] 0 d"}
    for line in part.split("\n"):
        kind = line.split(" ")[-1]
        if kind in look: look[kind] = line
        elif kind != "gs": out.append(f"{line} {' '.join(look.values()) if kind in ('S', 'f', 'b', 'B', 'f*', 'b*') else ''}".strip())
    return "\n".join(x for x in out if x)


def made(cli, words, kind, source, place):
    out = Path(tempfile.mkdtemp(dir=place))
    target = out / f"a.{kind}" if kind else out
    env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")} | {"BLOOD_KICAD_NO_BRIDGE": "1"}
    code = subprocess.run([cli, *words, "-o", str(target), str(source)], cwd=place, env=env, capture_output=True, timeout=90).returncode
    text = "\n".join(unpacked(f.read_bytes()) for f in sorted(out.rglob("*")) if f.is_file())
    return code, re.sub(r"\d{4}[-/]\d\d[-/]\d\d[T ]\d\d:\d\d:\d\d\S*", "DATE", text).split("\n")


def one(job):
    seed, kind, words, form, place = job
    source = Path(place) / f"{seed}.kicad_{'pcb' if kind == 'board' else 'sch'}"
    a, b = (made(c, words, form, source, place) for c in (OURS, KICAD))
    lines = [x for x in difflib.unified_diff(a[1], b[1], lineterm="", n=0) if not x.startswith(("---", "+++", "@@"))]
    return a == b, sum(map(len, b[1])), f"{' '.join(words[:3])} {seed}: ours {a[0]}, KiCad {b[0]}, {len(lines)} lines " + " ~ ".join(lines)[:500]


def main():
    with tempfile.TemporaryDirectory(prefix="fap-", dir=os.environ.get("BP_TMP")) as place:
        for s in range(SEED, SEED + SEEDS):
            (Path(place) / f"{s}.kicad_pcb").write_text(board(random.Random(s)))
            (Path(place) / f"{s}.kicad_sch").write_text(sheet(random.Random(s)))
        with cf.ThreadPoolExecutor(int(os.environ.get("SURVEY_JOBS", 4))) as pool:
            done = list(pool.map(one, [(s, *j, place) for s in range(SEED, SEED + SEEDS) for j in JOBS]))
    for same, size, line in done:
        if not same or SHOW: print("same   " if same else "DIFFERS", line)
        if size < 2000: print("SMALL  ", size, line)
    print(f"{sum(d[0] for d in done)} same of {len(done)}")
    sys.exit(not all(d[0] for d in done))


if __name__ == "__main__":
    main()
