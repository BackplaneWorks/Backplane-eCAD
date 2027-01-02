#!/usr/bin/env python3
"""`pcb import` of Altium boards with barcodes, cutouts over the board edge, texts with variables and
odd layer stacks, against KiCad: code, messages, board, library.

usage: altium_import.py CLI [COUNT] [--seed N] [--keep DIR]    KICAD_CLI, KICAD_SRC as in the other tests

The boards are KiCad's own QA board PCB1 with other texts, outlines, cutouts and places of its parts. A few are drawn by
hand, COUNT (120) with outlines and barcodes and half as many with texts and stacks at random. --keep leaves the files that differ in DIR. Random boards that ours leaves
to KiCad are counted apart. Exits 1 on any difference.
"""
import math, os, random, re, shutil, struct, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.stdout.reconfigure(errors='backslashreplace')  # names of files need not be UTF-8

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from orcad_design import compound, streams

ROOT = HERE.parents[1]
SRC = next(p for p in (Path(os.environ.get("KICAD_SRC", "/nonexistent")), ROOT / ".ref/Backplane_KiCad", ROOT.parents[1] / ".ref/Backplane_KiCad") if p.is_dir())
KICAD = os.environ.get("KICAD_CLI") or str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli")
BASE = streams((SRC / "qa/data/pcbnew/plugins/altium/issue24847/PCB1.PcbDoc").read_bytes())
unit = lambda mil: round(mil * 10000)


def text(layer, x, y, words, *, part=0xFFFF, wide=600, high=200, kind=2, code=0, margin=(0, 0), light=False, turn=0.0, mirror=False, name=False,
         face="Arial", just=3, bold=False, italic=False, frame=False):
    """A record of Texts6; `kind` 0 strokes, 1 an outline font, 2 a barcode; `just` 1 to 9 its place, down and then across. Lengths in mil."""
    face = face.encode("utf-16le", "surrogatepass")[:64].ljust(64, b"\0")
    b = struct.pack("<B6xH4x", layer, part) + struct.pack("<iiIH", unit(x), unit(y), unit(60), 1) + struct.pack("<dBI", turn, mirror, unit(8))
    b += struct.pack("<BBxBBB", 0, name, kind, bold, italic) + face + struct.pack("<BIIxxxxBIIBI", 0, 0, 0xFFFFFF, 0, unit(wide), unit(high), just, 0)
    b += bytes(8) + struct.pack("<iiIBBBB", unit(margin[0]), unit(margin[1]), 0, code, 0, light, kind) + face + struct.pack("<BI", 0, 0)
    b += struct.pack("<BB8xB11x", frame, 0, 1)
    old = words.encode("latin1")
    old = bytes([len(old)]) + old
    return b"\x05" + struct.pack("<I", len(b)) + b + struct.pack("<I", len(old)) + old


def round_corner(c, r, start, end):
    """A corner along the arc around `c`; angles as Altium has them, counterclockwise."""
    at = (c[0] + r * math.cos(math.radians(start)), c[1] + r * math.sin(math.radians(start)))
    return (*at, c, r, start, end)


def box(x0, y0, x1, y1, r=0):
    if not r:
        return [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
    out = []
    for cx, cy, a in ((x0 + r, y0 + r, 180), (x1 - r, y0 + r, 270), (x1 - r, y1 - r, 0), (x0 + r, y1 - r, 90)):
        out += [round_corner((cx, cy), r, a, a + 90), (cx + r * math.cos(math.radians(a + 90)), cy + r * math.sin(math.radians(a + 90)))]
    return out


def cutout(corners):
    """A record of ShapeBasedRegions6 that is cut out of the board."""
    props = b"|V7_LAYER=MULTILAYER|NAME= |KIND=0|SUBPOLYINDEX=-1|UNIONINDEX=0|ARCRESOLUTION=0.5mil|ISSHAPEBASED=TRUE|CAVITYHEIGHT=0mil|ISBOARDCUTOUT=TRUE\0"
    b = struct.pack("<BBBHHH5xHxx", 74, 0x0C, 0, 0xFFFF, 0xFFFF, 0xFFFF, 0) + struct.pack("<I", len(props)) + props + struct.pack("<I", len(corners))
    return b + b"".join(map(corner_bytes, corners + corners[:1]))


def corner_bytes(c):
    if len(c) == 2:
        return struct.pack("<BiiiiIdd", 0, unit(c[0]), unit(c[1]), 0, 0, 0, 0.0, 0.0)
    return struct.pack("<BiiiiIdd", 1, unit(c[0]), unit(c[1]), unit(c[2][0]), unit(c[2][1]), unit(c[3]), c[4], c[5])


def outlined(stream, corners):
    """Board6 with another outline."""
    n = struct.unpack_from("<I", stream)[0]
    s = re.sub(r"\|(?:KIND|VX|VY|CX|CY|SA|EA|R)\d+=[^|\0]*", "", stream[4:4 + n].decode("latin1")).rstrip("\0")
    for i, c in enumerate(corners + corners[:1]):
        c = c if len(c) > 2 else (*c, (0, 0), 0, 0.0, 0.0)
        s += f"|KIND{i}={int(c[3] != 0)}|VX{i}={c[0]:.4f}mil|VY{i}={c[1]:.4f}mil|CX{i}={c[2][0]:.4f}mil|CY{i}={c[2][1]:.4f}mil|SA{i}= {c[4]:.14E}|EA{i}= {c[5]:.14E}|R{i}={c[3]:.4f}mil"
    b = s.encode("latin1") + b"\0"
    return struct.pack("<I", len(b)) + b + stream[4 + n:]


def stacked(stream, chain):
    """Board6 whose copper layers follow each other as in `chain`: pairs of a layer (1 on top) and the next one."""
    n = struct.unpack_from("<I", stream)[0]
    s = stream[4:4 + n].decode("latin1").rstrip("\0")
    for k, to in chain:
        s, found = re.subn(rf"\|LAYER{k}NEXT=[^|]*", f"|LAYER{k}NEXT={to}", s)
        assert found, k
    b = s.encode("latin1") + b"\0"
    return struct.pack("<I", len(b)) + b + stream[4 + n:]


def shortened(stream, layers, newer):
    """Board6 whose list of layers ends after the first `layers`, with or without the ones of newer versions."""
    n = struct.unpack_from("<I", stream)[0]
    s = stream[4:4 + n].decode("latin1").rstrip("\0").replace(f"|LAYER{layers + 1}NAME=", f"|WAS{layers + 1}NAME=")
    if not newer:
        s = s.replace("|LAYERV7_0NAME=", "|WASV7_0NAME=")
    b = s.encode("latin1") + b"\0"
    return struct.pack("<I", len(b)) + b + stream[4 + n:]


def placed(stream, part, back, turn):
    """Components6 with one part on a side and at an angle."""
    out, at, i = b"", 0, 0
    while at < len(stream):
        n = struct.unpack_from("<I", stream, at)[0]
        s = stream[at + 4:at + 4 + n].decode("latin1")
        if i == part:
            s = re.sub(r"\|LAYER=[^|]*", "|LAYER=" + ("BOTTOM" if back else "TOP"), s, count=1)
            s = re.sub(r"\|ROTATION=[^|\0]*", f"|ROTATION= {turn:.14E}", s, count=1)
        out += struct.pack("<I", len(s)) + s.encode("latin1")
        at += 4 + n
        i += 1
    return out


def board(outline=None, cutouts=(), texts=(), part=None, chain=(), cut=None):
    s = dict(BASE)
    if cut:
        s["Board6", "Data"] = shortened(s["Board6", "Data"], *cut)
    if chain:
        s["Board6", "Data"] = stacked(s["Board6", "Data"], chain)
    if outline:
        s["Board6", "Data"] = outlined(s["Board6", "Data"], outline)
    s["ShapeBasedRegions6", "Data"] += b"".join(b"\x0b" + struct.pack("<I", len(r)) + r for r in map(cutout, cutouts))
    s["Texts6", "Data"] += b"".join(texts)
    if part:
        s["Components6", "Data"] = placed(s["Components6", "Data"], *part)
    return compound(s)


X0, Y0, X1, Y1 = 3020, 2975, 3807, 3565


def drawn():
    b = box(X0, Y0, X1, Y1)
    yield "plain", board()
    yield "notch", board(cutouts=[box(3300, 2900, 3500, 3100)])
    yield "round notch", board(cutouts=[box(3300, 2900, 3500, 3100, 40)])
    yield "corner off", board(cutouts=[box(3700, 3450, 3900, 3700, 30)])
    yield "shared side", board(b, [box(3300, Y0, 3500, 3100)])
    yield "whole side", board(b, [box(X0, Y0, X1, 3100)])
    yield "in two", board(b, [box(3400, 2900, 3450, 3700)])
    yield "same as the board", board(b, [box(X0, Y0, X1, Y1)])
    yield "touching a corner", board(b, [[(X0, Y0), (3200, 3100), (3100, 3200)]])
    yield "beside", board(b, [box(3300, 2900, 3500, Y0)])
    yield "within", board(b, [box(3300, 3100, 3500, 3200, 20)])
    yield "two that meet", board(b, [box(3300, 2900, 3500, 3100), box(3450, 2900, 3600, 3200, 25)])
    yield "over and within", board(b, [box(3300, 2900, 3500, 3100), box(3300, 3300, 3400, 3400)])
    yield "round board", board(box(X0, Y0, X1, Y1, 100), [box(3000, 2950, 3080, 3040), box(3700, 3400, 3850, 3500, 20)])
    yield "same twice", board(b, [box(3300, 2900, 3500, 3100)] * 2)
    for code in (0, 1, 2):
        yield f"barcode {code}", board(texts=[text(33, 3300, 3200, "ABC-12", code=code)])
    yield "barcode light", board(texts=[text(33, 3300, 3200, "X 1", light=True, margin=(10, 12.5))])
    yield "barcode with margin", board(texts=[text(34, 3300, 3200, "X1", margin=(5, 0), code=1, turn=30.0, mirror=True)])
    yield "barcode on all copper", board(texts=[text(74, 3300, 3200, "X1")])
    yield "barcode empty", board(texts=[text(33, 3300, 3200, "", wide=0, high=0)])
    yield "barcode odd letters", board(texts=[text(33, 3300, 3200, 'a"b\\c .Layer_Name')])
    for back in (False, True):
        for turn in (0.0, 90.0, 30.0):
            yield f"barcode in a part {back} {turn}", board(texts=[text(34 if back else 33, 3450, 3300, "P1", part=2, code=1, turn=turn)], part=(2, back, turn))


    for word in WORDS:
        yield f"text {word}", board(texts=[text(33, 3300, 3200, word, kind=0, just=5)])
        yield f"outline text {word}", board(texts=[text(33, 3300, 3200, word, kind=1, just=8)])
        yield f"part text {word}", board(texts=[text(33, 3300, 3200, word, kind=1, just=9, part=2)])
    for face in FACES:
        yield f"font {face[:12]}", board(texts=[text(33, 3300, 3200, "Abc", kind=1, just=5, face=face)])
    yield "time", board(texts=[text(33, 3300, 3200, ".Print_Time", kind=0, just=5)])
    for n in (2, 3, 4, 31, 32, 33, 34, 35, 40, 48, 49, 59, 60, 61, 62, 63, 64):
        yield f"{n} layers", board(chain=in_line(n), texts=[text(74, 3300, 3200, "T", kind=0)])
    for name, chain in {"top alone": [(1, 0)], "back inside": [(1, 32), (32, 2), (2, 0)], "out of 1": [(1, 200)], "out of 2": [(1, 2), (2, 200)],
                        "out of 3": [(1, 2), (2, 3), (3, 500)]}.items():
        yield name, board(chain=chain)
    for n in (32, 34, 40, 48):
        for layer in (2, 15, 31, 39):
            for back in (False, True):
                for part in (0xFFFF, 2):
                    if n > 32 or layer < 39: yield f"{n} layers, text on {layer} {back} {part == 2}", board(chain=in_line(n), texts=[text(layer, 3300, 3200, ".Layer_Name", kind=1, just=5, part=part)], part=(2, back, 0.0))
    for name, (layers, newer) in {"no layers": (0, False), "one layer": (1, False), "two layers": (2, False), "newer layers alone": (0, True)}.items():
        yield name, board(texts=[text(33, 3300, 3200, "T", kind=0)], cut=(layers, newer))


WORDS = [".Foo", "a .Foo_Bar b", ".Revision", ".Title", ".Comment3", ".Comment", ".Variant", ".KiCad_Version", ".Print_Date", ".Layer_Name", ".Designator",
         ".PCB_File_Name_No_Path", "'.Foo' on '.Layer_Name' '.Revision'x", "${X} ${LAYER} ${REFERENCE}", ".VersionControl_RevNumber", "${VCSHASH}", "${PROJECTNAME}", "${A ${LAYER}}", "${R1:VALUE}|${R1:${LAYER}}",
         "@{1+2}", "x${}y", "${NET_NAME(1)}|", "${FILEPATH}", "${open", "\\${LAYER}"]
FACES = ["No Such Font", "Noto Color Emoji", "Courier New", "Wingdings", "Times New Roman", ".", "x" * 32, "Arial Narrow", "\u5b8b\u4f53", "Arial, Bold", ":bold", "-", "", "KiCad Font", "KiCad Fonts", "Arial\0\udc0a",
         "Arial\0ab\ud83d\ude00", "Arial\0\ud83dx"]


def in_line(n):
    """A stack of `n` layers: the top, layers between, planes when those run out, then any other, the bottom."""
    way = [1, *[*range(2, 32), *range(39, 55), *range(33, 39), *range(55, 83)][:n - 2], 32]
    return list(zip(way, way[1:] + [0]))


def words_at_random(r):
    texts = [text(r.choice([1, 2, 32, 33, 34, 57, 74]), r.uniform(X0, X1), r.uniform(Y0, Y1), r.choice(WORDS + ["A1", "a b"]), kind=r.randint(0, 1), just=r.randint(1, 9),
                  part=r.choice([0xFFFF, 2]), high=r.uniform(20, 200), wide=r.uniform(100, 900), turn=r.choice([0.0, 90.0, 45.0, 200.0]), mirror=r.random() < 0.3,
                  face=r.choice(["Arial"] * 3 + FACES), bold=r.random() < 0.3, italic=r.random() < 0.3, frame=r.random() < 0.2) for _ in range(r.randint(1, 4))]
    chain = ()
    if r.random() < 0.5:
        way = [1] + r.sample([*range(2, 32), *range(39, 55)], r.choice([0, 1, 2, 3, 10, 29, 30, 31, 32, 33, 40])) + [32] * (r.random() < 0.8)
        chain = list(zip(way, way[1:] + [r.choice([0, 0, 0, 100, 500])]))
    return board(texts=texts, part=(2, r.random() < 0.5, r.choice([0.0, 90.0, 180.0, 33.3])), chain=chain)


def at_random(r):
    outline = r.choice([None, box(X0, Y0, X1, Y1), box(X0, Y0, X1, Y1, r.choice([20, 100, 250])),
                        [(X0, Y0), (3300, 2900), (X1, Y0 + 50), (X1 - 60, Y1), (3200, Y1 + 40)]])
    near = lambda lo, hi: r.choice([lo, hi, r.uniform(lo - 60, hi + 60), r.uniform(lo - 60, hi + 60), r.randint(lo, hi)])
    cuts = []
    for _ in range(r.choice([1, 1, 2, 3])):
        if r.random() < 0.3:
            mx, my = near(X0, X1), near(Y0, Y1)
            angles = sorted(r.uniform(0, 360) for _ in range(r.randint(3, 7)))
            cuts.append([(mx + r.uniform(30, 200) * math.cos(math.radians(a)), my + r.uniform(30, 200) * math.sin(math.radians(a))) for a in angles])
            continue
        x, y, w, h = near(X0, X1), near(Y0, Y1), r.choice([50, 120, r.uniform(20, 400)]), r.choice([50, 120, r.uniform(20, 400)])
        if r.random() < 0.5:
            x -= w
        if r.random() < 0.5:
            y -= h
        cuts.append(box(x, y, x + w, y + h, r.choice([0, 0, 10, min(w, h) / 2 - 1])))
    texts = [text(r.choice([1, 32, 33, 34, 57]), r.uniform(X0, X1), r.uniform(Y0, Y1), r.choice(["A1", "0123456789", "a b"]), part=r.choice([0xFFFF, 2]), wide=r.uniform(50, 900), high=r.uniform(20, 300),
                  code=r.randint(0, 1), light=r.random() < 0.3, margin=(r.choice([0, 7]), r.choice([0, 3.3])), turn=r.choice([0.0, 45.0])) for _ in range(r.randint(0, 2))]
    return board(outline, cuts, texts, (2, r.random() < 0.5, r.choice([0.0, 90.0, 180.0, 33.3])))


def clean(s, d):
    return re.sub(r"(?m)^\d\d:\d\d:\d\d( [AP]M)?: ", "", s.replace(str(d), "DIR"))


LEFT = "left to KiCad"


def one(job):
    name, data = job
    top = Path(tempfile.mkdtemp())
    said = []
    for who, cli in (("ours", CLI), ("kicad", KICAD)):
        d = top / who
        d.mkdir()
        (d / "a.PcbDoc").write_bytes(data)
        try:
            p = subprocess.run([cli, "pcb", "import", "a.PcbDoc", "-o", "a.kicad_pcb", "--report-format", "json"], cwd=d, capture_output=True, text=True, timeout=100, env={**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"})
            said.append((p.returncode, clean(p.stdout, d), clean(p.stderr, d)))
        except subprocess.TimeoutExpired:
            said.append(("timeout", "", ""))
    why = []
    if said[0][0] == 2 and "unsupported command" in said[0][2] and name.startswith("random"):
        why.append(LEFT)
    elif said[0] != said[1]:
        why.append(f"said: ours {str(said[0])[:300]}\n            KiCad {str(said[1])[:300]}")
    elif said[0][0] == 0:
        p = subprocess.run([sys.executable, HERE / "import_diff.py", top / "ours/a.kicad_pcb", top / "kicad/a.kicad_pcb", "--show", "3"], capture_output=True, text=True)
        if p.returncode:
            why.append(p.stdout[:900])
        ids = [m.group(1) for f in [top / "ours/a.kicad_pcb"] for part in f.read_text().split("(barcode")[1:]
               if (m := re.search(r'\(knockout \w+\)\s*(?:\(margins [^)]*\)\s*)?\(uuid "([^"]+)"\)', part[:900]))]
        if len(set(ids)) != (top / "kicad/a.kicad_pcb").read_text().count("(barcode"):
            why.append(f"barcodes with an id of their own: {len(set(ids))}")
    if why and why != [LEFT] and KEEP:
        shutil.copytree(top, Path(KEEP) / re.sub(r"\W", "_", name), dirs_exist_ok=True)
    shutil.rmtree(top)
    return name, why


if __name__ == "__main__":
    args = sys.argv[1:]
    pick = lambda k, usual: args.pop(args.index(k) + 1) if k in args else usual
    seed, KEEP = int(pick("--seed", "1")), pick("--keep", "")
    args = [a for a in args if not a.startswith("--")]
    CLI = os.path.abspath(args[0])
    count = int(args[1]) if len(args) > 1 else 120
    r = random.Random(seed)
    jobs = list(drawn()) + [(f"random {i}", at_random(r)) for i in range(count)]
    r = random.Random(f"words {seed}")
    jobs += [(f"random words {i}", words_at_random(r)) for i in range(count // 2)]
    bad = left = 0
    with ThreadPoolExecutor(int(os.environ.get("P", "6"))) as pool:
        for name, why in pool.map(one, jobs):
            if why == [LEFT]:
                left += 1
                print("left to KiCad:", name)
            elif why:
                bad += 1
                print("DIFF", name, *why, sep="\n    ")
    print(f"{len(jobs) - bad - left} of {len(jobs)} the same, {left} left to KiCad")
    sys.exit(bool(bad))
