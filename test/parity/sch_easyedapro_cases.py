#!/usr/bin/env python3
"""`sch import` of EasyEDA Pro projects, ours against KiCad's, on edited copies of those in KiCad's tests.

    sch_easyedapro_cases.py path/to/kicad_cli

One or two rows of a sheet or symbol are changed: a number, a word, a cell left out or doubled, a row left out, doubled
or swapped. SEED (1) and N (50) pick the cases, KIND (v2 or v3) the version, KEEP a folder for the ones that differ,
JOBS (4) how many at once. Counts as different: exit status, messages, report, library and sheets, ids by where they are used.
Left: ours says it cannot read the file, which the program then gives to KiCad.
"""
import concurrent.futures, importlib.util, json, os, random, shutil, sys, tempfile, zipfile
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("sch_import_diff", HERE / "sch_import_diff.py")
diff = importlib.util.module_from_spec(spec)
spec.loader.exec_module(diff)
told = diff.told
shown = diff.show


def show(x):
    """A link to a sheet without its folder: KiCad writes it seen from the project it read, ours from the schematic it makes."""
    if isinstance(x, list) and x[:2] == ["property", '"Sheetfile"']:
        x = x[:2] + ['"' + x[2].strip('"').rsplit("/", 1)[-1] + '"'] + x[3:]
    return shown(x)


diff.show = show
diff.told = lambda p: sorted((str(f.relative_to(p)), f.read_bytes()) for f in p.rglob("*") if f.is_file() and f.suffix != ".kicad_sch") if p.is_dir() else told(p)

QA = Path(os.environ.get("KICAD_QA", "/home/user/Documents/Backplane/kicad-blood/.ref/Backplane_KiCad/qa/data")) / "pcbnew/plugins/easyedapro"
FILES = {"v2": ["ProProject_Yuzuki Chameleon_2023-09-02.epro", "ProProject_Yuzuki_Chameleon_2022-08-21.zip",
                "Scanning Tunneling Microscope OpenSTM ControlBoard.zip"],
         "v3": ["ProProject_LS2K0300Core_2025-11-14.epro2"]}


def number(r, v):
    return r.choice([0, -v, v + 10, v - 10, v + 3, 1, 2, -1, v * 10, 1.5, "x", None])


def cells(x, path=()):
    """Every place in a row that holds a value, but its kind."""
    if isinstance(x, list):
        for i, v in enumerate(x):
            if path or i:
                yield from cells(v, path + (i,))
    elif isinstance(x, dict):
        for k, v in x.items():
            yield from cells(v, path + (k,))
    else:
        yield path


def edit_row(r, row):
    places = list(cells(row))
    if not places:
        return "none"
    path = r.choice(places)
    at = row
    for k in path[:-1]:
        at = at[k]
    k, was = path[-1], at[path[-1]]
    how = r.choice(["value"] * 4 + ["left out", "twice"])
    if how == "left out":
        del at[k]
    elif how == "twice" and isinstance(at, list):
        at.insert(k, was)
    elif isinstance(was, (int, float)) and not isinstance(was, bool):
        at[k] = number(r, was)
    else:
        at[k] = r.choice(["", "abc", "${X}", "\u00b5F", "a b", None, 3])
    return f"{how} {list(path)} {str(was)[:40]!r}"


def drawn(lines):
    """The rows of the third version's sheets, symbols and parts; the rest is of the board."""
    out, on = [], False
    for i, l in enumerate(lines):
        if l.startswith('{"type":"DOCHEAD"'):
            kind = json.loads(l.split("||")[1].rstrip("|")).get("docType")
            on = kind in ("SCH_PAGE", "SYMBOL", "DEVICE", "SCH")
        if on and l.strip():
            out.append(i)
    return out


def edit(r, lines):
    full = drawn(lines) or [i for i, l in enumerate(lines) if l.strip()]
    i, how = r.choice(full), r.choice(["cell"] * 6 + ["drop", "double", "swap"])
    was = lines[i][:70]
    if how == "drop":
        del lines[i]
    elif how == "double":
        lines.insert(i, lines[i])
    elif how == "swap":
        j = r.choice(full)
        lines[i], lines[j] = lines[j], lines[i]
    else:
        # A row of the third version is its head and its body, with bars between and behind.
        parts = lines[i].split("||")
        k = min(1, len(parts) - 1)
        body = parts[k].rstrip("|")
        try:
            row = json.loads(body)
        except ValueError:
            return "none"
        how = edit_row(r, row)
        parts[k] = json.dumps(row, ensure_ascii=False, separators=(",", ":")) + parts[k][len(body):]
        lines[i] = "||".join(parts)
    return f"{how} in {was!r}"


def case(seed, kind, folder):
    r = random.Random(f"sch easyedapro {kind} {seed}")
    src = QA / r.choice(FILES[kind])
    p, note = folder / f"{seed}{src.suffix}", [src.name]
    with zipfile.ZipFile(src) as z:
        texts = {i.filename: z.read(i) for i in z.infolist() if not i.is_dir()}
    # Of the schematics KiCad reads the first.
    if kind == "v2":
        first = min(json.loads(texts["project.json"])["schematics"])
        mine = [n for n in texts if n.endswith(".esch") and first in n] * 4 + [n for n in texts if n.endswith(".esym")]
    else:
        mine = [n for n in texts if n.endswith(".epru")]
    for _ in range(r.choice([1, 1, 2])):
        n = r.choice(mine)
        lines = texts[n].decode().split("\n")
        note.append(f"{n[-20:]}: {edit(r, lines)}")
        texts[n] = "\n".join(lines).encode()
    with zipfile.ZipFile(p, "w", zipfile.ZIP_DEFLATED, compresslevel=1) as z:
        for n, d in texts.items():
            z.writestr(n, d)
    return p, note


def main():
    ours, kind = str(Path(sys.argv[1]).resolve()), os.environ.get("KIND", "v2")
    first, n = int(os.environ.get("SEED", 1)), int(os.environ.get("N", 50))
    keep = os.environ.get("KEEP")
    count = Counter()
    with tempfile.TemporaryDirectory() as t, concurrent.futures.ThreadPoolExecutor(int(os.environ.get("JOBS", 4))) as pool:
        def run(seed):
            p, note = case(seed, kind, Path(t))
            got = diff.one(p, ours, "auto")[1:]
            if keep and not got[0]:
                Path(keep).mkdir(parents=True, exist_ok=True)
                shutil.copy(p, keep)
            p.unlink()
            return (p, note, *got)
        for p, note, good, bad in pool.map(run, range(first, first + n)):
            what = "left" if good is None else "same" if good else "differ"
            count[what] += 1
            if what != "same":
                print(what, p.stem, *note, *(x[:300] for x in bad[:4]), sep="\n    ")
    print(f"{kind}: {count['same']} same, {count['differ']} differ, {count['left']} left of {n}")
    return 1 if count["differ"] else 0


if __name__ == "__main__":
    sys.exit(main())
