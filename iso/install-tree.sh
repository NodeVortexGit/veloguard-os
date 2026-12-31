#!/usr/bin/env bash
#
# install-tree.sh — where VeloGuardOS's own files go, for the ISO and for
# updates: ONE layout, so an updated system matches a fresh install.
#
#   install-tree.sh --src REPO --root DIR --mode live        # iso/build.sh: the live image
#   install-tree.sh --src REPO --root DIR --mode installed   # veloguard-update: an installed system
#
# DIR must not have /opt/veloguard yet (a fresh profile or staging tree).
#
# 'installed' leaves out what only the live session has, i.e. what the
# installer strips from the target (veloguard-target cleanup): the
# installer itself, its launcher and polkit rule, the live hostname, and the
# hardware probe that feeds the installer's Desktop page. Everything else the
# live session's own setup creates (the live user, autologin, passwordless
# sudo, which display manager, which services are on) stays in build.sh:
# that is the ISO's business, never an update's.
#
# A flavour without a desktop (DESKTOP=none: the server) gets none of what only
# a desktop reads.
#
#   --flavour NAME  which disc (iso/flavours/NAME): regular (the default) or vm.
#               Its overlay and package lists go in, and its flavour.conf is
#               kept as /usr/share/veloguard/flavour.conf, so veloguard-update
#               lays the same flavour out again on that system.
#   --lenient   sources that don't exist are skipped (an older release's tree,
#               staged as the merge base for a first update)
set -euo pipefail
SRC="" ROOT="" MODE="" LENIENT=0 FLAVOUR=regular
while [ $# -gt 0 ]; do
  case "$1" in
    --src)     SRC="${2:-}"; shift 2 ;;
    --root)    ROOT="${2:-}"; shift 2 ;;
    --mode)    MODE="${2:-}"; shift 2 ;;
    --flavour) FLAVOUR="${2:-}"; shift 2 ;;
    --lenient) LENIENT=1; shift ;;
    *) echo "install-tree.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
case "$MODE" in live|installed) ;; *) echo "install-tree.sh: --mode live|installed" >&2; exit 2 ;; esac
[ -d "$SRC/veloguard" ] && [ -n "$ROOT" ] || { echo "install-tree.sh: --src REPO --root DIR" >&2; exit 2; }
[ ! -e "$ROOT/opt/veloguard" ] || { echo "install-tree.sh: $ROOT/opt/veloguard exists — want a fresh root" >&2; exit 2; }
R="$ROOT"

# the flavour: KEY=value lines, read — never sourced
[[ "$FLAVOUR" =~ ^[a-z0-9][a-z0-9-]*$ ]] || { echo "install-tree.sh: bad --flavour '$FLAVOUR'" >&2; exit 2; }
FDIR="$SRC/iso/flavours/$FLAVOUR"
if [ ! -f "$FDIR/flavour.conf" ]; then
  # an older tree has no flavours: its one layout is the regular one
  if [ "$FLAVOUR" = regular ] || [ "$LENIENT" -eq 1 ]; then FDIR=""
  else echo "install-tree.sh: no flavour '$FLAVOUR' (iso/flavours/$FLAVOUR/flavour.conf)" >&2; exit 2; fi
fi
fconf() {   # fconf KEY DEFAULT
  local v=""
  [ -n "$FDIR" ] && v="$(sed -n "s/^$1=\"\{0,1\}\([^\"]*\)\"\{0,1\}[[:space:]]*\$/\1/p" "$FDIR/flavour.conf" | head -n1)"
  printf '%s' "${v:-$2}"
}
DESKTOP="$(fconf DESKTOP hyprland)" DESKTOP_NAME="$(fconf DESKTOP_NAME "VeloGuard Hyprland")"
DM="$(fconf DISPLAY_MANAGER sddm)"
desktop() { [ "$DESKTOP" != none ]; }

# (lenient: an older tree may lack a source — skip it instead of failing)
src() { [ -e "$1" ] || [ -L "$1" ] || { [ "$LENIENT" -eq 1 ] && return 1; }; return 0; }

# 3.6 our self-built packages (the Hyprland fork, Albert) — kept on the system:
#     an installed system has no [veloguard] repo, and the installer's "add a
#     desktop later" path reinstalls them from /usr/share/veloguard/repo.
if ! desktop; then :
elif install -d "$R/usr/share/veloguard/repo"; compgen -G "$SRC/iso/pkgs/hyprland-multicursor-[0-9]*.pkg.tar.zst" >/dev/null; then
  cp "$SRC/iso/pkgs/"hyprland-multicursor-[0-9]*.pkg.tar.zst "$R/usr/share/veloguard/repo/"
elif [ "$LENIENT" -eq 0 ]; then
  echo "install-tree.sh: iso/pkgs has no hyprland-multicursor package" >&2; exit 1
fi
! desktop || cp "$SRC/iso/pkgs/"albert-[0-9]*.pkg.tar.zst "$R/usr/share/veloguard/repo/" 2>/dev/null || true

# 4. the guard
mkdir -p "$R/opt"
cp -r "$SRC/veloguard"      "$R/opt/veloguard"
if desktop && src "$SRC/Bulgarian_Mode"; then cp -r "$SRC/Bulgarian_Mode" "$R/opt/Bulgarian_Mode"; fi
# a checkout's business, not a system's: the tests, the tour, the kernel's builder
rm -rf "$R/opt/veloguard/tests" "$R/opt/veloguard/demo.sh" "$R/opt/veloguard/bin/veloguard-kernel-sync"
mkdir -p "$R/opt/veloguard/bin"
find "$R/opt/veloguard" -name __pycache__ -type d -exec rm -rf {} + 2>/dev/null || true

# 5. the static overlay, then the flavour's on top (it may replace files)
# (without a desktop, from a copy of it less the desktop's files: DIR may hold
# the packages' own already, which stay)
OVERLAY="$SRC/iso/airootfs"
if ! desktop; then
  OVERLAY="$(mktemp -d)"
  cp -r "$SRC/iso/airootfs/." "$OVERLAY/"
  (cd "$OVERLAY" && rm -rf etc/sddm.conf.d etc/xdg usr/share/applications usr/share/backgrounds \
    etc/systemd/user/blueman-applet.service etc/systemd/user/swaync.service.d \
    etc/systemd/system/cups.service.d etc/systemd/system/proton.VPN.service.d \
    etc/pacman.d/hooks/90-veloguard-hyprland-lua.hook etc/pacman.d/hooks/zz-veloguard-fc-cache.hook)
  find "$OVERLAY" -mindepth 1 -type d -empty -delete
fi
[ -d "$OVERLAY" ] && cp -r "$OVERLAY/." "$R/"
desktop || rm -rf "$OVERLAY"
if [ -n "$FDIR" ] && [ -d "$FDIR/airootfs" ]; then cp -r "$FDIR/airootfs/." "$R/"; fi
if [ "$MODE" = installed ]; then
  rm -rf "$R/etc/calamares"
  rm -f  "$R/etc/hostname" \
         "$R/usr/share/applications/install-to-disk.desktop" \
         "$R/usr/share/applications/install-to-disk-advanced.desktop" \
         "$R/etc/polkit-1/rules.d/49-veloguard-live-calamares.rules"
fi

# 5a. the desktop layer (see desktop/README.md):
#     shipped defaults -> /usr/share/veloguard/desktop, themes, hardware, agents;
#     per-user skel -> /etc/skel (seeds NEW accounts only); helpers -> /usr/local/bin
mkdir -p "$R/usr/share/veloguard" "$R/usr/local/bin"
if src "$SRC/desktop/hardware"; then cp -r "$SRC/desktop/hardware" "$R/usr/share/veloguard/hardware"; fi
if src "$SRC/desktop/agents";   then cp -r "$SRC/desktop/agents"   "$R/usr/share/veloguard/agents"; fi
if desktop; then
mkdir -p "$R/etc/skel/.config"
cp -r "$SRC/desktop/defaults" "$R/usr/share/veloguard/desktop"
cp -r "$SRC/desktop/themes"   "$R/usr/share/veloguard/themes"
# VeloGuard's GNOME Shell extension (inert until a GNOME install enables it)
if src "$SRC/desktop/defaults/gnome/veloguard@veloguardos"; then
  install -d "$R/usr/share/gnome-shell/extensions"
  cp -r "$SRC/desktop/defaults/gnome/veloguard@veloguardos" "$R/usr/share/gnome-shell/extensions/"
fi
# VeloGuard's login screen for GDM (switched on by 99_veloguard.gschema.override)
if src "$SRC/desktop/login/gnome/veloguard-login@veloguardos"; then
  install -d "$R/usr/share/gnome-shell/extensions"
  cp -r "$SRC/desktop/login/gnome/veloguard-login@veloguardos" "$R/usr/share/gnome-shell/extensions/"
fi
# VeloGuard's login screen for SDDM (switched on by
# /etc/sddm.conf.d/05-veloguard-theme.conf, part of the overlay)
if src "$SRC/desktop/login/sddm/veloguard"; then
  install -d "$R/usr/share/sddm/themes"
  cp -r "$SRC/desktop/login/sddm/veloguard" "$R/usr/share/sddm/themes/"
fi
# the desktop package sets (Hyprland's, GNOME's), so a headless install knows
# what to remove and the installer what to add; and the rest of the disc's
# packages as this flavour has them — veloguard-update compares these lists to
# a new release's to tell which packages it newly adds
install -Dm644 "$SRC/desktop/packages.desktop" "$R/usr/share/veloguard/packages.desktop"
if src "$SRC/desktop/packages.gnome"; then install -Dm644 "$SRC/desktop/packages.gnome" "$R/usr/share/veloguard/packages.gnome"; fi
fi
# a flavour with a whole list of its own (the server) has just that one
if [ -n "$FDIR" ] && [ -f "$FDIR/packages.list" ]; then
  install -Dm644 "$FDIR/packages.list" "$R/usr/share/veloguard/packages.extra"
elif src "$SRC/iso/packages.extra"; then
  {
    if [ -n "$FDIR" ] && [ -f "$FDIR/packages.drop" ]; then
      grep -vxF -f <(grep -vE '^[[:space:]]*(#|$)' "$FDIR/packages.drop") "$SRC/iso/packages.extra" || true
    else
      cat "$SRC/iso/packages.extra"
    fi
    if [ -n "$FDIR" ] && [ -f "$FDIR/packages.add" ]; then
      printf '\n# --- the %s flavour (iso/flavours/%s/packages.add)\n' "$FLAVOUR" "$FLAVOUR"
      cat "$FDIR/packages.add"
    fi
  } > "$R/usr/share/veloguard/packages.extra"
  chmod 644 "$R/usr/share/veloguard/packages.extra"
fi
if [ -n "$FDIR" ]; then install -Dm644 "$FDIR/flavour.conf" "$R/usr/share/veloguard/flavour.conf"; fi
# a disc whose desktop is GNOME carries VeloGuard's GNOME defaults system-wide
# (elsewhere the installer puts them in when GNOME is picked)
if [ "$DESKTOP" = gnome ] && src "$SRC/desktop/defaults/gnome/dconf/00-veloguard"; then
  install -Dm644 "$SRC/desktop/defaults/gnome/dconf/00-veloguard" "$R/etc/dconf/db/local.d/00-veloguard"
  if src "$SRC/desktop/defaults/gnome/99_veloguard.gschema.override"; then
    install -Dm644 "$SRC/desktop/defaults/gnome/99_veloguard.gschema.override" "$R/usr/share/glib-2.0/schemas/99_veloguard.gschema.override"
  fi
fi
if desktop; then
# the logo (GNOME's login screen and About page)
for f in "$SRC/desktop/art/"*.svg; do
  [ -f "$f" ] || continue
  install -Dm644 "$f" "$R/usr/share/pixmaps/$(basename "$f")"
done
cp -r "$SRC/desktop/skel/.config/." "$R/etc/skel/.config/"
[ -d "$SRC/desktop/skel/.local" ] && cp -a "$SRC/desktop/skel/.local" "$R/etc/skel/"
# the sessions some discs start in (gaming: Steam under gamescope; theater:
# VeloGuard TV, the remote-friendly launcher), the
# desktop switch Steam's "Switch to Desktop" uses, and its polkit rule
if src "$SRC/desktop/sessions"; then
  install -d "$R/usr/share/wayland-sessions"
  install -Dm644 "$SRC/desktop/sessions/veloguard-gaming.desktop" "$R/usr/share/wayland-sessions/veloguard-gaming.desktop"
  install -Dm644 "$SRC/desktop/sessions/veloguard-tv.desktop" "$R/usr/share/wayland-sessions/veloguard-tv.desktop"
  # (the way back from the desktop, only where one started from there: Albert
  # shows an entry whatever its TryExec says)
  case "$(fconf SESSION hyprland)" in
    veloguard-gaming) back=veloguard-return-to-gaming ;;
    veloguard-tv) back=veloguard-return-to-tv ;;
    *) back= ;;
  esac
  [ -z "$back" ] || install -Dm644 "$SRC/desktop/sessions/$back.desktop" "$R/usr/share/applications/$back.desktop"
  install -Dm644 "$SRC/desktop/sessions/49-veloguard-session-switch.rules" "$R/etc/polkit-1/rules.d/49-veloguard-session-switch.rules"
fi
fi
# the owner's own additions (owner/README.md): scripts, launcher entries,
# Hyprland snippets, user services — laid out by every build and every update
if src "$SRC/owner"; then
  for f in "$SRC/owner/bin/"*; do
    [ -f "$f" ] && install -Dm755 "$f" "$R/usr/local/bin/$(basename "$f")"
  done
  if desktop; then
    for f in "$SRC/owner/applications/"*.desktop; do
      [ -f "$f" ] && install -Dm644 "$f" "$R/usr/share/applications/$(basename "$f")"
    done
    install -d "$R/usr/share/veloguard/owner/hypr"
    for f in "$SRC/owner/hypr/"*.lua; do
      [ -f "$f" ] && install -Dm644 "$f" "$R/usr/share/veloguard/owner/hypr/$(basename "$f")"
    done
  fi
  for f in "$SRC/owner/systemd-user/"*.service "$SRC/owner/systemd-user/"*.timer; do
    [ -f "$f" ] && install -Dm644 "$f" "$R/etc/systemd/user/$(basename "$f")"
  done
fi
# the active theme on the very first login (useradd copies /etc/skel, links too)
if desktop; then
  mkdir -p "$R/etc/skel/.config/veloguard"
  ln -sfn /usr/share/veloguard/themes/aurora "$R/etc/skel/.config/veloguard/current"
fi

# 6. the guard's scripts on PATH (the guard itself: 6a; here only for an older
#    release's tree, where it was a shell launcher)
for b in veloguard veloguard-install veloguard-install-gui veloguard-mcp; do
  [ -e "$SRC/veloguard/bin/$b" ] || continue
  ln -sf "/opt/veloguard/bin/$b" "$R/usr/local/bin/$b"
done
# 6a. VeloGuard's compiled programs (rust/): the release's own static builds
#     for this machine, so an update brings them with everything else
#     (rust/build-static.sh). The small tools are one program under many
#     names. (The approval dialog and the installer's window link GTK: the
#     disc's build makes those, iso/build.sh.)
ARCH="${VELOGUARD_ARCH:-$(uname -m)}"
PROGRAMS="$SRC/rust/prebuilt/$ARCH.tar.zst"
if [ -f "$PROGRAMS" ]; then
  tar --zstd --no-same-owner --exclude=SOURCE --exclude=LINKS -xf "$PROGRAMS" -C "$R/opt/veloguard/bin"
  { tar --zstd -xOf "$PROGRAMS" ./LINKS 2>/dev/null \
      || for t in ai-usage bar clean-config-buttons hypr-migrate kimi-usage netid theme-colors voice; do   # (an older release's archive)
           echo "veloguard-$t /usr/local/bin/veloguard-$t"; done; } | while read -r name links; do
    [ -e "$R/opt/veloguard/bin/$name" ] || ln -s veloguard-tools "$R/opt/veloguard/bin/$name"
    for l in $links; do mkdir -p "$R${l%/*}"; ln -sf "/opt/veloguard/bin/$name" "$R$l"; done
  done
  for b in veloguard veloguard-mcp veloguard-hwplan veloguard-fleet; do ln -sf "/opt/veloguard/bin/$b" "$R/usr/local/bin/$b"; done
  # Albert is our own x86_64 package, and Arch's Tor launcher only fetches the x86_64
  # browser: elsewhere ours answer to their names (but for a real one this system
  # has there itself)
  if desktop && [ "$ARCH" != x86_64 ]; then
    for b in albert:veloguard-albert torbrowser-launcher:veloguard-tor-browser; do
      at="/usr/local/bin/${b%%:*}"
      if [ "$MODE" = live ] || [ -L "$at" ] || [ ! -e "$at" ]; then ln -s "/opt/veloguard/bin/${b#*:}" "$R$at"; fi
    done
  fi
elif [ "$LENIENT" -eq 0 ]; then
  echo "install-tree.sh: no $PROGRAMS — rust/build-static.sh makes it" >&2; exit 1
fi
# Ookla's Speedtest CLI as `speedtest`: veloguard-speedtest fetches Ookla's own
# build (pinned) on the first online boot or the first run — never on the disc
install -Dm644 "$SRC/veloguard/provision/veloguard-speedtest-fetch.service" \
  "$R/etc/systemd/system/veloguard-speedtest-fetch.service"
mkdir -p "$R/etc/systemd/system/multi-user.target.wants"
ln -sf /etc/systemd/system/veloguard-speedtest-fetch.service \
  "$R/etc/systemd/system/multi-user.target.wants/veloguard-speedtest-fetch.service"
! desktop || install -Dm644 "$SRC/veloguard/ui/bulgarian-mode.desktop" \
  "$R/usr/share/applications/bulgarian-mode.desktop"

# 6b. the offline kernel updater (apply-on-reboot; the restart prompt opts in)
install -Dm644 "$SRC/veloguard/provision/veloguard-offline-update.service" \
  "$R/etc/systemd/system/veloguard-offline-update.service"
mkdir -p "$R/etc/systemd/system/system-update.target.wants"
ln -sf /etc/systemd/system/veloguard-offline-update.service \
  "$R/etc/systemd/system/system-update.target.wants/veloguard-offline-update.service"

# 7. the guard's units (which of the SYSTEM's services are on — NetworkManager,
#    the display manager, the masks — is build.sh's, not this layout's)
mkdir -p "$R/etc/systemd/system/multi-user.target.wants" "$R/etc/systemd/system/timers.target.wants"
# Wi-Fi auto-protect: NM runs the dispatcher hook on every Wi-Fi "up" (a link to
# the tool, laid out with the programs in 6)
install -Dm644 "$SRC/veloguard/provision/veloguard-update.service" "$R/etc/systemd/system/veloguard-update.service"
install -Dm644 "$SRC/veloguard/provision/veloguard-update.timer"   "$R/etc/systemd/system/veloguard-update.timer"
ln -sf /etc/systemd/system/veloguard-update.timer "$R/etc/systemd/system/timers.target.wants/veloguard-update.timer"
# privacy: the data-broker opt-out timer (no-ops until the user sets an identity)
if src "$SRC/veloguard/provision/veloguard-privacy.service"; then
  install -Dm644 "$SRC/veloguard/provision/veloguard-privacy.service" "$R/etc/systemd/system/veloguard-privacy.service"
  install -Dm644 "$SRC/veloguard/provision/veloguard-privacy.timer"   "$R/etc/systemd/system/veloguard-privacy.timer"
  ln -sf /etc/systemd/system/veloguard-privacy.timer "$R/etc/systemd/system/timers.target.wants/veloguard-privacy.timer"
fi
# the installer on this disc: its desktop preselected on the Desktop page (and
# the offline fallback), its display manager enabled
if [ "$MODE" = live ] && [ -d "$R/etc/calamares" ]; then
  printf '// written by iso/install-tree.sh from iso/flavours/%s/flavour.conf\n.pragma library\nvar flavour = "%s";\nvar desktop = "%s";\nvar desktopName = "%s";\n' \
    "$FLAVOUR" "$FLAVOUR" "$DESKTOP" "$DESKTOP_NAME" > "$R/etc/calamares/branding/veloguardos/flavour.js"
  if [ "$DM" != sddm ]; then
    sed -i "s/^\([[:space:]]*- name: \)sddm\.service\$/\1$DM.service/" "$R/etc/calamares/modules/services-systemd.conf"
    sed -i "s/^\([[:space:]]*- \)sddm\$/\1$DM/" "$R/etc/calamares/modules/displaymanager.conf"
  fi
fi
# the live session's hardware probe (hw.js for the installer's Desktop page);
# the tool itself (veloguard-hwprobe, one of the compiled ones) stays on PATH for humans
if [ "$MODE" = live ]; then
  install -Dm644 "$SRC/veloguard/provision/veloguard-hwprobe.service" "$R/etc/systemd/system/veloguard-hwprobe.service"
  ln -sf /etc/systemd/system/veloguard-hwprobe.service \
    "$R/etc/systemd/system/multi-user.target.wants/veloguard-hwprobe.service"
fi
# the headless SSH link (inert without /etc/veloguard/ssh-link.conf)
for u in veloguard-ssh-link.service veloguard-ssh-link-issue.path veloguard-ssh-link-issue.service; do
  if src "$SRC/veloguard/provision/$u"; then install -Dm644 "$SRC/veloguard/provision/$u" "$R/etc/systemd/system/$u"; fi
done
# what a fast (offline) install leaves for the first online boot: the sandbox
# tiers + ClamAV's database (the installer arms it with a marker + wants link)
install -Dm644 "$SRC/veloguard/provision/veloguard-sandbox-pending.service" \
  "$R/etc/systemd/system/veloguard-sandbox-pending.service"
# hardware/driver setup — the first-boot retry when the install was offline
install -Dm644 "$SRC/veloguard/provision/veloguard-hardware.service" "$R/etc/systemd/system/veloguard-hardware.service"
ln -sf /etc/systemd/system/veloguard-hardware.service \
  "$R/etc/systemd/system/multi-user.target.wants/veloguard-hardware.service"

# 7.4 identity: Arch's filesystem package ships its own os-release, so an
#     overlay file would be clobbered — a boot-time service puts ours back
cat > "$R/etc/systemd/system/veloguard-branding.service" <<'UNIT'
[Unit]
Description=VeloGuardOS identity branding
Before=sddm.service display-manager.service
ConditionPathExists=!/var/lib/veloguard/.branded
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/bin/bash -c 'cp -f /opt/veloguard/branding/os-release /usr/lib/os-release; mkdir -p /var/lib/veloguard; touch /var/lib/veloguard/.branded'
[Install]
WantedBy=multi-user.target
UNIT
ln -sf /etc/systemd/system/veloguard-branding.service \
  "$R/etc/systemd/system/multi-user.target.wants/veloguard-branding.service"

# Wi-Fi on any hardware: the boot-time autodetect service
install -Dm644 "$SRC/veloguard/provision/veloguard-wifi-autodetect.service" \
  "$R/etc/systemd/system/veloguard-wifi-autodetect.service"
ln -sf /etc/systemd/system/veloguard-wifi-autodetect.service \
  "$R/etc/systemd/system/multi-user.target.wants/veloguard-wifi-autodetect.service"
