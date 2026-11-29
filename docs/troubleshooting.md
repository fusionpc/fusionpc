# Troubleshooting

## The window does not open, or is blank
FusionPC draws with OpenGL. Windows on Arm provides it through Microsoft's OpenGL compatibility pack; if a fresh
Arm install lacks it, install "OpenCL, OpenCL, and Vulkan Compatibility Pack" from the Microsoft Store and start
again. On any PC, update the graphics driver.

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
(`certutil -hashfile <file> SHA256`) before running it.

## The app runs "emulated" on an Arm PC
About says so. Use the Arm64 edition for the best speed and battery life.

## Reporting a problem
Open an issue with the Windows build (Health Check shows it), the processor, what you did and what you expected.
Do not post personal file names; FusionPC's own messages are safe to paste.
