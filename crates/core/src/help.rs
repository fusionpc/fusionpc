//! The built-in guide: what each part of FusionPC does, what it never does, and how to undo it.
//! The app's Help page, `fusionpc-cli guide` and `docs/guide.md` all come from this one list, so they
//! cannot disagree. `docs/guide.md` is generated (`cargo xtask guide`) and a test fails if it is out
//! of date.

/// One part of FusionPC, explained.
#[derive(Debug, Clone, Copy)]
pub struct Topic {
    /// Short name used on the command line: `fusionpc-cli guide registry`.
    pub id: &'static str,
    pub title: &'static str,
    /// What it does, in a sentence or two.
    pub what: &'static str,
    /// What it will not do.
    pub never: &'static str,
    /// How to get back what it changed.
    pub undo: &'static str,
    /// The command-line way in.
    pub command: &'static str,
    /// Needs administrator rights?
    pub admin: &'static str,
}

pub const TOPICS: &[Topic] = &[
    Topic {
        id: "smart-care",
        title: "Junk files",
        what: "Scans for junk (temporary files, caches, logs, crash reports, browser and app caches), shows exactly what it found grouped by rule, lets you choose what to clean, asks once more, then cleans. Some rules run a Windows tool (component store cleanup, Disk Cleanup, emptying the Recycle Bin).",
        never: "Delete anything you did not choose and confirm. It never touches documents, pictures, passwords, bookmarks or program files, follows shortcuts and junctions into other folders, or removes a file a program is using. High-risk rules are never chosen for you, and the last question names any you chose.",
        undo: "Cleaned caches rebuild themselves. Files go for good unless a rule says Recycle Bin. A restore point is made before rules that change system settings.",
        command: "fusionpc-cli scan, fusionpc-cli clean --dry-run, fusionpc-cli clean",
        admin: "Machine-wide rules (Windows temp, update cache, logs) need it; the rest do not.",
    },
    Topic {
        id: "exclusions",
        title: "Exclusions",
        what: "Folders and files FusionPC never scans or cleans, in any tool that looks at files.",
        never: "Clean, measure for cleaning, or list duplicates in an excluded path, anything inside it, or a folder that contains it.",
        undo: "Remove the path from the list.",
        command: "fusionpc-cli exclude add|remove|list",
        admin: "No.",
    },
    Topic {
        id: "custom-rules",
        title: "Custom rules",
        what: "Your own cleaning rules: a folder, an optional file pattern like *.tmp, a minimum age, and whether to use the Recycle Bin. They are reviewed and confirmed like every other rule. Rules can be shared as a rule pack file: a pack is checked rule by rule, shown in full before anything is added, and carries a SHA-256 fingerprint so the sharer can publish it for you to compare. A pack is not signed, nothing is downloaded, and it can hold only rules like these.",
        never: "Run preselected, aim at a drive root or a top-level folder, or bypass protected places and your exclusions.",
        undo: "Remove the rule. Items sent to the Recycle Bin can be restored from it.",
        command: "fusionpc-cli rules add|list|remove|export|import",
        admin: "Only if the folder needs it.",
    },
    Topic {
        id: "health",
        title: "Health check",
        what: "A short report of what on this PC is old, full or overdue: Windows support ending, a pending restart, long uptime, nearly full drives, too many startup programs, old drivers, old files in Downloads, old programs. With the slower checks on it also reports whether Windows Security and the firewall are on, how old the virus definitions are, and whether any disk reports itself unhealthy, the battery's wear, whether the system drive is encrypted, failed Windows updates, how long Windows takes to start and how fast a drive is filling up (from a small free-space history kept on this PC). The report can be saved as a Markdown file (Save report puts it in Documents).",
        never: "Change anything except its own small free-space history file. Each finding links to the tool that deals with it.",
        undo: "Nothing to undo.",
        command: "fusionpc-cli health [--drivers] [--security] [--json] [--export FILE]",
        admin: "No.",
    },
    Topic {
        id: "space",
        title: "Space",
        what: "Shows which folders and files use the most space, folder by folder, how the space divides by kind of file (pictures, video, documents and so on), and how much has not been changed for over a year. A tree map draws the same folder as boxes sized by space; clicking a folder's box, Up, or a folder in the path above the map opens it at once when it was measured already (a very small folder, or one above the folder measured, is measured again), and Back and Forward (also Alt+Left and Alt+Right and the mouse's side buttons) go through the folders looked at. Each drive has a button, the last folder is remembered, and the largest files can be filtered by size and by not having changed for a year. A large file can be shown in Explorer or sent to the Recycle Bin from the list. iPhone and iPad backups kept on the PC (in the two folders Apple names) are listed with the device, the day of the last backup and their size, with a button to open each folder.",
        never: "Delete anything for good, follow links, or download cloud-only files. A file only moves to the Recycle Bin when you click Recycle and confirm. It never deletes an iPhone or iPad backup: that may be the only copy of the device, and Apple's way is Manage Backups in the Apple Devices app or iTunes.",
        undo: "Restore a recycled file from the Recycle Bin.",
        command: "fusionpc-cli space [PATH] [--top N] [--min-file-kb KB] [--not-changed-for-a-year] [--json]; fusionpc-cli device-backups",
        admin: "Folders you cannot read are reported; run as administrator to include them.",
    },
    Topic {
        id: "duplicates",
        title: "Duplicates",
        what: "Finds files with identical contents (by size, then a hash of the start, then of the whole file) and lets you keep one copy of each. A second mode finds pictures that look alike (resized or re-saved copies) by comparing a small fingerprint of how each looks; it only suggests, and the biggest picture is kept by default. Two more modes find the same song stored twice (matched by the artist, title and length in its tags, best bitrate kept by default) and empty folders (nothing in them but more empty folders, all sent to the Recycle Bin after a final check; a tool's folder such as .git, node_modules or a build cache counts as content, since its tool may expect it even empty). On the command line any list can also be saved as a CSV file.",
        never: "Search Windows, program folders, your AppData (where programs installed just for you keep their files), tool folders such as .cargo, .git, node_modules and build caches, offer a file a program in its folder loads (a portable app's libraries), treat files as equal because their names match, remove the copy you chose to keep, or remove a file that changed after the search.",
        undo: "Removed copies go to the Recycle Bin; restore them from there.",
        command: "fusionpc-cli duplicates PATH... [--min-size-kb N] [--similar [--distance N] | --music [--seconds N] | --empty-folders] [--export FILE.csv] [--remove]",
        admin: "No.",
    },
    Topic {
        id: "startup",
        title: "Startup apps",
        what: "Lists what starts when you sign in (Run keys and Startup folders) and switches each item off or on, the way Task Manager does. An item that Windows recorded as slowing a start shows by how many seconds (Windows shows this to administrators only) (matched by name, so no match means only that nothing was recorded).",
        never: "Delete an item when you switch it off, or change items for all users without administrator rights.",
        undo: "Switch the item back on. Deleting a registry item (command line only) prints what it ran.",
        command: "fusionpc-cli startup list|disable|enable|remove",
        admin: "Items for all users need it.",
    },
    Topic {
        id: "uninstaller",
        title: "Installed apps",
        what: "Lists installed programs and Windows apps together, with a program's size, when it was installed and when Windows last saw it started (from its own record of what was started from Explorer, the Start menu, a pinned icon or Run, and, when FusionPC runs as administrator, its record of everything that ran, command-line programs too, and its Prefetch folder, which keeps months of starts; \"no record\" does not mean never used, and \"Do not track the apps you open\" stops the first record). Select any number of either and click Uninstall: the Windows apps go first, then each program's own uninstaller runs in turn, and FusionPC looks for the folders, registry settings and browser extension entries it left behind and asks which to remove (what needs administrator rights comes with the command to run as administrator). A short list shows the uninstallers FusionPC started. For a program FusionPC installed, the uninstall also removes exactly what its install added.",
        never: "Remove a program itself, or delete leftovers without you reviewing them. Leftovers are only folders and settings named exactly like the program, in the usual places, and never the shared groups other programs use (Microsoft, Google, Adobe and the like).",
        undo: "Leftover folders go to the Recycle Bin. Leftover registry settings are backed up first and can be restored from the Registry page. A program has to be reinstalled.",
        command: "fusionpc-cli programs [--log], fusionpc-cli uninstall NAME, fusionpc-cli leftovers NAME",
        admin: "Some uninstallers ask for it themselves.",
    },
    Topic {
        id: "registry",
        title: "Registry",
        what: "Finds registry entries that point at programs and files that no longer exist, in eleven places only: startup entries, app paths, shared files, remembered program names, font entries and installed-programs entries whose program is gone, components (COM classes), file types and right-click or shell extensions whose files are gone, empty keys directly under HKCU\\Software, and folders on the PATH (yours and the one for everyone) that no longer exist: only that folder is taken out, and putting it back puts it where it was and keeps what was added since. Folders written with %VARIABLES% are never judged. Anything under the Windows folder is never judged. The components, file types and extensions are marked Check first: they start unselected in the app and are left out of fusionpc-cli registry fix unless --check-first is given. You can tell it to ignore an entry, and delete old backups.",
        never: "Guess. It only offers an entry when the file is proven missing (a disconnected drive is never judged), changes anything else in the registry, or changes anything without saving a backup first.",
        undo: "Every change is saved to a backup file first; restore it from the Registry page or with fusionpc-cli registry restore.",
        command: "fusionpc-cli registry scan|fix [--check-first]|backups|restore|delete-backup|ignored",
        admin: "Entries for all users need it.",
    },
    Topic {
        id: "privacy",
        title: "Traces",
        what: "Clears the lists Windows and Office keep of what you typed, searched and opened (Run box, Explorer address bar and search, recent documents, Open and Save dialogs, Office recent files, Remote Desktop connections, PowerShell commands) and can empty the clipboard. Browser history, cookies and sessions are cleaning rules on the Junk files page.",
        never: "Touch passwords, bookmarks or documents, or remove anything without a backup.",
        undo: "The lists are backed up first and can be restored; the newest 10 backups are kept. The clipboard cannot be restored.",
        command: "fusionpc-cli privacy list|clear|backups|restore",
        admin: "No.",
    },
    Topic {
        id: "disk",
        title: "Disk",
        what: "Runs Windows' own optimizer on a drive (it trims an SSD and defragments a hard disk, whichever the drive needs), shows when each drive was last optimized (from Windows' own log), what kind of disk it is and the health each disk reports, and can overwrite a drive's free space so deleted files cannot be recovered; it gives a rough time guess per drive and asks for an extra confirmation before wiping the drive Windows runs from.",
        never: "Touch your files. Wiping free space is not needed on an SSD and only wears it.",
        undo: "Nothing changes in your files, so there is nothing to undo.",
        command: "fusionpc-cli disk list|analyze|optimize|wipe",
        admin: "Yes.",
    },
    Topic {
        id: "drivers",
        title: "Drivers",
        what: "Lists installed drivers with their dates and says which are old. Windows' own drivers are never called old. Each driver shows its hardware ID and who signed it, unsigned drivers are flagged, devices Windows reports a problem with are explained in plain words (Device Manager's error codes), and the whole report can be saved as a file (Save report puts it in Documents). \"Find a newer driver\" opens a web search in your browser; FusionPC never downloads or installs drivers from it.",
        never: "Download drivers, or install or change one without you asking. Get new ones from Windows Update or the maker. Backup copies the drivers you installed to a folder you choose; Restore installs the packages from such a folder, and Windows picks the ones that fit.",
        undo: "Nothing to undo.",
        command: "fusionpc-cli drivers [--all] [--json], fusionpc-cli driver-backup <FOLDER>, fusionpc-cli driver-restore <FOLDER>",
        admin: "Backup and restore need it; the list does not.",
    },
    Topic {
        id: "optimizations",
        title: "Optimizations",
        what: "Small, well-known Windows settings that make it quieter or quicker: over thirty for Explorer, the taskbar, speed, gaming, privacy, notifications and Windows' AI features (Recall, Click to Do, Copilot in Windows and Edge, AI in Paint and Notepad), plus presets (Quieter Windows, Faster desktop, Privacy first, Tidy Explorer) that switch a named list on together after showing you what is in it. Save writes which ones are on to a settings file, and Load switches on what such a file names, on this PC or another, after showing what will change; it never switches anything off. Every one is listed with its registry values in docs/tweaks.md, and its Details button shows them with what is there now and what switching it off puts back.",
        never: "Turn off security features, remove programs, or change anything without saving what was there first.",
        undo: "Switch the optimization off: exactly what was there before comes back.",
        command: "fusionpc-cli tweaks list|show|on|off|presets|preset|save|load",
        admin: "One machine-wide setting needs it.",
    },
    Topic {
        id: "taskbar",
        title: "Taskbar and Start",
        what: "The optimizations for the taskbar, Start and Search on one page: where the buttons sit, what the taskbar shows (Task View, the search box, widgets, badges, seconds in the clock, End task), how it behaves on more than one display, the Show desktop corner, Start's recommendations and search highlights. The same switches as on Optimizations.",
        never: "Restart Explorer or sign you out: a change shows after you sign out or restart Explorer yourself. It does not touch the taskbar's pinned apps or its auto-hide setting.",
        undo: "Switch it off: exactly what was there before comes back.",
        command: "fusionpc-cli tweaks list|show|on|off",
        admin: "No.",
    },
    Topic {
        id: "context-menu",
        title: "Right-click menu",
        what: "Lists what programs add to File Explorer's right-click menu (for files, folders, the folder background, drives and the desktop): their commands, and their shell extensions such as 7-Zip's or PowerToys'. A switch hides each one or shows it again. A command shown in several places is one entry.",
        never: "List or hide Windows' own entries, delete anything, or touch the program itself: a command is hidden with an empty LegacyDisable value in its own key, and an extension by putting it on your account's Shell Extensions Blocked list. The entries packaged apps add to the new Windows 11 menu are not listed yet.",
        undo: "Switch it back on: the value FusionPC added is deleted. Every change is in Activity.",
        command: "fusionpc-cli context-menu [hide|show NAME]",
        admin: "Only for commands a program added for every account.",
    },
    Topic {
        id: "files",
        title: "Remove for good",
        what: "Force delete removes a file or folder Windows will not let go of, and names the programs that have it open; it can ask Windows to remove it at the next restart. The shredder overwrites a file's contents (1 to 7 passes) before deleting it.",
        never: "Touch Windows, Program Files, a drive root, your user folder itself, a link, a cloud-only file or anything in your exclusions. Neither uses the Recycle Bin. Shredding cannot be guaranteed on an SSD or a synced folder, because the drive moves data around on its own; encrypting the drive is the reliable protection there.",
        undo: "None: what is removed here is gone. Both tools ask again before they start.",
        command: "fusionpc-cli shred <PATH>, fusionpc-cli force-delete <PATH> [--at-restart]",
        admin: "Only for removing at the next restart.",
    },
    Topic {
        id: "apps",
        title: "Windows apps",
        what: "On the Applications page's Installed tab, in one list with the programs (Show picks programs, Windows apps or both): the apps that came with Windows or the Store for your account (weather, news, games, trials), each removed with its Remove button after one question. Each shows its own logo, and the ones people often remove are marked.",
        never: "Remove parts of Windows (Start menu, Settings, security, the Store, the runtimes other apps need), anything Windows marks as non-removable, or more than the apps you selected. It removes the app for your account only.",
        undo: "Install the app again from the Microsoft Store.",
        command: "fusionpc-cli apps list|remove <NAME>",
        admin: "No.",
    },
    Topic {
        id: "background",
        title: "Background tasks",
        what: "Shows the scheduled tasks that run at sign-in or boot and the services that start on their own, and lets you switch off the ones that are not part of Windows (a task off, a service to start only when needed, or an automatic service to start a little after Windows has started). A short reviewed list of Windows services (Downloaded Maps Manager, telemetry, Superfetch, link tracking, Windows Search, geolocation) can be set to start only when needed, with the original start type remembered.",
        never: "Change Windows' own tasks (anything under Microsoft) or services (the Windows folder and Microsoft folders), delete anything, or stop a running service. Telling Windows' own from others is best effort, from where the program lives.",
        undo: "Switch the task back on, or set the service back to automatic. Both are kept exactly as they were otherwise.",
        command: "fusionpc-cli background tasks|task|services|service|suggested|defer|undefer",
        admin: "Yes for machine-wide tasks and services.",
    },
    Topic {
        id: "extensions",
        title: "Browser extensions",
        what: "Lists the extensions installed in Chrome, Edge, Brave and Firefox, whether each is on, and which ones can read every site you visit. Open shows an extension's store page in its own browser, where Remove takes it off. Trust marks one you keep on purpose, and the health score stops counting it (saved in trusted-extensions.json in FusionPC's data folder).",
        never: "Switch off, change or remove an extension itself, or read anything from a browser besides its extension list.",
        undo: "Count it again takes an extension off the trusted list. Remove or switch off an extension in the browser's store page or its own extensions page.",
        command: "fusionpc-cli extensions [--json]",
        admin: "No.",
    },
    Topic {
        id: "updates",
        title: "Software updates",
        what: "Shows programs that have a newer version and where it comes from, and updates them one at a time through Windows Package Manager (winget) when it is installed, with a result for each. Update all takes every one but the Microsoft Store's apps, which the Store updates itself, and names each program before it starts.",
        never: "Download an installer itself, run one except the one exception under administrator rights below, update anything you did not ask for, or use any source besides winget's own and, for a Store app you select yourself, the Microsoft Store's.",
        undo: "An update is the program's own installer; uninstall or reinstall an older version from the program's maker if needed.",
        command: "fusionpc-cli updates list|apply <ID>|apply --all",
        admin: "Some updates ask for it themselves. When FusionPC runs as administrator and an update of a program installed for everyone fails, FusionPC runs that update's Windows Installer package for everyone itself, but only the version you reviewed, newer than the one installed and signed by the same maker; otherwise it shows the command to run as administrator. If Windows needs a restart to finish, it says so.",
    },
    Topic {
        id: "game-profile",
        title: "Game profile",
        what: "Three changes that help games: Game Mode on and background game recording off (Optimizations page) and the fastest power plan (Power plan page). The command line has one command for each.",
        never: "Close, pause or change any program, or touch anything besides those settings.",
        undo: "Switch the two settings back and choose Put back on the Power plan page.",
        command: "fusionpc-cli tweaks on game-mode-on, fusionpc-cli tweaks on no-game-recording, fusionpc-cli power set \"High performance\"",
        admin: "No.",
    },
    Topic {
        id: "power",
        title: "Power plan",
        what: "Shows the power plans on this PC and switches between them (Balanced, High performance, Power saver), and can add the Ultimate Performance plan.",
        never: "Edit a plan's settings or delete a plan.",
        undo: "Put back the original plan: FusionPC remembers the plan that was active before it first switched, and returns to it from the Power plan page or with fusionpc-cli power undo.",
        command: "fusionpc-cli power list|set|undo|add-ultimate",
        admin: "No.",
    },
    Topic {
        id: "undo",
        title: "Undoing changes",
        what: "Each page puts back its own changes: switch an optimization off, Put back on the Power plan page, Put back for a Windows service on the Background tasks page, and Put back for a backup on the Registry and Traces pages.",
        never: "Put back more than the one change you chose.",
        undo: "Registry and traces restores put back exactly what the backup saved.",
        command: "fusionpc-cli tweaks off <id>, fusionpc-cli power undo, fusionpc-cli background undefer <name>, fusionpc-cli registry restore, fusionpc-cli privacy restore",
        admin: "As the original change needed.",
    },
    Topic {
        id: "history",
        title: "Activity",
        what: "Everything FusionPC did on this PC, newest first and by day: each clean with what it freed, settings it changed (with the value before), programs it ran (installs and updates by name) and files it removed, from any Windows account. Show one kind or a period, see each part and what failed in a row's tooltip, and Export the audit log as a CSV file in Documents. Cleans come from your cleaning history; the rest from the PC's audit log, which every account adds to and only administrators can change.",
        never: "Leave this PC, record file contents, or count a preview or a program that only read as something done.",
        undo: "Activity only shows what happened; each page puts back its own changes. Clear the cleaning history from the page or with fusionpc-cli history --clear; the audit log stays.",
        command: "fusionpc-cli audit list|export, fusionpc-cli history [--json] [--clear]",
        admin: "No; changing or deleting the audit log needs it.",
    },
    Topic {
        id: "schedule",
        title: "Automatic care",
        what: "Cleans on a schedule through Windows Task Scheduler: every day, week or month at a time you choose. The task runs fusionpc-cli care, which cleans the rules chosen by default (or the list you set), skips anything in use, and adds the run to Activity. It can also optimize your drives and run the health check afterwards (both off until you switch them on; optimizing needs the highest rights), and the app shows what the last run's extras did.",
        never: "Run anything but fusionpc-cli care, run as another user, or keep running after you remove the schedule. It is one task named FusionPC\\Care.",
        undo: "Remove the schedule from its page or with fusionpc-cli schedule remove. Cleaned files are gone as with any clean.",
        command: "fusionpc-cli schedule status|set|remove|run|rules, fusionpc-cli care",
        admin: "Only to give the task the highest rights.",
    },
    Topic {
        id: "boot",
        title: "Start-up time",
        what: "Reads Windows' own start-up log: how long the last starts took, their average, and the programs and drivers Windows noticed slowing the start. It is on the Startup apps page and in the Health check.",
        never: "Change anything, or measure by running anything. Reading the log can need administrator rights.",
        undo: "Nothing to undo.",
        command: "fusionpc-cli boot [--json]",
        admin: "Possibly, to read the log.",
    },
    Topic {
        id: "install",
        title: "Install programs",
        what: "A reviewed list of well-known free programs by category, with ready-made sets (like a fresh PC). You select what you want (or click a program's own Install), review the exact winget command for each, and they install one after another through Windows Package Manager. What each install added (folders, shortcuts, registry entries, services, tasks) is recorded, so its uninstall can remove exactly that.",
        never: "Download or run an installer itself, install anything that is not on the list or that you did not select, or use any source besides winget's own.",
        undo: "Uninstall the program on the Applications page's Installed tab; for one FusionPC installed, the leftovers it recorded are offered too.",
        command: "fusionpc-cli install list|search|show|sets|recorded|run",
        admin: "Some installers ask for it themselves.",
    },
    Topic {
        id: "security",
        title: "Security",
        what: "What protects this PC, read from Windows, with a switch for each: the firewall for each kind of network, Microsoft Defender (real-time protection, unwanted apps, sample submission, ransomware and network protection, cloud protection, its definitions and scans), SmartScreen, the vulnerable driver blocklist, LSA protection, memory integrity, AutoPlay, User Account Control, Remote Desktop, safer DNS, and whether you sign in with a Microsoft account. Safer DNS points the connected adapters at an encrypted public resolver, and its Test speed button times each one, and what the PC asks now, from this PC first (a few lookups each; nothing changes).",
        never: "Leave the PC open without asking: turning off the firewall, real-time protection or memory integrity, turning Remote Desktop on, or setting User Account Control to never notify each asks first (on the command line, needs --yes). It never switches memory integrity on itself; Windows Security does, after checking the drivers. It never turns off tamper protection. For a Microsoft account it only opens the Settings page where you can switch to a local one.",
        undo: "Move the same switch back, on the page or with `fusionpc-cli security`.",
        command: "fusionpc-cli health --security, fusionpc-cli security, fusionpc-cli dns [speed]",
        admin: "Reading, no. Switching, yes.",
    },
    Topic {
        id: "features",
        title: "Windows features",
        what: "The optional parts of Windows from a short reviewed list (.NET Framework 3.5, Windows Sandbox, Hyper-V and others), whether each is on, and a switch for each, through Windows' own feature service.",
        never: "Switch a feature that is not on the list, or remove one that Windows itself needs.",
        undo: "Move the same switch back. Some features need a restart of Windows either way, and FusionPC says so.",
        command: "fusionpc-cli features, fusionpc-cli features on ID, fusionpc-cli features off ID",
        admin: "Yes, to read the list as well as to switch: Windows answers administrators only.",
    },
    Topic {
        id: "repair",
        title: "Repair",
        what: "Four repairs for when something is not working, each with when to use it: repair Windows' own files (DISM and the system file check), reset Windows Update, reset the network, and set the clock right. They are Microsoft's own documented commands. A repair keeps going if you close FusionPC; the Repair page shows which step it is on and how far, and the last result in Windows' own words, also after FusionPC was closed and opened again. If Windows is already repairing its files on its own, the page says so. When WinGet stops working, Repair WinGet on the Catalog and Updates tabs (or the command line) registers App Installer, which brings WinGet, again for your account, from FusionPC run without administrator rights. When App Installer is not on the PC, select Open in the Microsoft Store (on the command line: open the Microsoft Store and install App Installer).",
        never: "Delete anything (Windows Update's download folders are renamed and kept), run anything off its fixed list of steps, or start without a second click.",
        undo: "Windows Update rebuilds its folders by itself; the old ones stay beside them. A network reset needs a restart, and a VPN may need setting up again, as the page says first.",
        command: "fusionpc-cli repair list|run <NAME> [--dry-run]|winget",
        admin: "Yes, except Repair WinGet.",
    },
    Topic {
        id: "restore-points",
        title: "Restore points",
        what: "Lists System Restore points, makes one, and removes the oldest on C: to free space.",
        never: "Remove more than the single oldest restore point per request, or touch your files.",
        undo: "A removed restore point cannot be brought back. Make a new one with the same tool.",
        command: "fusionpc-cli restore-points list|create|delete-oldest C:",
        admin: "Yes.",
    },
];

pub fn find(id: &str) -> Option<&'static Topic> {
    TOPICS.iter().find(|t| t.id == id)
}

/// The whole guide as Markdown (this is `docs/guide.md`).
pub fn markdown() -> String {
    let mut out = String::from(
        "# FusionPC guide\n\n<!-- Generated by `cargo xtask guide` from crates/core/src/help.rs. Do not edit by hand. -->\n\nFusionPC looks after Windows: it cleans out junk, trims what starts with Windows and tunes the rest, so the PC starts faster and runs lighter, and every change it makes can be undone. This guide says what each part of FusionPC does, what it never does, and how to undo it. The same text is in the app (Help) and in `fusionpc-cli guide`.\n\n",
    );
    for topic in TOPICS {
        out.push_str(&format!(
            "## {}\n\n{}\n\n- **It never:** {}\n- **Undo:** {}\n- **Command line:** `{}`\n- **Administrator rights:** {}\n\n",
            topic.title, topic.what, topic.never, topic.undo, topic.command, topic.admin
        ));
    }
    out.push_str(&crate::actions::markdown());
    out
}

/// The page a topic is about, by menu tag. Topics without a page of their own are left out.
pub fn page_of(topic: &str) -> Option<&'static str> {
    Some(match topic {
        "smart-care" => "cleanup",
        "exclusions" => "exclusions",
        "custom-rules" => "rules",
        "health" => "home",
        "space" => "space",
        "duplicates" => "duplicates",
        "startup" | "boot" => "startup",
        "uninstaller" => "programs",
        "registry" => "registry",
        "privacy" => "privacy",
        "disk" => "disk",
        "drivers" => "drivers",
        "optimizations" | "game-profile" => "optimizations",
        "taskbar" => "taskbar",
        "context-menu" => "contextmenu",
        "files" => "files",
        "apps" => "programs",
        "background" => "startup",
        "extensions" => "extensions",
        "updates" => "updates",
        "power" => "power",
        "history" => "history",
        "schedule" => "schedule",
        "install" => "install",
        "security" => "security",
        "features" => "features",
        "repair" => "repair",
        "restore-points" => "restore",
        _ => return None,
    })
}

/// The topics that hold every typed word, in any of their text. Nothing typed means all of them.
pub fn matching(typed: &str) -> Vec<&'static Topic> {
    let words: Vec<String> = typed.split_whitespace().map(str::to_lowercase).collect();
    TOPICS
        .iter()
        .filter(|t| {
            let all = [t.title, t.what, t.never, t.undo, t.command, t.admin]
                .join(" ")
                .to_lowercase();
            words.iter().all(|w| all.contains(w.as_str()))
        })
        .collect()
}

/// The kinds of change (`crate::actions`) whose words contain what was typed.
pub fn changes_matching(typed: &str) -> Vec<&'static crate::actions::Action> {
    let typed = typed.trim().to_lowercase();
    crate::actions::ALL
        .iter()
        .filter(|a| {
            typed.is_empty()
                || [a.what.to_string(), a.rights.words(), a.undo.words()]
                    .iter()
                    .any(|w| w.to_lowercase().contains(&typed))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_topic_is_complete_and_has_a_unique_id() {
        let mut ids: Vec<&str> = TOPICS.iter().map(|t| t.id).collect();
        ids.sort_unstable();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n);
        for t in TOPICS {
            for (name, text) in [
                ("what", t.what),
                ("never", t.never),
                ("undo", t.undo),
                ("command", t.command),
            ] {
                assert!(text.len() > 6, "{}: {name} is empty", t.id);
            }
            assert!(
                !t.admin.is_empty(),
                "{}: say whether administrator rights are needed",
                t.id
            );
            assert!(t.command.contains("fusionpc"), "{}", t.id);
        }
    }

    #[test]
    fn the_checked_in_guide_is_up_to_date() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide.md");
        let on_disk = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert_eq!(
            on_disk,
            markdown(),
            "docs/guide.md is out of date: run `cargo xtask guide`"
        );
    }

    #[test]
    fn every_cli_command_named_in_the_guide_exists() {
        // The first word after `fusionpc` in each command is a real subcommand.
        let known = [
            "scan",
            "clean",
            "exclude",
            "rules",
            "health",
            "space",
            "duplicates",
            "startup",
            "programs",
            "uninstall",
            "leftovers",
            "registry",
            "privacy",
            "disk",
            "drivers",
            "tweaks",
            "shred",
            "force-delete",
            "restore-points",
            "apps",
            "background",
            "extensions",
            "updates",
            "driver-backup",
            "driver-restore",
            "power",
            "history",
            "audit",
            "schedule",
            "care",
            "boot",
            "install",
            "repair",
            "context-menu",
            "security",
            "features",
            "dns",
        ];
        for t in TOPICS {
            for part in t.command.split(',') {
                let word = part
                    .trim()
                    .trim_start_matches("fusionpc-cli")
                    .trim()
                    .split(' ')
                    .next()
                    .unwrap_or("");
                assert!(known.contains(&word), "{}: unknown command {word:?}", t.id);
            }
        }
    }

    #[test]
    fn search_needs_every_word_and_nothing_typed_shows_all() {
        assert_eq!(matching("").len(), TOPICS.len());
        assert_eq!(matching("   ").len(), TOPICS.len());
        let shred: Vec<&str> = matching("SHREDDER ssd").iter().map(|t| t.id).collect();
        assert_eq!(shred, ["files"]);
        assert!(matching("recycle zebra").is_empty());
    }
}
