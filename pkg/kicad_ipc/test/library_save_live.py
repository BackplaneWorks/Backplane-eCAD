"""library_save_live.py PACKAGE [KICAD_CLI]: a part read from a library and saved back over the API keeps its pins, pads and drawings, or the
save is refused and the library stays as it was. Works in a throwaway project."""
import os, re, subprocess, sys, tempfile, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from kipc import Client, ld, one, fields, varint
pkg = os.path.abspath(sys.argv[1]); x = ".exe" if os.name == "nt" else ""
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
bad = 0
with tempfile.TemporaryDirectory(prefix="ls") as d:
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
            before = open(f"{d}/{file}").read()
            st, msg, _, data = c.send("kiapi.common.commands.GetItemsFromLibrary", num(1, kind) + ld(3, ld(1, "T") + ld(2, name)))
            items = [v for n, _, v in fields(data) if n == 3]; assert st == "AS_OK" and items, (st, msg, data[:200])
            st, msg, _, data = c.send("kiapi.backplane.SaveLibraryItems", num(1, kind) + ld(2, "T") + ld(3, items[0]) + num(4, 1))
            after = open(f"{d}/{file}").read(); n0, n1 = len(re.findall(marks, before)), len(re.findall(marks, after))
            names = lambda s: sorted(re.findall(r'\(symbol ("(?:[^"\\]|\\.)*")(?!_\d)', s)) if kind == 1 else []
            good = n0 == n1 and names(before) == names(after) and (st == "AS_OK" or before == after); bad += not good
            if len(sys.argv) > 2 and kind == 1:
                r = subprocess.run([sys.argv[2], "sym", "upgrade", "--force", f"{d}/{file}"], capture_output=True, text=True, env=env); print("     KiCad reads it:", r.returncode, (r.stdout + r.stderr)[-200:].strip(), names(open(f"{d}/{file}").read()))
            print("ok  " if good else "FAIL", f"{file}: {n0} before, {n1} after; answer {st} {msg} {bytes(data)[:120]!r}"); 
            if not good: print(after[-700:])
        finally: p.kill(); p.wait()
print("LIBSAVE OK" if not bad else "LIBSAVE FAILED"); sys.exit(bool(bad))
