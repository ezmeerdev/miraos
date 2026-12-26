# Mira Island

A small native "island" for the top of the screen on Windows 10 (version 1809
or newer) and Windows 11, written in Rust.

![Expanded island](docs/expanded.png)

*Demo mode, captured under Wine.*

## What it does

- A pill at the top of the primary screen: the clock, or the current song.
- Hover it for album art, seek bar, previous / play / next and volume.
- Works with any player that reports to the Windows media controls
  (Spotify, browsers, Media Player and others).
- The headphones button opens Windows sound settings.
- Right-click, or the sliders button, for **Start with Windows** and **Quit**.
- Hides while a full-screen game, video or presentation is running.

## Coding agents

The island also shows Claude Code, Codex and Antigravity sessions running on
this PC: working, needs you, or done. Tabs switch between them.

Right-click and choose **Connect agents**. This copies the app to
`%LOCALAPPDATA%\MiraIsland` and adds hooks to `~/.claude/settings.json`,
`~/.codex/hooks.json` and `~/.gemini/config/hooks.json`. The first time, each
existing file is saved next to it as `*.mira-backup`. **Disconnect agents**
removes the hooks again. Then start new agent sessions; Codex asks you to trust
the hooks first.

The hooks store only the state, project folder name and tool name. They never
allow or deny anything. Antigravity has no approval event, so "needs you" is
shown for Claude and Codex only. Cloud sessions are not shown.

## Build

On Windows, with [Rust](https://rustup.rs) installed:

```sh
cargo build --release
```

The result is `target\release\mira-island.exe`. Run it with `--demo` to try the
interface with a made-up song.

Every push also builds it in GitHub Actions, which fails if the executable
reaches 10 MB or memory use reaches 50 MB, and attaches the `.exe` to the run.

## Why it is small

No web view or GPU framework: shapes are drawn on the CPU with `tiny-skia`,
text with Windows' own GDI, and the window only redraws when something changes.
