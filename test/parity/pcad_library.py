#!/usr/bin/env python3
"""sym/fp upgrade of P-CAD's text libraries (.lia) and other texts of P-CAD, against kicad-cli.

    pcad_library.py CLI KICAD_CLI      N=200 changed copies, SEED=1 where to begin, KEEP=FOLDER keeps the files

KiCad's own library and schematic for tests, small libraries for the things these lack (several parts, equal and old names,
power, other shapes, missing drawings), and copies of all with a number, a word or a line changed. foreign_library_diff.py compares.
Half as many changed copies of the schematic go through `sch import` too, by sch_import_diff.py, as both read symbols with the same code."""
import os, random, re, shutil, subprocess, sys, tempfile
from pathlib import Path

CLI, KICAD = map(os.path.abspath, sys.argv[1:3])
HERE = Path(__file__).resolve().parent
SRC = Path(os.environ.get("KICAD_SRC") or HERE.parents[1] / ".ref/Backplane_KiCad")
N, SEED = int(os.environ.get("N", 200)), int(os.environ.get("SEED", 1))


def text(at, words, **more):
    return f'(text (pt {at}) "{words}" (textStyleRef "(Default)") {more.get("how", "")})'


def pin(n, at, turn=0, name="", more="", shown=""):
    return f'(pin (pinNum {n}) (pt {at}) (rotation {turn}) (pinLength 300) {more} (pinDisplay {shown}) (pinDes {text(at, n)}) (pinName {text(at, name)}) (defaultPinDes "{n}"))'


def symbol(name, *inside, old=None):
    return "\n".join([f'  (symbolDef "{name}"', f'    (originalName "{name if old is None else old}")', *("    " + x for x in inside), "  )"])


def comp(name, parts, pins=(), old=None, kind="Normal", prefix="U", count=None, more=""):
    return "\n".join([f'  (compDef "{name}"', f'    (originalName "{name if old is None else old}")', f'    (compHeader (numParts {len(parts) if count is None else count}) (compType {kind}) (refDesPrefix "{prefix}"))',
                      *(f'    (compPin "{d}" (pinName "{w}") (partNum {u}) (symPinNum {n}) (pinType {t}))' for d, w, u, n, t in pins),
                      *(f'    (attachedSymbol (partNum {u}) (altType {a}) (symbolName "{s}"))' for u, a, s in parts), "    " + more, "  )"])


STYLE = '  (textStyleDef "(Default)" (font (fontType Stroke) (fontHeight 100) (strokeWidth 10)))\n  (textStyleDef "TT" (font (fontType TrueType) (fontFace "Arial") (fontHeight 125) (strokeWidth 10) (fontItalic True) (fontWeight 700)) (textStyleDisplayTType True))'


def library(*inside, unit="Mil", first=""):
    return "\n".join(['ACCEL_ASCII "x.lia"', "", f"(asciiHeader (asciiVersion 3 0) (fileUnits {unit}))", first, '(library "L"', STYLE, *inside, ")", ""])


def small():
    box = "(line (pt 0 0) (pt 400 0) (width 10))", "(line (pt 400 0) (pt 400 -300) (width 0))"
    place = '(attr "RefDes" (pt 0 100) (isVisible True) (textStyleRef "(Default)"))', '(attr "Type" (pt 0 -400) (isVisible False) (rotation 90) (justify UpperRight) (textStyleRef "TT"))'
    gate = symbol("GATE", *box, *place, pin(1, "0 -100", 180, "A"), pin(2, "400 -100", 0, "Y", "(outsideEdgeStyle Dot)", "(dispPinName True)"))
    other = symbol("OTHER", *box, pin(1, "0 0", 90, "B", "(insideEdgeStyle Clock)", "(dispPinDes False)"), pin(3, "100 0", 270, "C"))
    pins = [("1", "A", 1, 1, "Input"), ("2", "Y", 1, 2, "Output"), ("3", "", 2, 1, "Bidirectional"), ("", "Z", 2, 2, "Open-L")]
    two = [(1, "Normal", "GATE"), (2, "Normal", "GATE")]
    shapes = ['(arc (pt 0 0) (radius 100) (startAngle 0) (sweepAngle 90) (width 5))', '(triplePointArc (pt 0 0) (pt 100 0) (pt 0 100) (width 10))', '(arc (pt 0 0) (radius 50) (startAngle 30) (sweepAngle 360))',
              '(poly (pt 0 0) (pt 100 0) (pt 100 100))', '(poly (pt 0 0) (pt 100 0))', '(ieeeSymbol Clock (pt 50 50) (height 60))', '(ieeeSymbol Schmitt (pt 50 50) (height 60) (rotation 90) (isFlipped True))',
              text("10 20", "Hello"), text("10 20", "Big", how="(rotation 90) (justify Center)").replace("(Default)", "TT"), text("1 2", ""), "(line (pt 0 0) (pt 5 5) (width 10) (lineStyle Dashed))"]
    cases = {
        "gate": library(gate, comp("7400", two, pins, more='(attr "Description two gates") (attachedPattern (patternName "DIP14"))')),
        "mm": library(gate, other, comp("X", two, pins), unit="mm"),
        "bare": library(gate, other),
        "empty": library(),
        "nolibrary": 'ACCEL_ASCII "x"\n(asciiHeader (fileUnits Mil))\n',
        "header": 'ACCEL_ASCII "x"\n',
        "twoparts": library(gate, other, comp("M", [(2, "Normal", "OTHER"), (1, "Normal", "GATE")], pins)),
        "secondonly": library(gate, other, comp("M", [(2, "Normal", "OTHER")], pins, count=2)),
        "moreparts": library(gate, comp("M", two[:1], pins, count=4)),
        "fewerparts": library(gate, comp("M", two, pins, count=1)),
        "noparts": library(gate, comp("M", two, pins, count=0)),
        "lostdrawing": library(gate, comp("M", [(1, "Normal", "NOPE"), (2, "Normal", "GATE")], pins)),
        "alt": library(gate, other, comp("M", [(1, "Normal", "GATE"), (1, "Ieee", "OTHER"), (1, "DeMorgan", "OTHER")], pins)),
        "twice": library(gate, other, comp("M", [(1, "Normal", "GATE"), (1, "Normal", "OTHER")], pins), comp("M", two, pins)),
        "names": library(symbol("a b", *box), symbol("a_b", *box), symbol("c", *box, old="a b"), symbol("x:y/z", *box), symbol("", *box, old=""), comp("a b", two, old=""), comp("B", two, old="a b"), gate),
        "oldnames": library(symbol("S1", *box, old="GATE"), gate, other, comp("M", [(1, "Normal", "GATE")]), comp("P", [(1, "Normal", "S1")]), symbol("S2", *box, old="Q"), comp("R", [(1, "Normal", "Q")])),
        "power": library(symbol("GND", *box, *place, pin(1, "0 0", 90, "GND")), comp("GND", [(1, "Normal", "GND")], [("1", "GND", 1, 1, "Power")], kind="Power", prefix="G")),
        "shapes": library(symbol("S", *shapes, pin(1, "0 0", 45, "odd"))),
        "noprefix": library(gate, comp("M", two, pins, prefix="")),
        "twolibraries": library(gate) + '(library "M"\n' + other + "\n" + comp("N", [(1, "Normal", "GATE")]) + "\n)\n",
        "types": library(gate, *(comp(t, two[:1], [("1", "~{N}", 1, 1, t)]) for t in "Unknown Passive Input Output Bidirectional Open-H Open-L Passive-H Passive-L 3-State Power odd".split())),
        "design": library(gate, comp("M", two, pins)) + '(schematicDesign "D"\n)\n',
        "board": library(gate) + '(pcbDesign "D"\n)\n',
        "cut": library(gate, comp("M", two, pins))[:700],
        "open": library(gate).replace('"GATE"', '"GATE', 1),
        "cyrillic": library(symbol("\u042f", *box)),
    }
    return {k: v.encode("cp1251") for k, v in cases.items()}


def drawings(sheet):
    """KiCad's schematic with one thing in it different."""
    label, named = b'"DATA0" (textStyleRef "(Default)")', b'(originalName "GATE")\n    (compHeader'
    swaps = {
        "signs": (named, named.replace(b"GATE", b"a:b/c d")), "samename": (b'(originalName "GND")\n    (compHeader', named), "samecomp": (b'(compDef "GND"', b'(compDef "GATE"'),
        "noentry": (b'(compInst "U1"', b'(compInst "U9"'), "bare": (b"(altType Normal)", b"(altType Ieee)"), "nocomp": (b'(compRef "GATE")', b'(compRef "LOST")'), "half": (b'(partNum 2) (altType Normal) (symbolName "GATE_1")', b'(partNum 2) (altType Normal) (symbolName "LOST")'),
        "field": (b'(field "Title"', b'(field "Company Name"'), "ownfield": (b'(fieldDef "Engineer" "")', b'(fieldDef "Title" "") (fieldDef "Engineer" "An engineer") (fieldDef "Organization" "Org")'),
        "noname": (b'(sheet "IO"', b'(sheet ""'), "samesheet": (b'(sheet "IO"', b'(sheet "Main"'), "size": (b"17000.0 11000.0)", b"23400.4 16500.6)"), "nosize": (b"(workspaceSize 17000.0 11000.0)", b""), "letter": (b"17000.0 11000.0)", b"11000 8500)"),
        "head": (b"ACCEL_ASCII", b" ACCEL_ASCII"), "turned": (b"(rotation 90.0)", b"(rotation 45.0)"), "odd": (b"(rotation 270.0)", b"(rotation -90.4)"),
        **{f"label{n}": (label, label + b" " + more) for n, more in enumerate((b"(rotation 90)", b"(rotation 180)", b"(rotation 270)", b"(isFlipped True)", b"(rotation 180) (isFlipped True) (justify UpperCenter)", b"(rotation 30) (justify Center)"))},
        **{f"flip{n}": (b"(rotation 270.0)", b"(rotation %d) (isFlipped True)" % n) for n in (0, 90, 180, 270)}, **{f"turn{n}": (b"(rotation 270.0)", b"(rotation %d)" % n) for n in (0, 180)},
        "nolabel": (b"(pt 2200.0 5050.0) ", b""), "corner": (b"(pt 2200.0 5050.0)", b"(pt 0 0)"), "complex": (b"(ieeeSymbol Generator", b"(ieeeSymbol Complex"), "ring": (b"(pt 3500.0 1200.0)", b"(pt 3700.0 1000.0)"),
    }
    assert all(a in sheet for a, b in swaps.values()), [n for n, (a, b) in swaps.items() if a not in sheet]
    return {n: sheet.replace(a, b) for n, (a, b) in swaps.items()} | {"whole": sheet}


def changed(data, rng):
    lines = data.split(b"\n")
    k = rng.randrange(len(lines))
    way = rng.randrange(5)
    if way == 0:
        del lines[k]
    elif way == 1:
        lines.insert(k, lines[k])
    else:
        words = [m.span() for m in re.finditer(rb"[^\s()]+", data)]
        a, b = rng.choice(words)
        new = rng.choice([b"0", b"-1", b"2", b"1.5", b"90", b"True", b"False", b'"x y"', b"", b"1e3", b"Normal", data[slice(*rng.choice(words))]])
        return data[:a] + new + data[b:]
    return b"\n".join(lines)


with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as d:
    to = Path(os.environ.get("KEEP") or d)
    to.mkdir(exist_ok=True)
    own = SRC / "qa/data/eeschema/io/pcad"
    given = {p.stem: p.read_bytes() for p in sorted(own.iterdir()) if p.is_file()} | small()
    for name, data in given.items():
        (to / f"{name}.lia").write_bytes(data)
    (to / "other.txt2").write_bytes(given["gate"])
    rng = random.Random(SEED)
    names = [n for n in given if len(given[n]) > 60]
    for i in range(N):
        n = rng.choice(names)
        (to / f"changed{SEED}_{i}_{n}.lia").write_bytes(changed(given[n], rng))
    sheets = Path(f"{to}-sheets")
    sheets.mkdir(exist_ok=True)
    try:
        sheet = given["pcad_feature_test"]
        for name, data in drawings(sheet).items():
            (sheets / f"{name}.sch").write_bytes(data)
        for i in range(N // 2):
            (sheets / f"changed{SEED}_{i}.sch").write_bytes(changed(sheet, rng))
        env = dict(os.environ, KICAD_ORACLE_CLI=KICAD)
        runs = [subprocess.run([sys.executable, HERE / tool, CLI, folder, *more], env=env).returncode for tool, folder, more in (("sch_import_diff.py", sheets, ["--format", "pcad"]), ("foreign_library_diff.py", to, []))]
    finally:
        if not os.environ.get("KEEP"):
            shutil.rmtree(sheets)
    sys.exit(max(runs))
