# avam

A terminal workspace for the machine you are sitting at: a real shell in its
own PTY, a command sheet beside it, and the readings that are worth a glance —
CPU, memory, disk, network, battery and temperature.

avam is built to sit in a terminal tab you leave open all day. Nothing blinks,
nothing shimmers, and nothing is designed to pull you back to it.

## Install

From crates.io, if you have Rust 1.95 or newer:

```sh
cargo install avam
```

Or install the prebuilt binary for your platform from the
[latest release](https://github.com/Shroudmoa/avam/releases/latest), which
also has plain archives and checksums:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/Shroudmoa/avam/releases/latest/download/avam-installer.sh | sh
```

On Windows PowerShell:

```powershell
irm https://github.com/Shroudmoa/avam/releases/latest/download/avam-installer.ps1 | iex
```

From source:

```sh
git clone https://github.com/Shroudmoa/avam
cd avam
cargo install --path .
```

A later upgrade is:

```sh
avam --update
```

The normal dashboard never phones home. The optional update check is off by
default and is turned on with `[general].check_for_updates = true`.

## Quick start

```sh
avam
```

On first run avam writes a commented config file and opens the default layout:

- a live shell with a CPU chart beside it,
- memory, network and disk readings,
- battery, temperature and the command sheet.

`avam --config-path` prints where the config lives. `avam --print-config`
prints the shipped default.

## The panels

| Panel | What it shows |
| --- | --- |
| `terminal` | A real shell running in its own PTY. When the panel has focus, typing goes to the shell, including `Tab` and `Shift+Tab` for completion; `Ctrl+S` scrolls its history, `Ctrl+G` moves focus on and `Ctrl+arrows` resize the panel. |
| `commands` | A sheet of named commands read from `commands.toml`. Picking one types it into the live shell. |
| `cpu` | A moving chart of total CPU use, with a per-core breakdown when there is room. |
| `memory` | Memory in use as a percentage and a moving chart, plus a swap meter when the machine has swap. |
| `disk` | Every volume that can fill up, with figures, a meter, and optional read/write graphs. |
| `network` | Receive and transmit rates and a moving chart, for every non-loopback interface or a named list. |
| `battery` | Charge, direction and time remaining. Figure turns amber or red below the configured thresholds while on battery. |
| `temperature` | The hottest sensor with its history, and a table of every sensor group's current and peak reading. |

A panel that is not in the layout is not built, so a panel you switched off
starts no threads and makes no requests.

## Keys

| Key | Action |
| --- | --- |
| `Tab` / `Shift+Tab` | Move focus between panels (in the shell: complete) |
| `Ctrl+S` | Scroll the shell panel's history |
| `Ctrl+G` | Leave the shell panel |
| `1`–`9` | Jump straight to a panel |
| `w` | Choose which panels are shown |
| `m` | Rearrange the panels |
| `t` | Choose a theme |
| `Ctrl+←→↑↓` | Resize the focused panel |
| `?` | Show all key bindings, and the version |
| `q` / `Ctrl+C` | Quit |

While the shell panel is focused, ordinary keys go to the shell instead,
including `Tab` and `Shift+Tab` for completion. Use `Ctrl+G` to leave it;
`Ctrl+C` interrupts the command running there rather than quitting the
dashboard, and `Ctrl+arrows` still resize the panel.

`Ctrl+S` enters scroll mode over the shell's history, and `Ctrl+S` or `Esc`
returns to the live screen. The vim keys move through the output: `j`/`k` (or
`↑`/`↓`) a line, `Ctrl+U`/`Ctrl+D` half a page, `Ctrl+B`/`Ctrl+F` (or
`PageUp`/`PageDown`) a page, and `g`/`G` (or `Home`/`End`) the top and the live
bottom. The wheel scrolls three lines without moving focus. Any other key
returns live and goes straight to the shell, so typing resumes in one
keystroke. On the alternate screen — `vim`, `less`, `htop` — there is no
history to show, so `Ctrl+S` goes to the running program instead. Set
`[terminal] scrollback` to `0` to keep no history and leave `Ctrl+S` to the
shell entirely.

Every key in `[keys]` and each panel's `[<panel>.keys]` can be changed, apart
from `1`–`9`, `Ctrl+C`, and the shell's fixed `Ctrl+S` and `Ctrl+G`.

## Configuration

avam reads one TOML file. Resolution order:

1. `--config <PATH>` on the command line
2. `$AVAM_CONFIG`
3. `$XDG_CONFIG_HOME/avam/config.toml` (or the platform equivalent)

The config is edited surgically: switching a panel on or resizing one rewrites
the one line it has to and leaves your comments, spacing and ordering exactly
as they were. Changes that are not layout — the temperature unit and the theme
— live in a small state file that records only what you actually changed.
Delete it and those settings fall back to the config.

The layout is a grid of rows whose `height` and `width` values are relative
weights:

```toml
[layout]
rows = [
  { height = 58, panels = [
    { widget = "terminal", width = 70 },
    { widget = "cpu",      width = 30 },
  ] },
  { height = 26, panels = [
    { widget = "memory",  width = 34 },
    { widget = "network", width = 33 },
    { widget = "disk",    width = 33 },
  ] },
  { height = 16, panels = [
    { widget = "battery",     width = 22 },
    { widget = "temperature", width = 30 },
    { widget = "commands",    width = 48 },
  ] },
]
```

## Command line

```
avam [OPTIONS]

-c, --config <PATH>    Use a specific config file
    --print-config     Print the default config to stdout and exit
    --config-path      Print the resolved config path and exit
    --reset-config     Replace the config with the defaults, keeping a copy
    --reset-keys       Put every key back to its default
    --factory-reset    Set the config, preferences and command sheet aside
    --update           Update and exit
-y, --yes              Do not ask for confirmation
-h, --help             Print help
-V, --version          Print the version
```

Resets never delete: the old file is renamed to a numbered `.bak` beside it.

## Compatibility

Built and tested on macOS, Linux and Windows, from Rust 1.95. It runs on a
space the layout gives them.


