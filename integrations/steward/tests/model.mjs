// Tests for omarchy/Model.js, which the shell runs as QML's JavaScript and
// this runs under Node. Only the first line differs: QML's `.pragma library`.
//
//   node tests/model.mjs

import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

const here = dirname(fileURLToPath(import.meta.url))
const source = readFileSync(join(here, "../omarchy/Model.js"), "utf8")
assert.ok(source.startsWith(".pragma library\n"), "Model.js is a QML library")
const Model = new Function(`${source.replace(".pragma library", "")}
return { duration, durationLines, parseStatus, isLive, label, tooltip, nameOf, rows, appRows, weekRows, dateLabel, footer, STALE_SECONDS, MAX_APPS,
  TABS, stepTab, bytes, ago, count, grouped, cliError, parsePanel, pruneHeadline, scanLine, kindChips, pruneRows,
  listedProposals, proposalMeta, firstFact, noteLine, shortLabel, actionText, applyQuestion, itemsFooter, applyOutcome, outcomeOf,
  share, diskView, diskReport, memoryView, agentsView, skillsView, agentList, MAX_LIST }`)()

let checks = 0
const check = (name, fn) => { fn(); checks += 1 }

check("durations read as they do in the terminal", () => {
  assert.equal(Model.duration(0), "0m")
  assert.equal(Model.duration(9), "9s")
  assert.equal(Model.duration(60), "1m")
  assert.equal(Model.duration(3599), "59m")
  assert.equal(Model.duration(3600), "1h 0m")
  assert.equal(Model.duration(11520), "3h 12m")
  assert.equal(Model.duration(-5), "0m")
  assert.equal(Model.duration("junk"), "0m")
  assert.deepEqual(Model.durationLines(11520), ["3h", "12m"])
  assert.deepEqual(Model.durationLines(300), ["5m"])
})

const NOW = 1791701276
const live = {
  schema: 1, running: true, present: true, app: "kitty", today_seconds: 11520,
  top_apps: [{ app: "kitty", name: "Kitty", seconds: 6000 }, { app: "brave-browser", name: "Brave", seconds: 3720 }],
  date: "2026-10-10", updated: NOW - 2,
}

check("a status is read, and anything else is not one", () => {
  const status = Model.parseStatus(JSON.stringify(live))
  assert.equal(status.todaySeconds, 11520)
  assert.equal(status.app, "kitty")
  assert.equal(status.topApps[1].name, "Brave")
  assert.equal(Model.parseStatus("not json"), null)
  assert.equal(Model.parseStatus("[]"), null)
  assert.equal(Model.parseStatus(""), null)
  assert.equal(Model.parseStatus(JSON.stringify({ running: true })).todaySeconds, 0)
  assert.equal(Model.parseStatus(JSON.stringify({ app: null })).app, "")
})

check("the label is today's total, or off when nothing was ever recorded", () => {
  const status = Model.parseStatus(JSON.stringify(live))
  assert.equal(Model.label(status, NOW), "3h 12m")
  assert.equal(Model.label(null, NOW), "off")
  const idle = Model.parseStatus(JSON.stringify({ ...live, running: false, today_seconds: 0 }))
  assert.equal(Model.label(idle, NOW), "off")
  // A daemon that stopped still has a day's total worth showing.
  const stopped = Model.parseStatus(JSON.stringify({ ...live, running: false }))
  assert.equal(Model.label(stopped, NOW), "3h 12m")
})

check("a status the daemon has not rewritten lately is not believed", () => {
  const stale = Model.parseStatus(JSON.stringify({ ...live, updated: NOW - 120 }))
  assert.equal(Model.isLive(stale, NOW), false)
  assert.equal(Model.isLive(Model.parseStatus(JSON.stringify(live)), NOW), true)
  assert.equal(Model.isLive(null, NOW), false)
  assert.match(Model.tooltip(stale, NOW), /not running/)
})

check("the tooltip says where the person is", () => {
  const status = Model.parseStatus(JSON.stringify(live))
  assert.equal(Model.tooltip(status, NOW), "Screen time today: 3h 12m (now in Kitty)")
  const away = Model.parseStatus(JSON.stringify({ ...live, present: false }))
  assert.equal(Model.tooltip(away, NOW), "Screen time today: 3h 12m (away)")
  const unfocused = Model.parseStatus(JSON.stringify({ ...live, app: null }))
  assert.equal(Model.tooltip(unfocused, NOW), "Screen time today: 3h 12m")
  assert.match(Model.tooltip(null, NOW), /systemctl --user enable --now steward/)
  const unknown = Model.parseStatus(JSON.stringify({ ...live, app: "code" }))
  assert.equal(Model.footer(unknown, NOW), "Here, in code")
  assert.equal(Model.footer(status, NOW), "Here, in Kitty")
  assert.equal(Model.footer(away, NOW), "Away")
  assert.match(Model.footer(null, NOW), /^Not running/)
})

check("bars are shares of the largest and a little of something is still something", () => {
  const built = Model.rows([{ n: "a", s: 100 }, { n: "b", s: 50 }, { n: "c", s: 0 }], (e) => e.n, (e) => e.s)
  assert.deepEqual(built.map((r) => r.share), [1, 0.5, 0])
  assert.deepEqual(built.map((r) => r.text), ["1m", "50s", "0m"])
  assert.deepEqual(Model.rows([], (e) => e, (e) => e), [])
  assert.equal(Model.rows([{ n: "z", s: 0 }], (e) => e.n, (e) => e.s)[0].share, 0)
})

check("the apps of the day are listed, the many cut to eight and the rest added up", () => {
  const apps = Array.from({ length: 11 }, (_, n) => ({ app: `app${n}`, name: `App ${n}`, seconds: 600 - n }))
  const text = JSON.stringify({ date: "2026-10-10", seconds: 6000, apps })
  const built = Model.appRows(text)
  assert.equal(built.total, 6000)
  assert.equal(built.rows.length, Model.MAX_APPS + 1)
  assert.equal(built.rows[0].label, "App 0")
  assert.equal(built.rows[0].share, 1)
  assert.equal(built.rows[8].label, "3 others")
  assert.equal(built.rows[8].seconds, 592 + 591 + 590)
  // Scaled to the largest app, and the others' bar stops at full.
  assert.equal(built.rows[8].share, 1)
  assert.ok(built.rows[1].share < 1 && built.rows[1].share > 0.99)
  assert.equal(Model.appRows("nope"), null)
  assert.equal(Model.appRows("{}"), null)
  assert.deepEqual(Model.appRows(JSON.stringify({ date: "d", seconds: 0, apps: [] })).rows, [])
})

check("the week is seven rows with the last one marked as today", () => {
  const days = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"].map((weekday, n) => ({
    date: `2026-10-0${n + 4}`.replace("2026-10-010", "2026-10-10"), weekday, seconds: n === 6 ? 3600 : 1800,
  }))
  const built = Model.weekRows(JSON.stringify({ seconds: 14400, days }))
  assert.equal(built.rows.length, 7)
  assert.deepEqual(built.rows.map((r) => r.label), ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"])
  assert.deepEqual(built.rows.map((r) => r.today), [false, false, false, false, false, false, true])
  assert.equal(built.rows[6].share, 1)
  assert.equal(built.rows[0].share, 0.5)
  assert.equal(built.total, 14400)
  assert.equal(Model.weekRows("{}"), null)
})

check("a date is written the way a list writes it", () => {
  assert.equal(Model.dateLabel("2026-10-10"), "Sat 10 Oct")
  assert.equal(Model.dateLabel("2026-01-01"), "Thu 1 Jan")
  assert.equal(Model.dateLabel("garbage"), "garbage")
  assert.equal(Model.dateLabel("2026-13-40"), "2026-13-40")
  assert.equal(Model.dateLabel(""), "")
})

check("tabs walk in order and say when Tab walks off an end", () => {
  assert.deepEqual(Model.TABS.map((t) => t.value), ["time", "prune", "disk", "memory", "agents"])
  assert.deepEqual(Model.stepTab("time", 1), { value: "prune", off: false })
  assert.deepEqual(Model.stepTab("agents", 1), { value: "agents", off: true })
  assert.deepEqual(Model.stepTab("time", -1), { value: "time", off: true })
  assert.deepEqual(Model.stepTab("nonsense", 1), { value: "prune", off: false })
})

check("sizes read as the CLI prints them, and times as how long ago", () => {
  assert.equal(Model.bytes(0), "0 B")
  assert.equal(Model.bytes(1023), "1023 B")
  assert.equal(Model.bytes(1536), "1.5 KiB")
  assert.equal(Model.bytes(6252219), "5.9 MiB")
  assert.equal(Model.bytes(455978628146), "424.6 GiB")
  assert.equal(Model.bytes(-4), "0 B")
  assert.equal(Model.bytes("junk"), "0 B")
  assert.equal(Model.ago(0, NOW), "never")
  assert.equal(Model.ago(NOW - 5, NOW), "just now")
  assert.equal(Model.ago(NOW - 300, NOW), "5m ago")
  assert.equal(Model.ago(NOW - 7200, NOW), "2h ago")
  assert.equal(Model.ago(NOW - 3 * 86400, NOW), "3d ago")
  assert.equal(Model.count(1, "file"), "1 file")
  assert.equal(Model.count(2, "process", "processes"), "2 processes")
  assert.equal(Model.grouped(4125070), "4,125,070")
  assert.equal(Model.grouped(999), "999")
  assert.equal(Model.grouped(1000), "1,000")
})

check("a failed command is told by its last line on standard error", () => {
  assert.equal(Model.cliError(1, "warning\nsteward: no proposal \"x\"\n\n"), "steward: no proposal \"x\"")
  assert.equal(Model.cliError(2, ""), "it stopped with exit code 2")
  assert.equal(Model.cliError(-1, ""), "it could not be started")
})

const item = (key, what, bytes, extra = {}) => ({
  key, label: key, bytes, modified: null, excluded: false, preselected: false, action: { do: what, path: key }, ...extra,
})
const proposal = (id, kind, bytes, extra = {}) => ({
  id, source: `prune.${kind}`, kind, status: "open", title: id, detail: "the detail", bytes, bytes_then: bytes,
  risk: "low", confidence: "high", preselected: false, needs_root: false, undoable: true, first_seen: NOW,
  last_seen: NOW, decided_by: null, decided_at: null, returned: null, priority: null,
  evidence: [{ fact: "never opened" }], items_total: 2, items_bytes: bytes,
  items: [item("a", "trash", bytes / 2), item("b", "trash", bytes / 2)], excluded: [], notes: [], outcome: null, ...extra,
})
const panelJson = {
  schema: 1, generated_at: NOW, open_total: 3,
  counts: { status: [{ name: "open", proposals: 3, bytes: 3000 }], kind: [{ name: "cache", proposals: 2, bytes: 2500 }, { name: "screenshot", proposals: 1, bytes: 500 }], source: [], open_bytes: 3000 },
  approved: [proposal("ok", "cache", 100, { status: "approved" })],
  open: [proposal("small", "cache", 500), proposal("big", "cache", 2000), proposal("shots", "screenshot", 500)],
  scans: [{ source: "a", at: NOW - 600, took_ms: 9000, error: null, over_budget: false }, { source: "b", at: NOW - 60, took_ms: 200, error: "boom", over_budget: true }],
  summaries: { disk: null, agents: null, skills: null, memory: null },
}

check("the panel's JSON is read, and anything else is not", () => {
  const panel = Model.parsePanel(JSON.stringify(panelJson))
  assert.equal(panel.openTotal, 3)
  assert.equal(panel.openBytes, 3000)
  assert.equal(Model.parsePanel("nope"), null)
  assert.equal(Model.parsePanel(JSON.stringify({ ...panelJson, schema: 2 })), null)
  assert.deepEqual(Model.parsePanel(JSON.stringify({ schema: 1 })).open, [])
  assert.equal(Model.pruneHeadline(panel), "Up to 2.9 KiB in 3 suggestions")
  assert.equal(Model.pruneHeadline({ ...panel, openTotal: 0 }), "Nothing to suggest")
  assert.equal(Model.scanLine(panel, NOW), "Scanned 1m ago, slowest source 9.0 s, 1 source failed, 1 source over budget")
  assert.match(Model.scanLine({ ...panel, scans: [] }, NOW), /^Never scanned/)
})

check("suggestions list approved first, then open largest first, filtered by kind", () => {
  const panel = Model.parsePanel(JSON.stringify(panelJson))
  assert.deepEqual(Model.kindChips(panel).map((c) => c.label), ["All 3", "cache 2", "screenshot 1"])
  const rows = Model.pruneRows(panel, "", [])
  assert.deepEqual(rows.map((r) => r.heading || r.proposal.id), ["APPROVED, WAITING TO BE APPLIED", "ok", "OPEN", "big", "small", "shots"])
  const shots = Model.pruneRows(panel, "screenshot", [proposal("gone", "screenshot", 9, { status: "applied" })])
  assert.deepEqual(shots.map((r) => r.heading || r.proposal.id), ["OPEN: SCREENSHOT", "shots", "APPLIED LATELY, OR TRIED", "gone"])
  assert.equal(Model.pruneRows(panel, "game", [])[1].empty, "Nothing open here.")
  assert.deepEqual(Model.pruneRows(null, "", []), [])
  // A kind read on its own replaces the capped list, and only open ones show.
  const listed = [proposal("far", "screenshot", 1), proposal("took", "screenshot", 5, { status: "denied" })]
  assert.deepEqual(Model.pruneRows(panel, "screenshot", [], listed).map((r) => r.heading || r.empty || r.proposal.id), ["OPEN: SCREENSHOT", "far"])
  // When the panel holds fewer than are open, it says so.
  const capped = { ...panel, openTotal: 10 }
  assert.equal(Model.pruneRows(capped, "", []).at(-1).empty, "The largest 3 of 10 are shown.")
  // A list that went through a ListView is list-like, not an Array.
  const listLike = { length: 1, 0: item("a", "trash", 10) }
  assert.equal(Model.itemsFooter({ items: listLike, items_total: 1, items_bytes: 10 }), "1 item, 10 B")
})

check("a proposal is described in words, and Apply asks what it will do", () => {
  const p = proposal("shots", "screenshot", 6252219, { priority: 2 })
  assert.equal(Model.proposalMeta(p), "prune.screenshot, low risk, high confidence, agent priority 2")
  assert.equal(Model.firstFact(p), "never opened")
  assert.equal(Model.firstFact({ ...p, evidence: [] }), "the detail")
  assert.equal(Model.applyQuestion(p), "Apply: trash 2 files, 5.9 MiB?")
  const mixed = { ...p, items_total: 60, items: [item("a", "trash", 1), item("b", "run", 1), item("c", "trash", 1, { excluded: true })] }
  assert.equal(Model.applyQuestion(mixed), "Apply: trash 1 file, run 1 command, 57 more items, 5.9 MiB?")
  assert.equal(Model.itemsFooter(mixed), "3 of 60 items shown, 5.9 MiB in all")
  assert.equal(Model.itemsFooter(p), "2 items, 5.9 MiB")
  assert.equal(Model.shortLabel("/home/me/Old/scratch-1.bin"), "scratch-1.bin")
  assert.equal(Model.shortLabel("Sons Of The Forest"), "Sons Of The Forest")
  assert.equal(Model.actionText({ do: "run", argv: ["steam", "steam://uninstall/1"] }), "run steam steam://uninstall/1")
  assert.equal(Model.actionText({ do: "root", verb: "journal", args: ["200"] }), "as root: journal 200")
  assert.equal(Model.noteLine({ agent: true, author: "agent:claude", text: "merge first", priority: 1 }), "agent:claude (priority 1): merge first")
})

check("an apply's outcome is a headline and the items that were not done", () => {
  const text = JSON.stringify([{ id: "x", status: "partial", freed_bytes: 2048, done: 1, refused: 1, failed: 0,
    items: [{ result: "done", label: "a", message: "" }, { result: "refused", label: "b", message: "it changed" }], follow_ups: ["leftovers:y"] }])
  const [out] = Model.applyOutcome(text)
  assert.equal(out.headline, "partial: 2.0 KiB freed, 1 done, 1 refused, 0 failed")
  assert.deepEqual(out.lines, ["refused b: it changed", "new suggestion: leftovers:y"])
  assert.equal(Model.applyOutcome("{}"), null)
  assert.equal(Model.outcomeOf(null), null)
  assert.equal(Model.outcomeOf({ status: "failed", items: [{ result: "failed", label: "/a/b.bin", message: "no" }] }).lines[0], "failed b.bin: no")
  assert.deepEqual(Model.listedProposals(JSON.stringify({ proposals: [] })), [])
  assert.equal(Model.listedProposals("[]"), null)
})

check("disk, memory and agents summaries become rows", () => {
  const disk = Model.diskView({ total: 1000, available: 250, free: 300, bytes: 5000, files: 12, freshness: "stale", root: "/h",
    top: [{ name: ".cache", path: "/h/.cache", bytes: 400, category: "cache", reclaim: "regenerable" }, { name: "Dev", path: "/h/Dev", bytes: 100, category: "code", reclaim: null }] })
  assert.equal(disk.used, 0.75)
  assert.equal(disk.stale, true)
  assert.deepEqual(disk.rows.map((r) => r.share), [1, 0.25])
  assert.equal(Model.diskView(null), null)
  const report = Model.diskReport(JSON.stringify({ root: "/h", space: { total: 10, free: 5, available: 4 }, freshness: { status: "fresh", scanned_at: NOW },
    tree: { bytes: 9, files: 3, children: [{ name: "a", path: "/h/a", bytes: 1, category: "other" }, { name: "b", path: "/h/b", bytes: 8, category: "code" }] } }))
  assert.deepEqual(report.top.map((t) => t.name), ["b", "a"])
  assert.equal(Model.diskView(report).stale, false)
  assert.equal(Model.diskReport("{}"), null)
  const memory = Model.memoryView({ apps_total: 3, stuck: [{ pid: 1 }], ram: { used_bytes: 512, total_bytes: 1024, cache_bytes: 0 }, swap: { total_bytes: 0, used_bytes: 0 },
    apps: [{ name: "Steam", unit: "app-steam.scope", bytes: 200, quittable: true }, { name: "bash", unit: "run.service", bytes: 100, quittable: false }] })
  assert.equal(memory.ramShare, 0.5)
  assert.equal(memory.swap, "No swap")
  assert.equal(memory.stuck, "1 process stuck")
  assert.deepEqual(memory.rows.map((r) => [r.label, r.quittable, r.share]), [["Steam", true, 1], ["bash", false, 0.5]])
  const agents = Model.agentsView({ conversations: 3, bytes: 2048, stale: 1, stale_bytes: 1024,
    tools: [{ label: "Codex", bytes: 10, conversations: 1 }, { label: "Claude Code", bytes: 20, conversations: 2 }] })
  assert.deepEqual(agents.rows.map((r) => r.label), ["Claude Code", "Codex"])
  assert.equal(agents.stale, "1 stale conversation, 1.0 KiB")
  const skills = Model.skillsView({ skills: 2, plugins: 1, mcp_servers: 1, attention: 4, agents: [{ agent: "claude", skills: 2, mcp_servers: 1, tokens_per_turn: 90, running: true }] })
  assert.equal(skills.headline, "2 skills, 1 plugin, 1 MCP server")
  assert.equal(skills.rows[0].text, "2 skills, 1 MCP, 90 tokens a turn")
})

check("the agents' lists are read from their own commands", () => {
  const conversations = Model.agentList("conversations", JSON.stringify({ total: 9, conversations: [{ title: "T", tool: "codex", bytes: 1024, last_activity: NOW - 7200, messages: 3, project: "/p" }] }), NOW)
  assert.equal(conversations.total, 9)
  assert.deepEqual(conversations.rows[0], { title: "T", size: "1.0 KiB", detail: "codex, 2h ago, 3 messages, /p" })
  const clusters = Model.agentList("clusters", JSON.stringify({ clusters: [{ bytes: 1, score: 0.71, project: "/p", members: [{ title: "a" }, { title: "b" }] }] }), NOW)
  assert.equal(clusters.rows[0].detail, "2 conversations, 71% alike, /p")
  const skills = Model.agentList("skills", JSON.stringify({ attention: [{ subject: "k2" }], skills: [{ key: "k1", display_name: "one", agents: ["claude"], scope: "user", bytes: 1, attention: [] }, { key: "k2", display_name: "two", agents: ["codex"], scope: "user", bytes: 1, attention: [] }] }), NOW)
  assert.deepEqual(skills.rows.map((r) => r.title), ["two", "one"])
  const mcp = Model.agentList("mcp", JSON.stringify({ total: 1, mcp_servers: [{ name: "blackhole", agents: ["claude"], synced: true, attention: [] }] }), NOW)
  assert.equal(mcp.rows[0].detail, "claude, synced")
  assert.equal(Model.agentList("mcp", "{}", NOW), null)
  assert.equal(Model.agentList("other", "{}", NOW), null)
  const many = Model.agentList("mcp", JSON.stringify({ mcp_servers: Array.from({ length: 99 }, (_, n) => ({ name: `m${n}` })) }), NOW)
  assert.equal(many.rows.length, Model.MAX_LIST)
})

console.log(`model: ${checks} groups of checks passed`)
