#!/bin/sh
# veloguard-albert-shim — stands in for Albert while it can't be built, so the
# Clean Config keybinds stay exactly as written: `albert toggle` opens fuzzel
# (a second press closes it); a bare `albert` — the config's exec-once daemon
# start — does nothing. A successful Albert build replaces this file.
case "${1:-}" in
  toggle|show) pkill -x fuzzel 2>/dev/null || exec fuzzel ;;
  hide)        pkill -x fuzzel 2>/dev/null ;;
esac
exit 0
