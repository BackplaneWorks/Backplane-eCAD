"""Run the paired CLI suites against a released KiCad installation.

From the checkout, use python3 test/parity/paired_cli.py --pack DIR --source KICAD_SOURCE.
Transfer DIR to the target and invoke its scripts/test-cli-macos.sh or
scripts/test-cli-windows.ps1 with NATIVE_CLI KICAD_CLI. Use Python 3.10+ with
NumPy for vrml_layers. Set BACKPLANE_STEP2GLB to the platform mesher if
it is outside the bundle. On Windows, check that the released bin/plugins/3d
DLLs have execute permission after transfer. Set PYTHON to select the interpreter. Use --only
with comma-separated suite names for a focused rerun. The default fixture
pack is a cross-platform regression set. --full packs all demo and QA data
and enables corpus sweeps when running with --full as well.
"""
import argparse
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
REF = Path(".ref/Backplane_KiCad")
FIXTURES = (
    "demos/ecc83", "demos/complex_hierarchy", "demos/video",
    "qa/data/cli/variants", "qa/data/pcbnew/plugins/legacy_demos/ecc83",
    "qa/data/eeschema/io/eagle",
)
SCRIPTS = ("paired_cli", "template_fields", "pos_diff", "pcb_bom_diff", "python_bom_diff", "sch_dxf_diff",
           "ps_options", "ps_diff", "u3d_diff", "hyperlynx_diff", "vrml_layers",
           "old_sch_diff", "sch_import_diff", "erc_diff", "netlist_diff")


def pack(dest, source, full):
    dest.mkdir(parents=True)
    for name in [*(f"test/parity/{s}.py" for s in SCRIPTS),
                 "scripts/test-cli-macos.sh", "scripts/test-cli-windows.ps1"]:
        (dest / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / name, dest / name)
    shutil.copytree(HERE / "pcb_shapes/choices", dest / "test/parity/pcb_shapes/choices")
    for name in (("qa/data", "demos") if full else FIXTURES):
        shutil.copytree(source / name, dest / REF / name)
    print("Packed", dest)


def output_paths(cli, oracle, pcb, sch, tmp):
    # Reuse real project inputs without rewriting project variables or title blocks.
    for args, src, ext in ((["pcb", "export", "svg", "-l", "F.Cu", "--mode-single"], pcb, "svg"),
                           (["sch", "export", "pdf"], sch, "pdf")):
        for n, token in enumerate(("${PROJECTNAME}", "${TAG}", "space Ω", "${UNKNOWN}")):
            names = []
            for side, exe in enumerate((oracle, cli)):
                out = tmp / f"{ext}-{n}-{side}"
                out.mkdir()
                subprocess.run([exe, *args, "-D", "TAG=from-define", "-o",
                                f"{token}.{ext}", src], cwd=out, check=True,
                               capture_output=True, timeout=90)
                names.append(sorted(p.name for p in out.iterdir() if p.stat().st_size))
            if not names[0] or names[0] != names[1]:
                raise RuntimeError((args, token, names))
    print("8 output paths matched")


def run(args, tmp):
    cli, oracle = args.cli.resolve(strict=True), args.oracle.resolve(strict=True)
    if cli.samefile(oracle):
        raise ValueError("Native and reference CLIs must be distinct")
    source = ROOT / REF
    demo = source / "demos"
    qa = source / "qa/data"
    main = demo / "complex_hierarchy/complex_hierarchy"
    pcb, sch = main.with_suffix(".kicad_pcb"), main.with_suffix(".kicad_sch")
    ecc = demo / "ecc83/ecc83-pp.kicad_pcb"
    eagle = qa / "eeschema/io/eagle/eagle-import-testfile.sch"
    for f in (pcb, sch, ecc, eagle, qa / "pcbnew/plugins/legacy_demos/ecc83/ecc83-pp.sch"):
        if not f.is_file():
            raise FileNotFoundError(f)
    os.environ.pop("BLOOD_KICAD_BRIDGE", None)
    os.environ.pop("ONLY", None)
    os.environ.update(BLOOD_KICAD_NO_BRIDGE="1", KICAD_CLI=str(oracle),
                      KICAD_ORACLE_CLI=str(oracle), KICAD_SOURCE=str(source),
                      KICAD_CONFIG_HOME=str(tmp / "cfg"), BP_TMP=str(tmp),
                      TMPDIR=str(tmp), TEMP=str(tmp), TMP=str(tmp), PYTHONUTF8="1",
                      JOBS=str(args.jobs), P=str(args.jobs))
    runtime = oracle.parent.parent
    if sys.platform == "darwin":
        runtime = runtime / "KiCad.app/Contents"
    share = runtime / ("SharedSupport" if sys.platform == "darwin" else "share/kicad")
    if not (share / "symbols").is_dir():
        raise FileNotFoundError(share / "symbols")
    os.environ.update(KICAD_RUNTIME=str(runtime), KICAD_STOCK_DATA_HOME=str(share))
    for major in range(6, 12):
        for kind, folder in (("SYMBOL", "symbols"), ("FOOTPRINT", "footprints"),
                             ("3DMODEL", "3dmodels"), ("TEMPLATE", "template")):
            os.environ[f"KICAD{major}_{kind}_DIR"] = (share / folder).as_posix()
    if os.name == "nt" and not os.environ.get("FONTCONFIG_FILE"):
        # The Windows release ships fontconfig without its default configuration.
        from xml.sax.saxutils import escape
        fonts = tmp / "fonts.conf"
        system_fonts = Path(os.environ["SystemRoot"]) / "Fonts"
        fonts.write_text(f"<fontconfig><dir>{escape(system_fonts.as_posix())}</dir>"
                         f"<cachedir>{escape(tmp.as_posix())}</cachedir></fontconfig>",
                         encoding="utf-8")
        os.environ["FONTCONFIG_FILE"] = str(fonts)
    print(platform.system(), platform.machine(), platform.python_version())
    for exe in (oracle, cli):
        revision = subprocess.check_output([exe, "version", "--format", "commit"],
                                           text=True, timeout=60).strip()
        print(exe.name, revision)
        if exe == oracle and revision != "3102a069071c8e28482510e14fec4b8648441ec5":
            raise ValueError("Expected the KiCad 17.5 release")
    jobs = ["--jobs", str(args.jobs)]
    boards = [pcb, ecc]
    sheets = [sch, ecc.with_suffix(".kicad_sch")]
    suites = {
        "paths": None,
        "template-fields": ["template_fields", oracle, sheets[1], qa / "cli/variants/variants.kicad_sch"],
        "pos": ["pos_diff", *boards],
        "bom": ["pcb_bom_diff", *boards],
        "bom-options": ["pcb_bom_diff", "--options-only"],
        "python-bom": ["python_bom_diff", *sheets, *jobs],
        "sch-dxf": ["sch_dxf_diff", *sheets],
        "sch-dxf-options": ["sch_dxf_diff", "--options"],
        "postscript": ["ps_options", "--options-only", *jobs],
        "u3d-pdf": ["u3d_diff", *boards, "--", "--board-only"],
        "hyperlynx": ["hyperlynx_diff", *boards, "--kicad-cli", oracle],
        "vrml": ["vrml_layers", *boards, "--models", "--kicad", oracle, *jobs],
        "legacy": ["old_sch_diff", source],
        "import": ["sch_import_diff", eagle],
        "erc": ["erc_diff", *sheets, *jobs],
        "erc-options": ["erc_diff", sch, "--options"],
        "netlist": ["netlist_diff", *sheets, *jobs],
    }
    if args.full:
        if not (demo / "pic_programmer").is_dir():
            raise ValueError("Repack with --full for corpus sweeps")
        suites.update(pos=["pos_diff", "--all"], bom=["pcb_bom_diff", "--all"],
                      postscript=["ps_options", *jobs], erc=["erc_diff", "--corpus", *jobs],
                      netlist=["netlist_diff", *jobs])
        # Stay well below the Windows command-line length limit.
        corpus = sorted(source.rglob("*.kicad_pcb"))
        for start in range(0, len(corpus), 40):
            suites[f"hyperlynx-{start}"] = ["hyperlynx_diff", *corpus[start:start+40],
                                             "--kicad-cli", oracle]
        suites["python-bom"] = ["python_bom_diff", *jobs]
        suites["sch-dxf"] = ["sch_dxf_diff", "--all"]
        suites["u3d-pdf"] = ["u3d_diff", "--all", "--", "--board-only"]
    chosen = args.only.split(",") if args.only else list(suites)
    failed = []
    for name in chosen:
        cmd = suites[name]
        print("Running", name, flush=True)
        try:
            if cmd is None:
                output_paths(cli, oracle, pcb, sch, tmp)
                continue
            process = subprocess.run([sys.executable, HERE / (cmd[0] + ".py"), cli, *cmd[1:]],
                                     cwd=tmp, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                     encoding="utf-8", errors="replace", timeout=args.timeout)
            result = process.stdout.strip()
            print(result, flush=True)
            if process.returncode or not result or re.search(
                    r"\b[1-9]\d* (?:left to KiCad|made by neither|where KiCad crashes)|"
                    r"\btotal=0\b|\b0 of 0\b|\b0/0\b|\b0 schematics:", result):
                failed.append(name)
        except (OSError, RuntimeError, subprocess.SubprocessError) as exc:
            print(name, exc, flush=True)
            failed.append(name)
    print(len(chosen) - len(failed), "of", len(chosen), "suites passed", failed)
    return int(bool(failed))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path, nargs="?")
    parser.add_argument("oracle", type=Path, nargs="?")
    parser.add_argument("--pack", type=Path)
    parser.add_argument("--source", type=Path, default=ROOT / REF)
    parser.add_argument("--full", action="store_true")
    parser.add_argument("--only")
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--timeout", type=int, default=3600)
    args = parser.parse_args()
    if args.pack:
        pack(args.pack, args.source, args.full)
    elif args.cli and args.oracle:
        with tempfile.TemporaryDirectory(dir=os.getenv("BP_TMP")) as folder:
            sys.exit(run(args, Path(folder)))
    else:
        parser.error("Supply both CLIs or --pack DIR")
