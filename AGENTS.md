# AGENTS.md

Engineering notes for developers and coding agents working on **Ro-Studio** (`com.logosforge.studios.rostudio`). See [README.md](README.md) for the product overview and [CONTRIBUTING.md](CONTRIBUTING.md) for Android and mobile rules.

## Build & Test

```sh
cargo check --workspace
cargo build --release
cargo test --workspace
```

The workspace spans the main app (`src/`) plus `crates/rostudio-{core,render,engine,physics,player,net,account,android}` and 17 built-in Luau plugins under `plugins/`. Crates in `vendor/` are third-party dependencies—modify them only when strictly necessary and document any patch in the crate's `PATCHES.md`.

## Visual & Harness Verification

Unit tests do not catch layout or rendering regressions. Use the built-in harness documented in [docs/DEVELOPING.md](docs/DEVELOPING.md):

- `--screenshot out.png` renders a scene and saves the frame.
- `place.rbxl --play --shots 2,5,10 --screenshot shot.png` runs a place with timed captures and scripted `--click`, `--type`, `--key`, `--wheel`, and `--luau client|server file.luau@T` inputs.
- `--self-test out.json` drives the editor with scripted inputs.
- `--bench out.json` measures frame times and the slowest Luau/engine calls.
- `--stats place.rbxl` summarizes place contents.

Always inspect rendered screenshots after visual changes.

## Documentation Map

- [docs/DEVELOPING.md](docs/DEVELOPING.md): Workspace crate map and CLI flags.
- [docs/ANDROID.md](docs/ANDROID.md): Android NDK/SDK setup, 4-ABI packaging, touch/mouse input, and accessibility bridge.
- [docs/MECHANICS.md](docs/MECHANICS.md): Engine tuning constants (`crates/rostudio-core/src/mech.rs` and `mechanics.json`).
- [docs/ENGINE-GAPS.md](docs/ENGINE-GAPS.md): Missing Luau engine API tracker.
- [docs/UI-PARITY.md](docs/UI-PARITY.md) & [docs/MATERIALS.md](docs/MATERIALS.md): Editor UI and material rendering notes.
- [docs/TEAMCREATE.md](docs/TEAMCREATE.md) & [docs/AUTH.md](docs/AUTH.md): Team Create protocol and authentication.
- `checks/parity/`: Area-by-area parity notes and verification scripts.

## Engineering Standards

- **Obsidian Landscape UI:** Keep the AMOLED dark Obsidian aesthetic (`#070709` canvas, `#121319` cards, `1px` `#232531` borders, `#F4F5F8` pill CTAs, landscape layout) and OFL-1.1 typography (`Plus Jakarta Sans` + `Great Vibes`) consistent across new UI.
- **Tuning Constants:** Add new engine tuning values in `crates/rostudio-core/src/mech.rs` / `mechanics.json` with a matching entry in `docs/MECHANICS.md`.
- **Roblox API Parity:** Validate new engine members against `api-dump.json` and update `docs/ENGINE-GAPS.md` when closing a gap.
- **Scoped Changes:** Keep each change focused on one problem, match surrounding code style, and add unit tests for bug fixes.
