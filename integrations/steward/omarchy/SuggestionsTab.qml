import QtQuick
import QtQuick.Controls
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Model.js" as Model

// The Suggestions tab: what prune offers, from `steward prune panel --json`
// (the widget reads it, `host.prune`), and the buttons that decide it. Every
// button runs one `steward prune` command; nothing is approved, applied or
// left out unless it is clicked here, and Apply asks once more first.
Column {
  id: tab

  property var host: null
  // The widget's colours and font, safe before `host` is set.
  readonly property color fg: host ? host.foreground : Commons.Color.foreground
  readonly property color dimColor: host ? host.dim : Qt.darker(Commons.Color.foreground, 1.55)
  readonly property string ff: host ? host.fontFamily : Style.font.family
  property real bodyHeight: Style.space(480)

  // The kind the chips picked, "" for all.
  property string kind: ""
  // Which rows are opened out, by proposal id. Kept here, not in the rows,
  // because a ListView makes and drops its rows as they scroll.
  property var expanded: ({})
  // The proposal whose Apply is asking "are you sure?", or "".
  property string confirming: ""
  // What the last apply of each proposal did, by id, for its row.
  property var outcomes: ({})
  // Applied lately, from `prune list --status applied` and `partial`, for Undo.
  property var done: []
  property var doneParts: ({})
  // The last thing a command said, and whether it went wrong.
  property string message: ""
  property bool failed: false

  // The open ones of `kind`, read on their own (`prune list --kind`), since
  // the panel's JSON holds only the largest 200 of all kinds. null for "".
  property var ofKind: null

  readonly property var rows: Model.pruneRows(host ? host.prune : null, kind, done, ofKind)
  readonly property bool busy: actionCli.busy || scanCli.busy

  spacing: Style.spacing.lg

  function scrollBy(dy) {
    list.contentY = Math.max(0, Math.min(list.contentY + dy, Math.max(0, list.contentHeight - list.height)))
  }

  // Read prune.db again, keeping the list where it was scrolled to.
  property real savedY: 0
  property bool restoring: false
  function refresh() {
    savedY = list.contentY
    restoring = true
    host.refreshPrune()
    loadDone()
    loadKind()
  }

  // h and l: the previous or next kind, brought into view.
  function stepKind(step) {
    var options = Model.kindChips(host ? host.prune : null)
    if (options.length === 0) return
    var at = 0
    for (var i = 0; i < options.length; i++) if (options[i].value === kind) at = i
    var next = Math.max(0, Math.min(options.length - 1, at + step))
    pickKind(options[next].value)
    chips.positionViewAtIndex(next, ListView.Contain)
  }

  function showPicked() {
    var options = chips.model || []
    for (var i = 0; i < options.length; i++)
      if (options[i].value === kind) chips.positionViewAtIndex(i, ListView.Contain)
  }

  function pickKind(value) {
    kind = value
    ofKind = null
    list.contentY = 0
    loadKind()
  }

  function loadKind() {
    if (kind === "") return
    kindCli.run(["prune", "list", "--kind", kind, "--limit", "200", "--json"], kind)
  }

  // What was applied lately, or tried: one list for each status, since
  // `prune list` takes one.
  readonly property var doneStatuses: ["applied", "partial", "failed"]
  function loadDone() {
    doneParts = ({})
    appliedCli.run(["prune", "list", "--status", "applied", "--limit", "20", "--json"], "applied")
    partialCli.run(["prune", "list", "--status", "partial", "--limit", "20", "--json"], "partial")
    failedCli.run(["prune", "list", "--status", "failed", "--limit", "20", "--json"], "failed")
  }

  function doneArrived(code, out, err, which) {
    var parsed = code === 0 ? Model.listedProposals(out) : null
    var parts = Object.assign({}, doneParts)
    parts[which] = parsed || []
    doneParts = parts
    var all = []
    for (var i = 0; i < doneStatuses.length; i++) {
      if (parts[doneStatuses[i]] === undefined) return
      all = all.concat(parts[doneStatuses[i]])
    }
    all.sort(function(a, b) {
      return (Number(b.outcome ? b.outcome.at : 0) || 0) - (Number(a.outcome ? a.outcome.at : 0) || 0)
    })
    done = all
  }

  function toggle(id) {
    var next = Object.assign({}, expanded)
    next[id] = !next[id]
    expanded = next
  }

  function say(text, wentWrong) {
    message = text
    failed = wentWrong
  }

  // Runs `steward ARGS`, says `doing` while it runs, and reads prune.db
  // again after. `what` tells the result handler what it was.
  function act(args, doing, what) {
    if (!actionCli.run(args, what)) return
    confirming = ""
    say(doing, false)
  }

  function approve(p) { act(["prune", "approve", p.id, "--yes", "--by", "panel"], "Approving " + p.title + "...", { verb: "approve", p: p }) }
  function deny(p) { act(["prune", "deny", p.id, "--by", "panel"], "Denying " + p.title + "...", { verb: "deny", p: p }) }
  function keep(p) { act(["prune", "keep", p.id, "--by", "panel"], "Keeping " + p.title + "...", { verb: "keep", p: p }) }
  function undo(p) { act(["prune", "undo", p.id, "--json"], "Putting " + p.title + " back...", { verb: "undo", p: p }) }
  function setExcluded(p, item, out) {
    act(["prune", out ? "exclude" : "include", p.id, item.key, "--by", "panel"],
        (out ? "Leaving out " : "Putting back ") + Model.shortLabel(item.label) + "...", { verb: "exclude", p: p, item: item, out: out })
  }
  // The first click asks; the second, on the same proposal, applies.
  function apply(p) {
    if (confirming !== p.id) { confirming = p.id; return }
    act(["prune", "apply", p.id, "--by", "panel", "--json"], "Applying " + p.title + "...", { verb: "apply", p: p })
  }

  function scan() {
    if (!scanCli.run(["prune", "scan", "--json"], "scan")) return
    say("", false)
  }

  function actionFinished(code, out, err, what) {
    if (code !== 0) {
      say(what.p.title + ": " + Model.cliError(code, err), true)
    } else if (what.verb === "apply") {
      var outcome = Model.applyOutcome(out)
      var next = Object.assign({}, outcomes)
      if (outcome && outcome.length > 0) next[what.p.id] = outcome[0]
      outcomes = next
      say(outcome && outcome.length > 0 ? what.p.title + ", " + outcome[0].headline : "Applied " + what.p.title, false)
    } else if (what.verb === "undo") {
      var undone = Model.parseJson(out)
      say("Put back " + (undone ? Model.count(Number(undone.restored) || 0, "item") : "") + " of " + what.p.title + " from the Trash", false)
    } else {
      var said = {
        approve: "Approved " + what.p.title + ". Nothing is taken until you Apply it.",
        deny: "Denied " + what.p.title + ". It comes back only if it grows.",
        keep: what.p.title + " is kept for good: it is not offered again.",
        exclude: what.item ? (what.out ? "Left out " : "Put back ") + Model.shortLabel(what.item.label) : String(out).trim()
      }
      say(said[what.verb] || String(out).trim(), false)
    }
    refresh()
  }

  Cli {
    id: actionCli
    program: tab.host ? tab.host.steward : ""
    onFinished: function(code, out, err, what) { tab.actionFinished(code, out, err, what) }
  }

  Cli {
    id: scanCli
    program: tab.host ? tab.host.steward : ""
    onFinished: function(code, out, err) {
      if (code !== 0) tab.say("Scan: " + Model.cliError(code, err), true)
      else {
        var result = Model.parseJson(out)
        var grew = result ? (Number(result.open_bytes_after) || 0) - (Number(result.open_bytes_before) || 0) : 0
        tab.say("Scan done" + (grew > 0 ? ", " + Model.bytes(grew) + " more to offer" : ""), false)
      }
      tab.refresh()
    }
  }

  Cli {
    id: kindCli
    program: tab.host ? tab.host.steward : ""
    onFinished: function(code, out, err, which) {
      // Another chip was clicked while this one was read: read that one.
      if (which !== tab.kind) { tab.loadKind(); return }
      var listed = code === 0 ? Model.listedProposals(out) : null
      if (listed) tab.ofKind = listed
      else tab.say("prune list: " + Model.cliError(code, err), true)
    }
  }

  Cli {
    id: appliedCli
    program: tab.host ? tab.host.steward : ""
    onFinished: function(code, out, err, which) { tab.doneArrived(code, out, err, which) }
  }

  Cli {
    id: partialCli
    program: tab.host ? tab.host.steward : ""
    onFinished: function(code, out, err, which) { tab.doneArrived(code, out, err, which) }
  }

  Cli {
    id: failedCli
    program: tab.host ? tab.host.steward : ""
    onFinished: function(code, out, err, which) { tab.doneArrived(code, out, err, which) }
  }

  // While a scan runs: how long so far, against the ~20 s it takes.
  Timer {
    interval: 250
    repeat: true
    running: scanCli.busy
    onTriggered: scanProgress.elapsed = (Date.now() - scanCli.startedAt) / 1000
  }

  // The headline, when it last looked, and Scan now.
  Item {
    width: parent.width
    implicitHeight: Math.max(headline.implicitHeight, scanButton.implicitHeight)

    Column {
      id: headline
      anchors.left: parent.left
      anchors.right: scanButton.left
      anchors.rightMargin: Style.space(10)
      anchors.verticalCenter: parent.verticalCenter
      spacing: Style.space(2)

      Text {
        width: parent.width
        textFormat: Text.PlainText
        text: tab.host && tab.host.prune ? Model.pruneHeadline(tab.host.prune) : (tab.host ? tab.host.pruneProblem || "Reading..." : "")
        color: tab.fg
        font.family: tab.host ? tab.ff : Style.font.family
        font.pixelSize: Style.font.body
        font.bold: true
        wrapMode: Text.WordWrap
      }

      Caption {
        width: parent.width
        host: tab.host
        visible: !!(tab.host && tab.host.prune)
        text: tab.host && tab.host.prune ? Model.scanLine(tab.host.prune, tab.host.nowSeconds) : ""
      }
    }

    SmallButton {
      id: scanButton
      host: tab.host
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      text: scanCli.busy ? "Scanning..." : "Scan now"
      enabled: !scanCli.busy
      tooltipText: "steward prune scan: looks at every source again"
      onClicked: tab.scan()
    }
  }

  // A scan's progress: it says nothing until it is done, so this is the time
  // it has taken against the time a scan usually takes.
  Column {
    id: scanProgress
    property real elapsed: 0
    visible: scanCli.busy
    width: parent.width
    spacing: Style.space(3)

    Rectangle {
      width: parent.width
      height: Style.space(4)
      radius: height / 2
      color: tab.host ? tab.host.track : "gray"

      Rectangle {
        height: parent.height
        radius: parent.radius
        width: parent.width * Math.min(0.95, scanProgress.elapsed / 20)
        color: tab.fg
      }
    }

    Caption {
      host: tab.host
      text: "Looking at every source, " + Math.floor(scanProgress.elapsed) + " s so far (up to about 20 s)"
    }
  }

  Caption {
    width: parent.width
    host: tab.host
    visible: tab.message !== ""
    maximumLineCount: 3
    elide: Text.ElideRight
    text: tab.message
    color: tab.failed ? Commons.Color.urgent : tab.fg
  }

  // The kinds, with how many of each are open: one row that scrolls
  // sideways under the wheel (h and l walk it too), so the list below keeps
  // its room.
  Item {
    width: parent.width
    height: chips.height
    visible: !!(tab.host && tab.host.prune && tab.host.prune.openTotal > 0)

    ListView {
      id: chips
      width: parent.width
      height: contentItem.childrenRect.height
      orientation: ListView.Horizontal
      spacing: Style.space(4)
      clip: true
      interactive: false
      model: tab.host && tab.host.prune ? Model.kindChips(tab.host.prune) : []
      // New counts rebuild the row: keep the picked kind in view.
      onModelChanged: Qt.callLater(function() { tab.showPicked() })

      delegate: SmallButton {
        required property var modelData
        host: tab.host
        text: modelData.label
        tooltipText: modelData.tooltip || ""
        selected: tab.kind === modelData.value
        onClicked: tab.pickKind(modelData.value)
      }
    }

    // Over the chips, takes only the wheel: clicks go through to them.
    MouseArea {
      anchors.fill: parent
      acceptedButtons: Qt.NoButton
      onWheel: function(wheel) {
        var d = wheel.angleDelta.y !== 0 ? wheel.angleDelta.y : wheel.angleDelta.x
        chips.contentX = Math.max(0, Math.min(chips.contentX - d, Math.max(0, chips.contentWidth - chips.width)))
      }
    }
  }

  PanelSeparator { foreground: tab.fg }

  ListView {
    id: list
    width: parent.width
    height: Math.max(Style.space(120), tab.bodyHeight - y)
    clip: true
    spacing: Style.space(6)
    boundsBehavior: Flickable.StopAtBounds
    interactive: contentHeight > height
    ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
    model: tab.rows
    onModelChanged: if (tab.restoring) Qt.callLater(function() {
      tab.restoring = false
      list.contentY = Math.min(tab.savedY, Math.max(0, list.contentHeight - list.height))
    })

    delegate: Loader {
      id: rowLoader
      required property var modelData
      width: ListView.view.width
      sourceComponent: modelData.heading !== undefined ? headingRow
        : (modelData.empty !== undefined ? emptyRow : proposalRow)

      Component {
        id: headingRow
        PanelSectionHeader {
          width: rowLoader.width
          text: rowLoader.modelData.heading
          foreground: tab.fg
          fontFamily: tab.ff
        }
      }

      Component {
        id: emptyRow
        Caption { width: rowLoader.width; host: tab.host; text: rowLoader.modelData.empty }
      }

      Component {
        id: proposalRow
        ProposalRow {
          width: rowLoader.width
          host: tab.host
          owner: tab
          p: rowLoader.modelData.proposal
        }
      }
    }
  }
}
