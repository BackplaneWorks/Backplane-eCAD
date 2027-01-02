"""The libraries of the host's package, for agents in a document that is open in the host, on a machine without KiCad or
library tables of the person's own. Usage: ipc_package.py LIB"""
import ctypes as c, os, re, sys, tempfile, time
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "pkg/kicad_ipc/test"))

tmp = tempfile.TemporaryDirectory()
root = Path(tmp.name).resolve()
# Set before the library starts: it reads the environment of the process.
for key in list(os.environ):
    if key.startswith("KICAD") or key.startswith("BACKPLANE"): del os.environ[key]
for key in ("HOME", "USERPROFILE", "APPDATA", "XDG_CONFIG_HOME", "ProgramFiles"): os.environ[key] = str(root / "person")
from kipc import Client, ld, one, varint  # noqa: E402

lib, U, Z = c.CDLL(str(Path(sys.argv[1]).resolve())), c.c_uint64, c.c_size_t
header = (Path(__file__).resolve().parents[1] / "kicad_blood.h").read_text()
OK, BUSY = (int(re.search(rf"#define KB_{n} \(?(-?\d+)\)?", header)[1]) for n in ("OK", "E_BUSY"))
DOCS, TYPES = "kiapi.common.commands.", "type.googleapis.com/kiapi.schematic.types."


def s(text):
    raw = text if isinstance(text, bytes) else text.encode()
    return raw, Z(len(raw))


def patient(call):
    while (rc := call()) == BUSY: time.sleep(0.0002)
    return rc


class Agent(Client):
    def __init__(self, server): self.server, self.name, self.token = server, "agent:a", ""
    def raw(self, body):
        reply, size, retry, n = U(), U(), U(), U()
        assert patient(lambda: lib.kb_ipc_dispatch(self.server, *s(body), U(0), c.byref(reply), c.byref(size), c.byref(retry))) == OK
        buf = c.create_string_buffer(size.value)
        assert patient(lambda: lib.kb_ipc_reply(self.server, reply, buf, Z(size.value), c.byref(n))) == OK
        return buf.raw


SYMBOL = '(symbol "Part" (pin_numbers (hide yes)) (exclude_from_sim no) (in_bom yes) (on_board yes) ' \
    '(property "Reference" "R" (at 0 2 0) (effects (font (size 1.27 1.27)))) (property "Value" "Part" (at 0 0 0) (effects (font (size 1.27 1.27)))) ' \
    '(symbol "Part_1_1" (pin passive line (at 0 3.81 270) (length 1.27) (name "" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))))'
# The folders of a package, where a library is found by its table and by nothing else.
for sub in ("bin", "share/kicad/template", "share/kicad/symbols", "person"): (root / ("" if sub == "person" else "app dir") / sub).mkdir(parents=True)
share = root / "app dir/share/kicad"
(share / "symbols/OnlyHere.kicad_sym").write_text(f'(kicad_symbol_lib (version 20241209) (generator "test") {SYMBOL})\n')
(share / "template/sym-lib-table").write_text('(sym_lib_table\n  (version 7)\n  (lib (name "OnlyHere")(type "KiCad")(uri "${KICAD10_SYMBOL_DIR}/OnlyHere.kicad_sym")(options "")(descr ""))\n)\n')
sheet = root / "s.kicad_sch"
sheet.write_text('(kicad_sch (version 20250114) (generator "test") (generator_version "9.0") (uuid "00000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols) (sheet_instances (path "/" (page "1"))))\n')

server, doc = U(), U()
assert lib.kb_ipc_new(*s("gui"), c.byref(server)) == OK
assert lib.kb_doc_open(*s(str(sheet)), c.byref(doc)) == OK
assert patient(lambda: lib.kb_ipc_attach(server, doc, *s(str(sheet)))) == OK
agent = Agent(server)


which = varint(8) + varint(1) + ld(4, str(sheet))


def saved(): return agent.send(DOCS + "SaveDocumentToString", ld(1, which))[3]


def add():
    at = b"\x08" + varint(40000000) + b"\x10" + varint(20000000)
    part = ld(1, TYPES + "SchematicSymbolInstance")
    item = part + ld(2, ld(3, at) + ld(22, ld(1, "OnlyHere") + ld(2, "Part")) + ld(7, ld(2, "Reference") + ld(3, ld(5, "R1"))) + ld(13, b"\x08\x01"))
    return agent.send(DOCS + "CreateItems", ld(1, ld(1, which)) + ld(2, item))


before = add()
assert b"OnlyHere" not in saved(), before
assert patient(lambda: lib.kb_ipc_package(server, *s(str(root / "app dir/bin/libkicad_blood.so")))) == OK
after = add()
assert after[0] == "AS_OK", after
text = saved()
assert b'(lib_id "OnlyHere:Part")' in text and b'(pin passive line' in text, (after, text[:2000])
assert lib.kb_ipc_close(server) == OK
print("the package's libraries in the host passed")
