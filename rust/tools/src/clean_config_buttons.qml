// ── VeloGuard (added by VeloGuardOS — veloguard-clean-config-buttons) ──
// The guard's own buttons, in this card's toggle and pill styles. Nothing
// else in Clean Config is changed.
Item {
    id: veloGuard

    visible: false
    property bool vpn: false
    property bool trusted: false
    property bool onNetwork: false
    property string network: ""
    property string guardText: "󰒘"
    property string guardClass: "ok"
    property string usage: ""
    property bool usageHigh: false

    function run(cmd: string): void {
        Quickshell.execDetached(["sh", "-c", cmd]);
        veloGuardRefresh.restart();
    }
    function open(cmd: string): void {
        Island.collapse();
        Quickshell.execDetached(["sh", "-c", cmd]);
    }

    Process {
        id: veloGuardState

        running: true
        command: ["veloguard-bar", "panel-state"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const d = JSON.parse(this.text);
                    veloGuard.vpn = d.vpn;
                    veloGuard.trusted = d.trusted;
                    veloGuard.onNetwork = d.onNetwork;
                    veloGuard.network = d.network;
                    veloGuard.guardText = d.guardText;
                    veloGuard.guardClass = d.guardClass;
                    veloGuard.usage = d.usage;
                    veloGuard.usageHigh = d.usageHigh;
                } catch (e) {}
            }
        }
    }

    Timer {
        id: veloGuardRefresh

        interval: 2500
        running: true
        repeat: true
        onTriggered: veloGuardState.running = true
    }
}

RowLayout {
    Layout.alignment: Qt.AlignHCenter
    spacing: Tokens.spacing.large

    QuickToggle {
        icon: "vpn_lock"
        label: veloGuard.vpn ? qsTr("VPN on") : qsTr("VPN off")
        checked: veloGuard.vpn
        onToggled: veloGuard.run(veloGuard.vpn ? "pkexec veloguard-vpn disconnect" : "pkexec veloguard-vpn connect")
    }

    QuickToggle {
        icon: "verified_user"
        label: !veloGuard.onNetwork ? qsTr("No network") : veloGuard.trusted ? qsTr("Trusted") : qsTr("Untrusted")
        checked: veloGuard.trusted
        onToggled: {
            if (veloGuard.onNetwork)
                veloGuard.run("pkexec veloguard-wifi-trust " + (veloGuard.trusted ? "untrust" : "trust"));
        }
    }
}

Flow {
    Layout.alignment: Qt.AlignHCenter
    Layout.preferredWidth: 340
    spacing: Tokens.spacing.small

    Repeater {
        model: [
            {
                icon: "shield",
                text: veloGuard.guardClass === "ok" || veloGuard.guardClass === "vpn-up" ? qsTr("Guard") : veloGuard.guardText,
                tone: veloGuard.guardClass,
                cmd: "veloguard-guard-menu"
            },
            {
                icon: "smart_toy",
                text: qsTr("AI agent"),
                tone: "ok",
                cmd: "veloguard-agent"
            },
            {
                icon: "data_usage",
                text: veloGuard.usage !== "" ? qsTr("AI %1").arg(veloGuard.usage) : qsTr("AI usage"),
                tone: veloGuard.usageHigh ? "update" : "ok",
                cmd: "veloguard-quickpanel --usage"
            }
        ]

        Item {
            id: veloGuardPill

            required property var modelData
            readonly property color tint: modelData.tone === "alert" || modelData.tone === "grant" ? Colours.palette.m3error
                : modelData.tone === "untrusted" || modelData.tone === "update" ? "#f2c66d" : DarkAccent.text

            implicitWidth: veloGuardPillRow.implicitWidth + Tokens.padding.medium * 2
            implicitHeight: veloGuardPillRow.implicitHeight + Tokens.padding.small * 2

            StyledRect {
                anchors.fill: parent
                radius: Tokens.rounding.full
                color: DarkAccent.surfaceHigh

                StateLayer {
                    radius: Tokens.rounding.full
                    onClicked: veloGuard.open(veloGuardPill.modelData.cmd)
                }
            }

            RowLayout {
                id: veloGuardPillRow

                anchors.centerIn: parent
                spacing: Tokens.spacing.extraSmall

                MaterialIcon {
                    text: veloGuardPill.modelData.icon
                    color: veloGuardPill.tint
                    fontStyle: Tokens.font.icon.builders.small.build()
                }

                StyledText {
                    text: veloGuardPill.modelData.text
                    color: veloGuardPill.tint
                    font: Tokens.font.body.small
                }
            }
        }
    }
}
// ── end VeloGuard ──
