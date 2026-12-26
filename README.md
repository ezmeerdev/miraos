# Mira Island

A small native island for the top of the screen on Windows 11, macOS and Linux,
written in Rust.

It shows your music with a live waveform and your AI usage limits, opens when you
point at it, and gets out of the way of your windows.

## What it does

- Music controls, synced lyrics and a volume for each app.
- AI tool usage, sessions, questions and permission requests.
- Calls, battery, Bluetooth and notification cards.
- Focus timer, to-do list, plugins and a pixel pet.
- Themes, glass, a floating or notch style, and springy animations.

## Documentation

[User guide](docs/guide.md) · [AI tools](docs/ai-tools.md) · [Plugins](docs/plugins.md) ·
[Calls](docs/calls.md) · [Windows](docs/windows.md) · [macOS](docs/macos.md) ·
[Linux](docs/linux.md) · [Building](docs/building.md)

## Download for Windows

**[Download MiraIslandSetup.exe](https://github.com/ezmeerdev/miraos/releases/latest/download/MiraIslandSetup.exe)**
and open it. It needs Windows 11, 64-bit. No administrator rights.

Windows may warn you, because the programs are not signed. Choose **More info**,
then **Run anyway**.

[All downloads](https://github.com/ezmeerdev/miraos/releases) ·
[Install, update and remove](docs/windows.md) · [How to use it](docs/guide.md)

If you used the first Mira Island, quit it before installing.

## Build

With [Rust](https://rustup.rs) installed:

```sh
cargo build --release --workspace
```

## Credit

Mira Island is based on [Skylight](https://github.com/COPPSARY/skylight) 0.8.8,
copyright (c) 2026 The Skylight authors, under the MIT License in
[LICENSE-SKYLIGHT](LICENSE-SKYLIGHT). Keep that file with any copy you share.
The fonts are under the SIL Open Font License, whose text is beside them in
`crates/mira-island/assets`. "Browse plugins" uses the Skylight plugin list.

Skylight's Edgerunners, Spider-Man and Hunter x Hunter pictures are not under the
MIT License, so they are not included. Neon, Crimson and Jade take their place,
with pictures made for this project.
