// VeloGuardOS — one row of the Wi-Fi or Bluetooth menu, with what unfolds under
// it: buttons, a password or code field, a code to compare.
import QtQuick
import Quickshell

Item {
    id: r
    required property var shell             // shell.qml's root: palette
    required property var row               // a plain object, see MenuPage.qml's users
    property bool current: false            // the keyboard's position
    signal picked()
    signal more()
    signal acted(string id)
    signal answered(string text)
    signal dismissed()

    readonly property bool heading: !!row.heading
    readonly property bool filled: !heading && !!row.on
    readonly property color ink: filled ? "#ffffff" : shell.fg
    readonly property color faint: filled ? Qt.rgba(1, 1, 1, 0.75) : shell.muted
    readonly property string code: !row.code ? "" : row.code.length === 6 ? row.code.slice(0, 3) + " " + row.code.slice(3) : row.code

    implicitHeight: heading ? 28 : 46 + (unfold.active ? unfold.height + 10 : 0)
    height: implicitHeight
    opacity: row.gone ? 0.45 : 1

    Rectangle {
        anchors.fill: parent
        color: r.filled ? Qt.rgba(59 / 255, 91 / 255, 217 / 255, 0.78)
             : !r.heading && (r.current || !!r.row.fold || (over.hovered && !r.row.gone)) ? Qt.rgba(59 / 255, 91 / 255, 217 / 255, 0.30) : "transparent"
        // (two connected devices are two rows)
        Rectangle { visible: r.filled; anchors.bottom: parent.bottom; width: parent.width; height: 1; color: Qt.rgba(1, 1, 1, 0.16) }
    }
    HoverHandler { id: over }

    Text {
        visible: r.heading
        x: 14; width: parent.width - 28; height: parent.height; verticalAlignment: Text.AlignVCenter
        text: r.row.name; textFormat: Text.PlainText; color: r.shell.muted; elide: Text.ElideRight; font.pixelSize: 11
    }

    Item {
        visible: !r.heading
        width: parent.width; height: 46
        Text {
            width: 44; height: parent.height
            horizontalAlignment: Text.AlignHCenter; verticalAlignment: Text.AlignVCenter
            text: r.row.icon || ""; color: r.ink
            font { family: r.shell.iconFont; pixelSize: 18 }
        }
        Column {
            x: 44; width: parent.width - x - (side.width ? side.width + 22 : 14)
            anchors.verticalCenter: parent.verticalCenter
            // (names come over the air: never markup, never a second line)
            Text { width: parent.width; text: r.row.name; textFormat: Text.PlainText; color: r.ink
                   font.pixelSize: 13; elide: Text.ElideRight; maximumLineCount: 1 }
            Text { visible: !!r.row.note; width: parent.width; text: r.row.note || ""; textFormat: Text.PlainText
                   color: r.row.bad ? "#f26d7d" : r.faint; font.pixelSize: 11; elide: Text.ElideRight; maximumLineCount: 1 }
        }
        Row {
            id: side
            anchors { right: parent.right; rightMargin: 14; verticalCenter: parent.verticalCenter }
            spacing: 8
            Row {
                readonly property bool low: r.row.percent <= 20
                visible: !r.heading && r.row.percent >= 0
                anchors.verticalCenter: parent.verticalCenter
                spacing: 3
                Text { anchors.verticalCenter: parent.verticalCenter; text: r.row.percent + "%"; color: r.faint; font.pixelSize: 11 }
                Text { anchors.verticalCenter: parent.verticalCenter; text: parent.low ? "󰁻" : "󰁹"; color: parent.low ? "#f26d7d" : r.faint
                       font { family: r.shell.iconFont; pixelSize: 11 } }
            }
            Text { visible: !!r.row.mark; anchors.verticalCenter: parent.verticalCenter; text: r.row.mark || ""; color: r.faint
                   font { family: r.shell.iconFont; pixelSize: 14 } }
        }
        MouseArea {
            anchors.fill: parent
            enabled: !r.row.gone
            acceptedButtons: Qt.LeftButton | Qt.RightButton
            onClicked: m => { if (m.button === Qt.RightButton) r.more(); else r.picked() }
        }
    }

    // only while asked for: what's typed lives as long as the fold
    Loader {
        id: unfold
        readonly property string fold: r.heading ? "" : r.row.fold || ""
        active: fold !== ""
        x: 44; y: 46; width: r.width - 58
        sourceComponent: fold === "actions" ? actions : fold === "password" || fold === "type" ? field
                       : fold === "confirm" || fold === "show" ? compare : null
    }

    Loader {
        active: !!r.row.busy
        anchors.bottom: parent.bottom
        width: parent.width; height: 2
        sourceComponent: Item {
            Rectangle {
                id: piece
                width: parent.width * 0.3; height: 2; color: r.shell.accent2
                SequentialAnimation on x {
                    loops: Animation.Infinite
                    NumberAnimation { from: 0; to: r.width - piece.width; duration: 1100 }
                    NumberAnimation { from: r.width - piece.width; to: 0; duration: 1100 }
                }
            }
        }
    }

    Component {
        id: actions
        Row {
            spacing: 6
            Repeater {
                // (kept while the row's data is replaced under a pressed button)
                model: ScriptModel { objectProp: "id"; values: r.row.actions || [] }
                delegate: Button {
                    required property var modelData
                    label: modelData.label
                    onClicked: r.acted(modelData.id)
                }
            }
        }
    }

    Component {
        id: field
        Column {
            id: f
            readonly property bool secret: r.row.fold === "password"
            readonly property bool bad: !!r.row.bad
            property bool shown: false
            spacing: 8
            onBadChanged: if (bad) { input.forceActiveFocus(); input.selectAll() }
            function submit() { if (input.text !== "") r.answered(input.text) }

            Text { visible: !f.secret; width: parent.width; text: r.row.ask || ""; color: r.ink
                   font.pixelSize: 12; wrapMode: Text.WordWrap }
            Row {
                spacing: 6
                Rectangle {
                    width: f.width - go.width - 6 - (f.secret ? eye.width + 6 : 0); height: 32
                    color: Qt.rgba(1, 1, 1, 0.07)
                    border.width: 1
                    border.color: input.activeFocus ? r.shell.accent2 : r.shell.edge
                    TextInput {
                        id: input
                        anchors { fill: parent; leftMargin: 10; rightMargin: 10 }
                        verticalAlignment: TextInput.AlignVCenter
                        clip: true
                        echoMode: f.secret && !f.shown ? TextInput.Password : TextInput.Normal
                        inputMethodHints: f.secret ? Qt.ImhSensitiveData | Qt.ImhNoPredictiveText : Qt.ImhNone
                        color: r.ink; font.pixelSize: 12
                        selectByMouse: true
                        selectionColor: r.shell.accent; selectedTextColor: "#ffffff"
                        // (handled here, or Enter would reach the list too)
                        Keys.onReturnPressed: f.submit()
                        Keys.onEnterPressed: f.submit()
                        Keys.onEscapePressed: r.dismissed()
                        Component.onCompleted: forceActiveFocus()
                        Text {
                            anchors.fill: parent; verticalAlignment: Text.AlignVCenter
                            visible: input.text === ""
                            text: f.secret ? "Password" : "Code"; color: r.faint; font.pixelSize: 12
                        }
                    }
                }
                Button { id: eye; visible: f.secret; width: 32; label: f.shown ? "󰈉" : "󰈈"; glyph: true; onClicked: f.shown = !f.shown }
                Button { id: go; primary: true; label: f.secret ? "Connect" : "OK"; onClicked: f.submit() }
            }
        }
    }

    Component {
        id: compare
        Column {
            id: c
            readonly property bool ask: r.row.fold === "confirm"
            spacing: 8
            Text { width: parent.width; color: r.ink; font.pixelSize: 12; wrapMode: Text.WordWrap
                   text: c.ask ? "Does the device show this code?" : "Type this code on the device, then press Enter there." }
            Text { text: r.code; textFormat: Text.PlainText; color: r.ink; font { pixelSize: 22; bold: true; letterSpacing: 2 } }
            Row {
                spacing: 6
                Button { visible: c.ask; primary: true; label: "Yes"; onClicked: r.answered("yes") }
                Button { visible: c.ask; label: "No"; onClicked: r.answered("no") }
                Button { visible: !c.ask; label: "Cancel"; onClicked: r.dismissed() }
            }
        }
    }

    component Button: Rectangle {
        id: b
        property string label
        property bool primary: false
        property bool glyph: false
        signal clicked()
        implicitWidth: caption.implicitWidth + 28
        implicitHeight: 32
        color: hit.containsMouse ? Qt.rgba(59 / 255, 91 / 255, 217 / 255, 0.45)
             : r.filled ? Qt.rgba(1, 1, 1, 0.14) : primary ? r.shell.accent : r.shell.tile
        border.width: 1
        border.color: r.filled ? Qt.rgba(1, 1, 1, 0.35) : r.shell.edge
        Text {
            id: caption
            anchors.centerIn: parent
            text: b.label; color: b.primary || r.filled ? "#ffffff" : r.shell.fg
            font.family: b.glyph ? r.shell.iconFont : Qt.application.font.family
            font.pixelSize: 12
        }
        MouseArea { id: hit; anchors.fill: parent; hoverEnabled: true; onClicked: b.clicked() }
    }
}
