"""Runs an unpacked runtime package with no KiCad and no ngspice to help it.

Usage: package_smoke.py PACKAGE KICAD_SHARE [runtime]    (KICAD_SHARE has the demos; "runtime" sets KICAD_RUNTIME)
A KiCad installed on the computer can hide a missing file: hide it, for example with bwrap --tmpfs /usr/share/kicad.
"""
import json, os, shutil, struct, subprocess, sys, tempfile, time
from pathlib import Path
HERE = str(Path(__file__).resolve().parent)
OLD_SHEET = """EESchema Schematic File Version 4
EELAYER 30 0
EELAYER END
$Descr A4 11693 8268
encoding utf-8
Sheet 1 1
Title ""
$EndDescr
$Comp
L Device:R R1
U 1 1 5CD2AFB1
P 3000 3000
F 0 "R1" H 3070 3046 50  0000 L CNN
F 1 "1k" H 3070 2955 50  0000 L CNN
\t1    3000 3000
\t1    0    0    -1  
$EndComp
$EndSCHEMATC
"""
pkg, demos = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve() / "demos"
win = os.name == "nt"; x = ".exe" if win else ""
tmp = Path(tempfile.mkdtemp(prefix="smoke "))
keep = {k: v for k, v in os.environ.items() if k.upper() in ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "COMSPEC", "NUMBER_OF_PROCESSORS", "PATHEXT")}
os.environ.clear(); os.environ.update(keep)
sysdir = os.path.join(keep.get("SYSTEMROOT", keep.get("SystemRoot", "C:\\Windows")), "System32")
os.environ.update(PATH=sysdir if win else "/usr/bin:/bin" if sys.platform == "darwin" else str(tmp / "empty"), HOME=str(tmp), USERPROFILE=str(tmp), TEMP=str(tmp), TMP=str(tmp), TMPDIR=str(tmp) if win else "/tmp", APPDATA=str(tmp), LOCALAPPDATA=str(tmp), PYTHONUTF8="1")
if "runtime" in sys.argv[3:]: os.environ["KICAD_RUNTIME"] = str(pkg)  # as a host that names its runtime starts it
os.chdir(tmp)  # Windows also looks in the current folder
for name in ("kicad-cli", "ngspice", "ngspice_con", "backplane-step2glb", "blood-kicad-cli"):
    assert not shutil.which(name), f"{name} is on the path"
print("path:", os.environ["PATH"], "- no KiCad, no ngspice; KICAD_RUNTIME", os.environ.get("KICAD_RUNTIME", "not set"))
cli, server, step = (str(pkg / "bin" / (n + x)) for n in ("blood-kicad-cli", "kicad-blood-ipc", "backplane-step2glb"))
def run(*a, ok=(0,)):
    r = subprocess.run(list(map(str, a)), capture_output=True, text=True, timeout=300, cwd=tmp, errors="replace")
    assert r.returncode in ok, (a, r.returncode, r.stdout[-800:], r.stderr[-800:]); return r
m = json.loads((pkg / "manifest.json").read_text())
print("manifest:", m["version"], m["engineVersion"], m["platform"], "minOs", m.get("minOs"), m["sourceCommit"][:10])
print("cli:", run(cli, "version").stdout.strip()); d = json.loads(run(server, "--describe").stdout); assert d["version"] == m["engineVersion"], d["version"]; print("server:", d["version"])
def glb(p):
    b = p.read_bytes(); assert b[:4] == b"glTF" and struct.unpack("<I", b[8:12])[0] == len(b), p
    j = json.loads(b[20:20 + struct.unpack("<I", b[12:16])[0]]); assert j["meshes"]; return f"{len(b)} bytes, {len(j['meshes'])} meshes"
src = next(p for p in sorted((pkg / "share/kicad/3dmodels").rglob("*.step")) if "MKDS-1-6-3.81" in p.name)
run(step, src, tmp / "part.glb"); print("STEP to GLB:", src.name, glb(tmp / "part.glb"))
proj = tmp / "board files"; shutil.copytree(demos / "ecc83", proj); board = proj / "ecc83-pp.kicad_pcb"
r = run(cli, "pcb", "export", "glb", "-o", tmp / "board.glb", "--force", board); print("board to GLB with its parts:", glb(tmp / "board.glb"))
vid = tmp / "video"; shutil.copytree(demos / "video", vid)
for b in (board, vid / "video.kicad_pcb"):
    run(cli, "pcb", "drc", "--format", "json", "-o", tmp / "drc.json", b); j = json.loads((tmp / "drc.json").read_text(encoding="utf-8"))
    print("DRC:", b.name, len(j["violations"]), "violations,", len(j["unconnected_items"]), "unconnected")
old = tmp / "five.sch"; old.write_text(OLD_SHEET)  # its symbols are only in the package's libraries
run(cli, "sch", "export", "netlist", "-o", tmp / "five.net", old); net = (tmp / "five.net").read_text(encoding="utf-8")
assert '(ref "R1")' in net and '(lib "Device")' in net, net[:900]; print("KiCad 5 sheet without its cache: read with the package's libraries")
sys.path.insert(0, HERE); import sim_live as s
XS = "XSPICE divider\nV1 src 0 10\nR1 src mid 1k\nR2 mid 0 1k\nA1 mid out buffer\n.model buffer gain(gain=2)\n.end\n"
sheet = demos / "simulation/rectifier/rectifier.kicad_sch"
with s.session([server], sheet, os.environ.get("KICAD_RUNTIME")) as (call, project, client):
    for name, deck, want in (("divider", s.DECK, 4.0), ("divider with an XSPICE model", XS, 10.0)):
        _, b = call("RunSimulation", s.ld(2, ".op") + s.ld(13, deck) + s.number(11, 20000))
        assert s.one(b, 1) == 1, (s.one(b, 1), s.one(b, 3)[-900:])
        ver, models = s.one(b, 9).decode(), s.one(b, 18).decode()
        got = {}
        for n, _, v in s.fields(b):
            if n in (4, 5): got[bytes(s.one(v, 1)).decode(errors="replace")] = v
        nums = [struct.unpack("<d", v[i:i + 8])[0] for v in got.values() for i in range(max(0, len(v) - 7))]
        assert any(abs(q - want) < 1e-6 for q in nums), (name, want, list(got))
        print(f"simulation: {name}: v(out) = {want} V, ngspice {ver}, models {models}")
        assert ver.startswith("46") and (not models or str(pkg).replace("\\", "/").lower() in os.path.realpath(models).replace("\\", "/").lower()), (ver, models)
    _, b = call("RunSimulation", s.number(12, 20) + s.number(11, 60000)); assert s.one(b, 1) == 1, s.one(b, 3)[-900:]
    print("simulation: rectifier demo sheet, transient run finished")
shutil.rmtree(tmp, ignore_errors=True); print("PACKAGE OK")
