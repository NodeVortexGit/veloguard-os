#!/usr/bin/env bash
#
# rebuild.sh PKG — rebuild one of VeloGuard's own packages (iso/pkgs-src/PKG:
# hyprland-multicursor, albert, brother-dcpt530dw) against TODAY's Arch, in a clean root, check
# that its binaries find every library, and put it in iso/pkgs — the local
# [veloguard] repository the ISO installs from and veloguard-update hands to
# pacman alongside -Syu.
#
#   sudo iso/pkgs-src/rebuild.sh hyprland-multicursor
#
# WHEN: Arch moved a library the package links, and pacman -Syu says
#   ":: installing hyprgraphics (0.7.0-1) breaks dependency
#    'libhyprgraphics.so=5-64' required by hyprland-multicursor".
# Bump pkgrel in its PKGBUILD first (same source, new build), run this, commit
# iso/pkgs + the PKGBUILD. Installed systems then get it from veloguard-update
# in the same transaction as the library — nothing breaks in between.
#
# Needs root on Arch (or an Arch container) with arch-install-scripts. The
# build runs as an unprivileged user in a throwaway root that has exactly the
# PKGBUILD's dependencies (the devtools idea, without systemd-nspawn).
set -euo pipefail
say()  { printf '\033[1;36m[rebuild]\033[0m %s\n' "$*"; }
die()  { printf '\033[1;31m[rebuild]\033[0m %s\n' "$*" >&2; exit 1; }

PKG="${1:-}"
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
SRC="$REPO/iso/pkgs-src/$PKG"
[ -n "$PKG" ] && [ -f "$SRC/PKGBUILD" ] || die "usage: rebuild.sh <$(ls "$REPO/iso/pkgs-src" | grep -v '\.sh$' | tr '\n' '|' | sed 's/|$//')>"
[ "$(id -u)" -eq 0 ] || die "run as root (it builds a clean root with pacstrap)"
for t in pacstrap arch-chroot repo-add; do command -v "$t" >/dev/null || die "$t is missing (pacman -S arch-install-scripts pacman)"; done

B="$(mktemp -d /var/tmp/veloguard-rebuild.XXXXXX)"
cleanup() { mountpoint -q "$B" 2>/dev/null && umount -R "$B"; rm -rf --one-file-system -- "${B:?}"; }
trap cleanup EXIT

mapfile -t deps < <(bash -c 'source "$1"; printf "%s\n" "${depends[@]}" "${makedepends[@]}"' _ "$SRC/PKGBUILD" \
                    | grep -v '\.so$')
say "a clean, current Arch root with ${#deps[@]} build/runtime dependencies…"
pacstrap -c -G -M "$B" base-devel git "${deps[@]}" >/dev/null
mount --bind "$B" "$B"          # a mountpoint, as pacman inside expects (its disk-space check)
say "building against: $(arch-chroot "$B" pacman -Q "${deps[@]}" 2>/dev/null | grep -E '^(hypr|aquamarine|re2|qt6-base)' | tr '\n' ' ')"

arch-chroot "$B" useradd -m builder
mkdir -p "$B/build"
cp -r "$SRC/." "$B/build/"
pass=(HOME=/home/builder PATH=/usr/bin LANG=C.UTF-8 "MAKEFLAGS=-j$(nproc)")
for v in HTTPS_PROXY https_proxy; do [ -n "${!v:-}" ] && pass+=("$v=${!v}"); done
ca="${GIT_SSL_CAINFO:-${SSL_CERT_FILE:-}}"            # a proxy that re-signs TLS
# git (GIT_SSL_CAINFO) and makepkg's curl downloads (SSL_CERT_FILE, CURL_CA_BUNDLE)
if [ -n "$ca" ] && [ -r "$ca" ]; then
  cp "$ca" "$B/build/.ca.crt"
  pass+=(GIT_SSL_CAINFO=/build/.ca.crt SSL_CERT_FILE=/build/.ca.crt CURL_CA_BUNDLE=/build/.ca.crt)
fi
arch-chroot "$B" chown -R builder: /build
say "makepkg (as an unprivileged user)…"
arch-chroot "$B" runuser -u builder -- env "${pass[@]}" bash -c 'cd /build && makepkg --noconfirm --nocheck' \
  || die "the build failed (above)"

shopt -s nullglob
built=("$B"/build/"$PKG"-[0-9]*.pkg.tar.zst)
[ ${#built[@]} -eq 1 ] || die "expected one package, got: ${built[*]##*/}"
pkg="${built[0]##*/}"

say "smoke test: install it in the build root, every binary finds its libraries…"
arch-chroot "$B" pacman -U --noconfirm "/build/$pkg" >/dev/null
missing="$(arch-chroot "$B" bash -c "pacman -Qlq '$PKG' | grep -E '^/usr/(bin|lib)/[^/]+$' | while read -r f; do [ -f \"\$f\" ] && ldd \"\$f\" 2>/dev/null | grep 'not found'; done" || true)"
[ -z "$missing" ] || die "unresolved libraries: $missing"

say "into iso/pkgs (the old build of $PKG goes)…"
cp "${built[0]}" "$REPO/iso/pkgs/"
(cd "$REPO/iso/pkgs" && repo-add -q -R veloguard.db.tar.gz "$pkg")
say "done: iso/pkgs/$pkg — commit it with the PKGBUILD:"
echo "    git add iso/pkgs iso/pkgs-src/$PKG/PKGBUILD"
