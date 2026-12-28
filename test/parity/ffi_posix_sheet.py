"""Run on POSIX with the built library and the sheet_paths sample directory."""
import ctypes as c
import json
from pathlib import Path
import shutil
import sys
import tempfile


def main():
    call = c.CDLL(str(Path(sys.argv[1]).resolve())).kb_engine_dispatch
    call.argtypes = [c.c_char_p, c.c_size_t] * 3 + [c.POINTER(c.c_uint64)]
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp).resolve() / "copy"
        shutil.copytree(Path(sys.argv[2]) / "plain", folder)
        src = (folder / "v.kicad_sch").rename(folder / r"sub\Leaf.kicad_sch")
        op = b"sch.export_netlist"
        data = json.dumps({"schematic": str(src)}).encode()
        buf = c.create_string_buffer(200000)
        size = c.c_uint64()
        call(op, len(op), data, len(data), buf, len(buf), c.byref(size))
        reply = json.loads(buf.value)
        assert reply.get("components") == 2, reply.get("error", reply.get("components"))
        print("PASS literal POSIX backslash, two components")


if __name__ == "__main__":
    main()
