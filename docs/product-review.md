# What to bring into CozyCode

Reviewed [T3 Code Labs](https://github.com/pingdotgg/t3code/blob/1a5a62c062ab0ce43be960164951dac9851a2a52/apps/web/src/components/settings/LabsSettingsPanel.tsx) and the [composer](https://github.com/pingdotgg/t3code/blob/1a5a62c062ab0ce43be960164951dac9851a2a52/apps/web/src/components/chat/ComposerStashMenu.tsx) at the default branch revision on December 28, 2026. The old Beta route now redirects to Labs. The recommendations below are product proposals.

## Stash a prompt

CozyCode follows the bookmark drawer, pointer selection, wrapping arrow keys, Enter to append and Escape to dismiss. The compact row shows the first 90 grapheme clusters and up to three file previews. A count covers any additional files. The expanded view adds search and editing for text prompts.

On desktop, attached drafts stay with the project in the current window. Their file tokens refer to private copies on this device. Moving the draft into or out of Stash saves the window first. Text-only prompts keep using the shared project catalog. Quotes stay in their original thread.

## Start with work that needs a person

A thread waiting for permission belongs above a thread that is still running. A parent with three children should show one request for attention, with the exact blocked child one click away. Keep a group in place while replies arrive. Test with two machines, a child awaiting approval, a finished child and a parent still running. Dismissing a finished reply must leave the approval visible.

| Labs control | Recommendation for CozyCode |
| --- | --- |
| Project folders | Keep the existing Projects and Recent views. Preserve pinned items through a switch. |
| Thread groups | Group forks and delegated work by goal. Let a person or agent move a thread out. |
| Group tint | Use an optional thin rail matching the project icon. Keep the active selection unmistakable. |
| Two-line folder rows | Offer a second line for device and pending decision. Leave compact rows as the default. |
| Broadcast mode | Prioritize a preview that masks account names, paths and detected secrets before recording a demo. Warn that detection can miss things. |
| Pop-out windows | Keep independent windows and restore the checkout, draft and active question after a restart. |
| Fold background updates | Fold superseded progress under the latest reply. Keep approvals and failures open. |
| Guest links | Start with read-only sharing, expiry, revocation and proposed messages the owner reviews. Never delegate a provider login. |
| Workflows | Build on Actions and goals. Show each step, required access and the retry point before a run. |
| Skipped workflow history | Limit skipped runs per workflow and retain a count and last reason. Keep successful effects and failures. |
| Background compaction | Offer a preview of the handoff, with active tasks, approvals and changed files pinned. |
| Fast worktree checkout | Prepare after project selection. Reuse a clean cache, cancel on project change and never discard a dirty checkout. |
| Keep running in tray | Make closing a window distinct from stopping a worker. Offer a tray count for pending decisions on Linux. |
| Delete old tool calls | Defer permanent pruning. Show reclaimable bytes, export and a reversible archive first. |

The [server flags](https://github.com/pingdotgg/t3code/blob/1a5a62c062ab0ce43be960164951dac9851a2a52/packages/shared/src/FeatureFlags.ts) are separate. A phone widget for approvals would be useful after reliable reconnect. Keep provider secrets behind existing account controls and prefer scoped GitHub sign-in over shared credentials.

## Video notes

[Everything I Hate About T3 Code](https://www.youtube.com/watch?v=8m89zd891xo) raises several issues worth testing here. Times are approximate.

| Passage | Test or change |
| --- | --- |
| [03:20](https://youtu.be/8m89zd891xo?t=200) · Dictation | Preview the transcript, preserve the recording on failure and show where audio is processed. |
| [07:44](https://youtu.be/8m89zd891xo?t=464) · Groups | Keep a stable order through delegation. Clicking a pending item should reach the question directly. |
| [14:38](https://youtu.be/8m89zd891xo?t=878) · Guests | Review a proposed prompt as the owner, including the device and account that will run it. |
| [21:08](https://youtu.be/8m89zd891xo?t=1268) · Multiple machines | Mark mixed values per setting. Preview exactly which machines a change affects. Test shortcuts and snooze settings with one offline. |
| [25:12](https://youtu.be/8m89zd891xo?t=1512) · Computer use | Keep agent input on a separate desktop. Show the target window alongside a screenshot in activity. |
| [29:19](https://youtu.be/8m89zd891xo?t=1759) · Phone | Test keyboard transitions and mismatched client and server builds. Keep the draft if the server needs an update. |
| [35:06](https://youtu.be/8m89zd891xo?t=2106) · Updates | Show the installed build and provider version on each machine. Distinguish ready, pending restart and incompatible. |
| [36:15](https://youtu.be/8m89zd891xo?t=2175) · GitHub | Share polling across panes, display stale results with age and back off until the quota resets. |
| [42:36](https://youtu.be/8m89zd891xo?t=2556) · Remote work | Offer a persistent personal machine as coordinator. Save the last checkpoint and show what survives disconnection before starting a short-lived worker. |
