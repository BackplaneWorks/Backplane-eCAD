#!/usr/bin/env bash
# Integration only. Native parity is measured separately by test-parity.sh.
set -euo pipefail
bin=${1:?usage: test-cli-bridge.sh BLOOD_CLI KICAD_CLI BOARD SCHEMATIC}
unset BLOOD_KICAD_BRIDGE
export BLOOD_KICAD_NO_BRIDGE=1
oracle=${2:?}
board=${3:?}
sch=${4:?}
tmp=$(mktemp -d "${BP_TMP:-${TMPDIR:-$HOME/.cache}}/cli-bridge.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
for cmd in 'version --format commit' 'pcb export ipc2581' 'pcb export odb' \
    'pcb export ipcd356' 'pcb export stl' 'pcb export glb' 'pcb export copper-json' \
    'sch export netlist' 'pcb drc' 'pcb export brep' 'pcb export vrml'; do
    read -ra argv <<< "$cmd"
    if [[ ${argv[0]} != version ]]; then argv+=(--help); fi
    "$bin" "${argv[@]}" > "$tmp/actual"
    "$oracle" "${argv[@]}" > "$tmp/expected"
    cmp "$tmp/actual" "$tmp/expected"
done
"$bin" pcb export copper-json --no-merge -o "$tmp/copper Ω.json" "$board"
python3 -c 'import json,sys; assert json.load(open(sys.argv[1]))' "$tmp/copper Ω.json"
"$bin" sch export netlist -o "$tmp/board.net" "$sch"
test -s "$tmp/board.net"
"$bin" pcb export drill --generate-map --map-format svg -o "$tmp/" "$board"
test -n "$(find "$tmp" -name '*.svg' -size +0c)"
# Match the full build string on a stock drawing sheet, including the revision count.
"$oracle" pcb export svg --mode-single --layers F.Cu -o "$tmp/reference.svg" "$board"
"$bin" pcb export svg --mode-single --layers F.Cu -o "$tmp/native.svg" "$board"
python3 - "$tmp/reference.svg" "$tmp/native.svg" <<'PYTHON'
from pathlib import Path
import re, sys
def versions(name):
    return set(re.findall(rb"backplane-kicad-v[0-9a-z.-]+", Path(name).read_bytes()))
expected = versions(sys.argv[1])
assert expected and versions(sys.argv[2]) == expected, (expected, versions(sys.argv[2]))
PYTHON
# Even an explicitly enabled bridge must stay unused for native IPC.
cat > "$tmp/probe" <<'EOF'
#!/bin/sh
touch "$BRIDGE_MARKER"
exit 37
EOF
chmod +x "$tmp/probe"
export BRIDGE_MARKER="$tmp/called" BLOOD_KICAD_BRIDGE="$tmp/probe"
for disabled in 0 1; do
    BLOOD_KICAD_NO_BRIDGE=$disabled "$bin" api-server --describe > "$tmp/server.json"
    python3 -c 'import json,sys; assert "api-server" in json.load(open(sys.argv[1]))["capabilities"]' "$tmp/server.json"
    BLOOD_KICAD_NO_BRIDGE=$disabled "$bin" api-server --socket "$tmp/api.sock" --idle-exit 1 > "$tmp/said"
    grep -q 'KiCad API server listening at' "$tmp/said"
    grep -q 'Shutting down' "$tmp/said"
    test ! -e "$tmp/api.sock"
    test ! -e "$BRIDGE_MARKER"
done
echo 'Native CLI checks passed'
