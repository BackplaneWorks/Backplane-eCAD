#!/usr/bin/env python3
"""Projects with a sheet that KiCad cannot read to its end, against kicad-cli: ERC, netlist, BOM, SVG and downgrade; exit code, words and every file written.
Real hierarchical projects of KiCad with one of their sheets cut at random, given a wrong item, a merge mark, another kind of content or a later format, and the root damaged too.  KEEP=folder keeps the files that differ.

usage: damaged_sheets.py OURS KICAD KICAD_SOURCE [cuts per project]
"""
import json, os, random, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

WAYS = {"erc": "erc --severity-all -o OUT/o.rpt", "netlist": "export netlist -o OUT/o.net", "bom": "export bom -o OUT/o.csv", "svg": "export svg -o OUT", "down": "downgrade --force --target 10.0 -o OUT/o.kicad_sch"}


def harm(r, text, how):
    """`text` damaged; places between items are lines that begin with one tab and a bracket."""
    spots = [m.start() + 1 for m in re.finditer(r"\n\t\((?!version|generator|uuid)", text)]
    at = r.choice(spots)
    if how == "cut": return text[:r.randrange(len(text) // 10, len(text) - 3)]
    if how == "item": return text[:at] + '\t(invalid_content "x")\n' + text[at:]
    if how == "mark": return text[:at] + "<<<<<<< HEAD\n" + text[at:]
    if how == "line": return text[:at] + '\t(text "not closed\n' + text[at:]
    if how == "whole": return text
    if how == "newer": return re.sub(r"\(version \d+\)", "(version 20991231)", text, count=1)
    return {"junk": "hello\n", "empty": "", "board": "(kicad_pcb (version 20260206) (generator \"pcbnew\"))\n"}[how]


def main():
    tools = [os.path.abspath(x) for x in sys.argv[1:3]]
    src, cuts = Path(sys.argv[3]), int(sys.argv[4]) if len(sys.argv) > 4 else 4
    projects = []
    for pro in sorted([*(src / "demos").rglob("*.kicad_pro"), *(src / "qa/data").rglob("*.kicad_pro")]):
        root = pro.with_suffix(".kicad_sch")
        if not root.exists() or root.stat().st_size > 800_000: continue
        kids = sorted({m for m in re.findall(r'"Sheet ?file" "([^"/$]+\.kicad_sch)"', root.read_text(errors="replace")) if (pro.parent / m).exists()})
        kids = [k for k in kids if (pro.parent / k).stat().st_size < 800_000 and "\n\t(" in (pro.parent / k).read_text(errors="replace")]
        if kids and k_new(root): projects.append((pro, kids))
    projects = projects[::max(1, len(projects) // int(os.environ.get("PROJECTS", "16")))]
    odd = set()
    top = tempfile.mkdtemp(prefix="damaged-", dir=os.environ.get("BP_TMP"))

    def one(job):
        n, pro, kid, how, seed = job
        r = random.Random(f"{pro.name}-{kid}-{how}-{seed}")
        text = harm(r, (pro.parent / kid).read_text(errors="replace"), how)
        bad = []
        for way, line in WAYS.items():
            if (pro, way) in odd: continue
            seen = []
            for k, tool in enumerate(tools):
                d = os.path.join(top, f"{n}-{way}-{k}")
                os.makedirs(d + "/in"); os.makedirs(d + "/out")
                for f in pro.parent.iterdir():
                    if f.is_file() and f.suffix in (".kicad_sch", ".kicad_pro", ".kicad_wks") or f.name in ("sym-lib-table", "fp-lib-table"): shutil.copy(f, d + "/in")
                Path(d, "in", kid).write_text(text)
                p = subprocess.run([tool, "sch", *line.replace("OUT", d + "/out").split(), f"{d}/in/{pro.stem}.kicad_sch"], capture_output=True, text=True, errors="replace", timeout=120, env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", LC_ALL="C"))
                files = {str(f.relative_to(d)): re.sub(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d[^\s\"<)]*", "WHEN", f.read_text(errors="replace").replace(d, "DIR")) for f in sorted(Path(d, "out").rglob("*")) if f.is_file()}
                seen.append((p.returncode, re.sub(r"\d\d:\d\d:\d\d:", "", p.stdout + "\n" + p.stderr).replace(d, "DIR"), files))
                shutil.rmtree(d)
            (a, b) = seen
            # Cut inside an item KiCad tells what its grammar wants there; ours the line it ends in alone.
            if "Unexpected ''end of input''" in a[1]: a, b = ((x[0], re.sub(r"(?m)^(Error loading schematic: )?.* in '(DIR[^']*'), line \d+, offset \d+\.$", r"\1\2", x[1]), x[2]) for x in (a, b))
            # Of a sheet read in part the items may come in another order and be grouped otherwise, with the same strokes.
            if how != "whole" and way == "svg": a, b = ((*x[:2], {k: sorted(p for p in re.split(r"\s*(?=<)", v) if p and not re.match("</?g", p)) for k, v in x[2].items()}) for x in (a, b))
            if a != b:
                named = [f for f in {**a[2], **b[2]} if a[2].get(f) != b[2].get(f)]
                if os.environ.get("KEEP"):
                    for k, v in enumerate((a, b)):
                        for name in named: Path(os.environ["KEEP"], f"{pro.stem}-{kid}-{how}{seed}-{way}-{k}-{Path(name).name}").write_text("\n".join(v[2].get(name, ["(none)"])) if way == "svg" and how != "whole" else v[2].get(name, "(none)"))
                bad.append((way, a[0], b[0], a[1][:160] if a[1] != b[1] else "", b[1][:160] if a[1] != b[1] else "", named[:3]))
        return job, bad

    jobs = []
    for pro, kids in projects:
        for how, times in (("cut", cuts), ("item", 1), ("mark", 1), ("line", 1), ("newer", 1), ("junk", 1), ("empty", 1), ("board", 1)):
            for seed in range(times): jobs.append((len(jobs), pro, kids[len(jobs) % len(kids)], how, seed))
        jobs.append((len(jobs), pro, pro.with_suffix(".kicad_sch").name, "cut", 0))
        if "\n\t(" in pro.with_suffix(".kicad_sch").read_text(errors="replace"): jobs.append((len(jobs), pro, pro.with_suffix(".kicad_sch").name, "item", 0))
    wrong = 0
    with ThreadPoolExecutor(int(os.environ.get("P", "12"))) as pool:
        # What already differs for the project as it is says nothing about damage.
        for (_, pro, *_), bad in pool.map(one, [(f"w{i}", pro, kids[0], "whole", 0) for i, (pro, kids) in enumerate(projects)]):
            for b in bad: odd.add((pro, b[0])); print("left out, differs undamaged:", pro.stem, *b)
        for (n, pro, kid, how, seed), bad in pool.map(one, jobs):
            wrong += len(bad)
            for b in bad: print("DIFFERENT", pro.stem, kid, how, seed, *b)
    shutil.rmtree(top)
    total = sum((pro, w) not in odd for _, pro, *_ in jobs for w in WAYS)
    print(f"{len(projects)} projects, {total - wrong} of {total} the same")
    return 1 if wrong else 0


def k_new(root):
    """Whether the root is of a format whose files KiCad does not rewrite on reading."""
    m = re.search(r"\(version (\d+)\)", root.read_text(errors="replace")[:300])
    return bool(m) and int(m[1]) >= 20211123


if __name__ == "__main__":
    sys.exit(main())
