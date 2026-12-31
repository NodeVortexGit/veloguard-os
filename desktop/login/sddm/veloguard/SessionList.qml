// The sessions to start, opened above the session's word.
import QtQuick

Rectangle {
    id: list
    required property var gate
    property bool shown: false
    property int at: 0
    signal picked(int index)
    signal closed()

    visible: shown
    width: column.width + 2 * border.width
    height: column.height + 16 * gate.u
    color: Qt.alpha(gate.deep, .94)
    border.width: Math.max(1, Math.round(gate.u))
    border.color: Qt.alpha(gate.electric, .45)

    onShownChanged: if (shown) {
        at = gate.session
        forceActiveFocus()
    }
    Keys.onPressed: event => {
        gate.wake()
        const count = gate.sessions.length
        event.accepted = true
        if (event.key === Qt.Key_Up || event.key === Qt.Key_Backtab) {
            at = (at + count - 1) % count
        } else if (event.key === Qt.Key_Down || event.key === Qt.Key_Tab) {
            at = (at + 1) % count
        } else if (event.key === Qt.Key_Return || event.key === Qt.Key_Enter || event.key === Qt.Key_Space) {
            shown = false
            picked(at)
        } else if (event.key === Qt.Key_Escape) {
            shown = false
            closed()
        }
    }

    Column {
        id: column
        x: list.border.width
        y: 8 * list.gate.u
        width: Math.max(260 * list.gate.u, widest.width + 30 * list.gate.u)
        Repeater {
            model: list.gate.sessions
            Rectangle {
                required property int index
                required property string modelData
                width: column.width
                height: 40 * list.gate.u
                color: index === list.at ? Qt.alpha(list.gate.electric, .18) : "transparent"
                Accessible.role: Accessible.ListItem
                Accessible.name: modelData
                Text {
                    x: 15 * list.gate.u
                    anchors.verticalCenter: parent.verticalCenter
                    text: parent.modelData
                    textFormat: Text.PlainText
                    color: parent.index === list.gate.session ? list.gate.cyan : list.gate.ice
                    font.family: list.gate.face
                    font.pixelSize: Math.round(20 * list.gate.u)
                }
                MouseArea {
                    anchors.fill: parent
                    hoverEnabled: true
                    onEntered: list.at = parent.index
                    onClicked: {
                        list.shown = false
                        list.picked(parent.index)
                    }
                }
            }
        }
    }
    TextMetrics {
        id: widest
        font.family: list.gate.face
        font.pixelSize: Math.round(20 * list.gate.u)
        text: list.gate.sessions.reduce((a, b) => b.length > a.length ? b : a, "")
    }
}
