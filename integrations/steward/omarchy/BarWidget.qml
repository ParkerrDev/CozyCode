import QtQuick
import QtQuick.Controls
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Model.js" as Model

// Screen time in the bar: today's total, as "3h 12m", and a panel under it
// with five tabs: Time (today by app, the week by day), Suggestions (what
// prune offers to take away, and the buttons that decide it), Disk, Memory and
// Agents.
//
//   left click     the panel
//   middle click   read it all again now
//   Tab, shift+Tab the next or the previous tab; past either end, the next
//                  panel on the bar, as every Omarchy panel does
//   1 to 5         that tab
//   j, k           scroll
//   h, l           on Suggestions, the previous or next kind
//   r              read the tab again
//
// The widget never records or computes anything. The daemon keeps its answer
// in $XDG_RUNTIME_DIR/steward/status.json, which the label watches. The
// panel asks `steward today --json` and `week --json` for the Time tab and
// `steward prune panel --json` (which only reads prune.db) for the others,
// and every button runs one `steward` command. Colours, fonts and spacing
// are Omarchy's own, so it follows the theme.
Panel {
  id: root
  moduleName: "steward"
  ipcTarget: "steward"

  // $STEWARD_BIN, for a second copy under test; else where install.sh puts it.
  readonly property string steward: Quickshell.env("STEWARD_BIN")
    || (Quickshell.env("HOME") + "/.local/bin/steward")
  readonly property string runtimeDir: Quickshell.env("STEWARD_RUNTIME_DIR")
    || (Quickshell.env("XDG_RUNTIME_DIR") + "/steward")

  readonly property bool vertical: bar ? bar.vertical : false
  readonly property color foreground: bar ? bar.foreground : Commons.Color.foreground
  readonly property color dim: Qt.darker(foreground, 1.55)
  readonly property color track: Style.selectedFillFor(foreground, Commons.Color.accent)
  readonly property string fontFamily: bar ? bar.fontFamily : Style.font.family

  // What the daemon last said, read at nowSeconds; and what the panel last
  // asked for. Each is null until it has been read.
  property var status: null
  property var todayData: null
  property var weekData: null
  property string problem: ""
  property double nowSeconds: Date.now() / 1000

  // The tab on show, and what `prune panel --json` last said (Model.parsePanel),
  // or why it could not be read.
  property string tab: "time"
  property var prune: null
  property string pruneProblem: ""

  readonly property bool live: Model.isLive(status, nowSeconds)
  readonly property string label: Model.label(status, nowSeconds)
  readonly property var verticalLines: Model.durationLines(status ? status.todaySeconds : 0)
  // Dim while there is nothing being recorded: away, or no daemon.
  readonly property bool resting: !live || !status || !status.present

  function refreshAll() {
    statusFile.reload()
    if (opened) refreshPanel()
  }

  function refreshPanel() {
    if (!todayProcess.running) todayProcess.running = true
    if (!weekProcess.running) weekProcess.running = true
    refreshPrune()
  }

  // prune.db, read again: quick, it runs no scan.
  function refreshPrune() {
    pruneCli.run(["prune", "panel", "--json"])
  }

  // r: the tab on show, read again.
  function refreshTab() {
    nowSeconds = Date.now() / 1000
    if (tab === "time") refreshPanel()
    else if (tab === "prune") suggestionsTab.refresh()
    else if (tab === "disk") { refreshPrune(); diskTab.refresh() }
    else if (tab === "memory") memoryTab.refresh()
    else if (tab === "agents") { refreshPrune(); agentsTab.refresh() }
  }

  function showTab(value) {
    tab = value
    if (value === "prune") suggestionsTab.loadDone()
  }

  // Tab walks the tabs; off either end it goes on to the next panel on the
  // bar, and when there is none it wraps round.
  function stepTab(direction) {
    var next = Model.stepTab(tab, direction)
    if (next.off) {
      if (root.switchPanel(direction)) return
      showTab(direction > 0 ? Model.TABS[0].value : Model.TABS[Model.TABS.length - 1].value)
      return
    }
    showTab(next.value)
  }

  function currentBody() {
    if (tab === "prune") return suggestionsTab
    if (tab === "disk") return diskTab
    if (tab === "memory") return memoryTab
    if (tab === "agents") return agentsTab
    return null
  }

  // The panel could not be filled: the program is not where the widget looks
  // for it, or it said nothing it could read.
  function noteProblem() {
    root.problem = "Could not read from " + root.steward
      + ". Is steward installed? Run its install.sh."
  }

  onOpenedChanged: if (opened) {
    nowSeconds = Date.now() / 1000
    refreshPanel()
    Qt.callLater(function() { keyCatcher.forceActiveFocus() })
  }

  visible: true
  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  // The same status, as the label wants it. Watched, and also read every few
  // seconds: a file replaced by rename is easy for a watcher to lose.
  FileView {
    id: statusFile
    path: root.runtimeDir + "/status.json"
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: {
      root.nowSeconds = Date.now() / 1000
      root.status = Model.parseStatus(text())
    }
    onLoadFailed: root.status = null
  }

  Timer {
    interval: 5000
    running: true
    repeat: true
    onTriggered: root.refreshAll()
  }

  Cli {
    id: pruneCli
    program: root.steward
    onFinished: function(code, out, err) {
      var parsed = code === 0 ? Model.parsePanel(out) : null
      if (parsed) { root.prune = parsed; root.pruneProblem = "" }
      else root.pruneProblem = "steward prune panel: "
        + (code === 0 ? "it printed something this panel cannot read" : Model.cliError(code, err))
    }
  }

  Process {
    id: todayProcess
    command: [root.steward, "today", "--json"]
    stdout: StdioCollector {
      onStreamFinished: {
        var parsed = Model.appRows(text)
        if (parsed === null) root.noteProblem()
        else { root.problem = ""; root.todayData = parsed }
      }
    }
  }

  Process {
    id: weekProcess
    command: [root.steward, "week", "--json"]
    stdout: StdioCollector {
      onStreamFinished: {
        var parsed = Model.weekRows(text)
        if (parsed === null) root.noteProblem()
        else root.weekData = parsed
      }
    }
  }

  WidgetButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: root.vertical ? "" : root.label
    labelVisible: !root.vertical
    hasVisualContent: true
    fixedHeight: root.vertical ? root.verticalLines.length * Style.bar.iconSlot : -1
    dimmed: root.resting
    tooltipText: Model.tooltip(root.status, root.nowSeconds)
    horizontalMargin: 8.75
    verticalPadding: 8.75

    onPressed: function(b) {
      if (b === Qt.MiddleButton) root.refreshAll()
      else root.toggle()
    }

    // On a vertical bar the total is stacked, "3h" over "12m".
    Column {
      visible: root.vertical
      anchors.fill: parent

      Repeater {
        model: root.verticalLines

        OpticalGlyph {
          required property string modelData
          width: button.width
          height: Style.bar.iconSlot
          text: modelData
          fontFamily: button.fontFamily
          fontSize: button.fontSize
          color: button.foreground
        }
      }
    }
  }

  // The marks the bar draws under the widget while its panel is open.
  readonly property real openPanelIndicatorWidth: button.labelWidth
  readonly property real openPanelIndicatorHeight:
    Math.max(Style.space(10), Math.round(Style.bar.iconSlot * 0.55))

  function clamp(v, lo, hi) { return Math.max(lo, Math.min(hi, v)) }
  function alpha(c, a) { return Qt.rgba(c.r, c.g, c.b, a) }

  // The tabs other than Time are given this much room, so the panel keeps
  // one size as they change and their lists scroll inside it.
  readonly property real bodyHeight: Style.space(450)

  KeyboardPanel {
    id: panel
    anchorItem: button
    owner: root
    bar: root.bar
    open: root.opened
    focusTarget: keyCatcher
    contentWidth: panel.fittedContentWidth(Style.space(460))
    contentHeight: panel.fittedContentHeight(column.implicitHeight, Style.space(700))

    PanelKeyCatcher {
      id: keyCatcher
      anchors.fill: parent

      onMoveRequested: function(dx, dy) {
        if (dx !== 0 && root.tab === "prune") suggestionsTab.stepKind(dx)
        if (dy === 0) return
        var body = root.currentBody()
        if (body) body.scrollBy(dy * Style.space(56))
        else timeFlick.contentY = root.clamp(timeFlick.contentY + dy * Style.space(56), 0,
                                             Math.max(0, timeFlick.contentHeight - timeFlick.height))
      }
      onActivateRequested: root.refreshTab()
      onCloseRequested: root.close()
      onTabRequested: function(direction) { root.stepTab(direction) }
      onTextKey: function(t) {
        if (t === "r" || t === "R") root.refreshTab()
        var n = Number(t)
        if (n >= 1 && n <= Model.TABS.length) root.showTab(Model.TABS[n - 1].value)
      }

      Column {
        id: column
        width: parent.width
        spacing: Style.space(12)

        PanelHero {
          width: parent.width
          title: "Screen time"
          meta: root.todayData ? "Today, " + Model.dateLabel(root.todayData.date) : "Today"
          detail: root.status ? Model.duration(root.status.todaySeconds) : ""
          foreground: root.foreground
          fontFamily: root.fontFamily
        }

        // The tabs, Omarchy's own row of chips.
        ButtonGroup {
          options: Model.TABS
          value: root.tab
          focusable: false
          spacing: Style.space(4)
          foreground: root.foreground
          fontFamily: root.fontFamily
          fontSize: Style.font.caption
          onChanged: function(value) { root.showTab(value) }
        }

        PanelSeparator { foreground: root.foreground }

        Flickable {
          id: timeFlick
          visible: root.tab === "time"
          width: parent.width
          height: Math.min(timeColumn.implicitHeight, root.bodyHeight)
          contentWidth: width
          contentHeight: timeColumn.implicitHeight
          clip: true
          boundsBehavior: Flickable.StopAtBounds
          flickableDirection: Flickable.VerticalFlick
          interactive: contentHeight > height
          ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

          Column {
            id: timeColumn
            width: timeFlick.width
            spacing: Style.space(12)

            Caption {
              visible: root.problem !== ""
              width: parent.width
              host: root
              text: root.problem
            }

            Column {
              id: appsSection
              width: parent.width
              spacing: Style.spacing.md

              PanelSectionHeader {
                width: parent.width
                text: "TODAY BY APP"
                foreground: root.foreground
                fontFamily: root.fontFamily
              }

              Repeater {
                model: root.todayData ? root.todayData.rows : []

                ShareRow {
                  required property var modelData
                  width: appsSection.width
                  host: root
                  label: modelData.label
                  value: modelData.text
                  share: modelData.share
                  labelWidth: Style.space(140)
                }
              }

              Caption {
                visible: !!root.todayData && root.todayData.rows.length === 0
                width: parent.width
                host: root
                text: "Nothing recorded yet today."
              }
            }

            PanelSeparator { foreground: root.foreground }

            Column {
              id: weekSection
              width: parent.width
              spacing: Style.spacing.md

              PanelSectionHeader {
                width: parent.width
                text: "THIS WEEK"
                foreground: root.foreground
                fontFamily: root.fontFamily
              }

              Repeater {
                model: root.weekData ? root.weekData.rows : []

                ShareRow {
                  required property var modelData
                  width: weekSection.width
                  host: root
                  label: modelData.today ? "Today" : modelData.label
                  value: modelData.text
                  share: modelData.share
                  strong: modelData.today
                  labelWidth: Style.space(52)
                }
              }
            }

            Caption {
              width: parent.width
              topPadding: Style.space(2)
              host: root
              text: Model.footer(root.status, root.nowSeconds)
              horizontalAlignment: Text.AlignHCenter
            }
          }
        }

        SuggestionsTab {
          id: suggestionsTab
          visible: root.tab === "prune"
          width: parent.width
          host: root
          bodyHeight: root.bodyHeight
        }

        DiskTab {
          id: diskTab
          visible: root.tab === "disk"
          width: parent.width
          host: root
          bodyHeight: root.bodyHeight
        }

        MemoryTab {
          id: memoryTab
          visible: root.tab === "memory"
          width: parent.width
          host: root
          bodyHeight: root.bodyHeight
        }

        AgentsTab {
          id: agentsTab
          visible: root.tab === "agents"
          width: parent.width
          host: root
          bodyHeight: root.bodyHeight
        }
      }
    }
  }
}
