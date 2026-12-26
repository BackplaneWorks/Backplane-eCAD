#!/usr/bin/env python3
"""symbol_pictures.py CLI [--stock]: `sym export svg` against KiCad 17.4, on symbols made here for the rules the stock
libraries hardly use, and with --stock on every library KiCad ships. The files must be the same but for their dates."""
import atexit, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
O = os.path.abspath(sys.argv[1])
K = os.environ.get("KICAD_CLI") or os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli")
STOCK = os.path.join(os.path.dirname(os.path.dirname(K)), "share/kicad/symbols")
W = tempfile.mkdtemp(prefix="symbol-pictures.", dir=os.environ.get("BP_TMP"))
atexit.register(shutil.rmtree, W, True)
E = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
F = "(effects (font (size 1.27 1.27)))"
def field(n, v, x=0, y=0, more=""): return f'(property "{n}" "{v}" (at {x} {y} 0) {more} {F})'
def pin(x, y, a, name, num, more="", kind="passive", long=2.54): return f'(pin {kind} line (at {x} {y} {a}) (length {long}) {more} (name "{name}" {F}) (number "{num}" {F}))'
BOX = "(rectangle (start -5.08 5.08) (end 5.08 -5.08) (stroke (width 0.254) (type default)) (fill (type background)))"
def sym(n, body, ref="U", head="", fields="", units=None):
    units = units or [(f"{n}_1_1", body)]
    return f'(symbol "{n}" {head} (exclude_from_sim no) (in_bom yes) (on_board yes) {field("Reference", ref, 0, 7.62)} {field("Value", n, 0, -7.62)} {fields} ' + " ".join(f'(symbol "{u}" {b})' for u, b in units) + ")"
S = [sym("asked", BOX, ref="U?"), sym("power", BOX, ref="#PWR"), sym("noref", BOX, ref=""),
     sym("more fields", BOX, fields=field("Zeta", "b text", 0, 10) + field("Alpha", "a text", 0, 12) + field("Same", "a text", -3, 12) + field("Gone", "0", 0, 40, "(hide yes)")),
     sym("many", "", units=[(f"many_{u}_1", BOX + pin(-7.62, 0, 0, f"N{u}", u)) for u in (1, 2, 3)]),
     sym("hidden pin", BOX + pin(-20.32, 0, 0, "LONG_HIDDEN_NAME", "101", "(hide yes)") + pin(0, 30.48, 270, "NC", "7", "(hide yes)", "no_connect")),
     sym("thin", '(circle (center 0 0) (radius 1) (stroke (width 0.0001) (type default)) (fill (type outline))) (polyline (pts (xy 0 0) (xy 3 3)) (stroke (width 0.03) (type dash)) (fill (type none)))'),
     sym("empty text", f'(text "G" (at -5 3 0) {F}) (text "" (at -4 3 0) (effects (font (size 3 3)))) (text "H" (at -3 3 0) {F})'),
     sym("bold", '(text "+" (at 0 0 0) (effects (font (size 1.27 1.27) (thickness 0.254) (bold yes)))) (text "x" (at 3 0 0) (effects (font (size 1.27 1.27) (bold yes))))'),
     sym("arcs", "".join(f'(arc (start {x} 0) (mid {x + 1.27} {m}) (end {x + 2.54} 0) (stroke (width 0) (type default)) (fill (type {f})))' for x, m, f in ((-5.08, 1.2645, "none"), (-2.54, 1.27, "none"), (0, -1.2645, "none"), (2.54, 0.3, "outline")))),
     sym("two styles", "", head="(body_styles demorgan)", units=[("two styles_1_1", BOX), ("two styles_1_2", "(circle (center 0 0) (radius 5) (stroke (width 0) (type default)) (fill (type none)))")]),
     sym("named styles", "", head='(body_styles "Wide One" "Ünder" "C")', units=[(f"named styles_1_{s}", f"(circle (center 0 0) (radius {s}) (stroke (width 0) (type default)) (fill (type none)))") for s in (1, 2, 3)]),
     sym("leftover style", "", units=[("leftover style_1_1", BOX), ("leftover style_1_2", "(circle (center 0 0) (radius 9) (stroke (width 0) (type default)) (fill (type none)))")])]
for w, a in (("right", (-7.62, 0, 0)), ("left", (7.62, 0, 180)), ("up", (0, -7.62, 90)), ("down", (0, 7.62, 270))):
    for h, head in (("in", "(pin_names (offset 1.016))"), ("out", "(pin_names (offset 0))"), ("bare", "(pin_names (hide yes))"), ("noname", "(pin_numbers (hide yes))")):
        S.append(sym(f"stack {w} {h}", BOX + pin(*a, "A LONGER NAME", "[1,15,38,39,A2-A5]"), head=head))
        S.append(sym(f"plain {w} {h}", BOX + pin(*a, "RC14/T1CK", "74"), head=head))
SHOWN = ("first", "first_and_icon", "first_and_count", "icon_only")
for s in SHOWN: S += [sym(f"{s} {w}", BOX + pin(*a, "N", "[1,15,38,39]", f"(number_display {s})")) for w, a in (("right", (-7.62, 0, 0)), ("down", (0, 7.62, 270)))]
S += [sym(f"icon {h}", BOX + pin(-7.62, 0, 0, "GND", "[1,2,3]", "(stack_icon_on_name yes)"), head=f"(pin_names (offset {h}))") for h in ("0", "1.016")]
lib = os.path.join(W, "made.kicad_sym")
open(lib, "w").write('(kicad_symbol_lib (version 20260826) (generator "x")\n' + "\n".join(S) + ")\n")
old = os.path.join(W, "old.kicad_sym")
open(old, "w").write('(kicad_symbol_lib (version 20241209) (generator "x")\n' + "\n".join(x for x in S if "body_styles" not in x and "number_display" not in x and "stack_icon" not in x) + ")\n")
def plain(t): return re.sub(r"\d{4}[-/]\d\d[-/]\d\d[T ]\d\d:\d\d:\d\d", "", t)
def run(job):
    i, (src, more) = job
    got = []
    for c, exe in (("K", K), ("O", O)):
        d = f"{W}/{c}{i}"
        p = subprocess.run([exe, "sym", "export", "svg", "-o", d, *more, src], env=E, capture_output=True, text=True, errors="replace", timeout=400)
        got.append((p.returncode, (p.stdout.replace(d, ""), p.stderr.replace(d, "")), {f: plain(open(f"{d}/{f}", errors="replace").read()) for f in (sorted(os.listdir(d)) if os.path.isdir(d) else ())}))
        shutil.rmtree(d, True)
    return src, more, got
jobs = [(lib, []), (lib, ["--black-and-white"]), (lib, ["--include-hidden-pins"]), (lib, ["--include-hidden-fields"]), (old, [])]
if "--stock" in sys.argv: jobs = [(os.path.join(STOCK, x), []) for x in sorted(os.listdir(STOCK)) if x.endswith((".kicad_sym", ".kicad_symdir"))]
if not jobs: sys.exit(f"no symbol libraries in {STOCK}")
files = bad = 0
with ThreadPoolExecutor(6) as ex:
    for src, more, ((kr, ks, k), (r, s, o)) in ex.map(run, enumerate(jobs)):
        odd = [f for f in sorted(k.keys() | o.keys()) if k.get(f) != o.get(f)]
        files += len(k); bad += len(odd) + (kr != r or ks != s or not k)
        if odd or kr != r or ks != s or not k: print("DIFF", os.path.basename(src), *more, f"status {kr} {r}, words {'the same' if ks == s else 'differ'}, {len(odd)} of {len(k)} files")
        for f in odd[:12]:
            d = [(a.strip()[:100], b.strip()[:100]) for a, b in zip(k.get(f, "").splitlines(), o.get(f, "").splitlines()) if a != b]
            print("  ", f, "only KiCad" if f not in o else "only here" if f not in k else d[:1] or "another length")
print(f"{files} pictures, {bad} differ")
sys.exit(bad > 0)
