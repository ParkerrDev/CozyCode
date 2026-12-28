import QtQuick
import Quickshell.Io

// One `steward` command at a time, run without blocking the shell. It
// hands back its exit code, what it printed and what it said on standard
// error, once all three are in, whatever order they come in.
//
//   Cli { id: cli; program: root.steward; onFinished: function(code, out, err, tag) { ... } }
//   cli.run(["prune", "panel", "--json"], "panel")
Item {
  id: cli

  property string program: ""
  readonly property bool busy: proc.running || waiting
  // When the command started, in milliseconds, for a progress line.
  property double startedAt: 0
  property var tag: null

  property bool waiting: false
  property int parts: 0
  property int code: -1

  signal finished(int code, string out, string err, var tag)

  // Starts `args`; false if a command is still running.
  function run(args, tag) {
    if (busy || program === "") return false
    cli.tag = tag === undefined ? null : tag
    parts = 0
    idleTicks = 0
    code = -1
    waiting = true
    startedAt = Date.now()
    proc.command = [program].concat(args)
    proc.running = true
    return true
  }

  function part() {
    parts += 1
    if (parts === 3) settle()
  }

  function settle() {
    if (!waiting) return
    waiting = false
    cli.finished(code, outCollector.text || "", errCollector.text || "", cli.tag)
  }

  Process {
    id: proc
    stdout: StdioCollector { id: outCollector; onStreamFinished: cli.part() }
    stderr: StdioCollector { id: errCollector; onStreamFinished: cli.part() }
    onExited: function(exitCode) { cli.code = exitCode; cli.part() }
  }

  // A program that never started sends no exit and no streams. Seen idle
  // twice in a row while still waiting, the command is given up on, so the
  // panel says so instead of waiting for good.
  property int idleTicks: 0
  Timer {
    id: settleTimer
    interval: 1000
    repeat: true
    running: cli.waiting
    onTriggered: {
      cli.idleTicks = proc.running ? 0 : cli.idleTicks + 1
      if (cli.idleTicks >= 2) cli.settle()
    }
  }
}
