# iPad Wi-Fi Meter

A small macOS application that measures an iPad’s Wi-Fi traffic over USB and displays per-process totals and remote addresses. It provides an AppKit window and a terminal interface. Usage instructions are in the app’s Help menu or `--help`.

Only Apple Silicon is supported.

## Build and run

Requires macOS, Rust with edition 2024 support, and Apple’s Xcode or Command Line Tools. Run from the repository root:

```sh
cargo build --locked --release
./build-app.sh
open "target/iPad Wi-Fi Meter.app"
```

`build-app.sh` packages the local-architecture release executable as an ad hoc signed Finder app. The standalone optimized executable is `target/release/ipad-wifi-meter`. Developer ID signing and notarization are separate distribution steps.

For terminal development:

```sh
cargo run --locked -- --cli
```

Live capture requires exactly one unlocked, trusted iPad connected by USB. Help and license output work without one:

```sh
cargo run --locked -- --help
cargo run --locked -- --licenses
```

## Development checks

Run after every code edit:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Use `cargo fmt` to fix formatting. The unit tests and tiny executable smoke test require no connected iPad. See [AGENTS.md](AGENTS.md) for contributor conventions.

## Third-party notices

After dependency changes, use Python 3 to regenerate and verify the embedded offline report from downloaded Cargo sources:

```sh
python3 scripts/generate-licenses.py
python3 scripts/generate-licenses.py --check
```

Supplemental notice sources are documented in [licenses/README.md](licenses/README.md). This project uses the [MIT license](LICENSE.md).
