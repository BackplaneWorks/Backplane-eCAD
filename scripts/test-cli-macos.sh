#!/bin/bash
# Run with the Backplane-eCAD CLI and the released KiCad CLI, in that order.
set -eu
driver="$(dirname "$0")/../test/parity/paired_cli.py"
exec "${PYTHON:-python3}" "$driver" "$@"
