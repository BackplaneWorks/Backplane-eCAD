"""Compares how damaged, missing and odd drawing sheets come out with KiCad: the drawing, the exit code and what is said.

usage: drawing_sheet_diff.py CLI [KICAD_SOURCE] [N SEED]

Every pair of a project's sheet and one named by --drawing-sheet, for a schematic and a board, with and without the
border drawn, then N copies of KiCad's own sheets and of one with everything in it, each with one or two random edits.
"""
import os, random, re, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

KICAD = os.environ.get("KICAD_CLI", os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"))
CLI = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else ""
SOURCE = Path(sys.argv[2]) if len(sys.argv) > 2 else None
N, SEED = (int(sys.argv[3]), int(sys.argv[4])) if len(sys.argv) > 4 else (0, 1)
GIF = "R0lGODlhAgACAPAAAP8AAAAA/yH5BAAAAAAALAAAAAACAAIAAAIChFEAOw=="
HEAD = '(kicad_wks (version 20231118) (generator "pl_editor") (generator_version "9.0")'
SETUP = "(setup (textsize 1.5 1.5) (linewidth 0.15) (textlinewidth 0.15) (left_margin 10) (right_margin 10) (top_margin 10) (bottom_margin 10))"
LINES = '(line (start 0 0) (end 30 30)) (tbtext "hello" (pos 40 40))'
ALL = f'''{HEAD}
  (setup (textsize 2 1.5) (linewidth 0.2) (textlinewidth 0.3) (left_margin 12) (right_margin 9) (top_margin 8) (bottom_margin 11))
  (rect (name "r") (comment "all around") (start 0 0 ltcorner) (end 0 0) (repeat 2) (incrx 2) (incry 2))
  (line (name "") (start 50 2 ltcorner) (end 50 0 ltcorner) (repeat 30) (incrx 50) (linewidth 0.5) (option page1only))
  (tbtext "1" (name "") (pos 25 1 ltcorner) (font (size 1.3 1.3)) (repeat 100) (incrx 50))
  (tbtext "A" (pos 1 25 ltcorner) (font (size 1.3 1.3) bold italic (linewidth 0.4) (color 200 10 20 0.5)) (justify center) (repeat 4) (incry 50) (incrlabel 2))
  (tbtext "Title: %T, ${{REVISION}} %S/%N" (pos 109 10.7) (font (size 2 2)) (justify right bottom) (maxlen 40) (maxheight 5) (rotate 30))
  (polygon (name "p") (pos 60 60 lbcorner) (rotate 20) (linewidth 0.1) (pts (xy 0 0) (xy 10 0) (xy 5 8)) (pts (xy 20 0) (xy 30 0) (xy 25 8)) (repeat 2) (incrx 40))
  (bitmap (name "b") (pos 80 30) (scale 20) (repeat 2) (incrx 10) (data "{GIF}"))
)
'''
SHEETS = {
    "good": f"{HEAD} {SETUP} {LINES})", "all": ALL, "no_setup": f"{HEAD} {LINES})", "thin": f"{HEAD} (setup (linewidth 0) (textlinewidth 0)) {LINES})",
    "bare": f"{HEAD})", "void": f"{HEAD} (setup))", "cut": f"{HEAD} oops {LINES})", "late": f"{HEAD} (setup (linewidth 2) (left_margin 33)) {LINES} oops)",
    "picture": f'{HEAD} {SETUP} {LINES} (bitmap (pos 9 9) (data "AAAA")) (rect (start 1 1) (end 9 9)))', "no64": f'{HEAD} (bitmap (pos 1 1) (data "!!!!")))',
    "new": '(kicad_wks (version 20991231) (generator "x") (generator_version "99.0") (setup))', "nothing": "", "words": "hello there", "old": f"(page_layout {SETUP} {LINES} (tbtext \"~A~ %C0 50%\" (pos 60 60)))",
}
SHEET = '(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") (uuid "11111111-1111-4111-8111-111111111111") (paper "A4") (title_block (title "T") (rev "7")) (lib_symbols))'
BOARD = '(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0") (general (thickness 1.6)) (paper "A4") (title_block (title "T") (rev "7")) (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user "F.Silkscreen") (25 "Edge.Cuts" user)) (gr_line (start 10 10) (end 20 20) (stroke (width 0.2) (type solid)) (layer "F.SilkS")))'

def run(exe, home, kind, asked, frame):
    env = {**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1", "KICAD_CONFIG_HOME": str(home.parent / "cfg")}
    args = [exe] + (["sch", "export", "svg", "-o", "out"] if kind == "sch" else ["pcb", "export", "svg", "-l", "F.SilkS", "--mode-single", "-o", "out/a.svg"])
    if asked: args += ["--drawing-sheet", asked + ".kicad_wks"]
    if not frame: args += ["-e"] if kind == "sch" else ["--exclude-drawing-sheet"]
    out = home / "out" / "a.svg"
    if out.exists(): out.unlink()
    try: p = subprocess.run(args + [f"a.kicad_{kind}"], cwd=home, env=env, capture_output=True, timeout=60)
    except subprocess.TimeoutExpired: return ("time", "", "")
    drawn = "\n".join(l for l in out.read_text().split("\n") if "date" not in l) if out.exists() else ""
    said = (p.stdout + p.stderr).decode("utf-8", "replace")
    # On Windows the standalone reference can warn about its own font configuration.
    if os.name == "nt":
        said = "\n".join(line for line in said.splitlines() if line != "Fontconfig error: Cannot load default config file: No such file: (null)")
    said = [l for l in said.splitlines() if l and not re.search(r"Plotted to|^Done|deprecated|\d\d:\d\d:\d\d|\x1b\[", l)]
    return (p.returncode, drawn, "\n".join(sorted(said)).replace(str(home), ""))

def both(tmp, name, files, own, asked, kind, frame):
    homes = []
    for who in "ko":
        home = Path(tmp) / f"{who}_{name}"; home.mkdir(); homes.append(home); (home / "out").mkdir()
        for n, text in files.items(): (home / f"{n}.kicad_wks").write_bytes(text if isinstance(text, bytes) else text.encode())
        (home / "a.kicad_sch").write_text(SHEET); (home / "a.kicad_pcb").write_text(BOARD)
        ask = f'{{"page_layout_descr_file": "{own}.kicad_wks"}}' if own else "{}"
        (home / "a.kicad_pro").write_text(f'{{"schematic": {ask}, "pcbnew": {ask}, "meta": {{"version": 3}}}}')
    k, o = run(KICAD, homes[0], kind, asked, frame), run(CLI, homes[1], kind, asked, frame)
    if isinstance(k[0], int) and k[0] < 0: return "KiCad crashes", ""
    why = [w for w, x, y in zip(("exit", "drawing", "words"), k, o) if x != y]
    return ("differs" if why else "same"), f"{', '.join(why)}: {k[0]} {k[2]!r} and {o[0]} {o[2]!r}" if why else ""

def edited(text, r):
    words = re.findall(r'"(?:[^"\\]|\\.)*"|[()]|[^\s()"]+|\s+', text)
    for _ in range(r.choice((1, 1, 2))):
        i = r.randrange(len(words)); what = r.randrange(8)
        if what == 0: del words[i]
        elif what == 1: words.insert(i, words[r.randrange(len(words))])
        elif what == 2: words[i] = words[r.randrange(len(words))]
        elif what == 3: words = words[:max(2, i)]
        elif what == 4: words.insert(i, r.choice(("(", ")", '"', "\\", "#", "\n", "5", "-3.5e1", "+1", ".5", "5.", "1e999", "word", "\0", "é", "\n# note ( \n", '"a\\x41\\n"')))
        elif what == 5:
            k = r.randrange(len(words)); words[i], words[k] = words[k], words[i]
        elif what == 6: words[i] = r.choice(("repeat", "end", "pos", "bold", "font", "option", "pts", "xy", "data", "line", "tbtext", "name", "setup", "center", "-1", "1000", "0"))
        else:
            w = words[i]; k = r.randrange(len(w)); words[i] = w[:k] + chr(r.randrange(33, 127)) + w[k + 1:]
    return "".join(words)

def main():
    jobs = [(f"{own or 'none'}-{asked or 'none'}-{kind}-{int(frame)}", SHEETS, own, asked, kind, frame)
            for own in ("", "gone", *SHEETS) for asked in ("", "gone", "empty", *SHEETS) for kind in ("sch", "pcb") for frame in (True, False)
            if frame or own in ("", "good", "late", "gone")]
    texts = [ALL] + [p.read_text() for p in sorted(SOURCE.rglob("*.kicad_wks"))] if SOURCE else [ALL]
    texts = [t for t in texts if len(t) < 60000]
    for n in range(N):
        r = random.Random(SEED * 100000 + n); jobs.append((f"edit-{n}", {"x": edited(r.choice(texts), r)}, "x", "", r.choice(("sch", "pcb")), True))
    if N: jobs = jobs[-N:]
    total = {}
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as tmp, ThreadPoolExecutor(int(os.environ.get("JOBS", 6))) as pool:
        both(tmp, "first", SHEETS, "", "", "sch", True)
        for j, (what, why) in zip(jobs, pool.map(lambda j: both(tmp, *j), jobs)):
            total[what] = total.get(what, 0) + 1
            if why:
                print(f"differs {j[0]}: {why}"[:600], flush=True)
                if N and os.environ.get("KEEP"): (Path(os.environ["KEEP"]) / f"{SEED}_{j[0]}.kicad_wks").write_text(j[1]["x"])
    print(total); sys.exit("differs" in total)

if __name__ == "__main__": main()
