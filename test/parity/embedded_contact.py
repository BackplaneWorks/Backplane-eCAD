"""Validate the released Edgeberry cartridge through embedded IPC.

Usage: embedded_contact.py LIB EDGE_BERRY_TEMPLATE_DIR STEP2GLB (requires NumPy)
"""
import ctypes as c
import os
from pathlib import Path
import sys
import tempfile

import flex_formats

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "pkg/kicad_ipc/test"))
from kipc import Client, ld, one, varint

U = c.c_uint64


class Embedded(Client):
    def __init__(self, library):
        self.name, self.token = "contact-test", ""
        self.lib = c.CDLL(str(library))
        self.server = U()
        assert self.lib.kb_ipc_new(b"gui", c.c_size_t(3), c.byref(self.server)) == 1

    def raw(self, body):
        reply, size, retry, actual = U(), U(), U(), U()
        assert self.lib.kb_ipc_dispatch(
            self.server, body, c.c_size_t(len(body)), U(), c.byref(reply),
            c.byref(size), c.byref(retry)
        ) == 1
        assert size.value and not retry.value
        buf = c.create_string_buffer(size.value)
        assert self.lib.kb_ipc_reply(
            self.server, reply, buf, c.c_size_t(size.value), c.byref(actual)
        ) == 1
        assert actual.value == size.value
        return buf.raw


def check_exports(api, board, folder):
    settings_board = ld(1, b"\x08\x03" + ld(4, board.name))
    for number, ext, read in ((5, "glb", flex_formats.glb), (7, "ply", flex_formats.ply),
                              (8, "stl", flex_formats.stl)):
        counts = []
        for parts in (False, True):
            out = folder / f"board-{parts}.{ext}"
            settings = settings_board + ld(2, str(out))
            switches = (8, 15, 19, 20) if parts else (8, 15, 19)
            flags = b"\x18" + bytes([number]) + b"".join(varint(n << 3) + b"\x01" for n in switches)
            code, why, _, result = api.send("kiapi.backplane.RunBoardStructureExport3D",
                                           ld(1, ld(1, settings) + flags))
            assert code == "AS_OK" and one(result, 1) == 1, (ext, code, why, result[:120])
            counts.append(sum(len(triangles) for triangles in read(out).values()))
        assert 0 < counts[0] < counts[1], (ext, counts)
        print(ext, "triangles without and with parts", counts)


def main(library, template, mesher):
    board = "Edgeberry_cartridge_template.kicad_pcb"
    model = "Edgeberry_Hardware_Cartridge_faceplate.step"
    assert (template / board).is_file() and (template / "faceplate" / model).is_file()
    assert mesher.is_file()
    api = Embedded(library)
    doc = U()
    request = ld(2, str(template / "system.kicad_mbasm")) + ld(
        3, f'(kicad_mbasm (board_instance "unit" (pcb "{board}")))'
    )
    try:
        # Missing helper must fail with the resolved part name. A fallback
        # bounding box would incorrectly pass both calls.
        for helper in [mesher.with_name("absent-step-helper"), mesher]:
            os.environ["BACKPLANE_STEP2GLB"] = str(helper)
            code, why, _, result = api.send("kiapi.backplane.assembly.ValidateMultiBoard", request)
            if helper == mesher:
                assert code == "AS_OK" and one(result, 7), (code, why, result[:100])
            else:
                assert code == "AS_BAD_REQUEST" and model in why, (code, why)
        source = os.fsencode(template / board)
        assert api.lib.kb_doc_open(source, c.c_size_t(len(source)), c.byref(doc)) == 1
        assert api.lib.kb_ipc_attach(api.server, doc, source, c.c_size_t(len(source))) == 1
        with tempfile.TemporaryDirectory() as folder:
            check_exports(api, template / board, Path(folder))
    finally:
        assert api.lib.kb_ipc_close(api.server) == 1
        if doc.value:
            assert api.lib.kb_doc_close(doc) == 1
    print("Embedded STEP contact check passed with missing and working helpers")


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
