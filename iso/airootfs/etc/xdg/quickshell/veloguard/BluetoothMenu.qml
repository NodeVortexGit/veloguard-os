// VeloGuardOS — the quick panel's Bluetooth page: your devices and those
// nearby, kept up to date while it's open; pairing and connecting happen here
// (through veloguard-bt-menu pair|connect).
import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Bluetooth
import "rows.js" as Rows

Scope {
    id: b
    required property var shell

    // (often two, built in and plugged in: switched together, and the first looks for devices)
    readonly property var adapters: Bluetooth.adapters.values.slice().sort((x, y) => x.adapterId < y.adapterId ? -1 : 1)
    readonly property var adapter: adapters.find(a => a.enabled) || adapters[0] || null
    readonly property bool there: adapter !== null
    readonly property bool on: adapter !== null && adapter.enabled
    readonly property bool live: shell.open && shell.page === "bluetooth"
    function toggle() {
        if (on) adapters.forEach(a => a.enabled = false)
        else unblock.running = true
    }
    Process { id: unblock; command: ["rfkill", "unblock", "bluetooth"]; onExited: b.adapters.forEach(a => a.enabled = true) }

    property var rows: []
    property var pinned: []
    property string openKey: ""             // the row with its actions unfolded: an address
    property var problems: ({})             // address → what went wrong
    property var seen: ({})                 // address → order of first sighting
    property int sightings: 0
    property var helper: null               // pairing or connecting; one at a time
    property string question: ""            // its open question: confirm | show | type
    property string code: ""
    property bool digits: false             // the code to type is a number

    // ── looking for devices ─────────────────────────────────────────────
    readonly property bool scan: live && on && helper === null
    property var asked: null                // the adapter we asked for it
    function discover() {
        const wanted = scan ? adapter : null
        if (asked && asked !== wanted) {
            // (even if it doesn't show yet: our start may still be on its way)
            if (asked.enabled) asked.discovering = false
            asked = null
        }
        if (wanted && !wanted.discovering) { wanted.discovering = true; asked = wanted }
    }
    onScanChanged: discover()

    onLiveChanged: {
        if (live) {
            look()
        } else {
            if (question !== "") cancel()
            rows = []; pinned = []; problems = {}
            openKey = ""
        }
    }
    // (loaded late, perhaps with its page already up)
    Component.onCompleted: if (live) { discover(); look() }
    onOnChanged: look()
    onAdapterChanged: { discover(); look() }
    Timer { interval: 1000; running: b.live; repeat: true; onTriggered: { b.discover(); b.look() } }

    // ── the rows ────────────────────────────────────────────────────────
    // one per address: yours from every adapter, the others from the one that's looking
    function devices() {
        const best = {}
        for (const a of adapters) {
            if (!a.enabled) continue
            for (const d of a.devices.values) {
                const rank = d.connected ? 3 : d.paired ? 2 : a === adapter ? 1 : 0
                if (rank > (best[d.address] ? best[d.address].rank : 0)) best[d.address] = { rank: rank, device: d }
            }
        }
        return Object.values(best).map(x => x.device)
    }
    function find(address) { return devices().find(d => d.address === address) }
    function nameOf(d) { return d.name || d.deviceName || d.address }
    function glyph(d) {
        const kind = d.icon
        if ((kind === "audio-headset" || kind === "audio-headphones") && /bud|pods|earphone/i.test(nameOf(d))) return "󱡏"
        return ({ "audio-headset": "󰋎", "audio-headphones": "󰋋", "audio-card": "󰓃", "multimedia-player": "󰓃",
                  "input-gaming": "󰊗", "input-keyboard": "󰌌", "input-mouse": "󰍽", "input-tablet": "󰓷", "phone": "󰄜",
                  "computer": "󰌢", "video-display": "󰔂", "camera-photo": "󰄀", "camera-video": "󰄀", "printer": "󰐪" })[kind] || "󰂯"
    }
    function label(key, text) {
        return { key: key, heading: true, icon: "", name: text, note: "", bad: false, on: false, busy: false,
                 mark: "", percent: -1, fold: "", actions: [], code: "", gone: false }
    }
    function device(d, mine) {
        const key = d.address
        const ours = helper !== null && helper.address === key
        const doing = (ours && helper.verb === "pair" && !d.paired) || d.pairing ? "Pairing…"
                    : ours || d.state === BluetoothDeviceState.Connecting ? "Connecting…"
                    : d.state === BluetoothDeviceState.Disconnecting ? "Disconnecting…" : ""
        if (d.connected && !ours) delete problems[key]
        const problem = problems[key] || ""
        const fold = ours && question !== "" ? question : openKey === key ? "actions" : ""
        return { key: key, heading: false, icon: glyph(d), name: nameOf(d),
                 note: problem || doing || (!mine ? "" : d.connected ? "Connected" : "Not connected"),
                 bad: problem !== "", on: d.connected, busy: doing !== "", mark: "",
                 percent: d.connected && d.batteryAvailable ? Math.round(d.battery * 100) : -1,
                 fold: fold, actions: fold === "actions" ? actionsFor(d) : [], code: ours ? code : "", gone: false,
                 ask: fold !== "type" ? "" : digits ? "Type the code the device shows." : "Type the device's code. Often it's 0000 or 1234." }
    }
    function look() {
        if (!live) return
        const mine = [], near = []
        for (const d of devices()) {
            if (d.paired || d.connected) mine.push(d)
            else if (!d.blocked && d.deviceName) {
                if (seen[d.address] === undefined) seen[d.address] = sightings++
                near.push(d)
            }
        }
        mine.sort((x, y) => y.connected - x.connected || nameOf(x).localeCompare(nameOf(y)))
        near.sort((x, y) => !!y.icon - !!x.icon || seen[x.address] - seen[y.address])
        const fresh = mine.map(d => device(d, true))
        // (nobody is looking while one of them is being paired)
        if (near.length || !helper) fresh.push(label("nearby", "Nearby"))
        if (near.length) near.forEach(d => fresh.push(device(d, false)))
        else if (!helper) fresh.push(label("looking", "Looking for devices. Put yours in pairing mode."))
        // (a vanished row that was folded since mustn't stay unfolded)
        rows = Rows.settle(rows, fresh, pinned)
            .map(r => r.gone && r.fold && r.key !== openKey && !(helper && helper.address === r.key && question !== "")
                      ? Object.assign({}, r, { fold: "" }) : r)
    }

    // ── what the rows do ────────────────────────────────────────────────
    function unfold(address) {
        openKey = address
        look()
    }
    function fold() { unfold("") }
    function actionsFor(d) {
        return [d.connected ? { id: "disconnect", label: "Disconnect" } : { id: "connect", label: "Connect" },
                { id: "forget", label: "Forget" }]
    }
    function picked(row) {
        if (helper) return
        if (openKey === row.key) return fold()
        const d = find(row.key)
        if (!d) return
        if (d.connected) unfold(row.key)
        else run(d.paired ? "connect" : "pair", d)
    }
    function more(row) {
        if (helper) return
        if (openKey === row.key) return fold()
        const d = find(row.key)
        if (d && (d.paired || d.connected)) unfold(row.key)
    }
    function acted(row, id) {
        const d = find(row.key)
        openKey = ""
        if (d && !helper) {
            if (id === "connect") return run("connect", d)
            delete problems[row.key]
            if (id === "disconnect") d.disconnect()
            else if (id === "forget") d.forget()
        }
        look()
    }
    function answer(row, text) {
        if (!helper || helper.address !== row.key || question === "") return
        const line = question === "type" && digits ? text.replace(/[^0-9]/g, "") : text
        if (line === "") return
        helper.write(line + "\n")
        question = ""
        look()
    }
    function dismissed(row) {
        if (helper && helper.address === row.key && question !== "") cancel()
        else fold()
    }

    // ── pairing and connecting ──────────────────────────────────────────
    function run(verb, d) {
        delete problems[d.address]
        openKey = ""; question = ""; code = ""
        helper = process.createObject(b, { command: ["veloguard-bt-menu", verb, d.dbusPath], verb: verb,
                                           address: d.address, name: nameOf(d) })
        discover()                          // stopped before it starts: connecting is flaky while scanning
        helper.running = true
        look()
    }
    function cancel() {
        const p = helper
        helper = null; question = ""
        p.running = false
        look()
    }
    Component {
        id: process
        Process {
            id: p
            property string verb
            property string address
            property string name
            property bool done: false
            property string failed
            property bool over: false
            stdinEnabled: true
            stdout: SplitParser { onRead: line => b.hear(p, line) }
            onExited: b.ended(p)
            // (a program that can't be started never exits)
            onRunningChanged: if (!running && !over) b.ended(p)
        }
    }
    function hear(p, line) {
        let m
        try { m = JSON.parse(line) } catch (e) { return }
        if (!m) return
        if (m.done) p.done = true
        else if (m.failed) p.failed = String(m.failed)
        if (p !== helper) return
        if (m.confirm !== undefined) { code = String(m.confirm); question = "confirm" }
        else if (m.show !== undefined) { code = String(m.show); question = "show" }
        else if (m.type !== undefined) { code = ""; digits = m.type === "number"; question = "type" }
        else if (m.idle) question = ""
        else return
        // asked with nobody there to answer
        if (!live && question !== "") {
            cancel()
            notify(failure(p, "Open the menu and try again"))
        } else look()
    }
    function ended(p) {
        if (p.over) return
        p.over = true
        p.destroy()
        if (p !== helper) return
        helper = null; question = ""
        const reason = p.done ? "" : p.failed || "That didn't work"
        if (!live) notify(reason === "" ? escaped(p.name) + " connected" : failure(p, reason))
        else if (reason !== "") problems[p.address] = reason
        look()
    }
    function failure(p, reason) {
        return (p.verb === "pair" ? "Couldn't pair with " : "Couldn't connect to ") + escaped(p.name) + ": " + reason
    }
    function escaped(text) { return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;") }
    // (--: a device's name can start with a dash)
    function notify(text) { Quickshell.execDetached(["notify-send", "-a", "VeloGuard", "-u", "low", "--", "Bluetooth", text]) }

    function settings() {
        shell.close()
        shell.sh("blueman-manager")
    }

    property Component view: MenuPage {
        shell: b.shell
        title: "Bluetooth"
        there: b.there
        on: b.on
        empty: !b.there ? "This computer has no Bluetooth adapter" : !b.on ? "Bluetooth is off" : ""
        rows: b.rows
        settings: "Bluetooth settings"
        onPinnedChanged: b.pinned = pinned
        onSwitched: b.toggle()
        onSettingsWanted: b.settings()
        onPicked: row => b.picked(row)
        onMore: row => b.more(row)
        onActed: (row, id) => b.acted(row, id)
        onAnswered: (row, text) => b.answer(row, text)
        onDismissed: row => b.dismissed(row)
        Component.onDestruction: b.pinned = []
    }
}
