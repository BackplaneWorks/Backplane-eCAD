"""library_save_live.py PACKAGE [KICAD_CLI] [--refused|--saved]: a part read from a library is sent back over the API as it was and with other
keywords. --refused: every item is refused with a reason and no byte of the library changes. --saved: every item is stored, nothing is lost and the
new keywords read back. Without either, the package's `library-save-definition` capability says which. Works in a throwaway project."""
import os, re, subprocess, sys, tempfile, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from kipc import Client, ld, one, fields, varint
args = [v for v in sys.argv[1:] if not v.startswith("--")]; modes = [v for v in sys.argv[1:] if v.startswith("--")]
assert args and all(v in ("--refused", "--saved") for v in modes) and len(modes) < 2, __doc__
pkg = os.path.abspath(args[0]); kicad = args[1] if len(args) > 1 else ""; x = ".exe" if os.name == "nt" else ""
num = lambda i, v: varint(i << 3) + varint(v)
SYM = '''(kicad_symbol_lib (version 20241209) (generator "kicad_symbol_editor") (generator_version "9.0")
 (symbol "R" (pin_numbers (hide yes)) (in_bom yes) (on_board yes)
  (property "Reference" "R" (at 2 0 90) (effects (font (size 1.27 1.27)))) (property "Value" "R" (at 0 0 90) (effects (font (size 1.27 1.27))))
  (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes))) (property "Datasheet" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (symbol "R_0_1" (rectangle (start -1 -2.5) (end 1 2.5) (stroke (width 0.25) (type default)) (fill (type none))))
  (symbol "R_1_1" (pin passive line (at 0 3.81 270) (length 1.27) (name "~" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
   (pin passive line (at 0 -3.81 90) (length 1.27) (name "~" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27))))))))
'''
FP = '''(footprint "P" (version 20241229) (generator "pcbnew") (layer "F.Cu") (attr smd)
 (property "Reference" "REF**" (at 0 -2 0) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15))))
 (pad "1" smd rect (at -1 0) (size 1 1) (layers "F.Cu" "F.Mask" "F.Paste")) (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu" "F.Mask" "F.Paste")))
'''
NEW = "changed-by-library-save-live"
def put(m, path, value):
    """The message with the text at `path` replaced, whatever its encoder's order."""
    if not path: return value.encode()
    inner = put(one(m, path[0]), path[1:], value); out = b""
    for n, w, v in fields(m):
        if n != path[0]: out += ld(n, v) if w == 2 else varint(n << 3 | w) + (varint(v) if w == 0 else v)
    return out + ld(path[0], inner)
def deep(m, path):
    for n in path: m = one(m, n)
    return bytes(m).decode()
bad = 0
with tempfile.TemporaryDirectory(prefix="ls") as d:
    d = d.replace(os.sep, "/")
    def w(n, t): os.makedirs(os.path.dirname(d + "/" + n), exist_ok=True); open(d + "/" + n, "w", newline="\n").write(t)
    w("t.kicad_sym", SYM); w("t.pretty/P.kicad_mod", FP); w("t.kicad_pro", "{}")
    w("sym-lib-table", '(sym_lib_table (version 7) (lib (name "T") (type "KiCad") (uri "${KIPRJMOD}/t.kicad_sym") (options "") (descr "")))\n')
    w("fp-lib-table", '(fp_lib_table (version 7) (lib (name "T") (type "KiCad") (uri "${KIPRJMOD}/t.pretty") (options "") (descr "")))\n')
    w("t.kicad_sch", '(kicad_sch (version 20250114) (generator "eeschema") (uuid "00000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols))\n')
    w("t.kicad_pcb", '(kicad_pcb (version 20241229) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal)) (net 0 ""))\n')
    for kind, docu, ext, name, file, marks in ((1, 1, "kicad_sch", "R", "t.kicad_sym", r"\(pin "), (2, 3, "kicad_pcb", "P", "t.pretty/P.kicad_mod", r"\(pad ")):
        env = dict(os.environ, KICAD_RUNTIME=pkg, XDG_CACHE_HOME=d + "/c", KICAD_CONFIG_HOME=d + "/cfg"); env.pop("KICAD_SHARE", None)
        p = subprocess.Popen([pkg + "/bin/kicad-blood-ipc" + x, "--socket", d + f"/s{kind}", "--parent-pid", str(os.getpid())], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            c = Client(d + f"/s{kind}"); end = time.monotonic() + 20
            while True:
                st, msg, _, data = c.send("kiapi.common.commands.OpenDocument", num(1, docu) + ld(2, f"{d}/t.{ext}"))
                if st != "AS_NOT_READY" or time.monotonic() > end: break
                time.sleep(.05)
            assert st == "AS_OK", (st, msg); doc = ld(1, one(data, 1))
            lib = f"{d}/{file}"; raw = lambda: {r.replace(os.sep, "/") + "/" + n: open(os.path.join(r, n), "rb").read() for r, _, ns in os.walk(d) for n in ns if n.endswith((".kicad_sym", ".kicad_mod"))}
            def get():
                st, msg, _, data = c.send("kiapi.common.commands.GetItemsFromLibrary", num(1, kind) + ld(3, ld(1, "T") + ld(2, name)))
                items = [v for n, _, v in fields(data) if n == 3]; assert st == "AS_OK" and len(items) == 1, (st, msg, data[:200]); return items[0]
            def kicad_reads():
                if not kicad: return ""
                with tempfile.TemporaryDirectory(prefix="lk") as k:
                    src = lib if kind == 1 else os.path.dirname(lib); cmd = [kicad, "sym" if kind == 1 else "fp", "upgrade", "--force", "-o", k + ("/o.kicad_sym" if kind == 1 else "/o.pretty"), src]
                    r = subprocess.run(cmd, capture_output=True, text=True, env=env); return "" if r.returncode == 0 else f"KiCad cannot read it, exit {r.returncode}: {(r.stdout + r.stderr)[-300:]}"
            keys = (12,) if kind == 1 else (3, 2); any0 = get(); body = one(any0, 2); changed = ld(1, one(any0, 1)) + ld(2, put(body, keys, NEW)); assert NEW not in deep(body, keys)
            if not modes:
                st, msg, _, data = c.send("kiapi.backplane.GetCapabilities", b""); modes.append("--saved" if b"library-save-definition" in data else "--refused"); print("expecting", modes[0], st)
            first = raw()
            for what, item in (("as it was", any0), ("with new keywords", changed)):
                before = raw(); faults = []
                st, msg, _, data = c.send("kiapi.backplane.SaveLibraryItems", num(1, kind) + ld(2, "T") + ld(3, item) + num(4, 1))
                rows = [v for n, _, v in fields(data) if n == 1]; after = raw(); now = after[lib].decode()
                if st != "AS_OK": faults.append(f"answer {st} {msg}")
                if len(rows) != 1: faults.append(f"{len(rows)} rows for one item")
                code, why = (one(rows[0], 2, 0), bytes(one(rows[0], 5)).decode()) if rows else (0, "")
                if modes[0] == "--refused":
                    if code != 4: faults.append(f"status {code}, not LIS_FAILED")
                    if not why: faults.append("no reason given")
                    if before != after: faults.append("the library files changed")
                else:
                    if code != 1: faults.append(f"status {code}, not LIS_SAVED: {why}")
                    if set(before) != set(after): faults.append(f"files {sorted(after)}")
                    n0, n1 = len(re.findall(marks, first[lib].decode())), len(re.findall(marks, now))
                    if n0 != n1 or not n0: faults.append(f"{n0} pins or pads before, {n1} after")
                    back = one(get(), 2)
                    if (put(back, keys, NEW) if item is changed else back) != one(item, 2) or item is changed and deep(back, keys) != NEW: faults.append("what reads back is not what was sent")
                    if (NEW in now) != (item is changed): faults.append("the keywords in the file are not those sent")
                faults += [v for v in [kicad_reads()] if v]; bad += bool(faults)
                print("FAIL" if faults else "ok  ", f"{file} {what}: status {code} {why!r}", *faults, sep="\n     " if faults else " ")
        finally: p.kill(); p.wait()
print("LIBSAVE OK" if not bad else "LIBSAVE FAILED"); sys.exit(bool(bad))
