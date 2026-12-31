// Text on the picture, with a soft dark shadow for contrast: faint copies all
// round it, since nothing here can blur.
import QtQuick

Text {
    id: label
    required property var gate
    property real soft: Math.max(1, Math.min(font.pixelSize / 24, 3 * gate.u))
    color: gate.ice
    font.family: gate.face
    textFormat: Text.PlainText

    Repeater {
        model: 16
        Text {
            required property int index
            readonly property real far: label.soft * (index < 8 ? 1 : 2)
            z: -1
            x: far * Math.cos(index * Math.PI / 4)
            y: far * Math.sin(index * Math.PI / 4) + label.soft / 2
            width: label.width
            text: label.text
            font: label.font
            textFormat: label.textFormat
            renderType: label.renderType
            horizontalAlignment: label.horizontalAlignment
            wrapMode: label.wrapMode
            elide: label.elide
            color: label.gate.night
            opacity: index < 8 ? .07 : .035
        }
    }
}
