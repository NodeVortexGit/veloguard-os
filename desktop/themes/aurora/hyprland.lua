-- Aurora theme — Hyprland: the active window's edge in the shield's three
-- colours (electric blue → cyan → orange); everything else
-- stays out of the way. No gaps (the person's call), so no rounding either.
local active = { colors = { "rgba(4f7cffff)", "rgba(3ad7ffff)", "rgba(ff8a3dff)" }, angle = 45 }
local inactive = "rgba(1a2240cc)"
hl.config({
  general = { border_size = 2, col = { active_border = active, inactive_border = inactive } },
  decoration = {
    rounding = 0,
    active_opacity = 0.94,
    inactive_opacity = 0.86,
    fullscreen_opacity = 1.0,
    -- floating windows and pop-ups lift off the desk; tiled ones touch, so
    -- their shadows are hidden by their neighbours anyway
    shadow = { enabled = true, range = 22, render_power = 3, color = "rgba(02040acc)", offset = { 0, 6 } },
    blur = {
      enabled = true, size = 7, passes = 3, vibrancy = 0.24, vibrancy_darkness = 0.35,
      noise = 0.014, contrast = 1.02, brightness = 0.82, new_optimizations = true,
      ignore_opacity = true, xray = false, popups = true, special = true,
    },
  },
  group = { col = { border_active = active, border_inactive = inactive,
                    border_locked_active = active, border_locked_inactive = inactive } },
})
-- the edge's colours sweep around a window once, as it opens (style "loop"
-- would keep them turning: a new picture every frame for as long as the
-- desktop runs, and a laptop pays for that in battery)
hl.animation({ leaf = "borderangle", enabled = true, speed = 24, bezier = "easeOutQuint", style = "once" })
-- until the wallpaper is there: the theme's own dark, not a bare grey
hl.config({ misc = { background_color = "rgba(070a16ff)" } })
