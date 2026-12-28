#!/usr/bin/env python3
"""sch import of gEDA and Lepton sheets against kicad-cli: KiCad's own test sheets, and copies of them with small random edits.

    sch_geda_import.py BIN [--edited N] [--symbols N] [--made N] [--seed N] [--show N] [--keep FOLDER]

--edited takes N sheets with one or two edits in the sheet, --symbols N with edits in a symbol file beside it, and
--made N sheets made up from nothing with a symbol of their own; the same seed gives the same files. BIN runs without
a way to KiCad, and everything `sch_import_diff.py` compares is compared here, with symbol tables and libraries. Left out and counted apart: what KiCad crashes on or never finishes.

Meant differences, and only the first two are let through:
- The link to a sub sheet. KiCad 17.4 links it to the gEDA file, so the project does not open again without that, and the
  parts below lose their numbers and stand in no project. Blood links the .kicad_sch it wrote, and the parts keep the
  number that KiCad also has for them, in this project and on this sheet.
- The pins that a part with a slot lists. KiCad 17.4 gives the numbers of the slot to the drawing but not always to the list,
  and mends that when it opens the sheet. Blood lists the pins of the drawing at once.
- Attributes behind an embedded symbol, where gEDA writes them. KiCad 17.4 drops them and Blood keeps them. An edit that
  moves such a block is shown as a difference."""
import argparse, concurrent.futures, glob, os, random, re, shutil, subprocess, sys, tempfile
from collections import Counter
from pathlib import Path

import sch_import_diff as diff

ROOT = Path(__file__).resolve().parents[2]
SOURCE = Path(os.environ.get("KICAD_REF", ROOT / ".ref/Backplane_KiCad"))
LINK = re.compile(r'(\(property "Sheetfile" )"([^"]*)"')
NUMBER = re.compile(r'(\(property "Reference" )"([^"]*)"')
LISTED = re.compile(r' \(pin ("(?:[^"\\]|\\.)*")\)')
PLACE = re.compile(r'\(instances \(project "([^"]*)" \(path (.*?) \(reference "([^"]*)"\)')


def number(r, w):
    v = int(float(w))
    return str(r.choice([0, -v, v + 100, v - 100, v + 37, 1, 2, -1, v * 10, "1.5", "x"]))


def edit_words(r, line):
    a = line.split(" ")
    i = r.randrange(len(a))
    how = r.choice(["num", "num", "num", "drop", "dup", "word"])
    if how == "num":
        k = [j for j, w in enumerate(a) if re.fullmatch(r"-?\d+(\.\d+)?", w)]
        if k:
            j = r.choice(k)
            a[j] = number(r, a[j])
            return " ".join(a), "num"
    if how == "drop":
        del a[i]
    elif how == "dup":
        a.insert(i, a[i])
    else:
        a[i] = r.choice(["", "abc", "${X}", "\u00b5F", "a b"])
    return " ".join(a), how


def edit(r, rows):
    if not rows:
        return "nothing left"
    i = r.randrange(len(rows))
    how = r.choice(["edit"] * 5 + ["drop", "dup", "swap"])
    if how == "edit":
        rows[i], done = edit_words(r, rows[i])
        return f"{done} {rows[i][:60]!r}"
    if how == "drop":
        return f"drop line {rows.pop(i)[:60]!r}"
    if how == "dup":
        rows.insert(i, rows[i])
        return f"dup line {rows[i][:60]!r}"
    j = r.randrange(len(rows))
    rows[i], rows[j] = rows[j], rows[i]
    return f"swap {rows[i][:40]!r} {rows[j][:40]!r}"


def edited(kind, seed, folder, sources):
    """A copy of a test sheet with everything beside it, changed in one or two places."""
    r = random.Random(f"{kind} {seed}")
    source = Path(r.choice(sources))
    to = folder / f"{kind}{seed}"
    shutil.copytree(source.parent, to, ignore=shutil.ignore_patterns("*.kicad*", "*.png"))
    sheet = target = to / source.name
    if kind == "symbol":
        used = [f for f in sorted(to.rglob("*.sym")) if f.name in sheet.read_text(errors="replace")]
        target = r.choice(used or [sheet])
    rows = target.read_text(errors="surrogateescape").split("\n")
    head, rows = rows[:1], rows[1:] or [""]
    notes = [edit(r, rows) for _ in range(r.choice([1, 1, 2]))]
    target.write_text("\n".join(head + rows), errors="surrogateescape")
    return sheet, f"{source.name}: {target.name}: " + "; ".join(notes)


def text(r, words, shown=None):
    return [f"T {r.randrange(0, 90) * 100} {r.randrange(0, 90) * 100} 5 {r.choice([8, 10, 12])} {r.randrange(2)} {r.randrange(3) if shown is None else shown} "
            f"{r.choice([0, 0, 90, 180, 270])} {r.randrange(9)} {len(words)}", *words]


def drawing(r, k, size, step):
    """One drawn record of kind `k`, for a sheet or a symbol."""
    at = lambda: r.randrange(-2, size) * step
    style = f"{r.choice([3, 9])} {r.choice([0, 0, 10, 20])} {r.randrange(3)} {r.randrange(5)} {r.choice([-1, 100])} {r.choice([-1, 50])}"
    fill = f" {r.randrange(4)} -1 -1 -1 -1 -1"
    if k == "L":
        return [f"L {at()} {at()} {at()} {at()} {style}"]
    if k == "B":
        return [f"B {at()} {at()} {r.randrange(1, size) * step} {r.randrange(1, size) * step} {style}{fill}"]
    if k == "V":
        return [f"V {at()} {at()} {r.randrange(1, size) * step} {style}{fill}"]
    if k == "A":
        return [f"A {at()} {at()} {r.randrange(1, size) * step} {r.randrange(0, 360, 15)} {r.choice([-270, -90, 45, 90, 180, 300])} {style}"]
    steps = [f"M {at()},{at()}"]
    for _ in range(r.randrange(1, 5)):
        steps.append(r.choice([f"L {at()},{at()}", f"l {at()},{at()}", f"C {at()},{at()} {at()},{at()} {at()},{at()}", "z", f"m {at()},{at()}"]))
    return [f"H {style}{fill} {len(steps)}", *steps]


def made(seed, folder):
    """A sheet of random records with parts that have a symbol file of their own, slots and all."""
    r = random.Random(f"made {seed}")
    to = folder / f"made{seed}"
    to.mkdir()
    count = r.randrange(1, 7)
    numbers = [r.choice([str(r.randrange(1, 30)), f"A{r.randrange(1, 12)}", str(i + 1), ""]) for i in range(count)]
    rows = ["v 20130925 2"]
    for i, n in enumerate(numbers):
        x, y, (dx, dy) = r.randrange(9) * 100, i * 200, r.choice([(200, 0), (-200, 0), (0, 200), (0, -200)])
        rows += [f"P {x} {y} {x + dx} {y + dy} 1 0 {r.randrange(2)}", "{"]
        for word in [f"pinnumber={n}", f"pinseq={i + 1}", f"pinlabel={r.choice(['IN', 'OUT', '', 'A_B'])}", f"pintype={r.choice(['in', 'out', 'io', 'pwr', 'pas', 'x'])}"]:
            rows += text(r, [word])
        rows.append("}")
    for _ in range(r.randrange(4)):
        rows += drawing(r, r.choice("LBVAH"), 9, 100)
    if r.random() < 0.2:
        rows += text(r, [f"net=RAIL:{numbers[0]}"], 0)
    if r.random() < 0.3:
        rows += text(r, [f"symversion={r.choice(['1.0', '2.1'])}"], 0)
    (to / "made-1.sym").write_text("\n".join(rows) + "\n")
    rows = ["v 20130925 2"]
    at = lambda: 40000 + r.randrange(30) * 200
    for _ in range(r.randrange(4, 14)):
        k = r.choice("CCCNNNNUTLBVAH")
        if k == "C":
            rows += [f"C {at()} {at()} 1 {r.choice([0, 90, 180, 270])} {r.randrange(2)} {r.choice(['made-1.sym', 'made-1.sym', 'gnd-1.sym', 'resistor-1.sym'])}", "{"]
            for word in r.sample([f"refdes=U{r.randrange(1, 5)}", "value=1k", "footprint=SO8", "symversion=1.2", "own=thing", f"net=VX:{numbers[0]}"], r.randrange(1, 5)):
                rows += text(r, [word])
            if r.random() < 0.6:
                rows += text(r, [f"slot={r.randrange(1, 3)}"])
                for n in (1, 2):
                    rows += text(r, [f"slotdef={n}:" + ",".join(str(r.randrange(1, 40)) for _ in range(r.randrange(1, 8)))])
            rows.append("}")
        elif k in "NU":
            x, y = at(), at()
            rows.append(f"{k} {x} {y} {r.choice([x, at()])} {r.choice([y, at()])} {'4' if k == 'N' else '10 0'}")
            if k == "N" and r.random() < 0.4:
                rows += ["{", *text(r, [f"netname={r.choice(['A', 'B_2', 'DATA[0:3]'])}"]), "}"]
        elif k == "T":
            rows += text(r, r.choice([["note"], ["two", "lines"], ["name=thing"], ["\\_LOW\\_ and high"]]))
        else:
            rows += drawing(r, k, 40, 200)
    sheet = to / "made.sch"
    sheet.write_text("\n".join(rows) + "\n")
    return sheet, f"made {seed}"


def same_but_pins(theirs, mine):
    """Whether two rows are one part, ours with the pins listed that its drawing has."""
    listed = lambda row: LISTED.findall(row.split(" LOOK ")[0])
    a, b = listed(theirs), listed(mine)
    drawn = re.findall(r'\(number ("(?:[^"\\]|\\.)*")', mine.split(" LOOK ")[-1])
    return a != b and len(a) == len(b) and sorted(b) == sorted(drawn) and LISTED.sub("", theirs) == LISTED.sub("", mine)


def same_but_link(theirs, mine, out):
    """Whether two rows are the page of one sub sheet, ours linked to the file that was written for it, or one part below."""
    a, b = LINK.search(theirs), LINK.search(mine)
    if a and b:
        return LINK.sub("", theirs) == LINK.sub("", mine) and b[2] == Path(a[2]).stem + ".kicad_sch" and (out / b[2]).is_file()
    a, b = PLACE.search(theirs), PLACE.search(mine)
    if not a or not b or a[1] or a[2] != "top" or b[1] != "out" or not b[2].startswith("top/") or "?" in b[2] or a[3] != b[3]:
        return False
    was, now = NUMBER.search(theirs)[2], NUMBER.search(mine)[2]
    plain = lambda row: PLACE.sub("", NUMBER.sub("", row, count=1), count=1)
    return now == b[3] and was == now.rstrip("0123456789") and plain(theirs) == plain(mine)


def files(folder):
    """Everything that was written besides the sheets."""
    return {str(f.relative_to(folder)): f.read_bytes() for f in folder.rglob("*") if f.is_file() and f.suffix != ".kicad_sch"}


def one(job, cli):
    sheet, note = job
    with tempfile.TemporaryDirectory(dir=sheet.parent.parent if note else None) as t:
        a, b = Path(t, "a"), Path(t, "b")
        a.mkdir()
        b.mkdir()
        try:
            theirs = diff.run(diff.ORACLE, sheet, "auto", a)
        except subprocess.TimeoutExpired:
            return "KiCad never ends", sheet, note, []
        if theirs[0] < 0 or theirs[0] > 127:
            return "KiCad crashes", sheet, note, []
        mine = diff.run(cli, sheet, "auto", b)
        if mine[0] == 2 and not list(b.iterdir()):
            return "left to KiCad", sheet, note, [f"KiCad ends with {theirs[0]}"]
        bad = [f"{what}: {x!r} / {y!r}" for what, x, y in zip(("status", "stdout", "stderr"), theirs, mine) if x != y]
        x, y = files(a), files(b)
        bad += [f"{n}: " + ("differs" if n in x and n in y else "only KiCad" if n in x else "only ours") for n in sorted(x.keys() | y.keys()) if x.get(n) != y.get(n)]
        x, y = diff.sheets(a), diff.sheets(b)
        bad += [f"{n}: only " + ("KiCad" if n in x else "ours") for n in sorted(x.keys() ^ y.keys())]
        meant = False
        for n in sorted(x.keys() & y.keys()):
            left, right = list((x[n] - y[n]).elements()), list((y[n] - x[n]).elements())
            for row in list(left):
                twin = next((o for o in right if same_but_link(row, o, b) or same_but_pins(row, o)), None)
                if twin is not None:
                    left.remove(row)
                    right.remove(twin)
                    meant = True
            bad += [f"{n}: KiCad {k}" for k in left] + [f"{n}: ours  {k}" for k in right]
        return "differ" if bad else "same but as meant" if meant else "same", sheet, note, bad


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("bin")
    p.add_argument("--edited", type=int, default=100)
    p.add_argument("--symbols", type=int, default=40)
    p.add_argument("--made", type=int, default=100)
    p.add_argument("--seed", type=int, default=1)
    p.add_argument("--show", type=int, default=6)
    p.add_argument("--keep", type=Path, help="an empty folder for the edited sheets, kept afterwards")
    a = p.parse_args()
    data = str(SOURCE / "qa/data")
    sources = sorted(set(glob.glob(data + "/**/*geda*/**/*.sch", recursive=True)))
    if not sources:
        sys.exit(f"no gEDA sheets below {data}")
    cli = diff.ORACLE if a.bin == "kicad" else os.path.abspath(a.bin)
    bad = False
    with tempfile.TemporaryDirectory(prefix="sch-geda-") as t:
        folder = (a.keep or Path(t)).resolve()
        folder.mkdir(parents=True, exist_ok=True)
        if any(folder.iterdir()):
            sys.exit(f"{folder} is not empty")
        sets = [("KiCad's own", [(Path(f), "") for f in sources])]
        for name, kind, n in (("edited sheets", "geda", a.edited), ("edited symbols", "symbol", a.symbols)):
            sets.append((name, [edited(kind, s, folder, sources) for s in range(a.seed, a.seed + n)]))
        sets.append(("made sheets", [made(s, folder) for s in range(a.seed, a.seed + a.made)]))
        with concurrent.futures.ThreadPoolExecutor(8) as pool:
            for name, jobs in sets:
                counts = Counter()
                for how, sheet, note, rows in pool.map(lambda j: one(j, cli), jobs):
                    counts[how] += 1
                    bad |= how == "differ"
                    if how not in ("same", "same but as meant"):
                        print(f"{how.upper()} {sheet} {note}")
                        for row in rows[: a.show]:
                            print("   ", row[:400])
                print(f"{name}: " + ", ".join(f"{n} {k}" for k, n in sorted(counts.items())) + f" of {len(jobs)}", flush=True)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
