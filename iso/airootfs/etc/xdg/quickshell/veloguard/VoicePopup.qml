// VeloGuardOS — "Hey Guard", Cortana-style: the voice pop-up (Quickshell).
//
// The card belongs to the bar, the way Cortana's belonged to the taskbar: say
// the wake phrase (or click the bar's Hey Guard button, next to the guard's
// shield) and it slides out from under the bar's edge — flush with it, at the
// bar's start, under those two buttons — and when it's done it slides back in.
// It never appears out of thin air and never fades into it: the window's edge
// is the bar's edge, so whatever of the card is still "in the bar" isn't
// drawn. A bar on the bottom (or a side) works the same way; `veloguard-bar
// anchor` says where the bar is. The halo listens (it follows your voice),
// thinks, then answers in a sentence or three — and says it, when the moment
// allows. The same card on every desktop that runs this shell: a layer on
// Hyprland, niri and COSMIC, an X11 panel on Xfce, a floating window on i3.
// (GNOME: the VeloGuard extension draws the same card, from its top bar.)
//
// It also walks you through Voice ID, Voice Match-style: say the phrase three
// times, then two short questions — after that only your voice wakes it (the
// quick panel's Voice ID tile, or `veloguard-voice setup`).
//
// Events come from the voice daemon through `veloguard-voice stream` (quiet
// while voice is off); the buttons answer with `veloguard-voice send …`.
//
//   qs -c veloguard ipc call voice ask      # listen now, no wake phrase
//   qs -c veloguard ipc call voice toggle   # the bar button: out, or back in
//   qs -c veloguard ipc call voice setup    # Voice ID
import QtQuick
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import Quickshell.Wayland
import Quickshell.I3

Scope {
    id: v
    required property var shell             // shell.qml's root: palette, desktop

    // Frost, and the bar's state colours
    readonly property color fg: shell.fg
    readonly property color muted: "#8a93b3"
    readonly property color accent: shell.accent
    readonly property color accent2: shell.accent2
    readonly property color good: "#7ee0a8"
    readonly property color warn: "#f2c66d"
    readonly property color bad: "#f26d7d"

    // what the daemon told us
    property bool online: false
    property bool starting: false
    property string wake: "hey guard"
    property bool voiceid: false
    property string brain: ""
    property int steps: 5

    // what the card shows: hidden | listening | thinking | answer | note |
    // error | off | starting | intro | voiceid | enroll | enrollfail | enrolled
    property string view: "hidden"
    readonly property bool shown: view !== "hidden"
    readonly property bool live: view === "listening" || view === "thinking" || view === "enroll"
    // the view the card shows: put away, the view is "hidden" at once, but the
    // card keeps its last face while it slides into the bar — it goes in as it
    // was, not emptied (and shrinking) on the way
    property string face: "hidden"
    onViewChanged: if (view !== "hidden") face = view
    property real level: 0
    property bool verified: false
    property bool speaking: false
    property string heard: ""
    property string answer: ""
    property string answerBrain: ""
    property string note: ""
    property string noteSub: ""
    property bool noteAsk: true
    property int step: 0
    property int stepsDone: 0
    property string prompt: ""
    property string retry: ""
    property bool flash: false
    property bool hovered: false
    property string pending: ""              // once Hey Guard is on: "ask" | "setup"
    property int asked: 0

    readonly property string phrase: wake.replace(/\b\w/g, c => c.toUpperCase())
    readonly property var hints: ["Is this network safe?", "What's my VPN status?", "Check my firewall",
                                  "What's using my network?", "Should I trust this Wi-Fi?"]

    IpcHandler {
        target: "voice"
        function ask(): void { v.ask() }
        function toggle(): void { v.toggle() }
        function setup(): void { v.setup() }
        function close(): void { v.dismiss() }
    }

    // ── where the bar is: the card hangs from it ────────────────────────
    // edge: the screen edge the bar is on. offset: where the card's window
    // starts, from that edge — past the bar on X11 and i3; on Wayland the
    // compositor already puts it past the bar's exclusive zone, so 0 (less a
    // floating bar's inner margin, plus the bar when it reserves no space).
    // start: how far along that edge the bar starts (a floating bar's margin).
    property string edge: "top"
    property int offset: 0
    property int start: 0
    readonly property bool vertical: edge === "left" || edge === "right"
    Process {
        id: probe
        command: ["veloguard-bar", "anchor"]
        running: true
        stdout: SplitParser { onRead: data => v.anchorTo(data) }
    }
    function anchorTo(line) {
        let a
        try { a = JSON.parse(line) } catch (e) { return }
        if (["top", "bottom", "left", "right"].indexOf(a.edge) < 0) return
        edge = a.edge; offset = a.offset | 0; start = a.start | 0
    }
    // looked up again each time the card is back in the bar (a bar moved, a
    // monitor came or went): never while it's out, so it can't jump
    function reprobe() { if (!probe.running) probe.running = true }
    // …and twice after the shell starts: at login the bar can dock after the
    // shell has measured it (polybar, xfce4-panel), and the first card would
    // hang where the bar wasn't yet
    Timer {
        id: settle
        property int n: 0
        interval: n === 0 ? 2000 : 8000
        running: n < 2
        repeat: true
        onTriggered: { if (!v.shown) v.reprobe(); n++ }
    }

    // ── the line to the daemon ──────────────────────────────────────────
    Process {
        id: stream
        command: ["veloguard-voice", "stream"]
        running: true
        stdout: SplitParser { onRead: data => v.event(data) }
        onRunningChanged: if (!running) { v.online = false; again.start() }
    }
    Timer { id: again; interval: 5000; onTriggered: stream.running = true }

    function send(cmd) {
        if (!online) return false
        Quickshell.execDetached(["veloguard-voice", "send", cmd])
        return true
    }
    function hide() { view = "hidden" }
    function dismiss() { send("close"); hide() }
    function ask() {
        if (send("listen")) return
        pending = "ask"; view = online ? "hidden" : "off"
    }
    // the card's ✕, and the bar button while the card is out
    function putAway() {
        if (view === "enroll") { send("cancel"); hide() }
        else if (live || view === "answer") dismiss()
        else { pending = ""; hide() }
    }
    function toggle() { if (shown) putAway(); else ask() }
    function setup() {
        if (online) { view = voiceid ? "voiceid" : "intro"; return }
        pending = "setup"; view = "off"
    }
    function turnOn() {
        starting = true; view = "starting"
        Quickshell.execDetached(["veloguard-voice", "on"])
    }
    function turnOff() { pending = ""; Quickshell.execDetached(["veloguard-voice", "off"]) }
    function startEnroll() {
        step = 0; stepsDone = 0; retry = ""; prompt = "Say “" + phrase + "”"
        if (send("enroll")) view = "enroll"
        else { pending = "setup"; view = "off" }
    }
    function forget() {
        send("forget"); voiceid = false
        note = "Your voiceprint is deleted"
        noteSub = "Any voice wakes VeloGuard again. Set Voice ID up any time from the quick panel."
        noteAsk = false; view = "note"
    }
    function openAgent() {
        hide()
        if (heard !== "") Quickshell.execDetached(["veloguard-agent", "ask", "--to", "default", "--text", heard])
        else Quickshell.execDetached(["veloguard-agent"])
    }

    function event(line) {
        let ev
        try { ev = JSON.parse(line) } catch (e) { return }
        const t = ev.type
        if (t === "level") { level = ev.v || 0; return }
        if (!(t === "state" && ev.state === "offline")) {
            if (!online) {
                online = true; starting = false
                if (pending === "ask") { pending = ""; send("listen") }
            }
        }
        if (t === "config") {
            wake = ev.wake || wake; voiceid = !!ev.voiceid; brain = ev.brain || ""; steps = ev.steps || 5
            if (pending === "setup") { pending = ""; view = voiceid ? "voiceid" : "intro" }
        } else if (t === "state") {
            onState(ev)
        } else if (t === "heard") {
            heard = ev.text || ""
        } else if (t === "answer") {
            answer = ev.text || ""; answerBrain = ev.brain || brain; speaking = false; view = "answer"
        } else if (t === "enroll") {
            onEnroll(ev)
        } else if (t === "enrolled") {
            stepsDone = steps; voiceid = true; view = "enrolled"
        }
    }
    function onState(ev) {
        const s = ev.state
        // a pop-up that just (re)connected hears the last state: only a live
        // one is shown — never an old answer
        if (ev.replay && s !== "listening" && s !== "thinking" && s !== "speaking") return
        if (s === "listening") {
            heard = ""; answer = ""; note = ""; speaking = false; level = 0
            verified = !!ev.verified; asked++; view = "listening"
        } else if (s === "thinking") {
            level = 0; view = "thinking"
        } else if (s === "speaking") {
            speaking = true; if (answer !== "") view = "answer"
        } else if (s === "answer") {
            speaking = false; if (answer !== "") view = "answer"
        } else if (s === "error") {
            note = ev.note || "Something went wrong."; view = "error"
        } else if (s === "idle") {
            if (ev.dismissed) hide()
            else if (ev.note) { note = ev.note; noteSub = "Say “" + phrase + "” and try again."; noteAsk = true; view = "note" }
            else if (live) hide()
        } else if (s === "offline") {
            online = false
            if (live || view === "answer") hide()
        }
    }
    function onEnroll(ev) {
        if (ev.of) steps = ev.of
        if (ev.status === "listening") {
            if (ev.step !== step) retry = ""
            step = ev.step; stepsDone = ev.step - 1; prompt = ev.prompt || prompt; level = 0; view = "enroll"
        } else if (ev.status === "ok") {
            stepsDone = ev.step; retry = ""; flash = true; flashOff.restart()
        } else if (ev.status === "retry") {
            retry = ev.msg || "Once more, please."
        } else if (ev.status === "timeout") {
            note = ev.msg || "Enrollment stopped."; view = "enrollfail"
        }
    }

    Timer { id: flashOff; interval: 650; onTriggered: v.flash = false }
    // results stay a while, then go — never while you're reading (hovered)
    // or while it's still talking
    Timer {
        interval: v.view === "answer" ? Math.max(9000, 4000 + v.answer.length * 75)
                : v.view === "note" ? 4500 : v.view === "enrolled" ? 9000
                : v.view === "error" || v.view === "enrollfail" ? 12000 : 45000
        running: v.shown && !v.live && !v.hovered && !v.speaking && v.view !== "starting"
        onTriggered: v.hide()
    }
    Timer {
        interval: 30000; running: v.view === "starting"
        onTriggered: {
            v.starting = false; v.pending = ""
            v.note = v.phrase + " didn't start. Is voice installed? sudo /opt/veloguard/provision/install-voice.sh"
            v.view = "error"
        }
    }

    // ── the card's window, in the form each desktop takes it ────────────
    // A see-through window whose edge is the bar's edge: the card slides out
    // of it across that edge, and only the card takes clicks (mask) and gets
    // blurred. It grows away from the bar as it fills.
    readonly property int winW: 412
    readonly property int winH: 600
    LazyLoader {
        active: v.shell.wayland
        PanelWindow {
            visible: wlCard.present
            anchors {
                top: v.edge !== "bottom"
                bottom: v.edge === "bottom"
                left: v.edge !== "right"
                right: v.edge === "right"
            }
            // Normal: placed past the other layers' exclusive zones — the
            // bar's — so its edge is the bar's edge
            exclusionMode: ExclusionMode.Normal
            exclusiveZone: 0
            margins {
                top: v.edge === "top" ? v.offset : v.vertical ? v.start : 0
                bottom: v.edge === "bottom" ? v.offset : 0
                left: v.edge === "left" ? v.offset : v.vertical ? 0 : v.start
                right: v.edge === "right" ? v.offset : 0
            }
            implicitWidth: v.winW
            implicitHeight: v.winH
            color: "transparent"
            WlrLayershell.namespace: "veloguard-voice"
            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.None    // talking, not typing: never steal the keyboard
            mask: Region { item: wlCard.hit }
            BackgroundEffect.blurRegion: Region { item: wlCard.glass }
            Card { id: wlCard; anchors.fill: parent }
        }
    }
    LazyLoader {
        // X11 panels (Xfce's) reserve their space with struts, which this
        // window doesn't see: it goes past the bar by its measured thickness
        active: !v.shell.wayland && !v.shell.onI3
        PanelWindow {
            visible: xCard.present
            anchors {
                top: v.edge !== "bottom"
                bottom: v.edge === "bottom"
                left: v.edge !== "right"
                right: v.edge === "right"
            }
            exclusionMode: ExclusionMode.Normal
            exclusiveZone: 0
            margins {
                top: v.edge === "top" ? v.offset : v.vertical ? v.start : 0
                bottom: v.edge === "bottom" ? v.offset : 0
                left: v.edge === "left" ? v.offset : v.vertical ? 0 : v.start
                right: v.edge === "right" ? v.offset : 0
            }
            implicitWidth: v.winW
            implicitHeight: v.winH
            color: "transparent"
            mask: Region { item: xCard.hit }
            Card { id: xCard; anchors.fill: parent }
        }
    }
    LazyLoader {
        // i3 makes every X11 panel a full-width bar: a floating window
        // instead (i3's rules: floating, no border, never focused), moved
        // against the bar on the focused output each time it shows
        active: !v.shell.wayland && v.shell.onI3
        FloatingWindow {
            id: i3win
            title: "VeloGuard voice"
            visible: i3Card.present
            implicitWidth: v.winW
            implicitHeight: v.winH
            minimumSize: Qt.size(v.winW, v.winH)
            maximumSize: Qt.size(v.winW, v.winH)
            color: "transparent"
            mask: Region { item: i3Card.hit }
            // Quickshell's i3 connection starts on first use: start it now,
            // so the outputs are known by the time the card first shows
            readonly property var output: I3.focusedMonitor
            // where it goes on output m: against the bar (polybar is a dock:
            // `veloguard-bar anchor` measured what it takes from the output)
            function spot(m) {
                const x = v.edge === "left" ? m.x + v.offset
                        : v.edge === "right" ? m.x + m.width - v.offset - v.winW : m.x + v.start
                const y = v.edge === "top" ? m.y + v.offset
                        : v.edge === "bottom" ? m.y + m.height - v.offset - v.winH : m.y + v.start
                return 'move absolute position ' + Math.round(x) + ' px ' + Math.round(y) + ' px'
            }
            // The i3 config's rules float it and keep focus off it — but a
            // config from before the pop-up existed (it's the person's own
            // file; upgrades never touch it) has none. So: remember who has
            // the keyboard, then float, place, and hand the keyboard back.
            onVisibleChanged: if (visible) { place.tries = 0; place.restart() }
            Timer {
                // twice: the second lands if i3 was still taking the window on
                id: place; interval: 40
                property int tries: 0
                onTriggered: {
                    const w = '[title="^VeloGuard voice$"] '
                    const m = I3.focusedMonitor
                    I3.dispatch(w + 'floating enable, border none, sticky enable' + (m ? ', ' + i3win.spot(m) : ''))
                    I3.dispatch('[con_mark="^_vg_typing$"] focus')
                    if (++tries < 2) restart()
                    else I3.dispatch('[con_mark="^_vg_typing$"] unmark _vg_typing')
                }
            }
            // …and again when i3 says it has the window (new) or has floated
            // it (the config's rule centres it there): those two tries alone
            // lost the race on a busy i3, and the card stayed centred on the
            // screen, nowhere near the bar
            I3IpcListener {
                subscriptions: ["window"]
                onIpcEvent: event => {
                    if (!i3win.visible)
                        return
                    let e
                    try { e = JSON.parse(event.data) } catch (x) { return }
                    if ((e.change === "new" || e.change === "floating") && e.container
                            && e.container.name === "VeloGuard voice") {
                        const m = I3.focusedMonitor
                        if (m)
                            I3.dispatch('[title="^VeloGuard voice$"] ' + i3win.spot(m))
                    }
                }
            }

            // before i3 sees the window: mark whoever is typing (then it maps)
            Card {
                id: i3Card; anchors.fill: parent; enterDelay: 120; mapDelay: 50
                onAboutToMap: I3.dispatch('mark --add _vg_typing')
            }
        }
    }

    // ── the card ────────────────────────────────────────────────────────
    component Card: Item {
        id: c
        property int enterDelay: 0
        property int mapDelay: 0                 // between aboutToMap() and the window showing
        signal aboutToMap()
        readonly property Item hit: hitBox
        readonly property Item glass: body
        property bool present: false         // the window is up: shown, or still going back in
        property real out: 0                 // 0: all of it in the bar … 1: all the way out
        readonly property bool want: v.shown
        readonly property bool hero: v.face !== "answer"
        readonly property bool enrolling: v.face === "intro" || v.face === "voiceid" || v.face === "enroll"
                                         || v.face === "enrollfail" || v.face === "enrolled"
        readonly property string haloMode: {
            switch (v.face) {
            case "listening": return "listening"
            case "thinking": case "starting": return "thinking"
            case "enroll": return v.flash ? "flash" : "listening"
            case "enrolled": return "done"
            case "error": case "enrollfail": return "error"
            case "note": case "off": return "dim"
            }
            return "still"
        }
        readonly property string title: {
            switch (v.face) {
            case "listening": return "Listening…"
            case "thinking": return v.heard !== "" ? "“" + v.heard + "”" : "Thinking…"
            case "note": return v.note
            case "error": return "Something went wrong"
            case "off": return "Hey Guard is off"
            case "starting": return "Starting Hey Guard…"
            case "intro": return "Teach VeloGuard your voice"
            case "voiceid": return "Voice ID is on"
            case "enroll": return v.prompt
            case "enrollfail": return "Voice ID setup stopped"
            case "enrolled": return "Voice ID is set up"
            }
            return ""
        }
        readonly property string sub: {
            switch (v.face) {
            case "listening": return "Try “" + v.hints[v.asked % v.hints.length] + "”"
            case "thinking": return v.heard !== "" ? "Asking " + (v.brain || "the agent") + "…" : "One moment"
            case "note": return v.noteSub
            case "error": return v.note
            case "off": return "Turn it on to talk to VeloGuard. It listens on this computer only, for “" + v.phrase + "”."
            case "starting": return "Loading the voice engines"
            case "intro": return "You'll say “" + v.phrase + "” three times, then two short questions. After that only your voice wakes VeloGuard, and your voiceprint never leaves this computer."
            case "voiceid": return "Only your voice wakes VeloGuard. If it stops recognising you (a new microphone, a cold), set it up again."
            case "enroll": return "Phrase " + Math.max(1, v.step) + " of " + v.steps + " · speak as you normally would"
            case "enrollfail": return v.note
            case "enrolled": return "Only your voice wakes VeloGuard now. Anyone else's “" + v.phrase + "” is ignored."
            }
            return ""
        }
        readonly property bool buttons: ["note", "error", "off", "intro", "voiceid", "enroll", "enrollfail", "enrolled"].indexOf(v.face) >= 0
                                        && !(v.face === "note" && !v.noteAsk)

        onWantChanged: show(want)
        Component.onCompleted: if (want) show(true)
        function show(on) {
            if (on) {
                leave.stop()
                if (!present) out = 0
                enter.restart()
            } else {
                enter.stop()
                if (present) leave.restart()
            }
        }
        // Out of the bar, fast then settling (Windows' flyout curve); back in,
        // gathering speed — solid all the way: no fade either way
        SequentialAnimation {
            id: enter
            ScriptAction { script: if (!c.present) c.aboutToMap() }
            PauseAnimation { duration: c.present ? 0 : c.mapDelay }
            ScriptAction { script: c.present = true }
            PauseAnimation { duration: c.enterDelay }
            NumberAnimation { target: c; property: "out"; to: 1; duration: 340; easing.type: Easing.OutQuint }
        }
        SequentialAnimation {
            id: leave
            NumberAnimation { target: c; property: "out"; to: 0; duration: 210; easing.type: Easing.InCubic }
            ScriptAction { script: { c.present = false; v.hovered = false; v.reprobe() } }
        }

        // what takes clicks: the card and its shadow
        Item { id: hitBox; x: body.x - 14; y: body.y - 10; width: body.width + 28; height: body.height + 28 }

        // a soft shadow (cheap: three translucent layers, no shader). Against
        // the bar it's cut off with the card; it comes out with the card, so
        // none of it shows below the bar while the card is still in it
        Repeater {
            model: [{ g: 2, a: 0.13 }, { g: 6, a: 0.07 }, { g: 12, a: 0.035 }]
            delegate: Rectangle {
                required property var modelData
                x: body.x - modelData.g; y: body.y - modelData.g + 4
                width: body.width + 2 * modelData.g; height: body.height + 2 * modelData.g
                color: Qt.rgba(0, 0, 0, modelData.a)
                opacity: c.out
            }
        }

        Rectangle {
            id: body
            // how much of it is still in the bar: 1 → 0 as it comes out
            readonly property real tucked: 1 - c.out
            width: 384
            height: content.implicitHeight + 40
            // flush with the bar's edge and the start of the bar; the part
            // still "in the bar" is past the window's edge, so it isn't drawn
            x: v.edge === "left" ? -tucked * width
             : v.edge === "right" ? parent.width - width + tucked * width : 0
            y: v.edge === "top" ? -tucked * height
             : v.edge === "bottom" ? parent.height - height + tucked * height : 0
            clip: true
            gradient: Gradient {
                GradientStop { position: 0; color: Qt.rgba(17 / 255, 20 / 255, 38 / 255, 0.93) }
                GradientStop { position: 1; color: Qt.rgba(10 / 255, 10 / 255, 18 / 255, 0.93) }
            }
            border.color: Qt.rgba(107 / 255, 155 / 255, 255 / 255, 0.30)
            border.width: 1
            Behavior on height { NumberAnimation { duration: 220; easing.type: Easing.OutCubic } }
            // reading it (the pointer moves over it) holds the card up — a
            // pointer that was merely parked where it appeared doesn't
            HoverHandler {
                id: hov
                property point origin: Qt.point(-1, -1)
                // (window coordinates: the card slides out under a parked pointer)
                onHoveredChanged: {
                    origin = hovered ? point.scenePosition : Qt.point(-1, -1)
                    if (!hovered) v.hovered = false
                }
                onPointChanged: {
                    if (hovered && !v.hovered && origin.x >= 0
                            && Math.abs(point.scenePosition.x - origin.x) + Math.abs(point.scenePosition.y - origin.y) > 6)
                        v.hovered = true
                }
            }

            // the seam with the bar: the accent edge on the side it hangs
            // from (it carries on the bar's own accent line); a sheen runs
            // along it while VeloGuard listens or thinks
            Rectangle {
                id: strip
                readonly property bool across: !v.vertical        // along a top or bottom edge
                x: v.edge === "right" ? parent.width - width - 1 : 1
                y: v.edge === "bottom" ? parent.height - height - 1 : 1
                width: across ? parent.width - 2 : 2
                height: across ? 2 : parent.height - 2
                gradient: Gradient {
                    orientation: strip.across ? Gradient.Horizontal : Gradient.Vertical
                    GradientStop { position: 0; color: v.accent }
                    GradientStop { position: 1; color: v.accent2 }
                }
                Rectangle {
                    id: sheen
                    property real t: 0
                    readonly property real run: strip.across ? strip.width : strip.height
                    width: strip.across ? 96 : strip.width
                    height: strip.across ? strip.height : 96
                    x: strip.across ? -96 + t * (run + 96) : 0
                    y: strip.across ? 0 : -96 + t * (run + 96)
                    visible: ["listening", "thinking", "enroll", "starting"].indexOf(v.face) >= 0
                    gradient: Gradient {
                        orientation: strip.across ? Gradient.Horizontal : Gradient.Vertical
                        GradientStop { position: 0; color: "transparent" }
                        GradientStop { position: 0.5; color: Qt.rgba(1, 1, 1, 0.85) }
                        GradientStop { position: 1; color: "transparent" }
                    }
                    NumberAnimation on t {
                        running: sheen.visible && c.present
                        from: 0; to: 1; duration: 1500; loops: Animation.Infinite
                        easing.type: Easing.InOutQuad
                    }
                }
            }

            ColumnLayout {
                id: content
                anchors { left: parent.left; right: parent.right; top: parent.top; margins: 18; topMargin: 16 }
                spacing: 10

                // ── header ──────────────────────────────────────────────
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 8
                    Text { text: "VELOGUARD"; color: v.muted; font.pixelSize: 10; font.letterSpacing: 2.2; font.weight: Font.DemiBold }
                    Text { visible: c.enrolling; text: "VOICE ID"; color: v.accent2; font.pixelSize: 10; font.letterSpacing: 2.2; font.weight: Font.DemiBold }
                    Item { Layout.fillWidth: true }
                    Row {
                        // Voice ID knew it was you
                        visible: v.verified && (v.face === "listening" || v.face === "thinking" || v.face === "answer")
                        spacing: 5
                        Text { text: "󰈷"; color: v.good; font { family: v.shell.iconFont; pixelSize: 13 } anchors.verticalCenter: parent.verticalCenter }
                        Text { text: "Voice ID"; color: v.good; font.pixelSize: 11; anchors.verticalCenter: parent.verticalCenter }
                    }
                    Row {
                        visible: v.face === "enroll" || v.face === "enrolled"
                        spacing: 5
                        Repeater {
                            model: v.steps
                            delegate: Rectangle {
                                id: dot
                                required property int index
                                readonly property bool done: index < v.stepsDone
                                readonly property bool now: v.face === "enroll" && index === v.step - 1
                                width: 8; height: 8
                                color: done ? v.accent2 : "transparent"
                                border.width: 1
                                border.color: done || now ? v.accent2 : Qt.rgba(1, 1, 1, 0.25)
                                SequentialAnimation on opacity {
                                    running: dot.now && c.present
                                    loops: Animation.Infinite
                                    NumberAnimation { to: 0.3; duration: 520 }
                                    NumberAnimation { to: 1; duration: 520 }
                                    onRunningChanged: if (!running) dot.opacity = 1
                                }
                            }
                        }
                    }
                    IconBtn { glyph: "󰅖"; onClicked: v.putAway() }
                }

                // ── listening, thinking, Voice ID, notes ────────────────
                ColumnLayout {
                    visible: c.hero
                    Layout.fillWidth: true
                    spacing: 6
                    Halo {
                        Layout.alignment: Qt.AlignHCenter
                        Layout.topMargin: 4; Layout.bottomMargin: 8
                        implicitWidth: 112; implicitHeight: 112
                        mode: c.haloMode; level: v.level; active: c.present && c.hero
                    }
                    Text {
                        Layout.fillWidth: true
                        text: c.title
                        color: v.fg
                        font.pixelSize: v.face === "thinking" && v.heard !== "" ? 19 : 22
                        font.weight: Font.Light
                        horizontalAlignment: Text.AlignHCenter
                        wrapMode: Text.WordWrap
                        maximumLineCount: 4; elide: Text.ElideRight
                    }
                    Text {
                        Layout.fillWidth: true
                        visible: text !== ""
                        text: c.sub
                        color: v.muted
                        font.pixelSize: 13
                        horizontalAlignment: Text.AlignHCenter
                        wrapMode: Text.WordWrap
                        lineHeight: 1.12
                        maximumLineCount: 5; elide: Text.ElideRight
                    }
                    Text {
                        Layout.fillWidth: true
                        visible: v.face === "enroll" && v.retry !== ""
                        text: v.retry
                        color: v.warn
                        font.pixelSize: 13
                        horizontalAlignment: Text.AlignHCenter
                        wrapMode: Text.WordWrap
                    }
                    RowLayout {
                        visible: c.buttons
                        Layout.alignment: Qt.AlignHCenter
                        Layout.topMargin: 10
                        spacing: 8
                        Btn { visible: v.face === "note" && v.noteAsk; label: "󰍬  Ask again"; primary: true; onClicked: v.ask() }
                        Btn { visible: v.face === "error"; label: "Close"; onClicked: v.hide() }
                        Btn { visible: v.face === "error"; label: "Try again"; primary: true; onClicked: v.ask() }
                        Btn { visible: v.face === "off" || v.face === "intro"; label: "Not now"; onClicked: { v.pending = ""; v.hide() } }
                        Btn { visible: v.face === "off"; label: "Turn on"; primary: true; onClicked: v.turnOn() }
                        Btn { visible: v.face === "intro"; label: "Start"; primary: true; onClicked: v.startEnroll() }
                        Btn { visible: v.face === "voiceid"; label: "Forget my voice"; onClicked: v.forget() }
                        Btn { visible: v.face === "voiceid"; label: "Set up again"; primary: true; onClicked: v.startEnroll() }
                        Btn { visible: v.face === "enroll"; label: "Cancel"; onClicked: { v.send("cancel"); v.hide() } }
                        Btn { visible: v.face === "enrollfail"; label: "Close"; onClicked: v.hide() }
                        Btn { visible: v.face === "enrollfail"; label: "Try again"; primary: true; onClicked: v.startEnroll() }
                        Btn { visible: v.face === "enrolled"; label: "Done"; primary: true; onClicked: v.hide() }
                    }
                }

                // ── the answer ──────────────────────────────────────────
                ColumnLayout {
                    visible: !c.hero
                    Layout.fillWidth: true
                    spacing: 12
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 12
                        Halo {
                            implicitWidth: 46; implicitHeight: 46
                            mode: v.speaking ? "speaking" : "still"; active: c.present && !c.hero
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 2
                            Text { text: "YOU ASKED"; color: v.muted; font.pixelSize: 9; font.letterSpacing: 1.6 }
                            Text {
                                Layout.fillWidth: true
                                text: v.heard !== "" ? "“" + v.heard + "”" : "…"
                                color: v.fg; font.pixelSize: 13
                                wrapMode: Text.WordWrap; maximumLineCount: 2; elide: Text.ElideRight
                            }
                        }
                    }
                    Text {
                        Layout.fillWidth: true
                        text: v.answer
                        color: v.fg
                        font.pixelSize: 16
                        wrapMode: Text.WordWrap
                        lineHeight: 1.18
                        maximumLineCount: 12; elide: Text.ElideRight
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        Layout.topMargin: 2
                        spacing: 6
                        Rectangle {
                            // which brain answered
                            implicitHeight: 24
                            implicitWidth: chip.implicitWidth + 18
                            color: Qt.rgba(1, 1, 1, 0.05)
                            border.width: 1; border.color: Qt.rgba(1, 1, 1, 0.10)
                            Row {
                                id: chip
                                anchors.centerIn: parent
                                spacing: 7
                                Rectangle { width: 6; height: 6; radius: 3; color: v.accent2; anchors.verticalCenter: parent.verticalCenter }
                                Text { text: v.answerBrain || v.brain || "VeloGuard"; color: v.muted; font.pixelSize: 11 }
                            }
                        }
                        Item { Layout.fillWidth: true }
                        Btn { label: "󰍬"; onClicked: v.ask() }
                        Btn { label: "󰚩  Open agent"; onClicked: v.openAgent() }
                    }
                }
            }
        }
    }

    // ── the guard's halo: Cortana's ring, in VeloGuard's colours ────────
    component Halo: Item {
        id: h
        property string mode: "still"     // listening thinking speaking still dim error flash done
        property real level: 0
        property bool active: true
        readonly property color tint: mode === "error" ? v.bad
                                    : (mode === "done" || mode === "flash") ? v.good : v.accent2
        property real lv: mode === "listening" ? Math.min(1, level * 1.5) : 0
        Behavior on lv { NumberAnimation { duration: 120; easing.type: Easing.OutQuad } }

        // the aura: breathes while it listens, thinks or speaks
        Rectangle {
            id: aura
            anchors.centerIn: parent
            width: h.width; height: width; radius: width / 2
            color: "transparent"
            border.width: 1
            border.color: Qt.rgba(h.tint.r, h.tint.g, h.tint.b, 0.38)
            opacity: h.mode === "dim" || h.mode === "still" ? 0.45 : 1
            SequentialAnimation on scale {
                running: h.active && (h.mode === "listening" || h.mode === "thinking" || h.mode === "speaking")
                loops: Animation.Infinite
                NumberAnimation { from: 0.9; to: 1.0; duration: 1100; easing.type: Easing.InOutSine }
                NumberAnimation { from: 1.0; to: 0.9; duration: 1100; easing.type: Easing.InOutSine }
                onRunningChanged: if (!running) aura.scale = 0.96
            }
        }
        // the glow: your voice, while it listens
        Rectangle {
            anchors.centerIn: parent
            width: Math.round(h.width * 0.84); height: width; radius: width / 2
            color: Qt.rgba(h.tint.r, h.tint.g, h.tint.b, h.mode === "dim" ? 0.05 : 0.10 + 0.24 * h.lv)
            scale: 0.8 + 0.32 * h.lv + (h.mode === "flash" || h.mode === "done" ? 0.14 : 0)
            Behavior on scale { NumberAnimation { duration: 160; easing.type: Easing.OutQuad } }
        }
        // the ring
        Rectangle {
            id: ring
            anchors.centerIn: parent
            width: Math.round(h.width * 0.62); height: width; radius: width / 2
            color: "transparent"
            border.width: Math.max(2, Math.round(h.width * 0.045))
            border.color: h.tint
            opacity: h.mode === "dim" ? 0.5 : 1
            visible: h.mode !== "thinking"
            SequentialAnimation on scale {            // speaking: Cortana's bounce
                running: h.active && h.mode === "speaking"
                loops: Animation.Infinite
                NumberAnimation { to: 1.09; duration: 210; easing.type: Easing.OutQuad }
                NumberAnimation { to: 0.98; duration: 250; easing.type: Easing.InOutQuad }
                NumberAnimation { to: 1.04; duration: 190; easing.type: Easing.OutQuad }
                NumberAnimation { to: 1.0; duration: 280; easing.type: Easing.InOutQuad }
                PauseAnimation { duration: 140 }
                onRunningChanged: if (!running) ring.scale = 1
            }
        }
        // thinking: two arcs chase each other round the ring
        Canvas {
            id: arcs
            anchors.centerIn: parent
            width: ring.width + 2; height: width
            visible: h.mode === "thinking"
            property color c: h.tint
            onCChanged: requestPaint()
            onVisibleChanged: if (visible) requestPaint()
            onPaint: {
                const g = getContext("2d")
                g.reset()
                const lw = ring.border.width, r = width / 2 - lw / 2 - 1
                g.lineWidth = lw; g.lineCap = "round"; g.strokeStyle = c
                for (const a of [0, Math.PI]) {
                    g.beginPath(); g.arc(width / 2, height / 2, r, a, a + Math.PI * 0.62, false); g.stroke()
                }
            }
            RotationAnimator on rotation {
                running: h.active && arcs.visible
                from: 0; to: 360; duration: 1050; loops: Animation.Infinite
            }
        }
        // the guard's shield in the middle (a tick once Voice ID is set up)
        Text {
            anchors.centerIn: parent
            text: h.mode === "done" ? "󰄬" : "󰒃"
            color: h.tint
            font { family: v.shell.iconFont; pixelSize: Math.round(h.width * 0.26) }
            opacity: h.mode === "dim" ? 0.55 : 0.95
        }
    }

    component Btn: Rectangle {
        id: b
        property string label
        property bool primary: false
        signal clicked()
        implicitHeight: 32
        implicitWidth: Math.max(label.length > 2 ? 72 : 36, bl.implicitWidth + 26)
        color: primary ? (bm.containsMouse ? Qt.lighter(v.accent, 1.18) : v.accent)
                       : (bm.containsMouse ? Qt.rgba(59 / 255, 91 / 255, 217 / 255, 0.35) : Qt.rgba(1, 1, 1, 0.06))
        border.width: 1
        border.color: primary ? v.accent2 : Qt.rgba(1, 1, 1, 0.12)
        Text {
            id: bl
            anchors.centerIn: parent
            text: b.label
            color: b.primary ? "#ffffff" : v.fg
            // (an icon alone is one character, two UTF-16 units)
            font { family: b.label.length > 2 ? Application.font.family : v.shell.iconFont; pixelSize: 12 }
        }
        MouseArea { id: bm; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: b.clicked() }
    }

    component IconBtn: Rectangle {
        id: ib
        property string glyph
        signal clicked()
        implicitWidth: 24; implicitHeight: 24
        color: im.containsMouse ? Qt.rgba(1, 1, 1, 0.10) : "transparent"
        Text { anchors.centerIn: parent; text: ib.glyph; color: im.containsMouse ? v.fg : v.muted; font { family: v.shell.iconFont; pixelSize: 14 } }
        MouseArea { id: im; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: ib.clicked() }
    }
}
