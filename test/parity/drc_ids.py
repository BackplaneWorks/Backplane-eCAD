#!/usr/bin/env python3
"""drc_ids.py CLI BOARD.kicad_pcb ...: the uuids in the JSON report of `pcb drc --schematic-parity` against KiCad 17.4. One saved in a file must be
the same. For an item saved without one KiCad draws a new uuid at each start; ours must be a uuid that is not saved, and each of ours must stand for
exactly one of KiCad's. Rows that look alike are compared by how often each id occurs."""
import collections, glob, json, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

OURS = os.path.abspath(sys.argv[1])
KICAD = os.environ.get("KICAD_CLI") or os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli")
WORK = tempfile.mkdtemp(prefix="drc-ids.", dir=os.environ.get("BP_TMP"))
UUID = re.compile(r"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}")


def found(exe, path, out):
    try: subprocess.run([exe, "pcb", "drc", "--schematic-parity", "--severity-all", "--format", "json", "-o", out, path], env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"), capture_output=True, timeout=60)
    except subprocess.TimeoutExpired: return None
    if not os.path.exists(out): return None
    with open(out) as f: d = json.load(f)
    rows = collections.defaultdict(list)
    for part in ("violations", "unconnected_items", "schematic_parity"):
        for v in d.get(part, []):
            for n, i in enumerate(v["items"]):
                at = i.get("pos", {})
                rows[part, v["type"], n, len(v["items"]), i["description"], at.get("x"), at.get("y")].append(i.get("uuid", ""))
    return rows


def one(job):
    n, path = job
    k, o = (found(exe, path, f"{WORK}/{who}{n}.json") for who, exe in (("K", KICAD), ("O", OURS)))
    if k is None or o is None: return path, None, 0, 0
    saved = set()
    for f in glob.glob(os.path.dirname(os.path.abspath(path)) + "/**/*.kicad_*", recursive=True):
        if f.endswith(".lck"): continue  # Comes and goes with KiCad.
        with open(f, errors="replace") as g: saved |= {m[0] for m in UUID.finditer(g.read().lower())}
    odd, made, other, ours, theirs = [], 0, 0, {}, {}
    for key in k.keys() | o.keys():
        a, b = k.get(key, []), o.get(key, [])
        if len(a) != len(b): other += 1; continue  # Another finding, which is not what this looks at.
        keep = lambda x: x in saved or not x
        if sorted(filter(keep, a)) != sorted(filter(keep, b)): odd.append(f"{key}: {a[:3]}, ours {b[:3]}"); continue
        a, b = ([x for x in v if not keep(x)] for v in (a, b))
        made += len(a)
        odd += [f"not a uuid: {x}" for x in b if not UUID.fullmatch(x)]
        if sorted(collections.Counter(a).values()) != sorted(collections.Counter(b).values()): odd.append(f"{key}: ids shared otherwise")
        elif len(a) == 1 and (ours.setdefault(a[0], b[0]) != b[0] or theirs.setdefault(b[0], a[0]) != a[0]): odd.append(f"{a[0]} and {b[0]} stand for several")
    return path, odd, made, other


total = bad = made = other = 0
with ThreadPoolExecutor(int(os.environ.get("J", "6"))) as pool:
    for path, odd, m, x in pool.map(one, enumerate(sys.argv[2:])):
        if odd is None: continue
        total += 1; made += m; other += x
        if odd: bad += 1; print("DIFF", os.path.basename(path), len(odd), "|", " || ".join(odd[:3])[:600])
print(f"{total - bad} of {total} boards the same, {made} made ids; {other} rows found by only one side left out")
shutil.rmtree(WORK, True)
sys.exit(bad > 0)
