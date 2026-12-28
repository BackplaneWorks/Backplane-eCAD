"""Windows release probe: DLL, sheet_paths samples, optional UNC path to those samples."""
import ctypes as c
import json
from pathlib import Path
import sys


def check(dll, samples, share=None):
    call = c.CDLL(str(dll.resolve())).kb_engine_dispatch
    call.argtypes = [c.c_char_p, c.c_size_t] * 3 + [c.POINTER(c.c_uint64)]

    def dispatch(op, **args):
        data = json.dumps(args).encode()
        buf = c.create_string_buffer(200000)
        size = c.c_uint64()
        call(op, len(op), data, len(data), buf, len(buf), c.byref(size))
        return json.loads(buf.value)

    if share and not str(share).startswith("\\\\"):
        raise ValueError("Expected a UNC samples directory")
    for folder in [samples.resolve()] + ([share] if share else []):
        for case in ("plain", "var"):
            src = folder / case / "v.kicad_sch"
            for spelling in (str(src), src.as_posix()):
                reply = dispatch(b"sch.export_netlist", schematic=spelling)
                refs = [r for r in ("R1", "R7") if f'(ref "{r}")' in reply["netlist"]]
                print(spelling, reply["components"], refs)
                assert reply["components"] == len(refs) == 2, spelling
        if folder == share:
            bom = dispatch(b"sch.export_bom", schematic=str(src))
            assert bom["rows"] == 2 and '"R7"' in bom["csv"], bom
            erc = dispatch(b"SchRunErc", path=str(src))
            assert erc["ok"] and erc["errors"] == 4 and erc["warnings"] == 0, erc
            print("UNC variable BOM and ERC passed")
    if not share:
        print("UNC not run (no share supplied)")


if __name__ == "__main__":
    if sys.platform != "win32":
        raise SystemExit("Run on Windows to exercise both path spellings")
    check(*map(Path, sys.argv[1:]))
