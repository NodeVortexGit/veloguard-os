// Who is logging in: the one account's name, or the accounts in a row with the
// current one in the middle and "Someone else" at the end.
import QtQuick

Item {
    id: row
    required property var gate
    required property real stands
    readonly property var names: gate.people.map(p => p.shown).concat(gate.people.length > 1 ? ["Someone else"] : [])

    Row {
        id: line
        spacing: 44 * row.gate.u
        // the current name's middle on the screen's
        property Item current
        x: row.width / 2 - (current ? current.x + current.width / 2 : 0)

        Repeater {
            model: row.names
            Item {
                id: entry
                required property int index
                required property string modelData
                readonly property bool chosen: index === row.gate.person
                // five at most
                visible: Math.abs(index - row.gate.person) <= 2
                width: label.width
                height: 1
                onChosenChanged: if (chosen) line.current = entry
                Component.onCompleted: if (chosen) line.current = entry

                Label {
                    id: label
                    gate: row.gate
                    y: row.stands - baselineOffset
                    width: Math.min(implicitWidth, (entry.chosen ? 640 : 280) * gate.u)
                    elide: Text.ElideRight
                    text: entry.modelData
                    opacity: entry.chosen ? 1 : .35
                    font.pixelSize: Math.round((entry.chosen ? 40 : 26) * gate.u)
                    font.weight: Font.Medium
                    Accessible.role: Accessible.Button
                    Accessible.name: text
                    Accessible.onPressAction: row.gate.choose(entry.index)
                    MouseArea {
                        anchors.fill: parent
                        onClicked: row.gate.choose(entry.index)
                    }
                }
            }
        }
    }
}
