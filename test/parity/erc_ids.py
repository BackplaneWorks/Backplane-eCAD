#!/usr/bin/env python3
"""erc_ids.py CLI SCHEMATIC.kicad_sch ...: the uuids in the JSON report of `sch erc` against KiCad 17.4. One saved in a file must be the same; for an
item saved without one KiCad draws a new uuid at each start, and ours must be a uuid too, no saved one, and tell apart what KiCad tells apart.
Uses the reference CLI's stock libraries unless KICAD_RUNTIME or KICAD_STOCK_DATA_HOME is set."""
import collections, glob, json, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

from erc_diff import DEFAULT_ORACLE, make_env

KICAD = os.environ.get("KICAD_CLI") or DEFAULT_ORACLE
ENV = make_env(shutil.which(KICAD) or KICAD)
# A standalone Blood build defaults to /usr, whose Device pins can differ
# from the reference installation. Keep intentional library overrides.
if "KICAD_STOCK_DATA_HOME" in os.environ:
    ENV["KICAD_STOCK_DATA_HOME"] = os.environ["KICAD_STOCK_DATA_HOME"]
elif "KICAD_RUNTIME" in os.environ:
    ENV.pop("KICAD_STOCK_DATA_HOME", None)
UUID = re.compile(r"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}")


def found(exe, path, out):
    subprocess.run([exe, "sch", "erc", "--severity-all", "--format", "json", "-o", out, path], env=ENV, capture_output=True, timeout=300)
    if not os.path.exists(out): return None, None
    with open(out) as f: d = json.load(f)
    rows = collections.defaultdict(list)
    for s in d["sheets"]:
        for v in s["violations"]:
            for n, i in enumerate(v["items"]): rows[s["path"], v["type"], n, len(v["items"]), i["description"], i["pos"]["x"], i["pos"]["y"]].append(i["uuid"])
    return [s["uuid_path"] for s in d["sheets"]], rows


def compare(kp, k, op, o, saved):
    """Each generated UUID must occur in the same multiset of rows as its counterpart.

    >>> a, b, x, y = [str(n) * 8 + "-0000-4000-8000-000000000000" for n in range(4)]
    >>> def check(ids, other=x):
    ...     return compare(["/" + a], {"tie": [a, b]}, ["/" + other], {"tie": ids}, set())
    >>> check([y, x])
    []
    >>> all(check(ids) for ids in ([x, x], [x, "~p0"], [x, ""]))
    True
    >>> bool(check([x, y], b))
    True
    >>> bool(compare([], {"tie": [a, b]}, [], {"tie": [x, y]}, {a}))
    True
    """
    odd = []
    if len(kp) != len(op): odd.append(f"{len(kp)} sheets, ours {len(op)}")
    groups = []
    for i, (left, right) in enumerate(zip(kp, op)):
        if left.count("/") != right.count("/"): odd.append(f"path {left}, ours {right}")
        for j, (a, b) in enumerate(zip(left.split("/"), right.split("/"))):
            groups.append((("path", i, j), [a], [b]))
    for key in dict.fromkeys([*k, *o]):
        left, right = k.get(key, []), o.get(key, [])
        if len(left) != len(right): odd.append(f"{key}: {len(left)}, ours {len(right)}")
        groups.append((key, left, right))

    def signatures(side):
        uses = collections.defaultdict(list)
        for index, group in enumerate(groups):
            for uid in group[side]:
                if uid != "" and (not isinstance(uid, str) or not UUID.fullmatch(uid)):
                    odd.append(f"{group[0]}: invalid uuid {uid!r} in {'KiCad' if side == 1 else 'Blood'}")
                    continue
                uses[uid].append(index)
        # Keep saved IDs and path separators literal. Count distinct generated
        # IDs with identical uses so that ties need no arbitrary pairing.
        return collections.Counter((uid if not uid or uid in saved else None, tuple(rows))
                                   for uid, rows in uses.items())

    expected, actual = signatures(1), signatures(2)
    for uid, rows in (expected - actual) | (actual - expected):
        label = uid if uid is not None else "generated"
        odd.append(f"{groups[rows[0]][0]}: {label} ({len(rows)} uses), "
                   f"{expected[uid, rows]} ids, ours {actual[uid, rows]}")
    return odd


def one(job):
    n, path = job
    (kp, k), (op, o) = (found(exe, path, f"{WORK}/{who}{n}.json") for who, exe in (("K", KICAD), ("O", OURS)))
    if k is None or o is None: return path, None if k is o else ["one of the two makes no report"]
    saved = set()
    for f in glob.glob(os.path.dirname(os.path.abspath(path)) + "/**/*.kicad_sch", recursive=True):
        with open(f, errors="replace") as g: saved |= {m[0] for m in UUID.finditer(g.read().lower())}
    return path, compare(kp, k, op, o, saved)


if __name__ == "__main__":
    OURS = os.path.abspath(sys.argv[1])
    WORK = tempfile.mkdtemp(prefix="erc-ids.", dir=os.environ.get("BP_TMP"))
    total = bad = skipped = 0
    with ThreadPoolExecutor(int(os.environ.get("J", "6"))) as pool:
        for path, odd in pool.map(one, enumerate(sys.argv[2:])):
            if odd is None:
                skipped += 1
                continue
            total += 1
            if odd: bad += 1; print("DIFF", os.path.basename(path), len(odd), "|", " || ".join(odd[:3])[:500])
    print(f"{total - bad} of {total} the same")
    if skipped: print(f"{skipped} skipped (neither produced a report)")
    shutil.rmtree(WORK, True)
    sys.exit(bad > 0)
