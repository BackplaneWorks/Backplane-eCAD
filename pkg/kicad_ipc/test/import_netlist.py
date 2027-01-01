"""Import an exported netlist with one value change on disposable boards."""
from collections import Counter
from pathlib import Path
import os
import re
import shutil
import subprocess
import sys
import tempfile

from kipc import RUNTIME, ld, one, varint
from oracle_diff import B, C, Side


def run(server, board, existing_only=False):
    with tempfile.TemporaryDirectory() as root:
        cli = RUNTIME + "/bin/kicad-cli"
        ref = Side("ki", [cli, "api-server"], root, board)
        local = Side("bp", [server], root, board)
        try:
            folder = Path(ref.dir)
            for sheet in board.parent.rglob("*.kicad_sch"):
                rel = sheet.relative_to(board.parent)
                if any(part.startswith(".") for part in rel.parts):
                    continue
                target = folder / rel
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(sheet, target)
            net = folder / "board.net"
            subprocess.run([cli, "sch", "export", "netlist", "-o", net, folder / board.with_suffix(".kicad_sch").name],
                           check=True, env=dict(os.environ, XDG_CONFIG_HOME=root, XDG_CACHE_HOME=root))
            data = net.read_text()
            changed, n = re.subn(r'(\(comp\s+\(ref "[^"]+"\)\s+\(value )"[^"]*"', r'\1"Review_Test"', data, count=1)
            assert n == 1
            rename = board.stem == "usb-test-board"
            if rename:
                changed = changed.replace('(name "/USB_Output2/ATTACH_N")', '(name "/USB_Output2/RENAME_N")')
            numbered = board.stem == "ecc83-pp"
            if numbered:
                if not existing_only:
                    changed = changed.replace('(name "unconnected-(P5-Pad1)")', '(name "NEW_NET")')
                # Move P6 to the existing ground net, keeping one entry per net.
                changed, count = re.subn(
                    r'\(net\s+\(code "\d+"\)\s+\(name "unconnected-\(P6-Pad1\)"\).*?\(node.*?\n\s*\)\s*\)',
                    '', changed, flags=re.S)
                assert count == 1
                changed = changed.replace('(name "GND")', '(name "GND") (node (ref "P6") (pin "1"))')
            net.write_text(changed)
            for s in (ref, local):
                if s is local:
                    shutil.copy(net, s.dir)
                status, msg, _, out = s.ask(C + "OpenDocument", b"\x08\x03" + ld(2, s.path))
                assert status == "AS_OK", msg
                s.doc = ld(1, one(out, 1))
                assert s.ask(B + "ImportNetlist", s.doc + ld(2, "missing.net"))[0] == "AS_BAD_REQUEST"

            def snapshot():
                st, msg, _, out = local.ask(C + "SaveDocumentToString", local.doc)
                assert st == "AS_OK", msg
                return one(out, 2)

            original = Path(local.path).read_bytes()
            before = snapshot()
            for mode, dry in ((1, True), (2, True), (2, False)):
                results = []
                for s in (ref, local):
                    req = s.doc + ld(2, "board.net") + b"\x18" + varint(dry) + b"\x20" + varint(mode)
                    st, msg, kind, out = s.ask(B + "ImportNetlist", req)
                    assert st == "AS_OK" and kind == B + "ImportNetlistResponse", (st, msg)
                    results.append(([one(out, i, 0) for i in (1, 2, 3)], Counter(one(out, 4).splitlines())))
                (a, x), (b, y) = results
                if numbered:
                    # The demo also differs in library aliases, DNP and sheet metadata.
                    def net_lines(report):
                        return Counter({k: v for k, v in report.items() if k.startswith(
                            (b"Add net ", b"Reconnect", b"Connect", b"Removed unused net "))})
                    x, y = net_lines(x), net_lines(y)
                # KiCad writes its newest format; ours keeps the board's, and says what that cannot hold.
                if int(re.search(rb"\(version (\d+)", original)[1]) < 20260828:
                    x, y = (Counter({k: v for k, v in r.items() if b"'exclude from simulation' attribute" not in k}) for r in (x, y))
                assert a == b and x == y, (a, b, (x-y).most_common(3), (y-x).most_common(3))
                if dry:
                    assert snapshot() == before
                    assert Path(local.path).read_bytes() == original
            applied = snapshot()
            assert b"Review_Test" in applied
            if rename:
                old = b'(net "/USB_Output2/ATTACH_N")'
                new = b'(net "/USB_Output2/RENAME_N")'
                oracle = one(ref.ask(C + "SaveDocumentToString", ref.doc)[3], 2)
                assert old not in applied and old not in oracle
                assert applied.count(new) == oracle.count(new) == before.count(old) == 16
            if numbered:
                for saved in (applied, one(ref.ask(C + "SaveDocumentToString", ref.doc)[3], 2)):
                    # Ours keeps the numbers and the format of an older board; KiCad writes names only.
                    used = set(re.findall(rb'\(net (\d+)[ )]', saved)); said = re.findall(rb'\n\t\(net (\d+) "([^"]*)"\)', saved); names = dict(said)
                    if saved is applied:
                        assert said and len(said) == len(names) and used == set(names), (len(said), used ^ set(names))
                        assert re.search(rb"\(version \d+", saved)[0] == re.search(rb"\(version \d+", original)[0]
                    else:
                        assert not used
                    for part, target in ((b"P5", b"unconnected-(P5-Pad1)" if existing_only else b"NEW_NET"), (b"P6", b"GND")):
                        fp, = [f for f in saved.split(b"(footprint ") if b'"Reference" "' + part + b'"' in f]
                        if saved is applied:
                            code, = set(re.findall(rb'\(net (\d+) "' + re.escape(target) + rb'"\)', fp))
                            assert names[code] == target
                        else:
                            assert b'(net "' + target + b'")' in fp
                assert local.ask(C + "SaveDocument", local.doc)[0] == "AS_OK"
                assert Path(local.path).read_bytes() == applied
            if board.stem == "fm1_main":
                assert applied.count(b"(units") == 227
            # A second preview reads the in-memory result, not the original
            # file. No field or unit edits should still be pending.
            for s in (ref, local):
                req = s.doc + ld(2, "board.net") + b"\x18\x01\x20\x02"
                st, msg, _, out = s.ask(B + "ImportNetlist", req)
                assert st == "AS_OK", msg
                lines = one(out, 4).splitlines()
                assert not any(line.startswith((b"Change ", b"Update ")) for line in lines), s.tag
            assert snapshot() == applied
            assert local.ask("kiapi.backplane.v2.UndoActor", ld(1, '{"doc_id":"pcb"}'))[0] == "AS_OK"
            assert snapshot() == before
            print(board.stem, "existing only" if existing_only else "", "ImportNetlist matched counts and net report lines, UUID/reference dry runs, apply and undo")
        finally:
            local.close()
            ref.c.send("kiapi.backplane.Shutdown", b"\x08\x01")
            ref.p.wait(20)


def units(server):
    """A part whose footprint names its second unit, and a symbol that is not for the board."""
    ident = "00000000-0000-4000-8000-00000000000%d"
    with tempfile.TemporaryDirectory() as root:
        board = Path(root) / "units.kicad_pcb"
        board.write_text(f"""(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4")
 (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (35 "F.Fab" user))
 (footprint "L:P" (layer "F.Cu") (uuid "{ident % 1}") (at 50 50) (path "/{ident % 3}") (property "Reference" "U2" (at 0 0) (layer "F.SilkS")) (property "Value" "V" (at 0 1) (layer "F.Fab")) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu"))))\n""")
        net = f"""(export (version "E") (components
 (comp (ref "U2") (value "V") (footprint "L:P") (sheetpath (names "/") (tstamps "/")) (tstamps "{ident % 2}" "{ident % 3}"))
 (comp (ref "U9") (value "V") (footprint "L:P") (property (name "exclude_from_board")) (sheetpath (names "/") (tstamps "/")) (tstamps "{ident % 4}")))
 (nets (net (code "1") (name "N") (node (ref "U2") (pin "1")))))"""
        got = []
        for tag, command in (("ki", [RUNTIME + "/bin/kicad-cli", "api-server"]), ("bp", [server])):
            s = Side(tag, command, root, board)
            try:
                (Path(s.dir) / "board.net").write_text(net)
                status, msg, _, out = s.ask(C + "OpenDocument", b"\x08\x03" + ld(2, s.path))
                assert status == "AS_OK", msg
                doc = ld(1, one(out, 1))
                st, msg, _, out = s.ask(B + "ImportNetlist", doc + ld(2, "board.net") + b"\x20\x01")
                assert st == "AS_OK", msg
                saved = one(s.ask(C + "SaveDocumentToString", doc)[3], 2).decode()
                got.append(([one(out, i, 0) for i in (1, 2, 3)], saved.count("(footprint "), re.findall(r'\(path "([^"]*)"\)', saved)))
            finally:
                s.close() if hasattr(s, "close") and tag == "bp" else (s.c.send("kiapi.backplane.Shutdown", b"\x08\x01"), s.p.wait(20))
        assert got[0] == got[1] == ([0, 0, 0], 1, ["/" + ident % 2]), got
        print("units: a part is found by any of its units, and one not for the board stays away")


if __name__ == "__main__":
    units(sys.argv[1])
    fcc = Path(sys.argv[2])
    demos = Path(os.environ.get("KICAD_DEMOS", Path(RUNTIME) / "share/kicad/demos"))
    run(sys.argv[1], demos / "ecc83/ecc83-pp.kicad_pcb", existing_only=True)
    for board in (demos / "ecc83/ecc83-pp.kicad_pcb", fcc, fcc.parents[1] / "MVAVE_FM1/boards/fm1_main/fm1_main.kicad_pcb",
                  fcc.parents[1] / "Quad_Power_Profiler/boards/quad_power_profiler/quad_power_profiler.kicad_pcb"):
        run(sys.argv[1], board)
