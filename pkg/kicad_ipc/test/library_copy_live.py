"""library_copy_live.py PACKAGE KICAD_FOLDER: copies parts from a library and from a board over the API, with and without overwrite and rename,
and deletes some. Every library must open in KiCad and hold what it should; one that is refused keeps every byte. Parts of a board must be as
KiCad's own server saves them. Works in a throwaway project."""
import sys; [o.reconfigure(encoding="utf-8", errors="backslashreplace") for o in (sys.stdout, sys.stderr)]
import json, os, re, shutil, subprocess, sys, tempfile, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import kipc
from kipc import Client, encode, decode
x = ".exe" if os.name == "nt" else ""
pkg, kic = map(os.path.abspath, sys.argv[1:3]); kipc.DESC = pkg + "/share/backplane/api.desc"
E = '(effects (font (size 1.27 1.27)))'; H = '(effects (font (size 1.27 1.27)) (hide yes))'
def sym(n, units=1, pins=2, ext=""):
    props = f'(property "Reference" "R" (at 2 0 90) {E}) (property "Value" "{n}" (at 0 0 90) {E}) (property "Footprint" "" (at 0 0 0) {H}) (property "Datasheet" "" (at 0 0 0) {H})'
    if ext: return f' (symbol "{n}" (extends "{ext}") {props})\n'
    body = "".join(f'(symbol "{n}_{u}_1" ' + " ".join(f'(pin passive line (at 0 {2.54*p} 270) (length 1.27) (name "~" {E}) (number "{u*10+p}" {E}))' for p in range(pins)) + ")" for u in range(1, units + 1))
    return f' (symbol "{n}" (in_bom yes) (on_board yes) {props} (symbol "{n}_0_1" (rectangle (start -1 -2.5) (end 1 2.5) (stroke (width 0.25) (type default)) (fill (type none)))) {body})\n'
symlib = lambda *s: '(kicad_symbol_lib (version 20241209) (generator "kicad_symbol_editor") (generator_version "9.0")\n' + "".join(s) + ")\n"
HIDDEN = " ".join(f'(property "{n}" "" (at 0 0 0) (layer "@.Fab") (hide yes) (effects (font (size 1.27 1.27) (thickness 0.15))~))' for n in ("Datasheet", "Description"))
def fp(n, pads=2, extra="", at="", layer="F", pa="", net=False):
    o = layer
    P = " ".join(f'(pad "{i+1}" smd rect (at {i*2-1} 0.5{pa}) (size 1 2) (layers "{o}.Cu" "{o}.Mask" "{o}.Paste"){" (net 1 %sN%s)" % (chr(34), chr(34)) if net else ""})' for i in range(pads))
    return f'''(footprint "{n}" (version 20241229) (generator "pcbnew") (layer "{o}.Cu") {extra} {at} (attr smd)
 (property "Reference" "{'U1' if at else 'REF**'}" (at 0 -2{pa}) (layer "{o}.SilkS") (effects (font (size 1 1) (thickness 0.15)){' (justify mirror)' if o == 'B' else ''}))
 (property "Value" "{n.split(':')[-1]}" (at 0 2{pa}) (layer "{o}.Fab") (effects (font (size 1 1) (thickness 0.15)){' (justify mirror)' if o == 'B' else ''}))
 {HIDDEN.replace("@", o).replace("~", ' (justify mirror)' if o == 'B' else '')}
 (fp_line (start -2 -1) (end 2 1) (stroke (width 0.12) (type solid)) (layer "{o}.SilkS"))
 {P} (model "x.step" (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0))))
'''
WILD = r'''
 (fp_arc (start -1 0) (mid 0 -1.5) (end 2 0) (stroke (width 0.1) (type solid)) (layer "F.SilkS")) (fp_circle (center 1 2) (end 2 2) (stroke (width 0.1) (type dash)) (fill no) (layer "F.Fab"))
 (fp_rect (start -3 -2) (end 3 2.5) (stroke (width 0.05) (type solid)) (fill no) (layer "F.CrtYd")) (fp_poly (pts (xy 0 0) (xy 1 0.5) (xy 0.2 2)) (stroke (width 0.1) (type solid)) (fill yes) (layer "F.Cu"))
 (fp_text user "left" (at 1 3 @A) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15)) (justify left top @M))) (fp_text user "free" (at -1 3 @B) (unlocked yes) (layer "F.Fab") (effects (font (size 0.8 1) (thickness 0.1)) (justify right @M)))
 (property "Footprint" "S:P" (at 0 1 @A) (layer "F.Fab") (hide yes) (effects (font (size 1.27 1.27) (thickness 0.15)) (justify @M))) (property "Note" "own" (at 1 1 @B) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15)) (justify left @M)))
 (fp_text user "drawing" (at 2 -3 @A) (layer "Dwgs.User") (effects (font (size 1 1) (thickness 0.15))))
 (fp_text_box "box" (start -2 4) (end 2 6) (margins 0.5 0.5 0.5 0.5) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15)) (justify left top @M)) (border yes) (stroke (width 0.1) (type solid)))
 (pad "3" smd roundrect (at 3 1 @A) (size 1 2) (layers "F.Cu" "F.Mask") (roundrect_rratio 0.2) (chamfer_ratio 0.2) (chamfer top_left bottom_right) (net 1 "N"))
 (pad "4" thru_hole oval (at -3 1 @B) (size 2 1.5) (drill oval 1 0.6 (offset 0.3 0.1)) (layers "*.Cu" "*.Mask") (net 1 "N")) (pad "5" smd trapezoid (at 4 -2 @A) (size 1 1) (rect_delta 0 0.4) (layers "F.Cu" "F.Paste"))
 (pad "6" smd custom (at -4 -2 @A) (size 0.5 0.5) (layers "F.Cu" "F.Mask") (options (clearance outline) (anchor rect)) (primitives (gr_poly (pts (xy 0 0) (xy 1 0) (xy 1 2)) (width 0.1) (fill yes)) (gr_arc (start 0 0) (mid 1 -1) (end 2 0) (width 0.2))))
'''
def wild(n, key, x, y, deg, side):
    """A footprint with one of each kind of drawing and pad, put on the board turned and on either side."""
    t = fp(n, extra=f'(uuid "{ids[key]}")', at=f"(at {x} {y} {deg})", pa=f" {deg}", layer=side, net=True); body = WILD.replace("@A", str((deg + 90) % 360)).replace("@B", str((deg + 210) % 360)).replace("@M", "mirror" if side == "B" else "").replace("(justify mirror)", "(justify mirror)")
    body += f' (zone (net 0) (net_name "") (layer "F.Cu") (uuid "{ids[key][:-3]}9{ids[key][-2:]}") (hatch edge 0.5) (connect_pads (clearance 0)) (min_thickness 0.25) (keepout (tracks not_allowed) (vias not_allowed) (pads allowed) (copperpour not_allowed) (footprints allowed)) (fill (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy {x} {y}) (xy {x+2} {y}) (xy {x+2} {y+1}))))\n'
    if side == "B": body = body.replace('"F.', '"B.')
    return t.rstrip()[:-1] + body + ")\n"
def same(a, b):
    """Equal but for a hundredth of a micrometre."""
    if isinstance(a, list) != isinstance(b, list): return False
    if isinstance(a, list): return len(a) == len(b) and all(map(same, a, b))
    try: return abs(float(a) - float(b)) < 1.1e-5
    except ValueError: return a == b
def missing(mine, theirs):
    """Children without one alike on the other side."""
    rest, lone = list(theirs), []
    for m in mine:
        at = next((i for i, t in enumerate(rest) if same(m, t)), None)
        if at is None: lone.append(m)
        else: del rest[at]
    return lone, rest
def plain(n): return [plain(c) for c in n if not (isinstance(c, list) and c and c[0] in ("uuid", "tstamp", "render_cache", "version", "generator", "generator_version") or isinstance(c, list) and c[:2] == ["property", "Field0"])] if isinstance(n, list) else n
SYMSRC = symlib(sym("R"), sym("Q", 2, 3), sym("RX", ext="R")); OLD = symlib(sym("R", pins=4), sym("KEEP"))
ids = {k: f"00000000-0000-4000-8000-0000000000{i:02d}" for i, k in enumerate(("front", "turned", "back", "wild0", "wild90", "wild30", "wildback", "wildback90", "wildback30", "dimback"), 10)}
# name: (kind, what the target holds, message)
I = lambda t, names, ow=0, ren=None: f'type: {t} source_library: "S" library: "@" ' + " ".join(f'names: "{n}"' for n in names) + (" overwrite: true" if ow else "") + "".join(f' rename {{ key: "{a}" value: "{b}" }}' for a, b in (ren or {}).items())
B = lambda k, name, ow=0: f'board {{ type: DOCTYPE_PCB board_filename: "t.kicad_pcb" }} footprint_id {{ value: "{ids[k]}" }} library: "@" name: "{name}"' + (" overwrite: true" if ow else "")
D = lambda t, names: f'type: {t} library: "@" ' + " ".join(f'names: "{n}"' for n in names)
CASES = {
 "sym_new": (1, OLD, I("LT_SYMBOL", ["Q"])), "sym_exists": (1, OLD, I("LT_SYMBOL", ["R"])), "sym_overwrite": (1, OLD, I("LT_SYMBOL", ["R"], 1)),
 "sym_rename": (1, OLD, I("LT_SYMBOL", ["R"], 0, {"R": "R2"})), "sym_rename_units": (1, OLD, I("LT_SYMBOL", ["Q"], 0, {"Q": "Q9"})),
 "sym_rename_overwrite": (1, OLD, I("LT_SYMBOL", ["Q"], 1, {"Q": "R"})),
 "sym_derived": (1, OLD, I("LT_SYMBOL", ["RX"])), "sym_derived_empty": (1, symlib(), I("LT_SYMBOL", ["RX"])), "sym_derived_rename": (1, symlib(), I("LT_SYMBOL", ["RX"], 0, {"RX": "RY"})),
 "sym_broken": (1, OLD[:len(OLD) // 2], I("LT_SYMBOL", ["Q"])),
 "fp_new": (2, {}, I("LT_FOOTPRINT", ["P"])), "fp_exists": (2, {"P": fp("P", 5)}, I("LT_FOOTPRINT", ["P"])), "fp_overwrite": (2, {"P": fp("P", 5), "K": fp("K")}, I("LT_FOOTPRINT", ["P"], 1)),
 "fp_rename": (2, {"K": fp("K")}, I("LT_FOOTPRINT", ["P"], 0, {"P": "P2"})), "fp_rename_overwrite": (2, {"K": fp("K", 5)}, I("LT_FOOTPRINT", ["P"], 1, {"P": "K"})),
 "brd_front": (3, {"K": fp("K")}, B("front", "N")), "brd_exists": (3, {"N": fp("N", 5)}, B("front", "N")), "brd_overwrite": (3, {"N": fp("N", 5)}, B("front", "N", 1)),
 "brd_turned": (3, {"K": fp("K")}, B("turned", "N")), "brd_back": (3, {"K": fp("K")}, B("back", "N")),
 **{"brd_" + k: (3, {"K": fp("K")}, B(k, "N")) for k in ("wild0", "wild90", "wild30", "wildback", "wildback90", "wildback30", "dimback")},
 "sym_all": (1, symlib(), I("LT_SYMBOL", [])), "sym_missing": (1, OLD, I("LT_SYMBOL", ["Nope"])),
 "del_parent": (1, symlib(sym("R"), sym("KEEP"), sym("RX", ext="R")), D("LT_SYMBOL", ["R"])), "del_one": (1, OLD, D("LT_SYMBOL", ["R"])), "del_broken": (1, OLD[:len(OLD) // 2], D("LT_SYMBOL", ["R"])),
 "del_fp": (2, {"P": fp("P"), "K": fp("K")}, D("LT_FOOTPRINT", ["P"])),
}
# What the library must hold afterwards, {symbol: pins} or {footprint: pads}; None: unchanged. Board copies must equal KiCad's own instead.
WANT = {"sym_new": {"R": 4, "KEEP": 2, "Q": 6}, "sym_exists": None, "sym_overwrite": {"R": 2, "KEEP": 2}, "sym_rename": {"R": 4, "KEEP": 2, "R2": 2},
 "sym_rename_units": {"R": 4, "KEEP": 2, "Q9": 6}, "sym_rename_overwrite": {"R": 6, "KEEP": 2}, "sym_derived": {"R": 4, "KEEP": 2, "RX": 2}, "sym_derived_empty": {"RX": 2},
 "sym_derived_rename": {"RY": 2}, "sym_broken": None, "fp_new": {"P": 2}, "fp_exists": None, "fp_overwrite": {"P": 2, "K": 2}, "fp_rename": {"K": 2, "P2": 2}, "fp_rename_overwrite": {"K": 2}, "brd_exists": None,
 "sym_all": {"R": 2, "Q": 6, "RX": 2}, "sym_missing": None, "del_parent": {"KEEP": 2}, "del_one": {"KEEP": 2}, "del_broken": None, "del_fp": {"K": 2}, "brd_dimback": None}
REFUSED = {"sym_broken", "del_broken", "brd_dimback"}; SAYS = {"sym_missing": ["LIS_NOT_FOUND"], "sym_all": ["LIS_SAVED"] * 3, "sym_exists": ["LIS_EXISTS"], "fp_exists": ["LIS_EXISTS"], "brd_exists": ["already_exists: true"]}
def raw(p): return {f: open(f"{p}/{f}", "rb").read() for f in sorted(os.listdir(p))} if os.path.isdir(p) else open(p, "rb").read()
def tree(t, i=0):
    out = []
    for m in re.finditer(r'"(?:[^"\\]|\\.)*"|[()]|[^\s()"]+', t): yield m.group()
def parse(t):
    st = [[]]
    for w in tree(t):
        if w == "(": st.append([])
        elif w == ")": l = st.pop(); st[-1].append(l)
        else: st[-1].append(w.strip('"'))
    return st[0][0]
def num(v):
    try: return round(float(v), 4) + 0.0
    except ValueError: return v
def kids(n, h): return [c for c in n if isinstance(c, list) and c and c[0] == h]
WHOLE = {}
def describe(kind, where, env):
    """What KiCad itself reads there, or its error."""
    r = []
    if kind == 1:
        q = where + ".read.kicad_sym"; c = subprocess.run([kic + "/bin/kicad-cli" + x, "sym", "upgrade", "--force", "-o", q, where], capture_output=True, text=True, env=env)
        if c.returncode or not os.path.exists(q): return "KICAD CANNOT OPEN: " + (c.stdout + c.stderr).strip()[-90:]
        for s in kids(parse(open(q, encoding="utf-8").read()), "symbol"):
            r.append([s[1], [e[1] for e in kids(s, "extends")], [(u[1], len(kids(u, "pin")), len(kids(u, "rectangle"))) for u in kids(s, "symbol")]])
    else:
        q = where + ".read.pretty"; c = subprocess.run([kic + "/bin/kicad-cli" + x, "fp", "upgrade", "--force", "-o", q, where], capture_output=True, text=True, env=env)
        if (c.returncode or not os.path.isdir(q)) and os.listdir(where): return "KICAD CANNOT OPEN: " + (c.stdout + c.stderr).strip()[-90:]
        if not os.path.isdir(q): return r
        for f in sorted(os.listdir(q)):
            n = parse(open(f"{q}/{f}", encoding="utf-8").read()); n = (kids(n, "footprint") or [n])[0]; g = lambda e, h: [[num(v) for v in k[1:]] for k in kids(e, h)]
            if f == "N.kicad_mod": WHOLE[where] = plain(n)[2:]
            r.append([f, kids(n, "layer")[0][1], [(p[1], g(p, "at"), g(p, "size"), g(p, "layers"), g(p, "net")) for p in kids(n, "pad")], [(p[1], p[2], g(p, "at"), g(p, "layer")) for p in kids(n, "property") if p[1] in ("Reference", "Value")], [(g(l, "start"), g(l, "end"), g(l, "layer")) for l in kids(n, "fp_line")], [m[1] for m in kids(n, "model")], g(n, "at")])
    return r
def run(server, d):
    res = {}
    def w(n, t): os.makedirs(os.path.dirname(d + "/" + n), exist_ok=True); open(d + "/" + n, "w", newline="\n", encoding="utf-8").write(t)
    w("S.kicad_sym", SYMSRC); w("S.pretty/P.kicad_mod", fp("P")); w("t.kicad_pro", "{}"); st, ft = ["S"], ["S"]
    for n, (k, old, _) in CASES.items():
        if k == 1: w(n + ".kicad_sym", old); st.append(n)
        else:
            os.makedirs(f"{d}/{n}.pretty"); ft.append(n)
            for f, t in old.items(): w(f"{n}.pretty/{f}.kicad_mod", t)
    row = lambda n, e: f'(lib (name "{n}") (type "KiCad") (uri "${{KIPRJMOD}}/{n}.{e}") (options "") (descr ""))'
    w("sym-lib-table", "(sym_lib_table (version 7) " + "\n".join(row(n, "kicad_sym") for n in st) + ")\n"); w("fp-lib-table", "(fp_lib_table (version 7) " + "\n".join(row(n, "pretty") for n in ft) + ")\n")
    w("t.kicad_sch", '(kicad_sch (version 20250114) (generator "eeschema") (uuid "00000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols))\n')
    u = lambda k: f'(uuid "{ids[k]}")'
    w("t.kicad_pcb", '(kicad_pcb (version 20241229) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (7 "B.SilkS" user) (1 "F.Mask" user) (3 "B.Mask" user) (13 "F.Paste" user) (15 "B.Paste" user) (35 "F.Fab" user) (33 "B.Fab" user)) (net 0 "") (net 1 "N")\n'
      + fp("S:P", extra=u("front"), at="(at 50 50)", net=True) + fp("S:P", extra=u("turned"), at="(at 70 50 90)", pa=" 90", net=True) + fp("S:P", extra=u("back"), at="(at 90 50 90)", pa=" 90", layer="B", net=True)
      + "".join(wild("S:P", *a) for a in (("wild0", 50, 80, 0, "F"), ("wild90", 70, 80, 90, "F"), ("wild30", 90, 80, 30, "F"), ("wildback", 110, 80, 0, "B"), ("wildback90", 130, 80, 90, "B"), ("wildback30", 150, 80, 30, "B")))
      + fp("S:P", extra=u("dimback"), at="(at 110 50)", layer="B").rstrip()[:-1] + ' (dimension (type aligned) (layer "B.Fab") (uuid "00000000-0000-4000-8000-000000000999") (pts (xy 0 0) (xy 3 0)) (height 1) (format (prefix "") (suffix "") (units 3) (units_format 1) (precision 4)) (style (thickness 0.1) (arrow_length 1.27) (text_position_mode 0) (extension_height 0.5) (extension_offset 0.5)) (gr_text "3 mm" (at 1.5 -1 0) (layer "B.Fab") (effects (font (size 1 1) (thickness 0.15)) (justify mirror)))))\n' + ")\n")
    env = dict(os.environ, KICAD_RUNTIME=pkg, XDG_CACHE_HOME=d + "/c", KICAD_CONFIG_HOME=d + "/cfg"); env.pop("KICAD_SHARE", None)
    for docs, docu, ext in (((1,), 1, "kicad_sch"), ((2, 3), 3, "kicad_pcb")):
        sock = d + "/s" + str(docu)
        cmd = [pkg + "/bin/kicad-blood-ipc" + x, "--socket", sock] if server == "ours" else [kic + "/bin/kicad-cli" + x, "api-server", "--socket", sock]
        p = subprocess.Popen(cmd + ["--parent-pid", str(os.getpid())], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            end = time.monotonic() + 60
            while True:
                try:
                    c = Client(sock); a = c.send("kiapi.common.commands.OpenDocument", encode("kiapi.common.commands.OpenDocument", f'type: {"DOCTYPE_SCHEMATIC" if docu == 1 else "DOCTYPE_PCB"} path: "{d}/t.{ext}"'))
                    if a[0] == "AS_OK": break
                except (OSError, EOFError) as e: a = e
                if time.monotonic() > end: raise SystemExit(f"{server}: cannot open t.{ext}: {a}")
                time.sleep(.1)
            for n, (k, old, m) in CASES.items():
                if k not in docs or server == "kicad" and k != 3: continue
                ty = "kiapi.backplane." + ("SaveFootprintToLibrary" if k == 3 else "DeleteLibraryItems" if n.startswith("del_") else "ImportLibraryItems")
                where = f"{d}/{n}." + ("kicad_sym" if k == 1 else "pretty"); was = raw(where)
                s, msg, _, data = c.send(ty, encode(ty, m.replace("@", n)))
                out = decode("kiapi.backplane." + ("SaveFootprintToLibraryResponse" if k == 3 else "LibraryItemsResult"), data) if s == "AS_OK" else msg
                why = "" if s == "AS_OK" and "LIS_FAILED" not in out else msg or "".join(re.findall(r'message: "(.+)"', out))
                res[n] = {"answer": s, "says": re.findall(r"LIS_\w+|saved: \w+|already_exists: \w+", out) or out[:160], "why": why, "same": raw(where) == was, "now": describe(k, where, env), "whole": WHOLE.get(where)}
        finally: p.kill(); p.wait()
    return res
with tempfile.TemporaryDirectory(prefix="lc") as t:
    t = t.replace(os.sep, "/")
    got = {s: (os.mkdir(f"{t}/{s}"), run(s, f"{t}/{s}"))[1] for s in ("ours", "kicad")}
bad = []
for n, (k, old, _) in CASES.items():
    a = got["ours"][n]; b = got["kicad"].get(n); now = a["now"]; faults = []
    if n in REFUSED:
        if not a["why"] or "LIS_SAVED" in a["says"] or "saved: true" in a["says"]: faults.append("not refused with a reason")
    else:
        want = SAYS.get(n, ["saved: true"] if k == 3 else ["LIS_DELETED" if n.startswith("del_") else "LIS_SAVED"])
        if a["answer"] != "AS_OK" or a["says"] != want: faults.append(f"says {a['says']}, not {want}")
    if WANT.get(n, 0) is None and not a["same"]: faults.append("the library changed")
    if isinstance(now, str): faults += [] if n in ("sym_broken", "del_broken") else [now]
    elif k == 3:
        if b["says"] != ["saved: true"] and n not in ("brd_exists", "brd_dimback"): faults.append(f"KiCad itself did not save it: {b['says']} {b['why']}")
        elif n in ("brd_exists", "brd_dimback"): pass
        elif not a["whole"] or not b["whole"]: faults.append("no footprint N")
        else:
            mine, theirs = missing(a["whole"], b["whole"])
            faults += ["ours:  " + json.dumps(m)[:400] for m in mine] + ["KiCad: " + json.dumps(m)[:400] for m in theirs]
    elif WANT[n] is not None:
        has = {e[0]: sum(u[1] for u in e[2]) for e in now} if k == 1 else {e[0][:-10]: len(e[2]) for e in now}; loose = [e[0] for e in now if k == 1 and e[1]]
        if has != WANT[n]: faults.append(f"holds {has}, not {WANT[n]}")
        if loose: faults.append(f"still derived: {loose}")
    bad += [n] if faults else []
    print("FAIL" if faults else "ok  ", n, a["says"], a["why"][:200], *("\n     " + f for f in faults))
print("LIBCOPY", "FAILED: " + ", ".join(bad) if bad else "OK"); sys.exit(bool(bad))
