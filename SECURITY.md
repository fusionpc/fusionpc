# Security policy

FusionPC deletes files, changes Windows settings and can run with administrator rights, so a security
bug in it can cost someone their files or their PC. Thank you for reporting one.

## How to report

Use GitHub's private reporting: the repository's **Security** tab, then **Report a vulnerability**.
Only the maintainers see the report. Please do not open a public issue, discussion or pull request
for a security problem until a fix is released.

Say what FusionPC version and Windows build you used, what an attacker needs (an account on the PC,
a program running as the person, a file they can write), and the steps that show it. A short proof
that runs in a virtual machine is the most useful.

## What counts

Anything that lets someone do more than they could without FusionPC, for example:

- FusionPC, running as administrator (or from its scheduled task), deleting, writing or starting
  something a standard account chose;
- a cleanup rule, a registry fix, an uninstall's leftover review or Remove for good reaching files
  or settings it should not;
- an undo, backup or restore that puts back something other than what was saved;
- the updater installing a file that is not a FusionPC release;
- FusionPC sending anything off the PC by itself (`docs/privacy.md` says it never does).

Bugs that need administrator rights to begin with, or physical access to an unlocked PC, are still
welcome as ordinary issues.

## What happens next

You get an answer within a week. The fix is made in private, released, and then the report is
published with credit to you (unless you prefer not to be named).

## Supported versions

Only the newest release gets security fixes.
