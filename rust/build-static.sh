#!/usr/bin/env bash
#
# rust/build-static.sh [--check] [ARCH…] — VeloGuard's compiled programs for a
# release: static (musl), so they run whatever library versions a machine has,
# for x86_64 and aarch64, both from one machine (Rust brings its own linker and
# C runtime; no cross compiler). Into rust/prebuilt/ARCH.tar.zst, which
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
# the tests (veloguard/tests/test_prebuilt.py) without building anything.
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
          veloguard-mcp:veloguard-mcp-rs veloguard-hwplan:veloguard-hwplan
          veloguard-fleet:veloguard-fleet veloguard-hook:veloguard-hook
          veloguard-elevate-root:veloguard-elevate-root)
PACKAGES=(-p veloguard -p veloguard-hw -p veloguard-fleet -p veloguard-tools)

# every file these programs are built from
source_hash() {
  find Cargo.toml Cargo.lock build-static.sh src hw fleet tools -type f -print0 | LC_ALL=C sort -z \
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
rc=0
for arch in "${ARCHES[@]}"; do
  target="$arch-unknown-linux-musl"
  rustup target add --toolchain "$TOOLCHAIN" "$target" >/dev/null 2>&1
  (cd "$W/rust" && RUSTFLAGS="-C linker=rust-lld -C link-self-contained=yes -C target-feature=+crt-static -C strip=symbols \
      --remap-path-prefix=$W/cargo/registry/src=/cargo --remap-path-prefix=$W/rust=/veloguard/rust" \
    cargo "+$TOOLCHAIN" build --release --locked --target "$target" --target-dir "$W/target" "${PACKAGES[@]}")
  d="$OUT/$arch"; mkdir -p "$d"
  for p in "${PROGRAMS[@]}"; do install -m755 "$W/target/$target/release/${p%%:*}" "$d/${p##*:}"; done
  source_hash > "$d/SOURCE"
  if [ "$CHECK" = yes ]; then
    mkdir -p "$OUT/have-$arch"; tar --zstd -xf "$HERE/prebuilt/$arch.tar.zst" -C "$OUT/have-$arch"
    if diff <(cd "$d" && sha256sum *) <(cd "$OUT/have-$arch" && sha256sum *); then
      echo "$arch: the committed programs are exactly this source's"
    else
      echo "$arch: DIFFERENT — rebuild with rust/build-static.sh and commit" >&2; rc=1
    fi
  else
    mkdir -p prebuilt
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -C "$d" -cf - . | zstd -19 -q -f -o "prebuilt/$arch.tar.zst"
    echo "$arch: $(du -h "prebuilt/$arch.tar.zst" | cut -f1) ($(du -ch "$d"/veloguard-* | tail -1 | cut -f1) unpacked)"
  fi
done
exit $rc
