#!/bin/bash
# scripts/test-windows-macos.sh TEST...: the ignored window tests on a Mac with someone signed in, each in a process of
# its own, 90 s at most. KICAD_BLOOD_LIB names the engine's library. Fails unless every test named got to its end.
set -u; cd "$(dirname "$0")/.."
log=$(mktemp -d); bad=0
cargo rustc --locked --lib --profile test -- -C link-arg=-Wl,-e,_kb_window_test_main > "$log/build" 2>&1 || { tail -n 60 "$log/build"; exit 1; }
runner=$(find target/debug -type f -name 'kicad_blood_gpui-*' -perm +111 ! -name '*.*' -newer "$log" -print | head -n 1)
[ -n "$runner" ] || runner=$(find target/debug -type f -name 'kicad_blood_gpui-*' -perm +111 ! -name '*.*' -print0 | xargs -0 ls -t | head -n 1)
for t in "$@"; do
  "$runner" --ignored --nocapture "$t" > "$log/$t" 2>&1 & p=$!
  ( sleep 90; kill $p ) 2>/dev/null & w=$!; disown $w
  wait $p; r=$?; kill $w 2>/dev/null
  if [ $r = 0 ] && grep -q '^window test passed' "$log/$t"; then echo "ok $t"; else echo "FAILED $t (exit $r)"; tail -n 20 "$log/$t"; bad=1; fi
done
exit $bad
