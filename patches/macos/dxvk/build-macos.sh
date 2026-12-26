#!/bin/bash
# Run from the patched DXVK checkout. Keep both release DLLs outside the prefix.
set -euo pipefail
tools=${DXVK_TOOLS:-"$HOME/.local/share/genshin-spritz-mac/dxvk-tools"}
export PATH="$tools/env/bin:$tools/llvm-mingw-20250613-ucrt-macos-universal/bin:$tools/glslang-build/StandAlone:$PATH"
if [[ $(git rev-parse HEAD) != 4948b304195f2898c13689a9ed1d231394402767 ||
      $(git write-tree) != 64c2b8fb21309132870fdb0605289052eae36ff1 ]] || ! git diff --quiet; then
    echo 'Expected the pinned DXVK checkout with the release patch staged (git apply --index).' >&2
    exit 1
fi
build=build-macos-release
if [[ ! -f "$build/build.ninja" ]]; then
    meson setup "$build" --cross-file build-win64.txt --buildtype release \
        -Dstrip=true -Denable_d3d9=false -Denable_d3d10=false
fi
ninja -C "$build" -j28 src/dxgi/dxgi.dll src/d3d11/d3d11.dll
out=$(mktemp -d "$build/pair.XXXXXXXX")
for dll in dxgi d3d11; do
    x86_64-w64-mingw32-strip -o "$out/$dll.dll" "$build/src/$dll/$dll.dll"
done
shasum -a 256 "$out/dxgi.dll" "$out/d3d11.dll"
