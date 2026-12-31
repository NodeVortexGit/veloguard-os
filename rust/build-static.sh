#!/usr/bin/env bash
#
# rust/build-static.sh [--check] [ARCH…] — VeloGuard's compiled programs for a
# release: static (musl), so they run whatever library versions a machine has,
# for x86_64 and aarch64, both from one x86_64 machine (Rust brings its own linker
# and C runtime; no cross compiler). Into rust/prebuilt/ARCH.tar.zst, which
# iso/install-tree.sh lays out — so veloguard-update brings them to every
# installed system together with the scripts they replaced.
#
#   rust/build-static.sh            build both, replace rust/prebuilt/*
#   rust/build-static.sh --check    build both and compare: is what's committed
#                                   exactly what this source builds? (CI)
#
# Reproducible: a pinned toolchain, locked dependencies,
# built at one fixed path (/tmp/veloguard-static) on any machine, no times in
# the archive. The archive also holds
# SOURCE, a hash of the Rust source it was built from: a stale archive fails
# the tests (veloguard/tests/test_prebuilt.py) without building anything. And
# LINKS: the names veloguard-tools answers to, and where each one is linked.
#
# One isn't static: veloguard-voiced loads the speech library as it runs, which
# takes the C library's own loader. It wants a glibc of 2018 or later, and is
# linked by zig — a pinned one, from PyPI — which knows that interface for both
# architectures (voice/zig-link.sh).
#
# Not here: the approval dialog and the installer's window (GTK: they link the
# system's libraries, so the disc's build makes them).
#
# Needs rustup; downloads the pinned toolchain and the two targets if missing.
# (c) VeloGuardOS — IVELINYTBG1
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"
TOOLCHAIN=1.100.1
CHECK=no; [ "${1:-}" = --check ] && { CHECK=yes; shift; }
ARCHES=("$@"); [ ${#ARCHES[@]} -gt 0 ] || ARCHES=(x86_64 aarch64)
# built → its name in /opt/veloguard/bin
PROGRAMS=(veloguard-tools:veloguard-tools veloguard-check:veloguard-check veloguard-integrity:veloguard-integrity
          veloguard:veloguard veloguard-mcp:veloguard-mcp veloguard-hwplan:veloguard-hwplan
          veloguard-fleet:veloguard-fleet veloguard-hook:veloguard-hook
          veloguard-elevate-root:veloguard-elevate-root)
# the tools that stand alone (rust/tools/src/lib.rs: Alone)
for f in tools/src/bin/*.rs; do [ -f "$f" ] && { f="$(basename "$f" .rs)"; PROGRAMS+=("$f:$f"); }; done
PACKAGES=(-p veloguard -p veloguard-hw -p veloguard-fleet -p veloguard-tools)
ZIG_WHEEL=59/e3/2a34676370a11c36b7cd04ffb2439c1089c0530cf4b01408c77cf7f8d9c3/ziglang-0.17.1-py3-none-manylinux_2_12_x86_64.manylinux2010_x86_64.musllinux_1_1_x86_64.whl
ZIG_SUM=ea6cc5d87b033cf0aedfbc8f9549a908cae6c50ac31f1698188fa48a74524b54

# every file these programs are built from
source_hash() {
  find Cargo.toml Cargo.lock build-static.sh src hw fleet tools voice -type f -print0 | LC_ALL=C sort -z \
    | xargs -0 sha256sum | sha256sum | cut -d' ' -f1
}
if [ "${1:-}" = --source-hash ]; then source_hash; exit 0; fi

rustup toolchain install "$TOOLCHAIN" --profile minimal --no-self-update >/dev/null 2>&1 || true
W=/tmp/veloguard-static          # the same path everywhere: it goes into the programs' hashes
mkdir -p -m 700 "$W"
[ -O "$W" ] && [ ! -L "$W" ] || { echo "$W belongs to someone else" >&2; exit 1; }
rm -rf "$W/rust" "$W/out"; mkdir -p "$W/rust" "$W/out"
tar -cf - --exclude=./target --exclude=./prebuilt . | tar -xf - -C "$W/rust"
HERE="$PWD"; OUT="$W/out"
export CARGO_HOME="$W/cargo"
export ZIG="$W/zig-$ZIG_SUM/ziglang/zig" ZIG_GLOBAL_CACHE_DIR="$W/zig-cache" ZIG_LOCAL_CACHE_DIR="$W/zig-cache"
if [ ! -x "$ZIG" ]; then
  curl -fsSL --retry 3 -o "$W/zig.whl" "https://files.pythonhosted.org/packages/$ZIG_WHEEL"
  echo "$ZIG_SUM  $W/zig.whl" | sha256sum -c --quiet -
  rm -rf "$W/zig.new"; unzip -q "$W/zig.whl" -d "$W/zig.new"; chmod +x "$W/zig.new/ziglang/zig"
  mv "$W/zig.new" "$W/zig-$ZIG_SUM"; rm "$W/zig.whl"
fi

# build TARGET RUSTFLAGS PACKAGE… (each target in a folder of its own: in a shared
# one they'd wait for each other's lock)
built() { echo "$W/target/$1/$1/release"; }
build() {
  (cd "$W/rust" && RUSTFLAGS="$2 -C strip=symbols --remap-path-prefix=$W/cargo/registry/src=/cargo --remap-path-prefix=$W/rust=/veloguard/rust" \
    cargo "+$TOOLCHAIN" build --release --locked --target "$1" --target-dir "$W/target/$1" "${@:3}")
}
targets=(); for arch in "${ARCHES[@]}"; do targets+=("$arch-unknown-linux-musl" "$arch-unknown-linux-gnu"); done
rustup target add --toolchain "$TOOLCHAIN" "${targets[@]}" >/dev/null 2>&1
(cd "$W/rust" && cargo "+$TOOLCHAIN" fetch --locked)
jobs=()
for arch in "${ARCHES[@]}"; do
  build "$arch-unknown-linux-musl" "-C linker=rust-lld -C link-self-contained=yes -C target-feature=+crt-static" "${PACKAGES[@]}" & jobs+=($!)
  ZIG_TARGET="$arch-linux-gnu.2.28" build "$arch-unknown-linux-gnu" "-C linker=$W/rust/voice/zig-link.sh" -p veloguard-voice & jobs+=($!)
done
for j in "${jobs[@]}"; do wait "$j"; done

LINKS="$(built "$(uname -m)-unknown-linux-musl")/veloguard-tools"   # asked for its links, so: this machine's
if [[ " ${ARCHES[*]} " != *" $(uname -m) "* ]]; then
  rustup target add --toolchain "$TOOLCHAIN" "$(uname -m)-unknown-linux-musl" >/dev/null 2>&1
  build "$(uname -m)-unknown-linux-musl" "-C linker=rust-lld -C link-self-contained=yes -C target-feature=+crt-static" -p veloguard-tools
fi

rc=0
for arch in "${ARCHES[@]}"; do
  d="$OUT/$arch"; mkdir -p "$d"
  for p in "${PROGRAMS[@]}"; do install -m755 "$(built "$arch-unknown-linux-musl")/${p%%:*}" "$d/${p##*:}"; done
  install -m755 "$(built "$arch-unknown-linux-gnu")/veloguard-voiced" "$d/veloguard-voiced"
  source_hash > "$d/SOURCE"
  "$LINKS" --links > "$d/LINKS"
  if [ "$CHECK" = yes ]; then
    mkdir -p "$OUT/have-$arch"; tar --zstd -xf "$HERE/prebuilt/$arch.tar.zst" -C "$OUT/have-$arch"
    if diff <(cd "$d" && sha256sum *) <(cd "$OUT/have-$arch" && sha256sum *); then
      echo "$arch: the committed programs are exactly this source's"
    else
      echo "$arch: DIFFERENT — rebuild with rust/build-static.sh and commit" >&2; rc=1
    fi
  else
    mkdir -p prebuilt
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -C "$d" -cf - . | zstd -19 -q -f -o "prebuilt/.$arch.part"
    mv -f "prebuilt/.$arch.part" "prebuilt/$arch.tar.zst"     # (whole or not at all)
    echo "$arch: $(du -h "prebuilt/$arch.tar.zst" | cut -f1) ($(du -ch "$d"/veloguard-* | tail -1 | cut -f1) unpacked)"
  fi
done
exit $rc
