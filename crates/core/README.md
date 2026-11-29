# fusionpc-core

The engine: the cleanup catalog, scan and clean, and the logic of every tool, including every change FusionPC
makes to Windows. It knows nothing about windows or the console; the app and the command line both call it.
`docs/architecture.md` shows where it sits.

## Rules here

- **No `unsafe`.** Win32 goes through `fusionpc-win`.
- **Deleting goes through `delete.rs`, starting programs through `process.rs`** (`clippy.toml` enforces both;
  `docs/engineering.md` says why). FusionPC's own steps run in process through `builtin.rs`, and refuse when
  `%SystemRoot%` is not the real Windows folder (`builtin::require_real_windows`).
- **Every change to Windows** keeps a backup or an undo record in `%APPDATA%\FusionPC` and writes a line to the
  audit log (`audit.rs`).
- **Plan, then run.** `commands.rs` plans and never starts anything; `execute.rs` runs a plan through a
  `CommandRunner`, which tests replace with a fake.

## Where things are

| Module | What |
|---|---|
| `catalog`, `scan`, `clean`, `delete`, `exclusions`, `custom`, `protect` | The cleaner: rules, the read-only scan, the checked clean |
| `space`, `duplicates`, `similar`, `music`, `emptyfolders`, `files` | The file tools |
| `startup`, `background`, `uninstall`, `installed`, `install`, `winget`, `apps` | Programs, apps, services and tasks |
| `regclean`, `registry`, `tweaks`, `tuning`, `power`, `contextmenu`, `dns`, `defender`, `features` | Changes to Windows' settings |
| `optimize`, `wipe`, `disk`, `hardware`, `drivers`, `driverbackup`, `restorepoints`, `repair` | Drives, devices and repairs |
| `health`, `boot`, `trend`, `history`, `runlog`, `report`, `audit`, `activity` | What the Overview, Health check and Activity show |
| `process`, `builtin`, `commands`, `execute`, `paths`, `system`, `dates` | The doors and shared helpers |
| `selfupdate`, `updater`, `unzip` | FusionPC's own updates |

## Tests

Unit tests beside the code; `tests/` holds the layering test, property tests (`properties.rs`), hostile-input
parsers (`parsers.rs`), awkward paths, old files and a performance budget. `cargo test -p fusionpc-core`.
