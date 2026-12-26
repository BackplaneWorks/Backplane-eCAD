#!/usr/bin/env python3
"""Altium projects whose sheets are drawn several times, at any depth, against what KiCad's editor makes of them.

    sch_altium_channels.py BIN [--first N] [--count N] [--runs N]

KiCad numbers such sheets in the order of random ids, so its own result changes from run to run. Compared are the places
of every sheet with their numbers counted from the lowest of their group, the suffixes, every reference at every place
and the setting; the number at the end of a suffix (_CH1_2) counts as any number. A project is the same if one of KiCad's
runs gives what ours does. Needs the shim of sch_altium_project_cases.py (ALT_SHIM, ALT_AT), which that script builds."""
import concurrent.futures as cf, os, random, re, subprocess, sys, tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import sch_import_diff as sheets_of
from sch_altium_project_cases import SHIM


HEAD = '|HEADER=Protel for Windows - Schematic Capture Ascii File Version 5.0|WEIGHT=20'
def sheet(r, k, shows):
    rows = ["|RECORD=31|FontIdCount=1|Size1=10|FontName1=Arial|SheetStyle=0"]
    n = 0
    def add(t):
        rows.append(t)
        return len(rows) - 1
    for j, name in enumerate(shows):
        own = add(f"|RECORD=15|OwnerPartId=-1|Location.X={100 + 200 * j}|Location.Y=700|XSize=100|YSize=100|Color=128|AreaColor=11599871|IsSolid=T|UniqueID=BOX{k}{j}AAA")
        if r.random() < .7: add(f"|RECORD=32|OwnerIndex={own}|OwnerPartId=-1|Location.X={100 + 200 * j}|Location.Y=705|Text=U_{name}{j if r.random() < .5 else ''}")
        add(f"|RECORD=33|OwnerIndex={own}|OwnerPartId=-1|Location.X={100 + 200 * j}|Location.Y=590|Text={name}.SchDoc")
        add(f"|RECORD=16|OwnerIndex={own}|OwnerPartId=-1|DistanceFromTop=3|Side=1|Name=SIG{r.randint(0, 2)}|IOType={r.randint(0, 3)}")
    for j in range(r.randint(1, 4)):
        x, y = 100 + 100 * j, 300
        own = add(f"|RECORD=1|LibReference=RES|PartCount=2|DisplayModeCount=1|OwnerPartId=-1|Location.X={x}|Location.Y={y}|CurrentPartId=1|DesignItemId=RES|UniqueID=P{k}{j}AAAAA")
        add(f"|RECORD=2|OwnerIndex={own}|OwnerPartId=1|FormalType=1|Electrical=4|PinConglomerate=34|PinLength=20|Location.X={x}|Location.Y={y}|Name=A|Designator=1")
        add(f"|RECORD=14|OwnerIndex={own}|OwnerPartId=1|Location.X={x}|Location.Y={y - 10}|Corner.X={x + 40}|Corner.Y={y + 10}|LineWidth=1|Color=128")
        add(f"|RECORD=34|OwnerIndex={own}|OwnerPartId=-1|Location.X={x}|Location.Y={y + 12}|FontID=1|Text={r.choice(['R', 'C', 'U'])}{r.choice(['?', k * 10 + j, k * 10 + j])}|Name=Designator")
        add(f"|RECORD=27|OwnerPartId=-1|LineWidth=1|LocationCount=2|X1={x - 20}|Y1={y}|X2={x - 60}|Y2={y}")
    for j in range(r.randint(0, 3)):
        add(f"|RECORD=18|OwnerPartId=-1|Style=3|IOType={r.randint(0, 3)}|Alignment=1|Width=50|Height=10|Location.X={100 + j * 100}|Location.Y=200|Name=SIG{j}")
    for j in range(r.randint(0, 2)):
        add(f"|RECORD=17|OwnerPartId=-1|Style=4|ShowNetName=T|Location.X={100 + j * 100}|Location.Y=300|Orientation=3|Text=GND")
    if r.random() < .4: add(f"|RECORD=41|OwnerPartId=-1|Location.X=0|Location.Y=0|Text={r.randint(1, 9)}|Name=SheetNumber")
    return "\r\n".join([HEAD] + rows) + "\r\n"


def project(seed, folder):
    r = random.Random(seed)
    names = [f"{r.choice('abcxyz')}{i}" for i in range(r.randint(3, 6))]
    order = names[:]
    r.shuffle(order)  # each shows only later ones, so there is no circle
    for i, name in enumerate(order):
        shows = [x for x in order[i + 1:] if r.random() < .4][:3]
        if shows and r.random() < .6:
            shows += [r.choice(shows) for _ in range(r.randint(1, 2))]
        (folder / f"{name}.SchDoc").write_text(sheet(r, i, shows))
    prj = folder / "x.PrjPcb"
    prj.write_text("[Design]\r\nVersion=1.0\r\n")
    return prj, sorted(map(str, folder.glob("*.SchDoc")))


def blocks(text, head):
    return [m[1] for m in re.finditer(r"\n\t\(" + head + r"\n(.*?)\n\t\)", text, re.S)]


def field(block, name):
    m = re.search(f'"{name}" "([^"]*)"', block)
    return m[1] if m else None


def told(folder):
    """What the files say, with names for ids and without what depends on the order of random ids."""
    texts = {p.name: p.read_text() for p in sorted(folder.glob("*.kicad_sch"))}
    names, low, pages, out = {}, {}, [], []
    for f, s in texts.items():
        names[re.search(r'^\s*\(uuid "([^"]+)"\)', s, re.M)[1]] = f
        for b in blocks(s, "sheet"):
            names[re.search(r'\(uuid "([^"]+)"', b)[1]] = field(b, "Sheetname")
    way = lambda p: "/".join(names.get(x, "?") for x in p.split("/") if x)
    for f, s in texts.items():
        for b in blocks(s, "sheet"):
            suffix = field(b, "Reference Suffix")
            out.append(f"{f} {field(b, 'Sheetname')} suffix {suffix}")
            for p, n in re.findall(r'\(path "([^"]*)"\s*\(page "([^"]*)"', b):
                key = (way(p), field(b, "Sheetfile"))
                pages.append((key, field(b, "Sheetname"), n))
                if suffix and n.isdigit():
                    low[key] = min(low.get(key, 1 << 30), int(n))
        for b in blocks(s, "symbol"):
            at = re.search(r"\(at ([^)]*)", b)[1]
            out += [f"{f} part {at} {way(p)} {n}" for p, n in re.findall(r'\(path "([^"]*)"\s*\(reference "([^"]*)"', b)]
    out += [f"{key} {name} page {int(n) - low[key] if key in low and n.isdigit() else n!r}" for key, name, n in pages]
    out += [f"setting {re.findall(r'.reused_sheet_suffixes.: *([a-z]+)', p.read_text())}" for p in folder.glob("*.kicad_pro")]
    return sorted(re.sub(r"_[0-9]+(?=_|$)", "_N", x) for x in out)


def one(job):
    ours, seed, runs = job
    base = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", KICAD_RUNTIME=str(Path(sheets_of.ORACLE).parent.parent))
    with tempfile.TemporaryDirectory(prefix="altch-") as t:
        made = Path(t, "in")
        made.mkdir()
        prj, files = project(seed, made)

        def run(name, command, env):
            to = Path(t, name)
            to.mkdir()
            r = subprocess.run([*command, "-o", str(to / "p.kicad_pro")], capture_output=True, text=True, errors="replace", env=env, timeout=120)
            return r, told(to) if r.returncode == 0 else [f"exit {r.returncode}"]

        r, mine = run("ours", [ours, "import", "--altium-project", str(prj), *files], base)
        if r.returncode in (2, 254):
            return seed, None
        env = dict(base, ALT_AT=os.environ.get("ALT_AT", "0000000000965390"), ALT_PRJ=str(prj), ALT_SCH=":".join(files), LD_PRELOAD=str(SHIM))
        for k in range(runs):
            r, his = run(f"k{k}", [sheets_of.ORACLE, "import", files[0]], env)
            if "shim: 1 slots" not in r.stderr:
                return seed, ["the shim did not take hold"]
            if his == mine:
                return seed, []
        return seed, [f"KiCad {x}" for x in his if x not in mine][:4] + [f"ours  {x}" for x in mine if x not in his][:4] or ["the same lines, not as often"]


def main():
    args = sys.argv[1:]
    take = lambda name, usual: (args.pop(args.index(name) + 1), args.remove(name))[0] if name in args else usual
    first, count, runs = int(take("--first", 1000)), int(take("--count", 45)), int(take("--runs", 8))
    sums = {"same": 0, "differ": 0, "left to KiCad": 0}
    with cf.ThreadPoolExecutor(int(os.environ.get("SURVEY_JOBS", 4))) as pool:
        for seed, bad in pool.map(one, [(args[0], first + k, runs) for k in range(count)]):
            sums["left to KiCad" if bad is None else "differ" if bad else "same"] += 1
            for b in bad or []:
                print(f"{seed}: {b[:300]}")
    print(sums)


if __name__ == "__main__":
    main()
