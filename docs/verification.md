# Verifying FusionPC by hand

Nothing in FusionPC counts as *verified* until a person has run it on a real PC and written the result down.
The automated tests prove the logic against fakes and scratch folders; they cannot prove that Windows, a
browser or an app behaves well after its cache is gone. This is the checklist for that.

## Set up

1. Use a **virtual machine or spare PC** with a snapshot you can roll back. Never the machine you rely on.
2. Install the programs the rules touch (browsers, Discord, Slack, Spotify, Steam, VS Code, JetBrains, Adobe,
   a Java app, npm/pip/cargo/yarn/go/gradle) and **use them** so they have real caches and history.
3. Run twice: once as a **standard user**, once as an **administrator** ("Run as administrator").
4. Take a screenshot or note of each app's state before (signed in? tabs open? settings?).
5. Use the app's review screen first. Only then clean. After cleaning, start every affected app.

A rule passes when: the review shows the right size, the clean frees about that much, the app starts and still has
its sign-in, settings, bookmarks, history and saved passwords (unless the rule says it removes them), and the
cache comes back by itself where the rule says `regenerates`. A rule fails if anything the person would miss is
gone. If it fails, fix the rule and record why here.

When a rule passes on Windows 10 and Windows 11 (and Arm64 for Arm rules), set `"verified": true` in
`config/cleanup.json` **and** update the test `every_shipped_rule_is_unverified_until_tested_by_hand` in
`crates/core/tests/catalog_file.rs` in the same commit, with the table below filled in.

## Cleaning rules

Columns: *Before* (size in the review), *After* (the app still works, y/n), *Windows* (10 / 11 / Arm64 tested).

| Rule | Risk | Needs | Targets | Before | After | Windows |
| --- | --- | --- | --- | --- | --- | --- |
| `user-temp` | safe | - | `%TEMP%\**` | | | |
| `windows-temp` | safe | administrator | `%SystemRoot%\Temp\**` | | | |
| `user-crash-dumps` | safe | - | `%LOCALAPPDATA%\CrashDumps\**` | | | |
| `system-minidumps` | low | administrator | `%SystemRoot%\Minidump\**` | | | |
| `system-memory-dump` | low | administrator | `%SystemRoot%\MEMORY.DMP` | | | |
| `wer-user-reports` | safe | - | `%LOCALAPPDATA%\Microsoft\Windows\WER\**` | | | |
| `wer-system-reports` | safe | administrator | `%ProgramData%\Microsoft\Windows\WER\**` | | | |
| `cbs-logs` | safe | administrator | `%SystemRoot%\Logs\CBS\*.log`<br>`%SystemRoot%\Logs\CBS\*.cab` | | | |
| `thumbnail-cache` | low | close explorer.exe | `%LOCALAPPDATA%\Microsoft\Windows\Explorer\thumbcache_*.db` | | | |
| `icon-cache` | low | close explorer.exe | `%LOCALAPPDATA%\IconCache.db`<br>`%LOCALAPPDATA%\Microsoft\Windows\Explorer\iconcache_*.db` | | | |
| `inet-cache` | safe | - | `%LOCALAPPDATA%\Microsoft\Windows\INetCache\**` | | | |
| `d3d-shader-cache` | low | - | `%LOCALAPPDATA%\D3DSCache\**` | | | |
| `nvidia-shader-cache` | low | - | `%LOCALAPPDATA%\NVIDIA\DXCache\**`<br>`%LOCALAPPDATA%\NVIDIA\GLCache\**` | | | |
| `amd-shader-cache` | low | - | `%LOCALAPPDATA%\AMD\DxCache\**`<br>`%LOCALAPPDATA%\AMD\GLCache\**` | | | |
| `windows-update-download` | low | administrator, stops wuauserv, bits | `%SystemRoot%\SoftwareDistribution\Download\**` | | | |
| `delivery-optimization-cache` | safe | administrator | `fusionpc disk-cleanup Delivery Optimization Files` | | | |
| `component-store-cleanup` | low | administrator | `dism.exe /Online /Cleanup-Image /StartComponentCleanup` | | | |
| `previous-windows` | high | administrator | `fusionpc disk-cleanup Previous Installations` | | | |
| `recycle-bin` | medium | - | Recycle Bin | | | |
| `prefetch` | low | administrator | `%SystemRoot%\Prefetch\*.pf` | | | |
| `chrome-cache` | low | close chrome.exe | `%LOCALAPPDATA%\Google\Chrome\User Data\*\Cache\**`<br>`%LOCALAPPDATA%\Google\Chrome\User Data\*\Code Cache\**`<br>`%LOCALAPPDATA%\Google\Chrome\User Data\*\GPUCache\**` | | | |
| `edge-cache` | low | close msedge.exe | `%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Cache\**`<br>`%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Code Cache\**`<br>`%LOCALAPPDATA%\Microsoft\Edge\User Data\*\GPUCache\**` | | | |
| `brave-cache` | low | close brave.exe | `%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Cache\**`<br>`%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Code Cache\**`<br>`%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\GPUCache\**` | | | |
| `firefox-cache` | low | close firefox.exe | `%LOCALAPPDATA%\Mozilla\Firefox\Profiles\*\cache2\**` | | | |
| `vscode-cache` | low | close Code.exe | `%APPDATA%\Code\Cache\**`<br>`%APPDATA%\Code\CachedData\**`<br>`%APPDATA%\Code\Code Cache\**`<br>`%APPDATA%\Code\GPUCache\**` | | | |
| `discord-cache` | low | close Discord.exe | `%APPDATA%\discord\Cache\**`<br>`%APPDATA%\discord\Code Cache\**`<br>`%APPDATA%\discord\GPUCache\**` | | | |
| `npm-cache` | low | - | `%LOCALAPPDATA%\npm-cache\**` | | | |
| `pip-cache` | low | - | `%LOCALAPPDATA%\pip\Cache\**` | | | |
| `nuget-http-cache` | low | - | `%LOCALAPPDATA%\NuGet\v3-cache\**` | | | |
| `cargo-registry-cache` | low | - | `%USERPROFILE%\.cargo\registry\cache\**` | | | |
| `hibernation-file` | medium | administrator | `fusionpc hibernate off` | | | |
| `opera-cache` | low | close opera.exe | `%LOCALAPPDATA%\Opera Software\Opera Stable\Cache\**`<br>`%LOCALAPPDATA%\Opera Software\Opera Stable\Code Cache\**`<br>`%LOCALAPPDATA%\Opera Software\Opera Stable\GPUCache\**` | | | |
| `opera-gx-cache` | low | close opera.exe | `%LOCALAPPDATA%\Opera Software\Opera GX Stable\Cache\**`<br>`%LOCALAPPDATA%\Opera Software\Opera GX Stable\Code Cache\**`<br>`%LOCALAPPDATA%\Opera Software\Opera GX Stable\GPUCache\**` | | | |
| `vivaldi-cache` | low | close vivaldi.exe | `%LOCALAPPDATA%\Vivaldi\User Data\*\Cache\**`<br>`%LOCALAPPDATA%\Vivaldi\User Data\*\Code Cache\**`<br>`%LOCALAPPDATA%\Vivaldi\User Data\*\GPUCache\**` | | | |
| `browser-crash-reports` | safe | - | `%LOCALAPPDATA%\Google\Chrome\User Data\Crashpad\reports\**`<br>`%LOCALAPPDATA%\Microsoft\Edge\User Data\Crashpad\reports\**`<br>`%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\Crashpad\reports\**` | | | |
| `recent-documents` | low | - | `%APPDATA%\Microsoft\Windows\Recent\*.lnk` | | | |
| `jump-lists` | low | - | `%APPDATA%\Microsoft\Windows\Recent\AutomaticDestinations\*`<br>`%APPDATA%\Microsoft\Windows\Recent\CustomDestinations\*` | | | |
| `windows-update-logs` | safe | administrator | `%SystemRoot%\Logs\WindowsUpdate\**` | | | |
| `dism-logs` | safe | administrator | `%SystemRoot%\Logs\DISM\*.log` | | | |
| `live-kernel-reports` | low | administrator | `%SystemRoot%\LiveKernelReports\**` | | | |
| `store-cache` | low | close WinStore.App.exe | `%LOCALAPPDATA%\Packages\Microsoft.WindowsStore_8wekyb3d8bbwe\LocalCache\**` | | | |
| `onedrive-logs` | safe | - | `%LOCALAPPDATA%\Microsoft\OneDrive\logs\**` | | | |
| `teams-cache` | low | close Teams.exe | `%APPDATA%\Microsoft\Teams\Cache\**`<br>`%APPDATA%\Microsoft\Teams\Code Cache\**`<br>`%APPDATA%\Microsoft\Teams\GPUCache\**`<br>`%APPDATA%\Microsoft\Teams\blob_storage\**`<br>`%APPDATA%\Microsoft\Teams\tmp\**` | | | |
| `slack-cache` | low | close slack.exe | `%APPDATA%\Slack\Cache\**`<br>`%APPDATA%\Slack\Code Cache\**`<br>`%APPDATA%\Slack\GPUCache\**`<br>`%APPDATA%\Slack\Service Worker\CacheStorage\**` | | | |
| `zoom-logs` | safe | close Zoom.exe | `%APPDATA%\Zoom\logs\**` | | | |
| `spotify-cache` | low | close Spotify.exe | `%LOCALAPPDATA%\Spotify\Data\**` | | | |
| `steam-web-cache` | low | close steam.exe | `%LOCALAPPDATA%\Steam\htmlcache\**` | | | |
| `epic-launcher-cache` | low | close EpicGamesLauncher.exe | `%LOCALAPPDATA%\EpicGamesLauncher\Saved\webcache*\**`<br>`%LOCALAPPDATA%\EpicGamesLauncher\Saved\Logs\**` | | | |
| `adobe-media-cache` | low | close Adobe Premiere Pro.exe, AfterFX.exe, Adobe Media Encoder.exe | `%LOCALAPPDATA%\Adobe\Common\Media Cache Files\**`<br>`%APPDATA%\Adobe\Common\Media Cache\**`<br>`%APPDATA%\Adobe\Common\Peak Files\**` | | | |
| `java-cache` | low | - | `%USERPROFILE%\AppData\LocalLow\Sun\Java\Deployment\cache\**` | | | |
| `yarn-cache` | low | - | `%LOCALAPPDATA%\Yarn\Cache\**` | | | |
| `go-build-cache` | low | - | `%LOCALAPPDATA%\go-build\**` | | | |
| `composer-cache` | low | - | `%LOCALAPPDATA%\Composer\cache\**` | | | |
| `gradle-caches` | low | close java.exe | `%USERPROFILE%\.gradle\caches\**` | | | |
| `visual-studio-cache` | low | close devenv.exe | `%LOCALAPPDATA%\Microsoft\VisualStudio\*\ComponentModelCache\**`<br>`%LOCALAPPDATA%\Microsoft\VisualStudio\*\Designer\ShadowCache\**` | | | |
| `jetbrains-caches` | low | close idea64.exe, pycharm64.exe, webstorm64.exe, rider64.exe, clion64.exe, goland64.exe, studio64.exe | `%LOCALAPPDATA%\JetBrains\*\caches\**` | | | |
| `dns-cache` | safe | administrator | `fusionpc flush-dns` | | | |
| `chrome-history` | medium | close chrome.exe | `%LOCALAPPDATA%\Google\Chrome\User Data\*\History*`<br>`%LOCALAPPDATA%\Google\Chrome\User Data\*\Top Sites*`<br>`%LOCALAPPDATA%\Google\Chrome\User Data\*\Visited Links` | | | |
| `chrome-cookies` | medium | close chrome.exe | `%LOCALAPPDATA%\Google\Chrome\User Data\*\Network\Cookies*`<br>`%LOCALAPPDATA%\Google\Chrome\User Data\*\Cookies*` | | | |
| `chrome-sessions` | medium | close chrome.exe | `%LOCALAPPDATA%\Google\Chrome\User Data\*\Sessions\**`<br>`%LOCALAPPDATA%\Google\Chrome\User Data\*\Current Session`<br>`%LOCALAPPDATA%\Google\Chrome\User Data\*\Current Tabs`<br>`%LOCALAPPDATA%\Google\Chrome\User Data\*\Last Session`<br>`%LOCALAPPDATA%\Google\Chrome\User Data\*\Last Tabs` | | | |
| `edge-history` | medium | close msedge.exe | `%LOCALAPPDATA%\Microsoft\Edge\User Data\*\History*`<br>`%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Top Sites*`<br>`%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Visited Links` | | | |
| `edge-cookies` | medium | close msedge.exe | `%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Network\Cookies*`<br>`%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Cookies*` | | | |
| `edge-sessions` | medium | close msedge.exe | `%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Sessions\**`<br>`%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Current Session`<br>`%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Current Tabs`<br>`%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Last Session`<br>`%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Last Tabs` | | | |
| `brave-history` | medium | close brave.exe | `%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\History*`<br>`%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Top Sites*`<br>`%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Visited Links` | | | |
| `brave-cookies` | medium | close brave.exe | `%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Network\Cookies*`<br>`%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Cookies*` | | | |
| `brave-sessions` | medium | close brave.exe | `%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Sessions\**`<br>`%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Current Session`<br>`%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Current Tabs`<br>`%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Last Session`<br>`%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Last Tabs` | | | |
| `xta-cache` | low | administrator, only arm64 | `%SystemRoot%\XtaCache\**` | | | |
| `rust-build-folders` | medium | - | `target` folders under `%USERPROFILE%` with `Cargo.toml` beside and `CACHEDIR.TAG` or `.rustc_info.json` inside (not built for 30 days; never in hidden folders, AppData or a program's folder) | | | |
| `node-modules-folders` | medium | - | `node_modules` folders under `%USERPROFILE%` with a lock file beside (not installed into for 30 days; never in hidden folders, AppData or a program's folder) | | | |
| `old-downloads` | medium | - | `%USERPROFILE%\Downloads\*` (older than a year, installers excluded; Recycle Bin) | | | |
| `old-installers` | medium | - | `%USERPROFILE%\Downloads\*.exe`, `*.msi`, `*.msix` (older than 90 days; Recycle Bin) | | | |

## Command rules

- [ ] `component-store-cleanup`: `DISM /AnalyzeComponentStore` before, `/StartComponentCleanup` after; Windows Update still works; the restore point exists
- [ ] `previous-windows`: needs a PC that was upgraded (has `C:\Windows.old`); the Disk Cleanup registry value `StateFlags0065` is gone afterwards
  - and one whose Windows.old Windows' cleanup does not list (Settings > Storage > Temporary files > Cleanup system files): FusionPC removes it itself; `C:\Windows.old` is gone and nothing outside it changed (take a VM snapshot first)
- [ ] `hibernation-file`: `powercfg /a` before and after; `hiberfil.sys` is gone; turning it back on works (`powercfg /hibernate on`)
- [ ] `delivery-optimization-cache`: Settings, Delivery Optimization shows the cache emptied
- [ ] `dns-cache`: `ipconfig /displaydns` before and after
- [ ] `recycle-bin`: files in the bin are gone, the bin icon shows empty
- [ ] `windows-update-download`: `wuauserv` and `bits` were running before, stopped during, running after (check with `sc query`); a pending update still installs
- [ ] A medium-risk command with System Protection **off**: the run says why it did not run
- [ ] A command run as a standard user: refused with "needs administrator", nothing started
- [ ] Cancel (Ctrl+C) between two command rules: the second does not run

## Tools

| Tool | Check | Result |
| --- | --- | --- |
| Space | Totals match Explorer's folder properties within a few percent; junctions are not followed; a folder you cannot read is reported | |
| Duplicates | Copy a few big files, find them, keep one, remove the others; they are in the Recycle Bin and restore; a file changed after the search is refused | |
| Startup | Switch an item off; Task Manager, Startup apps shows it Disabled; sign out and in, it did not start; switch on, it starts; an all-users item as standard user says it needs administrator | |
| Applications, Installed | Uninstall a small program from the list; its own uninstaller opens; leftover folders appear afterwards; nothing outside the named folders is offered | |
| Registry | On a PC with real leftovers: scan, fix, the entries are gone, the program list and Run dialog still work; Restore puts them back exactly (compare a `reg export` before and after) | |
| Disk | On an SSD, Optimize reports a retrim; on a hard disk, Analyze then Optimize; as standard user it says it needs administrator | |
| Wipe free space | On a spare drive only: it runs, files are untouched, a recovery tool finds nothing in the free space | |
| Drivers | The list matches Device Manager; Windows' own drivers are not called old; an old third-party driver is | |
| Health Check | Each finding is true on a PC arranged to have it (restart pending, nearly full drive, 20 startup items, old Downloads) | |
| Optimizations | For each: switch on, see the effect, switch off, the setting is back exactly (compare a `reg export` of the key); on Windows 10 the Windows 11-only ones are hidden | |
| Exclusions | An excluded folder is skipped by scan, clean, Duplicates and Space; a damaged `exclusions.json` stops everything with a clear message | |
| Files | Force delete of a file a program holds open names the program, and removal at restart works as administrator; the shredder removes a test file and refuses Windows, a drive root and your user folder | |
| Restore points | A restore point is made (once a day); removing the oldest changes the count | |
| Windows Apps | Remove an app on a spare account (it disappears for that account, comes back from the Store); protected apps have no button | |
| Background Tasks | Switch a third-party task off and on and compare with Task Scheduler; defer a listed service and compare with Services (it still starts when needed); put it back | |
| Software Updates | With winget installed the list matches `winget upgrade`; Update updates one program only | |
| Power plan | Switching shows in Control Panel; Put back restores the first plan | |
| Drivers backup | Backup fills the folder with `oem*.inf` packages; Restore on a spare machine reinstalls them | |
| Scheduled Care | The task `FusionPC\Care` appears in Task Scheduler, runs `fusionpc-cli.exe care` at the time, and the run shows in Cleaning History; Remove deletes it | |
| Start-up time | The last start time agrees with Task Manager's Startup impact / Windows event 100 | |
| Browser Extensions | The list matches each browser's own extensions page, including disabled ones | |
| Health Check (security) | Windows Security off, firewall off and a failing disk are each reported when arranged | |

## The app

Go in order: each group changes a little more than the one before. Run FusionPC as administrator unless a step says otherwise
(Overview, then **Run as administrator**). Make a restore point first (step 3.1). Mark the box when a step passes;
when one fails, write what you saw next to it and stop that group.

### 1. Only reads (nothing on the PC changes)

- [x] 1.1 **Overview, Start time** (as administrator): the bar chart shows the last starts with seconds above each bar.
- [x] 1.2 **Disk, Check for errors** on C: (Analyze is now part of Optimize) — the result card says "No problems
  found at <time>" and Details shows Windows' last lines.
- [x] 1.3 **Restore points** (as administrator): the list shows your restore points, newest first, with their age.
- [x] 1.4 **Overview, Health check card** (at the bottom, **Show** opens it): every button on it and on Recommended's Health check rows
  goes to the right page or Windows setting; Show and Hide open and close each area's fine checks.
- [x] 1.5 **Menu**: clicking Clean up, Speed and Protect and repair opens and closes them without changing the page.

- [x] 1.6 **Overview** (the installed MSI copy): the score, the cards and the Health check card's This PC lines match
  this PC.
- [x] 1.7 **Activity**: dates and times are in local time (WinGet updates run at 21:25-21:30 show as such).
- [x] 1.8 **Security**: every row matches Windows' own settings (Defender and its protections, the firewall's three
  profiles, SmartScreen, Smart App Control, AutoPlay, Remote Desktop, DNS, the hosts file, Secure Boot, LSA
  protection, the driver blocklist, TPM, memory integrity, BitLocker, the account, UAC); the quick scan's duration
  is Defender's own record.
- [x] 1.9 **Applications, Catalog and Windows features**: every catalog program with a published logo shows it; the
  ten Windows features match Windows' list; a cut-off description is whole in the row's tooltip.
- [x] 1.10 **About, Report a problem**: the dialog opens and shows the whole report; Cancel sends nothing.
- [x] 1.11 **Narrow window**: drag the window narrower than about 860 points. Expect the menu to fold into a strip with
  Back and the menu button; the menu button opens the menu over the page, and Esc, a click outside or choosing a page
  closes it. Widen again: the full menu is back. The Overview's reactor stays beside its readings at every width,
  down to the smallest window, and shrinks and grows smoothly as you drag.
- [x] 1.15 **Remove for good, Browse**: Browse file, then Browse folder. Expect Windows' own picker over FusionPC,
  showing hidden files; the path chosen fills the box and nothing is removed. Cancel leaves the box as it was. The
  same on Space (Browse looks at the folder chosen), Duplicates (fills the box for Add) and Exclusions (Browse
  folder and Browse file fill the box for Add).
- [x] 1.12 **Find on the page**: on Startup apps press Ctrl+F, type "maps". Expect "Downloaded Maps Manager · on this
  page" first; choosing it shows the row. From the Overview, the same search finds it as "· Startup", once, never
  "on this page".
- [x] 1.13 **Tables**: Applications' Installed and Updates tabs, Registry and Activity. On Installed apps each
  heading sorts (again reverses); the other tables' headings are plain and do not sort. A narrow window drops the
  right-hand columns and keeps the name readable; the heading's box selects all. Installed apps, Last used: as
  administrator most programs have a date; without, and with "Do not track the apps you open" on, a line above the
  table says why most say No record.
- [x] 1.14 **Overview, Updates dialog**: Open on Recommended's "Update apps" (the Up to date card opens a more urgent update first). Expect "Update apps?" listing each app with its
  versions, all selected, and Update, Open Updates and Cancel. Open Updates opens the page; Cancel changes nothing.

### 2. Small changes you can undo at once

- [x] 2.1 **Install programs**: select **7-Zip** only, Install selected, check the review shows one winget command, Yes.
  Expect "Installed 7-Zip", the row says "Installed by FusionPC", and `fusionpc-cli install recorded` lists a `7-Zip`
  folder and Start menu shortcut. *Undo:* step 2.2.
- [x] 2.2 **Programs, uninstall 7-Zip**: its own uninstaller opens; after it, the review lists anything still there
  with "Created when FusionPC installed it". Remove selected. Expect nothing named 7-Zip left in Program Files or the
  Start menu, and `fusionpc-cli install recorded` no longer lists it. *Undo:* reinstall from step 2.1.
- [x] 2.3 **Windows apps**: select **Microsoft News** (or Weather, whichever the PC has), Remove selected, Yes. Expect
  "Removed 1 app" and the app gone from the Start menu. *Undo:* install it from the Microsoft Store.
- [x] 2.4 **Space**: put a large test file in Downloads, find it under Largest files, Recycle, Yes. Expect it in the
  Recycle Bin. *Undo:* restore it from the Recycle Bin.
- [x] 2.5 **Duplicates**: copy one file twice into a test folder, add the folder, Search, Remove extra copies, Yes.
  Expect one copy left and the others in the Recycle Bin. *Undo:* restore them.
- [x] 2.6 **Software updates**: Update one small program (Git or Windows Terminal). Expect "Updated ..." and it leaves
  the list. *Undo:* none needed.
- [ ] 2.7 **Registry** (as a standard user is enough): select one of your own entries, Remove selected, Yes; then
  **Put back** on the new backup. Expect the entry gone, then back. *Undo:* Put back.
- [ ] 2.8 **Activity**: expect today's cleans and changes, newest first, with a failure shown in amber. Export: expect a
  `FusionPC activity <date>.csv` in Documents that opens in Excel. Clear the cleaning history, Yes: expect the cleans gone
  (the audit lines stay) and the Overview's line about the last clean to say it has not cleaned yet. *Undo:* none (the
  history starts again with the next clean).

- [ ] 2.9 **Background tasks** (as administrator): **Let it wait** on SysMain, then **Put back**. Expect "Already waits" in between, and Services showing SysMain as Automatic again after. *Undo:* Put back.
- [x] 2.11 **Closing while busy**: start something that takes a while (Update one app, or Install one), then close the
  window. Expect "Close FusionPC?" naming what runs, with Cancel as the default: Cancel keeps it running, and closing
  again after it finished closes at once. *Undo:* none needed.
- [x] 2.10 **Overview, Save report** (in the Health check card, once shown): expect "Saved ..." with Show in folder, and a
  Markdown file in Documents that matches `fusionpc-cli health --drivers --security --export`. With Controlled folder access on in
  Windows Security (FusionPC not allowed), the file goes to Downloads instead. *Undo:* delete the file.
- [x] 2.15 **The leftover review after an uninstall** (a small program installed from the Catalog, such as
  7-Zip, then once more as administrator): Programs, Installed, Uninstall, follow its uninstaller. Expect "What
  7-Zip left behind" with a box per folder, registry entry and extension entry, the sure ones selected, or "Nothing
  was left behind" under the list. As a standard user, what is in Program Files is not offered: a warning gives the
  `fusionpc-cli leftovers … --remove` command and Copy command. Remove selected: folders in the Recycle Bin,
  registry entries in Registry, Restore. *Undo:* restore from the Recycle Bin and Registry, Restore; put extension
  entries back on Browser extensions.
- [ ] 2.14 **An update that must remove the old version as administrator** (Rust 1.99 to 1.100 on the owner's
  PC): Programs, Updates, select Rust, Update. Expect "Windows could not remove the version already installed…"
  with the command, and a Copy command button. Copy it and paste it into a terminal opened as administrator.
  Expect the update to work there. *Undo:* none needed; the old version stays when it fails.
- [x] 2.13 **Browser extensions, Added by other programs** (as administrator for entries for every account): Remove
  an entry, Remove in the question. Expect it under Removed entries; then Put back. Expect it listed again. If the
  extension also shows in edge://extensions, remove it there too and restart Edge: it stays gone.
  *Undo:* Put back.
- [x] 2.12 **Startup apps, Remove**: on an app of your own you do not need at start, Remove, then Remove in the
  question. Expect it gone from the list and listed under "Removed from startup"; then Put back. Expect it back,
  switched on or off as it was. *Undo:* Put back.

### 3. Changes to Windows itself

- [ ] 3.1 **Restore points, Make a restore point**: the list shows a new "FusionPC" point (or says one was made today).
- [ ] 3.2 **Overview, Ignite**: the
  review lists the cleanup and startup apps it will change; Ignite. Expect the junk size under "What fills the system drive" to drop and
  those startup apps Off. A Recommended row's Ignite button lists only that row's steps, already selected. Then the
  **Last ignition** card: what it did, and Before and After for free space, apps starting with Windows and the score
  (Start time says "After the next restart"). **Put back**, Yes: expect each startup app, the power plan and the
  services back, "put back" in the card's title, and `fusionpc-cli ignite --last` saying the same. After the next
  restart, the card's Start time has its After. *Undo:* Put back.
- [ ] 3.2b **Overview, Ignite, the hibernation file** (a desktop whose system drive is an SSD with less than 15% free,
  FusionPC as administrator, Hibernation file On on the Space page): the review offers "Switch off the hibernation
  file to free … on C: (this PC has no battery …)", already selected. Ignite. Expect the Space page's Hibernation file
  Off and that much more free on C:. On a laptop, a hard disk, or a drive with room, expect no such step. *Undo:*
  Last ignition, Put back (expect the file On again), or the Space page's switch.
- [ ] 3.3 **Automatic care**: Turn on, then Run now. Expect the task `FusionPC\Care` in Task Scheduler and a run in
  Activity. Then Turn off, Yes. Expect the task gone.
- [ ] 3.4 **Drivers, Back up drivers** to the suggested folder. Expect "Backed up N driver packages" and `oem*.inf`
  files in that folder. (Do not Restore unless on a spare PC.)
- [ ] 3.5 **Disk, Optimize** on C:. Expect "C:\ optimized" and "optimized today" on the drive.
- [ ] 3.6 **Repair, Set the clock right**. Expect "done". The other three repairs only on a spare PC: Windows files
  (long), Windows Update (renames its folders to `.fusionpc-<time>`), network (needs a restart).
- [ ] 3.7 **Restore points, Remove** on a row other than the newest, Yes. Expect that point gone and the newest still there.
- [ ] 3.8 **Overview, Security dialog** (as administrator): the Security card. Expect "Protect this PC?" with a restore
  point first, each protection that is off and FusionPC can switch on (selected), Defender's definitions and quick
  scan (cleared); no memory integrity. Select one protection only, Go ahead. Expect the Just done card to say how each
  went, and the Security page to agree. *Undo:* switch it back on the Security page.

### 4. Only on a spare PC or virtual machine

- [ ] 4.1 **Disk, Wipe free space** on a spare drive (the drive Windows runs from asks for an extra check box).
- [ ] 4.2 **Drivers, Restore from this folder**, Yes.
- [ ] 4.3 **Install programs, Gaming** set on a PC that has none of its nine programs: nine installs one after
  another with "Installing X (2 of 9)". With some already there, the set selects only the rest, and the count
  is theirs.
- [ ] 4.4 **Catalog, Install again** on a program that no longer starts (an Electron app missing a file): expect
  it to start again from Open.

### 5. New in 0.2.0

- [ ] 5.1 **Updates, Update all** (standard user): one question naming each program with its versions and catalog,
  then a result line for each; Microsoft Store apps left out.
- [ ] 5.2 **Updates as administrator, a program installed for everyone** that WinGet fails on (a signed MSI):
  expect it updated for everyone, or the command to copy with the reason on the next line.
- [ ] 5.3 **Updates, a program in use** (Git, with a Git Bash window open): expect "Git is in use by bash.exe…" and
  no installer started.
- [ ] 5.4 **Repair WinGet** (Catalog or Updates, when WinGet is missing or does not answer; `fusionpc-cli repair
  winget`), from FusionPC run **without** administrator rights: expect "App Installer is registered again, and
  WinGet answers." Then, as administrator: expect it refused, saying to repair it without administrator rights.
- [ ] 5.5 **Catalog, Open** on a Windows app (Slack or Teams from the Store), also from FusionPC run as
  administrator: the app starts as you.
- [ ] 5.6 **Catalog sets**: each of the nine selects its programs not already on the PC; nothing installs until
  Install.
- [ ] 5.7 **Repair, Windows' own tools**: each Open opens its panel (Computer Management, Sound, Power Options,
  Firewall, Date and Time, Region, Mouse, Security and Maintenance among them).
- [ ] 5.8 **Optimizations**: Battery percentage, Keep the classic Outlook, Brave without Rewards, Wallet, VPN or
  Leo: on, then off; the registry is as before.
- [ ] 5.9 **Uninstall a program installed for everyone without administrator rights** (Zotero): Windows asks
  first, and the program is removed.
- [ ] 5.10 **The taskbar icon as administrator**: FusionPC's icon, not a blank window.

### 6. New in 0.3.0

- [ ] 6.1 **Bundles, Details** on each bundle: a box per optimization, selected when it is on. Select one that is
  off and Save changes: the line above the bundles says "1 switched on" and the row's count goes up by one.
  Then clear the same box and Save changes: "1 switched off", and the count is back. Windows defaults' Details
  only counts what is on.
Before 6.2 and 6.3, note which of the optimizations to be checked are already on (Optimizations page), and start
with them off: switching on one that is already on does nothing, and switching it off then puts back what an
earlier switch saved, not how it was at the start of the check. Switch back on at the end what was on before.

- [ ] 6.2 **Bundles, Gaming**, with its four optimizations off: Apply, then Undo; the registry is as before.
- [ ] 6.3 **The new optimizations**, each starting off (the ads and suggestions, privacy, Windows AI, taskbar,
  File Explorer, printer, controller and Updates ones in `CHANGELOG.md`): each on, its effect seen where Windows
  shows it, then off; the registry is as before. Taskbar opens the last window needs a sign-out.
- [ ] 6.4 **Remove Recall** (as administrator) on a Copilot+ PC: after a restart Recall is gone and cannot be
  switched on; off allows it again (Windows may need to install it from Settings, System, Optional features).
- [ ] 6.5 **Space, iPhone and iPad backups** with a real backup from Apple Devices or iTunes: the device, the day
  and the size are right; Open shows the folder.
- [ ] 6.6 **Registry, folders on the PATH that no longer exist**: a made-up missing folder is found and removed;
  Restore puts it back in its place.
- [ ] 6.7 **Safer DNS, Test speed** (`fusionpc-cli dns speed`): a time for each resolver and for the current one;
  nothing changes.
- [ ] 6.8 **Defender, Stop** during a scan: the button does not move when it changes to Stopping.

### 7. New in 0.4.0

- [ ] 7.1 **Overview**, as a standard user and as administrator (the start-time bars): the cards, Health check and
  Last ignition open and close, and nothing is cut off. Look at it again during and after an Ignite (3.2).
- [ ] 7.2 **The new icon** in the title bar, on the taskbar and in the Start menu, also when run as administrator.
- [ ] 7.3 **Optimizations, Settings file**: Save, switch two optimizations off, Load the file: the review names those
  two, and they are on again. Add an unknown name to a copy of the file: the review lists it as left alone.
- [ ] 7.4 **The two privacy optimizations** (automatic sign-in after an update restart, clipboard sharing between
  devices): while on, Windows Settings shows its own switch greyed out; off gives it back. Check clipboard sharing
  on Pro, Education or Enterprise: Home may ignore it and leave its switch usable.
- [ ] 7.5 **Recycle Bin in the side pane**: it shows in File Explorer with its name and icon; off removes it.
- [ ] 7.6 **File Explorer not preloaded** (as administrator), on a PC where Windows preloads File Explorer: after
  signing in again no File Explorer window waits in the background; off, and signing in
  once more, brings it back.
- [ ] 7.7 **Repair Windows files** on a PC where DISM needs a restart: it says it is halfway and Activity shows it
  waiting for a restart; after the restart, a second run does the file check (SFC) and finishes.
- [ ] 7.8 **Junk files** with Controlled folder access on: no notice when the scan finds nothing in a guarded folder.

## Platform

- [ ] Windows 10 22H2, Windows 11 24H2 and 25H2, standard user and administrator
- [ ] Arm64 Windows 11 (native build), and the x64 build running emulated on Arm64 (Health Check must say it is emulated)
- [ ] 100%, 125%, 150% and 200% display scaling; light, dark and high-contrast themes
- [ ] Keyboard only; a screen reader reads every control and result
- [ ] A drive with a path over 260 characters, a non-ASCII user name, a OneDrive placeholder, a junction

## Recording results

Write the result in the pull request that changes the rule or tool, with the Windows build, the processor and
the account type. A failure is filed as an issue before it is fixed.
