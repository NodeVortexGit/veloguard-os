// VeloGuardOS — the frame of the quick panel's Wi-Fi and Bluetooth pages: the
// header with its switch, the list, a link to the full settings.
import QtQuick
import Quickshell

Item {
    id: page
    required property var shell             // shell.qml's root: palette, back()
    property string title
    property bool there
    property bool on
    property string empty                   // said instead of the list
    property var rows: []
    property string settings                // the link's label
    property var pinned: []                 // keys of the rows that mustn't move
    signal switched()
    signal settingsWanted()
    signal picked(var row)
    signal more(var row)
    signal acted(var row, string id)
    signal answered(var row, string text)
    signal dismissed(var row)

    property string hoverKey: ""
    property string currentKey: ""          // the keyboard's row; none before the first key
    readonly property var unfolded: rows.find(row => !!row.fold) || null
    readonly property string foldState: unfolded ? unfolded.fold + " " + unfolded.key : ""

    implicitHeight: box.y + box.height + 8 + link.implicitHeight

    function repin() {
        const keys = rows.filter(row => !!row.fold).map(row => row.key)
        if (hoverKey !== "") keys.push(hoverKey)
        if (JSON.stringify(keys) !== JSON.stringify(pinned)) pinned = keys
    }
    // (emptied when the window closes; the page itself can live on)
    onRowsChanged: { if (!rows.length) currentKey = ""; repin() }
    onHoverKeyChanged: repin()
    // a closed fold gives the keyboard back to the list; a field takes it itself
    onFoldStateChanged: if (!unfolded || (unfolded.fold !== "password" && unfolded.fold !== "type")) box.forceActiveFocus()
    Component.onCompleted: {
        // the window takes its height from this page, before the first frame
        column.forceLayout()
        repin()
        box.forceActiveFocus()
    }

    function step(by) {
        const able = rows.filter(row => !row.heading && !row.gone)
        if (!able.length) return
        const at = able.findIndex(row => row.key === currentKey)
        currentKey = able[at < 0 ? 0 : Math.max(0, Math.min(able.length - 1, at + by))].key
        reveal(currentKey)
    }
    function reveal(key) {
        const item = repeater.itemAt(rows.findIndex(row => row.key === key))
        if (!item) return
        // (389: the list's height once there's anything to scroll)
        if (item.y < list.contentY) list.contentY = item.y
        else if (item.y + item.height > list.contentY + 389) list.contentY = item.y + item.height - 389
    }

    Item {
        width: parent.width; height: 30
        Rectangle {
            id: back
            visible: page.shell.fromPanel
            width: 30; height: 30
            color: backHit.containsMouse ? Qt.rgba(59 / 255, 91 / 255, 217 / 255, 0.45) : "transparent"
            Text { anchors.centerIn: parent; text: "󰅁"; color: page.shell.fg; font { family: page.shell.iconFont; pixelSize: 17 } }
            MouseArea { id: backHit; anchors.fill: parent; hoverEnabled: true; onClicked: page.shell.back() }
        }
        Text {
            x: back.visible ? 38 : 0; anchors.verticalCenter: parent.verticalCenter
            text: page.title; color: page.shell.fg; font.pixelSize: 15; font.bold: true
        }
        Rectangle {
            visible: page.there
            anchors { right: parent.right; verticalCenter: parent.verticalCenter }
            width: 40; height: 20
            color: page.on ? page.shell.accent : Qt.rgba(1, 1, 1, 0.10)
            border.width: 1
            border.color: page.on ? page.shell.accent2 : page.shell.edge
            Rectangle {
                x: page.on ? 23 : 3; y: 3
                width: 14; height: 14; color: "#ffffff"
                Behavior on x { NumberAnimation { duration: 120 } }
            }
        }
        MouseArea {
            visible: page.there
            anchors.right: parent.right
            width: 60; height: parent.height
            onClicked: page.switched()
        }
    }

    Rectangle {
        id: box
        y: 40; width: parent.width
        // not a ListView: its content height is a guess until all is laid out
        height: page.empty !== "" ? 184 : Math.max(184, Math.min(391, column.implicitHeight + 2))
        color: page.shell.tile
        border.width: 1
        border.color: page.shell.edge

        Keys.onPressed: event => {
            // (keys a field didn't want come through here too)
            if (!box.activeFocus) return
            const row = page.empty === "" ? page.rows.find(x => x.key === page.currentKey && !x.gone) : undefined
            const k = event.key
            if (k === Qt.Key_Escape && page.unfolded) page.dismissed(page.unfolded)
            else if (k === Qt.Key_Up) page.step(-1)
            else if (k === Qt.Key_Down) page.step(1)
            else if (k === Qt.Key_Return || k === Qt.Key_Enter || k === Qt.Key_Space) { if (row) page.picked(row) }
            else if (k === Qt.Key_Menu || k === Qt.Key_Right) { if (row) page.more(row) }
            else if ((k === Qt.Key_Left || k === Qt.Key_Backspace) && page.shell.fromPanel) page.shell.back()
            else return
            event.accepted = true
        }

        Flickable {
            id: list
            visible: page.empty === ""
            anchors { fill: parent; margins: 1 }
            clip: true
            boundsBehavior: Flickable.StopAtBounds
            contentWidth: width
            contentHeight: column.implicitHeight
            Column {
                id: column
                width: list.width
                move: Transition { NumberAnimation { properties: "y"; duration: 140; easing.type: Easing.OutCubic } }
                Repeater {
                    id: repeater
                    // by key: a row keeps its delegate (and a half-typed password) while its data changes
                    model: ScriptModel { objectProp: "key"; values: page.rows }
                    delegate: MenuRow {
                        id: line
                        required property var modelData
                        required property int index
                        readonly property string key: modelData.key
                        shell: page.shell
                        row: modelData
                        width: column.width
                        current: page.currentKey === key
                        onPicked: page.picked(modelData)
                        onMore: page.more(modelData)
                        onActed: id => page.acted(modelData, id)
                        onAnswered: text => page.answered(modelData, text)
                        onDismissed: page.dismissed(modelData)
                        // (what unfolds at the lower edge has to be seen)
                        onHeightChanged: if (current || modelData.fold) Qt.callLater(page.reveal, key)
                        HoverHandler {
                            onHoveredChanged: {
                                if (hovered) page.hoverKey = line.key
                                else if (page.hoverKey === line.key) page.hoverKey = ""
                            }
                        }
                        Component.onDestruction: if (page.hoverKey === key) page.hoverKey = ""
                    }
                }
            }
        }
        Rectangle {
            visible: list.visible && list.contentHeight > list.height
            anchors.right: list.right
            y: list.y + list.visibleArea.yPosition * list.height
            width: 3; height: list.visibleArea.heightRatio * list.height
            color: page.shell.accent2
        }
        Text {
            visible: page.empty !== ""
            anchors.centerIn: parent
            width: parent.width - 80
            horizontalAlignment: Text.AlignHCenter
            text: page.empty; color: page.shell.muted; font.pixelSize: 13; wrapMode: Text.WordWrap
        }
    }

    Text {
        id: link
        y: box.y + box.height + 8
        anchors.right: parent.right
        text: page.settings; color: linkHit.containsMouse ? page.shell.fg : page.shell.muted; font.pixelSize: 11
        MouseArea { id: linkHit; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: page.settingsWanted() }
    }
}
