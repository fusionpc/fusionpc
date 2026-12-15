# Releasing FusionPC

## What a release contains
Every file is attached to a GitHub release named `FusionPC v<version>`:
- `fusionpc-<version>-windows-x64.zip` and `fusionpc-<version>-windows-arm64.zip`: the portable edition
  (`fusionpc.exe`, `fusionpc-cli.exe`, licences, notices, guide, privacy statement). Both programs stand
  alone; nothing else needs installing.
- `fusionpc-<version>-x64.msi` and `fusionpc-<version>-arm64.msi`: the installer (`installer/fusionpc.wxs`). Per
  user, no administrator rights, a Start menu shortcut, `fusionpc-cli.exe` on the user's PATH.
- `fusionpc.ps1`: the one-line start (`installer/launch.ps1`).
- `fusionpc-<version>.cdx.json` and `fusionpc-cli-<version>.cdx.json`: the parts list (CycloneDX SBOM) of each
  program: every crate it is built from, with versions and licences.
- `SHA256SUMS.txt`: a checksum for every file above. Check one with `certutil -hashfile <file> SHA256`.
- A build provenance attestation for every file (GitHub's artifact attestations): proof of the workflow run and
  the commit that built it. Check with `gh attestation verify <file> --repo <owner>/fusionpc`.

## How a release is made
Nothing is released from `main`. `.github/workflows/release.yml` runs when the `release` branch is pushed:
it checks and builds both processors' packages, makes the SBOMs, the checksums and the attestations, and creates
or updates a **draft** release. Nobody sees a draft until a maintainer publishes it; publishing creates the
`v<version>` tag.

### Before a release (all must be true)
1. CI is green on `main` (x64, the native Arm runner, the dependency check, actionlint).
2. `cargo xtask notices --check` and `cargo xtask guide` leave no diff.
3. `docs/verification.md` has been filled in on a real PC for every rule and tool that changed since the last
   release, on Windows 11 (and the command line on Windows 10), standard user and administrator, including a
   virtual machine without a graphics card (the app then draws through Windows' software renderer).
4. The Arm64 zip and MSI have been run on real Arm hardware, or the release notes and the README say plainly that
   they have not (0.2.0 shipped them untried).
5. No open security report is waiting for this release (`SECURITY.md`).

### Cutting one
1. **Set the version** on `main`, through a pull request like any other change. It lives only in
   `[workspace.package] version` in the root `Cargo.toml`:
   ```
   cargo xtask version              # the current version
   cargo xtask version set 0.2.0    # or 0.2.0-rc.1; updates Cargo.toml and Cargo.lock
   ```
2. **Move `release` to that commit** and push: `git push origin main:release` (a fast-forward; never commit on
   `release` itself). The workflow starts.
3. **Wait for the draft.** When every job is green, the Releases page has a draft `FusionPC v0.2.0` pointing at
   that commit, with every file and notes made from the merged pull requests (grouped by label,
   `.github/release.yml`).
4. **Check it.** Download the zip and the MSI on a virtual machine, compare their checksums with
   `SHA256SUMS.txt`, install, start, uninstall. Edit the notes: what changed for people, in plain words.
5. **Publish** the draft. A version with a suffix (`-rc.1`) is published as a pre-release.

Pushing `release` again before publishing rebuilds the same draft, replaces its files and points it at the new commit. Once a version is
published the workflow refuses to touch it again, so set a new version first.

**Test runs:** Actions > release > Run workflow builds everything by hand, with an optional version override
(such as `0.2.0-rc.1`, applied with `cargo xtask version set` before building, so the programs report it). From
any branch but `release` it is a dry run: the packages are built and checked, and the draft step is skipped.

### Setting up the repository (once)
- **Environment `release`** (Settings > Environments): deployment branches limited to `release`; the signing
  secrets go here when signing exists, so no pull request or other branch can read them.
- **Branch rules** (Settings > Rules): `main` and `release` need the CI checks to pass and refuse force pushes
  and deletion; `release` takes only fast-forwards from `main` (no pull requests into it).
- **Private vulnerability reporting** (Settings > Security): on, so `SECURITY.md`'s "Report a vulnerability"
  works.
- **Dependabot** (`.github/dependabot.yml`): grouped updates once a week, checked by CI like any pull request.
- **Labels** for the notes: `security`, `safety`, `feature`, `bug`, `rules`, `tweaks`, `dependencies`,
  `skip-changelog`.

## Code signing
Windows trusts a download for three separate reasons, and only the first is in FusionPC's hands:
1. **An Authenticode signature** on `fusionpc.exe`, `fusionpc-cli.exe` and the MSI, with a timestamp (so it
   outlives the certificate). Windows then shows the publisher's name, not "Unknown publisher".
2. **SmartScreen reputation**, built by many people downloading and running the same signed file. A new
   certificate starts without it, so the first weeks can still warn.
3. **No false positives from antivirus.** A new, unusual program that edits the registry and removes software
   looks like malware to heuristics. Every release is submitted to Microsoft's Security Intelligence portal as a
   false-positive report if Defender flags it, and to any other vendor that flags it. Builds stay reproducible
   (`--locked`, pinned toolchain).

Releases are **not** signed yet. SmartScreen warns on the first run of an unsigned download. What stands in for
it: published SHA-256 checksums, reproducible builds, open source, and this page telling people how to verify.

The public **code signing policy** (team roles, reviews, approval, privacy) is in the README's
"Code signing policy" section; `.github/release-notes-header.md` puts it at the top of every release's notes.
Keep both true when the team or the signing service changes.

**Where signing comes from, in this order:**
1. **SignPath Foundation** (free signing for open-source projects that meet its conditions; FusionPC is MIT and
   open source). The key stays with them; releases are signed from CI by request.
2. **Azure Trusted Signing** (about $10 a month, no hardware token, CI can sign), if SignPath says no or an
   individual is eligible in the maintainer's region.
3. **A commercial certificate** (about $200-500 a year; the private key must be on a hardware token or cloud
   HSM), as the last choice.
Whichever it is, the key never goes in the repository or in CI secrets that fork builds can read. The Microsoft
Store (a signed MSIX) and WinGet's catalog are extra channels, not a replacement.

**When signing exists, in this order:** sign the programs, then build the MSI around them and sign the MSI;
set `PUBLISHER` in `core/src/selfupdate.rs` to the signer's name exactly as Windows shows it, so the updater
refuses a file signed by anyone else; sign every portable zip's programs too, since the zip path checks the
unpacked programs' signatures; add the signer to the "how to verify" text next to the checksums.

## Updates
Every way of installing upgrades from inside the app, and each checks what it downloaded (HTTPS only, the
feed's SHA-256, and the signature) before anything starts:
- **MSI copy:** downloads the MSI and starts it on the person's click; a newer version replaces the old one
  (MajorUpgrade) and an older one is refused.
- **Portable zip and the one-line start:** downloads the zip for this PC's processor, unpacks it into
  a new `%LOCALAPPDATA%\FusionPC\Portable\<version>` folder, starts it, and never overwrites the running copy.
- **WinGet:** once FusionPC is in WinGet's catalog (`WINGET_ID`), it updates there like any other program.
The check runs at most once a day and only once the person allowed it (asked once at first start; a switch in
About), only asks the release feed for the newest version, and downloads only when the person asks (see
`docs/privacy.md`). `FEED` is GitHub's latest-release address. While releases are not
signed, `PUBLISHER` is empty: FusionPC still checks once a day, says a newer version is available and links to
its release page, and downloads and starts nothing.
