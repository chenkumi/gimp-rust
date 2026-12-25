# Repository Guidelines

## Project Structure

This Rust 2024 project aims to replace GIMP. The root Cargo workspace contains two crates.

- `crates/gimp-engine/src/` defines the engine API through types and traits. The engine has no implementation yet.
- `crates/proto-common/src/` holds framework-independent viewport math, tiled image pyramids, and deterministic benchmarks.

`prototypes/gpui-canvas/` and `prototypes/nsh-canvas/` are independent workspaces with separate lockfiles. Root Cargo commands skip both. Keep framework-specific rendering in each prototype’s `src/` directory.

## Build, Test, and Development Commands

For the documented Windows setup, initialize PowerShell once per session.

```powershell
$env:Path += ";$env:USERPROFILE\.cargo\bin"
$env:CARGO_HOME = "D:\cargo-home"
```

From the repository root, run these commands as needed.

- `cargo build` builds both library crates.
- `cargo check -p gimp-engine` checks engine API changes.
- `cargo test -p proto-common` runs shared library tests.
- `cargo test -p proto-common blur_bumps_versions` runs the tile invalidation test.

Before running a prototype, check [CLAUDE.md](CLAUDE.md) for local dependency paths and NSH’s LLVM setup. Run `cargo run --release` inside the prototype directory. For performance comparisons, follow the framework-specific commands in [prototype results](docs/prototype-results.md).

## Architecture

Read the [engine API draft](docs/engine-api-draft.md) before changing engine contracts. Route edits through `Engine::execute` so Undo captures every change. Plugins access pixels through `ImageAccess`. Return read-only snapshots for queries. Use events and tile versions to refresh changed regions.

## Coding Style and Testing

Use four-space indentation, `snake_case` for functions and modules, and `UpperCamelCase` for types and traits. Run `cargo fmt --all -- --check` in each affected workspace. Preserve UTF-8 when editing Chinese text.

Keep Rust `#[test]` cases in the source module’s `#[cfg(test)]` block. Name tests after observable behavior, such as `zoom_keeps_anchor_fixed`. Add regression tests for changed behavior. No coverage threshold is configured.

## Commits and Pull Requests

The repository has no commits yet. Use short, imperative subjects such as `Fix tile invalidation after blur`. Describe the change, link relevant issues, and list validation commands and results. Include screenshots for visible UI changes and comparable benchmark results for performance claims.

## Reference

GIMP Source Code: "D:\GitHub\gimp-master"
GIMP GEGL Source Code: "D:\GitHub\gegl"
NSH Source Code: "D:\GitHub\nsh-main"
