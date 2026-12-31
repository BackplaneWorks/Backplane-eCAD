"""Validate all nine pairs saved by save_actions_for_cross_platform_validation."""
import json
from pathlib import Path
import subprocess
import sys


def check(cli, folder):
    revision = subprocess.check_output([cli, "version", "--format", "commit"], text=True).strip()
    print(folder, revision, flush=True)
    cases = ("drawBoundary editBoundary assignStack drawRegion drawRigidRegion "
             "drawFlexRegion drawBend drawStiffener editFeature").split()
    for name in cases:
        board = folder / ("pcbnew.BoardStructure." + name) / "rigid-flex-bridge.kicad_pcb"
        companion = board.with_name(board.name + ".backplane.json")
        data = json.loads(companion.read_bytes())["items"]["root"]["board_structure"]
        assert data["regions"] and data["stacks"], name
        result = subprocess.run([cli, "pcb", "structure", board], capture_output=True, timeout=30)
        assert result.returncode == 0 and b"Board structure validation passed" in result.stdout, (name, result)
    print(len(cases), "saved structures validated")


if __name__ == "__main__":
    for directory in sys.argv[2:]:
        check(sys.argv[1], Path(directory))
