#!/usr/bin/env bash
# Compiles the shaders next to this into bin/. What a file is for stands before .hlsl: vs, ps, cs. Needs dxc, from DXC or
# the PATH.
set -euo pipefail
cd "$(dirname "$0")"
DXC=${DXC:-$(command -v dxc || echo ../../.tools/dxc/bin/dxc)}
export LD_LIBRARY_PATH=$(dirname "$DXC")/../lib
mkdir -p bin
pids=()
for file in *.hlsl rays/*.hlsl; do
    name=${file%.hlsl}
    name=${name/\//_}
    out=bin/$name.dxil
    [ "$out" -nt "$file" ] && [ "$out" -nt "$0" ] && [ -z "$(find . -name '*.hlsli' -newer "$out" -print -quit)" ] && continue
    # No higher shader model than needed, so that they run on Windows 10 as well.
    case $file in rays/*) model=6_5 ;; *) model=6_0 ;; esac
    { "$DXC" -T "${name##*.}_$model" -E main -HV 2021 -O3 -Qstrip_debug -Fo "$out" "$file" && echo "$name"; } &
    pids+=($!)
    # A second version for cards that let the shader choose how many threads work together.
    grep -q '^LANES$' "$file" || continue
    { "$DXC" -T "${name##*.}_6_6" -E main -HV 2021 -O3 -Qstrip_debug -Fo "bin/$name.lanes.dxil" "$file" && echo "$name (lanes)"; } &
    pids+=($!)
done
for pid in "${pids[@]}"; do wait "$pid"; done
