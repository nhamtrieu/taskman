# Changelog

All notable changes to this project are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.2.0] - 2026-12-23

### Added

- Dracula theme.

## [0.1.0] - 2026-12-20

First release.

### Added

- Processes tab: live table with CPU, memory, disk, GPU, threads, nice and status; app icons from
  `.desktop` files; sorting, filtering, tree view, multi-select; end/kill/suspend/resume and
  priority changes, with `pkexec` for other users' processes; properties window.
- Performance tab: CPU (total or per core), memory, disks, network interfaces and GPUs.
- GPU support: per-engine graphs for Intel/AMD through DRM fdinfo and sysfs, NVIDIA through NVML,
  without waking a sleeping laptop GPU.
- Startup tab: list, enable/disable, add and remove XDG autostart entries.
- Services tab: systemd system and user units with start/stop/restart/enable/disable.
- File Systems tab: mounted block devices with usage.
- Top-bar item (`taskman --tray`) showing CPU and memory, with *Show at login*.
- Themes: Neon, Sunset, Aurora, Candy and Classic.
- `install.sh` to install for the current user without sudo.
- Prebuilt x86_64 binary on GitHub Releases; `install.sh` also installs it from the unpacked archive.

[Unreleased]: https://github.com/nhamtrieu/taskman/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/nhamtrieu/taskman/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/nhamtrieu/taskman/releases/tag/v0.1.0
