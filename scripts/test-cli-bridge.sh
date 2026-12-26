#!/usr/bin/env bash
# Integration only. Native parity is measured separately by test-parity.sh.
set -euo pipefail
bin=${1:?usage: test-cli-bridge.sh BLOOD_CLI KICAD_CLI BOARD SCHEMATIC}
unset BLOOD_KICAD_NO_BRIDGE
export BLOOD_KICAD_BRIDGE=${2:?}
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
    "$BLOOD_KICAD_BRIDGE" "${argv[@]}" > "$tmp/expected"
    cmp "$tmp/actual" "$tmp/expected"
done
"$bin" pcb export copper-json --no-merge -o "$tmp/copper Ω.json" "$board"
python3 -c 'import json,sys; assert json.load(open(sys.argv[1]))' "$tmp/copper Ω.json"
"$bin" sch export netlist -o "$tmp/board.net" "$sch"
test -s "$tmp/board.net"
"$bin" pcb export drill --generate-map --map-format svg -o "$tmp/" "$board"
test -n "$(find "$tmp" -name '*.svg' -size +0c)"
# A disabled bridge must never start the configured program.
cat > "$tmp/probe" <<'EOF'
#!/bin/sh
touch "$BRIDGE_MARKER"
exit 37
EOF
chmod +x "$tmp/probe"
export BRIDGE_MARKER="$tmp/called"
rc=0
BLOOD_KICAD_NO_BRIDGE=1 BLOOD_KICAD_BRIDGE="$tmp/probe" "$bin" pcb export u3d -o "$tmp/board.u3d" "$board" 2>"$tmp/error" || rc=$?
test "$rc" = 2
test ! -e "$BRIDGE_MARKER"
test ! -e "$tmp/board.u3d"
grep -q 'pcb export u3d: unsupported' "$tmp/error"
rc=0
BLOOD_KICAD_NO_BRIDGE=0 BLOOD_KICAD_BRIDGE="$tmp/probe" "$bin" pcb export u3d -o "$tmp/board.u3d" "$board" || rc=$?
test "$rc" = 37
test -f "$BRIDGE_MARKER"
rc=0
# Any command that still goes to KiCad will do here.
BLOOD_KICAD_BRIDGE="$bin" "$bin" pcb export u3d -o "$tmp/board.u3d" "$board" 2>"$tmp/error" || rc=$?
test "$rc" = 2
grep -q 'recursive KiCad bridge' "$tmp/error"
echo 'CLI bridge checks passed'
