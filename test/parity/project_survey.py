#!/usr/bin/env python3
"""The project file that `import` writes, for every file of another program below a folder: live KiCad 17.4 against ours.

    project_survey.py BIN FOLDER_OR_FILE... [--only WORD] [--sch | --pcb] [--full]

Prints each file whose `.kicad_pro` differs, with the settings that do, then how many of each. `KICAD_CLI` names another KiCad.
`SURVEY_CACHE`, a folder, keeps what KiCad wrote for the next time; `SURVEY_JOBS` is how many run at once (4).
A sheet file that KiCad names by a way back to the folder of the source counts by its last part: it writes that file elsewhere."""
import collections, concurrent.futures as cf, hashlib, json, os, re, subprocess, sys, tempfile
from itertools import islice
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from project_import_diff import norm_pro

KICAD = os.environ.get("KICAD_CLI", str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"))
SCH = {".schdoc", ".csa", ".dsn", ".dch", ".sch", ".txt", ".dchx"}
PCB = {".fab", ".pcbdoc", ".cspcbdoc", ".cmpcbdoc", ".swpcbdoc", ".cpa", ".dip", ".brd", ".pcb", ".pdc", ".fpc", ".dipb", ".dipx", ".lay6", ".lay"}
BOTH = {".epro", ".epro2", ".t3001", ".asc", ".json", ".zip"}


# Match fab_reader.is_fabmaster for .txt, shared with schematic readers.
FAB_COLUMNS = b"REFDES COMPCLASS NETNAME SUBCLASS GRAPHICDATANAME SYMNAME PINNAME VIAX PADSHAPENAME PADNAME LAYERSORT".split()


def included(file, kinds):
    suffix = file.suffix.lower()
    if suffix != ".txt" and suffix not in kinds:
        return False
    with file.open("rb") as stream:
        if stream.read(9) == b"EESchema ":
            return False
        if suffix != ".txt":
            return True
        stream.seek(0)
        for line in islice(stream, 100):
            if line.count(b"!") >= 2:
                upper = line.upper()
                if any(column in upper for column in FAB_COLUMNS):
                    return ".fab" in kinds
        return ".txt" in kinds


def flat(x, at=""):
    if isinstance(x, dict) and x:
        out = {}
        for k, v in x.items():
            out.update(flat(v, f"{at}/{k}"))
        return out
    if at == "/net_settings/classes":
        return {f"{at}/{c['name']}/{k}": v for c in x for k, v in c.items()}
    return {at: x}


def clean(pro):
    pro = norm_pro(pro)
    for t in pro.get("schematic", {}).get("top_level_sheets", []):
        t["filename"] = t["filename"].split("/")[-1]
    return pro


def loose(pro, folder):
    """The ids of sheets in our project that neither a sheet symbol nor a top sheet has: comparing with KiCad's leaves ids out."""
    have = {t["uuid"] for t in pro.get("schematic", {}).get("top_level_sheets", [])}
    for f in folder.rglob("*.kicad_sch"):
        for body in re.findall(r"\n\t\(sheet\n(.*?)\n\t\)", f.read_text(), re.S):
            have.update(re.findall(r'\n\t\t\(uuid "([^"]+)"', body))
    return [i for i, _ in pro.get("sheets", []) if i not in have]


def repeats(pro):
    """Which rows have the same id, by the order the ids first come in: comparing with KiCad's shows a sheet that took the id of another."""
    seen = {}
    rows = [t["uuid"] for t in pro.get("schematic", {}).get("top_level_sheets", [])] + [i for i, _ in pro.get("sheets", [])]
    return [seen.setdefault(i, len(seen)) for i in rows]


def one(job):
    ours, file = job
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", KICAD_RUNTIME=str(Path(KICAD).resolve().parent.parent))
    got, bad, same_ids = [], [], []
    with tempfile.TemporaryDirectory(prefix="survey-") as t:
        for i, cli in enumerate((KICAD, ours)):
            to = Path(t, str(i), "p.kicad_pro")
            to.parent.mkdir()
            kept = None
            if i == 0 and os.environ.get("SURVEY_CACHE"):
                # What stands beside the file counts too: it can have sheets of its own there.
                beside = sorted((q.name, q.stat().st_size, q.stat().st_mtime_ns) for q in file.resolve().parent.iterdir() if q.is_file())
                kept = Path(os.environ["SURVEY_CACHE"], hashlib.sha256(f"{KICAD}\n{file.resolve()}\n{beside}".encode()).hexdigest() + ".json")
                if kept.exists():
                    code, pro = json.loads(kept.read_text())
                    same_ids.append(repeats(pro) if pro else None)
                    got.append((code, clean(pro) if pro else None))
                    continue
            try:
                code = subprocess.run([cli, "import", "-o", str(to), str(file)], capture_output=True, env=env, timeout=120).returncode
            except subprocess.TimeoutExpired:
                code = "time"
            pro = json.loads(to.read_text()) if to.exists() else None
            if kept and code != "time":
                kept.parent.mkdir(parents=True, exist_ok=True)
                kept.write_text(json.dumps([code, pro]))
            same_ids.append(repeats(pro) if pro else None)
            got.append((code, clean(pro) if pro else None))
            if i == 1 and pro:
                bad = loose(pro, to.parent)
    (a, x), (b, y) = got
    if a != b:
        return file, "left to KiCad" if b in (254, 2) else "exit", [f"exit {a} / {b}"]
    if bad:
        return file, "loose ids", [f"no sheet in the files has the id {i}" for i in bad]
    if x == y and same_ids[0] != same_ids[1]:
        return file, "loose ids", [f"rows with the same id: {same_ids[0]} / {same_ids[1]}"]
    if x == y:
        return file, "same" if x else "refused", []
    x, y = flat(x or {}), flat(y or {})
    return file, "differ", [(k, x.get(k), y.get(k)) for k in sorted(set(x) | set(y)) if x.get(k) != y.get(k)]


def main():
    args = sys.argv[1:]
    only = args.pop(args.index("--only") + 1) if "--only" in args else ""
    kinds = BOTH | (SCH if "--sch" in args else PCB if "--pcb" in args else SCH | PCB)
    full = "--full" in args
    args = [a for a in args if not a.startswith("--")]
    files = []
    for root in map(Path, args[1:]):
        for f in [root] if root.is_file() else sorted(root.rglob("*")):
            if f.is_file() and only.lower() in str(f).lower() and included(f, kinds):
                files.append(f)
    sums, keys = collections.Counter(), collections.Counter()
    with cf.ThreadPoolExecutor(int(os.environ.get("SURVEY_JOBS", 4))) as pool:
        for file, kind, rows in pool.map(one, [(args[0], f) for f in files]):
            sums[kind] += 1
            if not rows:
                continue
            print(file, kind)
            for r in rows if full else rows[:6]:
                if isinstance(r, tuple):
                    keys["/".join(r[0].split("/")[:6])] += 1
                    print(f"    {r[0]}: {str(r[1])[:200]} / {str(r[2])[:200]}")
                else:
                    print("   ", r)
    print("\nsettings that differ (of those shown):")
    for k, n in keys.most_common(40):
        print(f"{n:5} {k}")
    print(dict(sums))


if __name__ == "__main__":
    main()
