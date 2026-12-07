# Security notes

A self-review of the parts of FusionPC that can change a PC. It is not an independent audit; one should be
commissioned before a wide release.

## Trust boundaries
FusionPC runs with the rights of the person who starts it, and with administrator rights only when they choose
"Run as administrator". It installs no service and no driver. The only thing it can add to Windows besides
its own files is one scheduled task, `FusionPC\Care`, which the person creates from the Scheduled Care page
and can remove from the same page. It does not listen on the network.

## What can change the machine, and what stops it going wrong
| Capability | Where it lives | Guard |
| --- | --- | --- |
| Deleting files | `core/src/delete.rs`, called only by `clean.rs` | Clippy bans the standard remove functions everywhere else; catalog allowlist, protected paths, exclusions, no links, no cloud placeholders and a re-check right before deleting |
| Starting programs | `core/src/process.rs` | Clippy bans `Command::new` elsewhere; only six programs (`dism`, `sfc`, `chkdsk`, `defrag`, `netsh`, `w32tm`), resolved under `%SystemRoot%\System32` (never `PATH`); exact argument lists; `SystemRunner` re-checks on every call; tests only run it against a sandboxed `%SystemRoot%` |
| Stopping services | `core/src/builtin.rs` through the Service Control Manager (`win/src/services.rs`) | Only `wuauserv` and `bits` for the cleaner; restarted even on a crash. The repairs may also stop and start `cryptsvc` and start `w32time` (`repair.rs`, stop and start only) |
| Changing when a service starts | `core/src/background.rs`, `tuning.rs` through the Service Control Manager (`win/src/services.rs`: automatic, manual or delayed start) | Plain service names only; the code refuses Windows' own services, and the reviewed-list tool refuses anything not on its six-name list; the original start type is saved first and put back on request; nothing is stopped or removed |
| Scheduled tasks | `core/src/background.rs`, `schedule.rs` through Task Scheduler's COM interface (`win/src/tasks.rs`) | Third-party tasks only (never under `\Microsoft\`); the one task FusionPC creates is named `FusionPC\Care`, runs `fusionpc-cli.exe care`, and only that task can be registered, run or deleted |
| Removing Windows apps | `core/src/apps.rs` (Windows' package manager, `PackageManager.RemovePackageAsync(<full name>)` in `win/src/packages.rs`) | Package full names of letters, digits and `. _ - ~` only; never apps signed as part of Windows, libraries or the parts of Windows on the protected list; the current person's account only |
| Restore points | `core/src/restorepoints.rs` (System Restore's WMI class to list, `SRSetRestorePointW` to make one, `SRRemoveRestorePoint` to remove one) | Removal takes out the single oldest point by its number, never the last one |
| Repairs | `core/src/repair.rs` (`dism /Online /Cleanup-Image /RestoreHealth`, `sfc /scannow`, `netsh winsock reset`, `netsh int ip reset`, `w32tm /resync`, and stopping and starting services through the Service Control Manager) | Four fixed step lists, nothing else; refused without administrator rights; Windows Update's `SoftwareDistribution` and `catroot2` folders are renamed with a `.fusionpc-<time>` suffix, never deleted, and the services are started again if the rename fails |
| Power plans | `core/src/power.rs` through the power management API (`win/src/power.rs`: list, read the active plan, switch, copy the Ultimate Performance template) | Only plan ids; the plan must be in the PC's own list; the first plan is remembered for undo |
| Driver backup and restore | `core/src/driverbackup.rs` through SetupAPI (`win/src/drivers.rs`: copy a package from the driver store, install with `DiInstallDriverW`) | Plain local folders only, never Windows, Program Files or a drive root; Windows decides which packages fit |
| Software updates | `core/src/updater.rs` through WinGet's COM interface (`win/src/winget`: exact id, silent, as `winget upgrade --id ... --exact --silent` would) | One package id at a time, letters, digits and `. + - _`, starting with a letter or digit; WinGet does the download; no program started by FusionPC |
| Updates for everyone through Windows Installer | `core/src/msi_update.rs`, from an elevated FusionPC when WinGet at normal rights fails in a way only an administrator can get past (`win/src/msi.rs`: `MsiInstallProductW` with `ALLUSERS=1`; the package downloaded by WinGet's own `DownloadPackageAsync` at normal rights) | Only the version the person reviewed. The download is copied into a new `ProgramData\FusionPC-update-<n>` folder created with Windows-and-administrators-only permissions (never an existing folder), and held open so nothing can change or replace it; it must be a Windows Installer package whose `UpgradeCode` belongs to a product installed for everyone, whose `ProductVersion` is the reviewed version and newer than the installed one, validly signed by the same publisher (full certificate subject) as Windows Installer's own copy of the installed version in `C:\Windows\Installer`. An unsigned installed version, another signer or any failed check installs nothing and leaves the command to run as administrator. The elevated side deletes nothing in the person's folders; the helper clears its downloads at normal rights, through `delete.rs` |
| Installing programs | `core/src/install.rs` through WinGet's COM interface (`win/src/winget`: exact id, `winget` source, silent, package agreements accepted, as `winget install --id ... --exact --source winget --silent` would) | Only ids in the reviewed list `config/programs.json`; one program per call; never a download by FusionPC itself; no program started by FusionPC |
| Shredding and force delete | `core/src/files.rs` | Refuses drive roots, Windows, Program Files, user-folder roots, links, cloud-only files and anything excluded; deletion still goes through `delete.rs` |
| Registry writes | `win/src/registry.rs`, used by `regclean`, `history`, `tweaks`, `startup` | Each tool is limited to fixed keys, checks again before acting, saves a backup or undo record first and refuses if it cannot; top-level keys cannot be deleted |
| Recycle Bin and clipboard | `win/src/lib.rs` | Absolute paths only; failures are reported |
| Elevation | `win::relaunch_elevated` | Relaunches FusionPC itself through the normal Windows prompt, never another program |
| Starting an uninstaller | `core::uninstall::open_uninstaller` (`win::shell_open_process`, or `shell_open_process_as_admin`, the `runas` verb) | Runs the command the program registered, from a row the person clicked. For a program installed for everyone, from a FusionPC without administrator rights, through Windows' "Run as administrator", so Windows asks first (some uninstallers need the rights but do not ask, and end doing nothing); a declined prompt is a cancelled start. A file Windows cannot run is an error, never retried another way |
| Registering App Installer again (Repair WinGet) | `core/src/winget_repair.rs` through Windows' package manager (`PackageManager.RegisterPackageByFamilyNameAndOptionalPackagesAsync` in `win/src/packages.rs`) | Only `Microsoft.DesktopAppInstaller_8wekyb3d8bbwe`, from the copy already on the PC, for the account FusionPC runs as; refused when FusionPC runs as administrator; asks first on the command line |
| Reading which programs run from a folder (before an update) | `core/src/updater.rs` with `win::process_paths` (`QueryFullProcessImageNameW`) | Reads only; names the programs and starts nothing |
| Custom rules | `core/src/custom.rs` | Validated when written and when loaded; they become ordinary catalog rules with all the same checks |

## Files FusionPC reads from disk and how they are trusted
`config/cleanup.json` is embedded and validated by schema and code. `exclusions.json`, `custom-rules.json`,
`tweaks-undo.json` and registry backups are validated on load; a damaged file stops the tool that needs it and is
never overwritten. Language files only replace display text. Hostile-input tests cover the parsers.

## Known limits
- The six allowed Windows programs (`dism`, `sfc`, `chkdsk`, `defrag`, `netsh`, `w32tm`) are trusted to behave.
- Telling Windows' own services from others is done from where the program lives, which is a good guide but
  not a guarantee; the services and tasks FusionPC will change are therefore also limited to a reviewed list or
  to names outside Microsoft's folders.
- A person with administrator rights can edit the catalog and the files above; FusionPC protects against mistakes
  and damaged files, not against someone who already controls the PC.
- The cleanup rules are unverified on real installs until each is tested by hand (`docs/verification.md`).

## Reporting a problem
Open an issue with the Windows build, the processor and what happened. For anything that could harm a PC or
leak data, say so in the title and share details privately first.
