#!/usr/bin/env python3
"""Type key combos into the VM (HMP `sendkey`), 0.3 s apart.

  key.py ret                 Enter (e.g. the boot menu's first entry)
  key.py meta_l-ret alt-n    QEMU key names joined with '-' for chords
(c) VeloGuardOS — IVELINYTBG1
"""
import os
import socket
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from vmio import vm_dir


def main(argv) -> int:
    if not argv:
        print(__doc__, file=sys.stderr)
        return 2
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(10)
    s.connect(os.path.join(vm_dir(), "mon.sock"))
    time.sleep(0.3)
    s.recv(65536)                            # the monitor's banner
    for k in argv:
        s.sendall(f"sendkey {k}\n".encode())
        time.sleep(0.3)
    time.sleep(0.2)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
