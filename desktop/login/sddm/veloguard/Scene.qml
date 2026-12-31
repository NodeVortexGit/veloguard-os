// What both leaves show, over the whole screen: each leaf clips its own half of
// it, so they match at the seam and can simply slide apart.
import QtQuick
import QtQuick.Shapes

Item {
    id: scene
    required property var gate
    readonly property real u: gate.u
    readonly property real middle: width / 2

    // --- the picture and its veils ---------------------------------------------
    Rectangle {
        anchors.fill: parent
        gradient: Gradient {
            GradientStop { position: 0; color: scene.gate.night }
            GradientStop { position: 1; color: scene.gate.deep }
        }
    }
    Image {
        // larger than the screen and held at its top, so that the aurora's
        // ember ribbon passes below the field and its message
        width: parent.width * 1.15
        height: parent.height * 1.15
        x: (scene.gate.drift * .02 - .075) * parent.width
        source: scene.gate.picture
        fillMode: Image.PreserveAspectCrop
        verticalAlignment: Image.AlignTop
        mipmap: true
    }
    Rectangle {
        anchors.fill: parent
        color: Qt.alpha(scene.gate.night, .3)
    }
    Rectangle {
        width: parent.width
        height: parent.height * .25
        gradient: Gradient {
            GradientStop { position: 0; color: Qt.alpha(scene.gate.night, .45) }
            GradientStop { position: 1; color: Qt.alpha(scene.gate.night, 0) }
        }
    }
    Rectangle {
        anchors.bottom: parent.bottom
        width: parent.width
        height: parent.height * .35
        gradient: Gradient {
            GradientStop { position: 0; color: Qt.alpha(scene.gate.night, 0) }
            GradientStop { position: 1; color: Qt.alpha(scene.gate.night, .6) }
        }
    }

    // --- the gate and its lock (the primary screen's) --------------------------
    Item {
        anchors.fill: parent
        visible: scene.gate.primary

        // a wide, soft shade behind name, field and message: the aurora is too
        // bright there for text
        Shape {
            x: scene.middle - width / 2
            y: scene.gate.fieldTop - height / 2
            width: 1200 * scene.u
            height: width
            transform: Scale { origin.y: 600 * scene.u; yScale: .42 }
            ShapePath {
                strokeWidth: -1
                fillGradient: RadialGradient {
                    centerX: 600 * scene.u; centerY: centerX
                    focalX: centerX; focalY: centerY
                    centerRadius: centerX
                    GradientStop { position: 0; color: Qt.alpha(scene.gate.night, .6) }
                    GradientStop { position: .35; color: Qt.alpha(scene.gate.night, .5) }
                    GradientStop { position: .7; color: Qt.alpha(scene.gate.night, .2) }
                    GradientStop { position: 1; color: Qt.alpha(scene.gate.night, 0) }
                }
                PathAngleArc {
                    centerX: 600 * scene.u; centerY: centerX
                    radiusX: centerX; radiusY: centerX
                    sweepAngle: 360
                }
            }
        }

        Shape {
            x: scene.middle - 310 * scene.u
            y: scene.gate.shieldY - 310 * scene.u
            width: 620 * scene.u
            height: width
            ShapePath {
                strokeWidth: -1
                fillGradient: RadialGradient {
                    centerX: 310 * scene.u; centerY: centerX
                    focalX: centerX; focalY: centerY
                    centerRadius: centerX
                    GradientStop { position: 0; color: Qt.alpha(scene.gate.electric, .22) }
                    GradientStop { position: 1; color: Qt.alpha(scene.gate.electric, 0) }
                }
                PathAngleArc {
                    centerX: 310 * scene.u; centerY: centerX
                    radiusX: centerX; radiusY: centerX
                    sweepAngle: 360
                }
            }
        }

        // the seam: down to the shield, and on below it where no name or field is
        Seam {
            from: scene.gate.narrow ? clockLine.under : 0
            to: scene.gate.shieldY
            light: from - 160 * scene.u + scene.gate.run * (to - from + 160 * scene.u)
            tail: false
        }
        Seam {
            from: scene.gate.tip
            to: scene.gate.nameBaseline - 46 * scene.u
            light: scene.height - scene.gate.run * (scene.height - scene.gate.shieldY)
            tail: true
        }
        Seam {
            from: scene.gate.messageTop + 40 * scene.u
            to: scene.height
            light: scene.height - scene.gate.run * (scene.height - scene.gate.shieldY)
            tail: true
        }

        Lock {
            gate: scene.gate
            k: scene.gate.shieldHeight / 212
            x: scene.middle - width / 2
            y: scene.gate.shieldY - scene.gate.shieldHeight / 2
        }
    }

    component Seam: Item {
        property real from
        property real to
        property real light         // where the running light starts
        property bool tail          // it runs upwards: bright end on top
        // on whole pixels: between two of them, neither leaf would draw it
        x: Math.floor(scene.middle - width / 2)
        y: from
        width: Math.max(1, Math.round(scene.u))
        height: Math.max(0, to - from)
        Rectangle {
            anchors.fill: parent
            color: Qt.alpha(scene.gate.ice, .14)
        }
        Item {      // the running light, wider than the seam but cut off at its ends
            visible: scene.gate.checking && scene.gate.motion
            x: -parent.width
            width: 3 * parent.width
            height: parent.height
            clip: true
            Rectangle {
                y: light - from
                width: parent.width
                height: 160 * scene.u
                gradient: Gradient {
                    GradientStop { position: 0; color: Qt.alpha(scene.gate.cyan, tail ? 1 : 0) }
                    GradientStop { position: 1; color: Qt.alpha(scene.gate.cyan, tail ? 0 : 1) }
                }
            }
        }
    }

    // --- the clock ---------------------------------------------------------------
    readonly property var locale: Qt.locale()
    readonly property bool twelve: /a/i.test(locale.timeFormat(Locale.ShortFormat))
    readonly property int hour: gate.now.getHours()
    readonly property string hours: twelve ? String(hour % 12 || 12) : String(hour).padStart(2, "0")
    readonly property string minutes: String(gate.now.getMinutes()).padStart(2, "0")
    readonly property string ampm: twelve ? (hour < 12 ? locale.amText : locale.pmText) : ""
    readonly property string weekday: capital(locale.dayName(gate.now.getDay(), Locale.LongFormat))
    // the locale's long date, less the weekday and the year
    readonly property string day: capital(locale.toString(gate.now, locale.dateFormat(Locale.LongFormat)
        .replace(/'[^']*'\.?|dddd|y+[^dMy\s,']*/g, "").replace(/^[\s,.\-\/]+|[\s,\-\/]+$/g, "").replace(/\s*,\s*,/g, ",")))
    function capital(text) { return text.charAt(0).toUpperCase() + text.slice(1) }

    // beside the shield: hours on the left leaf, minutes on the right
    Item {
        anchors.fill: parent
        visible: scene.gate.primary && !scene.gate.narrow
        // the ink, not the text's box, keeps the distances
        readonly property real edge: scene.gate.shieldHeight * 94 / 212 + 120 * scene.u
        readonly property real stands: scene.gate.shieldY + digits.tightBoundingRect.height / 2

        Ink {
            id: hoursText
            text: scene.hours
            inkRight: scene.middle - parent.edge
            line: parent.stands
            size: 230; weight: Font.ExtraBold; strength: .92
        }
        Ink {
            id: minutesText
            text: scene.minutes
            inkLeft: scene.middle + parent.edge
            line: parent.stands
            size: 230; weight: Font.ExtraBold; strength: .92
        }
        Ink {
            text: scene.ampm
            inkLeft: minutesText.inkLeft + minutesText.inkWidth + 16 * scene.u
            line: parent.stands
            size: 40; strength: .7
        }
        Ink {
            text: scene.weekday
            inkRight: hoursText.inkRight
            line: parent.stands + 54 * scene.u
            size: 26; strength: .7
        }
        Ink {
            text: scene.day
            inkLeft: minutesText.inkLeft
            line: parent.stands + 54 * scene.u
            size: 26; strength: .7
        }
    }

    // one line: above the shield on a narrow screen, alone on the other monitors
    Item {
        id: clockLine
        readonly property real size: scene.gate.primary ? 120 : 230
        // the date's baseline ends 40u above the shield
        readonly property real dateBaseline: scene.gate.primary
            ? scene.gate.shieldY - scene.gate.shieldHeight / 2 - 40 * scene.u
            : scene.gate.shieldY + 100 * scene.u
        readonly property real timeBaseline: dateBaseline - 54 * scene.u
        readonly property real under: dateBaseline + 16 * scene.u
        anchors.fill: parent
        visible: scene.gate.narrow || !scene.gate.primary

        Ink {
            id: time
            text: scene.hours + ":" + scene.minutes
            inkLeft: scene.middle - inkWidth / 2
            line: clockLine.timeBaseline
            size: clockLine.size; weight: Font.ExtraBold; strength: .92
        }
        Ink {
            text: scene.ampm
            inkLeft: time.inkLeft + time.inkWidth + 12 * scene.u
            line: clockLine.timeBaseline
            size: 32; strength: .7
        }
        Ink {
            text: scene.weekday + ", " + scene.day
            inkLeft: scene.middle - inkWidth / 2
            line: clockLine.dateBaseline
            size: 26; strength: .7
        }
    }

    TextMetrics {
        id: digits
        font.family: scene.gate.face
        font.pixelSize: Math.round(230 * scene.u)
        font.weight: Font.ExtraBold
        text: "0"
    }

    // a line of text placed by its ink: left or right edge, and baseline
    component Ink: Label {
        id: ink
        property real inkLeft
        property real inkRight: inkLeft + inkWidth
        property real line
        property real size
        property int weight: Font.Normal
        property real strength: 1
        readonly property real inkWidth: metrics.tightBoundingRect.width
        gate: scene.gate
        x: (inkRight === inkLeft + inkWidth ? inkLeft : inkRight - inkWidth) - metrics.tightBoundingRect.x
        y: line - baselineOffset
        color: Qt.alpha(scene.gate.ice, strength)
        font.pixelSize: Math.round(size * scene.u)
        font.weight: weight
        // the clock's corners stay sharp
        renderType: size > 100 ? Text.CurveRendering : Text.QtRendering
        TextMetrics { id: metrics; font: ink.font; text: ink.text }
    }
}
