<p align="center">
  <img src="crates/app/assets/fusionpc-256.png" alt="FusionPC" width="128" height="128">
</p>

<h1 align="center">FusionPC</h1>

<p align="center"><strong>Your PC's fusion reactor: it keeps Windows clean, light and quick, and you can undo anything.</strong></p>

FusionPC looks after your Windows PC. It checks how Windows is doing, clears out
junk, trims what starts with Windows, switches off what you do not want and tunes the rest, so your PC
starts faster and runs lighter. It shows what it will do before doing it, and keeps a way back for every
change. Free and open source: no telemetry, no accounts, no ads, no paywalls.

<p align="center">
  <img src="docs/images/overview.png" alt="The Overview: a health score, what is worth doing, and one Ignite button" width="820">
</p>

Windows 11 x64 and Arm64 (the command line also runs on Windows 10). The Arm64 builds have not been tried
on Arm hardware yet.
Early development.

> **Use at your own risk.** FusionPC changes Windows settings and deletes files. It shows what it will do
> first and keeps a way back, but it comes with no warranty, and its authors are not responsible for lost
> data, damage or any other harm. See [Disclaimer](#disclaimer).

## What it does

- **Overview and Health check:** a score out of 100, what takes points off, and one **Ignite** that
  shows its list before it changes anything.
- **Clean up:** junk files from Windows, browsers and developer tools (each rule says its risk and what it
  never touches), what fills the disk, duplicate files, the traces Windows and Office keep, dead registry
  entries with a backup first, and files removed for good.
- **Speed:** what starts with Windows, optimizations you switch on and off one by one, power plans, the
  taskbar and Start menu, and the right-click menu.
- **Protect and repair:** Windows Security at a glance, with switches for what it can turn on; browser
  extensions; drivers and their backup; restore points; Windows' own repairs (system files, Windows
  Update, network, clock) and a WinGet repair; and Windows' own tools, from Device Manager to Sound, one
  click away.
- **Applications:** a catalog of 156 programs installed through WinGet from their makers' own packages,
  with ready-made sets (Fresh PC, Work from home, Student, Gaming, Creative and more); Windows features;
  program updates, one at a time or all at once; and uninstalls that find what a program leaves behind.
- **Automatic care and Activity:** cleaning on a schedule, and a record of every change FusionPC makes.

Every tool also works from the command line (`fusionpc-cli`), with `--dry-run` and `--json`.

<table>
  <tr>
    <td width="50%"><img src="docs/images/junk-files.png" alt="Junk files: each rule with its risk and size, selected or not"></td>
    <td width="50%"><img src="docs/images/security.png" alt="Security: Windows Defender and the other protections, each with its state"></td>
  </tr>
  <tr>
    <td align="center">Junk files: each rule with its risk and its size</td>
    <td align="center">Security: what protects this PC, at a glance</td>
  </tr>
  <tr>
    <td colspan="2"><img src="docs/images/catalog.png" alt="The Catalog: programs to install through WinGet, with their logos"></td>
  </tr>
  <tr>
    <td colspan="2" align="center">The Catalog: programs installed from their makers' own packages</td>
  </tr>
</table>

## Safe by design

- **It shows first.** Every clean, fix and change is listed before it happens; nothing changes until you
  agree.
- **A way back for every change.** Registry changes keep a backup, optimizations keep what they replaced,
  duplicates, old downloads and uninstall leftovers go to the Recycle Bin, and a restore point is made
  before risky steps.
- **Everything is written down.** The Activity page and Windows' own event log record each change.
- **Nothing leaves your PC.** No telemetry, no accounts. The only thing FusionPC asks the internet by itself
  is, once a day and only if you allow it, whether a newer FusionPC exists (`docs/privacy.md`).
- **Windows' own interfaces.** FusionPC never runs PowerShell or scripts. It calls Windows directly and
  starts only six of Windows' own programs, with fixed arguments (`docs/security.md`).

What each tool does, never does, and how to undo it is in `docs/guide.md` (also `fusionpc-cli guide`).

## Get it

Download the per-user MSI installer or the portable zip from the
[latest release](https://github.com/fusionpc/fusionpc/releases/latest). Or one line in PowerShell downloads
FusionPC, checks its SHA-256 against the release's `SHA256SUMS.txt`, unpacks it into
`%LOCALAPPDATA%\FusionPC\Portable` and starts it:

```powershell
irm https://github.com/fusionpc/fusionpc/releases/latest/download/fusionpc.ps1 | iex
```

Add `-Admin` to start it as administrator (`& ([scriptblock]::Create((irm <url>))) -Admin`). The launcher is
`installer/launch.ps1`; FusionPC itself never runs PowerShell. To start a package built locally:
`powershell -File installer/launch.ps1 -Zip dist/fusionpc-<version>-windows-x64.zip`.

Every release has the MSI and the zip for x64 and for Arm64, a checksum for every file and a build attestation
(`docs/release.md` says how to check them).

FusionPC needs nothing else installed: the app and the command line each stand alone.

Releases are not signed yet (see the [code signing policy](#code-signing-policy)), so Windows SmartScreen says
"Windows protected your PC" the first time FusionPC starts: choose **More info**, then **Run anyway**. On a PC
with **Smart App Control** on (Windows Security, App & browser control), Windows blocks unsigned programs
outright and offers no way to run them; FusionPC cannot run there until its releases are signed. Check a download against `SHA256SUMS.txt` or its
build attestation (`docs/release.md`). FusionPC tells you when a new version exists; you install it from its
release page.

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org). FusionPC has applied for it; until it is in place, releases are
not signed. Once they are, Windows shows **SignPath Foundation** as the publisher.

- **What is signed:** only files built by this repository's [release workflow](.github/workflows/release.yml)
  from its public source, on GitHub Actions: `fusionpc.exe`, `fusionpc-cli.exe` and the MSI. Nothing built on a
  person's computer is signed.
- **Team roles:**
  - Committers and reviewers: [fusion-pc-dev](https://github.com/fusion-pc-dev)
  - Approvers: [fusion-pc-dev](https://github.com/fusion-pc-dev)
- **Reviews:** every change reaches `main` through a pull request that must pass CI, automated review and
  static analysis; a change from anyone outside the team is reviewed by a team member before it is merged.
- **Approval:** every release is approved by hand before it is signed.
- **Accounts:** every team member uses two-factor authentication on GitHub and on SignPath.
- **Privacy:** this program will not transfer any information to other networked systems unless
  specifically requested by the user or the person installing or operating it. It asks the internet whether a
  newer version exists only when you check for updates (About, or the Updates tab in Applications), or once a
  day if you switch that on in About. See
  [`docs/privacy.md`](docs/privacy.md).

## Developing
```powershell
cargo xtask ci          # format, clippy, tests, layers, dependency policy, asset check (the gate before a commit)
cargo xtask guide       # regenerate docs/guide.md and docs/tweaks.md
cargo xtask cli-reference  # regenerate docs/cli.md from the real --help
cargo xtask notices     # regenerate docs/dependencies.md and THIRD-PARTY-LICENSES.txt (shipped crates and licences)
cargo xtask package     # release build + portable zip + SHA256SUMS in dist/ (--target aarch64-pc-windows-msvc for Arm64)
cargo xtask arm64       # check that everything builds for Windows on Arm
cargo xtask version     # the release version (`version set 0.2.0` changes it)
```
See `docs/development.md` and `docs/engineering.md`; `CONTRIBUTING.md` before a pull request, `SECURITY.md` to
report a security problem privately.

## Layout
- `config/cleanup.json`: allowlist of cleanup rules, validated by `config/cleanup.schema.json`.
- `config/tweaks.json`: the optimizations and their presets, with `config/tweaks.schema.json` (documented in `docs/tweaks.md`).
- `config/programs.json`: the programs the Catalog installs through WinGet.
- `crates/core`: scan, review and clean engine.
- `crates/cli`: the `fusionpc-cli` command line.
- `crates/win`: the few Win32 calls, the only crate allowed `unsafe`.
- `crates/app`: the desktop app (`fusionpc.exe`), an egui window with its text drawn by DirectWrite. Depends on core, never the reverse.
- `xtask`: the developer tasks above (`cargo xtask ...`).
- `installer`: the MSI source (`fusionpc.wxs`) and the one-line start (`launch.ps1`).
- `tools`: how the icon and the program logos are made.
- `docs/architecture.md`: how the crates fit; `docs/development.md`: building and testing.
- `docs/guide.md`: what each tool does, never does, and how to undo it (also `fusionpc-cli guide`).
- `docs/cli.md`: the command-line reference, generated from the real help.
- `THIRD-PARTY-NOTICES.md`; `THIRD-PARTY-LICENSES.txt`: the crates' licence texts (from `cargo xtask notices`; `licences/` keeps those a crate does not publish).
- `docs/privacy.md`, `docs/security.md`, `docs/release.md`, `docs/verification.md`, `docs/troubleshooting.md`, `docs/dependencies.md`.

## Build
Needs the Rust MSVC toolchain (Rust 1.95 or newer). Some machines also need the Visual Studio C++ Build Tools.

```powershell
cargo build
cargo test

cargo run -p fusionpc-cli -- scan                  # read-only report
cargo run -p fusionpc-cli -- clean --dry-run       # review what would be cleaned; deletes nothing
cargo run -p fusionpc-cli -- clean                 # review, then ask [y/N] (default No), then delete
cargo run -p fusionpc-cli -- clean --force         # no prompt (required outside a terminal)
cargo run -p fusionpc-cli -- clean --rule npm-cache --exclude D:\keep
cargo run -p fusionpc-cli -- clean --json          # JSON; a dry run unless --force is also given
cargo run -p fusionpc-cli -- doctor                # check FusionPC's own surroundings
cargo run -p fusionpc-cli -- --help                # every tool: space, duplicates, startup, registry, tweaks, schedule, ...
```

The desktop app:

```powershell
cargo run -p fusionpc-app                  # the app (target\debug\fusionpc.exe)
cargo build --release -p fusionpc-app
```

The C runtime is linked into both programs, so they need nothing else installed. Close the app before
building again, or the exe is locked.

`clean` always runs the cleaner in dry-run mode first, so the review shows what will really happen,
including what is held back and why (a program is running, a service must be stopped, a link in the
path, protected or excluded paths). Exit codes: 0 success, 1 an error or items that could not be
removed, 2 a refused request (for example deleting without a terminal or `--force`).

## Disclaimer

FusionPC is provided "as is", without warranty of any kind. It cleans files, removes programs and changes
Windows settings, services and the registry. It always shows what it will do before doing it, keeps a
backup or an undo record for each change and writes every change to an audit log, but it cannot rule out
every mistake on every PC.

You use FusionPC at your own risk. Its authors and contributors are not responsible for any lost data, damage
to your computer, lost time or money, or any other harm that comes from using it or from being unable to
use it. Back up what matters to you, and make a restore point before large changes.

This restates the warranty and liability clause of the MIT licence in plain words; the licence's own text
in `LICENSE` is the one that applies.

## Licence
MIT. See `LICENSE`.
