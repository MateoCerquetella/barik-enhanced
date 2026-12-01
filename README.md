# Barik Enhanced

[![Version](https://img.shields.io/badge/version-2.0.1-blue.svg)](https://github.com/MateoCerquetella/barik-enhanced/releases/tag/v2.0.1)
[![License](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![macOS](https://img.shields.io/badge/macOS-14.0%2B-black.svg)](https://github.com/MateoCerquetella/barik-enhanced)

A configurable macOS menu bar, now built in Rust. It reads the same
`~/.barik-config.toml` and uses the same bundle id as the Swift app, replacing it
in place.

![Menu Bar](resources/screenshots/menubar-full.png)

## Features

- **Visual configurator** — add, reorder, and remove widgets; changes apply instantly.
- **26 widgets** — Spaces, Now Playing, Weather, CPU & RAM, Network Activity, Volume,
  Microphone, Brightness, Battery, Network, WireGuard, Syncthing, Time, Meetings,
  Claude / Codex / OpenCode Usage, Clipboard, Pomodoro, Disk Usage, Uptime,
  Do Not Disturb, Countdown, Keyboard Layout, Performance Mode, Reload.
- **Popups** — volume, calendar, battery, WireGuard, Syncthing, usage, system monitor.
- **Settings** — Configure Widgets, Blur Background, Launch at Login, About, Quit.
- Light and dark themes, config file watching, no Dock icon.

<img width="278" height="249" alt="image" src="https://github.com/user-attachments/assets/88e28685-790b-4660-898a-c4d40765ca93" />
<img width="303" height="653" alt="image" src="https://github.com/user-attachments/assets/bee1aa7e-ae8d-4f86-88a8-404763a32002" />
<img width="303" height="348" alt="image" src="https://github.com/user-attachments/assets/ba555503-c126-47eb-b634-603c63d39e65" />




## Install

### Homebrew

```bash
brew tap mateocerquetella/barik-enhanced
brew install --cask barik-enhanced
```

Upgrade with `brew upgrade --cask barik-enhanced`.

The app is ad-hoc signed, not notarized. If macOS blocks the first launch,
Control-click `Barik Enhanced.app` → **Open**. If no prompt appears:

```bash
xattr -dr com.apple.quarantine "/Applications/Barik Enhanced.app"
open -a "Barik Enhanced"
```

### Manual

Download `BarikEnhanced.zip` from
[Releases](https://github.com/MateoCerquetella/barik-enhanced/releases), unzip
it, and move `Barik Enhanced.app` to `/Applications`.

### From source

Requires macOS 14+, the Xcode Command Line Tools, and Rust
(<https://rustup.rs>; the install script offers to install it).

```bash
git clone https://github.com/MateoCerquetella/barik-enhanced.git
cd barik-enhanced/barik
scripts/install.sh
```

`install.sh` builds the app, keeps the current `/Applications/Barik Enhanced.app`
as `Barik Enhanced (previous).app`, installs the new build, and launches it.
Use `UNIVERSAL=1 scripts/install.sh` for an Apple Silicon + Intel build.

For development:

```bash
cd barik
scripts/bundle.sh && open "target/Barik Enhanced.app"
# or
cargo run --release
```

### Requirements

macOS 14+. Optional: [AeroSpace](https://github.com/nikitabobko/AeroSpace),
[yabai](https://github.com/koekeishiya/yabai), or OmniWM for the Spaces widget.

## Configuration

The config lives at `~/.barik-config.toml`. Use the configurator or edit it
manually. Minimal example:

```toml
theme = "system" # system, light, dark

[widgets]
displayed = [
  "default.spaces",
  "default.weather",
  "default.cpuram",
  "default.battery",
  "default.time",
]

[widgets.default.battery]
show-percentage = true
warning-level = 30
critical-level = 10

[widgets.default.time]
format = "E d, J:mm"
```

Widget IDs: `default.spaces`, `default.nowplaying`, `default.weather`,
`default.cpuram`, `default.networkactivity`, `default.volume`,
`default.microphone`, `default.brightness`, `default.battery`, `default.network`,
`default.wireguard`, `default.syncthing`, `default.time`, `default.meetings`,
`default.clipboard`, `default.dnd`, `default.disk`, `default.uptime`,
`default.pomodoro`, `default.performance`, `default.reload`,
`default.keyboardlayout`, `default.claude-usage`, `default.codex-usage`,
`default.opencode-usage`, `default.countdown`, `spacer`, `divider`.

Notes:

- WireGuard `tunnel-name` must match `scutil --nc list`. Multiple profiles are
  supported with `profiles = [...]`.
- Syncthing reads its local REST API. Set `api-url`, `api-key`, `folder-id`, and
  `peer-name`; protect the config because it contains the key.

## Performance

- One thread per data source, no overlapping refreshes; hidden widgets stop.
- External commands have hard timeouts and are killed with their children.
- One shared HTTPS client; wallpaper blur and album art run off the main thread.
- Redraws are coalesced and skipped when nothing changed.

## Development

```bash
cd barik
cargo test
cargo clippy --tests
cargo fmt -- --check
UNIVERSAL=1 scripts/bundle.sh
```

See [barik/README.md](barik/README.md) and
[barik/PORTING.md](barik/PORTING.md) for the architecture and porting notes.
The original Swift app is available at tag
[v1.9.1](https://github.com/MateoCerquetella/barik-enhanced/tree/v1.9.1).

## Credits

Built by [Mateo Cerquetella](https://github.com/MateoCerquetella)

Based on [Barik](https://github.com/mocki-toki/barik) by [mocki-toki](https://github.com/mocki-toki)

## License

[MIT](LICENSE)
