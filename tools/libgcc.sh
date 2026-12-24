#!/usr/bin/env bash
# Links libgcc into the Linux builds for glibc, so that starting `rkp` loads the C library and nothing else. Rust asks for `libgcc_s.so.1`, for
# what a panic says about where it was; finding and loading it takes a tenth of the time a start takes. Its license lets a program that was
# compiled with it be given out on any terms (the GCC Runtime Library Exception).
#
#   tools/libgcc.sh flags DIR   writes what the linker is to find for `-lgcc_s` into DIR, and prints the RUSTFLAGS that lead it there
#   tools/libgcc.sh check RKP   fails when the program needs a library other than the C library
set -euo pipefail
case "${1:-} $#" in
  "flags 2")
    mkdir -p "$2"
    dir=$(cd "$2" && pwd)
    cc=${CC:-cc}
    unwinder=$("$cc" -print-file-name=libgcc_eh.a)
    rest=$("$cc" -print-file-name=libgcc.a)
    # A compiler that does not have the file prints the bare name.
    [ -f "$unwinder" ] && [ -f "$rest" ] || { echo "$cc has no static libgcc" >&2; exit 1; }
    printf 'GROUP ( "%s" "%s" )\n' "$unwinder" "$rest" > "$dir/libgcc_s.so"
    echo "-L native=$dir"
    ;;
  "check 2")
    needed=$(readelf -d "$2" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')
    echo "$2 needs:" $needed
    [ -n "$needed" ] || { echo "it names no library at all: is it the build for glibc?" >&2; exit 1; }
    others=$(printf '%s\n' "$needed" | grep -vE '^(libc\.so\.6|ld-linux.*)$' || true)
    [ -z "$others" ] || { echo "it is to need only the C library, not:" $others >&2; exit 1; }
    ;;
  *)
    echo "usage: tools/libgcc.sh flags DIR | check RKP" >&2
    exit 2
    ;;
esac
