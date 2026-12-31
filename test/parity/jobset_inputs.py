"""Compare jobset project resolution, failure ordering and empty destinations."""
from pathlib import Path
import json
import os
import shutil
import subprocess
import sys
import tempfile


def main(native, oracle, fixture):
    with tempfile.TemporaryDirectory(prefix="job inputs ") as folder:
        root = Path(folder)
        shutil.copyfile(fixture, root / "demo.kicad_pro")
        (root / "inputs").mkdir()
        (root / "empty.kicad_jobset").write_text('{"jobs":[],"outputs":[]}')
        (root / "notes.txt").write_text("fixture")
        (root / "copy.kicad_jobset").write_text(json.dumps({
            "jobs": [{"type": "special_copyfiles", "id": "copy", "settings": {"source": "notes.txt"}}],
            "outputs": [{"type": "folder", "id": "out", "settings": {"output_path": "out"}}]
        }))
        env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
        count = 0
        for project in ["missing.kicad_pro", "demo", "demo.kicad_pcb",
                        "demo.kicad_sch", "demo.kicad_pro"]:
            for args in [[], ["--file=absent"], ["-f", "inputs/broken.kicad_jobset"],
                         ["-f", "empty.kicad_jobset", "--output", "missing"]]:
                def run(cli):
                    (root / "inputs/broken.kicad_jobset").write_text("{")
                    result = subprocess.run([cli, "jobset", "run", *args, project],
                                            cwd=root, env=env, capture_output=True, timeout=30)
                    return result.returncode, result.stdout, result.stderr
                expected = run(oracle)
                actual = run(native)
                assert expected[0] in (0, 3, 6) and expected == actual, (project, args, expected, actual)
                count += 1
        # A missing project must stop even a valid job before it creates the output.
        for project in ["missing.kicad_pro", "demo.kicad_pcb", "demo.kicad_pro"]:
            for cli in (oracle, native):
                done = subprocess.run([cli, "jobset", "run", "-f", "copy.kicad_jobset", project],
                                      cwd=root, env=env, capture_output=True, timeout=30)
                if project == "missing.kicad_pro":
                    assert done.returncode == 3 and not (root / "out").exists(), done
                else:
                    assert done.returncode == 0, done
                    assert (root / "out/notes.txt").read_text() == "fixture"
                    shutil.rmtree(root / "out")
            count += 1
        print(count, "jobset input checks matched")


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
