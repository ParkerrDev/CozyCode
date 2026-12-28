"use strict";

// Each task has a permanent storage key, its starting state and a short label.
const features = {
  "Workspace": {
    "Split panes": [
      ["panes", true, "Chat in up to four threads at once"],
      ["paneProjects", true, "Work on different projects side by side"],
      ["paneSpace", true, "Hide the shared toolbar when panes split"],
    ],
    "Projects": [
      ["projectGroups", true, "Group related threads under one project"],
      ["projectFolders", true, "Give one project multiple folders"],
      ["projectMove", true, "Move threads without losing their history"],
    ],
    "Full Sudo access": [
      ["sudo", true, "Run sudo without repeat prompts after setup"],
      ["sudoTools", true, "Allow commands, edits and tools for the active turn"],
      ["sudoLive", true, "Switch access while the agent works"],
    ],
    "Persistent goals": [
      ["goal", true, "Keep /goal running across turns and restarts"],
      ["goalRetry", true, "Retry after temporary errors and usage limits"],
      ["goalRules", true, "Choose whether an agent can pause, edit or give up"],
    ],
    "Live task lists": [
      ["tasks", true, "Keep the plan and completed tasks with the thread"],
      ["tasksEdit", true, "Add, change or remove steps while the agent works"],
      ["tasksNext", true, "Give the agent your edits on its next step"],
    ],
    "Draft stash": [
      ["stash", true, "Save a half-written prompt for later"],
      ["stashAppend", true, "Append it without overwriting your draft"],
      ["stashMedia", true, "Restore attachments in the same window after restart"],
    ],
    "Prompt Library": [
      ["catalog", true, "Search saved drafts and sent prompts in Prompt catalog"],
      ["catalogReuse", true, "Edit a copy before sending"],
      ["catalogStats", true, "Find the prompts and phrases you use most"],
    ],
  },

  "Models & accounts": {
    "Automatic provider fallback": [
      ["pool", true, "Try the next account when one hits a limit"],
      ["fallback", true, "Switch providers when the whole pool runs out"],
      ["fallbackKeep", true, "Keep the thread, goal, tasks and pane together"],
    ],
    "Automatic model selection": [
      ["automatic", true, "Match the model to the prompt and remaining usage"],
      ["autoPreview", true, "See the pick change as you type"],
      ["autoManual", true, "Override the pick for a specific request"],
    ],
    "Model picker & presets": [
      ["models", true, "Switch models inside a conversation"],
      ["scores", true, "Compare intelligence scores and effort levels"],
      ["presets", true, "Set a custom fallback order"],
    ],
    "Usage limits & reset credits": [
      ["accountLimits", true, "See each account’s limits and reset times"],
      ["resetCheck", true, "Check a credit balance without spending it"],
      ["resetUse", true, "Apply a Codex or Claude reset inside CozyCode"],
    ],
    "Multiple accounts": [
      ["profiles", true, "Keep separate sign-ins for the same provider"],
      ["preferred", true, "Pick an account or let the pool choose"],
      ["customProvider", true, "Add a custom command as a provider"],
    ],
    "Routing quality": [
      ["effort", true, "Choose effort automatically in ActionShell"],
      ["routingTest", false, "Compare automatic picks on easy and difficult tasks"],
      ["handoffTest", false, "Verify long handoffs across every provider pair"],
    ],
  },

  "Skills & tools": {
    "MCP and skill sync": [
      ["syncMcp", true, "Share MCP servers across enrolled harnesses"],
      ["syncSkills", true, "Sync skills and rules across computers"],
      ["syncStatus", true, "Check the last sync or run it now"],
    ],
    "Signed-in browser extension": [
      ["realBrowser", true, "Use your everyday Brave profile and site logins"],
      ["agentTab", true, "Work in a separate window without taking focus"],
      ["sharedTab", true, "Share a specific tab with an agent"],
    ],
    "Lazy MCP and skill loading": [
      ["lazyMcp", true, "Start MCP servers on first use"],
      ["lean", true, "Start Codex or Claude with fewer tools and skills"],
      ["lazySkills", false, "Load only relevant skill descriptions across all harnesses"],
      ["lazyMeasure", false, "Measure tokens saved with a large tool library"],
    ],
    "Hot reload for MCP and skills": [
      ["rescan", true, "Detect changed skills and server settings"],
      ["reload", true, "Refresh tools during a running Codex turn"],
      ["reloadAll", false, "Refresh every provider without starting a new turn"],
    ],
    "Extensions & marketplace": [
      ["market", true, "Browse extensions, skills, MCP servers and actions"],
      ["extension", true, "Let an agent add a workspace control"],
      ["tools", false, "Bundle all required tools in a clean install"],
    ],
  },

  "Learning & actions": {
    "Self-improving skills": [
      ["learnSkills", true, "Turn reusable procedures into skills"],
      ["learnLimit", true, "Keep learned skills small and limit their number"],
      ["learnChanges", true, "Show a quiet notice when a skill changes"],
    ],
    "Shared memory": [
      ["preferences", true, "Recall preferences across harnesses and ActionShell"],
      ["memoryLimit", true, "Consolidate lessons when memory fills up"],
      ["memoryReview", true, "Review proposed replacements and deletions"],
    ],
    "Action library": [
      ["library", true, "Search actions with ! in the composer"],
      ["actionEdit", true, "Create and edit local actions"],
      ["actionShare", true, "Use the same actions in chat and ActionShell"],
    ],
    "Action engine": [
      ["actionMatch", true, "Match a request to a shortcut without a model call"],
      ["actionSelect", true, "Offer numbered choices for close matches in the shell"],
      ["actionVerify", true, "Check each step and stop on failure"],
    ],
    "Self-improving actions": [
      ["actionRepeat", true, "Replay a successful command in a fresh shell"],
      ["actionPromote", true, "Turn a successful repeat into a named action"],
      ["actions", false, "Learn shortcuts from any provider’s work"],
      ["actionRepair", false, "Repair shortcuts when tools or targets change"],
    ],
    "Natural language commands": [
      ["typos", true, "Recognize common typos in action names"],
      ["corrections", true, "Keep recent context when you correct a command"],
      ["intent", false, "Match paraphrases without changing the intended target"],
      ["media", false, "Resolve misspelled titles to the right media"],
    ],
    "Home & device actions": [
      ["devicePlan", true, "Plan different colors for two lights in one request"],
      ["casting", false, "Verify that ending a cast leaves the TV on"],
      ["rainbow", false, "Check smooth rainbow effects on both lights"],
      ["deviceRepeat", false, "Repeat a new device task instantly from another shell"],
    ],
    "Personal shortcuts": [
      ["math", true, "Calculate expressions locally"],
      ["mail", false, "Read new mail aloud"],
      ["maps", false, "Look up routes and distances"],
    ],
  },

  "Context & coordination": {
    "Model context inspector": [
      ["context", true, "Preview instructions and memory before sending"],
      ["capture", true, "Inspect the latest request CozyCode captured"],
      ["tokens", true, "Compare local token counts with provider totals"],
      ["privacy", true, "Control capture, shared history and memory"],
    ],
    "Parallel background compaction": [
      ["compactReport", true, "Show provider compactions beside the right reply"],
      ["compactLive", false, "Compact history while the agent keeps working"],
      ["compactParallel", false, "Compact several threads at once without blocking sends"],
      ["compactKeep", false, "Keep active tasks, decisions and changed files intact"],
    ],
    "System awareness": [
      ["recent", true, "Summarize recent Atuin, Bash and Zsh commands"],
      ["resources", true, "Show load, memory, disk space and crashes"],
      ["siblings", true, "See other active threads, commands and builds"],
      ["capabilities", true, "List available tools, MCP servers, skills and actions"],
    ],
    "Parallel agents": [
      ["delegate", true, "Delegate work to another provider"],
      ["checkout", true, "Give an agent an isolated Git worktree"],
      ["lineage", true, "Follow child threads and stop one independently"],
    ],
    "Goal completion checks": [
      ["goalStop", true, "Keep an explicit stop in effect after restart"],
      ["goalEvidence", false, "Require passing checks before a goal can finish"],
      ["goalRecovery", false, "Verify recovery from long outages across providers"],
    ],
    "Scheduled work": [
      ["schedule", true, "Schedule a routine from ActionShell"],
      ["loop", true, "Repeat a task with /loop"],
      ["scheduleMissed", false, "Verify missed runs after sleep and reconnect"],
    ],
  },

  "Writing & conversation": {
    "Prompt suggestions": [
      ["predict", true, "Predict a follow-up with a local model"],
      ["complete", true, "Complete phrases from the current thread"],
      ["accept", true, "Accept with Tab or dismiss with Escape"],
    ],
    "Inline references": [
      ["mention", true, "Find files and folders with @"],
      ["skillMenu", true, "Insert skills with $ or /"],
      ["attach", true, "Paste images and inspect attachments"],
    ],
    "Live follow-ups": [
      ["send", true, "Send now or queue messages in order"],
      ["history", true, "Keep partial replies and tool activity visible"],
      ["quiet", true, "Group related prompts and keep errors quiet"],
    ],
    "Undo & alternate replies": [
      ["undo", true, "Undo a deletion or bring back an accidental send"],
      ["branch", true, "Edit a message and explore another reply"],
      ["path", true, "Return to an earlier conversation path"],
    ],
    "Draft recovery across windows": [
      ["recover", true, "Recover unsent text after closing a thread"],
      ["crossStash", false, "Move stashed attachments between windows"],
      ["crossUndo", false, "Keep undo available after switching windows"],
    ],
    "Offline suggestions": [
      ["historyOffline", true, "Keep history matches without a local model"],
      ["predictionOffline", false, "Offer new suggestions when the model is offline"],
    ],
  },

  "Development": {
    "One terminal for commands and chat": [
      ["shell", true, "Run commands and ask questions at the same prompt"],
      ["shellFail", true, "Hand an unknown command to the agent"],
      ["shellHistory", true, "Suggest commands from Atuin history"],
    ],
    "Terminal workspace": [
      ["terminalPanes", true, "Open multiple threads in terminal panes"],
      ["terminalDraft", true, "Keep a draft when the terminal closes"],
      ["terminalParity", false, "Match desktop controls in all four panes"],
    ],
    "GitHub inside CozyCode": [
      ["issues", true, "Browse issues and pull requests across projects"],
      ["review", true, "Review diffs and reply to comments"],
      ["prThread", true, "Start a thread from a pull request"],
      ["ci", true, "Send failed checks to the owning agent"],
    ],
    "Repository automation": [
      ["upstream", true, "Track upstream changes privately"],
      ["gitLive", false, "Verify live reviews, merges and interrupted retries"],
      ["gitResume", false, "Resume every review in its original worktree"],
    ],
    "Private workspaces": [
      ["desk", true, "Run agent windows away from your desktop"],
      ["credentials", true, "Fill saved passwords without exposing them to the model"],
      ["scope", true, "Limit a thread to its project folders"],
    ],
    "Local knowledge search": [
      ["books", true, "Search indexed books and Simple English Wikipedia"],
      ["wiki", false, "Index the full English Wikipedia offline"],
      ["mobi", false, "Cover EPUB, PDF and MOBI libraries on external drives"],
      ["knowledgeMcp", false, "Offer both collections through MCP"],
    ],
    "Voice & local inference": [
      ["speech", true, "Listen to replies"],
      ["handsfree", false, "Verify hands-free commands without a wake phrase"],
      ["gpu", false, "Control GPU priority from the desktop"],
    ],
  },

  "Devices & delivery": {
    "iPhone companion": [
      ["devices", true, "Resume desktop conversations on your phone"],
      ["photos", true, "Attach photos and answer agent questions"],
      ["phoneTree", true, "Follow several agents from the same thread"],
    ],
    "Device pairing": [
      ["pair", true, "Pair Mac, Linux and iPhone with a QR code"],
      ["grants", true, "Separate viewing from remote control"],
      ["wan", false, "Verify uninterrupted work across network changes"],
    ],
    "Offline sync": [
      ["sync", false, "Merge offline edits across devices"],
      ["conflicts", false, "Recover conflicting settings without data loss"],
      ["worker", false, "Verify only one worker owns a transferred turn"],
    ],
    "Shared desktop updates": [
      ["version", true, "Show the version and build on both desktops"],
      ["signed", true, "Deliver signed updates to Mac and Linux"],
      ["restart", true, "Rejoin a running worker after restart"],
    ],
    "Native look & controls": [
      ["themes", true, "Switch between light, black and translucent themes"],
      ["keyboard", true, "Find commands and customize shortcuts"],
      ["steam", true, "Animate both coffee cups and respect reduced motion"],
    ],
    "T3 Code migration": [
      ["import", true, "Choose projects, conversations and tools to import"],
      ["parity", false, "Replace T3 Code without losing history"],
      ["compatibility", false, "Verify remaining T3 workflows and recovery paths"],
    ],
    "Metal with Rust fallback": [
      ["metal", true, "Run supported operations in Metal on compatible systems"],
      ["rust", true, "Use Rust when Metal is unavailable"],
    ],
    "Speed & reliability": [
      ["repeat", true, "Measure repeat tasks from an empty action library"],
      ["speed", false, "Run four agents faster than T3 Code under equal load"],
      ["budget", false, "Keep first-request harness overhead within 256 tokens"],
      ["proof", false, "Publish repeatable comparisons and correctness checks"],
    ],
    "Release readiness": [
      ["demo", true, "Show the product in a public demo"],
      ["cleanInstall", false, "Verify clean installs and rollback on both desktops"],
      ["macBrowser", false, "Test the signed-in browser on a clean Mac"],
      ["phoneRecovery", false, "Verify phone recovery and conflict handling on hardware"],
    ],
  },
};
