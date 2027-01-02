"""A save is refused for a change on disk only when the file holds something else, and another program's work is never written over.

Another program has the file while the server saves. On Windows that is a handle that shares nothing ("closed"), only reading
("read only"), or reading and writing but not replacing, as most programs open a file ("open"). Elsewhere it is a folder that is
closed or cannot be written in, and an open file is in nobody's way. Every case runs and says what the server answered.

usage: python3 file_state_test.py SERVER_BINARY"""
import contextlib
import os
import subprocess
import sys
import tempfile
import threading
import time
import traceback

from kipc import Client, ld, one, varint

C = "kiapi.common.commands."
LINES = [f"11111111-1111-4111-8111-11111111111{i}" for i in range(4)]
BOARD = '(kicad_pcb (version 20241229) (generator "pcbnew") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user))' + "".join(
    f' (gr_line (start 0 {i}) (end 1 {i}) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "{u}"))' for i, u in enumerate(LINES)) + ")"
BIG = BOARD[:-1] + "".join(
    f' (gr_line (start {i % 300} {i // 300 + 9}) (end {i % 300 + 1} {i // 300 + 9}) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "33333333-3333-4333-8333-{i:012d}"))'
    for i in range(60000)) + ")"
SHEET = '(kicad_sch (version 20250114) (generator "eeschema") (uuid "22222222-2222-4222-8222-222222222222") (paper "A4") (lib_symbols)' + "".join(
    f' (wire (pts (xy 0 {i}) (xy 10 {i})) (stroke (width 0) (type default)) (uuid "{u}"))' for i, u in enumerate(LINES)) + ' (sheet_instances (path "/" (page "1"))))'
OTHER_SHEET = SHEET.replace("(xy 10 3)", "(xy 20 3)")
OTHER = BOARD.replace("(end 1 3)", "(end 2 3)")
NT = os.name == "nt"


def num(field, value):
    return varint(field << 3) + varint(value)


@contextlib.contextmanager
def shut(path, share):
    """Nobody else can replace the file, nor write it unless `share` is 3, nor look at it if it is 0. Gives a descriptor to change it with."""
    if NT:
        import ctypes
        import msvcrt
        from ctypes import wintypes
        k = ctypes.WinDLL("kernel32", use_last_error=True)
        k.CreateFileW.restype = wintypes.HANDLE
        k.CreateFileW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
        h = k.CreateFileW(path, 0xC0000000, share, None, 3, 0, None)
        assert h != wintypes.HANDLE(-1).value, ctypes.get_last_error()
        fd = msvcrt.open_osfhandle(h, os.O_BINARY)
    else:
        fd = os.open(path, os.O_RDWR)
        os.chmod(os.path.dirname(path), 0o500 if share else 0)
    try:
        yield fd
    finally:
        os.close(fd)
        if not NT:
            os.chmod(os.path.dirname(path), 0o700)


@contextlib.contextmanager
def same_time(fd):
    """What is written here leaves the file's time as it was."""
    if NT:
        import ctypes
        import msvcrt
        from ctypes import wintypes
        k, h, t = ctypes.WinDLL("kernel32", use_last_error=True), wintypes.HANDLE(msvcrt.get_osfhandle(fd)), wintypes.FILETIME()
        assert k.GetFileTime(h, None, None, ctypes.byref(t)), ctypes.get_last_error()
        yield
        assert k.SetFileTime(h, None, None, ctypes.byref(t)), ctypes.get_last_error()
    else:
        was = os.fstat(fd)
        yield
        os.utime(fd, ns=(was.st_atime_ns, was.st_mtime_ns))


def read(path):
    with open(path, encoding="utf-8", newline="") as f:
        return f.read()


def write(path, text):
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(text)


class Case:
    """A board or a schematic open in a server of its own, with its first line deleted and not saved."""

    def __init__(self, folder, sheet=False, big=False):
        os.mkdir(folder)
        self.path, self.log = os.path.join(folder, "b.kicad_sch" if sheet else "b.kicad_pcb"), folder + ".log"
        write(self.path, SHEET if sheet else BIG if big else BOARD)
        with open(self.log, "w") as log:
            self.p = subprocess.Popen([sys.argv[1], "--socket", folder + ".s", "--parent-pid", str(os.getpid())], stdout=log, stderr=log)
        try:
            self.c = Client(folder + ".s")
            r = self.c.send(C + "OpenDocument", num(1, 1 if sheet else 3) + ld(2, self.path))
            assert r[0] == "AS_OK", r
            self.doc = ld(1, one(r[3], 1))
            self.drop(0)
        except BaseException:
            self.end()
            raise

    def end(self):
        self.p.kill()
        self.p.wait()

    def drop(self, i):
        r = self.c.send(C + "DeleteItems", ld(1, self.doc) + ld(2, ld(1, LINES[i])))
        assert r[0] == "AS_OK", r

    def save(self):
        t = time.monotonic()
        r = self.c.send(C + "SaveDocument", self.doc)[:2]
        print(f"   {r[0]} after {(time.monotonic() - t) * 1000:.0f} ms {r[1]}")
        return r

    def saved(self, i=0):
        """A save now works, and the file has lost line `i` and nothing that was not deleted."""
        r, now = self.save(), read(self.path)
        assert r[0] == "AS_OK" and LINES[i] not in now and LINES[3] in now, r

    def refused(self, words, text):
        r = self.save()
        assert r[0] != "AS_OK" and words in r[1] and read(self.path) == text, r


def kept_shut(k, share):
    with shut(k.path, share):
        r = k.save()
    assert r[0] != "AS_OK" and "changed on disk" not in r[1] and read(k.path) == BOARD, r
    k.saved()


def moment(k, share, text=None):
    """Another program has the file for 50 ms, and with `text` changes it before it lets go, its size and time as before."""
    held, was = threading.Event(), os.stat(k.path).st_mtime_ns

    def other():
        with shut(k.path, share) as fd:
            held.set()
            time.sleep(0.05)
            if text:
                with same_time(fd):
                    os.write(fd, text.encode())
    t = threading.Thread(target=other)
    t.start()
    held.wait()
    try:
        r = k.save()
    finally:
        t.join()
    if text:
        # Else its time alone gives the change away, and this case shows nothing.
        assert os.stat(k.path).st_mtime_ns == was, "the file's time is not as before"
        assert r[0] == "AS_BUSY" and "changed on disk" in r[1] and read(k.path) == text, r
        k.refused("changed on disk", text)
    else:
        assert r[0] == "AS_OK" and LINES[0] not in read(k.path) and LINES[3] in read(k.path), r


def while_written(k, act):
    """Another program does something while the server writes and syncs the new file beside the old one. Gives the answer."""
    folder, seen, stop = os.path.dirname(k.path), [], threading.Event()

    def other():
        while not stop.is_set() and not seen:
            if any(x.startswith(".export") for x in os.listdir(folder)):
                act()
                seen.append(True)
    t = threading.Thread(target=other)
    t.start()
    try:
        r = k.save()
    finally:
        stop.set()
        t.join()
    assert seen, "the new file was not seen"
    return r


def changed_meanwhile(k, old_time):
    def act():
        with open(k.path, "r+b", buffering=0) as f, same_time(f.fileno()) if old_time else contextlib.nullcontext():
            f.seek(BIG.index("(end 1 3)") + 5)
            f.write(b"2")
    was = os.stat(k.path).st_mtime_ns
    r = while_written(k, act)
    assert (os.stat(k.path).st_mtime_ns == was) == old_time, "the file's time is not what this case needs"
    assert r[0] == "AS_BUSY" and "changed on disk" in r[1], r
    assert read(k.path) == BIG.replace("(end 1 3)", "(end 2 3)")


def link_meanwhile(k):
    """The board is a link, and leads to another copy by the time the new file is written."""
    folder = os.path.dirname(k.path)
    first, second = folder + "/first", folder + "/second"
    os.rename(k.path, first)
    write(second, BIG)
    os.symlink("first", k.path)
    k.saved()
    now = read(first)
    os.remove(first)
    write(first, now)
    write(second, now)
    k.drop(1)

    def act():
        os.symlink("second", folder + "/next")
        os.replace(folder + "/next", k.path)
    r = while_written(k, act)
    assert r[0] == "AS_BUSY" and "another file" in r[1] and read(first) == now and read(second) == now, r
    k.saved(1)
    assert os.readlink(k.path) == "second" and read(first) == now


def touched(k):
    os.utime(k.path, (1, 1))
    k.saved()
    k.drop(1)
    k.saved(1)


def changed(k, text):
    write(k.path, text)
    os.utime(k.path, (1, 1))
    k.refused("changed on disk", text)


def after_ours(k):
    """Another program saves right behind the server's own save."""
    k.saved()
    k.drop(1)
    write(k.path, OTHER)
    k.refused("changed on disk", OTHER)


def gone(k):
    os.remove(k.path)
    r = k.save()
    assert r[0] == "AS_BUSY" and "no longer there" in r[1] and not os.path.exists(k.path), r


CASES = {
    "closed": lambda k: kept_shut(k, 0),
    "read only": lambda k: kept_shut(k, 1),
    "closed for a moment": lambda k: moment(k, 0),
    "read only for a moment": lambda k: moment(k, 1),
    "closed for a moment and changed": lambda k: moment(k, 0, OTHER),
    "read only for a moment and changed": lambda k: moment(k, 1, OTHER),
    "a sheet read only for a moment and changed": lambda k: moment(k, 1, OTHER_SHEET),
    "a large board changed while the new file is written": lambda k: changed_meanwhile(k, False),
    "a large board changed then, with its old time": lambda k: changed_meanwhile(k, True),
    "another time": touched,
    "changed, same size": lambda k: changed(k, OTHER),
    "changed, longer": lambda k: changed(k, BOARD + "\n"),
    "changed behind our own save": after_ours,
    "gone": gone,
}
if NT:
    CASES |= {"open": lambda k: kept_shut(k, 3), "open for a moment": lambda k: moment(k, 3), "open for a moment and changed": lambda k: moment(k, 3, OTHER)}
else:
    CASES |= {"a large board whose link changes then": link_meanwhile}
if not NT and os.geteuid() == 0:
    sys.exit("run it as an ordinary user: nothing is closed to root")
assert len(OTHER) == len(BOARD) and OTHER != BOARD and len(OTHER_SHEET) == len(SHEET) and OTHER_SHEET != SHEET
failed = []
with tempfile.TemporaryDirectory() as d:
    for n, (name, run) in enumerate(CASES.items()):
        print(name)
        k = None
        try:
            k = Case(f"{d}/{n}", "sheet" in name, "large" in name)
            run(k)
            left = [x for x in os.listdir(os.path.dirname(k.path)) if x.startswith(".export")]
            assert not left, left
            print("   ok")
        except Exception:
            failed.append(name)
            print("   FAILED", traceback.format_exc().strip().replace("\n", "\n      "))
        finally:
            if k:
                k.end()
                with open(k.log, encoding="utf-8", errors="replace") as f:
                    for line in f.read().splitlines()[1:]:
                        print("   log:", line)
        sys.stdout.flush()
print(f"{len(CASES) - len(failed)} of {len(CASES)} passed" + (", failed: " + "; ".join(failed) if failed else ""))
sys.exit(1 if failed else 0)
