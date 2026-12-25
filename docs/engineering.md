# Engineering rules

The engineering rules of a program whose job is to delete files. When a rule and a feature conflict, the rule
wins.

## Never crash
FusionPC runs on machines it has never seen, over files it does not control, and deletes things. A
failure must produce an error the user can act on, never a crash halfway through a clean.

- **Return `Result`.** Non-test code reports errors through the crate's error type and `?`.
- **No panicking shortcuts** in non-test code: `unwrap`, `expect`, `panic!`, `todo!`, `unimplemented!`,
  `unreachable!`. The workspace lints deny them; `clippy.toml` exempts tests. If a call truly cannot
  fail, allow the lint on that line and say why in a comment.
- **Treat input-derived numbers as hostile.** Paths, catalog values and file sizes come from outside.
  Prefer `get()` to `[i]`, slice strings only at char boundaries, use checked or saturating arithmetic
  for sizes and counts, and never cast a negative value to `usize`.
- **Bound recursion and allocations.** Directory trees can be deep or contain loops (links); walk with
  explicit stacks or depth limits and do not size allocations from file contents.
- **Contain panics.** The cleaner's entry point wraps the run in `catch_unwind` and turns an escaped
  panic into an error, keeping the report of what was already cleaned. This needs the default
  `panic = "unwind"`, so never set `panic = "abort"`. The app writes every panic, on the window's
  thread or a page's worker, to its log (`crates/app/src/applog.rs`). It is a safety net, not a substitute for the
  rules above.
- **Every crash fix gets a regression test** that panicked before the fix. Prove it by reverting the fix.

## No `unsafe` outside `crates/win`
`unsafe_code = "forbid"` is set for the workspace. Win32 calls that cannot be made safe (for example
`DeviceIoControl`) live in `crates/win`, which opts out of the workspace lint and nothing else, and wraps
each call in a small safe function with a doc comment stating the invariant it relies on.

## Deletion goes through one door
`clippy.toml` disallows `std::fs::remove_file`, `remove_dir` and `remove_dir_all`. Only
`crates/core/src/delete.rs` may call them (a module-level `#![allow(clippy::disallowed_methods)]`
with a comment). `delete.rs` makes no policy decisions; `clean.rs` runs every safety check first and
repeats the filesystem checks immediately before calling it. Never call `delete_path` from anywhere
else. Its one variant past Windows' permissions, `delete_path_past_permissions` (backup and restore
privileges on the cleaning thread only; no owner or permission changed), is only for
`junk::remove_previous_windows`, which first checks the folder is the system drive's own
`Windows.old` and not a link. Test helpers that remove their own scratch directory under the system temp
dir may do the same. A reviewer should reject any other `allow` of this lint.

## Starting programs goes through one door
`clippy.toml` also disallows `std::process::Command::new`. Only `crates/core/src/process.rs` may start a
process, and only six programs, each with fixed argument shapes: `dism`, `sfc`, `chkdsk`, `defrag`, `netsh` and
`w32tm`. Everything else goes through Windows' APIs (`crates/win`). A plan step can also be one of FusionPC's own
actions (`fusionpc <action>`, `core/src/builtin.rs`): it has the shape of a program step, so plans, the allowlist,
the audit log and the test fakes treat it the same, but the runner calls the action in this process and starts
nothing. `docs/security.md` lists each capability with its guard. Every program resolves to an absolute path
under `%SystemRoot%\System32`, never through `PATH`, and `SystemRunner` re-checks the program path and the exact
argument list against the allowlist on every call, so even a caller that builds its own command cannot run
anything that is not listed. Tests run the real runner only against a sandboxed `%SystemRoot%` (or read-only
queries), never against the real service manager or system tools.

Planning and running are separate modules:
- `commands.rs` **plans** the catalog's command rules (DISM and FusionPC's own actions: Disk Cleanup handlers,
  hibernation, the DNS cache, event logs) and the Recycle Bin rule. It does not run anything; a test fails if it mentions starting a process.
- `execute.rs` **runs** the plans through a `CommandRunner` (the real one is `SystemRunner`; tests use a fake
  that records calls). It also never mentions `std::process`.

A plan is only produced if:
- the program is on the allowlist in `commands.rs` (not in the catalog), so a catalog edit cannot add one;
- the arguments are exactly a known-good list for that program or action (for example DISM's `/ResetBase` is
  not allowed, services may only be stopped and started if they are `wuauserv` or `bits`, and Disk Cleanup runs
  only its listed handlers);
- the rule passes the same gates as file rules (`clean::rule_gate`);
- FusionPC is not known to lack the administrator rights the rule needs.

A run then adds, in this order: a cancel check between steps (a running program is never killed for a cancel,
only for its timeout); a system restore point before the first medium or high risk rule that System Restore can undo (rules it
cannot, such as Windows.old and the event logs, say `"restore_point": false`; if one cannot be created
the rule is not run, unless the person passed `--no-restore-point`); the steps in order, where a failed step
stops the rule but tidy-up steps still run; then emptying the Recycle Bin if the rule says so.

A test checks that every command in the shipped catalog passes this policy, and that every service named in
`requires_stopped_services` is on the service allowlist. To add a command, update the catalog and the allowlist
together, in a reviewed change.

## Services
Rules with `requires_stopped_services` (the Windows Update download cache) run only when the front end gives
the cleaner a `ServiceControl`. The services are stopped just before the first item of such a rule is deleted
(a dry run only checks that their state can be read, so the review does not promise what the service manager
cannot deliver), and the ones that were running are started again, last stopped first, when the clean ends.
A `Drop` guard starts them again even if the clean unwinds, and any service that will not restart is listed in
`CleanReport::services_not_restarted` for the person to see.

## Exclusions
Paths the person never wants touched live in `%APPDATA%\FusionPC\exclusions.json` (`fusionpc-cli exclude add|remove|
list`; the app reads the same file). The scan skips them and the cleaner refuses them, in both directions
(the path, anything under it, and any parent of it). A file that exists but cannot be read is an error that
stops the scan and clean, never "no exclusions".

## The utility tools
Each tool is a core module with no UI in it, a front end in the CLI (`crates/cli/src/tools_cmd.rs`) and a page in
the app (`crates/app/src/`, one module per page):

| Tool | Core module | Changes things? |
| --- | --- | --- |
| Space | `space` | No |
| Duplicates | `duplicates` | Recycle Bin only, after re-checking contents; one copy always stays |
| Startup | `startup` | Writes `StartupApproved`; removing a `Run` value keeps a copy first (machine-wide ones in the protected folder) and `put_back` restores it |
| Applications, Installed | `uninstall` | Starts the program's own uninstaller; leftovers go to the Recycle Bin |
| Browser extensions | `extensions`, `extregs` | Reads the browsers' files; removes only the registry entries programs made (copy kept, machine-wide ones in the protected folder), `put_back` writes only to those places |
| Registry | `regclean` | Only four allowlisted places, backup first, `restore` puts it back |
| Disk | `optimize` | `defrag`/`cipher` through the process door |
| Drivers, Health | `drivers`, `health`, `system` | No |
| Optimizations | `tweaks` | Registry values, with an undo record saved first |

Rules that hold for all of them:
- **The registry goes through `crates/win/src/registry.rs`** (safe wrappers, raw values so a write-back is exact) and
  the `Registry` trait in `core::registry`. Logic is tested against `FakeRegistry`; no test writes to the real
  registry except `crates/win`'s own tests, which use a scratch key under `HKCU\Software\FusionPCTest`.
- **Back up, then change, then offer undo.** Registry cleaner and Optimizations save what they replace before
  they write, and refuse to change anything if that cannot be saved or the saved file is damaged.
- **Allowlists, not trust.** `regclean::fix` re-checks that each entry is in one of its four places and that the
  file is still missing; `duplicates::remove` re-hashes before moving a file, and every removal search skips `paths::never_searched` (Windows, program folders, `AppData`, profile tool folders) and `paths::is_tool_folder` (`.git`, `node_modules`, `CACHEDIR.TAG` caches), and Duplicates neither offers nor removes `paths::is_program_part` files in a folder that `paths::holds_program`; `startup` never deletes folder items.
- **Read-only tools stay read-only.** Space, drivers, health and system info never write.
- **Pages are drawn from their state.** Each page module holds its state, the decisions as plain functions
  (tested without a window), and a `page` function that draws the state; what a button does reaches the app
  as a message. Real-system calls go through core, so the logic is tested against fakes.
- **The ages in reports come from Microsoft's published lifecycle and from the driver's own date.** Windows' own
  drivers (maker Microsoft or `(Standard ...)`, version `10.0.x`) are never called old; the end-of-support table in
  `system.rs` is approximate and the report says so.

## Privacy lists, custom rules and event logs
- **History lists** (`core::history`) are a fixed set of registry keys under `HKCU` (Run box, search, recent
  documents, Open/Save dialogs, Office recent files). Clearing removes the entries but keeps the keys, saves a
  backup first, and `restore` only writes back keys that are on the list.
- **Custom rules** (`core::custom`) become ordinary catalog rules (category `custom`, source `custom`, medium risk,
  never preselected), so they pass through the same scan, protected-path, exclusion and re-check logic. A folder
  that is a drive root, a top-level folder, relative, or contains `..` or wildcards is refused when written. A
  damaged `custom-rules.json` stops scans, as a damaged exclusions file does.
- **Event logs** are cleared with `wevtutil cl <log>`, allowlisted per log name; the Security log is not on the list.
- **High-risk command rules** run from the app only after the person presses "I understand the risk" on that rule;
  the allowance lasts for that review only.

## ARM64
FusionPC builds for `aarch64-pc-windows-msvc` as well as x64. Nothing in the engine is architecture specific:
`windows-sys` and the Rust standard library cover both, and `crates/win` asks Windows for the real processor
(`IsWow64Process2`) instead of trusting how the program was built. Catalog rules can list `architectures`
(`x86`, `x64`, `arm64`) and are dropped on other processors (`system::catalog_for_this_pc`).
`cargo xtask arm64` cross-checks the build, and CI runs it plus the full test suite on a native Arm runner.
The Arm64 build has not been compiled on the machine this was written on (no Arm target installed), so the CI
Arm jobs are what proves it. The app has not been run on Arm.

## The UI layer
- **One engine, many front ends.** `fusionpc-core` knows nothing about windows. `crates/core/tests/layering.rs`
  reads the real dependency graph from `cargo metadata` and fails if the engine or the CLI can reach
  egui, eframe or another windowing crate. It has a positive control, so it cannot pass
  vacuously.
- **Controls.** `crates/app` is an egui window with its text drawn by DirectWrite. Shared pieces (buttons,
  rows, cards, the page header, the Run as administrator button, bars) live in `widgets/`; the menu and its
  groups in `menu.rs`. One accent button per page.
- **The design rule.** Pages draw with `widgets/` and take every colour from `theme.rs` (the theme's fields,
  and named palettes such as `theme::reactor` and `theme::space`). `clippy.toml` makes this a gate failure: it
  disallows egui's stock controls (`egui::Button`, `TextEdit`, `ui.button`, ...) and building a `Color32` from
  numbers. Only `theme.rs` builds colours; a widget that wraps an egui control, or code that turns a picture's
  pixels into colours, opts in with an `#[allow]` on that one statement and a comment saying why.
- **Show what Windows does not.** FusionPC links to Task Manager instead of copying it. Text wraps instead of
  clipping, and charts stay centred at any window size, maximised or not.
- **Each page owns its state and its messages.** A page module (`disk.rs`, `security.rs`, ...) has its state, a
  `Msg` enum and an `update` function; `app.rs` keeps one `Message` variant per page (`Message::Disk(disk::Msg)`)
  and only hands the message over. A page starts background work through `app::Cx` (`spawn`, `after`), whose
  answer comes back as the page's own `Msg`, so a page never sees the window's `Message` or its other state. When
  a change matters to the rest of the window (save the settings, read the cleaning history or Security again,
  open another page), the page's `update` returns it and `app.rs` acts. The match in `app.rs` has no catch-all
  arm, so a message nobody handles fails to compile. Drawing sits in `app/pages.rs` (each page's buttons wired to
  its messages), `app/overview.rs` and `app/questions.rs`. A new page follows the same shape.
- **Never block the window.** Scans, cleans and anything that waits on Windows run in the background (through
  `Cx::spawn`) and report back as a message.
- **The review is a dry run.** The Cleanup page shows what the cleaner approved in dry-run mode, including what is
  held back and why, and only those items can be sent to the real clean.
- **One window.** A second start brings the first window to the front. "Run as administrator" starts an
  elevated copy with `--after-elevation`, which waits a few seconds for this one to close.
- **Look at it.** After a UI change, run it and look at the result. `FUSIONPC_PAGE=<menu tag>` opens a page
  directly, and a screenshot of the window comes from `PrintWindow` (`docs/development.md`, "Looking at the
  app"). Some layout problems are only visible that way.

## Dependencies and licences
`deny.toml` allows permissive licences only (MIT, Apache-2.0, BSD, ISC, Zlib, Unicode, CC0), denies
unknown registries and git sources and wildcard versions, and warns on yanked crates. CI runs
`cargo deny check`. Adding an exception needs a written reason next to it.

## Build and CI
- CI pins every action to a full commit SHA (the tag is in a comment) and cancels superseded runs.
- Order: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Dev profile builds dependencies with `opt-level = 2` and line tables only, to keep test binaries and
  debug symbols small on Windows. Release uses thin LTO with one codegen unit.
- Keep `Cargo.lock` committed; this is an application.

## Win32 and `unsafe`
`unsafe_code = "forbid"` everywhere except `crates/win`, which wraps the few Win32 calls we need (animation
setting, single-instance mutex, focusing a window, the elevation check and "run as administrator" relaunch, the
Recycle Bin) in safe functions. Every `unsafe` block there needs a `SAFETY`
note (clippy enforces it), and the crate stays small. Add new Win32 calls there, never elsewhere. Settings are a small
JSON file in `%APPDATA%\FusionPC\settings.json` (window, page, Cleanup selections, the Space folder); a damaged one
means defaults.

## Developer tasks (`cargo xtask`)
- `cargo xtask ci`: the gate before every commit. Runs format, clippy `-D warnings`, the tests (which include the
  layering test), `cargo deny` (skipped, loudly, if it is not installed) and the asset check. It stops at the first
  failure; `--keep-going` runs everything. CI runs the same command.
- `cargo xtask assets`: every file under a crate's `assets/` folder must be named in
  `THIRD-PARTY-NOTICES.md` (by path, by a `folder/*` row, or by its backticked file name), so nothing is bundled
  without its source and licence written down, and its SHA-256 must match `assets.sha256`, so a file cannot
  change unnoticed. `cargo xtask assets --write` updates the hashes after a change that is meant.
- `cargo xtask fuzz [--cases N]`: the parsers' hostile-input properties (`crates/core/tests/parsers.rs`,
  `properties.rs`) with 100,000 cases each instead of the gate's 256, in release mode. A failure is saved in the
  `.proptest-regressions` file beside the test; keep it with the fix.
- `cargo xtask coverage [--html]`: the workspace tests (not `xtask`) with coverage instrumentation through
  cargo-llvm-cov, written as an LCOV report to `target/coverage/lcov.info` (the file SonarQube reads) with a summary
  per file; `--html` adds `target/coverage/html`. It is not in the gate, because the instrumented build recompiles
  everything; CI runs it as its own job, keeps the report and, in the public repository, sends it with the code to
  SonarCloud (`sonar-project.properties`, the `SONAR_TOKEN` secret). It needs `cargo install cargo-llvm-cov --locked` and
  llvm-cov/llvm-profdata matching rustc (the `llvm-tools-preview` component, or `LLVM_COV` and `LLVM_PROFDATA`).
- The gate runs the tests with cargo-nextest when it is installed (then the doctests on their own), otherwise
  with `cargo test`, which runs both.
- The tasks are developer tooling, so `xtask` is allowed to start programs; the "one door" rule is for the cleaner.

## Icons and Windows resources
- Page and menu icons are Segoe Fluent Icons glyphs, the icon font that comes with Windows; nothing is bundled.
  Programs and Windows apps show their own icons and logos, read at run time.
- `crates/app/build.rs` embeds `fusionpc.manifest` (long paths, UTF-8 code page, Windows 10/11; the linker adds
  `asInvoker`) and `fusionpc.rc` (icon, version info). Needs the Windows SDK `rc.exe`.
- Both programs stand alone: the app draws with egui on wgpu (Direct3D 12, else Windows' own renderers) and
  needs no framework installed. `.cargo/config.toml` links the C runtime in (`crt-static`), so neither program
  needs the Visual C++ Redistributable; `cargo xtask package` checks it.
- The icon in `crates/app/assets` is drawn in `tools/icon/fusionpc-app-icon.html`. After changing the artwork run
  `python tools/icon/make_icon.py`, which draws every size with Edge, then `cargo xtask assets --write`.

## Translations
The app is in English only.
