<!--
Thanks for contributing to FusionPC. Base this on `main`, the only working branch; releases are cut
from the `release` branch (docs/release.md), never from a pull request. Delete what does not apply.
-->

## What this changes

<!-- What behaves differently afterwards, and why it is worth doing. `Fixes #123` if it fixes an issue. -->

## How you checked it

<!-- The commands you ran and what they said. CI runs the whole gate on every pull request. -->

- [ ] `cargo xtask ci` passes (or the per-crate `cargo clippy -p <crate> --all-targets` and `cargo test -p <crate>`)
- [ ] A test for the new behaviour; for a bug fix, **I saw the test fail before the fix** (by undoing the fix)
- [ ] Anything that changes Windows was tried only on a virtual machine or a spare PC, never on a PC someone relies on

## The PC comes first (`CONTRIBUTING.md` §1 to §4)

- [ ] Nothing is changed or deleted without a review and a confirmation, and a dry run shows it first
- [ ] Every change to Windows keeps a backup or an undo record and is written to the audit log
- [ ] Deleting files goes only through `core::delete`, starting programs only through `core::process`, the registry only through `core::registry`
- [ ] No PowerShell and no new program call; a Windows API in `crates/win` instead (a program only where Windows has no API, with the reason in `docs/security.md`)
- [ ] No `unwrap`, `expect`, `panic!`, `todo!` or `unreachable!` outside tests; no indexing or slicing with numbers that come from input; bounded loops and allocations
- [ ] `unsafe` only in `crates/win`, each block with a `// SAFETY:` comment
- [ ] Code that runs with administrator rights reads nothing a standard account can change (its folders, its environment, its registry) without checking it

## Provenance (`CONTRIBUTING.md` §6)

- [ ] No code copied from GPL or AGPL projects (BleachBit, UltraDefrag), nothing taken from proprietary cleaners
- [ ] Cleanup rules come from Microsoft or vendor documentation or standard locations, and are added with `"verified": false`
- [ ] Every new asset is listed in `THIRD-PARTY-NOTICES.md` and `cargo xtask assets` passes

## Privacy (`CONTRIBUTING.md` §5)

- [ ] No new outbound connection; FusionPC sends nothing by itself (`docs/privacy.md`)

## Done means done

- [ ] A command in `fusionpc-cli`, an app page, a topic in `crates/core/src/help.rs` (then `cargo xtask guide`), and the docs updated
- [ ] The app's words: "select", never "tick"; every question a modal dialog; titles never scroll away

## Anything a reviewer should look at first

<!-- The judgement call you are least sure about, or a change people will notice. -->
