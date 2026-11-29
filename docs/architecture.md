# FusionPC architecture

How FusionPC is built. The rules behind it are in `docs/engineering.md`.

## Shape

One Cargo workspace (edition 2024, MIT): four crates in `crates/` and the developer tasks in `xtask/`. Windows
only, x64 and Arm64.

| Crate | Binary | What it is |
|---|---|---|
| `fusionpc-win` | | The Win32 calls FusionPC needs, each behind a small safe function. The only crate allowed `unsafe` |
| `fusionpc-core` | | The engine: the cleanup catalog, scan and clean, and every tool's logic and its changes to Windows |
| `fusionpc-cli` | `fusionpc-cli` | The command line: a command for every feature, `--json`, `--dry-run` |
| `fusionpc-app` | `fusionpc` | The desktop app on egui: labels drawn by DirectWrite (`win::typeset`), colours following Windows |

## Layers

```
fusionpc-app  fusionpc-cli        front ends: draw, ask, call the engine
      \          /
     fusionpc-core                 the engine: decides, plans, checks, undoes, logs
           |
     fusionpc-win                  Windows: registry, services, COM, IOCTLs, WMI, WinGet
```

A crate depends only on the ones below it. `crates/core/tests/layering.rs` reads the real dependency graph and
fails if the engine or the command line can reach a UI crate (egui, eframe, winit and the like). `unsafe_code = "forbid"` is set for the workspace; `crates/win` alone opts out.

## The engine (`crates/core`)

One module per tool, with few links between them: `scan` and `clean` (the cleaner), `space`, `duplicates`,
`startup`, `uninstall` and `install`, `regclean`, `optimize` and `wipe`, `drivers`, `health`, `tweaks` and
`tuning`, `power`, `repair`, `features`, `defender`, `dns`, `restorepoints`, `selfupdate` and more (66 in all).
What is shared:

- **The doors.** `delete.rs` is the only module that removes files, after `clean.rs`'s checks; `process.rs` the
  only one that starts a program, from an allowlist, with absolute paths and fixed argument shapes (`clippy.toml`
  enforces both). `builtin.rs` runs FusionPC's own steps (`fusionpc <action>`) in process, so they go through the
  same allowlist, audit and test fakes.
- **Plans before actions.** `commands.rs` plans, `execute.rs` runs a plan through a `CommandRunner` (the real
  `SystemRunner`, or a fake in tests).
- **Undo and audit.** Every change to Windows keeps a backup or an undo record in `%APPDATA%\FusionPC`, and a line
  in the audit log (`audit.rs`: `%ProgramData%\FusionPC\audit\audit.jsonl` plus the Windows Application log).
- **Data.** The cleanup catalog (`config/cleanup.json`), the tweaks (`config/tweaks.json`) and the install catalog
  are embedded at build time and checked by tests.

## The app (`crates/app`)

An egui window (eframe on wgpu) whose labels are drawn by DirectWrite (`text.rs`, through `win::typeset`).

- **Each page owns its state.** A page module (`disk.rs`, `security.rs`, `apps.rs`, ...) keeps its state, reads
  in the background on its own threads, and draws itself each frame. What it cannot do alone (open another page,
  ask a question, restart as administrator) it returns as its `Action`, and `shell.rs` acts on it.
- **The window.** `shell.rs` is the navigation pane (`menu.rs`), the page with its title fixed above a scrolling
  body, search, and the one open question as a modal dialog. `widgets/` holds the shared pieces (buttons,
  choices, fields, rows, cards, rings, the page header), `theme.rs` the colours, `reactor.rs` the Overview's
  score drawing. `applog.rs` writes the app's log, with every panic.
- **Long jobs outlive the window.** Repair and Disk Analyze/Optimize run in the command line (`fusionpc-cli repair
  run`, `fusionpc-cli disk ...`) with a status file under `%ProgramData%\FusionPC`; the page reads it each second.

## The command line (`crates/cli`)

`fusionpc <command>` with clap; one command per feature (42 today; `fusionpc --help`, `docs/cli.md`). Output is
plain text or `--json` (versioned by `fusionpc-cli version`). End-to-end tests in `crates/cli/tests` run the real
binary against a sandboxed `%SystemRoot%` and `%APPDATA%`; `builtin::require_real_windows` keeps FusionPC's own
steps from touching the real PC from a sandbox.

## Build and checks

`cargo xtask ci` is the gate: format, clippy `-D warnings`, the tests (including the layering test), `cargo deny`,
the dependency list and the asset check. Other tasks: `cargo xtask arm64` (Arm64 type check), `package` (release
zip), `notices`, `guide`, `cli-reference`. CI
(`.github/workflows/ci.yml`) runs the same gate on x64 and Arm64.
