#!/usr/bin/env python3
"""Footprints with words KiCad does not take as they stand, against kicad-cli: unknown layers, fields without a name,
groups of things that are not there, empty texts.

    footprint_words.py OURS KICAD [--show]

One footprint, changed in one way per case, as a library (fp upgrade, fp downgrade to 10.0 and 9.0) and on a board
(pcb upgrade, pcb downgrade), by exit code and the whole file without ids. The bridge is off. On a board KiCad refuses
unknown layers outside pads, which is not compared here."""
import concurrent.futures as cf, difflib, os, re, subprocess, sys, tempfile
from pathlib import Path

OURS, KICAD = map(os.path.abspath, [a for a in sys.argv[1:] if a != "--show"][:2])
SHOW = "--show" in sys.argv
U = lambda n: "00000000-0000-4000-8000-%012d" % n
FX = "(effects (font (size 1 1) (thickness 0.15)))"
HEAD = '(version 20261031) (generator "pcbnew") (generator_version "10.99") '
LINE = f'(fp_line (start 0 0) (end 1 1) (stroke (width 0.1) (type solid)) (layer "F.Fab") (uuid "{U(35)}"))'
GROUP = f'(group "grp" (uuid "{U(36)}") (members "{U(35)}"))'
PAD = '(pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu")'
field = lambda name, value, n: f'(property "{name}" "{value}" (at 0 3 0) (layer "F.Fab") (uuid "{U(n)}") {FX})'
PLAIN = (f'(footprint "X" {HEAD}(layer "F.Cu") (descr "about") (tags "t g") (property "Reference" "R" (at 0 0 0) (layer "F.SilkS") (uuid "{U(30)}") {FX}) '
         f'(property "Value" "X" (at 0 2 0) (layer "F.Fab") (uuid "{U(31)}") {FX}) {field("Maker", "who", 33)} (attr smd) (net_tie_pad_groups "1") '
         f'(fp_text user "word" (at 0 4 0) (layer "F.Fab") (uuid "{U(34)}") {FX}) {LINE} {GROUP} {PAD} (uuid "{U(32)}")) '
         f'(embedded_fonts no) (model "m.step" (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0))))\n')
ZONE = (f'(zone (layers LAYERS) (uuid "{U(60)}") (hatch edge 0.5) (connect_pads (clearance 0)) (min_thickness 0.25) (keepout (tracks not_allowed) (vias not_allowed) (pads not_allowed) '
        '(copperpour not_allowed) (footprints allowed)) (fill (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1)))) ')


def put(a, b, text=PLAIN):
    assert text.count(a) >= 1, a
    return text.replace(a, b, 1)


members = lambda *ids: put(GROUP, GROUP.replace(f'"{U(35)}"', " ".join(f'"{i}"' for i in ids)))
pads = lambda *names: put(PAD, PAD.replace('"F.Cu"', " ".join(f'"{n}"' for n in names)))
line = lambda name: put(LINE, LINE.replace("F.Fab", name))
# Those with the letter L have unknown layers outside pads, which a board does not open with.
CASES = {
    "plain": PLAIN, "L line": line("zz"), "L text": put('(layer "F.SilkS")', '(layer "zz")'), "L knockout": put('"word" (at 0 4 0) (layer "F.Fab")', '"word" (at 0 4 0) (layer "zz" knockout)'),
    "L of its own": put('(layer "F.Cu")', '(layer "zz")'), "on the back": put('(layer "F.Cu")', '(layer "B.Cu")'), "L on silk": put('(layer "F.Cu")', '(layer "F.SilkS")'),
    "L name people see": line("F.Silkscreen"), "L a set": line("*.Cu"), "L User.46": line("User.46"), "L User.45": line("User.45"),
    "pad nowhere": pads("zz"), "pad half": pads("F.Cu", "zz"), "pad two unknown": pads("zz", "yy", "F.Mask"), "L pad Inner1": pads("Inner1.Cu"), "L pad Inner14": pads("Inner14.Cu"), "L pad all inner": pads("*In.Cu"),
    "pad In31": pads("In31.Cu"), "pad In30": pads("In30.Cu"), "pad through In31": put(PAD, '(pad "1" thru_hole rect (at 0 0) (size 1 1) (drill 0.5) (layers "In31.Cu" "F.Mask")'), "pad through In31, F.Cu": put(PAD, '(pad "1" thru_hole rect (at 0 0) (size 1 1) (drill 0.5) (layers "In31.Cu" "F.Cu")'), "pad In62, F.Cu": pads("In62.Cu", "F.Cu"), "pad In63": pads("In63.Cu"), "pad sets": pads("*.Cu", "*.Mask", "*.Paste"), "pad through nowhere": put(PAD, '(pad "1" thru_hole rect (at 0 0) (size 1 1) (drill 0.5) (layers "zz")'),
    **{f"pad through {' '.join(n) or 'nothing'}": put(PAD, '(pad "1" thru_hole rect (at 0 0) (size 1 1) (drill 0.5) (layers ' + " ".join(f'"{x}"' for x in n) + ")") for n in (["F.Cu"], ["B.Cu"], ["F.Mask"], ["F.Cu", "zz"], ["zz", "F.Mask", "B.Mask"], ["F&B.Cu", "*.Mask"], [])},
    **{f"pad on {' '.join(n)}": pads(*n) for n in (["F.Mask", "B.Mask"], ["B.Mask", "F.Mask", "F.Cu"], ["F.Cu", "B.Cu"], ["F.Cu", "B.Cu", "zz"], ["F&B.Cu", "F.Mask"], ["F.Cu", "In1.Cu", "B.Cu"], ["F.Cu", "In3.Cu", "B.Cu"], ["F.Cu", "*.Cu"],
        ["F.Cu", "F.Mask", "B.Mask", "F.Paste", "B.Paste"], ["F.Mask", "*.Mask", "F.Cu"], ["User.1", "B.Mask", "F.Mask", "Dwgs.User"], ["B.Cu", "F.Fab", "B.Fab", "F.CrtYd", "B.CrtYd", "F.SilkS", "B.SilkS", "F.Adhes", "B.Adhes"])},
    "box without an id": put(LINE, LINE + f' (fp_text_box "box" (start 0 0) (end 9 9) (margins 1 1 1 1) (layer "F.Fab") {FX} (border yes) (stroke (width 0.1) (type solid)))'),
    "hole nowhere": put(PAD, '(pad "1" np_thru_hole rect (at 0 0) (size 1 1) (drill 0.5) (layers "zz")'),
    **{f"L zone on {' '.join(n)}": put(PAD, ZONE.replace("LAYERS", " ".join(f'"{x}"' for x in n)) + PAD) for n in (["*.Cu"], ["F&B.Cu"], ["F.Cu", "In3.Cu"], ["In3.Cu"], ["F.Mask", "B.Mask"], ["F.Cu", "F.Mask", "B.Mask"], ["Dwgs.User"], ["Dwgs.User", "User.1"])},
    "L zone nowhere": put(PAD, ZONE.replace("LAYERS", '"zz"') + PAD), "L zone half": put(PAD, ZONE.replace("LAYERS", '"F.Cu" "zz"') + PAD),
    "no name": put('"Maker"', '""'), "no reference": put('"Reference"', '""'), "no value": put('"Value"', '""'),
    "two without names": put(field("Maker", "who", 33), field("", "who", 33) + field("", "two", 37)), "named, then not": put(field("Maker", "who", 33), field("Maker", "who", 33) + field("", "two", 37)),
    "not, then named": put(field("Maker", "who", 33), field("", "who", 33) + field("Maker", "two", 37)), "Field42 too": put(field("Maker", "who", 33), field("", "who", 33) + field("Field42", "two", 37)),
    "fields of KiCad, then not": put(field("Maker", "who", 33), field("Datasheet", "d", 33) + field("Description", "e", 38) + field("", "two", 37)),
    "three, one twice": put(field("Maker", "who", 33), field("", "a", 33) + field("Maker", "b", 37) + field("Maker", "c", 38) + field("", "d", 39)),
    "member gone": members(U(99)), "one member gone": members(U(35), U(99)), "member is no id": members("zz"), "no members": members(), "member twice": members(U(35), U(35)), "member of itself": members(U(35), U(36)),
    "pad and field": members(U(35), U(32), U(30)), "group of a group": put(GROUP, GROUP + f' (group "up" (uuid "{U(50)}") (members "{U(36)}"))'),
    "group of an empty one": put(GROUP, f'(group "grp" (uuid "{U(36)}") (members "{U(99)}")) (group "up" (uuid "{U(50)}") (members "{U(36)}"))'),
    "capitals": members("00000000-0000-4ABC-8000-000000000035").replace(U(35), "00000000-0000-4abc-8000-000000000035"),
    "group without an id": put(f'"grp" (uuid "{U(36)}")', '"grp" (uuid "zz")'), "no description": put('"about"', '""'), "no tags": put('"t g"', '""'), "no tie": put('(net_tie_pad_groups "1")', '(net_tie_pad_groups "")'),
    "half a tie": put('(net_tie_pad_groups "1")', '(net_tie_pad_groups "" "1")'), "half a tie, last": put('(net_tie_pad_groups "1")', '(net_tie_pad_groups "1" "")'), "two empty ties": put('(net_tie_pad_groups "1")', '(net_tie_pad_groups "" "")'),
    "no model": put('"m.step"', '""'),
}
BOARD = ('(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6) (legacy_teardrops no)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (13 "F.Paste" user) '
         '(15 "B.Paste" user) (1 "F.Mask" user) (3 "B.Mask" user) (5 "F.SilkS" user "F.Silkscreen") (25 "Edge.Cuts" user) (35 "F.Fab" user)) (setup (pad_to_mask_clearance 0)) FOOTPRINT (embedded_fonts no))\n')
JOBS = [("fp", "upgrade", ""), ("fp", "downgrade", "10.0"), ("fp", "downgrade", "9.0"), ("pcb", "upgrade", ""), ("pcb", "downgrade", "10.0"), ("pcb", "downgrade", "9.0")]
ID = re.compile(r"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}")


def run(cli, kind, what, target, text, place):
    d = Path(tempfile.mkdtemp(dir=place))
    env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")} | {"BLOOD_KICAD_NO_BRIDGE": "1"}
    if kind == "fp":
        given, made = "l.pretty", "out.pretty"
        (d / given).mkdir(); (d / given / "X.kicad_mod").write_text(text)
        result = d / (given if what == "upgrade" else made) / "X.kicad_mod"
    else:
        given, made = "b.kicad_pcb", "out.kicad_pcb"
        (d / given).write_text(BOARD.replace("FOOTPRINT", text.replace(HEAD, "").replace('(layer "F.Cu")', f'(layer "F.Cu") (uuid "{U(1)}") (transform (translate 50 50) (rotate 0) (scale 1 1))', 1).replace('(layer "B.Cu")', f'(layer "B.Cu") (uuid "{U(1)}") (transform (translate 50 50) (rotate 0) (scale 1 1))', 1).strip()))
        result = d / (given if what == "upgrade" else made)
    more = [] if what == "upgrade" else ["--target", target, "-o", made]
    code = subprocess.run([cli, kind, what, "--force", *more, given], cwd=d, env=env, capture_output=True, timeout=60).returncode
    return code, ID.sub("ID", result.read_text()) if result.exists() else ""


def one(job):
    (kind, what, target), name, place = job
    a, b = (run(c, kind, what, target, CASES[name], place) for c in (OURS, KICAD))
    lines = [x.replace("\t", "") for x in difflib.unified_diff(a[1].split("\n"), b[1].split("\n"), lineterm="", n=0) if not x.startswith(("---", "+++", "@@"))]
    return a == b, f"{kind} {what} {target} {name}: ours {a[0]}, KiCad {b[0]} " + " ~ ".join(lines)[:400]


def main():
    with tempfile.TemporaryDirectory(prefix="fpw-", dir=os.environ.get("BP_TMP")) as place:
        jobs = [(j, n, place) for j in JOBS for n in CASES if j[0] == "fp" or not n.startswith("L ")]
        with cf.ThreadPoolExecutor(int(os.environ.get("SURVEY_JOBS", 6))) as pool:
            done = list(pool.map(one, jobs))
    for same, line in done:
        if not same or SHOW: print("same   " if same else "DIFFERS", line)
    print(f"{sum(d[0] for d in done)} same of {len(done)}")
    sys.exit(not all(d[0] for d in done))


if __name__ == "__main__":
    main()
