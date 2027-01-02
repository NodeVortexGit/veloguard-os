// VeloGuardOS — the quick panel's Wi-Fi page: the networks in range, kept up to
// date while it's open, and connecting to them (through veloguard-tv-wifi).
import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Networking
import "rows.js" as Rows

Scope {
    id: w
    required property var shell

    readonly property bool live: shell.open && shell.page === "wifi"
    readonly property var radios: Networking.devices.values.filter(d => d.type === DeviceType.Wifi)
    readonly property bool there: radios.length > 0
    readonly property bool on: Networking.wifiEnabled
    readonly property string network: {
        for (const radio of radios) {
            const n = radio.networks.values.find(x => x.connected)
            if (n) return n.name
        }
        return ""
    }
    function toggle() { Networking.wifiEnabled = !Networking.wifiEnabled }

    property var rows: []
    property var pinned: []
    property string openKey: ""             // the unfolded row: a network's name
    property string openFold: ""
    property var problems: ({})             // name → what went wrong
    property var attempt: null              // the newest helper; older ones finish unheard
    property var trusted: []
    readonly property bool connecting: attempt !== null
        || radios.some(r => r.networks.values.some(n => n.state === ConnectionState.Connecting))

    onLiveChanged: {
        if (live) {
            look()
            Qt.callLater(w.look)            // the scanner has switched the networks on by then
            trust.reload()
        } else {
            rows = []; pinned = []; problems = {}
            openKey = ""; openFold = ""
        }
    }
    onOnChanged: look()
    onRadiosChanged: look()
    Timer { interval: 1000; running: w.live; repeat: true; onTriggered: w.look() }

    Instantiator {
        model: Networking.devices
        delegate: Binding {
            required property var modelData
            target: modelData.type === DeviceType.Wifi ? modelData : null
            property: "scannerEnabled"
            value: w.live
        }
    }
    // Quickshell itself only scans every 10 s
    Process { id: rescan; command: ["nmcli", "-t", "device", "wifi", "rescan"] }
    Timer {
        interval: 4000; repeat: true; triggeredOnStart: true
        running: w.live && w.on && !w.connecting
        onTriggered: if (!rescan.running) rescan.running = true
    }

    // (read at each opening: its directory can't be watched by everyone)
    FileView {
        id: trust
        path: "/var/lib/veloguard/trusted-ssids"
        printErrors: false
        onLoaded: { w.trusted = text().split("\n"); w.look() }
        onLoadFailed: w.trusted = []
    }

    // ── the rows ────────────────────────────────────────────────────────
    // by name; of two radios' the connected one, else the stronger
    function inRange() {
        const best = new Map()
        for (const radio of radios) {
            for (const n of radio.networks.values) {
                if (!n.name || !(n.signalStrength > 0 || n.connected || n.state === ConnectionState.Connecting)) continue
                const b = best.get(n.name)
                if (!b || (n.connected !== b.connected ? n.connected : n.signalStrength > b.signalStrength)) best.set(n.name, n)
            }
        }
        return best
    }
    function isOpen(n) { return n.security === WifiSecurityType.Open || n.security === WifiSecurityType.Owe }
    function needsUser(n) {
        return [WifiSecurityType.Wpa2Eap, WifiSecurityType.WpaEap, WifiSecurityType.Wpa3SuiteB192,
                WifiSecurityType.DynamicWep, WifiSecurityType.Leap].indexOf(n.security) >= 0
    }
    function noteFor(n, busy) {
        const trust = trusted.indexOf(n.name) >= 0 ? ", trusted" : ""
        if (busy) return "Connecting…"
        if (n.connected) {
            const c = Networking.connectivity
            if (c === NetworkConnectivity.Portal) return "Connected, but it wants you to sign in"
            if (c === NetworkConnectivity.Limited || c === NetworkConnectivity.None) return "Connected, no internet"
            return "Connected" + trust
        }
        if (n.known) return "Saved" + trust
        if (isOpen(n)) return "No password"
        return needsUser(n) ? "Needs a user name" : ""
    }
    function look() {
        if (!live) return
        const found = []
        for (const n of inRange().values()) {
            const name = n.name
            const busy = (attempt !== null && attempt.name === name) || n.state === ConnectionState.Connecting
            if (n.connected && !busy) delete problems[name]
            const step = n.signalStrength > 0.75 ? 3 : n.signalStrength > 0.5 ? 2 : n.signalStrength > 0.25 ? 1 : 0
            const problem = problems[name] || ""
            const open = openKey === name
            found.push({
                rank: n.connected ? 0 : busy ? 1 : n.known ? 2 : 3,
                step: step,
                row: { key: name, heading: false, icon: ["󰤟", "󰤢", "󰤥", "󰤨"][step], name: name,
                       note: problem || noteFor(n, busy), bad: problem !== "", on: n.connected, busy: busy,
                       mark: !isOpen(n) && !n.known ? "󰌾" : "", percent: -1,
                       fold: open ? openFold : "", actions: open && openFold === "actions" ? actionsFor(n) : [], code: "", gone: false }
            })
        }
        found.sort((a, b) => a.rank - b.rank || b.step - a.step || a.row.name.localeCompare(b.row.name))
        // (a vanished row that was folded since mustn't stay unfolded)
        rows = Rows.settle(rows, found.map(f => f.row), pinned)
            .map(r => r.gone && r.fold && r.key !== openKey ? Object.assign({}, r, { fold: "" }) : r)
    }

    // ── what the rows do ────────────────────────────────────────────────
    function unfold(name, fold) {
        openKey = name; openFold = fold
        look()
    }
    function fold() { unfold("", "") }
    function actionsFor(n) {
        return [n.connected ? { id: "disconnect", label: "Disconnect" } : { id: "connect", label: "Connect" },
                { id: "forget", label: "Forget" }]
    }
    function picked(row) {
        if (openKey === row.key) return fold()
        const n = inRange().get(row.key)
        if (!n || row.busy) return
        if (n.connected) unfold(row.key, "actions")
        else if (n.known) connectSaved(n)
        else if (isOpen(n)) { fold(); run("open", row.key) }
        else if (needsUser(n)) { problems[row.key] = "Set this one up in Network settings"; fold() }
        else unfold(row.key, "password")
    }
    function more(row) {
        if (openKey === row.key) return fold()
        const n = inRange().get(row.key)
        if (n && (n.connected || n.known)) unfold(row.key, "actions")
    }
    function acted(row, id) {
        const n = inRange().get(row.key)
        openKey = ""; openFold = ""
        if (n) {
            if (id === "connect") return connectSaved(n)
            delete problems[row.key]
            if (id === "disconnect") n.disconnect()
            else if (id === "forget") n.forget()
        }
        look()
    }

    // ── connecting ──────────────────────────────────────────────────────
    function connectSaved(n) {
        let uuid = "", newest = -1
        for (const profile of n.nmSettings) {
            const connection = profile.read().connection
            const used = Number(connection && connection.timestamp || 0)
            if (used > newest) { newest = used; uuid = profile.uuid }
        }
        openKey = ""; openFold = ""
        run("up", n.name, uuid)
    }
    function run(verb, name, uuid, password) {
        const command = ["veloguard-tv-wifi", verb, name]
        if (uuid) command.push(uuid)
        delete problems[name]
        attempt = helper.createObject(w, { command: command, name: name, verb: verb,
                                           secret: password || "", stdinEnabled: verb === "join" })
        attempt.running = true
        look()
    }
    Component {
        id: helper
        Process {
            id: p
            property string name
            property string verb
            property string secret          // on its input only, never on the command line
            property bool over: false
            stdout: StdioCollector { id: said }
            onStarted: if (verb === "join") { write(secret + "\n"); secret = "" }
            onExited: code => w.ended(p, code, said.text)
            // (a program that can't be started never exits)
            onRunningChanged: if (!running && !over) w.ended(p, 127, "")
        }
    }
    function ended(p, code, output) {
        if (p.over) return
        p.over = true
        p.destroy()
        if (p !== attempt) return
        attempt = null
        const name = p.name
        const said = output.trim().split("\n").pop().trim()
        const reason = said || (code === 10 ? "It needs a password" : "That didn't work")
        if (!live) {
            notify(code === 0 ? "Connected to " + escaped(name) : "Couldn't connect to " + escaped(name) + ": " + reason)
            return
        }
        if (code === 0) {
            if (openKey === name) { openKey = ""; openFold = "" }
        } else {
            if (code !== 10 || said) problems[name] = reason
            // not over another row the user has unfolded since
            if ((code === 10 || p.verb === "join") && (openKey === "" || openKey === name)) { openKey = name; openFold = "password" }
        }
        look()
    }
    function escaped(text) { return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;") }
    function notify(text) { Quickshell.execDetached(["notify-send", "-a", "VeloGuard", "-u", "low", "Wi-Fi", text]) }

    function settings() {
        shell.close()
        shell.sh("alacritty -e nmtui")
    }

    property Component view: MenuPage {
        shell: w.shell
        title: "Wi-Fi"
        there: w.there
        on: w.on
        empty: !w.there ? "This computer has no Wi-Fi adapter"
             : !Networking.wifiHardwareEnabled ? "Wi-Fi is switched off by a key or a switch on this computer"
             : !w.on ? "Wi-Fi is off" : w.rows.length === 0 ? "Looking for networks…" : ""
        rows: w.rows
        settings: "Network settings"
        onPinnedChanged: w.pinned = pinned
        onSwitched: w.toggle()
        onSettingsWanted: w.settings()
        onPicked: row => w.picked(row)
        onMore: row => w.more(row)
        onActed: (row, id) => w.acted(row, id)
        onAnswered: (row, text) => w.run("join", row.key, "", text)
        onDismissed: w.fold()
        Component.onDestruction: w.pinned = []
    }
}
