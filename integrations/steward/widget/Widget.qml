import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons

// Today's time at the screen, and the applications it went on: a widget for
// Homescreen. It asks `steward status --json` and keeps nothing.
Item {
  id: root

  property int cols: 2
  property int rows: 2
  property var settings: ({})

  // Given by the layer: the look every card shares, white type in D-DIN on
  // black glass. Until it is given, the same look in a plain typeface.
  property var look: ({ "text": "#ffffff", "dim": "#b8ffffff", "faint": "#80ffffff", "hairline": "#38ffffff", "family": "sans-serif", "wide": "sans-serif", "tracking": 0.22, "caps": 10, "label": 11, "body": 13, "value": 17, "big": 33 })

  readonly property string steward: Quickshell.env("HOME") + "/.local/bin/steward"
  // What the program last said; null until it has, and when it cannot.
  property var status: null

  readonly property var apps: status && status.top_apps ? status.top_apps.slice(0, rows > 2 ? 5 : 3) : []
  readonly property real most: apps.length > 0 ? Math.max(1, apps[0].seconds) : 1

  function spoken(seconds) {
    var minutes = Math.floor(Math.max(0, seconds) / 60)
    var hours = Math.floor(minutes / 60)
    if (hours === 0) return minutes + " min"
    return hours + " h " + (minutes % 60) + " min"
  }

  Process {
    id: asking
    command: [root.steward, "status", "--json"]
    stdout: StdioCollector {
      onStreamFinished: {
        try {
          root.status = JSON.parse(text)
        } catch (error) {
          root.status = null
        }
      }
    }
    onExited: function(code) { if (code !== 0) root.status = null }
  }

  Timer {
    interval: 30000
    running: true
    repeat: true
    triggeredOnStart: true
    onTriggered: if (!asking.running) asking.running = true
  }

  Column {
    anchors.fill: parent
    spacing: Style.space(8)

    Text {
      textFormat: Text.PlainText
      text: "Screen time today"
      color: root.look.text
      font.family: root.look.family
      font.pixelSize: root.look.label
      font.bold: true
      font.capitalization: Font.AllUppercase
      font.letterSpacing: root.look.label * root.look.tracking
    }

    Text {
      textFormat: Text.PlainText
      text: root.status ? root.spoken(root.status.today_seconds) : "not answering"
      color: root.look.text
      // The one big number, in the wide cut and not in bold.
      font.family: root.look.wide
      font.pixelSize: root.look.big
    }

    Repeater {
      model: root.apps

      Item {
        id: row
        required property var modelData
        width: parent.width
        height: name.implicitHeight + Style.space(7)

        Text {
          id: name
          anchors.left: parent.left
          width: parent.width * 0.6
          textFormat: Text.PlainText
          text: row.modelData.name || row.modelData.app
          color: root.look.text
          font.family: root.look.family
          font.pixelSize: root.look.caps
          font.capitalization: Font.AllUppercase
          font.letterSpacing: root.look.caps * root.look.tracking
          elide: Text.ElideRight
        }

        Text {
          anchors.right: parent.right
          textFormat: Text.PlainText
          text: root.spoken(row.modelData.seconds)
          color: root.look.text
          opacity: 0.7
          font.family: root.look.family
          font.pixelSize: root.look.caps
          font.capitalization: Font.AllUppercase
          font.letterSpacing: root.look.caps * root.look.tracking
        }

        Rectangle {
          anchors.bottom: parent.bottom
          width: Math.max(Style.space(3), parent.width * row.modelData.seconds / root.most)
          height: Style.space(3)
          radius: height / 2
          color: root.look.text
          opacity: 0.55
        }
      }
    }
  }
}
