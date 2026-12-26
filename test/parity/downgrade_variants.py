#!/usr/bin/env python3
"""`sch downgrade --target 9.0 --variant V` against kicad-cli, on designs made up here: alternate symbols, pin maps, flags, fields, rule areas
and sheets used twice, each with a say of their own in some variant.

usage: downgrade_variants.py OURS KICAD [--seed N] [--count N] [--keep DIR] [options of downgrade_diff.py]
"""
import argparse, os, subprocess, sys, tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import downgrade_sheets as made

rnd = made.rnd
FLAGS = ("exclude_from_sim", "in_bom", "on_board", "dnp", "in_pos_files")
# Names of parts a sheet holds: B and C fit in place of A, D has another pin place and E one pin more. R_US is installed, NONE is not.
OTHERS = ["T:B"] * 4 + ["T:C"] * 3 + ["T:A", "T:D", "T:E", "Device:R_US", "Gone:NONE"]


def parts():
    a, b = made.part("A", [], lib="T:"), made.part("B", [made.drawing("line", 0, 0, True)], maps=rnd.choice(["", made.MAPS]), lib="T:")
    b = b.replace('(property "Value" "B"', '(property "Value" "10k"').replace('(property "Footprint" ""', '(property "Footprint" "R:B"').replace('(property "Description" ""', '(property "Description" "other"')
    c = made.part("C", [], styles=2, lib="T:")
    d = made.part("D", [], lib="T:").replace("(at -5.08 2.54 0)", "(at -5.08 5.08 0)")
    e = made.part("E", [], lib="T:").replace('(symbol "E_1_1"', f'(symbol "E_1_1" {made.pin(3, -2.54)}')
    return [a, b, c, d, e]


def said(share, flags=FLAGS):
    return " ".join(f"({f} {rnd.choice(['yes', 'no'])})" for f in flags if rnd.random() < share)


def change(name, a):
    """What one variant makes of a part."""
    texts = "".join(f'(field (name "{n}") (value "{v}"))' for n, v in (("Value", "22k"), ("Footprint", "R:V"), ("Datasheet", ""), ("Reference", "U99"), ("Unknown", "x")) if rnd.random() < 0.2)
    other = f'(symbol_override "{rnd.choice(OTHERS)}")' if rnd.random() < a.others else ""
    return f'(variant (name "{name}") {said(0.25)} {texts} {rnd.choice(made.OVERRIDES) if rnd.random() < 0.15 else ""} {other})'


def placed(x, y, uses, ref, a):
    text = made.placed("A", x, y, "@", ref=ref, override=rnd.choice(made.OVERRIDES) if rnd.random() < 0.1 else "", variant="#")
    same = [change(n, a) for n in "VW" if rnd.random() < 0.7]
    paths = ""
    for i, path in enumerate(uses):
        own = [change(n, a) for n in "VW"] if rnd.random() < a.unlike else same
        paths += f'(path "{path}" (reference "{ref}{i or ""}") (unit 1) {"".join(own)})'
    head, tail = text.split('(path "/@"')
    for f in ("dnp", "in_bom", "on_board", "exclude_from_sim"):
        if rnd.random() < 0.1:
            head = head.replace(f"({f} no)", f"({f} yes)") if rnd.random() < 0.5 else head.replace(f"({f} yes)", f"({f} no)")
    return head + paths + "))" + tail[tail.index("#") + 1:][3:]


def area(uses, unlike=0.0):
    flags = [rnd.choice([u] * 3 + [o]) for u, o in (("no", "yes"), ("yes", "no"), ("yes", "no"), ("no", "yes"))]
    if len(uses) == 1:
        held = [(n, said(0.5, ("exclude_from_sim", "in_bom", "dnp"))) for n in "VW" if rnd.random() < 0.5]
        return made.area(rnd.randrange(40, 200), rnd.randrange(30, 140), uses[0][1:], flags, held)
    same = [(n, said(0.5, ("exclude_from_sim", "in_bom", "dnp"))) for n in "VW" if rnd.random() < 0.5]
    base = made.area(rnd.randrange(40, 200), rnd.randrange(30, 140), uses[0][1:], flags, [])
    paths = ""
    for path in uses:
        held = [(n, said(0.5, ("exclude_from_sim", "in_bom", "dnp"))) for n in "VW" if rnd.random() < 0.5] if rnd.random() < unlike else same
        vs = "".join(f'(variant (name "{n}") {s})' for n, s in held)
        paths += f'(path "{path}" {vs})'
    return base[:-1] + f' (instances (project "" {paths})))'


def sheet_symbol(ident, name, x, y, path, page):
    fields = "".join(f'(property "{n}" "{v}" (at {x} {y} 0) (show_name no) (do_not_autoplace no) (effects (font (size 1.27 1.27))))' for n, v in (("Sheetname", name), ("Sheetfile", "child.kicad_sch"), ("Note", "plain")))
    held = f'(variant (name "V") {said(0.4, FLAGS[:4])} {rnd.choice(["", "(field (name @Note@) (value @varied@))"]).replace("@", chr(34))})' if rnd.random() < 0.6 else ""
    return (f'(sheet (at {x} {y}) (size 20 15) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0.1524) (type solid)) (fill (color 0 0 0 0)) '
            f'(uuid "{ident}") {fields} (instances (project "" (path "{path}" (page "{page}") {held}))))')


def design(a):
    root = made.new_id()
    below = [made.new_id() for _ in range(rnd.choice([0, 1, 1, 2]))]
    top = [placed(rnd.randrange(50, 220), rnd.randrange(40, 160), [f"/{root}"], f"U{i + 1}", a) for i in range(rnd.randrange(1, 4))]
    top += [sheet_symbol(b, f"S{i}", rnd.randrange(50, 200), rnd.randrange(40, 150), f"/{root}", i + 2) for i, b in enumerate(below)]
    top += [area([f"/{root}"]) for _ in range(rnd.choice([0, 1, 2]) if a.areas else 0)]
    files = {"top": made.sheet(root, parts(), top)}
    if below:
        uses = [f"/{root}/{b}" for b in below]
        inner = [placed(rnd.randrange(50, 220), rnd.randrange(40, 160), uses, f"R{i + 1}", a) for i in range(rnd.randrange(1, 3))]
        inner += [area(uses, a.unlike)] if a.areas and rnd.random() < 0.6 else []
        # KiCad writes page numbers in the top sheet only.
        files["child"] = made.sheet(made.new_id(), parts(), inner).replace('(sheet_instances (path "/" (page "1")))', "")
    return files


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("ours"); p.add_argument("kicad"); p.add_argument("--seed", type=int, default=1); p.add_argument("--count", type=int, default=60); p.add_argument("--keep")
    a, more = p.parse_known_args()
    rnd.seed(a.seed)
    top = a.keep or tempfile.mkdtemp(prefix="variants-", dir=os.environ.get("BP_TMP"))
    listed = []
    for i in range(a.count):
        a.others, a.unlike, a.areas = (0.5 if i % 3 == 0 else 0.0), (0.2 if i % 5 == 0 else 0.0), i % 3 != 0
        folder = os.path.join(top, f"d{i}")
        os.makedirs(folder, exist_ok=True)
        for name, text in design(a).items():
            open(os.path.join(folder, f"{name}.kicad_sch"), "w").write(text)
        listed.append(os.path.join(folder, "top.kicad_sch"))
    open(os.path.join(top, "all.txt"), "w").write("\n".join(listed))
    tool = os.path.join(os.path.dirname(os.path.abspath(__file__)), "downgrade_diff.py")
    sys.exit(subprocess.run([sys.executable, "-I", tool, a.ours, a.kicad, "--target", "9.0", "--options=--variant V", *more, os.path.join(top, "all.txt")]).returncode)


if __name__ == "__main__":
    main()
