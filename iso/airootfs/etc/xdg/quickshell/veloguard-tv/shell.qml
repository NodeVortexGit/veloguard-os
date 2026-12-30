// VeloGuard TV — the home-theater launcher (`qs -c veloguard-tv`, started by
// the TV session, desktop/defaults/tv/hyprland.lua). Ten feet from the screen
// with nothing but a remote: big tiles, arrows to move, OK to open, Back to
// go back, Home to close the app on screen. A TV's remote reaches it over
// HDMI-CEC (veloguard-cec-keys); IR and Bluetooth remotes are keyboards.
//
// Pages: the tiles · Wi-Fi (with an on-screen keyboard for the password) ·
// Bluetooth (pair a remote, a controller, headphones) · Sound (where it plays)
// · Power. Apps open full screen above it; when one closes, this is back.
//
//   qs -c veloguard-tv ipc call tv power     # the power key
//   qs -c veloguard-tv ipc call tv home
// (c) VeloGuardOS — IVELINYTBG1
import QtQuick
import QtQuick.Layouts
import Quickshell
import Quickshell.Io

ShellRoot {
    id: root
    Connections {
        target: Quickshell
        function onReloadCompleted() { Quickshell.inhibitReloadPopup() }
    }

    readonly property color bg: "#070d1a"
    readonly property color card: "#10203d"
    readonly property color cardHi: "#1a3666"
    readonly property color accent: "#33ccff"
    readonly property color fg: "#eaf3ff"
    readonly property color muted: "#8aa3c7"

    property string pageName: "home"     // home | wifi | keyboard | bt | sound | power
    property string clock: Qt.formatDateTime(new Date(), "HH:mm")
    property string date: Qt.formatDateTime(new Date(), "dddd, d MMMM")
    property string status: ""

    // the tiles: an app (cmd), or a page of this launcher
    readonly property var tiles: [
        { name: "Kodi", sub: "Films · series · music · photos", glyph: "🎬", cmd: ["kodi"] },
        { name: "YouTube", sub: "on the big screen", glyph: "▶", cmd: ["veloguard-tv-web", "https://www.youtube.com/tv"] },
        { name: "Steam", sub: "games · Big Picture", glyph: "🎮", cmd: ["steam", "-gamepadui"] },
        { name: "Web", sub: "the internet", glyph: "🌐", cmd: ["veloguard-tv-web", "about:blank"] },
        { name: "Wi-Fi", sub: "networks", glyph: "📶", page: "wifi" },
        { name: "Bluetooth", sub: "remotes · controllers · headphones", glyph: "🎧", page: "bt" },
        { name: "Sound", sub: "where it plays", glyph: "🔊", page: "sound" },
        { name: "Desktop", sub: "VeloGuard Hyprland", glyph: "🖥", cmd: ["veloguard-tv-desktop"] },
        { name: "Power", sub: "sleep · restart · off", glyph: "⏻", page: "power" }
    ]

    Timer {
        interval: 10000; running: true; repeat: true
        onTriggered: { root.clock = Qt.formatDateTime(new Date(), "HH:mm"); root.date = Qt.formatDateTime(new Date(), "dddd, d MMMM") }
    }

    IpcHandler {
        target: "tv"
        function power(): void { root.pageName = "power"; list.reset() }
        function home(): void { root.pageName = "home" }
    }

    // --- running things --------------------------------------------------
    Process { id: launcher }
    function run(cmd) {
        launcher.command = cmd
        launcher.running = true
    }

    // generic line reader: one Process per list page
    property var rows: []          // the current list page's rows: { label, value, extra }
    property string listCmdKind: ""
    Process {
        id: lister
        property string buf: ""
        stdout: SplitParser {
            onRead: data => lister.buf += data + "\n"
        }
        onExited: {
            const out = lister.buf.trim().split("\n").filter(l => l.length > 0)
            lister.buf = ""
            root.rows = root.parseRows(root.listCmdKind, out)
            if (root.rows.length === 0) root.status = root.listCmdKind === "wifi" ? "No networks found" : (root.listCmdKind === "bt" ? "Nothing found yet — put the device in pairing mode" : "Nothing found")
            list.reset()
        }
    }
    Process {
        id: actor
        property string buf: ""
        stdout: SplitParser { onRead: data => actor.buf += data + "\n" }
        stderr: SplitParser { onRead: data => actor.buf += data + "\n" }
        onExited: (code, st) => {
            const why = actor.buf.trim().split("\n").slice(-1)[0]
            actor.buf = ""
            if (code !== 0 && root.onFail === "keyboard") {
                // a new network: its password, typed with the remote
                root.onFail = ""
                root.status = ""
                root.typed = ""
                kb.row = 1; kb.col = 0
                root.pageName = "keyboard"
                return
            }
            root.onFail = ""
            root.status = code === 0 ? "Done" : ("Didn't work: " + why)
            if (root.pageName !== "home" && root.pageName !== "power" && root.pageName !== "keyboard") root.refresh()
        }
    }
    property string onFail: ""
    function act(cmd, fail) { status = "Working…"; onFail = fail || ""; actor.command = cmd; actor.running = true }

    function refresh() {
        status = ""
        rows = []
        listCmdKind = pageName
        if (pageName === "wifi") {
            lister.command = ["sh", "-c", "nmcli -t -f IN-USE,SSID,SIGNAL,SECURITY device wifi list --rescan auto 2>/dev/null"]
        } else if (pageName === "bt") {
            lister.command = ["sh", "-c", "bluetoothctl power on >/dev/null 2>&1; timeout 8 bluetoothctl --timeout 6 scan on >/dev/null 2>&1; bluetoothctl devices; echo ---; bluetoothctl devices Connected"]
        } else if (pageName === "sound") {
            lister.command = ["sh", "-c", "pactl get-default-sink; echo ---; pactl list short sinks | cut -f2; echo ---; pactl list sinks | sed -n 's/^\\s*Description: //p'"]
        } else {
            return
        }
        status = pageName === "bt" ? "Looking for devices…" : "Looking…"
        lister.running = true
    }

    function parseRows(kind, lines) {
        const r = []
        if (kind === "wifi") {
            const seen = {}
            for (const l of lines) {
                // nmcli -t escapes ':' inside fields as '\:'
                const f = l.replace(/\\:/g, "\u0001").split(":").map(x => x.replace(/\u0001/g, ":"))
                if (f.length < 4 || f[1] === "" || seen[f[1]]) continue
                seen[f[1]] = true
                r.push({ label: (f[0] === "*" ? "✓ " : "") + f[1], value: f[1], extra: f[2] + "%" + (f[3] ? "  🔒" : ""), secured: f[3] !== "" })
            }
        } else if (kind === "bt") {
            const sep = lines.indexOf("---")
            const all = sep >= 0 ? lines.slice(0, sep) : lines
            const conn = sep >= 0 ? lines.slice(sep + 1).map(l => l.split(" ")[1]) : []
            for (const l of all) {
                const m = l.match(/^Device ([0-9A-F:]{17}) (.*)$/)
                if (m) r.push({ label: (conn.indexOf(m[1]) >= 0 ? "✓ " : "") + m[2], value: m[1], extra: conn.indexOf(m[1]) >= 0 ? "connected" : "OK to connect" })
            }
        } else if (kind === "sound") {
            const parts = lines.join("\n").split("---")
            const def = (parts[0] || "").trim()
            const names = (parts[1] || "").trim().split("\n")
            const descs = (parts[2] || "").trim().split("\n")
            for (let i = 0; i < names.length; i++) {
                if (!names[i]) continue
                r.push({ label: (names[i] === def ? "✓ " : "") + (descs[i] || names[i]), value: names[i], extra: names[i] === def ? "playing here" : "" })
            }
        }
        return r
    }

    // --- the on-screen keyboard's state (Wi-Fi passwords) ------------------
    property string typed: ""
    property string forNetwork: ""
    property bool shift: false
    readonly property var keys: [
        "1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_", "!#$%&*+=?/"
    ]

    FloatingWindow {
        id: win
        title: "VeloGuard TV"
        color: root.bg
        implicitWidth: 1920
        implicitHeight: 1080
        visible: true

        Item {
            id: keysink
            anchors.fill: parent
            focus: true
            Keys.onPressed: event => root.onKey(event)

            ColumnLayout {
                anchors.fill: parent
                anchors.margins: Math.round(parent.height * 0.06)
                spacing: Math.round(parent.height * 0.03)

                // header: name of the page, the time
                RowLayout {
                    Layout.fillWidth: true
                    Text {
                        text: root.pageName === "home" ? "VeloGuard TV" : ({ wifi: "Wi-Fi", keyboard: "Password for " + root.forNetwork, bt: "Bluetooth", sound: "Sound", power: "Power" })[root.pageName]
                        color: root.fg; font.pixelSize: win.height * 0.05; font.weight: Font.Black
                    }
                    Item { Layout.fillWidth: true }
                    ColumnLayout {
                        spacing: 0
                        Text { text: root.clock; color: root.fg; font.pixelSize: win.height * 0.05; font.weight: Font.Bold; Layout.alignment: Qt.AlignRight }
                        Text { text: root.date; color: root.muted; font.pixelSize: win.height * 0.02; Layout.alignment: Qt.AlignRight }
                    }
                }

                // the tiles
                GridLayout {
                    id: grid
                    visible: root.pageName === "home"
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    columns: 3
                    rowSpacing: win.height * 0.025
                    columnSpacing: win.height * 0.025
                    property int current: 0
                    Repeater {
                        model: root.tiles
                        delegate: Rectangle {
                            required property var modelData
                            required property int index
                            readonly property bool hi: grid.current === index
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            radius: win.height * 0.025
                            color: hi ? root.cardHi : root.card
                            border.width: hi ? Math.max(4, win.height * 0.005) : 0
                            border.color: root.accent
                            scale: hi ? 1.04 : 1.0
                            Behavior on scale { NumberAnimation { duration: 140; easing.type: Easing.OutCubic } }
                            Behavior on color { ColorAnimation { duration: 140 } }
                            ColumnLayout {
                                anchors.centerIn: parent
                                spacing: win.height * 0.01
                                Text { text: modelData.glyph; font.pixelSize: win.height * 0.07; Layout.alignment: Qt.AlignHCenter; color: root.fg }
                                Text { text: modelData.name; color: root.fg; font.pixelSize: win.height * 0.035; font.weight: Font.Bold; Layout.alignment: Qt.AlignHCenter }
                                Text { text: modelData.sub; color: root.muted; font.pixelSize: win.height * 0.02; Layout.alignment: Qt.AlignHCenter }
                            }
                            MouseArea { anchors.fill: parent; onClicked: { grid.current = index; root.open(index) } }
                        }
                    }
                }

                // a list page (Wi-Fi, Bluetooth, Sound) and Power
                ListView {
                    id: list
                    visible: root.pageName === "wifi" || root.pageName === "bt" || root.pageName === "sound" || root.pageName === "power"
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    spacing: win.height * 0.012
                    clip: true
                    model: root.pageName === "power" ? root.powerRows : root.rows
                    function reset() { currentIndex = 0 }
                    delegate: Rectangle {
                        required property var modelData
                        required property int index
                        readonly property bool hi: list.currentIndex === index
                        width: list.width
                        height: win.height * 0.085
                        radius: win.height * 0.018
                        color: hi ? root.cardHi : root.card
                        border.width: hi ? 4 : 0
                        border.color: root.accent
                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: win.height * 0.03
                            anchors.rightMargin: win.height * 0.03
                            Text { text: modelData.label; color: root.fg; font.pixelSize: win.height * 0.032; Layout.fillWidth: true; elide: Text.ElideRight }
                            Text { text: modelData.extra || ""; color: root.muted; font.pixelSize: win.height * 0.024 }
                        }
                    }
                }

                // the on-screen keyboard
                ColumnLayout {
                    id: kb
                    visible: root.pageName === "keyboard"
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    spacing: win.height * 0.012
                    property int row: 0
                    property int col: 0
                    Rectangle {
                        Layout.fillWidth: true
                        height: win.height * 0.08
                        radius: win.height * 0.015
                        color: root.card
                        Text { anchors.centerIn: parent; text: root.typed.length ? "•".repeat(root.typed.length) : "type with the arrows and OK"; color: root.typed.length ? root.fg : root.muted; font.pixelSize: win.height * 0.035 }
                    }
                    Repeater {
                        model: root.keys.length + 1
                        delegate: RowLayout {
                            required property int index
                            readonly property int r: index
                            Layout.fillWidth: true
                            spacing: win.height * 0.01
                            Repeater {
                                model: r < root.keys.length ? root.keys[r].length : 4
                                delegate: Rectangle {
                                    required property int index
                                    readonly property bool hi: kb.row === r && kb.col === index
                                    readonly property string k: r < root.keys.length ? root.keys[r][index] : ["⇧ shift", "space", "⌫ delete", "✓ connect"][index]
                                    Layout.fillWidth: true
                                    height: win.height * 0.075
                                    radius: win.height * 0.012
                                    color: hi ? root.accent : root.card
                                    Text { anchors.centerIn: parent; text: (root.shift && k.length === 1) ? k.toUpperCase() : k; color: hi ? root.bg : root.fg; font.pixelSize: win.height * 0.03; font.weight: Font.Bold }
                                }
                            }
                        }
                    }
                }

                Text {
                    text: root.pageName === "home" ? "◀ ▶ ▲ ▼ move · OK open · Home closes an app" : (root.status ? root.status + "   ·   " : "") + "Back returns"
                    color: root.muted
                    font.pixelSize: win.height * 0.022
                }
            }
        }
    }

    readonly property var powerRows: [
        { label: "Sleep", value: "suspend" },
        { label: "Restart", value: "reboot" },
        { label: "Turn off", value: "poweroff" }
    ]

    function open(i) {
        const t = tiles[i]
        if (t.page) { pageName = t.page; refresh(); return }
        run(t.cmd)
    }

    function choose() {
        const item = list.model[list.currentIndex]
        if (!item) return
        if (pageName === "power") { run(["systemctl", item.value]); return }
        if (pageName === "wifi") {
            if (item.secured) {
                // a known network connects without asking; a new one asks for its password
                forNetwork = item.value
                act(["nmcli", "connection", "up", "id", item.value], "keyboard")
            } else {
                act(["nmcli", "device", "wifi", "connect", item.value])
            }
            return
        }
        if (pageName === "bt") {
            act(["sh", "-c", 'bluetoothctl pair "$1" >/dev/null 2>&1; bluetoothctl trust "$1" >/dev/null && bluetoothctl connect "$1"', "bt", item.value])
            return
        }
        if (pageName === "sound") { act(["pactl", "set-default-sink", item.value]); return }
    }

    function keyPressed() {
        if (kb.row < keys.length) {
            const c = keys[kb.row][kb.col]
            typed += shift ? c.toUpperCase() : c
            return
        }
        if (kb.col === 0) shift = !shift
        else if (kb.col === 1) typed += " "
        else if (kb.col === 2) typed = typed.slice(0, -1)
        else if (kb.col === 3) {
            act(["nmcli", "device", "wifi", "connect", forNetwork, "password", typed])
            typed = ""
            pageName = "wifi"
        }
    }

    function onKey(e) {
        const back = e.key === Qt.Key_Escape || e.key === Qt.Key_Back || e.key === Qt.Key_Backspace
        const ok = e.key === Qt.Key_Return || e.key === Qt.Key_Enter || e.key === Qt.Key_Select || e.key === Qt.Key_Space
        e.accepted = true
        if (pageName === "home") {
            const n = tiles.length, c = 3
            if (e.key === Qt.Key_Right) grid.current = Math.min(n - 1, grid.current + 1)
            else if (e.key === Qt.Key_Left) grid.current = Math.max(0, grid.current - 1)
            else if (e.key === Qt.Key_Down) grid.current = Math.min(n - 1, grid.current + c)
            else if (e.key === Qt.Key_Up) grid.current = Math.max(0, grid.current - c)
            else if (ok) open(grid.current)
            return
        }
        if (pageName === "keyboard") {
            const rowLen = kb.row < keys.length ? keys[kb.row].length : 4
            if (back) { pageName = "wifi"; return }
            if (e.key === Qt.Key_Right) kb.col = Math.min(rowLen - 1, kb.col + 1)
            else if (e.key === Qt.Key_Left) kb.col = Math.max(0, kb.col - 1)
            else if (e.key === Qt.Key_Down) { kb.row = Math.min(keys.length, kb.row + 1); kb.col = Math.min(kb.col, (kb.row < keys.length ? keys[kb.row].length : 4) - 1) }
            else if (e.key === Qt.Key_Up) { kb.row = Math.max(0, kb.row - 1); kb.col = Math.min(kb.col, keys[kb.row].length - 1) }
            else if (ok) keyPressed()
            return
        }
        if (back) { pageName = "home"; status = ""; return }
        if (e.key === Qt.Key_Down) list.currentIndex = Math.min(list.count - 1, list.currentIndex + 1)
        else if (e.key === Qt.Key_Up) list.currentIndex = Math.max(0, list.currentIndex - 1)
        else if (ok) choose()
    }
}
