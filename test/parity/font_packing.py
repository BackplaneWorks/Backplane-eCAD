#!/usr/bin/env python3
"""Font files packed into boards, sheets, symbols and footprints by the upgrades and downgrades, against kicad-cli.

usage: font_packing.py KICAD_CLI OURS

Each case is a small file made here. The outputs must be the same, but for ids KiCad makes at random and for the packing
of embedded files, whose unpacked contents are compared. Needs fontTools, fc-match, zstd and the DejaVu fonts.
"""
import base64, hashlib, os, re, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from fontTools.ttLib import TTFont

KICAD, OURS = sys.argv[1:3]
ENV = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", KICAD_STOCK_DATA_HOME=str(Path(KICAD).resolve().parents[1] / "share/kicad"))
WORK = tempfile.TemporaryDirectory(dir=os.environ.get("FONT_PACKING_DIR"))
W = Path(WORK.name)
SANS, SERIF, MONO = "DejaVu Sans", "DejaVu Serif", "DejaVu Sans Mono"
count = 0


def uid():
    global count
    count += 1
    return f'(uuid "00000000-0000-4000-8000-{count:012d}")'


def ef(face, more=""):
    return f'(effects (font (face "{face}") (size 1.27 1.27) {more}))'


PLAIN = "(effects (font (size 1.27 1.27)))"


def run(tool, args, files, out=None):
    with tempfile.TemporaryDirectory(dir=W) as d:
        d = Path(d)
        for name, text in files.items():
            (d / name).parent.mkdir(exist_ok=True, parents=True)
            (d / name).write_text(text)
        r = subprocess.run([tool, *args], cwd=d, env=ENV, capture_output=True, text=True, timeout=120)
        found = {str(p.relative_to(d)): p.read_text() for p in sorted(d.rglob("*")) if p.suffix in (".kicad_pcb", ".kicad_sch", ".kicad_sym", ".kicad_mod")}
        if out:
            found = {k: v for k, v in found.items() if k.startswith(out)}
        return r.returncode, found, (r.stderr or r.stdout)[-200:]


def unpacked(m):
    raw = base64.b64decode(re.sub(r"[\s|]", "", m.group(1)))
    plain = subprocess.run(["zstd", "-dcq"], input=raw, capture_output=True, check=True).stdout
    return f"(data {hashlib.sha256(plain).hexdigest()})"


def plain(text):
    """The text with its files unpacked, and without ids that are not given by this script."""
    text = re.sub(r"\(data\s+(\|[^|]*\|)\s*\)", unpacked, text)
    text = re.sub(r'\(uuid "(?!00000000-0000-4000-8000)[^"]*"\)', "(uuid)", text)
    return re.sub(r"\s+", " ", text)


def without_caches(text):
    out, i = [], 0
    while (at := text.find("(render_cache", i)) >= 0:
        out.append(text[i:at])
        depth, i, quoted = 0, at, False
        while True:
            c = text[i]
            if c == '"' and text[i - 1] != "\\":
                quoted = not quoted
            depth += 0 if quoted else (c == "(") - (c == ")")
            i += 1
            if depth == 0:
                break
    return "".join(out) + text[i:]


def board(items, on, files=""):
    layers = '(0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user) (35 "F.Fab" user)'
    return (f'(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0") (general (thickness 1.6)) (paper "A4") (layers {layers})'
            f' (setup (pad_to_mask_clearance 0)) (net 0 "") {items} (embedded_fonts {on}) {files})')


def words(face, more=""):
    return f'(gr_text "t" (at 50 50 0) (layer "F.SilkS") {uid()} {ef(face, more)})'


def record(face):
    """The record KiCad itself writes for a font."""
    _, found, _ = run(KICAD, ["pcb", "upgrade", "--force", "a.kicad_pcb"], {"a.kicad_pcb": board(words(face), "yes")})
    text = found["a.kicad_pcb"]
    return re.search(r"\(file\s.*?\(checksum \"[^\"]*\"\)\s*\)", text, re.S).group(0)


def own_record(path, kind="font"):
    """A record of any file, with the SHA-256 that KiCad 9 wrote and 17.4 still reads."""
    raw = Path(path).read_bytes()
    packed = base64.b64encode(subprocess.run(["zstd", "-cq", "-15", str(path)], capture_output=True, check=True).stdout).decode()
    return f'(file (name "{Path(path).name}") (type {kind}) (data |{packed}|) (checksum "{hashlib.sha256(raw).hexdigest()}"))'


def files(*records):
    return "(embedded_files " + " ".join(records) + ")"


def variant(name, face, rights):
    """DejaVu Sans under another name, which this computer does not have, with other permission."""
    font = TTFont(subprocess.run(["fc-match", "-f", "%{file}", SANS], capture_output=True, text=True, check=True).stdout)
    for n in font["name"].names:
        if n.nameID in (1, 16):
            n.string = face
        elif n.nameID in (4, 6):
            n.string = face.replace(" ", "")
    font["OS/2"].fsType = rights
    font.save(W / name)
    return own_record(W / name)


SERIF_FILE, SANS_FILE = record(SERIF), record(SANS)
RENAMED = SANS_FILE.replace("DejaVuSans.ttf", "renamed.ttf")
(W / "note.txt").write_text("a note\n")
NOTE = own_record(W / "note.txt", "other")
OWN = variant("own.ttf", "Zzyx Own", 0)
SHUT = variant("shut.ttf", "Zzyx Shut", 2)
EDIT = variant("edit.ttf", "Zzyx Edit", 8)


def footprint(on, held="", library=True, first=SANS, second=MONO, more=""):
    head = '(footprint "F" (version 20241229) (generator "pcbnew") (generator_version "9.0") (layer "F.Cu")' if library else f'(footprint "L:F" (layer "F.Cu") {uid()} (at 5 5)'
    return (f'{head} (property "Reference" "R1" (at 0 0 0) (layer "F.SilkS") {uid()} {ef(first)}) (property "Value" "V" (at 0 0 0) (layer "F.Fab") {uid()} {PLAIN})'
            f' (property "Datasheet" "" (at 0 0 0) (layer "F.Fab") (hide yes) {uid()} {PLAIN}) (property "Description" "" (at 0 0 0) (layer "F.Fab") (hide yes) {uid()} {PLAIN})'
            f' (fp_text user "x" (at 0 0 0) (layer "F.SilkS") {uid()} {ef(second)}) {more} (embedded_fonts {on}) {held})')


def fp_box(face):
    return f'(fp_text_box "t" (start 1 1) (end 9 9) (margins 1 1 1 1) (layer "F.SilkS") {uid()} {ef(face)} (border no) (stroke (width 0) (type solid)))'


BOX = f'(gr_text_box "t" (start 10 10) (end 30 30) (margins 1 1 1 1) (layer "F.SilkS") {uid()} {ef(SANS)} (border no) (stroke (width 0) (type solid)))'
DIMENSION = (f'(dimension (type aligned) (layer "F.SilkS") {uid()} (pts (xy 10 10) (xy 30 10)) (height 5) (format (prefix "") (suffix "") (units 3) (units_format 1) (precision 4))'
             f' (style (thickness 0.1) (arrow_length 1.27) (text_position_mode 0) (arrow_direction outward) (extension_height 0.58) (extension_offset 0.5) (keep_text_aligned yes)) (gr_text "20" (at 20 14 0) (layer "F.SilkS") {uid()} {ef(SANS)}))')
NAMED = re.sub(r"\(data\s+\|[^|]*\|\s*\)", "", SERIF_FILE)
BOARDS = {
    "text": board(words(SANS), "yes"), "text, off": board(words(SANS), "no"), "bold": board(words(SANS, "(bold yes)") + words(SANS), "yes"), "italic": board(words(MONO, "(italic yes)"), "yes"),
    "missing": board(words("Zzyx None"), "yes"), "stroke": board(words("KiCad Font"), "yes"), "text box": board(BOX, "yes"), "dimension": board(DIMENSION, "yes"),
    "holds another": board(words(SANS), "yes", files(SERIF_FILE, NOTE)), "holds it": board(words(SANS), "yes", files(SANS_FILE)), "holds it renamed": board(words(SANS), "yes", files(RENAMED)), "holds it, unused": board("", "yes", files(SERIF_FILE)),
    "off, holds one": board("", "no", files(SERIF_FILE)), "off, holds one and a note": board("", "no", files(SERIF_FILE, NOTE)),
    "own font": board(words("Zzyx Own"), "yes", files(OWN)), "own font, shut": board(words("Zzyx Shut"), "yes", files(SHUT)), "own font, to edit": board(words("Zzyx Edit"), "yes", files(EDIT)),
    "own font, off": board(words("Zzyx Own"), "no", files(OWN)),
    "footprint": board(footprint("yes", library=False), "no"), "footprint in a board that embeds": board(footprint("no", library=False), "yes"),
    "footprint holds one": board(footprint("no", files(SERIF_FILE), False), "no"), "footprint holds one, on": board(footprint("yes", files(SERIF_FILE, NOTE), False), "yes"),
    "footprint names one": board(footprint("no", files(NAMED), False), "no", files(SERIF_FILE, SANS_FILE)), "both hold it": board(footprint("no", files(SERIF_FILE), False), "no", files(SERIF_FILE)),
}
FOOTPRINTS = {
    "on": footprint("yes"), "off": footprint("no"), "off, holds one": footprint("no", files(SERIF_FILE)), "off, holds one and a note": footprint("no", files(SERIF_FILE, NOTE)),
    "on, holds one": footprint("yes", files(SERIF_FILE)), "holds it renamed": footprint("yes", files(RENAMED)), "text box": footprint("yes", more=fp_box(SERIF)), "own font": footprint("yes", files(OWN), first="Zzyx Own"),
}


def symbol(on, held="", face=SANS, body=""):
    return f'(symbol "L:A" (exclude_from_sim no) (in_bom yes) (on_board yes) (property "Reference" "U" (at 0 0 0) {ef(face) if face else PLAIN}) (property "Value" "A" (at 0 0 0) {PLAIN}) {body} (embedded_fonts {on}) {held})'


def body(face, box=False):
    if box:
        return f'(symbol "A_1_1" (text_box "b" (at 0 0 0) (size 5 5) (margins 1 1 1 1) (stroke (width 0) (type default)) (fill (type none)) {ef(face)}))'
    return f'(symbol "A_1_1" (text "b" (at 0 0 0) {ef(face)}))'


SYMBOLS = {
    "field": symbol("yes"), "off": symbol("no"), "text": symbol("yes", face="", body=body(SERIF)), "text box": symbol("yes", face="", body=body(SERIF, True)),
    "field and text": symbol("yes", body=body(SERIF)), "missing": symbol("yes", face="Zzyx None"), "off, holds one": symbol("no", files(SERIF_FILE)), "off, holds one and a note": symbol("no", files(SERIF_FILE, NOTE)),
    "on, holds one": symbol("yes", files(SERIF_FILE)), "holds it renamed": symbol("yes", files(RENAMED)), "holds a note": symbol("no", files(NOTE), face=""), "own font": symbol("yes", files(OWN), "Zzyx Own"),
}


def library(part):
    return '(kicad_symbol_lib (version 20251024) (generator "x") ' + part.replace("L:A", "A") + ")"


def sheet(items="", on="yes", held="", parts="", first="1"):
    setting = f"(embedded_fonts {on})" if on else ""
    return f'(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{first}0000000-0000-4000-8000-000000000000") (paper "A4") (lib_symbols {parts}) {items} {setting} {held})'


def text(face, more=""):
    return f'(text "t" (exclude_from_sim no) (at 50 50 0) {ef(face, more)} {uid()})'


def label(kind, face, more=""):
    return f'({kind} "b" {more} (at 50 50 0) (fields_autoplaced yes) {ef(face)} {uid()})'


CHILD = (f'(sheet (at 100 100) (size 20 20) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) {uid()}'
         f' (property "Sheetname" "s" (at 100 99 0) {ef(MONO)}) (property "Sheetfile" "b.kicad_sch" (at 100 121 0) {PLAIN})'
         f' (pin "p" input (at 100 105 180) {uid()} {ef(MONO)}) (instances (project "a" (path "/10000000-0000-4000-8000-000000000000" (page "2")))))')
TEXT_BOX = f'(text_box "b" (exclude_from_sim no) (at 50 50 0) (size 20 10) (margins 1 1 1 1) (stroke (width 0) (type default)) (fill (type none)) {ef(SANS)} {uid()})'
TABLE = (f'(table (column_count 1) (border (external yes) (header yes) (stroke (width 0) (type solid))) (separators (rows yes) (cols yes) (stroke (width 0) (type solid)))'
         f' (column_widths 20) (row_heights 10) {uid()} (cells (table_cell "c" (exclude_from_sim no) (at 50 50 0) (size 20 10) (margins 1 1 1 1) (span 1 1) (fill (type none)) {ef(SANS)} {uid()})))')
SHEETS = {
    "empty": [sheet()], "text": [sheet(text(SANS))], "bold": [sheet(text(SANS, "(bold yes)") + text(SANS))], "text box": [sheet(TEXT_BOX)], "label": [sheet(label("label", SANS))],
    "global label": [sheet(label("global_label", SANS, "(shape input)"))], "hierarchical label": [sheet(label("hierarchical_label", SERIF, "(shape input)"))],
    "directive": [sheet(label("netclass_flag", SERIF, "(length 2.54) (shape round)"))], "table": [sheet(TABLE)], "missing": [sheet(text("Zzyx None"))],
    "holds another": [sheet(text(SANS), held=files(SERIF_FILE, NOTE))], "holds it renamed": [sheet(text(SANS), held=files(RENAMED))], "off, holds one": [sheet(text(SANS), "no", files(SERIF_FILE))], "off, holds one and a note": [sheet("", "no", files(SERIF_FILE, NOTE))],
    "own font": [sheet(text("Zzyx Own"), held=files(OWN))],
    "child": [sheet(CHILD), sheet(text(SANS), "", first="2")], "child says no": [sheet(CHILD + text(SANS)), sheet("", "no", first="2")], "child says yes": [sheet(CHILD + text(SERIF), "no"), sheet(text(SANS), "yes", first="2")],
    "child holds a note": [sheet(CHILD + text(SERIF)), sheet("", "", files(NOTE), first="2")],
    **{f"symbol: {k}": [sheet("", "no", parts=v)] for k, v in SYMBOLS.items()},
}
JOBS = []
for k, v in BOARDS.items():
    JOBS += [(f"board {k}", ["pcb", "upgrade", "--force", "a.kicad_pcb"], {"a.kicad_pcb": v}, None)]
    JOBS += [(f"board {k}", ["pcb", "downgrade", "--target", t, "--force", "-o", "out.kicad_pcb", "a.kicad_pcb"], {"a.kicad_pcb": v}, "out") for t in ("10.0", "9.0")]
for k, v in FOOTPRINTS.items():
    JOBS += [(f"footprint {k}", ["fp", "upgrade", "--force", "a.pretty"], {"a.pretty/F.kicad_mod": v}, None)]
    JOBS += [(f"footprint {k}", ["fp", "downgrade", "--target", t, "--force", "-o", "out.pretty", "a.pretty"], {"a.pretty/F.kicad_mod": v}, "out") for t in ("10.0", "9.0")]
for k, v in SYMBOLS.items():
    JOBS += [(f"symbol {k}", ["sym", "upgrade", "--force", "a.kicad_sym"], {"a.kicad_sym": library(v)}, None)]
    JOBS += [(f"sheet with symbol {k}", ["sch", "upgrade", "--force", "a.kicad_sch"], {"a.kicad_sch": sheet("", "no", parts=v)}, None)]
for k, v in SHEETS.items():
    made = dict(zip(("a.kicad_sch", "b.kicad_sch"), v))
    JOBS += [(f"sheet {k}", ["sch", "downgrade", "--target", t, "--force", "-o", "out", "a.kicad_sch"], made, "out") for t in ("10.0", "9.0")]


def compare(job):
    name, args, made, out = job
    a, b = run(KICAD, args, made, out), run(OURS, args, made, out)
    if not a[1]:
        return "KICAD", name, args, a[2]
    if a[0] != b[0]:
        return "DIFF", name, args, f"exit {a[0]} and {b[0]}: {b[2]}"
    for k in sorted(a[1].keys() | b[1].keys()):
        x, y = (plain(without_caches(z[1].get(k, ""))) for z in (a, b))
        if x != y:
            at = next((i for i, (p, q) in enumerate(zip(x, y)) if p != q), min(len(x), len(y)))
            return "DIFF", name, args, f"{k}:\n    kicad …{x[max(0, at - 60):at + 160]}\n    ours  …{y[max(0, at - 60):at + 160]}"
    return "SAME", name, args, ""


tally = {}
with ThreadPoolExecutor(6) as pool:
    for verdict, name, args, why in pool.map(compare, JOBS):
        tally[verdict] = tally.get(verdict, 0) + 1
        if verdict != "SAME":
            print(verdict, name, " ".join(args[:4]), why)
print(tally)
sys.exit("DIFF" in tally or "KICAD" in tally)
