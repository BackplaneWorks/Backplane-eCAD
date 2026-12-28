#!/usr/bin/env python3
"""Variables in the output path of every command that writes a file, against KiCad: exit code and the files made.

usage: output_paths.py CLI [WORD...] [--kicad]
WORD keeps the commands and ways that hold it; --kicad prints what KiCad makes instead of comparing.
"""
import json, os, shutil, subprocess, sys, tempfile
from collections import OrderedDict
from concurrent.futures import ThreadPoolExecutor

ROOT = subprocess.run(["git", "rev-parse", "--git-common-dir"], cwd=os.path.dirname(os.path.abspath(__file__)), capture_output=True, text=True).stdout.strip()
DEMO = os.environ.get("KICAD_DEMOS", os.path.join(os.path.dirname(os.path.abspath(ROOT)), ".ref/Backplane_KiCad/demos")) + "/ecc83/"
KICAD = os.environ.get("KICAD_CLI", os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"))
PCB, SCH, LIB = "ecc83-pp.kicad_pcb", "ecc83-pp.kicad_sch", "own.pretty"
PART = '(footprint "R" (version 20240108) (generator "x") (layer "F.Cu") (fp_line (start 0 0) (end 1 1) (stroke (width 0.1) (type solid)) (layer "F.SilkS")))'
PLOT = ["-l", "F.Cu", "--mode-single"]
BOARD = {"vrml": [], "gencad": [], "idf": [], "stats": [], "stackup": [], "ipcd356": [], "ipc2581": [], "odb": [], "pos": [], "bom": [], "hyperlynx": [], "specctra": [], "copper-json": [],
         "step": ["--board-only"], "glb": ["--board-only"], "stl": ["--board-only"], "drill": [], "gerbers": ["-l", "F.Cu"], "svg": PLOT, "pdf": PLOT, "dxf": PLOT, "ps": PLOT, "png": PLOT}
COMMANDS = {**{"pcb export " + k: (PCB, v) for k, v in BOARD.items()}, "pcb render": (PCB, ["-w", "64", "-h", "64"]), "pcb drc": (PCB, []), "sch erc": (SCH, []),
            **{"sch export " + k: (SCH, []) for k in ("netlist", "bom", "python-bom", "pdf", "svg", "dxf", "ps", "png")}, "fp export svg": (LIB, [])}
ENDING = {"step": "step", "glb": "glb", "stl": "stl", "pdf": "pdf", "svg": "svg", "dxf": "dxf", "ps": "ps", "render": "png", "png": "png", "odb": "zip", "vrml": "wrl"}
FOLDERS = ("pcb export drill", "pcb export gerbers", "sch export svg", "sch export dxf", "sch export ps", "sch export png", "fp export svg")
WAYS = OrderedDict([
    ("project", ("${PROJECTNAME}_x", [])), ("define", ("${FOO}/y", ["-D", "FOO=bar"])), ("unknown", ("${NOPE}_z", [])), ("title", ("t-${TITLE}-${COMMENT1}", [])),
    ("text", ("v-${MINE}", [])), ("inside", ("n-${OUTER}", [])), ("defined over", ("o-${MINE}", ["-D", "MINE=its"])), ("defined inside", ("p-${FOO}", ["-D", "FOO=a${MINE}b"])),
    ("system", ("e-${OUT_HERE}", [])), ("bare", ("b-$OUT_HERE", [])), ("round", ("r-$(OUT_HERE)", [])), ("folder", ("${KIPRJMOD}/k", [])), ("variant", ("w-${VARIANT}-", [])),
    ("one variant", ("w-${VARIANT}-", ["--variant", "Lite"])), ("escape", ("\\${MINE}", [])), ("date", ("d-${CURRENT_DATE}", []))])

# KiCad writes all variants to one file with ${VARIANT} in its name; here each has its own.
KNOWN = {(c, "one variant") for c in ("pcb export vrml", "pcb export ipc2581", "pcb render")}
# KiCad says these went well although it wrote nothing.
KNOWN |= {("pcb export vrml", "escape"), ("pcb render", "escape")}

def run(exe, cmd, way):
    file, extra = COMMANDS[cmd]
    out, more = WAYS[way]
    if cmd == "fp export svg": out += "/"  # without it KiCad makes only the folder above
    if cmd not in FOLDERS: out += "." + ENDING.get(cmd.split()[-1], "txt")
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as t:
        for end in ("pcb", "sch"): shutil.copy(f"{DEMO}ecc83-pp.kicad_{end}", t)
        with open(DEMO + "ecc83-pp.kicad_pro") as f: pro = json.load(f)
        pro["text_variables"] = {"MINE": "m", "OUTER": "o-${MINE}"}
        with open(t + "/ecc83-pp.kicad_pro", "w") as f: json.dump(pro, f)
        for name, tag in ((PCB, "general"), (SCH, "lib_symbols")):
            text = open(f"{t}/{name}").read()
            at = text.find("(title_block")
            if at >= 0:
                end, deep = at, 0
                while True:
                    deep += (text[end] == "(") - (text[end] == ")")
                    end += 1
                    if not deep: break
                text = text[:at] + text[end:]
            text = text.replace(f"({tag}", '(title_block (title "Big") (comment 1 "c${MINE}"))\n\t(' + tag, 1)
            open(f"{t}/{name}", "w").write(text)
        os.mkdir(f"{t}/{LIB}")
        with open(f"{t}/{LIB}/R.kicad_mod", "w") as f: f.write(PART)
        had = {*os.listdir(t), LIB + "/R.kicad_mod"}
        env = {**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1", "OUT_HERE": "env"}
        try: r = subprocess.run([exe, *cmd.split(), *extra, *more, "-o", out, file], cwd=t, capture_output=True, text=True, timeout=100, env=env)
        except subprocess.TimeoutExpired: return "time", [], ""
        made = sorted(os.path.relpath(os.path.join(p, x), t) for p, _, fs in os.walk(t) for x in fs)
        return r.returncode, [m for m in made if m not in had and not m.endswith(".kicad_prl")], r.stderr.strip().split("\n")[-1][:100]

def main():
    words = sys.argv[1:]
    look = "--kicad" in words
    cli, *words = [w for w in words if w != "--kicad"]
    jobs = [(c, w) for c in COMMANDS for w in WAYS if all(x in c + " " + w or x == c.split()[-1] for x in words)]
    same = known = 0
    with ThreadPoolExecutor(int(os.environ.get("JOBS", "5"))) as pool:
        theirs = [pool.submit(run, KICAD, *j) for j in jobs]
        ours = [] if look else [pool.submit(run, os.path.abspath(cli), *j) for j in jobs]
        if look:
            for j, a in zip(jobs, theirs): print("|".join(j), *a.result()[:2], sep="|")
            return
        for j, a, b in zip(jobs, theirs, ours):
            a, b = a.result(), b.result()
            if a[:2] == b[:2]: same += 1
            elif j in KNOWN: known += 1
            else: print(f"{j[0]}, {j[1]}\n    KiCad {a[0]} {a[1][:3]} {a[2]}\n    ours  {b[0]} {b[1][:3]} {b[2]}")
    print(f"{same} of {len(jobs)} the same, {known} different on purpose")
    sys.exit(same + known != len(jobs))

if __name__ == "__main__": main()
