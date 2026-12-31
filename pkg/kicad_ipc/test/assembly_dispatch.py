"""Compare assembly dispatch and unsaved component moves on copies of ecc83-pp."""
import json
import os
from pathlib import Path
import struct
import sys
import tempfile
import time

from oracle_diff import C, RUNTIME, Side, ld, one


def probe(side):
    # The reference can bind its socket before registering PCB handlers.
    for _ in range(100):
        code, why = side.ask(C + "Ping", b"")[:2]
        if code != "AS_NOT_READY":
            break
        time.sleep(0.05)
    assert code == "AS_OK", (code, why)
    answers = {}
    before = Path(side.path).read_bytes()
    spec = b"\x08\x03" + ld(4, side.file)
    move = "MoveAssemblyComponent"
    tabs = ["OpenAssemblyTab", "ListAssemblyTabs", "ShowAssembly3D"]
    editor = "assembly.OpenMultiBoardEditor"

    def check(label, command, payload):
        code, why, kind, body = side.ask("kiapi.backplane." + command, payload)
        if code == "AS_UNHANDLED":
            why = why.split(";", 1)[0]  # Native discovery hint.
        answers[label] = code, why, kind, body.replace(os.fsencode(side.dir), b"DIR")

    for name in tabs + [editor, move]:
        check("closed " + name, name, b"")
    assert side.ask(C + "OpenDocument", b"\x08\x03" + ld(2, side.path))[0] == "AS_OK"
    for name in tabs + [editor, move]:
        check("open " + name, name, b"")
    for name, field in [(editor, 1), (move, 8)]:
        check("target " + name, name, ld(field, spec))
        check("missing " + name, name, ld(field, b"\x08\x03" + ld(4, "missing.kicad_pcb")))
        check("unnamed " + name, name, ld(field, b"\x08\x03"))

    def request(source, reference="r1", x=15.0000007, angle=90.0, relative=False):
        manifest = {"schema": 1, "instances": [{"id": "main", "source": source}]}
        manifest_path = os.path.join(side.dir, "demo.json")
        base = ld(1, os.path.relpath(manifest_path) if relative else manifest_path) + ld(2, json.dumps(manifest)) + ld(3, "main")
        return base + ld(4, reference) + ld(8, spec) + struct.pack("<BdBdBd", 41, x, 49, 12., 57, angle)

    valid = request(side.file)
    check("missing rotation", move, valid[:-9])
    check("wrong source", move, request("another.kicad_pcb"))
    check("unknown reference", move, request(side.file, "R99"))
    check("coordinate range", move, request(side.file, x=2148.))
    check("finite", move, request(side.file, angle=float("nan")))
    check("zero rotation", move, request(side.file, angle=0.0))
    check("relative manifest", move, request(side.file, relative=True))
    assert one(answers["relative manifest"][3], 1) == 1, answers["relative manifest"]
    check("move", move, valid)
    assert answers["move"][0] == "AS_OK" and one(answers["move"][3], 1) == 1, answers
    body = side.ask("kiapi.backplane.ListAssemblyComponents", ld(1, one(valid, 1)) +
                    ld(2, one(valid, 2)) + ld(3, "main"))[3]
    fp = next(row for row in json.loads(one(body, 6))["components"] if row["reference"] == "R1")
    pose = tuple(fp[key] for key in ("x_mm", "y_mm", "rotation_deg"))
    assert pose == (15.000001, 12., 90.), pose
    assert side.ask(C + "BeginCommit", ld(1, ld(1, spec)))[0] == "AS_OK"
    check("transaction", move, valid)
    assert Path(side.path).read_bytes() == before
    return answers


def run(command, tag, root, board):
    side = Side(tag, command, root, board)
    try:
        return probe(side)
    finally:
        side.close()


if __name__ == "__main__":
    binary, board = map(os.path.abspath, sys.argv[1:3])
    with tempfile.TemporaryDirectory() as root:
        previous = os.getcwd()
        os.chdir(root)
        root = os.getcwd()
        try:
            expected = run([RUNTIME + "/bin/kicad-cli", "api-server"], "ref", root, board)
            actual = run([binary], "new", root, board)
        finally:
            os.chdir(previous)
        for name, reply in expected.items():
            assert actual[name] == reply, (name, reply, actual[name])
        print(len(expected), "assembly replies match, live pose verified, saved boards unchanged")
