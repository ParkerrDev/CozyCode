import QtQuick
import QtQuick.Controls
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Model.js" as Model

// The Memory tab: RAM and swap, and the apps holding the most, from the last
// scan's summary or from `steward memory --json` (Refresh, and after a
// Quit). Quit runs `steward memory quit UNIT`, only for an app it may
// quit, and only on the second click.
Flickable {
  id: tab

  property var host: null
  // The widget's colours and font, safe before `host` is set.
  readonly property color fg: host ? host.foreground : Commons.Color.foreground
  readonly property color dimColor: host ? host.dim : Qt.darker(Commons.Color.foreground, 1.55)
  readonly property string ff: host ? host.fontFamily : Style.font.family
  property real bodyHeight: Style.space(480)
  property var fresh: null
  property string confirming: ""
  property string message: ""
  property bool failed: false

  readonly property var summary: host && host.prune && host.prune.summaries.memory ? host.prune.summaries.memory : null
  readonly property var view: Model.memoryView(fresh || (summary ? summary.data : null))

  height: Math.min(bodyHeight, column.implicitHeight)
  contentWidth: width
  contentHeight: column.implicitHeight
  clip: true
  boundsBehavior: Flickable.StopAtBounds
  interactive: contentHeight > height
  ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

  function scrollBy(dy) {
    contentY = Math.max(0, Math.min(contentY + dy, Math.max(0, contentHeight - height)))
  }

  function refresh() { readCli.run(["memory", "--json"]) }

  function quit(row) {
    if (confirming !== row.unit) { confirming = row.unit; return }
    confirming = ""
    if (quitCli.run(["memory", "quit", row.unit, "--json"], row)) {
      message = "Quitting " + row.label + "..."
      failed = false
    }
  }

  // A Quit not confirmed in a few seconds is forgotten.
  Timer {
    interval: 6000
    running: tab.confirming !== ""
    onTriggered: tab.confirming = ""
  }

  Cli {
    id: readCli
    program: tab.host ? tab.host.steward : ""
    onFinished: function(code, out, err) {
      var parsed = code === 0 ? Model.parseJson(out) : null
      if (parsed && parsed.ram) tab.fresh = parsed
      else { tab.message = "Memory: " + Model.cliError(code, err); tab.failed = true }
    }
  }

  Cli {
    id: quitCli
    program: tab.host ? tab.host.steward : ""
    onFinished: function(code, out, err, row) {
      var parsed = code === 0 ? Model.parseJson(out) : null
      if (code !== 0) { tab.message = row.label + ": " + Model.cliError(code, err); tab.failed = true }
      else {
        tab.message = "Sent " + (parsed && parsed.signal ? parsed.signal : "a quit") + " to " + row.label
          + (parsed ? ", which held " + Model.bytes(parsed.bytes) : "")
        tab.failed = false
      }
      tab.refresh()
    }
  }

  Column {
    id: column
    width: tab.width
    spacing: Style.spacing.lg

    Item {
      width: parent.width
      implicitHeight: Math.max(ramText.implicitHeight, refreshButton.implicitHeight)

      Text {
        id: ramText
        anchors.left: parent.left
        anchors.right: refreshButton.left
        anchors.rightMargin: Style.space(10)
        anchors.verticalCenter: parent.verticalCenter
        textFormat: Text.PlainText
        text: tab.view ? tab.view.ram : "No memory summary yet. Refresh reads it now."
        color: tab.fg
        font.family: tab.ff
        font.pixelSize: Style.font.body
        font.bold: true
        wrapMode: Text.WordWrap
      }

      SmallButton {
        id: refreshButton
        host: tab.host
        anchors.right: parent.right
        anchors.verticalCenter: parent.verticalCenter
        text: readCli.busy ? "Reading..." : "Refresh"
        enabled: !readCli.busy
        tooltipText: "steward memory"
        onClicked: tab.refresh()
      }
    }

    ShareRow {
      width: parent.width
      host: tab.host
      visible: !!tab.view
      label: "RAM"
      value: tab.view ? Math.round(tab.view.ramShare * 100) + "%" : ""
      share: tab.view ? tab.view.ramShare : 0
      strong: true
    }

    ShareRow {
      width: parent.width
      host: tab.host
      visible: !!tab.view
      label: "Swap"
      value: tab.view ? Math.round(tab.view.swapShare * 100) + "%" : ""
      share: tab.view ? tab.view.swapShare : 0
    }

    Caption {
      width: parent.width
      host: tab.host
      visible: !!tab.view
      text: tab.view ? "Swap: " + tab.view.swap + (tab.view.stuck ? ". " + tab.view.stuck : "") : ""
    }

    Caption {
      width: parent.width
      host: tab.host
      visible: tab.message !== ""
      color: tab.failed ? Commons.Color.urgent : tab.fg
      text: tab.message
    }

    PanelSeparator { foreground: tab.fg }

    PanelSectionHeader {
      width: parent.width
      text: tab.view ? "APPS BY MEMORY, " + tab.view.rows.length + " OF " + tab.view.total : "APPS BY MEMORY"
      foreground: tab.fg
      fontFamily: tab.ff
    }

    Repeater {
      model: tab.view ? tab.view.rows : []

      Item {
        id: appRow
        required property var modelData
        width: column.width
        implicitHeight: Math.max(bar.implicitHeight, quitButton.implicitHeight)

        ShareRow {
          id: bar
          anchors.left: parent.left
          anchors.right: quitButton.left
          anchors.rightMargin: Style.space(8)
          anchors.verticalCenter: parent.verticalCenter
          host: tab.host
          label: appRow.modelData.label
          value: appRow.modelData.text
          share: appRow.modelData.share
          labelWidth: Style.space(120)
          valueWidth: Style.space(64)
        }

        SmallButton {
          id: quitButton
          host: tab.host
          anchors.right: parent.right
          anchors.verticalCenter: parent.verticalCenter
          // Holds its place on every row, so the bars line up.
          opacity: appRow.modelData.quittable ? (enabled ? 1 : 0.45) : 0
          enabled: appRow.modelData.quittable && !quitCli.busy
          urgent: tab.confirming === appRow.modelData.unit
          text: tab.confirming === appRow.modelData.unit ? "Quit it?" : "Quit"
          onClicked: tab.quit(appRow.modelData)
        }
      }
    }
  }
}
