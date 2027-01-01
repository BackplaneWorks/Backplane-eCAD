#!/usr/bin/env python3
"""Library symbols with words KiCad does not take as they stand, against kicad-cli: alternates, fields and parents without
a name, units by another name. Then symbols with pins that count as one number (1 and 01) and with arcs that have no bend, where the
order is what KiCad's sorting leaves.

    symbol_words.py OURS KICAD [--show]

Two symbols, changed in one way per case, and 40 random ones, through sym upgrade and sym downgrade to 10.0 and 9.0, by exit code and the whole
file. KiCad 17.5 writes an empty library from a relative path, so all paths are absolute here. The bridge is off."""
import concurrent.futures as cf, difflib, os, random, re, subprocess, sys, tempfile
from pathlib import Path

OURS, KICAD = map(os.path.abspath, [a for a in sys.argv[1:] if a != "--show"][:2])
SHOW = "--show" in sys.argv
FX = "(effects (font (size 1.27 1.27)))"
field = lambda name, value: f'(property "{name}" "{value}" (at 0 1 0) (show_name no) (do_not_autoplace no) {FX})'
ALT = '(alternate "alt" input line)'
PLAIN = f"""(kicad_symbol_lib (version 20261130) (generator "kicad_symbol_editor") (generator_version "10.99")
 (symbol "A" (pin_names (offset 1)) (exclude_from_sim no) (in_bom yes) (on_board yes) {field("Reference", "U")} {field("Value", "A")} {field("Maker", "who")}
  (symbol "A_1_1" (unit_name "first") (text "t" (at 1 1 0) {FX}) (pin passive line (at 0 0 0) (length 2.54) (name "N" {FX}) (number "1" {FX}) {ALT})) (embedded_fonts no))
 (symbol "B" (extends "A") {field("Reference", "U")} {field("Value", "B")} (embedded_fonts no)))
"""


def put(a, b, text=PLAIN):
    assert a in text, a
    return text.replace(a, b, 1)


CASES = {
    "plain": PLAIN, "alternate": put(ALT, '(alternate "" input line)'), "alternate of two": put(ALT, '(alternate "" input line) (alternate "x" output line)'),
    "two alternates": put(ALT, '(alternate "" input line) (alternate "" output line)'), "parent": put('(extends "A")', '(extends "")'),
    "parent, more fields": put('(extends "A")', '(extends "") ' + field("Datasheet", "q")), "symbol": put('(symbol "B"', '(symbol ""'), "symbol of its own": put('(symbol "B" (extends "A")', '(symbol ""'),
    "field": put('"Maker"', '""'), "field of the second": put('"Value" "B"', '"" "B"'), "unit": put('"A_1_1"', '"zz"'), "unit no number": put('"A_1_1"', '"A_x_1"'), "unit two numbers": put('"A_1_1"', '"A_1"'),
    "unit three numbers": put('"A_1_1"', '"A_1_1_1"'), "unit empty": put('"A_1_1"', '""'), "name with a stroke": PLAIN.replace('"A"', '"A{slash}C"').replace('"A_1_1"', '"A{slash}C_1_1"'), "name with numbers": PLAIN.replace('"A"', '"A_1_1"').replace('(symbol "A_1_1" (unit_name', '(symbol "A_1_1_1_1" (unit_name'),
}


def crowded(r):
    """A symbol of a few units whose pins and arcs KiCad cannot put in order by what they are."""
    def pin(x): return f'(pin passive line (at {x} 0 0) (length 2.54) (name "n{x}" {FX}) (number "{r.choice(["", "0", "00", "A", "A0", "A00"])}{r.randint(1, 5)}" {FX}))'
    def arc(x):
        y, bend = r.randint(-40, 40), r.choice([0, 0, 0.5, 0.0001, -0.0003])
        return f"(arc (start {x} {y}) (mid {x + 2} {y + bend}) (end {x + 4} {y}) (stroke (width 0) (type default)) (fill (type none)))"
    def unit(n): return "".join(f(x) for f, most in ((arc, r.choice([0, 3, 9, 20])), (pin, r.choice([3, 8, 16, 17, 40]))) for x in r.sample(range(200), most))
    units = r.sample(range(1, 5), r.randint(1, 4)) if r.random() < .3 else range(1, r.choice([2, 2, 3, 4]))
    return f"""(kicad_symbol_lib (version 20261130) (generator "kicad_symbol_editor") (generator_version "10.99")
 (symbol "A" (exclude_from_sim no) (in_bom yes) (on_board yes) {field("Reference", "U")} {field("Value", "A")}
  {" ".join(f'(symbol "A_{n}_1" {unit(n)})' for n in units)} (embedded_fonts no)))
"""


CASES |= {f"crowded {n}": crowded(random.Random(n)) for n in range(40)}


def run(cli, target, text, place):
    d = Path(tempfile.mkdtemp(dir=place))
    (d / "in").mkdir(); (d / "out").mkdir()
    f = d / "in/l.kicad_sym"
    f.write_text(text)
    env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")} | {"BLOOD_KICAD_NO_BRIDGE": "1"}
    result = d / "out/l.kicad_sym" if target else f
    more = ["--target", target, "-o", str(result)] if target else []
    code = subprocess.run([cli, "sym", "downgrade" if target else "upgrade", "--force", *more, str(f)], cwd=d, env=env, capture_output=True, timeout=60).returncode
    return code, result.read_text() if result.exists() else ""


def one(job):
    target, name, place = job
    a, b = (run(c, target, CASES[name], place) for c in (OURS, KICAD))
    lines = [x.replace("\t", "") for x in difflib.unified_diff(a[1].split("\n"), b[1].split("\n"), lineterm="", n=0) if not x.startswith(("---", "+++", "@@"))]
    return a == b, f"{'downgrade ' + target if target else 'upgrade'} {name}: ours {a[0]}, KiCad {b[0]} " + " ~ ".join(lines)[:400]


def main():
    with tempfile.TemporaryDirectory(prefix="syw-", dir=os.environ.get("BP_TMP")) as place:
        with cf.ThreadPoolExecutor(int(os.environ.get("SURVEY_JOBS", 6))) as pool:
            done = list(pool.map(one, [(t, n, place) for t in ("", "10.0", "9.0") for n in CASES]))
    for same, line in done:
        if not same or SHOW: print("same   " if same else "DIFFERS", line)
    print(f"{sum(d[0] for d in done)} same of {len(done)}")
    sys.exit(not all(d[0] for d in done))


if __name__ == "__main__":
    main()
