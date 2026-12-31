// VeloGuardOS's login screen, "the gate": two leaves of one scene meet at a seam
// with the shield as their lock. This file holds what the screen is doing and
// what floats above the seam; Scene.qml is what the leaves show.
import QtQuick

Rectangle {
    id: root
    width: 1920
    height: 1080
    color: night

    readonly property color night: "#070a16"
    readonly property color deep: "#0b1030"
    readonly property color ice: "#e3e9ff"
    readonly property color electric: "#4f7cff"
    readonly property color cyan: "#3ad7ff"
    readonly property color ember: "#ff8a3d"
    readonly property string face: Qt.fontFamilies().indexOf("JetBrainsMono Nerd Font") >= 0 ? "JetBrainsMono Nerd Font" : "monospace"
    readonly property real u: Math.min(height / 1080, width / 1600)
    // one clock line above the shield instead of hours and minutes beside it
    readonly property bool narrow: width < 1250 * height / 1080
    readonly property bool primary: primaryScreen
    readonly property bool motion: config.Motion !== "off" && GraphicsInfo.api !== GraphicsInfo.Software
    readonly property string picture: config.Background ? "file://" + config.Background : ""

    // where the shield sits, and the block under it
    readonly property real half: Math.round(width / 2)
    readonly property real shieldHeight: 330 * u
    readonly property real shieldY: height * .37
    readonly property real tip: shieldY + shieldHeight / 2
    readonly property real nameBaseline: tip + 46 * u + capitals.tightBoundingRect.height
    readonly property real fieldTop: nameBaseline + 26 * u
    readonly property real messageTop: fieldTop + 52 * u + 14 * u

    property date now: new Date()
    property real drift: 0          // -1 … 1, the picture's way sideways
    property real arrive: 0         // the leaves coming together, once
    property real ringDraw: 0       // the ring's links drawing around
    property real jolt: 0           // how far the leaves are apart after a wrong password, in u
    property real flash: 0          // the links' ember after it
    property real bright: 0         // the seam as the gate unlocks
    property real opened: 0         // the leaves sliding away
    property real run: 0            // the lights on the seam while PAM checks
    property bool checking: false
    property bool idle: false
    property string error: ""
    property string said: ""        // what PAM said during this attempt
    property int typed: 0           // the password's length: what charges the lock
    signal struck(int node)

    // --- people and sessions -------------------------------------------------
    property var people: []
    property int person: 0
    readonly property bool other: people.length === 0 || person === people.length
    property var sessions: []
    property int session: sessionModel.lastIndex

    Instantiator {
        model: userModel
        delegate: QtObject {
            required property string name
            required property string realName
        }
        onObjectAdded: (index, user) => {
            const list = root.people.slice()
            list.splice(index, 0, { name: user.name, shown: user.realName || user.name })
            root.people = list
            if (user.name === userModel.lastUser)
                root.person = index
        }
    }
    Instantiator {
        model: sessionModel
        delegate: QtObject { required property string name }
        onObjectAdded: (index, entry) => {
            const list = root.sessions.slice()
            list.splice(index, 0, entry.name)
            root.sessions = list
        }
    }

    function choose(index) {
        if (index < 0 || index > (people.length > 1 ? people.length : 0) || index === person)
            return
        person = index
        password.text = ""
        error = ""
        focusField()
    }
    function focusField() {
        if (other && userName.text === "")
            userName.takeFocus()
        else
            password.takeFocus()
    }

    // --- logging in ----------------------------------------------------------
    function login() {
        const user = other ? userName.text : people[person].name
        if (checking || user === "") {
            focusField()
            return
        }
        error = ""
        said = ""
        checking = true
        sddm.login(user, password.text, session)
    }

    Connections {
        target: sddm
        function onInformationMessage(message) {
            root.said = message
            if (!root.checking)
                root.error = message
        }
        function onLoginFailed() {
            root.checking = false
            password.text = ""
            root.error = root.said || "Wrong password. Try again."
            if (!root.primary)
                return
            flashing.restart()
            if (root.motion)
                jolting.restart()
            password.takeFocus()
        }
        function onLoginSucceeded() {
            if (root.primary)
                unlocking.start()
        }
    }

    // --- the keyboard ------------------------------------------------------------
    // X without a window manager gives it to the window made last: with several
    // monitors, one that has no password field. Ask for it back.
    property int asked: 0
    Window.onActiveChanged: asked = 0
    Timer {
        interval: 200; repeat: true
        running: root.primary && !root.Window.active && root.asked < 25
        onTriggered: {
            root.asked++
            root.Window.window.requestActivate()
        }
    }

    // --- movement --------------------------------------------------------------
    ParallelAnimation {
        running: true
        NumberAnimation { target: root; property: "arrive"; to: 1; duration: 520; easing.type: Easing.OutCubic }
        SequentialAnimation {
            PauseAnimation { duration: 430 }
            NumberAnimation { target: root; property: "ringDraw"; to: 1; duration: 270 }
        }
    }
    SequentialAnimation {
        running: root.motion
        paused: running && root.idle
        NumberAnimation { target: root; property: "drift"; to: 1; duration: 22500; easing.type: Easing.OutSine }
        SequentialAnimation {
            loops: Animation.Infinite
            NumberAnimation { target: root; property: "drift"; to: -1; duration: 45000; easing.type: Easing.InOutSine }
            NumberAnimation { target: root; property: "drift"; to: 1; duration: 45000; easing.type: Easing.InOutSine }
        }
    }
    NumberAnimation on run {
        running: root.checking && root.motion && !root.idle
        from: 0; to: 1; duration: 900; loops: Animation.Infinite
    }
    SequentialAnimation {
        id: jolting
        NumberAnimation { target: root; property: "jolt"; from: 0; to: 12; duration: 70; easing.type: Easing.OutQuad }
        NumberAnimation { target: root; property: "jolt"; to: 0; duration: 110; easing.type: Easing.InQuad }
        NumberAnimation { target: root; property: "jolt"; to: 4; duration: 60; easing.type: Easing.OutQuad }
        NumberAnimation { target: root; property: "jolt"; to: 0; duration: 70; easing.type: Easing.InQuad }
    }
    NumberAnimation { id: flashing; target: root; property: "flash"; from: 1; to: 0; duration: 700; easing.type: Easing.InQuad }
    SequentialAnimation {
        id: unlocking
        NumberAnimation { target: root; property: "bright"; to: 1; duration: 120 }
        // most of the way after 350 ms: the session may cut it off
        NumberAnimation {
            target: root; property: "opened"; to: 1; duration: 520
            easing.type: Easing.BezierSpline; easing.bezierCurve: [.4, 0, .2, 1, 1, 1]
        }
    }

    // --- idle ----------------------------------------------------------------
    function wake() {
        idle = false
        sleeper.restart()
    }
    Timer { id: sleeper; interval: 60000; running: true; onTriggered: root.idle = true }
    Timer {
        interval: 1000; running: true; repeat: true
        onTriggered: root.now = new Date()
    }
    HoverHandler {
        property point last
        onPointChanged: {
            const at = point.position
            if (at.x !== last.x || at.y !== last.y)
                root.wake()
            last = Qt.point(at.x, at.y)
        }
    }

    TextMetrics {
        id: capitals
        font.family: root.face
        font.pixelSize: Math.round(40 * root.u)
        font.weight: Font.Medium
        text: "H"
    }

    // --- the screen ------------------------------------------------------------
    Item {
        id: content
        anchors.fill: parent
        // a state, not a Behavior: slow to fade and quick to come back
        states: State {
            name: "idle"; when: root.idle
            PropertyChanges { content.opacity: .22 }
        }
        transitions: [
            Transition { to: "idle"; NumberAnimation { property: "opacity"; duration: 2000 } },
            Transition { from: "idle"; NumberAnimation { property: "opacity"; duration: 200 } }
        ]

        // behind the leaves: what shows in the gap
        Rectangle {
            anchors.fill: parent
            color: root.opened > 0 || root.bright > 0 ? root.deep : root.night
            visible: root.arrive === 1
            Rectangle {
                anchors.fill: parent
                color: root.ember
                opacity: Math.min(1, root.jolt / 4)
            }
            Light {
                anchors.horizontalCenter: parent.horizontalCenter
                width: parent.width * .8
                height: parent.height
                tint: root.electric
                strength: .5 * (1 - root.opened)
                visible: root.opened > 0
            }
        }

        MouseArea {
            anchors.fill: parent
            onClicked: {
                sessionList.shown = false
                root.focusField()
            }
        }

        // a leaf that only fades: with no motion, the gate opens this way
        component Leaf: Item {
            height: root.height
            clip: true
            opacity: root.arrive * (root.motion ? 1 : 1 - root.opened)
        }

        Leaf {
            id: leftLeaf
            width: root.half
            x: root.motion ? -((1 - root.arrive) * 40 + root.jolt) * root.u / 2 - root.opened * width : 0

            Scene { gate: root; width: root.width; height: root.height }

            Row {
                anchors.left: parent.left
                anchors.bottom: parent.bottom
                anchors.margins: 56 * root.u
                spacing: 36 * root.u
                visible: root.primary
                Word {
                    id: sessionWord
                    gate: root
                    text: root.sessions[root.session] ?? ""
                    visible: root.sessions.length > 0
                    onActivated: sessionList.shown = !sessionList.shown
                    KeyNavigation.tab: layoutWord
                }
                Word {
                    id: layoutWord
                    gate: root
                    text: keyboard.layouts.length > 1 ? keyboard.layouts[keyboard.currentLayout].shortName.toUpperCase() : ""
                    visible: keyboard.layouts.length > 1
                    onActivated: keyboard.currentLayout = (keyboard.currentLayout + 1) % keyboard.layouts.length
                    KeyNavigation.tab: sleepWord
                }
            }

            SessionList {
                id: sessionList
                gate: root
                x: 56 * root.u - 16 * root.u
                y: root.height - height - 100 * root.u
                onClosed: sessionWord.forceActiveFocus()
                onPicked: index => {
                    root.session = index
                    root.focusField()
                }
            }

            // the seam's edge, once it turns bright
            Rectangle {
                anchors.right: parent.right
                width: 2 * root.u; height: parent.height
                color: root.ice; opacity: root.bright
                Rectangle { anchors.right: parent.left; width: 3 * root.u; height: parent.height; color: root.cyan }
            }
        }

        Leaf {
            id: rightLeaf
            width: root.width - root.half
            x: root.half + (root.motion ? ((1 - root.arrive) * 40 + root.jolt) * root.u / 2 + root.opened * width : 0)

            Scene { gate: root; width: root.width; height: root.height; x: -root.half }

            Row {
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                anchors.margins: 56 * root.u
                spacing: 36 * root.u
                visible: root.primary
                Word {
                    id: sleepWord
                    gate: root
                    text: "Sleep"
                    visible: sddm.canSuspend
                    onActivated: sddm.suspend()
                    KeyNavigation.tab: restartWord
                }
                Word {
                    id: restartWord
                    gate: root
                    text: "Restart"
                    visible: sddm.canReboot
                    onActivated: sddm.reboot()
                    KeyNavigation.tab: powerWord
                }
                Word {
                    id: powerWord
                    gate: root
                    text: "Power off"
                    visible: sddm.canPowerOff
                    onActivated: sddm.powerOff()
                    KeyNavigation.tab: root.other ? userName.input : password.input
                }
            }

            Rectangle {
                width: 2 * root.u; height: parent.height
                color: root.ice; opacity: root.bright
                Rectangle { anchors.left: parent.right; width: 3 * root.u; height: parent.height; color: root.ember }
            }
        }

        // ember spilling over the edges while the gate is jolted
        Light {
            x: root.half - width / 2
            width: 180 * root.u
            height: root.height
            tint: root.ember
            strength: .55 * Math.min(1, root.jolt / 12)
            visible: root.jolt > 0
        }

        // --- name, field, message --------------------------------------------
        Item {
            id: panel
            anchors.fill: parent
            visible: root.primary
            opacity: root.arrive * (1 - Math.min(1, root.opened * 2.5))

            People {
                gate: root
                width: parent.width
                stands: root.nameBaseline
                visible: !root.other
            }

            Field {
                id: userName
                gate: root
                anchors.horizontalCenter: parent.horizontalCenter
                y: root.nameBaseline - 38 * root.u
                visible: root.other
                enabled: !root.checking
                placeholder: "User name"
                next: password.input
                onAccepted: password.takeFocus()
                onStep: by => root.choose(root.person + by)
            }

            Field {
                id: password
                gate: root
                anchors.horizontalCenter: parent.horizontalCenter
                y: root.fieldTop + (root.other ? 12 * root.u : 0)
                secret: true
                placeholder: "Password"
                busy: root.checking
                next: loginWord
                onAccepted: root.login()
                onStep: by => root.choose(root.person + by)
                onTextChanged: {
                    const more = text.length > root.typed
                    root.typed = text.length
                    if (text.length)
                        root.error = ""
                    if (more)
                        root.struck((text.length - 1) % 6)
                }
            }

            Word {
                id: loginWord
                gate: root
                text: "Log in"
                anchors.left: password.right
                anchors.leftMargin: 24 * root.u
                anchors.verticalCenter: password.verticalCenter
                visible: password.text !== "" && !root.checking
                onActivated: root.login()
                KeyNavigation.tab: sessionWord
            }

            Label {
                gate: root
                readonly property bool caps: root.error === "" && keyboard.capsLock
                anchors.horizontalCenter: parent.horizontalCenter
                y: password.y + password.height + 14 * root.u
                width: Math.min(implicitWidth, 760 * root.u)
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.WordWrap
                text: caps ? "Caps Lock is on" : root.error
                color: caps ? Qt.alpha(root.ice, .7) : root.ember
                font.pixelSize: Math.round(18 * root.u)
                Accessible.role: Accessible.AlertMessage
                Accessible.name: text
            }
        }
    }

    Component.onCompleted: {
        if (primary)
            focusField()
    }
}
