#!/usr/bin/env python3
"""Screenshot the VM (QMP screendump) to a PNG.

  shot.py NAME|PATH.png    a bare NAME goes to $VM_DIR/NAME.png; prints the path

QEMU >= 7.1 writes PNG itself; older ones write PPM, converted with
ImageMagick (`magick` or `convert`).
(c) VeloGuardOS — IVELINYTBG1
"""
import os
import shutil
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from vmio import qmp, vm_dir


def main(argv) -> int:
    if len(argv) != 1:
        print(__doc__, file=sys.stderr)
        return 2
    out = argv[0]
    if "/" not in out:
        out = os.path.join(vm_dir(), out if out.endswith(".png") else out + ".png")
    out = os.path.abspath(out)
    c = qmp()
    c.send("screendump", {"filename": out, "format": "png"})
    if "error" in c.reply():                 # QEMU < 7.1: no "format"
        ppm = out[:-4] + ".ppm"
        c.send("screendump", {"filename": ppm})
        r = c.reply()
        if "error" in r:
            print(f"shot.py: {r['error'].get('desc')}", file=sys.stderr)
            return 1
        tool = shutil.which("magick") or shutil.which("convert")
        if not tool:
            print(f"shot.py: left {ppm} (no ImageMagick to make a PNG)", file=sys.stderr)
            return 1
        subprocess.run([tool, ppm, out], check=True)
        os.remove(ppm)
    for _ in range(50):                      # QEMU writes the file after it answers
        if os.path.exists(out) and os.path.getsize(out) > 0:
            break
        time.sleep(0.1)
    print(out)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
