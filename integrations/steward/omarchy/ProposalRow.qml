import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Model.js" as Model

// One suggestion in the list: its title and size, where it came from and how
// sure, the first piece of evidence, and the buttons for what it may become.
// Clicked, it opens out to every piece of evidence, every note and its items,
// each of which can be left out. The buttons call back into the tab (`owner`),
// which runs the commands.
CursorSurface {
  id: row

  property var host: null
  // The widget's colours and font, safe before `host` is set.
  readonly property color fg: host ? host.foreground : Commons.Color.foreground
  readonly property color dimColor: host ? host.dim : Qt.darker(Commons.Color.foreground, 1.55)
  readonly property string ff: host ? host.fontFamily : Style.font.family
  property var owner: null
  property var p: ({})

  readonly property bool open: !!(owner && owner.expanded[p.id])
  readonly property bool decidable: p.status === "open" || p.status === "approved"
  readonly property bool applied: p.status === "applied" || p.status === "partial" || p.status === "failed"
  // What the last apply did: from this panel's own apply, or as prune.db keeps
  // it. Undone and open again, it is no longer shown.
  readonly property var outcome: !applied ? null : ((owner ? owner.outcomes[p.id] : undefined) || Model.outcomeOf(p.outcome))
  readonly property bool idle: !!owner && !owner.busy

  foreground: host ? host.foreground : Commons.Color.foreground
  hasCursor: headMouse.containsMouse
  bordered: true
  implicitHeight: body.implicitHeight + Style.space(16)

  Column {
    id: body
    x: Style.space(8)
    y: Style.space(8)
    width: row.width - Style.space(16)
    spacing: Style.space(4)

    // The head: click it to open the row out.
    Item {
      width: parent.width
      implicitHeight: head.implicitHeight

      Column {
        id: head
        width: parent.width
        spacing: Style.space(2)

        Item {
          width: parent.width
          implicitHeight: Math.max(title.implicitHeight, size.implicitHeight)

          Text {
            id: title
            anchors.left: parent.left
            anchors.right: size.left
            anchors.rightMargin: Style.space(8)
            textFormat: Text.PlainText
            text: (row.open ? "▾ " : "▸ ") + row.p.title
            color: row.fg
            font.family: row.ff
            font.pixelSize: Style.font.body
            font.bold: true
            elide: Text.ElideRight
          }

          Text {
            id: size
            anchors.right: parent.right
            textFormat: Text.PlainText
            text: Model.bytes(row.p.bytes)
            color: row.fg
            font.family: row.ff
            font.pixelSize: Style.font.body
            font.bold: true
          }
        }

        Caption {
          width: parent.width
          host: row.host
          text: Model.proposalMeta(row.p) + (row.p.preselected ? ", safe to take as it is" : "")
        }

        Caption {
          width: parent.width
          host: row.host
          visible: !row.open
          strong: true
          font.bold: false
          maximumLineCount: 2
          elide: Text.ElideRight
          text: Model.firstFact(row.p)
        }

        Caption {
          width: parent.width
          host: row.host
          visible: !row.open && (row.p.notes || []).length > 0
          maximumLineCount: 2
          elide: Text.ElideRight
          text: (row.p.notes || []).length > 0 ? Model.noteLine(row.p.notes[0]) : ""
        }
      }

      MouseArea {
        id: headMouse
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: row.owner.toggle(row.p.id)
      }
    }

    Caption {
      width: parent.width
      host: row.host
      visible: !!row.p.needs_root && !row.applied
      color: Commons.Color.urgent
      text: "Part of this needs root: polkit will ask for your password when it is applied."
    }

    // Opened out: all the evidence, the notes, and the items.
    Column {
      width: parent.width
      visible: row.open
      spacing: Style.space(4)

      Caption { width: parent.width; host: row.host; text: row.p.detail || ""; visible: text !== "" }

      Repeater {
        model: row.open ? (row.p.evidence || []) : []
        Caption {
          required property var modelData
          width: parent.width
          host: row.host
          strong: true
          font.bold: false
          text: "• " + modelData.fact
        }
      }

      Repeater {
        model: row.open ? (row.p.notes || []) : []
        Caption {
          required property var modelData
          width: parent.width
          host: row.host
          text: Model.noteLine(modelData)
        }
      }

      PanelSectionHeader {
        width: parent.width
        text: "ITEMS: " + Model.itemsFooter(row.p).toUpperCase()
        foreground: row.fg
        fontFamily: row.ff
      }

      Repeater {
        model: row.open ? (row.p.items || []) : []

        Item {
          id: itemRow
          required property var modelData
          width: parent.width
          implicitHeight: Math.max(itemText.implicitHeight, itemToggle.implicitHeight)

          SmallButton {
            id: itemToggle
            host: row.host
            visible: row.decidable
            anchors.left: parent.left
            anchors.verticalCenter: parent.verticalCenter
            text: itemRow.modelData.excluded ? "Left out" : "Included"
            selected: !itemRow.modelData.excluded
            enabled: row.idle
            tooltipText: itemRow.modelData.excluded ? "Put it back in (prune include)" : "Leave it out (prune exclude)"
            onClicked: row.owner.setExcluded(row.p, itemRow.modelData, !itemRow.modelData.excluded)
          }

          Column {
            id: itemText
            anchors.left: row.decidable ? itemToggle.right : parent.left
            anchors.leftMargin: row.decidable ? Style.space(6) : 0
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter

            Caption {
              width: parent.width
              host: row.host
              strong: !itemRow.modelData.excluded
              font.bold: false
              font.strikeout: itemRow.modelData.excluded
              wrapMode: Text.NoWrap
              elide: Text.ElideMiddle
              text: itemRow.modelData.label
            }

            Caption {
              width: parent.width
              host: row.host
              wrapMode: Text.NoWrap
              elide: Text.ElideRight
              text: Model.bytes(itemRow.modelData.bytes) + ", " + Model.actionText(itemRow.modelData.action)
            }
          }
        }
      }
    }

    // What the last apply did.
    Column {
      width: parent.width
      visible: !!row.outcome
      spacing: Style.space(2)

      Caption {
        width: parent.width
        host: row.host
        strong: true
        text: row.outcome ? row.outcome.headline : ""
      }

      Repeater {
        model: row.outcome ? row.outcome.lines : []
        Caption {
          required property var modelData
          width: parent.width
          host: row.host
          maximumLineCount: 2
          elide: Text.ElideRight
          text: modelData
        }
      }
    }

    // The buttons. Open: approve, deny, keep. Approved: apply (asking once
    // more), deny, keep. Applied or partly: undo, where things went to the
    // Trash (a failed apply took nothing, so has nothing to undo).
    Flow {
      width: parent.width
      spacing: Style.space(4)

      SmallButton {
        host: row.host
        visible: row.p.status === "open"
        text: "Approve"
        enabled: row.idle
        tooltipText: "Approve it. Nothing is taken until you Apply."
        onClicked: row.owner.approve(row.p)
      }

      SmallButton {
        host: row.host
        visible: row.p.status === "approved"
        urgent: row.owner.confirming === row.p.id
        text: row.owner.confirming === row.p.id ? Model.applyQuestion(row.p) : "Apply"
        enabled: row.idle
        onClicked: row.owner.apply(row.p)
      }

      SmallButton {
        host: row.host
        visible: row.owner.confirming === row.p.id
        text: "Cancel"
        onClicked: row.owner.confirming = ""
      }

      SmallButton {
        host: row.host
        visible: row.decidable
        text: "Deny"
        enabled: row.idle
        tooltipText: "Not now. It comes back only if it grows."
        onClicked: row.owner.deny(row.p)
      }

      SmallButton {
        host: row.host
        visible: row.decidable
        text: "Keep forever"
        enabled: row.idle
        tooltipText: "Never offer this again."
        onClicked: row.owner.keep(row.p)
      }

      SmallButton {
        host: row.host
        visible: (row.p.status === "applied" || row.p.status === "partial") && !!row.p.undoable
        text: "Undo"
        enabled: row.idle
        tooltipText: "Put back what went to the Trash."
        onClicked: row.owner.undo(row.p)
      }
    }
  }
}
