# Security

Vayun sees your screen and clicks and types in your apps. A bug that lets it do more than you allowed is
a security problem, even when no attacker is involved.

## Report a problem privately

Use GitHub's [private report form](https://github.com/jirawatp/Vayun/security/advisories/new).
Only the maintainers see it. Please do not open a public issue, pull request or discussion for it.

Include:

- the version or commit, and your system,
- what you did, what the agent did, and what it should have done,
- the smallest way to make it happen again, with sample data rather than your own.

We reply on the report, keep you informed while we fix it, and credit you in the advisory and release notes
unless you would rather not be named.

## What counts

- The agent acts without asking where it should ask first, or goes on after Esc Esc, a pause or a "No".
- In Private mode, the agent sees or acts in an app other than the one you shared.
- A key, or text you typed, reaches a log, an event, an error, a model or a place on disk that
  [docs/privacy.md](docs/privacy.md) does not name.
- Another program or user can start tasks through the MCP socket or the bridge without your consent.
- Text on screen, in an app or in a model's answer makes the agent run code or commands it should refuse.
- The installers or the update check fetch or run something other than what they should.

A model that does a task badly is a bug, not a security problem. Report it with the
[bug form](https://github.com/jirawatp/Vayun/issues/new?template=bug.yml).

## Supported versions

Fixes go into `main` and the next release. Use the [latest release](https://github.com/jirawatp/Vayun/releases/latest).
