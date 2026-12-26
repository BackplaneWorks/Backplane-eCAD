#!/usr/bin/env python3
"""Setting-by-setting `jobset run` parity against KiCad 17.4 for `pcb_export_odb`.

Usage: python3 test/parity/jobset_odb.py BLOOD_CLI PROJECT.kicad_pro [--only WORD] [-v]

Runs with BLOOD_KICAD_NO_BRIDGE=1 and BLOOD_KICAD_UNVERIFIED=1 (ODB++ stays refused by default).
Compares exit codes, output paths (directory, ZIP, TGZ), normalized file bytes (ignoring dates
and SAVE_APP/ODB_SOURCE), and ODB++ content via interchange_diff.
"""
import argparse
import collections
import concurrent.futures
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from interchange_diff import ORACLE, leftovers, odb

TMP = os.environ.get("BP_TMP", "/data/bp-tmp")
SHEET = Path(ORACLE).parents[1] / "share/kicad/template/pagelayout_logo.kicad_wks"

COMMON_CASES = [
    ("default", {}),
    ("zip_named", {"compression": "zip", "output_filename": "named.zip"}),
    ("zip_subdir", {"compression": "zip", "output_filename": "sub/named.zip"}),
    ("tgz_default", {"compression": "tgz"}),
    ("tgz_named", {"compression": "tgz", "output_filename": "named.tgz"}),
    ("none_default", {"compression": "none"}),
    ("none_named", {"compression": "none", "output_filename": "plain_odb"}),
    ("units_in", {"compression": "none", "units": "in"}),
    ("units_in_prec4", {"compression": "none", "units": "in", "precision": 4}),
    ("precision_3", {"compression": "none", "precision": 3}),
    ("precision_10", {"compression": "none", "precision": 10}),
    ("origin_absolute", {"compression": "none", "origin": "absolute"}),
    ("origin_aux", {"compression": "none", "origin": "aux"}),
    ("origin_grid", {"compression": "none", "origin": "grid"}),
    ("net_names_include", {"compression": "none", "net_names": "include"}),
    ("net_names_anonymize", {"compression": "none", "net_names": "anonymize"}),
    ("product_name", {"compression": "none", "product_name": "My Product 1"}),
    ("mfg_pn", {"compression": "none", "field_bom_map.mfg_pn": "MPN"}),
    ("board_metadata_false", {"compression": "none", "board_metadata": False}),
    ("board_metadata_true", {"compression": "none", "board_metadata": True}),
    ("data_set_userdef", {"compression": "none", "data_set": "userdef"}),
    ("data_set_stackup", {"compression": "none", "data_set": "stackup"}),
    ("data_set_fabrication", {"compression": "none", "data_set": "fabrication"}),
    ("data_set_assembly", {"compression": "none", "data_set": "assembly"}),
    ("data_set_test", {"compression": "none", "data_set": "test"}),
    ("data_set_bom_bad", {"compression": "none", "data_set": "bom"}),
    ("data_set_unknown_bad", {"compression": "none", "data_set": "nothing"}),
    ("sections_A", {"compression": "none", "data_set": "fabrication", "sections": "A"}),
    ("sections_CE", {"compression": "none", "data_set": "assembly", "sections": "CE"}),
    ("sections_bad", {"compression": "none", "data_set": "fabrication", "sections": "?"}),
    ("custom_sections_empty", {"compression": "none", "custom_sections": True, "sections": ""}),
    ("drawing_sheet", {"compression": "none", "drawing_sheet": str(SHEET)}),
    ("layers_override", {
        "compression": "none",
        "layers": [
            {"layer": "F.SilkS", "include": False},
            {"layer": "F.Cu", "include": True, "odb_name": "custom_top", "odb_type": "SIGNAL"},
        ],
    }),
    ("check_zones", {"compression": "none", "check_zones": True}),
    ("unknown_compression", {"compression": "rar"}),
    ("unknown_units", {"compression": "none", "units": "mil"}),
    ("unknown_origin", {"compression": "none", "origin": "moon"}),
    ("unknown_net_names", {"compression": "none", "net_names": "maybe"}),
    ("unknown_variant_pkg", {"compression": "none", "variant_packaging": "bogus"}),
    ("mixed", {
        "compression": "tgz",
        "units": "in",
        "precision": 5,
        "origin": "aux",
        "net_names": "anonymize",
        "product_name": "A b",
        "board_metadata": False,
    }),
]


def make_jobset(settings, out_dir):
    return {
        "meta": {"version": 1},
        "jobs": [{"id": "j1", "type": "pcb_export_odb", "description": "test", "settings": settings}],
        "outputs": [{
            "id": "o1",
            "type": "folder",
            "description": "out",
            "only": [],
            "settings": {"output_path": str(out_dir) + "/"},
        }],
    }


def plain(data: bytes) -> bytes:
    text = re.sub(rb"\d{8}\.\d{6}|\d{4}-\d\d-\d\dT[\d:]+", b"DATE", data)
    return re.sub(rb"(?m)^(SAVE_APP|ODB_SOURCE)=.*$", rb"\1=", text)


def unpacked(archive: Path, scratch: Path) -> Path:
    dest = scratch / f"unpacked-{archive.name}"
    dest.mkdir(parents=True, exist_ok=True)
    if zipfile.is_zipfile(archive):
        shutil.unpack_archive(archive, dest, "zip")
    else:
        shutil.unpack_archive(archive, dest, "gztar", filter="data")
    return next(dest.iterdir())


def collect_outputs(out_dir: Path, scratch: Path):
    files, trees = {}, []
    # Collect top-level entries (and nested files if output_filename had a subdir).
    def walk_entry(entry: Path, rel: str):
        if entry.is_dir():
            if (entry / "matrix" / "matrix").is_file():
                trees.append((rel, entry))
                for f in sorted(entry.rglob("*")):
                    files[f"{rel}/{f.relative_to(entry)}"] = b"" if f.is_dir() else plain(f.read_bytes())
            else:
                for child in sorted(entry.iterdir()):
                    walk_entry(child, f"{rel}/{child.name}")
        elif zipfile.is_zipfile(entry):
            trees.append((rel, unpacked(entry, scratch)))
            with zipfile.ZipFile(entry) as z:
                for i in z.infolist():
                    files[f"{rel}/{i.filename.rstrip('/')}"] = b"" if i.is_dir() else plain(z.read(i))
        elif tarfile.is_tarfile(entry):
            trees.append((rel, unpacked(entry, scratch)))
            with tarfile.open(entry) as tf:
                for m in tf.getmembers():
                    files[f"{rel}/{m.name.rstrip('/')}"] = plain(tf.extractfile(m).read()) if m.isfile() else b""
        else:
            files[rel] = plain(entry.read_bytes())

    for top in sorted(out_dir.iterdir()):
        walk_entry(top, top.name)
    return files, trees


def board_variants(proj_src: Path):
    pcb = proj_src.with_suffix(".kicad_pcb")
    if not pcb.is_file():
        return []
    names = re.findall(r'\(variants?\s+\(name "([^"]+)"|\(variant\s+\(name "([^"]+)"', pcb.read_text(errors="replace"))
    out = []
    for n in (a or b for a, b in names):
        if n not in out:
            out.append(n)
    return out


def run_one(job):
    cli, proj_src, case_name, settings = job
    with tempfile.TemporaryDirectory(dir=TMP, prefix=f"jsodb-{case_name}-") as tmp:
        t = Path(tmp)
        results = {}
        base_env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")}
        for who, exe, extra in (
            ("oracle", ORACLE, {}),
            ("blood", cli, {"BLOOD_KICAD_NO_BRIDGE": "1", "BLOOD_KICAD_BRIDGE": "/nonexistent", "BLOOD_KICAD_UNVERIFIED": "1"}),
        ):
            work = t / who
            proj_dir = work / "proj"
            out_dir = work / "out"
            scratch = work / "unpack"
            shutil.copytree(proj_src.parent, proj_dir)
            out_dir.mkdir(parents=True)
            scratch.mkdir(parents=True)
            pro = proj_dir / proj_src.name
            js = work / "test.kicad_jobset"
            js.write_text(json.dumps(make_jobset(settings, out_dir), indent=2))
            r = subprocess.run(
                [exe, "jobset", "run", "-f", str(js), str(pro)],
                cwd=str(work),
                capture_output=True,
                text=True,
                env={**base_env, **extra},
                timeout=120,
            )
            files, trees = collect_outputs(out_dir, scratch)
            results[who] = (r.returncode, r.stdout.strip(), r.stderr.strip(), files, trees)

        o_rc, o_out, o_err, o_files, o_trees = results["oracle"]
        b_rc, b_out, b_err, b_files, b_trees = results["blood"]

        if (o_rc == 0) != (b_rc == 0):
            return ("DIFF", case_name, f"rc oracle={o_rc} blood={b_rc} o_err={o_err[:120]!r} b_err={b_err[:120]!r}")
        if o_rc != 0:
            if set(o_files) != set(b_files):
                return ("DIFF", case_name, f"both failed rc={o_rc}/{b_rc} but files differ oracle={sorted(o_files)[:4]} blood={sorted(b_files)[:4]}")
            return ("SAME", case_name, f"both failed rc={o_rc}/{b_rc}")
        if not o_files and not b_files:
            return ("DIFF", case_name, f"no files written by either side! o_err={o_err[:120]!r} b_err={b_err[:120]!r}")
        if set(o_files) != set(b_files):
            only_o = sorted(set(o_files) - set(b_files))[:4]
            only_b = sorted(set(b_files) - set(o_files))[:4]
            return ("DIFF", case_name, f"files differ: only_oracle={only_o} only_blood={only_b}")

        other = [f for f in sorted(o_files) if o_files[f] != b_files[f]]
        if not other:
            return ("SAME", case_name, f"{len(o_files)} files byte-identical")

        # Check semantic ODB++ content (allows 2 nm and polygon order).
        content_diffs = []
        for (o_rel, o_t), (b_rel, b_t) in zip(o_trees, b_trees):
            p, q = odb(o_t), odb(b_t)
            off = [k for k in sorted(set(p) | set(q)) if any(leftovers(p.get(k, []), q.get(k, []))[:2])]
            if off:
                content_diffs.append(f"{o_rel}: {off[:6]}")
        if content_diffs:
            first_diff = ""
            for x, y in zip(o_files[other[0]].split(b"\n"), b_files[other[0]].split(b"\n")):
                if x != y:
                    first_diff = f" ({other[0]}: {x[:80]!r} vs {y[:80]!r})"
                    break
            return ("DIFF", case_name, f"content differs: {'; '.join(content_diffs)}{first_diff}")
        return ("NEAR", case_name, f"{len(other)}/{len(o_files)} files differ in bytes (within 2 nm / order): {other[:3]}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("cli")
    ap.add_argument("project")
    ap.add_argument("--only", default="")
    ap.add_argument("-v", "--verbose", action="store_true")
    args = ap.parse_args()

    cli = str(Path(args.cli).resolve())
    proj = Path(args.project).resolve()

    cases = list(COMMON_CASES)
    vs = board_variants(proj)
    if vs:
        v0 = vs[0]
        v1 = vs[1] if len(vs) > 1 else vs[0]
        cases += [
            ("variant_legacy_single", {"compression": "none", "variant": v0}),
            ("variant_names_empty_ignores_legacy", {"compression": "none", "variant_names": [], "variant": v0}),
            ("variant_names_single", {"compression": "none", "variant_names": [v0]}),
            ("variant_names_single_zip", {"compression": "zip", "variant_names": [v0]}),
            ("variant_names_two_sep_none", {"compression": "none", "variant_names": [v0, v1], "variant_packaging": "separate"}),
            ("variant_names_two_sep_zip", {"compression": "zip", "variant_names": [v0, v1], "variant_packaging": "separate"}),
            ("variant_names_two_sep_tpl", {"compression": "zip", "variant_names": [v0, v1], "variant_packaging": "separate", "output_filename": "pkg_${VARIANT}.zip"}),
            ("variant_names_two_comb_none", {"compression": "none", "variant_names": [v0, v1], "variant_packaging": "combined"}),
            ("variant_names_two_comb_zip", {"compression": "zip", "variant_names": [v0, v1], "variant_packaging": "combined"}),
            ("variant_unknown", {"compression": "none", "variant_names": ["no such one"]}),
        ]

    if args.only:
        cases = [(n, s) for n, s in cases if args.only in n]

    jobs = [(cli, proj, n, s) for n, s in cases]
    tally = collections.Counter()
    with concurrent.futures.ThreadPoolExecutor(int(os.environ.get("KICAD_INTERCHANGE_JOBS", "4"))) as pool:
        for status, name, detail in pool.map(run_one, jobs):
            tally[status] += 1
            if args.verbose or status != "SAME":
                print(f"[{status}] {proj.stem}:{name}: {detail}", flush=True)

    print(f"\n{proj.stem}: {len(jobs)} cases: {tally['SAME']} SAME, {tally['NEAR']} NEAR (<=2nm/order), {tally['DIFF']} DIFF")
    sys.exit(1 if tally["DIFF"] else 0)


if __name__ == "__main__":
    main()
