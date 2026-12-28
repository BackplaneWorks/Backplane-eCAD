#!/usr/bin/env python3
"""`sch downgrade` of texts that older versions read differently, against kicad-cli, on designs made up here: expressions, `PROPERTY.` names,
escapes and power names in texts, labels, fields, sheet pins, library symbols, title blocks and project variables, on sheets used once or twice.
Net class labels named in other languages come along, and the library symbols go through `sym downgrade` too.

usage: downgrade_texts.py OURS KICAD [--seed N] [--count N] [--keep DIR] [options of downgrade_diff.py]
"""
import argparse, json, os, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import downgrade_sheets as made

rnd = made.rnd
SAFE = ["plain", "${BUS}", "A[${N}..0]", "${U1:VALUE}", "D[1..${N}]", "${VALUE}", "${REFERENCE} x", "${#}/${##}", "${SHEETNAME}", "${PLAIN}", "${TITLE}", "a{slash}b", "${NOPE}"]
NEW = ["@{1+2}", "R@{2*3+1}", "@{${N}+1}", "@{${#}*2}", "${PROPERTY.Value}", "${PROPERTY.Reference}", "${U1:PROPERTY.Value}", "${U9:PROPERTY.Value}", "${SYMBOL_IS_POWER}",
       "${U1:SYMBOL_IS_POWER}", "x${SUM}y", "${DEEP}", "@{\"a\" + \"b\"}", "@{bad(}", "@{1/0}", "@{${NOPE}+1}", "${PROPERTY.Nothing}", "@{upper(\"${VALUE}\")}", "${U1:VALUE}@{4}", "${PROPERTY.Pin_Count}",
       "@{if(1>2, 3, 4)} ${VALUE}", "${COMPANY}", "${TITLE}@{2}", "@{upper(\"${SHEETNAME}${SHEETPATH}\")}", "@{\"${U1:VALUE}\"}", "@{\"${N}${Note}\"}"]
WORLD = ["@{today()}", "@{today()+7}", "@{upper(\"${CURRENT_DATE}\")}", "@{\"${CURRENT_DATE}\"}", "${CURRENT_DATE} @{1+1}", "@{vcsbranch()}", "@{vcsidentifier(7)}", "@{vcsidentifier()}", "@{\"${VCSSHORTHASH}\"}",
         "@{\"${VCSHASH}\"}", "${VCSHASH} @{1+1}", "${WHEN}", "@{\"${WHEN}\"}", "${BRANCH}", "x@{\"${BRANCH}${VCSSHORTHASH}\"}", "@{vcscommitdate()}", "@{vcsfileidentifier(\"README.md\", ${N})}", "@{upper(\"${BRANCH}\")}", "@{vcsnothing()}"]
STUCK = ["\\${VALUE}", "\\@{1+1}", "${ESC}", "@{1+1", "${OLD:PROPERTY.Value}"]
VARS = {"PLAIN": "pv", "N": "4", "SUM": "@{2+2}", "DEEP": "${SUM}-${N}", "ESC": "\\${N}", "BUS": "B[00..3]"}


def say(share):
    r = rnd.random()
    return rnd.choice(NEW) if r < share else rnd.choice(STUCK) if r < share + 0.01 else rnd.choice(SAFE)


def q(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


EFFECTS = "(effects (font (size 1.27 1.27)))"


def items(root, share):
    out = []
    for i in range(rnd.randrange(1, 4)):
        out.append(f'(text {q(say(share))} (exclude_from_sim no) (at {20 + 10 * i} 20 0) {EFFECTS} (uuid "{made.new_id()}"))')
    for i in range(rnd.randrange(0, 3)):
        kind = rnd.choice(["global_label", "hierarchical_label", "label"])
        shape = "" if kind == "label" else "(shape input)"
        field = f'(property "Note" {q(say(share))} (at 30 30 0) (show_name no) (do_not_autoplace no) {EFFECTS})' if rnd.random() < 0.5 else ""
        out.append(f'({kind} {q("L" + say(share).replace(" ", ""))} {shape} (at {30 + 20 * i} 40 0) (effects (font (size 1.27 1.27)) (justify left)) (uuid "{made.new_id()}") {field})')
    if rnd.random() < 0.3:
        name = rnd.choice(["Netclass", "Net Class", "Netzklasse", "Classe d'Equipot", "ネットクラス", "Component Class", "Own"])
        out.append(f'(netclass_flag "" (length 2.54) (shape round) (at 60 60 0) {EFFECTS} (uuid "{made.new_id()}") (property "{name}" {q(say(share))} (at 60 57 0) (show_name no) (do_not_autoplace no) {EFFECTS}))')
    if rnd.random() < 0.4:
        out.append(f'(text_box {q(say(share))} (exclude_from_sim no) (at 100 20 0) (size 20 10) (margins 0.9 0.9 0.9 0.9) (stroke (width 0) (type solid)) (fill (type none)) {EFFECTS} (uuid "{made.new_id()}"))')
    return out


def symbol(ref, x, uses, share):
    text = made.placed("A", x, 100, "@", ref=ref, variant="#")
    head, tail = text.split('(path "/@"')
    head = head.replace('(property "Value" "A"', f'(property "Value" {q(say(share) if rnd.random() < 0.3 else "10k")}').replace('(property "Datasheet" ""', f'(property "Datasheet" {q(say(share))}')
    return head + "".join(f'(path "{p}" (reference "{ref if not i else ref[0] + str(50 + i)}") (unit 1))' for i, p in enumerate(uses)) + "))" + tail[tail.index("#") + 1:][3:]


def parts(share):
    shapes = [f'(text {q(say(share))} (at 0 5 0) {EFFECTS})'] if rnd.random() < 0.3 else []
    a = made.part("A", shapes, lib="T:")
    if rnd.random() < 0.3:
        a = a.replace('(property "Description" ""', f'(property "Description" {q(say(share))}')
    return [a]


def design(share):
    root, below = made.new_id(), [made.new_id() for _ in range(rnd.choice([0, 1, 1, 2]))]
    top = items(root, share) + [symbol("U1", 60, [f"/{root}"], share)]
    for i, b in enumerate(below):
        fields = "".join(f'(property "{n}" {q(v)} (at 50 {60 + 25 * i} 0) (show_name no) (do_not_autoplace no) {EFFECTS})' for n, v in (("Sheetname", f"S{i}"), ("Sheetfile", "child.kicad_sch"), ("Note", say(share))))
        pin = f'(pin {q("P" + say(share).replace(" ", ""))} input (at 50 {65 + 25 * i} 180) (uuid "{made.new_id()}") (effects (font (size 1.27 1.27)) (justify left)))' if rnd.random() < 0.5 else ""
        top.append(f'(sheet (at 50 {60 + 25 * i}) (size 20 15) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0.1524) (type solid)) (fill (color 0 0 0 0)) (uuid "{b}") {fields} {pin} (instances (project "top" (path "/{root}" (page "{i + 2}")))))')
    title = f'(title_block (title {q(say(share / 4))}) (company "Co") (comment 1 {q(say(share / 8))}))' if rnd.random() < 0.5 else ""
    files = {"top.kicad_sch": made.sheet(root, parts(share / 2), top).replace('(paper "A4")', f'(paper "A4") {title}')}
    if rnd.random() < 0.3:
        files["top.kicad_sch"] = files["top.kicad_sch"].replace('(sheet_instances (path "/" (page "1")))', "")
    if below:
        uses = [f"/{root}/{b}" for b in below]
        files["child.kicad_sch"] = made.sheet(made.new_id(), parts(share / 2), items(root, share) + [symbol("R1", 60, uses, share)]).replace('(sheet_instances (path "/" (page "1")))', "")
    files = {n: t.replace('(project ""', '(project "top"') for n, t in files.items()}
    files["top.kicad_pro"] = json.dumps({"meta": {"filename": "top.kicad_pro", "version": 3}, "text_variables": VARS if rnd.random() < 0.8 else {}}, indent=2)
    return files


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("ours"); p.add_argument("kicad"); p.add_argument("--seed", type=int, default=1); p.add_argument("--count", type=int, default=60); p.add_argument("--keep")
    p.add_argument("--world", action="store_true", help="texts that ask the time and version control; the designs are in a repository of their own")
    a, more = p.parse_known_args()
    rnd.seed(a.seed)
    if a.world:
        NEW[:] = WORLD + NEW[:4]
        VARS.update({"WHEN": "@{today()}", "BRANCH": "@{vcsbranch()}"})
    top = a.keep or tempfile.mkdtemp(prefix="texts-", dir=os.environ.get("BP_TMP"))
    listed, libs = [], []
    for i in range(a.count):
        folder = os.path.join(top, f"t{i}")
        os.makedirs(folder, exist_ok=True)
        files = design([0.1, 0.2, 0.5][i % 3])
        if a.world and rnd.random() < 0.2:
            del files["top.kicad_pro"]
        for name, text in files.items():
            open(os.path.join(folder, name), "w").write(text)
        listed.append(os.path.join(folder, "top.kicad_sch"))
        libs.append(os.path.join(folder, "part.kicad_sym"))
        open(libs[-1], "w").write(f'(kicad_symbol_lib (version {made.VERSION}) (generator "kicad_symbol_editor") (generator_version "10.99") {parts(0.5)[0].replace(chr(34) + "T:A", chr(34) + "A")})')
    open(os.path.join(top, "all.txt"), "w").write("\n".join(listed))
    if a.world:
        for c in (["init", "-q", "-b", "designs"], ["add", "."], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "all"]):
            subprocess.run(["git", "-C", top, *c], check=True)
    tool = os.path.join(os.path.dirname(os.path.abspath(__file__)), "downgrade_diff.py")
    bad = 0
    with ThreadPoolExecutor(5) as pool:
        for path, target, _, (mine, theirs) in pool.map(made.library, [(a.ours, a.kicad, f, t, []) for f in libs for t in ("10.0", "9.0")]):
            if mine != theirs:
                bad += 1
                print("DIFFERENT", path, target)
    print(f"libraries: {2 * len(libs) - bad} of {2 * len(libs)} the same")
    sys.exit(subprocess.run([sys.executable, "-I", tool, a.ours, a.kicad, *more, os.path.join(top, "all.txt")]).returncode or bad > 0)


if __name__ == "__main__":
    main()
