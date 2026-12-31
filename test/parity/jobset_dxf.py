#!/usr/bin/env python3
"""Board DXF jobs whose layers are drawn as outlines or keep their texts, by this CLI and by KiCad's.

    jobset_dxf.py CLI --fields issue5830.kicad_pcb    compare field exclusions with KiCad 11
    jobset_dxf.py CLI BOARD.kicad_pcb...      every layer but copper, each way of drawing, entity by entity
"""
import json, os, re, shutil, subprocess, sys, tempfile
from collections import Counter
from concurrent.futures import ThreadPoolExecutor

KICAD = os.environ.get("KICAD_CLI", os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"))
WAYS = {"outlines": {"polygon_mode": False}, "outlines, texts": {"polygon_mode": False, "use_kicad_font": False},
        "lines, texts": {"polygon_mode": False, "plot_graphic_items_using_contours": False, "use_kicad_font": False},
        "polygons, texts": {"use_kicad_font": False}}

def layers(board):
    text = open(board, encoding="utf-8").read(20000)
    names = re.findall(r'\(\d+ "([^"]+)" (?:user|signal|power|mixed|jumper)', text)
    return [n for n in names if not n.endswith(".Cu")]

def run(cli, board, settings):
    d = tempfile.mkdtemp(prefix="jobdxf-", dir=os.environ.get("BP_TMP"))
    try:
        stem = os.path.splitext(os.path.basename(board))[0]
        for e in (".kicad_pcb", ".kicad_pro", ".kicad_sch", ".kicad_wks", ".kicad_dru"):
            if os.path.exists(os.path.splitext(board)[0] + e): shutil.copy(os.path.splitext(board)[0] + e, d)
        if not os.path.exists(f"{d}/{stem}.kicad_pro"): open(f"{d}/{stem}.kicad_pro", "w").write("{}")
        json.dump({"jobs": [{"id": "j", "type": "pcb_export_dxf", "settings": settings}],
                   "outputs": [{"id": "o", "type": "folder", "settings": {"output_path": "OUT"}}]}, open(d + "/j.kicad_jobset", "w"))
        p = subprocess.run([cli, "jobset", "run", "-f", d + "/j.kicad_jobset", f"{d}/{stem}.kicad_pro"], capture_output=True, env={**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1", "TMPDIR": d})
        out = {}
        for r, _, fs in os.walk(d + "/OUT"):
            for f in fs: out[f] = entities(open(os.path.join(r, f), "rb").read().decode("latin-1"))
        return p.returncode, out, (p.stdout + p.stderr).decode("utf-8", "replace")[-300:]
    finally: shutil.rmtree(d, ignore_errors=True)

def entities(text):
    lines = [l.strip() for l in text.split("\n")]
    i = len(lines) - 1 - lines[::-1].index("ENTITIES")
    out, cur = [], []
    for code, value in zip(lines[i + 1::2], lines[i + 2::2]):
        if code == "0" and cur:
            out.append(tuple(cur)); cur = []
        if code == "1": value = re.sub(r"\d\d(:|h)\d\d(:|m)\d\d", "TIME", value)
        if code not in ("5", "330"): cur.append((code, value))
    return out

def one(job):
    cli, board, way = job
    s = {"layers": layers(board), **WAYS[way]}
    a, b = run(KICAD, board, s), run(cli, board, s)
    name = f"{os.path.basename(board)} {way}"
    if a[0] and not a[1]: return "SKIP", name, "KiCad: exit %d" % a[0]
    if b[0] != a[0]: return "DIFF", name, f"exit {b[0]}, KiCad's {a[0]}: {b[2]}"
    if a[1].keys() != b[1].keys(): return "DIFF", name, "other files: %s" % sorted(a[1].keys() ^ b[1].keys())
    bad = []
    for f in sorted(a[1]):
        x, y = a[1][f], b[1][f]
        if x == y: continue
        cx, cy = Counter(x), Counter(y)
        lost, more = list((cx - cy).elements()), list((cy - cx).elements())
        bad.append(f"{f}: {len(lost)} of {len(x)} missing, {len(more)} more" + ("" if lost or more else ", other order")
                   + "".join(f"\n    KiCad {e[0][1]} {[v for c, v in e[5:]]}" for e in lost[:2]) + "".join(f"\n    ours  {e[0][1]} {[v for c, v in e[5:]]}" for e in more[:2]))
    return ("DIFF", name, "\n  ".join(bad)) if bad else ("SAME", name, f"{sum(map(len, a[1].values()))} entities")

def field_cases(cli, source):
    from pathlib import Path

    def draw(binary, mode, options):
        with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as tmp:
            board = Path(shutil.copy(source, tmp))
            out = Path(tmp) / "out"
            subprocess.run([binary, "pcb", "export", "dxf", "--layers", "F.Fab",
                            *mode, *options, "-o", out, board], check=True,
                           env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"),
                           stdout=subprocess.DEVNULL, timeout=120)
            drawing, = out.glob("*.dxf")
            return entities(drawing.read_text(encoding="latin-1"))

    for mode in ([], ["--use-contours"]):
        counts = []
        for options in ([], ["--exclude-value"], ["--exclude-refdes"],
                        ["--exclude-value", "--exclude-refdes"]):
            expected = draw(KICAD, mode, options)
            actual = draw(cli, mode, options)
            assert actual == expected, (mode, options, len(expected), len(actual))
            counts.append(len(actual))
        assert counts[0] > max(counts[1:3]) and counts[3] < min(counts[1:3]), counts
        print("contours" if mode else "standard", counts)


def main():
    cli, boards = os.path.abspath(sys.argv[1]), sys.argv[2:]
    if boards[:1] == ["--fields"]:
        return field_cases(cli, boards[1])
    with ThreadPoolExecutor(int(os.environ.get("P", "4"))) as pool: got = list(pool.map(one, [(cli, b, w) for b in boards for w in WAYS if "clock" not in b or "lines, t" in w or "outlines, t" in w]))
    for kind, name, why in got: print(kind, name + ":", why)
    print(dict(Counter(k for k, _, _ in got)))
    sys.exit(any(k == "DIFF" for k, _, _ in got))

if __name__ == "__main__":
    main()
