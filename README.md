# Task Manager for Ubuntu (Rust + egui)

[![CI](https://github.com/nhamtrieu/taskman/actions/workflows/ci.yml/badge.svg)](https://github.com/nhamtrieu/taskman/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 1.95+](https://img.shields.io/badge/rust-1.95%2B-orange.svg)](https://www.rust-lang.org)

A native system monitor in the spirit of the Windows Task Manager. It reads `/proc` and `/sys`
directly (no `sysinfo` crate) and draws with egui on OpenGL (glow).

![Performance tab](docs/screenshots/performance.png)

<details>
<summary>Processes tab</summary>

![Processes tab](docs/screenshots/processes.png)

</details>

## Quick start

```bash
git clone https://github.com/nhamtrieu/taskman.git
cd taskman
./install.sh     # builds and installs for the current user, no sudo
taskman          # or search "Task Manager" in the app grid
```

## Features

**Processes**
- Live table: name, PID, user, CPU %, memory (private RSS), disk read/write per second, GPU % and
  GPU memory, threads, nice, status, start time, command line. Column totals in the header, heat
  tint on busy cells.
- Each process shows its app's icon, found through the installed `.desktop` files (by executable,
  install directory, snap name, flatpak id or launcher scope) and the current icon theme.
- Click a header to sort; filter by name / PID / user / command (Ctrl+F).
- Tree view (processes under their parent, collapsible), "My processes", kernel threads toggle,
  choose which columns to show.
- Multi-select (Ctrl / Shift + click, ↑ ↓). Right-click menu: End (SIGTERM), Kill (SIGKILL),
  Suspend / Resume, HUP, INT, change priority (nice presets or custom), copy PID / command line,
  open file location, Properties.
- Keys: `Del` ends, `Shift+Del` kills, `Enter` opens properties, `Esc` clears the selection, `F5` refreshes.
- Destructive actions ask for confirmation (can be switched off for the session).
- When a process belongs to another user, it offers to retry through `pkexec` (polkit password dialog).
- Properties window: general info, memory breakdown (`/proc/<pid>/status`), open files, environment.

**Performance**: CPU (total or one graph per core, speed, temperature, load, uptime), memory
(usage, composition, swap), every disk (active time, read/write rate), network interface
(send/receive) and GPU. Container plumbing (docker bridges, veth) is hidden unless you ask for it.

**GPU**: one graph per engine (3D, Copy, Video Decode…), dedicated or shared memory, temperature,
power, clocks, driver.
- Intel / AMD (and other DRM drivers): per-client engine time from `/proc/<pid>/fdinfo`, plus sysfs.
  Per-process figures only cover your own processes unless run as root.
- NVIDIA: NVML (`libnvidia-ml.so`, loaded at run time; nothing needed at build time).
- Laptop discrete GPUs power off when idle. Any NVML query wakes the GPU, so Task Manager never
  queries a sleeping GPU ("Sleeping"), and lets go of NVML after ~10 s without load so the GPU
  can power off again ("Idle", checked again 30 s later).

**Startup**: apps started at login (`~/.config/autostart`, `/etc/xdg/autostart`).
- Enable / disable: a system entry gets your own copy in `~/.config/autostart`; *Reset* removes that copy.
- Add (type a command or pick an installed app) and delete your own entries.
- Shows what is running now and how much memory it uses.
- Core desktop parts are marked and warn before you disable them. Entries that systemd starts
  instead (`X-GNOME-HiddenUnderSystemd`) and entries for other desktops are under *Show all*.

**Services**: systemd units, system or user scope; filter by text or state; `systemctl status` of the
selected unit; Start / Stop / Restart / Enable / Disable (polkit asks for authentication for system units).

**File Systems**: mounted block devices with size, used, available and a usage bar; double-click
opens the mount point.

**Top bar** (📌 button, or `taskman --tray`): CPU and memory next to the clock, e.g.
`CPU 12% · RAM 61%`.
- Runs as its own small process (~10 MB, one read of `/proc/stat` and `/proc/meminfo` every 2 s),
  so it stays when the window is closed.
- Click: CPU speed and temperature, memory, swap, load; choose what the bar shows; *Show at login*;
  *Remove from top bar*. Double-click: open Task Manager (or bring it to the front).
- Uses the StatusNotifierItem label (`XAyatanaLabel`), shown by Ubuntu's AppIndicator extension.

**Themes** (🎨 menu in the top bar): Neon (default), Sunset, Aurora, Dracula, Candy (light) and Classic.
Every tab and resource has its own accent; charts use gradient fills with a glow line, table cells
show coloured load bars, states are shown as coloured badges.

Update interval (0.5–5 s) and pause in the top bar. View settings are saved to
`~/.config/taskman/settings`.

## Build and run

```bash
cargo run --release
```

Requirements:
- Rust 1.95+ (edition 2024; `rustup update stable`)
- Linux with an OpenGL-capable desktop (X11 or Wayland). Developed on Ubuntu 24.04 with GNOME.
- For the top-bar item: the *Ubuntu AppIndicators* GNOME extension (on by default in Ubuntu).
- Optional: NVIDIA driver for NVIDIA GPU figures; `pkexec` (polkit) to act on other users'
  processes and system services.

## Install (current user, no sudo)

Prebuilt (x86_64, Ubuntu 22.04 or newer): download `taskman-<version>-linux-x86_64.tar.gz` from
[Releases](https://github.com/nhamtrieu/taskman/releases), unpack it and run `./install.sh` inside.

From source:

```bash
./install.sh             # binary → ~/.local/bin, launcher → app grid ("Task Manager")
./install.sh --uninstall
```

Optional: bind **Ctrl+Shift+Esc** in *Settings → Keyboard → Custom Shortcuts* with the command `taskman`.

To show CPU and memory in the top bar at every login: click 📌 in the window (or run
`taskman --tray`), click the item in the top bar and tick *Show at login*. Run `./install.sh`
before you tick it, so the login entry points at the installed binary.

After you change the code, run `./install.sh` again to update the installed copy.

## Layout

```
src/
  main.rs          window setup
  app.rs           app state, history, top/status bars, background jobs
  settings.rs      saved view settings
  icon.rs          window icon
  sys/mod.rs       sampler thread: /proc/stat, meminfo, <pid>/stat|statm|io, net/dev, diskstats, mounts
  sys/actions.rs   signals and nice (direct, or through pkexec)
  sys/details.rs   per-process details for the properties window
  sys/services.rs  systemctl list / status / control
  sys/gpu.rs       GPUs: DRM fdinfo + sysfs (Intel/AMD), NVML (NVIDIA), runtime-PM aware
  sys/startup.rs   XDG autostart entries: list, enable/disable, add, remove
  tray.rs          `--tray`: top-bar item (StatusNotifierItem + label, via ksni)
  apps.rs          .desktop index and icon-theme lookup (app name + icon for a process)
  ui/icons.rs      icon cache and drawing
  ui/theme.rs      colour themes + gradient / pill / dot painting helpers
  ui/*.rs          one file per tab, plus chart and formatting helpers
```

## Development

`cargo test` runs the parsers, formatting, process-action and autostart tests (the autostart test
uses a temporary `XDG_CONFIG_HOME`).

Manual probes against the real machine:

```bash
cargo test --release gpu_probe -- --ignored --nocapture          # GPU readings, sampler timing
TICKS=60 cargo test --release gpu_probe -- --ignored --nocapture # watch the dGPU sleep again
cargo test --release app_probe -- --ignored --nocapture          # which processes get which app/icon
```

`cargo run --features dev` enables screenshot hooks to check the UI without a screen grabber:

```bash
TASKMAN_TAB=perf TASKMAN_SHOT=/tmp/perf.png TASKMAN_SHOT_AFTER=10 cargo run --features dev
TASKMAN_CLICKS="3:l:404,60" TASKMAN_SHOT=/tmp/tree.png TASKMAN_SHOT_FRAME=8 cargo run --features dev
```

`TASKMAN_TAB=procs|perf|services|fs|startup` picks the first tab.

## Contributing

Issues and pull requests are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md). Changes are listed in
[CHANGELOG.md](CHANGELOG.md).

## License

[MIT](LICENSE)
