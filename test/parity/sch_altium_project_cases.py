#!/usr/bin/env python3
"""Altium schematics imported with a .PrjPcb against what KiCad's editor does with it: every sheet and the project.

    sch_altium_project_cases.py BIN FILE.SchDoc... [--each N] [--seed N] [--ports 0|1] [--show N] [--together]

KiCad's command line takes no .PrjPcb, so `altium_project_shim.cpp` hands it to the reader the way the editor does; it is
built here when it is missing. ALT_AT is where SCH_IO_ALTIUM::LoadSchematicFile lies in _eeschema.kiface: the default is
that of 10.99.0-bp.17.4. The .PrjPcb files are made: parameters, and variants of parts that the schematic has. --ports is
their PowerPortNamesTakePriority; without it each file has one or the other. --together gives
the files of a folder at once, as the editor does; KiCad's command line would stop at the second."""
import concurrent.futures as cf, json, os, random, re, subprocess, sys, tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import sch_import_diff as sheets_of
from project_import_diff import norm_pro

HERE = Path(__file__).resolve().parent
SHIM = Path(os.environ.get("ALT_SHIM", Path(tempfile.gettempdir(), "altium_project_shim.so")))
WORDS = ["Rev", "title", "Layer", "Engineer", "pcb_revision", "Sheet Total", "Rev", "Comment1", "CompanyName", "Désignation"]
VALUES = ["B7", "", "two words", "a=b", '"quoted"', "it's", "é1", "x\\y", "  spaced  ", "50%", "#5", "${Rev}"]


def parts(files):
    ids, marks = set(), set()
    for f in files:
        raw = Path(f).read_bytes().decode("latin1")
        for rec in re.split(r"\|RECORD=", raw):
            if rec.startswith("1|"):
                ids.update(re.findall(r"\|UniqueI[Dd]=([A-Z]{8})", rec, re.I))
            if rec.startswith("34|"):
                marks.update(re.findall(r"\|Text=([^|\x00]+)", rec, re.I))
    return sorted(ids), sorted(marks)


def project(r, files, ports):
    ids, marks = parts(files)
    out = ["[Design]", "Version=1.0"]
    if ports or r.random() < .7:
        out.append(f"PowerPortNamesTakePriority={ports}")
    for n in range(1, r.randint(1, 13)):
        out += [f"[Parameter{n}]", f"Name={r.choice(WORDS)}", f"Value={r.choice(VALUES)}"]
    if r.random() < .3:
        out += ["[ParameterEngine]", "Name=NotThis", "Value=1"]
    for n in range(1, r.randint(1, 5)):
        rows = []
        for _ in range(r.randint(0, 6)):
            mark = r.choice(marks + ["R99", ""] if marks else ["R1"])
            if r.random() < .15 and marks:
                mark += "_1"
            one = r.choice(ids) if ids and r.random() < .5 else ""
            if one and r.random() < .4:
                one = f"\\ABCDEFGH\\{one}"
            alt = r.choice(["", "", "RES|Description=Other part|Footprint=0603", "|description=Same", "LM358|Library=x.IntLib|Footprint="])
            rows.append(f"Designator={mark}|UniqueId={one}|Kind={r.choice([0, 0, 1, 1, 2])}|AlternatePart={alt}")
        out += [f"[ProjectVariant{n}]", f"Description={r.choice(['Lite', 'Full', 'Lite', 'no Wi-Fi', ''])}", f"VariationCount={len(rows) + r.choice([0, 0, 1])}"]
        out += [f"Variation{k + 1}={row}" for k, row in enumerate(rows)]
    return "\r\n".join(out) + "\r\n"


def one(job, tries=20):
    """KiCad breaks ties between sheets of two top sheets by the hash of random ids: what it says only sometimes is right too."""
    for _ in range(tries):
        got = once(job)
        if not got[2] or not all(b.startswith("/sheets:") or ' (symbol ' in b or ' (sheet ' in b for b in got[2]):
            break
    return got


def once(job):
    ours, files, prj, show = job
    file = files[0]
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", KICAD_RUNTIME=str(Path(sheets_of.ORACLE).parent.parent))
    with tempfile.TemporaryDirectory(prefix="altprj-") as t:
        got, said = [], []
        for name in ("a", "b"):
            to = Path(t, name)
            to.mkdir()
            if name == "a":
                more = dict(env, ALT_AT=os.environ.get("ALT_AT", "0000000000965390"), ALT_PRJ=str(prj), ALT_SCH=":".join(map(str, files)), LD_PRELOAD=str(SHIM))
                run = subprocess.run([sheets_of.ORACLE, "import", "-o", str(to / "p.kicad_pro"), str(file)], capture_output=True, text=True, errors="replace", env=more, timeout=120)
                if "shim: 1 slots" not in run.stderr:
                    return file, prj, ["the shim did not take hold"]
            else:
                run = subprocess.run([ours, "import", "--altium-project", str(prj), "-o", str(to / "p.kicad_pro"), *map(str, files)], capture_output=True, text=True, errors="replace", env=env, timeout=120)
            pro = to / "p.kicad_pro"
            said.append([l.replace(str(to), "OUT") for l in (run.stdout + run.stderr).splitlines() if not l.startswith("shim:")])
            got.append((run.returncode, norm_pro(json.loads(pro.read_text())) if pro.exists() else None, sheets_of.sheets(to)))
        (a, x, m), (b, y, n) = got
        if b == 254 or b == 2:
            return file, prj, None
        bad = [f"exit {a} / {b}"] if a != b else []
        if sorted(said[0]) != sorted(said[1]):
            bad.append(f"says {said[0]} / {said[1]}")
        if x != y:
            x, y = flat(x or {}), flat(y or {})
            bad += [f"{k}: {x.get(k)!r} / {y.get(k)!r}" for k in sorted(set(x) | set(y)) if x.get(k) != y.get(k)]
        for f in sorted(set(m) | set(n)):
            u, v = m.get(f, {}), n.get(f, {})
            for k in sorted(set(u) | set(v)):
                if u.get(k, 0) != v.get(k, 0):
                    bad.append(f"{f} {'KiCad' if u.get(k, 0) > v.get(k, 0) else 'ours '} {k}")
        return file, prj, bad


def flat(v, at=""):
    if isinstance(v, dict) and v:
        return {k: w for n, x in v.items() for k, w in flat(x, f"{at}/{n}").items()}
    return {at: v}


def main():
    args = sys.argv[1:]
    take = lambda name, usual: (args.pop(args.index(name) + 1), args.remove(name))[0] if name in args else usual
    each, seed, ports, show = int(take("--each", 3)), int(take("--seed", 0)), take("--ports", None), int(take("--show", 5))
    if not SHIM.exists():
        subprocess.run(["g++", "-shared", "-fPIC", "-O1", "-std=c++20", "-o", str(SHIM), str(HERE / "altium_project_shim.cpp"), "-ldl"], check=True)
    folder = Path(tempfile.mkdtemp(prefix="altprj-made-"))
    jobs = []
    together = "--together" in args
    sets = {}
    for f in map(Path, [a for a in args[1:] if a != "--together"]):
        sets.setdefault(f.parent if together else f, []).append(f)
    for files in sets.values():
        f = files[0]
        for k in range(each):
            r = random.Random(f"{f.name} {seed + k}")
            prj = folder / f"{len(jobs)}.PrjPcb"
            prj.write_bytes(project(r, files, int(ports) if ports else r.choice([0, 1])).encode(r.choice(["utf-8", "cp1252"])))
            jobs.append((args[0], [x.resolve() for x in files], prj, show))
    sums = {"same": 0, "differ": 0, "left to KiCad": 0}
    with cf.ThreadPoolExecutor(int(os.environ.get("SURVEY_JOBS", 4))) as pool:
        for file, prj, bad in pool.map(one, jobs):
            sums["left to KiCad" if bad is None else "differ" if bad else "same"] += 1
            if bad:
                print(f"DIFFERS {file} {prj}")
                for b in bad[:show]:
                    print("   ", b[:400])
            else:
                prj.unlink()
    print(sums)
    if not list(folder.iterdir()):
        folder.rmdir()


if __name__ == "__main__":
    main()
