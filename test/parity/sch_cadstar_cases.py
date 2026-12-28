#!/usr/bin/env python3
"""CADSTAR schematics with texts, figures, documentation symbols, buses, nets and blocks in every position, for `sch_import_diff.py` and `project_survey.py`.

    sch_cadstar_cases.py SOURCE.csa FOLDER [COUNT] [SEED]     SOURCE: qa/data/eeschema/io/cadstar/issue26030_net_label_split.csa"""
import random, re, sys
from pathlib import Path

ALIGN = ["", "BOTTOMLEFT", "BOTTOMCENTER", "BOTTOMRIGHT", "CENTERLEFT", "CENTERCENTER", "CENTERRIGHT", "TOPLEFT", "TOPCENTER", "TOPRIGHT"]
WORDS = ["Plain", "two words", "it's 'low' now", "<@DATE1 Jan@> by <@REG_USERme@>", "<@DATE2 Feb@>", "<@NOPE@> a <@TIME", "<@UNITS SHORTmm@> wide", "<@COMPANY_NAME@>",
         "<@DESIGN TITLEold@>", "x <@VARIANT_NAMEq@> <@", '<@FROM_FILE""a/note.txt""hello@>!', '<@FROM_FILE""note.txt""other@>', '<@HYPERLINK""http://a.b""see <@LONG_JOBNAME9@>@>', "a~b c", "'x''y", "jgpq_Ag", ""]


def pt(r, far=8000000):
    return f"(PT {r.randrange(0, far, 63500)} {r.randrange(0, far, 63500)})"


def text(r, n, sheet, words):
    more = f" (ALIGN {a})" if (a := r.choice(ALIGN)) else ""
    if r.random() < .5:
        more += f" (ORIENT {r.choice([90000, 180000, 270000])})"
    if r.random() < .25:
        more += " (MIRROR)"
    return f'\n   (TEXT TX9{n} "{r.choice(words)}" {r.choice(["TC1", "TC8", "TC9"])} {sheet} {pt(r)}{more})'


def ring(r):
    out = [pt(r)]
    for _ in range(r.randint(1, 4)):
        k = r.random()
        way = r.choice(["ACW", "CW"])
        out.append(pt(r) if k < .5 else f"({way}SEMI {pt(r)})")
    return " ".join(out)


def figure(r, n, sheet):
    hole = f" (CUTOUT {ring(r)})" if r.random() < .3 else ""
    return f"\n   (FIGURE FIG9{n} {r.choice(['LC0', 'LC1'])} {sheet} ({r.choice(['OPENSHAPE', 'OUTLINE', 'SOLID'])} {ring(r)}{hole}))"


def label(r, chance=.5):
    """Where a net's or a bus's name is written."""
    if r.random() > chance:
        return ""
    more = f" (ALIGN {a})" if (a := r.choice(ALIGN)) else ""
    if r.random() < .5:
        more += f" (ORIENT {r.choice([90000, 180000, 270000])})"
    return f" (SIGLOC {r.choice(['TC1', 'TC8', 'TC9'])} {pt(r)}{more}{' (MIRROR)' if r.random() < .2 else ''})"


def spot(r, step=254000):
    return (r.randrange(0, 8000000, step), r.randrange(0, 8000000, step))


def at(p):
    return f"(PT {p[0]} {p[1]})"


def path(r, a, b):
    """The way of a connection: none, one that starts and ends elsewhere, a corner, or an arc."""
    k = r.random()
    if k < .25:
        return ""
    if k < .5:
        return f" (PATH {at(a)} {at((a[0], b[1]))} {at(b)})"
    if k < .65:
        return f" (PATH {at(spot(r))} {at(spot(r))})"
    if k < .8:
        return f" (PATH {at(a)} ({r.choice(['ACW', 'CW'])}SEMI {at(b)}))"
    return f" (PATH {at(a)} {at(spot(r))} {at(b)})"


def wiring(r, sheets, blocks):
    """Buses, and nets of bus ends, loose ends, junctions and block terminals. `blocks`: {sheet: [(block, terminal, place)]}"""
    out, buses = "", {s: [] for s in sheets}
    for k in range(r.randint(0, 4)):
        sheet, ring_ = r.choice(sheets), [spot(r) for _ in range(r.randint(2, 4))]
        shape = " ".join(at(p) if n == 0 or r.random() < .8 else f"({r.choice(['ACW', 'CW'])}SEMI {at(p)})" for n, p in enumerate(ring_))
        named = f' (BUSNAME "{r.choice(["DATA", "A" + str(k), "it\'s", "D[0..7]", ""])}"{label(r)})' if r.random() < .9 else ""
        out += f"\n  (BUS B{k} {r.choice(['LC0', 'LC1'])} {sheet} (OPENSHAPE {shape}){named})"
        buses[sheet].append((f"B{k}", ring_))
    for n in range(r.randint(1, 5)):
        name = f'\n   (SIGNAME "{r.choice(["CLK", "it\'s low", "D" + str(n), "a/b"])}{n}")' if r.random() < .7 else ""
        body, conns = "", ""
        for s in r.sample(sheets, r.randint(1, min(2, len(sheets)))):
            ends = []
            for k in range(r.randint(1, 4)):
                kind, p = r.random(), spot(r)
                if kind < .3 and buses[s]:
                    bus, ring_ = r.choice(buses[s])
                    q = r.choice(ring_)
                    p = (q[0] + r.choice([-254000, 254000]), q[1] + r.choice([-254000, 254000]))
                    e = f"BT{s[2:]}{k}"
                    body += f"\n   (BUSTERM {e} {bus} {at(q)} {at(p)}{label(r)})"
                elif kind < .6 and blocks.get(s):
                    block, term, p = blocks[s].pop()
                    e = f"BLKT{s[2:]}{k}"
                    body += f"\n   (BLOCKTERM {e} {block} {term}{label(r, .2)})"
                elif kind < .8:
                    e = f"J{s[2:]}{k}"
                    body += f"\n   (JPT {e} TC0 {s} {at(p)}{label(r)})"
                else:
                    e = f"D{s[2:]}{k}"
                    body += f"\n   (DANGLER {e} TC0 {s} {at(p)}{label(r)})"
                ends.append((e, p))
            for (a, pa), (b, pb) in zip(ends, ends[1:]):
                if r.random() < .85:
                    conns += f"\n   (CONN {a} {b} W0 {s if r.random() < .95 else 'NO_SHEET'}{path(r, pa, pb)}{' (CONLINECODE LC1)' if r.random() < .5 else ''})"
        out += f"\n  (NET N9{n}\n   (NETCODE W0)\n   (SIGNUM {90 + n}){name}{body}{conns}\n  )"
    return out


def hierarchy(r, s):
    """Sheets below sheets, each drawn as a block on the one above it and with a block of its own terminals."""
    out, sheets, blocks = "", ["SH0", "SH1"], {}
    for k in range(r.randint(1, 3)):
        child, above = f"SH{k + 2}", r.choice(sheets)
        s = s.replace('(SHEET SH1 "Sheet2")', f'(SHEET SH1 "Sheet2")\n  (SHEET {child} "Below {k}")', 1)
        (x, y), w, h = spot(r), r.randrange(508000, 3000000, 127000), r.randrange(508000, 3000000, 127000)
        box = f"(OUTLINE (PT {x} {y}) (PT {x + w} {y}) (PT {x + w} {y + h}) (PT {x} {y + h}) (PT {x} {y}))"
        for block, sheet, role in ((f"BLK{2 * k}", above, f"(CHILD {child})"), (f"BLK{2 * k + 1}", child, f"(PARENT {above})")):
            terms = ""
            for t in range(r.randint(0, 4)):
                p = r.choice([(x, y + r.randrange(0, h, 63500)), (x + w, y + r.randrange(0, h, 63500)), (x + r.randrange(0, w, 63500), y), (x + r.randrange(0, w, 63500), y + h), (x + 63500, y + 127000), (x - 254000, y + 127000)])
                terms += f"\n   (TERMINAL {t} TC0 {at(p)}{r.choice(['', ' (ORIENT 90000)', ' (ORIENT 180000)', ' (ORIENT 270000)'])})"
                blocks.setdefault(sheet, []).append((block, t, p))
            where = label(r).replace("SIGLOC", "ATTRLOC")
            out += f'\n  (BLOCK {block} TC0 {sheet} {role} (BLOCKNAME "Block {k}"{where}){terms}\n   (FIGURE FIG0 LC1 {sheet} {box}))'
        sheets.append(child)
    if r.random() < .2:
        out += '\n  (BLOCK BLK9 TC0 SH0 (CHILD NO_LINK) (BLOCKNAME "Loose") (FIGURE FIG0 LC1 SH0 (OUTLINE (PT 0 0) (PT 254000 0) (PT 254000 254000) (PT 0 0))))'
    return s, out, sheets, blocks


def case(source, seed):
    r = random.Random(seed)
    s = source.replace('(JOBTITLE "")', f'(JOBTITLE "{r.choice(["", "My job", "Board 7"])}")')
    s = s.replace("   (TEXTCODE TC1 ", '   (TEXTCODE TC8 "Small" 12700 101600 0)\n   (TEXTCODE TC9 "Bold" 12700 254000 127000 (FONT "Arial" 700 0))\n   (TEXTCODE TC1 ', 1)
    # Few with fields: their size on the page is KiCad's guess.
    words = WORDS if r.random() < .5 else [w for w in WORDS if "<@" not in w]
    sheets = ["SH0", "SH0", "SH1", "ALL_SHEETS"]
    defs = ""
    for d in range(r.randint(1, 3)):
        defs += f'\n  (SYMDEF L9{d} "NOTE{d}" "" {pt(r)}' + "".join(figure(r, k, "NO_SHEET") for k in range(r.randint(0, 2))) + "".join(text(r, k, "NO_SHEET", words) for k in range(r.randint(0, 2))) + ")"
    drawn = "".join(figure(r, k, r.choice(sheets)) for k in range(r.randint(0, 3))) + "".join(text(r, k, r.choice(sheets), words) for k in range(r.randint(1, 6)))
    for k in range(r.randint(0, 3)):
        more = "".join([f" (ORIENT {r.choice([90000, 180000, 270000])})" if r.random() < .5 else "", " (MIRROR)" if r.random() < .3 else "", f" (SCALE {r.choice(['1 2', '2 1', '3 4'])})" if r.random() < .3 else ""])
        drawn += f"\n  (DOCSYMBOL DS{k} L9{r.randint(0, 3)} {r.choice(sheets)} {pt(r)}{more})"
    if r.random() < .3:
        drawn += '\n  (VHIERARCHY (VMASTER V1 "Main" "the lot") (VARIANT V0 V1 "Lite" "less"))'
    on, blocks = ["SH0", "SH1"], {}
    if r.random() < .5:
        s, more, on, blocks = hierarchy(r, s)
        drawn += more
    if r.random() < .8:
        drawn += wiring(r, on, blocks)
    return s.replace("\n (LIBRARY", "\n (LIBRARY" + defs, 1).replace("\n (SCHEMATIC", "\n (SCHEMATIC" + drawn, 1)


def main():
    source, folder = Path(sys.argv[1]).read_text("latin1"), Path(sys.argv[2])
    folder.mkdir(parents=True, exist_ok=True)
    first = int(sys.argv[4]) if len(sys.argv) > 4 else 0
    for n in range(first, first + (int(sys.argv[3]) if len(sys.argv) > 3 else 20)):
        (folder / f"cad{n:03}.csa").write_text(case(source, n), "latin1")


if __name__ == "__main__":
    main()
