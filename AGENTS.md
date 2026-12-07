# Repository Guidelines

## Project Structure & Module Organization

This Rust 2024 application measures an iPad’s Wi-Fi traffic over USB and presents per-process totals in a macOS window or terminal.

Only Apple Silicon is supported.

- `src/main.rs`: device connection, packet accounting, rendering orchestration, and unit tests.
- `src/display.rs`: terminal input/output, navigation state, and Rust bindings to the native window.
- `src/dns.rs`: background reverse DNS resolution and its in-memory cache.
- `src/window.m`: Objective-C AppKit window, menus, and keyboard handling.
- `tests/sanity.rs`: hardware-free executable smoke test; `HELP.txt` and `THIRD_PARTY_LICENSES.txt`: embedded offline documents.
- `build.rs`: compiles the Objective-C bridge and links macOS frameworks.
- `assets/Meter.icns`, `Info.plist`, and `build-app.sh`: application resources and bundle packaging. Generated artifacts belong under `target/`.

## Build, Test, and Development Commands

Use a Mac with Rust and Apple build tools. Run commands from the project root:

- `cargo test --locked`: run the Rust unit tests using the existing dependency lockfile.
- `cargo build --locked --release`: build the optimized executable.
- `cargo run --locked -- --cli`: build and run the terminal interface.
- `./build-app.sh`: create `target/iPad Wi-Fi Meter.app` for the local architecture with ad hoc signing.

Live measurements require exactly one unlocked, trusted iPad connected by USB. Keep the Mac awake. Launch the bundle from Finder to exercise the native window.

## Coding Style & Naming Conventions

Use four-space indentation, `snake_case` functions/modules, and `UpperCamelCase` types. Follow existing Objective-C naming. Prefer explicit imports. Add `//!` module summaries and brief comments for invariants, threading, and unsafe/FFI safety assumptions. Keep unsafe code narrowly scoped. Preserve the exact `idevice` pin unless intentionally updating it.

After every code edit, run:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Use `cargo fmt` to fix formatting. Resolve warnings rather than broadly suppressing lints.

## Testing Guidelines

Rust’s built-in harness runs unit tests in `src/main.rs` and the tiny `tests/sanity.rs` smoke test, which launches `--help` and `--licenses` without connecting to an iPad. Keep this development check hardware-free. Name regression tests after observable behavior. Cover accounting, connection recovery, and navigation changes; no coverage threshold is configured. Check native UI and hardware behavior separately.

## Commit & Pull Request Guidelines

Use concise, imperative commit subjects, such as `Fix direction reconciliation`. Pull requests should describe behavior changes, validation, relevant issues, and screenshots for UI changes. Update `README.md` when controls or build instructions change.

## Data Handling

Keep counters and DNS results in memory. Preserve the current behavior of writing no traffic history or packet captures.

After dependency changes, regenerate the offline report with `python3 scripts/generate-licenses.py`; verify it with `python3 scripts/generate-licenses.py --check`.
