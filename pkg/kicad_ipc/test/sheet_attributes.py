"""Compare SheetSymbol styling and custom properties live and after reopening."""
from pathlib import Path
import os
import shutil
import sys
import tempfile

from kipc import Client, fields, ld, one
from library_acceptance import SAMPLE
from sch_label_text_diff import (COMMON, SCH_TYPES, dbl, decode_double, num,
                                 sch_field, start_server, xy)


def style(width, locked, red, value):
    color = dbl(1, red / 255) + dbl(2, 0.0) + dbl(3, 1.0) + dbl(4, 0.5)
    border = ld(1, num(1, width)) + num(2, 2) + ld(3, color)
    fill = num(1, 3) + ld(2, color)
    return (ld(4, border) + ld(5, fill) + num(6, locked)
            + ld(18, ld(1, "part") + ld(2, value)))


def attrs(sheet):
    def rgba(msg):
        return tuple(decode_double(one(msg, k, bytes(8))) for k in range(1, 5))
    stroke, fill = one(sheet, 4), one(sheet, 5)
    return (one(one(stroke, 1), 1), one(stroke, 2), rgba(one(stroke, 3)),
            one(fill, 1), rgba(one(fill, 2)), one(sheet, 6),
            [(one(v, 1), one(v, 2)) for n, _, v in fields(sheet) if n == 18])


def run(binary, oracle):
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        project = root / SAMPLE.name
        for ext in (".kicad_pro", ".kicad_sch"):
            shutil.copyfile(SAMPLE.with_suffix(ext), project.with_suffix(ext))
        shutil.copyfile(SAMPLE.parent.parent / "daughter" / "daughter.kicad_sch", root / "child.kicad_sch")
        results = []
        for reopen in (False, True):
            sock = str(root / ("again" if reopen else "first"))
            proc = start_server(binary, sock, oracle)
            try:
                client = Client(sock)

                def ask(name, body):
                    code, message, _, data = client.send(COMMON + name, body)
                    assert code == "AS_OK", (name, code, message)
                    return data

                opened = ask("OpenDocument", num(1, 1) + ld(2, str(project.with_suffix(".kicad_sch"))))
                doc = ld(1, one(opened, 1))

                def read():
                    return one(one(ask("GetItems", ld(1, doc) + num(2, 37)), 3), 2)

                def write(command, body):
                    token = one(ask("BeginCommit", ld(1, doc)), 1)
                    item = ld(1, SCH_TYPES + "SheetSymbol") + ld(2, body)
                    row = one(ask(command, ld(1, doc) + ld(2, item)), 3)
                    assert one(one(row, 1), 1) == 1, (command, one(row, 1))
                    ask("EndCommit", ld(1, token) + num(2, 1) + ld(4, doc))
                    results.append(attrs(read()))

                if not reopen:
                    base = ld(2, xy(10000000, 10000000)) + ld(3, xy(20000000, 10000000))
                    base += ld(7, sch_field("Sheetname", "Child", (10000000, 9000000)))
                    base += ld(8, sch_field("Sheetfile", "child.kicad_sch", (10000000, 21000000), 1))
                    write("CreateItems", base + style(250000, 2, 51, "first"))
                    write("UpdateItems", ld(1, one(read(), 1)) + base + style(400000, 1, 102, "second"))
                    ask("SaveDocument", doc)
                else:
                    results.append(attrs(read()))
            finally:
                proc.terminate()
                proc.wait(timeout=10)
        return results


if __name__ == "__main__":
    expected = run(os.environ["KICAD_CLI"], True)
    print("KiCad", expected, flush=True)
    actual = run(sys.argv[1], False)
    assert expected == actual, actual
    print("Sheet attributes matched after creation, update and reopen")
