"""Check a variable-named hierarchy with stock KiCad 10 and require atomic refusal."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def bom(folder):
    out = folder.parent / (folder.name + ".csv")
    subprocess.run([stock, "sch", "export", "bom", "-o", out, folder / "v.kicad_sch"], check=True)
    return out.read_bytes()


cli, stock, samples = sys.argv[1:]
with tempfile.TemporaryDirectory() as temp:
    for case in ("var", "projname", "unknown", "missing", "outside"):
        base = Path(temp) / case
        src, dst = base / "src", base / "copy"
        fixture = case if case in ("projname", "unknown") else "var"
        shutil.copytree(Path(samples) / fixture, src, ignore=shutil.ignore_patterns("*.kicad_prl"))
        if case in ("missing", "outside"):
            (src / "sub").rename(base / "elsewhere")
            if case == "outside":
                (src / "sub").symlink_to(base / "elsewhere", target_is_directory=True)
        result = subprocess.run([cli, "project", "downgrade", "--target", "10.0", "--force",
                                 "-o", dst, src / "v.kicad_pro"], capture_output=True, text=True)
        log = result.stdout + result.stderr
        if case in ("var", "projname"):
            assert result.returncode == 0, log
            child = "power" if case == "var" else "v"
            assert (dst / "sub" / (child + ".kicad_sch")).is_file()
            variables = [json.loads((d / "v.kicad_pro").read_text()).get("text_variables") for d in (src, dst)]
            assert variables[0] == variables[1], variables
            raw = '${BLOCKS}/power.kicad_sch' if case == "var" else 'sub/${PROJECTNAME}.kicad_sch'
            assert raw in (dst / "v.kicad_sch").read_text()
            original = bom(src)
            assert b"R7" in original and original == bom(dst)
        else:
            token = '${NOPE}' if case == "unknown" else '${BLOCKS}'
            assert result.returncode != 0 and not dst.exists(), log
            assert "'S'" in log and token in log, log
        print(case, result.returncode, log.strip())
