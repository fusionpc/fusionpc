# Troubleshooting

## The window does not open, or is blank
FusionPC draws through wgpu, which uses the graphics card through Direct3D 12, Vulkan or OpenGL, whichever
Windows offers. Update the graphics driver. In a virtual machine, turn on its 3D acceleration and update its
guest tools (VMware Tools, for one). On a fresh Windows on Arm, install "OpenCL, OpenCL, and Vulkan Compatibility
Pack" from the Microsoft Store and start again.

## "Needs administrator rights"
Some machine-wide cleaning, all-users startup items, the registry entries for all users, and the Disk tools need it.
Use "Run as administrator" on the page, or start FusionPC from an administrator terminal. Nothing is lost by running
without it: those items are simply held back and say why.

## A rule says a program is running
Close the program (browsers, Discord and Code are the usual ones) and scan again. FusionPC never closes programs for
you, and never closes Explorer.

## "Held back: could not control the wuauserv service"
The Windows Update cache rule needs to stop Windows Update briefly. Run FusionPC as administrator. If the service
will not stop, FusionPC leaves the files alone and starts the service again.

## A tool says its settings file is damaged
`exclusions.json`, `custom-rules.json`, the undo file for optimizations and registry backups are read carefully. If
one is damaged, scans or that tool stop with the file's path instead of guessing. Fix the file, or delete it (you
lose only that list), and try again. FusionPC never overwrites a damaged file.

## I want to undo something
See `guide.md`: each tool says how. Registry changes and privacy lists have backups on their pages (or
`fusionpc-cli registry restore`, `fusionpc-cli privacy restore`); optimizations switch off to exactly what was there; files
sent to the Recycle Bin can be restored from it. Cleaned caches rebuild themselves.

## Windows says the download is not safe
Releases are not code-signed yet (see `release.md`). Check the SHA-256 in `SHA256SUMS.txt` against the file
(`certutil -hashfile <file> SHA256`) before running it. SmartScreen's "Windows protected your PC" lets you go on
(More info, Run anyway). **Smart App Control** blocks unsigned programs outright: while it is on, FusionPC cannot
run. Windows may not let you turn Smart App Control back on once it is off, so think twice before switching it off
for FusionPC.

## An update says a program is in use
"Git is in use by bash.exe…": a program runs from the folder the update replaces, and the installer would cancel.
Close what it names (for Git, every Git Bash window and anything started from one) and update again.

## An update fails as administrator with a command to copy
WinGet works at normal rights only. For a program installed for everyone from a signed Windows Installer package,
FusionPC run as administrator installs the update for everyone itself; otherwise it gives the command to run in a
terminal opened as administrator, with the reason.

## A program does not start any more
If you removed duplicate files with FusionPC 0.1.0, it may have removed a file several programs share (Electron
apps such as Slack and Obsidian stop at once without their `icudtl.dat`). Reinstall it: for a Catalog program,
open its details in Applications, Catalog, and choose Install again; for any other, run its maker's installer
again, or use Repair or Modify for it in Windows' Settings, Apps, Installed apps, where it offers one. Most
programs keep your data elsewhere, but a portable one may keep it in its own folder: copy that folder somewhere
safe first. If WinGet itself stops working, Repair WinGet is on the Catalog and Updates tabs.

## The app runs "emulated" on an Arm PC
About says so. Use the Arm64 edition for the best speed and battery life.

## Reporting a problem
Open an issue with the Windows build (Health Check shows it), the processor, what you did and what you expected.
Do not post personal file names; FusionPC's own messages are safe to paste.
