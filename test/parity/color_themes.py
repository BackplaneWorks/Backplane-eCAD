#!/usr/bin/env python3
"""color_themes.py CLI [WORD]: people's own colour themes against KiCad 17.4: files of every version, broken ones, every way
to write a colour, themes that override items' colours, and how a theme is found. The pictures, messages and exit codes of
`sch`, `pcb`, `sym` and `fp export svg` must be the same but for dates; then 2,900 texts of colours, good and damaged, and
the ground of a PDF. WORD runs only the cases with it in their name."""
import atexit, json, os, random, re, shutil, subprocess, sys, tempfile, zlib
from concurrent.futures import ThreadPoolExecutor
O = os.path.abspath(sys.argv[1])
ONLY = sys.argv[2] if len(sys.argv) > 2 else ""
K = os.environ.get("KICAD_CLI") or os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli")
HERE = os.path.dirname(os.path.abspath(__file__))
W = os.environ.get("KEEP") or tempfile.mkdtemp(prefix="color-themes.", dir=os.environ.get("BP_TMP"))
if not os.environ.get("KEEP"): atexit.register(shutil.rmtree, W, True)

SCH = ("wire", "bus", "junction", "component_body", "component_outline", "pin", "pin_name", "pin_number", "note", "label_local", "label_hier", "label_global",
       "sheet", "sheet_background", "sheet_name", "sheet_filename", "sheet_label", "sheet_fields", "fields", "reference", "value", "worksheet", "background",
       "no_connect", "netclass_flag", "rule_area", "dnp_marker", "bus_junction")
PCB = ("f_silks", "b_silks", "f_mask", "edge_cuts", "dwgs_user", "f_fab", "f_crtyd", "user_1", "worksheet", "background", "margin")
def shade(i): return f"rgb({(i * 37 + 11) % 256}, {(i * 91 + 5) % 256}, {(i * 53 + 70) % 256})"
def full(**top):
    """A theme that gives everything a colour of its own."""
    t = {"meta": {"version": 6, "name": "Mine"}, "schematic": {k: shade(i) for i, k in enumerate(SCH)},
         "board": {**{k: shade(i + 40) for i, k in enumerate(PCB)}, "copper": {"f": shade(80), "b": shade(81), "in1": shade(82)}}}
    return {**t, **top}
def one(color, **more):
    """A theme that writes one colour for the things most drawings have."""
    t = full()
    for k in ("wire", "component_outline", "note", "component_body", "dnp_marker"): t["schematic"][k] = color
    for k in ("f_silks", "edge_cuts", "f_fab"): t["board"][k] = color
    t["board"]["copper"]["f"] = color
    return {**t, **more}
def over(value, **colors):
    t = full()
    t["schematic"] = {**t["schematic"], "override_item_colors": value, **colors}
    return t
FP = {**{k: shade(i + 90) for i, k in enumerate(PCB)}, "copper": {"f": shade(120)}}
CASES = {"all colours": full()}
for v in (None, 0, 1, 2, 3, 4, 5, 7, -1, "6", "5", 6.0, 5.5, True, [], {}): CASES[f"version {v!r}"] = full(meta={"version": v, "name": "Mine"})
CASES |= {"no meta": {k: v for k, v in full().items() if k != "meta"}, "no version": full(meta={"name": "Mine"}), "meta is a list": full(meta=[]),
          "version 0 with footprints": full(meta={"version": 0}, fpedit=FP), "version 1 with footprints": full(meta={"version": 1}, fpedit=FP),
          "no schematic": {"meta": {"version": 6}, "board": full()["board"]}, "no board": {"meta": {"version": 6}, "schematic": full()["schematic"]},
          "schematic is a list": full(schematic=[]), "schematic is a word": full(schematic="red"), "board is a number": full(board=4), "copper is a word": full(board={"copper": "red"}),
          "only meta": {"meta": {"version": 6}}, "nothing": {}, "a list": [], "a word": "red"}
for v in (True, False, 1, 0, "true", "yes", None, []): CASES[f"override {v!r}"] = over(v)
CASES |= {"override, clear paper": over(True, component_body="rgba(1, 2, 3, 0.0)", sheet_background="rgba(9, 8, 7, 0.5)"), "override in version 5": over(True) | {"meta": {"version": 5}}}
for c in ("#102030", "#10203040", "#123", "#12345", "102030", "#XYZXYZ", " #102030", "#1020304050", "red", "RED", "Red", "LIGHT GREY", "light gray", "PUREMAGENTA", "transparent", "nothing", "", " ",
          "rgb(1,2,3)", "rgb( 1 , 2 , 3 )", " rgb(1, 2, 3)", "rgb(1, 2, 3) ", "RGB(1, 2, 3)", "rgb (1, 2, 3)", "rgb(1 2 3)", "rgb(1, 2)", "rgb(1, 2, 3, 4)", "rgb(300, 2, 3)", "rgb(-1, 2, 3)", "rgb(1.5, 2.9, 3)",
          "rgb(10%, 20%, 30%)", "rgb(1, 2, 3", "rgb(1, 2, 3);", "rgb(1, 2, 3)x", "rgba(1, 2, 3)", "rgba(1, 2, 3, 0.5)", "rgba(1, 2, 3, .5)", "rgba(1, 2, 3, 5e-1)", "rgba(1, 2, 3, 1.5)", "rgba(1, 2, 3, -1)", "rgba(1, 2, 3, 50%)",
          "rgba(1, 2, 3, 0,5)", "rgba(1, 2, 3, 0.498)", "rgba(1, 2, 3, 0.002)", "rgba(1, 2, 3, x)", "rgb(255, 255, 255)", "rgba(255, 255, 255, 0.5)", "hsl(1, 2, 3)", 5, None, True, [1, 2, 3], {"r": 1}): CASES[f"colour {c!r}"] = one(c)
SOLID = json.dumps(full())
CASES |= {"empty file": b"", "spaces": b" \n", "broken": SOLID[:-20].encode(), "text after": (SOLID + " x").encode(), "comment": ("// mine\n" + SOLID).encode(), "comment inside": SOLID.replace('"board"', '/* x */ "board"').encode(),
          "comma at the end": (SOLID[:-1] + ",}").encode(), "byte order mark": b"\xef\xbb\xbf" + SOLID.encode(), "not UTF-8": SOLID.replace('"Mine"', '"M\xef"').encode("latin1"),
          "a key twice": SOLID.replace('"wire": ', '"wire": "rgb(9, 9, 9)", "wire": ').encode()}
def named(name): return full(meta={"version": 6, "name": name})
# Which files there are, and the name asked for.
FOUND = {
    "shown name": ({"a": named("My Colours")}, "My Colours"), "shown name in other case": ({"a": named("My Colours")}, "my cOLOURS"), "shown name, Ü": ({"a": named("Ünder")}, "üNDER"),
    "file name in other case": ({"abc": named("X")}, "ABC"), "file before shown name": ({"a": named("b"), "b": one("rgb(1, 1, 1)")}, "b"),
    "file with its ending": ({"a": named("X")}, "a.json"), "file name with a dot": ({"a.b": named("X")}, "a.b"), "file name with a space": ({"a b": named("X")}, "a b"), "in a folder": ({"sub/a": named("Deep")}, "a"), "in a folder, by its name": ({"sub/a": named("Deep")}, "Deep"),
    "in a folder, by its path": ({"sub/a": named("Deep")}, "sub/a"), "called as KiCad's": ({"a": named("KiCad Default")}, "KiCad Default"), "called as KiCad's, by its new name": ({"a": named("KiCad Default")}, "KiCad Default (a)"), "called as the classic": ({"a": named("KiCad Classic")}, "kicad classic (A)"),
    "without a name": ({"a": full(meta={"version": 6})}, "KiCad Default (a)"), "name is a number": ({"a": full(meta={"version": 6, "name": 5})}, "5"), "empty name": ({"a": named("")}, "a"), "none": ({"a": named("X")}, "other"), "no files": ({}, "other"),
    "user": ({"user": named("User")}, "user"), "user, of version 2": ({"user": full(meta={"version": 2, "name": "User"})}, "User"), "builtin by an unknown name": ({}, "_builtin_x"), "builtin with a file": ({"_builtin_default": named("X")}, "_builtin_default"),
    "dark": ({}, "_builtin_backplane_dark"), "dark by its name": ({}, "backplane dark"), "dark with a file of its name": ({"a": named("Backplane Dark")}, "Backplane Dark"), "set in the editor, no file": ({"a": full()}, None, {"pcbnew": {"appearance": {"color_theme": "user"}}}), "nothing set in the editor": ({"user": full()}, None, {"pcbnew": {}}), "blank name": ({"a": named("X")}, " "),
    "no theme asked for": ({"user": full()}, None), "empty theme asked for": ({"user": full()}, ""), "set in the editors": ({"a": full()}, None, {"eeschema": {"appearance": {"color_theme": "a"}}, "pcbnew": {"appearance": {"color_theme": "a"}}, "symbol_editor": {"appearance": {"color_theme": "a"}}, "fpedit": {"appearance": {"color_theme": "a"}}}),
    "set in the editors, by its name": ({"a": named("Shown")}, None, {"eeschema": {"appearance": {"color_theme": "Shown"}}, "pcbnew": {"appearance": {"color_theme": "Shown"}}}), "set in the editors, lost": ({}, None, {"eeschema": {"appearance": {"color_theme": "gone"}}, "pcbnew": {"appearance": {"color_theme": "gone"}}}),
    "KiCad's dark by its odd name": ({}, "KiCad Default (_builtin_backplane_dark)"), "stock": ({}, "American Embedded Dark"), "stock, light": ({}, "american embedded LIGHT"), "stock by its file": ({}, "american-embedded-dark"),
    "stock by its file, with one of ours": ({"american-embedded-dark": full()}, "american-embedded-dark"),
    "installed": ({"3rdparty/com_x/a": named("Installed")}, "installed"), "installed, by its file": ({"3rdparty/com_x/a": named("Installed")}, "a"), "installed, broken": ({"3rdparty/a": b"{"}, "KiCad Default (a)"),
    "installed, called as KiCad's": ({"3rdparty/b/a": named("KiCad Default")}, "KiCad Default (a)"), "installed, set in the editors": ({"3rdparty/com_x/a": named("Installed")}, None, {"pcbnew": {"appearance": {"color_theme": "Installed"}}}),
    "asked for, lost, with one set": ({"a": full()}, "gone", {"eeschema": {"appearance": {"color_theme": "a"}}, "pcbnew": {"appearance": {"color_theme": "a"}}}),
}

F = "(effects (font (size 1.27 1.27)))"
def ink(c, w=0.2): return f"(stroke (width {w}) (type default) (color {c})) (fill (type color) (color {c}))"
n = 0
def uid():
    global n
    n += 1
    return f'(uuid "00000000-0000-4000-8000-{n:012d}")'
BODY = f'(symbol "S" (in_bom yes) (on_board yes) (property "Reference" "U" (at 0 4 0) {F}) (property "Value" "S" (at 0 -4 0) {F}) (property "Mine" "m" (at 0 -6 0) (effects (font (size 1.27 1.27) (color 5 6 7 1)))) ' \
       f'(symbol "S_1_1" (rectangle (start -2 2) (end 2 -2) (stroke (width 0) (type default)) (fill (type background))) (circle (center 0 0) (radius 1) {ink("10 200 30 1")}) (text "in" (at 0 1 0) (effects (font (size 1 1) (color 250 1 2 0.5)))) ' \
       f'(polyline (pts (xy -2 0) (xy 2 0)) (stroke (width 0.1) (type dash) (color 70 80 90 0.4)) (fill (type outline))) (pin passive line (at -4 0 0) (length 2) (name "A" {F}) (number "1" {F}))))'
PRE = lambda s: s.replace('(symbol "S" ', '(symbol "T:S" ')
SHEET = f"""(kicad_sch (version 20260306) (generator "eeschema") (uuid "00000000-0000-4000-8000-999999999999") (paper "A4") (lib_symbols {PRE(BODY)})
(junction (at 30 30) (diameter 0) (color 0 0 0 0) {uid()}) (junction (at 40 30) (diameter 1) (color 200 10 20 1) {uid()}) (no_connect (at 90 30) {uid()})
(wire (pts (xy 20 30) (xy 60 30)) (stroke (width 0) (type default)) {uid()}) (wire (pts (xy 20 33) (xy 60 33)) (stroke (width 0.3) (type dot) (color 1 200 200 1)) {uid()})
(bus (pts (xy 20 36) (xy 60 36)) (stroke (width 0) (type default)) {uid()}) (bus (pts (xy 20 39) (xy 60 39)) (stroke (width 0) (type default) (color 90 200 1 0.7)) {uid()}) (bus_entry (at 30 36) (size 2.54 -2.54) (stroke (width 0) (type default) (color 9 20 100 1)) {uid()})
(rectangle (start 20 45) (end 30 50) {ink("20 40 60 1")} {uid()}) (rectangle (start 35 45) (end 45 50) (stroke (width 0) (type default)) (fill (type none)) {uid()}) (circle (center 55 48) (radius 2) {ink("60 40 20 0.3")} {uid()})
(polyline (pts (xy 60 45) (xy 70 50)) (stroke (width 0.4) (type dash) (color 0 100 1 1)) {uid()}) (text "own" (exclude_from_sim no) (at 20 60 0) (effects (font (size 1.27 1.27) (color 11 22 33 1))) {uid()}) (text "usual" (exclude_from_sim no) (at 35 60 0) {F} {uid()})
(text_box "box" (exclude_from_sim no) (at 20 65 0) (size 20 6) (margins 0.9 0.9 0.9 0.9) {ink("99 88 77 1")} (effects (font (size 1.27 1.27) (color 1 88 77 1))) {uid()})
(label "L" (at 50 60 0) (effects (font (size 1.27 1.27) (color 44 1 2 1))) {uid()}) (label "M" (at 60 30 0) {F} {uid()}) (global_label "G" (shape input) (at 50 65 0) (effects (font (size 1.27 1.27) (color 44 91 2 1))) {uid()}) (hierarchical_label "H" (shape input) (at 50 70 0) {F} {uid()})
(netclass_flag "" (length 2.54) (shape round) (at 70 30 0) (effects (font (size 1.27 1.27) (color 4 91 92 1))) {uid()} (property "Netclass" "N" (at 70 27 0) (effects (font (size 1.27 1.27) (color 93 91 2 1)))))
(rule_area (polyline (pts (xy 80 60) (xy 90 60) (xy 90 70) (xy 80 60)) (stroke (width 0) (type dash)) (fill (type none)) {uid()}))
(symbol (lib_id "T:S") (at 100 40 0) (unit 1) (in_bom yes) (on_board yes) (dnp no) {uid()} (property "Reference" "U1" (at 100 35 0) (effects (font (size 1.27 1.27) (color 40 1 200 1)))) (property "Value" "S" (at 100 45 0) {F}) (property "Mine" "m" (at 100 48 0) (effects (font (size 1.27 1.27) (color 5 6 7 1)))) (instances (project "" (path "/00000000-0000-4000-8000-999999999999" (reference "U1") (unit 1)))))
(symbol (lib_id "T:S") (at 100 70 0) (unit 1) (in_bom yes) (on_board yes) (dnp yes) {uid()} (property "Reference" "U2" (at 100 65 0) {F}) (property "Value" "S" (at 100 75 0) {F}) (instances (project "" (path "/00000000-0000-4000-8000-999999999999" (reference "U2") (unit 1)))))
(sheet (at 120 30) (size 20 15) (stroke (width 0) (type solid) (color 1 1 200 1)) (fill (color 200 200 1 0.5)) {uid()} (property "Sheetname" "A" (at 120 29 0) {F}) (property "Sheetfile" "sub.kicad_sch" (at 120 47 0) (effects (font (size 1.27 1.27) (color 7 77 7 1)))) (pin "P" input (at 120 35 180) {F} {uid()}) (instances (project "" (path "/00000000-0000-4000-8000-999999999999" (page "2")))))
(sheet (at 120 60) (size 20 15) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) {uid()} (property "Sheetname" "B" (at 120 59 0) {F}) (property "Sheetfile" "sub.kicad_sch" (at 120 77 0) {F}) (instances (project "" (path "/00000000-0000-4000-8000-999999999999" (page "3")))))
(sheet_instances (path "/" (page "1"))))
"""
os.makedirs(f"{W}/in/T.pretty", exist_ok=True)
FOOT = f'(footprint "F" (version 20260206) (generator "pcbnew") (layer "F.Cu") (property "Reference" "REF**" (at 0 -3 0) (layer "F.SilkS") {F}) (property "Value" "F" (at 0 3 0) (layer "F.Fab") {F}) (attr smd) ' \
       '(fp_line (start -2 -2) (end 2 -2) (stroke (width 0.12) (type solid)) (layer "F.SilkS")) (fp_line (start -2 2) (end 2 2) (stroke (width 0.1) (type solid)) (layer "F.Fab")) (fp_rect (start -3 -3) (end 3 3) (stroke (width 0.05) (type solid)) (fill no) (layer "F.CrtYd")) ' \
       '(pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu" "F.Mask" "F.Paste")))'
for name, text in {"t.kicad_sch": SHEET, "sub.kicad_sch": '(kicad_sch (version 20260306) (generator "eeschema") (uuid "00000000-0000-4000-8000-888888888888") (paper "A4") (lib_symbols) (hierarchical_label "P" (shape input) (at 50 70 0) ' + F + " " + uid() + '))',
                   "T.kicad_sym": f'(kicad_symbol_lib (version 20251024) (generator "kicad_symbol_editor") {BODY})', "T.pretty/F.kicad_mod": FOOT, "T.pretty/G.kicad_mod": FOOT.replace('"F"', '"G"')}.items():
    open(f"{W}/in/{name}", "w").write(text)
shutil.copy(f"{HERE}/pcb_shapes/parts/parts.kicad_pcb", f"{W}/in/b.kicad_pcb")
LAYERS = "F.Cu,B.Cu,F.SilkS,F.Mask,Edge.Cuts,Dwgs.User,F.Fab,F.CrtYd"
RUNS = {"sch": ["sch", "export", "svg", "-o", "{o}", f"{W}/in/t.kicad_sch"], "sym": ["sym", "export", "svg", "-o", "{o}", f"{W}/in/T.kicad_sym"],
        "pcb": ["pcb", "export", "svg", "--mode-single", "-l", LAYERS, "-o", "{o}/b.svg", f"{W}/in/b.kicad_pcb"], "fp": ["fp", "export", "svg", "-l", LAYERS, "-o", "{o}", f"{W}/in/T.pretty"]}

def run(cli, which, home, files, ask, sets, what):
    shutil.rmtree(home, True)
    out = home + "/out"
    os.makedirs(out)
    conf = home + "/conf/10.99"
    for name, t in files.items():
        p = f"{conf}/colors/{name}.json" if not name.startswith("3rdparty/") else f"{home}/3rdparty/colors/{name[9:]}.json"
        os.makedirs(os.path.dirname(p), exist_ok=True)
        open(p, "wb").write(t if isinstance(t, bytes) else json.dumps(t).encode())
    os.makedirs(conf, exist_ok=True)
    for name, t in sets.items(): json.dump(t, open(f"{conf}/{name}.json", "w"))
    args = [a.replace("{o}", out) for a in RUNS[what]]
    if ask is not None: args[3:3] = ["--theme", ask]
    p = subprocess.run([cli, *args], env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", KICAD_CONFIG_HOME=home + "/conf", KICAD10_3RD_PARTY=home + "/3rdparty"), capture_output=True, timeout=120)
    said = [t.decode("utf-8", "replace").replace(home, "") for t in (p.stdout, p.stderr)]
    svgs = {f: re.sub(r"\d{4}[-/]\d\d[-/]\d\d[T ]\d\d:\d\d:\d\d", "", open(f"{out}/{f}").read()) for f in sorted(os.listdir(out))}
    return p.returncode, said, svgs
def case(job):
    i, name, files, ask, sets, what = job
    try: a, b = (run(c, w, f"{W}/{i}{w}", files, ask, sets, what) for c, w in ((K, "K"), (O, "O")))
    except Exception as e: return name, what, f"error {e!r}"
    if not os.environ.get("KEEP"): [shutil.rmtree(f"{W}/{i}{w}", True) for w in "KO"]
    if a == b: return name, what, ""
    if a[0] != b[0]: return name, what, f"exit {a[0]} {b[0]}: {a[1]} {b[1]}"
    if a[2] != b[2]:
        ink_of = lambda s: sorted(set(re.findall(r"(?:fill|stroke):#\w+", " ".join(s[2].values()))))
        return name, what, f"pictures: {len(a[2])} {len(b[2])}, only KiCad {[c for c in ink_of(a) if c not in ink_of(b)][:6]}, only here {[c for c in ink_of(b) if c not in ink_of(a)][:6]}"
    return name, what, f"words: {a[1]} {b[1]}"
jobs = [(name, {"mine": t}, "mine", {}) for name, t in CASES.items()] + [(name, *(f if len(f) == 3 else (*f, {}))) for name, f in FOUND.items()]
jobs = [(f"{i}{w}", *j, w) for i, j in enumerate(jobs) if ONLY in j[0] for w in RUNS]
same = 0
with ThreadPoolExecutor(int(os.environ.get("JOBS", "6"))) as ex:
    for name, what, trouble in ex.map(case, jobs):
        same += not trouble
        if trouble: print(f"DIFF {name} ({what}): {trouble}")

# Every name with its shades, and texts with letters put in, left out and changed.
random.seed(5)
LAY = [f"User.{i}" for i in range(1, 46)]
def table(name):
    text = open(f"{HERE}/../../pkg/kicad_plot/src/colors.blood").read()
    return re.findall(r'"([a-z]+) [0-9A-F]+"', text.split(f"const {name}:")[1].split("\n]")[0])
NAMES, SHADES = table("COLOR_NAMES"), table("COLOR_SHADES")
TEXTS = NAMES + [f"{s}{i}" for s in SHADES for i in "01234"] + [f"{g}{i}" for g in ("gray", "Grey") for i in range(102)] + [f"{s}5" for s in SHADES[:9]] + [n.upper() for n in NAMES]
TEXTS += ["light  gray", " red", "red ", "r e d", "gray 5", "gray05", "rgb (1, 2, 3, 0.5)", "rgba (1, 2, 3, 0.5)", "rgba(1, 2, 3, 0x1)", "rgba(1, 2, 3, 0x0)", "gray005", "red 1", "debianred", "MEDIUM FOREST GREEN", "LIGHT MAGENTA", "x11gray", "#abcdef123", "#abcdef123456", "#abcdef12345", "#+12ab9", "#-1", "#-12ab9f", "# 12ab9", "#0x12ab"]
TEXTS += [f"rgba({random.randrange(256)}, 2, 3, {random.random():.3f})" for _ in range(200)] + [f"rgb({random.random() * 100:.1f}%, {random.randrange(101)}%, {random.random() * 256:.2f})" for _ in range(300)]
SEEDS = ["rgb(1, 2, 3)", "rgba(10, 20, 30, 0.5)", "rgb(10%, 50%, 99.7%)", "rgba(200,100,50,.25)", "#12ab9f", "#12ab9f80", "RGBA(5, 6, 7, 0.3)", "RGB(5, 6, 7)", "rgba(12.7, 3, 4, 0.123)", "Orange Red", "rgb(254.9, 0.99, 127.5)"]
while len(TEXTS) < 2900:
    t = random.choice(SEEDS)
    for _ in range(random.choice([1, 1, 2, 3])):
        i, how, c = random.randrange(len(t) + 1), random.random(), random.choice(" ,.()%-+0159aAbBrRgG#e;x")
        t = t[:i] + c + t[i:] if how < 0.4 else t[:i] + t[i + 1:] if how < 0.7 else t[:i] + c + t[i + 1:]
    TEXTS.append(t)
TEXTS = list(dict.fromkeys(TEXTS))
def drawn(job):
    """What colours a board shows whose layers have the texts of `part`, a line on each layer."""
    k, part, cli, which = job
    home = f"{W}/t{k}{which}"
    os.makedirs(f"{home}/10.99/colors")
    json.dump({"meta": {"version": 6}, "board": {f"user_{i + 1}": t for i, t in enumerate(part)}}, open(f"{home}/10.99/colors/m.json", "w"))
    layers = "".join(f'({39 + 2 * i} "{l}" user)' for i, l in enumerate(LAY))
    lines = "".join(f'(gr_line (start {10 + i} 10) (end {10 + i} 20) (stroke (width 0.1) (type solid)) (layer "{l}"))' for i, l in enumerate(LAY))
    open(f"{home}/b.kicad_pcb", "w").write(f'(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) {layers}) (setup) {lines})')
    p = subprocess.run([cli, "pcb", "export", "svg", "--mode-single", "--exclude-drawing-sheet", "--theme", "m", "-l", ",".join(LAY[:len(part)]), "-o", f"{home}/o.svg", f"{home}/b.kicad_pcb"],
                       env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", KICAD_CONFIG_HOME=home), capture_output=True, text=True, timeout=120)
    color, out = None, {}
    for m in re.finditer(r'stroke:(#\w+); stroke-width:[\d.]+; stroke-opacity:([\d.]+)|d="M(\d+)\.0+ 10\.0+', open(f"{home}/o.svg").read() if not p.returncode else ""):
        if m[1]: color = (m[1], m[2])
        elif int(m[3]) - 10 < len(part): out[part[int(m[3]) - 10]] = color
    return out
def ground(job):
    """The box a PDF paints first with its colour, or the colour of what else comes first."""
    color, cli, which = job
    out = f"{W}/g{which}{BACKS.index(color)}.pdf"
    p = subprocess.run([cli, "pcb", "export", "pdf", "--mode-single", "--bg-color", color, "-l", "F.Cu", "-o", out, f"{W}/in/b.kicad_pcb"], env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", KICAD_CONFIG_HOME=f"{W}/none"), capture_output=True, text=True, timeout=120)
    for m in re.finditer(rb"stream\r?\n(.*?)endstream", open(out, "rb").read() if not p.returncode else b"", re.S):
        try: t = zlib.decompress(m[1]).decode("latin1")
        except zlib.error: continue
        if " rg" not in t: continue
        ink = None
        for v, op in re.findall(r"((?:[\d.-]+ )+)(rg|re|m)\b", t):
            if op != "rg": return p.returncode, ink, v if op == "re" else ""
            ink = [round(float(x), 5) for x in v.split()]
    return p.returncode, p.stderr
BACKS = ["red", "nothing", "#102030", "rgba(1,2,3,0.5)", "transparent", "#00000000", "#1020", "rgb(10%, 20%, 30%)", "Light Gray", "#1234567890", "white"]
total = len(jobs)
if not ONLY or ONLY == "texts":
    parts = [TEXTS[i:i + 45] for i in range(0, len(TEXTS), 45)]
    with ThreadPoolExecutor(int(os.environ.get("JOBS", "6"))) as ex:
        theirs, ours = ([x for d in ex.map(drawn, [(k, part, cli, w) for k, part in enumerate(parts)]) for x in d.items()] for cli, w in ((K, "K"), (O, "O")))
        theirs, ours = dict(theirs), dict(ours)
        backs = [list(ex.map(ground, [(c, cli, w) for c in BACKS])) for cli, w in ((K, "K"), (O, "O"))]
    for t in TEXTS:
        ok = t in theirs and theirs[t] == ours.get(t)
        same, total = same + ok, total + 1
        if not ok: print(f"DIFF colour text {t!r}: KiCad {theirs.get(t)}, here {ours.get(t)}")
    for c, a, b in zip(BACKS, *backs):
        same, total = same + (a == b), total + 1
        if a != b: print(f"DIFF ground {c!r}: KiCad {a}, here {b}")
print(f"{same} of {total} the same")
sys.exit(same != total)
