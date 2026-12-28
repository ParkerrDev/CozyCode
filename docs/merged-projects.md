# What can I remove?

Run `cozycode tool repos` for this machine, or [integrations/run repos](../integrations/run) from the source tree.
Use `--json` for the imported revision, source directory and links. Pass another checkout folder in place of the default `~/Dev/GitHub`.

**Review** means the local checks found no blocking changes. **Keep** means something needs attention.
This report never deletes anything. The table covers local checkouts only. Keep the remote repositories and the programs in `~/.local/bin`.

## Strixy, December 28, 2026

| Checkout | What moved into CozyCode | Decision |
| --- | --- | --- |
| [mcp-lazy](../integrations/lazy) | MCP startup and cache | **Review**. The installed command points into CozyCode. Its only ignored folder is the Rust build cache, `target/`. |
| [elevate-mcp](../integrations/sudo) | Sudo broker, keychain and hooks | **Review**. The Linux app includes the broker. Keep any separate Mac installation. |
| [steward](../integrations/steward) | Screen time, cleanup, agents, disk, memory, MCP and widgets | **Keep**. Projects 9 and 15 still use this directory. Preserve the integrated code in Git before retiring the original. |
| [keep](../integrations/keep) | Password manager | **Keep**. Local edits and project 34. |
| [agent-sync](../integrations/sync) | Skills, rules, MCP and credential sync | **Keep**. Modified seed files and project 13. |
| [agent-browser](../integrations/agent-browser) | Signed-in browser extension, host and MCP | **Keep**. Local edits and project 14. |
| [chatgpt-agent](../integrations/chatgpt) | Chat helper and provider | **Keep**. Modified files and a separate MCP service. |
| [agent-workspace](../src/agent_workspace) | Desk and window controls | **Keep**. Local edits, skill links, separate plugin and service. |
| [shared-workspaces](../integrations/shared) | Optional Hyprland layout | **Keep**. Two Hyprland links point into the checkout. |
| [dot-code](../integrations/workspace) | Selected workspace and chat behavior | Partial import. No checkout found at the default path. |
| [browser-control](../integrations/browser) | Selected browser safeguards | Third-party upstream. |
| [Auto Hillclimb](../integrations/auto-hillclimb) | Experiment strategy and example | Reference copy. |

Fresh GitHub mirrors of `mcp-lazy`, `elevate-mcp` and `steward` passed `git fsck` and contained the commits for every local branch and tag. The first two differed from the local tips only in README files. Steward matched. These checks do not preserve local configuration, reflogs or ignored files. The MCP proxy passed cancellation and account isolation checks through the installed CozyCode command.

## What stays separate?

- ActionShell and Imp share a local executable. ActionShellEngine, pbrain, Rune and Metal are separate build inputs.
- OpenAir, Brainshell, twofa and the Artificial Analysis helper have their own installations.
- Keep `~/.t3/projects/omarchycode`. It holds the Git data for `boocode-master`, which is also the destination of the `~/Dev/GitHub/CozyCode` link.

## Maintaining the list

Add each import to [projects.json](../integrations/projects.json) and record the source, revision, retained callers and tests in [the inventory](../integrations/DECISIONS.md).
Run `python3 -B integrations/tests/repos.py` and the report again after moving a caller.

The live report checks local Git state against cached remote refs, stashes, worktrees, ignored files, selected command and configuration links, Agent Sync manifests and CozyCode project folders. It cannot see every external script, other machines or unsaved editor buffers. Before removal, verify a fresh restore, check the replacement without the checkout and ensure every caller and project has moved.
