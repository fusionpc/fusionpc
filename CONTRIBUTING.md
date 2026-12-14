# Contributing

FusionPC runs on real PCs, deletes files and changes Windows. A mistake costs a person their files or a reset of
their PC, so the rules below come before any feature. `docs/engineering.md` has them in full.

## 1. Never harm a PC

- **Nothing runs for real on a PC someone relies on.** No real clean, registry fix, optimization, tweak, service
  or task change, disk optimize or wipe, uninstall or install. Use `--dry-run`, `--demo`, fakes and sandboxes
  (`%SystemRoot%` and `%APPDATA%` pointed at a scratch folder), or a virtual machine. Read-only commands (`space`,
  `health`, `drivers`, `startup list`, `registry scan`) are fine.
- **Prove the way back first.** Anything that ends a process, changes the shell, signs the person out or otherwise
  needs a recovery path shows that the recovery works, or has FusionPC start the replacement itself and check that
  it came up. If recovery cannot be proven safely, it is not built.

## 2. No PowerShell, no programs where Windows has an API

FusionPC calls Windows directly (`crates/win`: registry, service manager, Task Scheduler COM, IOCTLs, event log,
WMI, WinGet COM, DISM API). `powershell.exe` is never run. A program is started only when Windows has no API for
the job, through the one door in `crates/core/src/process.rs`, with the reason in `docs/security.md`.

## 3. Never crash

A full disk, a damaged settings file, a strange registry value or a missing program gives an error the person can
act on, never a crash halfway through a clean. No `unwrap`, `expect`, `panic!`, `todo!` or `unreachable!` outside
tests; numbers that come from input are hostile; recursion and allocations are bounded; every crash fix has a
regression test that fails without the fix (`docs/engineering.md`, "Never crash").

## 4. One door each

- `unsafe` lives only in `crates/win`, each block with a `// SAFETY:` comment; everything else has
  `unsafe_code = "forbid"`.
- Deleting files: only `crates/core/src/delete.rs`, after the cleaner's checks.
- Starting programs: only `crates/core/src/process.rs`, from the allowlist.
- Writing the registry: only `crates/core/src/registry.rs`.
- Every change to Windows keeps a backup or an undo record, and goes to the audit log.

`clippy.toml` enforces the doors; a new `allow` of those lints is not accepted.

## 5. Privacy

FusionPC sends nothing by itself (`docs/privacy.md`). A new outbound connection is added only behind a choice the
person makes.

## 6. Licences and provenance

FusionPC is MIT. No code is copied from GPL or AGPL projects (BleachBit, UltraDefrag). MIT sources (PureMac,
WinUtil, Win11Debloat, PowerToys) may be reused with attribution in `THIRD-PARTY-NOTICES.md`. Proprietary
cleaners (CCleaner, Wise, IObit) are never reverse engineered: cleaning rules come from Microsoft and vendor
documentation and standard locations only. Every bundled asset names its source and licence (`cargo xtask
assets`).

## 7. Words

The app speaks plainly and formally: "select" and "selected", never "tick" or "ticked"; "check box" for the
control. Every question is a modal dialog (`crates/app/src/shell.rs`); page titles never scroll away.

## Working on a change

- `cargo xtask ci` is the gate (format, clippy `-D warnings`, tests, layers, dependency policy, dependency list, assets).
  It passes before every commit.
- A feature is done when it has tests, a CLI command, an app page and a topic in `crates/core/src/help.rs` (then
  `cargo xtask guide`).
- A cleanup rule is added to `config/cleanup.json` with `verified: false`. It becomes `true` only after a person
  has tested it on a real PC (`docs/verification.md`), and the guard test is updated in the same commit.
- Anything that changes the registry has a backup or undo record, and a test with `FakeRegistry`.
- A bug fix comes with a test that fails without the fix.

Pull requests go to `main`; the template lists what a reviewer checks. Releases are cut from the `release` branch
by a maintainer (`docs/release.md`). Security problems are reported privately (`SECURITY.md`), never in an issue.

Useful commands: `cargo xtask arm64` (Arm64 type-check), `cargo xtask package` (release zip and MSI),
`cargo xtask coverage` (LCOV report in `target/coverage`), `cargo xtask version [set V]`, `cargo xtask notices`, `cargo xtask guide`, `cargo xtask cli-reference`.

The running app locks `target\debug\fusionpc.exe`; to build while it runs, build into another folder
(`set CARGO_TARGET_DIR=...`).
