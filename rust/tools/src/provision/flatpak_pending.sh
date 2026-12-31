#!/bin/sh
# Install the default apps the installer could not (see install-default-apps.sh).
list=/var/lib/veloguard/flatpak-pending
[ -s "$list" ] || { rm -f "$list"; exit 0; }
left=
while read -r app; do
  [ -n "$app" ] || continue
  flatpak info --system "$app" >/dev/null 2>&1 && continue
  flatpak install -y --noninteractive --system flathub "$app" || left="$left$app
"
done < "$list"
if [ -n "$left" ]; then printf '%s' "$left" > "$list"; exit 1; fi
rm -f "$list"
# the defaults the installer couldn't set before the apps existed
u="$(getent passwd | awk -F: '$3 >= 1000 && $3 < 60000 {print $1; exit}')"
if [ -n "$u" ] && [ -f /var/lib/veloguard/flatpak-defaults ]; then
  uid="$(id -u "$u")"
  sudo -u "$u" env XDG_RUNTIME_DIR="/run/user/$uid" xdg-mime default com.brave.Browser.desktop \
    x-scheme-handler/https x-scheme-handler/http text/html 2>/dev/null || true
  sudo -u "$u" env XDG_RUNTIME_DIR="/run/user/$uid" xdg-mime default org.kde.dolphin.desktop inode/directory 2>/dev/null || true
  rm -f /var/lib/veloguard/flatpak-defaults
fi
