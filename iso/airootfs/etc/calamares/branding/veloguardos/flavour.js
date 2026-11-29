// Which disc the installer runs from: iso/install-tree.sh writes this from the
// flavour's flavour.conf (iso/flavours/<name>/). The disc's desktop is
// preselected on the Desktop page and is what an offline install gets.
// (This copy, the regular disc's, only keeps the page loadable without it.)
.pragma library
var flavour = "regular";
var desktop = "hyprland";
var desktopName = "VeloGuard Hyprland";
