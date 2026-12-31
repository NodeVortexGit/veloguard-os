// The shield and its network, the gate's lock. At rest it is the logo
// (desktop/art/veloguard.svg, whose coordinates are used here); each key charges
// the next node, a wrong password turns the links ember.
import QtQuick

Item {
    id: lock
    required property var gate
    required property real k        // pixels per unit of the SVG
    width: 212 * k
    height: 212 * k

    // the six ring nodes, clockwise from the top
    readonly property var nodes: [[0, -64], [39.84, -41], [39.84, 5], [0, 28], [-39.84, 5], [-39.84, -41]]
    readonly property color base: "#0b1728"
    readonly property color wire: mix("#ffffff", gate.ember, gate.flash)
    function mix(a, b, t) {
        const x = Qt.color(a), y = Qt.color(b)
        return Qt.rgba(x.r + (y.r - x.r) * t, x.g + (y.g - x.g) * t, x.b + (y.b - x.b) * t, 1)
    }
    // the SVG's (0, -104) is this item's top middle
    function px(x) { return (x + 106) * k }
    function py(y) { return (y + 104) * k }
    function tint(i) { return i % 3 === 0 ? gate.electric : i < 3 ? gate.ember : gate.cyan }

    Image { width: 106 * lock.k; height: lock.height; source: "shield-left.png"; mipmap: true }
    Image { x: 106 * lock.k; width: 106 * lock.k; height: lock.height; source: "shield-right.png"; mipmap: true }

    // a straight piece of the network, round at both ends
    component Wire: Rectangle {
        property real x1
        property real y1
        property real x2
        property real y2
        property real drawn: 1
        readonly property real length: Math.hypot(x2 - x1, y2 - y1) * lock.k
        height: 4.6 * lock.k
        width: length * drawn + height
        radius: height / 2
        color: lock.wire
        visible: drawn > 0
        antialiasing: true
        x: lock.px(x1) - radius
        y: lock.py(y1) - radius
        transform: Rotation {
            origin.x: radius; origin.y: radius
            angle: Math.atan2(y2 - y1, x2 - x1) * 180 / Math.PI
        }
    }
    component Dot: Rectangle {
        property real cx
        property real cy
        property real r
        x: lock.px(cx) - width / 2
        y: lock.py(cy) - width / 2
        width: 2 * r * lock.k
        height: width
        radius: width / 2
        antialiasing: true
    }

    Repeater {
        model: 6
        Wire {
            required property int index
            x1: lock.nodes[index][0]; y1: lock.nodes[index][1]
            x2: lock.nodes[(index + 1) % 6][0]; y2: lock.nodes[(index + 1) % 6][1]
            drawn: Math.max(0, Math.min(1, lock.gate.ringDraw * 6 - index))
        }
    }
    Repeater {
        model: 6
        Wire {
            required property int index
            readonly property var at: lock.nodes[index]
            x1: at[0] * .74; y1: -18 + (at[1] + 18) * .74
            x2: at[0] * .36; y2: -18 + (at[1] + 18) * .36
        }
    }

    Repeater {
        model: 6
        Item {
            id: node
            required property int index
            readonly property var at: lock.nodes[index]
            readonly property bool lit: lock.gate.typed > index
            property real level: .4     // of its colour
            property real size: 1.15
            property real way: 1        // the small light's, node to core

            Dot {
                cx: node.at[0]; cy: node.at[1]; r: 9.5
                scale: node.lit ? node.size : 1
                color: "#ffffff"
                Rectangle {
                    anchors.centerIn: parent
                    width: 9.8 * lock.k
                    height: width
                    radius: width / 2
                    antialiasing: true
                    color: node.lit ? lock.mix(lock.base, lock.tint(node.index), node.level) : lock.base
                }
            }
            Dot {
                cx: node.at[0] * (1 - node.way); cy: -18 + (node.at[1] + 18) * (1 - node.way); r: 4
                color: lock.mix(lock.tint(node.index), "#ffffff", .35)
                visible: node.way < 1 && node.lit
            }

            ParallelAnimation {
                id: strike
                SequentialAnimation {
                    NumberAnimation { target: node; property: "size"; from: 1; to: 1.45; duration: 80; easing.type: Easing.OutQuad }
                    NumberAnimation { target: node; property: "size"; to: 1.15; duration: 140; easing.type: Easing.OutBack }
                }
                NumberAnimation { target: node; property: "level"; from: 1; to: .4; duration: 900; easing.type: Easing.InQuad }
                NumberAnimation { target: node; property: "way"; from: lock.gate.motion ? 0 : 1; to: 1; duration: 170 }
            }
            Connections {
                target: lock.gate
                function onStruck(which) {
                    if (which === node.index) {
                        strike.restart()
                        core.tint = lock.tint(which)
                        blink.restart()
                    }
                }
            }
        }
    }

    Dot {
        id: core
        property color tint: "#ffffff"
        property real blinking: 0
        cx: 0; cy: -18; r: 9.5
        color: lock.mix("#ffffff", tint, blinking)
        scale: 1 + .35 * blinking
        SequentialAnimation {
            id: blink
            PauseAnimation { duration: 170 }
            NumberAnimation { target: core; property: "blinking"; to: 1; duration: 60 }
            NumberAnimation { target: core; property: "blinking"; to: 0; duration: 220 }
        }
    }
}
