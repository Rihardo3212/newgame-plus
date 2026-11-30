# Security policy

NewGame+ changes system settings, runs installers and can relaunch itself as administrator, so security reports are taken seriously.

## Supported versions

Only the latest release gets security fixes. The in-app updater makes it easy to stay current.

## Reporting a vulnerability

Please **do not open a public issue** for security problems.

Report it privately through GitHub instead:
**Security → Report a vulnerability** on this repository
([direct link](https://github.com/Rihardo3212/newgame-plus/security/advisories/new)).

Please include:

- what the problem is and what an attacker could do with it,
- steps to reproduce, and
- the NewGame+ version and Windows build.

You should get a first reply within a week. Once a fix is released, the advisory will be published with credit to you, unless you prefer to stay anonymous.

## Scope

Examples of things we want to hear about:

- the updater accepting a file that does not match its checksum,
- elevation (the `elevated-session` helper and its named pipe) being abused to run something the user did not approve,
- a tweak or profile that can disable security features, despite the protected list,
- backups or logs exposing data they should not.
