import QtQuick
import QtQuick.Controls
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Model.js" as Model

// The Disk tab: the space left on the home's disk and its largest folders,
// from the last scan's summary, or from `steward disk report --json` when
// Read report is clicked. That reads the disk index the daemon keeps, so it
// is as fresh as the index; its age is shown, with "stale" when it is old.
Flickable {
  id: tab

  property var host: null
  // The widget's colours and font, safe before `host` is set.
  readonly property color fg: host ? host.foreground : Commons.Color.foreground
  readonly property color dimColor: host ? host.dim : Qt.darker(Commons.Color.foreground, 1.55)
  readonly property string ff: host ? host.fontFamily : Style.font.family
  property real bodyHeight: Style.space(480)
  // A report asked for here, in the summary's shape; null until then.
  property var fresh: null
  property double freshAt: 0
  property string problem: ""

  readonly property var summary: host && host.prune && host.prune.summaries.disk ? host.prune.summaries.disk : null
  readonly property var view: Model.diskView(fresh || (summary ? summary.data : null))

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

  function refresh() {
    if (cli.run(["disk", "report", "--json"])) problem = ""
  }

  Cli {
    id: cli
    program: tab.host ? tab.host.steward : ""
    onFinished: function(code, out, err) {
      var report = code === 0 ? Model.diskReport(out) : null
      if (report) { tab.fresh = report; tab.freshAt = Date.now() / 1000 }
      else tab.problem = "Disk report: " + (code === 0 ? "it printed something this panel cannot read" : Model.cliError(code, err))
    }
  }

  Column {
    id: column
    width: tab.width
    spacing: Style.spacing.lg

    Item {
      width: parent.width
      implicitHeight: Math.max(spaceText.implicitHeight, reportButton.implicitHeight)

      Column {
        id: spaceText
        anchors.left: parent.left
        anchors.right: reportButton.left
        anchors.rightMargin: Style.space(10)
        anchors.verticalCenter: parent.verticalCenter
        spacing: Style.space(2)

        Text {
          width: parent.width
          textFormat: Text.PlainText
          text: tab.view ? tab.view.space : "No disk summary yet. Scan now on Suggestions makes one."
          color: tab.fg
          font.family: tab.ff
          font.pixelSize: Style.font.body
          font.bold: true
          wrapMode: Text.WordWrap
        }

        Caption {
          width: parent.width
          host: tab.host
          visible: !!tab.view
          text: tab.view ? tab.view.root + ": " + tab.view.scanned + ", measured "
            + Model.ago(tab.view.scannedAt, tab.host.nowSeconds) + (tab.view.stale ? " (stale)" : "") : ""
        }
      }

      SmallButton {
        id: reportButton
        host: tab.host
        anchors.right: parent.right
        anchors.verticalCenter: parent.verticalCenter
        text: cli.busy ? "Reading..." : "Read report"
        enabled: !cli.busy
        tooltipText: "steward disk report: the daemon's disk index, now"
        onClicked: tab.refresh()
      }
    }

    ShareRow {
      width: parent.width
      host: tab.host
      visible: !!tab.view && tab.view.space !== ""
      label: "Used"
      value: tab.view ? Math.round(tab.view.used * 100) + "%" : ""
      share: tab.view ? tab.view.used : 0
      strong: true
      labelWidth: Style.space(52)
    }

    Caption {
      width: parent.width
      host: tab.host
      visible: tab.problem !== ""
      color: Commons.Color.urgent
      text: tab.problem
    }

    PanelSeparator { foreground: tab.fg }

    PanelSectionHeader {
      width: parent.width
      text: "LARGEST FOLDERS"
      foreground: tab.fg
      fontFamily: tab.ff
    }

    Repeater {
      model: tab.view ? tab.view.rows : []

      Column {
        required property var modelData
        width: column.width
        spacing: 0

        ShareRow {
          width: parent.width
          host: tab.host
          label: modelData.label
          value: modelData.text
          share: modelData.share
          labelWidth: Style.space(120)
          valueWidth: Style.space(72)
        }

        Caption {
          width: parent.width
          host: tab.host
          leftPadding: Style.space(4)
          text: modelData.category + (modelData.reclaim ? ", " + modelData.reclaim : "") + ", " + modelData.path
          elide: Text.ElideMiddle
          wrapMode: Text.NoWrap
        }
      }
    }
  }
}
