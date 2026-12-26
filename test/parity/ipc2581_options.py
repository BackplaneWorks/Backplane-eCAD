#!/usr/bin/env python3
"""Compare every option of `pcb export ipc2581` with KiCad 17.4: exit code, files, normalized bytes and content.

Usage: ipc2581_options.py CLI [board ...]     KICAD_INTERCHANGE_JOBS=8 runs that many cases at once

Files are compared byte for byte (ignoring datetime/softwarePackage/SoftwarePackage), and if bytes
differ, checked semantically with interchange_diff.ipc2581.
"""
import collections
import concurrent.futures
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from interchange_diff import BOARDS, ORACLE, ipc2581, leftovers

SHEET = Path(ORACLE).parents[1] / "share/kicad/template/pagelayout_logo.kicad_wks"

CASES = {
    "plain": [],
    "version B": ["--version", "B"],
    "version C": ["--version", "C"],
    "compress": ["--compress"],
    "compress B": ["--compress", "--version", "B"],
    "inch": ["--units", "in"],
    "inch 4": ["--units", "in", "--precision", "4"],
    "mm 3": ["--precision", "3"],
    "mm 1": ["--precision", "1"],
    "mm 10": ["--precision", "10"],
    "anonymize": ["--net-names", "anonymize"],
    "omit refs": ["--ref-des", "omit"],
    "compress anon omit": ["--compress", "--units", "in", "--precision", "4", "--net-names", "anonymize", "--ref-des", "omit", "--bom-rev", "A&B"],
    "bom rev": ["--bom-rev", "Rev2&3"],
    "bom cols": [
        "--bom-col-int-id", "INT_ID",
        "--bom-col-mfg", "MFG",
        "--bom-col-mfg-pn", "MPN",
        "--bom-col-dist", "DIST",
        "--bom-col-dist-pn", "DPN",
    ],
    "data-set userdef": ["--data-set", "userdef"],
    "data-set bom": ["--data-set", "bom"],
    "data-set stackup": ["--data-set", "stackup"],
    "data-set fabrication": ["--data-set", "fabrication"],
    "data-set assembly": ["--data-set", "assembly"],
    "data-set test": ["--data-set", "test"],
    "data-set stencil": ["--data-set", "stencil"],
    "mode fab": ["--mode", "fabrication"],
    "sections A": ["--data-set", "fabrication", "--sections", "A"],
    "sections CE": ["--data-set", "assembly", "--sections", "CE"],
    "variable": ["-D", "REVISION=Z9", "--define-var", "TITLE=Other"],
    "sheet": ["--drawing-sheet", str(SHEET)],
    "no sheet": ["--drawing-sheet", "missing.kicad_wks"],
    "zones": ["--check-zones"],
    "wrong units": ["--units", "mil"],
    "wrong version": ["--version", "D"],
    "wrong set": ["--data-set", "nothing"],
    "wrong section": ["--data-set", "fabrication", "--sections", "?"],
    "wrong names": ["--net-names", "maybe"],
    "wrong refs": ["--ref-des", "maybe"],
    "wrong variant": ["--variant", "no such one"],
}


def plain(data: bytes) -> bytes:
    text = re.sub(rb'(?:datetime|origination|lastChange)="[^"]*"', b'date="DATE"', data)
    text = re.sub(rb'softwarePackage="[^"]*"', b'softwarePackage="SW"', text)
    text = re.sub(rb'<SoftwarePackage[^>]*>', b'<SoftwarePackage>', text)
    return text


def run(cli, flags, board, work, multi_var=False, multi_var_no_tpl=False):
    env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")}
    if cli != ORACLE:
        env |= {"BLOOD_KICAD_NO_BRIDGE": "1", "BLOOD_KICAD_BRIDGE": "/nonexistent"}
    ext = "zip" if "--compress" in flags else "xml"
    if multi_var and not multi_var_no_tpl:
        dest = f"out_${{VARIANT}}.{ext}"
    else:
        dest = f"out.{ext}"
    r = subprocess.run(
        [cli, "pcb", "export", "ipc2581", *flags, "-o", dest, str(board)],
        cwd=work,
        env=env,
        capture_output=True,
        text=True,
        timeout=120,
    )
    files, xmls = {}, []
    for top in sorted(work.iterdir()):
        if not top.is_file():
            continue
        if zipfile.is_zipfile(top):
            with zipfile.ZipFile(top) as z:
                for info in sorted(z.infolist(), key=lambda i: i.filename):
                    raw = z.read(info)
                    files[f"{top.name}/{info.filename}"] = plain(raw)
                    if info.filename.endswith(".xml"):
                        u = work.with_name(f"{work.name}-{top.name}-{info.filename}")
                        u.write_bytes(raw)
                        xmls.append(u)
        else:
            raw = top.read_bytes()
            files[top.name] = plain(raw)
            if top.suffix == ".xml":
                xmls.append(top)
    return r, files, xmls


def compare(job):
    cli, name, flags, board, multi_var, multi_var_no_tpl = job
    with tempfile.TemporaryDirectory(prefix="ipc2581-opt-", dir=os.environ.get("BP_TMP")) as t:
        a, b = Path(t, "a"), Path(t, "b")
        a.mkdir()
        b.mkdir()
        (want, wf, wx), (have, hf, hx) = (
            run(ORACLE, flags, board, a, multi_var, multi_var_no_tpl),
            run(cli, flags, board, b, multi_var, multi_var_no_tpl),
        )
        notes, bad = [], False
        if want.returncode != have.returncode:
            bad = True
            notes.append(f"status {want.returncode}, ours {have.returncode}: want={want.stderr.strip()[:120]!r} have={have.stderr.strip()[:120]!r}")
        if set(wf) != set(hf):
            bad = True
            notes.append(f"only KiCad's {sorted(set(wf) - set(hf))[:4]}, only ours {sorted(set(hf) - set(wf))[:4]}")
        other = [f for f in sorted(set(wf) & set(hf)) if wf[f] != hf[f]]
        if other:
            notes.append(f"{len(other)} of {len(wf)} files differ in bytes: {other[:3]}")
            lines = [(x, y) for x, y in zip(wf[other[0]].split(b"\n"), hf[other[0]].split(b"\n")) if x != y][:1]
            notes += [f"  {x[:120]!r}, ours {y[:120]!r}" for x, y in lines]
            if not bad and len(wx) == len(hx):
                for x, y in zip(wx, hx):
                    p, q = ipc2581(x), ipc2581(y)
                    off = [k for k in sorted(set(p) | set(q)) if any(leftovers(p.get(k, []), q.get(k, []))[:2])]
                    if off:
                        bad = True
                        notes.append(f"content differs: {off[:6]}")
    return name, board.stem, bad, bool(other), notes


def variants(board):
    names = re.findall(r'\(variants?\s+\(name "([^"]+)"|\(variant\s+\(name "([^"]+)"', board.read_text(errors="replace"))
    out = []
    for n in (a or b for a, b in names):
        if n not in out:
            out.append(n)
    return out


def main():
    cli = os.path.abspath(sys.argv[1])
    boards = [Path(a).resolve() for a in sys.argv[2:]] or BOARDS
    jobs = []
    for b in boards:
        jobs += [(cli, n, f, b, False, False) for n, f in CASES.items()]
        v = variants(b)
        if v:
            jobs.append((cli, "variant", ["--variant", v[0]], b, False, False))
            jobs.append((cli, "variant compress", ["--compress", "--variant", v[0]], b, False, False))
            both = ["--variant", v[0], "--variant", v[1] if len(v) > 1 else v[0]]
            # Note: KiCad 17.4 JobExportIpc2581 does not expand ${VARIANT} (writes literal out_${VARIANT}.xml)
            # while still refusing multiple --variant flags without ${VARIANT} in -o.
            jobs.append((cli, "variants multi no tpl", both, b, True, True))
    tally = collections.Counter()
    with concurrent.futures.ThreadPoolExecutor(int(os.environ.get("KICAD_INTERCHANGE_JOBS", "4"))) as pool:
        for name, board, bad, bytes_off, notes in pool.map(compare, jobs):
            word = "ZONES" if name == "zones" and bad else "FAIL" if bad else "near" if bytes_off else "ok"
            tally[word] += 1
            if notes:
                print(f"{word} {board}, {name}", *("    " + n for n in notes), sep="\n", flush=True)
    print(f"{len(jobs)} cases: {tally['ok']} byte-identical, {tally['near']} near (same content), {tally['FAIL']} different, {tally['ZONES']} zones diff")
    sys.exit(bool(tally["FAIL"] or tally["ZONES"]))


if __name__ == "__main__":
    main()
