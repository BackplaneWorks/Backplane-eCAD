#!/usr/bin/env python3
"""Parts libraries of CADSTAR (.lib with the .csa beside it) in `sym upgrade` against kicad-cli: same exit status, output and file.
usage: cadstar_symbols.py CLI KICAD_CLI
N is the number of random and of changed libraries (100 each), SEED where to begin, ONLY a pattern of names, JOBS how many run at once, SHOW=1 prints differences.
The bridge to KiCad is off: what ours cannot do counts as left to it."""
import concurrent.futures, difflib, os, random, re, subprocess, sys, tempfile
from pathlib import Path

BIN, ORACLE = map(os.path.abspath, sys.argv[1:3])
N, SEED, ONLY = int(os.environ.get("N", "100")), int(os.environ.get("SEED", "1")), os.environ.get("ONLY", "")
SPOTS = ["", "BOTTOMLEFT", "BOTTOMCENTER", "BOTTOMRIGHT", "CENTERLEFT", "CENTERCENTER", "CENTERRIGHT", "TOPLEFT", "TOPCENTER", "TOPRIGHT"]


def pt(x, y): return f"(PT {x} {y})"
def figure(i, kind, *points, code="LC1"): return f"(FIGURE FIG{i} {code} NO_SHEET ({kind} {' '.join(p if isinstance(p, str) else pt(*p) for p in points)}))"
def term(i, x, y): return f"(TERMINAL {i} TC2 {pt(x, y)})"
def text(i, words, x, y, code="TC1", align="", turn=0, flip=False): return f'(TEXT TX{i} "{words}" {code} NO_SHEET {pt(x, y)}' + (f"(ORIENT {turn})" if turn else "") + ("(MIRROR)" if flip else "") + (f"(ALIGN {align})" if align else "") + ")"
def place(what, x, y, align="", turn=0): return f"(TEXTLOC {'ATTRREF' if what.startswith('AT') else what} TC1 {pt(x, y)}" + (f"(ATTRREF {what})" if what.startswith("AT") else "") + (f"(ALIGN {align})" if align else "") + (f"(ORIENT {turn})" if turn else "") + ")"
def drawing(i, name, other, inside, at=(0, 0)): return f'(SYMDEF L{i} "{name}" "{other}" {pt(*at)}{inside})'
def box(x, y, w, h): return [(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]


def archive(drawings, version=19, tail=""):
    return f"""(CADSTARSCM
 (HEADER (FORMAT DESIGN 2 {version}) (JOBFILE "") (JOBTITLE "") (GENERATOR "made") (RESOLUTION (METRIC HUNDREDTH MICRON)) (TIMESTAMP 2026 11 6 17 7 26))
 (ASSIGNMENTS
  (CODEDEFS (LINECODE LC0 "(Connections)" 20000 (STYLE SOLID)) (LINECODE LC1 "Line 8" 20320 (STYLE SOLID)) (LINECODE LC2 "Broken" 50000 (STYLE DASH))
   (TEXTCODE TC0 "(Pin Name/Number)" 12700 144780 144780) (TEXTCODE TC1 "Text 2.0" 20320 203200 152400) (TEXTCODE TC2 "Large" 20320 400000 300000)
   (ATTRNAME AT0 "Component Reference" (ATTROWNER SYMBOL)) (ATTRNAME AT1 "Value" (ATTROWNER SYMBOL)) (ATTRNAME AT2 "SCH val1" (ATTROWNER SYMBOL)))
  (SETTINGS (UNITS MM) (DESIGNORIGIN (PT 0 0)) (DESIGNAREA (PT 0 0) (PT 29700000 21000000)) (DESIGNREF (PT 0 0)) (DESIGNLIMIT (PT 29700000 21000000))))
 (LIBRARY {drawings}){tail})
"""


DIODE = figure(0, "OPENSHAPE", (254000, 127000), (254000, -127000), (762000, 0), (254000, 127000)) + figure(1, "OPENSHAPE", (762000, 127000), (762000, -127000)) + figure(2, "OPENSHAPE", (0, 0), (254000, 0)) + figure(3, "OPENSHAPE", (762000, 0), (1016000, 0)) + term(1, 0, 0) + term(2, 1016000, 0)
GATE = figure(0, "SOLID", *box(0, 0, 600000, 800000)) + figure(1, "OUTLINE", *box(100000, 90000, 300000, 250000), code="LC2") + figure(2, "OPENSHAPE", (0, 0), "(ACWSEMI (PT 400000 0))", f"(CWARC {pt(500000, 0)}{pt(600000, 0)})") + "".join(term(i, -254000 if i % 2 else 900000, 127000 * i) for i in range(1, 12))
DRAWINGS = drawing(0, "DIODE", "", DIODE + place("SYMBOL_NAME", 0, 254000) + place("PART_NAME", 0, 508000, "TOPRIGHT", 90000)) + drawing(1, "GATE", "", GATE, (50000, -70000)) + drawing(2, "gate", "ANSI", figure(0, "HATCHED HC0", *box(0, 0, 300000, 300000)) + term(1, 0, 0)) \
    + drawing(10, "TEXTS", "a", text(0, "plain", 0, 0) + text(1, "it's 'low'", 600000, 900000, "TC2", "CENTERCENTER", 90000) + place("AT2", 5, 7) + '(ATTR AT1 "5"(ATTRLOC TC2 (PT 100 200)))' + term(1, 0, 0) + term(2, 100000, 100000)) + drawing(3, "TEXTS", "b", term(1, 0, 0)) \
    + drawing(4, "DUP", "x", term(1, 0, 0)) + drawing(5, "dup", "X", term(1, 0, 0) + figure(0, "OPENSHAPE", (0, 0), (100000, 0))) + drawing(6, "ODD<>:/\\\\", "a b", term(1, 0, 0)) + drawing(7, "GAP", "", term(1, 0, 0) + term(3, 50000, 0)) + drawing(8, "NONE", "", figure(0, "OPENSHAPE", (0, 0), (100000, 0))) + drawing(9, "ZERO", "", term(0, 0, 0))
ARCHIVE = archive(DRAWINGS)
TWO = "DIODE\n1.0 2.0\n"
FULL = '''.P1 (12) :2 ;Some words, more
FOOT (alt)
*VALUE 10 uH
*DFN P1
*PNM 1=A 2=K
*PLB 1="an ode" 2=x'y'
*EQU 1=2, 3= 4=5
*SYM one
*INT 2 3
*INT 4 5 &
6
*SYM
*EXT 1 2
*STM L
*MXP 10
*SPI (P1) model1
*PAC (P2) Accept it
*zed 5
*"A name" b c
$"SCH val1" (val0)
$!SCH val2 (readOnly)
%"PCB val1" (val1)
~!Part val2 (a (b) c)
@SCH and PCB val1 ("val2")
DIODE
2.0!I 1.0!P
/GND 3.0
/+5V 4.0 5.0 6.1!G:3
'''
cases = {
    "full": FULL, "format": "# FORMAT 32\n\n" + FULL + "\n" + FULL.replace(".P1", ".P2") + "\n.END\n", "small_format": "#format32\n.A\nF\n" + TWO, "crlf": ("# FORMAT 32\n\n" + FULL).replace("\n", "\r\n"), "no_last_end": ".A\nF\nDIODE\n1.0 2.0",
    "units": ".A\nF\n*NPV\nDIODE\n3.0 4.0!U\nDIODE\n5.0!Y 6.0!T\nGATE (ansi)\n1.2!TI\nTEXTS (a)\n7.0!TD 8.0!Q\n/VCC 14.0!P\n/GND 7.0 8.0\n/VCC 9.0\n", "gate": ".A\nF\n*PNM 11=abcdefghij 3=x\n*PLB 3=no 4=yes\nGATE\n" + " ".join(f"{i * 7 % 12 + 1}.{i % 4}!{t}:{i}" for i, t in enumerate("U I N Y Q P G T TI TD U".split())) + "\n/S " + " ".join(f"{i}.0" for i in range(20, 52)) + "\n",
    "nodes": "# FORMAT 32\n+N0 'root'\n+N1 N0 'A'&\n'B' 'C'&\n'D'\n\n.A\nF\n" + TWO + "\n.B\nF\n" + TWO, "node_open": "# FORMAT 32\n+N0 'root\n.A\nF\n" + TWO, "node_left": "# FORMAT 32\n+N0 N1\n\n.A\nF\n" + TWO,
    "gone_on": ".A B&\nC (1&\n2) ;wo&\nrds\nF&\nG\n*VALUE 1&\n2\n*PNM 1=a &\n2=b\nDIODE\n1.0 &\n2.0\n", "order": ".b\nF\n" + TWO + ".a10\nF\n" + TWO + ".a9\nF\n" + TWO + ".B\nF\n" + TWO, "twice": ".A ;one\nF\n" + TWO + ".A ;two\nF\n" + TWO,
    "missing": ".A\nF\nNOPE (x)\n1.0\n\n.B\nF\nDIODE\n1.0\n\n.C\nF\n" + TWO, "none": ".A\nF\n\n.B\nF\n*VALUE 1\n", "no_foot": ".A\n\n.B\nF\n" + TWO, "dup": ".A\nF\nDUP (x)\n1.0\n.B\nF\nDup\n1.0\n.C\nF\nTEXTS\n1.0 2.0\n.D\nF\nTEXTS (c)\n1.0\n.E\nF\nGATE (zz)\n1.0\n",
    "odd_name": '.A<b>:c/d"e\\f {g}\nF/o:o "x" (a/b c)\n' + 'ODD<>:/\\ (a b)\n1.0\n', "gap": ".A\nF\nGAP\n1.0 2.0\n.B\nF\n" + TWO, "zero": ".A\nF\nZERO\n1.0\n.B\nF\n" + TWO, "no_pins": ".A\nF\nNONE\n1.0\n.B\nF\n" + TWO,
    "old_bracket": ".A\nF (x\n" + TWO + ".B (5) tail\nF\n" + TWO, "stuck": ".A\nF\n$a (b\nDIODE\n1.0 2.0\n.B\nF\n" + TWO, "alternate_left": ".A\nF\n" + TWO + ".B (5)\nF\nGATE\n" + "1.0 " * 11 + "\n.C (ansi)\nF\nGATE\n1.0\n", "attribute_bare": ".A\nF\n*PAC text\n" + TWO, "value_empty": ".A\nF\n*VALUE \n" + TWO,
    "value_twice": ".A\nF\n" + TWO + ".B\nF\n*VALUE 1\n*VALUE 2\n" + TWO, "npv_twice": ".A\nF\n*NPV\n*NPV\n" + TWO, "ngs_more": ".A\nF\n*NGSX\n" + TWO, "same_attribute": ".A\nF\n$a (1)\n%a (2)\n@a (3)\n~a (4)\n*a 5\n$a (6)\n" + TWO, "same_attributes": ".A\nF\n$a (1)\n%a (2)\n@a (3)\n~a (4)\n*a 5\n*c 6\n*B 7\n" + TWO, "same_own": ".A\nF\n*a 1\n*a 2\n" + TWO,
    "bad_kind": ".A\nF\n" + TWO + ".B\nF\nDIODE\n1.0!ZZ 2.0\n", "empty_kind": ".A\nF\nDIODE\n1.0! 2.0\n", "small_kind": ".A\nF\nDIODE\n1.0!i 2.0\n", "no_side": ".A\nF\nDIODE\n1 2\n", "bad_side": ".A\nF\nDIODE\n1.4 2.0\n", "long_name": ".A\nF\n*PNM 1=abcdefghijk 2=b\n" + TWO, "long_second": ".A\nF\n*PNM 1=b 2=abcdefghijk\n" + TWO, "name_sign": ".A\nF\n*PNM 1=a-b 2=c\n" + TWO,
    "dot": ".A\nF\n" + TWO + ".\nF\n" + TWO, "dot_first": ".\nF\n" + TWO, "blank_start": "  \n\t\n\n.A\nF\n" + TWO, "blanks_5": "\n" * 5 + ".A\nF\n" + TWO, "blanks_6": "\n" * 6 + ".A\nF\n" + TWO, "blanks_7": "\n" * 7 + ".A\nF\n" + TWO, "indent": ".A\nF\n" + TWO + "   x", "indent_first": "# FORMAT 32\n   x\n", "only_format": "# FORMAT 32\n", "only_format_end": "# FORMAT 32", "format_blank": "# FORMAT 32\n\n\n", "format_bare": "# FORMAT\n.A\nF\n" + TWO, "format_space": " # FORMAT 32\n.A\nF\n" + TWO,
    "after_end": ".A\nF\n" + TWO + ".END\n\n  \nrest\n", "end_part": ".A\nF\n" + TWO + ".END\nF\n" + TWO, "end_small": ".A\nF\n" + TWO + ".end", "end_more": ".A\nF\n" + TWO + ".ENDED\n", "end_blank": ".A\nF\n" + TWO + ".END\n  \n.B\nF\n" + TWO, "junk": ".A\nF\n" + TWO + "\njunk here\n.B\nF\n" + TWO, "junk_format": "# FORMAT 32\njunk\n",
    "slash": ".A\nF\n" + TWO + "/GND 3.0\n4.0 5.0\n", "slash_first": ".A\nF\n/GND 3.0\n", "slash_open": ".A\nF\n" + TWO + "/GND\n", "big": ".A\nF\n*PNM 99999999999999999999=a 2=b\nDIODE\n99999999999999999999.0 0002.0\n", "quotes": '.A\nF\n"DIODE" ("x")\n1.0 2.0\n.B\nF\n"DIODE\n1.0 2.0\n', "quote_open": '.A\nF\n$"a (b)\n*"c d\n' + TWO, "tail": ".A\nF\nDIODE\n1.0 2.0 junk\n", "close": ".A\nF\nDIODE\n1.02.03.0\n",
    "fields": ".A\nF\n*Reference a\n*Footprint b\n*Datasheet c\n*Description d\n*Part_Name f\n$Part Name (g)\n$Value (h)\n$Part Number (i)\n*reference z\n" + TWO, "kept_fields": ".A\nF\n*ki_keywords a\n*ki_fp_filters b\n*ki_description c\n*ki_locked d\n" + TWO, "attribute_own": ".A\nF\nTEXTS (a)\n1.0 2.0\n.B\nF\n$SCH val1 (mine)\n$Value (v)\nTEXTS (a)\n1.0 2.0\n", "bars": ".A 'x'\nF\n*PNM 1=a\n*PLB 1=no 2='low'x\n*q 'x' ~y\n" + TWO, "tilde": ".A\nF\n*VALUE ~\n*STM ~\n*PLB 1=~ 2=~{x}\n" + TWO, "variables": ".A ${X}\nF\n*VALUE ${Reference} @{1+1}\nTEXTS (a)\n1.0 2.0\n/${X} 3.0\n",
    "tabs": ".A\tb\t(c)\t:1\t;d\te\nF\tg\t(h)\n*VALUE\t1\tx\n*a\tb\tc\nDIODE\n1.0\t2.0\n", "spaces": ".  A  (1)  :  2  ;  d  \n  F  (  x  )  \n*VALUE   1  \n*STM   L  \n$  a  (  b  )\n" + TWO, "spaces_end": ".A\nF (x) \n" + TWO, "returns": ".A\rB\nF\n*VALUE a\rb\n" + TWO, "filters": ".A\nF o{o} (a b)\n" + TWO, "empty_brackets": ".A ()\nF ()\n" + TWO, "foot_only_other": ".A\n (x)\n" + TWO,
    "utf8": ".Ä ö (ß) :é ;日本\nFé (ü)\n*VALUE µ\n*ü ö\n$é (à)\n*PLB 1=é\n" + TWO, "utf8_name": ".A\nF\nDIODÉ\n1.0\n", "utf8_error": ".A\nF\n*é 1\n*é 2\n" + TWO, "empty": "", "blank": "\n\n", "nul": ".A\x00B\nF\n" + TWO,
}
files = {k: {"x.lib": v.encode(), "x.csa": ARCHIVE.encode()} for k, v in cases.items()}
for k, v in {"latin": ".A\nF\n*VALUE \xe9\n*a \xe9\n*\xe9 b\n$\xe9 (\xe8)\n" + TWO, "latin_name": ".\xe9 ;\xe9\nF\xe9 (a)\n*STM \xe9\n*SPI \xe9\n" + TWO, "latin_gate": ".\xe9\nF\n\xe9\n1.0\n.B\nF (\xe9)\n" + TWO + "/\xe9 3.0\n/\xe8 4.0\n"}.items(): files[k] = {"x.lib": v.encode("latin-1"), "x.csa": ARCHIVE.encode()}
plain = (".A\nF\n" + TWO).encode()
# Drawings out of the ordinary, each for the part A.
for k, v in {"ref_none": "(TEXTLOC AT2 TC1 (PT 5 7))(TEXTLOC ATTRREF TC1 (PT 9 9))", "ref_two": "(TEXTLOC ATTRREF TC1 (PT 5 7)(ATTRREF AT2)(ATTRREF AT1))", "ref_unknown": "(TEXTLOC ATTRREF TC1 (PT 5 7)(ATTRREF AT77))", "ref_same": place("AT2", 5, 7) + place("AT2", 500000, 7) + place("AT0", 9, 9) + place("AT10", 9, 9),
             "ref_spot": "(TEXTLOC COMP_NAME TC1 (PT 5 7))(TEXTLOC SIGNALNAME_ORIGIN TC1 (PT 5 7))(TEXTLOC SYMBOL_NAME TC1 (PT 5 7)(ATTRREF AT2))", "attr_same": '(ATTR AT2 "1")(ATTR AT1 "2")(ATTR AT2 "3"(ATTRLOC TC2 (PT 100 200)))(ATTR "" "x")(ATTR AT77 "y")', "ref_and_attr": place("AT2", 500000, 7) + '(ATTR AT2 "3"(ATTRLOC TC2 (PT 100 200)))',
             "lines": text(0, "one\ntwo lines\n\nlast", 300000, 400000) + text(1, "a\nlonger", 0, 0, "TC2", "CENTERCENTER", 90000) + text(2, "r\n", 0, 0, "TC2", "TOPRIGHT", 180000), "hole": figure(0, "SOLID", *box(0, 0, 600000, 600000), "(CUTOUT " + "".join(pt(*p) for p in box(100000, 100000, 200000, 200000)) + ")"), "hole_round": figure(0, "HATCHED HC0", (0, 0), (900000, 0), "(ACWSEMI (PT 0 900000))", "(CUTOUT (PT 100000 300000) (ACWSEMI (PT 400000 300000)) (CWARC (PT 250000 290000) (PT 100000 300000)))", "(CUTOUT (PT 500000 500000) (PT 550000 500000) (PT 550000 590000))"), "hole_out": figure(0, "OUTLINE", *box(0, 0, 600000, 600000), "(CUTOUT " + "".join(pt(*p) for p in box(500000, 100000, 300000, 200000)) + ")"), "hole_none": figure(0, "SOLID", *box(0, 0, 600000, 600000), "(CUTOUT)"), "align": text(0, "a", 0, 0, align="77") + place("AT2", 3, 4, "77") + place("SYMBOL_NAME", 3, 4, "77", 180000), "one_point": figure(0, "OUTLINE", (500000, 500000)) + figure(1, "OPENSHAPE", (500000, 500000)),
             "open_ring": figure(0, "OUTLINE", (0, 0), (500000, 0), (500000, 500000)) + figure(1, "SOLID", (0, 0), (500001, 0), "(ACWSEMI (PT 3 250007))"), "odd_arcs": figure(0, "OPENSHAPE", (1, 3), "(CWSEMI (PT 254014 9))", "(ACWSEMI (PT 1777 99999))", "(CWARC (PT 51777 99999) (PT 101777 99999))"), "text_codes": figure(0, "OPENSHAPE", (0, 0), (0, 9), code="LC77") + text(0, "a", 0, 0, "TC77") + "(PINLABELLOC 1 TC77 (PT 0 0))(PINNUMNAMELOC 1 TC2 (PT 0 0))(PINNUMNAMELOC 1 TC1 (PT 0 0))(PINNUMNAMELOC 2 TC77 (PT 0 0))"}.items():
    files["draw_" + k] = {"x.lib": b".A\nF\n$SCH val1 (mine)\nONE\n1.0 2.0\n", "x.csa": archive(drawing(0, "ONE", "", v + term(1, 0, 0) + term(2, 900000, 0))).encode()}
other = archive(drawing(0, "DIODE", "", term(1, 0, 0) + term(2, 77, 0))).encode()
files |= {"beside_symbol": {"x.lib": plain, "symbol.csa": ARCHIVE.encode()}, "beside_any": {"x.lib": plain, "other.csa": ARCHIVE.encode()}, "beside_all": {"x.lib": plain, "x.csa": other, "symbol.csa": ARCHIVE.encode(), "a.csa": ARCHIVE.encode()}, "beside_none": {"x.lib": plain}, "beside_large": {"x.lib": plain, "x.CSA": ARCHIVE.encode()}, "beside_hidden": {"x.lib": plain, ".x.csa": ARCHIVE.encode()},
          "name_large": {"x.LIB": plain, "x.csa": ARCHIVE.encode()}, "cut": {"x.lib": plain, "x.csa": ARCHIVE[:-40].encode()}, "no_scm": {"x.lib": plain, "x.csa": b"(CADSTARPCB)\n"}, "csa_empty": {"x.lib": plain, "x.csa": b""}, "csa_junk": {"x.lib": plain, "x.csa": b"hello\n"}, "version_7": {"x.lib": files["attribute_own"]["x.lib"], "x.csa": archive(DRAWINGS, 7).encode()}, "no_drawings": {"x.lib": plain, "x.csa": archive("").encode()},
          "nothing_else": {"x.lib": b"hello there\n"}, "old_kicad": {"x.lib": b"EESchema-LIBRARY Version 2.4\n#encoding utf-8\n#\n# A\n#\nDEF A U 0 40 Y Y 1 F N\nF0 \"U\" 0 50 50 H V C CNN\nF1 \"A\" 0 -50 50 H V C CNN\nDRAW\nENDDRAW\nENDDEF\n#\n#End Library\n"}}


def made(r):
    """A library of random parts and the drawings for it."""
    shapes, pins = [], []
    for i in range(r.randint(1, 5)):
        inside, n = "", r.choice([0, 1, 2, 2, 3, 5, 12])
        spot = lambda: (r.randrange(-20, 20) * 63500, r.randrange(-20, 20) * 63500)
        if r.random() < .2: spot = lambda: (r.randrange(-999999, 999999), r.randrange(-999999, 999999))
        for j in range(r.randint(0, 4)):
            way = [spot()]
            for _ in range(r.randint(1, 4)): way.append(r.choice([pt(*spot()), pt(*spot()), f"({r.choice(['CW', 'ACW'])}SEMI {pt(*spot())})"]))
            inside += figure(j, r.choice(["OPENSHAPE", "OPENSHAPE", "OUTLINE", "SOLID"]), *way, code=r.choice(["LC0", "LC1", "LC2", "LC9"]))
        for j in range(1, n + 1): inside += term(j, *spot())
        for j in range(r.choice([0, 0, 1, 2])): inside += text(j, r.choice(["Plain", "two words", "it's 'low' now", "jgpq_Ag"]), *spot(), r.choice(["TC1", "TC2", "TC9"]), r.choice(SPOTS), r.choice([0, 90000, 180000, 270000]), r.random() < .2)
        for w in ["SYMBOL_NAME", "PART_NAME", "AT1", "AT2"]:
            if r.random() < .5: inside += place(w, *spot(), r.choice(SPOTS), r.choice([0, 90000, 180000]))
        shapes.append(drawing(i, f"S{i}", r.choice(["", "alt"]), inside, spot())); pins.append(n)
    out = r.choice(["", "# FORMAT 32\n"])
    for p in range(r.randint(1, 6)):
        out += f".P{p}{r.choice(['', ' (77)'])}{r.choice(['', ' :3'])}{r.choice(['', ' ;about it'])}\nFOOT{p}{r.choice(['', ' (b c)'])}\n"
        lines = ["*VALUE 4k7", "*PNM 1=A 2=B 3=C1", "*PLB 1=In 2='Out' 4=\"a b\"", "*EQU 1=2", "*NGS", "*NPV", "*STM U", "*MXP 4", "*SPI (a) b", "*PAC (c) d", "*one 1", "*Two 2", "$a (1)", "%b (2)", "@!c (3)", "~d (4)", "*SYM\n*INT 1 2", "*DFN P"]
        out += "".join(x + "\n" for x in r.sample(lines, r.randint(0, 9)))
        for _ in range(r.choice([0, 1, 1, 1, 2, 3])):
            g = r.randrange(len(pins)); n = max(1, pins[g] + (r.random() < .05))
            out += f"S{g}{r.choice(['', '', ' (alt)'])}\n" + " ".join(f"{r.randint(1, 30)}.{r.randint(0, 3)}{r.choice(['', '!' + r.choice('U I N Y Q P G T TI TD'.split())])}{r.choice(['', '', ':5'])}" for _ in range(n)) + "\n"
        for _ in range(r.choice([0, 0, 1, 2])): out += f"/{r.choice(['GND', 'VCC', '+5V', 'n'])} " + " ".join(f"{r.randint(1, 99)}.0" for _ in range(r.randint(1, 12))) + "\n"
        out += r.choice(["", "\n", "\n\n"])
    return {"x.lib": out.encode(), "x.csa": archive("".join(shapes)).encode()}


def changed(r, d):
    """Bytes of a file lost, doubled or changed."""
    for _ in range(r.choice([1, 1, 2, 4])):
        i = r.randrange(len(d) + 1); k = r.random()
        if k < .3: d = d[:i] + d[i + r.choice([1, 1, 2, 9]):]
        elif k < .6: d = d[:i] + r.choice(list(" \n&.(:;)*$%@~!/\"'=,0A\t\r") + ["\r\n", "&\n", ".END"]).encode() + d[i:]
        elif k < .8: rows = d.split(b"\n"); j = r.randrange(len(rows)); d = b"\n".join(rows[:j] + rows[j + 1:])
        else: rows = d.split(b"\n"); j = r.randrange(len(rows)); h = r.randrange(len(rows)); d = b"\n".join(rows[:j] + [rows[h]] + rows[j:])
    return d


r = random.Random(SEED)
for i in range(N): files[f"made-{SEED}-{i}"] = made(r)
base = [files[k] for k in ("full", "format", "units", "gate", "nodes", "order", "spaces", "quotes")]
for i in range(N):
    f = dict(r.choice(base)); f["x.lib"] = changed(r, f["x.lib"]); files[f"changed-{SEED}-{i}"] = f
# The same with the drawings changed, by the words and lists of theirs.
for i in range(N):
    f = made(r); s = f["x.csa"].decode()
    for _ in range(r.choice([1, 1, 2, 3])):
        kind = r.random(); m = r.choice(list(re.finditer(r'(?<=[ (])"?[^\s()"]+"?(?=[ )\n])' if kind < .6 else r"\([A-Z]", s)))
        if kind < .6: s = s[:m.start()] + r.choice(["", "", "0", "-1", "-7", "1", "77", "abc", '""', str(r.randrange(10 ** 6)), "99999999999999999999", r.choice(re.findall(r"[A-Z]+\d*", s))]) + s[m.end():]; continue
        deep, e = 0, m.start()
        while True:
            deep += (s[e] == "(") - (s[e] == ")"); e += 1
            if deep == 0 or e == len(s): break
        s = s[:m.start()] + (s[m.start():e] * 2 if kind < .75 else "") + s[e:]
    f["x.csa"] = s.encode() if r.random() < .9 else changed(r, s.encode()); files[f"drawn-{SEED}-{i}"] = f


def run(name):
    got = []
    with tempfile.TemporaryDirectory() as d:
        for cli, more in ((ORACLE, {}), (BIN, {"BLOOD_KICAD_NO_BRIDGE": "1"})):
            home = Path(d, "a" if cli == ORACLE else "b"); (home / "in").mkdir(parents=True)
            for f, data in files[name].items(): (home / "in" / f).write_bytes(data)
            lib = next(f for f in files[name] if f.lower().endswith(".lib"))
            q = subprocess.run([cli, "sym", "upgrade", "-o", str(home / "out.kicad_sym"), str(home / "in" / lib)], capture_output=True, env=dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "cfg"), **more), cwd=home, timeout=120)
            out = home / "out.kicad_sym"
            got.append((q.returncode, *(re.sub(r"(?m)^\d\d:\d\d:\d\d: ", "", x.decode("utf-8", "replace").replace(str(home), "~")) for x in (q.stdout, q.stderr)), out.read_bytes().decode("utf-8", "replace") if out.exists() else None))
    a, b = got
    if a == b: return name, "same", f"exit {a[0]}, {(a[3] or '').count(chr(10) + chr(9) + '(symbol ')} symbols"
    if "unsupported" in b[2] or "bridge" in b[2].lower(): return name, "left", b[2].strip()[:160]
    if a[0] < 0 and b[0] >= 0: return name, "crash", f"KiCad ends with signal {-a[0]}, ours with exit {b[0]}"
    return name, "differs", f"exit {a[0]}/{b[0]}\n" + "\n".join(list(difflib.unified_diff(*(f"{x[1]}-- errors\n{x[2]}-- file\n{x[3]}".splitlines() for x in got), "KiCad", "ours", lineterm="", n=2))[:40]) if os.environ.get("SHOW") else f"exit {a[0]}/{b[0]}"


names = [k for k in files if re.search(ONLY, k)]
with concurrent.futures.ThreadPoolExecutor(int(os.environ.get("JOBS", "6"))) as pool: rows = list(pool.map(run, names))
for name, state, why in rows: print(f"{state:8} {name}  {why}")
count = lambda s: sum(x[1] == s for x in rows)
print(f"CADSTAR parts: {count('same')} of {len(rows)} the same, {count('left')} left to KiCad, {count('crash')} crash it, {count('differs')} differ")
sys.exit(0 if rows and count("same") + count("crash") == len(rows) else 1)
