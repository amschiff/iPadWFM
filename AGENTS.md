# Repository Guidelines

## Project Structure & Module Organization

This Rust 2024 application measures an iPad’s Wi-Fi traffic over USB and presents per-process totals in a macOS window or terminal.

- `src/main.rs`: device connection, packet accounting, rendering orchestration, and unit tests.
- `src/display.rs`: terminal input/output, navigation state, and Rust bindings to the native window.
- `src/dns.rs`: background reverse DNS resolution and its in-memory cache.
- `src/window.m`: Objective-C AppKit window, menus, and keyboard handling.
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

Use four-space indentation. Format Rust with `cargo fmt`; check formatting with `cargo fmt --check`. Use `snake_case` for functions and modules, `UpperCamelCase` for types, and existing Objective-C naming conventions in `window.m`. Keep unsafe operations and cross-language bindings narrowly scoped, with comments explaining safety assumptions. Preserve the exact `idevice` dependency pin unless intentionally updating it.

## Testing Guidelines

Tests use Rust’s built-in `#[test]` framework in `src/main.rs`. Name tests after observable behavior, such as `conflicting_direction_preserves_totals`. Add regression tests for accounting, direction inference, endpoint attribution, and navigation changes. No numeric coverage threshold is configured. For UI or connection changes, manually check both interfaces, disconnect errors, and quit behavior; report hardware checks separately from unit tests.

## Commit & Pull Request Guidelines

No Git history is available yet. Use concise, imperative commit subjects, for example `Fix direction reconciliation`. Pull requests should explain the behavior change, list validation performed, link relevant issues, and include screenshots for visible UI changes. Update `README.md` when controls or build instructions change.

## Data Handling

Keep counters and DNS results in memory. Preserve the current behavior of writing no traffic history or packet captures.
