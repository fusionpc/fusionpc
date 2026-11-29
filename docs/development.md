# Developing FusionPC

The rules for contributors are in `CONTRIBUTING.md`, the engineering rules in `docs/engineering.md`. This page
lists what FusionPC reads from its environment and where it keeps its files.

## Building

- `cargo xtask ci` before every commit. `cargo run -p fusionpc-app` starts the app;
  `cargo run -p fusionpc-cli -- <command>` the command line.
- The app locks `target\debug\fusionpc.exe` while it runs: close it before building, or build into another
  folder (`CARGO_TARGET_DIR`).
- Short of disk space: `cargo build --profile low-disk` (no incremental files; output in `target\low-disk`), or
  `CARGO_INCREMENTAL=0`. Dependencies build with line tables only, so backtraces keep file and line.

## Where FusionPC keeps things

| Where | What |
|---|---|
| `%APPDATA%\FusionPC` | The person's own: `settings.json`, exclusions, custom rules, every undo record, the cleaning and score histories, the install record, registry and privacy backups (`docs/privacy.md` lists each file) |
| `%ProgramData%\FusionPC\audit\audit.jsonl` | The audit log of every change, shared by all accounts; administrators alone may change it |
| `%ProgramData%\FusionPC\disk\status.json`, `repair\status.json` | The status of a long job running in the command line |
| Windows Application log, source "FusionPC" | Each change as an event, beside the audit log |

## The app's log

The app writes what went wrong to `%APPDATA%\FusionPC\logs\fusionpc.log` (it has no console): one line when
it starts (version, processor, account) and every internal error with where it happened; with
`RUST_BACKTRACE=1`, a backtrace too. Each start moves the previous log to `fusionpc.1.log` and that one to
`.2`, so the log of a run that went wrong survives the next start. The file stops at 16 MiB. Nothing personal goes
in it. This is the file to attach to a bug report.

An internal error does not close the window: a panic while handling a message, while drawing, or in background
work (everything goes through `app::spawn` or `Cx`) is logged, and the window says what stopped and offers Report
a problem.

## Environment variables

| Variable | Effect |
|---|---|
| `FUSIONPC_PAGE` | The app opens on this page (a menu tag such as `disk` or `security`) instead of the Overview |
| `FUSIONPC_THEME` | `dark` or `light` forces the theme; otherwise the app follows Windows |
| `FUSIONPC_SEARCH` | For the UI tests: the app chooses this search result a moment after it starts |
| `FUSIONPC_FAKE` | For the UI tests: the Applications pages run against a pretend PC in this folder |
| `FUSIONPC_ACCOUNT` | `microsoft` shows the Security page's Microsoft-account layout (testing only) |
| `FUSIONPC_NO_EVENTS` | Set by the tests: nothing goes to the real Windows Application log |
| `FUSIONPC_UPDATE_FEED`, `FUSIONPC_UPDATE_PUBLISHER` | Point the self-updater at another release feed and signer, for testing |
| `RUST_BACKTRACE` | `1` adds a backtrace to an internal error in the app's log |
| `FUSIONPC_TEST_ZIP` | A real release zip for the ignored unzip test (`cargo test -- --ignored`) |

## Looking at the app

`FUSIONPC_PAGE=<menu tag>` opens a page directly. Screenshots come from `PrintWindow`, from a script that calls
`SetProcessDPIAware` first; clicks go through UI Automation. `explorer.exe <exe>` starts
FusionPC without administrator rights, which WinGet needs. Hand checks follow `docs/verification.md`, safest
first.
