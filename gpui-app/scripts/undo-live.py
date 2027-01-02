#!/usr/bin/env python3
"""Undoes an agent's change in the board that is open in a running editor: refused with a list while others changed the same item
since, done once all of those are named. usage: undo-live.py KICAD_BLOOD_BINARY BOARD.kicad_pcb (a copy is used)
Linux, macOS and Windows; on Linux run it under an X display of its own."""
import os, re, shutil, subprocess, sys, tempfile, time
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "pkg/kicad_ipc/test"))
from kipc import Client, fields, ld, one, varint  # noqa: E402

app, source = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
tmp = Path(tempfile.mkdtemp(prefix="ul")).resolve()
board = tmp / source.name
shutil.copy(source, board)
at = rf"\\.\pipe\ul-{os.getpid()}" if os.name == "nt" else str(tmp / "s")
log = open(tmp / "log", "w+", errors="replace")
C = "kiapi.common.commands."


def num(i, v): return varint(i << 3) + varint(v)


def ask(who, command, body=b""):
    end = time.time() + 40
    while True:
        status, why, _, answer = who.send(command, body)
        if status not in ("AS_BUSY", "AS_NOT_READY") or time.time() > end: break
        time.sleep(0.1)
    assert status == "AS_OK", f"{command}: {status} {why}\n" + (tmp / "log").read_text(errors="replace")[-3000:]
    return answer


doc = num(1, 3) + ld(4, str(board))
p = subprocess.Popen([str(app), "--ipc", at, str(board)], stdout=log, stderr=subprocess.STDOUT)
try:
    a, b = Client(at, "agent:a"), Client(at, "agent:b")
    end = time.time() + 30
    while board.name.encode() not in ask(a, "kiapi.backplane.v2.ListDocuments", ld(1, "{}")):
        assert time.time() < end
        time.sleep(0.2)
    caps = {bytes(v) for f, _, v in fields(ask(a, "kiapi.backplane.GetCapabilities")) if f == 5}
    assert b"undo-agent-only-this" in caps
    uid = re.search(r'\(segment.*?\(uuid "([^"]+)"', board.read_text(), re.S)[1]

    def text(): return bytes(one(ask(a, C + "SaveDocumentToString", ld(1, doc)), 2)).decode()
    def width():
        part = text().split(uid)[0].rsplit("(segment", 1)[1]
        return float(re.search(r"\(width ([\d.]+)\)", part)[1])
    def widen(who, mm):
        got = ask(who, C + "GetItemsById", ld(1, ld(1, doc)) + ld(2, ld(1, uid)))
        item = next(v for f, _, v in fields(got) if f == 3)
        kind, body = one(item, 1), one(item, 2)
        new = b"".join(ld(f, num(1, round(mm * 1e6))) if f == 4 else ld(f, v) if w == 2 else varint(f << 3 | w) + varint(v) for f, w, v in fields(body))
        row = one(ask(who, C + "UpdateItems", ld(1, ld(1, doc)) + ld(2, ld(1, kind) + ld(2, new))), 3)
        assert one(one(row, 1), 1) == 1, row
    def newest():
        rows = [v for f, _, v in fields(ask(a, "kiapi.backplane.coedit.GetChanges", b"")) if f == 1]
        return max(one(r, 1, 0) for r in rows)
    def undo(seq, also=()):
        r = ask(a, "kiapi.backplane.coedit.UndoAgentChange", ld(1, doc) + num(2, seq) + num(100, 1) + b"".join(num(101, n) for n in also))
        return bool(one(r, 1, 0)), [(one(v, 1, 0), bytes(one(v, 2)).decode()) for f, _, v in fields(r) if f == 100]

    first = width()
    widen(a, 1.11)
    seq = newest()
    assert width() == 1.11 and undo(seq) == (True, []) and width() == first
    print("ok alone it is undone", flush=True)
    widen(a, 1.12)
    seq = newest()
    widen(b, 1.13)
    done, listed = undo(seq)
    assert not done and len(listed) == 1 and listed[0][0] == seq + 1 and "b" in listed[0][1] and width() == 1.13, (done, listed)
    print("ok refused, with the later change named", listed, flush=True)
    widen(b, 1.14)
    done, now = undo(seq, [n for n, _ in listed])
    assert not done and len(now) == 2 and width() == 1.14, now
    print("ok refused again after one more change", flush=True)
    done, went = undo(seq, [n for n, _ in now])
    assert done and went == now and width() == first, (done, went, width())
    print("ok undone with both, as agreed", flush=True)
finally:
    p.kill()
    p.wait()
    log.close()
shutil.rmtree(tmp, ignore_errors=True)
