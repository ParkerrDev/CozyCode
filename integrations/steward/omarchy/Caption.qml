import QtQuick
import qs.Commons

// A line of the panel's small text: dim unless `strong`, wrapping unless told
// to elide. `host` is the widget, for its colours and font.
Text {
  id: caption

  property var host: null
  property bool strong: false

  textFormat: Text.PlainText
  color: !host ? "white" : (strong ? host.foreground : host.dim)
  font.family: host ? host.fontFamily : Style.font.family
  font.pixelSize: Style.font.caption
  font.bold: strong
  wrapMode: Text.WordWrap
}
