import QtQuick
import qs.Commons
import qs.Commons as Commons

// One row of a bar chart: a label, a bar the length of its share, and the
// value. A `strong` row (today, say) is picked out in the full foreground.
Item {
  id: row

  property var host: null
  // The widget's colours and font, safe before `host` is set.
  readonly property color fg: host ? host.foreground : Commons.Color.foreground
  readonly property color dimColor: host ? host.dim : Qt.darker(Commons.Color.foreground, 1.55)
  readonly property string ff: host ? host.fontFamily : Style.font.family
  property string label: ""
  property string value: ""
  property real share: 0
  property bool strong: false
  property real labelWidth: Style.space(52)
  property real valueWidth: Style.space(56)

  implicitHeight: Math.max(labelText.implicitHeight, valueText.implicitHeight) + Style.spacing.sm

  Text {
    id: labelText
    textFormat: Text.PlainText
    text: row.label
    color: row.strong ? row.fg : row.dimColor
    font.family: row.ff
    font.pixelSize: Style.font.caption
    font.bold: row.strong
    elide: Text.ElideRight
    anchors.left: parent.left
    anchors.verticalCenter: parent.verticalCenter
    width: row.labelWidth
  }

  Rectangle {
    anchors.left: labelText.right
    anchors.right: valueText.left
    anchors.leftMargin: Style.space(8)
    anchors.rightMargin: Style.space(10)
    anchors.verticalCenter: parent.verticalCenter
    height: Math.max(Style.space(4), Math.round(Style.spacing.controlHeight * 0.14))
    radius: height / 2
    color: (row.host ? row.host.track : row.dimColor)

    Rectangle {
      anchors.left: parent.left
      anchors.verticalCenter: parent.verticalCenter
      height: parent.height
      radius: parent.radius
      width: parent.width * Math.max(0, Math.min(1, row.share))
      color: row.strong ? row.fg : Qt.rgba(row.fg.r, row.fg.g, row.fg.b, 0.55)

      Behavior on width {
        NumberAnimation { duration: 160; easing.type: Easing.OutCubic }
      }
    }
  }

  Text {
    id: valueText
    textFormat: Text.PlainText
    text: row.value
    color: row.strong ? row.fg : row.dimColor
    font.family: row.ff
    font.pixelSize: Style.font.caption
    font.bold: true
    horizontalAlignment: Text.AlignRight
    anchors.right: parent.right
    anchors.verticalCenter: parent.verticalCenter
    width: row.valueWidth
  }
}
