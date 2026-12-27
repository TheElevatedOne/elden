#!/usr/bin/env bash
# package.sh [OUT]: the archives for a release, one per mod, in OUT (default: nexus/). Each holds one folder that goes
# next to the .me3 profile: the DLL, what it loads from its own folder, a short README and the licenses.
# Run `make build` before. FFX and DXC_WIN name the folders with the DLLs of AMD and Microsoft, as in the Makefile.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT=${1:-$ROOT/nexus}
BIN=$ROOT/target/x86_64-pc-windows-gnu/release
FFX=${FFX:-$ROOT/.tools/ffx/Kits/FidelityFX/signedbin}
DXC_WIN=${DXC_WIN:-$ROOT/.tools/dxc-win}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$OUT"

# Text files with the line ends that every editor on Windows shows right.
text() { sed 's/\r$//; s/$/\r/' "$1" > "$2"; }

for mod in ERPF ERQL ERSF; do
    version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/$mod/Cargo.toml" | head -1)
    grep -q "^## $version\$" "$ROOT/$mod/CHANGELOG.md" || { echo "$mod: CHANGELOG.md has no entry for $version" >&2; exit 1; }
    dir=$work/$mod
    mkdir -p "$dir/licenses"
    cp "$BIN/$mod.dll" "$dir/"
    sed "s/@VERSION@/$version/" "$ROOT/$mod/package/README.txt" > "$work/readme"
    text "$work/readme" "$dir/README.txt"
    text "$ROOT/LICENSE" "$dir/LICENSE.txt"
    python3 "$ROOT/tools/notices.py" "$mod" > "$work/notices"
    text "$work/notices" "$dir/licenses/Rust crates.txt"
    if [ "$mod" = ERQL ]; then
        cp "$FFX/amd_fidelityfx_loader_dx12.dll" "$FFX/amd_fidelityfx_upscaler_dx12.dll" \
            "$FFX/amd_fidelityfx_framegeneration_dx12.dll" "$DXC_WIN/dxcompiler.dll" "$dir/"
        for f in "$ROOT/$mod/licenses"/*; do text "$f" "$dir/licenses/$(basename "$f")"; done
    fi
    # The same archive from the same files: no times of this machine in it.
    find "$dir" -exec touch -d '2026-01-01 00:00:00 UTC' {} +
    rm -f "$OUT/$mod-$version.zip"
    (cd "$work" && find "$mod" -type f | LC_ALL=C sort | TZ=UTC zip -q -X -9 "$OUT/$mod-$version.zip" -@)
    echo "$OUT/$mod-$version.zip  $(du -h "$OUT/$mod-$version.zip" | cut -f1)"
done
(cd "$OUT" && sha256sum ER??-*.zip > SHA256SUMS)
