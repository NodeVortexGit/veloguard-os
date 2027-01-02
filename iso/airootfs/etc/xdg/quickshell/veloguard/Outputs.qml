// VeloGuardOS — where the sound can go (speakers, earbuds, a TV …) as tiles:
// the changer in the sound pop-up and in the quick panel. It only shows and
// asks; SoundPopup.qml knows the outputs and does the switching.
import QtQuick

Item {
    id: o
    required property var shell             // shell.qml's root: palette
    property var outputs: []                // [{id, name, kind, active}]
    property string pending: ""             // just picked, not yet confirmed
    signal chosen(string id)

    // (the computer's own speakers: the computer; a speaker is one that stands for itself)
    readonly property var icons: ({ laptop: "󰌢", computer: "󰟀", speakers: "󰓃", bluetooth: "󰓃", headphones: "󰋋", headset: "󰋎",
                                    buds: "󱡏", tv: "󰔂", usb: "󰕓", digital: "󱊸", car: "󰄋" })
    function iconFor(kind) { return icons[kind] || "󰕾" }

    // two or four sit evenly in two columns
    readonly property int columns: outputs.length === 2 || outputs.length === 4 ? 2 : 3
    readonly property int rows: Math.ceil(outputs.length / columns)
    readonly property int tileH: 64
    implicitHeight: rows ? rows * (tileH + 6) - 6 : 0

    Grid {
        columns: o.columns
        spacing: 6
        Repeater {
            model: o.outputs
            delegate: Rectangle {
                id: t
                required property var modelData
                readonly property bool on: o.pending !== "" ? modelData.id === o.pending : !!modelData.active
                readonly property color ink: on ? "#ffffff" : o.shell.fg
                width: (o.width - 6 * (o.columns - 1)) / o.columns
                height: o.tileH
                color: on ? Qt.rgba(59 / 255, 91 / 255, 217 / 255, 0.78)
                     : m.containsMouse ? Qt.rgba(59 / 255, 91 / 255, 217 / 255, 0.45) : o.shell.tile
                border.color: on ? o.shell.accent2 : o.shell.edge
                border.width: 1
                // the name under the icon has the tile's whole width: a device's name is what tells it apart
                Column {
                    anchors.centerIn: parent
                    width: parent.width - 12
                    spacing: 3
                    Text { text: o.iconFor(t.modelData.kind); color: t.ink; width: parent.width; horizontalAlignment: Text.AlignHCenter
                           font { family: o.shell.iconFont; pixelSize: 19 } }
                    Text { text: t.modelData.name; textFormat: Text.PlainText; color: t.ink; font.pixelSize: 11
                           width: parent.width; horizontalAlignment: Text.AlignHCenter
                           wrapMode: Text.Wrap; maximumLineCount: 2; elide: Text.ElideRight; lineHeight: 0.95 }
                }
                MouseArea { id: m; anchors.fill: parent; hoverEnabled: true; onClicked: if (!t.on) o.chosen(t.modelData.id) }
            }
        }
    }
}
