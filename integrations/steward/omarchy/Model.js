.pragma library

// What the bar widget and its panel know, apart from drawing it. Nothing here
// touches the shell, so the same file is run under Node by tests/model.mjs.

// A status written longer ago than this, in seconds, belongs to a daemon that
// is gone, whatever it says about itself.
var STALE_SECONDS = 30

// The most apps and days the panel lists.
var MAX_APPS = 8

// A length of time as people say it: 3h 12m, 45m, 30s. The same words
// `steward today` uses.
function duration(seconds) {
  var total = Math.max(0, Math.floor(Number(seconds) || 0))
  var hours = Math.floor(total / 3600)
  var minutes = Math.floor((total % 3600) / 60)
  if (hours > 0) return hours + "h " + minutes + "m"
  if (minutes > 0) return minutes + "m"
  if (total > 0) return total + "s"
  return "0m"
}

// The same, as the lines of a label on a vertical bar: ["3h", "12m"].
function durationLines(seconds) {
  return duration(seconds).split(" ")
}

// The status object the daemon keeps, or null if the text is not one.
function parseStatus(text) {
  var parsed
  try { parsed = JSON.parse(String(text || "")) } catch (e) { return null }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null
  var tops = Array.isArray(parsed.top_apps) ? parsed.top_apps : []
  return {
    running: parsed.running === true,
    present: parsed.present === true,
    app: typeof parsed.app === "string" ? parsed.app : "",
    todaySeconds: Math.max(0, Number(parsed.today_seconds) || 0),
    updated: Number(parsed.updated) || 0,
    topApps: tops.map(function(entry) {
      return {
        app: String(entry.app || ""),
        name: String(entry.name || entry.app || ""),
        seconds: Math.max(0, Number(entry.seconds) || 0)
      }
    })
  }
}

// Whether the daemon behind a status is running now: it says so, and said it
// recently.
function isLive(status, nowSeconds) {
  if (!status || !status.running) return false
  return nowSeconds - status.updated <= STALE_SECONDS
}

// What the bar shows: today's total, or "off" if nothing has ever been
// recorded and the daemon is not running.
function label(status, nowSeconds) {
  if (!status) return "off"
  if (!isLive(status, nowSeconds) && status.todaySeconds === 0) return "off"
  return duration(status.todaySeconds)
}

// What the bar says when hovered, in one line.
function tooltip(status, nowSeconds) {
  if (!status) return "Screen time is not running. Start it with: systemctl --user enable --now steward"
  var total = "Screen time today: " + duration(status.todaySeconds)
  if (!isLive(status, nowSeconds)) return total + " (not running)"
  if (!status.present) return total + " (away)"
  if (status.app === "") return total
  var name = nameOf(status, status.app)
  return total + " (now in " + name + ")"
}

// The display name for an app, from the status's list of top apps.
function nameOf(status, app) {
  for (var i = 0; i < status.topApps.length; i++)
    if (status.topApps[i].app === app) return status.topApps[i].name
  return app
}

// Rows for a bar chart: each with a share of the largest of the first
// `scaled` entries (all of them if that is left out), between 0 and 1.
function rows(entries, labelOf, secondsOf, scaled) {
  var largest = 0
  var count = scaled === undefined ? entries.length : Math.min(scaled, entries.length)
  for (var i = 0; i < count; i++)
    largest = Math.max(largest, Number(secondsOf(entries[i])) || 0)
  var out = []
  for (var j = 0; j < entries.length; j++) {
    var seconds = Math.max(0, Number(secondsOf(entries[j])) || 0)
    out.push({
      label: String(labelOf(entries[j])),
      seconds: seconds,
      text: duration(seconds),
      share: largest > 0 ? Math.min(1, seconds / largest) : 0
    })
  }
  return out
}

// `steward today --json`, as rows of the apps: at most MAX_APPS, the rest
// added up into one.
function appRows(text) {
  var parsed
  try { parsed = JSON.parse(String(text || "")) } catch (e) { return null }
  if (!parsed || !Array.isArray(parsed.apps)) return null
  var apps = parsed.apps.map(function(a) {
    return { name: String(a.name || a.app || ""), seconds: Math.max(0, Number(a.seconds) || 0) }
  })
  var shown = apps.slice(0, MAX_APPS)
  var rest = apps.slice(MAX_APPS)
  var scaled = shown.length
  if (rest.length > 0) {
    var sum = 0
    for (var i = 0; i < rest.length; i++) sum += rest[i].seconds
    shown.push({ name: rest.length + " others", seconds: sum })
  }
  return {
    total: Math.max(0, Number(parsed.seconds) || 0),
    date: String(parsed.date || ""),
    // The rest added up can outweigh the largest app; its bar stops at full.
    rows: rows(shown, function(a) { return a.name }, function(a) { return a.seconds }, scaled)
  }
}

// `steward week --json`, as rows of the days, the earliest first, with the
// last one marked as today.
function weekRows(text) {
  var parsed
  try { parsed = JSON.parse(String(text || "")) } catch (e) { return null }
  if (!parsed || !Array.isArray(parsed.days)) return null
  var days = parsed.days
  var built = rows(days, function(d) { return d.weekday || d.date || "" },
                   function(d) { return d.seconds })
  for (var i = 0; i < built.length; i++) built[i].today = i === built.length - 1
  return { total: Math.max(0, Number(parsed.seconds) || 0), rows: built }
}

// The date as people write it in a list: "Sat 10 Oct", from 2026-10-10.
function dateLabel(isoDate) {
  var parts = String(isoDate || "").split("-")
  if (parts.length !== 3) return String(isoDate || "")
  var months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
  var weekdays = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"]
  var year = Number(parts[0]), month = Number(parts[1]), day = Number(parts[2])
  if (!(month >= 1 && month <= 12) || !(day >= 1 && day <= 31)) return String(isoDate)
  var weekday = new Date(Date.UTC(year, month - 1, day)).getUTCDay()
  return weekdays[weekday] + " " + day + " " + months[month - 1]
}

// One line saying where the person is, for the foot of the panel.
function footer(status, nowSeconds) {
  if (!status) return "Not running. Start it with: systemctl --user enable --now steward"
  if (!isLive(status, nowSeconds)) return "Not running. Start it with: systemctl --user enable --now steward"
  if (!status.present) return "Away"
  if (status.app === "") return "Here, no window has focus"
  return "Here, in " + nameOf(status, status.app)
}

// Prune, disk, memory and agents: what the other tabs of the panel show. The
// commands give sizes in bytes and times in unix seconds; these turn them
// into words and rows. Nothing here runs a command.

// The panel's tabs, in the order Tab walks them.
var TABS = [
  { value: "time", label: "Time" },
  { value: "prune", label: "Suggestions" },
  { value: "disk", label: "Disk" },
  { value: "memory", label: "Memory" },
  { value: "agents", label: "Agents" }
]

// The most rows a loaded list (conversations, skills...) shows.
var MAX_LIST = 60

// The index of the tab `step` places from `current`, and whether that walked
// off either end: the bar then hands Tab on to the next panel.
function stepTab(current, step) {
  var at = 0
  for (var i = 0; i < TABS.length; i++) if (TABS[i].value === current) at = i
  var next = at + step
  return { value: TABS[Math.max(0, Math.min(TABS.length - 1, next))].value,
           off: next < 0 || next >= TABS.length }
}

// A size the way `steward` prints one: binary units, one decimal.
function bytes(n) {
  var units = ["B", "KiB", "MiB", "GiB", "TiB"]
  var whole = Math.max(0, Math.floor(Number(n) || 0))
  var tenths = 0
  var unit = 0
  while (whole >= 1024 && unit < units.length - 1) {
    tenths = Math.floor((whole % 1024) * 10 / 1024)
    whole = Math.floor(whole / 1024)
    unit += 1
  }
  if (unit === 0) return whole + " B"
  return whole + "." + tenths + " " + units[unit]
}

// How long ago `at` was, from `now`: "just now", "5m ago", "3h ago", "2d ago".
function ago(at, now) {
  var then = Number(at)
  if (!then) return "never"
  var seconds = Math.max(0, Math.floor(Number(now) - then))
  if (seconds < 60) return "just now"
  if (seconds < 3600) return Math.floor(seconds / 60) + "m ago"
  if (seconds < 86400) return Math.floor(seconds / 3600) + "h ago"
  return Math.floor(seconds / 86400) + "d ago"
}

// A whole number with commas, "4,125,070": QML's toLocaleString gives
// "4.12507e+06" for large ones.
function grouped(n) {
  var digits = String(Math.max(0, Math.round(Number(n) || 0)))
  var out = ""
  for (var i = 0; i < digits.length; i++) {
    if (i > 0 && (digits.length - i) % 3 === 0) out += ","
    out += digits.charAt(i)
  }
  return out
}

// A count with its noun, "1 file" or "3 files".
function count(n, one, many) {
  return n + " " + (n === 1 ? one : (many || one + "s"))
}

// JSON from a command, or null if it said something else.
function parseJson(text) {
  try { return JSON.parse(String(text || "")) } catch (e) { return null }
}

// What to say when a command failed: the last thing it wrote to standard
// error (the CLI's "steward: ..." line), or its exit code.
function cliError(code, err) {
  var lines = String(err || "").split("\n").map(function(l) { return l.trim() })
    .filter(function(l) { return l !== "" })
  if (lines.length > 0) return lines[lines.length - 1]
  if (code < 0) return "it could not be started"
  return "it stopped with exit code " + code
}

// A list, or none. A list that went through a ListView's model comes back as
// a list-like object that is not an Array, so those are copied into one.
function arrayOf(value) {
  if (Array.isArray(value)) return value
  if (value && typeof value === "object" && typeof value.length === "number")
    return Array.prototype.slice.call(value)
  return []
}

// `steward prune panel --json`, checked and with every list there, or null.
function parsePanel(text) {
  var parsed = parseJson(text)
  if (!parsed || typeof parsed !== "object" || parsed.schema !== 1) return null
  var counts = parsed.counts || {}
  var summaries = parsed.summaries || {}
  return {
    generatedAt: Number(parsed.generated_at) || 0,
    openTotal: Number(parsed.open_total) || 0,
    openBytes: Number(counts.open_bytes) || 0,
    kinds: arrayOf(counts.kind),
    statuses: arrayOf(counts.status),
    approved: arrayOf(parsed.approved),
    open: arrayOf(parsed.open),
    scans: arrayOf(parsed.scans),
    summaries: {
      disk: summaries.disk || null,
      memory: summaries.memory || null,
      agents: summaries.agents || null,
      skills: summaries.skills || null
    }
  }
}

// The header of the suggestions: open_bytes counts some caches twice where
// sources overlap, so it is "up to".
function pruneHeadline(panel) {
  if (!panel) return ""
  if (panel.openTotal === 0) return "Nothing to suggest"
  return "Up to " + bytes(panel.openBytes) + " in " + count(panel.openTotal, "suggestion")
}

// When the sources last looked, and how it went: "Scanned 5m ago, 9.0 s,
// 1 source failed".
function scanLine(panel, now) {
  if (!panel || panel.scans.length === 0) return "Never scanned. Scan now looks at every source."
  var latest = 0, took = 0, failed = 0, over = 0
  for (var i = 0; i < panel.scans.length; i++) {
    var s = panel.scans[i]
    latest = Math.max(latest, Number(s.at) || 0)
    took = Math.max(took, Number(s.took_ms) || 0)
    if (s.error) failed += 1
    if (s.over_budget) over += 1
  }
  var parts = ["Scanned " + ago(latest, now)]
  parts.push("slowest source " + (took / 1000).toFixed(1) + " s")
  if (failed > 0) parts.push(count(failed, "source") + " failed")
  if (over > 0) parts.push(count(over, "source") + " over budget")
  return parts.join(", ")
}

// The kind chips: "All" first, then each kind with its count, the largest
// first as the command orders them.
function kindChips(panel) {
  if (!panel) return []
  var chips = [{ value: "", label: "All " + panel.openTotal }]
  for (var i = 0; i < panel.kinds.length; i++) {
    var k = panel.kinds[i]
    chips.push({ value: String(k.name), label: String(k.name) + " " + (Number(k.proposals) || 0),
                 tooltip: bytes(k.bytes) })
  }
  return chips
}

// The rows of the suggestions list: the approved ones (waiting for Apply),
// then the open ones of `kind` (all if ""), largest first, then what was
// applied lately. Headings are rows too, so one ListView scrolls it all.
// The panel's JSON carries only the largest 200 open; `ofKind`, when given,
// is `prune list --kind KIND` for a kind with more than those.
function pruneRows(panel, kind, done, ofKind) {
  var rows = []
  if (!panel) return rows
  var pick = function(p) { return kind === "" || p.kind === kind }
  var approved = panel.approved.filter(pick)
  var source = kind !== "" && Array.isArray(ofKind) ? ofKind : panel.open
  var open = arrayOf(source).filter(function(p) { return pick(p) && p.status === "open" })
  open.sort(function(a, b) { return (Number(b.bytes) || 0) - (Number(a.bytes) || 0) })
  if (approved.length > 0) {
    rows.push({ heading: "APPROVED, WAITING TO BE APPLIED" })
    approved.forEach(function(p) { rows.push({ proposal: p }) })
  }
  rows.push({ heading: kind === "" ? "OPEN" : "OPEN: " + kind.toUpperCase() })
  open.forEach(function(p) { rows.push({ proposal: p }) })
  if (open.length === 0) rows.push({ empty: "Nothing open here." })
  var shownOpen = kind === "" ? panel.openTotal : kindCount(panel, kind)
  if (open.length < shownOpen)
    rows.push({ empty: "The largest " + open.length + " of " + shownOpen + " are shown." })
  var shownDone = arrayOf(done).filter(pick)
  if (shownDone.length > 0) {
    rows.push({ heading: "APPLIED LATELY, OR TRIED" })
    shownDone.forEach(function(p) { rows.push({ proposal: p }) })
  }
  return rows
}

// How many of `kind` are open, from the counts.
function kindCount(panel, kind) {
  for (var i = 0; i < panel.kinds.length; i++)
    if (panel.kinds[i].name === kind) return Number(panel.kinds[i].proposals) || 0
  return 0
}

// The proposals of `prune list --json` (applied ones, for Undo).
function listedProposals(text) {
  var parsed = parseJson(text)
  if (!parsed || !Array.isArray(parsed.proposals)) return null
  return parsed.proposals
}

// One line under a proposal's title: where it came from and how sure.
function proposalMeta(p) {
  var parts = [String(p.source || "")]
  parts.push(String(p.risk || "?") + " risk")
  parts.push(String(p.confidence || "?") + " confidence")
  if (p.priority !== null && p.priority !== undefined) parts.push("agent priority " + p.priority)
  if (p.status && p.status !== "open") parts.push(String(p.status))
  return parts.join(", ")
}

// The first piece of evidence, or the detail when there is none.
function firstFact(p) {
  var evidence = arrayOf(p.evidence)
  if (evidence.length > 0 && evidence[0].fact) return String(evidence[0].fact)
  return String(p.detail || "")
}

// A note as a line: "agent:claude: ..." or "panel: ...". `author` says who;
// `agent` is only whether that was an agent.
function noteLine(n) {
  var who = String(n.author || "note")
  var priority = n.priority !== null && n.priority !== undefined ? " (priority " + n.priority + ")" : ""
  return who + priority + ": " + String(n.text || "")
}

// An item's label for a message: a path's last part, anything else as it is.
function shortLabel(label) {
  var text = String(label || "")
  if (text.charAt(0) !== "/") return text
  var parts = text.split("/").filter(function(part) { return part !== "" })
  return parts.length > 0 ? parts[parts.length - 1] : text
}

// What one item's action does, in a few words.
function actionText(action) {
  if (!action) return ""
  switch (action.do) {
  case "trash": return "to the Trash"
  case "delete": return "delete"
  case "empty-dir": return "empty the folder"
  case "run": return "run " + arrayOf(action.argv).join(" ")
  case "root": return "as root: " + String(action.verb || "") + (arrayOf(action.args).length ? " " + arrayOf(action.args).join(" ") : "")
  default: return String(action.do || "")
  }
}

// What Apply will do, for the button that asks once more:
// "Apply: trash 34 files, 6.3 MiB?". Counted from the items the view carries;
// when they were cut short, the rest is said as "N more items".
function applyQuestion(p) {
  var items = arrayOf(p.items)
  var tally = {}
  var order = []
  var shown = 0
  for (var i = 0; i < items.length; i++) {
    if (items[i].excluded) continue
    var what = items[i].action ? String(items[i].action.do) : "?"
    if (!(what in tally)) { tally[what] = 0; order.push(what) }
    tally[what] += 1
    shown += 1
  }
  var words = {
    "trash": function(n) { return "trash " + count(n, "file") },
    "delete": function(n) { return "delete " + count(n, "item") },
    "empty-dir": function(n) { return "empty " + count(n, "folder") },
    "run": function(n) { return "run " + count(n, "command") },
    "root": function(n) { return "run " + count(n, "task") + " as root" }
  }
  var parts = order.map(function(w) { return words[w] ? words[w](tally[w]) : w + " " + tally[w] })
  var rest = (Number(p.items_total) || items.length) - items.length
  if (rest > 0) parts.push(count(rest, "more item"))
  if (parts.length === 0) parts.push("nothing")
  return "Apply: " + parts.join(", ") + ", " + bytes(p.items_bytes) + "?"
}

// Items cut short at 50: "50 of 943 items shown, 2.1 GiB in all".
function itemsFooter(p) {
  var items = arrayOf(p.items)
  var total = Number(p.items_total) || items.length
  if (total <= items.length) return count(total, "item") + ", " + bytes(p.items_bytes)
  return items.length + " of " + total + " items shown, " + bytes(p.items_bytes) + " in all"
}

// What applying a proposal did (an `Applied`, as `prune apply --json` prints
// one and as a proposal keeps it in `outcome`): a headline, and a line for
// each item that was not done.
function outcomeOf(a) {
  if (!a || typeof a !== "object") return null
  var lines = arrayOf(a.items).filter(function(item) { return item.result !== "done" })
    .map(function(item) { return item.result + " " + shortLabel(item.label) + ": " + item.message })
  arrayOf(a.follow_ups).forEach(function(id) { lines.push("new suggestion: " + id) })
  return {
    id: String(a.id || ""),
    headline: String(a.status || "") + ": " + bytes(a.freed_bytes) + " freed, "
      + (Number(a.done) || 0) + " done, " + (Number(a.refused) || 0) + " refused, "
      + (Number(a.failed) || 0) + " failed",
    lines: lines
  }
}

// `prune apply ID --json`: a list, one outcome for each proposal applied.
function applyOutcome(text) {
  var parsed = parseJson(text)
  if (!Array.isArray(parsed)) return null
  return parsed.map(outcomeOf)
}

// A share of a whole, between 0 and 1.
function share(part, whole) {
  var w = Number(whole) || 0
  if (w <= 0) return 0
  return Math.max(0, Math.min(1, (Number(part) || 0) / w))
}

// The disk summary (`summaries.disk.data`) as the Disk tab shows it.
function diskView(data) {
  if (!data) return null
  var top = arrayOf(data.top)
  var largest = top.length ? Math.max.apply(null, top.map(function(t) { return Number(t.bytes) || 0 })) : 0
  var total = Number(data.total) || 0
  var available = Number(data.available) || 0
  return {
    root: String(data.root || ""),
    space: total > 0 ? bytes(available) + " available of " + bytes(total) : "",
    used: share(total - available, total),
    scanned: bytes(data.bytes) + " in " + grouped(data.files) + " files",
    scannedAt: Number(data.scanned_at) || 0,
    stale: data.freshness === "stale" || (data.freshness && data.freshness.status === "stale"),
    rows: top.map(function(t) {
      return { label: String(t.name || t.path || ""), path: String(t.path || ""),
               category: String(t.category || ""), reclaim: t.reclaim ? String(t.reclaim) : "",
               text: bytes(t.bytes), share: share(t.bytes, largest) }
    })
  }
}

// `steward disk report --json` in the summary's own shape, so the Disk tab
// draws either one the same way.
function diskReport(text) {
  var parsed = parseJson(text)
  if (!parsed || !parsed.tree || !parsed.space) return null
  var children = arrayOf(parsed.tree.children).slice()
  children.sort(function(a, b) { return (Number(b.bytes) || 0) - (Number(a.bytes) || 0) })
  return {
    root: parsed.root,
    total: parsed.space.total,
    free: parsed.space.free,
    available: parsed.space.available,
    bytes: parsed.tree.bytes,
    files: parsed.tree.files,
    scanned_at: parsed.freshness ? parsed.freshness.scanned_at : 0,
    freshness: parsed.freshness ? parsed.freshness.status : "",
    top: children.map(function(c) {
      return { name: c.name, path: c.path, bytes: c.bytes, category: c.category, reclaim: c.reclaim || null }
    })
  }
}

// The memory summary, or `steward memory --json`, as the Memory tab shows
// it. The summary calls its list `top`, the command `apps`.
function memoryView(data) {
  if (!data || !data.ram) return null
  var ram = data.ram, swap = data.swap || {}
  var apps = arrayOf(data.top).length ? arrayOf(data.top) : arrayOf(data.apps)
  var largest = apps.length ? Math.max.apply(null, apps.map(function(a) { return Number(a.bytes) || 0 })) : 0
  var stuck = Array.isArray(data.stuck) ? data.stuck.length : (Number(data.stuck) || 0)
  return {
    ram: bytes(ram.used_bytes) + " used of " + bytes(ram.total_bytes) + ", " + bytes(ram.cache_bytes) + " cache",
    ramShare: share(ram.used_bytes, ram.total_bytes),
    swap: Number(swap.total_bytes) > 0 ? bytes(swap.used_bytes) + " used of " + bytes(swap.total_bytes) : "No swap",
    swapShare: share(swap.used_bytes, swap.total_bytes),
    stuck: stuck > 0 ? count(stuck, "process", "processes") + " stuck" : "",
    total: Number(data.apps_total) || apps.length,
    rows: apps.map(function(a) {
      return { label: String(a.name || a.unit || ""), unit: String(a.unit || ""),
               quittable: a.quittable === true, text: bytes(a.bytes), share: share(a.bytes, largest) }
    })
  }
}

// The conversations summary as rows by tool, the largest first.
function agentsView(data) {
  if (!data) return null
  var tools = arrayOf(data.tools).slice()
  tools.sort(function(a, b) { return (Number(b.bytes) || 0) - (Number(a.bytes) || 0) })
  var largest = tools.length ? Number(tools[0].bytes) || 0 : 0
  return {
    headline: count(Number(data.conversations) || 0, "conversation") + ", " + bytes(data.bytes),
    stale: count(Number(data.stale) || 0, "stale conversation") + ", " + bytes(data.stale_bytes),
    rows: tools.map(function(t) {
      return { label: String(t.label || t.tool || ""),
               text: bytes(t.bytes) + ", " + (Number(t.conversations) || 0),
               share: share(t.bytes, largest) }
    })
  }
}

// The skills summary: the totals, and one line per agent.
function skillsView(data) {
  if (!data) return null
  return {
    headline: count(Number(data.skills) || 0, "skill") + ", " + count(Number(data.plugins) || 0, "plugin")
      + ", " + count(Number(data.mcp_servers) || 0, "MCP server"),
    attention: Number(data.attention) || 0,
    rows: arrayOf(data.agents).map(function(a) {
      return { label: String(a.agent || ""), running: a.running === true,
               text: count(Number(a.skills) || 0, "skill") + ", " + (Number(a.mcp_servers) || 0) + " MCP, "
                 + (Number(a.tokens_per_turn) || 0) + " tokens a turn" }
    })
  }
}

// One of the Agents tab's lists, from its command, as {title, rows, total}:
// each row a title, a detail line and a size. null if it is not that list.
function agentList(which, text, now) {
  var parsed = parseJson(text)
  if (!parsed) return null
  var rows = []
  var total = 0
  if (which === "conversations") {
    if (!Array.isArray(parsed.conversations)) return null
    total = Number(parsed.total) || parsed.conversations.length
    rows = parsed.conversations.map(function(c) {
      return { title: String(c.title || c.id || ""), size: bytes(c.bytes),
               detail: String(c.tool || "") + ", " + ago(c.last_activity, now) + ", "
                 + count(Number(c.messages) || 0, "message") + (c.project ? ", " + c.project : "") }
    })
  } else if (which === "clusters") {
    if (!Array.isArray(parsed.clusters)) return null
    total = Number(parsed.total) || parsed.clusters.length
    rows = parsed.clusters.map(function(c) {
      var members = arrayOf(c.members)
      return { title: members.map(function(m) { return m.title }).join(" / "), size: bytes(c.bytes),
               detail: count(members.length, "conversation") + ", " + Math.round((Number(c.score) || 0) * 100)
                 + "% alike" + (c.project ? ", " + c.project : "") }
    })
  } else if (which === "skills") {
    if (!Array.isArray(parsed.skills)) return null
    total = parsed.skills.length
    var flagged = {}
    arrayOf(parsed.attention).forEach(function(a) { flagged[a.subject] = (flagged[a.subject] || 0) + 1 })
    rows = parsed.skills.map(function(s) {
      var issues = arrayOf(s.attention).length + (flagged[s.key] || 0)
      return { title: String(s.display_name || s.dir_name || ""), size: bytes(s.bytes),
               detail: arrayOf(s.agents).join(", ") + ", " + String(s.scope || "")
                 + (issues > 0 ? ", " + count(issues, "thing") + " to look at" : ""),
               flagged: issues > 0 }
    })
    rows.sort(function(a, b) { return (b.flagged ? 1 : 0) - (a.flagged ? 1 : 0) })
  } else if (which === "mcp") {
    if (!Array.isArray(parsed.mcp_servers)) return null
    total = Number(parsed.total) || parsed.mcp_servers.length
    rows = parsed.mcp_servers.map(function(m) {
      var issues = arrayOf(m.attention).length
      return { title: String(m.name || ""), size: "",
               detail: arrayOf(m.agents).join(", ") + (m.synced ? ", synced" : "")
                 + (issues > 0 ? ", " + count(issues, "thing") + " to look at" : ""),
               flagged: issues > 0 }
    })
  } else {
    return null
  }
  return { total: total, rows: rows.slice(0, MAX_LIST) }
}
