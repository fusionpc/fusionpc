# fusionpc-win

The Win32 calls FusionPC needs, each behind a small safe function. This is the only crate in the workspace that
may contain `unsafe`; everything else has `unsafe_code = "forbid"`.

## Rules here

- **One safe function per call**, with a doc comment saying what it does and when it fails. Callers never see a
  raw handle or pointer.
- **Every `unsafe` block has a `// SAFETY:` comment** naming the invariant it relies on (the buffer's size, the
  handle's owner, who frees what).
- **No policy.** This crate does what it is asked; what may be changed, and the undo and audit, are decided in
  `fusionpc-core`.
- **Direct API calls, no programs.** No PowerShell, no helper programs (`CONTRIBUTING.md` §2).

## Where things are

| Module | What |
|---|---|
| `lib.rs` | Elevation, the Recycle Bin, shell open, single instance, processor architecture, small helpers |
| `registry`, `services`, `tasks`, `power`, `dns`, `security`, `features` | Registry, service manager, Task Scheduler COM, power plans, DNS, Windows Security, Windows features (DISM API) |
| `volume`, `drivers`, `diskcleanup`, `eventlog`, `monitor`, `system` | Drives (IOCTLs), drivers (SetupAPI), Disk Cleanup handlers, the event log, readings, system facts |
| `packages`, `winget/` | Store apps (PackageManager) and Windows Package Manager (COM, bindings from its metadata) |
| `wmi`, `net`, `automation`, `icon`, `text`, `unelevated` | WMI queries, WinHTTP with SHA-256 and Authenticode, UI Automation, icons, wide strings, starting a program without administrator rights |

`cargo test -p fusionpc-win` runs the read-only tests; nothing here changes the PC from a test.
