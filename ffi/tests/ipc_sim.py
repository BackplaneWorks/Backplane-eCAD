"""Simulations of a schematic that is open in a host: run by agents through the C ABI while others use the same
documents. Usage: ipc_sim.py LIB path/to/demos/simulation/rectifier/rectifier.kicad_sch [NGSPICE]"""
import ctypes as c, os, re, shutil, subprocess, sys, tempfile, threading, time
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "pkg/kicad_ipc/test"))
from kipc import Client, ld, one, fields, varint

lib, source, ngspice = c.CDLL(str(Path(sys.argv[1]).resolve())), Path(sys.argv[2]), (sys.argv[3:] or [""])[0]
U, Z = c.c_uint64, c.c_size_t
header = (Path(__file__).resolve().parents[1] / "kicad_blood.h").read_text()
OK, WORK, BUSY = (int(re.search(rf"#define KB_{n} \(?(-?\d+)\)?", header)[1]) for n in ("OK", "WORK", "E_BUSY"))
SIM, DOCS = "kiapi.backplane.sim.", "kiapi.common.commands."
DECK = "Divider\nV1 in 0 6\nR1 in out 1k\nR2 out 0 2k\n.end\n"
RUNNING, DONE, ABORTED = 10, 1, 8

def s(text):
    raw = text if isinstance(text, bytes) else text.encode()
    return raw, Z(len(raw))

def number(i, v): return varint(i << 3) + varint(v)

def patient(call):
    while (rc := call()) == BUSY: time.sleep(0.0002)
    return rc

class Agent(Client):
    def __init__(self, server, name): self.server, self.name, self.token = server, name, ""
    def raw(self, body):
        reply, size, retry, n = U(), U(), U(), U()
        rc = patient(lambda: lib.kb_ipc_dispatch(self.server, *s(body), U(0), c.byref(reply), c.byref(size), c.byref(retry)))
        assert rc in (OK, WORK) and not retry.value, rc
        if rc == WORK:
            assert size.value == 0
            assert lib.kb_ipc_work(self.server, reply, c.byref(size)) == OK
        buf = c.create_string_buffer(size.value)
        assert patient(lambda: lib.kb_ipc_reply(self.server, reply, buf, Z(size.value), c.byref(n))) == OK and n.value == size.value
        return buf.raw
    def sim(self, op, args=b"", want="AS_OK"):
        st, words, _, b = self.send(SIM + op, doc + args)
        assert st == want, (op, st, words)
        return b
    def caps(self):
        b = self.send("kiapi.backplane.GetCapabilities")[3]
        return {bytes(v) for f, _, v in fields(b) if f == 5}

def children():
    """The ngspice processes that this one started."""
    out = subprocess.run(["ps", "-A", "-o", "pid=,ppid=,comm="], capture_output=True, text=True).stdout.split("\n")
    return [l for l in map(str.split, out) if len(l) >= 3 and l[1] == str(os.getpid()) and "ngspice" in l[2]]

def tick():
    n = U()
    assert patient(lambda: lib.kb_ipc_sim_tick(server, c.byref(n))) == OK
    return n.value

def open_sheet(path):
    h = U()
    assert lib.kb_doc_open(*s(str(path)), c.byref(h)) == OK
    assert patient(lambda: lib.kb_ipc_attach(server, h, *s(str(path)))) == OK
    return h

with tempfile.TemporaryDirectory() as tmp:
    shutil.copytree(source.parent, Path(tmp) / "p")
    path, server = Path(tmp).resolve() / "p" / source.name, U()
    assert lib.kb_ipc_new(*s("gui"), c.byref(server)) == OK
    sheet = open_sheet(path)
    a, b = Agent(server, "agent:a"), Agent(server, "agent:b")
    doc = ld(1, number(1, 1) + ld(4, str(path)))
    words = {b"sim-safe-deck", b"sim-run", b"sim-run-points-cap", b"sim-thin-minmax"}

    # A host that does not ask for it has no simulations, and is never told KB_WORK.
    assert not words & a.caps()
    a.sim("RunSimulation", ld(2, ".op") + ld(13, DECK), "AS_UNIMPLEMENTED")
    assert lib.kb_ipc_sim(server, *s(ngspice)) == OK
    assert words <= a.caps()

    r = a.sim("RunSimulation", ld(2, ".op") + ld(13, DECK) + number(11, 20000))
    assert one(r, 1) == DONE, bytes(r)[:400]
    assert a.sim("GetSimulationResult", number(2, one(r, 15))) == r
    assert one(a.sim("RunSimulation", number(11, 60000) + number(12, 20)), 1) == DONE, "the sheet's own analysis"
    deck = bytes(one(a.sim("GetSimulationNetlist"), 1))
    assert b"\nR1 " in deck and b".end" in deck, deck[:400]

    # One waits for its result. The documents, other requests and a stop do not wait for that one.
    long_run = ld(2, ".tran 1n 1") + ld(13, DECK) + number(12, 20) + number(9, 60000)
    t = time.monotonic()
    assert one(a.sim("RunSimulation", long_run + number(11, 0)), 1) == RUNNING
    took, running, seen = time.monotonic() - t, tick(), children()
    assert took < 2 and running == 1 and len(seen) == 1, (took, running, seen)
    b.sim("RunSimulation", long_run, "AS_BUSY")
    got = []
    waiter = threading.Thread(target=lambda: got.append((a.sim("GetSimulationResult", number(3, 30000)), time.monotonic())))
    waiter.start()
    time.sleep(0.3)
    worst = 0
    for _ in range(100):
        t = time.monotonic()
        assert b.send(DOCS + "GetItems", ld(1, doc) + ld(2, varint(56)))[0] in ("AS_OK", "AS_UNHANDLED", "AS_BAD_REQUEST")
        n = U()
        assert patient(lambda: lib.kb_doc_serialize(sheet, None, Z(0), c.byref(n))) < 0 and n.value
        worst = max(worst, time.monotonic() - t)
    assert worst < 0.5 and not got, worst
    t = time.monotonic()
    assert one(b.sim("StopSimulation"), 1) == 1
    waiter.join(10)
    assert one(got[0][0], 1) == ABORTED and got[0][1] - t < 5
    assert tick() == 0 and not children()
    print(f"others were answered within {worst * 1e3:.0f} ms while one waited")

    # Nobody asks again: the time limit holds all the same.
    assert one(a.sim("RunSimulation", long_run.replace(number(9, 60000), number(9, 1500)) + number(11, 0)), 1) == RUNNING
    t = time.monotonic()
    while tick(): time.sleep(0.05)
    assert 0.5 < time.monotonic() - t < 6 and not children()

    # A schematic that is closed takes its run along. Opened again it has none.
    assert one(a.sim("RunSimulation", long_run + number(11, 0)), 1) == RUNNING
    assert patient(lambda: lib.kb_ipc_detach(server, sheet)) == OK and lib.kb_doc_close(sheet) == OK
    assert tick() == 0 and not children()
    sheet = open_sheet(path)
    a.sim("GetSimulationResult", want="AS_BAD_REQUEST")

    # The host quits with one under way, and with someone waiting for it.
    assert one(a.sim("RunSimulation", long_run + number(11, 0)), 1) == RUNNING
    assert children()
    assert lib.kb_ipc_sim_end(server) == OK and not children() and not words & a.caps()
    assert lib.kb_ipc_sim(server, *s(ngspice)) == OK
    assert one(a.sim("RunSimulation", long_run + number(11, 0)), 1) == RUNNING
    assert lib.kb_ipc_close(server) == OK and not children()
    assert not list(Path(tempfile.gettempdir()).glob(f"kicad-sim-{os.getpid()}-*"))
    print("simulations in the host passed")
