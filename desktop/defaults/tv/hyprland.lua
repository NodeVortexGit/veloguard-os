-- VeloGuard TV — the home-theater session (veloguard-tv-session runs
-- Hyprland with this file alone): no bar, no gaps, every window full screen,
-- the cursor out of sight, the VeloGuard TV launcher underneath everything.
-- A remote's arrows, OK and Back reach the focused app as keys; Home (or
-- Super) closes the app and shows the launcher again.
-- (c) VeloGuardOS — IVELINYTBG1
hl.env("XCURSOR_SIZE", "24")
hl.env("XDG_CURRENT_DESKTOP", "Hyprland")
hl.env("XDG_SESSION_TYPE", "wayland")
hl.env("QT_QPA_PLATFORM", "wayland;xcb")
hl.env("GDK_BACKEND", "wayland,x11,*")
hl.env("ELECTRON_OZONE_PLATFORM_HINT", "wayland")

hl.config({
  general = { gaps_in = 0, gaps_out = 0, border_size = 0 },
  decoration = { rounding = 0, shadow = { enabled = false }, blur = { enabled = false } },
  animations = { enabled = true },
  misc = { disable_hyprland_logo = true, disable_splash_rendering = true, focus_on_activate = true,
           background_color = "rgba(070a16ff)" },
  cursor = { inactive_timeout = 2, hide_on_key_press = true },
})

hl.window_rule({ name = "tv-everything-fullscreen", match = { class = ".*" }, fullscreen = true })

hl.on("hyprland.start", function()
  hl.exec_cmd("qs -c veloguard-tv")
  -- the sound server from the start (no bar here that wakes it): headphones
  -- connected before the first film are noticed too (veloguard-sound.service)
  hl.exec_cmd("systemctl --user start pipewire-pulse.service")
  hl.exec_cmd("veloguard-cec-keys")
  hl.exec_cmd("/usr/lib/polkit-gnome/polkit-gnome-authentication-agent-1")
  hl.exec_cmd("systemctl --user import-environment $(env | cut -d'=' -f 1)")
  hl.exec_cmd("dbus-update-activation-environment --systemd --all")
end)

-- Home: close the app on screen (never the launcher itself) — the launcher shows again
local home = hl.dsp.exec_cmd("veloguard-tv-home")
for _, k in ipairs({ "XF86HomePage", "SUPER + H", "SUPER + Escape" }) do hl.bind(k, home) end
hl.bind("SUPER + Super_L", home, { release = true })
-- the volume, shown over whatever is playing
hl.bind("XF86AudioRaiseVolume", hl.dsp.exec_cmd("veloguard-tv-volume up"), { locked = true, repeating = true })
hl.bind("XF86AudioLowerVolume", hl.dsp.exec_cmd("veloguard-tv-volume down"), { locked = true, repeating = true })
hl.bind("XF86AudioMute", hl.dsp.exec_cmd("veloguard-tv-volume mute"), { locked = true })
hl.bind("XF86PowerOff", hl.dsp.exec_cmd("qs -c veloguard-tv ipc call tv power"), { locked = true })
