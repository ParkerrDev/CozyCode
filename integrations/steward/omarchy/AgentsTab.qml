import QtQuick
import QtQuick.Controls
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Model.js" as Model

// The Agents tab: coding agents' conversations by tool, and their skills,
// plugins and MCP servers, from the last scan's summaries. The four buttons
// read one full list each (`steward agents conversations|clusters|skills|
// mcp --json`) into the list at the foot.
Flickable {
  id: tab

  property var host: null
  // The widget's colours and font, safe before `host` is set.
  readonly property color fg: host ? host.foreground : Commons.Color.foreground
  readonly property color dimColor: host ? host.dim : Qt.darker(Commons.Color.foreground, 1.55)
  readonly property string ff: host ? host.fontFamily : Style.font.family
  property real bodyHeight: Style.space(480)
  // The list on show: "", "conversations", "clusters", "skills" or "mcp".
  property string which: ""
  property var loaded: null
  property string problem: ""

  readonly property var agents: host && host.prune && host.prune.summaries.agents
    ? Model.agentsView(host.prune.summaries.agents.data) : null
  readonly property var skills: host && host.prune && host.prune.summaries.skills
    ? Model.skillsView(host.prune.summaries.skills.data) : null
  readonly property var lists: [
    { value: "conversations", label: "Conversations", args: ["agents", "conversations", "--limit", String(Model.MAX_LIST), "--json"] },
    { value: "clusters", label: "Similar", args: ["agents", "clusters", "--json"] },
    { value: "skills", label: "Skills", args: ["agents", "skills", "--json"] },
    { value: "mcp", label: "MCP servers", args: ["agents", "mcp", "--json"] }
  ]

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

  function load(entry) {
    if (!cli.run(entry.args, entry.value)) return
    which = entry.value
    problem = ""
  }

  function refresh() {
    for (var i = 0; i < lists.length; i++) if (lists[i].value === which) load(lists[i])
  }

  Cli {
    id: cli
    program: tab.host ? tab.host.steward : ""
    onFinished: function(code, out, err, value) {
      var list = code === 0 ? Model.agentList(value, out, tab.host.nowSeconds) : null
      if (list) tab.loaded = list
      else {
        tab.loaded = null
        tab.problem = value + ": " + (code === 0 ? "it printed something this panel cannot read" : Model.cliError(code, err))
      }
    }
  }

  Column {
    id: column
    width: tab.width
    spacing: Style.spacing.lg

    Text {
      width: parent.width
      textFormat: Text.PlainText
      text: tab.agents ? tab.agents.headline : "No agents summary yet. Scan now on Suggestions makes one."
      color: tab.fg
      font.family: tab.ff
      font.pixelSize: Style.font.body
      font.bold: true
      wrapMode: Text.WordWrap
    }

    Caption {
      width: parent.width
      host: tab.host
      visible: !!tab.agents
      text: tab.agents ? tab.agents.stale + " (idle long enough to offer)" : ""
    }

    Repeater {
      model: tab.agents ? tab.agents.rows : []

      ShareRow {
        required property var modelData
        width: column.width
        host: tab.host
        label: modelData.label
        value: modelData.text
        share: modelData.share
        labelWidth: Style.space(96)
        valueWidth: Style.space(96)
      }
    }

    PanelSeparator { foreground: tab.fg }

    PanelSectionHeader {
      width: parent.width
      text: "SKILLS AND SERVERS"
      foreground: tab.fg
      fontFamily: tab.ff
    }

    Caption {
      width: parent.width
      host: tab.host
      strong: true
      text: tab.skills ? tab.skills.headline + (tab.skills.attention > 0 ? ", " + Model.count(tab.skills.attention, "thing") + " to look at" : "") : "No skills summary yet."
    }

    Repeater {
      model: tab.skills ? tab.skills.rows : []

      Caption {
        required property var modelData
        width: column.width
        host: tab.host
        text: modelData.label + (modelData.running ? " (running)" : "") + ": " + modelData.text
      }
    }

    PanelSeparator { foreground: tab.fg }

    Flow {
      width: parent.width
      spacing: Style.space(4)

      Repeater {
        model: tab.lists

        SmallButton {
          required property var modelData
          host: tab.host
          text: modelData.label
          selected: tab.which === modelData.value
          enabled: !cli.busy
          tooltipText: "steward " + modelData.args.join(" ")
          onClicked: tab.load(modelData)
        }
      }
    }

    Caption {
      width: parent.width
      host: tab.host
      visible: cli.busy || tab.problem !== ""
      color: tab.problem !== "" ? Commons.Color.urgent : tab.dimColor
      text: cli.busy ? "Reading..." : tab.problem
    }

    Caption {
      width: parent.width
      host: tab.host
      visible: !!tab.loaded && !cli.busy
      text: tab.loaded ? (tab.loaded.rows.length < tab.loaded.total
        ? tab.loaded.rows.length + " of " + tab.loaded.total + " shown" : Model.count(tab.loaded.total, "entry", "entries")) : ""
    }

    // The loaded list, in a box of its own that scrolls.
    ListView {
      id: loadedList
      width: parent.width
      visible: !!tab.loaded
      height: Math.min(contentHeight, Style.space(300))
      clip: true
      spacing: Style.space(6)
      boundsBehavior: Flickable.StopAtBounds
      interactive: contentHeight > height
      ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
      model: tab.loaded ? tab.loaded.rows : []

      delegate: Column {
        required property var modelData
        width: ListView.view.width
        spacing: Style.space(1)

        Item {
          width: parent.width
          implicitHeight: entryTitle.implicitHeight

          Caption {
            id: entryTitle
            anchors.left: parent.left
            anchors.right: entrySize.left
            anchors.rightMargin: Style.space(8)
            host: tab.host
            strong: true
            color: modelData.flagged ? Commons.Color.urgent : tab.fg
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
            text: modelData.title
          }

          Caption {
            id: entrySize
            anchors.right: parent.right
            host: tab.host
            strong: true
            wrapMode: Text.NoWrap
            text: modelData.size
          }
        }

        Caption {
          width: parent.width
          host: tab.host
          maximumLineCount: 2
          elide: Text.ElideMiddle
          text: modelData.detail
        }
      }
    }
  }
}
