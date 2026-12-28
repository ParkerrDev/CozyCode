# CozyCode

Run up to four coding agents side by side and pick up the same conversations in the terminal or on your iPhone.

[Download CozyCode for Linux and Mac](https://github.com/ParkerrDev/CozyCode/releases/latest) · [Website](https://cozycode.netlify.app/) · [User guide](GUIDE.md) · [Watch the demo](https://cozycode.netlify.app/demo.mp4)

<p align="center">
  <a href="https://cozycode.netlify.app/">
    <img src="https://api.microlink.io?url=https://cozycode.netlify.app/&amp;screenshot=true&amp;fullpage=true&amp;crop=center&amp;embed=screenshot.url" alt="CozyCode website with its coffee cup and coding workspace" width="100%">
  </a>
</p>

[![Watch the 14-second demo of saving a prompt and restoring it beneath another draft](website/images/stash.png)](https://cozycode.netlify.app/demo.mp4)

## One project, four conversations

![A four-pane CozyCode desktop with a different coding task in each pane](website/images/workspace.png)

- Give each [pane](GUIDE.md#work-in-panes) its own provider, model and draft. A goal beside the thread title tells you which work is still active.
- [Review an approval or answer a question](GUIDE.md#questions-and-approvals) beside the composer. Reopen the choices later in the conversation.
- Stash a half-written prompt with **Ctrl+S**. Open the bookmark in another thread of the project and press **Enter** to append it to your draft.
- [Pair another computer or phone](remote/README.md) to check progress and respond away from your desk.

## Install

- [Linux x86-64](https://github.com/ParkerrDev/CozyCode/releases/latest/download/p3code-linux-x86_64.tar.gz) on Omarchy. Extract the archive into an empty directory and run `./install`. Use `bin/activate` for the optional top bar and shortcut.
- [Mac with Apple silicon](https://github.com/ParkerrDev/CozyCode/releases/latest/download/CozyCode-mac.dmg) on macOS 13 or later. Drag CozyCode into Applications. The app is ad hoc signed and not notarized.

[Checksums and release notes](https://github.com/ParkerrDev/CozyCode/releases/latest) · [Development and releases](docs/releases.md)

## Build from source on Omarchy

Start with a recent stable Rust toolchain, a C compiler, Git and the [native dependencies](https://cozycode.netlify.app/docs.html#linux). Sign in with a provider CLI such as Codex or Claude Code. Activation adds a keyboard shortcut and a top-bar widget.

```sh
git clone https://github.com/ParkerrDev/CozyCode.git
cd CozyCode
bin/install
bin/activate
cozycode open
```

Run `bin/activate undo` to remove the desktop integration. See [Apple silicon setup](https://cozycode.netlify.app/docs.html#mac) for macOS 13 or later.

## Development

On x86-64 Linux, CozyCode uses [Metal](kern/README.md) by default for supported commands and table workspaces. Rust handles existing SQLite workspaces and provides the fallback. Check the installed engine with `cozycode engine`.

[Merged projects](docs/merged-projects.md) · [Live interface changes](docs/live-development.md) · [Desktop updates](docs/desktop-updates.md) · [Local checks](GUIDE.md#verify) · [Record the demo](docs/website.md)
