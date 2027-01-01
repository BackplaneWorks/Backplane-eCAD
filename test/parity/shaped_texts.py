#!/usr/bin/env python3
"""Plots, PDFs and SVG pictures with texts of many scripts, ours against KiCad's.

shaped_texts.py CLI KICAD_CLI KICAD_LIB_FOLDER [LANGUAGE ...]

Lines are made up for each language as shape_text.py does, in FONTS of this computer's fonts for it, LINES each, from SEED. They go
on a board that is plotted to PDF, SVG, DXF and Gerber, on a schematic plotted to PDF and SVG, and into SVG pictures on an
EasyEDA sheet that is imported. ONLY=plots or ONLY=pictures does half of it. KEEP a folder to keep the files in.
"""
import importlib.util, os, random, re, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from xml.sax.saxutils import escape

HERE = Path(__file__).resolve().parent
OURS, THEIRS, LIB, WANTED = os.path.abspath(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4:]
HEAD = '(kicad_pcb (version 20250901) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (net 0 "")\n(gr_rect (start 10 10) (end 90 90) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))\n'


def module(name):
    spec = importlib.util.spec_from_file_location(name, HERE / f"{name}.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


sys.path.insert(0, str(HERE))
plot_diff = module("plot_diff")


def quoted(t): return '"' + t.replace("\\", "\\\\").replace('"', '\\"') + '"'


def texts(family, lines, head, tail):
    out = []
    for i, t in enumerate(lines):
        turn, more = [(0, ""), (90, "(justify left)"), (0, "(justify right top)"), (30, "(justify mirror)")][i % 4]
        out.append(f'({head} {quoted(t)} (at {20 + 30 * (i % 3)} {15 + 6 * i} {turn if head == "gr_text" else turn // 90 * 90}) {tail} (effects (font (face {quoted(family)}) (size {"1.5 1.5" if i % 2 else "2 1.3"}) (thickness 0.15){" (bold yes)" if i % 5 == 4 else ""}{" (italic yes)" if i % 7 == 6 else ""}) {more}))')
    return "\n".join(out)


def plain(path):
    if path.suffix == ".pdf": return plot_diff.pdf_shapes(path)
    return re.sub(rb"\d{4}[-/]\d\d[-/]\d\d[T ]\d\d:\d\d:\d\d([-+]\d\d:?\d\d|Z)?", b"", path.read_bytes())


def ran(exe, args, folder):
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", KICAD_CONFIG_HOME=str(folder))
    try: p = subprocess.run([exe, *args], env=env, capture_output=True, text=True, errors="replace", timeout=300)
    except subprocess.TimeoutExpired: return "no end", ""
    return p.returncode, p.stderr


JOBS = {"pdf": ["pcb", "export", "pdf", "--mode-single", "-l", "F.SilkS,Edge.Cuts", "-o", "@.pdf", "#.kicad_pcb"], "svg": ["pcb", "export", "svg", "--mode-single", "-l", "F.SilkS,Edge.Cuts", "-o", "@.svg", "#.kicad_pcb"],
        "dxf": ["pcb", "export", "dxf", "--mode-single", "-l", "F.SilkS,Edge.Cuts", "-o", "@.dxf", "#.kicad_pcb"], "gerber": ["pcb", "export", "gerbers", "-l", "F.SilkS", "-o", "@.g", "#.kicad_pcb"],
        "sheet-pdf": ["sch", "export", "pdf", "-o", "@.s.pdf", "#.kicad_sch"], "sheet-svg": ["sch", "export", "svg", "-o", "@.d", "#.kicad_sch"]}


def plots(folder, cases):
    def one(case):
        name, family, lines = case
        base = folder / name
        base.with_suffix(".kicad_pcb").write_text(HEAD + texts(family, lines, "gr_text", '(layer "F.SilkS")') + "\n)\n")
        base.with_suffix(".kicad_sch").write_text('(kicad_sch (version 20250610) (generator "eeschema") (uuid "00000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols)\n' + texts(family, lines, "text", "(exclude_from_sim no)") + "\n)\n")
        odd = []
        for job, args in JOBS.items():
            got = []
            for who, exe in (("k", THEIRS), ("o", OURS)):
                home = folder / who
                home.mkdir(exist_ok=True)
                status = ran(exe, [a.replace("@", str(home / name)).replace("#", str(base)) for a in args], home)
                out = home / (name + {"pdf": ".pdf", "svg": ".svg", "dxf": ".dxf", "gerber": ".g", "sheet-pdf": ".s.pdf", "sheet-svg": ".d"}[job])
                got.append((status[0], {p.name: plain(p) for p in sorted(out.iterdir())} if out.is_dir() else plain(out) if out.exists() else None, status[1]))
            if got[0][:2] != got[1][:2] or got[0][1] is None: odd.append(f"{job} (KiCad {got[0][0]}, ours {got[1][0]} {got[1][2].strip()[-110:]!r})")
        return name, family, odd

    bad = 0
    with ThreadPoolExecutor(int(os.environ.get("P", 4))) as pool:
        for name, family, odd in pool.map(one, cases):
            bad += len(odd)
            if odd: print(f"  {name} ({family}):", "; ".join(odd), flush=True)
    print(f"plots: {len(JOBS) * len(cases) - bad} of {len(JOBS) * len(cases)} the same", flush=True)
    return bad


def pictures(folder, cases):
    os.environ["KICAD_CLI"] = os.environ["KICAD_ORACLE_CLI"] = THEIRS
    sys.argv = [sys.argv[0], OURS]
    drawings = module("sch_easyeda_drawings")
    out = folder / "pictures"
    out.mkdir(exist_ok=True)
    for name, family, lines in cases:
        body = ""
        for i, t in enumerate(lines):
            places = ['', ' dx="1 2 3"', ' text-anchor="middle"', ' text-anchor="end" font-weight="bold"'][i % 4]
            body += f'<text x="{10 + 45 * (i % 4)}" y="{15 + 12 * (i // 4)}" font-size="{[9, 12.5, 40][i % 3]}" font-family="{escape(family)}"{places}>{escape(t)}</text>'
        drawings.write(out, name, drawings.HEAD + body + "</svg>")
    sys.argv = [sys.argv[0], OURS, *(str(f) for f in sorted(out.iterdir()) if f.suffix == ".json"), "--format", "auto"]
    return drawings.cases.diff.main()


def main():
    keep, sys.argv = sys.argv, [sys.argv[0], OURS, LIB]
    shape = module("shape_text")
    sys.argv = keep
    cases = []
    for language in WANTED or shape.BLOCKS:
        found = subprocess.run(["fc-list", ":lang=" + {"marks": "en"}.get(language, language), "family"], capture_output=True, text=True).stdout.split("\n")
        families = sorted({f.split(",")[0].replace("\\", "") for f in found if f})
        pick = random.Random(f"{shape.SEED} {language}")
        pick.shuffle(families)
        for n, family in enumerate(families[:shape.FONTS]): cases.append((f"{language}{n}", family, [t for t in shape.made(language, pick) if t.strip()]))
        if not families: sys.exit(f"no font here for {language}")
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as made:
        folder = Path(os.environ.get("KEEP", made))
        folder.mkdir(parents=True, exist_ok=True)
        bad = 0
        if os.environ.get("ONLY", "plots") == "plots": bad += plots(folder, cases)
        if os.environ.get("ONLY", "pictures") == "pictures": bad += bool(pictures(folder, cases))
    sys.exit(bool(bad))


main()
