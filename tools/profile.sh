#!/usr/bin/env bash
# Makes the profile that a release is compiled with: `rkp` is built so that it counts what runs, it builds the scripts of this repository, and
# the counts are written to OUT. A build with that profile keeps the code that runs often together and compiles it for speed; what it writes is the
# same. Needs no network, and `rustup component add llvm-tools` once.
#
#   tools/profile.sh OUT [--target TRIPLE]
#   RUSTFLAGS="-Cprofile-use=OUT" cargo build --release --locked       (OUT as an absolute path)
#
# RUSTFLAGS that are set already apply to the counting build as well. RATHKIT_PROFILE_KEEP=1 leaves the work folder.
set -euo pipefail
cd "$(dirname "$0")/.."
case "$#" in
  1) out=$1; target=(); folder=release ;;
  3) [ "$2" = --target ] || { echo "usage: tools/profile.sh OUT [--target TRIPLE]" >&2; exit 2; }
     out=$1; target=(--target "$3"); folder=$3/release ;;
  *) echo "usage: tools/profile.sh OUT [--target TRIPLE]" >&2; exit 2 ;;
esac
merge=$(find "$(rustc --print sysroot)" \( -name llvm-profdata -o -name llvm-profdata.exe \) -type f | head -1)
[ -n "$merge" ] || { echo "llvm-profdata is missing: rustup component add llvm-tools" >&2; exit 1; }

work=target/profile
rm -rf "$work/raw" "$work/out"
mkdir -p "$work/raw" "$work/out" "$(dirname "$out")"
# Absolute, and on Windows in the form that programs there read.
here=$(pwd -W 2>/dev/null || pwd)
export LLVM_PROFILE_FILE="$here/$work/raw/%m_%p.profraw"
RUSTFLAGS="${RUSTFLAGS:-} -Cprofile-generate=$here/$work/raw" cargo build --release --locked --target-dir "$work/build" ${target[@]+"${target[@]}"}
rm -f "$work"/raw/*.profraw # those of build steps
rkp=$here/$work/build/$folder/rkp

export RATHKIT_CACHE=off
built=0 other=0
train() {
  if "$rkp" bundle "$@" --no-config >/dev/null 2>&1; then built=$((built + 1)); else other=$((other + 1)); fi
}
# The scripts and style sheets of the repository, each as a program of its own: with imports, or read and written alone. (Some are made to be
# refused by a test. What Pack does for an error counts too, as little as it runs.)
files=()
while IFS= read -r file; do files+=("$file"); done < <(find src npm tools tests examples docs -name node_modules -prune -o -type f \( -name '*.js' -o -name '*.mjs' -o -name '*.cjs' -o -name '*.jsx' -o -name '*.ts' -o -name '*.tsx' -o -name '*.css' \) ! -name '*.d.ts' -size +1k -print | LC_ALL=C sort)
for file in "${files[@]}"; do
  train "$file" --outdir "$work/out/min" --minify
  train "$file" --outdir "$work/out/plain"
  train "$file" --outdir "$work/out/map" --minify --sourcemap
done
[ "$built" -ge 200 ] || { echo "only $built builds of $((built + other)) went through: too few to learn from" >&2; exit 1; }
"$merge" merge -o "$out" "$work/raw"
echo "profile of $built builds ($other were refused): $out, $(wc -c < "$out") bytes"
[ -n "${RATHKIT_PROFILE_KEEP:-}" ] || rm -rf "$work"
