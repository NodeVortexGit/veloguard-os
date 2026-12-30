#!/usr/bin/env bash
#
# flavour-session.sh USER — a disc whose flavour starts in a session of its
# own (the gaming disc: Steam; the TV disc: VeloGuard TV) logs the installed
# system straight into it, like a console: flavour.conf's AUTOLOGIN_SESSION,
# for the account the installer just made. Nothing for the other discs.
# Run in the target by both installers.
# (c) VeloGuardOS — IVELINYTBG1
set -u
U="${1:-}"
CONF=/usr/share/veloguard/flavour.conf
s="$(sed -n 's/^AUTOLOGIN_SESSION=\"\{0,1\}\([a-z0-9-]*\)\"\{0,1\}$/\1/p' "$CONF" 2>/dev/null | head -1)"
[ -n "$s" ] || exit 0
getent passwd "$U" >/dev/null 2>&1 && [ "$U" != root ] || { echo "flavour-session: no user '$U'"; exit 0; }
[ -f "/usr/share/wayland-sessions/$s.desktop" ] || { echo "flavour-session: no session $s"; exit 0; }
install -d /etc/sddm.conf.d
printf '# VeloGuardOS (%s disc): straight into its session, like a console.\n# Steam'"'"'s "Switch to Desktop" / "Return to Gaming Mode" change Session=.\n[Autologin]\nUser=%s\nSession=%s.desktop\nRelogin=true\n' \
  "$(sed -n 's/^FLAVOUR=//p' "$CONF")" "$U" "$s" > /etc/sddm.conf.d/20-veloguard-session.conf
echo "automatic login: $U into $s"
