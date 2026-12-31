#!/usr/bin/env python3
"""Drives a running editor with KiCad's own embed messages, as a host does: ShowFrame, SelectItems, HideFrame,
SetTheme, SetChrome, SetReservedKeys, GetFrames, Close, and NextEvents on the events socket.
usage: embed-live.py BINARY PROJECT_FOLDER NAME     NAME.kicad_pcb and NAME.kicad_sch are in the folder; a copy is used
BINARY is the app (kicad-blood) or the `embed` example, whose file name starts with "embed": a pane in a host's window.
Linux, macOS and Windows; on Linux run it under an X display of its own."""
import json, os, re, shutil, subprocess, sys, tempfile, threading, time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "pkg", "kicad_ipc", "test"))
from kipc import Client, fields, ld, one, varint  # noqa: E402

from unopened_board import check_requests  # noqa: E402

app, project = (os.path.abspath(p) for p in sys.argv[1:3])
name = sys.argv[3]
EMBEDDED = os.path.basename(app).startswith("embed")
PCB, SCH, VIEW3D, GERBER, SIMULATOR = 1, 2, 5, 7, 8
FRAME_TYPE = {PCB: 3, SCH: 2}
OPENED, CLOSED, SHOWN, HIDDEN, MODIFIED, FOCUS_IN, FOCUS_OUT = 1, 2, 3, 4, 6, 7, 8
DIALOG_OPENED, DIALOG_CLOSED, SELECTION, THEME, EDITED, PLAN, MARKER_CLICKED, DRAWN, KEY, QUIT = 10, 11, 14, 17, 20, 22, 26, 28, 30, 31
E = "kiapi.backplane.embed."

tmp = os.path.realpath(tempfile.mkdtemp(prefix="el"))
work = os.path.join(tmp, "p")
shutil.copytree(project, work)
board, sheet = (os.path.join(work, name + ext) for ext in (".kicad_pcb", ".kicad_sch"))
at = rf"\\.\pipe\el-{os.getpid()}" if os.name == "nt" else os.path.join(tmp, "s")
log = open(os.path.join(tmp, "log"), "w+", errors="replace")
command, env = [app, "--ipc", at, board], dict(os.environ)
if EMBEDDED:
    command, env["KB_EMBED_SOCKET"] = [app, board], at
p = subprocess.Popen(command, env=env, stdin=subprocess.PIPE, stdout=log, stderr=subprocess.STDOUT)


def num(field, value):
    return varint(field << 3) + varint(value)


def said():
    log.flush()
    with open(log.name, errors="replace") as f:
        return f.read()


def ok(what, *more):
    print("ok", what, *more, flush=True)


def words(b, number):
    return [v.decode() for n, _, v in fields(b) if n == number]


def frames(b, number):
    out = []
    for n, _, v in fields(b):
        if n == number:
            out.append({"kind": one(v, 1, 0), "document": one(v, 2).decode(), "modified": bool(one(v, 4, 0)), "shown": bool(one(v, 8, 0))})
    return out


def ask(message, payload=b"", wants="AS_OK", prefix=E, reply=None):
    """The answer's body, asked again while the editor says that it is busy or not ready."""
    end = time.time() + 40
    while True:
        status, why, kind, body = editor.send(prefix + message, payload)
        if status not in ("AS_BUSY", "AS_NOT_READY") or wants == status or time.time() > end:
            break
        time.sleep(0.1)
    assert status == wants, f"{message}: {status} {why}, not {wants}\n{said()[-3000:]}"
    assert wants != "AS_OK" or kind == (reply or prefix + message + "Response"), kind
    return body if wants == "AS_OK" else why


def shown():
    return sorted(f["kind"] for f in frames(ask("GetFrames"), 1) if f["shown"])


def typed_in():
    """The editors that have the keyboard."""
    return [one(f, 1, 0) for n, _, f in fields(ask("GetFrames")) if n == 1 and one(f, 9, 0)]


def act(action, kind=PCB):
    """Runs an action in the board or the schematic editor (KiCad's FrameType, field 100)."""
    status, why, _, body = editor.send("kiapi.common.commands.RunAction", ld(1, action) + num(100, FRAME_TYPE[kind]))
    assert status == "AS_OK" and one(body, 1, 0) == 1, f"{action}: {status} {why} {body}"


def until(what, test):
    end = time.time() + 20
    while not (got := test()):
        assert time.time() < end and p.poll() is None, f"{what}\n{said()[-3000:]}"
        time.sleep(0.05)
    return got


class Events:
    since = 0

    def read(self, wait=0):
        status, why, _, body = events.send(E + "NextEvents", num(1, self.since) + num(2, wait))
        assert status == "AS_OK", why
        assert not one(body, 3, 0), "events were lost"
        self.since = one(body, 2, 0)
        return [v for n, _, v in fields(body) if n == 1]

    def expect(self, what, *wanted):
        """Waits for events that pass each test, in any order. Returns them."""
        found, end, seen = [None] * len(wanted), time.time() + 20, []
        while None in found:
            assert time.time() < end, f"no event: {what}; got {seen}\n{said()[-3000:]}"
            for e in self.read(500):
                seen.append((one(e, 2, 0), one(one(e, 3), 1, 0), one(e, 4), one(e, 5)))
                for i, (kind, test) in enumerate(wanted):
                    if found[i] is None and one(e, 2, 0) == kind and test(e):
                        found[i] = e
        ok("events:", what)
        return found


def of(kind, modified=None):
    def test(e):
        f = one(e, 3)
        return one(f, 1, 0) == kind and (modified is None or bool(one(f, 4, 0)) == modified)
    return test


def says(detail):
    return lambda e: one(e, 4).decode() == detail


def tell(line):
    p.stdin.write(line.encode() + b"\n")
    p.stdin.flush()


def keyboard():
    seen = said().count("Keyboard: ")
    tell("keyboard")
    until("where the keyboard is", lambda: said().count("Keyboard: ") > seen)
    return said().rsplit("Keyboard: ", 1)[1].split()[0]


try:
    editor = Client(at, "embed-live", wait=60)
    until("the board opens", lambda: PCB in shown())
    ok(len(check_requests(editor.send)), "requests name the unopened board")
    address = one(ask("GetFrames"), 7).decode()
    assert address.startswith("ipc://") and address.endswith(".events"), address
    events, log_of = Client(address[6:], "embed-live-events"), Events()
    log_of.expect("the board was opened and shown", (OPENED, of(PCB)), (SHOWN, of(PCB)))
    ok("the events socket is where GetFrames says")

    # Themes
    for mode, detail in ((1, "light"), (2, "dark"), (0, "kicad")):
        answer = ask("SetTheme", num(1, mode))
        assert one(answer, 1, 0) == mode and one(ask("GetFrames"), 8, 0) == mode
        assert mode == 0 or (one(answer, 2, 0), one(answer, 4).decode()) == (mode - 1, detail), answer
        log_of.expect("the theme is " + detail, (THEME, says(detail)))
    ask("SetTheme", num(1, 9), "AS_BAD_REQUEST")
    ok("SetTheme")

    # Toolbars
    bars = lambda b: [bool(one(b, n, 0)) for n in (1, 2, 3, 4)]
    before = bars(ask("SetChrome"))
    assert bars(ask("SetChrome", num(2, 0) + num(4, 0))) == [before[0], False, before[2], False]
    assert bars(ask("SetChrome", num(3, 0))) == [before[0], False, False, False], "what is not named stays"
    assert bars(ask("SetChrome", num(1, 1) + num(2, 1) + num(3, 1) + num(4, 1))) == [True] * 4
    ok("SetChrome")

    # Keys of the host
    assert words(ask("SetReservedKeys", ld(1, "ctrl+k") + ld(1, "Ctrl+Shift+Tab")), 1) == ["Ctrl+K", "Ctrl+Shift+Tab"]
    assert words(ask("GetFrames"), 6) == ["Ctrl+K", "Ctrl+Shift+Tab"]
    ask("SetReservedKeys", ld(1, "Ctrl+Nonsense"), "AS_BAD_REQUEST")
    assert words(ask("GetFrames"), 6) == ["Ctrl+K", "Ctrl+Shift+Tab"], "a refused list changes nothing"
    ok("SetReservedKeys")

    # Editors
    if EMBEDDED:
        tell("focus")
        assert keyboard() == "host"
        until("no editor has the keyboard", lambda: typed_in() == [])
    answer = ask("ShowFrame", num(1, SCH) + ld(2, sheet))
    assert one(one(answer, 1), 1, 0) == SCH and os.path.samefile(one(one(answer, 1), 2).decode(), sheet), answer
    assert SCH in shown() and frames(answer, 2)
    [_, _, e] = log_of.expect("the schematic was opened, shown and drawn", (OPENED, of(SCH)), (SHOWN, of(SCH)), (DRAWN, of(SCH)))
    drawn = json.loads(one(e, 4))
    assert drawn["ms"] >= 0 and min(drawn["canvas"]) > 200, drawn
    if EMBEDDED:
        assert keyboard() == "host", "ShowFrame took the keyboard from the host"
        ask("ShowFrame", num(1, SCH) + num(4, 1))
        until("ShowFrame with focus gives the editor the keyboard", lambda: keyboard() == "editor")
        log_of.expect("the schematic has the keyboard", (FOCUS_IN, of(SCH)))
        assert typed_in() == [SCH]
        tell("key " + ("cmd-k" if sys.platform == "darwin" else "ctrl-k"))
        [e] = log_of.expect("a key of the host pressed in the editor", (KEY, lambda e: one(e, 11)))
        assert one(one(e, 11), 5).decode() == "Ctrl+K" and one(one(e, 11), 1, 0) == 0
        tell("focus")
        log_of.expect("the host took it back", (FOCUS_OUT, of(SCH)))
        ok("the keyboard stays with the host unless it is given away")
    ask("ShowFrame", num(1, 6), "AS_BAD_REQUEST")
    for kind, what in ((SIMULATOR, "simulator"), (VIEW3D, "3D view"), (GERBER, "Gerber viewer"), (PCB, "board")):
        ask("ShowFrame", num(1, kind))
        until("the %s is shown" % what, lambda: kind in shown())
        ok("ShowFrame:", what)

    # Selecting: the first parts of the board, one that is not there, and a net
    parts = [r for r in ("R1", "C1", "U1") if f'"{r}"' in open(board, encoding="utf-8").read()]
    for kind in (SCH, PCB):
        ask("ShowFrame", num(1, kind))
        answer = ask("SelectItems", num(1, kind) + b"".join(ld(2, r) for r in parts + ["NOPE9"]) + ld(3, "GND") + ld(4, parts[0] + ".1") + ld(4, parts[0] + ".99") + num(5, 1))
        found, lost = one(answer, 1), one(answer, 2)
        assert (words(found, 1), words(found, 2), words(found, 3)) == (parts, ["GND"], [parts[0] + ".1"]), found
        assert (words(lost, 1), words(lost, 3)) == (["NOPE9"], [parts[0] + ".99"]) and one(answer, 3, 0) == kind, lost
        assert not [e for e in log_of.read(700) if one(e, 2, 0) == SELECTION], "a host is not told of what it selected itself"
        act("common.Interactive.selectAll", kind)
        log_of.expect("a selection made in the editor", (SELECTION, lambda e: of(kind)(e) and parts[0] in words(one(e, 5), 1)))
    # A net on a sheet: its wires and labels, and its pins, those of its power symbols too, but no part as a whole
    ask("ShowFrame", num(1, SCH))
    ask("SelectItems", num(1, SCH) + ld(3, "GND"))
    chosen = one(ask("CommentSelection", num(1, SCH) + num(3, 1)), 2)
    items = [(one(v, 1).decode(), one(v, 4).decode(), one(v, 5).decode()) for n, _, v in fields(chosen) if n == 3]
    kinds = {k for k, _, _ in items}
    assert {"SCH_PIN", "SCH_LINE"} <= kinds and not kinds & {"SCH_SYMBOL", "SCH_SHEET"}, kinds
    assert {net for _, _, net in items} == {"GND"}, items
    pins = [pin for _, pin, _ in items if pin]
    assert any(p.startswith("#PWR") for p in pins) and any(not p.startswith("#") for p in pins), pins
    ok("a net on a sheet:", len(items), "items,", len(pins), "pins")
    ask("SelectItems", num(1, VIEW3D), "AS_UNHANDLED")
    ok("SelectItems", parts)

    # A dialog
    if EMBEDDED:
        ask("ShowFrame", num(1, PCB) + num(4, 1))
        act("pcbnew.EditorControl.boardSetup")
        log_of.expect("a dialog opened", (DIALOG_OPENED, says("Board Setup")))
        assert "dialog" in ask("ShowFrame", num(1, SCH), "AS_BUSY")
        tell("key escape")
        log_of.expect("and closed", (DIALOG_CLOSED, says("Board Setup")))

    # CommentSelection after SelectItems by UUID, and ClickMarker (host + DRC -> ET_MARKER_CLICKED)
    ask("ShowFrame", num(1, PCB) + num(4, 1))
    btxt = open(board, errors="replace").read()
    fp_uuid = None
    for m in re.finditer(r'\(footprint\s+"[^"]+"', btxt):
        chunk = btxt[m.start():m.start() + 1200]
        if f'(property "Reference" "{parts[0]}"' in chunk:
            mu = re.search(r'\t\t\(uuid "([^"]+)"\)', chunk)
            if mu:
                fp_uuid = mu.group(1)
                break
    assert fp_uuid, f"could not find footprint UUID for {parts[0]}"
    ask("SelectItems", num(1, PCB) + ld(6, ld(1, fp_uuid)) + num(5, 1))
    cmt_resp = ask("CommentSelection", num(1, PCB) + ld(2, "embed uuid check") + num(3, 0))
    cmt = one(cmt_resp, 2, b"")
    cmt_ids = [one(v, 2, b"").decode() for n, _, v in fields(cmt) if n == 3]
    cmt_refs = [one(v, 3, b"").decode() for n, _, v in fields(cmt) if n == 3]
    cmt_png = one(cmt, 8, b"").decode()
    assert fp_uuid in cmt_ids and parts[0] in cmt_refs, (cmt_ids, cmt_refs)
    assert cmt_png and os.path.isfile(cmt_png) and os.path.getsize(cmt_png) > 100, cmt_png
    ok("CommentSelection by UUID", parts[0], fp_uuid)

    hm = ld(1, "f-embed") + ld(2, "Review " + parts[0]) + ld(3, "warning") + ld(4, num(1, 100_000_000) + num(2, 100_000_000))
    assert one(ask("SetHostMarkers", num(1, PCB) + ld(2, "review") + ld(3, hm)), 1, 0) == 1
    assert one(ask("ClickMarker", num(1, PCB) + num(3, 1) + ld(4, ld(1, "review") + ld(2, "f-embed"))), 1, 0) > 0
    log_of.expect("host marker clicked", (MARKER_CLICKED, lambda e: True))
    ask("RunChecks", num(1, PCB))
    drc_markers = []
    for _ in range(30):
        time.sleep(0.3)
        drc_markers = [v for n, _, v in fields(ask("GetMarkers", num(1, PCB) + num(2, 0))) if n == 1]
        if drc_markers:
            break
    if drc_markers:
        m_id = one(one(drc_markers[0], 9, b""), 1, b"").decode()
        assert m_id and one(ask("ClickMarker", num(1, PCB) + ld(2, ld(1, m_id)) + num(3, 1)), 1, 0) > 0
        log_of.expect("DRC marker clicked", (MARKER_CLICKED, lambda e: True))
    ok("ClickMarker + ET_MARKER_CLICKED", len(drc_markers), "DRC markers")

    # Someone else writes the routing plan
    with open(os.path.splitext(board)[0] + ".kicad_plan", "w") as f:
        json.dump({
            "format": 1, "revision": 1, "board": os.path.basename(board),
            "layers": [{"layer": "F.Cu", "role": "signal", "status": "approved", "note": ""}],
            "groups": [{"id": "g-1", "name": "GND", "color": "#e8a33d", "nets": ["GND"], "diff_pairs": [], "netclass": "", "max_skew": 0.0, "max_length": 0.0, "status": "approved", "locked": False}],
            "corridors": [{"id": "c1", "group": "g-1", "layer": "F.Cu", "order": 1, "path": [[10, 10], [20, 10]], "width": 1.0, "from": [], "to": [], "vias": [], "escapes": [], "status": "approved", "locked": False, "author": "agent:a", "notes": []}],
            "planes": [], "splits": [], "notes": [], "constraints": [],
            "history": [{"revision": 1, "actor": "agent:a", "op": "add", "items": ["c1"]}],
        }, f)
    log_of.expect("the routing plan changed", (PLAN, lambda e: json.loads(one(e, 4))["actor"] == "agent:a"))

    # A change, and closing with it
    ask("SelectItems", num(1, PCB) + ld(2, parts[0]))
    act("common.Interactive.delete")
    log_of.expect("an edit that is not saved", (EDITED, lambda e: True), (MODIFIED, of(PCB, True)))
    before = open(board, "rb").read()
    ask("Close", num(1, 0) + num(2, PCB), "AS_BAD_REQUEST")
    assert PCB in shown() and any(f["modified"] for f in frames(ask("GetFrames"), 1))
    ok("Close refuses what is not saved")
    act("common.Interactive.undo")
    log_of.expect("undone", (MODIFIED, of(PCB, False)))
    act("common.Interactive.redo")
    log_of.expect("done again", (MODIFIED, of(PCB, True)))

    # SelectItems in plan view
    plan_spec = ld(1, num(1, 3) + ld(4, board))
    ask("SelectPlanItems", plan_spec + ld(2, "c1") + num(3, 1), prefix="kiapi.backplane.plan.")
    assert one(ask("GetPlan", plan_spec, prefix="kiapi.backplane.plan.", reply="kiapi.backplane.plan.PlanResponse"), 3, 0) == 1
    pv_sel = ask("SelectItems", num(1, PCB) + ld(2, parts[1]) + num(5, 1))
    assert parts[1] in words(one(pv_sel, 1), 1), pv_sel
    assert one(ask("GetPlan", plan_spec, prefix="kiapi.backplane.plan.", reply="kiapi.backplane.plan.PlanResponse"), 3, 0) == 1
    ok("SelectItems in plan view", parts[1])

    # Hiding
    ask("ShowFrame", num(1, SCH))
    left = frames(ask("HideFrame", num(1, SCH)), 1)
    assert not any(f["kind"] == SCH and f["shown"] for f in left), left
    log_of.expect("the schematic was hidden", (HIDDEN, of(SCH)))
    ask("HideFrame", num(1, GERBER))
    assert GERBER not in shown()
    ask("HideFrame", num(1, 3), "AS_BAD_REQUEST")
    ask("HideFrame", num(1, PCB) + num(2, 42), "AS_BAD_REQUEST")
    ask("ShowFrame", num(1, SCH))
    assert SCH in shown()
    ok("HideFrame")

    # Closing one editor, saved
    gone = frames(ask("Close", num(1, 1) + num(2, PCB)), 1)
    assert [f["kind"] for f in gone] == [PCB], gone
    now = open(board, "rb").read()
    assert now != before and f'"Reference" "{parts[0]}"'.encode() not in now, "Close did not save the board"
    log_of.expect("the board was closed", (CLOSED, of(PCB)))
    assert PCB not in shown()
    assert p.poll() is None
    ok("Close saves and closes one editor")

    # And all
    if EMBEDDED:
        ask("Close", num(1, 2), "AS_UNHANDLED")
        ask("GetFrames")
        ok("a host's window is not closed with the editors")
        p.terminate()
        p.wait(10)
    else:
        last = []

        def listen():
            try:
                while not any(one(e, 2, 0) == QUIT for e in last):
                    last.extend(log_of.read(20000))
            except OSError:
                pass
            except EOFError:
                pass

        reader = threading.Thread(target=listen)
        reader.start()
        answer = ask("Close", num(1, 2))
        assert one(answer, 2, 0) == 1, answer
        assert p.wait(20) == 0, said()[-3000:]
        reader.join(20)
        assert any(one(e, 2, 0) == QUIT and says("host")(e) for e in last), last
        ok("Close ends the program, and says so first")
    assert "panicked" not in said(), said()[-3000:]
finally:
    if p.poll() is None:
        p.kill()
        p.wait(10)
    log.close()
shutil.rmtree(tmp, ignore_errors=True)
print("all passed")
