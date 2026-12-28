import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// Omarchy's Button, bordered and at caption size, for the actions on a row.
// `urgent` paints it in the theme's urgent colour, for what takes something
// away; a disabled one is dimmed.
Button {
  id: small

  property var host: null
  property bool urgent: false

  bordered: true
  foreground: urgent ? Commons.Color.urgent : (host ? host.foreground : Commons.Color.foreground)
  fontFamily: host ? host.fontFamily : Style.font.family
  fontSize: Style.font.caption
  horizontalPadding: Style.space(8)
  verticalPadding: Style.space(3)
  opacity: enabled ? 1 : 0.45
}
