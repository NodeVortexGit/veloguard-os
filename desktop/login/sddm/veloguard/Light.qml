// A soft upright band of light, brightest down its middle.
import QtQuick

Rectangle {
    property color tint
    property real strength
    gradient: Gradient {
        orientation: Gradient.Horizontal
        GradientStop { position: 0; color: Qt.alpha(tint, 0) }
        GradientStop { position: .5; color: Qt.alpha(tint, strength) }
        GradientStop { position: 1; color: Qt.alpha(tint, 0) }
    }
}
