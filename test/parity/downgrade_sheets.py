#!/usr/bin/env python3
"""Make schematics with drawings, pin maps, rule areas and body styles that older versions of KiCad do not
know, and symbol libraries with the same drawings, and compare `sch downgrade` and `sym downgrade` with KiCad.

usage: downgrade_sheets.py OURS KICAD [--seed N] [--count N] [--keep DIR] [more options of downgrade_diff.py]

The sheets go through downgrade_diff.py. For libraries, exit code, messages, report and file are compared here.
"""
import argparse, os, random, subprocess, sys, tempfile, uuid
from concurrent.futures import ThreadPoolExecutor

VERSION = 20261130
rnd = random.Random()


def new_id():
    return str(uuid.UUID(int=rnd.getrandbits(128), version=4))


def mm(lo, hi):
    return f"{rnd.randint(int(lo * 1e4), int(hi * 1e4)) / 1e4:g}"


def color():
    return f"(color {rnd.randrange(256)} {rnd.randrange(256)} {rnd.randrange(256)} {rnd.choice(['1', '0.5'])})"


def stroke(plain=True):
    kind = rnd.choice(["solid", "default"]) if plain else rnd.choice(["dash", "dot", "dash_dot"])
    return f"(stroke (width {rnd.choice(['0', '0', '0.1524', '0.254', '0.3001', '1'])}) (type {kind}) {rnd.choice(['', '', color()])})"


def ending(name, style=None):
    style = style or rnd.choice(["arrow", "circle", "square", "arrow_open"])
    size = rnd.choice(["", f"(length {mm(0.5, 4)})", f"(width {mm(0.5, 4)})", f"(length {mm(0.5, 4)}) (width {mm(0.5, 4)})"])
    pen = rnd.choice(["", "", f"(stroke (width {rnd.choice(['0.1', '0.3'])}) (type solid))"])
    return f"({name} {style} {size} {pen})"


def ends():
    a, b = rnd.random() < 0.7, rnd.random() < 0.7
    return (ending("start_shape") if a or not b else "") + " " + (ending("end_shape") if b else "")


def xy(x, y, r=8):
    return f"{x + rnd.uniform(-r, r):.4f} {y + rnd.uniform(-r, r):.4f}"


def fill(part, hatch=True):
    kinds = ["(type none)"] * 3 + [f"(type color) {color()}"] + (["(type outline)", "(type background)"] if part else [])
    if hatch:
        kinds += [f"(type {rnd.choice(['hatch', 'reverse_hatch', 'cross_hatch'])}) {color()}"]
    return f"(fill {rnd.choice(kinds)})"


def drawing(kind, x, y, part=False, ended=True):
    who = "" if part else f'(uuid "{new_id()}")'
    lock = "" if part else rnd.choice(["", "", "(locked yes)"])
    tip = ends() if ended else ""
    none = "(fill (type none))"
    if kind == "line":
        return f"(polyline (pts (xy {xy(x, y)}) (xy {xy(x, y)})) {stroke()} {tip} {none if part else ''} {who} {lock})"
    if kind == "polyline":
        pts = " ".join(f"(xy {xy(x, y)})" for _ in range(rnd.randint(3, 6)))
        return f"(polyline (pts {pts}) {stroke()} {tip} {none if ended else fill(part)} {who} {lock})"
    if kind == "arc":
        return f"(arc (start {xy(x, y)}) (mid {xy(x, y)}) (end {xy(x, y)}) {stroke()} {tip} {none if ended else fill(part)} {who} {lock})"
    if kind == "bezier":
        pts = " ".join(f"(xy {xy(x, y)})" for _ in range(4))
        return f"(bezier (pts {pts}) {stroke()} {tip} {none if ended else fill(part)} {who} {lock})"
    if kind == "ellipse":
        return f"(ellipse (center {xy(x, y, 3)}) (major_radius {mm(1, 9)}) (minor_radius {mm(1, 9)}) (rotation_angle {rnd.choice(['0', '30', '90', '123.4'])}) {stroke(rnd.random() < 0.7)} {fill(part)} {who} {lock})"
    if kind == "ellipse_arc":
        return f"(ellipse_arc (center {xy(x, y, 3)}) (major_radius {mm(1, 9)}) (minor_radius {mm(1, 9)}) (rotation_angle {rnd.choice(['0', '30', '90'])}) (start_angle {rnd.choice(['0', '10', '200'])}) (end_angle {rnd.choice(['90', '275.5', '360'])}) {stroke()} {tip} {none if ended else fill(part)} {who} {lock})"
    x0, y0, w, h = x + rnd.uniform(-5, 0), y + rnd.uniform(-5, 0), rnd.uniform(1, 9), rnd.uniform(1, 9)
    s, t = (rnd.choice([1, -1]) for _ in "ab")
    return f"(rectangle (start {x0:.4f} {y0:.4f}) (end {x0 + s * w:.4f} {y0 + t * h:.4f}) (radius {rnd.choice(['0.5', '1.27', '3', '50'])}) {stroke(rnd.random() < 0.7)} {fill(part)} {who} {lock})"


KINDS = ["line", "polyline", "arc", "bezier", "ellipse", "ellipse_arc", "rectangle"]


def field(name, value, hide=False):
    return f'(property "{name}" "{value}" (at 0 0 0) (show_name no) (do_not_autoplace no) {"(hide yes)" if hide else ""} (effects (font (size 1.27 1.27))))'


def pin(number, y):
    return f'(pin passive line (at -5.08 {y} 0) (length 2.54) (name "P{number}" (effects (font (size 1.27 1.27)))) (number "{number}" (effects (font (size 1.27 1.27)))))'


MAPS = '(associated_footprints (footprint "R:A" (map "M1")) (footprint "R:B")) (pin_maps (pin_map "M1" (entry "1" "2") (entry "2" "1")))'


def part(name, shapes, styles=0, maps="", lib=""):
    """A symbol; `styles` gives it that many named body styles."""
    fields = field("Reference", "U") + field("Value", name) + field("Footprint", "", True) + field("Datasheet", "", True) + field("Description", "", True)
    head = f'(symbol "{lib}{name}" ' + (f'(body_styles {" ".join(chr(34) + "S" + str(i) + chr(34) for i in range(styles))}) ' if styles else "")
    units = f'(symbol "{name}_0_1" {" ".join(shapes)})' if not styles else f'(symbol "{name}_0_0" (circle (center 0 0) (radius 1) (stroke (width 0) (type default)) (fill (type none))))'
    for s in range(1, max(styles, 1) + 1):
        own = f"(rectangle (start -2 {s}) (end 2 -{s}) (stroke (width 0) (type default)) (fill (type none)))"
        units += f'(symbol "{name}_1_{s}" {own} {pin(1, 0)} {pin(2, s * 2.54)})'
    return f"{head} (exclude_from_sim no) (in_bom yes) (on_board yes) (in_pos_files yes) (duplicate_pin_numbers_are_jumpers no) {fields} {maps} {units} (embedded_fonts no))"


OVERRIDES = ["(pin_map_override (mode identity))", '(pin_map_override (mode named_map) (map "M1"))', "(pin_map_override (mode library_default))",
             '(pin_map_override (mode library_default) (edit "1" "2"))', "(pin_map_override (mode delegate))"]


def placed(name, x, y, root, style=1, override="", variant="", ref="U1"):
    fields = "".join(f'(property "{n}" "{v}" (at {x} {y} 0) (show_name no) (do_not_autoplace no) (effects (font (size 1.27 1.27))))' for n, v in (("Reference", ref), ("Value", name), ("Footprint", ""), ("Datasheet", ""), ("Description", "")))
    return (f'(symbol (lib_id "T:{name}") (at {x} {y} 0) (unit 1) (body_style {style}) (exclude_from_sim no) (in_bom yes) (on_board yes) (in_pos_files yes) (dnp no) {override} '
            f'(uuid "{new_id()}") {fields} (pin "1" (uuid "{new_id()}")) (pin "2" (uuid "{new_id()}")) (instances (project "" (path "/{root}" (reference "{ref}") (unit 1) {variant}))))')


def area(x, y, root, flags=("no", "yes", "yes", "no"), variants=()):
    held = "".join(f'(variant (name "{n}") {what})' for n, what in variants)
    held = f'(instances (project "" (path "/{root}" {held})))' if variants else ""
    return (f"(rule_area {rnd.choice(['', '(locked yes)'])} (exclude_from_sim {flags[0]}) (in_bom {flags[1]}) (on_board {flags[2]}) (dnp {flags[3]}) {held} "
            f"(polyline (pts (xy {x} {y}) (xy {x + 20} {y}) (xy {x + 20} {y + 20}) (xy {x} {y + 20})) (stroke (width 0) (type dash)) (fill (type none)) (uuid \"{new_id()}\")))")


def sheet(root, parts, items):
    return (f'(kicad_sch (version {VERSION}) (generator "eeschema") (generator_version "10.99") (uuid "{root}") (paper "A4")\n(lib_symbols {chr(10).join(parts)})\n'
            + "\n".join(items) + '\n(sheet_instances (path "/" (page "1"))) (embedded_fonts no))\n')


def group(items):
    ids = [i.split('(uuid "')[-1][:36] for i in items]
    return f'(group "G" (uuid "{new_id()}") (members {" ".join(chr(34) + i + chr(34) for i in ids)}))'


def cases(count):
    """Pairs of a name and the text of a file."""
    for kind in KINDS:
        for part_ in (False, True):
            for ended in (True, False):
                if ended and kind in ("ellipse", "rectangle"):
                    continue
                root, many = new_id(), max(1, count // 8)
                shapes = [drawing(kind, 0 if part_ else 40 + 20 * (i % 10), 0 if part_ else 40 + 20 * (i // 10), part_, ended) for i in range(many)]
                name = f"{kind}{'_ends' if ended else ''}"
                if part_:
                    yield f"part_{name}", sheet(root, [part("A", shapes, lib="T:")], [placed("A", 100, 100, root)])
                    yield f"lib_{name}", f'(kicad_symbol_lib (version {VERSION}) (generator "kicad_symbol_editor") (generator_version "10.99") {part("A", shapes)})\n'
                else:
                    yield name, sheet(root, [], shapes)
                    yield f"{name}_group", sheet(root, [], shapes + [group(shapes[: many // 2 + 1])])
    root = new_id()
    dashed = f'(polyline (pts (xy 40 40) (xy 60 50)) (stroke (width 0) (type dash)) (end_shape arrow) (uuid "{new_id()}"))'
    tinted = f'(polyline (pts (xy 40 60) (xy 60 70)) (stroke (width 0) (type solid)) (end_shape arrow (stroke (width 0.1) (type solid) (color 255 0 0 1))) (uuid "{new_id()}"))'
    filled = f'(polyline (pts (xy 40 60) (xy 60 70) (xy 50 90)) (stroke (width 0) (type solid)) (end_shape arrow) (fill (type color) (color 255 0 0 1)) (uuid "{new_id()}"))'
    for name, items in (("dashed", [dashed]), ("tinted", [tinted]), ("filled", [filled]), ("styled", [dashed, tinted, filled, drawing("line", 90, 90)])):
        yield name, sheet(root, [], items)
    for name, maps in (("maps", MAPS), ("no_maps", "")):
        for i, own in enumerate([""] + OVERRIDES):
            yield f"{name}_{i}", sheet(root, [part("A", [], maps=maps, lib="T:"), part("B", [], maps=MAPS, lib="T:")], [placed("A", 100, 100, root, override=own), placed("A", 150, 100, root, ref="U2")])
        yield f"{name}_variant", sheet(root, [part("A", [], maps=maps, lib="T:")], [placed("A", 100, 100, root, variant=f'(variant (name "V") (dnp yes) {OVERRIDES[0]})')])
    yield "lib_maps", f'(kicad_symbol_lib (version {VERSION}) (generator "kicad_symbol_editor") (generator_version "10.99") {part("A", [], maps=MAPS)})\n'
    for i, (flags, variants) in enumerate(((("no", "yes", "yes", "no"), ()), (("yes", "no", "no", "yes"), ()), (("no", "yes", "yes", "no"), (("V", "(dnp yes)"),)),
                                           (("yes", "yes", "yes", "no"), (("V", "(in_bom no)"), ("W", "(exclude_from_sim no)"))), (("no", "yes", "yes", "no"), (("V", "(dnp no)"),)))):
        yield f"area_{i}", sheet(root, [part("A", [], lib="T:")], [area(80, 80, root, flags, variants), placed("A", 90, 90, root)])
    many = part("A", [], styles=4, lib="T:")
    for i, styles in enumerate(((3,), (3, 3, 4), (1, 2, 3), (1, 2))):
        yield f"body_{i}", sheet(root, [many], [placed("A", 50 + 30 * j, 100, root, style=s, ref=f"U{j + 1}") for j, s in enumerate(styles)])
    yield "body_maps", sheet(root, [part("A", [], styles=4, maps=MAPS, lib="T:")], [placed("A", 50, 100, root, style=3, override=OVERRIDES[0])])
    yield "body_missing", sheet(root, [], [placed("A", 50, 100, root, style=3)])
    held = [placed("A", 50, 100, root, style=3), drawing("line", 90, 90)]
    yield "body_group", sheet(root, [many], held + [f'(group "G" (uuid "{new_id()}") (members {" ".join(chr(34) + x.split(chr(40) + "uuid " + chr(34))[1][:36] + chr(34) for x in held)}))'])


def library(job):
    ours, kicad, path, target, options = job
    seen = []
    for tool, env in ((ours, dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")), (kicad, os.environ)):
        with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as d:
            out, rep = os.path.join(d, "out.kicad_sym"), os.path.join(d, "r.txt")
            r = subprocess.run([tool, "sym", "downgrade", "--force", "--target", target, "--report", rep, "-o", out, *options, path], capture_output=True, env=env)
            words = [x for x in (r.stdout + r.stderr).decode(errors="replace").replace(d, "@").splitlines() if x[2:3] != ":"]
            seen.append((r.returncode, words, *(open(f).read() if os.path.exists(f) else "" for f in (rep, out))))
    return path, target, options, seen


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("ours"); p.add_argument("kicad"); p.add_argument("--seed", type=int, default=1); p.add_argument("--count", type=int, default=64); p.add_argument("--keep")
    a, more = p.parse_known_args()
    rnd.seed(a.seed)
    top = a.keep or tempfile.mkdtemp(prefix="sheets-", dir=os.environ.get("BP_TMP"))
    libs = []
    for name, text in cases(a.count):
        lib = text.startswith("(kicad_symbol_lib")
        folder = os.path.join(top, "libs" if lib else os.path.join("sheets", name))
        os.makedirs(folder, exist_ok=True)
        path = os.path.join(folder, name + (".kicad_sym" if lib else ".kicad_sch"))
        open(path, "w").write(text)
        libs += [path] if lib else []
    bad = 0
    jobs = [(a.ours, a.kicad, f, t, o) for f in libs for t in ("10.0", "9.0") for o in ([], ["--drop-approximations"])]
    with ThreadPoolExecutor(6) as pool:
        for path, target, options, (mine, theirs) in pool.map(library, jobs):
            if mine != theirs:
                bad += 1
                print("DIFFERENT", os.path.basename(path), target, *options, [n for n, x, y in zip(("code", "messages", "report", "file"), mine, theirs) if x != y])
    print(f"libraries: {len(jobs) - bad} of {len(jobs)} the same")
    tool = os.path.join(os.path.dirname(os.path.abspath(__file__)), "downgrade_diff.py")
    for o in ([], ["--options=--drop-approximations"]):
        bad += subprocess.run([sys.executable, "-I", tool, a.ours, a.kicad, *o, *more, os.path.join(top, "sheets")]).returncode != 0
    sys.exit(bad > 0)


if __name__ == "__main__":
    main()
