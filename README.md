# Barik Enhanced

[![Version](https://img.shields.io/badge/version-2.0.1-blue.svg)](https://github.com/MateoCerquetella/barik-enhanced/releases/tag/v2.0.1)
[![License](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![macOS](https://img.shields.io/badge/macOS-14.0%2B-black.svg)](https://github.com/MateoCerquetella/barik-enhanced)

A custom, fully configurable menu bar for macOS. Barik Enhanced started as a
SwiftUI fork of [Barik](https://github.com/mocki-toki/barik) and is now a native
Rust app in [`barik/`](barik), with the same `~/.barik-config.toml`
format and the same bundle id, so it replaces the Swift app in place.

![Menu Bar](resources/screenshots/menubar-full.png)

## Features

### Visual Widget Configurator
Right-click the menu bar (or click the gear icon) and choose **Configure Widgets** to open the visual configurator. Add widgets from the available list, reorder them with the arrows, or remove them. Changes apply instantly.

![Widget Configurator](resources/screenshots/configurator.png)

### 20+ Widgets

| Widget | Description |
|--------|-------------|
| **Spaces** | Window manager integration (yabai/AeroSpace/OmniWM) |
| **Now Playing** | Current song with album art (Spotify/Apple Music) |
| **Weather** | Live temperature and forecast via Open-Meteo (no API key) |
| **CPU & RAM** | System resource usage with color-coded alerts |
| **Network Activity** | Upload/download speed |
| **Volume** | Audio control with interactive slider popup |
| **Microphone** | Mic mute/unmute toggle |
| **Brightness** | Screen brightness control |
| **Battery** | Battery level with charging status |
| **Network** | WiFi/Ethernet connection status |
| **WireGuard** | macOS tunnel state with gateway and peer ICMP probes |
| **Syncthing** | Folder sync state, transfer progress, and process RAM |
| **Time** | Date, time, and calendar popup |
| **Meetings** | Current/next Meet, Zoom, or Teams call with one-click join |
| **Claude Usage** | Claude API rate limit tracking with configurable alert thresholds |
| **Codex Usage** | OpenAI Codex usage monitoring with configurable alert thresholds |
| **OpenCode Usage** | OpenCode usage monitoring with configurable alert thresholds |
| **Clipboard** | Clipboard history with compact previews |
| **Pomodoro** | Focus timer with work/break cycles |
| **Disk Usage** | Storage monitor with capacity bar |
| **Uptime** | System uptime display |
| **Do Not Disturb** | macOS Focus mode toggle |
| **Countdown** | Days until a target date |
| **Keyboard Layout** | Current input source indicator |
| **Performance Mode** | System performance profile selector |
| **Reload** | Reload the configuration and refresh widgets |

### Widget Popups

<p float="left">
  <img src="resources/screenshots/volume.png" width="280" alt="Volume popup" />
  <img src="resources/screenshots/claude-usage.png" width="280" alt="Claude Usage popup" />
</p>

### Settings Menu
Click the gear icon at the end of the bar to access:
- **Configure Widgets** — open the visual configurator
- **Blur Background** — toggle the full-screen blurred wallpaper
- **Launch at Login** — start Barik Enhanced on boot
- **About Barik Enhanced** — credits and version info
- **Quit** — close the app

## Installation

### Homebrew (Recommended)

```bash
brew tap mateocerquetella/barik-enhanced
brew install --cask barik-enhanced
```

Upgrade later with:

```bash
brew upgrade --cask barik-enhanced
```

The cask installs a universal build (Apple Silicon + Intel) to
`/Applications/Barik Enhanced.app`.

The app is ad-hoc signed, not notarized. If macOS blocks the first launch,
Control-click `Barik Enhanced.app` in Applications and choose **Open**. If no
prompt appears and the bar never starts, clear the quarantine flag and reopen:

```bash
xattr -dr com.apple.quarantine "/Applications/Barik Enhanced.app"
open -a "Barik Enhanced"
```

### Manual Download

Download the latest `BarikEnhanced.zip` from
[Releases](https://github.com/MateoCerquetella/barik-enhanced/releases), unzip
it, move `Barik Enhanced.app` to `/Applications`, and open it.

### From Source

Requirements: macOS 14+, the Xcode Command Line Tools, and Rust
(install from <https://rustup.rs>; the install script offers to do it for you).

```bash
git clone https://github.com/MateoCerquetella/barik-enhanced.git
cd barik-enhanced/barik
scripts/install.sh
```

`install.sh` builds the app, quits the running copy, keeps the current
`/Applications/Barik Enhanced.app` as `Barik Enhanced (previous).app`, installs
the new build, and launches it. For an Apple Silicon + Intel build:

```bash
UNIVERSAL=1 scripts/install.sh
```

For development, build the bundle and open it directly:

```bash
cd barik
scripts/bundle.sh
open "target/Barik Enhanced.app"

# or run without a bundle
cargo run --release
```

Use the `.app` for daily use: Launch at Login, the About panel, and the
calendar, location and automation permission prompts need a real bundle.

### Requirements

- macOS 14.0+
- A window manager like [AeroSpace](https://github.com/nikitabobko/AeroSpace),
  [yabai](https://github.com/koekeishiya/yabai) or OmniWM (optional, for the
  Spaces widget)
- Source builds only: Xcode Command Line Tools and Rust

The original SwiftUI implementation is available at tag
[`v1.9.1`](https://github.com/MateoCerquetella/barik-enhanced/tree/v1.9.1)
for reference and rollback. The shipping app is the Rust build in `barik/`.

## Configuration

Barik Enhanced uses a TOML config file at `~/.barik-config.toml`. Edit it manually or use the built-in widget configurator. The Rust build reads the same file as the Swift app.

### Example Configuration
```toml
theme = "system" # system, light, dark

[widgets]
displayed = [
    "default.spaces",
    "spacer",
    "default.nowplaying",
    "default.weather",
    "default.cpuram",
    "default.networkactivity",
    "divider",
    "default.volume",
    "default.microphone",
    "default.network",
    "default.wireguard",
    "default.syncthing",
    "default.battery",
    "default.meetings",
    "default.time"
]

[widgets.default.spaces]
space.show-key = true
window.show-title = true
window.title.max-length = 50

[widgets.default.battery]
show-percentage = true
warning-level = 30
critical-level = 10

[widgets.default.time]
format = "E d, J:mm"
calendar.format = "J:mm"
calendar.show-events = false

[widgets.default.meetings]
title-max-length = 32 # compact title characters (8-80)

[widgets.default.clipboard]
max-items = 10              # in-memory entries (1-20)
preview-max-length = 40     # compact preview characters (8-120)

[widgets.default.wireguard]
# Legacy single-profile form. Replace these TEST-NET values with your VPN details.
tunnel-name = "Example WireGuard"
gateway = "192.0.2.1"
refresh-interval = 30 # seconds (clamped to 10-600)
peers = ["Example Router=198.51.100.10", "Example Node=203.0.113.20"]
# Optional multi-profile form. When present, the connected profile is selected automatically.
profiles = [
  { name = "Primary", tunnel-name = "Example Primary", gateway = "192.0.2.1", peers = ["Router=198.51.100.10"] },
  { name = "Backup", tunnel-name = "Example Backup", gateway = "203.0.113.1", peers = ["Phone=203.0.113.20"] },
]

[widgets.default.syncthing]
api-url = "http://127.0.0.1:8384"
api-key = "" # Syncthing Settings > GUI > API Key
folder-id = "developer"
local-name = "Saturn"
peer-name = "Jupiter"
# peer-device-id = "" # optional; use when peer-name is ambiguous
refresh-interval = 15

[widgets.default.cpuram]
show-icon = false
cpu-warning-level = 70
cpu-critical-level = 90
ram-warning-level = 70
ram-critical-level = 90

[widgets.default.claude-usage]
warning-threshold = 60
critical-threshold = 80

[widgets.default.codex-usage]
warning-threshold = 60
critical-threshold = 80

[widgets.default.opencode-usage]
warning-threshold = 60
critical-threshold = 80

[widgets.default.pomodoro]
work-duration = 25       # minutes
short-break = 5
long-break = 15
pomodoros-before-long-break = 4
```

### Available Widget IDs
```
default.spaces           default.nowplaying       default.weather
default.cpuram           default.networkactivity  default.volume
default.microphone       default.brightness       default.network
default.wireguard        default.syncthing        default.battery
default.time
default.meetings         default.clipboard        default.dnd
default.disk             default.uptime           default.pomodoro
default.performance      default.keyboardlayout   default.claude-usage
default.codex-usage      default.opencode-usage   default.countdown
default.reload
spacer                   divider
```

The WireGuard widget reads every configured macOS tunnel state, follows the first
connected profile, and can connect, disconnect, or switch profiles from its popup.
Switching stops other configured tunnels and waits for disconnection before
starting the selected profile. The compact label shows only UP, OFF, PROBE, or
CHECK; profile names remain in the popup and tooltip. It runs
lightweight ICMP reachability probes only for the connected profile's gateway and
peers. Probe results are diagnostic only; they are
not authoritative WireGuard or RouterOS handshake data. Existing configurations
without `profiles` continue to operate as one legacy profile. Each `tunnel-name`
must match the macOS service name shown by `scutil --nc list`, so a tunnel
renamed in the WireGuard app needs the matching name here before its state can
be reported.

The Syncthing widget reads the configured node's REST API. It shows the selected
folder's completion against the named peer and the queried Syncthing process's
reported RAM. Keep the API bound to localhost and use a secure tunnel when Barik
runs on another machine. Protect the config file because it contains the API
key. A peer's RAM requires querying that peer's own API.

## Performance

The Rust build is designed to stay idle-quiet:

- One background thread per data source; a refresh never overlaps the previous
  one, so slow sources cannot pile up.
- A widget only exists while listed in `widgets.displayed`; removing it stops
  its pollers.
- External commands (yabai, AeroSpace, OmniWM, WireGuard, ps, ...) run with hard
  timeouts, in their own process group, and are killed with their children.
- One shared HTTPS client serves every widget.
- Wallpaper blur and album-art downloads run off the main thread.
- Redraws are coalesced and skipped when nothing changed.
- Runs as an accessory app with no Dock icon.

## Development

```bash
# from the repository root
cd barik
cargo test                       # portable core and widget logic
cargo clippy --tests
cargo fmt -- --check
UNIVERSAL=1 scripts/bundle.sh    # universal, ad-hoc-signed app bundle
```

`barik/src/ui/` holds the declarative view tree and layout engine;
`barik/src/platform/` is the only AppKit code. See
[`barik/README.md`](barik/README.md) and
[`barik/PORTING.md`](barik/PORTING.md) for the architecture and porting
notes.

## Credits

Built by [Mateo Cerquetella](https://github.com/MateoCerquetella)

Based on [Barik](https://github.com/mocki-toki/barik) by [mocki-toki](https://github.com/mocki-toki)

## License

[MIT](LICENSE)
