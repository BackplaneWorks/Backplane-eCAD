#!/usr/bin/env python3
"""`pcb downgrade` and `fp downgrade` of texts that older versions read differently, against kicad-cli, on boards made up here:
expressions, `PROPERTY.` and `DRILL_` names and escapes in texts, boxes, tables, dimensions, barcodes, fields and title blocks,
with variables from the board or its project. The footprints go through `fp downgrade` too, as a library.

usage: downgrade_board_texts.py OURS KICAD [--seed N] [--count N] [--share S] [--face NAME] [--keep DIR] [options of downgrade_diff.py]
"""
import argparse, json, os, random, subprocess, sys, tempfile, uuid
from concurrent.futures import ThreadPoolExecutor

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import downgrade_diff as diff

rnd = random.Random(1)
SAFE = ["plain", "${REFERENCE}", "${VALUE} x", "${LAYER}", "${TITLE}", "${PLAIN}", "${NOPE}", "a{slash}b", "${U1:VALUE}", "${U9:VALUE}", "${FILENAME}", "${COMPANY}", "${CELL}", "~{a}", "${VARIANT}", ""]
NEW = ["@{1+2}", "R@{2*3+1}", "@{${N}+1}", "@{1mm}", "@{100mils}", "@{1/0}", "@{bad(}", "@{${NOPE}+1}", "@{\"${LAYER}\"}", "@{\"${REFERENCE}-${VALUE}\"}", "@{\"${FILENAME}\"}", "@{\"${TITLE}|${REVISION}\"}",
       "x${SUM}y", "${DEEP}", "${ALL}", "${PROPERTY.Value}", "${PROPERTY.Reference}", "${PROPERTY.Position_X}", "${PROPERTY.Orientation}", "${PROPERTY.Height}", "${PROPERTY.Nothing}", "${PROPERTY.Do_not_Populate}",
       "${U1:PROPERTY.Value}", "${U1:PROPERTY.Layer} ${VALUE}", "${U9:PROPERTY.Value}", "${U1:VALUE}@{4}", "${DRILL_SITES}", "${DRILL_OPERATIONS}/${DRILL_GROUPS}", "@{${DRILL_SITES}*2}", "@{\"${ROW}${COL}${ADDR}\"}",
       "@{upper(\"${Note}\")}", "${Note}", "@{\"${NET_NAME(1)}\"}", "@{\"${PIN_NAME(1)}|${FOOTPRINT_NAME}|${FOOTPRINT_LIBRARY}\"}", "@{\"[${VARIANT}]\"}", "@{\"${PROJECTNAME}\"}", "a{slash}b@{1}",
       "@{if(1>2, 3, 4)} ${VALUE}", "@{\"${COMMENT1}\"}", "@{\"a\" + \"b\"}", "@{\"${DNP}${EXCLUDE_FROM_BOM}\"}", "${OWN}", "@{\"${NET_CLASS(1)}\"}"]
WORLD = ["@{today()}", "@{today()+7}", "@{upper(\"${CURRENT_DATE}\")}", "@{\"${CURRENT_DATE}\"}", "${CURRENT_DATE} @{1+1}", "@{vcsbranch()}", "@{vcsidentifier(7)}", "@{vcsidentifier()}", "@{\"${VCSSHORTHASH}\"}",
         "@{\"${VCSHASH}\"}", "${VCSHASH} @{1+1}", "${WHEN}", "@{\"${WHEN}\"}", "${BRANCH}", "x@{\"${BRANCH}${VCSSHORTHASH}\"}", "@{vcscommitdate()}", "@{vcsfileidentifier(\"README.md\", ${N})}", "@{upper(\"${BRANCH}\")}", "@{vcsnothing()}"]
STUCK = ["\\${VALUE}", "\\@{1+1}", "${ESC}", "@{1+1", "@{\"${U9:VALUE}\"}", "\\${A}@{100mils}"]
VARS = {"PLAIN": "pv", "N": "4", "SUM": "@{2+2}", "DEEP": "${SUM}-${N}", "ESC": "\\${N}", "ALL": "${DRILL_SITES}", "CELL": "${ADDR}", "TITLE": "of the project"}
# What nobody can write out stops the whole board, so most boards go without.
OPEN = [x for x in NEW if any(w in x for w in ("U9", "NOPE", "bad(", "1/0", "Nothing", "PROJECTNAME"))]
calm = False
face = ""
LAYERS = ["F.SilkS", "B.SilkS", "F.Fab", "F.Cu", "Dwgs.User"]


def say(share):
    r = rnd.random()
    if r < share:
        return rnd.choice([x for x in NEW if x not in OPEN] if calm else NEW)
    if r < share + 0.01 and not calm:
        return rnd.choice(STUCK)
    return rnd.choice(SAFE)


def q(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def new_id():
    return str(uuid.UUID(int=rnd.getrandbits(128), version=4))


def drawn_in():
    """With --face, half of the texts are in that outline font."""
    return f'(face "{face}") ' if face and rnd.random() < 0.5 else ""


def effects(back=False, more=""):
    return f"(effects (font {drawn_in()}(size 1 1) (thickness 0.15)){more}{' (justify mirror)' if back else ''})"


def fitting(share, fp, cell=False):
    """Words for a place: on a calm board none that ask for the footprint or cell where there is none."""
    while True:
        s = say(share)
        if not calm or ((fp or "${PROPERTY." not in s) and (cell or "${ROW}" not in s)):
            return s


def texts(share, fp, library=False):
    """Texts, boxes, dimensions, barcodes and tables, on the board or in a footprint. KiCad crashes on a dimension
    in a library, and moves the text of a leader in a footprint each time it saves one."""
    kind, out = "fp" if fp else "gr", []
    span = 3 if fp else 6
    for i in range(rnd.randrange(1, span)):
        layer = rnd.choice(LAYERS)
        user = "user " if fp else ""
        out.append(f'({kind}_text {user}{q(fitting(share, fp))} (at {i} {5 * i} 0) (layer "{layer}") (uuid "{new_id()}") {effects(layer[0] == "B")})')
    for i in range(rnd.randrange(0, span - 1)):
        out.append(f'({kind}_text_box {q(fitting(share, fp))} (start {20 + 20 * i} 40) (end {38 + 20 * i} 50) (margins 1 1 1 1) (layer "{rnd.choice(["F.SilkS", "F.Fab"])}") (uuid "{new_id()}") (effects (font {drawn_in()}(size 1 1) (thickness 0.15)) (justify left top)) (border yes) (stroke (width 0.1) (type solid)) (knockout no))')
    if rnd.random() < 0.5 and not library:
        i = new_id()
        form, extra = rnd.choice([(1, ""), (0, "X"), (2, "")]), rnd.random() < 0.8
        words, shape = fitting(share, fp), rnd.choice(["aligned", "aligned" if fp else "leader"])
        out.append(f'(dimension (type {shape}) (layer "Dwgs.User") (uuid "{i}") (pts (xy 10 80) (xy 40 80)) {"(height 5)" if shape == "aligned" else ""} (format (prefix {q(form[1])}) (suffix "") (units 3) (units_format {form[0]}) (precision 4)'
                   + (f' (override_value {q(words)})' if extra else "") + ') (style (thickness 0.1) (arrow_length 1.27) (text_position_mode 0) (arrow_direction outward) (extension_offset 0.5)' + (" (extension_height 0.58) (keep_text_aligned yes))" if shape == "aligned" else " (text_frame 0))") +
                   f' (gr_text "old" (at 25 74 0) (layer "Dwgs.User") (uuid "{i}") {effects()}))')
    if rnd.random() < 0.25:
        out.append(f'(barcode (at 70 90 0) (layer "F.SilkS") (size 10 10) (text {q("B" + fitting(share, fp))}) (text_height 1) (type qr) (ecc_level M) (hide no) (knockout no) (uuid "{new_id()}"))')
    if rnd.random() < 0.4 and not fp:
        cells = "".join(f'(table_cell {q(fitting(share, fp, True))} (start {100 + 16 * (n % 2)} {20 + 4 * (n // 2)}) (end {116 + 16 * (n % 2)} {24 + 4 * (n // 2)}) (margins 1 1 1 1) (span 1 1) (layer "Dwgs.User") (uuid "{new_id()}") (effects (font {drawn_in()}(size 1 1) (thickness 0.15)) (justify left)) (knockout no))' for n in range(6))
        line = "(stroke (width 0.1) (type solid))"
        out.append(f'(table (uuid "{new_id()}") (layer "Dwgs.User") (column_count 2) (border (external yes) (header yes) {line}) (separators (rows yes) (cols yes) {line}) (column_widths 16 16) (row_heights 4 4 4) (cells {cells}))')
    return out


def footprint(ref, x, share, library=False):
    back = rnd.random() < 0.3 and not library
    side = "B" if back else "F"

    def field(name, text, y, layer):
        return f'(property {q(name)} {q(text)} (at 0 {y} 0) (layer "{side}.{layer}") (uuid "{new_id()}") {effects(back)})'
    value = say(share / 2) if rnd.random() < 0.3 else "10k"
    fields = [field("Reference", ref if rnd.random() < 0.97 else "R@{7}", -3, "SilkS"), field("Value", value, 3, "Fab"), field("Datasheet", say(share / 2), 4, "Fab"), field("Description", "d", 5, "Fab")]
    if rnd.random() < 0.6:
        fields.append(field("Note", say(share), 6, "Fab"))
    body = [] if back else texts(share, True, library)
    hole = rnd.random() < 0.5
    # A library says less of nets than a board.
    net = "" if library else f'(net "{rnd.choice(["GND", "/a/B"])}") (pinfunction "PF") (pintype "passive")'
    pad = f'(pad "1" thru_hole circle (at 0 0) (size 2 2) (drill 1) (layers "*.Cu" "*.Mask") {net} (uuid "{new_id()}"))' if hole else f'(pad "1" smd rect (at 0 0) (size 1 1) (layers "{side}.Cu" "{side}.Mask") {net} (uuid "{new_id()}"))'
    more = rnd.choice(["", "(height 1.5)", ""])
    attr = rnd.choice(["smd", "through_hole", "smd dnp", "smd exclude_from_bom"])
    if library:
        return f'(kicad_footprint_lib (version 20261031) (generator "kicad_footprint_editor") (generator_version "10.99") (footprint "{ref}" (layer "F.Cu") {more} {" ".join(fields)} (attr {attr}) (duplicate_pad_numbers_are_jumpers no) {" ".join(body)} {pad} (embedded_fonts no)))'
    return f'(footprint "Lib:Part" (layer "{side}.Cu") (uuid "{new_id()}") (transform (translate {x} {rnd.choice(["100", "101.5"])}) (rotate {rnd.choice(["0", "90", "37.5"])}) (scale 1 1)) {more} {" ".join(fields)} (attr {attr}) (duplicate_pad_numbers_are_jumpers no) {" ".join(body)} {pad} (embedded_fonts no))'


def board(share):
    global calm
    calm = rnd.random() < 0.7
    title = ""
    if rnd.random() < 0.7:
        title = f'(title_block (title {q(say(share / 4) or "T")}) (date "2026-01-02") (rev {q(say(share / 6) or "A")}) (company {q(say(share / 6) or "C")}) (comment 1 {q(say(share / 6) or "c")}))'
    own = "".join(f"(property {q(k)} {q(v)})" for k, v in rnd.choice([{}, {}, {"N": "7", "OWN": "@{3*3}"}, {"OWN": "o"}]).items())
    fps = [footprint(r, 60 + 30 * i, share) for i, r in enumerate(["U1", "R2", "C3"][:rnd.randrange(1, 4)])]
    via = f'(via (at 5 5) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "GND") (uuid "{new_id()}"))'
    layers = '(0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (7 "B.SilkS" user "Back words") (1 "F.Mask" user) (3 "B.Mask" user) (17 "Dwgs.User" user) (25 "Edge.Cuts" user) (35 "F.Fab" user) (33 "B.Fab" user)'
    return (f'(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6) (legacy_teardrops no)) (paper "A4") {title} (layers {layers}) (setup (pad_to_mask_clearance 0))'
            f' {own} {" ".join(fps)} {" ".join(texts(share, False))} {via if rnd.random() < 0.6 else ""} (embedded_fonts no))')


def library(job):
    ours, kicad, path, target = job
    seen = []
    for tool, env in ((ours, dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")), (kicad, os.environ)):
        with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as d:
            out, rep = os.path.join(d, "out.pretty"), os.path.join(d, "r.txt")
            r = subprocess.run([tool, "fp", "downgrade", "--force", "--target", target, "--report", rep, "-o", out, path], capture_output=True, env=env)
            words = [x for x in (r.stdout + r.stderr).decode(errors="replace").replace(d, "@").splitlines() if x[2:3] != ":"]
            files = [(n, open(os.path.join(out, n)).read()) for n in sorted(os.listdir(out))] if os.path.isdir(out) else []
            seen.append((r.returncode, words, open(rep).read() if os.path.exists(rep) else "", files))
    if seen[1][0] in (-11, 139):
        return path, target, None
    if seen[0] != seen[1]:
        # Both make up ids for the outlines of barcodes, and KiCad sorts by them.
        known = set(diff.ID.findall(open(os.path.join(path, "A.kicad_mod")).read()))
        plain = lambda t: diff.board_order(diff.barcode_polygons(diff.ID.sub(lambda m: m[0] if m[1] in known else "NEW", t).replace("\t(fp_poly", "\t(gr_poly").splitlines()))
        seen = [(*x[:3], [(n, plain(t)) for n, t in x[3]]) for x in seen]
    return path, target, seen


def main():
    global face
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("ours"); p.add_argument("kicad"); p.add_argument("--seed", type=int, default=1); p.add_argument("--count", type=int, default=60)
    p.add_argument("--share", type=float, default=0); p.add_argument("--keep"); p.add_argument("--face", default="")
    p.add_argument("--world", action="store_true", help="texts that ask the time and version control; the designs are in a repository of their own")
    a, more = p.parse_known_args()
    rnd.seed(a.seed)
    face = a.face
    if a.world:
        NEW[:] = WORLD + NEW[:4]
        VARS.update({"WHEN": "@{today()}", "BRANCH": "@{vcsbranch()}"})
    top = a.keep or tempfile.mkdtemp(prefix="boards-", dir=os.environ.get("BP_TMP"))
    listed, libs = [], []
    for i in range(a.count):
        share = a.share or [0.1, 0.25, 0.5][i % 3]
        folder = os.path.join(top, f"b{i}")
        os.makedirs(os.path.join(folder, "part.pretty"), exist_ok=True)
        listed.append(os.path.join(folder, "top.kicad_pcb"))
        open(listed[-1], "w").write(board(share))
        if rnd.random() < 0.8:
            open(os.path.join(folder, "top.kicad_pro"), "w").write(json.dumps({"meta": {"filename": "top.kicad_pro", "version": 3}, "text_variables": VARS if rnd.random() < 0.8 else {}}, indent=2))
        libs.append(os.path.join(folder, "part.pretty"))
        open(os.path.join(libs[-1], "A.kicad_mod"), "w").write(footprint("A", 0, share, True))
    open(os.path.join(top, "all.txt"), "w").write("\n".join(listed))
    # KiCad saves them twice itself, so that only what a text changes can differ: letters in turned footprints settle then.
    with ThreadPoolExecutor(8) as pool:
        for some in (listed + libs, listed if face else []):
            for r in pool.map(lambda f: subprocess.run([a.kicad, "pcb" if f.endswith("pcb") else "fp", "upgrade", "--force", f], capture_output=True, text=True), some):
                if r.returncode:
                    print("a design KiCad cannot read:", r.args[-1], r.stderr[-200:])
    if a.world:
        for c in (["init", "-q", "-b", "designs"], ["add", "."], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "all"]):
            subprocess.run(["git", "-C", top, *c], check=True)
    bad = crashed = 0
    with ThreadPoolExecutor(5) as pool:
        for path, target, both in pool.map(library, [(a.ours, a.kicad, f, t) for f in libs for t in ("10.0", "9.0")]):
            if both is None:
                crashed += 1
                continue
            mine, theirs = both
            if mine != theirs:
                bad += 1
                print("DIFFERENT", path, target, [k for k, x, y in zip(("code", "words", "report", "files"), mine, theirs) if x != y])
    print(f"libraries: {2 * len(libs) - bad - crashed} of {2 * len(libs)} the same, KiCad crashed on {crashed}")
    tool = os.path.join(os.path.dirname(os.path.abspath(__file__)), "downgrade_diff.py")
    sys.exit(subprocess.run([sys.executable, "-I", tool, a.ours, a.kicad, *more, os.path.join(top, "all.txt")]).returncode or bad > 0)


if __name__ == "__main__":
    main()
