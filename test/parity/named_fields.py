#!/usr/bin/env python3
"""named_fields.py CLI: fields that show their name, with a text, without one and with a variable that is empty, on every
kind of label, a symbol and a sheet. `sch export svg` against KiCad 17.4: the files must be the same but for dates."""
import atexit, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
O = os.path.abspath(sys.argv[1])
K = os.environ.get("KICAD_CLI") or os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli")
W = tempfile.mkdtemp(prefix="named-fields.", dir=os.environ.get("BP_TMP"))
atexit.register(shutil.rmtree, W, True)
E = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
F = "(effects (font (size 1.27 1.27)) (justify left))"
n = 0
def uid():
    global n
    n += 1
    return f'(uuid "00000000-0000-4000-8000-{n:012d}")'
def prop(name, says, x, y, more="(show_name yes)"): return f'(property "{name}" "{says}" (at {x} {y} 0) {more} {F})'
out, y = [], 20
KINDS = [("label", '"L{}"', ""), ("global_label", '"G{}"', "(shape input)"), ("hierarchical_label", '"H{}"', "(shape input)"), ("netclass_flag", '""', "(length 2.54) (shape round)")]
for kind, said, more in KINDS:
    for i, (name, says) in enumerate([("Netclass", ""), ("Netclass", "HV"), ("Component Class", ""), ("Mine", ""), ("Mine", "${TITLE}"), ("Mine", "x ${TITLE}")]):
        x = 20 + 40 * i
        out.append(f'({kind} {said.format(i)} {more} (at {x} {y} 0) {F} {uid()} {prop(name, says, x, y + 3)} {prop("Quiet", "", x, y + 6, "")})')
    y += 15
LIB = f'(symbol "T:S" (in_bom yes) (on_board yes) (property "Reference" "U" (at 0 0 0) {F}) (property "Value" "S" (at 0 0 0) {F}) (symbol "S_1_1" (rectangle (start -2 2) (end 2 -2) (stroke (width 0) (type default)) (fill (type none)))))'
out.append(f'(symbol (lib_id "T:S") (at 40 100 0) (unit 1) (in_bom yes) (on_board yes) (dnp no) {uid()} {prop("Reference", "U1", 45, 98)} {prop("Value", "S", 45, 100)} {prop("Footprint", "", 45, 102)} {prop("Mine", "", 45, 104)} {prop("Var", "${TITLE}", 45, 106)} (instances (project "" (path "/00000000-0000-4000-8000-999999999999" (reference "U1") (unit 1)))))')
out.append(f'(sheet (at 100 90) (size 30 20) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) {uid()} {prop("Sheetname", "Sub", 100, 89)} {prop("Sheetfile", "sub.kicad_sch", 100, 112)} {prop("Mine", "", 100, 115)} (instances (project "" (path "/00000000-0000-4000-8000-999999999999" (page "2")))))')
def sheet(items, own, lib=""): return f'(kicad_sch (version 20260306) (generator "eeschema") (uuid "{own}") (paper "A3") (lib_symbols {lib}) {items} (sheet_instances (path "/" (page "1"))))\n'
open(f"{W}/top.kicad_sch", "w").write(sheet("\n".join(out), "00000000-0000-4000-8000-999999999999", LIB))
open(f"{W}/sub.kicad_sch", "w").write(sheet("", "00000000-0000-4000-8000-888888888888"))
def run(c):
    p = subprocess.run([{"K": K, "O": O}[c], "sch", "export", "svg", "-o", f"{W}/{c}", f"{W}/top.kicad_sch"], env=E, capture_output=True, text=True, timeout=120)
    files = {f: re.sub(r"\d{4}[-/]\d\d[-/]\d\d[T ]\d\d:\d\d:\d\d", "", open(f"{W}/{c}/{f}").read()) for f in sorted(os.listdir(f"{W}/{c}"))} if os.path.isdir(f"{W}/{c}") else {}
    return p.returncode, files, p.stderr
with ThreadPoolExecutor(2) as ex: (kr, k, ke), (r, o, e) = ex.map(run, "KO")
bad = kr != r or not k or k.keys() != o.keys()
if bad: print("DIFF status", kr, r, list(k), list(o), ke[:200], e[:200])
words = lambda t: re.findall(r'<text x="([^"]*)" y="([^"]*)"[^>]*>([^<]*)', t)
for f in k.keys() & o.keys():
    a, b = words(k[f]), words(o[f])
    if k[f] == o[f]: print(f"same {f}: {len(a)} texts"); continue
    bad = True
    print(f"DIFF {f}: only KiCad {[x for x in a if x not in b][:12]}, only here {[x for x in b if x not in a][:12]}")
sys.exit(bad)
