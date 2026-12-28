"""Join live_steps.py Shove recordings to the via replay in engine/pair_tests.rs.

Pass a clicks JSON file and one or more live_steps run directories (each with
N.log, src/ and k/). Write the checked replay to stdout for KICAD_TEST_CLICKS.
--skip-unmatched reports unmatched previews on stderr and omits them. This
supports split runs with reused job numbers and different input coordinates.
"""
import argparse
import json
from pathlib import Path
import re
import sys


def via_ids(board):
    # pcbnew's formatted files put each board via on its own indented block.
    text = board.read_text()
    blocks = re.findall(r"^\t\(via\b.*?^\t\)", text, re.M | re.S)
    ids = {re.search(r'\(uuid "([^"]+)"\)', block)[1] for block in blocks}
    if len(ids) != len(blocks) or len(ids) != len(re.findall(r"^\s*\(via\s", text, re.M)):
        raise ValueError(f"{board}: could not identify all vias")
    return ids


def matches(run, click):
    number, layer, start, _, end = click[:5]
    log = run / f"{number}.log"
    if not log.exists():
        return False
    lines = log.read_text().splitlines()
    picks = [line for line in lines if line.startswith("pick ")]

    def nm(p):
        return tuple(round(v * 1e6) for v in p)

    if not picks or picks[0] != f"pick {nm(start)}" or f"pick {nm(end)}" not in picks:
        return False
    job = json.loads(run.with_suffix(".json").read_text())[number]
    if job[1] != layer:
        return False
    # Only match a preview at the recorded destination, never a via at start.
    at_end = False
    for line in lines:
        if line.startswith("pick "):
            at_end = line == f"pick {nm(end)}"
        if at_end and line.strip().startswith("VIAS "):
            if all(f"(196, {nm(p)})" in line for p in click[8]):
                return True
    return False


def saved(run, number):
    folder = run / "k" / f"1_{number}"
    output = json.loads((folder / "out.json").read_text())
    config = json.loads((folder / "config/10.99/pcbnew.json").read_text())
    job = json.loads(run.with_suffix(".json").read_text())[number]
    if output["job"] != job or config["tools"]["pns"]["mode"] != 1 or output["mode"] != 1:
        raise ValueError(f"{folder}: wrong job or routing mode")
    before = via_ids(run / "src" / f"{number + 1}_before.kicad_pcb")
    after = via_ids(folder / "t.kicad_pcb")
    added = after - before
    reported = {via[3] for via in output["vias"]}
    if not before <= after or len(added) not in (0, 2) or added != reported or len(added) != len(output["vias"]):
        raise ValueError(f"{folder}: ambiguous via changes")
    return bool(added)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("clicks", type=argparse.FileType("r"))
    parser.add_argument("runs", nargs="+", type=Path)
    parser.add_argument("--skip-unmatched", action="store_true")
    args = parser.parse_args()
    result = []
    for click in json.load(args.clicks):
        if click[8] is None:
            continue
        runs = [run for run in args.runs if matches(run, click)]
        if not runs and args.skip_unmatched:
            print(f"no matching recording for click {click[0]}", file=sys.stderr)
            continue
        if len(runs) != 1:
            parser.error(f"click {click[0]} matched {len(runs)} recordings")
        result.append(click[:9] + [saved(runs[0], click[0])])
    if not result:
        parser.error("no matched via pairs")
    print(f"{sum(c[9] for c in result)}/{len(result)} pairs saved", file=sys.stderr)
    json.dump(result, sys.stdout)


if __name__ == "__main__":
    main()
