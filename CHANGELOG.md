# Changelog

What changed in each FusionPC release, in plain words. Each pull request adds its line under
**Unreleased**; on release day that section becomes the version's notes.

## Unreleased

## 0.4.0 (2026-12-26)

### New

- **A new icon:** two nuclei spiralling into one, which is what fusion is. It is drawn separately for the
  smallest sizes, so it stays clear in the title bar and on the taskbar.
- **A clearer Overview:** the score says what it means in a plain sentence, and each of the five areas has its own
  card with its reading and its points. Recommended now says what to do and how many points it brings back
  ("Turn on 1 protection, +3 points"), and lists app updates. Health check and Last ignition are one line each
  until you open them. The way to Windows Update is now on the Updates tab.
- **Two privacy optimizations:** no automatic sign-in after an update restart (Windows no longer signs you back
  in by itself to finish an update), and no clipboard sharing between devices (what you copy is no longer sent
  to your other devices signed in with the same account; Microsoft documents this one for Pro, Education and
  Enterprise).
- **Every ArtCraft app in the catalog:** ArtCraft Launcher and FigCraft join the other ArtCraft apps, and the
  ArtCraft set now installs all of them that need no account (16, with the Launcher) in one go.
- **File Explorer not preloaded:** a Speed optimization that stops Windows from keeping a File Explorer window
  ready in the background, which frees the memory it holds. File Explorer may open a little slower. It uses
  Microsoft's documented policy, so it needs administrator rights and works on Windows 11 24H2 build 26100.8099
  or later, in Pro, Education and Enterprise; Home may ignore it.
- **Recycle Bin in the side pane:** an Explorer optimization that shows the Recycle Bin in File Explorer's side
  pane on its own, without the whole desktop tree that "All folders in the side pane" adds.
- **Settings file:** Save on the Optimizations page writes which optimizations are on to a file, and Load
  switches on what a saved file names, on this PC after a reinstall or on another one. Loading shows what will
  switch on, what is already on and what is left alone and why, and changes nothing until you confirm. It never
  switches anything off, and the file names only optimizations FusionPC already has. Also
  `fusionpc-cli tweaks save` and `tweaks load`.

### Fixed

- **Repair Windows files no longer fails when DISM asks for a restart.** When DISM repaired Windows' files and
  needed a restart to finish, the repair said it did not finish and skipped the file check. Now it says it is
  halfway: restart the PC, then run it again so the file check (SFC) runs. Activity shows it as waiting for a
  restart, and the command line exits with an error until the repair has run to the end.
- **Junk files warns about ransomware protection only when it matters.** The notice about Windows Security's
  Controlled folder access showed after every scan while it was on. Now it shows only when the scan found
  something inside a folder it guards (Documents, Pictures, Videos, Music, Favorites, the Desktop, or one you
  added); temporary files, caches and Downloads are not guarded.
- **FusionPC's icon on the taskbar when it runs as administrator.** The taskbar showed a blank window icon
  instead of FusionPC's, because Windows keeps the taskbar from asking an administrator window for its icon.

## 0.3.0 (2026-12-14)

### New

- **Bundle details:** each bundle has a Details button that lists every optimization in it with a box,
  selected when it is on, and what it does; Save changes switches on and off only what you changed. Apply and
  Undo list what they will change one per line.
- **Steadier dialogs and slimmer buttons:** dialogs open where they stay instead of jumping into place, and
  buttons are as wide as their label (at least 64 points) instead of 96.
- **Taskbar opens the last window:** clicking a taskbar button with several windows brings back the one you
  used last instead of showing them all (Taskbar group; Microsoft does not document this setting).
- **Edge closes fully:** a new Speed optimization stops Microsoft Edge running in the background after its last
  window is closed and starting at sign-in (Edge's startup boost and background mode policies).
- **Six optimizations against ads and suggestions:** no promoted apps installed in your account (without
  administrator rights, on every edition), no account reminders in Start and Settings, no Microsoft Store
  suggestions in search, no suggested apps in the Share window, no OneDrive offers in File Explorer, and no
  Microsoft 365 files in File Explorer's Home. Quieter Windows includes the first five.
- **Nine privacy optimizations:** no cloud results and no search history in Windows search, no notifications on
  the lock screen, no recent files in Start and jump lists, no typing insights, apps not listening for a wake
  word, no error reports to Microsoft, no Remote Assistance invitations, and OneDrive not taking over your
  Desktop, Documents and Pictures. Privacy first includes the search, typing and wake word ones.
- **Windows AI:** Remove Recall (for everyone, so it cannot be switched on), and no AI model downloaded by Edge
  (several gigabytes; the one already downloaded is deleted). Turn off Copilot in Edge also stops Copilot
  reading pages for work and school accounts.
- **More Edge AI off:** No AI model downloaded by Edge also stops websites using Edge's built-in AI, and a new
  optimization takes away AI-made themes (in the No AI bundle).
- **Updates:** a notice when an update needs a restart, and no drivers with Windows' regular updates (so a
  driver from your PC's maker is not replaced by an older one; big updates and security fixes can still bring
  one).
- **Taskbar and clipboard:** no flashing taskbar buttons, smaller taskbar buttons, and clipboard history
  (Windows key + V).
- **File Explorer:** drive letters before drive names, show empty drives (card readers), and reopen folder
  windows at sign-in.
- **Printer and controller:** Windows no longer changes your default printer, and the controller's Xbox button
  does not open Game Bar.
- **Bundles:** a new Gaming bundle (Game Mode, GPU scheduling, no background game recording, controller button
  without Game Bar). Quieter Windows also stops flashing taskbar buttons, and Tidy Explorer shows drive letters
  first and empty drives.
- **Send the least diagnostic data** also stops Windows recording how apps use parts of Windows (Application
  Telemetry) and stops feedback questions from Microsoft for everyone on the PC.
- **Safer DNS: Test speed** times each resolver, and what the PC asks now, from this PC before you switch
  (`fusionpc-cli dns speed`). A few plain lookups each; nothing changes.
- **Registry: folders on the PATH that no longer exist,** often left by a program that was removed, yours and
  the one for everyone. Only that folder is taken out of the list, and putting a backup back puts it where it
  was while keeping anything added since.
- **Space: iPhone and iPad backups** kept on the PC are listed with the device, the day of the last backup and
  their size, with a button to open each folder (`fusionpc-cli device-backups`). FusionPC never deletes them; the
  page says how to in Apple's own app.

### Fixed

- **Bundles stay in place.** Applying or undoing a bundle no longer moves the list or a bundle's count: the
  message line keeps its place, and Apply and Undo are always there, greyed when they would do nothing.
- **Ignite offers only the updates WinGet offers now.** An update made in a terminal, or found gone with
  Check again on the Updates tab, stayed in Ignite's list until FusionPC was restarted.
- **Dark mode and Accent colour on Start and taskbar respect Windows' activation.** On a Windows that is not
  activated, Windows locks these settings, and FusionPC no longer switches them on there: it asks Windows
  right before, and says why. Switching them off still works.
- **Copilot in Edge says what it does.** Since Edge 141, Windows has no setting that hides Edge's Copilot button
  for a personal account, so the optimization is now called Copilot in Edge stops reading your pages, and its
  note says how to hide the button in Edge's own settings.
- **Edge's AI settings say where they work.** Microsoft documents that Edge ignores the theme, website AI,
  history search, sidebar and page-reading settings in a profile signed in with a personal Microsoft account;
  their notes and the No AI bundle now say so. The AI model download stops for every profile.
- **No automatic restart while you are signed in now works.** Windows honours it only when updates install on a
  schedule, so the optimization now sets that schedule too (3 AM every day by default).

## 0.2.0 (2026-12-06)

### Fixed

- **Catalog: command-line tools** (uv, GitHub CLI, Claude Code, pnpm and the like) show Copy command
  instead of Open, and their details say to type the command in a terminal. Started from the Catalog they
  only flashed a console window that closed at once.
- **Junk files: a row you select cleans what it found**: selecting a row that is off by default (Old
  installers in Downloads, Old downloads, Prefetch files, the npm cache and others) and pressing Clean removed
  nothing from it, and said nothing. A file Windows would not move to the Recycle Bin is no longer counted as
  removed: it is reported as left, with Windows' code.
- **An update or install that needs administrator rights** (Windows Subsystem for Linux and other packages
  installed for everyone) says so and why, and gives the command to run in a terminal opened as administrator,
  with a Copy button, instead of "Installer failed with exit code 2147958056".
- **Uninstalling a program installed for everyone** asks for administrator rights first, when FusionPC runs
  without them. Some uninstallers (Zotero's) need them but do not ask: they ended at once, reported success
  and removed nothing.
- **An update says which programs are in its way**: when programs run from the folder an update replaces
  (Git Bash for Git), FusionPC names them and asks to close them, instead of starting an installer that
  cancels with "exit code 1". It can when the program's uninstall entry says where it is installed and
  Windows tells which programs run from there; otherwise the installer starts as before.
- **The taskbar shows FusionPC's icon** also when it runs as administrator, instead of a blank window.
- **Full right-click menu** works again on Windows 11 26H2, which reads a second registry key. Switching it
  off leaves alone any key another program has filled.
- **Catalog: Open** starts a program as you, not as administrator. Some apps (Slack among them) quit at once
  when started with administrator rights.
- **Junk files: Previous Windows installation (Windows.old)**
  - No longer waits for a new restore point, which Windows makes only once a day and which could not bring
    Windows.old back anyway (the same for clearing event logs).
  - When Windows' own cleanup leaves Windows.old behind, FusionPC removes it itself, after you confirm. It
    never follows the links inside it into the running Windows, finds the folder from where Windows really
    runs, and Stop during Windows' own step keeps it from starting.
  - Says so when Windows removed nothing, instead of reporting success, and names what was removed with its
    size.
- **Junk files without administrator rights**: places that need them say so, are left out of Clean, and a
  Run as administrator button is there.
- **A tweak that is only partly on** shows its switch on (with "Partly on" beside it), so you can switch it
  off directly.
- **Duplicates also protects portable Python apps**: a folder with an `.exe` and `.pyd` files counts as a
  program's, so the `.pyd` files in it and below it are not offered. Just before a removal, a program file
  (`.dll`, `.dat`, `.pyd` and the like) whose folder, or a folder above it, cannot be read is kept.
- **Empty folders** never lists a tool's folder (`.git`, `node_modules`, build caches), which its tool may
  expect even when empty.
- **Turn off Click to Do** also sets Windows' policy for the whole PC, not only for you, as Microsoft
  documents it. If you switched it on before, it shows "Partly on" until you switch it on again.
- **Recall does not save snapshots** says that Windows deletes the snapshots already saved when it is
  switched on, and that switching it off does not bring them back. It stays set only for you.
- **Switching a tweak on again after an update** records what the newer version changes too, so switching
  it off puts everything back.

### New

- **A risk level on every optimization**: Cosmetic, Safe, Moderate or Caution, shown beside its switch;
  Moderate ones say what stops working, and no preset includes a Caution one.
- **Details on every optimization**: what switching it on writes, what is there now, and what switching it off
  puts back, value by value (also `fusionpc-cli tweaks show <id>`).
- **Space: move around the map without measuring again**: one measure, then Up, a folder's box or the path
  above the map shows it at once; Back and Forward (buttons, Alt+Left and Alt+Right, the mouse's side
  buttons); the last measured folders are kept. The path is a bar like File Explorer's, and the map stays put.
- **Ignite fits this PC and says why**: the power plan step by whether there is a battery, and on a desktop
  with an SSD system drive under 15% free, switching off the hibernation file (as administrator; Last
  ignition's Put back switches it on again).
- **Catalog: Open for programs installed as Windows apps** (Slack or Teams from the Microsoft Store), started
  as you even from FusionPC run as administrator.
- **Update all** on the Updates tab (and `fusionpc-cli updates apply --all`): one question naming each
  program with its versions and the catalog it comes from, then a result line for each. Microsoft Store
  apps are left to the Store, which updates them itself. Each program gets exactly the version you
  reviewed; if a newer one came out meanwhile, it stops and says so.
- **Update checks only when you ask, and no dialog about them**: FusionPC checks for a newer version when
  you press Check for updates in About or open the Updates tab in Applications. About has a switch, off
  until you turn it on, for a check once a day. A newer version shows as an "Update" label on About in the
  menu, a line with Open About on the Updates tab, and a line on the Overview.
- **Junk files warns about Windows Security's ransomware protection** (Controlled folder access) when it may
  stop a clean partway, and opens the setting to allow FusionPC once. With Windows.old in the list it says
  that removing it takes several minutes.
- **Eight more of Windows' own tools on the Repair page**: Computer Management, Sound, Power Options,
  Windows Defender Firewall, Date and Time, Region, Mouse, and Security and Maintenance, each with Windows'
  own icon. Open only opens Windows' panel.
- **Repair WinGet**: when WinGet is missing or stops answering, the Catalog and Updates tabs offer Repair
  WinGet (and `fusionpc-cli repair winget`), which registers App Installer, the app that brings WinGet, again
  for your account through Windows' package manager, without PowerShell or administrator rights. When App
  Installer is not on the PC, Open in the Microsoft Store goes to its page.
- **Updates that need installing for everyone**: from FusionPC run as administrator, when WinGet cannot
  update a program installed for everyone (Windows Installer error 1603, as PdfCraft did), FusionPC installs
  the update for everyone itself, through Windows Installer. Only the version you reviewed, and only a package
  signed by the same maker as the version installed now: Windows keeps its own copy of that, where only
  administrators can change it. Otherwise the command to run as administrator stays, with the reason.
- **Catalog sets reworked, three new ones**: Fresh PC (Chrome, a password manager and Everything instead of
  Firefox, Thunderbird and Paint.NET), Work from home (ONLYOFFICE, notes, screenshots and remote help, nothing
  Fresh PC already has), Gaming (GOG Galaxy, the runtimes many games need, MSI Afterburner) and Developer
  (GitHub CLI, uv, Docker Desktop; Windows Terminal is part of Windows 11). New: Creative, Privacy and safety
  (passwords kept only on this PC with KeePassXC), and Power user. A set still only selects its programs.
- **Eleven more ArtCraft apps in the Catalog**: PhotoCraft, FilmCraft, EffectCraft, TextureCraft,
  MaterialCraft, ArtCraft AI (images and video with online AI models), WordCraft, GridCraft, DeckCraft, CADCraft and Craft Anything. The ArtCraft set now
  holds the everyday ones (photos, drawing, layout, PDFs, sound, documents, spreadsheets, slides), and every
  ArtCraft app shows its own icon instead of the ArtCraft logo.
- **Five programs in the Catalog**: WhatsApp (from the Microsoft Store), Blender, Zotero, Anki and the DirectX
  runtime older games need. Fresh PC adds WhatsApp and Spotify, Gaming the DirectX runtime, Creative
  Blender, and a new Student set has LibreOffice, Obsidian, Zotero, Anki, SumatraPDF and calibre.
- **Three more tweaks**: battery percentage on the taskbar; keep the classic Outlook (Microsoft no longer
  switches it to the new Outlook by itself); Brave without Rewards, Wallet, VPN, Leo, News, Talk or usage
  reports.
- **Three tweaks**: no suggested websites in Start; no Microsoft 365 Copilot setup screen; Edge without
  welcome screens or Rewards. **No delay for startup apps** also stops Windows waiting until it is idle.
- **Junk files: build folders in your projects** (Developer tools, never selected for you): the `target`
  folders of Rust projects and the `node_modules` folders of JavaScript projects in your user folder, left
  alone for 30 days. Only a folder with its project's file beside it (`Cargo.toml`, and one of Cargo's own
  files inside; a lock file for `node_modules`) is listed, and never one in a hidden folder, `AppData` or a
  program's folder. Building or installing the project makes them again. The Developer tools quick pick
  still selects only the tools' caches.

### Behind the scenes

- Both programs carry their version from the build, so Windows' file details always match the release;
  `fusionpc-cli.exe` gets version details and the icon.
- A test switches every tweak on and back off and checks the registry is left as it was; another checks no
  two tweaks change the same value.
- Catalog: Open from an elevated FusionPC asks the desktop's own shell to start the program, instead of
  starting Explorer for it.
- The build reads the icon path as UTF-8, so a folder name with accents builds.
- Pages draw only with the app's own controls and the theme's colours, checked by clippy.
- `tools/check_catalog.py` checks that every Catalog program can be installed: WinGet finds it in its
  source with an installer for the PC, and the download answers.
- The command line's tests never see or put back the PC's machine-wide registry backups: a test sandbox
  leaves FusionPC without that folder, which can only take it away, never point it elsewhere.
- CodeRabbit reviews pull requests by the project's rules (`.coderabbit.yaml`).
- The README's screenshots no longer have a black strip along their sides and bottom.
- `fusionpc-cli.exe` has an 8 MB stack: clap 4.6.10 overflowed the default 1 MB in debug builds.

## 0.1.1 (2026-11-30)

### Fixed

- **Duplicates no longer offers program files.** In 0.1.0 it searched AppData, where programs installed just
  for you (Slack, Obsidian, VS Code, PowerToys) keep their files, and offered copies that two programs share;
  removing them broke those programs. It now skips AppData, tool folders (`.cargo`, `.git`, `node_modules`
  and others) and build caches, in all its modes and on the command line. Anywhere else, in a folder that holds a
  program (an `.exe` with `.dll`, `.pak` or `.asar` files beside it) and the folders below it, the
  files a program loads are neither offered nor removed. If a program stopped starting after you removed
  duplicates, reinstall or repair it.

## 0.1.0 (2026-11-29)

First public release.
