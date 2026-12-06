#!/usr/bin/env python3
"""Point and click in the VM through the usb-tablet (absolute coordinates).

  click.py X Y [left|right|middle]   move to X,Y (pixels of the 1280x800
                                     screen boot.sh sets) and click
  click.py move X Y                  only move the pointer
(c) VeloGuardOS — IVELINYTBG1
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from vmio import qmp

W, H = 1280, 800            # boot.sh: -device virtio-vga,xres=1280,yres=800


def main(argv) -> int:
    move = bool(argv) and argv[0] == "move"
    if move:
        argv = argv[1:]
    if len(argv) not in (2, 3):
        print(__doc__, file=sys.stderr)
        return 2
    x, y = int(argv[0]), int(argv[1])
    button = argv[2] if len(argv) == 3 else "left"
    c = qmp()

    def events(ev):
        c.send("input-send-event", {"events": ev})
        c.reply()

    events([{"type": "abs", "data": {"axis": "x", "value": x * 32767 // W}},
            {"type": "abs", "data": {"axis": "y", "value": y * 32767 // H}}])
    time.sleep(0.15)
    if not move:
        events([{"type": "btn", "data": {"down": True, "button": button}}])
        time.sleep(0.12)
        events([{"type": "btn", "data": {"down": False, "button": button}}])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
