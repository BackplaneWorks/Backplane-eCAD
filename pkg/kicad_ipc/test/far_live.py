"""An item sent to a place that KiCad cannot hold is refused by this server, and nothing of it is written. Every place and
length of one item of each kind in the file is tried, in UpdateItems and CreateItems. KiCad puts it at the last place it has.

usage: python3 far_live.py SERVER FILE.kicad_pcb|FILE.kicad_sch ... [--kicad KICAD_CLI]   (files are copied, never written)"""
import os, re, shutil, subprocess, sys, tempfile, time, uuid
from pathlib import Path
from kipc import Client, decode, encode, fields, ld, one, varint

C = "kiapi.common.commands."
FAR = 5_000_000_000_000
PLACE = re.compile(r"\b(x_nm|y_nm|value_nm): -?\d+")


def texts(reply):
    return [(one(a, 1).decode().rsplit("/", 1)[-1], one(a, 2)) for n, _, a in fields(reply) if n == 3]


def run(argv, source, strict):
    board = source.suffix == ".kicad_pcb"
    with tempfile.TemporaryDirectory() as root:
        shutil.copytree(source.parent, Path(root) / "p", ignore=lambda d, names: [n for n in names if os.path.getsize(os.path.join(d, n)) > 30e6])
        path, sock = Path(root) / "p" / source.name, root + "/s"
        proc = subprocess.Popen(argv + ["--socket", sock, "--parent-pid", str(os.getpid())], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            client = Client(sock)
            kind = b"\x08" + varint(3 if board else 1)
            for _ in range(100):
                status, why, _, reply = client.send(C + "OpenDocument", kind + ld(2, str(path)))
                if status != "AS_NOT_READY":
                    break
                time.sleep(.2)
            assert status == "AS_OK", why
            doc = one(reply, 1)
            head = ld(1, ld(1, doc))

            def whole():
                status, why, _, reply = client.send(C + "SaveDocumentToString", ld(1, doc))
                assert status == "AS_OK", why
                return one(reply, 2)

            seen, wrong, tried = {}, [], 0
            for number in range(1, 64):
                status, _, _, reply = client.send(C + "GetItems", head + ld(2, varint(number)))
                for name, body in texts(reply) if status == "AS_OK" else []:
                    # The one with the most kinds of places in it, as far as that is cheap to tell.
                    if len(body) < 60000 and len(body) > len(seen.get(name, b"")):
                        seen[name] = body
            before = whole()
            for name, body in sorted(seen.items()):
                text = decode(name, body)
                spots = list(PLACE.finditer(text))
                answers = {}
                for spot in spots[:40]:
                    far = text[:spot.start()] + f"{spot[1]}: {FAR}" + text[spot.end():]
                    for command in ("UpdateItems", "CreateItems"):
                        if command == "CreateItems":
                            far = re.sub(r'value: "[0-9a-f-]{36}"', f'value: "{uuid.uuid4()}"', far, count=1)
                        item = ld(1, "type.googleapis.com/" + name) + ld(2, encode(name, far))
                        status, why, _, reply = client.send(C + command, head + ld(2, item))
                        row = one(one(reply, 3), 1)
                        code = one(row, 1, 0) if status == "AS_OK" else status
                        answers[command, code] = answers.get((command, code), 0) + 1
                        tried += 1
                        if strict and not (code == 7 and b"further than KiCad can go" in one(row, 2)):
                            wrong.append((name, command, spot[0], text[:spot.start()].count("\n"), code, one(row, 2), why))
                        if not strict:
                            client.send(C + "RevertDocument", ld(1, doc))
                print(f"  {name}: {len(spots)} places", answers)
            if strict:
                assert whole() == before, "the file is not as it was"
                assert not wrong, "\n".join(map(str, wrong[:20]))
                assert tried, "nothing was tried"
            print(source.name, tried, "tries", "refused, nothing written" if strict else "as KiCad answers them")
        finally:
            proc.kill()
            proc.wait()


if __name__ == "__main__":
    args = sys.argv[1:]
    kicad = args[args.index("--kicad") + 1] if "--kicad" in args else None
    for file in [Path(a).resolve() for a in args[1:] if a.endswith((".kicad_pcb", ".kicad_sch"))]:
        run([args[0]], file, True)
        if kicad:
            run([kicad, "api-server"], file, False)
