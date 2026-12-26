#!/usr/bin/env python3
"""`sch upgrade` of sheets with variants that show a symbol the sheet does not hold, against KiCad's own CLI.

KiCad fetches that symbol from the libraries of the project and of the user and writes it into the sheet.
Usage: sch_upgrade_alternates.py OUR_CLI KICAD_SOURCE [STOCK_SYMBOLS]
Environment: KICAD (its prefix), ONLY (part of a case's name), SHOW=1 (print differences).
"""
import difflib, os, random, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

OURS, SOURCE = os.path.abspath(sys.argv[1]), Path(sys.argv[2])
COUNT = int(sys.argv[3]) if len(sys.argv) > 3 else 300
K = Path(os.environ.get("KICAD", os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4")))
STOCK = K / "share/kicad/symbols"
QA = SOURCE / "qa/data/eeschema/issue25869"
SHEET, LIB = (QA / "issue25869.kicad_sch").read_text(), (QA / "issue25869_lib.kicad_sym").read_text()
OVER = '(variant (name "Alt") (symbol_override "vo_lib:R_ALT"))'
assert OVER in SHEET

def table(*rows):
    out = "(sym_lib_table\n  (version 7)\n"
    for name, uri, kind, more in rows: out += f'  (lib (name "{name}")(type "{kind}")(uri "{uri}")(options "")(descr ""){more})\n'
    return out + ")\n"

def row(name="vo_lib", uri="${KIPRJMOD}/x.kicad_sym", kind="KiCad", more=""): return (name, uri, kind, more)
def over(*names): return SHEET.replace(OVER, " ".join(f'(variant (name "V{i}") (symbol_override "{n}"))' for i, n in enumerate(names)))
def named(new): return LIB.replace("R_ALT", new)

CHILD = LIB.rstrip()[:-1] + '''(symbol "R_KID" (extends "R_ALT") (property "Reference" "RK" (at 1 1 0) (effects (font (size 1.27 1.27))))
 (property "Value" "KID" (at 2 2 0) (effects (font (size 1.27 1.27)))) (property "MINE" "yes" (at 2 2 0) (effects (font (size 1.27 1.27))))))\n'''
OLD = LIB.replace("20251024", "20211014").replace("(hide yes)", "hide").replace("(pin_numbers hide)", "(pin_numbers hide)").replace("(exclude_from_sim no) ", "").replace("(embedded_fonts no)", "")
LEGACY = """EESchema-LIBRARY Version 2.4
#encoding utf-8
DEF R_ALT R 0 0 N Y 1 F N
F0 "R" 80 0 50 V V C CNN
F1 "R_ALT" 0 0 50 V V C CNN
F2 "" -70 0 50 V I C CNN
F3 "" 0 0 50 H I C CNN
DRAW
S -40 -100 40 100 0 1 10 N
X ~ 1 0 150 50 D 50 50 1 1 P
X ~ 2 0 -150 50 U 50 50 1 1 P
ENDDRAW
ENDDEF
#
#End Library
"""
FONTS = LIB.replace("(embedded_fonts no)", "(embedded_fonts yes)")
FILES = LIB.replace("(embedded_fonts no)", '(embedded_fonts no) (embedded_files (file (name "a.txt") (type other) (data |KLUv/SAFKQAAaGVsbG8=|) (checksum "AAAA")))')
SOUND = FILES.replace("AAAA", "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")

def box(text, at="0 0 0", size="5 -2", more="", private=""):
    return f'(text_box {private} "{text}" (at {at}) (size {size}) (margins 1 1 1 1) (stroke (width 0) (type default)) (fill (type none)) (effects (font (size 1.27 1.27))) {more})'
def drawn(*items): return LIB.replace('(symbol "R_ALT_0_1" ', '(symbol "R_ALT_0_1" ' + " ".join(items))
MIXED = SHEET.replace(OVER, """(variant (name "b") (dnp yes)) (variant (name "B") (field (name "z") (value "1")) (field (name "MPN") (value "2")) (field (name "z") (value "3")))
 (variant (name "10") (in_bom no)) (variant (name "9") (dnp yes)) (variant (name "b") (on_board no)) (variant (name "9") (dnp no)) (variant (name "\u00e4") (dnp yes)) (variant (name "Alt") (symbol_override "vo_lib:R_ALT") (dnp yes))""")

# name: (sheet, project table, global table, {file: text}, has a project)
CASES = {
    "in the project's library": (SHEET, table(row()), "", {"x.kicad_sym": LIB}, True),
    "no table": (SHEET, "", "", {"x.kicad_sym": LIB}, True),
    "library file missing": (SHEET, table(row()), "", {}, True),
    "symbol missing": (over("vo_lib:NOPE"), table(row()), "", {"x.kicad_sym": LIB}, True),
    "one of two missing": (over("vo_lib:NOPE", "vo_lib:R_ALT"), table(row()), "", {"x.kicad_sym": LIB}, True),
    "derived": (over("vo_lib:R_KID"), table(row()), "", {"x.kicad_sym": CHILD}, True),
    "derived and its parent": (over("vo_lib:R_KID", "vo_lib:R_ALT"), table(row()), "", {"x.kicad_sym": CHILD}, True),
    "in the user's library": (SHEET, "", table(row(uri="HERE/x.kicad_sym")), {"x.kicad_sym": LIB}, True),
    "in both, the project's file": (SHEET, table(row()), table(row(uri="HERE/y.kicad_sym")), {"x.kicad_sym": LIB, "y.kicad_sym": LIB.replace("10K", "22K")}, True),
    "in both, not in the project's": (SHEET, table(row()), table(row(uri="HERE/y.kicad_sym")), {"x.kicad_sym": named("OTHER"), "y.kicad_sym": LIB}, True),
    "in both, project's file missing": (SHEET, table(row()), table(row(uri="HERE/y.kicad_sym")), {"y.kicad_sym": LIB}, True),
    "disabled": (SHEET, table(row(more="(disabled)")), "", {"x.kicad_sym": LIB}, True),
    "disabled, the user's is not": (SHEET, table(row(more="(disabled)")), table(row(uri="HERE/y.kicad_sym")), {"x.kicad_sym": LIB, "y.kicad_sym": LIB.replace("10K", "22K")}, True),
    "hidden": (SHEET, table(row(more="(hidden)")), "", {"x.kicad_sym": LIB}, True),
    "two rows of one name": (SHEET, table(row(), row(uri="${KIPRJMOD}/y.kicad_sym")), "", {"x.kicad_sym": LIB, "y.kicad_sym": LIB.replace("10K", "22K")}, True),
    "old library format": (SHEET, table(row()), "", {"x.kicad_sym": OLD}, True),
    "newer library format": (SHEET, table(row()), "", {"x.kicad_sym": LIB.replace("20251024", "20991231")}, True),
    "damaged library": (SHEET, table(row()), "", {"x.kicad_sym": LIB[:900]}, True),
    "one damaged symbol": (SHEET, table(row()), "", {"x.kicad_sym": LIB.rstrip()[:-1] + '(symbol "BAD" (nonsense 1)))'}, True),
    "KiCad 5 library": (SHEET, table(row(uri="${KIPRJMOD}/x.lib", kind="Legacy")), "", {"x.lib": LEGACY}, True),
    "KiCad 5 library called KiCad": (SHEET, table(row(uri="${KIPRJMOD}/x.lib")), "", {"x.lib": LEGACY}, True),
    "folder library": (SHEET, table(row(uri="${KIPRJMOD}/x.kicad_symdir")), "", {"x.kicad_symdir/R_ALT.kicad_sym": LIB, "x.kicad_symdir/B.kicad_sym": named("B")}, True),
    "folder library, other file name": (SHEET, table(row(uri="${KIPRJMOD}/x.kicad_symdir")), "", {"x.kicad_symdir/q.kicad_sym": LIB}, True),
    "table in a table": (SHEET, table(row("t", "${KIPRJMOD}/more", "Table")), "", {"more": table(row()), "x.kicad_sym": LIB}, True),
    "no project": (SHEET, table(row()), "", {"x.kicad_sym": LIB}, False),
    "no project, user's library": (SHEET, table(row()), table(row(uri="HERE/x.kicad_sym")), {"x.kicad_sym": LIB}, False),
    "project of another name": (SHEET, table(row()), "", {"x.kicad_sym": LIB, "other.kicad_pro": "{}"}, False),
    "its own symbol": (over("vo_lib:R_BASE"), table(row()), "", {"x.kicad_sym": named("R_BASE")}, True),
    "no library name": (over("R_ALT"), table(row()), "", {"x.kicad_sym": LIB}, True),
    "name with a slash": (over("vo_lib:A{slash}B"), table(row()), "", {"x.kicad_sym": named("A{slash}B")}, True),
    "name with a space": (over("vo_lib:A B"), table(row()), "", {"x.kicad_sym": named("A B")}, True),
    "path from the project's variable": (SHEET, table(row(uri="${MINE}/x.kicad_sym")), "", {"sub/x.kicad_sym": LIB, "s.kicad_pro": '{"text_variables": {"MINE": "sub"}}'}, True),
    "relative path": (SHEET, table(row(uri="x.kicad_sym")), "", {"x.kicad_sym": LIB}, True),
    "embedded fonts": (SHEET, table(row()), "", {"x.kicad_sym": FONTS}, True),
    "embedded file": (SHEET, table(row()), "", {"x.kicad_sym": FILES}, True),
    "sound embedded file": (SHEET, table(row()), "", {"x.kicad_sym": SOUND}, True),
    "older sheet": (SHEET.replace("20260722", "20260306"), table(row()), "", {"x.kicad_sym": LIB}, True),
    "older sheet, older library": (SHEET.replace("20260722", "20260306"), table(row()), "", {"x.kicad_sym": OLD}, True),
    "folder library, another file damaged": (SHEET, table(row(uri="${KIPRJMOD}/x.kicad_symdir")), "", {"x.kicad_symdir/R_ALT.kicad_sym": LIB, "x.kicad_symdir/B.kicad_sym": named("B")[:700]}, True),
    "folder library, another file unknown": (SHEET, table(row(uri="${KIPRJMOD}/x.kicad_symdir")), "", {"x.kicad_symdir/R_ALT.kicad_sym": LIB, "x.kicad_symdir/B.kicad_sym": '(kicad_symbol_lib (version 20251024) (generator "hand") (symbol "BAD" (nonsense 1)))'}, True),
    "folder library, derived": (over("vo_lib:R_KID"), table(row(uri="${KIPRJMOD}/x.kicad_symdir")), "", {"x.kicad_symdir/R_ALT.kicad_sym": LIB, "x.kicad_symdir/R_KID.kicad_sym": '(kicad_symbol_lib (version 20251024) (generator "hand") ' + CHILD[CHILD.index('(symbol "R_KID"'):]}, True),
    "two rows of one name, the user's": (SHEET, "", table(row(uri="HERE/x.kicad_sym"), row(uri="HERE/y.kicad_sym")), {"x.kicad_sym": LIB, "y.kicad_sym": LIB.replace("10K", "22K")}, True),
    "two rows of one name, the second missing": (SHEET, table(row(), row(uri="${KIPRJMOD}/y.kicad_sym")), "", {"x.kicad_sym": LIB}, True),
    "a table in a table after a row": (SHEET, table(row(), row("t", "${KIPRJMOD}/more", "Table")), "", {"more": table(row(uri="${KIPRJMOD}/y.kicad_sym")), "x.kicad_sym": LIB, "y.kicad_sym": LIB.replace("10K", "22K")}, True),
    "a table in a table before a row": (SHEET, table(row("t", "${KIPRJMOD}/more", "Table"), row()), "", {"more": table(row(uri="${KIPRJMOD}/y.kicad_sym")), "x.kicad_sym": LIB, "y.kicad_sym": LIB.replace("10K", "22K")}, True),
    "a disabled table in a table": (SHEET, table(row("t", "${KIPRJMOD}/more", "Table", "(disabled)")), "", {"more": table(row()), "x.kicad_sym": LIB}, True),
    "derived from a missing symbol": (over("vo_lib:R_KID"), table(row()), "", {"x.kicad_sym": CHILD.replace('extends "R_ALT"', 'extends "GONE"')}, True),
    "one name twice in a library": (SHEET, table(row()), "", {"x.kicad_sym": LIB.rstrip()[:-1] + LIB[LIB.index('(symbol "R_ALT"'):].replace("10K", "22K")}, True),
    "name of a field that KiCad keeps for itself": (SHEET, table(row()), "", {"x.kicad_sym": LIB.replace('(property "MPN" "ALT-MPN-0603-10K"', '(property "ki_keywords" "res r"')}, True),
    "damaged table": (SHEET, table(row())[:60], table(row(uri="HERE/x.kicad_sym")), {"x.kicad_sym": LIB}, True),
    "another derived from a missing symbol": (SHEET, table(row()), "", {"x.kicad_sym": CHILD.replace('extends "R_ALT"', 'extends "GONE"')}, True),
    "variants out of order": (MIXED, table(row()), "", {"x.kicad_sym": LIB}, True),
    "text boxes": (SHEET, table(row()), "", {"x.kicad_sym": drawn(box("z"), box("a", "1 1 0"), box("b", "-1 1 90"), box("A", "1 1 0"), '(text "t" (at 9 9 0) (effects (font (size 1.27 1.27))))', box("c", "1 -1 0"), box("d", "1 1 0", "-5 2"), box("e", "1 1 0", "5 -3"))}, True),
    "text boxes in one place": (SHEET, table(row()), "", {"x.kicad_sym": drawn(box("b"), box("A"), box("a", size="4 -9"), box("a", private="private"), box("c").replace("1 1 1 1", "1 0.5 1 1"), box("0").replace("1 1 1 1", "2 1 1 1"), box("~{x}"), box("a b\\nc"))}, True),
    "private text boxes": (SHEET, table(row()), "", {"x.kicad_sym": drawn(box("z", private="private"), box("a", "1 1 0"), box("b", "-5 1 0", private="private"))}, True),
    "text box without margins": (SHEET, table(row()), "", {"x.kicad_sym": drawn(box("z").replace("(margins 1 1 1 1)", ""))}, True),
    "newest sheet": (SHEET.replace("20260722", "20261129"), table(row()), "", {"x.kicad_sym": LIB}, True),
}

def stock_cases():
    """Many symbols of the libraries that come with KiCad, 25 to a sheet."""
    ids = []
    for lib in sorted(STOCK.glob("*.kicad_sym*")):
        files = [lib] if lib.is_file() else sorted(lib.glob("*.kicad_sym"))
        for f in files:
            for m in re.finditer(r'^\t\(symbol "([^"]+)"', f.read_text(), re.M): ids.append((lib, m[1]))
    random.Random(1).shuffle(ids)
    ids.sort(key=lambda x: x[1] not in ("AD574A", "DAC1007LCN"))
    for i in range(0, min(COUNT, len(ids)), 25):
        some = ids[i:i + 25]
        libs = sorted({l for l, _ in some})
        CASES[f"stock {i // 25}"] = (over(*[f"{l.stem}:{n}" for l, n in some]), "", table(*[row(l.stem, str(l)) for l in libs]), {}, True)

def one(name):
    sheet, project, user, files, has_project = CASES[name]
    out = []
    for who in ("kicad", "ours"):
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
            d, cfg = Path(t) / "p", Path(t) / "cfg"
            d.mkdir(); (cfg / "10.99").mkdir(parents=True)
            (cfg / "10.99/sym-lib-table").write_text((user or table()).replace("HERE", str(d)))
            if has_project: (d / "s.kicad_pro").write_text("{}")
            if project: (d / "sym-lib-table").write_text(project)
            for f, text in files.items(): (d / f).parent.mkdir(exist_ok=True); (d / f).write_text(text)
            s = d / "s.kicad_sch"; s.write_text(sheet)
            env = dict(os.environ, KICAD_CONFIG_HOME=str(cfg), KICAD_STOCK_DATA_HOME=str(K / "share/kicad"), BLOOD_KICAD_NO_BRIDGE="1")
            r = subprocess.run([str(K / "bin/kicad-cli") if who == "kicad" else OURS, "sch", "upgrade", str(s)], env=env, cwd=t, capture_output=True, text=True, timeout=120)
            held = re.findall(r'^\t\t\(symbol "([^"]+)"', s.read_text(), re.M)
            # Its log lines begin with the time of day.
            said = "\n".join(l for l in (r.stdout + r.stderr).splitlines() if not re.match(r"\d+:\d\d:\d\d ", l)).strip()
            out.append((r.returncode, said.replace(t, "T"), s.read_text(), held))
    return name, out

stock_cases()
names = [n for n in CASES if os.environ.get("ONLY", "") in n]
same = 0
with ThreadPoolExecutor(int(os.environ.get("JOBS", "6"))) as pool:
    for name, (k, o) in pool.map(one, names):
        good = k[0] == o[0] and k[2] == o[2] and k[1] == o[1]
        same += good
        if not good or os.environ.get("ALL"):
            print(f"{'same' if good else 'DIFFERENT'}: {name}: KiCad {k[0]} {k[3][:3]}, ours {o[0]} {o[3][:3]}" + ("" if good else f" | {k[1].strip()[-150:]!r} | {o[1].strip()[-150:]!r}"))
            if os.environ.get("SHOW"): print("\n".join(list(difflib.unified_diff(k[2].splitlines(), o[2].splitlines(), "kicad", "ours", lineterm="", n=2))[:60]))
print(f"{same} of {len(names)} same")
sys.exit(same != len(names))
