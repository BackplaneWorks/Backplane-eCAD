#!/usr/bin/env python3
"""outline_fonts.py CLI [CASE...]: texts in outline fonts of footprints, symbols and a board's drawing sheet, drawn by
KiCad 17.4 and by CLI from designs made here. The files must be the same but for their dates."""
import atexit, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
O = os.path.abspath(sys.argv[1])
K = os.environ.get("KICAD_CLI") or os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli")
W = tempfile.mkdtemp(prefix="outline-fonts.", dir=os.environ.get("BP_TMP"))
atexit.register(shutil.rmtree, W, True)
os.chdir(W)
E = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
def put(n, s):
    os.makedirs(os.path.dirname(n) or ".", exist_ok=True)
    open(n, "w").write(s)
FONTS = {"plain": '(face "Noto Sans")', "bold": '(face "Noto Sans")|(bold yes)', "italic": '(face "Noto Sans")|(italic yes)', "missing": '(face "No Such Font")',
         "missbold": '(face "No Such Font")|(bold yes) (italic yes)', "own": '(face "KiCad Font")', "none": ""}
def fx(font, size, more=""):
    face, _, style = font.partition("|")
    return f"(effects (font {face} (size {size}) (thickness 0.15) {style}) {more})"
LOOKS = {"level": (0, "", "Ag Wx"), "turned": (90, "(justify left)", "Ag Wx"), "slant": (30, "(justify right bottom)", "Ag Wx"), "mirror": (0, "(justify mirror)", "Ag"), "lines": (0, "(justify left top)", "One\\nTwo gj")}
for fn, font in FONTS.items():
    for ln, (turn, more, text) in LOOKS.items():
        n = f"{fn}-{ln}"
        put(f"fp.pretty/{n}.kicad_mod", f'''(footprint "{n}" (version 20250901) (generator "pcbnew") (layer "F.Cu")
  (property "Reference" "REF**" (at 0 -4 {turn}) (layer "F.SilkS") {fx(font, "1 1", more)}) (property "Value" "{n}" (at 0 4 0) (layer "F.Fab") {fx(font, "1.2 0.8")})
  (fp_text user "{text}" (at 6 0 {turn}) (layer "F.SilkS") {fx(font, "1.5 1.5", more)}) (fp_text user "${{REFERENCE}}" (at -6 0 {turn}) (layer "F.Fab") {fx(font, "1 1")})
  (fp_text_box "Boxed words that wrap" (start 10 10) (end 18 18) (stroke (width 0.1) (type solid)) (layer "F.SilkS") {fx(font, "1 1", "(justify left top)")}) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu" "F.Mask")))
''')
        if ln == "mirror": more = ""
        put(f"{n}.kicad_sym", f'''(kicad_symbol_lib (version 20250610) (generator "x") (symbol "{n}" (exclude_from_sim no) (in_bom yes) (on_board yes)
  (property "Reference" "U" (at 0 7.62 {turn // 90 * 90}) {fx(font, "1.27 1.27", more)}) (property "Value" "{n}" (at 0 -7.62 0) {fx(font, "1.27 1.27")})
  (symbol "{n}_1_1" (rectangle (start -5.08 5.08) (end 5.08 -5.08) (stroke (width 0) (type default)) (fill (type background))) (text "{text}" (at 0 0 {turn * 10}) {fx(font, "1.27 1.27", more)})
   (text_box "Boxed words" (at 10 0 0) (size 8 6) (margins 0.5 0.5 0.5 0.5) (stroke (width 0) (type default)) (fill (type none)) {fx(font, "1.27 1.27", "(justify left top)")}))))
''')
def tb(text, x, y, font, more=""):
    face, _, style = font.partition("|")
    return f'(tbtext "{text}" (name "") (pos {x} {y}) (font {face} (size 3 3) {style.replace("(bold yes)", "bold").replace("(italic yes)", "italic")}) {more})'
put("sheet.kicad_wks", '(kicad_wks (version 20231118) (generator "pl_editor") (setup (textsize 1.5 1.5) (linewidth 0.15) (textlinewidth 0.15) (left_margin 10) (right_margin 10) (top_margin 10) (bottom_margin 10)) (rect (name "") (start 0 0 ltcorner) (end 0 0)) '
    + " ".join(tb(f"{n} %T gj", 20 + 60 * (i % 2), 20 + 12 * i, f, ["", "(justify left)", "(rotate 90)", "(justify right) (repeat 2) (incrx 5) (incry 5)"][i % 4]) for i, (n, f) in enumerate(FONTS.items())) + ")")
put("b.kicad_pcb", '(kicad_pcb (version 20250901) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (title_block (title "Name")) (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (net 0 "") (gr_rect (start 50 50) (end 90 90) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts")))\n')
C = {"fp": ("fp export svg -o @/fp fp.pretty", "fp"), "sheet-svg": ("pcb export svg --mode-single -l Edge.Cuts --drawing-sheet sheet.kicad_wks -o @/b.svg b.kicad_pcb", "b.svg"),
     "sheet-dxf": ("pcb export dxf --mode-single --include-border-title -l Edge.Cuts --drawing-sheet sheet.kicad_wks -o @/b.dxf b.kicad_pcb", "b.dxf"),
     "sheet-gerber": ("pcb export gerbers --include-border-title -l Edge.Cuts --drawing-sheet sheet.kicad_wks -o @/g/ b.kicad_pcb", "g")}
for fn in FONTS:
    for ln in LOOKS: C[f"sym-{fn}-{ln}"] = (f"sym export svg -o @/s-{fn}-{ln} {fn}-{ln}.kicad_sym", f"s-{fn}-{ln}")
# Times, and the lines that name the program that wrote the file.
def plain(t):
    t = re.sub(r"\d{4}[-/]\d\d[-/]\d\d[T ]\d\d:\d\d:\d\d(-?\d\d:\d\d|Z)?|\d\d:\d\d:\d\d( [AP]M)?: ", "", t)
    return re.sub(r'%TF\.GenerationSoftware[^\n]*|G04 Created by[^\n]*|"(Vendor|Application|Version)": *"[^"]*"', "", t)
def run(item):
    n, (a, made) = item
    got = []
    for c, exe in (("K", K), ("O", O)):
        os.makedirs(c, exist_ok=True)
        if not made.count("."): os.makedirs(f"{c}/{made}", exist_ok=True)
        p = subprocess.run([exe] + a.replace("@", c).split(), env=E, capture_output=True, text=True, errors="replace", timeout=300)
        top = f"{c}/{made}"
        files = {x: plain(open(f"{top}/{x}", errors="replace").read()) for x in sorted(os.listdir(top)) if os.path.isfile(f"{top}/{x}")} if os.path.isdir(top) else {made: plain(open(top, errors="replace").read())} if os.path.exists(top) else {}
        got.append((p.returncode, plain(p.stderr), files))
    return n, got
only, bad = sys.argv[2:], 0
todo = [i for i in C.items() if not only or any(i[0].startswith(o) for o in only)]
with ThreadPoolExecutor(4) as ex:
    for n, (k, o) in ex.map(run, todo):
        odd = [x for x in sorted(k[2].keys() | o[2].keys()) if k[2].get(x) != o[2].get(x)]
        same = not odd and k[0] == o[0] and k[1] == o[1] and k[2]
        bad += not same
        print(("SAME " if same else "DIFF ") + f"{n}: {len(k[2]) - len(odd)} of {len(k[2])} files" + ("" if same else f"; status {k[0]} {o[0]}; {odd[:8]}"))
        if k[1] != o[1]: print("   K", k[1][:200].strip().replace("\n", " / ")); print("   O", o[1][:200].strip().replace("\n", " / "))
        for x in odd[:2]:
            a, b = (d[2].get(x, "").splitlines() for d in (k, o))
            d = [(p, q) for p, q in zip(a, b) if p != q]
            print(f"   {x}: {len(a)} {len(b)} lines, {len(d)} differ" + (f": {d[0][0][:110]!r} {d[0][1][:110]!r}" if d else ""))
print(len(todo) - bad, "of", len(todo), "the same")
sys.exit(bad > 0)
