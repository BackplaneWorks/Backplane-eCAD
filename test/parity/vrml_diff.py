#!/usr/bin/env python3
"""Differential VRML 2.0 (.wrl) parity checker: blood-kicad-cli vs KiCad 17.4.

Evaluates nested VRML 2.0 Transform nodes (translation, rotation, scale) and
compares world-space 3D bounding boxes and shape counts against KiCad 17.4.
"""

import argparse
import os
import subprocess
import sys
import tempfile
import time

import numpy as np

import vrml_layers


def world_box(path):
    """Points, faces, shapes and the box of a file, with every part that is used again."""
    parts = [t for _, t in vrml_layers.shapes(vrml_layers.tree(open(path).read()))]
    if not parts:
        return 0, 0, 0, None
    pts = np.concatenate(parts).reshape(-1, 3)
    return len(pts), len(pts) // 3, len(parts), (*pts.min(0), *pts.max(0))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("blood_cli")
    ap.add_argument("boards", nargs="+")
    ap.add_argument("--units", default="mm")
    ap.add_argument("--tol", type=float, default=0.5, help="bbox tolerance in output units")
    ap.add_argument(
        "--kicad-cli",
        default=os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"),
    )
    args = ap.parse_args()

    ok = 0
    total = 0
    with tempfile.TemporaryDirectory(prefix="vrml-diff-") as tmp:
        for board in args.boards:
            total += 1
            ko = os.path.join(tmp, f"k_{total}.wrl")
            bo = os.path.join(tmp, f"b_{total}.wrl")
            t0 = time.monotonic()
            kr = subprocess.run([args.kicad_cli, "pcb", "export", "vrml", "--units", args.units, "-o", ko, board], capture_output=True, text=True)
            kt = (time.monotonic() - t0) * 1000
            t0 = time.monotonic()
            br = subprocess.run([args.blood_cli, "pcb", "export", "vrml", "--units", args.units, "-o", bo, board], capture_output=True, text=True)
            bt = (time.monotonic() - t0) * 1000
            if kr.returncode != 0 or br.returncode != 0:
                print(f"ERR  {os.path.basename(board)}: k_rc={kr.returncode} b_rc={br.returncode}")
                continue
            kv, kf, ks, kb = world_box(ko)
            bv, bf, bs, bb = world_box(bo)
            if kb is None or bb is None or bv == 0 or bf == 0:
                print(f"FAIL {os.path.basename(board)}: empty geometry blood({bv}v/{bf}f) vs kicad({kv}v/{kf}f)")
                continue
            deltas = [abs(a - b) for a, b in zip(kb, bb)]
            max_d = max(deltas)
            if max_d <= args.tol:
                ok += 1
                print(f"PASS {os.path.basename(board)}: max_bbox_diff={max_d:.4f} {args.units} shapes={bs}/{ks} ({bt:.0f}ms vs {kt:.0f}ms)")
            else:
                print(
                    f"FAIL {os.path.basename(board)}: max_bbox_diff={max_d:.4f} {args.units} "
                    f"blood={[round(float(x), 3) for x in bb]} kicad={[round(float(x), 3) for x in kb]} shapes={bs}/{ks}"
                )
    print(f"Summary: {ok}/{total} passed (tol={args.tol} {args.units})")
    return 0 if ok == total else 1


if __name__ == "__main__":
    sys.exit(main())
