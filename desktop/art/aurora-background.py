#!/usr/bin/env python3
"""aurora-background.py [OUT] [WIDTH HEIGHT] — the Aurora theme's wallpaper.

Drawn, not downloaded: VeloGuard's colours as light over a deep navy night —
two wide ribbons in the shield's electric blue and cyan, one thin ribbon in
its orange edge, a faint hexagon lattice (the logo's AI hexagon) that fades
toward the corners, a few stars, and a whisper of grain so 10-bit gradients
don't band on an 8-bit panel. No text, no logo: a desk, not a poster.

Deterministic (fixed seed): the same file every time.
  python3 aurora-background.py background.jpg 3840 2160
(c) VeloGuardOS — IVELINYTBG1
"""
import sys

import numpy as np
from PIL import Image

OUT = sys.argv[1] if len(sys.argv) > 1 else "background.jpg"
W = int(sys.argv[2]) if len(sys.argv) > 2 else 3840
H = int(sys.argv[3]) if len(sys.argv) > 3 else 2160
rng = np.random.default_rng(20261230)

y, x = np.mgrid[0:H, 0:W].astype(np.float32)
u, v = x / W, y / H                      # 0..1 across, 0..1 down
aspect = W / H


def rgb(h):
    h = h.lstrip("#")
    return np.array([int(h[i:i + 2], 16) for i in (0, 2, 4)], np.float32) / 255.0


# the night: deep navy, a little lighter toward the lower right
base_top, base_bottom = rgb("#04060f"), rgb("#0a1230")
t = np.clip(0.65 * v + 0.35 * u, 0, 1)[..., None]
img = base_top * (1 - t) + base_bottom * t

# a soft vignette pulls the eye to the middle
cx, cy = u - 0.5, (v - 0.5) / aspect * 1.6
vign = np.clip(1.0 - (cx * cx + cy * cy) * 1.25, 0.0, 1.0)[..., None]
img *= 0.55 + 0.45 * vign


def smooth_noise(n_cycles, seed, octaves=4):
    """1-D value noise along the width: soft, irregular, 0..1."""
    r = np.random.default_rng(seed)
    acc = np.zeros(W, np.float32)
    amp, total = 1.0, 0.0
    for o in range(octaves):
        k = n_cycles * (2 ** o)
        pts = r.random(k + 3).astype(np.float32)
        xs = np.linspace(0, k, W, dtype=np.float32)
        i = np.floor(xs).astype(int)
        f = xs - i
        f = f * f * (3 - 2 * f)                       # smoothstep
        acc += amp * (pts[i] * (1 - f) + pts[i + 1] * f)
        total += amp
        amp *= 0.5
    return acc / total


def ribbon(color, centre, slope, amp, freq, phase, width, strength, seed):
    """A curtain of light: a wavy path rising to the right, a bright core, a
    long soft glow above it (aurora light rises), soft striations along it."""
    path = centre + slope * (u - 0.5) + amp * np.sin(2 * np.pi * (freq * u + phase))
    d = v - path                                  # >0 below the path, <0 above
    core = np.exp(-(d / width) ** 2)
    above = np.exp(np.minimum(d, 0.0) / (width * 6.0))
    below = np.exp(-(np.maximum(d, 0.0) / (width * 0.9)) ** 2)
    glow = np.where(d < 0, above, below)           # continuous at the path
    rays = 0.72 + 0.28 * smooth_noise(70, seed)[None, :]       # fine, irregular
    breath = 0.55 + 0.45 * smooth_noise(4, seed + 1)[None, :]  # brighter stretches
    a = (0.75 * core + 0.40 * glow) * rays * breath * strength
    return a[..., None] * color


light = np.zeros_like(img)
light += ribbon(rgb("#4f7cff"), 0.60, -0.22, 0.045, 0.85, 0.10, 0.045, 0.95, 11)
light += ribbon(rgb("#3ad7ff"), 0.50, -0.26, 0.035, 1.10, 0.55, 0.030, 0.75, 23)
light += ribbon(rgb("#ff8a3d"), 0.70, -0.20, 0.030, 0.95, 0.30, 0.010, 0.70, 37)
# screen blend: light adds without clipping into flat white
img = 1.0 - (1.0 - img) * (1.0 - np.clip(light, 0, 1))

# the hexagon lattice (flat-topped), strongest in the middle, gone at the edges
s = H / 18.0                                   # hexagon size in pixels
qx = x / (1.5 * s)
col = np.floor(qx)
yy = y / (np.sqrt(3) * s) - 0.5 * (col % 2)
fx, fy = qx - col, yy - np.floor(yy)
# distance to the nearest cell edge, approximated by the hexagonal norm
px, py = (fx - 0.5) * 1.5, (fy - 0.5) * np.sqrt(3)
hexd = np.maximum(np.abs(px) * 0.866 + np.abs(py) * 0.5, np.abs(py))
edge = np.exp(-((hexd - 0.80) / 0.018) ** 2)
fade = np.clip(1.0 - (cx * cx * 2.2 + cy * cy * 2.6), 0, 1) ** 2
img += (edge * fade * 0.045)[..., None] * rgb("#7aa0ff")

# stars: sparse, small, mostly in the darker upper sky
n = int(W * H / 9000)
sx = rng.integers(0, W, n)
sy = (rng.random(n) ** 1.8 * H * 0.75).astype(int)
sb = rng.random(n) ** 3 * 0.55 + 0.08
for dx, dy, f in ((0, 0, 1.0), (1, 0, 0.35), (-1, 0, 0.35), (0, 1, 0.35), (0, -1, 0.35)):
    xs, ys = np.clip(sx + dx, 0, W - 1), np.clip(sy + dy, 0, H - 1)
    img[ys, xs] += (sb * f)[:, None] * rgb("#cfe0ff")

# grain against banding
img += rng.normal(0.0, 0.006, img.shape).astype(np.float32)

out = (np.clip(img, 0, 1) ** (1 / 1.05) * 255 + 0.5).astype(np.uint8)
Image.fromarray(out, "RGB").save(OUT, quality=92, optimize=True, progressive=True, subsampling=0)
print(f"{OUT}: {W}x{H}")
