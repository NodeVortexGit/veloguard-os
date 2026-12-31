// VeloGuardOS quick panel (Quickshell, `qs -c veloguard`) — the top bar's
// quick settings, separate from notifications (those stay in swaync):
// Wi-Fi, Bluetooth, VPN, airplane mode, night light, do-not-disturb, Hey
// Guard, Voice ID and the microphone, volume and brightness, what's playing,
// every AI subscription's plan usage, and screenshot / lock / agent / power.
// Frosted glass (Hyprland layer rule "veloguard-quickpanel"), Frost colours.
// The same shell draws the "Hey Guard" voice pop-up (VoicePopup.qml) and the
// sound pop-up (SoundPopup.qml).
//
// The same panel on every desktop that can host it: a layer over the screen
// on Hyprland, niri and COSMIC, an X11 panel window on i3 and Xfce (GNOME
// puts the same toggles in its own quick settings — the VeloGuard GNOME Shell
// extension). What differs per desktop (night light, do not disturb,
// screenshots, lock) goes through veloguard-session.
//
//   qs -c veloguard ipc call panel toggle     # Super alone, Super+U, the bar's 󰒓
//   qs -c veloguard ipc call panel usage      # the bar's AI-usage button
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Services.Mpris

ShellRoot {
    id: root
    // No "Config reloaded" toast after an update changes these files: it's a
    // developer's note, and on X11 it's a panel that takes its height from the
    // bar's side while it's up — the Hey Guard card measured the bar then and
    // hung 72 px too low. (A reload that fails still says so.)
    Connections {
        target: Quickshell
        function onReloadCompleted() { Quickshell.inhibitReloadPopup() }
    }
    property bool open: false
    property bool usageOnly: false
    // Hyprland closes the panel on a click elsewhere (focus grab); elsewhere
    // it closes when it loses the keyboard after having had it.
    readonly property bool hypr: !!Quickshell.env("HYPRLAND_INSTANCE_SIGNATURE")
    readonly property bool onI3: !!Quickshell.env("I3SOCK")
    readonly property bool wayland: !!Quickshell.env("WAYLAND_DISPLAY")
    property bool hadFocus: false
    onOpenChanged: hadFocus = false

    // Frost palette
    readonly property color glass: Qt.rgba(10 / 255, 10 / 255, 18 / 255, 0.64)
    readonly property color tile: Qt.rgba(18 / 255, 18 / 255, 28 / 255, 0.78)
    readonly property color edge: Qt.rgba(59 / 255, 91 / 255, 217 / 255, 0.55)
    readonly property color accent: "#3b5bd9"
    readonly property color accent2: "#6b9bff"
    readonly property color fg: "#d8dcea"
    readonly property color muted: "#6a7290"
    // the icons' own widths: the plain variant draws them off centre
    readonly property string iconFont: "JetBrainsMono Nerd Font Propo"

    // live state, refreshed while the panel is open
    property bool wifiThere: true
    property bool wifiOn: false
    property string network: ""
    property bool btThere: true
    property bool btOn: false
    property bool vpnOn: false
    property bool airplane: false
    property bool night: false
    property bool dnd: false
    property real volume: 0
    property bool sinkMuted: false
    property real brightness: -1
    property bool micMuted: false
    property var plans: []

    // "Hey Guard": the voice pop-up, hanging from the bar (VoicePopup.qml)
    VoicePopup { id: voice; shell: root }
    // volume, microphone, brightness, and where the sound goes (SoundPopup.qml)
    SoundPopup { id: sound; shell: root }

    IpcHandler {
        target: "panel"
        function toggle(): void { root.usageOnly = false; root.open = !root.open; if (root.open) root.refresh() }
        function usage(): void { root.usageOnly = true; root.open = true; root.refresh() }
        function close(): void { root.open = false }
    }

    function sh(cmd) { Quickshell.execDetached(["sh", "-c", cmd]) }
    function refresh() { stateProc.running = true; plansProc.running = true }

    // one shell round-trip for every toggle + slider state; each answer is shown
    // as it comes. Bluetooth is last and only asked with an adapter: without one
    // its tool waits for good. (No backlight, no slider: brightnessctl would take
    // the keyboard's NumLock lamp. No radios at all isn't airplane mode.)
    Process {
        id: stateProc
        command: ["sh", "-c",
            "there() { ls -d /sys/class/$1/* >/dev/null 2>&1; };" +
            "echo vol=$(wpctl get-volume @DEFAULT_AUDIO_SINK@ 2>/dev/null);" +
            "echo mic=$(wpctl get-volume @DEFAULT_AUDIO_SOURCE@ 2>/dev/null);" +
            "echo bri=$(brightnessctl -m -c backlight 2>/dev/null | cut -d, -f4 | tr -d '%');" +
            "there ieee80211 && echo wifi=$(nmcli radio wifi 2>/dev/null) || echo wifi=none;" +
            "echo net=$(veloguard-netid 2>/dev/null | cut -f3);" +
            "veloguard-vpn active >/dev/null 2>&1 && echo vpn=1 || echo vpn=0;" +
            "case $(rfkill list 2>/dev/null) in ''|*'Soft blocked: no'*) echo air=0 ;; *) echo air=1 ;; esac;" +
            "[ \"$(veloguard-session nightlight status)\" = true ] && echo night=1 || echo night=0;" +
            "echo dnd=$(veloguard-session dnd status);" +
            "if there bluetooth; then timeout 5 bluetoothctl show 2>/dev/null | grep -q 'Powered: yes' && echo bt=1 || echo bt=0; else echo bt=none; fi"]
        stdout: SplitParser { onRead: line => root.learn(line) }
    }
    function learn(line) {
        const i = line.indexOf("="); if (i < 0) return
        const k = line.slice(0, i), v = line.slice(i + 1).trim()
        if (k === "wifi") { root.wifiThere = v !== "none"; root.wifiOn = v === "enabled" }
        else if (k === "net") root.network = v
        else if (k === "bt") { root.btThere = v !== "none"; root.btOn = v === "1" }
        else if (k === "vpn") root.vpnOn = v === "1"
        else if (k === "air") root.airplane = v === "1"
        else if (k === "night") root.night = v === "1"
        else if (k === "dnd") root.dnd = v === "true"
        else if (k === "vol") { const m = v.match(/([0-9.]+)/); root.volume = m ? parseFloat(m[1]) : 0; root.sinkMuted = v.indexOf("MUTED") >= 0 }
        else if (k === "mic") root.micMuted = v.indexOf("MUTED") >= 0
        else if (k === "bri") root.brightness = v === "" ? -1 : parseInt(v) / 100
    }
    Process {
        id: plansProc
        command: ["veloguard-ai-usage", "--plans"]
        stdout: StdioCollector {
            onStreamFinished: { try { root.plans = JSON.parse(this.text) } catch (e) { root.plans = [] } }
        }
    }
    Timer { interval: 2500; running: root.open; repeat: true; onTriggered: stateProc.running = true }

    // The panel's window, in the form each desktop takes it:
    //  - Wayland (Hyprland, niri, COSMIC): a layer over the screen
    //  - X11 (Xfce): a plain panel window, top right — no layer-shell
    //    settings there: on X11 they turn the panel into an ordinary window
    //    that never showed
    //  - i3: a floating window — i3 turns every X11 panel ("dock") window into
    //    a full-width bar, which pushed the whole workspace down; i3's own rule
    //    floats this one at the pointer (the bar's 󰒓, or the mouse for Super+U)
    LazyLoader {
        active: root.wayland
        PanelWindow {
            id: win
            visible: root.open
            anchors { top: true; right: true }
            exclusionMode: ExclusionMode.Normal
            exclusiveZone: 0
            implicitWidth: 430
            implicitHeight: layerBody.implicitHeight
            color: "transparent"
            WlrLayershell.namespace: "veloguard-quickpanel"
            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.OnDemand

            HyprlandFocusGrab {
                windows: [win]
                active: root.open && root.hypr
                onCleared: root.open = false
            }

            PanelBody { id: layerBody; anchors.fill: parent }
        }
    }
    LazyLoader {
        active: !root.wayland && !root.onI3
        PanelWindow {
            visible: root.open
            anchors { top: true; right: true }
            margins.top: 32             // under the desktop's own panel (X11 has no layer order)
            exclusionMode: ExclusionMode.Normal
            exclusiveZone: 0
            focusable: true
            implicitWidth: 430
            implicitHeight: x11Body.implicitHeight
            color: "transparent"
            PanelBody { id: x11Body; anchors.fill: parent }
        }
    }
    LazyLoader {
        active: !root.wayland && root.onI3
        FloatingWindow {
            title: "VeloGuard quick panel"
            visible: root.open
            implicitWidth: 430
            implicitHeight: floatBody.implicitHeight
            // The window is made at login, before the AI plan cards have
            // loaded, and X11 kept that first size — the panel was cut off
            // below the first card. Size hints i3 honours make it follow.
            minimumSize: Qt.size(430, floatBody.implicitHeight)
            maximumSize: Qt.size(430, floatBody.implicitHeight)
            color: "transparent"
            PanelBody { id: floatBody; anchors.fill: parent }
        }
    }

    // ── the panel itself ────────────────────────────────────────────────
    component PanelBody: Rectangle {
            implicitHeight: body.implicitHeight + 28
            color: root.glass
            border.color: root.edge
            border.width: 1
            focus: true
            Keys.onEscapePressed: root.open = false
            onActiveFocusChanged: {
                if (activeFocus) root.hadFocus = true
                else if (root.open && root.hadFocus && !root.hypr) root.open = false
            }

            ColumnLayout {
                id: body
                anchors { left: parent.left; right: parent.right; top: parent.top; margins: 14 }
                spacing: 12

                // ── header ──────────────────────────────────────────────
                RowLayout {
                    Layout.fillWidth: true
                    Text {
                        id: clock
                        text: Qt.formatDateTime(new Date(), "dddd, d MMMM  ·  HH:mm")
                        color: root.fg; font.pixelSize: 15; font.bold: true
                        Timer { interval: 15000; running: root.open; repeat: true; triggeredOnStart: true
                                onTriggered: clock.text = Qt.formatDateTime(new Date(), "dddd, d MMMM  ·  HH:mm") }
                    }
                    Item { Layout.fillWidth: true }
                    Text { text: root.usageOnly ? "AI usage" : "VeloGuard"; color: root.accent2; font.pixelSize: 13 }
                }

                // ── toggles ─────────────────────────────────────────────
                GridLayout {
                    visible: !root.usageOnly
                    Layout.fillWidth: true
                    columns: 3; columnSpacing: 6; rowSpacing: 6
                    // (without a Wi-Fi adapter: the wired network, as a mere sign)
                    Toggle { icon: root.wifiThere ? "󰤨" : "󰈀"; there: root.wifiThere
                             label: !root.wifiThere ? (root.network || "No network") : root.wifiOn ? (root.network || "Wi-Fi") : "Wi-Fi off"
                             on: root.wifiThere ? root.wifiOn : root.network !== ""
                             onClicked: root.sh(root.wifiOn ? "nmcli radio wifi off" : "nmcli radio wifi on")
                             onSecondary: { root.open = false; root.sh("veloguard-wifi-menu") } }
                    Toggle { icon: root.btThere ? "󰂯" : "󰂲"; label: root.btThere ? "Bluetooth" : "No Bluetooth"; on: root.btOn; there: root.btThere
                             onClicked: root.sh(root.btOn ? "bluetoothctl power off" : "rfkill unblock bluetooth; bluetoothctl power on")
                             onSecondary: { root.open = false; root.sh("veloguard-bt-menu") } }
                    Toggle { icon: "󰒃"; label: root.vpnOn ? "VPN on" : "VPN off"; on: root.vpnOn
                             onClicked: root.sh((root.vpnOn ? "pkexec veloguard-vpn disconnect" : "pkexec veloguard-vpn connect") + "; pkill -RTMIN+7 waybar")
                             onSecondary: { root.open = false; root.sh("veloguard-guard-menu vpn") } }
                    Toggle { icon: "󰀝"; label: "Airplane"; on: root.airplane
                             onClicked: root.sh(root.airplane ? "rfkill unblock all" : "rfkill block all") }
                    Toggle { icon: "󰖔"; label: "Night light"; on: root.night
                             onClicked: root.sh("veloguard-session nightlight toggle") }
                    Toggle { icon: "󰂛"; label: "Do not disturb"; on: root.dnd
                             onClicked: root.sh("veloguard-session dnd toggle") }
                    // voice: the wake phrase (right-click: ask now), Voice ID,
                    // and the microphone itself — off is off for everything
                    Toggle { icon: "󰗋"; label: voice.starting && !voice.online ? "Starting…" : voice.phrase
                             on: voice.online || voice.starting
                             onClicked: voice.online ? voice.turnOff() : voice.turnOn()
                             onSecondary: { root.open = false; voice.ask() } }
                    Toggle { icon: "󰈷"; label: voice.voiceid ? "Voice ID" : "Set up Voice ID"; on: voice.voiceid
                             onClicked: { root.open = false; voice.setup() } }
                    Toggle { icon: root.micMuted ? "󰍭" : "󰍬"; label: root.micMuted ? "Mic off" : "Mic on"; on: !root.micMuted
                             onClicked: root.sh("wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle") }
                }

                // ── sliders ─────────────────────────────────────────────
                SliderRow {
                    visible: !root.usageOnly
                    icon: root.sinkMuted ? "󰝟" : "󰕾"; value: root.volume
                    onIconClicked: root.sh("wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle")
                    onMoved: v => root.sh("wpctl set-volume -l 1 @DEFAULT_AUDIO_SINK@ " + v.toFixed(2))
                }
                Outputs {
                    visible: !root.usageOnly && sound.outputs.length > 1
                    Layout.fillWidth: true
                    shell: root; outputs: sound.outputs; pending: sound.pending
                    onChosen: id => sound.use(id)
                }
                SliderRow {
                    visible: !root.usageOnly && root.brightness >= 0
                    icon: "󰃠"; value: Math.max(0, root.brightness)
                    onMoved: v => root.sh("brightnessctl -q -c backlight s " + Math.max(1, Math.round(v * 100)) + "%")
                }

                // ── media ───────────────────────────────────────────────
                Rectangle {
                    id: media
                    readonly property var player: Mpris.players.values.length ? Mpris.players.values[0] : null
                    visible: !root.usageOnly && player !== null
                    Layout.fillWidth: true
                    implicitHeight: 56
                    color: root.tile; border.color: root.edge; border.width: 1
                    RowLayout {
                        anchors { fill: parent; margins: 10 }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 0
                            Text { Layout.fillWidth: true; elide: Text.ElideRight; color: root.fg; font.bold: true
                                   text: media.player ? (media.player.trackTitle || "Playing") : "" }
                            Text { Layout.fillWidth: true; elide: Text.ElideRight; color: root.muted; font.pixelSize: 11
                                   text: media.player ? (media.player.trackArtist || "") : "" }
                        }
                        IconButton { icon: "󰒮"; onClicked: if (media.player) media.player.previous() }
                        IconButton { icon: media.player && media.player.isPlaying ? "󰏤" : "󰐊"
                                     onClicked: if (media.player) media.player.togglePlaying() }
                        IconButton { icon: "󰒭"; onClicked: if (media.player) media.player.next() }
                    }
                }

                // ── AI plan usage ───────────────────────────────────────
                Text { text: "AI plan usage"; color: root.muted; font.pixelSize: 11 }
                Repeater {
                    model: root.plans
                    // one card per subscription, laid out like its own usage page
                    delegate: Rectangle {
                        id: card
                        required property var modelData
                        Layout.fillWidth: true
                        implicitHeight: cardCol.implicitHeight + 24
                        color: root.tile
                        border.width: modelData.current ? 1 : 0
                        border.color: modelData.color
                        ColumnLayout {
                            id: cardCol
                            anchors { left: parent.left; right: parent.right; top: parent.top; margins: 12 }
                            spacing: 6
                            RowLayout {
                                spacing: 10
                                Image { source: "file://" + card.modelData.icon; sourceSize: Qt.size(28, 28)
                                        Layout.preferredWidth: 28; Layout.preferredHeight: 28; smooth: true; mipmap: true }
                                Text { text: card.modelData.label; color: root.fg; font.bold: true; font.pixelSize: 15
                                       Layout.fillWidth: true }
                                Text { visible: card.modelData.current; text: "in use"; color: card.modelData.color; font.pixelSize: 11 }
                            }
                            Text { visible: card.modelData.windows.length === 0; text: card.modelData.note; color: root.muted
                                   font.pixelSize: 11; wrapMode: Text.WordWrap; Layout.fillWidth: true }
                            Repeater {
                                model: card.modelData.windows
                                delegate: ColumnLayout {
                                    required property var modelData
                                    Layout.fillWidth: true; Layout.topMargin: 4; spacing: 4
                                    RowLayout {
                                        Layout.fillWidth: true
                                        Text { text: modelData.name; color: root.fg; font.pixelSize: 13; Layout.fillWidth: true }
                                        Text { text: modelData.percent === null ? "?" : Math.round(modelData.percent) + "% used"
                                               color: root.fg; font.pixelSize: 13 }
                                    }
                                    Rectangle {      // the bar — rounded, the service's colour
                                        Layout.fillWidth: true; implicitHeight: 8; radius: 4; color: Qt.rgba(1, 1, 1, 0.10)
                                        Rectangle {
                                            readonly property real p: modelData.percent === null ? 0 : Math.min(100, modelData.percent)
                                            width: Math.max(p > 0 ? height : 0, parent.width * p / 100); height: parent.height; radius: 4
                                            color: p >= 90 ? "#f26d7d" : card.modelData.color
                                        }
                                    }
                                    Text { text: modelData.resets_text; color: root.muted; font.pixelSize: 11; visible: text !== "" }
                                }
                            }
                        }
                    }
                }

                // ── actions ─────────────────────────────────────────────
                RowLayout {
                    visible: !root.usageOnly
                    Layout.fillWidth: true; spacing: 6
                    Action { icon: "󰄀"; label: "Screenshot"; onClicked: { root.open = false; root.sh("sleep 0.3; veloguard-session screenshot area") } }
                    Action { icon: "󰌾"; label: "Lock"; onClicked: { root.open = false; root.sh("veloguard-session lock") } }
                    Action { icon: "󰚩"; label: "Agent"; onClicked: { root.open = false; root.sh("veloguard-agent") } }
                    Action { icon: "󰐥"; label: "Power"; onClicked: { root.open = false; root.sh("veloguard-powermenu") } }
                }
            }
        }

    // ── small building blocks ───────────────────────────────────────────
    component Toggle: Rectangle {
        id: t
        property string icon
        property string label
        property bool on
        property bool there: true // false: nothing to switch on this computer
        signal clicked()
        signal secondary()
        Layout.fillWidth: true
        implicitHeight: 54
        opacity: there || on ? 1 : 0.5
        color: on ? Qt.rgba(59 / 255, 91 / 255, 217 / 255, 0.78) : root.tile
        border.color: on ? root.accent2 : root.edge; border.width: 1
        ColumnLayout {
            anchors.centerIn: parent; spacing: 2
            Text { Layout.alignment: Qt.AlignHCenter; text: t.icon; color: t.on ? "#ffffff" : root.fg; font { family: root.iconFont; pixelSize: 17 } }
            Text { Layout.alignment: Qt.AlignHCenter; text: t.label; color: t.on ? "#ffffff" : root.fg; font.pixelSize: 11
                   elide: Text.ElideRight; Layout.maximumWidth: t.width - 12 }
        }
        MouseArea {
            anchors.fill: parent; acceptedButtons: Qt.LeftButton | Qt.RightButton; hoverEnabled: true
            enabled: t.there
            onClicked: m => { if (m.button === Qt.RightButton) t.secondary(); else { t.clicked(); delay.restart() } }
            onEntered: t.border.color = root.accent2
            onExited: t.border.color = t.on ? root.accent2 : root.edge
        }
        Timer { id: delay; interval: 600; onTriggered: stateProc.running = true }
    }

    component SliderRow: RowLayout {
        id: s
        property string icon
        property real value
        signal moved(real v)
        signal iconClicked()
        Layout.fillWidth: true; spacing: 10
        Text { text: s.icon; color: root.fg; font { family: root.iconFont; pixelSize: 17 }
               MouseArea { anchors.fill: parent; onClicked: s.iconClicked() } }
        Slider {
            id: sl
            Layout.fillWidth: true
            from: 0; to: 1; value: s.value
            onMoved: s.moved(value)
            background: Rectangle {
                x: sl.leftPadding; y: sl.topPadding + sl.availableHeight / 2 - height / 2
                width: sl.availableWidth; height: 6; color: Qt.rgba(1, 1, 1, 0.10)
                Rectangle { width: sl.visualPosition * parent.width; height: parent.height; color: root.accent }
            }
            handle: Rectangle {
                x: sl.leftPadding + sl.visualPosition * (sl.availableWidth - width)
                y: sl.topPadding + sl.availableHeight / 2 - height / 2
                width: 14; height: 14; color: "#ffffff"; border.color: root.accent
            }
        }
        Text { text: Math.round(s.value * 100) + "%"; color: root.muted; font.pixelSize: 11; Layout.preferredWidth: 34 }
    }

    component IconButton: Rectangle {
        id: ib
        property string icon
        signal clicked()
        implicitWidth: 32; implicitHeight: 32
        color: ma.containsMouse ? Qt.rgba(59 / 255, 91 / 255, 217 / 255, 0.45) : "transparent"
        Text { anchors.centerIn: parent; text: ib.icon; color: root.fg; font { family: root.iconFont; pixelSize: 17 } }
        MouseArea { id: ma; anchors.fill: parent; hoverEnabled: true; onClicked: ib.clicked() }
    }

    component Action: Rectangle {
        id: a
        property string icon
        property string label
        signal clicked()
        Layout.fillWidth: true
        implicitHeight: 44
        color: am.containsMouse ? Qt.rgba(59 / 255, 91 / 255, 217 / 255, 0.45) : root.tile
        border.color: root.edge; border.width: 1
        RowLayout {
            anchors.centerIn: parent; spacing: 6
            Text { text: a.icon; color: root.fg; font { family: root.iconFont; pixelSize: 15 } }
            Text { text: a.label; color: root.fg; font.pixelSize: 11 }
        }
        MouseArea { id: am; anchors.fill: parent; hoverEnabled: true; onClicked: a.clicked() }
    }
}
