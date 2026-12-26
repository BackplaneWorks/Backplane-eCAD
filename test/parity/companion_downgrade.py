#!/usr/bin/env python3
"""Files of Backplane's beside a drawing (`x.kicad_sch.backplane.json`) in `sch`, `pcb` and `project downgrade`.

python3 -I companion_downgrade.py OURS KICAD [--only WORD] [--keep DIR]

Makes one sheet and one board with an item of every kind, and companion files that name them: properties, line
endings, simulation flags, values of the wrong type, and texts that are no JSON. Both programs must say the same,
return the same code and write the same files.
"""
import argparse, json, os, re, subprocess, tempfile
from concurrent.futures import ThreadPoolExecutor

U = lambda n: "00000000-0000-4000-8000-%012d" % n
ST = "(stroke (width 0.2) (type solid))"
EF = "(effects (font (size 1.27 1.27)))"
PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
SHEET = {
    2: f'(polyline (pts (xy 20 20) (xy 50 20)) {ST} (uuid "%s"))',
    3: f'(arc (start 20 40) (mid 30 35) (end 40 40) {ST} (fill (type none)) (uuid "%s"))',
    4: f'(bezier (pts (xy 60 20) (xy 70 30) (xy 80 10) (xy 90 20)) {ST} (fill (type none)) (uuid "%s"))',
    5: f'(rectangle (start 20 60) (end 40 70) {ST} (fill (type none)) (uuid "%s"))',
    6: '(wire (pts (xy 20.32 81.28) (xy 50.8 81.28)) (stroke (width 0) (type default)) (uuid "%s"))',
    7: f'(text "hello" (exclude_from_sim no) (at 60 60 0) {EF} (uuid "%s"))',
    8: f'(global_label "GL" (shape input) (at 50.8 81.28 0) {EF} (uuid "%s") (property "Intersheetrefs" "x" (at 50.8 81.28 0) (hide yes) {EF}))',
    9: f'(label "L" (at 30.48 81.28 0) {EF} (uuid "%s"))',
    10: f'(hierarchical_label "H" (shape input) (at 33.02 81.28 0) {EF} (uuid "%s"))',
    11: '(junction (at 25.4 81.28) (diameter 0) (color 0 0 0 0) (uuid "%s"))',
    12: '(no_connect (at 101.6 101.6) (uuid "%s"))',
    13: '(bus_entry (at 101.6 50.8) (size 2.54 2.54) (stroke (width 0) (type default)) (uuid "%s"))',
    14: f'(text_box "tb" (exclude_from_sim no) (at 120 20 0) (size 20 10) (margins 1 1 1 1) {ST} (fill (type none)) {EF} (uuid "%s"))',
    15: '(bus (pts (xy 101.6 50.8) (xy 101.6 76.2)) (stroke (width 0) (type default)) (uuid "%s"))',
    16: f'(circle (center 130 60) (radius 5) {ST} (fill (type none)) (uuid "%s"))',
    17: f'(netclass_flag "" (length 2.54) (shape round) (at 38.1 81.28 0) {EF} (uuid "%s") (property "Netclass" "Default" (at 38.1 78 0) {EF}))',
    18: f'(ellipse (center 150 60) (major_radius 9) (minor_radius 4) (rotation_angle 0) {ST} (fill (type none)) (uuid "%s"))',
    19: f'(ellipse_arc (center 170 60) (major_radius 9) (minor_radius 4) (rotation_angle 0) (start_angle 0) (end_angle 90) {ST} (fill (type none)) (uuid "%s"))',
    20: f'(symbol (lib_id "D:R") (at 60.96 101.6 0) (unit 1) (body_style 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (in_pos_files yes) (dnp no) (uuid "%s") (property "Reference" "R1" (at 63 100 0) {EF}) (property "Value" "1k" (at 63 103 0) {EF}) (property "Footprint" "" (at 60 100 0) (hide yes) {EF}) (property "Datasheet" "" (at 60 100 0) (hide yes) {EF}) (property "Mine" "v" (at 60 100 0) {EF}) (pin "1" (uuid "{U(21)}")) (pin "2" (uuid "{U(22)}")) (instances (project "x" (path "/{U(1)}" (reference "R1") (unit 1)))))',
    23: f'(sheet (at 180 20) (size 20 20) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0.1) (type solid)) (fill (color 0 0 0 0)) (uuid "%s") (property "Sheetname" "s" (at 180 19 0) {EF}) (property "Sheetfile" "sub.kicad_sch" (at 180 41 0) {EF}) (pin "P" input (at 180 25.4 180) (uuid "{U(24)}") {EF}) (instances (project "x" (path "/{U(1)}" (page "2")))))',
    25: f'(table (column_count 1) (border (external yes) (header yes) {ST}) (separators (rows yes) (cols yes) {ST}) (column_widths 20) (row_heights 10) (uuid "%s") (cells (table_cell "c" (exclude_from_sim no) (at 20 120 0) (size 20 10) (margins 1 1 1 1) (span 1 1) (fill (type none)) {EF} (uuid "{U(26)}"))))',
    27: '(rule_area (polyline (pts (xy 120 100) (xy 140 100) (xy 140 120) (xy 120 120) (xy 120 100)) (stroke (width 0) (type dash)) (fill (type none)) (uuid "%s")))',
    28: f'(group "g" (uuid "%s") (members "{U(3)}" "{U(5)}"))',
    29: f'(image (at 200 200) (uuid "%s") (data "{PNG}"))',
}
LIB = f'(lib_symbols (symbol "D:R" (pin_names (offset 0)) (exclude_from_sim no) (in_bom yes) (on_board yes) (in_pos_files yes) (property "Reference" "R" (at 2 0 0) {EF}) (property "Value" "R" (at 0 0 0) {EF}) (property "Footprint" "" (at 0 0 0) (hide yes) {EF}) (property "Datasheet" "" (at 0 0 0) (hide yes) {EF}) (symbol "R_0_1" (rectangle (start -1 -2.5) (end 1 2.5) (stroke (width 0.254) (type default)) (fill (type none)))) (symbol "R_1_1" (pin passive line (at 0 3.81 270) (length 1.27) (name "~" {EF}) (number "1" {EF})) (pin passive line (at 0 -3.81 90) (length 1.27) (name "~" {EF}) (number "2" {EF})))))'
FS = '(layer "F.SilkS")'
BOARD = {
    2: f'(gr_line (start 20 20) (end 50 20) {ST} {FS} (uuid "%s"))',
    3: f'(gr_rect (start 0 0) (end 100 60) {ST} (fill no) {FS} (uuid "%s"))',
    4: '(segment (start 20 30) (end 40 30) (width 0.2) (layer "F.Cu") (net "N") (uuid "%s"))',
    5: '(arc (start 20 40) (mid 30 35) (end 40 40) (width 0.2) (layer "F.Cu") (net "N") (uuid "%s"))',
    6: '(via (at 40 30) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "N") (uuid "%s"))',
    7: f'(gr_text "T" (at 50 50 0) {FS} (uuid "%s") {EF})',
    8: f'(gr_circle (center 60 30) (end 65 30) {ST} (fill no) {FS} (uuid "%s"))',
    9: f'(gr_arc (start 60 40) (mid 65 35) (end 70 40) {ST} {FS} (uuid "%s"))',
    10: f'(gr_poly (pts (xy 70 10) (xy 80 10) (xy 80 20)) {ST} (fill no) {FS} (uuid "%s"))',
    11: f'(gr_curve (pts (xy 70 30) (xy 75 25) (xy 80 35) (xy 85 30)) {ST} {FS} (uuid "%s"))',
    12: '(zone (net "N") (layer "F.Cu") (uuid "%s") (hatch edge 0.5) (connect_pads (clearance 0.5)) (min_thickness 0.25) (fill (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy 10 70) (xy 30 70) (xy 30 90) (xy 10 90))))',
    13: f'(gr_text_box "tb" (start 40 70) (end 60 80) (margins 1 1 1 1) {FS} (uuid "%s") {EF} (border yes) {ST})',
    14: '(target plus (at 5 5) (size 5) (width 0.1) (layer "Edge.Cuts") (uuid "%s"))',
    15: f'(dimension (type orthogonal) (layer "Dwgs.User") (uuid "%s") (pts (xy 10 10) (xy 40 10)) (height 5) (orientation 0) (format (prefix "") (suffix "") (units 3) (units_format 0) (precision 4)) (style (thickness 0.1) (arrow_length 1.27) (text_position_mode 0) (arrow_direction outward) (extension_height 0.58) (extension_offset 0.5) (keep_text_aligned yes)) (gr_text "30" (at 25 14 0) (layer "Dwgs.User") (uuid "{U(16)}") {EF}))',
    17: f'(footprint "L:F" (layer "F.Cu") (uuid "%s") (at 80 80) (property "Reference" "U1" (at 0 -2 0) {FS} (uuid "{U(18)}") {EF}) (property "Value" "v" (at 0 2 0) (layer "F.Fab") (uuid "{U(19)}") {EF}) (attr smd) (fp_line (start -1 -1) (end 1 -1) {ST} {FS} (uuid "{U(20)}")) (fp_text user "x" (at 0 0 0) {FS} (uuid "{U(21)}") {EF}) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu" "F.Mask" "F.Paste") (net "N") (uuid "{U(22)}")) (embedded_fonts no))',
    23: f'(group "g" (uuid "%s") (members "{U(3)}" "{U(8)}"))',
    24: f'(gr_ellipse (center 120 30) (major_radius 9) (minor_radius 4) (rotation_angle 0) {ST} (fill no) {FS} (uuid "%s"))',
    25: f'(point (at 90 20) (size 1) {FS} (uuid "%s"))',
    26: f'(table (column_count 1) (locked no) (layer "F.SilkS") (uuid "%s") (border (external yes) (header yes) {ST}) (separators (rows yes) (cols yes) {ST}) (column_widths 20) (row_heights 10) (cells (table_cell "c" (start 100 50) (end 120 60) (margins 1 1 1 1) (span 1 1) {FS} (uuid "{U(27)}") {EF})))',
    29: f'(image (at 60 90) {FS} (uuid "%s") (data "{PNG}"))',
}
def sheet(n, body, lib="(lib_symbols)"):
    return f'(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.99") (uuid "{U(n)}") (paper "A3") {lib}\n{body}\n(sheet_instances (path "/" (page "1"))) (embedded_fonts no))'
SCH = sheet(1, "\n".join(v.replace("%s", U(k)) for k, v in SHEET.items()), LIB)
SUB = sheet(900, f'(hierarchical_label "P" (shape input) (at 33.02 81.28 0) {EF} (uuid "{U(901)}"))')
PCB = '(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (13 "F.Paste" user) (5 "F.SilkS" user) (17 "Dwgs.User" user) (25 "Edge.Cuts" user) (35 "F.Fab" user)) (setup (pad_to_mask_clearance 0)) (property "have" "old")\n' + "\n".join(v.replace("%s", U(k)) for k, v in BOARD.items()) + ")"

end = lambda style, long=7000, wide=4000, pen=1000, look=0, color=(0, 0, 0, 0): {"style": style, "length": long, "width": wide, "stroke_width": pen, "stroke_style": look, "stroke_color": list(color)}
ends = lambda a, b=None: {"start_ending": a, "end_ending": b or end(0)}
own = lambda **k: {"custom_properties": k}
HEAD = '{"format":"backplane-kicad-metadata",'
old = lambda items: json.dumps({"format": "backplane-kicad-metadata", "version": 1, "items": items})

def cases():
    c = {"none": old({}), "nokey": old({U(99): own(a="b")}), "root": old({"root": own(a="b", have="new", Type="x")}),
         "structure": old({"root": {"board_structure": {"x": 1}}}), "structure2": HEAD + '"version":2,"extensions":{"root":{"board_structure":{"x":1}}}}',
         "structure0": HEAD + '"version":2,"extensions":{"root":{"board_structure":null}}}', "extension": HEAD + '"version":2,"extensions":{"a":{"b":1}}}'}
    for n in list(range(1, 30)) + [901]:
        c[f"own{n}"] = old({U(n): own(zz="v", ZZ="w", Locked="1", Width="2", Text="3", Reference="4")})
        c[f"end{n}"] = old({U(n): ends(end(1, 700000, 400000, 100000), end(2, 700000, 400000, 100000))} if n % 2 else {U(n): ends(end(0), end(4))})
    c["allends"] = old({U(n): ends(end(3), end(1)) for n in (2, 3, 4)})
    for n, f in ((20, "Reference"), (20, "Value"), (20, "Description"), (20, "Mine"), (20, "mine"), (23, "Sheetname"), (23, "Sheet name"), (23, "Sheetfile"), (17, "Netclass"), (17, "Net Class"), (8, "Intersheetrefs")):
        c[f"field{n}{f}"] = old({f"{U(n)}/field/{f}": own(zz="v", Text="x")})
    for name, e in {"color": ends(end(1, color=(1, 0, 0, 1))), "faint": ends(end(1, color=(0.2, 0.3, 0.4, 0.5))), "dash": ends(end(1, look=1)), "zero": ends(end(1, 0, 0, 0)), "nopen": ends(end(1, pen=0)), "bad": ends(end(9)), "minus": ends(end(-1)), "nolength": ends({"style": 1}), "noend": {"start_ending": end(1)}, "onlyend": {"end_ending": end(1)},
                    "nolist": ends({**end(1), "stroke_color": {}}), "short": ends(end(1, color=(0, 0))), "text": ends({**end(1), "length": "7"}), "float": ends({**end(1), "length": 7000.9}), "bool": ends({**end(1), "length": True}), "textcolor": ends({**end(1), "stroke_color": ["a", 0, 0, 0]}), "startlist": ends([])}.items():
        c["e_" + name] = old({U(2): e})
    for name, v in {"num": {"a": 1}, "list": [], "empty": {}, "null": None, "nullvalue": {"a": None}}.items(): c["p_" + name] = old({U(2): {"custom_properties": v}})
    for name, v in {"on": {"exclude_from_simulation": True}, "off": {"exclude_from_simulation": False}, "num": {"exclude_from_simulation": 1}, "list": [], "five": 5, "null": None, "variant": {"variant_simulation": {"A": True}}}.items(): c["s_" + name] = old({U(17): {"footprint": v}})
    c["item"] = old({U(2): 3}); c["order"] = old({"b": 3, "a": {}, U(2): own(a="b")})
    for name, v in {"empty": "", "word": "hello", "open": "{", "open2": '{"a"', "open3": '{"a":', "open4": '{"a":1', "comma": '{"a":1,}', "comma2": "[1,]", "tail": HEAD + '"version":2,"extensions":{}} x', "multi": '{\n "a": 1,\n b\n}', "str": '{"a": "x', "ctl": '{"a": "x\ty"}', "nl": '{"a": "x\n"}', "esc": '{"a": "\\q"}', "uni": '{"a": "\\u12g"}', "low": '{"a": "\\udc00"}', "high": '{"a": "\\ud800x"}', "high2": '{"a": "\\ud800\\u0041"}', "pair": '{"a": "\\ud83d\\ude00"}', "accent": '{"é": é}', "num": '{"a": 01}', "num2": '{"a": 1.}', "num3": '{"a": -}', "num4": '{"a": 1e}', "num5": '{"a": 1e+}', "num6": '{"a": 1e999}', "num7": "[1\n\n,]", "tru": '{"a": trux}', "list": "[]", "nofmt": '{"version":2}', "nover": '{"format":"backplane-kicad-metadata"}', "verstr": HEAD + '"version":"2"}', "verfl": HEAD + '"version":2.0}', "ver3": HEAD + '"version":3}', "verbig": HEAD + '"version":4294967298,"extensions":{}}', "noitems": HEAD + '"version":1}', "itemslist": HEAD + '"version":1,"items":[]}', "noext": HEAD + '"version":2}', "extnull": HEAD + '"version":2,"extensions":null}', "extnum": HEAD + '"version":2,"extensions":{"a":1}}', "fmtnum": '{"format":1,"version":2,"extensions":{}}', "space": "  \n ", "lines": "{\n\n", "colon": '{"a" 1}', "sep": '{"a":1 "b":2}', "sep2": "[1 2]", "mix": '{"a":1]', "key": "{1:2}", "five": "5", "null": "null", "again": HEAD + '"version":2,"extensions":{},"extensions":[]}', "mark": "\ufeff" + HEAD + '"version":2,"extensions":{}}', "zero": HEAD + '"version":2,"extensions":{}}\0junk', "bytes": b"\xff\xfe{}"}.items(): c["j_" + name] = v
    return c

def main():
    a = argparse.ArgumentParser(description=__doc__); a.add_argument("ours"); a.add_argument("kicad"); a.add_argument("--only", default=""); a.add_argument("--keep", default=""); a = a.parse_args()
    out = a.keep or tempfile.mkdtemp(prefix="companion-", dir=os.environ.get("BP_TMP"))
    os.makedirs(out, exist_ok=True)
    jobs = []
    for name, text in cases().items():
        if a.only not in name: continue
        d = f"{out}/{re.sub(' ', '_', name)}"; os.makedirs(d + "/in")
        text = text if isinstance(text, bytes) else text.encode("utf-8", "surrogatepass")
        for f, s in (("p.kicad_sch", SCH), ("sub.kicad_sch", SUB), ("p.kicad_pcb", PCB), ("p.kicad_pro", "{}")): open(f"{d}/in/{f}", "w").write(s)
        # Endings are in the units of the drawing: a sheet counts 100 nm, a board 1 nm.
        for kind in ("sch", "pcb"):
            open(f"{d}/in/p.kicad_{kind}.backplane.json", "wb").write(text)
        for how in ("sch 10.0", "sch 9.0 --drop-approximations", "sch 10.0 --dry-run", "pcb 10.0", "pcb 9.0 --drop-approximations", "pcb 9.0 --dry-run", "project 10.0", "project 9.0"): jobs += [(d, how, w) for w in "ok"]
    def run(job):
        d, how, who = job
        kind, target, *more = how.split()
        to = f"{d}/{kind}{target}{''.join(more)}-{who}"
        leaf = {"sch": "p.kicad_sch", "pcb": "p.kicad_pcb", "project": "p.kicad_pro"}[kind]
        at = to + "/p.kicad_pcb" if kind == "pcb" else to
        if kind == "pcb": os.makedirs(to)
        cmd = [a.ours if who == "o" else a.kicad, kind, "downgrade", "--target", target, "-o", at, "--force", *more, f"{d}/in/{leaf}"]
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=100, env={**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"})
        files = {}
        for base, _, names in os.walk(to):
            for n in names: files[os.path.relpath(f"{base}/{n}", to)] = re.sub(r'"[0-9a-f]{8}-[0-9a-f]{4}-(?!4000)[0-9a-f-]{22}"', '"id"', open(f"{base}/{n}", errors="replace").read())
        # KiCad lists the companion files in the order the disk has them.
        said = r.stdout.split("\n"); said = sorted(x for x in said if "[keep]" in x) + [x for x in said if "[keep]" not in x]
        return r.returncode, ("\n".join(said) + "|" + r.stderr).replace(to, "OUT"), files
    with ThreadPoolExecutor(14) as pool: got = dict(zip(jobs, pool.map(run, jobs)))
    same = 0
    for j in jobs[::2]:
        x, y = got[j], got[j[:2] + ("k",)]
        if x == y: same += 1; continue
        print("differ", os.path.basename(j[0]), j[1])
        if x[:2] != y[:2]: print("   ours ", x[0], x[1][:400].replace("\n", "~")); print("   kicad", y[0], y[1][:400].replace("\n", "~"))
        for f in sorted(set(x[2]) | set(y[2])):
            p, q = x[2].get(f), y[2].get(f)
            if p == q: continue
            if p is None or q is None: print("   only", "KiCad" if p is None else "we", "write", f); continue
            p, q = p.split("\n"), q.split("\n")
            n = next((i for i in range(min(len(p), len(q))) if p[i] != q[i]), min(len(p), len(q)))
            print("  ", f, "line", n + 1, "ours", " ".join(s.strip() for s in p[n:n + 3])[:120], "| kicad", " ".join(s.strip() for s in q[n:n + 3])[:120])
    print(f"{same} of {len(jobs) // 2} runs the same")

main()
