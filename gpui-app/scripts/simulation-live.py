#!/usr/bin/env python3
"""Agents simulate the schematic that is open in a running editor: progress, a stop from another agent, edits meanwhile, the time
limit with nobody asking, and the end of the editor with a run under way.
usage: simulation-live.py KICAD_BLOOD_BINARY path/to/demos/simulation/rectifier/rectifier.kicad_sch
Linux, macOS and Windows; KICAD_RUNTIME is an unpacked package. On Linux run it under an X display of its own."""
import json, os, shutil, subprocess, sys, tempfile, threading, time
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "pkg/kicad_ipc/test"))
from kipc import Client, fields, ld, one, varint  # noqa: E402

WINDOWS = os.name == "nt"
app, source = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
tmp = Path(tempfile.mkdtemp(prefix="sl")).resolve()
shutil.copytree(source.parent, tmp / "p")
sheet = tmp / "p" / source.name
at = rf"\\.\pipe\sl-{os.getpid()}" if WINDOWS else str(tmp / "s")
log = open(tmp / "log", "w+", errors="replace")
RUNNING, DONE, ABORTED = 10, 1, 8
DECK = "Divider\nV1 in 0 6\nR1 in out 1k\nR2 out 0 2k\n.end\n"


def num(i, v): return varint(i << 3) + varint(v)


def said(): return (tmp / "log").read_text(errors="replace")[-3000:]


def simulators():
    """The ngspice processes below the editor."""
    if WINDOWS:
        out = subprocess.run(["powershell", "-NoProfile", "-c", "Get-CimInstance Win32_Process | % { \"$($_.ProcessId) $($_.ParentProcessId) $($_.Name)\" }"], capture_output=True, text=True).stdout
    else:
        out = subprocess.run(["ps", "-A", "-o", "pid=,ppid=,comm="], capture_output=True, text=True).stdout
    rows = [l.split(None, 2) for l in out.splitlines() if len(l.split(None, 2)) == 3]
    below, grew = {str(p.pid)}, True
    while grew:
        more = {r[0] for r in rows if r[1] in below} - below
        below |= more
        grew = bool(more)
    return [r for r in rows if r[0] in below and "ngspice" in r[2]]


def ask(who, command, body=b"", want="AS_OK"):
    end = time.time() + 40
    while True:
        status, why, _, answer = who.send(command, body)
        if status not in ("AS_BUSY", "AS_NOT_READY") or status == want or time.time() > end: break
        time.sleep(0.1)
    assert status == want, f"{command}: {status} {why}, not {want}\n{said()}"
    return answer


def sim(who, op, args=b"", want="AS_OK"): return ask(who, "kiapi.backplane.sim." + op, doc + args, want)


p = subprocess.Popen([str(app), "--ipc", at, str(sheet)], stdout=log, stderr=subprocess.STDOUT)
try:
    for _ in range(300):
        try:
            a, b = Client(at, "agent:a"), Client(at, "agent:b")
            break
        except OSError:
            assert p.poll() is None, said()
            time.sleep(0.1)
    end = time.time() + 30
    while str(sheet).encode() not in (listed := ask(a, "kiapi.backplane.v2.ListDocuments", ld(1, "{}"))) and sheet.name.encode() not in listed:
        assert time.time() < end, listed
        time.sleep(0.2)
    doc = ld(1, num(1, 1) + ld(4, str(sheet)))
    caps = {bytes(v) for f, _, v in fields(ask(a, "kiapi.backplane.GetCapabilities")) if f == 5}
    assert {b"sim-run", b"sim-safe-deck"} <= caps, caps
    print("ok the open editor says that it simulates", flush=True)

    r = sim(a, "RunSimulation", num(11, 60000) + num(12, 20))
    assert one(r, 1) == DONE, r[:400]
    r = sim(a, "RunSimulation", ld(2, ".op") + ld(13, DECK) + num(11, 20000))
    assert one(r, 1) == DONE, r[:400]
    print("ok the sheet's own analysis, and a deck", flush=True)

    long_run = ld(2, ".tran 1n 1") + ld(13, DECK) + num(12, 20) + num(9, 60000)
    assert one(sim(a, "RunSimulation", long_run + num(11, 0)), 1) == RUNNING and len(simulators()) == 1
    sim(b, "RunSimulation", long_run, "AS_BUSY")
    got = []
    waiter = threading.Thread(target=lambda: got.append(sim(a, "GetSimulationResult", num(3, 30000))))
    waiter.start()
    time.sleep(0.3)
    worst = 0
    for i in range(40):
        t = time.monotonic()
        if i % 2: ask(b, "kiapi.backplane.v2.ListDocuments", ld(1, "{}"))
        else: ask(b, "kiapi.common.commands.SaveDocumentToString", ld(1, num(1, 1) + ld(4, str(sheet))))
        worst = max(worst, time.monotonic() - t)
    assert not got and worst < 1, worst
    t = time.monotonic()
    assert one(sim(b, "StopSimulation"), 1) == 1
    waiter.join(10)
    assert one(got[0], 1) == ABORTED and time.monotonic() - t < 5 and not simulators()
    print(f"ok stopped by another agent; others were answered within {worst * 1e3:.0f} ms", flush=True)

    assert one(sim(a, "RunSimulation", long_run.replace(num(9, 60000), num(9, 1500)) + num(11, 0)), 1) == RUNNING
    t = time.monotonic()
    while simulators():
        assert time.monotonic() - t < 12
        time.sleep(0.1)
    print("ok the time limit holds with nobody asking", flush=True)

    assert one(sim(a, "RunSimulation", long_run + num(11, 0)), 1) == RUNNING
    left = simulators()
    assert left
    ask(a, "kiapi.backplane.embed.Close")
    try: p.wait(20)
    except subprocess.TimeoutExpired: raise AssertionError("the editor did not end\n" + said())
    assert "panicked" not in said(), said()
    out = subprocess.run(["tasklist"] if WINDOWS else ["ps", "-A", "-o", "pid=,comm="], capture_output=True, text=True).stdout
    assert not any(row[0] in line.split() and "ngspice" in line for row in left for line in out.splitlines()), "ngspice outlived the editor"
    print("ok the simulator ends with the editor", flush=True)
finally:
    if p.poll() is None:
        p.kill()
        p.wait()
    log.close()
shutil.rmtree(tmp, ignore_errors=True)
