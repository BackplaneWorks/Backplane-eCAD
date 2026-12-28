#!/usr/bin/env python3
"""Check which board commands fill a text from the board's own old list of variables.

Boards carry the variables their project had when they were saved, `(property "SUB" "PSU")`. KiCad reads
the project's alone, and a name the project lacks stays as it is written, but for the BOM and the copper
areas of the statistics. Each command runs on a board with the list and on the same board without it, with
a project and with none: what it writes must differ in those two alone, and never where the project has the name.

usage: board_list_vars.py BLOOD_CLI [KICAD_CLI]     (the second is checked too, to see that KiCad does so)
"""
import concurrent.futures, os, re, subprocess, sys, tempfile
from pathlib import Path

FONT = "(effects (font (size 1 1) (thickness 0.15)))"
KEPT = ("bom", "stats")
SHOWN = "F.Cu,F.SilkS,F.Fab,F.Mask,Edge.Cuts"
COMMANDS = {
    "gerbers": ["export", "gerbers", "-l", SHOWN, "-o", "{}/"], "drill": ["export", "drill", "--generate-map", "--map-format", "gerberx2", "-o", "{}/"],
    "pdf": ["export", "pdf", "--ibt", "-l", SHOWN, "-o", "{}/o.pdf"], "svg": ["export", "svg", "--mode-single", "-l", SHOWN, "-o", "{}/o.svg"],
    "dxf": ["export", "dxf", "--mode-single", "-l", SHOWN, "-o", "{}/o.dxf"], "ps": ["export", "ps", "--mode-single", "-l", SHOWN, "-o", "{}/o.ps"],
    "png": ["export", "png", "-l", SHOWN, "-o", "{}/o.png"], "ipc2581": ["export", "ipc2581", "-o", "{}/o.xml"],
    "odb": ["export", "odb", "--compression", "none", "-o", "{}/odb"], "ipcd356": ["export", "ipcd356", "-o", "{}/o.d356"],
    "gencad": ["export", "gencad", "-o", "{}/o.cad"], "hyperlynx": ["export", "hyperlynx", "-o", "{}/o.hyp"], "idf": ["export", "idf", "-o", "{}/o.emn"],
    "specctra": ["export", "specctra", "-o", "{}/o.dsn"], "pos": ["export", "pos", "--format", "csv", "-o", "{}/o.csv"], "bom": ["export", "bom", "-o", "{}/o.csv"],
    "stats": ["export", "stats", "-o", "{}/o.txt"], "stackup": ["export", "stackup", "-o", "{}/o.txt"], "copper-json": ["export", "copper-json", "-o", "{}/o.json"],
    "step": ["export", "step", "--include-silkscreen", "--include-tracks", "--no-components", "-o", "{}/o.step"], "glb": ["export", "glb", "--include-silkscreen", "--include-tracks", "--no-components", "-o", "{}/o.glb"],
    "vrml": ["export", "vrml", "-o", "{}/o.wrl"], "drc": ["drc", "--format", "json", "--severity-all", "-o", "{}/o.json"],
    "output path": ["export", "ipcd356", "-o", "{}/a-${SUB}.d356"],
}


def board(listed, name="SUB"):
    v = "${%s}" % name
    part = f'''(footprint "L:P" (layer "F.Cu") (uuid "00000000-0000-4000-8000-000000000001") (at 30 30) (attr smd)
(property "Reference" "R1" (at 0 -3 0) (layer "F.SilkS") {FONT}) (property "Value" "{v}" (at 0 3 0) (layer "F.Fab") {FONT})
(property "Note" "n {v}" (at 0 5 0) (layer "F.SilkS") {FONT}) (fp_text user "u {v}" (at 0 7 0) (layer "F.SilkS") {FONT})
(fp_text_box "b {v}" (start -8 9) (end 8 13) (margins 0.5 0.5 0.5 0.5) (layer "F.SilkS") {FONT} (border no))
(pad "1" smd rect (at -1 0) (size 1 1) (layers "F.Cu" "F.Mask") (net "A")) (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu" "F.Mask") (net "B")))'''
    said = f'(property "{name}" "PSU")\n' if listed else ""
    return f'''(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4")
(title_block (title "T {v}") (rev "{v}"))
(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (5 "F.SilkS" user) (7 "B.SilkS" user) (25 "Edge.Cuts" user) (35 "F.Fab" user))
{said}(gr_rect (start 0 0) (end 80 80) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts"))
(gr_text "s {v}" (at 55 10 0) (layer "F.SilkS") {FONT}) (gr_text "c {v}" (at 55 20 0) (layer "F.Cu") {FONT}) (gr_text "t ${{TITLE}}" (at 55 25 0) (layer "F.SilkS") {FONT})
(gr_text "r ${{R1:VALUE}}" (at 55 35 0) (layer "F.SilkS") {FONT})
(gr_text_box "x {v}" (start 40 40) (end 70 46) (margins 0.5 0.5 0.5 0.5) (layer "F.SilkS") {FONT} (border no))
(table (column_count 1) (layer "F.SilkS") (border (external yes) (header no) (stroke (width 0.1) (type solid))) (separators (rows no) (cols no) (stroke (width 0.1) (type solid)))
 (column_widths 30) (row_heights 6) (cells (table_cell "k {v}" (start 40 60) (end 70 66) (margins 0.5 0.5 0.5 0.5) (span 1 1) (layer "F.SilkS") {FONT})))
{part}
(via (at 10 70) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net "A")))
'''


def written(folder):
    """Every file with what changes from run to run taken out."""
    got = {}
    for f in sorted(p for p in Path(folder).rglob("*") if p.is_file()):
        data = f.read_bytes().replace(str(folder).encode(), b"")
        if f.suffix == ".step": data = b"%d faces" % data.count(b"ADVANCED_FACE")  # KiCad numbers its lines anew each time
        data = re.sub(rb"\d{4}-\d\d-\d\d[T ]\d\d:\d\d(:\d\d)?([+-]\d\d:?\d\d|Z)?", b"", data)
        data = re.sub(rb"\d{4}[-/]\d\d?[-/]\d\d?([ T.]\d\d?[:.]\d\d([:.]\d\d)?)?", b"", data)
        data = re.sub(rb"\w{3} \w{3} +\d+ [\d:]+ \d{4}|\d\d:\d\d:\d\d|D:\d{14}|\d{14}|[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}", b"", data)
        got[str(f.relative_to(folder))] = data
    return got


def run(cli, args, where, out):
    out.mkdir(parents=True)
    done = subprocess.run([cli, "pcb", *[a.replace("{}", str(out)) for a in args], "b.kicad_pcb"], cwd=where, capture_output=True, text=True, timeout=300,
                          env={k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")})
    return done.returncode, (done.stdout + done.stderr)[-200:], written(out)


def main():
    clis = [str(Path(c).resolve()) for c in sys.argv[1:]]
    only = [c for c in os.environ.get("ONLY", "").split(",") if c] or list(COMMANDS)
    bad = 0
    with tempfile.TemporaryDirectory() as tmp, concurrent.futures.ThreadPoolExecutor(8) as pool:
        jobs = {}
        for project, words in (("a project without it", '{"text_variables": {"OTHER": "o"}}'), ("no project", None), ("a project's own value", '{"text_variables": {"SUB": "PRO"}}')):
            for n, cli in enumerate(clis):
                for name in only:
                    for listed in (True, False):
                        where = Path(tmp, str(len(jobs)), "p"); where.mkdir(parents=True)
                        (where / "b.kicad_pcb").write_text(board(listed))
                        if words: (where / "b.kicad_pro").write_text(words)
                        jobs[n, project, name, listed] = pool.submit(run, cli, COMMANDS[name], where, where.parent / "out")
        for n, cli in enumerate(clis):
            for project in dict.fromkeys(k[1] for k in jobs):
                for name in only:
                    a, b = jobs[n, project, name, True].result(), jobs[n, project, name, False].result()
                    if not b[2]: print(f"none {n} {name}, {project}: {b[1]!r}"); bad += n == 0; continue
                    if (a[2] != b[2]) == (name in KEPT and "own value" not in project): continue
                    bad += 1
                    files = [f for f in sorted(set(a[2]) | set(b[2])) if a[2].get(f) != b[2].get(f)]
                    print(f"FAIL {'ours' if n == 0 else 'KiCad'} {name}, {project}: the board's own list {'changes ' + ', '.join(files[:4]) if files else 'is not read'}")
    print("all as expected" if not bad else f"{bad} wrong")
    sys.exit(bad > 0)


main()
