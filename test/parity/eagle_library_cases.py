#!/usr/bin/env python3
"""Writes Eagle libraries with what real ones seldom have: names used twice, missing parts, damage, odd pads and texts.

    eagle_library_cases.py FOLDER

Then: foreign_library_diff.py CLI FOLDER"""
import os, re, sys

HERE = os.path.dirname(os.path.abspath(__file__))
# The library with many kinds of symbols that the schematics are tested with.
MIX = re.search(r"lib='''<library name=\"mix\">(.*?)</library>'''", open(HERE + "/sch_eagle_cases.py").read(), re.S)[1]
NAMES = {1: "Top", 2: "Route2", 15: "Route15", 16: "Bottom", 20: "Dimension", 21: "tPlace", 22: "bPlace", 25: "tNames", 26: "bNames", 27: "tValues", 28: "bValues",
         29: "tStop", 30: "bStop", 31: "tCream", 39: "tKeepout", 41: "tRestrict", 42: "bRestrict", 43: "vRestrict", 46: "Milling", 48: "Document", 51: "tDocu", 94: "Symbols", 95: "Names", 96: "Values", 200: "own"}
os.makedirs(sys.argv[1], exist_ok=True)


def layers(order=NAMES, off=()):
    return "<layers>" + "".join(f'<layer number="{n}" name="{NAMES[n]}" color="4" fill="1" visible="yes" active="{"no" if n in off else "yes"}"/>' for n in order) + "</layers>"


def save(name, library, lay=None, head='<?xml version="1.0" encoding="utf-8"?>\n<!DOCTYPE eagle SYSTEM "eagle.dtd">\n', tail=""):
    text = f'{head}<eagle version="9.6.2"><drawing>{layers() if lay is None else lay}{library}</drawing></eagle>{tail}\n'
    open(os.path.join(sys.argv[1], name + ".lbr"), "w").write(text)


def packs(*all): return "<library><packages>" + "".join(f'<package name="{n}">{b}</package>' for n, b in all) + "</packages><symbols/><devicesets/></library>"
def wire(layer, width="0.2", more=""): return f'<wire x1="0" y1="0" x2="2" y2="1" width="{width}" layer="{layer}"{more}/>'


def sets(*all, symbols=None):
    one = '<symbol name="S"><wire x1="0" y1="0" x2="2.54" y2="0" width="0.254" layer="94"/><pin name="P" x="0" y="0"/></symbol>'
    return f'<library><packages><package name="K"/></packages><symbols>{one if symbols is None else symbols}</symbols><devicesets>' + "".join(all) + "</devicesets></library>"


def dset(name, devices, prefix="U", gates='<gate name="G" symbol="S" x="0" y="0"/>', more=""):
    return f'<deviceset name="{name}"{f" prefix={chr(34)}{prefix}{chr(34)}" if prefix else ""}{more}><gates>{gates}</gates><devices>{devices}</devices></deviceset>'


def dev(name="", package="K", techs='<technology name=""/>'):
    return f'<device name="{name}"{f" package={chr(34)}{package}{chr(34)}" if package else ""}><technologies>{techs}</technologies></device>'


save("mix", f"<library>{MIX}</library>")
save("widths", packs(*[(f"w{n}", wire(n, "0") + wire(n, "-1")) for n in NAMES]))
save("arcs", packs(*[(f"c{i}", wire(21, "0.1", f' curve="{c}"')) for i, c in enumerate(["90", "-90", "180", "-180", "359", "0.001"])]))
save("flat_arc", packs(("a", wire(21)), ("b", wire(21, "0.1", ' curve="0"')), ("c", wire(21))))
save("copper_order", packs(*[(f"s{n}", f'<smd name="1" x="0" y="0" dx="1" dy="2" layer="{n}"/>' + wire(n)) for n in (1, 2, 15, 16)]), layers([1, 16, 2, 15]))
save("copper_off", packs(*[(f"s{n}", f'<smd name="1" x="0" y="0" dx="1" dy="2" layer="{n}"/>' + wire(n)) for n in (1, 2, 15, 16)]), layers(off=(2, 15)))
save("pads", packs(*[(f"{s}{r}", f'<pad name="{s}" x="1" y="2" drill="0.8" {d} shape="{s}" rot="R{r}"/>') for s in ("square", "round", "octagon", "long", "offset") for r in (0, 30, 90) for d in ('diameter="1.5"',)],
     ("bare", '<pad name="1" x="0" y="0" drill="1"/><hole x="3" y="3" drill="2"/><hole x="4" y="4" drill="0"/>'), ("first", '<pad name="A!B!" x="0" y="0" drill="1" first="yes" stop="no" thermals="no"/>')))
save("smds", packs(*[(f"r{r}", f'<smd name="{r}" x="1" y="1" dx="2" dy="1" layer="1" roundness="{r}" rot="R45"/>') for r in (0, 1, 50, 100)], ("no", '<smd name="1" x="0" y="0" dx="1" dy="1" layer="16" stop="no" cream="no"/><smd name="2" x="0" y="0" dx="0" dy="1" layer="1"/>')))
save("texts", packs(*[(f"t{i}", f'<text x="1" y="2" size="1.27" layer="{l}" ratio="{k}"{m}>{t}</text>') for i, (l, k, m, t) in enumerate([(25, 8, "", "&gt;NAME"), (25, 8, "", "&gt;name"), (26, 20, ' rot="MR90"', "&gt;NAME"),
     (27, 8, ' rot="SR180" align="center"', "&gt;VALUE"), (21, 8, ' font="vector" align="top-right"', "two\nlines"), (21, 8, "", "&gt;PART"), (200, 8, "", "lost"), (21, 0, "", "")])], ("twice", '<text x="1" y="2" size="1" layer="25">&gt;NAME</text><text x="3" y="4" size="2" layer="25">&gt;NAME</text>')))
save("areas", packs(*[(f"a{l}{p}", f'<polygon width="0.1" layer="{l}"{f" pour={chr(34)}{p}{chr(34)}" if p else ""}><vertex x="0" y="0" curve="33"/><vertex x="4" y="0"/><vertex x="4" y="3" curve="-70"/></polygon><rectangle x1="0" y1="0" x2="1" y2="2" layer="{l}" rot="R20"/><circle x="0" y="0" radius="1" width="0.1" layer="{l}"/><circle x="2" y="0" radius="1" width="0" layer="{l}"/>') for l in (1, 2, 21, 29, 41, 43, 200) for p in ("", "cutout")],
     ("few", '<polygon width="0.1" layer="1"><vertex x="0" y="0"/><vertex x="1" y="0"/></polygon>')))
save("names", packs(("a/b:c", ""), ("x y", ""), ("&lt;p&gt;|?*", ""), ("", "")))
save("package_twice", packs(("A", ""), ("B", ""), ("A", ""), ("C", "")))
save("package_damaged", packs(("A", ""), ("B", '<wire x1="0" layer="21"/>'), ("C", "")))
save("description", packs(("A", "<description>&lt;b&gt;Bold&lt;/b&gt;&lt;p&gt;next &amp;amp; last&lt;ul&gt;&lt;li&gt;x&lt;/ul&gt;</description>")))
save("no_library", "")
save("no_layers", packs(("A", wire(21))), lay="")
save("no_packages", "<library><symbols/></library>")
save("with_description", "<library><description>all</description><packages/><symbols/><devicesets/></library>")
save("star", sets(dset("A*B", dev("1")), dset("AB", dev("1", "")), dset("A", dev("B1"))))
save("case", sets(dset("abc", dev()), dset("ABC", dev())))
save("no_symbol", sets(dset("A", dev(), gates='<gate name="G" symbol="NONE" x="0" y="0"/><gate name="H" symbol="S" x="0" y="0"/>')))
save("no_prefix", sets(dset("A", dev(), prefix=""), dset("B", dev(package=""))))
save("technologies", sets(dset("A", dev("x", techs='<technology name=""><attribute name="MPN" value="1"/></technology><technology name="T"><attribute name="mpn" value="2"/><attribute name="Value" value="v"/></technology><technology name="U"><attribute name="NEW" value="3"/><attribute name="EMPTY" value=""/></technology>'))))
save("technology_twice", sets(dset("A", dev("x", techs='<technology name="T"/>') + dev("xT"))))
save("letters", sets(dset("A/B C:D", dev("{x}")), dset("µ", dev())))
save("power", sets(dset("VCC", dev(package="")), symbols='<symbol name="S"><pin name="VCC" x="0" y="0" direction="sup"/><text x="0" y="1" size="1.778" layer="96">&gt;VALUE</text></symbol>'))
save("bows", sets(dset("A", dev()), symbols='<symbol name="S">' + "".join(f'<wire x1="{-2.4669 * s}" y1="-1.8504" x2="0" y2="-1.0161" width="{w}" layer="94" curve="{-37 * s}" cap="{c}"/>' for s in (1, -1) for w, c in ((0.254, "flat"), (30, "flat"), (0, "round"))) + '<circle x="0" y="0" radius="1" width="0" layer="94"/><rectangle x1="0" y1="0" x2="1" y2="2" layer="94" rot="R45"/><frame x1="0" y1="0" x2="100" y2="80" columns="3" rows="2" layer="94"/></symbol>'))
save("no_header", sets(dset("A", dev())), head="")
save("comment_first", sets(dset("A", dev())), head="<!-- a -->\n")
save("cut", sets(dset("A", dev())), tail="<")
open(os.path.join(sys.argv[1], "words.lbr"), "w").write("not a library\n")
open(os.path.join(sys.argv[1], "empty.lbr"), "w").write("")
open(os.path.join(sys.argv[1], "unclosed.lbr"), "w").write('<?xml version="1.0"?>\n<eagle version="9"><drawing>\n')
open(os.path.join(sys.argv[1], "old.lbr"), "wb").write(bytes([0x10, 0x80]) + bytes(60))
