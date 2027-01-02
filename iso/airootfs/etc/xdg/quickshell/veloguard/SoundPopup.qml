// VeloGuardOS — the sound pop-up (Quickshell).
//
// It rises out of the screen's lower edge, bottom centre, flush with it, and
// sinks back: solid ground, like the voice card under the bar, never out of
// thin air. Two faces on one card: "level" (volume, microphone, brightness:
// only for a moment after a change) and "outputs" (a device came or went, or
// the changer was asked for: the same header, plus a tile per output).
//
//   qs -c veloguard ipc call sound toggle   # the bar's volume button
//   qs -c veloguard ipc call sound next     # the key: the changer, then on to the next output
import QtQuick
import QtQuick.Window
import Quickshell
import Quickshell.Io
import Quickshell.Wayland
import Quickshell.Services.Pipewire

Scope {
    id: s
    required property var shell             // shell.qml's root: palette, desktop

    readonly property color warn: "#f2c66d"
    // COSMIC draws its own volume pop-up: two would answer one key
    readonly property bool cosmic: (Quickshell.env("XDG_CURRENT_DESKTOP") || "").indexOf("COSMIC") >= 0
    readonly property string runtime: Quickshell.env("XDG_RUNTIME_DIR") + "/veloguard/"

    property bool shown: false
    property string face: "level"           // level | outputs
    property string subject: "sound"        // the header: sound | mic | bright
    property string note: ""
    property bool hovered: false
    property bool dragging: false
    // on the screen: a slow machine can take a second for a window's first
    // frame, and neither the rise nor the time to read it may be lost to that
    property bool drawn: false

    // ── the outputs, as the sound service writes them ───────────────────
    property var outputs: []
    property string pending: ""             // picked here, not yet confirmed
    property var at: undefined              // the last event seen
    property bool stateMissing: false
    readonly property var current: outputs.find(o => o.active) || null

    FileView {
        path: s.runtime + "sound.json"
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: s.readState(text())
        onLoadFailed: if (s.at === undefined) s.stateMissing = true
    }
    function readState(text) {
        let d
        try { d = JSON.parse(text) } catch (e) { return }
        if (!d || !Array.isArray(d.outputs)) return
        // what was already there when the shell started is old news; a file
        // that only appears later is news if something was plugged in. Without
        // a reason only the sound service started again.
        const news = d.why && (at === undefined ? stateMissing && d.why === "connected" : d.at !== at)
        at = d.at
        outputs = d.outputs
        if (current && current.id === pending) pending = ""
        // (picked in the quick panel: its own tiles show it)
        if (news && !(d.why === "switched" && shell.open))
            changer(d.why === "connected" ? "connected" : d.why === "gone" ? d.what + " disconnected" : "")
    }
    // (longer than veloguard-sound waits for a device that takes its time)
    Timer { id: unconfirmed; interval: 6000; onTriggered: s.pending = "" }
    function use(id) {
        pending = id
        unconfirmed.restart()
        Quickshell.execDetached(["veloguard-sound", "use", id])
        stay()
    }

    // ── the levels ──────────────────────────────────────────────────────
    readonly property PwNode sink: Pipewire.defaultAudioSink
    readonly property PwNode mic: Pipewire.defaultAudioSource
    PwObjectTracker { objects: [Pipewire.defaultAudioSink, Pipewire.defaultAudioSource] }
    // (for the quick panel)
    readonly property real volume: sink && sink.audio ? sink.audio.volume : 0
    readonly property bool muted: !!(sink && sink.audio && sink.audio.muted)
    function mute() { if (sink && sink.audio) sink.audio.muted = !sink.audio.muted }
    function set(node, x) {
        if (!node || !node.audio) return
        node.audio.volume = Math.max(0, Math.min(1, x))
        node.audio.muted = false
    }
    Watch { node: s.sink; onMoved: if (!s.cosmic) s.level("sound") }
    Watch { node: s.mic; muteOnly: true; onMoved: s.level("mic") }

    property real brightness: 0
    Presses { key: "brightness"; onPressed: n => { s.brightness = n / 100; s.level("bright") }
              onFound: n => s.brightness = n / 100 }
    Presses { key: "volume"; onPressed: if (!s.cosmic) s.level("sound") }
    // (a virtual microphone's state can only be seen this way)
    Presses { key: "mic"; onPressed: n => { s.shell.micMuted = n === 0; if (s.mic) s.level("mic") } }

    // veloguard-osd writes each key press down, with the level it led to: at
    // 0 and at 100 % nothing else tells of one
    component Presses: FileView {
        id: p
        required property string key
        property bool seen: false
        signal found(int percent)
        signal pressed(int percent)
        path: s.runtime + key
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoadFailed: seen = true
        onLoaded: {
            const n = parseInt(text())
            if (isNaN(n)) return
            if (seen) pressed(n); else found(n)
            seen = true
        }
    }

    // ── what the header says ────────────────────────────────────────────
    readonly property var node: subject === "mic" ? mic : subject === "sound" ? sink : null
    readonly property real value: subject === "bright" ? brightness : node && node.audio ? node.audio.volume : subject === "mic" && !isMuted ? 1 : 0
    readonly property bool isMuted: node && node.audio ? node.audio.muted : subject === "mic" && shell.micMuted
    readonly property string glyph: subject === "bright" ? "󰃠" : subject === "mic" ? (isMuted ? "󰍭" : "󰍬")
                                  : isMuted ? "󰝟" : current ? kinds.iconFor(current.kind) : "󰕾"
    readonly property string name: subject === "bright" ? "Brightness" : subject === "mic" ? "Microphone"
                                 : current ? current.name : sink && sink.name !== "auto_null" ? sink.description : "No sound device"
    readonly property string amount: subject === "mic" ? (isMuted ? "off" : "on")
                                   : isMuted ? "muted" : Math.round(value * 100) + "%"
    Outputs { id: kinds; shell: s.shell; visible: false }    // for its icons

    // ── up and away ─────────────────────────────────────────────────────
    function level(what) {
        if (!(shown && face === "outputs")) {
            if (shell.open) return          // the quick panel's slider shows it already
            face = "level"
        }
        subject = what
        shown = true
        stay()
    }
    function changer(why) {
        face = "outputs"; subject = "sound"; note = why
        shown = true
        stay()
    }
    function hide() { shown = false; hovered = false; dragging = false }
    // (only a running timer: restart() would start one that's being held)
    function stay() { if (away.running) away.restart() }
    Timer {
        id: away
        // (not drawn after a minute: there's no screen; don't pop up when one comes)
        interval: !s.drawn ? 60000 : s.face === "outputs" ? 6000 : 1600
        running: s.shown && !s.hovered && !s.dragging
        onTriggered: s.hide()
    }

    IpcHandler {
        target: "sound"
        function toggle(): void { if (s.shown && s.face === "outputs") s.hide(); else s.changer("") }
        function next(): void {
            if (!(s.shown && s.face === "outputs")) return s.changer("")
            const n = s.outputs.length
            if (n < 2) return s.stay()
            const from = s.pending || (s.current ? s.current.id : "")
            s.use(s.outputs[(s.outputs.findIndex(o => o.id === from) + 1) % n].id)
        }
    }

    // A change of level worth showing on one node. Not one: a node's first
    // values after it became the default (the shell started, the device
    // changed), nor the level the session manager restores right after.
    component Watch: Scope {
        id: w
        property PwNode node
        property bool muteOnly: false
        property bool armed: false
        property string last
        signal moved()
        function now() {
            const a = node && node.audio
            return a ? (muteOnly ? "" : Math.round(a.volume * 100)) + " " + a.muted : ""
        }
        function look() {
            if (!armed) { settle.restart(); return }
            const n = now()
            if (n === last) return
            last = n
            moved()
        }
        onNodeChanged: { armed = false; settle.restart() }
        Timer {
            id: settle
            interval: 700
            onTriggered: {
                if (!w.node) return
                if (!w.node.ready) { restart(); return }
                w.last = w.now(); w.armed = true
            }
        }
        Connections {
            target: w.node ? w.node.audio : null
            function onVolumesChanged() { w.look() }
            function onMutedChanged() { w.look() }
        }
    }

    // ── the card's window ───────────────────────────────────────────────
    LazyLoader {
        active: s.shell.wayland
        PanelWindow {
            visible: wlCard.present
            anchors.bottom: true
            // Normal, no zone of its own: with a bar at the bottom it rises from the bar
            exclusionMode: ExclusionMode.Normal
            exclusiveZone: 0
            implicitWidth: 428
            implicitHeight: 340             // room for nine outputs
            color: "transparent"
            WlrLayershell.namespace: "veloguard-sound"
            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
            mask: Region { item: wlCard.glass }
            BackgroundEffect.blurRegion: Region { item: wlCard.glass }
            Card { id: wlCard; anchors.fill: parent }
        }
    }
    LazyLoader {
        // X11: a window the window manager leaves alone. It has no click mask,
        // so it is only ever as big as what shows of the card.
        active: !s.shell.wayland
        Window {
            title: "VeloGuard sound"        // picom.conf knows it by this
            flags: Qt.ToolTip | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint
                 | Qt.BypassWindowManagerHint | Qt.WindowDoesNotAcceptFocus
            screen: Qt.application.screens[0]
            visible: xCard.present
            width: 400
            height: Math.max(1, Math.round(xCard.glass.height * xCard.out))
            x: screen.virtualX + Math.round((screen.width - width) / 2)
            y: screen.virtualY + screen.height - height
            color: "transparent"
            Card { id: xCard; anchors.fill: parent }
        }
    }

    // ── the card ────────────────────────────────────────────────────────
    component Card: Item {
        id: c
        readonly property Item glass: body
        property bool present: false         // the window is up: shown, or still sinking
        property real out: 0                 // 0: all of it below the edge … 1: all the way up
        readonly property bool want: s.shown
        readonly property bool choosing: s.face === "outputs"

        onWantChanged: show(want)
        onPresentChanged: s.drawn = false
        Component.onCompleted: if (want) show(true)
        Connections {
            target: c.Window.window
            // (always listening: the first frame can come before a binding here would know of the window,
            // and while nothing moves there is no second)
            function onFrameSwapped() {
                if (s.drawn || !c.present) return
                s.drawn = true
                if (c.want) c.show(true)
            }
        }
        function show(on) {
            if (on) {
                leave.stop()
                if (!present) { out = 0; present = true }
                if (s.drawn && out < 1 && !enter.running) enter.start()
            } else {
                enter.stop()
                if (present) leave.start()
            }
        }
        NumberAnimation { id: enter; target: c; property: "out"; to: 1; duration: c.choosing ? 280 : 180; easing.type: Easing.OutQuint }
        SequentialAnimation {
            id: leave
            NumberAnimation { target: c; property: "out"; to: 0; duration: 180; easing.type: Easing.InCubic }
            ScriptAction { script: c.present = false }
        }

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
            width: 400
            // head 36, padding 18; the changer adds the tiles and the Mixer line
            height: 72 + (c.choosing ? (list.implicitHeight ? list.implicitHeight + 14 : 0) + 22 : 0)
            x: Math.round((parent.width - width) / 2)
            // what is still below the window's edge isn't drawn
            y: parent.height - height * c.out
            clip: true
            gradient: Gradient {
                GradientStop { position: 0; color: Qt.rgba(17 / 255, 20 / 255, 38 / 255, 0.93) }
                GradientStop { position: 1; color: Qt.rgba(10 / 255, 10 / 255, 18 / 255, 0.93) }
            }
            border.color: Qt.rgba(107 / 255, 155 / 255, 255 / 255, 0.30)
            border.width: 1
            // already up: grow or shrink; coming up: at its size from the start
            Behavior on height { enabled: c.present && c.out > 0; NumberAnimation { duration: 200; easing.type: Easing.OutCubic } }
            // reading it (the pointer moves over it) holds the card up — a
            // pointer that was merely parked where it appeared doesn't
            HoverHandler {
                property point origin: Qt.point(-1, -1)
                // (window coordinates: the card slides up under a parked pointer)
                onHoveredChanged: {
                    origin = hovered ? point.scenePosition : Qt.point(-1, -1)
                    if (!hovered) s.hovered = false
                }
                onPointChanged: {
                    if (hovered && !s.hovered && origin.x >= 0
                            && Math.abs(point.scenePosition.x - origin.x) + Math.abs(point.scenePosition.y - origin.y) > 6)
                        s.hovered = true
                }
            }
            WheelHandler {
                property int turned: 0      // a touchpad turns in crumbs
                acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
                onWheel: event => {
                    turned += event.angleDelta.y
                    const n = Math.trunc(turned / 120)
                    turned -= n * 120
                    if (n === 0 || s.subject === "bright") return
                    // never past 100 % — nor pulled down to it by turning up
                    s.set(s.node, n > 0 ? Math.max(s.value, Math.min(1, s.value + 0.05 * n)) : s.value + 0.05 * n)
                }
            }

            // the seam with the screen's edge
            Rectangle {
                x: 1; y: parent.height - height - 1
                width: parent.width - 2; height: 2
                gradient: Gradient {
                    orientation: Gradient.Horizontal
                    GradientStop { position: 0; color: s.shell.accent }
                    GradientStop { position: 1; color: s.shell.accent2 }
                }
            }

            // ── header: icon, name, note, level, and the bar ────────────
            Item {
                id: head
                x: 18; y: 18
                width: parent.width - 36; height: 36
                Text {
                    width: 30; anchors.verticalCenter: parent.verticalCenter
                    horizontalAlignment: Text.AlignHCenter
                    text: s.glyph; color: s.shell.fg
                    font { family: s.shell.iconFont; pixelSize: 26 }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                onClicked: if (s.subject === "mic") Quickshell.execDetached(["veloguard-osd", "mic", "mute"]); else s.mute() }
                }
                Text {
                    id: amount
                    anchors.right: parent.right
                    y: 0; height: 20; verticalAlignment: Text.AlignVCenter
                    text: s.amount
                    color: s.isMuted || (s.subject === "sound" && s.value > 1.005) ? s.warn : s.shell.fg
                    font.pixelSize: 16; font.bold: true
                }
                Text {
                    id: title
                    x: 42; height: 20; verticalAlignment: Text.AlignVCenter
                    // the note is short or gives way first; the name keeps at least half
                    readonly property real room: head.width - x - amount.width - 12
                    width: Math.min(implicitWidth, room - (why.visible ? Math.min(why.implicitWidth + 8, room / 2) : 0))
                    text: s.name; textFormat: Text.PlainText; color: s.shell.fg; elide: Text.ElideRight
                    font.pixelSize: 14; font.weight: Font.DemiBold
                }
                Text {
                    id: why
                    visible: c.choosing && s.subject === "sound" && s.note !== ""
                    anchors.baseline: title.baseline
                    x: title.x + title.width + 8
                    width: Math.min(implicitWidth, title.room - title.width - 8)
                    text: s.note; textFormat: Text.PlainText; color: s.shell.muted; elide: Text.ElideRight; font.pixelSize: 11
                }
                Rectangle {
                    x: 42; y: 27
                    width: parent.width - x; height: 8
                    color: Qt.rgba(1, 1, 1, 0.10)
                    Rectangle {
                        width: parent.width * Math.max(0, Math.min(1, s.value)); height: parent.height
                        Behavior on width { NumberAnimation { duration: 90 } }
                        gradient: Gradient {
                            orientation: Gradient.Horizontal
                            GradientStop { position: 0; color: s.isMuted ? s.shell.muted : s.shell.accent }
                            GradientStop { position: 1; color: s.isMuted ? s.shell.muted : s.shell.accent2 }
                        }
                    }
                    MouseArea {
                        anchors { fill: parent; topMargin: -6; bottomMargin: -6 }
                        enabled: s.subject !== "bright"
                        cursorShape: enabled ? Qt.PointingHandCursor : Qt.ArrowCursor
                        preventStealing: true
                        onPressed: m => { s.dragging = true; s.set(s.node, m.x / width) }
                        onPositionChanged: m => { if (pressed) s.set(s.node, m.x / width) }
                        onReleased: s.dragging = false
                        onCanceled: s.dragging = false
                    }
                }
            }

            // ── the changer ─────────────────────────────────────────────
            Outputs {
                id: list
                visible: c.choosing
                x: 18; y: head.y + head.height + 14
                width: parent.width - 36; height: implicitHeight
                shell: s.shell; outputs: s.outputs; pending: s.pending
                onChosen: id => s.use(id)
            }
            Text {
                visible: c.choosing
                anchors { right: parent.right; rightMargin: 18 }
                y: list.y + (list.implicitHeight ? list.implicitHeight + 8 : -6)
                text: "Mixer"
                color: mix.containsMouse ? s.shell.accent2 : s.shell.muted
                font.pixelSize: 11
                MouseArea {
                    id: mix
                    anchors { fill: parent; margins: -6 }
                    hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                    onClicked: { Quickshell.execDetached(["pavucontrol"]); s.hide() }
                }
            }
        }
    }
}
