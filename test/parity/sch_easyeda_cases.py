#!/usr/bin/env python3
"""`sch import` of EasyEDA Standard schematics, ours against KiCad's, on edited copies of the two in KiCad's tests.

    sch_easyeda_cases.py path/to/kicad_cli

One or two lines of a sheet are changed: a number, a word, a field left out or doubled, a line left out, doubled
or swapped. SEED (1) and N (100) pick the cases, KEEP a folder for the ones that differ, JOBS (5) how many at once.
Counts as different: exit status, messages, report, library and sheets, ids by where they are used.
Left: ours says it cannot read the file, which the program then gives to KiCad.
"""
import concurrent.futures, importlib.util, json, os, random, re, shutil, sys, tempfile
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("sch_import_diff", HERE / "sch_import_diff.py")
diff = importlib.util.module_from_spec(spec)
spec.loader.exec_module(diff)
told = diff.told
# Sheets are compared one by one; of the rest of a folder every byte counts.
diff.told = lambda p: sorted((str(f.relative_to(p)), f.read_bytes()) for f in p.rglob("*") if f.is_file() and f.suffix != ".kicad_sch") if p.is_dir() else told(p)

QA = Path(os.environ.get("KICAD_QA", Path(__file__).resolve().parents[2] / ".ref/Backplane_KiCad/qa/data"))
FILES = [QA / "eeschema/io/easyeda/easy_sdr_coax_power_supply.json",
         QA / "pcbnew/plugins/easyeda/SCH_ESP32-PICO-D4 smart watch_2023-09-02.json"]


def number(r, w):
    v = int(float(w))
    return str(r.choice([0, -v, v + 100, v - 100, v + 37, 1, 2, -1, v * 10, "1.5", "x", "nan", "inf", "-300000", "1e9"]))


FLAGS = ["GND", "GNd", "GnD", "gNd", "VCC", "+5V", "Bar", "VEE", "-5V"]


def edit(r, lines):
    flags = [i for i, x in enumerate(lines) if x.startswith("F~part_netLabel_") and "netPort" not in x]
    if flags and r.random() < 0.25:
        # Power symbols of one name that look different.
        name = r.choice(["GND", "+5V", "A"])
        for i in r.sample(flags, min(len(flags), r.choice([1, 2, 5]))):
            a = lines[i].split("^^")
            a[0] = re.sub("part_netLabel_[^~]*", "part_netLabel_" + r.choice(FLAGS), a[0])
            if len(a) > 2:
                a[2] = re.sub("^[^~]*", name, a[2])
            lines[i] = "^^".join(a)
        return "flags"
    i = r.randrange(len(lines))
    how = r.choice(["field"] * 5 + ["drop", "double", "swap"])
    was = lines[i][:60]
    if how == "drop":
        del lines[i]
    elif how == "double":
        lines.insert(i, lines[i])
    elif how == "swap":
        j = r.randrange(len(lines))
        lines[i], lines[j] = lines[j], lines[i]
    else:
        a = lines[i].split("~")
        k = r.randrange(len(a))
        how = r.choice(["number"] * 3 + ["left out", "twice", "word"])
        numbers = [j for j, w in enumerate(a) if re.fullmatch(r"-?\d+(\.\d+)?", w)]
        if how == "number" and numbers:
            k = r.choice(numbers)
            a[k] = number(r, a[k])
        elif how == "left out":
            del a[k]
        elif how == "twice":
            a.insert(k, a[k])
        else:
            a[k] = r.choice(["", "abc", "${X}", "\u00b5F", "a b"])
        lines[i] = "~".join(a)
    return f"{how} {was!r}"


def shapes(x):
    if isinstance(x, dict):
        if isinstance(x.get("shape"), list) and x["shape"]:
            yield x["shape"]
        for v in x.values():
            yield from shapes(v)
    elif isinstance(x, list):
        for v in x:
            yield from shapes(v)


def case(seed, folder):
    r = random.Random(f"sch easyeda {seed}")
    design = json.loads(r.choice(FILES).read_text())
    lists = list(shapes(design))
    note = [edit(r, r.choice([x for x in lists if x])) for _ in range(r.choice([1, 1, 2]))]
    p = folder / f"{seed}.json"
    p.write_text(json.dumps(design, ensure_ascii=False))
    return p, note


def main():
    ours = str(Path(sys.argv[1]).resolve())
    first, n = int(os.environ.get("SEED", 1)), int(os.environ.get("N", 100))
    keep = os.environ.get("KEEP")
    count = Counter()
    with tempfile.TemporaryDirectory() as t, concurrent.futures.ThreadPoolExecutor(int(os.environ.get("JOBS", 5))) as pool:
        def run(seed):
            p, note = case(seed, Path(t))
            return (p, note, *diff.one(p, ours, "easyeda")[1:])
        for p, note, good, bad in pool.map(run, range(first, first + n)):
            what = "left" if good is None else "same" if good else "differ"
            count[what] += 1
            if what != "same":
                print(what, p.stem, *note, *(x[:300] for x in bad[:4]), sep="\n    ")
                if keep:
                    Path(keep).mkdir(parents=True, exist_ok=True)
                    shutil.copy(p, keep)
    print(f"{count['same']} same, {count['differ']} differ, {count['left']} left of {n}")
    return 1 if count["differ"] else 0


if __name__ == "__main__":
    sys.exit(main())
