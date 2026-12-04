# Security Policy

## Supported versions

Only the latest release receives fixes; there are no backports. That means
whatever is on the
[releases page](https://github.com/jchultarsky/avam/releases) right now.

## Reporting a vulnerability

Please do not open a public issue for a security problem.

Report it privately through GitHub's
[security advisory form](https://github.com/jchultarsky/avam/security/advisories/new),
or by email to jchultarsky@gmail.com.

Please include what the problem is, how to reproduce it, and what an attacker
could achieve. A proof of concept helps but is not required.

You can expect an acknowledgement within a week. This is a spare-time project,
so please be patient with the timeline for a fix; you will be kept informed
either way, and credited in the advisory unless you prefer otherwise.

## Scope

avam is a local terminal application. It opens no listening ports, requires no
credentials, and stores no secrets.

### What it reads and writes

- **Its own files**: the configuration, which it edits in place when you
  rearrange the dashboard or reset its keys; the command sheet; the remembered
  settings in `state.toml`; and the update-check cache. The `--reset-config`
  and `--factory-reset` flags rename these aside as numbered `.bak` files
  rather than deleting them.
- **Theme files** in a `themes` folder beside the configuration, read only.
- **System metrics**, through [sysinfo](https://crates.io/crates/sysinfo) and,
  for the battery panel,
  [starship-battery](https://crates.io/crates/starship-battery).

### Where it connects

Outbound only, and only when you ask it to. There are two destinations:

- `crates.io`, only if you set `[general].check_for_updates = true`. The
  request carries no identifier, only avam's name and version in the user
  agent.
- When you run `avam --update`: the updater the installer put beside avam,
  which downloads from GitHub, or `cargo install`, which downloads from
  crates.io.

No other request is made by a running dashboard. The shell panel is a child
process and may contact whatever you tell it to, exactly as your own shell
would.

### What it runs

avam starts a program only when your configuration names it or you run
`avam --update`, and always directly rather than through a shell.

- The shell panel starts `$SHELL` (or `/bin/bash`) in a PTY. It is your shell,
  with your permissions.
- Each `[[plugins]]` entry is an external panel running as its own process and
  talking to avam over its versioned protocol. A plugin runs with your
  permissions and may contact anything. avam bounds and checks what a plugin
  sends back to it, but it is not a sandbox.
- `avam --update` runs the updater the installer put beside avam, or asks
  `cargo` whether it installed this copy and, if so, runs
  `cargo install avam --locked`. Only when you run that flag.

### Worth reporting

- Anything that lets a crafted config, command sheet or plugin message cause
  code execution, or a write to anything but avam's own files
- Anything that lets a hostile HTTP response do more than show a wrong or
  missing reading — a crash, a hang, unbounded memory, or text that reaches
  the terminal as a control sequence all count
- Anything that causes avam to send data it should not
- A dependency advisory that materially affects avam as it is used here
