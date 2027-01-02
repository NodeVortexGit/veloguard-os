// VeloGuard TV — the home-theater launcher (`qs -c veloguard-tv`, started by
// the TV session, desktop/defaults/tv/hyprland.lua). Ten feet from the screen
// with nothing but a remote: arrows to move, OK to open, Back to go back,
// Home to close the app on screen. A TV's remote reaches it over HDMI-CEC
// (veloguard-cec-keys); IR and Bluetooth remotes are keyboards.
//
// The screen: your apps as large cards (only the ones this machine has), the
// machine's own things as a row under them, and the room's light in the
// colour of whatever is in focus. Pages: Wi-Fi (with an on-screen keyboard
// for a new network's password) · Bluetooth (pair a remote, a controller,
// headphones) · Sound (where it plays) · Power.
//
//   qs -c veloguard-tv ipc call tv power             # the power key
//   qs -c veloguard-tv ipc call tv home
//   qs -c veloguard-tv ipc call tv volume 45 false   # veloguard-tv-volume
// (c) VeloGuardOS — IVELINYTBG1
import QtQuick
import QtQuick.Effects
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import Quickshell.Wayland

ShellRoot {
    id: root
    Connections {
        target: Quickshell
        function onReloadCompleted() { Quickshell.inhibitReloadPopup() }
    }

    // VeloGuard's colours (the Aurora theme's)
    readonly property color night: "#050812"
    readonly property color glass: "#8c0f1730"
    readonly property color glassHi: "#c0182750"
    readonly property color blue: "#4f7cff"
    readonly property color cyan: "#3ad7ff"
    readonly property color orange: "#ff8a3d"
    readonly property color amber: "#ffb547"
    readonly property color fg: "#f1f5ff"
    readonly property color muted: "#a3b0d0"
    // one icon family for everything, so every card lines up
    readonly property string iconFont: "JetBrainsMono Nerd Font Propo"
    function icon(code) { return String.fromCodePoint(code) }
    // sizes are for a 1080-line screen and follow the real one
    readonly property real u: win.height / 1080

    property string pageName: "home"     // home | wifi | keyboard | bt | sound | power
    property string status: ""           // what's happening right now
    property string result: ""           // how the last thing went: stays until the next key
    property bool failed: false
    property var now: new Date()
    readonly property string greeting: {
        const h = now.getHours()
        return h < 5 ? "Good night" : h < 12 ? "Good morning" : h < 18 ? "Good afternoon" : "Good evening"
    }
    Timer { interval: 5000; running: true; repeat: true; onTriggered: root.now = new Date() }

    // --- what's on the home screen ------------------------------------------
    property var have: ({})              // programs this machine has ("install": it runs from the disc)
    Process {
        running: true
        command: ["sh", "-c", "for p in kodi steam chromium brave google-chrome-stable; do command -v $p >/dev/null 2>&1 && echo $p; done; grep -q archisobasedir= /proc/cmdline && echo install; true"]
        stdout: SplitParser {
            onRead: data => { const h = Object.assign({}, root.have); h[data.trim()] = true; root.have = h }
        }
    }
    readonly property var browsers: ["chromium", "brave", "google-chrome-stable"]
    readonly property var allApps: [
        { name: "Kodi", sub: "films · series · music", code: 0xF0314, tint: "#17b2e7", needs: ["kodi"], cmd: ["kodi"] },
        { name: "YouTube", sub: "on the big screen", code: 0xF05C3, tint: "#ff4646", needs: browsers, cmd: ["veloguard-tv-web", "tv", "https://www.youtube.com/tv"] },
        { name: "Steam", sub: "games · Big Picture", code: 0xF04D3, tint: "#66c0f4", needs: ["steam"], cmd: ["steam", "-gamepadui"] },
        { name: "Web", sub: "search and browse", code: 0xF059F, tint: "#8f7bff", needs: browsers, cmd: ["veloguard-tv-web", "web"] },
        { name: "Install", sub: "onto this machine", code: 0xF01DA, tint: "#ff8a3d", needs: ["install"], cmd: ["/opt/veloguard/bin/veloguard-installer-gui"] }
    ]
    readonly property var apps: allApps.filter(a => a.needs.some(n => have[n] === true))
    readonly property var system: [
        { name: "Wi-Fi", sub: net.label, code: net.code, tint: net.up ? "#4f7cff" : "#ffb547", page: "wifi" },
        { name: "Bluetooth", sub: "pair a device", code: 0xF00AF, tint: "#4f7cff", page: "bt" },
        { name: "Sound", sub: "where it plays", code: 0xF04C3, tint: "#3ad7ff", page: "sound" },
        { name: "Desktop", sub: "Hyprland", code: 0xF0379, tint: "#8f7bff", cmd: ["veloguard-tv-desktop"] },
        { name: "Power", sub: "sleep or off", code: 0xF0425, tint: "#ff8a3d", page: "power" }
    ]
    property int row: 0                  // 0 = the apps, 1 = the machine
    property var cols: [0, 0]
    property bool touched: false         // the person has pressed something
    readonly property var focused: row === 0 ? (apps[cols[0]] || null) : system[cols[1]]
    property color ambient: focused ? focused.tint : root.blue
    Behavior on ambient { ColorAnimation { duration: 650; easing.type: Easing.OutCubic } }

    // --- the network, live ----------------------------------------------------
    QtObject {
        id: net
        property bool up: false
        property string label: "checking"
        property int code: 0xF05A9
        property int misses: 0
        property string buf: ""
    }
    Process {
        id: netProbe
        command: ["nmcli", "-t", "-f", "TYPE,STATE,CONNECTION", "device"]
        stdout: SplitParser { onRead: data => net.buf += data + "\n" }
        onExited: {
            const dev = net.buf.trim().split("\n").map(l => l.split(":"))
            net.buf = ""
            const wired = dev.find(d => d[0] === "ethernet" && d[1] === "connected")
            const wifi = dev.find(d => d[0] === "wifi" && d[1] === "connected")
            net.up = !!(wired || wifi)
            net.code = wired ? 0xF0200 : wifi ? 0xF05A9 : 0xF05AA
            net.label = wired ? "wired" : wifi ? wifi.slice(2).join(":").replace(/\\/g, "") : "not connected"
            net.misses = net.up ? 0 : net.misses + 1
            // a first start with no network: put the remote on Wi-Fi
            if (net.misses === 2 && !root.touched && root.pageName === "home") { root.row = 1; root.cols = [root.cols[0], 0] }
        }
    }
    Timer { interval: 9000; running: true; repeat: true; triggeredOnStart: true; onTriggered: netProbe.running = true }

    IpcHandler {
        target: "tv"
        function power(): void { root.touched = true; root.pageName = "power"; list.reset() }
        function home(): void { root.pageName = "home"; root.status = "" }
        function volume(percent: int, muted: bool): void { osd.percent = percent; osd.muted = muted; osdTimer.restart() }
    }

    // --- running things --------------------------------------------------------
    function run(cmd) { Quickshell.execDetached(cmd) }

    // one reader for the list pages
    property var rows: []                // { label, value, extra, code, on, secured }
    property string listKind: ""
    property string kept: ""             // the row to be on again when the list is back
    Process {
        id: lister
        property string buf: ""
        stdout: SplitParser { onRead: data => lister.buf += data + "\n" }
        onExited: {
            const out = lister.buf.trim().split("\n").filter(l => l.length > 0)
            lister.buf = ""
            if (root.listKind !== root.pageName) return
            root.rows = root.parseRows(root.listKind, out)
            root.status = root.rows.length ? "" : ({ wifi: "No networks in range", bt: out[0] === "none" ? "This computer has no Bluetooth" : "Nothing found yet — put the device in pairing mode, then press OK", sound: "No sound outputs" })[root.listKind]
            list.currentIndex = Math.max(0, root.rows.findIndex(r => r.value === root.kept))
        }
    }
    Process {
        id: actor
        property string buf: ""
        property string secret: ""       // written to the command's stdin, never on its command line
        property bool wantsKeyboard: false
        stdinEnabled: true
        stdout: SplitParser { onRead: data => actor.buf += data + "\n" }
        stderr: SplitParser { onRead: data => actor.buf += data + "\n" }
        onStarted: { if (secret.length) { write(secret + "\n"); secret = "" } }
        onExited: (code, st) => {
            const why = actor.buf.trim().split("\n").slice(-1)[0]
            actor.buf = ""
            if (code === 10 && actor.wantsKeyboard) {
                // a network this machine doesn't know: its password, with the remote
                root.typed = ""; kb.row = 1; kb.col = 0
                root.status = ""
                root.pageName = "keyboard"
                return
            }
            root.status = ""
            root.failed = code !== 0
            root.result = code === 0 ? "Done" : (why || "That didn't work")
            netProbe.running = true
            if (["wifi", "bt", "sound"].indexOf(root.pageName) >= 0) root.refresh(true)
        }
    }
    function act(cmd, secret, keyboard) {
        status = "Connecting…"; result = ""
        actor.secret = secret || ""
        actor.wantsKeyboard = keyboard === true
        actor.command = cmd
        actor.running = true
    }

    function refresh(again) {
        kept = again && rows[list.currentIndex] ? rows[list.currentIndex].value : ""
        rows = []
        listKind = pageName
        if (pageName === "wifi") lister.command = ["veloguard-tv-wifi", "list"]
        else if (pageName === "bt") lister.command = ["sh", "-c", "ls -d /sys/class/bluetooth/* >/dev/null 2>&1 || { echo none; exit; }; timeout 5 bluetoothctl power on >/dev/null 2>&1; timeout 8 bluetoothctl --timeout 6 scan on >/dev/null 2>&1; bluetoothctl devices; echo ---; bluetoothctl devices Connected"]
        else if (pageName === "sound") lister.command = ["veloguard-sound", "list", "--json"]
        else return
        status = pageName === "bt" ? "Looking for devices…" : "Looking…"
        lister.running = true
    }

    function bars(signal) { return signal > 75 ? 0xF0928 : signal > 50 ? 0xF0925 : signal > 25 ? 0xF0922 : 0xF091F }

    function parseRows(kind, lines) {
        const r = []
        if (kind === "wifi") {
            const seen = {}
            for (const l of lines) {
                // nmcli -t escapes ':' inside fields as '\:'
                const f = l.replace(/\\:/g, "\u0001").split(":").map(x => x.replace(/\u0001/g, ":"))
                if (f.length < 4 || f[1] === "" || seen[f[1]]) continue
                seen[f[1]] = true
                r.push({ label: f[1], value: f[1], on: f[0] === "*", secured: f[3] !== "", code: bars(parseInt(f[2]) || 0), extra: f[0] === "*" ? "connected" : f[3] !== "" ? icon(0xF033E) : "open" })
            }
            r.sort((a, b) => (b.on ? 1 : 0) - (a.on ? 1 : 0))
        } else if (kind === "bt") {
            const sep = lines.indexOf("---")
            const all = sep >= 0 ? lines.slice(0, sep) : lines
            const conn = sep >= 0 ? lines.slice(sep + 1).map(l => l.split(" ")[1]) : []
            for (const l of all) {
                const m = l.match(/^Device ([0-9A-F:]{17}) (.*)$/)
                if (!m) continue
                const on = conn.indexOf(m[1]) >= 0
                r.push({ label: m[2], value: m[1], on: on, code: 0xF00AF, extra: on ? "connected" : "OK pairs it" })
            }
        } else if (kind === "sound") {
            for (const o of readJson(lines[0]) || [])
                r.push({ label: o.name, value: o.id, on: o.active, code: soundCode(o.kind), extra: o.active ? "playing here" : "" })
        }
        return r
    }
    function readJson(text) { try { return JSON.parse(text) } catch (e) { return null } }

    // --- where the sound plays ----------------------------------------------------
    // The device connected last gets it (veloguard-sound watch, a user service);
    // its state file says so, and the note below shows it over whatever is playing.
    function soundCode(kind) {
        return ({ laptop: 0xF0322, computer: 0xF07C0, headphones: 0xF02CB, headset: 0xF02CE, buds: 0xF184F, tv: 0xF0502, usb: 0xF0553 })[kind] || 0xF04C3
    }
    FileView {
        property real at: -1
        path: Quickshell.env("XDG_RUNTIME_DIR") + "/veloguard/sound.json"
        watchChanges: true
        printErrors: false               // not there before the sound server's first start
        onFileChanged: reload()
        onLoaded: {
            const s = root.readJson(text())
            if (!s) return
            const on = s.outputs.find(o => o.active)
            if (at >= 0 && s.at !== at && s.why && on && root.pageName !== "sound") {
                moved.name = on.name; moved.kind = on.kind
                moved.news = s.why === "gone" ? s.what + " is off. The sound plays here now" : "The sound plays here now"
                movedTimer.restart()
            }
            at = s.at
            if (root.pageName === "sound" && !actor.running && !lister.running) root.refresh(true)
        }
    }
    readonly property var powerRows: [
        { label: "Sleep", value: "suspend", code: 0xF04B2, extra: "", on: false },
        { label: "Restart", value: "reboot", code: 0xF0709, extra: "", on: false },
        { label: "Turn off", value: "poweroff", code: 0xF0425, extra: "", on: false }
    ]

    // --- the on-screen keyboard's state (Wi-Fi passwords) ------------------------
    property string typed: ""
    property string forNetwork: ""
    property bool shift: false
    property bool reveal: false
    readonly property var keys: ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_", "!#$%&*+=?/"]
    readonly property var actions: [
        { code: 0xF0636, label: "shift" }, { code: 0xF1050, label: "space" }, { code: 0xF006E, label: "delete" },
        { code: 0xF0208, label: "show" }, { code: 0xF012C, label: "connect" }
    ]

    FloatingWindow {
        id: win
        title: "VeloGuard TV"
        color: root.night
        implicitWidth: 1920
        implicitHeight: 1080
        visible: true

        // the room: VeloGuard's aurora, washed in the focused thing's colour
        Image {
            anchors.fill: parent
            source: "file:///usr/share/veloguard/themes/aurora/background.jpg"
            fillMode: Image.PreserveAspectCrop
            asynchronous: true
            sourceSize.width: 1920
            opacity: status === Image.Ready ? 0.62 : 0
            Behavior on opacity { NumberAnimation { duration: 900 } }
        }
        Rectangle {
            anchors.fill: parent
            gradient: Gradient {
                GradientStop { position: 0.0; color: Qt.alpha(root.ambient, 0.30) }
                GradientStop { position: 0.45; color: Qt.alpha(root.ambient, 0.10) }
                GradientStop { position: 1.0; color: Qt.alpha(root.night, 0.90) }
            }
        }

        Item {
            anchors.fill: parent
            focus: true
            Keys.onPressed: event => root.onKey(event)

            ColumnLayout {
                anchors.fill: parent
                anchors.leftMargin: 84 * root.u
                anchors.rightMargin: 84 * root.u
                anchors.topMargin: 58 * root.u
                anchors.bottomMargin: 40 * root.u
                spacing: 34 * root.u

                // --- who, where, when
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 24 * root.u
                    Rectangle {
                        implicitWidth: 76 * root.u; implicitHeight: 76 * root.u; radius: 22 * root.u
                        gradient: Gradient {
                            orientation: Gradient.Horizontal
                            GradientStop { position: 0.0; color: root.blue }
                            GradientStop { position: 0.75; color: root.cyan }
                            GradientStop { position: 1.0; color: root.orange }
                        }
                        Text { anchors.centerIn: parent; text: root.icon(0xF0483); font.family: root.iconFont; font.pixelSize: 44 * root.u; color: root.night }
                    }
                    ColumnLayout {
                        spacing: 0
                        Text {
                            text: root.pageName === "home" ? root.greeting : ({ wifi: "Wi-Fi", keyboard: root.forNetwork, bt: "Bluetooth", sound: "Sound", power: "Power" })[root.pageName]
                            color: root.fg; font.pixelSize: 48 * root.u; font.weight: Font.Black
                        }
                        Text {
                            text: root.pageName === "home" ? Qt.formatDate(root.now, "dddd, d MMMM") : ({ wifi: "choose a network", keyboard: "its password", bt: "remotes, controllers, headphones", sound: "where it plays", power: "what should it do?" })[root.pageName]
                            color: root.muted; font.pixelSize: 25 * root.u
                        }
                    }
                    Item { Layout.fillWidth: true }
                    Text {
                        visible: !net.up && net.misses > 1
                        text: root.icon(0xF05AA); font.family: root.iconFont; font.pixelSize: 40 * root.u; color: root.amber
                    }
                    Text { text: Qt.formatTime(root.now, "HH:mm"); color: root.fg; font.pixelSize: 72 * root.u; font.weight: Font.Bold }
                }

                // --- the apps
                RowLayout {
                    visible: root.pageName === "home"
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    spacing: 30 * root.u
                    Repeater {
                        model: root.apps
                        delegate: Item {
                            id: card
                            required property var modelData
                            required property int index
                            readonly property bool hi: root.pageName === "home" && root.row === 0 && root.cols[0] === index
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            Layout.preferredWidth: 1     // equal shares
                            z: hi ? 2 : 1
                            scale: hi ? 1.03 : 1.0
                            Behavior on scale { NumberAnimation { duration: 190; easing.type: Easing.OutBack } }
                            RectangularShadow {
                                anchors.fill: face; radius: face.radius; blur: 70 * root.u; spread: 2 * root.u
                                color: Qt.alpha(card.modelData.tint, card.hi ? 0.55 : 0.0)
                                Behavior on color { ColorAnimation { duration: 240 } }
                            }
                            Rectangle {
                                id: face
                                anchors.fill: parent
                                radius: 34 * root.u
                                border.width: card.hi ? 5 * root.u : 1
                                border.color: card.hi ? card.modelData.tint : "#22ffffff"
                                gradient: Gradient {
                                    GradientStop { position: 0.0; color: Qt.tint(root.glassHi, Qt.alpha(card.modelData.tint, card.hi ? 0.42 : 0.16)) }
                                    GradientStop { position: 1.0; color: root.glass }
                                }
                                // icon, name and line each in a box of its own height:
                                // every card's text sits on the same lines
                                Column {
                                    anchors.centerIn: parent
                                    width: parent.width - 40 * root.u
                                    Item {
                                        width: parent.width; height: 220 * root.u
                                        Text {
                                            anchors.centerIn: parent
                                            text: root.icon(card.modelData.code); font.family: root.iconFont; font.pixelSize: 168 * root.u
                                            color: card.hi ? "#ffffff" : card.modelData.tint
                                            Behavior on color { ColorAnimation { duration: 200 } }
                                        }
                                    }
                                    Text { width: parent.width; height: 66 * root.u; horizontalAlignment: Text.AlignHCenter; verticalAlignment: Text.AlignVCenter; text: card.modelData.name; color: root.fg; font.pixelSize: 46 * root.u; font.weight: Font.Bold }
                                    Text { width: parent.width; height: 40 * root.u; horizontalAlignment: Text.AlignHCenter; verticalAlignment: Text.AlignVCenter; text: card.modelData.sub; color: root.muted; font.pixelSize: 25 * root.u; elide: Text.ElideRight }
                                }
                            }
                            MouseArea { anchors.fill: parent; onClicked: { root.row = 0; root.cols = [card.index, root.cols[1]]; root.openFocused() } }
                        }
                    }
                }

                // --- the machine
                RowLayout {
                    visible: root.pageName === "home"
                    Layout.fillWidth: true
                    spacing: 20 * root.u
                    Repeater {
                        model: root.system
                        delegate: Rectangle {
                            id: chip
                            required property var modelData
                            required property int index
                            readonly property bool hi: root.pageName === "home" && root.row === 1 && root.cols[1] === index
                            Layout.fillWidth: true
                            Layout.preferredWidth: 1
                            implicitHeight: 128 * root.u
                            radius: 26 * root.u
                            z: hi ? 2 : 1
                            scale: hi ? 1.05 : 1.0
                            Behavior on scale { NumberAnimation { duration: 170; easing.type: Easing.OutBack } }
                            color: hi ? Qt.tint(root.glassHi, Qt.alpha(modelData.tint, 0.40)) : root.glass
                            Behavior on color { ColorAnimation { duration: 180 } }
                            border.width: hi ? 4 * root.u : 1
                            border.color: hi ? modelData.tint : "#1effffff"
                            Row {
                                anchors.verticalCenter: parent.verticalCenter
                                anchors.left: parent.left; anchors.leftMargin: 26 * root.u
                                spacing: 20 * root.u
                                Item {
                                    width: 56 * root.u; height: 64 * root.u
                                    Text { anchors.centerIn: parent; text: root.icon(chip.modelData.code); font.family: root.iconFont; font.pixelSize: 50 * root.u; color: chip.hi ? "#ffffff" : chip.modelData.tint }
                                }
                                Column {
                                    anchors.verticalCenter: parent.verticalCenter
                                    width: chip.width - 128 * root.u
                                    Text { width: parent.width; text: chip.modelData.name; color: root.fg; font.pixelSize: 30 * root.u; font.weight: Font.Bold; elide: Text.ElideRight }
                                    Text { width: parent.width; text: chip.modelData.sub; color: chip.modelData.page === "wifi" && !net.up && net.misses > 1 ? root.amber : root.muted; font.pixelSize: 21 * root.u; elide: Text.ElideRight }
                                }
                            }
                            MouseArea { anchors.fill: parent; onClicked: { root.row = 1; root.cols = [root.cols[0], chip.index]; root.openFocused() } }
                        }
                    }
                }

                // --- a list page (Wi-Fi, Bluetooth, Sound) and Power
                ListView {
                    id: list
                    visible: ["wifi", "bt", "sound", "power"].indexOf(root.pageName) >= 0
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    spacing: 14 * root.u
                    clip: true
                    highlightMoveDuration: 160
                    model: root.pageName === "power" ? root.powerRows : root.rows
                    function reset() { currentIndex = 0 }
                    delegate: Rectangle {
                        id: item
                        required property var modelData
                        required property int index
                        readonly property bool hi: list.currentIndex === index
                        width: list.width
                        height: 98 * root.u
                        radius: 24 * root.u
                        color: hi ? Qt.tint(root.glassHi, Qt.alpha(root.ambient, 0.36)) : root.glass
                        Behavior on color { ColorAnimation { duration: 140 } }
                        border.width: hi ? 4 * root.u : 1
                        border.color: hi ? root.ambient : "#1effffff"
                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: 34 * root.u
                            anchors.rightMargin: 34 * root.u
                            spacing: 26 * root.u
                            Text { text: root.icon(item.modelData.code); font.family: root.iconFont; font.pixelSize: 42 * root.u; color: item.modelData.on ? root.cyan : root.fg; Layout.preferredWidth: 54 * root.u }
                            Text { text: item.modelData.label; color: root.fg; font.pixelSize: 35 * root.u; font.weight: item.modelData.on ? Font.Bold : Font.Normal; Layout.fillWidth: true; elide: Text.ElideRight }
                            Text { text: item.modelData.extra || ""; font.family: item.modelData.secured && !item.modelData.on ? root.iconFont : win.font_; color: item.modelData.on ? root.cyan : root.muted; font.pixelSize: 27 * root.u }
                        }
                    }
                }

                // --- the on-screen keyboard
                ColumnLayout {
                    id: kb
                    visible: root.pageName === "keyboard"
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    spacing: 14 * root.u
                    property int row: 0
                    property int col: 0
                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: 96 * root.u
                        radius: 24 * root.u
                        color: root.glass
                        border.width: 2; border.color: Qt.alpha(root.cyan, 0.6)
                        Text {
                            anchors.centerIn: parent
                            text: !root.typed.length ? "arrows and OK to type" : root.reveal ? root.typed : "•".repeat(root.typed.length)
                            color: root.typed.length ? root.fg : root.muted; font.pixelSize: 38 * root.u
                        }
                    }
                    Repeater {
                        model: root.keys.length + 1
                        delegate: RowLayout {
                            id: keyRow
                            required property int index
                            readonly property bool letters: index < root.keys.length
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            spacing: 12 * root.u
                            Repeater {
                                model: keyRow.letters ? root.keys[keyRow.index].length : root.actions.length
                                delegate: Rectangle {
                                    id: key
                                    required property int index
                                    readonly property bool hi: kb.row === keyRow.index && kb.col === index
                                    readonly property var act: keyRow.letters ? null : root.actions[index]
                                    readonly property bool lit: act !== null && ((act.label === "shift" && root.shift) || (act.label === "show" && root.reveal))
                                    Layout.fillWidth: true
                                    Layout.fillHeight: true
                                    Layout.preferredWidth: 1
                                    radius: 18 * root.u
                                    color: hi ? root.cyan : lit ? Qt.alpha(root.blue, 0.55) : root.glass
                                    border.width: 1; border.color: "#1effffff"
                                    Row {
                                        anchors.centerIn: parent
                                        spacing: 14 * root.u
                                        Text {
                                            visible: key.act !== null
                                            text: key.act ? root.icon(key.act.code) : ""
                                            font.family: root.iconFont; font.pixelSize: 32 * root.u; color: key.hi ? root.night : root.fg
                                        }
                                        Text {
                                            text: key.act ? key.act.label : root.shift ? root.keys[keyRow.index][key.index].toUpperCase() : root.keys[keyRow.index][key.index]
                                            color: key.hi ? root.night : root.fg; font.pixelSize: 32 * root.u; font.weight: Font.Bold
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // --- what the remote does here
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 30 * root.u
                    Text {
                        visible: text.length > 0
                        text: root.result || root.status
                        color: !root.result ? root.fg : root.failed ? root.amber : root.cyan
                        font.pixelSize: 28 * root.u; font.weight: Font.Bold
                    }
                    Repeater {
                        model: root.pageName === "home" ? [["◀ ▶ ▲ ▼", "move"], ["OK", "open"], ["Home", "close an app"]]
                             : [["▲ ▼", "move"], ["OK", "choose"], ["Back", "return"]]
                        delegate: Row {
                            id: hint
                            required property var modelData
                            spacing: 12 * root.u
                            Rectangle {
                                implicitWidth: cap.implicitWidth + 24 * root.u; implicitHeight: 38 * root.u; radius: 11 * root.u
                                color: "#1fffffff"
                                Text { id: cap; anchors.centerIn: parent; text: hint.modelData[0]; color: root.fg; font.pixelSize: 20 * root.u; font.weight: Font.Bold }
                            }
                            Text { anchors.verticalCenter: parent.verticalCenter; text: hint.modelData[1]; color: root.muted; font.pixelSize: 23 * root.u }
                        }
                    }
                    Item { Layout.fillWidth: true }
                }
            }
        }
        // the default text font, for a line that is sometimes an icon
        readonly property string font_: Qt.application.font.family
    }

    // --- the volume, over whatever is playing ----------------------------------------
    Timer { id: osdTimer; interval: 1700 }
    PanelWindow {
        id: osd
        property int percent: 0
        property bool muted: false
        visible: osdTimer.running
        color: "transparent"
        exclusionMode: ExclusionMode.Ignore
        WlrLayershell.layer: WlrLayer.Overlay
        WlrLayershell.namespace: "veloguard-tv-osd"
        WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
        mask: Region {}
        anchors.bottom: true
        margins.bottom: Math.round(90 * root.u)
        implicitWidth: Math.round(620 * root.u)
        implicitHeight: Math.round(104 * root.u)
        Rectangle {
            anchors.fill: parent
            radius: height / 2
            color: "#f80a1022"
            border.width: 1; border.color: "#33ffffff"
            Row {
                anchors.verticalCenter: parent.verticalCenter
                anchors.left: parent.left; anchors.leftMargin: 38 * root.u
                spacing: 26 * root.u
                Text { anchors.verticalCenter: parent.verticalCenter; width: 50 * root.u; text: root.icon(osd.muted ? 0xF0581 : 0xF057E); font.family: root.iconFont; font.pixelSize: 44 * root.u; color: osd.muted ? root.amber : root.fg }
                Rectangle {
                    anchors.verticalCenter: parent.verticalCenter
                    width: 350 * root.u; height: 14 * root.u; radius: height / 2; color: "#33ffffff"
                    Rectangle {
                        height: parent.height; radius: height / 2
                        width: Math.max(height, parent.width * Math.min(100, osd.percent) / 100)
                        opacity: osd.muted ? 0.35 : 1
                        gradient: Gradient {
                            orientation: Gradient.Horizontal
                            GradientStop { position: 0.0; color: root.blue }
                            GradientStop { position: 1.0; color: root.cyan }
                        }
                        Behavior on width { NumberAnimation { duration: 120 } }
                    }
                }
                Text { anchors.verticalCenter: parent.verticalCenter; text: osd.muted ? "off" : osd.percent; color: root.fg; font.pixelSize: 34 * root.u; font.weight: Font.Bold }
            }
        }
    }

    // --- the sound moved to another device ---------------------------------------------
    Timer { id: movedTimer; interval: 5000 }
    PanelWindow {
        id: moved
        property string name: ""
        property string kind: ""
        property string news: ""
        visible: movedTimer.running && !osdTimer.running
        color: "transparent"
        exclusionMode: ExclusionMode.Ignore
        WlrLayershell.layer: WlrLayer.Overlay
        WlrLayershell.namespace: "veloguard-tv-osd"
        WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
        mask: Region {}
        anchors.bottom: true
        margins.bottom: Math.round(90 * root.u)
        implicitWidth: Math.round(Math.max(620 * root.u, 214 * root.u + Math.max(movedName.implicitWidth, movedNews.implicitWidth)))
        implicitHeight: Math.round(150 * root.u)
        Rectangle {
            anchors.fill: parent
            radius: height / 2
            color: "#f80a1022"
            border.width: 1; border.color: "#33ffffff"
            Row {
                anchors.verticalCenter: parent.verticalCenter
                anchors.left: parent.left; anchors.leftMargin: 24 * root.u
                spacing: 32 * root.u
                Rectangle {
                    width: 102 * root.u; height: width; radius: width / 2
                    gradient: Gradient {
                        orientation: Gradient.Horizontal
                        GradientStop { position: 0.0; color: root.blue }
                        GradientStop { position: 1.0; color: root.cyan }
                    }
                    Text { anchors.centerIn: parent; text: root.icon(root.soundCode(moved.kind)); font.family: root.iconFont; font.pixelSize: 54 * root.u; color: root.night }
                }
                Column {
                    anchors.verticalCenter: parent.verticalCenter
                    spacing: 4 * root.u
                    Text { id: movedName; text: moved.name; textFormat: Text.PlainText; color: root.fg; font.pixelSize: 38 * root.u; font.weight: Font.Bold }
                    Text { id: movedNews; text: moved.news; textFormat: Text.PlainText; color: root.muted; font.pixelSize: 26 * root.u }
                }
            }
        }
    }

    // --- the remote --------------------------------------------------------------------
    function openFocused() {
        const t = focused
        if (!t) return
        if (t.page) { pageName = t.page; status = ""; if (t.page === "power") list.reset(); else refresh(); return }
        run(t.cmd)
    }

    function choose() {
        const it = list.model[list.currentIndex]
        if (!it) { if (pageName === "bt" || pageName === "wifi") refresh(); return }
        if (pageName === "power") { run(["systemctl", it.value]); return }
        if (pageName === "wifi") {
            forNetwork = it.value
            if (it.secured) act(["veloguard-tv-wifi", "up", it.value], "", true)
            else act(["veloguard-tv-wifi", "open", it.value])
            return
        }
        if (pageName === "bt") {
            act(["sh", "-c", 'bluetoothctl pair "$1" >/dev/null 2>&1; bluetoothctl trust "$1" >/dev/null && bluetoothctl connect "$1"', "bt", it.value])
            return
        }
        if (pageName === "sound") act(["veloguard-sound", "use", it.value])
    }

    function typeKey() {
        if (kb.row < keys.length) { const c = keys[kb.row][kb.col]; typed += shift ? c.toUpperCase() : c; return }
        const a = actions[kb.col].label
        if (a === "shift") shift = !shift
        else if (a === "space") typed += " "
        else if (a === "delete") typed = typed.slice(0, -1)
        else if (a === "show") reveal = !reveal
        else if (a === "connect" && typed.length) {
            const secret = typed
            typed = ""; reveal = false
            pageName = "wifi"
            act(["veloguard-tv-wifi", "join", forNetwork], secret)
        }
    }

    // the same place in a row of another length (the letters are ten wide, the actions five)
    function across(at, from, to) { return Math.min(to - 1, Math.floor((at + 0.5) * to / from)) }

    function onKey(e) {
        touched = true
        result = ""
        const back = e.key === Qt.Key_Escape || e.key === Qt.Key_Back || e.key === Qt.Key_Backspace
        const ok = e.key === Qt.Key_Return || e.key === Qt.Key_Enter || e.key === Qt.Key_Select || e.key === Qt.Key_Space
        e.accepted = true
        if (pageName === "home") {
            const n = row === 0 ? apps.length : system.length
            const c = cols.slice()
            if (e.key === Qt.Key_Right) { c[row] = Math.min(n - 1, c[row] + 1); cols = c }
            else if (e.key === Qt.Key_Left) { c[row] = Math.max(0, c[row] - 1); cols = c }
            // up and down lead to what's above and below: four cards, five tiles
            else if (e.key === Qt.Key_Down && row === 0) { c[1] = across(c[0], apps.length, system.length); cols = c; row = 1 }
            else if (e.key === Qt.Key_Up && row === 1 && apps.length) { c[0] = across(c[1], system.length, apps.length); cols = c; row = 0 }
            else if (ok) openFocused()
            return
        }
        if (pageName === "keyboard") {
            const len = r => r < keys.length ? keys[r].length : actions.length
            const cross = (from, to) => across(kb.col, len(from), len(to))
            if (back) { typed = ""; reveal = false; pageName = "wifi"; refresh(); return }
            if (e.key === Qt.Key_Right) kb.col = Math.min(len(kb.row) - 1, kb.col + 1)
            else if (e.key === Qt.Key_Left) kb.col = Math.max(0, kb.col - 1)
            else if (e.key === Qt.Key_Down && kb.row < keys.length) { const to = kb.row + 1; kb.col = cross(kb.row, to); kb.row = to }
            else if (e.key === Qt.Key_Up && kb.row > 0) { const to = kb.row - 1; kb.col = cross(kb.row, to); kb.row = to }
            else if (ok) typeKey()
            return
        }
        if (back) { pageName = "home"; status = ""; return }
        if (e.key === Qt.Key_Down) list.currentIndex = Math.min(list.count - 1, list.currentIndex + 1)
        else if (e.key === Qt.Key_Up) list.currentIndex = Math.max(0, list.currentIndex - 1)
        else if (ok) choose()
    }
}
