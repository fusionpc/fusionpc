# Privacy statement

FusionPC is built so that nothing about you or your PC leaves your PC.

## What FusionPC never does
- It sends **no telemetry, no crash reports, no licence check, no account and no ads**, and nothing about you,
  your files or your PC leaves it.
- It makes **only the network connections below**, each one named, and none of them carries anything but a
  request for something public:
  - **Its own update check**, only when you ask: when you press Check for updates in About, or open or
    refresh the Updates tab in Applications. About also has a switch, off until you turn it on, for a check
    at most once a day. FusionPC never asks you about it in a dialog; a newer version shows as an "Update"
    label on About in the menu, a line on the Updates tab and on the Overview. Each check asks the release
    feed (GitHub's "latest release" page for FusionPC) which version is newest. The request is a plain HTTPS
    request that names the program and its version (`FusionPC/<version>`), like any browser names itself; the
    server sees your internet address, as every website does. While FusionPC's releases are not signed, it only
    tells you a newer version exists and links to its release page; it downloads nothing. Once they are signed,
    nothing is downloaded until you press Download, the download is checked against the feed's SHA-256 and the
    publisher's signature, and the installer starts only when you press Install now.
  - **Programs from the Catalog and Software Updates** ask Windows Package Manager (`winget`) for what is
    available and to install or update it. `winget` uses the network itself, under its own terms, and only when
    you open those pages or press Install or Update.
  - **Report a problem** (About) writes the report with you and shows every word of it. "Open in browser" opens
    a prefilled GitHub issue in your browser; you read it again and send it with your own account, or you save it
    as a file instead. It holds the version, how FusionPC was installed, the Windows build and processor, whether
    you are an administrator, the page you were on and what you typed; the last changes FusionPC made only if you
    select that box. FusionPC itself sends nothing.
  - **Opening a web address** happens only when you press a button that says so (a program's website, What's new,
    "Open Windows Update").
- It does not collect, store or share your file names, browsing data, program lists or hardware details
  anywhere except on your PC, and only for the page you are looking at.

## What FusionPC reads
Only what each tool needs, only when you ask, and only on your PC:
- File names and sizes under the folders it cleans or analyzes (cleaning rules, Space, Duplicates).
  Duplicates also reads file contents to compare them.
- The registry keys the Startup, Applications, Registry, Traces, Optimizations, Health check and Drivers pages
  show.
- The list of installed drivers, restore points, Windows apps, scheduled tasks, services, Windows Security and
  disk health, and Windows' own start-up log (each read through Windows' own programming interfaces, never by running PowerShell), and Windows' version
  and processor.
- The list of running programs (so it does not clean a cache a running program is using), and how much of the
  PC's memory is in use (for the Overview, which keeps nothing).
- The extension lists in your browsers' profile folders (names, versions and permissions only; never your
  history, passwords or bookmarks).
- The list of programs with a newer version, from Windows Package Manager when you open Software Updates.

## What FusionPC writes
- **Files you choose to clean**, and nothing else. Items go to the Recycle Bin or are deleted, as each rule says.
- **Registry changes you choose** (startup switches, registry cleaner, privacy lists, optimizations), each
  preceded by a backup or undo record. Other changes you choose: switching a scheduled task on or off, a
  service's start type, the power plan, removing an app for your account, drivers installed from a backup, and
  one scheduled task named `FusionPC\Care` if you set up Scheduled Care.
- **Its own files** in `%APPDATA%\FusionPC`: `settings.json` (the window's place and size, the page that was open, the
  Cleanup selections and the folder the Space page looked at last), `exclusions.json`, `custom-rules.json`, `tweaks-undo.json`, `services-undo.json`,
  `power-undo.json`, `care.json`, `runs.jsonl` (the cleaning history: when, how much, which rules), `space-history.json` (each drive's free space once a day, for the "filling up" estimate), `previous-windows-size.json` (the size of the earlier Windows kept in `C:\Windows.old`, with when that folder was made and last changed, so it is measured again only once it changes), `score-history.json` (the Overview's health score, free space, start time and protections once a day, for "since last week"), `installed.json` (for each program FusionPC installed: its winget id and the folders, shortcuts, registry entries, services and tasks the install added, for a complete uninstall), 
  `registry-backups\` (with the list of registry entries you ignore) and `privacy-backups\`. Delete the folder to forget everything; nothing else depends on it.
- A system restore point, when you run a rule that changes system settings.
- **An audit log** of everything it changes or runs, in `%ProgramData%\FusionPC\audit\audit.jsonl` (when, which
  Windows account, what was done to what, the value before, how it went), and each change as an event in the
  Windows Application log under the source "FusionPC". It stays on the PC like everything else. Every account
  can add to it; only administrators can change or delete it (the folder's own permissions, set by FusionPC).

## Your control
Everything is reviewed before it happens. Exclusions keep chosen folders out of every tool. Every change that can
be undone has an undo (see the guide). The source code is open, so all of this can be checked.
