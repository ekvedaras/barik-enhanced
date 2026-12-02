# Barik Enhanced

[![Version](https://img.shields.io/badge/version-2.0.1-blue.svg)](https://github.com/MateoCerquetella/barik-enhanced/releases/tag/v2.0.1)
[![License](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![macOS](https://img.shields.io/badge/macOS-14.0%2B-black.svg)](https://github.com/MateoCerquetella/barik-enhanced)

A configurable macOS menu bar, now built in Rust. It reads the same
`~/.barik-config.toml` and uses the same bundle id as the Swift app, replacing it
in place.

![Menu Bar](resources/screenshots/menubar-full.png)

## This fork

This fork adds shell-script widgets, a CLI, zen mode and a few layout changes to Barik Enhanced. Releases attach a ready-built universal `Barik.zip` (bundle id `com.ekvedaras.Barik`, executable `Barik.app/Contents/MacOS/Barik`), built by `.github/workflows/release.yml` with `barik/scripts/bundle.sh`. The app has no update check: install new releases with whatever installed it.

### Script widgets

Any `script.<name>` id in `displayed` runs a command and draws the JSON it prints.

```toml
[widgets]
displayed = ["default.spaces", "spacer", "script.uptime", "default.time"]

[widgets.script.uptime]
command = "~/.config/barik/scripts/uptime.sh"
mode = "poll"          # poll: run every `interval` seconds; stream: one JSON document per output line
interval = 60          # 0 = only at start and on events
events = ["uptime_change", "system_woke"]   # `barik trigger <event>` re-runs it
```

```sh
#!/bin/sh
# ~/.config/barik/scripts/uptime.sh
up=$(uptime | sed -E 's/.*up ([^,]*),.*/\1/')
printf '{"items":[{"id":"up","icon":"sf:clock","label":"%s","color":"green","click":"open -b com.apple.ActivityMonitor"}]}\n' "$up"
```

Item fields: `id`, `icon` (`sf:<symbol>`, `app:<bundle id>`, `file:<path>`, `text:<chars>`), `label`, `color` (`accent`, `red`, ..., `#rrggbb`; tints the icon, the label stays primary unless `secondary`), `style` (`pill`/`plain`/`separator`), `outline`, `joined`, `animation` (`none`/`pulse`/`shake`/`spin`), `tooltip`, `click`, `right_click`, `popup` (rows of `icon`, `label`, `color`, `click`). `{"items":[]}` shows nothing. Scripts run with `/bin/bash -c`, `PATH=/run/current-system/sw/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin` and a 10 s timeout per poll. A widget table with `space = "<workspace>"` draws its items inside that workspace's pill in the Spaces widget; a `pulse` item there pulses the whole pill.

### CLI

```sh
Barik.app/Contents/MacOS/Barik trigger <event>   # re-run scripts listening to <event>
Barik.app/Contents/MacOS/Barik reload            # reload the config
Barik.app/Contents/MacOS/Barik zen [on|off]      # toggle zen mode (no argument toggles)
```

`aerospace_workspace_change` refreshes the Spaces widget at once; send it from AeroSpace's `exec-on-workspace-change`.

### Zen mode

```toml
[zen]
hide = ["default.cpuram", "script.uptime"]

[zen.widgets.default.time]   # merged over [widgets.default.time] while zen is on
format = "HH:mm"
```

Toggle with `barik zen`, a right click on the clock, or "Zen Mode" in the bar's context menu. The state survives restarts.

### Layout

- When the left section runs into the right one, script items that do not fit hide behind a `+N` pill; clicking it lists them. Spaces drop their window titles first.
- `notch`: keeps the camera notch clear. Left items before it end left of the notch, left items after it start right of it, and when right items do not fit right of the notch, the clock's inline event shortens first, then items move left of it. Screens without a notch ignore it.
- Popups sit centred under their widget on a Liquid Glass surface; Escape or a click on the bar closes them.

### Smaller changes

- `default.spaces`: `space.order = ["A", "B"]` (listed first, rest alphabetical) and `space.show-empty = true`; AeroSpace window order and icons by bundle id.
- `default.time`: `calendar.events-inline = true` puts the next event left of the clock; it turns accent 5 min before start and becomes an accent pill for 2 min after; a click joins its Meet/Zoom/Teams link.
- Volume and keyboard layout update on system notifications; volume reads the virtual main volume (Bluetooth headphones).
- The battery popup has a Low Power Mode switch. It runs `sudo -n /usr/bin/pmset -a lowpowermode 0|1`, which needs a sudoers rule for exactly those two commands.
- `height = "menu-bar"` uses the real menu bar height of the display.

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
