#!/usr/bin/env python3
"""Boards with items on layers they do not have, which KiCad does not open, against kicad-cli.

    unknown_layers.py OURS KICAD [--show]             made boards through every kind of board command: exit code, messages, the board written
    unknown_layers.py OURS KICAD --boards FOLDER...   which of the boards there are refused for it

The bridge is off."""
import concurrent.futures as cf, os, re, subprocess, sys, tempfile
from pathlib import Path
import footprint_words as fw

OURS, KICAD, SHOW = fw.OURS, fw.KICAD, fw.SHOW
SAID = "undefined layers"
CLOCK = re.compile(r"^\d\d:\d\d:\d\d (?:[AP]M)?: ", re.M)
ST = "(stroke (width 0.1) (type solid))"
BASE = fw.BOARD.replace("FOOTPRINT", fw.PLAIN.replace(fw.HEAD, "").replace('(layer "F.Cu")', f'(layer "F.Cu") (uuid "{fw.U(1)}") (transform (translate 50 50) (rotate 0) (scale 1 1))', 1).strip())
END = BASE.rstrip().rfind(")")
N = iter(range(200, 400))


def put(a, b):
    assert a in BASE, a
    return BASE.replace(a, b, 1)


def add(*items):
    """The board with more items, each with an id."""
    with_id = lambda i, u: i if "(uuid" in i else i.replace(f" {fw.FX}", f" {u} {fw.FX}", 1) if i.startswith("(gr_text") else f"{i[:-1]} {u})"
    return BASE[:END] + "".join("\n  " + with_id(i, f'(uuid "{fw.U(next(N))}")') for i in items) + ")\n"


line = lambda layer: f'(gr_line (start 0 0) (end 1 1) {ST} (layer "{layer}"))'
text = lambda layer: f'(gr_text "a" (at 0 0) (layer {layer}) {fw.FX})'
DIM = (f'(dimension (type aligned) (layer "zz") (pts (xy 0 0) (xy 9 0)) (height 3) (gr_text "9" (at 4 2) (layer "zz") {fw.FX}) (format (prefix "") (suffix "") (units 3) (units_format 1) (precision 4)) '
       '(style (thickness 0.1) (arrow_length 1.27) (text_position_mode 0) (extension_height 0.5) (extension_offset 0.5) (keep_text_aligned yes)))')
CASES = {
    "none": BASE, "line": add(line("zz")), "two": add(line("zz"), line("yy"), line("zz")), "no name": add(line("")), "small and large": add(line("b"), line("B"), line("é"), line("a b")), "Rescue": add(line("Rescue")),
    "User.9": add(line("User.9")), "User.46": add(line("User.46")), "inner not there": add(line("In5.Cu")), "inner past the last": add(line("In31.Cu")), "inner past all": add(line("In62.Cu"), line("In63.Cu")), "name people see": add(line("F.Silkscreen")), "a set": add(line("*.Cu")),
    "text": add(text('"zz"')), "text cut out": add(text('"zz" knockout')), "a text that says so": add(f'(gr_text "(layer \\"zz\\")" (at 0 0) (layer "F.Fab") {fw.FX})'),
    "track": add('(segment (start 0 0) (end 1 1) (width 0.2) (layer "zz") (net ""))'), "arc": add('(arc (start 0 0) (mid 1 0) (end 1 1) (width 0.2) (layer "zz") (net ""))'),
    "via": add('(via (at 0 0) (size 1) (drill 0.5) (layers "zz" "B.Cu") (net ""))'), "via, both": add('(via blind (at 0 0) (size 1) (drill 0.5) (layers "zz" "yy") (net ""))'),
    # KiCad's own imports write this name where the other file does not describe a layer.
    "UNDEFINED": add(line("UNDEFINED")), "via, UNDEFINED": add('(via (at 0 0) (size 1) (drill 0.5) (layers "UNDEFINED" "UNDEFINED") (net ""))'), "zone UNDEFINED": add(fw.ZONE.replace("(layers LAYERS)", '(layer "UNDEFINED")').strip()),
    "pad UNDEFINED": put(fw.PAD, fw.PAD.replace('"F.Cu"', '"UNDEFINED"')), "backdrill UNDEFINED": put(fw.PAD, '(pad "1" thru_hole circle (at 0 0) (size 1 1) (drill 0.5) (backdrill (size 0.7) (layers "UNDEFINED" "B.Cu")) (layers "*.Cu")'),
    "pad, name people see": put(fw.PAD, fw.PAD.replace('"F.Cu"', '"Top one"')).replace('(0 "F.Cu" signal)', '(0 "F.Cu" signal "Top one")'), "line, name people see": add(line("Top one")).replace('(0 "F.Cu" signal)', '(0 "F.Cu" signal "Top one")'),
    "zone": add(fw.ZONE.replace("LAYERS", '"zz"').strip()), "zone, one layer": add(fw.ZONE.replace("(layers LAYERS)", '(layer "zz")').strip()), "dimension": add(DIM),
    "box": add(f'(gr_text_box "a" (start 0 0) (end 9 9) (margins 1 1 1 1) (layer "zz") {fw.FX} (border no))'), "in a part": put('(layer "F.Fab") (uuid "%s")' % fw.U(35), '(layer "zz") (uuid "%s")' % fw.U(35)),
    "field": put('(layer "F.SilkS")', '(layer "zz")'), "part": put(f'(layer "F.Cu") (uuid "{fw.U(1)}")', f'(layer "zz") (uuid "{fw.U(1)}")'), "pad": put(fw.PAD, fw.PAD.replace('"F.Cu"', '"F.Cu" "zz"')),
    **{f"zone{w} {' '.join(n)}": (add if not w else lambda z: put(fw.PAD, z + " " + fw.PAD))(fw.ZONE.replace("LAYERS", " ".join(f'"{x}"' for x in n)).strip()) for w in ("", " in a part") for n in (["F.Cu", "zz"], ["F.Mask", "zz"],
        ["F.Cu", "F.Mask"], ["zz", "F.Mask", "F.Cu"], ["*.Mask"], ["F.Mask", "B.Mask"], ["F.SilkS", "Dwgs.User", "yy"], ["Dwgs.User"], ["Dwgs.User", "Eco1.User"], ["*.Cu"], ["F&B.Cu"], ["F.Cu", "In3.Cu"], ["In3.Cu"], ["B.Cu", "In3.Cu"], ["Dwgs.User", "Edge.Cuts"], ["Dwgs.User", "zz"], ["Dwgs.User", "In3.Cu"], ["In5.Cu", "In3.Cu", "zz"], ["B.Mask", "F.Paste", "F.Mask", "B.Paste"])},
    "zone, half": add(fw.ZONE.replace("LAYERS", '"F.Cu" "zz"').strip()), "zone, name people see": add(fw.ZONE.replace("LAYERS", '"Top one"').strip()).replace('(0 "F.Cu" signal)', '(0 "F.Cu" signal "Top one")'),
    **{f"{w}, drill {a} {b}": (put(fw.PAD, f'(pad "1" thru_hole circle (at 0 0) (size 1 1) (drill 0.5) ({d} (size 0.7) (layers "{a}" "{b}")) (layers "*.Cu")') if w == "pad" else add(f'(via (at 0 0) (size 1) (drill 0.5) ({d} (size 0.7) (layers "{a}" "{b}")) (layers "F.Cu" "B.Cu") (net ""))'))
       for w in ("pad", "via") for d, a, b in (("backdrill", "UNDEFINED", "F.Cu"), ("backdrill", "B.Cu", "UNDEFINED"), ("tertiary_drill", "UNDEFINED", "UNDEFINED"), ("tertiary_drill", "B.Cu", "UNDEFINED"), ("backdrill", "B.Cu", "F.Cu"), ("tertiary_drill", "F.Cu", "B.Cu"))},
    "pad, backdrill": put(fw.PAD, '(pad "1" thru_hole circle (at 0 0) (size 1 1) (drill 0.5) (backdrill (size 0.7) (layers "zz" "B.Cu")) (layers "*.Cu")'),
}
WAYS = {
    "upgrade": "pcb upgrade --force b.kicad_pcb", "downgrade 10.0": "pcb downgrade --force --target 10.0 -o o.kicad_pcb b.kicad_pcb", "downgrade 9.0": "pcb downgrade --force --target 9.0 -o o.kicad_pcb b.kicad_pcb",
    "drc": "pcb drc -o o b.kicad_pcb", "gerbers": "pcb export gerbers -o g/ b.kicad_pcb", "gerber": "pcb export gerber -l F.Cu -o o b.kicad_pcb", "drill": "pcb export drill -o g/ b.kicad_pcb", "svg": "pcb export svg -l F.Cu --mode-multi -o g/ b.kicad_pcb",
    "pdf": "pcb export pdf -l F.Cu --mode-single -o o b.kicad_pcb", "pos": "pcb export pos -o o b.kicad_pcb", "stats": "pcb export stats -o o b.kicad_pcb", "ipcd356": "pcb export ipcd356 -o o b.kicad_pcb", "ipc2581": "pcb export ipc2581 -o o b.kicad_pcb",
    "odb": "pcb export odb -o o.zip b.kicad_pcb", "gencad": "pcb export gencad -o o b.kicad_pcb", "step": "pcb export step -o o.step b.kicad_pcb", "vrml": "pcb export vrml -o o.wrl b.kicad_pcb",
}


def run(cli, command, cwd):
    env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")} | {"BLOOD_KICAD_NO_BRIDGE": "1"}
    r = subprocess.run([cli, *command], cwd=cwd, env=env, capture_output=True, text=True, timeout=200)
    return r.returncode, CLOCK.sub("", r.stdout + r.stderr)


def one(job):
    name, way, place = job
    got = []
    for cli in (OURS, KICAD):
        d = Path(tempfile.mkdtemp(dir=place))
        (d / "b.kicad_pcb").write_text(CASES[name])
        code, said = run(cli, WAYS[way].split(), d)
        refused = SAID in said
        # What else a command says of a board it does take has comparisons of its own.
        made = sorted(p.name for p in d.iterdir() if p.name != "b.kicad_pcb") if refused else []
        file = d / ("b.kicad_pcb" if way == "upgrade" else "o.kicad_pcb")
        got.append((code, said.strip() if refused else "", made, fw.ID.sub("ID", file.read_text()) if "grade" in way and file.exists() else ""))
    a, b = got
    return a == b, f"{way} {name}: ours {a[:3]}, KiCad {b[:3]}{'' if a[3] == b[3] else ', another board'}", SAID in b[1]


def board(job):
    path, place = job
    said = run(OURS, ["pcb", "downgrade", "--dry-run", "--target", "10.0", str(path)], place)[1]
    if SAID not in said: return None
    return said.strip().split("\n")[-1] == run(KICAD, ["pcb", "downgrade", "--dry-run", "--target", "10.0", str(path)], place)[1].strip().split("\n")[-1], str(path)


def main():
    jobs = int(os.environ.get("SURVEY_JOBS", 6))
    with tempfile.TemporaryDirectory(prefix="unl-", dir=os.environ.get("BP_TMP")) as place, cf.ThreadPoolExecutor(jobs) as pool:
        if "--boards" in sys.argv:
            files = [f for d in sys.argv[sys.argv.index("--boards") + 1:] for f in sorted(Path(d).resolve().rglob("*.kicad_pcb"))]
            done = [x for x in pool.map(board, [(f, place) for f in files]) if x]
            for same, path in done: print("same   " if same else "DIFFERS", path)
            print(f"{len(files)} boards, {len(done)} refused, {sum(x[0] for x in done)} of them by KiCad in the same words")
        else:
            done = list(pool.map(one, [(n, w, place) for n in CASES for w in WAYS]))
            for same, text, _ in done:
                if not same or SHOW: print("same   " if same else "DIFFERS", text)
            print(f"{sum(x[0] for x in done)} same of {len(done)}, {sum(x[2] for x in done)} refused by KiCad")
    sys.exit(not all(x[0] for x in done))


if __name__ == "__main__":
    main()
