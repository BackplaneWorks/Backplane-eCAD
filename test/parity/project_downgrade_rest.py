#!/usr/bin/env python3
"""`project downgrade` of odd and damaged projects against KiCad: exit code, messages, both reports and every file.

    project_downgrade_rest.py OURS KICAD [--only WORD] [--show N]

One small project with a sheet below its root sheet, a board, libraries, tables and rules, changed in one way per case:
other names, folders of backups, sheets outside the folder, and files that are empty, cut off, not UTF-8 or closed.
--libraries is no option of KiCad's here. Which of two damaged libraries KiCad names depends on the disk, so no case has two."""
import concurrent.futures as cf, json, os, re, shutil, subprocess, sys, tempfile
from pathlib import Path

ARGS = sys.argv[1:]
def option(name, usual):
    if name not in ARGS: return usual
    i = ARGS.index(name); v = ARGS[i + 1]; del ARGS[i:i + 2]
    return v
ONLY, SHOW = option("--only", ""), int(option("--show", "6"))
OURS, KICAD = map(os.path.abspath, ARGS[:2])
U = lambda n: "00000000-0000-4000-8000-%012d" % n
FX = "(effects (font (size 1.27 1.27)))"


def sheet(own, body, at="/"):
    return f'(kicad_sch (version 20261130) (generator "eeschema") (generator_version "10.99") (uuid "{own}") (paper "A4") (lib_symbols) {body} (sheet_instances (path "{at}" (page "1"))) (embedded_fonts no))\n'


def below(name, file, n=20):
    return (f'(sheet (at 50 50) (size 20 10) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0.1524) (type solid)) (fill (color 0 0 0 0)) (uuid "{U(n)}") '
            f'(property "Sheetname" "{name}" (at 50 49 0) {FX}) (property "Sheetfile" "{file}" (at 50 61 0) {FX}) (instances (project "p" (path "/{U(1)}" (page "{n}")))))')


TEXT = f'(text "a" (exclude_from_sim no) (at 10 10 0) {FX} (uuid "{U(3)}"))'
MOD = f'(footprint "X" (version 20261031) (generator "pcbnew") (generator_version "10.99") (layer "F.Cu") (property "Reference" "R" (at 0 0 0) (layer "F.SilkS") (uuid "{U(30)}") (effects (font (size 1 1) (thickness 0.15)))) (property "Value" "X" (at 0 2 0) (layer "F.Fab") (uuid "{U(31)}") (effects (font (size 1 1) (thickness 0.15)))) (attr smd) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "{U(32)}")) (embedded_fonts no))\n'
SYM = f"""(kicad_symbol_lib (version 20261130) (generator "kicad_symbol_editor") (generator_version "10.99")
 (symbol "A" (pin_names (offset 1)) (exclude_from_sim no) (in_bom yes) (on_board yes) (in_pos_files yes) (duplicate_pin_numbers_are_jumpers no)
  (property "Reference" "U" (at 0 1 0) (show_name no) (do_not_autoplace no) {FX}) (property "Value" "A" (at 0 2 0) (show_name no) (do_not_autoplace no) {FX}) (property "Footprint" "f:X" (at 0 3 0) (show_name no) (do_not_autoplace no) {FX})
  (property "Datasheet" "d.pdf" (at 0 4 0) (show_name no) (do_not_autoplace no) {FX}) (property "Description" "of it" (at 0 5 0) (show_name no) (do_not_autoplace no) {FX}) (property "Maker" "who" (at 0 6 0) (show_name no) (do_not_autoplace no) {FX}) (property "ki_keywords" "k w" (at 0 0 0) (show_name no) (do_not_autoplace no) {FX}) (property "ki_fp_filters" "F*" (at 0 0 0) (show_name no) (do_not_autoplace no) {FX})
  (symbol "A_1_1" (unit_name "first") (text "t" (at 1 1 0) {FX}) (pin passive line (at 0 0 0) (length 2.54) (name "N" {FX}) (number "1" {FX}) (alternate "alt" input line))) (embedded_fonts no))
 (symbol "B" (extends "A") (property "Reference" "U" (at 0 1 0) (show_name no) (do_not_autoplace no) {FX}) (property "Value" "B" (at 0 2 0) (show_name no) (do_not_autoplace no) {FX}) (embedded_fonts no)))
"""
RICH = MOD.replace('(attr smd)', f'(descr "about") (tags "t g") (property "Maker" "who" (at 0 3 0) (layer "F.Fab") (uuid "{U(33)}") (effects (font (size 1 1) (thickness 0.15)))) (attr smd) (net_tie_pad_groups "1") (fp_text user "word" (at 0 4 0) (layer "F.Fab") (uuid "{U(34)}") (effects (font (size 1 1) (thickness 0.15)))) (fp_line (start 0 0) (end 1 1) (stroke (width 0.1) (type solid)) (layer "F.Fab") (uuid "{U(35)}")) (group "grp" (uuid "{U(36)}") (members "{U(35)}"))').replace('(embedded_fonts no)', '(embedded_fonts no) (model "m.step" (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0)))')
BASE = {
    "p.kicad_pro": '{\n  "meta": {\n    "filename": "p.kicad_pro",\n    "version": 3\n  },\n  "schematic": {\n    "bus_aliases": {},\n    "top_level_sheets": []\n  }\n}\n',
    "p.kicad_sch": sheet(U(1), TEXT + below("sub", "sub.kicad_sch")),
    "sub.kicad_sch": sheet(U(2), TEXT.replace(U(3), U(4))),
    "p.kicad_pcb": f'(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6) (legacy_teardrops no)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (gr_line (start 0 0) (end 9 0) (stroke (width 0.2) (type solid)) (layer "F.SilkS") (uuid "{U(40)}")) (embedded_fonts no))\n',
    "lib/a.kicad_sym": '(kicad_symbol_lib (version 20261130) (generator "kicad_symbol_editor") (generator_version "10.99"))\n',
    "lib/f.pretty/X.kicad_mod": MOD,
    "sym-lib-table": '(sym_lib_table\n  (version 7)\n  (lib (name "a")(type "KiCad")(uri "${KIPRJMOD}/lib/a.kicad_sym")(options "")(descr ""))\n)\n',
    "fp-lib-table": '(fp_lib_table\n  (version 7)\n  (lib (name "f")(type "KiCad")(uri "${KIPRJMOD}/lib/f.pretty")(options "")(descr ""))\n)\n',
    "p.kicad_dru": '(version 1)\n(rule "a" (constraint clearance (min 0.2mm)))\n',
    "notes.txt": "hello\n",
}


def cases():
    """name, folder of the project, file asked for, changed files (None: gone), more words, what to do once they are made"""
    out = []
    add = lambda name, change=None, home="proj", ask="p.kicad_pro", more=(), then=None: out.append((name, home, ask, change or {}, list(more), then))
    add("plain")
    for name, words in (("libs_new", ["--libraries", "OUT-libs"]), ("libs_dir", ["--libraries", "LIBDIR"]), ("libs_none", ["--libraries", ""]), ("libs_gone", ["--libraries", "nowhere"])): add(name, more=words)
    for ask in ("p.pro", "p.txt", "p.KICAD_PRO", "p", "p.kicad_pro.bak"): add("name_" + ask, {ask: BASE["p.kicad_pro"]}, ask=ask)
    add("name_alone", {"p.kicad_pro": None, "p.pro": "x"}, ask="p.pro")
    add("name_dots", {"p.v2.kicad_pro": BASE["p.kicad_pro"], "p.v2.kicad_pcb": BASE["p.kicad_pcb"]}, ask="p.v2.kicad_pro")
    add("name_board", ask="p.kicad_pcb")
    add("name_folder", ask=".")
    for home in ("x-backups", ".history", ".git", "x-backups/in", ".hidden"): add("home_" + home, home=home)
    add("out_up", {"p.kicad_sch": sheet(U(1), below("sub", "../sub.kicad_sch")), "../sub.kicad_sch": BASE["sub.kicad_sch"], "sub.kicad_sch": None})
    add("out_up_deep", {"p.kicad_sch": sheet(U(1), below("sub", "sub.kicad_sch")), "sub.kicad_sch": sheet(U(2), below("low", "../low.kicad_sch", 21)), "../low.kicad_sch": BASE["sub.kicad_sch"]})
    add("out_gone", {"p.kicad_sch": sheet(U(1), below("sub", "../nowhere.kicad_sch"))})
    add("out_root", {"p.kicad_pro": BASE["p.kicad_pro"].replace("[]", f'[{{"uuid": "{U(1)}", "name": "p", "filename": "p.kicad_sch"}}, {{"uuid": "{U(5)}", "name": "q", "filename": "../q.kicad_sch"}}]'), "../q.kicad_sch": sheet(U(5), "")})
    add("out_absolute", {"p.kicad_sch": sheet(U(1), below("sub", "TOPDIR/proj/sub.kicad_sch"))})
    add("out_far", {"p.kicad_sch": sheet(U(1), below("sub", "../../sub.kicad_sch")), "../../sub.kicad_sch": BASE["sub.kicad_sch"], "sub.kicad_sch": None}, home="in/proj")
    add("out_two", {"p.kicad_sch": sheet(U(1), below("a", "../a.kicad_sch", 20) + below("b", "../b.kicad_sch", 21)), "../a.kicad_sch": sheet(U(7), ""), "../b.kicad_sch": sheet(U(8), "")})
    roots = lambda *names: BASE["p.kicad_pro"].replace("[]", "[" + ", ".join('{"uuid": "%s", "name": "%s", "filename": "%s"}' % (U(i), n, n) for i, n in names) + "]")
    add("root_in_folder", {"p.kicad_pro": roots((1, "p.kicad_sch"), (5, "in/q.kicad_sch")), "in/q.kicad_sch": sheet(U(5), "")})
    add("root_in_both", {"p.kicad_pro": roots((1, "p.kicad_sch"), (5, "in/q.kicad_sch")), "in/q.kicad_sch": sheet(U(5), ""), "q.kicad_sch": sheet(U(6), TEXT.replace(U(3), U(9)))})
    add("mod_only_sheets", {"lib/f.pretty/X.kicad_mod": "hello", "p.kicad_pcb": None})
    add("sym_only_board", {"lib/a.kicad_sym": "hello", "p.kicad_sch": None, "sub.kicad_sch": None})
    for what, gone in (("board", ("p.kicad_sch", "sub.kicad_sch")), ("sheets", ("p.kicad_pcb",))):
        for how, text in (("junk", "hello"), ("null", "null")): add(f"{how}_pro_only_{what}", {"p.kicad_pro": text, **{g: None for g in gone}})
        add("closed_pro_only_" + what, {g: None for g in gone}, then=lambda d: os.chmod(d / "p.kicad_pro", 0))
        add("backups_only_" + what, {g: None for g in gone}, home="x-backups")
    add("loop", {"sub.kicad_sch": sheet(U(2), below("up", "p.kicad_sch", 22))})
    add("no_file", {"p.kicad_sch": sheet(U(1), below("sub", ""))})
    add("unused_sheet", {"other.kicad_sch": sheet(U(6), "")})
    for file in ("p.kicad_pro", "p.kicad_sch", "sub.kicad_sch", "p.kicad_pcb", "lib/a.kicad_sym", "lib/f.pretty/X.kicad_mod", "sym-lib-table", "fp-lib-table", "p.kicad_dru"):
        whole = BASE[file]
        for how, text in (("empty", ""), ("junk", "hello there\n"), ("cut", whole[:len(whole) * 2 // 3]), ("bytes", whole.encode().replace(b'"', b'"\xff', 2)), ("tail", whole + "more\n"),
                          ("latin", whole.encode().replace(b'"', b'"\xff', 1)), ("blank", "\n  \n"), ("late", "\n\n  hello\n"), ("note", "# a\n  # b\n x\n"), ("atom", "(hello)\n"), ("open", whole[:whole.rfind('"')]), ("open_line", whole[:whole.rfind('"')] + "\nmore\n")): add(f"{how}_{Path(file).name}", {file: text})
        add("closed_" + Path(file).name, then=lambda d, file=file: os.chmod(d / file, 0))
    # One text at a time with a letter that is not UTF-8.
    for file, whole in (("lib/a.kicad_sym", SYM), ("lib/f.pretty/X.kicad_mod", RICH)):
        add("rich_" + Path(file).name, {file: whole})
        for n, m in enumerate(re.finditer(r'"([^"\n]+)"', whole)): add(f"letter{n}_{m[1][:12].replace(' ', '_')}_{Path(file).name}", {file: (whole[:m.start(1)] + "q").encode() + b"\xe9" + whole[m.start(1):].encode()})
    for how, text in (("list", "[]"), ("null", "null"), ("number", "3"), ("bom", "\ufeff" + BASE["p.kicad_pro"]), ("no_meta", "{}"), ("odd_types", '{"schematic": 3, "board": [], "meta": "x"}')): add("pro_" + how, {"p.kicad_pro": text})
    if os.name == "nt":
        # Read-only is all that chmod can do there.
        for file in BASE: add("denied_" + Path(file).name, then=lambda d, file=file: subprocess.run(["icacls", str(d / file), "/deny", "*S-1-1-0:(R)"], check=True, capture_output=True))
    add("tables_full", {t: BASE[t].replace("${KIPRJMOD}", "TOPDIR/proj") for t in ("sym-lib-table", "fp-lib-table")})
    add("tables_elsewhere", {t: BASE[t].replace("${KIPRJMOD}", "TOPDIR/other") for t in ("sym-lib-table", "fp-lib-table")})
    add("closed_folder", then=lambda d: os.chmod(d / "lib", 0))
    add("gone_pro", {"p.kicad_pro": None})
    add("only_board", {"p.kicad_sch": None, "sub.kicad_sch": None})
    add("only_sheets", {"p.kicad_pcb": None})
    add("neither", {"p.kicad_pcb": None, "p.kicad_sch": None})
    return [c for c in out if ONLY in c[0]]


ID = re.compile(rb"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}")


# What changes from run to run: the time, which has one digit for an early hour on Windows and a narrow space on a Mac, and the names of files being written.
CLOCK = re.compile(rb"(?m)^\d?\d:\d\d:\d\d(( |\xe2\x80\xaf)[AP]M)?: ")
PASSING = re.compile(rb"[^\\/'\n]+\.tmp\b")
# KiCad's own package for Windows has no settings for its fonts and says so on every start.
NO_FONTS = re.compile(rb"(?m)^Fontconfig error: Cannot load default config file[^\n]*\n")


def tidied(b, top):
    if os.name == "nt": b = NO_FONTS.sub(b"", b.replace(b"\r\n", b"\n"))
    for path, word in ((top, b"TOP"), (top.parent, b"PLACE")):
        for form in {str(path), path.as_posix(), str(path).replace("\\", "\\\\")}: b = b.replace(form.encode(), word)
    return ID.sub(b"ID", PASSING.sub(b"NEW.tmp", CLOCK.sub(b"", b)))


def run(cli, case, target, place):
    name, home, ask, change, more, then = case
    top = Path(tempfile.mkdtemp(dir=place)).resolve()
    d = top / home
    for f, text in {**BASE, **change}.items():
        if text is None: continue
        p = Path(os.path.normpath(d / f)); p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(text if isinstance(text, bytes) else text.replace("TOPDIR", top.as_posix()).encode())
    (top / "LIBDIR").mkdir(); (top / "LIBDIR/b.kicad_sym").write_text(BASE["lib/a.kicad_sym"])
    if then: then(d)
    env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")} | {"BLOOD_KICAD_NO_BRIDGE": "1"}
    try:
        r = subprocess.run([cli, "project", "downgrade", "--target", target, "--force", "--output", "OUT", "--report", "r.txt", "--report-json", "r.json", *more, str(d / ask) if ask != "." else str(d)],
                           cwd=top, env=env, capture_output=True, timeout=60)
        code, said = r.returncode, r.stdout + b"\n--\n" + r.stderr
    except subprocess.TimeoutExpired: code, said = "timeout", b""
    if then and os.name == "nt": subprocess.run(["icacls", str(top), "/reset", "/T", "/C", "/Q"], capture_output=True)
    if then: subprocess.run(["chmod", "-R", "u+rwX", str(top)])
    tidy = lambda b: tidied(b, top)
    files = {str(p.relative_to(top)): tidy(p.read_bytes()) for root in ("OUT", "r.txt", "r.json") for p in ([top / root] if (top / root).is_file() else (top / root).rglob("*")) if p.is_file()}
    shutil.rmtree(top)
    return code, tidy(said).decode(errors="replace"), files


def sorted_skips(result):
    """KiCad tells of the files it leaves out in the order of the disk."""
    code, said, files = result
    rows = said.split("\n"); skips = sorted(r for r in rows if r.startswith("  [skip]"))
    said = "\n".join(skips + [r for r in rows if not r.startswith("  [skip]")])
    files = dict(files)
    if "r.json" in files:
        doc = json.loads(files["r.json"]); doc["entries"].sort(key=lambda e: (e["category"] != "skip", e["feature"] if e["category"] == "skip" else ""))
        files["r.json"] = json.dumps(doc, indent=1).encode()
    if "r.txt" in files: files["r.txt"] = b"\n".join(sorted(files["r.txt"].split(b"\n")))
    return code, said, files


def one(job):
    case, target, place = job
    a, b = sorted_skips(run(OURS, case, target, place)), sorted_skips(run(KICAD, case, target, place))
    lines = []
    if a != b:
        lines.append(f"differ {case[0]} {target}: ours {a[0]}, KiCad {b[0]}")
        if a[1] != b[1]: lines += ["   ours  " + a[1].strip().replace("\n", "~")[:420], "   kicad " + b[1].strip().replace("\n", "~")[:420]]
        for f in sorted(a[2].keys() | b[2].keys()):
            x, y = a[2].get(f), b[2].get(f)
            if x == y: continue
            if x is None or y is None: lines.append(f"   {f}: only {'KiCad' if x is None else 'ours'}"); continue
            p, q = x.split(b"\n"), y.split(b"\n")
            n = next((i for i, (s, t) in enumerate(zip(p, q)) if s != t), min(len(p), len(q)))
            lines.append(f"   {f} line {n + 1}: ours {b' '.join(p[n:n + 2])[:150]!r} KiCad {b' '.join(q[n:n + 2])[:150]!r}")
    return "refused" if "unsupported" in a[1] else "same" if a == b else "differ", lines


def main():
    with tempfile.TemporaryDirectory(prefix="pdr-", dir=os.environ.get("BP_TMP")) as place:
        jobs = [(c, t, place) for c in cases() for t in ("10.0", "9.0")]
        with cf.ThreadPoolExecutor(6) as pool: done = list(pool.map(one, jobs))
    for _, lines in done:
        for l in lines[:SHOW + 1]: print(l)
    count = lambda w: sum(d[0] == w for d in done)
    print(f"{count('same')} of {len(done)} runs the same, {count('refused')} left to KiCad, {count('differ')} differ")


main()
