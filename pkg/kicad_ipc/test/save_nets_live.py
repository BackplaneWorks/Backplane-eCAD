"""Save a board over IPC after one unrelated edit, with `kicad-cli api-server` and with the Blood server, and compare
the net of every track, arc and via in the two files. Loose copper that touches another net must be saved on that net.

usage: python3 save_nets_live.py SERVER_BINARY [BOARD.kicad_pcb ...]   boards are copied, never written.
Without boards it uses made ones: chains of loose tracks, vias between two nets, copper held by pads of two nets."""
from pathlib import Path
import random
import re
import sys
import tempfile

from kipc import RUNTIME, ld, varint
from oracle_diff import C, Side


def lists(text):
    """The text of each top-level track, arc and via."""
    depth, start, quoted, i = 0, 0, False, 0
    while i < len(text):
        ch = text[i]
        if quoted:
            i += ch == "\\"
            quoted = ch != '"'
        elif ch == '"':
            quoted = True
        elif ch == "(":
            depth += 1
            if depth == 2:
                start = i
        elif ch == ")":
            if depth == 2 and re.match(r"\((segment|arc|via)\s", text[start:start + 9]):
                yield text[start:i + 1]
            depth -= 1
        i += 1


def nets(text):
    """{uuid: net name} of the routed copper of a board file, numbered nets by their name."""
    names = dict(re.findall(r'^\s*\(net (\d+) "([^"]*)"\)', text, re.M))
    out = {}
    for body in lists(text):
        uid = re.search(r'\((?:uuid|tstamp) "?([0-9a-fA-F-]{36})', body)
        net = re.search(r'\(net (?:"((?:[^"\\]|\\.)*)"|(\d+))', body)
        if uid:
            out[uid[1].lower()] = "" if not net else net[1] if net[1] is not None else names.get(net[2], "")
    return out


def made(seed):
    rng = random.Random(seed)
    uid = lambda: "%08x-0000-4000-8000-%012x" % (rng.getrandbits(32), rng.getrandbits(48))
    out = ['(kicad_pcb\n\t(version 20241229)\n\t(generator "pcbnew")\n\t(general (thickness 1.6))\n\t(paper "A4")\n'
           '\t(layers\n\t\t(0 "F.Cu" signal)\n\t\t(2 "B.Cu" signal)\n\t\t(25 "Edge.Cuts" user)\n\t)\n'
           '\t(net 0 "")\n\t(net 1 "A")\n\t(net 2 "B")\n\t(net 3 "C")']
    for row in range(12):
        x, y = 20.0, 20.0 + row * 5
        for _ in range(rng.randint(1, 5)):
            to = x + rng.choice((2, 3, 4))
            out.append('\t(segment\n\t\t(start %g %g)\n\t\t(end %g %g)\n\t\t(width 0.25)\n\t\t(layer "%s")\n\t\t(net %d)\n'
                       '\t\t(uuid "%s")\n\t)' % (x, y, to, y, rng.choice(("F.Cu", "F.Cu", "B.Cu")), rng.randint(0, 3), uid()))
            if rng.random() < .3:
                out.append('\t(via\n\t\t(at %g %g)\n\t\t(size 0.6)\n\t\t(drill 0.3)\n\t\t(layers "F.Cu" "B.Cu")\n\t\t(net %d)\n'
                           '\t\t(uuid "%s")\n\t)' % (to, y, rng.randint(0, 3), uid()))
            x = to
        for at in [20.0] * (rng.random() < .5) + [x] * (rng.random() < .3):
            n = rng.randint(1, 3)
            out.append('\t(footprint "P"\n\t\t(layer "F.Cu")\n\t\t(uuid "%s")\n\t\t(at %g %g)\n\t\t(pad "1" smd rect\n\t\t\t(at 0 0)\n'
                       '\t\t\t(size 1 1)\n\t\t\t(layers "F.Cu")\n\t\t\t(net %d "%s")\n\t\t\t(uuid "%s")\n\t\t)\n\t)'
                       % (uid(), at, y, n, " ABC"[n], uid()))
    return "\n".join(out) + "\n)\n"


def saved(tag, argv, root, board):
    side = Side(tag, argv, root, board)
    try:
        status, words, _, _ = side.ask(C + "OpenDocument", varint(8) + varint(3) + ld(2, side.path))
        assert status == "AS_OK", (tag, status, words)
        doc = varint(8) + varint(3) + ld(4, side.file)
        pos = lambda x, y: varint(8) + varint(x) + varint(16) + varint(y)
        # A track without a net, far away from everything.
        new = (ld(1, ld(1, "aaaaaaaa-0000-4000-8000-000000000001")) + ld(2, pos(900000000, 900000000)) + ld(3, pos(903000000, 900000000))
               + ld(4, varint(8) + varint(200000)) + varint(48) + varint(3))
        track = ld(2, ld(1, "type.googleapis.com/kiapi.board.types.Track") + ld(2, new))
        status, words, _, _ = side.ask(C + "CreateItems", ld(1, ld(1, doc)) + track)
        assert status == "AS_OK", (tag, status, words)
        status, words, _, _ = side.ask(C + "SaveDocument", ld(1, doc))
        assert status == "AS_OK", (tag, status, words)
        return nets(Path(side.path).read_text())
    finally:
        side.p.kill()
        side.p.wait()


def main(server, boards):
    bad = turned = 0
    own = not boards
    with tempfile.TemporaryDirectory(prefix="savenets") as top:
        for seed in range(12 if own else 0):
            at = Path(top) / ("made%d.kicad_pcb" % seed)
            at.write_text(made(seed))
            boards.append(at)
        for board in map(Path, boards):
            before = nets(board.read_text())
            with tempfile.TemporaryDirectory(prefix="sn", dir=top) as root:
                want = saved("k", [RUNTIME + "/bin/kicad-cli", "api-server"], root, str(board))
                got = saved("b", [server], root, str(board))
            wrong = [u for u in want.keys() | got.keys() if want.get(u) != got.get(u)]
            moved = sum(want.get(u) != before[u] for u in before)
            turned += moved
            bad += bool(wrong)
            print("%s: %d routed, %d given another net by KiCad, %d differ" % (board.name, len(want), moved, len(wrong)),
                  [(u, before.get(u), want.get(u), got.get(u)) for u in wrong[:4]] if wrong else "", flush=True)
    print("%d boards, %d differ; %d items changed net" % (len(boards), bad, turned))
    assert turned or not own, "no made board had loose copper: the check proves nothing"
    return bad


if __name__ == "__main__":
    sys.exit(bool(main(sys.argv[1], sys.argv[2:])))
