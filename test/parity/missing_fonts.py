#!/usr/bin/env python3
"""missing_fonts.py CLI [CASE...]: what KiCad 17.4 and CLI say of fonts this computer does not have, over the
commands that read a board or a schematic, on designs made here. Each is named once a run, in KiCad's order.
Also that a text in "KiCad Font" is drawn like one that names no font. The time of day before a line is left out."""
import atexit, json, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
O = os.path.abspath(sys.argv[1])
K = os.environ.get("KICAD_CLI") or os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli")
W = tempfile.mkdtemp(prefix="missing-fonts.", dir=os.environ.get("BP_TMP"))
atexit.register(shutil.rmtree, W, True)
os.chdir(W)
E = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", BLOOD_KICAD_UNVERIFIED="1")

def f(n, x="", s="1 1"): return f'(effects (font (face "{n}") (size {s}) (thickness 0.15){x}))'
def u(i): return f'(uuid "00000000-0000-4000-8000-{i:012d}")'
HD = '(kicad_pcb (version 20250901) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (19 "Cmts.User" user) (17 "Dwgs.User" user) (25 "Edge.Cuts" user) (35 "F.Fab" user)) (net 0 "")'
RECT = '(gr_rect (start 0 0) (end 90 90) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))'
def t(n, x="", y=0): return f'(gr_text "T" (at 10 {y}) (layer "F.SilkS") {f(n, x)})'
FP = f'''(property "Reference" "R1" (at 0 0) (layer "F.SilkS") {f("FpRef")}) (property "Value" "V" (at 0 2) (layer "F.Fab") {f("FpVal")}) (property "Zed" "V" (at 0 2) (layer "F.Fab") (hide yes) {f("FpHid")}) (fp_text user "x" (at 0 3) (layer "F.SilkS") {f("FpUser")}))'''
TB = f'(gr_text_box "b" (start 1 1) (end 9 9) (layer "F.SilkS") {f("Box")})'
DIM = f'(dimension (type aligned) (layer "Dwgs.User") (pts (xy 0 0) (xy 20 0)) (height 5) (format (prefix "") (suffix "") (units 3) (units_format 1) (precision 4)) (style (thickness 0.1) (arrow_length 1.27) (text_position_mode 0) (extension_height 0.58) (extension_offset 0.5)) (gr_text "20" (at 10 4) (layer "Dwgs.User") {f("DimF")}))'
TAB = f'(table (column_count 1) (layer "F.SilkS") (border (external yes) (header yes) (stroke (width 0.1) (type solid))) (separators (rows yes) (cols yes) (stroke (width 0.1) (type solid))) (column_widths 20) (row_heights 5) (cells (table_cell "c" (start 50 50) (end 70 55) (margins 1 1 1 1) (span 1 1) (layer "F.SilkS") {f("TabF")})))'
def put(n, s):
    os.makedirs(os.path.dirname(n) or ".", exist_ok=True)
    open(n, "w").write(s)
put("mix.kicad_pcb", HD + TAB + DIM + TB + t("Zeta") + t("Alpha", y=3) + t("Alpha", " (bold yes)", 5) + t("Alpha", " (italic yes)", 6) + t("Alpha", y=9)
    + t("KiCad Font", y=20) + t("KiCad Fontastic", y=22) + t("Noto Sans", " (bold yes)", 24) + t("Noto Sans Bold", y=26) + t("noto sans", y=28)
    + '(gr_text "say (face \\"Quoted\\")" (at 10 40) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15))))'
    + f'(footprint "a:b" (layer "F.Cu") (at 30 30) {FP}' + RECT + ")\n")
def tag(font, style, layer="F.SilkS"): return f'(gr_text "Tag" (at 30 30) (layer "{layer}") ' + font.replace(" (thick", style + " (thick") + ")"
for n, font in (("kf", f("KiCad Font")), ("none", f("").replace('(face "") ', ""))):
    put(n + "/tag.kicad_pcb", HD + tag(font, "") + tag(font, " (bold yes)", "F.Cu") + '(gr_text_box "b" (start 1 1) (end 19 9) (layer "F.SilkS") ' + font + ")" + RECT + ")\n")
FPL = f'(footprint "b" (version 20250901) (generator "pcbnew") (layer "F.Cu") {FP}\n'
for c in "KO":
    put(f"L{c}.pretty/b.kicad_mod", FPL); put(f"U{c}.pretty/b.kicad_mod", FPL)
sf = lambda n, x="": f(n, x, "1.27 1.27").replace(" (thickness 0.15)", "")
def sheet(i, body, libs=""): return f'(kicad_sch (version 20250610) (generator "eeschema") {u(i)} (paper "A4") (lib_symbols {libs}) {body})\n'
def tx(n, i, y, x=""): return f'(text "t" (exclude_from_sim no) (at 20 {y} 0) {sf(n, x)} {u(i)})'
def kid(n, i, y): return f'(sheet (at 100 {y}) (size 10 10) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) {u(i)} (property "Sheetname" "{n}" (at 100 {y} 0) {sf("Sn" + n)}) (property "Sheetfile" "{n}.kicad_sch" (at 100 {y + 11} 0) {sf("Sf" + n)}) (instances (project "top" (path "/00000000-0000-4000-8000-000000000001" (page "{i}")))))'
SYM = f'(symbol "Q" (exclude_from_sim no) (in_bom yes) (on_board yes) (property "Reference" "U" (at 0 0 0) {sf("SymR")}) (property "Value" "Q" (at 0 2 0) {sf("SymV")}) (symbol "Q_1_1" (text "x" (at 0 5 0) {sf("SymT")})))'
put("top.kicad_sch", sheet(1, tx("RootB", 11, 20) + tx("RootA", 12, 90) + tx("RootA", 13, 95, " (bold yes)") + kid("kid1", 21, 20) + kid("kid2", 22, 60) + '(sheet_instances (path "/" (page "1")))', SYM.replace('"Q"', '"L:Q"', 1)))
put("kid1.kicad_sch", sheet(2, tx("KidOne", 31, 20) + tx("RootA", 32, 30), SYM.replace('"Q"', '"L:P"', 1).replace("Q_1_1", "P_1_1").replace("Sym", "KidSym")))
put("wks.kicad_wks", '(kicad_wks (version 20231118) (generator "pl_editor") (setup (textsize 1.5 1.5) (linewidth 0.15) (textlinewidth 0.15) (left_margin 10) (right_margin 10) (top_margin 10) (bottom_margin 10)) (tbtext "x" (name "") (pos 50 50) (font (face "Wks"))))')
put("kid2.kicad_sch", sheet(3, tx("KidTwo", 41, 20)))
shutil.copy("top.kicad_sch", "mix.kicad_sch")
LIB = f'(kicad_symbol_lib (version 20250610) (generator "x") {SYM})\n'
for c in "KO": put(f"S{c}.kicad_sym", LIB); put(f"V{c}.kicad_sym", LIB)
for n in ("mix", "top"): put(n + ".kicad_pro", '{"meta":{"version":1}}')
J = lambda i, ty: {"id": i, "type": ty, "description": "", "settings": {}}
put("mix.kicad_jobset", json.dumps({"jobs": [J("a", "pcb_export_drill"), J("b", "pcb_export_pos"), J("c", "sch_export_netlist")], "meta": {"version": 1},
    "outputs": [{"id": "o", "type": "folder", "description": "", "only": [], "settings": {"output_path": "jout"}}]}))
for c in "KO": put(f"{c}/x", ""); put(f"{c}/fs/x", ""); put(f"{c}/ss/x", "")
C = {}
for n, a in {"drc": "drc -o @/r.rpt", "render": "render -o @/x.png -w 160 --height 120", "gerbers": "export gerbers -o @/g/", "svg": "export svg --mode-single -l F.SilkS -o @/s.svg",
             "pdf": "export pdf --mode-single -l F.SilkS -o @/s.pdf", "dxf": "export dxf --mode-single -l F.SilkS -o @/s.dxf", "pos": "export pos -o @/p.pos", "drill": "export drill -o @/d/",
             "stats": "export stats -o @/s.txt", "gencad": "export gencad -o @/s.cad", "ipcd356": "export ipcd356 -o @/s.d", "vrml": "export vrml -o @/s.wrl", "step": "export step -o @/s.step",
             "glb": "export glb -o @/s.glb", "odb": "export odb -o @/s.zip", "ipc2581": "export ipc2581 -o @/s.xml"}.items():
    C[n] = ["pcb"] + a.split() + ["mix.kicad_pcb"]
for n in ("kf", "none"):
    b = f"{n}/tag.kicad_pcb"
    C[n] = f"pcb export svg --mode-single -l F.SilkS,F.Cu -o @/{n}/tag.svg {b}".split()
    C[n + "-gerbers"] = f"pcb export gerbers -l F.SilkS,F.Cu -o @/{n}/ {b}".split()
    C[n + "-odb"] = f"pcb export odb --compression none -o @/{n}/odb {b}".split()
    C[n + "-ipc"] = f"pcb export ipc2581 -o @/{n}/tag.xml {b}".split()
    C[n + "-drc"] = f"pcb drc --format json -o @/{n}/tag.json {b}".split()
C["wks"] = "sch export pdf --drawing-sheet wks.kicad_wks -o @/s3.pdf top.kicad_sch".split()
C["pcbwks"] = "pcb export pdf --mode-single --include-border-title --drawing-sheet wks.kicad_wks -l F.SilkS -o @/s4.pdf mix.kicad_pcb".split()
for c in "KO": shutil.copy("mix.kicad_pcb", f"{c}/up.kicad_pcb"); shutil.copy("kid2.kicad_sch", f"{c}/up.kicad_sch")
C["pcbup"] = "pcb upgrade --force @/up.kicad_pcb".split()
C["schup"] = "sch upgrade --force @/up.kicad_sch".split()
for n, a in {"erc": "erc -o @/e.rpt", "net": "export netlist -o @/n.net", "bom": "export bom -o @/b.csv", "spdf": "export pdf -o @/s1.pdf", "ssvg": "export svg -o @/ssvg",
             "sdxf": "export dxf -o @/sdxf", "sdef": "export pdf --default-font Nope -o @/s2.pdf"}.items():
    C[n] = ["sch"] + a.split() + ["top.kicad_sch"]
C["fpsvg"] = "fp export svg -o @/fs L@.pretty".split()
C["symsvg"] = "sym export svg -o @/ss S@.kicad_sym".split()
C["fpup"] = "fp upgrade --force U@.pretty".split()
C["symup"] = "sym upgrade --force V@.kicad_sym".split()
C["job"] = "jobset run -f mix.kicad_jobset mix.kicad_pro".split()

def run(item):
    n, a = item
    out = []
    for c, exe in (("K", K), ("O", O)):
        p = subprocess.run([exe] + [x.replace("@", c) for x in a], env=E, capture_output=True, text=True, errors="replace", timeout=90)
        out.append((p.returncode, [re.sub(r"^\d\d:\d\d:\d\d( [AP]M)?: ", "", l) for l in p.stderr.splitlines() if "font" in l.lower()], sum("not found; sub" in l for l in p.stdout.splitlines())))
    return n, out
# Outline fonts are not drawn natively in these yet, so they stop where KiCad goes on.
LEFT = {"pcbwks", "fpsvg", "symsvg"}
good = left = 0
only = set(sys.argv[3:])
todo = [i for i in C.items() if not only or i[0] in only]
with ThreadPoolExecutor(4) as ex:
    for n, (k, o) in ex.map(run, todo):
        same = k == o; good += same
        known = not same and n in LEFT; left += known
        short = lambda r: f"rc={r[0]} out={r[2]} " + "; ".join(l.replace("not found; substituting", "->").replace("Noto Sans", "NS") for l in r[1])
        print(("same " if same else "LEFT " if known else "DIFF ") + n + (f" ({len(k[1])} lines)" if same else ""))
        if not same: print("   K", short(k)[:900]); print("   O", short(o)[:900])
print(good, "of", len(todo), "say the same,", left, "left")
def drawn(c, n):
    """What the plots of `n` hold, without times and new ids."""
    out = []
    for d, _, files in sorted(os.walk(f"{c}/{n}")):
        for x in sorted(files):
            out.append(re.sub(r"\d{4}-?\d\d-?\d\d[T. ]?[\d:]+|[0-9a-f]{8}-[0-9a-f-]{27}", "", open(os.path.join(d, x), errors="replace").read()))
    return out
alike = True
if not only:
    for c in "KO":
        a, b = drawn(c, "kf"), drawn(c, "none")
        same = len(a) > 4 and a == b; alike &= same
        print(("same " if same else "DIFF ") + f"{c}: a text in KiCad Font and one in no font, {len(a)} files" + ("" if same else f", {sum(x != y for x, y in zip(a, b))} differ"))
sys.exit(good + left != len(todo) or not alike)
