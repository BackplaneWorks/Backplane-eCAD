#!/usr/bin/env python3
"""Libraries, boards and sheets with something behind the end of their first list, cut off or behind a byte order mark, and pads whose `filter_ratio` lacks
its bracket, as some KiCad versions wrote it: upgrade, downgrade, drawings and checks against KiCad.

usage: library_ends.py OURS KICAD [NAME...]

Ours names a list behind the end of a library and stops (exit 2); with --allow-data-loss, which is given here, it goes
on as KiCad does. Exits 1 on any difference in the exit code or the files, ids that KiCad makes up aside.
"""
import os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

ID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
CLOCK = re.compile(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d\S*")
FONT = "(effects (font (size 1 1) (thickness 0.15)))"
HEAD = '(version 20241229) (generator "pcbnew") (generator_version "9.0")'
TAILS = {"plain": "", "bracket": "\n)\n", "list": '\n(pad "9" smd rect)\n)\n', "word": "\nhello\n", "quote": '\n"open\n', "nul": "\0", "marked": "", "cut": ""}


def pads(bare):
    ratio = "filter_ratio 0.9)" if bare else "(filter_ratio 0.9)"
    return "\n".join(f'(pad "{i}" smd rect (at {3 * i} 0) (size 1 1) (layers "F.Cu" "F.Mask") (teardrops (best_length_ratio 0.5) (max_length 1) (best_width_ratio 1) '
                     f'(max_width 2) (curved_edges no){ratio} (enabled yes) (allow_two_segments yes) (prefer_zone_connections yes)) (uuid "00000000-0000-4000-8000-00000000010{i}"))' for i in range(1, 5))


def fields(at=""):
    return "".join(f'(property "{n}" "{v}" (at 0 {y} 0) (layer "{l}") (uuid "00000000-0000-4000-8000-00000000001{i}") {FONT}) ' for i, (n, v, y, l) in enumerate((("Reference", "R1", -3, "F.SilkS"), ("Value", "V", 3, "F.Fab"))))


def footprint(bare): return f'(footprint "Own" {HEAD} (layer "F.Cu") {fields()} (attr smd) {pads(bare)})'


def board(bare):
    return (f'(kicad_pcb {HEAD} (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (5 "F.SilkS" user) (25 "Edge.Cuts" user) (35 "F.Fab" user)) '
            f'(setup (pad_to_mask_clearance 0)) (net 0 "") (net 1 "A") (footprint "L:Own" (layer "F.Cu") (uuid "00000000-0000-4000-8000-000000000001") (at 20 20) {fields()} (attr smd) {pads(bare)})\n'
            '(segment (start 0 0) (end 9 0) (width 0.2) (layer "F.Cu") (net 1) (uuid "00000000-0000-4000-8000-000000000020")))')


def symbols(_):
    return f'(kicad_symbol_lib (version 20211014) (generator kicad_symbol_editor) (symbol "S" (in_bom yes) (on_board yes) (property "Reference" "U" (id 0) (at 0 5 0) {FONT}) (property "Value" "S" (id 1) (at 0 -5 0) {FONT}) (symbol "S_0_1" (rectangle (start -2 2) (end 2 -2) (stroke (width 0)) (fill (type none))))))'


def sheet(_): return '(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") (uuid "00000000-0000-4000-8000-000000000002") (paper "A4") (lib_symbols) (junction (at 50 50) (diameter 0) (color 0 0 0 0) (uuid "00000000-0000-4000-8000-000000000003")) (sheet_instances (path "/" (page "1"))))'


KINDS = {
    "fp": (footprint, "L.pretty/file.kicad_mod", {"upgrade": "--force L.pretty", "export svg": "-o out L.pretty", "downgrade": "--force --target 10.0 -o low L.pretty"}),
    "sym": (symbols, "f.kicad_sym", {"upgrade": "--force f.kicad_sym", "export svg": "-o out f.kicad_sym", "downgrade": "--force --target 10.0 -o @low.kicad_sym @f.kicad_sym"}),
    "pcb": (board, "f.kicad_pcb", {"upgrade": "--force f.kicad_pcb", "drc": "-o out/r f.kicad_pcb", "export pos": "-o out/p f.kicad_pcb", "downgrade": "--force --target 10.0 -o low.kicad_pcb f.kicad_pcb"}),
    "sch": (sheet, "f.kicad_sch", {"upgrade": "--force f.kicad_sch", "erc": "-o out/r f.kicad_sch", "downgrade": "--force --target 10.0 -o low.kicad_sch f.kicad_sch"}),
}


def main():
    ours, kicad = map(os.path.abspath, sys.argv[1:3])
    cases = [(f"{k} {c} {t}{' bare' if b else ''}", k, c, t, b) for k in KINDS for c in KINDS[k][2] for t in TAILS for b in (False, True) if not b or k in ("fp", "pcb")]
    if sys.argv[3:]: cases = [c for c in cases if any(n in c[0] for n in sys.argv[3:])]
    work = tempfile.mkdtemp(prefix="ends-")

    def one(n):
        name, kind, command, tail, bare = cases[n]
        make, file, commands = KINDS[kind]
        got = []
        for tool in (ours, kicad):
            d = os.path.join(work, f"{n}", "o" if tool == ours else "k")
            os.makedirs(os.path.join(d, "out")); os.makedirs(os.path.dirname(os.path.join(d, file)), exist_ok=True)
            source = make(bare)
            # A byte order mark, and a file that ends too early: KiCad opens neither.
            if tail == "marked": source = "\ufeff" + source
            if tail == "cut": source = source[:-1]
            open(os.path.join(d, file), "w").write(source + TAILS[tail])
            # KiCad's `sym downgrade` finds nothing in a library by a relative path.
            args = [tool, kind, *command.split(), *(a.replace("@", d + "/") for a in commands[command].split())]
            if tool == ours and command == "upgrade" and tail == "list": args.append("--allow-data-loss")
            r = subprocess.run(args, cwd=d, capture_output=True, timeout=120, env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"))
            texts = {}
            for root, _, names in os.walk(d):
                for f in names:
                    text = open(os.path.join(root, f), errors="replace").read()
                    texts[os.path.relpath(os.path.join(root, f), d)] = CLOCK.sub("", ID.sub(lambda m: m[0] if m[0] in source else "NEW", text))
            got.append((r.returncode, texts, (r.stdout + r.stderr).decode("utf8", "replace").strip()[-160:]))
        o, k = got
        bad = ([f"exit {o[0]}, KiCad {k[0]}: {o[2]}"] if o[0] != k[0] else []) + [f for f in sorted(set(o[1]) | set(k[1])) if o[1].get(f) != k[1].get(f)]
        return name, bad

    with ThreadPoolExecutor(6) as pool: rows = list(pool.map(one, range(len(cases))))
    shutil.rmtree(work)
    for name, bad in rows:
        if bad: print(f"differs: {name}: {'; '.join(bad)}")
    print(f"{sum(not b for _, b in rows)} of {len(rows)} the same")
    return any(b for _, b in rows)


if __name__ == "__main__":
    sys.exit(main())
