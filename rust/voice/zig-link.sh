#!/bin/sh
# The linker for veloguard-voiced (rust/build-static.sh): zig, which has every
# glibc's interface for every architecture. $ZIG: zig itself; $ZIG_TARGET: e.g.
# aarch64-linux-gnu.2.28.
#
# Rust asks for the workaround of a Cortex-A53 fault (Raspberry Pi 3 and many
# small boards: a load from the wrong address, once in a while). zig's own front
# end refuses that option, its linker knows it: so zig links once and says how,
# and the same link is done again with it.
fix=
n=$#
while [ "$n" -gt 0 ]; do
  a=$1; shift; n=$((n - 1))
  if [ "$a" = -Wl,--fix-cortex-a53-843419 ]; then fix=${a#-Wl,}; else set -- "$@" "$a"; fi
done
[ -n "$fix" ] || exec "$ZIG" cc -target "$ZIG_TARGET" "$@"
said=$(ZIG_VERBOSE_LINK=1 "$ZIG" cc -target "$ZIG_TARGET" "$@" 2>&1 >/dev/null) || { echo "$said" >&2; exit 1; }
link=$(echo "$said" | sed -n "s/^ *ld\.lld \(.* -pie -o .*\)/ld.lld $fix \1/p" | tail -n 1)
[ -n "$link" ] || { echo "zig-link.sh: zig didn't say how it linked" >&2; exit 1; }
# shellcheck disable=SC2086 — words, as zig printed them; no path here has a space
exec "$ZIG" $link
