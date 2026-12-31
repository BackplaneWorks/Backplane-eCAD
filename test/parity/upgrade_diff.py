#!/usr/bin/env python3
"""pcb/sch upgrade against kicad-cli: same exit status, output and file, and
no change at all when KiCad's writer is needed but not available, or when
KiCad would lose data and --allow-data-loss is not given.
Set KICAD_11_CLI to check the newer zone order and empty attachment omission
with a second oracle. Without it all comparisons remain against 17.4."""
import concurrent.futures, json, os, re, shutil, subprocess, sys, tempfile
from pathlib import Path

BIN = os.path.abspath(sys.argv[1])
HOME = Path.home()
ORACLE = os.environ.get("KICAD_ORACLE_CLI", str(HOME / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"))
ROOT = Path(__file__).resolve().parents[2]
QA = Path(os.environ.get("KICAD_QA", ROOT / ".ref/Backplane_KiCad/qa/data"))
WORK = Path(os.environ.get("KICAD_BOARDS") or Path.home() / "Documents/kicad-boards")
REAL = ["Quad_Power_Profiler/boards/quad_power_profiler/quad_power_profiler",
        "usb-test-board/usb-test-board", "MVAVE_FM1/boards/fm1_main/fm1_main"]

# Exercise these writers even when the corpus sampling positions change.
TARGETS = {QA / name for name in ("pcbnew/padstacks_complex.kicad_pcb", "pcbnew/issue24175/issue24175.kicad_pcb", "pcbnew/issue24649.kicad_pcb",
           "pcbnew/api_kitchen_sink.kicad_pcb", "pcbnew/issue24772/fw16_MCIO8i.kicad_pcb",
           "downgrade/golden/current/modern_metadata.kicad_pcb", "pcbnew/issue14549.kicad_pcb",
           "downgrade/regressions/incomplete_hierarchy/broken.kicad_sch")}
# The native writer keeps two pin properties discarded by KiCad on this sheet.
PRESERVED = QA / "eeschema/api_kitchen_sink.kicad_sch"


def version(path):
    m = re.search(rb"\(version\s+\"?(\d+)", path.read_bytes()[:400])
    return int(m[1]) if m else 0


def cases():
    out = [WORK / f"{r}.kicad_{k}" for r in REAL for k in ("pcb", "sch")]
    for f in out:
        if not f.exists(): print(f"not here, left out: {f}")
    out = [f for f in out if f.exists()]
    # One file of every format version KiCad keeps for its own tests.
    for kind in ("pcb", "sch"):
        seen = {}
        for f in sorted(QA.rglob(f"*.kicad_{kind}"), key=lambda f: f.stat().st_size):
            seen.setdefault(version(f), f)
        out += seen.values()
    # A spread of the boards KiCad 6 to 10 and the builds between saved, which
    # upgrade without KiCad.
    for first, last in ((20210722, 20211014), (20211015, 20221018), (20221019, 20240108), (20240109, 20241228), (20241229, 20241229), (20241230, 20260205), (20260206, 20260206), (20260207, 99999999)):
        boards = sorted(f for f in QA.rglob("*.kicad_pcb") if f.stat().st_size < 1_000_000 and first <= version(f) <= last)
        out += [f for f in boards[::4] if f not in out]
    sheets = sorted(f for f in QA.rglob("*.kicad_sch") if f.stat().st_size < 1_000_000 and version(f) >= 20200512)
    out += sheets[::4]
    out += sorted(f for f in TARGETS if f.exists())
    return [f for f in dict.fromkeys(out) if f != PRESERVED]


def run(cli, src, folder, env, flags=()):
    folder.mkdir()
    f = folder / src.name
    shutil.copy(src, f)
    kind = src.suffix[-3:]
    # Places in a schematic name the project beside it: have one every other time.
    if kind == "sch" and int(re.match(r"\d+", folder.name)[0]) % 2: f.with_suffix(".kicad_pro").write_text("{}\n")
    r = subprocess.run([cli, kind, "upgrade", *flags, src.name], cwd=folder, env=env, capture_output=True, text=True)
    # KiCad gives items without a UUID a random one and sorts by it, so two of
    # its own runs differ in those UUIDs and in line order.
    text = re.sub(rb"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}", b"UUID", f.read_bytes()).split(b"\n")
    if src not in TARGETS: text.sort()
    err = re.sub(r"(?m)^\d\d:\d\d:\d\d( [AP]M)?: ", "", r.stderr)
    return r.returncode, r.stdout, err, text, f.read_bytes()


LOSS = "--allow-data-loss"


def check_loss(src, folder, env, want, linked, alone):
    """Where KiCad loses data ours refuses, also with KiCad at hand and with --force. With the option it does as KiCad does."""
    was, kind = src.read_bytes(), src.suffix[-3:]
    bad = [f"changed or not refused {n}" for n, r in (("with KiCad", linked), ("alone", alone)) if r[0] != 2 or r[4] != was or r[1]]
    if linked[2] != alone[2]: bad.append("other words with KiCad")
    folder.mkdir()
    # Something in KiCad's place that leaves a mark when it is called.
    fake = folder / "fake"
    fake.write_text(f"#!/bin/sh\ntouch {folder}/called\n"); fake.chmod(0o755)
    f = folder / src.name
    for flags in (["--force", f.name], [f.name, "--force"], [f.name]):
        shutil.copy(src, f)
        r = subprocess.run([BIN, kind, "upgrade", *flags], cwd=folder, env=env | {"BLOOD_KICAD_BRIDGE": str(fake)}, capture_output=True)
        if r.returncode != 2 or f.read_bytes() != was or (folder / "called").exists(): bad.append(f"not refused: {flags}")
    f.unlink()
    lossy = run(BIN, src, folder / folder.name, env | {"BLOOD_KICAD_NO_BRIDGE": "1"}, [LOSS])
    if lossy[:2] != want[:2] or lossy[3] != want[3]: bad.append(f"{LOSS} gives another result: {lossy[0]}")
    if "as in KiCad" not in lossy[2]: bad.append("losses not named")
    return src, True, bad, lossy[4] != was


ZONE = re.compile(rb"(?ms)^\t\(zone\n.*?^\t\)$")
EMPTY_FILES = re.compile(rb"(?m)^\t+\(embedded_files\)\n")
UUID = re.compile(rb"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}")


def follows_11(reference, actual, folder, *, random_ids=False):
    """Keep 17.4's entire zone records. Only 11 decides their order."""
    cli = os.environ.get("KICAD_11_CLI")
    if not cli or reference.suffix != ".kicad_pcb":
        return False
    expected = reference.read_bytes()
    if random_ids:
        expected, actual = (UUID.sub(b"UUID", data) for data in (expected, actual))
    if sorted(ZONE.findall(expected)) != sorted(ZONE.findall(actual)):
        return False
    if ZONE.sub(b"ZONE", EMPTY_FILES.sub(b"", expected)) != ZONE.sub(b"ZONE", actual):
        return False
    folder.mkdir()
    copy = folder / reference.name
    shutil.copyfile(reference, copy)
    subprocess.run([cli, "pcb", "upgrade", "--force", copy], capture_output=True, check=True)
    latest = copy.read_bytes()
    if EMPTY_FILES.search(latest):
        return False
    if random_ids:
        latest = UUID.sub(b"UUID", latest)
    # KiCad 11 omits fill settings on keepouts. Identify zones by their
    # layer, net, UUID when present, and complete outline coordinates.
    def keys(board):
        return [tuple(re.findall(rb"(?m)^\t+\((?:net|layers?|name|priority|uuid|xy) .*?$", z))
                for z in ZONE.findall(board)]
    order = keys(latest)
    return len(set(order)) == len(order) and keys(actual) == order


def check(args):
    i, src, tmp = args
    base = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")}
    want = run(ORACLE, src, tmp / f"{i}o", base)
    linked = run(BIN, src, tmp / f"{i}b", base | {"BLOOD_KICAD_BRIDGE": ORACLE})
    alone = run(BIN, src, tmp / f"{i}n", base | {"BLOOD_KICAD_NO_BRIDGE": "1"})
    if LOSS in alone[2]: return check_loss(src, tmp / f"{i}l", base, want, linked, alone)
    bad = [n for n, a, b in zip(("status", "stdout", "stderr", "file"), want, linked) if a != b]
    if bad == ["file"] and not want[0] and alone[:4] == linked[:4]:
        if follows_11(tmp / f"{i}o" / src.name, alone[4], tmp / f"{i}latest", random_ids=True):
            print(f"{src.name}: KiCad 11 serialization verified")
            return src, True, [], alone[4] != src.read_bytes()
    untouched = alone[4] == src.read_bytes()
    if not untouched and alone[0]: bad.append("failed upgrade changed the input")
    # Exit 2 is what we leave to KiCad. Anything else, a refusal too, is our own answer and must be the same.
    native = alone[0] != 2
    if native and want[:3] != alone[:3] or native and want[3] != alone[3]: bad.append("native result differs")
    if not native and src in TARGETS: bad.append("requires bridge")
    return src, native, bad, native and not untouched


def check_force(args):
    """--force writes a file again that KiCad has just written: both programs from the same bytes."""
    i, src, tmp = args
    env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")}
    env["BLOOD_KICAD_NO_BRIDGE"] = "1"
    kind = src.suffix[-3:]
    out = []
    for side in "ob":
        folder = tmp / f"{i}f{side}"
        folder.mkdir()
        out.append(folder / src.name)
    shutil.copy(src, out[0])
    if subprocess.run([ORACLE, kind, "upgrade", "--force", out[0]], env=env, capture_output=True).returncode: return src, True, [], False
    shutil.copy(out[0], out[1])
    before = out[0].read_bytes()
    said = [subprocess.run([cli, kind, "upgrade", *flags], env=env, capture_output=True, text=True)
            for cli, flags in ((ORACLE, ["--force", out[0]]), (BIN, ["--force", out[1]] if i % 2 else [out[1], "--force"]))]
    after = [f.read_bytes() for f in out]
    # Left to KiCad, as in check().
    if said[1].returncode == 2 and after[1] == before and src not in TARGETS and LOSS not in said[1].stderr: return src, False, [], False
    # KiCad changes a few of its own files every time.
    steady = after[0] == before
    bad = [] if (said[0].returncode, said[0].stdout) == (said[1].returncode, said[1].stdout) else [f"--force: {said[1].stderr.strip()}"]
    if steady and after[0] != after[1]: bad.append("--force writes another file")
    # Even when other parts of the file change on each save, teardrops
    # have no random IDs and must follow KiCad's outline order.
    if not steady and b"(teardrop\n" in before:
        def drops(data):
            return [z for z in re.findall(rb"(?ms)^\t\(zone\n.*?^\t\)$", data) if b"(teardrop\n" in z]
        if drops(after[0]) != drops(after[1]): bad.append("--force teardrops differ")
    if bad in (["--force writes another file"], ["--force teardrops differ"]):
        if follows_11(out[0], after[1], tmp / f"{i}flatest"):
            print(f"{src.name}: KiCad 11 forced zone order verified")
            bad.clear()
    return src, True, bad, False


def check_preserved(tmp):
    """Account for every extra line and require both pin properties to survive."""
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
    want = run(ORACLE, PRESERVED, tmp / "0pins-o", env)
    got = run(BIN, PRESERVED, tmp / "0pins-n", env)
    pins = [b'\t\t\t(custom_property "AnotherPinProp" "4")',
            b'\t\t\t(custom_property "MyPinProp" "APinVal")']
    if got[0] or got[:3] != want[:3] or got[3] != sorted(want[3] + pins):
        sys.exit("Unexpected schematic pin property difference")
    print("Schematic preserves two custom pin properties KiCad drops. Other lines match.")


def check_aliases(tmp):
    """A bus alias is lost unless the sheet's own project holds it or has a table of its own. Without a project of its
    own, that goes for each project beside it whose sheets lead to it. Others do not count."""
    head = '(kicad_sch (version 20250114) (generator "eeschema") (uuid "%d0000000-0000-0000-0000-000000000000") (paper "A4") (lib_symbols) %s)'
    alias = '(bus_alias "DATA" (members "D0" "D1"))'
    sheet = '(sheet (at 10 10) (size 20 20) (uuid "20000000-0000-0000-0000-00000000000%d") (property "Sheetname" "s" (at 10 9 0)) (property "Sheetfile" "%s" (at 10 31 0)))'
    def project(version, table): return json.dumps({"meta": {"version": version}, "schematic": {"meta": {"version": 1}, **table}})
    kinds = {"none": None, "bare": "{}", "old": project(1, {}), "empty": project(4, {"bus_aliases": {}}),
             "same": project(4, {"bus_aliases": {"DATA": ["D0", "D1"]}}), "torn": "{"}
    holds = ("empty", "same")
    cases = []
    for a in kinds:
        for b in kinds:
            # Beside B, which has nothing to do with the sheet, or below it.
            cases.append(({"S": a, "B": b}, {}, a not in holds))
            if a == "none": cases.append(({"B": b}, {"B": ["S"]}, b not in holds))
            # Two parents, in both orders of their names, and a sheet between.
            if "none" not in (a, b): cases.append(({"A": a, "B": b}, {"A": ["S"], "B": ["M"], "M": ["S"]}, not (a in holds and b in holds)))
    def one(args):
        i, (projects, trees, lost) = args
        said = []
        for side, cli, flags in (("k", ORACLE, []), ("r", BIN, []), ("l", BIN, [LOSS])):
            d = tmp / f"alias{i}{side}"; d.mkdir()
            (d / "S.kicad_sch").write_text(head % (1, alias))
            for n, (name, subs) in enumerate(trees.items()):
                (d / f"{name}.kicad_sch").write_text(head % (n + 2, " ".join(sheet % (k, f"{x}.kicad_sch") for k, x in enumerate(subs))))
            for name, text in projects.items():
                if kinds[text] is not None: (d / f"{name}.kicad_pro").write_text(kinds[text])
            r = subprocess.run([cli, "sch", "upgrade", *flags, "S.kicad_sch"], cwd=d, env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"), capture_output=True, text=True)
            said.append((r.returncode, (d / "S.kicad_sch").read_text(), r.stderr))
        k, r, l = said
        bad = []
        if lost and (r[0] != 2 or alias not in r[1] or LOSS not in r[2]): bad.append("lost without a word")
        if not lost and r[:2] != k[:2]: bad.append("not as KiCad")
        if l[:2] != k[:2] or ("DATA" in l[2]) != lost: bad.append(f"not as KiCad with {LOSS}")
        return [f"FAIL aliases {projects} {trees}: {', '.join(bad)}"] if bad else []
    with concurrent.futures.ThreadPoolExecutor(min(8, os.cpu_count() or 1)) as pool: bad = sum(pool.map(one, enumerate(cases)), [])
    print(*bad, f"Bus aliases beside projects: {len(cases) - len(bad)}/{len(cases)} as they should be.", sep="\n")
    return bool(bad)


def main():
    if not QA.is_dir(): sys.exit(f"missing KiCad test files: {QA}")
    with tempfile.TemporaryDirectory(prefix="upgrade-", dir=os.environ.get("BP_TMP")) as t:
        if PRESERVED.exists(): check_preserved(Path(t))
        lost = check_aliases(Path(t))
        work = [(i, f, Path(t)) for i, f in enumerate(cases())]
        with concurrent.futures.ThreadPoolExecutor(min(8, os.cpu_count() or 1)) as pool:
            results = list(pool.map(check, work))
            again = work[::4]
            again += [w for w in work if w not in again and (w[1] in TARGETS
                      or w[1].suffix == ".kicad_pcb" and b"(teardrop\n" in w[1].read_bytes())]
            forced = list(pool.map(check_force, again))
    for src, _, why, _ in forced:
        if why: print(f"FAIL {src}: {', '.join(why)}")
    bad = [r for r in results if r[2]]
    for src, _, why, _ in bad: print(f"FAIL {src}: {', '.join(why)}")
    native = sum(r[1] for r in results)
    migrated = sum(r[3] for r in results)
    print(f"upgrade: {len(results) - len(bad)}/{len(results)} match kicad-cli ({native} natively including {migrated} migrations, {len(results) - native} through the bridge), {sum(not r[2] for r in forced)}/{len(forced)} with --force ({sum(not r[1] for r in forced)} left to KiCad)")
    sys.exit(lost or bool(bad) or any(r[2] for r in forced) or migrated < 15)


main()
