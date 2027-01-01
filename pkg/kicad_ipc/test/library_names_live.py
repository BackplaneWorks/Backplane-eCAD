"""library_names_live.py PACKAGE...: a footprint library has one footprint, and another is deleted, then saved over, whose name some systems take for
the same one: in lower case, or an accent written in the other way. The one that is there must stay as it is, byte for byte; under its own
name both work. Works in a throwaway project."""
import os, re, subprocess, sys, tempfile, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from kipc import Client, ld, one, fields, varint
assert sys.argv[1:], __doc__
[o.reconfigure(encoding="utf-8", errors="backslashreplace") for o in (sys.stdout, sys.stderr)]
num = lambda i, v: varint(i << 3) + varint(v); x = ".exe" if os.name == "nt" else ""; U = "00000000-0000-4000-8000-000000000001"
PAIRS = (("R", "r"), ("Caf\u00e9", "Cafe\u0301"), ("Cafe\u0301", "Caf\u00e9"), ("\u03ac", "\u1f71")); bad = 0
body = lambda n, v: f'(footprint "{n}" {v}(layer "F.Cu") (attr smd) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu")))'
for pkg in map(os.path.abspath, sys.argv[1:]):
    with tempfile.TemporaryDirectory(prefix="ln") as d:
        d = d.replace(os.sep, "/"); p = None
        def w(n, t):
            with open(d + "/" + n, "w", encoding="utf-8", newline="\n") as f: f.write(t)
        for i, (has, _) in enumerate(PAIRS): os.mkdir(f"{d}/L{i}.pretty"); w(f"L{i}.pretty/{has}.kicad_mod", body(has, '(version 20241229) (generator "pcbnew") ') + "\n")
        w("fp-lib-table", "(fp_lib_table (version 7)\n" + "".join(f'(lib (name "L{i}") (type "KiCad") (uri "${{KIPRJMOD}}/L{i}.pretty") (options "") (descr ""))\n' for i in range(len(PAIRS))) + ")\n"); w("t.kicad_pro", "{}")
        w("t.kicad_pcb", '(kicad_pcb (version 20241229) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal)) (net 0 "")\n' + body("X:New", f'(uuid "{U}") (at 50 50) ') + ")\n")
        env = dict(os.environ, KICAD_RUNTIME=pkg, XDG_CACHE_HOME=d + "/c", KICAD_CONFIG_HOME=d + "/cfg"); env.pop("KICAD_SHARE", None)
        p = subprocess.Popen([pkg + "/bin/kicad-blood-ipc" + x, "--socket", d + "/s", "--parent-pid", str(os.getpid())], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            end = time.monotonic() + 30
            while True:
                try:
                    c = Client(d + "/s"); a = c.send("kiapi.common.commands.OpenDocument", num(1, 3) + ld(2, d + "/t.kicad_pcb"))
                    if a[0] == "AS_OK": break
                except (OSError, EOFError) as e: a = e
                assert time.monotonic() < end, a; time.sleep(.05)
            doc = ld(1, one(a[3], 1))
            for i, (has, other) in enumerate(PAIRS):
                def held():
                    out = {}
                    for n in os.listdir(f"{d}/L{i}.pretty"):
                        with open(f"{d}/L{i}.pretty/{n}", "rb") as f: out[n] = f.read()
                    return out
                def drop(n):
                    st, msg, _, data = c.send("kiapi.backplane.DeleteLibraryItems", num(1, 2) + ld(2, f"L{i}") + ld(3, n)); r = [v for k, _, v in fields(data) if k == 1]
                    return one(r[0], 2, 0) if st == "AS_OK" and r else msg
                def save(n): return c.send("kiapi.backplane.SaveFootprintToLibrary", doc + ld(2, ld(1, U)) + ld(3, f"L{i}") + ld(4, n) + num(5, 1))[:2]
                was = held(); own = f"{has}.kicad_mod"; faults = []
                # the same footprint under the name that it does not have
                code = drop(other); now = held()
                if now != was: faults.append(f"deleting {ascii(other)} left {ascii(sorted(now))}, answer {code}")
                elif code != 3: faults.append(f"deleting {ascii(other)} answered {code}, not LIS_NOT_FOUND")
                said = save(other); now = held()
                if now.get(own) != was[own]: faults.append(f"saving {ascii(other)} changed {ascii(has)}, answer {said}")
                if (said[0] == "AS_OK") != (f"{other}.kicad_mod" in now): faults.append(f"saving {ascii(other)} answered {said} and left {ascii(sorted(now))}")
                # and under its own
                said2 = save(has); now = held()
                if said2[0] != "AS_OK" or now.get(own) == was[own]: faults.append(f"saving over {ascii(has)} itself: {said2}")
                code = drop(has)
                if own in held(): faults.append(f"{ascii(has)} itself is not deleted, answer {code}")
                bad += bool(faults); print("FAIL" if faults else "ok  ", f"{ascii(has)} and {ascii(other)}:", "; ".join(faults) or ("two footprints" if said[0] == "AS_OK" else f"refused: {ascii(said[1])}"))
        finally: p.kill(); p.wait()
print("LIBNAMES OK" if not bad else "LIBNAMES FAILED"); sys.exit(bool(bad))
