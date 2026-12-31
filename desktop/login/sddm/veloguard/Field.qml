// A line to type on, no box: the password's, and the user name's.
import QtQuick

Item {
    id: field
    required property var gate
    property alias input: input
    property alias text: input.text
    property string placeholder
    property bool secret: false
    property bool busy: false
    property Item next           // Tab
    signal accepted()
    signal step(int by)         // Left/Right with nothing typed: another person

    function takeFocus() { input.forceActiveFocus() }

    width: 400 * gate.u
    height: 52 * gate.u

    Item {
        anchors.fill: parent
        opacity: field.busy ? .45 : 1

        TextInput {
            id: input
            anchors.fill: parent
            anchors.bottomMargin: 4 * field.gate.u
            clip: true
            focus: true
            activeFocusOnTab: true
            KeyNavigation.tab: field.next
            readOnly: field.busy
            horizontalAlignment: TextInput.AlignHCenter
            verticalAlignment: TextInput.AlignVCenter
            echoMode: field.secret ? TextInput.Password : TextInput.Normal
            passwordCharacter: "•"
            passwordMaskDelay: 0
            inputMethodHints: field.secret ? Qt.ImhSensitiveData | Qt.ImhNoPredictiveText : Qt.ImhNoAutoUppercase
            color: field.gate.ice
            selectionColor: field.gate.electric
            font.family: field.gate.face
            font.pixelSize: Math.round((field.secret ? 36 : 22) * field.gate.u)
            font.letterSpacing: field.secret ? 6 * field.gate.u : 0
            cursorDelegate: Item {
                width: Math.max(1, Math.round(2 * field.gate.u))
                visible: input.activeFocus && input.text !== "" && !field.busy
                Rectangle {
                    anchors.centerIn: parent
                    width: parent.width
                    height: 24 * field.gate.u
                    color: field.gate.cyan
                }
            }
            Accessible.name: field.placeholder
            Accessible.passwordEdit: field.secret
            Keys.onPressed: event => {
                field.gate.wake()
                if (event.key === Qt.Key_Return || event.key === Qt.Key_Enter) {
                    event.accepted = true
                    if (!field.busy)
                        field.accepted()
                } else if (input.text === "" && !field.busy && (event.key === Qt.Key_Left || event.key === Qt.Key_Right)) {
                    event.accepted = true
                    field.step(event.key === Qt.Key_Left ? -1 : 1)
                } else if (event.key === Qt.Key_Escape && !field.busy) {
                    event.accepted = true
                    input.text = ""
                }
            }
        }

        Label {
            gate: field.gate
            anchors.centerIn: input
            visible: input.text === ""
            text: field.placeholder
            color: Qt.alpha(gate.ice, .65)
            font.pixelSize: Math.round(20 * gate.u)
        }

        Rectangle {
            anchors.bottom: parent.bottom
            width: parent.width
            height: Math.max(1, 2 * field.gate.u)
            color: Qt.alpha(field.gate.ice, .25)
        }
        // with focus, the gate's own colours grow over the line from its middle
        Item {
            anchors.bottom: parent.bottom
            anchors.horizontalCenter: parent.horizontalCenter
            width: input.activeFocus ? field.width : 0
            height: Math.max(1, 2 * field.gate.u)
            clip: true
            Behavior on width { NumberAnimation { duration: 260; easing.type: Easing.OutCubic } }
            Rectangle {
                anchors.horizontalCenter: parent.horizontalCenter
                width: field.width
                height: parent.height
                gradient: Gradient {
                    orientation: Gradient.Horizontal
                    GradientStop { position: 0; color: field.gate.electric }
                    GradientStop { position: .5; color: field.gate.cyan }
                    GradientStop { position: 1; color: field.gate.ember }
                }
            }
        }
    }
}
