// A word that does something: the screen's only kind of button.
import QtQuick

Item {
    id: word
    required property var gate
    property alias text: label.text
    signal activated()

    implicitWidth: label.implicitWidth
    implicitHeight: label.implicitHeight
    activeFocusOnTab: true
    Accessible.role: Accessible.Button
    Accessible.name: text
    Accessible.onPressAction: activated()

    Label {
        id: label
        gate: word.gate
        color: Qt.alpha(gate.ice, mouse.containsMouse || word.activeFocus ? 1 : .7)
        font.pixelSize: Math.round(20 * gate.u)
    }
    Rectangle {
        anchors.top: label.bottom
        anchors.topMargin: 4 * word.gate.u
        width: label.width
        height: Math.max(2, 2 * word.gate.u)
        color: word.gate.cyan
        visible: word.activeFocus
    }
    MouseArea {
        id: mouse
        anchors.fill: parent
        anchors.margins: -10 * word.gate.u
        hoverEnabled: true
        onClicked: word.activated()
    }
    Keys.onPressed: event => {
        gate.wake()
        if (event.key === Qt.Key_Return || event.key === Qt.Key_Enter || event.key === Qt.Key_Space) {
            event.accepted = true
            activated()
        } else if (event.key === Qt.Key_Escape) {
            event.accepted = true
            gate.focusField()
        }
    }
}
