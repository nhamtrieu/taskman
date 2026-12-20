# Contributing

Thanks for helping. Bug reports, ideas and pull requests are all welcome.

## Setup

You need Rust 1.95 or newer (`rustup update stable`) and a Linux desktop (X11 or Wayland).

```bash
git clone https://github.com/nhamtrieu/taskman.git
cd taskman
cargo run
```

## Before you open a pull request

CI runs these, so run them first:

```bash
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo clippy --all-targets --features dev -- -D warnings
cargo test
```

For UI changes, attach a screenshot. You can make one without a screen grabber:

```bash
TASKMAN_TAB=perf TASKMAN_SHOT=/tmp/perf.png TASKMAN_SHOT_AFTER=10 cargo run --features dev
```

## Guidelines

- System data comes from `/proc` and `/sys` directly (see `src/sys/`). Please do not add a
  system-info crate for something a short parser can read.
- Parsers get unit tests with sample file contents, so tests do not depend on the machine.
- Anything that changes the system (signals, priority, services, autostart) must ask for
  confirmation or be easy to undo.
- Keep the sampler cheap: it runs every update interval and the top-bar item every 2 s.
- One topic per pull request, with a short note on what and why.

## Reporting bugs

Use the bug report template and include your Ubuntu version, session type (X11/Wayland), GPU
for GPU issues, and the terminal output of `RUST_BACKTRACE=1 taskman`.
