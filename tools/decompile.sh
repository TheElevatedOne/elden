#!/usr/bin/env bash
# decompile.sh RVA...: C-like code of functions of eldenring.exe, from Ghidra's decompiler, without analysing the whole
# program first. Needs Ghidra under .tools/ghidra and the exe imported once:
#   .tools/ghidra/ghidra_*/support/analyzeHeadless work/ghidra EldenRing -import ~/games/elden-ring/eldenring.exe -noanalysis
# Names of classes and singletons that are known are put in.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(dirname "$HERE")
GHIDRA=$(ls -d "$ROOT"/.tools/ghidra/ghidra_*_PUBLIC | tail -1)
PROJECT=$ROOT/work/ghidra
out=$(mktemp --suffix=.c)
"$GHIDRA/support/analyzeHeadless" "$PROJECT" EldenRing -process eldenring.exe -noanalysis \
    -scriptPath "$HERE/ghidra" -postScript Decompile.java "$out" "$@" > "$PROJECT/decompile.log" 2>&1 || { tail -5 "$PROJECT/decompile.log" >&2; exit 1; }
if grep -m1 'SCRIPT ERROR' "$PROJECT/decompile.log" >&2; then exit 1; fi
python3 "$HERE/exe.py" names "$out"
rm -f "$out"
