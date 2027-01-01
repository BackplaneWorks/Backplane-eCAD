#!/usr/bin/env python3
"""Bus aliases of sheets beside those of the project: netlist, ERC, upgrade and downgrade against kicad-cli.

    bus_alias_cases.py BIN [--show N]

A project that has a `schematic.bus_aliases` object makes KiCad pass over the aliases in its sheets. An empty one does so only
from version 4 of the project file on. Every case is tried with both versions, and with sheets of an old and a newer format.
Where no project holds a sheet's aliases, KiCad's upgrade loses them; ours refuses that, which is counted apart, and has to
do the same with --allow-data-loss. Two sheets may mean different things by one alias. Each case is a root and one sheet below it, joined by the bus `MPU{DATA}`, with a connector on both sides."""
import concurrent.futures as cf, json, os, re, subprocess, sys, tempfile
from pathlib import Path

ORACLE = os.environ.get("KICAD_ORACLE_CLI", str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"))
ALIAS = r'\(bus_alias\s+"[^"]*"\s+\(members[^)]*\)'
NONE = object()
# What the project says, the aliases of the root, those of the sheet.
D = ("DATA", ["D0", "D1"])
CASES = {
    "sheet only, project empty": ({}, [D], []),
    "sheet only, project silent": (NONE, [D], []),
    "sheet only, project has another": ({"CLK": ["C0", "C1"]}, [D], []),
    "sheet only, project null": (None, [D], []),
    "sheet only, project a list": ([], [D], []),
    "child only, project empty": ({}, [], [D]),
    "child only, project silent": (NONE, [], [D]),
    "both differ": ({"DATA": ["D0", "X1"]}, [("DATA", ["X0", "D1"])], []),
    "project only": ({"DATA": ["D0", "D1"]}, [], []),
    "two sheets differ, project silent": (NONE, [("DATA", ["D0", "X1"])], [D]),
    "two sheets differ the other way": (NONE, [D], [("DATA", ["D0", "X1"])]),
    "two sheets differ, others between": (NONE, [("DATA", ["D0", "X1"]), ("CTL", ["RD", "WR"])], [("B", ["X"]), D]),
    "two sheets differ and agree": (NONE, [("DATA", ["D0", "X1"]), D, ("CTL", ["RD"])], [("DATA", ["D0", "X1"])]),
    "two meanings in one sheet": (NONE, [("DATA", ["D0", "X1"]), D], []),
    "two sheets differ, project has them": ({"DATA": ["D0", "D1"]}, [("DATA", ["D0", "X1"])], [("DATA", ["X0", "D1"])]),
    "spaces in the project": ({" DATA ": [" D0", "D1 ", " "]}, [], []),
    "members not text": ({"DATA": ["D0", 7, "D1", None]}, [], []),
    "alias not a list": ({"DATA": "D0"}, [D], []),
    "alias without members": ({"DATA": []}, [D], []),
}


def ident(n):
    return f"00000000-0000-4000-8000-{n:012d}"


def sheet(aliases, own, below, old):
    base = 100 if below else 0
    out = [f'(kicad_sch (version {20230121 if old else 20260101}) (generator "eeschema") (uuid "{ident(own)}") (paper "A4")', LIB]
    for name, members in aliases:
        out.append(f'(bus_alias "{name}" (members {" ".join(json.dumps(m) for m in members)}))')
    for k in range(2):
        y = 50.8 + 5.08 * k
        out.append(f'(symbol (lib_id "x:P") (at 25.4 {y} 0) (unit 1) (in_bom yes) (on_board yes) (dnp no) (uuid "{ident(base + 10 + k)}")'
                   f' (property "Reference" "J{base + k + 1}" (at 25.4 {y - 2.54} 0)) (property "Value" "P" (at 25.4 {y + 2.54} 0))'
                   f' (property "Footprint" "" (at 0 0 0)) (property "Datasheet" "" (at 0 0 0)) (pin "1" (uuid "{ident(base + 20 + k)}"))'
                   f' (instances (project "p" (path "/{ident(1)}{"" if not below else "/" + ident(3)}" (reference "J{base + k + 1}") (unit 1)))))')
        out.append(f'(wire (pts (xy 30.48 {y}) (xy 48.26 {y})) (stroke (width 0) (type default)) (uuid "{ident(base + 30 + k)}"))')
        out.append(f'(label "MPU.D{k}" (at 33.02 {y} 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "{ident(base + 40 + k)}"))')
        out.append(f'(bus_entry (at 48.26 {y}) (size 2.54 2.54) (stroke (width 0) (type default)) (uuid "{ident(base + 50 + k)}"))')
    out.append(f'(bus (pts (xy 50.8 45.72) (xy 50.8 66.04)) (stroke (width 0) (type default)) (uuid "{ident(base + 60)}"))')
    out.append(f'(bus (pts (xy 50.8 45.72) (xy 76.2 45.72)) (stroke (width 0) (type default)) (uuid "{ident(base + 61)}"))')
    if below:
        out.append(f'(hierarchical_label "MPU{{DATA}}" (shape bidirectional) (at 76.2 45.72 0) (effects (font (size 1.27 1.27)) (justify left)) (uuid "{ident(base + 62)}"))')
    else:
        out.append(f'(label "MPU{{DATA}}" (at 55.88 45.72 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "{ident(62)}"))')
        out.append(f'(sheet (at 76.2 40.64) (size 25.4 12.7) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{ident(3)}")'
                   ' (property "Sheetname" "sub" (at 76.2 40 0)) (property "Sheetfile" "sub.kicad_sch" (at 76.2 54 0))'
                   f' (pin "MPU{{DATA}}" bidirectional (at 76.2 45.72 180) (effects (font (size 1.27 1.27)) (justify left)) (uuid "{ident(63)}"))'
                   f' (instances (project "p" (path "/{ident(1)}" (page "2")))))')
        out.append('(sheet_instances (path "/" (page "1")))')
    return "\n".join(out) + ")\n"


LIB = ('(lib_symbols (symbol "x:P" (pin_names (offset 1.016)) (in_bom yes) (on_board yes) (property "Reference" "J" (at 0 2.54 0)) (property "Value" "P" (at 0 -2.54 0))'
       ' (property "Footprint" "" (at 0 0 0)) (property "Datasheet" "" (at 0 0 0)) (symbol "P_1_1" (rectangle (start -2.54 1.27) (end 2.54 -1.27) (stroke (width 0) (type default)) (fill (type none)))'
       ' (pin passive line (at 5.08 0 180) (length 2.54) (name "A" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27))))))))')


def write(to, case, old, version=4):
    says, root, below = case
    to.mkdir()
    (to / "p.kicad_sch").write_text(sheet(root, 1, False, old))
    (to / "sub.kicad_sch").write_text(sheet(below, 2, True, old))
    (to / "p.kicad_pro").write_text(json.dumps({"meta": {"version": version}, "schematic": {} if says is NONE else {"bus_aliases": says}}))


def answers(cli, to, env, ours):
    run = lambda *a: subprocess.run([cli, *a], cwd=to, capture_output=True, text=True, env=env, timeout=120)
    got = {"netlist exit": run("sch", "export", "netlist", "-o", "n.net", "p.kicad_sch").returncode}
    text = (to / "n.net").read_text() if (to / "n.net").exists() else ""
    got["nets"] = [(n, sorted(re.findall(r'\(ref "([^"]+)"\)', rest))) for n, rest in re.findall(r'\(net \(code "\d+"\)\s*\(name "([^"]*)"\)(.*?)(?=\(net \(code|\Z)', re.sub(r"\s+", " ", text))]
    got["erc exit"] = run("sch", "erc", "--severity-all", "--format", "json", "-o", "e.json", "p.kicad_sch").returncode
    if (to / "e.json").exists():
        erc = json.loads((to / "e.json").read_text())
        got["erc"] = sorted((s["path"], v["type"], v["severity"], v["description"], sorted((i["description"], i["uuid"]) for i in v["items"])) for s in erc["sheets"] for v in s["violations"])
    for target in ("9.0", "10.0"):
        got[f"downgrade {target} exit"] = run("sch", "downgrade", "--force", "--target", target, "-o", "down" + target, "p.kicad_sch").returncode
        down = to / ("down" + target)
        for f in sorted(down.glob("*.kicad_sch")) if down.is_dir() else []:
            got[f"{f.name} down {target}"] = re.findall(ALIAS, re.sub(r"\s+", " ", f.read_text()))
        for f in sorted(down.glob("*.kicad_pro")) if down.is_dir() else []:
            got[f"{f.name} down {target}"] = json.loads(f.read_text()).get("schematic", {}).get("bus_aliases", "none")
    got["upgrade exit"], got["refused"] = [], 0
    for f in ("sub.kicad_sch", "p.kicad_sch"):
        code = run("sch", "upgrade", "--force", f).returncode
        if ours and code == 2:
            got["refused"] += 1
            code = run("sch", "upgrade", "--force", "--allow-data-loss", f).returncode
        got["upgrade exit"].append(code)
    for f in ("p", "sub"):
        got[f"{f} after"] = re.findall(ALIAS, re.sub(r"\s+", " ", (to / f"{f}.kicad_sch").read_text()))
    got["project after"] = json.loads((to / "p.kicad_pro").read_text()).get("schematic", {}).get("bus_aliases", "none")
    return got


def one(job):
    ours, name, old, version = job
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", KICAD_RUNTIME=str(Path(ORACLE).parent.parent))
    with tempfile.TemporaryDirectory(prefix="busalias-") as t:
        got = []
        for k, (cli, e) in enumerate([(ORACLE, os.environ), (ours, env)]):
            write(Path(t, str(k)), CASES[name], old, version)
            got.append(answers(cli, Path(t, str(k)), e, k == 1))
    return name + f", project version {version}", CASES[name][0], old, got


def main():
    show = int(sys.argv[sys.argv.index("--show") + 1]) if "--show" in sys.argv else 4
    same, left, jobs = 0, 0, [(sys.argv[1], n, old, v) for n in CASES for old in (False, True) for v in (3, 4)]
    with cf.ThreadPoolExecutor(int(os.environ.get("SURVEY_JOBS", 4))) as pool:
        for name, says, old, (a, b) in pool.map(one, jobs):
            if b.pop("refused"):
                left += 1
                assert not isinstance(says, dict) or (not says and "version 3" in name), name
            a.pop("refused")
            bad = [k for k in a if a[k] != b.get(k)]
            same += not bad
            shared = sum(len(refs) > 1 for _, refs in a["nets"])
            print("DIFFERS" if bad else "same   ", name, "(old format)" if old else "", f"- KiCad joins {shared} nets")
            for k in bad[:show]:
                print(f"    {k}: {str(a[k])[:400]}\n    ours: {str(b.get(k))[:400]}")
    print(f"{same} same of {len(jobs)}, the upgrade of {left} only with --allow-data-loss")
    sys.exit(same != len(jobs))


if __name__ == "__main__":
    main()
