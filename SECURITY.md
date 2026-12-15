# Security policy

## Supported versions

Only the latest release gets security fixes. Update through the launcher or [the latest release](https://github.com/Vonsek/AmericasM/releases/latest) before you report.

| Version | Supported |
| --- | --- |
| Latest release | Yes |
| Experimental (`-exp`) builds | Best effort |
| Older releases | No |

## Report a vulnerability

Please don't open a public issue or post it on Discord.

Report it privately on GitHub: open the [Security tab](https://github.com/Vonsek/AmericasM/security) and press **Report a vulnerability**.

Include:

- the version (bottom of the launcher) and whether it hits the client, server, launcher or web panel
- steps to reproduce, or a proof of concept
- what an attacker can do with it

The fix ships in a normal release. Tell us if you want to be credited in the release notes.

## In scope

- the client (`americasm.asi`), launcher and installer, including update signature checks
- the dedicated server, its network protocol and its HTTP endpoints
- the web panel and server-side script sandboxes (Lua, C#, JavaScript, WASM)

Out of scope: servers run by other people, and denial of service that needs more bandwidth than the attacker's own connection.
