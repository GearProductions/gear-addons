# Gear add-ons

The add-on format shared by the Gear applications, the crate that finds, checks and installs
add-ons, and the format of an index of published add-ons.

Under the [Apache License 2.0](LICENSE); whoever passes it on keeps the [NOTICE](NOTICE) file
with it. An add-on is a separate work with its own licence, named in its manifest.

This repository holds what add-ons share, not the add-ons: each one has its own repository, found by the
GitHub topic `gear-addon`. The first is [ComfyUI](https://github.com/GearProductions/gear-addon-comfyui).

## What is here

| Path | What |
|---|---|
| `docs/ADDONS.md` | The format: what an add-on is, the manifest field by field, packages, helper programs. Start here. |
| `docs/JOBS.md` | Jobs: long work on files that a program does, with progress, a cancel and a whole result. |
| `crates/gear-addon` | The crate every Gear application uses: finds, checks and installs add-ons. |
| `crates/gear-addon-live` | The crate for both sides of nodes, panels, commands and jobs. |
| `crates/gear-addon-cli` | The tool `gear-addon` packages and installs add-ons and runs commands and jobs with no application. |
| `crates/example-helper` | A helper program in a few lines, and the tests of the application's side against it. |
| `examples/` | Small add-on folders. The tests pack and install them. |

## Building and testing

```
cargo build --release -p gear-addon-cli
cargo test --all-features
cargo clippy --all-features --all-targets
```

The tool is then `target/release/gear-addon`. Use `gear-addon help` for the list,
`gear-addon command list [ID]` to discover an add-on's commands
and `gear-addon command run ID COMMAND [--set name=value ...] [--timeout S]` to run one. No graphics
card and no network are needed: the network tests talk to a small server they start on the same
machine.

The tests have been run on Windows only so far.

## Using the crate in an application

Depend on a tag of this repository in `Cargo.toml`. Include the second crate for nodes, panels, commands or jobs.

```toml
[dependencies]
gear-addon = { git = "https://github.com/GearProductions/gear-addons", tag = "v0.7.0" }
gear-addon-live = { git = "https://github.com/GearProductions/gear-addons", tag = "v0.7.0", features = ["host"] }
```

[For application developers](docs/ADDONS.md#for-application-developers) shows the calls.
The `gear-addon` features `registry` (the index, downloads) and `helper` (helper programs) are off by default.
