#!/usr/bin/env python3
"""Which names count as the same variant, in every command with --variant: ours against kicad-cli.

A board and a sheet hold one variant, spelled one way in the list and another way on part R2, which it leaves out, and
the command is asked for a third way. What a command writes is compared with what the same program writes for a variant
"V" spelled alike in all three (FITTED), and for no variant (PLAIN), so formats that differ in other ways can be compared.

usage: variant_names.py CLI [-v]
Where KiCad 17.4 is not installed: VERDICTS=FILE takes what it did from a file, which SAVE=FILE writes where it is.
INPUTS=FOLDER copies its boards and sheets from there and writes none itself; KEEP=FOLDER, a new one, is where a run leaves them.
"""
import json, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ORACLE = os.environ.get("KICAD_ORACLE_CLI", str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"))
# in the list, on the part, asked for
NAMES = {
    "alike": ("Qxq", "Qxq", "Qxq"), "case": ("Proto", "proto", "PROTO"), "accents": ("Été", "été", "ÉTÉ"), "accent asked": ("Été", "Été", "été"), "accent on part": ("Été", "été", "Été"),
    "cyrillic": ("Проба", "проба", "ПРОБА"), "greek": ("Σας", "σας", "ΣΑΣ"), "sharp s": ("Straße", "straße", "STRASSE"), "capital sharp s": ("STRAẞE", "straße", "Straße"),
    "dotted i": ("İki", "iki", "İKI"), "decomposed": ("E\u0301te", "\u00c9te", "\u00e9te"), "Default": ("Default", "Default", "Default"), "default": ("Default", "Default", "default"),
    "part only": ("Qxq", "Zvz", "zvz"), "no list": (None, "Zvz", "zvz"), "reserved": ("Qxq", "Qxq", "< Default >"), "reserved small": ("Qxq", "Qxq", "< default >"), "reserved listed": ("< Default >", "< Default >", "< Default >"), "empty": ("Qxq", "Qxq", ""), "unknown": ("Qxq", "Qxq", "None such"),
}
FONT = "(effects (font (size 1 1) (thickness 0.15)))"
SHOWN = "F.Cu,F.SilkS,F.Fab,F.Paste,Edge.Cuts"
FAB = ["--cdnp", "--sdnp"]
COMMANDS = {
    "pos": ["pcb", "export", "pos", "--format", "csv", "--exclude-dnp", "-o", "{}/o.csv"], "gerbers": ["pcb", "export", "gerbers", "-l", SHOWN, *FAB, "-o", "{}/"],
    "pdf": ["pcb", "export", "pdf", "--mode-single", "-l", SHOWN, *FAB, "-o", "{}/o.pdf"], "svg": ["pcb", "export", "svg", "--mode-single", "-l", SHOWN, *FAB, "-o", "{}/o.svg"],
    "dxf": ["pcb", "export", "dxf", "--mode-single", "-l", SHOWN, *FAB, "-o", "{}/o.dxf"], "png": ["pcb", "export", "png", "-l", SHOWN, *FAB, "-o", "{}/o.png"],
    "ipc2581": ["pcb", "export", "ipc2581", "-o", "{}/o.xml"], "odb": ["pcb", "export", "odb", "--compression", "none", "-o", "{}/odb"],
    "board bom": ["pcb", "export", "bom", "--exclude-dnp", "-o", "{}/o.csv"], "drc": ["pcb", "drc", "--format", "json", "--severity-all", "-o", "{}/o.json"],
    "sheet bom": ["sch", "export", "bom", "--exclude-dnp", "-o", "{}/o.csv"], "netlist": ["sch", "export", "netlist", "--format", "orcadpcb2", "-o", "{}/o.net"], "sheet pdf": ["sch", "export", "pdf", "-o", "{}/o.pdf"],
    "sheet svg": ["sch", "export", "svg", "-o", "{}/"],
}


def uid(n): return f"00000000-0000-4000-8000-{n:012d}"


def board(listed, own):
    def part(i):
        change = f'(variant (name "{own}") (dnp yes) (exclude_from_bom yes) (exclude_from_pos_files yes) (field (name "Value") (value "other")))' if i == 2 and own else ""
        return f'''(footprint "L:P" (layer "F.Cu") (uuid "{uid(i)}") (at {i * 20} 20) (attr smd) (property "Reference" "R{i}" (at 0 -3 0) (layer "F.SilkS") {FONT}) (property "Value" "10k" (at 0 3 0) (layer "F.Fab") {FONT}) {change}
(fp_rect (start -3 -2) (end 3 2) (stroke (width 0.1) (type solid)) (fill no) (layer "F.Fab"))
(pad "1" smd rect (at -1 0) (size 1 1) (layers "F.Cu" "F.Mask" "F.Paste") (net "A")) (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu" "F.Mask" "F.Paste") (net "B")))'''
    known = f'(variants (variant (name "{listed}") (description "d")))' if listed else ""
    return f'''(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4")
(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (13 "F.Paste" user) (5 "F.SilkS" user) (7 "B.SilkS" user) (25 "Edge.Cuts" user) (35 "F.Fab" user))
{known}
(gr_rect (start 0 0) (end 60 40) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts"))
{part(1)}
{part(2)})
'''


def sheet(own):
    def symbol(i):
        change = f'(variant (name "{own}") (dnp yes) (in_bom no) (field (name "Value") (value "other")))' if i == 2 and own else ""
        return f'''(symbol (lib_id "L:R") (at {i * 40} 50 0) (unit 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (uuid "{uid(10 + i)}")
(property "Reference" "R{i}" (at {i * 40} 45 0) (effects (font (size 1.27 1.27)))) (property "Value" "10k" (at {i * 40} 55 0) (effects (font (size 1.27 1.27))))
(property "Footprint" "" (at 0 0 0) (hide yes) (effects (font (size 1.27 1.27)))) (property "Datasheet" "" (at 0 0 0) (hide yes) (effects (font (size 1.27 1.27))))
(pin "1" (uuid "{uid(20 + i)}")) (pin "2" (uuid "{uid(30 + i)}"))
(instances (project "b" (path "/{uid(9)}" (reference "R{i}") (unit 1) {change}))))'''
    return f'''(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.99") (uuid "{uid(9)}") (paper "A4")
(lib_symbols (symbol "L:R" (exclude_from_sim no) (in_bom yes) (on_board yes) (property "Reference" "R" (at 0 5 0) (effects (font (size 1.27 1.27)))) (property "Value" "R" (at 0 -5 0) (effects (font (size 1.27 1.27))))
(property "Footprint" "" (at 0 0 0) (hide yes) (effects (font (size 1.27 1.27)))) (property "Datasheet" "" (at 0 0 0) (hide yes) (effects (font (size 1.27 1.27))))
(symbol "R_0_1" (rectangle (start -2.54 1.27) (end 2.54 -1.27) (stroke (width 0) (type default)) (fill (type none))))
(symbol "R_1_1" (pin passive line (at -5.08 0 0) (length 2.54) (name "1" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
(pin passive line (at 5.08 0 180) (length 2.54) (name "2" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27))))))))
{symbol(1)}
{symbol(2)}
(sheet_instances (path "/" (page "1"))))
'''


def inputs(names, work):
    """The project of one case: a board, a sheet and the project file."""
    listed, own, _ = names
    work.mkdir(parents=True)
    Path(work, "b.kicad_pcb").write_text(board(listed, own), encoding="utf-8"); Path(work, "b.kicad_sch").write_text(sheet(own), encoding="utf-8")
    known = [{"name": listed, "description": "d"}] if listed else []
    Path(work, "b.kicad_pro").write_text(json.dumps({"meta": {"filename": "b.kicad_pro", "version": 3}, "schematic": {"variants": known}}), encoding="utf-8")


def run(cli, command, names, folder, ready=None):
    """The exit code, and what was written with names, places and dates taken out."""
    listed, own, asked = names
    work, out = Path(folder, "p"), Path(folder, "out")
    if ready: shutil.copytree(ready, work)
    else: inputs(names, work)
    out.mkdir()
    args = [a.replace("{}", str(out)) for a in command] + (["--variant", asked] if asked is not None else []) + [f"b.kicad_{command[0]}"]
    done = subprocess.run([cli, *args], cwd=work, capture_output=True, timeout=120, env={**{k: v for k, v in os.environ.items() if k != "PWD"}, "BLOOD_KICAD_NO_BRIDGE": "1"})
    text = b""
    for f in sorted(p for p in out.rglob("*") if p.is_file()):
        data = f.read_bytes().replace(str(folder).encode(), b"")
        data = re.sub(rb"\d{4}[-/]?\d\d[-/]?\d\d[T ]?\d*:?\d*:?\d*([+-]\d\d:?\d\d|Z)?|\d\d:\d\d:\d\d|D:\d{14}\S*|/ID ?\[.*?\]", b"", data)
        data = re.sub(rb"(?m)^(CREATION|SAVE)_DATE=.*$|^\.variant_list=.*$|(?<=^\.current_variant=).*$|\"uuid\": \"[^\"]*\"", b"", data)
        for n in {x for x in names if x} | {"V"}: data = data.replace(b'"' + n.encode() + b'"', b'"V"').replace(n.encode() if len(n) > 2 else b"\0none", b"V")
        text += data
    return done.returncode, text, (done.stdout + done.stderr).decode("utf-8", "replace")[-150:]


def main():
    if hasattr(sys.stdout, "reconfigure"): sys.stdout.reconfigure(encoding="utf-8")
    ours = str(Path(sys.argv[1]).resolve())
    only = [c for c in os.environ.get("ONLY", "").split(",") if c] or list(COMMANDS)
    bad = 0
    saved = json.loads(Path(os.environ["VERDICTS"]).read_text(encoding="utf-8")) if os.environ.get("VERDICTS") else None
    made = {}
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(8) as pool:
        jobs, cases = {}, {**NAMES, "FITTED": ("V", "V", "V"), "PLAIN": ("V", "V", None)}
        place = {k: k.replace(" ", "_").replace("Default", "Default_name") for k in cases}
        if os.environ.get("KEEP"):
            for k, names in cases.items(): inputs(names, Path(os.environ["KEEP"], place[k]))
        ready = {k: Path(os.environ["INPUTS"], place[k]) if os.environ.get("INPUTS") else None for k in cases}
        for who, cli in ((("KiCad", ORACLE),) if saved is None else ()) + (("ours", ours),):
            for c in only:
                for k, names in cases.items(): jobs[who, c, k] = pool.submit(run, cli, COMMANDS[c], names, f"{tmp}/{len(jobs)}", ready[k])
        def verdict(who, c, k):
            rc, text, said = jobs[who, c, k].result()
            fitted, plain = jobs[who, c, "FITTED"].result(), jobs[who, c, "PLAIN"].result()
            if not text: return f"nothing written, exit {rc}"
            same = "no difference" if fitted[1] == plain[1] else "variant" if text == fitted[1] else "plain" if text == plain[1] else "something else"
            return same if rc == 0 else f"{same}, exit {rc}"
        for c in only:
            for k in NAMES:
                a, b = verdict("KiCad", c, k) if saved is None else saved[f"{c}, {k}"], verdict("ours", c, k)
                made[f"{c}, {k}"] = a
                if a != b: bad += 1; print(f"FAIL {c}, {k} {NAMES[k]}: KiCad {a}, ours {b}")
                elif "-v" in sys.argv: print(f"same {c}, {k}: {a}")
    if os.environ.get("SAVE"): Path(os.environ["SAVE"]).write_text(json.dumps(made, indent=1, ensure_ascii=False), encoding="utf-8")
    print(f"{bad} differ of {len(only) * len(NAMES)}")
    sys.exit(bad > 0)


main()
