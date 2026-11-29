/* VeloGuardOS — "AI agents" installer page (loaded by notesqml@veloguardagents).
 *
 * Which AI coding agents to install. Each one becomes a brain the guard can
 * think with (veloguard-agent set <agent>) and gets VeloGuard's plugin: the
 * guard's tools, its rules, and a check before every shell command and edit.
 * Claude Code, Codex and Kimi Code are ticked by default.
 *
 * And your standing instructions for the agent (optional): one prompt that
 * every brain gets, so it stays when you switch agents.
 *
 * Global Storage it writes (read by shellprocess@veloguardagents):
 *   veloguard_agents   space-separated agent ids, or "none"
 *   veloguard_prompt   the instructions as base64 (UTF-8), or "none" — base64
 *                      so no text of yours ever reaches the installer's shell
 * Colours: theme.js.
 */
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import io.calamares.core 1.0
import "theme.js" as Theme

Pane {
    id: page
    padding: 20

    background: Rectangle { color: Theme.bg }
    palette.window: Theme.bg
    palette.windowText: Theme.fg
    palette.text: Theme.fg
    palette.base: Theme.deep
    palette.button: Theme.deep
    palette.buttonText: Theme.fg
    palette.highlight: Theme.accent
    palette.highlightedText: Theme.deep
    palette.mid: Theme.line
    palette.dark: Theme.line

    ListModel {
        id: agents
        ListElement { key: "claude-code"; name: "Claude Code"; vendor: "Anthropic"; on: true
            note: "Anthropic's coding agent. Sign in with your Claude account the first time you open it." }
        ListElement { key: "codex"; name: "Codex"; vendor: "OpenAI"; on: true
            note: "OpenAI's coding agent (from the Arch repos). Sign in with ChatGPT or an API key." }
        ListElement { key: "kimi"; name: "Kimi Code"; vendor: "Moonshot AI"; on: true
            note: "Moonshot's coding agent. Sign in with your Kimi account." }
        ListElement { key: "hermes"; name: "Hermes Agent"; vendor: "Nous Research"; on: false
            note: "Nous Research's agent; works with many model providers (OpenRouter, Nous, Anthropic…)." }
        ListElement { key: "openclaw"; name: "OpenClaw"; vendor: "OpenClaw"; on: false
            note: "A personal agent that can also talk to you through chat apps." }
    }

    function save() {
        var picked = []
        for (var i = 0; i < agents.count; ++i) if (agents.get(i).on) picked.push(agents.get(i).key)
        Global.insert("veloguard_agents", picked.length ? picked.join(" ") : "none")
        count = picked.length
        var prompt = promptBox ? promptBox.text.trim() : ""
        Global.insert("veloguard_prompt", prompt.length ? base64(prompt) : "none")
    }

    // UTF-8, then base64 (Qt.btoa is Latin-1 only)
    function base64(s) {
        var b = []
        for (var i = 0; i < s.length; ++i) {
            var c = s.charCodeAt(i)
            if (c >= 0xD800 && c < 0xDC00 && i + 1 < s.length) {
                var d = s.charCodeAt(i + 1)
                if (d >= 0xDC00 && d < 0xE000) { c = 0x10000 + ((c - 0xD800) << 10) + (d - 0xDC00); ++i }
            }
            if (c < 0x80) b.push(c)
            else if (c < 0x800) b.push(0xC0 | c >> 6, 0x80 | c & 63)
            else if (c < 0x10000) b.push(0xE0 | c >> 12, 0x80 | c >> 6 & 63, 0x80 | c & 63)
            else b.push(0xF0 | c >> 18, 0x80 | c >> 12 & 63, 0x80 | c >> 6 & 63, 0x80 | c & 63)
        }
        var t = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/", out = ""
        for (var j = 0; j < b.length; j += 3) {
            var n = b[j] << 16 | (j + 1 < b.length ? b[j + 1] << 8 : 0) | (j + 2 < b.length ? b[j + 2] : 0)
            out += t[n >> 18 & 63] + t[n >> 12 & 63]
                 + (j + 1 < b.length ? t[n >> 6 & 63] : "=") + (j + 2 < b.length ? t[n & 63] : "=")
        }
        return out
    }
    property int count: 0
    Component.onCompleted: save()
    function onActivate() { save() }

    ColumnLayout {
        anchors.fill: parent
        spacing: 10

        Label { text: "AI agents"; font.pixelSize: 22; font.bold: true; color: Theme.fg }
        Label {
            Layout.fillWidth: true; wrapMode: Text.WordWrap; color: Theme.muted
            text: "Pick the coding agents to install. Each one can be the brain VeloGuard thinks with, and opens "
                  + "with Super+A. Every agent gets VeloGuard's plugin: the guard's tools, its rules, and a check "
                  + "before each command — an agent can never switch the guard off, and its root commands wait for "
                  + "your Approve. You sign in to each one the first time you open it. More can be added later: "
                  + "veloguard-agent install <name>."
        }

        ScrollView {
            Layout.fillWidth: true; Layout.fillHeight: true
            clip: true
            ListView {
                model: agents
                spacing: 6
                delegate: Rectangle {
                    width: ListView.view.width
                    height: 58
                    radius: 7
                    color: model.on ? Theme.raised : (hover.hovered ? Qt.darker(Theme.raised, 1.25) : Theme.deep)
                    border.width: model.on ? 2 : 1
                    border.color: model.on ? Theme.accent : Theme.line
                    HoverHandler { id: hover }
                    RowLayout {
                        anchors.fill: parent; anchors.leftMargin: 6; anchors.rightMargin: 10; spacing: 6
                        // display only; drawn here because the style's own box
                        // was navy on navy — an unticked agent showed no box at all
                        CheckBox {
                            checkable: false; checked: model.on
                            indicator: Rectangle {
                                implicitWidth: 18; implicitHeight: 18; radius: 3
                                x: parent.leftPadding; y: parent.height / 2 - height / 2
                                color: model.on ? Theme.accent : "transparent"
                                border.width: 1; border.color: model.on ? Theme.accent : Theme.muted
                                Label {
                                    anchors.centerIn: parent; visible: model.on
                                    text: "✓"; color: Theme.deep; font.bold: true; font.pixelSize: 13
                                }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 1
                            Label {
                                Layout.fillWidth: true; elide: Text.ElideRight
                                text: model.name + "   ·   " + model.vendor
                                font.bold: true; font.pixelSize: 13
                                color: model.on ? Theme.accent : Theme.fg
                            }
                            Label { Layout.fillWidth: true; elide: Text.ElideRight; text: model.note; color: Theme.muted; font.pixelSize: 11 }
                        }
                    }
                    MouseArea {
                        anchors.fill: parent
                        onClicked: { agents.setProperty(index, "on", !model.on); page.save() }
                    }
                }
            }
        }

        Label {
            Layout.fillWidth: true; wrapMode: Text.WordWrap; font.pixelSize: 11
            color: page.count ? Theme.muted : "#ffcc33"
            text: page.count
                  ? page.count + (page.count === 1 ? " agent" : " agents") + " will be installed (needs internet; whatever "
                    + "can't finish is installed on the first online boot)."
                  : "No agents — VeloGuard will use Ollama (local) or the Claude API as its brain."
        }

        // ── your standing instructions: one prompt, whichever brain ──────
        Label {
            Layout.topMargin: 6
            text: "Your instructions for the agent  (optional)"
            font.bold: true; font.pixelSize: 13; color: Theme.fg
        }
        Label {
            Layout.fillWidth: true; wrapMode: Text.WordWrap; font.pixelSize: 11; color: Theme.muted
            text: "How you'd like VeloGuard's agent to work: language, tone, what to always or never do. Every brain "
                  + "gets the same prompt, so it stays when you switch agents. Change it any time: "
                  + "veloguard-agent prompt edit."
        }
        ScrollView {
            Layout.fillWidth: true
            Layout.preferredHeight: 84
            clip: true
            TextArea {
                id: promptBox
                wrapMode: TextEdit.Wrap
                placeholderText: "e.g. Answer in Bulgarian. Keep it short. Ask me before deleting anything."
                placeholderTextColor: Theme.muted
                color: Theme.fg
                selectByMouse: true
                background: Rectangle {
                    radius: 4; color: Theme.deep
                    border.width: 1
                    border.color: promptBox.activeFocus ? Theme.accent : Theme.line
                }
                onTextChanged: {
                    if (length > 4000) {           // the same cap the guard keeps
                        remove(4000, length)
                        return
                    }
                    page.save()
                }
            }
        }
        Label {
            Layout.alignment: Qt.AlignRight
            visible: promptBox.length > 0
            text: promptBox.length + " / 4000"
            font.pixelSize: 10; color: promptBox.length > 3800 ? "#ffcc33" : Theme.muted
        }
    }
}
