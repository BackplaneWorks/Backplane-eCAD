"""A server with edits that are not saved refuses to stop and does not stop by itself, and stops once they are or when it is told to.

usage: python3 shutdown_test.py SERVER_BINARY"""
import json
import os
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor

from kipc import Client, ld, one, varint

C, B = "kiapi.common.commands.", "kiapi.backplane.Shutdown"
LINE = "11111111-1111-4111-8111-111111111111"
BOARD = '(kicad_pcb (version 20241229) (generator "pcbnew") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user)) (gr_line (start 0 0) (end 1 1) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "11111111-1111-4111-8111-111111111111")))'


def num(field, value):
    return varint(field << 3) + varint(value)


with tempfile.TemporaryDirectory() as d:
    def start(name, *more):
        path = f"{d}/{name}.kicad_pcb"
        open(path, "w").write(BOARD)
        p = subprocess.Popen([sys.argv[1], "--socket", f"{d}/{name}", "--parent-pid", str(os.getpid()), *more], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        c = Client(f"{d}/{name}")
        r = c.send(C + "OpenDocument", num(1, 3) + ld(2, path))
        assert r[0] == "AS_OK", r
        return p, c, ld(1, one(r[3], 1)), path

    def edit(c, doc):
        head = ld(1, doc)
        r = c.send(C + "BeginCommit", head)
        assert r[0] == "AS_OK", r
        commit = one(r[3], 1)
        assert c.send(B)[0] == "AS_BUSY", "stopped with a commit open"
        made = c.send(C + "DeleteItems", head + ld(2, ld(1, "11111111-1111-4111-8111-111111111111")))
        assert made[0] == "AS_OK", made
        r = c.send(C + "EndCommit", ld(1, commit) + num(2, 1) + ld(4, doc))
        assert r[0] == "AS_OK", r
        r = c.send(B)
        assert r[0] == "AS_BUSY" and "not saved" in r[1], r

    p, c, doc, path = start("a")
    edit(c, doc)
    r = c.send(C + "SaveDocument", doc)
    assert r[0] == "AS_OK" and "gr_line" not in open(path).read(), r
    assert c.send(B)[0] == "AS_OK"
    assert p.wait(10) is not None
    p, c, doc, path = start("b")
    edit(c, doc)
    assert c.send(B, num(1, 1))[0] == "AS_OK", "told to"
    assert p.wait(10) is not None
    p, c, doc, path = start("c")
    assert c.send(B)[0] == "AS_OK"
    assert p.wait(10) is not None
    # After a time without a request it stops by itself, but not with such edits, and waits without using the processor.
    p, c, doc, path = start("d", "--idle-exit", "1")
    edit(c, doc)
    time.sleep(3.5)
    assert p.poll() is None, "stopped by itself with edits that are not saved"
    if os.path.exists(f"/proc/{p.pid}/stat"):
        spent = sum(map(int, open(f"/proc/{p.pid}/stat").read().rsplit(")", 1)[1].split()[11:13])) / os.sysconf("SC_CLK_TCK")
        assert spent < 1, f"{spent} s of processor time while waiting"
    assert c.send(C + "SaveDocument", doc)[0] == "AS_OK" and "gr_line" not in open(path).read()
    assert p.wait(10) is not None
    # One that refused leaves by itself soon after the save, not only at the idle limit: a hub does not ask again.
    p, c, doc, path = start("e", "--idle-exit", "600")
    edit(c, doc)
    time.sleep(2.5)
    assert p.poll() is None, "left with edits that are not saved"
    assert c.send(C + "SaveDocument", doc)[0] == "AS_OK" and "gr_line" not in open(path).read()
    assert p.wait(5) == 0
    # One that was never asked stays.
    p, c, doc, path = start("f", "--idle-exit", "600")
    time.sleep(2.5)
    assert p.poll() is None, "left without being asked"
    assert c.send(B)[0] == "AS_OK" and p.wait(10) is not None
    # A commit that is open, with no edit in it yet, is not ended by a quiet second; it leaves once the commit is dropped.
    p, c, doc, path = start("g", "--idle-exit", "600")
    r = c.send(C + "BeginCommit", ld(1, doc))
    assert r[0] == "AS_OK" and c.send(B)[0] == "AS_BUSY"
    time.sleep(2.5)
    assert p.poll() is None, "left with a commit open"
    assert c.send(C + "EndCommit", ld(1, one(r[3], 1)) + num(2, 2) + ld(4, doc))[0] == "AS_OK"
    assert p.wait(5) == 0
    # Nor is an edit that waits for what the person holds, which the file does not have either.
    p, c, doc, path = start("h", "--idle-exit", "600", "--human-client", "human")
    human = Client(f"{d}/h", "human")

    def holds(*ids):
        r = human.send("kiapi.backplane.v2.SetHolds", ld(1, json.dumps({"uuids": ids})))
        assert r[0] == "AS_OK", r

    holds(LINE)
    r = c.send(C + "DeleteItems", ld(1, ld(1, num(1, 3))) + ld(2, ld(1, LINE)))
    assert r[0] == "AS_OK" and one(one(r[3], 3), 2) == 100, r
    assert c.send(C + "SaveDocument", doc)[0] == "AS_OK"
    r = c.send(B)
    assert r[0] == "AS_BUSY", r
    time.sleep(2.5)
    assert p.poll() is None, "left with an edit that waits"
    holds()
    assert c.send(C + "SaveDocument", doc)[0] == "AS_OK" and "gr_line" not in open(path).read()
    assert p.wait(5) == 0

    # A request at the moment it leaves is answered, or the connection ends and the file is as it was: never an answer without the save.
    def late(k):
        p, c, doc, path = start(f"late{k}", "--idle-exit", "600")
        r = c.send(C + "BeginCommit", ld(1, doc))
        assert c.send(B)[0] == "AS_BUSY"
        assert c.send(C + "EndCommit", ld(1, one(r[3], 1)) + num(2, 2) + ld(4, doc))[0] == "AS_OK"
        time.sleep(0.99 + k * 0.0005)
        try:
            r = c.send(C + "BeginCommit", ld(1, doc))
            assert r[0] == "AS_OK", r
            assert c.send(C + "DeleteItems", ld(1, doc) + ld(2, ld(1, LINE)))[0] == "AS_OK"
            assert c.send(C + "EndCommit", ld(1, one(r[3], 1)) + num(2, 1) + ld(4, doc))[0] == "AS_OK"
            time.sleep(0.3)
            r = c.send(C + "SaveDocument", doc)
            assert r[0] == "AS_OK", r
            done = True
        except (EOFError, OSError):
            done = False
        assert ("gr_line" not in open(path).read()) == done, f"late request {k}: answered {done}, and the file says otherwise"
        assert p.wait(5) == 0
        return done

    with ThreadPoolExecutor(8) as pool:
        answered = list(pool.map(late, range(48)))
    print(f"at the moment it leaves: {sum(answered)} answered and saved, {answered.count(False)} refused with the file unchanged")
print("shutdown: refused with a commit open and with edits that are not saved; done after a save, when told to, and without edits")
