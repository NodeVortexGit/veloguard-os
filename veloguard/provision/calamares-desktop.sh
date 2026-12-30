#!/usr/bin/env bash
#
# calamares-desktop — install the desktop picked on the installer's Desktop page
# (Global Storage `veloguard_desktop`) into the target. Runs IN the target
# chroot, after calamares-target-net.sh gave it DNS.
#
#   calamares-desktop.sh <desktop> <user> [ssh-link]
#   desktop: cleanconfig | hyprland | gnome | xfce | niri | i3 | cosmic | headless
#   ssh-link: headless only — user@host[:port] the machine links to (the
#             installer page's "Link this machine to a computer over SSH")
#
# Also the way to change your mind later: `sudo calamares-desktop.sh gnome you`
# adds a desktop to a headless install (and makes it boot graphically again).
#
# Never fails the installation: the disc's own desktop (VeloGuard Hyprland;
# GNOME on the VM disc — /usr/share/veloguard/flavour.conf) is already
# installed, so if a download fails (offline) the user gets that, and the
# choice is kept in /var/lib/veloguard/desktop-pending for the first online boot
# to finish (veloguard-hardware.service picks it up). A desktop that's already
# on the disc needs no download at all. All packages: official Arch repos.
set -uo pipefail
FLAVOUR_CONF=/usr/share/veloguard/flavour.conf
fconf() {   # fconf KEY DEFAULT — KEY=value lines, read, never sourced
  local v=""
  [ -r "$FLAVOUR_CONF" ] && v="$(sed -n "s/^$1=\"\{0,1\}\([^\"]*\)\"\{0,1\}[[:space:]]*\$/\1/p" "$FLAVOUR_CONF" | head -n1)"
  printf '%s' "${v:-$2}"
}
DISC_DE="$(fconf DESKTOP hyprland)"; DISC_LIST="$(fconf DESKTOP_LIST packages.desktop)"
DISC_NAME="$(fconf DESKTOP_NAME "VeloGuard Hyprland")"
case "$DISC_DE" in
  gnome) DISC_SESSION=/usr/share/wayland-sessions/gnome.desktop ;;
  *)     DISC_SESSION=/usr/share/wayland-sessions/hyprland.desktop ;;
esac
DE="${1:-$DISC_DE}"; U="${2:-}"; SSH_LINK="${3:-}"
LOG=/var/log/veloguard-install-desktop.log
PENDING=/var/lib/veloguard/desktop-pending
HERE="$(dirname "$(readlink -f "$0")")"
mkdir -p /var/lib/veloguard "$(dirname "$LOG")"
exec > >(tee -a "$LOG") 2>&1
echo "=== desktop '$DE' for user '${U:-?}' — $(date -u)"

# No desktop at all: boot to a text login. multi-user.target never pulls in
# graphical.target, so the display manager can't start even if something
# re-enables it (services-systemd runs after this step and enables sddm —
# harmless now). Then drop the disc's desktop stack: `pacman -Rsnu` removes
# only what nothing else still needs, so it can never break a dependency.
# Kept: the editor, the keyring the VPN apps sign in with, hardware tools and
# the local AI brain; the guard, VPN, firmware and drivers aren't desktop.
headless() {
  local keep='vim|gnome-keyring|xdg-user-dirs|pciutils|usbutils|ollama' list p
  local gui=(zenity proton-vpn-gtk-app) installed=()
  systemctl set-default multi-user.target
  list=/usr/share/veloguard/$DISC_LIST       # the disc's desktop stack
  [ -r "$list" ] && mapfile -t -O "${#gui[@]}" gui < <(grep -vE '^\s*(#|$)' "$list" | grep -vxE "$keep")
  for p in "${gui[@]}"; do pacman -Q "$p" >/dev/null 2>&1 && installed+=("$p"); done
  if [ ${#installed[@]} -gt 0 ]; then
    pacman -Rsnu --noconfirm "${installed[@]}" \
      || echo "some desktop packages stay installed (still needed by others) — headless anyway"
  fi
  rm -f "$PENDING" /var/lib/sddm/state.conf
  [ -n "$SSH_LINK" ] && ssh_link_setup "$SSH_LINK" "$U"
  echo "desktop step done: headless (boots to multi-user.target, text login)"
  exit 0
}

# The headless SSH link (veloguard-ssh-link): this machine's own key, the
# link config, sshd reachable through the link only, and the service that
# keeps searching for the computer until it answers.
ssh_link_setup() {
  local link="$1" u="$2" target port tport state=/var/lib/private/veloguard-ssh-link home
  # Same rule as the installer page — it also keeps the value shell-safe.
  if [[ ! $link =~ ^[A-Za-z0-9_][A-Za-z0-9._-]{0,63}@[A-Za-z0-9]([A-Za-z0-9.-]{0,252}[A-Za-z0-9])?(:([0-9]{1,5}))?$ ]]; then
    echo "SSH link: '$link' is not user@host[:port] — skipped"; return 0
  fi
  port="${BASH_REMATCH[3]:-22}"; target="${link%:*}"
  [ "$port" -ge 1 ] && [ "$port" -le 65535 ] || { echo "SSH link: bad port $port — skipped"; return 0; }
  # A tunnel port per machine (derived from its machine-id), so several
  # headless boxes can link to the same computer without colliding.
  tport=$(( 22000 + 0x$(head -c 4 /etc/machine-id) % 1000 ))

  install -d -m 0700 /var/lib/private "$state"
  [ -f "$state/id_ed25519" ] || ssh-keygen -q -t ed25519 -N "" \
      -C "veloguard-link@$(cat /etc/hostname 2>/dev/null || echo headless)" -f "$state/id_ed25519"
  install -d -m 0755 /etc/veloguard
  printf '# Written by the installer (headless SSH link). See: veloguard-ssh-link status\nTARGET=%s\nSSH_PORT=%s\nTUNNEL_PORT=%s\nBOX_USER=%s\n' \
    "$target" "$port" "$tport" "$u" > /etc/veloguard/ssh-link.conf

  # sshd answers only through the link's tunnel, never on the network.
  install -d /etc/ssh/sshd_config.d
  cat > /etc/ssh/sshd_config.d/20-veloguard-link.conf <<'SSHD'
# VeloGuardOS headless SSH link: sshd listens on localhost only — the linked
# computer reaches it through the link's reverse tunnel — and takes keys only
# (`sudo veloguard-ssh-link authorize` brings that computer's public keys
# here). Every tunnel connection arrives from 127.0.0.1, so passwords would be
# exposed to anyone who can reach the tunnel's far end. Delete this file to
# also allow SSH from the local network.
ListenAddress 127.0.0.1
ListenAddress ::1
PermitRootLogin no
PasswordAuthentication no
KbdInteractiveAuthentication no
SSHD
  systemctl enable sshd.service veloguard-ssh-link.service veloguard-ssh-link-issue.path

  # The how-to, where the user will look first.
  home="$(getent passwd "$u" | cut -d: -f6)"
  if [ -n "$home" ] && [ -d "$home" ]; then
    printf 'This machine links itself to %s over SSH (veloguard-ssh-link.service).\n\n1. Once, here:   sudo veloguard-ssh-link authorize\n   (check %s'"'"'s fingerprint, type its password once; its public keys are\n   copied here, since this machine'"'"'s sshd takes keys only)\n2. Then, ON %s:   ssh -p %s %s@localhost   (or port %s after an unclean drop)\n\nStatus any time: veloguard-ssh-link status\n' \
      "$target" "${target#*@}" "$target" "$tport" "$u" "$((tport + 1000))" > "$home/veloguard-ssh-link.txt"
    chown "$u:$(id -gn "$u")" "$home/veloguard-ssh-link.txt"
  fi
  echo "SSH link → $target (port $port); reverse tunnel on its localhost:$tport"
}

case "$DE" in
  hyprland|cleanconfig)
    PKGS=(); SESSION=/usr/share/wayland-sessions/hyprland.desktop ;;
  # Every desktop gets VeloGuard's buttons (veloguard-desktop-setup below):
  # the packages after the desktop's own are what its VeloGuard rice uses.
  gnome)
    # desktop/packages.gnome — the same list the VM disc is built with
    if [ -r /usr/share/veloguard/packages.gnome ]; then
      mapfile -t PKGS < <(sed 's/#.*//; s/[[:space:]]//g; /^$/d' /usr/share/veloguard/packages.gnome)
    else
      PKGS=(gnome-shell gnome-session gnome-settings-daemon gnome-control-center gnome-keyring
            nautilus gnome-console gnome-text-editor gnome-system-monitor gnome-calculator
            gnome-disk-utility gnome-tweaks loupe papers gvfs xdg-desktop-portal-gnome
            gnome-backgrounds
            gnome-shell-extension-appindicator)
    fi
    SESSION=/usr/share/wayland-sessions/gnome.desktop ;;
  xfce)
    PKGS=(xfce4 xfce4-whiskermenu-plugin xfce4-pulseaudio-plugin xfce4-screenshooter
          xfce4-notifyd xfce4-power-manager mousepad ristretto network-manager-applet
          pavucontrol xorg-server
          xfce4-genmon-plugin xfce4-xkb-plugin xfce4-screensaver xfce4-clipman-plugin
          rofi xdotool xorg-xset xorg-xrandr gammastep)
    SESSION=/usr/share/xsessions/xfce.desktop ;;
  niri)
    PKGS=(niri xwayland-satellite alacritty xdg-desktop-portal-gnome xdg-desktop-portal-gtk
          wlsunset)
    SESSION=/usr/share/wayland-sessions/niri.desktop ;;
  i3)
    PKGS=(i3-wm i3lock rofi picom xss-lock dex feh alacritty network-manager-applet
          xorg-server xorg-xinit
          polybar dunst maim xclip xdotool xorg-xset gammastep
          mesa-utils)      # glxinfo: picom's backend for this GPU
    SESSION=/usr/share/xsessions/i3.desktop ;;
  cosmic)
    PKGS=(cosmic-session cosmic-comp cosmic-panel cosmic-launcher cosmic-files
          cosmic-terminal cosmic-settings cosmic-store xdg-desktop-portal-cosmic
          cosmic-wallpapers
          wlsunset)
    # cosmic-session needs a Vulkan driver. The hardware step installed the
    # GPU's own (Intel, AMD, Apple; NVIDIA's comes with its driver); with none
    # (a VM, any other GPU) pacman would take its first provider, nvidia-utils
    # — the NVIDIA driver on a machine without one. Mesa's software Vulkan.
    pacman -T vulkan-driver >/dev/null 2>&1 || PKGS+=(vulkan-swrast)
    SESSION=/usr/share/wayland-sessions/cosmic.desktop ;;
  headless)
    headless ;;
  *)
    echo "unknown desktop '$DE' — keeping the disc's, $DISC_NAME"
    DE="$DISC_DE"; PKGS=(); SESSION="$DISC_SESSION" ;;
esac

# The display manager. SDDM launches every session here, Wayland and X11 —
# except GNOME's needs: GNOME Shell builds its lock screen only when GDM
# answers on the system bus (LoginManager.canLock()), so under SDDM a GNOME
# session cannot lock at all — not on Super+L, not on suspend ("Screen Lock
# disabled: Screen Locking requires the GNOME display manager"). GNOME gets
# GDM; a machine already on GDM keeps it (GDM launches the other sessions too,
# and going back to SDDM would take GNOME's lock away again).
DM=sddm
if [ "$DE" = gnome ] || [ "$(readlink -f /etc/systemd/system/display-manager.service 2>/dev/null)" = /usr/lib/systemd/system/gdm.service ]; then
  DM=gdm
fi
# On a machine installed headless the display manager — and, for Hyprland,
# the whole desktop stack — was removed: bring back what this desktop needs to
# start graphically. (A no-op on a normal install: all of it is on the disc.)
pacman -Q "$DM" >/dev/null 2>&1 || PKGS+=("$DM")
# Hyprland (and Clean Config, built on it) where the disc didn't bring it: a
# headless install, or the VM disc
if { [ "$DE" = hyprland ] || [ "$DE" = cleanconfig ]; } && ! pacman -T hyprland >/dev/null 2>&1 \
   && [ -r /usr/share/veloguard/packages.desktop ]; then
  mapfile -t -O "${#PKGS[@]}" PKGS < <(grep -vE '^\s*(#|$)' /usr/share/veloguard/packages.desktop)
fi
# Only what isn't installed yet: a desktop that's on the disc (GNOME on the VM
# disc) installs with no download — offline too.
if [ ${#PKGS[@]} -gt 0 ]; then
  mapfile -t PKGS < <(pacman -T "${PKGS[@]}")
  [ ${#PKGS[@]} -gt 0 ] && echo "to install: ${PKGS[*]}" || echo "all of $DE is on the disc already"
fi

# Our own packages (the hyprland-multicursor compositor) are not in Arch's
# repos: they install from the copies kept in /usr/share/veloguard/repo, and
# BEFORE the rest — xdg-desktop-portal-hyprland depends on `hyprland`, and
# pacman would pull the stock compositor in to satisfy it.
LOCAL=(); REST=()
for p in "${PKGS[@]}"; do
  f="$(ls /usr/share/veloguard/repo/"$p"-[0-9]*.pkg.tar.zst 2>/dev/null | tail -n1)"
  if [ -n "$f" ]; then LOCAL+=("$f"); else REST+=("$p"); fi
done
PKGS=("${REST[@]}")

ok=1
# The fast installer runs offline (VELOGUARD_INSTALL_OFFLINE=1): a desktop that
# needs anything not on the disc is finished by the first online boot (the
# pending file below); the disc's own desktop needs nothing and is set up now.
if [ "${VELOGUARD_INSTALL_OFFLINE:-0}" = 1 ] && { [ ${#LOCAL[@]} -gt 0 ] || [ ${#PKGS[@]} -gt 0 ] || [ "$DE" = cleanconfig ]; }; then
  echo "offline install: $DE needs downloads — the first online boot installs it"
  ok=0; LOCAL=(); PKGS=()
fi
if [ ${#LOCAL[@]} -gt 0 ]; then
  if ! { timeout -s INT -k 120 5000 pacman -Syu --noconfirm \
         && pacman -U --noconfirm --needed "${LOCAL[@]}"; }; then
    ok=0; echo "local package install failed (offline?) — $DISC_NAME stays the session for now"
  fi
fi
if [ "$ok" = 1 ] && [ ${#PKGS[@]} -gt 0 ]; then
  # Full -Syu, never -Sy: the disc's package DB is from ISO build day, and a
  # bare -Sy + -S is a partial upgrade (new packages against old libraries).
  # Inside Calamares' 5400 s deadline, stopped cleanly (see calamares-hardware.sh).
  if ! timeout -s INT -k 120 5000 pacman -Syu --noconfirm --needed "${PKGS[@]}"; then
    ok=0; echo "package install failed (offline?) — $DISC_NAME stays the session for now"
  fi
fi
if [ "$ok" = 1 ] && [ "$DE" = cleanconfig ] && [ -n "$U" ]; then
  timeout -s INT -k 120 5000 "$HERE/install-clean-config.sh" "$U" \
    || { ok=0; echo "Clean Config build failed — $DISC_NAME stays until it succeeds"; }
fi

# Done only when the desktop can actually start.
[ -f "$SESSION" ] && pacman -Q "$DM" >/dev/null 2>&1 || ok=0

# VeloGuard's rice for it: the same buttons as VeloGuard Hyprland (the bar,
# the guard, AI usage, the quick panel, notifications, the menus, the keys).
if [ "$ok" = 1 ]; then
  if [ "$DE" = gnome ]; then
    # System-wide: VeloGuard's Shell extension (on the disc) + the tray
    # extension, dark style, wallpaper and VeloGuard's keys as defaults.
    install -d /etc/dconf/db/local.d /etc/dconf/profile
    install -m644 /usr/share/veloguard/desktop/gnome/dconf/00-veloguard /etc/dconf/db/local.d/00-veloguard
    if [ ! -e /etc/dconf/profile/user ]; then
      printf 'user-db:user\nsystem-db:local\n' > /etc/dconf/profile/user
    elif ! grep -qx 'system-db:local' /etc/dconf/profile/user; then
      echo 'system-db:local' >> /etc/dconf/profile/user
    fi
    dconf update || echo "dconf update failed — GNOME starts with its own defaults"
    install -Dm644 /usr/share/veloguard/desktop/gnome/99_veloguard.gschema.override /usr/share/glib-2.0/schemas/99_veloguard.gschema.override
    glib-compile-schemas /usr/share/glib-2.0/schemas 2>/dev/null || echo "schemas not compiled — GNOME's login screen keeps Arch's logo"
  fi
  if [ -n "$U" ]; then
    /usr/local/bin/veloguard-desktop-setup "$DE" "$U" || echo "VeloGuard's $DE settings: see above"
  fi
fi

if [ "$ok" = 1 ]; then
  rm -f "$PENDING"
  # --force re-points the display-manager.service alias (SDDM -> GDM for
  # GNOME). Calamares' services-systemd then fails to enable sddm over GDM's
  # alias — logged, not fatal (not mandatory) — and GDM stays.
  systemctl enable --force "$DM.service"
else
  # Offline: the disc's own session, under the display manager the disc has.
  DM="unchanged"
  printf '%s %s\n' "$DE" "$U" > "$PENDING"; SESSION="$DISC_SESSION"
fi

# A desktop means a graphical boot — also after `headless` was picked before.
[ -f "$SESSION" ] && systemctl set-default graphical.target

# Default session for this user, for whichever display manager runs: SDDM
# remembers the last session; GDM reads the user's AccountsService record
# (keys updated in place — GNOME keeps the user's language and icon there).
if [ -n "$U" ] && [ -f "$SESSION" ]; then
  install -d /var/lib/sddm
  printf '[Last]\nSession=%s\nUser=%s\n' "$SESSION" "$U" > /var/lib/sddm/state.conf
  chown -R sddm:sddm /var/lib/sddm 2>/dev/null || true
  if pacman -Q gdm >/dev/null 2>&1; then
    as=/var/lib/AccountsService/users/$U; stype=wayland
    case "$SESSION" in */xsessions/*) stype=x11 ;; esac
    install -d -m 0700 /var/lib/AccountsService/users
    [ -f "$as" ] || printf '[User]\nSystemAccount=false\n' > "$as"
    for kv in "Session=$(basename "$SESSION" .desktop)" "SessionType=$stype"; do
      if grep -q "^${kv%%=*}=" "$as"; then sed -i "s|^${kv%%=*}=.*|$kv|" "$as"
      else sed -i "/^\[User\]/a $kv" "$as"; fi
    done
    chmod 0600 "$as"
  fi
fi
echo "desktop step done: $DE (session $(basename "$SESSION"), display manager $DM, complete=$ok)"
exit 0
