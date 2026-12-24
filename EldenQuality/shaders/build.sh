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
    { "$DXC" -T "${name##*.}_6_6" -E main -HV 2021 -O3 -Qstrip_debug -Fo "$out" "$file" && echo "$name"; } &
    pids+=($!)
done
for pid in "${pids[@]}"; do wait "$pid"; done
